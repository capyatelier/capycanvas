use super::*;
use layer_core::BrushWetMix;

const EXTENT: [u32; 2] = [256, 128];
const CENTER: [f32; 2] = [128.0, 64.0];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Paint { OneColor, ColorPerStamp, Mixing }
const PAINTS: [Paint; 3] = [Paint::OneColor, Paint::ColorPerStamp, Paint::Mixing];

fn washed(paint: Paint, tip: BrushTip, wet_edge: f32) -> DabStyle {
    let mut style = if paint == Paint::Mixing {
        DabStyle::for_brush(&wet_test_brush(BrushWetMix { dilution: 0.4, pull: 0.3, ..Default::default() }, BrushAccumulation::Flow), StrokeTool::Brush)
    } else {
        stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal)
    };
    style.opacity = 0.7;
    style.tip = tip;
    style.rendering.wet_edge = wet_edge;
    style
}

fn stroke(paint: Paint) -> Vec<Dab> {
    (0..24).map(|i| {
        let color = if paint == Paint::ColorPerStamp && i % 2 == 1 { [0.2, 0.7, 0.4, 1.0] } else { [0.3, 0.5, 0.8, 1.0] };
        let mut dab = make_dab([30.0 + 8.0 * i as f32, 60.0 + (i % 3) as f32 * 4.0], 22.0, color, 0.5, 0.8);
        dab.contact = [1.0, 0.0, i as f32 * 0.4, 1.0];
        dab.dilution = if paint == Paint::Mixing { 0.4 } else { 0.0 };
        dab
    }).collect()
}

struct Canvas { r: WgpuRasterizer, doc: Document, blot: BrushTip }

impl Canvas {
    fn new() -> Self { Self::of(SampleDepth::F32) }

    fn of(depth: SampleDepth) -> Self {
        let doc = doc_with_color(EXTENT, DocumentColor { space: RgbSpace::Srgb, depth });
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let blot = second_tip_image(&mut r, "test:wet-edge-blot", |d| (((1.05 - d) * 6.0).clamp(0.0, 1.0) * 255.0) as u8);
        Self { r, doc, blot }
    }

    fn ground(&mut self, color: [f32; 4]) {
        let plain = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        let batch = make_batch(target(&self.doc), 1, DabBatchKind::Persistent, true, true, 0, 1, plain, EXTENT);
        let dab = make_dab(CENTER, 300.0, color, 1.0, 1.0);
        submit_settled(&mut self.r, FramePacket { reset_layers: true, dabs: &[dab], dab_batches: &[batch], ..packet(self.doc.scene(), EXTENT) });
    }

    fn dabbed(&mut self, ground: [f32; 4], paint: Paint, wet_edge: f32, change: impl Fn(&mut DabStyle)) -> Vec<[f32; 4]> {
        let mut style = washed(paint, BrushTip::AnalyticEllipse, wet_edge);
        change(&mut style);
        self.loaded(ground, &style, 1.0)
    }

    fn loaded(&mut self, ground: [f32; 4], style: &DabStyle, paint_left: f32) -> Vec<[f32; 4]> {
        self.ground(ground);
        let mut dab = make_dab(CENTER, 48.0, [0.3, 0.5, 0.8, 1.0], 0.5, 1.0);
        dab.contact = [1.0, 0.0, 0.0, 1.0];
        dab.material[2] = paint_left;
        dab.dilution = style.wet_mix.dilution;
        paint_frames(&mut self.r, &self.doc, EXTENT, style, &[vec![dab]])
    }

    fn cut(&mut self, style: &DabStyle, dabs: &[Dab], cuts: &[usize], predict: bool) -> Vec<[f32; 4]> {
        self.ground([0.9, 0.85, 0.7, 0.5]);
        let Self { r, doc, .. } = self;
        let mut at = 0;
        for (i, &cut) in cuts.iter().chain([&dabs.len()]).enumerate() {
            let mut batch = make_batch(target(doc), 7, DabBatchKind::Persistent, i == 0, false, 0, (cut - at) as u32, style.clone(), EXTENT);
            batch.first_stroke_dab = at as u64;
            submit_ready(r, FramePacket { dabs: &dabs[at..cut], dab_batches: &[batch], ..packet(doc.scene(), EXTENT) }).unwrap();
            at = cut;
            if predict && at < dabs.len() {
                let ahead = &dabs[at..(at + 3).min(dabs.len())];
                let guess = make_batch(target(doc), 7, DabBatchKind::Preview, false, false, 0, ahead.len() as u32, style.clone(), EXTENT);
                submit_ready(r, FramePacket { dabs: ahead, dab_batches: &[guess], ..packet(doc.scene(), EXTENT) }).unwrap();
            }
        }
        let stored = !r.stamp.active.as_ref().unwrap().fields[EDGE_DEPTH].is_empty();
        assert_eq!(stored, style.rendering.wet_edge > 0.0, "only a wet edge stores its depth");
        paint_frames(r, doc, EXTENT, style, &[])
    }
}

const MIDDLE: usize = 64 * 256 + 128;
const RIM: usize = 64 * 256 + 128 + 45;

fn near(a: [f32; 4], b: [f32; 4]) -> bool { a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3) }

#[test]
fn a_wet_edge_is_the_same_however_the_frames_and_predictions_fall() {
    let mut canvas = Canvas::new();
    for (paint, accumulation, rounding) in [
        (Paint::OneColor, BrushAccumulation::Max, 0.0),
        (Paint::OneColor, BrushAccumulation::Flow, 2e-4),
        (Paint::ColorPerStamp, BrushAccumulation::Flow, 2e-4),
        (Paint::Mixing, BrushAccumulation::Flow, 2e-4),
    ] {
        for tip in [BrushTip::AnalyticEllipse, canvas.blot.clone()] {
            let dabs = stroke(paint);
            let [plain, edged] = [0.0, 0.6].map(|wet_edge| {
                let mut style = washed(paint, tip.clone(), wet_edge);
                style.rendering.accumulation = accumulation;
                style
            });
            let whole = canvas.cut(&edged, &dabs, &[], false);
            assert!(whole != canvas.cut(&plain, &dabs, &[], false), "{paint:?} {tip:?}: the edge shows");
            for (cuts, predict) in [(&[1, 9, 10][..], false), (&[5, 17], true)] {
                let split = canvas.cut(&edged, &dabs, cuts, predict);
                let most = split.iter().flatten().zip(whole.iter().flatten()).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
                assert!(most <= rounding, "{paint:?} {accumulation:?} {tip:?}: frames cut at {cuts:?} differ by {most}");
            }
        }
    }
}

#[test]
fn a_wet_edge_pools_paint_at_the_rim_and_leaves_the_middle() {
    let mut canvas = Canvas::new();
    let ground = [0.95, 0.9, 0.8, 1.0];
    for paint in PAINTS {
        let (plain, edged) = (canvas.dabbed(ground, paint, 0.0, |_| {}), canvas.dabbed(ground, paint, 1.0, |_| {}));
        assert!(near(plain[MIDDLE], edged[MIDDLE]), "{paint:?}: {:?} against {:?}", edged[MIDDLE], plain[MIDDLE]);
        assert!((0..3).all(|c| edged[RIM][c] < plain[RIM][c] - 0.05), "{paint:?}: {:?} against {:?}", edged[RIM], plain[RIM]);
    }
}

#[test]
fn a_wet_edge_respects_the_selection_and_locked_opacity() {
    let mut canvas = Canvas::new();
    let ground = [0.6, 0.55, 0.5, 0.6];
    for paint in PAINTS {
        let free = canvas.dabbed(ground, paint, 0.8, |_| {});
        let left = Selection::polygon(vec![Point { x: 0.0, y: 0.0 }, Point { x: 128.0, y: 0.0 }, Point { x: 128.0, y: 128.0 }, Point { x: 0.0, y: 128.0 }]).unwrap();
        let selected = canvas.dabbed(ground, paint, 0.8, |style| style.selection = Some(Arc::new(left.clone())));
        let untouched = canvas.dabbed(ground, paint, 0.8, |style| style.opacity = 0.0);
        for (i, pixel) in selected.iter().enumerate() {
            let expected = if i % 256 < 127 { &free } else if i % 256 > 128 { &untouched } else { continue };
            assert!(near(*pixel, expected[i]), "{paint:?} pixel {i}: {pixel:?} against {:?}", expected[i]);
        }
        let [locked, locked_plain] = [0.8, 0.0].map(|wet_edge| canvas.dabbed(ground, paint, wet_edge, |style| style.alpha_locked = true));
        assert!(locked.iter().all(|pixel| (pixel[3] - untouched[0][3]).abs() < 1e-3), "{paint:?}: locked opacity stays");
        assert!(locked[RIM][0] < locked_plain[RIM][0] - 0.02, "{paint:?}: the locked rim still deepens");
    }
}

#[test]
fn a_wet_edge_erases_more_at_the_rim() {
    let mut canvas = Canvas::new();
    let ground = [0.6, 0.55, 0.5, 1.0];
    let [plain, edged] = [0.0, 1.0].map(|wet_edge| canvas.dabbed(ground, Paint::OneColor, wet_edge, |style| style.mode = DabMode::Erase));
    assert!(near(plain[MIDDLE], edged[MIDDLE]));
    assert!(edged[RIM][3] < plain[RIM][3] - 0.1, "{:?} against {:?}", edged[RIM], plain[RIM]);
}

#[test]
fn a_more_diluted_stamp_lays_less_with_and_without_an_edge() {
    for depth in [SampleDepth::U8, SampleDepth::F32] {
        let mut canvas = Canvas::of(depth);
        for (ordered, wet_edge) in [(false, 0.0), (true, 0.0), (false, 0.5), (true, 0.5)] {
            let mut style = washed(Paint::Mixing, BrushTip::AnalyticEllipse, wet_edge);
            (style.ordered_stamp, style.wet_mix.dilution) = (ordered, 0.0);
            let mut laid = |dilutions: [f32; 2]| {
                let dabs = [(64.0, dilutions[0]), (192.0, dilutions[1])].map(|(x, dilution)| Dab {
                    contact: [1.0, 0.0, x / 60.0, 1.0], dilution, ..make_dab([x, 64.0], 30.0, [0.3, 0.5, 0.8, 1.0], 0.9, 1.0)
                });
                canvas.ground([0.0; 4]);
                let pixels = paint_frames(&mut canvas.r, &canvas.doc, EXTENT, &style, &[dabs.to_vec()]);
                [64, 192].map(|x| pixels[64 * 256 + x][3])
            };
            let ([full, thin], [thin_first, full_last]) = (laid([0.0, 0.8]), laid([0.8, 0.0]));
            let place = format!("{depth:?}, ordered {ordered}, edge {wet_edge}: {full}, {thin}");
            assert!(full > 0.3 && thin > 0.02 && thin < 0.6 * full, "{place}");
            assert!((full - full_last).abs() < 0.01 && (thin - thin_first).abs() < 0.01, "{place}: {full_last}, {thin_first}");
        }
    }
}

#[test]
fn paint_a_brush_does_not_lay_grows_no_wet_edge() {
    let load = |change: fn(&mut BrushWetMix)| {
        let mut style = washed(Paint::Mixing, BrushTip::AnalyticEllipse, 0.5);
        change(&mut style.wet_mix);
        wet_edge(&style, false)
    };
    assert!(load(|_| {}));
    assert!(!load(|mix| mix.charge = 0.0));
    assert!(!load(|mix| mix.transparency = layer_core::WetTransparency::Keep));
    assert!(load(|mix| mix.dilution = 0.99));
    assert!(!load(|mix| mix.dilution = 1.0));
    assert!(load(|mix| (mix.dilution, mix.wetness_jitter) = (1.0, 0.2)), "some stamps still carry paint");
    let mut contact = washed(Paint::OneColor, BrushTip::AnalyticEllipse, 0.5);
    contact.contact = Some(Default::default());
    assert!(!wet_edge(&contact, false));
    assert!(!wet_edge(&washed(Paint::OneColor, BrushTip::AnalyticEllipse, 0.0), false));
}

#[test]
fn a_wet_edge_fades_out_with_the_paint_left_on_the_brush() {
    let mut canvas = Canvas::new();
    let ground = [0.95, 0.9, 0.8, 1.0];
    for tip in [BrushTip::AnalyticEllipse, canvas.blot.clone()] {
        let mut rim = |dilution: f32, paint_left: f32| {
            let [plain, edged] = [0.0, 1.0].map(|wet_edge| {
                let mut style = washed(Paint::Mixing, tip.clone(), wet_edge);
                style.wet_mix.dilution = dilution;
                canvas.loaded(ground, &style, paint_left)
            });
            plain.iter().zip(&edged).map(|(plain, edged)| plain[0] - edged[0]).fold(0.0, f32::max)
        };
        let [full, half, dry] = [1.0, 0.5, 0.0].map(|paint_left| rim(0.4, paint_left));
        assert!(full > 0.1 && half < 0.7 * full && half > 0.1 * full && dry < 1e-3, "{tip:?}: {full}, {half}, {dry}");
        assert!(rim(0.99, 1.0) > 0.02 && rim(1.0, 1.0) == 0.0, "{tip:?}: at full Dilution the brush lays no paint");
    }
}
