use super::*;
use layer_core::{BrushSecond, BrushWetMix, ColorMixSpace, SecondBrushJoin, StrokePoint, TipSecondColor, authored::PaintBase};
use layer_render::TipBounds;

const EXTENT: [u32; 2] = [448, 320];

struct Canvas {
    r: WgpuRasterizer,
    doc: Document,
    blank: Vec<[u32; 4]>,
    storage: Option<(StorageMode, Option<u32>)>,
}

impl Canvas {
    fn new() -> Self {
        let mut doc = paint_document(EXTENT, "ink box");
        let base = layer_core::color::source::rgba8_source(EXTENT, |x, y| match (x / 40 + y / 40) % 3 {
            0 => [210, 50, 30, 255],
            1 => [35, 90, 210, 140],
            _ => [0; 4],
        });
        paint_mut(&mut doc).base = Some(PaintBase::new(base.into()));
        let mut mask = reveal_all(EXTENT, [0, 0]);
        mask.source.default_coverage = 0.6;
        set_mask(&mut doc, mask);
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), EXTENT) });
        let blank = Self::bits(&mut r);
        Self { r, doc, blank, storage: None }
    }

    fn bits(r: &mut WgpuRasterizer) -> Vec<[u32; 4]> { canonical_pixels(r).into_iter().map(|p| p.map(f32::to_bits)).collect() }

    fn paint(&mut self, target: SourceTarget, style: &DabStyle, frames: &[&[Dab]], view: layer_render::ViewState) -> (Vec<Vec<u8>>, Vec<[u32; 4]>) {
        let Self { r, doc, storage, .. } = self;
        let frame = FramePacket { view, ..packet(doc.scene(), EXTENT) };
        submit_settled(r, FramePacket { reset_layers: true, ..frame });
        let shown = frames.iter().enumerate().map(|(i, dabs)| {
            let mut batch = make_batch(target, 1, DabBatchKind::Persistent, i == 0, false, 0, dabs.len() as u32, style.clone(), EXTENT);
            batch.first_stroke_dab = frames[..i].iter().map(|dabs| dabs.len() as u64).sum();
            batch.damage = style.damage(dabs);
            submit_ready(r, FramePacket { dabs, dab_batches: &[batch], ..frame }).unwrap();
            complete(r);
            r.readback_srgb_rgba8().unwrap()
        }).collect();
        *storage = r.stamp.active_storage_mode();
        let end = make_batch(target, 1, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), EXTENT);
        submit_settled(r, FramePacket { dab_batches: &[end], ..frame });
        (shown, Self::bits(r))
    }

    fn assert_ink_matches_whole_square(&mut self, target: SourceTarget, style: &DabStyle, frames: &[&[Dab]], view: layer_render::ViewState, label: &str) -> [f32; 2] {
        let ink = inked(&self.r, style);
        let whole = self.paint(target, style, frames, view);
        let storage = self.storage;
        let tight = self.paint(target, &ink, frames, view);
        assert!(whole.1 != self.blank, "{label} must leave paint");
        assert_eq!(self.storage, storage, "{label}: storage");
        assert_eq!(whole.1.iter().zip(&tight.1).filter(|(a, b)| a != b).count(), 0, "{label}: committed pixels");
        for (i, (whole, tight)) in whole.0.iter().zip(&tight.0).enumerate() {
            assert!(whole == tight, "{label}: display after frame {i}");
        }
        [&ink, style].map(|style| frames.iter().flat_map(|dabs| dabs.iter())
            .filter_map(|dab| layer_render::stamp_dab_pixel_bounds_for_style(dab, style, EXTENT, 0))
            .map(|(x0, y0, x1, y1)| (x1 - x0) as f32 * (y1 - y0) as f32).sum())
    }
}

fn inked(r: &WgpuRasterizer, style: &DabStyle) -> DabStyle {
    let tip_bounds = style.ink_bounds(|id| r.tip_bounds(id));
    let boxes = if wet_edge(style, true) { 0 } else { style.tip.assets().len() };
    assert_eq!(tip_bounds.len(), boxes, "every uploaded tip has an ink box unless a wet edge reads past it");
    DabStyle { tip_bounds, ..style.clone() }
}

fn stock_stroke(brush: &layer_core::BrushSnapshot, tool: StrokeTool, target: SourceTarget) -> Vec<Dab> {
    let points: Vec<_> = (0..=48).map(|i| {
        let t = i as f32 / 48.0;
        StrokePoint {
            position: Point { x: 8.0 + 482.0 * t, y: 160.0 + 175.0 * (t * 7.0).sin() },
            pressure: 0.25 + 0.7 * (t * 5.0).sin().abs(),
            tilt: [0.6 * (t * 9.0).cos(), 0.6 * (t * 9.0).sin()],
            twist: t * 6.0,
            elapsed_micros: i * 9_000,
        }
    }).collect();
    let stroke = layer_core::Stroke::new(StrokeId(1), target, tool, brush.clone(), points).unwrap();
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&stroke, DocumentColor::default().space, &mut dabs);
    dabs
}

fn stock_image_tips_paint_the_same_pixels_within_their_ink(diameter: f32, least_tightened: usize) {
    let mut canvas = Canvas::new();
    let target = target(&canvas.doc);
    let (mut brushes, mut tighter) = (0, 0);
    for preset in DefaultBrushPreset::ALL {
        let mut brush = stamp_brush(preset);
        brush.color_rgba_linear = [0.02, 0.3, 0.6, 1.0];
        brush.stabilization.strength = 0.0;
        brush.diameter = diameter;
        let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        if !style.is_stamp() || style.tip.assets().is_empty() { continue; }
        brushes += 1;
        let [ink, whole] = [StrokeTool::Brush, StrokeTool::Eraser].map(|tool| {
            let mut style = DabStyle::for_brush(&brush, tool);
            style.paper = style.needs_document_paper().then(|| canvas.doc.paper_binding(target));
            canvas.assert_ink_matches_whole_square(target, &style, &[&stock_stroke(&brush, tool, target)],
                crate::test_support::view(EXTENT), &format!("{preset:?} {tool:?} at {diameter} px"))
        })[0];
        tighter += usize::from(ink < whole);
    }
    assert!(brushes > 40 && tighter >= least_tightened, "{tighter} of {brushes} stock brushes tightened");
}

#[test]
fn stock_image_tips_paint_the_same_pixels_within_their_ink_at_5_px() { stock_image_tips_paint_the_same_pixels_within_their_ink(5.0, 0); }

#[test]
fn stock_image_tips_paint_the_same_pixels_within_their_ink_at_23_px() { stock_image_tips_paint_the_same_pixels_within_their_ink(23.0, 15); }

#[test]
fn stock_image_tips_paint_the_same_pixels_within_their_ink_at_150_px() { stock_image_tips_paint_the_same_pixels_within_their_ink(150.0, 30); }

fn blob(r: &mut WgpuRasterizer, name: &str, extent: [u32; 2], ink: [u32; 4]) -> AssetId {
    let id = AssetId::from(name);
    let bytes: Vec<u8> = (0..extent[1]).flat_map(|y| (0..extent[0]).map(move |x| {
        if (ink[0]..ink[2]).contains(&x) && (ink[1]..ink[3]).contains(&y) { (1 + (x * 37 + y * 91) % 255) as u8 } else { 0 }
    })).collect();
    r.prepare_asset(&id, HostImage { width: extent[0], height: extent[1], stride: extent[0], format: PixelFormat::R8Unorm, bytes: &bytes }).unwrap();
    id
}

fn scattered(count: usize, seconds: bool) -> Vec<Dab> {
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut unit = || {
        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (state >> 40) as f32 / (1u64 << 24) as f32
    };
    (0..count).map(|i| {
        let center = [unit() * 560.0 - 56.0, unit() * 432.0 - 56.0];
        let radius = 0.4 * 220.0f32.powf(unit());
        let (sin, cos) = (unit() * std::f32::consts::TAU).sin_cos();
        let dab = Dab {
            radii: [radius, radius * (0.2 + 0.8 * unit())],
            rotation: [cos, sin],
            texture_sign: [unit(), unit()].map(|v| if v < 0.5 { -1.0 } else { 1.0 }),
            previous: [0.0, 0.0, 0.0, (i % 2) as f32],
            contact: [1.0, 0.0, i as f32 * 0.1, 1.0],
            ..make_dab(center, radius, [unit(), unit(), unit(), 0.4 + 0.6 * unit()], 0.3 + 0.7 * unit(), 1.0)
        };
        if seconds && i % 3 == 2 { Dab::second_tip(dab.center, dab.radii.map(|r| r + 60.0), dab.rotation, 0, i as f32 * 0.1) } else { dab }
    }).collect()
}

#[test]
fn off_centre_ink_paints_the_same_pixels_wet_erasing_masked_and_with_a_second_tip() {
    let mut canvas = Canvas::new();
    let paint_target = target(&canvas.doc);
    let mask_target = SourceTarget::Coverage(mask_snapshot(&canvas.doc).target);
    let r = &mut canvas.r;
    let tips = [blob(r, "ink:corner", [256, 256], [150, 20, 214, 70]), blob(r, "ink:sliver", [90, 160], [0, 61, 88, 64])];
    let dot = blob(r, "ink:dot", [64, 64], [6, 10, 40, 61]);

    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.tip = BrushTip::Masks { assets: tips.clone().into(), order: Default::default() };
    let dry = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let single = DabStyle { tip: BrushTip::Mask(tips[0].clone()), ..dry.clone() };
    let mut cases = Vec::new();
    for rule in [BrushAccumulation::Flow, BrushAccumulation::Uniform, BrushAccumulation::Max, BrushAccumulation::Gradual] {
        for anti_aliasing in [true, false] {
            let mut style = dry.clone();
            style.rendering = BrushRendering { accumulation: rule, anti_aliasing, ..style.rendering };
            cases.push((format!("dry {rule:?} aa={anti_aliasing}"), style, paint_target));
            for classic_tip_lod in [false, true] {
                let mut style = ordered_tip::ordered(rule);
                style.rendering.anti_aliasing = anti_aliasing;
                (style.tip, style.classic_tip_lod) = (single.tip.clone(), classic_tip_lod);
                cases.push((format!("ordered {rule:?} aa={anti_aliasing} classic={classic_tip_lod}"), style, paint_target));
            }
        }
    }
    cases.push(("erase".into(), DabStyle::for_brush(&brush, StrokeTool::Eraser), paint_target));
    cases.push(("mask".into(), dry.clone(), mask_target));
    cases.push(("mask erase".into(), DabStyle { mode: DabMode::Erase, ..single.clone() }, mask_target));
    for (blur, pull, dilution, mix_space) in [(0.0, 0.4, 0.0, ColorMixSpace::Paint), (0.6, 0.9, 0.5, ColorMixSpace::Oklab)] {
        let mut wet = brush.clone();
        wet.wet_mix = BrushWetMix { pull, charge: 0.8, attack: 0.7, dilution, blur, mix_space, ..Default::default() };
        let style = DabStyle::for_brush(&wet, StrokeTool::Brush);
        assert!(style.stamp_wet_mix());
        cases.push((format!("wet blur={blur}"), style, paint_target));
    }
    for join in [SecondBrushJoin::Multiply, SecondBrushJoin::Wash, SecondBrushJoin::Normal] {
        let mut dual = brush.clone();
        let mut second = BrushSecond { join, ..Default::default() };
        second.brush.tip = BrushTip::Mask(dot.clone());
        dual.second_brush = Some(second);
        cases.push((format!("second brush {join:?}"), DabStyle::for_brush(&dual, StrokeTool::Brush), paint_target));
    }
    {
        let mut dual = brush.clone();
        dual.second_color = Some(TipSecondColor { tip: BrushTip::Mask(dot.clone()), strength: 1.0 });
        dual.wet_mix = BrushWetMix { pull: 0.4, charge: 1.0, attack: 1.0, ..Default::default() };
        cases.push(("second color".into(), DabStyle::for_brush(&dual, StrokeTool::Brush), paint_target));
    }

    let full = crate::test_support::view(EXTENT);
    let half = layer_render::ViewState { width_px: EXTENT[0] / 2, height_px: EXTENT[1] / 2, document_to_surface: [0.5, 0.0, 0.0, 0.5, 0.0, 0.0] };
    for (label, style, target) in cases {
        let dabs: Vec<_> = scattered(36, style.second_brush.is_some()).into_iter().map(|dab| Dab { dilution: style.wet_mix.dilution, ..dab }).collect();
        let frames: Vec<&[Dab]> = dabs.chunks(9).collect();
        for view in [full, half] {
            let [ink, whole] = canvas.assert_ink_matches_whole_square(target, &style, &frames, view, &label);
            assert!(ink < whole, "{label}: {ink} of {whole}");
        }
    }
}

#[test]
fn soft_off_centre_ink_paints_the_same_pixels_at_reduced_pitch() {
    let mut canvas = Canvas::new();
    let target = target(&canvas.doc);
    let id = AssetId::from("ink:soft");
    let bytes: Vec<u8> = (0..32 * 32).map(|i| {
        let distance = (((i % 32) as f32 - 18.0) / 7.0).hypot(((i / 32) as f32 - 14.0) / 7.0).min(1.0);
        (127.5 * (1.0 + (std::f32::consts::PI * distance).cos())).round() as u8
    }).collect();
    canvas.r.prepare_asset(&id, HostImage { width: 32, height: 32, stride: 32, format: PixelFormat::R8Unorm, bytes: &bytes }).unwrap();
    let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    style.tip = BrushTip::Mask(id);
    for (radius, pitch) in [(100.0, 4), (48.0, 2)] {
        let dabs = [0.0f32, 0.5, 2.2].map(|angle| Dab {
            rotation: [angle.cos(), angle.sin()],
            ..make_dab([224.3 + angle * 5.0, 160.7], radius, [0.02, 0.3, 0.6, 1.0], 0.01, 1.0)
        });
        let [ink, whole] = canvas.assert_ink_matches_whole_square(target, &style, &[&dabs[..2], &dabs[2..]], crate::test_support::view(EXTENT), &format!("pitch {pitch}"));
        assert_eq!(canvas.storage, Some((StorageMode::ReducedSingle, Some(pitch))));
        assert!(ink < whole * 0.8);
    }
}

#[test]
fn a_centred_dot_touches_its_own_page_and_redraws_only_its_ink() {
    let extent = [768, 768];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let id = blob(&mut r, "ink:middle", [256, 256], [96, 96, 160, 160]);
    let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    style.tip = BrushTip::Mask(id);
    let doc = paint_document(extent, "dot");
    let tid = target(&doc);
    let dab = make_dab([384.0, 384.0], 200.0, [1.0, 0.0, 0.0, 1.0], 1.0, 1.0);
    for (style, pages, reach) in [(style.clone(), 9, 201), (inked(&r, &style), 1, 55)] {
        assert_eq!(layer_render::stamp_touched_pages(&style, &[dab], extent, 0).len(), pages);
        submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
        let batches = [(DabBatchKind::Persistent, 0), (DabBatchKind::Preview, 1)]
            .map(|(kind, first)| make_batch(tid, 1, kind, first == 0, false, first, 1, style.clone(), extent));
        submit_ready(&mut r, FramePacket { dabs: &[dab, dab], dab_batches: &batches, ..packet(doc.scene(), extent) }).unwrap();
        let active = r.stamp.active.as_ref().unwrap();
        assert_eq!([active.committed_pages.len(), active.preview_pages.len()], [pages; 2]);
        let redrawn = active.preview_page_damage.values().copied().fold(crate::PixelRect::EMPTY, crate::PixelRect::union);
        assert_eq!(redrawn, crate::PixelRect::new(384 - reach, 384 - reach, 384 + reach, 384 + reach));
    }
}

#[test]
fn tip_set_ink_covers_every_resampled_tip() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    for (i, (extent, ink)) in [([64, 64], [9, 30, 10, 31]), ([33, 80], [0, 79, 33, 80]), ([7, 5], [3, 1, 6, 3]), ([200, 11], [150, 0, 200, 1]), ([90, 90], [0; 4])].into_iter().enumerate() {
        let assets: Arc<[AssetId]> = [blob(&mut r, &format!("ink:set{i}"), extent, ink), blob(&mut r, "ink:largest", [211, 128], [5, 5, 9, 9])].into();
        let bounds = TipBounds::of_tip(&BrushTip::Masks { assets: assets.clone(), order: Default::default() }, |id| r.tip_bounds(id));
        for (bounds, id) in bounds.iter().zip(assets.iter()) {
            let mask = r.mask(id).unwrap();
            let mips = layer_core::tip_masks::build_tip_mip_chain(
                mask.picture_kind(), mask.extent[0], mask.extent[1], &mask.source,
                layer_core::tip_masks::PictureKind::Gray, 211, 211,
            );
            let exact = TipBounds::of_bytes(&mips[0].2, 211, 211);
            assert_eq!(bounds.extent, [211; 2]);
            assert!((0..2).all(|a| exact.min[a] >= exact.max[a] || (bounds.min[a] <= exact.min[a] && exact.max[a] <= bounds.max[a])), "{extent:?}: {bounds:?} must cover {exact:?}");
            assert_eq!(bounds.min[0] >= bounds.max[0], ink == [0; 4] && id == &assets[0]);
        }
    }
    let big = blob(&mut r, "ink:downscale-1023", [1023, 1023], [511, 0, 512, 1023]);
    let small = blob(&mut r, "ink:downscale-64", [64, 64], [10, 10, 20, 20]);
    let pair: Arc<[AssetId]> = [big.clone(), small].into();
    let down_bounds = TipBounds::of_tip_within(
        &BrushTip::Masks { assets: pair, order: Default::default() },
        layer_core::tip_masks::MAX_TIP_SIDE,
        |id| r.tip_bounds(id),
    );
    let mask = r.mask(&big).unwrap();
    let mips = layer_core::tip_masks::build_tip_mip_chain(
        mask.picture_kind(), mask.extent[0], mask.extent[1], &mask.source,
        layer_core::tip_masks::PictureKind::Rgba, 512, 512,
    );
    let alpha: Vec<u8> = mips[0].2.as_chunks::<4>().0.iter().map(|px| px[0]).collect();
    let exact = TipBounds::of_bytes(&alpha, 512, 512);
    assert_eq!(down_bounds[0].extent, [512; 2]);
    assert!(down_bounds[0].min[0] <= exact.min[0] && exact.max[0] <= down_bounds[0].max[0], "{:?} must cover {:?}", down_bounds[0], exact);
}

#[test]
fn mixed_color_array_bounds_match_uncropped_rendering_at_tile_boundary() {
    let extent = [512u32, 512];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let doc = paint_document(extent, "mixed-bounds");
    let tid = target(&doc);

    let mut gray_cropped = vec![0u8; 1023 * 1023];
    for y in 0..1023 {
        gray_cropped[y * 1023 + 511] = 255;
    }
    let mut gray_uncropped = gray_cropped.clone();
    gray_uncropped[1022 * 1023 + 1022] = 255;

    let g_crop = AssetId::from("ink:gray-1023-col511");
    let g_full = AssetId::from("ink:gray-1023-col511-full");
    let rgba_id = AssetId::from("ink:rgba-active");
    r.prepare_project_asset(
        &g_crop,
        layer_core::ProjectAsset::from_packed([1023, 1023], PixelFormat::R8Unorm, gray_cropped.into()).unwrap(),
    ).unwrap();
    r.prepare_project_asset(
        &g_full,
        layer_core::ProjectAsset::from_packed([1023, 1023], PixelFormat::R8Unorm, gray_uncropped.into()).unwrap(),
    ).unwrap();
    r.prepare_project_asset(
        &rgba_id,
        layer_core::ProjectAsset::from_packed([64, 64], PixelFormat::Rgba8Unorm, [255u8, 0, 0, 255].repeat(64 * 64).into()).unwrap(),
    ).unwrap();

    let render_slot0 = |r: &mut WgpuRasterizer, gray_id: AssetId, stroke_id: u64| -> Vec<[f32; 4]> {
        let mut b = default_brush(DefaultBrushPreset::Paintbrush);
        b.diameter = 2000.0;
        b.flow = 1.0;
        b.opacity = 1.0;
        b.rendering = BrushRendering { accumulation: BrushAccumulation::Flow, anti_aliasing: true, ..Default::default() };
        b.tip = BrushTip::Masks { assets: Arc::from([gray_id, rgba_id.clone()]), order: Default::default() };
        b.tip_colors = Arc::from([None, Some(layer_core::PictureColor::Picture)]);
        b.grain = None;
        b.wet_mix = BrushWetMix::default();
        b.second_brush = None;
        b.second_color = None;
        let mut style = DabStyle::for_brush(&b, StrokeTool::Brush);
        style.blend_space = BlendSpace::Perceptual;
        style.tip_bounds = style.ink_bounds(|id| r.tip_bounds(id));
        let dab = Dab {
            center: Point { x: 251.0, y: 256.0 },
            radii: [1000.0, 1000.0],
            rotation: [1.0, 0.0],
            motion: [0.0, 0.0],
            color_rgba_linear: [1.0, 1.0, 1.0, 1.0],
            flow: 1.0,
            hardness: 1.0,
            dilution: 0.0,
            previous: [0.0; 4],
            previous_contact: [0.0; 4],
            contact: [0.0; 4],
            material: [0.0; 4],
            texture_sign: [1.0, 1.0],
            live: Default::default(),
        };
        let mut batch = make_batch(tid, stroke_id, DabBatchKind::Persistent, true, true, 0, 1, style.clone(), extent);
        batch.damage = style.damage(&[dab]);
        submit_settled(r, FramePacket { reset_layers: true, dabs: &[dab], dab_batches: &[batch], ..packet(doc.scene(), extent) });
        canonical_pixels(r)
    };

    let cropped = render_slot0(&mut r, g_crop, 1);
    let uncropped = render_slot0(&mut r, g_full, 2);
    let px256 = uncropped[256 * 512 + 256];
    assert!(px256[3] > 0.01, "expected bilinear paint past tile boundary x=256: {px256:?}");
    assert_eq!(
        cropped[256 * 512 + 256].map(f32::to_bits),
        px256.map(f32::to_bits),
        "mixed array cropped tile boundary at x=256: cropped={:?} uncropped={px256:?}",
        cropped[256 * 512 + 256],
    );
    let diffs = cropped.iter().zip(&uncropped).filter(|(a, b)| a.map(f32::to_bits) != b.map(f32::to_bits)).count();
    assert_eq!(diffs, 0, "cropped mixed array differed from uncropped in {diffs} pixels");
}
