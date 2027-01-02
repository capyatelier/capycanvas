use super::*;
use crate::symmetry_tests::{guide_at, set_guide};
use crate::taper_tests::{ready_brush, settle, stroke, tiles};
use layer_core::{BlenderKind, BrushSnapshot, DefaultBrushPreset, Point, Rect, Selection, Stroke, StrokeId, StrokePoint, StrokeTool, SymmetryMode, default_brush};
use layer_render::{DabStyle, ViewState};
use layer_engine::{CanvasEngine, InputProducer, InstantFeedbackConfig, PenEvent, SampleFlags, ViewTransform, input_queue};

type Canvas = (InputProducer<PenEvent>, Box<CanvasEngine<WgpuRasterizer>>);

const EXTENT: [u32; 2] = [640, 512];
const HALF: [f32; 6] = [0.5, 0., 0., 0.5, 0., 0.];
const QUARTER: [f32; 6] = [0.25, 0., 0., 0.25, 0., 0.];
const FULL_SIZE: [f32; 6] = [1., 0., 0., 1., 0., 0.];

fn painting() -> Document {
    let mut doc = document_at(EXTENT);
    paint_mut(&mut doc, 0).base = Some(layer_core::authored::PaintBase::new(rgba8_source(EXTENT, |x, y| {
        let wave = |scale: f32, phase: f32| (((x as f32 * 0.7 + y as f32) / scale + phase).sin() * 90. + 128.) as u8;
        let hole = (x as f32 - 440.).hypot(y as f32 - 200.) / 50.;
        [wave(37., 0.), wave(61., 1.), wave(23., 2.), ((hole - 1.).clamp(0., 1.) * 255.) as u8]
    }).into()));
    let paint = doc.scene().order()[0];
    doc.apply(doc.select_occurrence_edit(paint).unwrap()).unwrap();
    doc
}

fn views(document_to_surface: [f32; 6], revision: u64) -> (ViewState, ViewTransform) {
    let [a, b, c, d, e, f] = document_to_surface;
    let scale = a * d - b * c;
    let inverse = [d / scale, -b / scale, -c / scale, a / scale, (c * f - d * e) / scale, (b * e - a * f) / scale];
    let side = a.hypot(b);
    let [width_px, height_px] = EXTENT.map(|length| (length as f32 * side) as u32);
    (ViewState { width_px, height_px, document_to_surface }, ViewTransform { revision, surface_to_document: inverse })
}

fn canvas(doc: Document, document_to_surface: [f32; 6], reference: bool) -> Canvas {
    let mut r = crate::memory::memory_tests::renderer(doc.composition().color,
        layer_core::DeviceMemoryFacts { budget_bytes: Some(2 << 30), ..Default::default() }).unwrap();
    r.test.reference = reference;
    let (input, consumer) = input_queue(256);
    let (view, transform) = views(document_to_surface, 0);
    let mut engine = Box::new(CanvasEngine::new(r, doc, consumer, view, transform).unwrap());
    engine.set_instant_feedback(InstantFeedbackConfig { enabled: true, use_platform_prediction: false, prediction_horizon_micros: 16_000, ..Default::default() }).unwrap();
    settle(&mut engine);
    (input, engine)
}

fn choose((_, engine): &mut Canvas, brush: &BrushSnapshot) {
    engine.set_brush(brush.clone()).unwrap();
    ready_brush(engine, brush);
}

fn turning_stroke(first: u64) -> Vec<PenEvent> {
    stroke(first, 60, |t| ([150. + 340. * (t * 2.).min(1.), 170. + 230. * (t * 2. - 1.).max(0.)], 0.7))
}

fn seen_through(events: &[PenEvent], [a, b, c, d, e, f]: [f32; 6], view_revision: u64) -> Vec<PenEvent> {
    events.iter().map(|event| {
        let Point { x, y } = event.surface_position;
        PenEvent { surface_position: Point { x: a * x + c * y + e, y: b * x + d * y + f }, view_revision, ..*event }
    }).collect()
}

fn play((input, engine): &mut Canvas, events: &[PenEvent], cadence: usize, mut shown: impl FnMut(&WgpuRasterizer)) {
    for frame in events.chunks(cadence) {
        for event in frame { input.push(*event).unwrap(); }
        loop {
            engine.backend_mut().wait_idle().unwrap();
            engine.render_frame_at(frame.last().unwrap().timestamp_ns).unwrap();
            if !engine.has_pending_input() { break; }
        }
        shown(engine.backend());
    }
}

fn predicted_batches(r: &WgpuRasterizer) -> usize {
    r.artwork_frame.iter().flat_map(|frame| &frame.previews).filter(|batch| batch.dab_count > 0).count()
}

fn predicts_at_the_shown_size(brush: &BrushSnapshot) -> bool {
    !matches!(brush.blender.kind, BlenderKind::Dither | BlenderKind::Scatter)
}

fn blenders() -> impl Iterator<Item = (DefaultBrushPreset, BrushSnapshot)> {
    DefaultBrushPreset::ALL.into_iter().map(|preset| (preset, BrushSnapshot { diameter: 210., ..default_brush(preset) }))
        .filter(|(_, brush)| brush.execution == BrushExecution::Smudge)
}

fn pages(r: &WgpuRasterizer, stored: &[LayerPage]) -> BTreeMap<[u32; 2], Vec<[f32; 4]>> {
    stored.iter().map(|page| (page.coordinate, pixels(r, page.active().value_texture()))).collect()
}

fn saved_pages(r: &WgpuRasterizer, target: SourceTarget) -> BTreeMap<[u32; 2], Vec<[f32; 4]>> {
    pages(r, &r.paint_layers.iter().find(|layer| layer.id == target).unwrap().pages)
}

fn shrunk(page: &[[f32; 4]], level: u32) -> Vec<[f64; 4]> {
    let page = page.iter().map(|pixel| pixel.map(f64::from)).collect::<Vec<_>>();
    if level == 0 { page } else { crate::test_support::reduced(&page, [PAGE_SIZE; 2], level) }
}

#[test]
fn a_blender_predicts_over_several_batches_what_the_same_batches_save() {
    use DefaultBrushPreset::*;
    let doc = painting();
    let target = primary_target(&doc);
    let frame = packet(doc.scene(), EXTENT);
    let [mut shown, mut saved] = [(); 2].map(|_| {
        let mut r = crate::memory::memory_tests::renderer(doc.composition().color,
            layer_core::DeviceMemoryFacts { budget_bytes: Some(2 << 30), ..Default::default() }).unwrap();
        crate::test_support::submit_settled(&mut r, frame);
        r
    });
    let cases = [(Smudge, 1., 2, 0.05), (Blur, 1., 3, 0.05), (PainterlyBlender, 0.5, 3, 0.08), (Smudge, 0.5, 2, 0.05), (Chamois, 0.5, 3, 0.05), (WatercolorBlender, 1., 3, 0.2), (GrainyBlender, 1., 1, 0.08)];
    for (index, (preset, opacity, predicted, tolerance)) in cases.into_iter().enumerate() {
        let chosen = default_brush(preset);
        let brush = BrushSnapshot { diameter: 120., opacity, grain: chosen.grain.clone().filter(|_| preset == GrainyBlender), ..chosen };
        let style = DabStyle { wide_on_screen: true, blend_space: doc.composition().blend, ..DabStyle::for_brush(&brush, StrokeTool::Brush) };
        let id = StrokeId(index as u64 + 1);
        let points = [[140., 150.], [380., 330.]].into_iter().enumerate().map(|(i, [x, y])| StrokePoint {
            position: Point { x, y: if index % 2 == 0 { y } else { 480. - y } }, pressure: 1., tilt: [0.; 2], twist: 0., elapsed_micros: i as u32 * 80_000 }).collect::<Vec<_>>();
        let mut dabs = Vec::new();
        layer_engine::DabGenerator::generate(&Stroke::new(id, target, StrokeTool::Brush, brush, points).unwrap(), doc.composition().color.space, &mut dabs);
        let cut = |part: usize| dabs.len() * part / (predicted + 1);
        let batches = |parts: std::ops::Range<usize>, kind, style: &DabStyle| parts.map(|part| DabBatch {
            stroke_id: id, kind, first_dab: cut(part) as u32, dab_count: (cut(part + 1) - cut(part)) as u32,
            stroke_start: part == 0, stroke_end: kind == DabBatchKind::Persistent && part == predicted,
            ..dab_batch(target, style.clone(), dabs[cut(part)..cut(part + 1)].iter().fold(Rect::EMPTY, |area, dab| area.union(dab.bounds())))
        }).collect::<Vec<_>>();
        let submit = |r: &mut WgpuRasterizer, batches: &[DabBatch], at| {
            crate::test_support::submit_ready(r, FramePacket { dabs: &dabs, dab_batches: batches, view: views(at, 0).0, ..frame }).unwrap();
        };
        for r in [&mut shown, &mut saved] { submit(r, &batches(0..1, DabBatchKind::Persistent, &style), HALF); }
        let rest = batches(1..predicted + 1, DabBatchKind::Persistent, &style);
        submit(&mut saved, &rest, HALF);
        let [before, expected] = [&shown, &saved].map(|r| saved_pages(r, target));
        let narrow = DabStyle { wide_on_screen: false, ..style.clone() };
        for (style, at, level) in [(&style, HALF, 1), (&style, FULL_SIZE, 0), (&style, HALF, 1), (&style, QUARTER, 2), (&narrow, HALF, 0)] {
            submit(&mut shown, &batches(1..predicted + 1, DabBatchKind::Preview, style), at);
            let what = format!("{preset:?} at opacity {opacity} in {predicted} batches at level {level}");
            assert_eq!(shown.preview_level, level, "{what}");
            let drawn = pages(&shown, shown.preview_pages_for(target));
            assert!(drawn.len() >= 4, "{what} crosses a page corner");
            if level == 0 {
                assert!(drawn.iter().all(|(at, page)| *page == expected[at]), "{what}");
            } else {
                let differences = |shown: &dyn Fn(&[u32; 2]) -> Vec<[f64; 4]>| {
                    let mut all = drawn.keys().flat_map(|at| shown(at).into_iter().zip(shrunk(&expected[at], level))
                        .flat_map(|(a, b)| std::array::from_fn::<_, 4, _>(|c| (a[c] - b[c]).abs())).collect::<Vec<_>>()).collect::<Vec<_>>();
                    all.sort_by(f64::total_cmp);
                    [all.iter().sum::<f64>() / all.len() as f64, all[all.len() * 99 / 100]]
                };
                let [error, change] = [differences(&|at| shrunk(&drawn[at], 0)), differences(&|at| shrunk(&before[at], level))];
                assert!(change[0] > 0.0005 && error[0] < tolerance * change[0] && error[1] < tolerance * change[1], "{what}: {error:?} of {change:?}");
            }
        }
        submit(&mut shown, &rest, HALF);
        assert!(saved_pages(&shown, target) == expected, "{preset:?} saves the same paint after its temporary part");
    }
}

#[test]
fn a_blender_predicts_at_the_shown_size_what_it_would_draw_at_full_size() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Case { Plain, PartialOpacity, AlphaLocked, Selected, Masked, Mirrored, MovedByBlocks, MovedBetweenBlocks, Turned, Flipped }
    use Case::*;
    let triangle = Selection::polygon(vec![Point { x: 190., y: 100. }, Point { x: 560., y: 130. }, Point { x: 440., y: 470. }]).unwrap();
    let mut canvases = [false, true].map(|reference| canvas(painting(), HALF, reference));
    let mut first = 1;
    for case in [Plain, PartialOpacity, AlphaLocked, Selected, Masked, Mirrored, MovedByBlocks, MovedBetweenBlocks, Turned, Flipped] {
        let mut doc = painting();
        let paint = doc.scene().order()[0];
        match case {
            AlphaLocked => doc.artwork.occurrences.get_mut(paint).unwrap().alpha_locked = true,
            Selected => doc.working.selection = Some(triangle.clone()),
            Masked => { coverage_mask(&mut doc, paint, [0; 2], Some(triangle.clone())); }
            MovedByBlocks => doc.artwork.occurrences.get_mut(paint).unwrap().offset = [36, 20],
            MovedBetweenBlocks => doc.artwork.occurrences.get_mut(paint).unwrap().offset = [37, 21],
            _ => {}
        }
        let at = match case { Turned => [0.4, 0.3, -0.3, 0.4, 160., 0.], Flipped => [-0.5, 0., 0., 0.5, 320., 0.], _ => HALF };
        for (_, engine) in &mut canvases {
            engine.replace_document_idle(doc.clone());
            let (view, transform) = views(at, case as u64);
            engine.set_view(view, transform);
            settle(engine);
        }
        if case == Mirrored {
            for canvas in &mut canvases { set_guide(canvas, Some(guide_at(290., SymmetryMode::Mirror, 2))); }
        }
        let used = blenders().filter(|(preset, brush)| predicts_at_the_shown_size(brush)
            && (case == Plain || matches!(preset, DefaultBrushPreset::Smudge | DefaultBrushPreset::Chamois)));
        for (preset, brush) in used {
            let brush = BrushSnapshot { opacity: if case == PartialOpacity { 0.5 } else { brush.opacity }, ..brush };
            let events = seen_through(&turning_stroke(first), at, case as u64);
            first += 100;
            for canvas in &mut canvases { choose(canvas, &brush); }
            let finely_detailed = matches!(preset, DefaultBrushPreset::BristleBlender | DefaultBrushPreset::GrainyBlender | DefaultBrushPreset::Chamois
                | DefaultBrushPreset::WatercolorBlender);
            let most = if finely_detailed { 0.02 } else { 0.01 };
            for (place, part) in [("contact", 0..8), ("turn", 8..36)] {
                for canvas in &mut canvases { play(canvas, &events[part.clone()], 4, |_| ()); }
                let [shown, exact] = [&canvases[0], &canvases[1]].map(|canvas| canvas.1.backend());
                assert_eq!([shown.preview_level > 0, exact.preview_level > 0], [case != MovedBetweenBlocks, false], "{case:?} {preset:?} {place}");
                let cache = shown.scale_display.as_ref().unwrap();
                let error = quality(&pixels(shown, cache.texture()), &pixels(exact, crate::test_support::document_texture(exact)), cache.plan, cache.texture().format());
                assert!(error[0] < 0.001 && error[1] < most, "{case:?} {preset:?} {place}: {error:?}");
            }
            for (input, engine) in &mut canvases {
                input.push(PenEvent { phase: layer_engine::PenPhase::Cancel, sequence: events[36].sequence, ..events[35] }).unwrap();
                settle(engine);
            }
        }
    }
}

#[test]
fn a_blender_keeps_its_shown_size_through_a_zoom_and_saves_the_same_paint_after_a_late_correction() {
    let [mut steady, mut corrected] = [(); 2].map(|_| canvas(painting(), HALF, false));
    let untouched = tiles(&steady.1);
    let views_shown = [(0..20, HALF), (20..40, FULL_SIZE), (40..60, HALF)];
    for (index, (preset, brush)) in blenders().enumerate() {
        let events = turning_stroke(index as u64 * 100 + 1);
        let mut late = events.clone();
        late[24] = PenEvent { flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0), pressure: 0.2, ..events[24] };
        for (canvas, events, cadence) in [(&mut steady, events.clone(), 4), (&mut corrected, late, 12)] {
            choose(canvas, &brush);
            let mut frames = [0; 2];
            for (part, at) in views_shown.clone() {
                let revision = (index * 3 + part.start / 20 + 1) as u64;
                let (view, transform) = views(at, revision);
                canvas.1.set_view(view, transform);
                let mut seen = seen_through(&events[part.clone()], at, revision);
                if cadence == 12 && part.contains(&30) {
                    seen.insert(12, PenEvent { flags: SampleFlags::CORRECTION, pressure: 0.7, ..seen[4] });
                }
                play(canvas, &seen, cadence, |r| {
                    if predicted_batches(r) == 0 { return; }
                    frames[usize::from(at == HALF)] += 1;
                    assert_eq!(r.preview_level > 0, at == HALF && predicts_at_the_shown_size(&brush), "{preset:?} at {at:?} predicts at level {}", r.preview_level);
                });
            }
            assert!(frames.iter().all(|&frames| frames > 0), "{preset:?} shows its temporary part at both sizes: {frames:?}");
            settle(&mut canvas.1);
        }
        let painted = tiles(&steady.1);
        assert!(painted != untouched, "{preset:?} paints");
        assert!(painted == tiles(&corrected.1), "{preset:?} saves the same paint when its frames and a correction arrive late");
        for (_, engine) in [&mut steady, &mut corrected] {
            assert!(engine.undo().unwrap());
            settle(engine);
            assert!(tiles(engine) == untouched, "{preset:?} undoes to the paint before it");
        }
    }
}

#[test]
fn a_blender_keeps_its_wide_on_screen_preview_level_when_live_size_crosses_threshold() {
    for (preset, start_px, mid_px, expect_reduced) in [
        (DefaultBrushPreset::Smudge, 99.0f32, 101.0f32, false),
        (DefaultBrushPreset::Smudge, 101.0, 99.0, true),
        (DefaultBrushPreset::DitherBlender, 101.0, 99.0, false),
        (DefaultBrushPreset::ScatterBlender, 101.0, 99.0, false),
    ] {
        let mut c = canvas(painting(), HALF, false);
        let mut b = BrushSnapshot { diameter: 2. * start_px, ..default_brush(preset) };
        b.stabilization.strength = 0.;
        let base = layer_core::StrokeInk::from_brush(&b);
        choose(&mut c, &b);
        let events = turning_stroke(100);
        let mut saw_half = false;
        let mut saw_full = false;
        for (part, at, rev) in [(0..24, HALF, 1u64), (24..40, FULL_SIZE, 2), (40..58, HALF, 3)] {
            let (view, xform) = views(at, rev);
            c.1.set_view(view, xform);
            let seen = seen_through(&events[part.clone()], at, rev);
            for (offset, ev) in seen.iter().enumerate() {
                let global = part.start + offset;
                c.0.push(*ev).unwrap();
                c.1.capture_queued_contact(*ev);
                if global == 8 { c.1.queue_ink_change(*ev, layer_core::StrokeInk { diameter: 2. * mid_px, ..base }); }
                if global == 16 { c.1.queue_ink_change(*ev, layer_core::StrokeInk { diameter: 2. * start_px, ..base }); }
                if offset % 4 == 3 || offset + 1 == seen.len() {
                    loop {
                        c.1.backend_mut().wait_idle().unwrap();
                        c.1.render_frame_at(ev.timestamp_ns).unwrap();
                        if !c.1.has_pending_input() { break; }
                    }
                    if predicted_batches(c.1.backend()) > 0 {
                        if at == HALF {
                            saw_half = true;
                            assert_eq!(c.1.backend().preview_level > 0, expect_reduced, "{preset:?} {start_px}->{mid_px} at HALF: level {}", c.1.backend().preview_level);
                        } else {
                            saw_full = true;
                            assert_eq!(c.1.backend().preview_level, 0, "{preset:?} {start_px}->{mid_px} at FULL_SIZE: level {}", c.1.backend().preview_level);
                        }
                    }
                }
            }
        }
        assert!(saw_half && saw_full, "{preset:?} {start_px}->{mid_px}: saw_half={saw_half} saw_full={saw_full}");
        let up = seen_through(&events[58..], HALF, 3);
        play(&mut c, &up, 2, |_| ());
        settle(&mut c.1);
    }
}
