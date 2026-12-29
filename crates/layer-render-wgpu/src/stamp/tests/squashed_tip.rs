use super::*;
use layer_core::{BrushSecond, BrushWetMix, ColorMixSpace, SecondBrushJoin, authored::PaintBase, color::source::rgba8_source};

const EXTENT: [u32; 2] = [320, 320];

fn upload_tip(r: &mut WgpuRasterizer, name: &str, bytes: &[u8], side: u32) -> AssetId {
    let id = AssetId::from(name);
    r.prepare_asset(&id, HostImage { width: side, height: side, stride: side, format: PixelFormat::R8Unorm, bytes }).unwrap();
    id
}

fn stripe_tip(side: u32, period: u32, vertical: bool, low: u8) -> Vec<u8> {
    let half = (period / 2).max(1);
    (0..side).flat_map(|y| {
        (0..side).map(move |x| if (if vertical { x } else { y } / half).is_multiple_of(2) { 255 } else { low })
    }).collect()
}

fn range_along(sample: impl Fn(f32) -> f32, span: i32) -> (f32, f32) {
    (-span..=span).fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), i| {
        let v = sample(i as f32);
        (lo.min(v), hi.max(v))
    })
}

fn assert_lines(label: &str, long_sample: impl Fn(f32) -> f32, short_sample: Option<&dyn Fn(f32) -> f32>) {
    let (lo, hi) = range_along(long_sample, 22);
    assert!(hi - lo > 0.50, "{label} long contrast too low: lo={lo:.3} hi={hi:.3}");
    if let Some(short) = short_sample {
        let (slo, shi) = range_along(short, 4);
        assert!(shi - slo < 0.20 && slo > 0.30 && shi < 0.70, "{label} short axis aliased: lo={slo:.3} hi={shi:.3}");
    }
}

fn alpha_at(px: &[[f32; 4]], width: u32, x: f32, y: f32) -> f32 {
    px[y.round().max(0.0) as usize * width as usize + x.round().max(0.0) as usize][3]
}

fn render_stroke(r: &mut WgpuRasterizer, extent: [u32; 2], base: Option<PaintBase>, style: &DabStyle, dabs: &[Dab]) -> Vec<[f32; 4]> {
    let mut doc = paint_document(extent, "squashed");
    paint_mut(&mut doc).base = base;
    let batch = make_batch(target(&doc), 1, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style.clone(), extent);
    submit_settled(r, FramePacket { reset_layers: true, dabs, dab_batches: &[batch], ..packet(doc.scene(), extent) });
    canonical_pixels(r)
}

fn squashed_dab(center: [f32; 2], radii: [f32; 2], rotation: [f32; 2], color: [f32; 4]) -> Dab {
    Dab { radii, rotation, ..make_dab(center, radii[0], color, 1.0, 1.0) }
}

fn dry_tip_style(tip: &AssetId, blend: BrushBlendMode) -> DabStyle {
    DabStyle { tip: BrushTip::Mask(tip.clone()), ..stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, blend) }
}

fn wet_tip_style(tip: &AssetId, average: f32, charge: f32, pull: f32) -> DabStyle {
    let mut b = default_brush(DefaultBrushPreset::Paintbrush);
    b.tip = BrushTip::Mask(tip.clone());
    b.wet_mix = BrushWetMix { pull, charge, attack: 1.0, dilution: 0.0, blur: 0.0, average, mix_space: ColorMixSpace::LinearRgb, ..Default::default() };
    DabStyle::for_brush(&b, StrokeTool::Brush)
}

#[test]
fn squashed_fine_lines_keep_long_contrast_without_short_aliasing_across_consumers() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let v16 = upload_tip(&mut r, "sq:v16", &stripe_tip(256, 16, true, 0), 256);
    let h16 = upload_tip(&mut r, "sq:h16", &stripe_tip(256, 16, false, 0), 256);
    let v8 = upload_tip(&mut r, "sq:v8", &stripe_tip(256, 8, true, 0), 256);
    let h8 = upload_tip(&mut r, "sq:h8", &stripe_tip(256, 8, false, 0), 256);
    let v16_floor = upload_tip(&mut r, "sq:v16-floor", &stripe_tip(256, 16, true, 24), 256);
    let solid = upload_tip(&mut r, "sq:solid", &vec![255u8; 64 * 64], 64);

    let c = [160.0f32, 160.0f32];
    let blue = [0.1, 0.3, 0.9, 1.0];
    for (orient, radii, rot, long_tip, short_tip) in [
        ("4:1", [32.0, 8.0], [1.0, 0.0], &v16, &h8),
        ("1:4", [8.0, 32.0], [1.0, 0.0], &h16, &v8),
        ("4:1 rot45", [32.0, 8.0], [std::f32::consts::FRAC_1_SQRT_2; 2], &v16, &h8),
    ] {
        let long_dir = if radii[0] > radii[1] { rot } else { [-rot[1], rot[0]] };
        let short_dir = if radii[0] > radii[1] { [-rot[1], rot[0]] } else { rot };
        let dab = squashed_dab(c, radii, rot, blue);
        let color_dabs = [dab, squashed_dab([c[0] + 90.0, c[1]], radii, rot, [0.9, 0.2, 0.1, 1.0])];
        for (kind, long_s, short_s, dabs) in [
            ("scalar", dry_tip_style(long_tip, BrushBlendMode::Normal), dry_tip_style(short_tip, BrushBlendMode::Normal), &color_dabs[..1]),
            ("color", dry_tip_style(long_tip, BrushBlendMode::Multiply), dry_tip_style(short_tip, BrushBlendMode::Multiply), &color_dabs[..]),
            ("wet deposit", wet_tip_style(long_tip, 0.0, 1.0, 0.0), wet_tip_style(short_tip, 0.0, 1.0, 0.0), &color_dabs[..1]),
        ] {
            let lpx = render_stroke(&mut r, EXTENT, None, &long_s, dabs);
            let spx = render_stroke(&mut r, EXTENT, None, &short_s, dabs);
            let short = |t: f32| alpha_at(&spx, EXTENT[0], c[0] + t * short_dir[0], c[1] + t * short_dir[1]);
            assert_lines(&format!("{kind} {orient}"), |t| alpha_at(&lpx, EXTENT[0], c[0] + t * long_dir[0], c[1] + t * long_dir[1]), Some(&short));
        }
    }

    let stripe_base = rgba8_source(EXTENT, |x, y| {
        if y >= c[1] as u32 + 20 { return [0; 4]; }
        let tex = (((x as f32 + 0.5 - c[0]) / 32.0 * 0.5 + 0.5) * 256.0).floor() as i32;
        if tex.div_euclid(8).rem_euclid(2) == 0 { [255, 0, 0, 255] } else { [0, 0, 255, 255] }
    });
    let pickup_dabs = [
        Dab { contact: [1.0, 0.0, 0.0, 1.0], material: [0.0, 1.0, 0.0, 0.0], ..squashed_dab(c, [32.0, 8.0], [1.0, 0.0], [0.0, 1.0, 0.0, 1.0]) },
        Dab { contact: [1.0, 0.0, 10.0, 1.0], material: [0.0, 1.0, 0.0, 0.0], ..squashed_dab([c[0], c[1] + 40.0], [32.0, 8.0], [1.0, 0.0], [0.0, 1.0, 0.0, 1.0]) },
    ];
    let carry_y = (c[1] + 40.0) as usize;
    for (label, tip, average, min_ratio) in [("wet pickup tip_contact", &v16, 0.0, 3.0), ("wet pickup tap_tip average_h", &v16_floor, 1.0, 2.5)] {
        let px = render_stroke(&mut r, EXTENT, Some(PaintBase::new(stripe_base.clone().into())), &wet_tip_style(tip, average, 0.0, 1.0), &pickup_dabs);
        let (red, blue_sum) = ((c[0] as usize - 20)..=(c[0] as usize + 20)).fold((0.0f32, 0.0f32), |(rs, bs), x| {
            let p = px[carry_y * EXTENT[0] as usize + x];
            (rs + p[0], bs + p[2])
        });
        assert!(red > blue_sum * min_ratio, "{label} lost fine lines: red={red:.3} blue={blue_sum:.3}");
    }

    let preview = |r: &mut WgpuRasterizer, style: DabStyle, dabs: Vec<Dab>, bounds: Rect, id: u64| {
        stamp_preview_readback(r, BrushStampRequest { style, dabs, bounds, shape_strength: None, size: [128, 128], colored_ground: None, pad: false }, id)
    };
    for (label, bounds, radii) in [
        ("preview 1x 4:1", Rect::from_extent([128, 128]), [32.0, 8.0]),
        ("preview 1x 1:4", Rect::from_extent([128, 128]), [8.0, 32.0]),
    ] {
        let center = [bounds.max.x * 0.5, bounds.max.y * 0.5];
        let (long_tip, short_tip, horiz) = if radii[0] > radii[1] { (&v16, &h8, true) } else { (&h16, &v8, false) };
        let dabs = vec![squashed_dab(center, radii, [1.0, 0.0], [1.0; 4])];
        let img_long = preview(&mut r, dry_tip_style(long_tip, BrushBlendMode::Normal), dabs.clone(), bounds, 7001);
        let img_short = preview(&mut r, dry_tip_style(short_tip, BrushBlendMode::Normal), dabs, bounds, 7002);
        let short = |t: f32| f32::from(img_short.bytes[if horiz { (64.0 + t) as usize * 128 + 64 } else { 64 * 128 + (64.0 + t) as usize }]) / 255.0;
        assert_lines(label, |t| f32::from(img_long.bytes[if horiz { 64 * 128 + (64.0 + t) as usize } else { (64.0 + t) as usize * 128 + 64 }]) / 255.0, Some(&short));
    }

    let wet_prev = preview(&mut r, wet_tip_style(&v16, 0.0, 1.0, 0.0), vec![squashed_dab([128.0, 128.0], [64.0, 16.0], [1.0, 0.0], blue)], Rect::from_extent([256, 256]), 7003);
    assert_lines("wet preview 4:1", |t| f32::from(wet_prev.bytes[64 * 128 + (64.0 + t) as usize]) / 255.0, None);

    let disp_extent = [512, 512];
    let half_view = layer_render::ViewState { width_px: 256, height_px: 256, document_to_surface: [0.5, 0.0, 0.0, 0.5, 0.0, 0.0] };
    let doc = paint_document(disp_extent, "display-shift");
    let tid = target(&doc);
    let mut render_disp = |tip: &AssetId| {
        let mut style = dry_tip_style(tip, BrushBlendMode::Normal);
        style.diameter = 256.0;
        let frame = FramePacket { view: half_view, ..packet(doc.scene(), disp_extent) };
        submit_settled(&mut r, FramePacket { reset_layers: true, ..frame });
        let open = make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), disp_extent);
        submit_ready(&mut r, FramePacket { dabs: &[squashed_dab([64.0, 64.0], [16.0, 16.0], [1.0, 0.0], blue)], dab_batches: &[open], ..frame }).unwrap();
        let batch = make_batch(tid, 1, DabBatchKind::Preview, false, false, 0, 1, style, disp_extent);
        submit_ready(&mut r, FramePacket { dabs: &[squashed_dab([256.0, 256.0], [64.0, 16.0], [1.0, 0.0], blue)], dab_batches: &[batch], ..frame }).unwrap();
        complete(&r);
        assert_eq!(r.stamp.active_display_preview_shift(), 1);
        r.readback_srgb_rgba8().unwrap()
    };
    let (dl, ds) = (render_disp(&v16), render_disp(&h8));
    let short_disp = |t: f32| f32::from(ds[((256.0 + t * 2.0) as usize * disp_extent[0] as usize + 256) * 4 + 3]) / 255.0;
    assert_lines("display_shift 4:1", |t| f32::from(dl[(256 * disp_extent[0] as usize + (256.0 + t * 2.0) as usize) * 4 + 3]) / 255.0, Some(&short_disp));

    let mut dual_brush = default_brush(DefaultBrushPreset::Paintbrush);
    dual_brush.tip = BrushTip::Mask(solid);
    let mut sec = BrushSecond { join: SecondBrushJoin::Multiply, ..Default::default() };
    sec.brush.tip = BrushTip::Mask(v16);
    dual_brush.second_brush = Some(sec);
    let dual_style = DabStyle::for_brush(&dual_brush, StrokeTool::Brush);
    let dual_px = render_stroke(&mut r, EXTENT, None, &dual_style, &[
        squashed_dab(c, [40.0, 40.0], [1.0, 0.0], blue),
        Dab::second_tip(Point { x: c[0], y: c[1] }, [32.0, 8.0], [1.0, 0.0], 0, 0.0),
    ]);
    assert_lines("second brush canvas 4:1", |t| alpha_at(&dual_px, EXTENT[0], c[0] + t, c[1]), None);
    let dual_prev = preview(&mut r, dual_style, vec![
        squashed_dab([64.0, 64.0], [40.0, 40.0], [1.0, 0.0], [1.0; 4]),
        Dab::second_tip(Point { x: 64.0, y: 64.0 }, [32.0, 8.0], [1.0, 0.0], 0, 0.0),
    ], Rect::from_extent([128, 128]), 7004);
    assert_lines("second brush preview 4:1", |t| f32::from(dual_prev.bytes[64 * 128 + (64.0 + t) as usize]) / 255.0, None);
}

#[test]
fn squashed_tip_pressure_sweep_through_one_to_one_is_smooth() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let tex: Vec<u8> = (0..256u32).flat_map(|y| {
        (0..256u32).map(move |x| {
            let radial = (1.0 - ((x as f32 - 127.5) / 120.0).hypot((y as f32 - 127.5) / 120.0)).clamp(0.0, 1.0);
            let grain = 0.55 + 0.45 * ((x as f32 * 0.45).sin() * (y as f32 * 0.45).cos());
            (radial * grain * 255.0).round() as u8
        })
    }).collect();
    let style = dry_tip_style(&upload_tip(&mut r, "sq:sweep", &tex, 256), BrushBlendMode::Normal);
    let aspects = [0.85f32, 0.90, 0.95, 0.98, 0.99, 1.0, 1.01, 1.02, 1.05, 1.10, 1.15];
    for (scale_name, extent, base_r) in [("reduced", [128u32, 128], 24.0f32), ("large", [256, 256], 72.0)] {
        let mid = extent[0] as f32 * 0.5;
        for (label, rot) in [("axis", [1.0f32, 0.0]), ("rot45", [std::f32::consts::FRAC_1_SQRT_2; 2])] {
            let (mut sums, mut centers) = (Vec::with_capacity(aspects.len()), Vec::with_capacity(aspects.len()));
            for &aspect in &aspects {
                let px = render_stroke(&mut r, extent, None, &style, &[squashed_dab([mid, mid], [base_r, base_r * aspect], rot, [0.1, 0.2, 0.3, 1.0])]);
                sums.push(px.iter().map(|p| p[3]).sum::<f32>());
                centers.push(alpha_at(&px, extent[0], mid, mid));
            }
            let i1 = aspects.iter().position(|&a| a == 1.0).unwrap();
            let slope = |a: usize, b: usize| (sums[b] - sums[a]).abs() / (aspects[b] - aspects[a]).abs();
            let ref_slope = 0.5 * (slope(i1 - 2, i1 - 1) + slope(i1 + 1, i1 + 2));
            for (a, b) in [(i1 - 1, i1), (i1, i1 + 1)] {
                assert!((slope(a, b) - ref_slope).abs() < ref_slope * 0.65 + 40.0, "{scale_name} {label}: jump across 1:1 ({}->{})", aspects[a], aspects[b]);
                assert!((centers[b] - centers[a]).abs() < 0.03, "{scale_name} {label}: center pop across 1:1 ({}->{})", aspects[a], aspects[b]);
            }
        }
    }

    let tex64: Vec<u8> = (0..64u32).flat_map(|y| {
        (0..64u32).map(move |x| {
            let radial = (1.0 - ((x as f32 - 31.5) / 30.0).hypot((y as f32 - 31.5) / 30.0)).clamp(0.0, 1.0);
            let grain = 0.55 + 0.45 * ((x as f32 * 0.9).sin() * (y as f32 * 0.9).cos());
            (radial * grain * 255.0).round() as u8
        })
    }).collect();
    let style64 = dry_tip_style(&upload_tip(&mut r, "sq:size-sweep", &tex64, 64), BrushBlendMode::Normal);
    let long_sweep = [27.0f32, 29.0, 30.5, 31.5, 32.0, 32.5, 33.5, 35.0, 37.0];
    let crossing = 32.0 / layer_render::STAMP_TIP_THIN_LIMIT;
    let short_sweep = [crossing - 3.0, crossing - 2.0, crossing - 1.0, crossing - 0.5, crossing, crossing + 0.5, crossing + 1.0, crossing + 2.0, crossing + 3.0];
    let size_ext = [192, 192];
    for (axis_name, radii_sweep, make_radii) in [
        ("long-cross", &long_sweep[..], (|v: f32| [v, v / 3.0]) as fn(f32) -> [f32; 2]),
        ("short-cross", &short_sweep[..], (|v: f32| [v * 2.0, v]) as fn(f32) -> [f32; 2]),
        ("wide-short-cross", &short_sweep[..], (|v: f32| [v * 3.4, v]) as fn(f32) -> [f32; 2]),
    ] {
        let ic = radii_sweep.len() / 2;
        for (rot_name, rot) in [("axis", [1.0f32, 0.0]), ("rot45", [std::f32::consts::FRAC_1_SQRT_2; 2])] {
            let (mut sums, mut centers) = (Vec::with_capacity(radii_sweep.len()), Vec::with_capacity(radii_sweep.len()));
            for &v in radii_sweep {
                let px = render_stroke(&mut r, size_ext, None, &style64, &[squashed_dab([96.0, 96.0], make_radii(v), rot, [0.1, 0.2, 0.3, 1.0])]);
                sums.push(px.iter().map(|p| p[3]).sum::<f32>());
                centers.push(alpha_at(&px, size_ext[0], 96.0, 96.0));
            }
            let slope = |a: usize, b: usize| (sums[b] - sums[a]).abs() / (radii_sweep[b] - radii_sweep[a]).abs();
            let ref_slope = 0.5 * (slope(ic - 2, ic - 1) + slope(ic + 1, ic + 2));
            for (a, b) in [(ic - 1, ic), (ic, ic + 1)] {
                assert!(
                    (slope(a, b) - ref_slope).abs() < ref_slope * 0.65 + 40.0,
                    "{axis_name} {rot_name}: jump across crossing ({}->{})", radii_sweep[a] * 2.0, radii_sweep[b] * 2.0
                );
                assert!(
                    (centers[b] - centers[a]).abs() < 0.03,
                    "{axis_name} {rot_name}: center pop across crossing ({}->{})", radii_sweep[a] * 2.0, radii_sweep[b] * 2.0
                );
            }
        }
    }
}

#[test]
fn squashed_off_centre_mirrored_rotated_and_tile_border_tips_match_uncropped() {
    let extent = [384, 384];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut off = vec![0u8; 256 * 256];
    for y in 20..76 {
        for x in 164..236 {
            off[y * 256 + x] = if ((x - 164) / 8).is_multiple_of(2) { 255 } else { 40 };
        }
    }
    let off_id = upload_tip(&mut r, "sq:offcentre", &off, 256);
    let full_id = upload_tip(&mut r, "sq:border-lines", &stripe_tip(256, 16, true, 0), 256);
    let base = rgba8_source(extent, |x, y| if (x / 32 + y / 32).is_multiple_of(2) { [200, 60, 40, 255] } else { [40, 100, 210, 180] });

    let spots = [[64.0, 64.0], [256.0, 64.0], [64.0, 256.0], [256.0, 256.0], [192.0, 128.0], [128.0, 256.0], [255.5, 192.5], [63.5, 191.5]];
    let angles = [0.0f32, 0.42, std::f32::consts::FRAC_PI_4, 1.98];
    let flips = [[1.0f32, 1.0], [-1.0, 1.0], [1.0, -1.0], [-1.0, -1.0]];
    let dabs: Vec<Dab> = spots.iter().enumerate().map(|(i, &pos)| {
        let (s, c) = angles[i % angles.len()].sin_cos();
        let radii = match i % 4 {
            0 => [48.0, 12.0],
            1 => [12.0, 48.0],
            2 => [160.0, 80.0],
            _ => [80.0, 160.0],
        };
        Dab {
            radii, rotation: [c, s], texture_sign: flips[i % flips.len()], contact: [1.0, 0.0, i as f32 * 0.2, 1.0],
            ..make_dab(pos, radii[0], [0.1 + 0.1 * (i % 5) as f32, 0.25, 0.85, 0.9], 0.8, 1.0)
        }
    }).collect();

    let mut wb = default_brush(DefaultBrushPreset::Paintbrush);
    wb.tip = BrushTip::Mask(off_id.clone());
    wb.wet_mix = BrushWetMix { pull: 0.6, charge: 0.8, attack: 0.9, blur: 0.2, mix_space: ColorMixSpace::Paint, ..Default::default() };
    for (label, style) in [
        ("dry scalar", dry_tip_style(&off_id, BrushBlendMode::Normal)),
        ("dry color", dry_tip_style(&off_id, BrushBlendMode::Multiply)),
        ("wet", DabStyle::for_brush(&wb, StrokeTool::Brush)),
    ] {
        let tip_bounds = style.ink_bounds(|id| r.tip_bounds(id));
        assert_eq!(tip_bounds.len(), 1);
        let inked = DabStyle { tip_bounds, ..style.clone() };
        let whole = render_stroke(&mut r, extent, Some(PaintBase::new(base.clone().into())), &style, &dabs);
        let tight = render_stroke(&mut r, extent, Some(PaintBase::new(base.clone().into())), &inked, &dabs);
        assert_eq!(whole.iter().zip(&tight).filter(|(a, b)| a.map(f32::to_bits) != b.map(f32::to_bits)).count(), 0, "{label}");
    }

    let border_style = dry_tip_style(&full_id, BrushBlendMode::Normal);
    let rot = [0.6f32.cos(), 0.6f32.sin()];
    let interior = render_stroke(&mut r, extent, None, &border_style, &[Dab { texture_sign: [-1.0, 1.0], ..squashed_dab([128.0, 128.0], [44.0, 11.0], rot, [0.2, 0.4, 0.8, 1.0]) }]);
    let on_border = render_stroke(&mut r, extent, None, &border_style, &[Dab { texture_sign: [-1.0, 1.0], ..squashed_dab([256.0, 256.0], [44.0, 11.0], rot, [0.2, 0.4, 0.8, 1.0]) }]);
    for dy in -50i32..=50 {
        for dx in -50i32..=50 {
            let a = interior[(128 + dy) as usize * extent[0] as usize + (128 + dx) as usize];
            let b = on_border[(256 + dy) as usize * extent[0] as usize + (256 + dx) as usize];
            assert_eq!(a.map(f32::to_bits), b.map(f32::to_bits), "border seam at ({dx}, {dy})");
        }
    }
}

#[test]
fn unsquashed_picture_tips_stay_at_main_mip_level() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let tex = stripe_tip(256, 16, true, 0);
    let tip = upload_tip(&mut r, "sq:round-check", &tex, 256);

    let dry = dry_tip_style(&tip, BrushBlendMode::Normal);
    let color = dry_tip_style(&tip, BrushBlendMode::Multiply);
    let wet = wet_tip_style(&tip, 0.5, 0.8, 0.6);
    let round_small = squashed_dab([160.0, 160.0], [8.0, 8.0], [1.0, 0.0], [0.1, 0.4, 0.8, 1.0]);
    for (label, style) in [("round scalar", &dry), ("round color", &color), ("round wet", &wet)] {
        let px = render_stroke(&mut r, EXTENT, None, style, &[round_small]);
        let (lo, hi) = range_along(|t| alpha_at(&px, EXTENT[0], 160.0 + t, 160.0), 4);
        assert!(hi - lo < 0.02 && (lo - 0.5).abs() < 0.03, "{label} must stay at mip 4.0: lo={lo:.3} hi={hi:.3}");
    }

    let req = BrushStampRequest {
        style: dry.clone(),
        dabs: vec![squashed_dab([64.0, 64.0], [8.0, 8.0], [1.0, 0.0], [1.0; 4])],
        bounds: Rect::from_extent([128, 128]),
        shape_strength: None,
        size: [128, 128],
        colored_ground: None,
        pad: false,
    };
    let prev = stamp_preview_readback(&mut r, req, 7010);
    let (plo, phi) = range_along(|t| f32::from(prev.bytes[64 * 128 + (64.0 + t) as usize]) / 255.0, 4);
    assert!(phi - plo < 0.02 && (plo - 0.5).abs() < 0.03, "round preview must stay at mip 4.0: lo={plo:.3} hi={phi:.3}");

    let sq = squashed_dab([160.0, 160.0], [32.0, 8.0], [1.0, 0.0], [0.1, 0.3, 0.9, 1.0]);
    let px_sq = render_stroke(&mut r, EXTENT, None, &dry, &[sq]);
    assert_lines("squashed sharpens while round stays at main", |t| alpha_at(&px_sq, EXTENT[0], 160.0 + t, 160.0), None);
}
