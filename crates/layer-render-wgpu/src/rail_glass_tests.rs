use crate::backdrop_blur::{
    BackdropRegion, BlurPlanner, DrawStep, RAIL_REFRACTION_MAX_PULL_DP, RailBlurState,
    RailUniformCache, build_draw_schedule, build_rail_uniforms, compute_rail_groups,
    compute_rail_strip_rect, plan_rail_blur, rail_strip_margin_dp, rail_thumb_shape_uniform,
    shader_source,
};
use crate::pixel_rect::PixelRect;
use crate::present::{
    SharpRailPlan, SharpRailTracker, plan_sharp_rail_capture, sharp_rail_needs_realloc,
};
use crate::{BackdropBlurStyle, SdrSurfaceColor, TargetRetention, ViewportPresenter, WgpuRasterizer};
use layer_core::authored::*;
use layer_core::Affine;
use layer_render::{FramePacket, ViewState};
use std::sync::Arc;

const SC: f32 = 40.0 / 36.0;

fn validate_wgsl(label: &str, source: &str) -> naga::Module {
    let module = naga::front::wgsl::parse_str(source)
        .unwrap_or_else(|e| panic!("{label}: WGSL parse failed: {}", e.emit_to_string(source)));
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    validator
        .validate(&module)
        .unwrap_or_else(|e| panic!("{label}: WGSL validation failed: {e:?}"));
    module
}

#[test]
fn rail_glass_cpu_wgsl_validates_in_naga_for_all_output_formats() {
    let configs = [
        ("rgba8_srgb_view", wgpu::TextureFormat::Rgba8Unorm, SdrSurfaceColor::Srgb),
        ("rgba8_srgb_attach", wgpu::TextureFormat::Rgba8UnormSrgb, SdrSurfaceColor::Srgb),
        ("bgra8_p3", wgpu::TextureFormat::Bgra8Unorm, SdrSurfaceColor::DisplayP3),
        ("rgba16_pq", wgpu::TextureFormat::Rgba16Float, SdrSurfaceColor::Bt2100Pq),
        ("rgba16_scrgb", wgpu::TextureFormat::Rgba16Float, SdrSurfaceColor::WindowsScrgb),
    ];
    for (label, format, color) in configs {
        let src = shader_source(format, color);
        let module = validate_wgsl(label, &src);
        let entry_names: Vec<&str> = module.entry_points.iter().map(|e| e.name.as_str()).collect();
        assert!(entry_names.contains(&"rail_glass_vertex"), "{label}: missing rail_glass_vertex");
        assert!(entry_names.contains(&"rail_shadow_fragment"), "{label}: missing rail_shadow_fragment");
        assert!(entry_names.contains(&"rail_glass_fragment"), "{label}: missing rail_glass_fragment");
    }
    let _ = validate_wgsl("present_transition", crate::present_transition::SHADER);
    let _ = validate_wgsl("v3_reference_oracle", &v3_reference_wgsl());
    let present_src = format!(
        "const PAPER:bool=false;\nconst PLAIN:bool=false;\nconst VIEW_8BIT:bool=true;\nconst VIEW_SRGB_ATTACHMENT:bool=false;\nconst VIEW_FLOAT16:bool=false;\nconst VIEW_WHITE_SCALE:f32=1.;\nconst VIEW_PQ:bool=false;\nconst VIEW_EXTENDED_SRGB:bool=false;\nconst SCREEN_SAMPLE_STRIDE:u32={}u;\nconst CANVAS_SPACE:u32=0u;\nconst VIEW_SRGB:bool=true;\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
        crate::present_screen::SAMPLE_STRIDE,
        crate::view_color::matrix_shader("view_bt2020", layer_core::color::hdr::srgb_to_bt2020()),
        crate::view_color::shader(layer_core::color::RgbSpace::Srgb, layer_core::color::RgbSpace::Srgb),
        concat!(include_str!("sdr_color.wgsl"), "\n", include_str!("dither.wgsl")),
        crate::view_color::hdr_shader(layer_core::color::RgbSpace::Srgb, layer_core::color::RgbSpace::Srgb),
        concat!(include_str!("float_number.wgsl"), "\n", include_str!("guide_luminance.wgsl"), "\n", include_str!("hdr_view.wgsl")),
        concat!(include_str!("tetrahedron.wgsl"), "\n", include_str!("proof_view.wgsl")),
        [
            crate::pipeline_device::float_sampling_wgsl(true),
            include_str!("area_sample.wgsl"),
            include_str!("mapped_sample.wgsl"),
            include_str!("paper_shade.wgsl"),
            crate::selection_clip::addressing_wgsl(),
            include_str!("present.wgsl"),
        ]
        .join("\n")
        .replace("resample.", "camera.mapped."),
        crate::view_color::checker_shader(),
        include_str!("present_screen.wgsl"),
    );
    let _ = validate_wgsl("present", &present_src);
}

#[test]
fn rail_glass_cpu_thumb_shape_uniform_matches_shared_definition() {
    let shape = layer_render::BRUSH_THUMB_SHAPE;
    let [hx, hy] = shape.half_extents();
    assert_eq!(
        rail_thumb_shape_uniform(),
        [hx, hy, shape.corner_radius, shape.exponent],
    );
    let region = BackdropRegion::rail([0.0, 200.0, 80.0, 400.0], 20.0, [206.0, 386.0], 296.0, SC, 2.0, true);
    let groups = compute_rail_groups(&[region], [780, 1688], 0);
    let uniforms = build_rail_uniforms(&groups, [780, 1688], 0, PixelRect::new(0, 0, 80, 400), [80, 400], [195, 422]);
    assert_eq!(uniforms.len(), 1);
    assert_eq!(uniforms[0].thumb_shape, rail_thumb_shape_uniform());
    let eval_e = |x: f32, y: f32| ((x.abs() / hx).powf(shape.exponent) + (y.abs() / hy).powf(shape.exponent)).powf(1.0 / shape.exponent);
    assert!(eval_e(12.0, 3.5) < 1.0);
    assert!(eval_e(13.0, 3.75) > 1.0);
    assert!(eval_e(12.0, 5.5) > 1.0);
    assert!(eval_e(13.0, 4.5) > 1.0);
}

#[test]
fn rail_glass_cpu_explicit_clip_shape_preserves_non_negative_radii_and_rotation() {
    let r0 = BackdropRegion::rail([0.0, 100.0, 80.0, 300.0], 20.0, [106.0, 286.0], 196.0, SC, 2.0, true)
        .with_clip([0.0, 100.0, 80.0, 300.0], [0.0; 4])
        .with_clip_shape(BackdropRegion::CLIP_SUPERELLIPSE);
    let r1 = BackdropRegion::rail([0.0, 420.0, 80.0, 300.0], 20.0, [426.0, 606.0], 516.0, SC, 2.0, false)
        .with_clip([0.0, 420.0, 80.0, 300.0], [12.0; 4]);
    let groups = compute_rail_groups(&[r0, r1], [780, 1688], 0);
    let uniforms = build_rail_uniforms(&groups, [780, 1688], 0, PixelRect::new(0, 100, 80, 620), [80, 620], [195, 422]);
    assert_eq!(uniforms.len(), 1);
    assert_eq!(uniforms[0].clip_shapes, [BackdropRegion::CLIP_SUPERELLIPSE, BackdropRegion::CLIP_SQUIRCLE, 0, 0]);
    assert_eq!(uniforms[0].clip_radii0, [0.0; 4]);
    assert_eq!(uniforms[0].clip_radii1, [12.0; 4]);
    let tri = BackdropRegion::triangle([10.0, 10.0, 50.0, 10.0, 30.0, 40.0], 6)
        .with_clip([0.0, 0.0, 100.0, 100.0], [8.0; 4])
        .with_clip_shape(BackdropRegion::CLIP_SUPERELLIPSE)
        .rotated(1, [400.0, 400.0]);
    assert_eq!(tri.clip_shape[0], BackdropRegion::CLIP_SUPERELLIPSE);
    assert_eq!(tri.clip_radii, [8.0; 4]);
}

#[test]
fn rail_glass_cpu_region_rotation_and_midpoint_quad_split() {
    let logical = [780u32, 1688u32];
    let scale = 2.0f32;
    let vp_w_dp = logical[0] as f32 / scale;
    let vp_h_dp = logical[1] as f32 / scale;
    let top0 = (vp_h_dp - 396.0) * 0.5;
    let top1 = top0 + 204.0;
    let make_rail = |cx_dp: f32, top_dp: f32, fill: f32, tapered: bool| {
        let ty0 = top_dp + 6.0 * SC;
        let ty1 = top_dp + 192.0 - 6.0 * SC;
        let thumb_y = ty1 - (ty1 - ty0) * fill;
        let half_w = 14.0 * SC + 20.4;
        let cap_y = 6.0 * SC + 20.4;
        let x0 = ((cx_dp - half_w) * scale - 1.0).clamp(0.0, logical[0] as f32);
        let x1 = ((cx_dp + half_w) * scale + 1.0).clamp(0.0, logical[0] as f32);
        let y0 = ((ty0 - cap_y) * scale - 1.0).clamp(0.0, logical[1] as f32);
        let y1 = ((ty1 + cap_y) * scale + 1.0).clamp(0.0, logical[1] as f32);
        BackdropRegion::rail([x0, y0, x1 - x0, y1 - y0], cx_dp, [ty0, ty1], thumb_y, SC, scale, tapered)
    };

    for cx_dp in [0.0, 28.0, vp_w_dp, vp_w_dp - 28.0] {
        let pair = [
            make_rail(cx_dp, top0, 0.7, true),
            make_rail(cx_dp, top1, 0.3, false),
        ];
        assert!(pair[0].is_rail() && pair[1].is_rail());
        let expected_mid_y = ((top0 + 192.0 + top1) * 0.5 * scale).round();
        for turns in 0..4u32 {
            let groups = compute_rail_groups(&pair, logical, turns);
            assert_eq!(groups.len(), 1, "cx={cx_dp} turns={turns}");
            let quads = &groups[0].quads;
            assert_eq!(quads.len(), 2, "cx={cx_dp} turns={turns}");
            assert_eq!(quads[0].0.radii, pair[0].radii);
            assert_eq!(quads[1].0.radii, pair[1].radii);
            let q0 = quads[0].1;
            let q1 = quads[1].1;
            let overlap_x = (q0[0] + q0[2]).min(q1[0] + q1[2]) - q0[0].max(q1[0]);
            let overlap_y = (q0[1] + q0[3]).min(q1[1] + q1[3]) - q0[1].max(q1[1]);
            assert!(
                overlap_x <= 0.0 || overlap_y <= 0.0,
                "cx={cx_dp} turns={turns}: paired quads overlapped ({q0:?} vs {q1:?})"
            );
            if turns == 0 {
                assert_eq!(q0[1] + q0[3], expected_mid_y);
                assert_eq!(q1[1], expected_mid_y);
            }
            assert_eq!(rail_strip_margin_dp(RAIL_REFRACTION_MAX_PULL_DP), 1.0);
            let extent = if turns.is_multiple_of(2) { logical } else { [logical[1], logical[0]] };
            let (strip, strip_scale) =
                compute_rail_strip_rect(&groups, logical, extent, turns, RAIL_REFRACTION_MAX_PULL_DP)
                    .expect("rail strip rect");
            assert!((strip_scale - scale).abs() < 1e-5);
            let rot_expected = |margin_dp: f32| -> PixelRect {
                let mut expected = PixelRect::EMPTY;
                let size = logical.map(|v| v as f32);
                for r in &pair {
                    let [cx, ty0, ty1, thumb_y] = r.radii;
                    let x0 = ((cx - 14.0 * SC - margin_dp) * scale).clamp(0., size[0]);
                    let y0 = ((ty0.min(thumb_y) - 6.0 * SC - margin_dp) * scale).clamp(0., size[1]);
                    let x1 = ((cx + 14.0 * SC + margin_dp) * scale).clamp(0., size[0]);
                    let y1 = ((ty1.max(thumb_y) + 6.0 * SC + margin_dp) * scale).clamp(0., size[1]);
                    let [rx, ry, rw, rh] = match turns {
                        1 => [size[1] - y1, x0, y1 - y0, x1 - x0],
                        2 => [size[0] - x1, size[1] - y1, x1 - x0, y1 - y0],
                        3 => [y0, size[0] - x1, y1 - y0, x1 - x0],
                        _ => [x0, y0, x1 - x0, y1 - y0],
                    };
                    let rect = PixelRect::new(
                        (rx.floor().max(0.) as u32).min(extent[0]),
                        (ry.floor().max(0.) as u32).min(extent[1]),
                        ((rx + rw).ceil().max(0.) as u32).min(extent[0]),
                        ((ry + rh).ceil().max(0.) as u32).min(extent[1]),
                    );
                    expected = expected.union(rect);
                }
                expected
            };
            let base_expected = rot_expected(rail_strip_margin_dp(RAIL_REFRACTION_MAX_PULL_DP));
            assert_eq!(
                strip.intersect(base_expected),
                base_expected,
                "cx={cx_dp} turns={turns}: strip {strip:?} must cover outline + margin {base_expected:?}"
            );
            let wider_pull = 45.0;
            let wider_margin = rail_strip_margin_dp(wider_pull);
            assert!(wider_margin > 20.4);
            let (wider_strip, _) =
                compute_rail_strip_rect(&groups, logical, extent, turns, wider_pull).expect("wider strip");
            let wider_expected = rot_expected(wider_margin);
            assert_eq!(wider_strip.intersect(wider_expected), wider_expected);
            assert!(wider_strip.area() > strip.area());
        }
    }

    let land_extent = [1688u32, 780u32];
    let land_vp = [land_extent[0] as f32 / scale, land_extent[1] as f32 / scale];
    for swapped in [false, true] {
        let (rails, _) = landscape_phone_rails(land_extent, scale, swapped, [0.65, 0.35]);
        for (i, rail) in rails.iter().enumerate() {
            let [_, ty0, ty1, _] = rail.radii;
            let sc = rail.shape[2];
            assert!(
                ty0 - 6.0 * sc > 0.0 && ty1 + 6.0 * sc < land_vp[1],
                "swapped={swapped} rail {i}: [{ty0}, {ty1}] must lie strictly inside [0, {}]",
                land_vp[1]
            );
        }
        let groups = compute_rail_groups(&rails, land_extent, 0);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].quads.len(), 2);
    }
}

#[test]
fn rail_glass_cpu_landscape_side_by_side_and_portrait_stacked_cover_whole_rails() {
    let half_across = layer_render::BRUSH_THUMB_SHAPE.across * 0.5;
    let half_along = layer_render::BRUSH_THUMB_SHAPE.along * 0.5;
    let rot_bounds = |[x0, y0, x1, y1]: [f32; 4], turns: u32, [w, h]: [f32; 2]| -> [f32; 4] {
        match turns % 4 {
            1 => [h - y1, x0, h - y0, x1],
            2 => [w - x1, h - y1, w - x0, h - y0],
            3 => [y0, w - x1, y1, w - x0],
            _ => [x0, y0, x1, y1],
        }
    };
    let check_pair = |label: &str, pair: [BackdropRegion; 2], logical: [u32; 2], expect_vertical_split: bool| {
        let size = logical.map(|v| v as f32);
        for turns in 0..4u32 {
            let groups = compute_rail_groups(&pair, logical, turns);
            assert_eq!(groups.len(), 1, "{label} turns={turns}");
            let quads = &groups[0].quads;
            assert_eq!(quads.len(), 2, "{label} turns={turns}");
            let [q0, q1] = [quads[0].1, quads[1].1];
            let overlap_x = (q0[0] + q0[2]).min(q1[0] + q1[2]) - q0[0].max(q1[0]);
            let overlap_y = (q0[1] + q0[3]).min(q1[1] + q1[3]) - q0[1].max(q1[1]);
            assert!(
                overlap_x <= 0.0 || overlap_y <= 0.0,
                "{label} turns={turns}: paired quads overlap ({q0:?} vs {q1:?})"
            );
            if turns == 0 {
                if expect_vertical_split {
                    let left_right = pair[0].radii[0] + half_across * pair[0].shape[2];
                    let right_left = pair[1].radii[0] - half_across * pair[1].shape[2];
                    let expected_mid_x = (0.5 * (left_right + right_left) * pair[0].shape[3]).round().clamp(0.0, size[0]);
                    assert_eq!(q0[0] + q0[2], expected_mid_x, "{label}: left quad right edge must split at mid_x");
                    assert_eq!(q1[0], expected_mid_x, "{label}: right quad left edge must split at mid_x");
                } else {
                    let top_bot = pair[0].radii[2].max(pair[0].radii[3]) + half_along * pair[0].shape[2];
                    let bot_top = pair[1].radii[1].min(pair[1].radii[3]) - half_along * pair[1].shape[2];
                    let expected_mid_y = (0.5 * (top_bot + bot_top) * pair[0].shape[3]).round().clamp(0.0, size[1]);
                    assert_eq!(q0[1] + q0[3], expected_mid_y, "{label}: top quad bottom edge must split at mid_y");
                    assert_eq!(q1[1], expected_mid_y, "{label}: bottom quad top edge must split at mid_y");
                }
            }
            for (i, (rail, (_, quad))) in pair.iter().zip(quads.iter()).enumerate() {
                let [cx, ty0, ty1, thumb_y] = rail.radii;
                let sc = rail.shape[2];
                let px_per_dp = rail.shape[3];
                let body = [
                    ((cx - half_across * sc) * px_per_dp).clamp(0.0, size[0]),
                    ((ty0.min(thumb_y) - half_along * sc) * px_per_dp).clamp(0.0, size[1]),
                    ((cx + half_across * sc) * px_per_dp).clamp(0.0, size[0]),
                    ((ty1.max(thumb_y) + half_along * sc) * px_per_dp).clamp(0.0, size[1]),
                ];
                let [bx0, by0, bx1, by1] = rot_bounds(body, turns, size);
                assert!(
                    quad[0] <= bx0 + 1e-3 && quad[1] <= by0 + 1e-3
                        && quad[0] + quad[2] >= bx1 - 1e-3 && quad[1] + quad[3] >= by1 - 1e-3,
                    "{label} turns={turns} rail {i}: quad {quad:?} clipped rail+thumb bounds [{bx0}, {by0}, {bx1}, {by1}]"
                );
            }
        }
    };

    for (vp, scale) in [([844.0f32, 390.0], 1.0f32), ([844.0, 390.0], 2.6), ([915.0, 412.0], 2.6), ([786.0, 331.0], 2.6)] {
        let extent = [(vp[0] * scale).round() as u32, (vp[1] * scale).round() as u32];
        for swapped in [false, true] {
            for fills in [[0.25f32, 0.70], [0.0, 1.0], [1.0, 0.0]] {
                let (mut rails, _) = landscape_phone_rails(extent, scale, swapped, fills);
                let label = format!("landscape {vp:?}@{scale} swapped={swapped} fills={fills:?}");
                check_pair(&label, rails, extent, true);
                rails[0].shape[2] = 1.25;
                let drag_label = format!("landscape-drag {vp:?}@{scale} swapped={swapped} fills={fills:?}");
                check_pair(&drag_label, rails, extent, true);
            }
        }
    }

    for (vp, scale) in [([390.0f32, 844.0], 1.0f32), ([390.0, 844.0], 2.6), ([412.0, 915.0], 2.6)] {
        let extent = [(vp[0] * scale).round() as u32, (vp[1] * scale).round() as u32];
        let dock = layer_ui::DockLayout::default();
        for swapped in [false, true] {
            let layout = layer_ui::PhoneLayout::resolve(
                &dock,
                layer_ui::WorkspacePreset::Painter,
                vp,
                [0.0; 4],
                [0.0; 4],
                [0.0; 4],
                [0.0; 2],
                [0; 2],
                swapped,
                false,
            )
            .expect("portrait phone layout");
            let build = |i: usize, fill: f32| {
                let rect = layout.slider_rect(i);
                let sc = layer_ui::toolbar_slider_scale(rect.width);
                let hit = layer_ui::PhoneLayout::edge_slider_hit_geometry(rect, rect, fill);
                let tr = hit.travel_rect;
                let cx = tr.x + tr.width * 0.5;
                let (ty0, ty1) = (tr.y, tr.y + tr.height);
                let half_w = half_across * sc + 20.4;
                let cap_y = half_along * sc + 20.4;
                let x0 = ((cx - half_w) * scale - 1.0).clamp(0.0, extent[0] as f32);
                let x1 = ((cx + half_w) * scale + 1.0).clamp(0.0, extent[0] as f32);
                let y0 = ((ty0.min(hit.thumb_center_y) - cap_y) * scale - 1.0).clamp(0.0, extent[1] as f32);
                let y1 = ((ty1.max(hit.thumb_center_y) + cap_y) * scale + 1.0).clamp(0.0, extent[1] as f32);
                BackdropRegion::rail([x0, y0, x1 - x0, y1 - y0], cx, [ty0, ty1], hit.thumb_center_y, sc, scale, i == 0)
            };
            for fills in [[0.25f32, 0.70], [0.0, 1.0], [1.0, 0.0]] {
                let rails = [build(0, fills[0]), build(1, fills[1])];
                let label = format!("portrait {vp:?}@{scale} swapped={swapped} fills={fills:?}");
                check_pair(&label, rails, extent, false);
            }
        }
    }
}

#[test]
fn rail_glass_cpu_sharp_strip_capture_plan_caching_and_pop_envelope() {
    let extent = [780, 1688];
    let scale = 2.0f32;
    let docked_left = PixelRect::new(0, 400, 74, 1300);
    let pop_step_1 = PixelRect::new(0, 400, 86, 1300);
    let pop_full = PixelRect::new(0, 400, 130, 1300);

    let first = plan_sharp_rail_capture(None, PixelRect::EMPTY, false, None, docked_left, scale, extent, 0);
    let SharpRailPlan::Full { strip: s0, bucket: b0 } = first else { panic!("expected Full") };
    assert_eq!(s0, docked_left);
    assert_eq!(b0[0] % 64, 0);
    assert_eq!(b0[1] % 64, 0);

    let idle = plan_sharp_rail_capture(Some(s0), docked_left, true, Some(&[]), docked_left, scale, extent, 0);
    assert_eq!(idle, SharpRailPlan::Reuse);

    let far_paint = PixelRect::new(400, 500, 460, 560);
    let away = plan_sharp_rail_capture(Some(s0), docked_left, true, Some(&[far_paint]), docked_left, scale, extent, 0);
    assert_eq!(away, SharpRailPlan::Reuse);

    let under_paint = PixelRect::new(20, 600, 120, 680);
    let under = plan_sharp_rail_capture(Some(s0), docked_left, true, Some(&[under_paint]), docked_left, scale, extent, 0);
    assert_eq!(
        under,
        SharpRailPlan::Partial {
            strip: s0,
            hits: vec![PixelRect::new(20, 600, 74, 680)],
        }
    );

    let pop_start = plan_sharp_rail_capture(Some(s0), docked_left, true, Some(&[]), pop_step_1, scale, extent, 0);
    let SharpRailPlan::Full { strip: pop_env, .. } = pop_start else { panic!("expected pop envelope Full") };
    assert!(pop_env.intersect(pop_full) == pop_full, "pop envelope {pop_env:?} must cover full popped {pop_full:?}");
    assert!(pop_env.intersect(docked_left) == docked_left);

    let pop_mid = plan_sharp_rail_capture(Some(pop_env), pop_step_1, true, Some(&[]), pop_full, scale, extent, 0);
    assert_eq!(pop_mid, SharpRailPlan::Reuse);
    let dock_back = plan_sharp_rail_capture(Some(pop_env), pop_full, true, Some(&[]), docked_left, scale, extent, 0);
    assert_eq!(dock_back, SharpRailPlan::Reuse);

    let pan = plan_sharp_rail_capture(Some(pop_env), docked_left, false, None, docked_left, scale, extent, 0);
    assert_eq!(pan, SharpRailPlan::Full { strip: docked_left, bucket: b0 });

    let docked_right = PixelRect::new(706, 400, 780, 1300);
    let right_step = PixelRect::new(694, 400, 780, 1300);
    let right_full = PixelRect::new(650, 400, 780, 1300);
    let right_pop = plan_sharp_rail_capture(Some(docked_right), docked_right, true, Some(&[]), right_step, scale, extent, 0);
    let SharpRailPlan::Full { strip: r_env, .. } = right_pop else { panic!("expected right pop envelope") };
    assert!(r_env.intersect(right_full) == right_full, "right pop envelope {r_env:?} must cover {right_full:?}");
    assert!(r_env.intersect(docked_right) == docked_right);
}

#[test]
fn rail_glass_cpu_blocker1_hidden_edit_never_reuses_stale_strip() {
    let extent = [1600u32, 720u32];
    let scale = 2.0f32;
    let right_strip = PixelRect::new(1469, 20, 1600, 700);
    let dab = PixelRect::new(1540, 190, 1548, 198);
    let mut tracker = SharpRailTracker::default();

    let (init, _) = tracker.plan_visible(false, None, right_strip, scale, extent, 0);
    assert!(matches!(init, SharpRailPlan::Full { .. }));

    let (visible_dab, _) = tracker.plan_visible(true, Some(&[dab]), right_strip, scale, extent, 0);
    assert_eq!(visible_dab, SharpRailPlan::Partial { strip: right_strip, hits: vec![dab] });

    let evicted = tracker.on_hidden(true, Some(&[dab]));
    assert!(!evicted);

    let (restored, _) = tracker.plan_visible(true, Some(&[]), right_strip, scale, extent, 0);
    assert!(
        !matches!(restored, SharpRailPlan::Reuse),
        "restoring rails after hidden dab must not return Reuse, got {restored:?}"
    );
}

#[test]
fn rail_glass_cpu_blocker2_swap_sides_stays_strip_sized_and_shrinks_attachment() {
    let extent = [1600u32, 720u32];
    let scale = 2.0f32;
    let right_strip = PixelRect::new(1469, 20, 1600, 700);
    let left_strip = PixelRect::new(0, 20, 131, 700);
    let center_dab = PixelRect::new(798, 358, 803, 363);
    let mut tracker = SharpRailTracker::default();

    let (init, _) = tracker.plan_visible(false, None, right_strip, scale, extent, 0);
    assert!(matches!(init, SharpRailPlan::Full { .. }));
    assert!(!tracker.on_hidden(true, Some(&[])));
    assert!(!tracker.on_hidden(true, Some(&[])));

    let (swapped, _) = tracker.plan_visible(true, Some(&[]), left_strip, scale, extent, 0);
    let SharpRailPlan::Full { strip, bucket } = swapped else {
        panic!("expected Full capture on swapped edge, got {swapped:?}");
    };
    assert!(
        strip.width() <= 280,
        "swap sides must not union right and left strips across canvas: got {}x{}",
        strip.width(),
        strip.height()
    );
    assert!(bucket[0] <= 320, "swapped bucket width must match rail strip, got {bucket:?}");

    let (after_center_dab, _) = tracker.plan_visible(true, Some(&[center_dab]), left_strip, scale, extent, 0);
    assert_eq!(
        after_center_dab,
        SharpRailPlan::Reuse,
        "5x5 dab at screen centre must not trigger sharp rail pass"
    );

    assert!(
        sharp_rail_needs_realloc([1600, 704], [192, 704]),
        "oversized 1600x704 sharp rail attachment must shrink to current need [192, 704]"
    );
}

#[test]
fn rail_glass_cpu_blocker3_pan_and_pinch_preserve_non_rail_blur_reuse() {
    let extent = [780u32, 1688u32];
    let scale = 2.0f32;
    let reach = BackdropBlurStyle::default().reach();
    let top_bar = PixelRect::new(16, 16, 764, 128);
    let bottom_bar = PixelRect::new(16, 1520, 764, 1672);
    let non_rails = [top_bar, bottom_bar];
    let rail_strip = PixelRect::new(660, 420, 780, 1268);
    let rails = [rail_strip];

    let run_seq = |transforms: &[Affine], with_rails: bool| -> (Vec<bool>, Vec<u64>) {
        let mut planner = BlurPlanner::new();
        let mut rail_blur = RailBlurState::default();
        let rail_slice: &[PixelRect] = if with_rails { &rails } else { &[] };
        let _ = planner.plan(extent, reach, transforms[0], false, false, false, false, false, None, &non_rails);
        let _ = plan_rail_blur(&mut rail_blur, false, extent, reach, transforms[0], None, rail_slice);
        let mut reused = Vec::new();
        let mut work_pixels = Vec::new();
        for &doc in &transforms[1..] {
            let p = planner.plan(extent, reach, doc, true, false, false, false, false, None, &non_rails);
            let rw = plan_rail_blur(&mut rail_blur, with_rails, extent, reach, doc, None, rail_slice);
            if with_rails {
                assert!(!rw.is_empty(), "moving frame must recompute fresh rail blur");
            }
            reused.push(p.reprojected);
            work_pixels.push(p.work.iter().map(|r| r.area()).sum());
        }
        (reused, work_pixels)
    };

    let pan: Vec<Affine> = (0..=8).map(|i| Affine([1.0, 0.0, 0.0, 1.0, i as f32 * scale, 0.0])).collect();
    let (main_pan_reused, _) = run_seq(&pan, false);
    let (rails_pan_reused, rails_pan_work) = run_seq(&pan, true);
    assert_eq!(main_pan_reused.iter().filter(|&&r| r).count(), 6, "main baseline reprojects 3 of 4 pan moves: {main_pan_reused:?}");
    assert_eq!(
        rails_pan_reused, main_pan_reused,
        "pan with rails must preserve exact main non-rail reuse decisions: rails={rails_pan_reused:?} main={main_pan_reused:?}"
    );
    for (i, (&reused, &px)) in rails_pan_reused.iter().zip(&rails_pan_work).enumerate() {
        if reused {
            assert_eq!(px, 0, "pan move {i} reprojected frame must schedule 0 blur work pixels, got {px}");
        }
    }

    let cx = extent[0] as f32 * 0.5;
    let cy = extent[1] as f32 * 0.5;
    let pinch: Vec<Affine> = (0..=8)
        .map(|i| {
            let z = 1.01f32.powi(i);
            Affine([z, 0.0, 0.0, z, cx * (1.0 - z), cy * (1.0 - z)])
        })
        .collect();
    let (main_pinch_reused, _) = run_seq(&pinch, false);
    let (rails_pinch_reused, rails_pinch_work) = run_seq(&pinch, true);
    assert_eq!(main_pinch_reused.iter().filter(|&&r| r).count(), 6, "main baseline reprojects 3 of 4 pinch moves: {main_pinch_reused:?}");
    assert_eq!(
        rails_pinch_reused, main_pinch_reused,
        "pinch with rails must preserve exact main non-rail reuse decisions: rails={rails_pinch_reused:?} main={main_pinch_reused:?}"
    );
    for (i, (&reused, &px)) in rails_pinch_reused.iter().zip(&rails_pinch_work).enumerate() {
        if reused {
            assert_eq!(px, 0, "pinch move {i} reprojected frame must schedule 0 blur work pixels, got {px}");
        }
    }
}

fn bounds_to_pixel_rect(b: layer_ui::Bounds, scale: f32, extent: [u32; 2]) -> PixelRect {
    let x0 = ((b.x * scale).floor().max(0.0) as u32).min(extent[0]);
    let y0 = ((b.y * scale).floor().max(0.0) as u32).min(extent[1]);
    let x1 = (((b.x + b.width) * scale).ceil().max(0.0) as u32).min(extent[0]);
    let y1 = (((b.y + b.height) * scale).ceil().max(0.0) as u32).min(extent[1]);
    PixelRect::new(x0, y0, x1, y1)
}

fn phone_rail_blur_bounds(layout: &layer_ui::PhoneLayout, scale: f32, extent: [u32; 2]) -> Vec<PixelRect> {
    phone_rail_blur_bounds_for(layout, [false, false], scale, extent)
}

fn phone_rail_blur_bounds_for(
    layout: &layer_ui::PhoneLayout,
    revealed: [bool; 2],
    scale: f32,
    extent: [u32; 2],
) -> Vec<PixelRect> {
    let adapt_pad = (8.0 * scale).ceil() as u32 + 2;
    [0usize, 1]
        .into_iter()
        .map(|i| {
            let rect = if revealed[i] { layout.slider_active_rect(i) } else { layout.slider_rect(i) };
            let sc = layer_ui::toolbar_slider_scale(rect.width);
            let hit = layer_ui::PhoneLayout::edge_slider_hit_geometry(rect, rect, 0.5);
            let tr = hit.travel_rect;
            let cx = tr.x + tr.width * 0.5;
            let half_w = 14.0 * sc + 20.4;
            let cap_y = 6.0 * sc + 20.4;
            let x0 = (((cx - half_w) * scale - 1.0).floor().max(0.0) as u32).min(extent[0]);
            let y0 = (((tr.y - cap_y) * scale - 1.0).floor().max(0.0) as u32).min(extent[1]);
            let x1 = (((cx + half_w) * scale + 1.0).ceil().max(0.0) as u32).min(extent[0]);
            let y1 = (((tr.y + tr.height + cap_y) * scale + 1.0).ceil().max(0.0) as u32).min(extent[1]);
            PixelRect::new(x0, y0, x1, y1).expand(adapt_pad, extent)
        })
        .collect()
}

#[test]
fn rail_glass_cpu_blocker2b_gtk_landscape_caption_overlap_preserves_blur_reuse() {
    let vp = [844.0f32, 390.0];
    let dock = layer_ui::DockLayout::default();
    let layout = layer_ui::PhoneLayout::resolve(
        &dock,
        layer_ui::WorkspacePreset::Painter,
        vp,
        [0.0; 4],
        [0.0; 4],
        [0.0; 4],
        [0.0, 114.0],
        [0, 3],
        false,
        false,
    )
    .expect("gtk landscape phone layout");
    let caption = layout.window_pills[1].expect("right caption pill");
    let reach = BackdropBlurStyle::default().reach();

    for scale in [1.0f32, 2.0] {
        let extent = [(vp[0] * scale) as u32, (vp[1] * scale) as u32];
        let bottom_bar = bounds_to_pixel_rect(
            layer_ui::Bounds { x: 120.0, y: vp[1] - 60.0, width: vp[0] - 240.0, height: 48.0 },
            scale,
            extent,
        );
        let non_rails = [
            bounds_to_pixel_rect(layout.grid, scale, extent),
            bounds_to_pixel_rect(caption, scale, extent),
            bottom_bar,
        ];
        let rails = phone_rail_blur_bounds(&layout, scale, extent);

        let run_seq = |transforms: &[Affine], with_rails: bool| -> (Vec<bool>, Vec<u64>) {
            let mut planner = BlurPlanner::new();
            let mut rail_blur = RailBlurState::default();
            let rail_slice: &[PixelRect] = if with_rails { &rails } else { &[] };
            let _ = planner.plan(extent, reach, transforms[0], false, false, false, false, false, None, &non_rails);
            let _ = plan_rail_blur(&mut rail_blur, false, extent, reach, transforms[0], None, rail_slice);
            let mut reused = Vec::new();
            let mut work_px = Vec::new();
            for &doc in &transforms[1..] {
                let p = planner.plan(extent, reach, doc, true, false, false, false, false, None, &non_rails);
                let _ = plan_rail_blur(&mut rail_blur, with_rails, extent, reach, doc, None, rail_slice);
                reused.push(p.reprojected);
                work_px.push(p.work.iter().map(|r| r.area()).sum());
            }
            (reused, work_px)
        };

        let pan: Vec<Affine> = (0..=8).map(|i| Affine([1.0, 0.0, 0.0, 1.0, i as f32, 0.0])).collect();
        let (main_pan, _) = run_seq(&pan, false);
        let (rails_pan, pan_work) = run_seq(&pan, true);
        assert_eq!(main_pan.iter().filter(|&&r| r).count(), 6, "scale={scale} main pan baseline");
        assert_eq!(
            rails_pan, main_pan,
            "GTK 844x390 scale={scale} pan: rail overlap with right caption must not veto reuse: rails={rails_pan:?} main={main_pan:?} work={pan_work:?}"
        );

        let cx = extent[0] as f32 * 0.5;
        let cy = extent[1] as f32 * 0.5;
        let zoom: Vec<Affine> = (0..=8)
            .map(|i| {
                let z = 1.01f32.powi(i);
                Affine([z, 0.0, 0.0, z, cx * (1.0 - z), cy * (1.0 - z)])
            })
            .collect();
        let (main_zoom, _) = run_seq(&zoom, false);
        let (rails_zoom, zoom_work) = run_seq(&zoom, true);
        assert_eq!(main_zoom.iter().filter(|&&r| r).count(), 6, "scale={scale} main zoom baseline");
        assert_eq!(
            rails_zoom, main_zoom,
            "GTK 844x390 scale={scale} zoom: rail overlap with right caption must not veto reuse: rails={rails_zoom:?} main={main_zoom:?} work={zoom_work:?}"
        );
    }
}

#[test]
fn rail_glass_cpu_blocker2b_android_320x568_zoom_preserves_blur_reuse() {
    let vp = [320.0f32, 568.0];
    let scale = 2.0f32;
    let extent = [640u32, 1136u32];
    let dock = layer_ui::DockLayout::default();
    let layout = layer_ui::PhoneLayout::resolve(
        &dock,
        layer_ui::WorkspacePreset::Painter,
        vp,
        [0.0; 4],
        [0.0; 4],
        [0.0; 4],
        [0.0; 2],
        [0; 2],
        false,
        false,
    )
    .expect("android 320x568 phone layout");
    let reach = BackdropBlurStyle::default().reach();
    let bottom_bar = bounds_to_pixel_rect(
        layer_ui::Bounds { x: 12.0, y: vp[1] - 64.0, width: vp[0] - 24.0, height: 52.0 },
        scale,
        extent,
    );
    let non_rails = [bounds_to_pixel_rect(layout.grid, scale, extent), bottom_bar];
    let rails = phone_rail_blur_bounds(&layout, scale, extent);

    let cx = extent[0] as f32 * 0.5;
    let cy = extent[1] as f32 * 0.5;
    let zoom: Vec<Affine> = (0..=8)
        .map(|i| {
            let z = 1.01f32.powi(i);
            Affine([z, 0.0, 0.0, z, cx * (1.0 - z), cy * (1.0 - z)])
        })
        .collect();

    let run = |with_rails: bool| -> Vec<bool> {
        let mut planner = BlurPlanner::new();
        let mut rail_blur = RailBlurState::default();
        let rail_slice: &[PixelRect] = if with_rails { &rails } else { &[] };
        let _ = planner.plan(extent, reach, zoom[0], false, false, false, false, false, None, &non_rails);
        let _ = plan_rail_blur(&mut rail_blur, false, extent, reach, zoom[0], None, rail_slice);
        zoom[1..]
            .iter()
            .map(|&doc| {
                let _ = plan_rail_blur(&mut rail_blur, with_rails, extent, reach, doc, None, rail_slice);
                planner.plan(extent, reach, doc, true, false, false, false, false, None, &non_rails).reprojected
            })
            .collect()
    };
    let main_reused = run(false);
    let rails_reused = run(true);
    assert_eq!(main_reused.iter().filter(|&&r| r).count(), 6, "320x568 main zoom baseline");
    assert_eq!(
        rails_reused, main_reused,
        "Android 320x568 2x zoom: rail must not veto non-rail reuse: rails={rails_reused:?} main={main_reused:?}"
    );
}

#[test]
fn rail_glass_cpu_blocker2c_pan_and_pinch_thumb_blur_never_reads_stale_columns() {
    let vp = [320.0f32, 568.0];
    let scale = 2.0f32;
    let extent = [640u32, 1136u32];
    let qw = extent[0].div_ceil(4) as usize;
    let qh = extent[1].div_ceil(4) as usize;
    let dock = layer_ui::DockLayout::default();
    let layout = layer_ui::PhoneLayout::resolve(
        &dock,
        layer_ui::WorkspacePreset::Painter,
        vp,
        [0.0; 4],
        [0.0; 4],
        [0.0; 4],
        [0.0; 2],
        [0; 2],
        false,
        false,
    )
    .expect("android 320x568 phone layout");
    let reach = BackdropBlurStyle::default().reach();
    let bottom_bar = bounds_to_pixel_rect(
        layer_ui::Bounds { x: 12.0, y: vp[1] - 64.0, width: vp[0] - 24.0, height: 52.0 },
        scale,
        extent,
    );
    let non_rails = [bounds_to_pixel_rect(layout.grid, scale, extent), bottom_bar];
    let rails = phone_rail_blur_bounds(&layout, scale, extent);

    let size_rect = layout.slider_rect(0);
    let sc = layer_ui::toolbar_slider_scale(size_rect.width);
    let fill = layer_ui::NumericControl::brush_size()
        .resolve(43.6, layer_ui::NumericOperation::Format)
        .expect("43.6 px size")
        .fill as f32;
    let hit = layer_ui::PhoneLayout::edge_slider_hit_geometry(size_rect, size_rect, fill);
    let thumb_c = [hit.travel_rect.x + hit.travel_rect.width * 0.5, hit.thumb_center_y];
    let p_dp = [609.5f32 / scale, 400.5f32 / scale];
    let hs = [14.0 * sc, 6.0 * sc];
    let [_, gx, gy] = layer_render::CAPY_CORNER_CURVE.superellipse_e_grad([p_dp[0] - thumb_c[0], p_dp[1] - thumb_c[1]], hs);
    let glen = gx.hypot(gy).max(1e-5);
    let n2 = [gx / glen, gy / glen];
    let samples_phys = [
        [p_dp[0] * scale, p_dp[1] * scale],
        [(p_dp[0] + n2[0] * 4.0) * scale, (p_dp[1] + n2[1] * 4.0) * scale],
    ];

    let cameras = [
        (Affine([1.0, 0.0, 0.0, 1.0, -320.0, -256.0]), false, None),
        (Affine([1.0, 0.0, 0.0, 1.0, -256.0, -256.0]), true, None),
        (Affine([1.0, 0.0, 0.0, 1.0, -128.0, -256.0]), true, None),
        (Affine([1.1, 0.0, 0.0, 1.1, -70.0, -340.0]), true, None),
        (Affine([1.1, 0.0, 0.0, 1.1, -70.0, -340.0]), false, Some(&[][..])),
    ];
    let sample_doc = |doc: Affine, sx: f32, sy: f32| -> f32 {
        let pt = doc.inverse().unwrap().map(layer_core::Point { x: sx, y: sy });
        if pt.x < 720.0 { 0.0 } else { 1.0 }
    };
    let interior = |work: PixelRect| -> PixelRect {
        PixelRect::new(
            if work.min_x() == 0 { 0 } else { work.min_x() + reach },
            if work.min_y() == 0 { 0 } else { work.min_y() + reach },
            if work.max_x() == extent[0] { extent[0] } else { work.max_x().saturating_sub(reach) },
            if work.max_y() == extent[1] { extent[1] } else { work.max_y().saturating_sub(reach) },
        )
    };
    let write_cache = |cache: &mut [f32], doc: Affine, work: &[PixelRect]| {
        for &w in work {
            let fin = interior(w);
            if fin.is_empty() {
                continue;
            }
            let r = fin.expand(4, extent);
            let x0 = (r.min_x() >> 2) as usize;
            let y0 = (r.min_y() >> 2) as usize;
            let x1 = r.max_x().div_ceil(4).min(qw as u32) as usize;
            let y1 = r.max_y().div_ceil(4).min(qh as u32) as usize;
            for qy in y0..y1 {
                for qx in x0..x1 {
                    cache[qy * qw + qx] = sample_doc(doc, qx as f32 * 4.0 + 2.0, qy as f32 * 4.0 + 2.0);
                }
            }
        }
    };
    let sample_cache = |cache: &[f32], reproj: Affine, phys: [f32; 2]| -> (f32, [f32; 2]) {
        let rp = reproj.map(layer_core::Point { x: phys[0], y: phys[1] });
        let cx = rp.x.clamp(0.0, extent[0] as f32);
        let cy = rp.y.clamp(0.0, extent[1] as f32);
        let fx = (cx / (qw as f32 * 4.0) * qw as f32 - 0.5).clamp(0.0, (qw - 1) as f32);
        let fy = (cy / (qh as f32 * 4.0) * qh as f32 - 0.5).clamp(0.0, (qh - 1) as f32);
        let x0 = fx.floor() as usize;
        let y0 = fy.floor() as usize;
        let x1 = (x0 + 1).min(qw - 1);
        let y1 = (y0 + 1).min(qh - 1);
        let tx = fx - x0 as f32;
        let ty = fy - y0 as f32;
        let a = cache[y0 * qw + x0] * (1.0 - tx) + cache[y0 * qw + x1] * tx;
        let b = cache[y1 * qw + x0] * (1.0 - tx) + cache[y1 * qw + x1] * tx;
        (a * (1.0 - ty) + b * ty, [cx, cy])
    };

    let mut planner = BlurPlanner::new();
    let mut rail_blur = RailBlurState::default();
    let mut rail_cache = vec![1.0f32; qw * qh];
    let mut has_rail_cache = false;
    let mut pinch_samples = [(0.0f32, [0.0f32; 2]); 2];
    let mut settle_samples = [(0.0f32, [0.0f32; 2]); 2];
    let mut pinch_rail_work_px = 0u64;
    let mut pinch_main_reprojected = false;
    let rail_pair = make_rail_pair(extent, scale, vp[0], size_rect.y, layout.slider_rect(1).y, [fill, 0.5], false);
    let groups = compute_rail_groups(&rail_pair, extent, 0);
    let (strip, _) = compute_rail_strip_rect(&groups, extent, extent, 0, RAIL_REFRACTION_MAX_PULL_DP).expect("rail strip");
    let fresh_uniforms = build_rail_uniforms(&groups, extent, 0, strip, [192, 960], [qw as u32, qh as u32]);
    let full_area = (extent[0] as u64) * (extent[1] as u64);
    for (step, &(doc, moved, damage)) in cameras.iter().enumerate() {
        let main_plan = planner.plan(extent, reach, doc, moved, false, false, false, false, damage, &non_rails);
        let rail_work = plan_rail_blur(&mut rail_blur, has_rail_cache, extent, reach, doc, damage, &rails);
        has_rail_cache = true;
        if moved {
            let fresh_work = plan_rail_blur(&mut RailBlurState::default(), false, extent, reach, doc, None, &rails);
            assert_eq!(
                rail_work, fresh_work,
                "moving frame {step} must recompute exact fresh rail blur work without reprojection"
            );
            let frame_uniforms = build_rail_uniforms(&groups, extent, 0, strip, [192, 960], [qw as u32, qh as u32]);
            assert_eq!(frame_uniforms, fresh_uniforms, "moving frame {step} rail uniforms must equal fresh render");
        }
        if !rail_work.is_empty() {
            write_cache(&mut rail_cache, doc, &rail_work);
        }
        let mut fresh_cache = vec![1.0f32; qw * qh];
        let fresh_work = plan_rail_blur(&mut RailBlurState::default(), false, extent, reach, doc, None, &rails);
        write_cache(&mut fresh_cache, doc, &fresh_work);
        for (i, &sp) in samples_phys.iter().enumerate() {
            let live = sample_cache(&rail_cache, Affine::IDENTITY, sp);
            let fresh = sample_cache(&fresh_cache, Affine::IDENTITY, sp);
            assert!(
                (live.0 - fresh.0).abs() <= 1.0 / 255.0,
                "frame {step} thumb blur sample {i} must equal fresh render: live={live:?} fresh={fresh:?}"
            );
        }
        if step == 3 {
            pinch_main_reprojected = main_plan.reprojected;
            pinch_rail_work_px = rail_work.iter().map(|r| r.area()).sum();
            pinch_samples = samples_phys.map(|p| sample_cache(&rail_cache, Affine::IDENTITY, p));
        } else if step == 4 {
            assert!(rail_work.is_empty(), "settle frame at same camera must do 0 redundant rail blur work");
            settle_samples = samples_phys.map(|p| sample_cache(&rail_cache, Affine::IDENTITY, p));
        }
    }
    assert!(pinch_main_reprojected, "non-rail glass must still reproject on pinch while rails refresh independently");
    assert!(
        pinch_rail_work_px > 0 && pinch_rail_work_px < full_area / 2,
        "rail blur refresh on pinch must stay strip-sized, got {pinch_rail_work_px} vs full {full_area}"
    );
    for i in 0..2 {
        assert!(
            (pinch_samples[i].0 - settle_samples[i].0).abs() <= 1.0 / 255.0,
            "Astra 12c pan+pinch thumb blur sample {i} at (609, 400) read stale columns: pinch={:?} vs settled={:?}",
            pinch_samples[i],
            settle_samples[i]
        );
    }

    let settled_doc = cameras[4].0;
    assert!(
        plan_rail_blur(&mut rail_blur, true, extent, reach, settled_doc, Some(&[]), &rails).is_empty(),
        "idle / knob-scrub frame at settled camera must do 0 rail blur work"
    );
    let dab_away = PixelRect::new(40, 40, 56, 56);
    assert!(
        plan_rail_blur(&mut rail_blur, true, extent, reach, settled_doc, Some(&[dab_away]), &rails).is_empty(),
        "dab away from rails must do 0 rail blur work"
    );
    let dab_under = PixelRect::new(600, 390, 620, 410);
    assert!(
        !plan_rail_blur(&mut rail_blur, true, extent, reach, settled_doc, Some(&[dab_under]), &rails).is_empty(),
        "dab under rail must recompute fresh rail blur"
    );
}

#[test]
fn rail_glass_cpu_blocker1d_retract_edit_reveal_invalidates_retained_rail_blur() {
    let vp = [360.0f32, 780.0];
    let scale = 3.0f32;
    let extent = [1080u32, 2340u32];
    let dock = layer_ui::DockLayout::default();
    let layout = layer_ui::PhoneLayout::resolve(
        &dock,
        layer_ui::WorkspacePreset::Painter,
        vp,
        [0.0; 4],
        [0.0; 4],
        [0.0, 24.0, 0.0, 24.0],
        [0.0; 2],
        [0; 2],
        false,
        false,
    )
    .expect("android 360x780 phone layout");
    let reach = BackdropBlurStyle::default().reach();
    let doc = Affine([1.0, 0.0, 0.0, 1.0, -144.0, -32.0]);
    let revealed = phone_rail_blur_bounds_for(&layout, [true, false], scale, extent);
    let retracted = phone_rail_blur_bounds_for(&layout, [false, false], scale, extent);
    let edit_damage = PixelRect::new(748, 860, 884, 996);
    assert!(
        edit_damage.expand(reach, extent).intersect(retracted[0]).is_empty(),
        "edit damage padded by reach={reach} should stop left of retracted bounds {:?}",
        retracted[0]
    );
    assert!(
        !edit_damage.expand(reach, extent).intersect(revealed[0]).is_empty(),
        "edit damage padded by reach={reach} must overlap revealed bounds {:?}",
        revealed[0]
    );

    let mut rail_blur = RailBlurState::default();
    let first_reveal = plan_rail_blur(&mut rail_blur, false, extent, reach, doc, None, &revealed);
    assert!(!first_reveal.is_empty(), "initial reveal must compute rail blur");

    let retract = plan_rail_blur(&mut rail_blur, true, extent, reach, doc, Some(&[]), &retracted);
    assert!(retract.is_empty(), "retract within retained coverage must do 0 rail blur work");

    let _edit = plan_rail_blur(&mut rail_blur, true, extent, reach, doc, Some(&[edit_damage]), &retracted);
    assert!(
        plan_rail_blur(&mut rail_blur, true, extent, reach, doc, Some(&[edit_damage]), &retracted).is_empty(),
        "subsequent edit outside shrunk retracted coverage must do 0 rail blur work"
    );

    let second_reveal = plan_rail_blur(&mut rail_blur, true, extent, reach, doc, Some(&[]), &revealed);
    assert!(
        !second_reveal.is_empty(),
        "second reveal after edit touching retained coverage must refresh rail blur"
    );
    let fresh_reveal = plan_rail_blur(&mut RailBlurState::default(), false, extent, reach, doc, None, &revealed);
    assert_eq!(second_reveal, fresh_reveal, "second reveal must recompute full revealed strip");

    let dab_away = PixelRect::new(40, 40, 80, 80);
    assert!(
        plan_rail_blur(&mut rail_blur, true, extent, reach, doc, Some(&[dab_away]), &revealed).is_empty(),
        "dab far from retained coverage must keep 0 rail blur work"
    );
}

#[test]
fn rail_glass_cpu_fallback_path_removed() {
    let wgsl = shader_source(wgpu::TextureFormat::Rgba8Unorm, SdrSurfaceColor::Srgb);
    assert!(!wgsl.contains("RAIL_THUMB_SHAPE"));
    assert!(!wgsl.contains("rail_knob_sd_geom"));
    let fb_body = wgsl.split("fn fallback_fragment(").nth(1).expect("fallback_fragment")
        .split("@fragment").next().expect("fallback_fragment end");
    assert!(!fb_body.contains("-1.75") && !fb_body.contains("rail_sd_rail"));
    let sh_body = wgsl.split("fn rail_shadow_fragment(").nth(1).expect("rail_shadow_fragment")
        .split("@fragment").next().expect("rail_shadow_fragment end");
    assert!(sh_body.contains("min(d0, d1) * px_per_dp < 0.5"));
    assert!(!include_str!("present.rs").contains("ui_only_fallbacks"));
}

#[test]
fn rail_glass_cpu_rim_partition_matches_main_at_alpha_one_and_fades_monotonically() {
    let premul_over = |src_rgb: [f32; 3], src_a: f32, dst: [f32; 3]| -> [f32; 3] {
        [0, 1, 2].map(|c| (src_rgb[c] + dst[c] * (1.0 - src_a)).clamp(0.0, 1.0))
    };
    let shadow_src = |c: [f32; 3], s: [f32; 3]| -> ([f32; 3], f32) {
        let drop = [0, 1, 2].map(|i| (c[i] - s[i]).max(0.0));
        let eff_a = (drop[0] / c[0].max(1e-6))
            .max(drop[1] / c[1].max(1e-6))
            .max(drop[2] / c[2].max(1e-6))
            .clamp(0.0, 1.0);
        let src = [0, 1, 2].map(|i| (s[i] - c[i] * (1.0 - eff_a)).max(0.0));
        (src, eff_a)
    };
    let to_u8 = |rgb: [f32; 3]| rgb.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    let cases = [
        ("light_flat", [0.92f32, 0.92, 0.92], [0.76, 0.76, 0.76], [0.80, 0.81, 0.83]),
        ("dark_flat", [0.16, 0.16, 0.17], [0.12, 0.12, 0.13], [0.34, 0.35, 0.36]),
        ("light_photo", [0.88, 0.72, 0.58], [0.71, 0.57, 0.45], [0.78, 0.69, 0.62]),
        ("dark_photo", [0.28, 0.20, 0.16], [0.22, 0.15, 0.12], [0.46, 0.38, 0.35]),
    ];
    let d_samples = [-2.0f32, -0.5, -0.25, 0.0, 0.25, 0.49, 0.5, 1.0];
    let eval_pass = |d_px: f32, alpha: f32, canvas: [f32; 3], shadow: [f32; 3], glass: [f32; 3], old_cutoff: bool| -> [f32; 3] {
        let mut dst = canvas;
        let run_shadow = if old_cutoff { d_px > -0.5 } else { d_px >= 0.5 };
        if run_shadow {
            let (src, eff_a) = shadow_src(canvas, shadow);
            dst = premul_over(src.map(|v| v * alpha), eff_a * alpha, dst);
        }
        let cov = (0.5 - d_px).clamp(0.0, 1.0);
        if cov > 0.0 {
            let col = if d_px <= -0.5 {
                glass
            } else {
                [0, 1, 2].map(|i| shadow[i] + (glass[i] - shadow[i]) * cov)
            };
            dst = premul_over(col.map(|v| v * alpha), alpha, dst);
        }
        dst
    };
    for (name, canvas, shadow, glass) in cases {
        for d_px in d_samples {
            let settled_old = eval_pass(d_px, 1.0, canvas, shadow, glass, true);
            let settled_new = eval_pass(d_px, 1.0, canvas, shadow, glass, false);
            assert_eq!(to_u8(settled_new), to_u8(settled_old), "{name} d_px={d_px}: alpha=1 must be bit-identical to main");
            let mut prev_t = -1.0f32;
            for alpha in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
                let got = eval_pass(d_px, alpha, canvas, shadow, glass, false);
                for c in 0..3 {
                    let expected = canvas[c] + (settled_new[c] - canvas[c]) * alpha;
                    assert!(
                        (got[c] - expected).abs() < 1e-5,
                        "{name} d_px={d_px} alpha={alpha} ch={c}: got={} expected={expected}",
                        got[c]
                    );
                }
                assert!(alpha > prev_t);
                prev_t = alpha;
            }
        }
    }
}

#[test]
fn rail_glass_cpu_blocker4_cross_fade_draws_both_outgoing_and_incoming_rail_pairs() {
    let logical = [780u32, 1688u32];
    let scale = 2.0f32;
    let top0 = 224.0;
    let top1 = 428.0;
    let mut out = make_rail_pair(logical, scale, 390.0, top0, top1, [0.7, 0.3], false);
    for r in &mut out {
        *r = r.with_strength(0.0041).with_mesh_id(1u64 << 63);
    }
    let inc = make_rail_pair(logical, scale, 390.0, top0, top1, [0.2, 0.8], false);
    let all = [out[0], out[1], inc[0], inc[1]];
    let groups = compute_rail_groups(&all, logical, 0);
    let strip = PixelRect::new(660, 400, 780, 1300);
    let uniforms = build_rail_uniforms(&groups, logical, 0, strip, [192, 960], [195, 422]);
    assert_eq!(
        uniforms.len(),
        2,
        "cross-fade with outgoing + incoming rail pairs must produce 2 uniform draw groups, got {}",
        uniforms.len()
    );
    assert_eq!(uniforms[0].params1[2], 2.0);
    assert!((uniforms[0].meta0[2] - 0.0041).abs() < 1e-6);
    assert!((uniforms[0].meta1[2] - 0.0041).abs() < 1e-6);
    assert_eq!(uniforms[1].params1[2], 2.0);
    assert!((uniforms[1].meta0[2] - 1.0).abs() < 1e-6);
    assert!((uniforms[1].meta1[2] - 1.0).abs() < 1e-6);
}

#[test]
fn rail_glass_cpu_blocker6_discarded_encoder_reuploads_thumb_uniform() {
    let extent = [1600u32, 720u32];
    let strip = PixelRect::new(1469, 20, 1600, 700);
    let make_u = |thumb_y_dp: f32| {
        let r = BackdropRegion::rail([1469., 20., 131., 680.], 800.0, [40.0, 190.0], thumb_y_dp, SC, 2.0, true);
        let groups = compute_rail_groups(&[r], extent, 0);
        build_rail_uniforms(&groups, extent, 0, strip, [192, 704], [400, 180])
    };
    let u_116 = make_u(116.22);
    let u_140 = make_u(140.22);
    let mut cache = RailUniformCache::new();
    let mut copies = [0u32; 3];

    if cache.needs_upload(&u_116) {
        copies[0] += 1;
        if let Some(write) = cache.begin_upload(u_116.clone()) {
            write.guard().complete();
        }
    }
    if cache.needs_upload(&u_140) {
        copies[1] += 1;
        if let Some(write) = cache.begin_upload(u_140.clone()) {
            let discarded_guard = write.guard();
            drop(discarded_guard);
        }
    }
    if cache.needs_upload(&u_140) {
        copies[2] += 1;
        if let Some(write) = cache.begin_upload(u_140.clone()) {
            write.guard().complete();
        }
    }
    assert_eq!(
        copies, [1, 1, 1],
        "discarded encoder at y=140.22 must force re-upload on retry (expected 1/1/1, got {copies:?})"
    );
}

#[test]
fn rail_glass_cpu_blocker7_and_8_z_order_and_silhouette_write_gate() {
    let schedule = build_draw_schedule(4, &[2]);
    assert_eq!(
        schedule,
        vec![
            DrawStep::NonRailRange(0, 2),
            DrawStep::RailGroup(0),
            DrawStep::NonRailRange(2, 4),
        ],
        "size preview popup at index 3 must draw AFTER rail group at index 2, got {schedule:?}"
    );
    let extent = [1688u32, 780u32];
    let scale = 2.0f32;
    let (layout, rails, _) = landscape_phone_rails_with_controls(
        extent,
        scale,
        false,
        [0.0, 172.0],
        [0, 3],
        [1.0, 0.5],
    );
    let pill = layout.window_pills[1].expect("right caption pill");
    assert!(
        layout.size.y >= pill.y + pill.height + layer_ui::PhoneLayout::WINDOW_PILL_GAP,
        "landscape size rail ({}) must sit below caption pill ({}) + gap ({})",
        layout.size.y,
        pill.y + pill.height,
        layer_ui::PhoneLayout::WINDOW_PILL_GAP
    );
    let rail_top_cap_px = (rails[0].radii[1] - 1.0 * rails[0].shape[2]) * scale;
    let pill_bottom_px = (pill.y + pill.height) * scale;
    assert!(
        rail_top_cap_px - 3.2 * 6.0 * scale < pill_bottom_px,
        "rail shadow reach ({}) must enter caption pill bottom ({pill_bottom_px})",
        rail_top_cap_px - 3.2 * 6.0 * scale
    );
    let caption_pill = BackdropRegion::rounded(
        [pill.x * scale, pill.y * scale, pill.width * scale, pill.height * scale],
        [20.; 4],
        BackdropRegion::SQUIRCLE,
    );
    let size_popup = BackdropRegion::rounded([1400., 160., 200., 180.], [24.; 4], BackdropRegion::SQUIRCLE);
    let ordered_regions = [caption_pill, rails[0], rails[1], size_popup];
    let groups = compute_rail_groups(&ordered_regions, extent, 0);
    assert_eq!(groups.len(), 1);
    let orders: Vec<usize> = groups.iter().map(|g| g.order).collect();
    assert_eq!(
        build_draw_schedule(ordered_regions.len(), &orders),
        vec![
            DrawStep::NonRailRange(0, 2),
            DrawStep::RailGroup(0),
            DrawStep::NonRailRange(2, 4),
        ],
        "landscape caption pill (index 0) precedes rails (1..=2) and size popup (index 3) follows rails"
    );
    let wgsl = shader_source(wgpu::TextureFormat::Rgba8Unorm, SdrSurfaceColor::Srgb);
    assert!(
        wgsl.contains("fn rail_shadow_fragment("),
        "rail shadow must run in its own canvas-stage entry point before cursor and popups"
    );
    let glass_body = wgsl.split("fn rail_glass_fragment(").nth(1).expect("rail_glass_fragment");
    assert!(
        glass_body.contains("if glass_cov <= 0.0"),
        "rail_glass_fragment must skip all writes outside the glass silhouette (glass_cov <= 0.0)"
    );
}

fn v3_reference_wgsl() -> String {
    format!("{}{}", layer_render::CAPY_CORNER_CURVE.wgsl_helpers(), V3_REFERENCE_WGSL)
}

const V3_REFERENCE_WGSL: &str = r#"
struct RailGlass {
  res: vec2f, px_per_dp: f32, _pad0: f32,
  origin: vec2f, canvas_size: vec2f,
  rail_x: vec2f, rail_top: vec2f,
  fill: vec2f, srgb_out: f32, _pad1: f32,
}
@group(0) @binding(0) var canvas_tex: texture_2d<f32>;
@group(0) @binding(1) var backdrop: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;
@group(0) @binding(3) var<uniform> u: RailGlass;

const SC: f32 = 40.0 / 36.0;
const IOR: f32 = 1.65;
const THICK: f32 = 2.7;
const BEZEL: f32 = 1.0;
const SPEC: f32 = 0.6;
const TINT: f32 = 0.13;
const MAG: f32 = 1.45;
const SAT: f32 = 1.1;
const S_MAX: f32 = 0.20;
const V_STAR: f32 = 0.05;
const K_TEX: f32 = 0.5;
const RIM_DL: f32 = 0.005;
const TINT_LO: f32 = 0.42;
const TINT_HI: f32 = 0.72;
const LIFT: f32 = 0.05;
const SH_SIGMA: f32 = 6.0;
const SH_OFF: vec2f = vec2f(0.72, 0.96);
const CAUSTIC: f32 = 0.10;
const ADAPT_TAP: f32 = 8.0;

@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
  var pos = array<vec2f, 3>(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
  return vec4f(pos[i], 0.0, 1.0);
}

fn uv_of(p: vec2f) -> vec2f { return (p + u.origin) / u.canvas_size; }
fn canvas_at(p: vec2f) -> vec3f { return textureSampleLevel(canvas_tex, samp, uv_of(p), 0.0).rgb; }
fn blurred_at(p: vec2f) -> vec3f { return textureSampleLevel(backdrop, samp, uv_of(p), 0.0).rgb; }
fn luma(c: vec3f) -> f32 { return dot(c, vec3f(0.2126, 0.7152, 0.0722)); }
fn cov(d: f32) -> f32 { return clamp(0.5 - d * u.px_per_dp, 0.0, 1.0); }
fn sd_ell(p: vec2f, r: vec2f) -> f32 { let k0: f32 = length(p / r); if (k0 < 1e-4) { return -min(r.x, r.y); } let k1: f32 = length(p / (r * r)); return k0 * (k0 - 1.0) / max(k1, 1e-4); }
fn sd_rbox(p: vec2f, b: vec2f, r: f32) -> f32 { let q: vec2f = abs(p) - b + r; return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r; }

fn rail_cx(i: i32) -> f32 { return select(u.rail_x.y, u.rail_x.x, i == 0); }
fn top_of(i: i32) -> f32 { return select(u.rail_top.y, u.rail_top.x, i == 0); }
fn ty0(i: i32) -> f32 { return top_of(i) + 2.0 + 6.0 * SC; }
fn ty1(i: i32) -> f32 { return top_of(i) + 190.0 - 6.0 * SC; }
fn wb(i: i32) -> f32 { return select(8.0 * SC, 2.5 * SC, i == 0); }
fn half_w(y: f32, i: i32) -> f32 {
  let yt: f32 = ty0(i) + 3.0 * SC;
  return mix(8.0 * SC, wb(i), clamp((y - yt) / (ty1(i) - yt), 0.0, 1.0));
}
fn sd_rail(p: vec2f, i: i32) -> f32 {
  let yt: f32 = ty0(i) + 3.0 * SC;
  let yb: f32 = ty1(i);
  let x: f32 = abs(p.x - rail_cx(i));
  if (p.y < yt) { return sd_ell(vec2f(x, p.y - yt), vec2f(8.0 * SC, 4.0 * SC)); }
  if (p.y > yb) { return sd_ell(vec2f(x, p.y - yb), vec2f(wb(i), 3.0 * SC)); }
  return x - half_w(p.y, i);
}
fn rail_n(p: vec2f, i: i32) -> vec2f {
  let e: f32 = 0.3;
  let g: vec2f = vec2f(sd_rail(p + vec2f(e, 0.0), i) - sd_rail(p - vec2f(e, 0.0), i), sd_rail(p + vec2f(0.0, e), i) - sd_rail(p - vec2f(0.0, e), i));
  return g / max(length(g), 1e-5);
}
fn thumb_c(i: i32) -> vec2f {
  let f: f32 = select(u.fill.y, u.fill.x, i == 0);
  return vec2f(rail_cx(i), ty1(i) - (ty1(i) - ty0(i)) * f);
}
fn sd_thumb(p: vec2f, i: i32) -> f32 { return sd_rbox(p - thumb_c(i), vec2f(14.0, 6.0) * SC, 6.0 * SC); }

fn slope_at(x: f32) -> f32 {
  let t: f32 = 1.0 - clamp(x, 0.0, 1.0);
  let k: f32 = max(1.0 - t * t * t * t, 1e-4);
  return min(t * t * t / pow(k, 0.75), 6.0);
}
fn height_at(x: f32) -> f32 {
  let t: f32 = 1.0 - clamp(x, 0.0, 1.0);
  return sqrt(sqrt(max(1.0 - t * t * t * t, 0.0)));
}
fn bend(n2: vec2f, s: f32, bz: f32) -> vec3f {
  let x: f32 = s / max(bz, 0.25);
  let sl: f32 = slope_at(x) * THICK;
  let nn: vec3f = normalize(vec3f(n2 * sl, 1.0));
  let r: vec3f = refract(vec3f(0.0, 0.0, -1.0), nn, 1.0 / IOR);
  let h: f32 = height_at(x) * THICK * bz;
  return vec3f(r.xy * (h / max(-r.z, 0.1)), sl);
}
fn tint_tone(lb: f32) -> f32 { return 1.0 - smoothstep(TINT_LO, TINT_HI, lb); }
fn surface(c: vec3f, p: vec2f, n2: vec2f, sl: f32, out_dp: f32) -> vec3f {
  let nn: vec3f = normalize(vec3f(n2 * sl, 1.0));
  let lb: f32 = luma(blurred_at(p));
  let tone: f32 = tint_tone(lb);
  var g: vec3f = min(c * (1.0 + LIFT * tone), vec3f(1.0));
  g = mix(vec3f(luma(g)), g, SAT);
  g = mix(g, vec3f(tone), TINT);
  let fr: f32 = 0.04 + 0.96 * pow(max(1.0 - nn.z, 0.0), 5.0);
  g = mix(g, blurred_at(p + n2 * out_dp) * 1.08, fr);
  let ld: vec2f = normalize(vec2f(-0.6, -0.8));
  let edge: f32 = pow(max(1.0 - nn.z, 0.0), 2.0);
  let sp: f32 = (pow(max(dot(n2, ld), 0.0), 1.5) + 0.45 * pow(max(dot(n2, -ld), 0.0), 1.5)) * edge * SPEC;
  return g + (vec3f(1.0) - g) * clamp(sp, 0.0, 1.0);
}

fn rail_l(col: vec3f, p: vec2f, i: i32) -> vec3f {
  let d: f32 = sd_rail(p, i);
  if (d > 1.0) { return col; }
  let n2: vec2f = rail_n(p, i);
  let bz: f32 = BEZEL * half_w(p.y, i);
  let b: vec3f = bend(n2, max(-d, 0.5 / u.px_per_dp), bz);
  return mix(col, surface(canvas_at(p + b.xy), p, n2, b.z, 3.0), cov(d));
}
fn scene_at(q: vec2f) -> vec3f {
  var c: vec3f = canvas_at(q);
  c = rail_l(c, q, 0);
  return rail_l(c, q, 1);
}

fn knob_e(p: vec2f, i: i32) -> vec3f {
  return superellipse_e_grad(p - thumb_c(i), vec2f(14.0, 6.0) * SC);
}
fn thumb_l(col: vec3f, p: vec2f, i: i32) -> vec3f {
  let k: vec3f = knob_e(p, i);
  let d: f32 = (k.x - 1.0) / max(length(k.yz), 1e-4);
  if (d > 1.0) { return col; }
  let c0: vec2f = thumb_c(i);
  let bz: f32 = 6.0 * SC;
  let n2: vec2f = k.yz / max(length(k.yz), 1e-5);
  let xb: f32 = clamp(max(1.0 - k.x, 0.5 * length(k.yz) / u.px_per_dp), 0.0, 1.0);
  let sl: f32 = min(slope_at(xb) * THICK * bz * length(k.yz), 6.0);
  let nn: vec3f = normalize(vec3f(n2 * sl, 1.0));
  let r: vec3f = refract(vec3f(0.0, 0.0, -1.0), nn, 1.0 / IOR);
  let h: f32 = height_at(xb) * THICK * bz;
  let q: vec2f = c0 + (p - c0) / MAG + r.xy * (h / max(-r.z, 0.1));
  return mix(col, surface(scene_at(q), p, n2, sl, 4.0), cov(d));
}

fn to_lin(c: vec3f) -> vec3f { return mix(pow((c + 0.055) / 1.055, vec3f(2.4)), c / 12.92, step(c, vec3f(0.04045))); }
fn to_srgb(c: vec3f) -> vec3f { let x: vec3f = clamp(c, vec3f(0.0), vec3f(1.0)); return mix(1.055 * pow(x, vec3f(1.0 / 2.4)) - 0.055, x * 12.92, step(x, vec3f(0.0031308))); }
fn oklab(c: vec3f) -> vec3f {
  let lms: vec3f = vec3f(dot(c, vec3f(0.4122214708, 0.5363325363, 0.0514459929)), dot(c, vec3f(0.2119034982, 0.6806995451, 0.1073969566)), dot(c, vec3f(0.0883024619, 0.2817188376, 0.6299787005)));
  let q: vec3f = pow(max(lms, vec3f(0.0)), vec3f(1.0 / 3.0));
  return vec3f(dot(q, vec3f(0.2104542553, 0.7936177850, -0.0040720468)), dot(q, vec3f(1.9779984951, -2.4285922050, 0.4505937099)), dot(q, vec3f(0.0259040371, 0.7827717662, -0.8086757660)));
}
fn oklab_inv(l: vec3f) -> vec3f {
  let q: vec3f = vec3f(l.x + 0.3963377774 * l.y + 0.2158037573 * l.z, l.x - 0.1055613458 * l.y - 0.0638541728 * l.z, l.x - 0.0894841775 * l.y - 1.2914855480 * l.z);
  let m: vec3f = q * q * q;
  return vec3f(dot(m, vec3f(4.0767416621, -3.3077115913, 0.2309699292)), dot(m, vec3f(-1.2684380046, 2.6097574011, -0.3413193965)), dot(m, vec3f(-0.0041960863, -0.7034186147, 1.7076147010)));
}
fn multibounce(v: f32, rho: vec3f) -> vec3f {
  let a: vec3f = 2.0404 * rho - 0.3324;
  let b: vec3f = 4.7951 * rho - 0.6417;
  let c: vec3f = 2.7552 * rho + 0.6903;
  return max(vec3f(v), ((a * v - b) * v + c) * v);
}
fn shade(col: vec3f, bc: vec3f, dim: f32) -> vec3f {
  let v: f32 = pow(1.0 - dim, 2.2);
  let lin: vec3f = to_lin(col);
  let mbl: vec3f = lin * multibounce(v, to_lin(bc));
  let lab: vec3f = oklab(lin);
  return to_srgb(oklab_inv(vec3f(oklab(mbl).x, lab.y, lab.z)));
}
fn lin1(x: f32) -> f32 { return select(pow((x + 0.055) / 1.055, 2.4), x / 12.92, x <= 0.04045); }
fn ok_l(e: f32) -> f32 { return pow(max(lin1(e), 0.0), 1.0 / 3.0); }
fn glass_dl(lb: f32) -> f32 {
  let g: f32 = mix(mix(min(lb * (1.0 + LIFT * tint_tone(lb)), 1.0), tint_tone(lb), TINT), lb * 1.08, 0.04);
  return abs(ok_l(g) - ok_l(lb) + RIM_DL);
}
fn shadow_dl(lb: f32) -> f32 {
  let rho: f32 = lin1(lb);
  let v: f32 = pow(1.0 - S_MAX, 2.2);
  let g: f32 = max(v, (((2.0404 * rho - 0.3324) * v - (4.7951 * rho - 0.6417)) * v + 2.7552 * rho + 0.6903) * v);
  return ok_l(lb) * (1.0 - pow(g, 1.0 / 3.0));
}
fn shadow_weight(lb: f32, range: f32) -> f32 {
  return clamp((V_STAR - glass_dl(lb) - K_TEX * range) / max(shadow_dl(lb), 1e-4), 0.0, 1.0);
}
fn glass_sd(p: vec2f) -> f32 { return min(min(sd_rail(p, 0), sd_rail(p, 1)), min(sd_thumb(p, 0), sd_thumb(p, 1))); }
fn shadow_at(col: vec3f, p: vec2f) -> vec3f {
  let ds: f32 = glass_sd(p - SH_OFF);
  if (ds > 3.2 * SH_SIGMA) { return col; }
  let bc: vec3f = blurred_at(p);
  let lb: f32 = luma(bc);
  let l1: f32 = luma(blurred_at(p + vec2f(ADAPT_TAP, 0.0)));
  let l2: f32 = luma(blurred_at(p - vec2f(ADAPT_TAP, 0.0)));
  let l3: f32 = luma(blurred_at(p + vec2f(0.0, ADAPT_TAP)));
  let l4: f32 = luma(blurred_at(p - vec2f(0.0, ADAPT_TAP)));
  let range: f32 = max(max(max(l1, l2), max(l3, l4)), lb) - min(min(min(l1, l2), min(l3, l4)), lb);
  let w: f32 = shadow_weight(lb, range);
  let d: f32 = max(ds, 0.0);
  let lit: vec3f = shade(col, bc, S_MAX * w * exp(-(d * d) / (2.0 * SH_SIGMA * SH_SIGMA)));
  let glow: f32 = CAUSTIC * w * exp(-(ds + 1.0) * (ds + 1.0) * 0.5);
  return lit + (vec3f(1.0) - lit) * glow;
}

@fragment fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
  let p: vec2f = pos.xy / u.px_per_dp;
  var col: vec3f = canvas_at(p);
  col = shadow_at(col, p);
  col = rail_l(col, p, 0);
  col = rail_l(col, p, 1);
  col = thumb_l(col, p, 0);
  col = thumb_l(col, p, 1);
  if (u.srgb_out > 0.5) { return vec4f(to_lin(col), 1.0); }
  return vec4f(col, 1.0);
}
"#;

fn make_rasterizer(extent: [u32; 2], pixel: impl Fn(u32, u32) -> [u8; 4]) -> WgpuRasterizer {
    let mut artwork = Artwork::new(extent).unwrap();
    let (layer, _) = crate::test_support::add_paint(&mut artwork, "RailBackdrop", extent);
    let src = layer_core::color::source::rgba8_source(extent, pixel);
    let OccurrenceContent::Paint(paint) = artwork.occurrences.get(layer).unwrap().content else {
        unreachable!()
    };
    artwork.paint.get_mut(paint).unwrap().base = Some(PaintBase::new(src.into()));
    let index = Arc::new(SceneIndex::build(&artwork).unwrap());
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    crate::test_support::submit_settled(
        &mut r,
        FramePacket {
            view: ViewState {
                width_px: extent[0],
                height_px: extent[1],
                document_to_surface: [1., 0., 0., 1., 0., 0.],
            },
            reset_layers: true,
            ..crate::test_support::packet(SceneView::new(&artwork, &index), extent)
        },
    );
    r
}

fn make_rail_pair(
    extent: [u32; 2],
    scale: f32,
    cx_dp: f32,
    top0_dp: f32,
    top1_dp: f32,
    fills: [f32; 2],
    v3_inset: bool,
) -> [BackdropRegion; 2] {
    let inset = if v3_inset { 2.0 } else { 0.0 };
    let build = |top_dp: f32, fill: f32, tapered: bool| {
        let ty0 = top_dp + inset + 6.0 * SC;
        let ty1 = top_dp + 192.0 - inset - 6.0 * SC;
        let thumb_y = ty1 - (ty1 - ty0) * fill;
        let half_w = 14.0 * SC + 20.4;
        let cap_y = 6.0 * SC + 20.4;
        let x0 = ((cx_dp - half_w) * scale - 1.0).clamp(0.0, extent[0] as f32);
        let x1 = ((cx_dp + half_w) * scale + 1.0).clamp(0.0, extent[0] as f32);
        let y0 = ((ty0 - cap_y) * scale - 1.0).clamp(0.0, extent[1] as f32);
        let y1 = ((ty1 + cap_y) * scale + 1.0).clamp(0.0, extent[1] as f32);
        BackdropRegion::rail([x0, y0, x1 - x0, y1 - y0], cx_dp, [ty0, ty1], thumb_y, SC, scale, tapered)
    };
    [build(top0_dp, fills[0], true), build(top1_dp, fills[1], false)]
}

fn landscape_phone_rails_with_controls(
    extent: [u32; 2],
    scale: f32,
    swapped: bool,
    native: [f32; 2],
    native_counts: [u32; 2],
    fills: [f32; 2],
) -> (layer_ui::PhoneLayout, [BackdropRegion; 2], [[u32; 2]; 2]) {
    let vp = [extent[0] as f32 / scale, extent[1] as f32 / scale];
    let dock = layer_ui::DockLayout::default();
    let layout = layer_ui::PhoneLayout::resolve(
        &dock,
        layer_ui::WorkspacePreset::Painter,
        vp,
        [0.0; 4],
        [0.0; 4],
        [0.0; 4],
        native,
        native_counts,
        swapped,
        false,
    )
    .expect("landscape phone layout");
    assert!(layout.landscape);
    assert_eq!(
        layout.slider_edge,
        if swapped { layer_ui::Edge::Left } else { layer_ui::Edge::Right }
    );
    let build = |i: usize| {
        let rect = layout.slider_rect(i);
        assert!(
            rect.y > 0.0 && rect.y + rect.height < vp[1],
            "swapped={swapped} rail {i}: rect {rect:?} must lie strictly inside [0, {}]",
            vp[1]
        );
        let sc = layer_ui::toolbar_slider_scale(rect.width);
        let hit = layer_ui::PhoneLayout::edge_slider_hit_geometry(rect, rect, fills[i]);
        let tr = hit.travel_rect;
        let cx_dp = tr.x + tr.width * 0.5;
        let ty0 = tr.y;
        let ty1 = tr.y + tr.height;
        assert!(
            ty0 - 6.0 * sc > 0.0 && ty1 + 6.0 * sc < vp[1],
            "swapped={swapped} rail {i}: travel [{ty0}, {ty1}] +/- 6*sc must lie inside [0, {}]",
            vp[1]
        );
        let half_w = 14.0 * sc + 20.4;
        let cap_y = 6.0 * sc + 20.4;
        let x0 = ((cx_dp - half_w) * scale - 1.0).clamp(0.0, extent[0] as f32);
        let x1 = ((cx_dp + half_w) * scale + 1.0).clamp(0.0, extent[0] as f32);
        let y0 = ((ty0 - cap_y) * scale - 1.0).clamp(0.0, extent[1] as f32);
        let y1 = ((ty1 + cap_y) * scale + 1.0).clamp(0.0, extent[1] as f32);
        let region = BackdropRegion::rail(
            [x0, y0, x1 - x0, y1 - y0],
            cx_dp,
            [ty0, ty1],
            hit.thumb_center_y,
            sc,
            scale,
            i == 0,
        );
        let midpoint = [(cx_dp * scale) as u32, ((ty0 + ty1) * 0.5 * scale) as u32];
        (region, midpoint)
    };
    let (r0, m0) = build(0);
    let (r1, m1) = build(1);
    (layout, [r0, r1], [m0, m1])
}

fn landscape_phone_rails(
    extent: [u32; 2],
    scale: f32,
    swapped: bool,
    fills: [f32; 2],
) -> ([BackdropRegion; 2], [[u32; 2]; 2]) {
    let (_, rails, midpoints) = landscape_phone_rails_with_controls(extent, scale, swapped, [0.0; 2], [0; 2], fills);
    (rails, midpoints)
}

fn srgb_pixel_luma(bytes: &[u8], width: u32, x: u32, y: u32) -> f32 {
    let i = ((y * width + x) * 4) as usize;
    (0.2126 * f32::from(bytes[i]) + 0.7152 * f32::from(bytes[i + 1]) + 0.0722 * f32::from(bytes[i + 2])) / 255.0
}

fn ellipse_sdf(dx: f32, dy: f32, rx: f32, ry: f32) -> f32 {
    let k0 = (dx / rx).hypot(dy / ry);
    if k0 < 1e-4 {
        return -rx.min(ry);
    }
    let k1 = (dx / (rx * rx)).hypot(dy / (ry * ry));
    k0 * (k0 - 1.0) / k1.max(1e-4)
}

fn create_target_with_non_srgb(
    device: &wgpu::Device,
    extent: [u32; 2],
    format: wgpu::TextureFormat,
    label: &str,
) -> (wgpu::Texture, wgpu::TextureView, wgpu::TextureView) {
    let alt = format.remove_srgb_suffix();
    let views: &[wgpu::TextureFormat] = if format.is_srgb() { &[alt] } else { &[] };
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: views,
    });
    let render_view = tex.create_view(&Default::default());
    let sample_view = if format.is_srgb() {
        tex.create_view(&wgpu::TextureViewDescriptor { format: Some(alt), ..Default::default() })
    } else {
        tex.create_view(&Default::default())
    };
    (tex, render_view, sample_view)
}

#[allow(clippy::too_many_arguments)]
fn render_v3_oracle(
    r: &WgpuRasterizer,
    format: wgpu::TextureFormat,
    extent: [u32; 2],
    scale: f32,
    sharp_view: &wgpu::TextureView,
    blur_view: &wgpu::TextureView,
    cx_dp: f32,
    top_dp: [f32; 2],
    fills: [f32; 2],
) -> Vec<u8> {
    let device = r.device();
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("v3 reference oracle"),
        source: wgpu::ShaderSource::Wgsl(v3_reference_wgsl().into()),
    });
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("v3 oracle sampler"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let uniform_vals: [f32; 16] = [
        extent[0] as f32,
        extent[1] as f32,
        scale,
        0.0,
        0.0,
        0.0,
        extent[0] as f32 / scale,
        extent[1] as f32 / scale,
        cx_dp,
        cx_dp,
        top_dp[0],
        top_dp[1],
        fills[0],
        fills[1],
        f32::from(format.is_srgb()),
        0.0,
    ];
    let uniform_bytes: &[u8] = unsafe {
        std::slice::from_raw_parts(uniform_vals.as_ptr().cast::<u8>(), std::mem::size_of_val(&uniform_vals))
    };
    let uniform_buf = wgpu::util::DeviceExt::create_buffer_init(
        device,
        &wgpu::util::BufferInitDescriptor {
            label: Some("v3 oracle uniform"),
            contents: uniform_bytes,
            usage: wgpu::BufferUsages::UNIFORM,
        },
    );
    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("v3 oracle bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(64),
                },
                count: None,
            },
        ],
    });
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("v3 oracle bg"),
        layout: &bgl,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(sharp_view) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(blur_view) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&sampler) },
            wgpu::BindGroupEntry { binding: 3, resource: uniform_buf.as_entire_binding() },
        ],
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("v3 oracle layout"),
        bind_group_layouts: &[Some(&bgl)],
        immediate_size: 0,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("v3 oracle pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    let (out_tex, out_view, _) = create_target_with_non_srgb(device, extent, format, "v3 oracle out");
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("v3 oracle pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &out_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.draw(0..3, 0..1);
    }
    r.queue().submit([encoder.finish()]);
    crate::layer_tests::page_bytes(r, &out_tex)
}

fn unrotate_rgba8(bytes: &[u8], logical: [u32; 2], turns: u32) -> Vec<u8> {
    let [lw, lh] = logical;
    let [bw, bh] = if turns.is_multiple_of(2) { [lw, lh] } else { [lh, lw] };
    let mut out = vec![0u8; (lw * lh * 4) as usize];
    for ly in 0..lh {
        for lx in 0..lw {
            let (bx, by) = match turns % 4 {
                1 => (bw - 1 - ly, lx),
                2 => (bw - 1 - lx, bh - 1 - ly),
                3 => (ly, bh - 1 - lx),
                _ => (lx, ly),
            };
            let src = ((by * bw + bx) * 4) as usize;
            let dst = ((ly * lw + lx) * 4) as usize;
            out[dst..dst + 4].copy_from_slice(&bytes[src..src + 4]);
        }
    }
    out
}

fn max_rgb_diff(a: &[u8], b: &[u8]) -> u8 {
    a.as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0.iter())
        .flat_map(|(pa, pb)| (0..3).map(move |c| pa[c].abs_diff(pb[c])))
        .max()
        .unwrap_or(0)
}

#[test]
fn gpu_rail_glass_v3_s5_parity_and_surface_matrix() {
    let extent = [780u32, 1688u32];
    let scale = 2.0f32;
    let vp_w_dp = extent[0] as f32 / scale;
    let vp_h_dp = extent[1] as f32 / scale;
    let top0 = (vp_h_dp - 396.0) * 0.5;
    let top1 = top0 + 204.0;
    let fills = [0.65f32, 0.35f32];
    let v = ViewState {
        width_px: extent[0],
        height_px: extent[1],
        document_to_surface: [1., 0., 0., 1., 0., 0.],
    };

    type ScenePixelFn = fn(u32, u32) -> [u8; 4];
    let scenes: [(&str, ScenePixelFn); 6] = [
        (
            "bridge_like",
            |x, y| {
                let fx = x as f32 / 780.0;
                let fy = y as f32 / 1688.0;
                let sky = fy < 0.42;
                let stripe = ((x / 18 + y / 24) % 2) == 0;
                if sky {
                    [(160.0 + 70.0 * fx) as u8, (185.0 + 45.0 * (1.0 - fy)) as u8, (220.0 + 30.0 * fx) as u8, 255]
                } else if fy < 0.58 {
                    let b = if stripe { 195 } else { 85 };
                    [b, (b as f32 * 0.72) as u8, (b as f32 * 0.52) as u8, 255]
                } else {
                    let w = ((fx * 35.0).sin() * 28.0 + (fy * 50.0).cos() * 24.0) as i32;
                    [
                        (70 + w).clamp(20, 230) as u8,
                        (118 + w).clamp(30, 240) as u8,
                        (142 + w).clamp(40, 245) as u8,
                        255,
                    ]
                }
            },
        ),
        ("white", |_, _| [255, 255, 255, 255]),
        ("black", |_, _| [0, 0, 0, 255]),
        ("grey50", |_, _| [128, 128, 128, 255]),
        (
            "gradient",
            |x, y| {
                let r = ((x * 255) / 780) as u8;
                let g = ((y * 255) / 1688) as u8;
                let b = (255 - ((x + y) * 255 / (780 + 1688))) as u8;
                [r, g, b, 255]
            },
        ),
        (
            "cap_checker",
            |x, y| {
                if (((x + 16) / 48) + (y / 32)).is_multiple_of(2) {
                    [16, 18, 22, 255]
                } else {
                    [244, 246, 250, 255]
                }
            },
        ),
    ];

    for (scene_name, pixel_fn) in &scenes {
        let r = make_rasterizer(extent, pixel_fn);
        for format in [wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureFormat::Rgba8UnormSrgb] {
            let (raw_tex, raw_render, raw_sample) = create_target_with_non_srgb(r.device(), extent, format, "raw");
            let mut raw_presenter = ViewportPresenter::for_surface(&r, format, SdrSurfaceColor::Srgb).unwrap();
            pollster::block_on(raw_presenter.prepare(&r)).unwrap();
            raw_presenter.present(&r, &raw_render, v, [0.1, 0.1, 0.1, 1.0]).unwrap();
            let _ = &raw_tex;

            for (pose_name, cx_dp) in [
                ("left_docked", 0.0),
                ("left_popped", 28.0),
                ("right_docked", vp_w_dp),
                ("right_popped", vp_w_dp - 28.0),
            ] {
                let rails = make_rail_pair(extent, scale, cx_dp, top0, top1, fills, true);
                let (out_tex, out_view, _) = create_target_with_non_srgb(r.device(), extent, format, "rail out");
                let mut presenter = ViewportPresenter::for_surface(&r, format, SdrSurfaceColor::Srgb).unwrap();
                presenter.set_backdrop(&r, &rails, BackdropBlurStyle::default(), false);
                pollster::block_on(presenter.prepare(&r)).unwrap();
                presenter.present(&r, &out_view, v, [0.1, 0.1, 0.1, 1.0]).unwrap();
                let actual = crate::layer_tests::page_bytes(&r, &out_tex);

                let cache_tex = presenter.backdrop_cache_texture().expect("blur cache");
                let blur_view = if format.is_srgb() {
                    cache_tex.create_view(&wgpu::TextureViewDescriptor {
                        format: Some(format.remove_srgb_suffix()),
                        ..Default::default()
                    })
                } else {
                    cache_tex.create_view(&Default::default())
                };
                let oracle = render_v3_oracle(&r, format, extent, scale, &raw_sample, &blur_view, cx_dp, [top0, top1], fills);
                let diff = max_rgb_diff(&actual, &oracle);
                assert!(
                    diff <= 1,
                    "{scene_name} {format:?} {pose_name}: max diff vs v3-reference oracle was {diff}/255 (> 1/255)"
                );

                if *scene_name == "cap_checker"
                    && format == wgpu::TextureFormat::Rgba8Unorm
                    && pose_name == "left_popped"
                {
                    let yt = top1 + 2.0 + 9.0 * SC;
                    let rx = 8.0 * SC;
                    let ry = 4.0 * SC;
                    let mut checked_cap_aa = 0u32;
                    let px_lo = ((cx_dp - rx) * scale).floor() as u32;
                    let px_hi = ((cx_dp + rx) * scale).ceil() as u32;
                    let py_lo = ((yt - ry - 1.0) * scale).floor() as u32;
                    let py_hi = ((yt - 2.5) * scale).floor() as u32;
                    for py in py_lo..=py_hi {
                        for px in px_lo..=px_hi {
                            let x_dp = (px as f32 + 0.5) / scale;
                            let y_dp = (py as f32 + 0.5) / scale;
                            let d = ellipse_sdf((x_dp - cx_dp).abs(), y_dp - yt, rx, ry);
                            let cov = (0.5 - d * scale).clamp(0.0, 1.0);
                            if !(0.20..=0.48).contains(&cov) {
                                continue;
                            }
                            let d_out = ellipse_sdf((x_dp - cx_dp).abs(), y_dp - 1.0 / scale - yt, rx, ry);
                            let d_in = ellipse_sdf((x_dp - cx_dp).abs(), y_dp + 1.0 / scale - yt, rx, ry);
                            if d_out < 0.5 / scale || d_in > -0.5 / scale {
                                continue;
                            }
                            let l_out = srgb_pixel_luma(&actual, extent[0], px, py - 1);
                            let l_px = srgb_pixel_luma(&actual, extent[0], px, py);
                            let l_in = srgb_pixel_luma(&actual, extent[0], px, py + 1);
                            let expected = l_out + (l_in - l_out) * cov;
                            assert!(
                                l_px >= l_out + 0.55 * (l_in - l_out) * cov
                                    && (l_px - expected).abs() <= 0.10,
                                "cap_checker outer AA pixel ({px}, {py}) notched: l_out={l_out:.3} l_px={l_px:.3} l_in={l_in:.3} cov={cov:.3} expected={expected:.3}"
                            );
                            checked_cap_aa += 1;
                        }
                    }
                    assert!(checked_cap_aa >= 4, "expected >= 4 outer cap AA pixels checked, got {checked_cap_aa}");

                    let tip_cx = 28.25f32;
                    let tip_yb = 407.25f32 - 1e-4;
                    let tip_ty0 = tip_yb - 174.0;
                    let half_w = 14.0 * SC + 20.4;
                    let cap_y = 6.0 * SC + 20.4;
                    let tip_x0 = ((tip_cx - half_w) * scale - 1.0).clamp(0.0, extent[0] as f32);
                    let tip_x1 = ((tip_cx + half_w) * scale + 1.0).clamp(0.0, extent[0] as f32);
                    let tip_y0 = ((tip_ty0 - cap_y) * scale - 1.0).clamp(0.0, extent[1] as f32);
                    let tip_y1 = ((tip_yb + cap_y) * scale + 1.0).clamp(0.0, extent[1] as f32);
                    let tip_rail = BackdropRegion::rail(
                        [tip_x0, tip_y0, tip_x1 - tip_x0, tip_y1 - tip_y0],
                        tip_cx,
                        [tip_ty0, tip_yb],
                        tip_ty0 + 40.0,
                        SC,
                        scale,
                        true,
                    );
                    let (tip_tex, tip_view, _) = create_target_with_non_srgb(r.device(), extent, format, "tip origin");
                    let mut tip_presenter = ViewportPresenter::for_surface(&r, format, SdrSurfaceColor::Srgb).unwrap();
                    tip_presenter.set_backdrop(&r, &[tip_rail], BackdropBlurStyle::default(), false);
                    pollster::block_on(tip_presenter.prepare(&r)).unwrap();
                    tip_presenter.present(&r, &tip_view, v, [0.1, 0.1, 0.1, 1.0]).unwrap();
                    let tip_bytes = crate::layer_tests::page_bytes(&r, &tip_tex);
                    let tip_x = (tip_cx * scale - 0.5) as u32;
                    let tip_y = (407.25 * scale - 0.5) as u32;
                    let l_origin = srgb_pixel_luma(&tip_bytes, extent[0], tip_x, tip_y);
                    let l_above = srgb_pixel_luma(&tip_bytes, extent[0], tip_x, tip_y - 1);
                    assert!(
                        (l_origin - l_above).abs() <= 0.05,
                        "Size bottom tip ellipse origin ({tip_x}, {tip_y}) had pinhole: l_origin={l_origin:.3} vs l_above={l_above:.3}"
                    );
                }
            }
        }
    }

    let r = make_rasterizer(extent, scenes[0].1);
    for (edge_name, cx_dp) in [("right_default", vp_w_dp), ("left_swapped", 0.0)] {
        let rails = make_rail_pair(extent, scale, cx_dp, top0, top1, fills, false);
        let mut ref_upright = Vec::new();
        for turns in 0..4u32 {
            let buf_extent = if turns.is_multiple_of(2) { extent } else { [extent[1], extent[0]] };
            let (tex, view_out, _) = create_target_with_non_srgb(r.device(), buf_extent, wgpu::TextureFormat::Rgba8Unorm, "rot");
            let mut presenter = ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8Unorm, SdrSurfaceColor::Srgb).unwrap();
            presenter.set_surface_rotation(turns);
            presenter.set_backdrop(&r, &rails, BackdropBlurStyle::default(), false);
            pollster::block_on(presenter.prepare(&r)).unwrap();
            presenter.present(&r, &view_out, v, [0.12, 0.12, 0.12, 1.0]).unwrap();
            let upright = unrotate_rgba8(&crate::layer_tests::page_bytes(&r, &tex), extent, turns);
            if turns == 0 {
                ref_upright = upright;
            } else {
                let diff = max_rgb_diff(&upright, &ref_upright);
                assert!(diff <= 2, "{edge_name} turn {turns}: rotated output differed by {diff}/255");
            }
        }
    }

    let land_extent = [1688u32, 780u32];
    let land_r = make_rasterizer(land_extent, |x, y| {
        [((x * 255) / 1688) as u8, ((y * 255) / 780) as u8, 160, 255]
    });
    let land_v = ViewState {
        width_px: land_extent[0],
        height_px: land_extent[1],
        document_to_surface: [1., 0., 0., 1., 0., 0.],
    };
    for (theme_name, surround) in [("light", [0.92, 0.92, 0.92, 1.0]), ("dark", [0.08, 0.08, 0.08, 1.0])] {
        for (edge_name, swapped) in [("right_landscape", false), ("left_landscape", true)] {
            let (rails, midpoints) = landscape_phone_rails(land_extent, scale, swapped, fills);
            let (tex, view_out, _) = create_target_with_non_srgb(land_r.device(), land_extent, wgpu::TextureFormat::Rgba8Unorm, "land");
            let mut presenter = ViewportPresenter::for_surface(&land_r, wgpu::TextureFormat::Rgba8Unorm, SdrSurfaceColor::Srgb).unwrap();
            presenter.set_backdrop(&land_r, &rails, BackdropBlurStyle::default(), false);
            pollster::block_on(presenter.prepare(&land_r)).unwrap();
            presenter.present(&land_r, &view_out, land_v, surround).unwrap();
            let bytes = crate::layer_tests::page_bytes(&land_r, &tex);
            assert!(presenter.sharp_rail_bytes() > 0, "{theme_name} {edge_name}");
            for (i, [sample_x, sample_y]) in midpoints.into_iter().enumerate() {
                let idx = ((sample_y * land_extent[0] + sample_x) * 4) as usize;
                assert_eq!(bytes[idx + 3], 255, "{theme_name} {edge_name} rail {i}: rail pixel opaque");
            }
        }
    }
}

#[test]
fn gpu_rail_glass_desktop_and_tablet_unchanged() {
    let extent = [640u32, 480u32];
    let r = make_rasterizer(extent, |x, y| {
        [((x * 255) / 640) as u8, ((y * 255) / 480) as u8, 140, 255]
    });
    let v = ViewState {
        width_px: extent[0],
        height_px: extent[1],
        document_to_surface: [1., 0., 0., 1., 0., 0.],
    };
    let panel = BackdropRegion::rounded([16., 64., 180., 360.], [12.; 4], BackdropRegion::SQUIRCLE)
        .with_contrast([0.98, -0.32, 0.32, 0.05], [0.6, 1., 0., 0.]);
    let header = BackdropRegion::rounded([16., 8., 608., 40.], [10.; 4], BackdropRegion::SQUIRCLE)
        .with_contrast([0.98, -0.32, 0.32, 0.05], [0.6, 3., 0., 0.]);
    let bubble = BackdropRegion::color_bubble([540., 140.], 28., 38., 10., 43f32.to_radians());
    let frosted_knob = BackdropRegion::rounded([220., 180., 28., 12.], [6.; 4], BackdropRegion::SQUIRCLE);
    let regions = [panel, header, bubble, frosted_knob];

    let (tex_a, view_a, _) = create_target_with_non_srgb(r.device(), extent, wgpu::TextureFormat::Rgba8Unorm, "desk_a");
    let mut p_a = ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8Unorm, SdrSurfaceColor::Srgb).unwrap();
    p_a.set_backdrop(&r, &regions, BackdropBlurStyle::default(), false);
    pollster::block_on(p_a.prepare(&r)).unwrap();
    p_a.present(&r, &view_a, v, [0.1, 0.1, 0.1, 1.0]).unwrap();
    assert_eq!(p_a.sharp_rail_bytes(), 0, "desktop/tablet must allocate 0 sharp_rail_tex bytes");
    assert_eq!(p_a.sharp_rail_frames(), [0, 0], "desktop/tablet must run 0 sharp rail passes");

    let (tex_b, view_b, _) = create_target_with_non_srgb(r.device(), extent, wgpu::TextureFormat::Rgba8Unorm, "desk_b");
    let mut p_b = ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8Unorm, SdrSurfaceColor::Srgb).unwrap();
    p_b.set_backdrop(&r, &regions, BackdropBlurStyle::default(), false);
    pollster::block_on(p_b.prepare(&r)).unwrap();
    p_b.present(&r, &view_b, v, [0.1, 0.1, 0.1, 1.0]).unwrap();
    assert_eq!(
        crate::layer_tests::page_bytes(&r, &tex_a),
        crate::layer_tests::page_bytes(&r, &tex_b)
    );
}

#[test]
fn gpu_rail_glass_live_backdrop_partial_redraw_and_caching() {
    let extent = [780u32, 1688u32];
    let scale = 2.0f32;
    let vp_w_dp = extent[0] as f32 / scale;
    let top0 = (extent[1] as f32 / scale - 396.0) * 0.5;
    let top1 = top0 + 204.0;

    let paint_dab = |r: &mut WgpuRasterizer, center: [f32; 2], color: [f32; 4], v: ViewState| {
        let mut dab = crate::layer_tests::dab(color);
        dab.center = layer_core::Point { x: center[0], y: center[1] };
        dab.radii = [24.0, 24.0];
        let scene = r.artwork_frame.as_ref().unwrap().scene.clone();
        let target = scene.view().targets().find(|t| matches!(t, SourceTarget::Paint(_))).unwrap();
        let mut batch = crate::layer_tests::batch(target);
        batch.damage = layer_core::Rect {
            min: layer_core::Point { x: (center[0] - 28.0).max(0.0), y: (center[1] - 28.0).max(0.0) },
            max: layer_core::Point { x: (center[0] + 28.0).min(extent[0] as f32), y: (center[1] + 28.0).min(extent[1] as f32) },
        };
        crate::test_support::submit_ready(
            r,
            FramePacket {
                view: v,
                dabs: &[dab],
                dab_batches: &[batch],
                composite_all: false,
                ..crate::test_support::packet(scene.view(), extent)
            },
        )
        .unwrap();
    };

    for (edge_name, docked_cx, popped_cx, pan_dx, under_x) in [
        ("right_default", vp_w_dp, vp_w_dp - 28.0, -40.0, extent[0] as f32 - 14.0),
        ("left_swapped", 0.0, 28.0, 40.0, 14.0),
    ] {
        let mut r = make_rasterizer(extent, |x, _| {
            if x < extent[0] / 2 { [220, 210, 200, 255] } else { [50, 90, 140, 255] }
        });
        let (tex, view_out, _) = create_target_with_non_srgb(r.device(), extent, wgpu::TextureFormat::Rgba8Unorm, edge_name);
        let mut presenter = ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8Unorm, SdrSurfaceColor::Srgb).unwrap();
        presenter.set_target_retention(TargetRetention::Kept);

        let top_panel = BackdropRegion::rounded([100., 24., 180., 64.], [12.; 4], BackdropRegion::SQUIRCLE);
        let make_regions = |cx: f32, fills: [f32; 2]| {
            let [r0, r1] = make_rail_pair(extent, scale, cx, top0, top1, fills, false);
            vec![top_panel, r0, r1]
        };
        let v0 = ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };

        presenter.set_backdrop(&r, &make_regions(docked_cx, [0.2, 0.5]), BackdropBlurStyle::default(), false);
        pollster::block_on(presenter.prepare(&r)).unwrap();
        presenter.present(&r, &view_out, v0, [0.1, 0.1, 0.1, 1.0]).unwrap();
        assert_eq!(presenter.sharp_rail_frames()[0], 1, "{edge_name}: initial capture");
        assert!(presenter.sharp_rail_bytes() > 0);
        let blur_after_init = presenter.backdrop_frames()[0];

        presenter.present(&r, &view_out, v0, [0.1, 0.1, 0.1, 1.0]).unwrap();
        assert_eq!(presenter.sharp_rail_frames()[0], 1, "{edge_name}: idle must do 0 sharp pre-passes");
        assert_eq!(presenter.backdrop_frames()[0], blur_after_init, "{edge_name}: idle must do 0 blur work");

        let before_scrub = crate::layer_tests::page_bytes(&r, &tex);
        presenter.set_backdrop(&r, &make_regions(docked_cx, [0.8, 0.5]), BackdropBlurStyle::default(), false);
        presenter.present(&r, &view_out, v0, [0.1, 0.1, 0.1, 1.0]).unwrap();
        let after_scrub = crate::layer_tests::page_bytes(&r, &tex);
        assert_eq!(presenter.sharp_rail_frames()[0], 1, "{edge_name}: knob scrub must do 0 sharp pre-passes");
        assert_eq!(presenter.backdrop_frames()[0], blur_after_init, "{edge_name}: knob scrub must do 0 blur work");
        assert_ne!(before_scrub, after_scrub, "{edge_name}: knob scrub must repaint rail + shadow/caustic");

        let step1_cx = docked_cx + (popped_cx - docked_cx) * 0.2;
        presenter.set_backdrop(&r, &make_regions(step1_cx, [0.8, 0.5]), BackdropBlurStyle::default(), false);
        presenter.present(&r, &view_out, v0, [0.1, 0.1, 0.1, 1.0]).unwrap();
        let sharp_after_pop_start = presenter.sharp_rail_frames()[0];
        for t in [0.5f32, 1.0, 0.6, 0.0] {
            let cx = docked_cx + (popped_cx - docked_cx) * t;
            presenter.set_backdrop(&r, &make_regions(cx, [0.8, 0.5]), BackdropBlurStyle::default(), false);
            presenter.present(&r, &view_out, v0, [0.1, 0.1, 0.1, 1.0]).unwrap();
            assert_eq!(
                presenter.sharp_rail_frames()[0],
                sharp_after_pop_start,
                "{edge_name}: pop/dock frame t={t} must reuse pre-captured popped envelope"
            );
        }

        let sharp_before_pan = presenter.sharp_rail_frames()[0];
        let blur_reused_before_pan = presenter.backdrop_frames()[1];
        let mut prev_pan_bytes = Vec::new();
        for step in 1..=3 {
            let dx = pan_dx * step as f32;
            let zoom = 1.0 + 0.05 * step as f32;
            let v_pan = ViewState {
                width_px: extent[0],
                height_px: extent[1],
                document_to_surface: [zoom, 0., 0., zoom, dx, 0.],
            };
            presenter.present(&r, &view_out, v_pan, [0.1, 0.1, 0.1, 1.0]).unwrap();
            assert_eq!(
                presenter.sharp_rail_frames()[0],
                sharp_before_pan + step,
                "{edge_name}: pan/pinch frame {step} must refresh sharp rail strip live"
            );
            let now_bytes = crate::layer_tests::page_bytes(&r, &tex);
            if !prev_pan_bytes.is_empty() {
                assert_ne!(now_bytes, prev_pan_bytes);
            }
            prev_pan_bytes = now_bytes;
        }
        assert!(
            presenter.backdrop_frames()[1] > blur_reused_before_pan,
            "{edge_name}: pan/pinch must reuse reprojected backdrop blur for non-rail glass"
        );

        presenter.present(&r, &view_out, v0, [0.1, 0.1, 0.1, 1.0]).unwrap();
        let regions_hold = make_regions(docked_cx, [0.8, 0.5]);
        presenter.set_backdrop(&r, &regions_hold, BackdropBlurStyle::default(), true);
        let blur_before_away = presenter.backdrop_frames()[0];
        let sharp_before_away = presenter.sharp_rail_frames()[0];
        paint_dab(&mut r, [extent[0] as f32 * 0.5, extent[1] as f32 * 0.5], [1.0, 0.0, 0.0, 1.0], v0);
        presenter.present(&r, &view_out, v0, [0.1, 0.1, 0.1, 1.0]).unwrap();
        assert_eq!(presenter.backdrop_frames()[0], blur_before_away, "{edge_name}: painting away from rails must do 0 blur work");
        assert_eq!(presenter.sharp_rail_frames()[0], sharp_before_away, "{edge_name}: painting away from rails must do 0 sharp work");

        let before_under = crate::layer_tests::page_bytes(&r, &tex);
        let rail_mid_y = (top0 + 96.0) * scale;
        paint_dab(&mut r, [under_x, rail_mid_y], [0.0, 1.0, 0.0, 1.0], v0);
        presenter.present(&r, &view_out, v0, [0.1, 0.1, 0.1, 1.0]).unwrap();
        let after_under = crate::layer_tests::page_bytes(&r, &tex);
        assert_eq!(presenter.backdrop_frames()[0], blur_before_away, "{edge_name}: painting under rail must keep non-rail blur held");
        assert!(presenter.sharp_rail_frames()[0] > sharp_before_away, "{edge_name}: painting under rail must update sharp strip partially");
        assert_ne!(before_under, after_under, "{edge_name}: rail glass must reflect stroke immediately while held");

        presenter.set_backdrop(&r, &[], BackdropBlurStyle::default(), false);
        for _ in 0..9 {
            presenter.present(&r, &view_out, v0, [0.1, 0.1, 0.1, 1.0]).unwrap();
        }
        assert_eq!(presenter.sharp_rail_bytes(), 0, "{edge_name}: sharp_rail_tex must evict after idle frames");
    }
}

#[test]
fn gpu_rail_glass_cursor_and_size_preview_z_order() {
    let extent = [780u32, 1688u32];
    let scale = 2.0f32;
    let vp_w_dp = extent[0] as f32 / scale;
    let cx_dp = vp_w_dp - 28.0;
    let top0 = 224.0;
    let top1 = 428.0;
    let r = make_rasterizer(extent, |x, y| {
        [((x * 200) / 780 + 30) as u8, ((y * 180) / 1688 + 40) as u8, 150, 255]
    });
    let v = ViewState {
        width_px: extent[0],
        height_px: extent[1],
        document_to_surface: [1., 0., 0., 1., 0., 0.],
    };
    let [r0, r1] = make_rail_pair(extent, scale, cx_dp, top0, top1, [0.5, 0.5], false);

    let cursor_x_dp = cx_dp - 8.0 * SC - 4.0;
    let cursor_y0_dp = top0 + 24.0;
    let cursor_y1_dp = top0 + 56.0;
    let cursor = [layer_render::CursorSegment {
        from: [cursor_x_dp, cursor_y0_dp],
        to: [cursor_x_dp, cursor_y1_dp],
        distance: 0.0,
        marker: 1.0,
        scale: 1.0,
    }];
    let render_cursor = |with_rails: bool| {
        let (tex, view_out, _) = create_target_with_non_srgb(r.device(), extent, wgpu::TextureFormat::Rgba8Unorm, "cursor");
        let mut p = ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8Unorm, SdrSurfaceColor::Srgb).unwrap();
        p.set_cursor(r.device(), &cursor, crate::OutputScale::new(scale as f64));
        if with_rails {
            p.set_backdrop(&r, &[r0, r1], BackdropBlurStyle::default(), false);
        }
        pollster::block_on(p.prepare(&r)).unwrap();
        p.present(&r, &view_out, v, [0.1, 0.1, 0.1, 1.0]).unwrap();
        crate::layer_tests::page_bytes(&r, &tex)
    };
    let without_rails = render_cursor(false);
    let with_rails = render_cursor(true);
    let cx_px = (cursor_x_dp * scale).round() as u32;
    for py in ((cursor_y0_dp + 4.0) * scale) as u32..((cursor_y1_dp - 4.0) * scale) as u32 {
        let idx = ((py * extent[0] + cx_px) * 4) as usize;
        assert_eq!(
            &with_rails[idx..idx + 4],
            &without_rails[idx..idx + 4],
            "brush cursor 4 dp outside rail silhouette at ({cx_px}, {py}) must equal no-rails output"
        );
    }

    let thumb_y_dp = r0.radii[3];
    let popup_x = (cx_dp - 14.0 * SC - 96.0) * scale;
    let popup_y = (thumb_y_dp - 48.0) * scale;
    let popup_w = 104.0 * scale;
    let popup_h = 96.0 * scale;
    let popup = BackdropRegion::rounded([popup_x, popup_y, popup_w, popup_h], [12.; 4], BackdropRegion::SQUIRCLE);
    let render_popup = |regions: &[BackdropRegion]| {
        let (tex, view_out, _) = create_target_with_non_srgb(r.device(), extent, wgpu::TextureFormat::Rgba8Unorm, "popup");
        let mut p = ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8Unorm, SdrSurfaceColor::Srgb).unwrap();
        p.set_backdrop(&r, regions, BackdropBlurStyle::default(), false);
        pollster::block_on(p.prepare(&r)).unwrap();
        p.present(&r, &view_out, v, [0.1, 0.1, 0.1, 1.0]).unwrap();
        crate::layer_tests::page_bytes(&r, &tex)
    };
    let popup_alone = render_popup(&[popup]);
    let popup_over_rails = render_popup(&[r0, r1, popup]);
    let x0 = (popup_x + 14.0) as u32;
    let x1 = (popup_x + popup_w - 14.0) as u32;
    let y0 = (popup_y + 14.0) as u32;
    let y1 = (popup_y + popup_h - 14.0) as u32;
    for py in y0..y1 {
        for px in x0..x1 {
            let idx = ((py * extent[0] + px) * 4) as usize;
            assert_eq!(
                &popup_over_rails[idx..idx + 4],
                &popup_alone[idx..idx + 4],
                "size preview popup over thumb region at ({px}, {py}) must match without rails"
            );
        }
    }
    let mid_y = (thumb_y_dp * scale) as u32;
    for px in (popup_x + 2.0) as u32..(popup_x + popup_w - 2.0) as u32 {
        let idx = ((mid_y * extent[0] + px) * 4) as usize;
        assert_eq!(
            &popup_over_rails[idx..idx + 4],
            &popup_alone[idx..idx + 4],
            "size preview popup mid row at ({px}, {mid_y}) must match without rails"
        );
    }

    let land_extent = [1688u32, 780u32];
    let land_r = make_rasterizer(land_extent, |x, y| {
        [((x * 190) / 1688 + 40) as u8, ((y * 170) / 780 + 50) as u8, 165, 255]
    });
    let land_v = ViewState {
        width_px: land_extent[0],
        height_px: land_extent[1],
        document_to_surface: [1., 0., 0., 1., 0., 0.],
    };
    let (land_layout, land_rails, _) = landscape_phone_rails_with_controls(
        land_extent,
        scale,
        false,
        [0.0, 172.0],
        [0, 3],
        [0.5, 0.5],
    );
    let pill = land_layout.window_pills[1].expect("right caption pill");
    assert!(land_layout.size.y >= pill.y + pill.height + layer_ui::PhoneLayout::WINDOW_PILL_GAP);
    let pill_x = pill.x * scale;
    let pill_y = pill.y * scale;
    let pill_w = pill.width * scale;
    let pill_h = pill.height * scale;
    let rail0_top_cap_px = (land_rails[0].radii[1] - 1.0 * land_rails[0].shape[2]) * scale;
    assert!(rail0_top_cap_px - 3.2 * 6.0 * scale < pill_y + pill_h);
    let caption_pill = BackdropRegion::rounded([pill_x, pill_y, pill_w, pill_h], [20.; 4], BackdropRegion::SQUIRCLE);
    let render_land = |regions: &[BackdropRegion]| {
        let (tex, view_out, _) = create_target_with_non_srgb(land_r.device(), land_extent, wgpu::TextureFormat::Rgba8Unorm, "land_pill");
        let mut p = ViewportPresenter::for_surface(&land_r, wgpu::TextureFormat::Rgba8Unorm, SdrSurfaceColor::Srgb).unwrap();
        p.set_backdrop(&land_r, regions, BackdropBlurStyle::default(), false);
        pollster::block_on(p.prepare(&land_r)).unwrap();
        p.present(&land_r, &view_out, land_v, [0.1, 0.1, 0.1, 1.0]).unwrap();
        crate::layer_tests::page_bytes(&land_r, &tex)
    };
    let pill_alone = render_land(&[caption_pill]);
    let pill_with_rails = render_land(&[caption_pill, land_rails[0], land_rails[1]]);
    let corner_x0 = (pill_x + pill_w - 48.0) as u32;
    let corner_x1 = (pill_x + pill_w - 2.0) as u32;
    let corner_y0 = (pill_y + pill_h - 32.0) as u32;
    let corner_y1 = (pill_y + pill_h - 2.0) as u32;
    let mut checked_corner = 0u32;
    for py in corner_y0..=corner_y1 {
        for px in corner_x0..=corner_x1 {
            let dx = ((px as f32 + 0.5) - (pill_x + pill_w - 20.0)).max(0.0) / 20.0;
            let dy = ((py as f32 + 0.5) - (pill_y + pill_h - 20.0)).max(0.0) / 20.0;
            if layer_render::CAPY_CORNER_CURVE.norm(dx, dy) > 0.90 {
                continue;
            }
            let idx = ((py * land_extent[0] + px) * 4) as usize;
            assert_eq!(
                &pill_with_rails[idx..idx + 4],
                &pill_alone[idx..idx + 4],
                "landscape caption pill lower-right corner at ({px}, {py}) must not be notched by rail shadow band"
            );
            checked_corner += 1;
        }
    }
    assert!(checked_corner >= 400, "expected >= 400 pill lower-right pixels verified, got {checked_corner}");
}

#[test]
fn gpu_rail_glass_settled_alpha_one_and_fade_monotonic() {
    let extent = [780u32, 1688u32];
    let scale = 2.0f32;
    let vp_w_dp = extent[0] as f32 / scale;
    let vp_h_dp = extent[1] as f32 / scale;
    let top0 = (vp_h_dp - 396.0) * 0.5;
    let top1 = top0 + 204.0;
    let v = ViewState {
        width_px: extent[0],
        height_px: extent[1],
        document_to_surface: [1., 0., 0., 1., 0., 0.],
    };
    type ScenePaint = fn(u32, u32) -> [u8; 4];
    let scenes: [(&str, [f32; 4], ScenePaint); 4] = [
        ("light_flat", [0.92, 0.92, 0.92, 1.0], |_, _| [228, 228, 228, 255]),
        ("dark_flat", [0.10, 0.10, 0.11, 1.0], |_, _| [42, 43, 46, 255]),
        ("light_photo", [0.92, 0.92, 0.92, 1.0], |x, y| {
            let fx = x as f32 / 780.0;
            let fy = y as f32 / 1688.0;
            let band = (((x / 18) ^ (y / 22)) & 1) as f32;
            [
                (170.0 + 60.0 * fx + 18.0 * band).min(255.0) as u8,
                (145.0 + 75.0 * (1.0 - fy) + 12.0 * band).min(255.0) as u8,
                (125.0 + 95.0 * fx - 20.0 * band).clamp(0.0, 255.0) as u8,
                255,
            ]
        }),
        ("dark_photo", [0.10, 0.10, 0.11, 1.0], |x, y| {
            let fx = x as f32 / 780.0;
            let fy = y as f32 / 1688.0;
            let band = (((x / 16) + (y / 20)) % 2) as f32;
            [
                (36.0 + 68.0 * fx + 24.0 * band) as u8,
                (30.0 + 52.0 * (1.0 - fy) + 18.0 * band) as u8,
                (44.0 + 70.0 * fy + 14.0 * band) as u8,
                255,
            ]
        }),
    ];

    let srgb_to_lin = |v: f32| -> f32 {
        let x = v / 255.0;
        if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
    };
    let lin_to_srgb = |x: f32| -> f32 {
        let c = x.clamp(0.0, 1.0);
        let s = if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
        s * 255.0
    };

    for format in [wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureFormat::Bgra8UnormSrgb] {
        let new_src = shader_source(format, SdrSurfaceColor::Srgb);
        let main_src = new_src
            .replace("min(d0, d1) * px_per_dp < 0.5", "min(d0, d1) * px_per_dp <= -0.5");
        assert!(main_src.contains("min(d0, d1) * px_per_dp <= -0.5"));

        for &(name, surround, paint) in &scenes {
            let r = make_rasterizer(extent, paint);
            let cx_dp = vp_w_dp - 28.0;
            let base_rails = make_rail_pair(extent, scale, cx_dp, top0, top1, [0.55, 0.45], false);

            let (bare_tex, bare_view, bare_sample_view) = create_target_with_non_srgb(r.device(), extent, format, "bare");
            let mut bare_presenter = ViewportPresenter::for_surface(&r, format, SdrSurfaceColor::Srgb).unwrap();
            pollster::block_on(bare_presenter.prepare(&r)).unwrap();
            bare_presenter.present(&r, &bare_view, v, surround).unwrap();
            let bare_bytes = crate::layer_tests::page_bytes(&r, &bare_tex);

            let render_alpha = |alpha: f32| -> (Vec<u8>, Option<wgpu::Texture>) {
                let mut rails = base_rails;
                for reg in &mut rails {
                    reg.shape[1] = alpha;
                }
                let (tex, view_out, _) = create_target_with_non_srgb(r.device(), extent, format, "fade");
                let mut p = ViewportPresenter::for_surface(&r, format, SdrSurfaceColor::Srgb).unwrap();
                p.set_backdrop(&r, &rails, BackdropBlurStyle::default(), false);
                pollster::block_on(p.prepare(&r)).unwrap();
                p.present(&r, &view_out, v, surround).unwrap();
                let blur_tex = p.backdrop_cache_texture();
                (crate::layer_tests::page_bytes(&r, &tex), blur_tex)
            };

            let (alpha0_bytes, _) = render_alpha(0.0);
            assert_eq!(alpha0_bytes, bare_bytes, "{format:?} {name}: alpha=0 must leave live canvas bit-identical");

            let (settled_bytes, blur_tex) = render_alpha(1.0);
            let blur_tex = blur_tex.expect("rail blur cache populated");
            let groups = compute_rail_groups(&base_rails, extent, 0);
            assert_eq!(groups.len(), 1);
            let strip = compute_rail_strip_rect(&groups, extent, extent, 0, RAIL_REFRACTION_MAX_PULL_DP).unwrap().0;
            let uniforms = build_rail_uniforms(
                &groups,
                extent,
                0,
                PixelRect::new(0, 0, extent[0], extent[1]),
                extent,
                [blur_tex.size().width, blur_tex.size().height],
            );

            let device = r.device();
            let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("rail compare bgl"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 4,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            });
            let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("rail compare pl"),
                bind_group_layouts: &[Some(&bgl)],
                immediate_size: 0,
            });
            let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            });
            let u_bytes = unsafe {
                std::slice::from_raw_parts(
                    (&uniforms[0] as *const crate::backdrop_blur::RailGlassUniform).cast::<u8>(),
                    std::mem::size_of::<crate::backdrop_blur::RailGlassUniform>(),
                )
            };
            let u_buf = wgpu::util::DeviceExt::create_buffer_init(device, &wgpu::util::BufferInitDescriptor {
                label: Some("rail compare u"),
                contents: u_bytes,
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let blur_view = if format.is_srgb() {
                blur_tex.create_view(&wgpu::TextureViewDescriptor {
                    format: Some(format.remove_srgb_suffix()),
                    ..Default::default()
                })
            } else {
                blur_tex.create_view(&Default::default())
            };
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("rail compare bg"),
                layout: &bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&blur_view) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&sampler) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&bare_sample_view) },
                    wgpu::BindGroupEntry { binding: 4, resource: u_buf.as_entire_binding() },
                ],
            });
            let run_shader = |src: &str, label: &str| -> Vec<u8> {
                let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some(label),
                    source: wgpu::ShaderSource::Wgsl(src.into()),
                });
                let make_pipe = |entry: &str| {
                    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                        label: Some(entry),
                        layout: Some(&pl),
                        vertex: wgpu::VertexState {
                            module: &module,
                            entry_point: Some("rail_glass_vertex"),
                            compilation_options: Default::default(),
                            buffers: &[],
                        },
                        fragment: Some(wgpu::FragmentState {
                            module: &module,
                            entry_point: Some(entry),
                            compilation_options: Default::default(),
                            targets: &[Some(wgpu::ColorTargetState {
                                format,
                                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                                write_mask: wgpu::ColorWrites::ALL,
                            })],
                        }),
                        primitive: Default::default(),
                        depth_stencil: None,
                        multisample: Default::default(),
                        multiview_mask: None,
                        cache: None,
                    })
                };
                let shadow_pipe = make_pipe("rail_shadow_fragment");
                let glass_pipe = make_pipe("rail_glass_fragment");
                let (out_tex, out_view, _) = create_target_with_non_srgb(device, extent, format, label);
                let mut enc = device.create_command_encoder(&Default::default());
                enc.copy_texture_to_texture(
                    bare_tex.as_image_copy(),
                    out_tex.as_image_copy(),
                    wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
                );
                {
                    let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some(label),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &out_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    pass.set_bind_group(0, &bg, &[]);
                    pass.set_pipeline(&shadow_pipe);
                    pass.draw(0..6, 0..groups[0].quads.len() as u32);
                    pass.set_pipeline(&glass_pipe);
                    pass.draw(0..6, 0..groups[0].quads.len() as u32);
                }
                r.queue().submit([enc.finish()]);
                crate::layer_tests::page_bytes(&r, &out_tex)
            };

            let new_settled_bytes = run_shader(&new_src, "new settled");
            let main_settled_bytes = run_shader(&main_src, "main settled");
            assert_eq!(
                new_settled_bytes, main_settled_bytes,
                "{format:?} {name}: settled alpha=1.0 rails must be pixel-identical to origin/main (max_diff={}/255)",
                max_rgb_diff(&new_settled_bytes, &main_settled_bytes)
            );
            assert!(
                max_rgb_diff(&settled_bytes, &main_settled_bytes) <= 1,
                "{format:?} {name}: presenter alpha=1.0 rails must match origin/main within 1/255 (max_diff={}/255)",
                max_rgb_diff(&settled_bytes, &main_settled_bytes)
            );

            let (alpha35_bytes, _) = render_alpha(0.35);
            let (alpha70_bytes, _) = render_alpha(0.70);
            let mut checked_changed = 0u32;
            for py in strip.min_y()..strip.max_y() {
                for px in strip.min_x()..strip.max_x() {
                    let o = ((py * extent[0] + px) * 4) as usize;
                    for c in 0..3 {
                        let b0 = bare_bytes[o + c] as f32;
                        let b1 = settled_bytes[o + c] as f32;
                        let m35 = alpha35_bytes[o + c] as f32;
                        let m70 = alpha70_bytes[o + c] as f32;
                        let (exp35, exp70) = if format.is_srgb() {
                            let l0 = srgb_to_lin(b0);
                            let l1 = srgb_to_lin(b1);
                            (lin_to_srgb(l0 + (l1 - l0) * 0.35), lin_to_srgb(l0 + (l1 - l0) * 0.70))
                        } else {
                            (b0 + (b1 - b0) * 0.35, b0 + (b1 - b0) * 0.70)
                        };
                        assert!(
                            (m35 - exp35).abs() <= 2.0 && (m70 - exp70).abs() <= 2.0,
                            "{format:?} {name} ({px},{py}) ch={c}: fade non-linear/halo (bare={b0} a35={m35} exp35={exp35:.1} a70={m70} exp70={exp70:.1} settled={b1})"
                        );
                        if (b1 - b0).abs() >= 10.0 {
                            checked_changed += 1;
                            let lo = b0.min(b1) - 1.0;
                            let hi = b0.max(b1) + 1.0;
                            assert!(
                                (lo..=hi).contains(&m35) && (lo..=hi).contains(&m70),
                                "{format:?} {name} ({px},{py}) ch={c}: fade overshot endpoints ({b0} -> {m35} -> {m70} -> {b1})"
                            );
                        }
                    }
                }
            }
            assert!(checked_changed > 500, "{format:?} {name}: expected > 500 active rail+shadow pixels verified, got {checked_changed}");
        }
    }
}
