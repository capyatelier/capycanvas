use super::*;

pub(super) fn ordered(rule: BrushAccumulation) -> DabStyle {
    let mut b = layer_core::BrushSnapshot {
        curve_evaluator: layer_core::CurveEvaluator::NaturalTable,
        options: Some(Arc::new(layer_core::BrushOptions { spacing_caps_size: true, ..Default::default() })),
        ..Default::default()
    };
    b.stabilization.filter = layer_core::InputFilter::Ordered;
    b.rendering.accumulation = rule;
    b.rendering.anti_aliasing = true;
    DabStyle::for_brush(&b, StrokeTool::Brush)
}

pub(super) fn close(a: f32, b: f32) {
    assert!((a - b).abs() < 0.002, "got {a}, expected {b}");
}

pub(super) fn sample(style: DabStyle, dabs: &[Dab], texture: Option<(&AssetId, u32, &[u8])>) -> Vec<[f32; 4]> {
    let extent = [64, 64];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color, LayerColorMode::FullColor);
    let mut renderer = WgpuRasterizer::new_native_headless(color).unwrap();
    if let Some((id, side, bytes)) = texture {
        renderer.prepare_asset(id, HostImage {
            width: side, height: side, stride: side, format: PixelFormat::R8Unorm, bytes,
        }).unwrap();
    }
    let batch = make_batch(target(&doc), 1, DabBatchKind::Persistent, true, true,
        0, dabs.len() as u32, style, extent);
    submit_settled(&mut renderer, FramePacket {
        dabs, dab_batches: &[batch], ..packet(doc.scene(), extent)
    });
    canonical_pixels(&mut renderer)
}

fn analytic(aa: bool, checks: [f32; 3]) {
    let mut style = ordered(BrushAccumulation::Flow);
    style.rendering.anti_aliasing = aa;
    let dab = make_dab([32., 32.5], 8., [1.; 4], 1., 0.75);
    let pixels = sample(style, &[dab], None);
    close(pixel_at(&pixels, 64, 32, 32)[3], 1.);
    for (i, expected) in checks.into_iter().enumerate() {
        close(pixel_at(&pixels, 64, i as u32 + 39, 32)[3], expected);
    }
}

#[test]
fn sharp_analytic_retains_a_continuous_rim() {
    analytic(false, [0.860192, 0.359885, 0.006156]);
}

#[test]
fn filtered_analytic_uses_the_blended_spline() {
    analytic(true, [0.704519, 0.309192, 0.027842]);
}

fn image(aa: bool, data: &[u8], hits: &[Dab]) -> Vec<[f32; 4]> {
    let id = AssetId::from("test:aperture");
    let mut style = ordered(BrushAccumulation::Flow);
    style.tip = BrushTip::Mask(id.clone());
    style.rendering.anti_aliasing = aa;
    sample(style, hits, Some((&id, 256, data)))
}

#[test]
fn subpixel_bitmap_has_no_disc_substitution() {
    let d = make_dab([32.5, 32.5], 0.15, [1.; 4], 0.75, 1.);
    let pixels = image(true, &vec![128; 65536], &[d]);
    close(pixel_at(&pixels, 64, 32, 32)[3], 0.75 * 128. / 255.);
    close(pixel_at(&pixels, 64, 33, 32)[3], 0.);
}

#[test]
fn nearest_mask_has_no_half_threshold() {
    let bytes: Vec<u8> = (0..65536).map(|i| if i % 256 < 128 { 48 } else { 192 }).collect();
    let d = make_dab([32., 32.5], 8., [1.; 4], 1., 1.);
    let pixels = image(false, &bytes, &[d]);
    for (x, byte) in [(40, 192.), (39, 192.), (24, 48.), (23, 48.), (22, 0.), (41, 0.)] {
        close(pixel_at(&pixels, 64, x, 32)[3], byte / 255.);
    }
}

#[test]
fn point_lookup_after_flip_and_rotation() {
    let bytes: Vec<u8> = (0..65536).map(|i| (i % 256) as u8).collect();
    let mut d = make_dab([32.5, 32.5], 8., [1.; 4], 1., 1.);
    d.texture_sign[0] = -1.;
    d.rotation = [0., 1.];
    d.radii[1] = 2.;
    let pixels = image(false, &bytes, &[d]);
    close(pixel_at(&pixels, 64, 32, 36)[3], 69. / 255.);
    close(pixel_at(&pixels, 64, 32, 28)[3], 186. / 255.);
}

#[test]
fn filtered_mask_mip_preserves_average() {
    let bytes: Vec<u8> = (0..65536).map(|i| if i % 2 == 0 { 0 } else { 255 }).collect();
    let d = make_dab([32.5, 32.5], 4., [1.; 4], 1., 1.);
    let pixels = image(true, &bytes, &[d]);
    close(pixel_at(&pixels, 64, 32, 32)[3], 128. / 255.);
}

#[test]
fn untapered_aspect_does_not_change_horizontal_reach() {
    let mut style = ordered(BrushAccumulation::Flow);
    style.rendering.anti_aliasing = false;
    let mut flat = make_dab([32., 32.5], 8., [1.; 4], 1., 0.75);
    flat.radii[1] = 2.;
    let pixels = sample(style, &[flat], None);
    let d = 8.5_f32;
    let r = 8. * 1.096 + 0.36;
    let u = (d - r * 0.75) / (r + 0.5 - r * 0.75);
    let expected = 1. - u * u * (3. - 2. * u);
    let actual = pixel_at(&pixels, 64, 40, 32)[3];
    eprintln!("sharp untapered 8x2, d=8.5 expected {expected}, actual {actual}");
    close(actual, expected);
}

#[test]
fn display_shift_scales_the_bitmap_apron() {
    let mut style = ordered(BrushAccumulation::Flow);
    style.tip = BrushTip::Mask(AssetId::from("test:rim"));
    let mut dab = make_dab([32., 32.], 8., [1.; 4], 1., 1.);
    dab.radii[1] = 2.;
    let (_, _, _, _, radii) = super::super::binning::encode_dab_geom_shifted(&dab, 256, &style, 1);
    let rim = std::f32::consts::FRAC_1_SQRT_2;
    let r = (8. + rim) * 0.5 - rim;
    eprintln!("shift=1 bitmap 8x2, expected {:?}, packed {radii:?}", [r+rim,r*0.25+rim]);
    close(radii[0], r + rim);
    close(radii[1], r * 0.25 + rim);
}

#[test]
fn bitmap_lod_caps() {
    let mut style = ordered(BrushAccumulation::Flow);
    style.tip = BrushTip::Mask(AssetId::from("test:lod"));
    let dab = make_dab([32., 32.], 1., [1.; 4], 1., 1.);
    for (classic, expected) in [(false, 5.), (true, 4.)] {
        style.classic_tip_lod = classic;
        for (side, adjustment) in [(256, 0.), (512, 1.), (1024, 2.)] {
            let (_, _, lod, _, _) = super::super::binning::encode_dab_geom_shifted(&dab, side, &style, 0);
            close(lod, expected + adjustment);
        }
    }
}

#[test]
fn ordered_preview_preserves_the_grown_rim() {
    let mut style = ordered(BrushAccumulation::Flow);
    style.rendering.anti_aliasing = false;
    let dab = make_dab([6.125, 8.125], 7., [0., 0., 0., 1.], 1., 0.75);
    let mut canvas = dab;
    canvas.center = Point { x: 32.25, y: 32.5 };
    let pixels = sample(style.clone(), &[canvas], None);
    let mut raster = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let preview = stamp_preview_alpha(&mut raster, style, vec![dab], 174);
    for (x, cx) in [(53, 39), (57, 40)] {
        let a = pixel_at(&pixels, 64, cx, 32)[3];
        let b = preview[32 * 64 + x] as f32 / 255.;
        let dx = (x as f32 + 0.5) / 4.0 - 6.125;
        eprintln!("distance {dx}, canvas {a}, strip {b}, original max x {}", dab.bounds().max.x);
        assert!(a > 0.02);
        assert!((a - b).abs() <= 1.1 / 255.);
    }
}

#[test]
fn filtered_analytic_slots_follow_the_tip_support() {
    let extent = [1024, 1024];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color, LayerColorMode::FullColor);
    let mut renderer = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut dab = make_dab([512., 512.], 200., [1.; 4], 1., 0.75);
    dab.rotation = [std::f32::consts::FRAC_1_SQRT_2; 2];
    let style = ordered(BrushAccumulation::Flow);
    let reach = 200_f32 * 1.096 + 0.36 + 3.;
    let open = make_batch(target(&doc), 1, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent);
    submit_settled(&mut renderer, FramePacket { dabs: &[dab], dab_batches: &[open], ..packet(doc.scene(), extent) });
    let slots = renderer.stamp.active.as_ref().unwrap().committed_slots.len();
    let side = (512. + reach + 1.).ceil() as usize / 64 - (512. - reach - 1.).floor() as usize / 64 + 1;
    assert!(slots <= side * side, "{slots} slots for a {side}x{side} slot support");
    let close_batch = make_batch(target(&doc), 1, DabBatchKind::Persistent, false, true, 0, 0, style, extent);
    submit_settled(&mut renderer, FramePacket { dabs: &[], dab_batches: &[close_batch], ..packet(doc.scene(), extent) });
    let pixels = canonical_pixels(&mut renderer);
    let row: Vec<u32> = (0..1024).filter(|&x| pixel_at(&pixels, 1024, x, 512)[3] > 0.).collect();
    let (first, last) = (row[0] as f32 + 0.5 - 512., *row.last().unwrap() as f32 + 0.5 - 512.);
    assert!(-first > reach - 4. && last > reach - 4., "coverage {first}..{last} stops inside the rim");
    assert!(-first < reach && last < reach, "coverage {first}..{last} leaves the support");
}

#[test]
fn wet_reversal_substep_draws_its_whole_scaled_extent() {
    let extent = [256, 256];
    let mut style = ordered(BrushAccumulation::Flow);
    style.spacing = 0.1;
    style.wet_mix = layer_core::BrushWetMix { dilution: 0.5, ..Default::default() };
    let first = make_dab([56.5, 128.5], 96., [1.; 4], 0.5, 0.75);
    let mut last = make_dab([72.5, 128.5], 96., [1.; 4], 0.5, 0.75);
    last.rotation = [-1., 0.000001];
    let mid = layer_render::stamp_expand_wet_dabs(&style, &[first, last], &mut None)[1];
    assert_eq!(mid.rotation, [0., 0.5]);
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color, LayerColorMode::FullColor);
    let mut renderer = WgpuRasterizer::new_native_headless(color).unwrap();
    let batch = make_batch(target(&doc), 1, DabBatchKind::Persistent, true, true, 0, 1, style, extent);
    submit_settled(&mut renderer, FramePacket { dabs: &[mid], dab_batches: &[batch], ..packet(doc.scene(), extent) });
    let pixels = canonical_pixels(&mut renderer);
    for x in [128, 200, 255] {
        assert!(pixel_at(&pixels, 256, x, 128)[3] > 0., "substep paint stops before ({x}, 128)");
    }
}

#[test]
fn ordered_rim_pages_are_prepared_for_the_merge() {
    let extent = [512, 256];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color, LayerColorMode::FullColor);
    let mut renderer = WgpuRasterizer::new_native_headless(color).unwrap();
    let dab = make_dab([214., 128.], 40., [1.; 4], 1., 0.5);
    let style = ordered(BrushAccumulation::Flow);
    let plain = layer_render::stamp_dab_pixel_bounds_shifted(&dab, true, extent, 0).unwrap();
    assert!(plain.2 <= 256, "plain bounds {plain:?} reach the second page");
    let batch = make_batch(target(&doc), 1, DabBatchKind::Persistent, true, true, 0, 1, style, extent);
    submit_settled(&mut renderer, FramePacket { dabs: &[dab], dab_batches: &[batch], ..packet(doc.scene(), extent) });
    let pixels = canonical_pixels(&mut renderer);
    assert!(pixel_at(&pixels, 512, 256, 128)[3] > 0., "rim paint missing from the second page");
}
