use super::*;
use super::ordered_tip::{close, ordered, sample};

fn fixed(mode: GrainBlendMode, depth: f32) -> DabStyle {
    let mut style = ordered(BrushAccumulation::Flow);
    style.grain = Some(BrushGrain {
        placement: GrainPlacement::PerStroke, depth, scale: 1., mode,
        texture: Some(AssetId::from("test:fixed")), ..Default::default()
    });
    style
}

fn alpha(style: DabStyle, weights: &[f32], value: u8) -> f32 {
    let dabs: Vec<_> = weights.iter().map(|&w| {
        let mut d = make_dab([32.5; 2], 16., [1.; 4], w, 1.);
        d.material[0] = style.grain.as_ref().unwrap().depth;
        d
    }).collect();
    let id = style.grain.as_ref().unwrap().texture.clone().unwrap();
    let pixels = sample(style, &dabs, Some((&id, 256, &vec![value; 65536])));
    pixel_at(&pixels, 64, 32, 32)[3]
}

#[test]
fn fixed_has_zero_start_and_uses_source_width() {
    let mut style = fixed(GrainBlendMode::Multiply, 1.);
    style.grain.as_mut().unwrap().offset_jitter = true;
    let (tile, _, level) = stroke_grain_transform(&style, crate::paper::Grain::FLAT,
        [256, 256], Some(339));
    close(tile[0], 256. / std::f32::consts::SQRT_2);
    close(tile[1], tile[0]);
    close(tile[2], 0.);
    close(tile[3], 0.);
    close(level, 0.5);
}

#[test]
fn fixed_once_after_overlap() {
    let style = fixed(GrainBlendMode::Multiply, 1.);
    close(alpha(style, &[0.5, 0.5], 85), 0.25);
}

#[test]
fn moving_before_overlap() {
    let mut style = fixed(GrainBlendMode::Multiply, 1.);
    style.grain.as_mut().unwrap().placement = GrainPlacement::Moving;
    close(alpha(style, &[0.5, 0.5], 85), 11. / 36.);
}

#[test]
fn positive_contrast_has_linear_gain() {
    let mut style = fixed(GrainBlendMode::Multiply, 1.);
    let g = style.grain.as_mut().unwrap();
    g.contrast = 0.75;
    g.brightness = 0.1;
    close(alpha(style, &[1.], 85), 0.6 - 1.75 / 6.);
}

#[test]
fn height_uses_depth_in_the_intercept() {
    let style = fixed(GrainBlendMode::Height, 0.05);
    close(alpha(style, &[1.], 85), 0.6 - 1. / 3.);
}

#[test]
fn linear_height_keeps_the_upper_branch() {
    let style = fixed(GrainBlendMode::LinearHeight, 0.05);
    close(alpha(style, &[1.], 85), 0.4);
}

#[test]
fn low_coverage_rise_is_limited() {
    let style = fixed(GrainBlendMode::Overlay, 1.);
    let a = 1. / 255.;
    let actual = alpha(style, &[a], 255);
    assert!((actual - 1.25 * a).abs() < 0.00025, "{actual}");
}

fn render_ordered_strip(
    extent: [u32; 2],
    style: DabStyle,
    dabs: &[Dab],
    texture: (&AssetId, u32, &[u8]),
    underlay: Option<(DabStyle, &[Dab])>,
) -> Vec<[f32; 4]> {
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color);
    let mut renderer = WgpuRasterizer::new_native_headless(color).unwrap();
    renderer.prepare_asset(texture.0, HostImage {
        width: texture.1, height: texture.1, stride: texture.1, format: PixelFormat::R8Unorm, bytes: texture.2,
    }).unwrap();
    if let Some((base_style, base_dabs)) = underlay {
        let base_batch = make_batch(target(&doc), 1, DabBatchKind::Persistent, true, true,
            0, base_dabs.len() as u32, base_style, extent);
        submit_settled(&mut renderer, FramePacket {
            dabs: base_dabs, dab_batches: &[base_batch], commit_rasters: true, ..packet(doc.scene(), extent)
        });
    }
    let batch = make_batch(target(&doc), 2, DabBatchKind::Persistent, true, true,
        0, dabs.len() as u32, style, extent);
    submit_settled(&mut renderer, FramePacket {
        dabs, dab_batches: &[batch], ..packet(doc.scene(), extent)
    });
    canonical_pixels(&mut renderer)
}

#[test]
fn wet_moving_grain_stays_on_canvas_like_dry() {
    let extent = [128, 64];
    let id = AssetId::from("test:moving_stripes");
    let stripes: Vec<u8> = (0..256 * 256).map(|i| if ((i % 256) / 32) % 2 == 0 { 255 } else { 0 }).collect();
    let mut dry = ordered(BrushAccumulation::Flow);
    dry.diameter = 32.0;
    dry.spacing = 0.125;
    dry.grain = Some(BrushGrain {
        placement: GrainPlacement::Moving, depth: 1.0, scale: 1.0, mode: GrainBlendMode::Multiply,
        texture: Some(id.clone()), ..Default::default()
    });
    let mut wet = dry.clone();
    wet.wet_mix = layer_core::BrushWetMix {
        dilution: 0.4, pull: 0.6, charge: 1.0, attack: 1.0, ..Default::default()
    };
    let dabs: Vec<Dab> = (0..21).map(|i| {
        let x = 24.5 + i as f32 * 4.0;
        let mut d = make_dab([x, 32.5], 16.0, [0.2, 0.4, 0.9, 1.0], 0.5, 1.0);
        d.dilution = 0.4;
        d.material = [1.0, 0.6, 1.0, 0.0];
        d.contact = [1.0, 0.0, (x - 24.5) / 32.0, 0.0];
        d.previous[1] = x - 24.5;
        d.previous_contact[3] = 1.0;
        d
    }).collect();

    let dry_px = render_ordered_strip(extent, dry.clone(), &dabs, (&id, 256, &stripes), None);
    let wet_px = render_ordered_strip(extent, wet.clone(), &dabs, (&id, 256, &stripes), None);
    let (mut dark_checked, mut bright_checked) = (0usize, 0usize);
    for x in 32..96 {
        let da = pixel_at(&dry_px, 128, x, 32)[3];
        let wa = pixel_at(&wet_px, 128, x, 32)[3];
        if da < 0.05 {
            dark_checked += 1;
            assert!(wa < 0.05, "x={x}: dry={da}, wet={wa}");
        } else if da > 0.7 {
            bright_checked += 1;
            assert!(wa > 0.4, "x={x}: dry={da}, wet={wa}");
        }
    }
    assert!(dark_checked >= 12 && bright_checked >= 12, "dark={dark_checked} bright={bright_checked}");

    let guide = layer_core::Symmetry {
        center: layer_core::Point { x: 64.0, y: 32.0 },
        axis: layer_core::Point { x: 0.0, y: 1.0 },
        mode: layer_core::SymmetryMode::Mirror,
        sections: 2,
    };
    let mut wet_sym = wet;
    wet_sym.symmetry = Some(layer_render::DabSymmetry { guide, placed: false });
    let mut sym_dabs = Vec::new();
    for i in 0..9 {
        let x = 16.5 + i as f32 * 4.0;
        let mut d = make_dab([x, 32.5], 12.0, [0.2, 0.4, 0.9, 1.0], 0.5, 1.0);
        d.dilution = 0.4;
        d.material = [1.0, 0.6, 1.0, 0.0];
        d.contact = [1.0, 0.0, (x - 16.5) / 32.0, 0.0];
        d.previous[1] = x - 16.5;
        d.previous_contact[3] = 1.0;
        sym_dabs.extend(wet_sym.placements(d));
    }
    wet_sym.symmetry = Some(layer_render::DabSymmetry { guide, placed: true });
    let sym_px = render_ordered_strip(extent, wet_sym, &sym_dabs, (&id, 256, &stripes), None);
    for x in 16..48 {
        let left = pixel_at(&sym_px, 128, x, 32)[3];
        let right = pixel_at(&sym_px, 128, 127 - x, 32)[3];
        assert!((left - right).abs() < 0.01, "x={x}: left={left}, right={right}");
    }
}

#[test]
fn wet_ordered_moving_grain_offset_does_not_act_as_pickup_tilt_fade() {
    let extent = [128, 64];
    let id = AssetId::from("test:moving_flat");
    let flat = vec![255u8; 256 * 256];
    let mut base = ordered(BrushAccumulation::Max);
    base.diameter = 32.0;
    let base_dabs: Vec<Dab> = (0..9).map(|i| {
        make_dab([48.5 + i as f32 * 4.0, 32.5], 16.0, [0.95, 0.05, 0.05, 1.0], 1.0, 1.0)
    }).collect();

    let mut wet = ordered(BrushAccumulation::Flow);
    wet.diameter = 32.0;
    wet.spacing = 0.125;
    wet.grain = Some(BrushGrain {
        placement: GrainPlacement::Moving, depth: 1.0, scale: 1.0, mode: GrainBlendMode::Multiply,
        texture: Some(id.clone()), ..Default::default()
    });
    wet.wet_mix = layer_core::BrushWetMix {
        dilution: 0.8, pull: 0.9, charge: 1.0, attack: 1.0, ..Default::default()
    };

    let make_stroke = |offset_px: f32| -> Vec<Dab> {
        (0..15).map(|i| {
            let x = 44.5 + i as f32 * 4.0;
            let mut d = make_dab([x, 32.5], 16.0, [0.05, 0.1, 0.95, 1.0], 0.8, 1.0);
            d.dilution = 0.8;
            d.material = [1.0, 0.9, 1.0, 0.0];
            d.contact = [1.0, 0.0, (x - 44.5) / 32.0, 0.0];
            d.previous[1] = offset_px + (x - 44.5);
            d.previous_contact[3] = 1.0;
            d
        }).collect()
    };

    let zero_px = render_ordered_strip(extent, wet.clone(), &make_stroke(0.0), (&id, 256, &flat), Some((base.clone(), &base_dabs)));
    let shifted_px = render_ordered_strip(extent, wet, &make_stroke(200.0), (&id, 256, &flat), Some((base, &base_dabs)));
    let mut max_diff = 0.0f32;
    for (a, b) in zero_px.iter().zip(&shifted_px) {
        for c in 0..4 {
            max_diff = max_diff.max((a[c] - b[c]).abs());
        }
    }
    assert!(max_diff < 1e-4, "max pixel diff with uniform grain offset={max_diff}");
}
