use crate::layer_tests::placement::{mask_snapshot, occurrence_id, paint_document, reveal_all, set_mask, set_source};
use crate::layer_tests::selection_painting;
use crate::symmetry_tests::Canvas;
use crate::taper_tests::{draw, engine, settle, stroke, tiles};
use layer_core::{AntiAliasingStrength, BrushAccumulation, BrushSnapshot, BrushTaper, DefaultBrushPreset, Selection, SourceTarget, StrokeTool, default_brush};
use layer_render::{SelectionPaint, SelectionPaintMode};
use std::collections::BTreeMap;
use DefaultBrushPreset::{BlockEraser, CalligraphyPen, Eraser, GPen, WetInk};

const EXTENT: [u32; 2] = [512, 512];
const SAMPLES: usize = 60;

type Path = fn(f32) -> [f32; 2];
type Ink = fn(DefaultBrushPreset, f32) -> BrushSnapshot;

fn tap(_: f32) -> [f32; 2] { [256.3, 255.6] }
fn slant(t: f32) -> [f32; 2] { [171.3 + 170. * t, 240.6 + 31. * t] }
fn level(t: f32) -> [f32; 2] { [200. + 120. * t, 256.] }

fn slow(t: f32) -> [f32; 2] { [216.3 + 80. * t, 250.7 + 9. * (6. * t).sin()] }
fn fast(t: f32) -> [f32; 2] { [22.3 + 460. * t, 471.6 - 440. * t] }

fn tight_turn(t: f32) -> [f32; 2] {
    let (leg, radius, angle) = (60., 7., 2.6f32);
    let turn = radius * angle;
    let s = t * (2. * leg + turn);
    let (along, bend, after) = (s.min(leg), ((s - leg) / radius).clamp(0., angle), (s - leg - turn).max(0.));
    [198.3 + along + radius * bend.sin() + after * angle.cos(), 251.2 + radius * (1. - bend.cos()) + after * angle.sin()]
}

const JOURNEYS: [(&str, f32, Path); 7] = [
    ("tap", 12., tap), ("fine tap", 0.6, tap), ("0.3 px line", 0.3, slant), ("1 px line", 1., slant),
    ("1 px level line", 1., level), ("2 px line", 2., slant), ("12 px turn", 12., tight_turn),
];

const SHEETS: [(DefaultBrushPreset, bool); 4] = [(GPen, false), (BlockEraser, false), (GPen, true), (BlockEraser, true)];

fn hard(preset: DefaultBrushPreset, diameter: f32) -> BrushSnapshot {
    let mut brush = soft(preset, diameter);
    brush.rendering.anti_aliasing = false;
    brush
}

fn soft(preset: DefaultBrushPreset, diameter: f32) -> BrushSnapshot {
    let mut brush = default_brush(preset);
    brush.diameter = diameter;
    brush.stabilization.strength = 0.;
    brush.taper = BrushTaper::default();
    brush.mappings = std::sync::Arc::from([]);
    brush
}

fn strong(preset: DefaultBrushPreset, diameter: f32) -> BrushSnapshot {
    let mut brush = soft(preset, diameter);
    brush.rendering.anti_aliasing_strength = AntiAliasingStrength::Strong;
    brush
}

fn round_stamp(diameter: f32) -> BrushSnapshot {
    let mut brush = BrushSnapshot { diameter, hardness: 1., spacing: 0.08, ..Default::default() };
    brush.rendering.accumulation = BrushAccumulation::Flow;
    brush.stabilization.strength = 0.;
    brush
}

fn clip_studio_line(distance: f32, diameter: f32, ramp: f32) -> f32 {
    let (radius, gap) = (diameter * 0.5, (diameter * 0.08).max(1.));
    (0..8).map(|phase| 1. - (-40..=40).map(|dot| {
        let along = (dot as f32 + phase as f32 / 8.) * gap;
        1. - ((radius - along.hypot(distance)) / ramp.min(radius)).clamp(0., 1.)
    }).product::<f32>()).sum::<f32>() / 8.
}

struct Sheet { canvas: Canvas, tool: StrokeTool, mask: Option<SourceTarget>, next: u64 }

impl Sheet {
    fn new(preset: DefaultBrushPreset, on_mask: bool, feedback: bool) -> Self {
        let tool = if matches!(preset, Eraser | BlockEraser) { StrokeTool::Eraser } else { StrokeTool::Brush };
        let mut document = paint_document(EXTENT, "hard ink");
        if tool == StrokeTool::Eraser {
            set_source(&mut document, layer_core::color::source::rgba8_source(EXTENT, |_, _| [40, 40, 40, 255]));
        }
        let mask = on_mask.then(|| {
            let mut mask = reveal_all(EXTENT, [0; 2]);
            mask.source.default_coverage = f32::from(tool == StrokeTool::Eraser);
            set_mask(&mut document, mask);
            SourceTarget::Coverage(mask_snapshot(&document).target)
        });
        let select = document.select_occurrence_edit(occurrence_id(&document)).unwrap();
        document.apply(select).unwrap();
        if mask.is_some() {
            document.apply(layer_core::Edit::Working(layer_core::WorkingState { target: mask, ..document.working.clone() })).unwrap();
        }
        let mut canvas = engine(document, hard(preset, 12.), EXTENT, feedback);
        canvas.1.set_tool(tool);
        settle(&mut canvas.1);
        Self { canvas, tool, mask, next: 1 }
    }

    fn select(&mut self, selection: Option<Selection>) {
        let working = layer_core::WorkingState { selection, ..self.canvas.1.document().working.clone() };
        self.canvas.1.apply_edit(layer_core::Edit::Working(working)).unwrap();
        settle(&mut self.canvas.1);
    }

    fn events(&mut self, path: impl Fn(f32) -> ([f32; 2], f32)) -> Vec<layer_engine::PenEvent> {
        let events = stroke(self.next, SAMPLES, path);
        self.next += 1000;
        events
    }

    fn feed(&mut self, events: &[layer_engine::PenEvent]) -> Vec<u8> {
        draw(&mut self.canvas.1, &mut self.canvas.0, events, 5);
        self.laid()
    }

    fn held(&mut self, events: &[layer_engine::PenEvent]) -> Vec<u8> {
        for events in events.chunks(5) {
            for event in events { self.canvas.0.push(*event).unwrap(); }
            crate::test_support::wait_until("the held stroke must reach the canvas", || {
                self.canvas.1.backend_mut().wait_idle().unwrap();
                self.canvas.1.backend_mut().poll_startup().unwrap();
                self.canvas.1.render_frame_at(events[events.len() - 1].timestamp_ns).unwrap();
                if self.canvas.1.has_pending_input() { Err(()) } else { Ok(()) }
            });
        }
        self.laid()
    }

    fn drawn(&mut self, brush: BrushSnapshot, path: impl Fn(f32) -> ([f32; 2], f32)) -> Vec<u8> {
        self.canvas.1.set_brush(brush).unwrap();
        settle(&mut self.canvas.1);
        let events = self.events(path);
        self.feed(&events)
    }

    fn selected(&mut self, brush: BrushSnapshot, path: impl Fn(f32) -> ([f32; 2], f32)) -> Vec<u8> {
        let erased = self.tool == StrokeTool::Eraser;
        let events = self.events(path);
        let mut stroke = layer_engine::SelectionStroke::new(self.next, brush, layer_engine::ViewTransform::IDENTITY, Default::default(), None, None);
        let mut update = SelectionPaint {
            id: self.next, before: std::sync::Arc::new(if erased { Selection::full() } else { Selection::empty() }),
            mode: if erased { SelectionPaintMode::Subtract } else { SelectionPaintMode::Add },
            opacity: 1., gray: 0., gradient: None, style: stroke.style(), dabs: Vec::new(), enclosed: None, area: None, finish: false, restart: false,
        };
        for events in events.chunks(5) {
            update.dabs.clear();
            for event in events { stroke.push(*event, &mut update.dabs); }
            assert!(selection_painting::paint(self.canvas.1.backend_mut(), &update).unwrap());
        }
        let selection = selection_painting::receive(self.canvas.1.backend_mut(), update);
        (0..EXTENT[1]).flat_map(|y| (0..EXTENT[0]).map(move |x| [x, y]))
            .map(|[x, y]| selection_painting::value(&selection, x, y)).map(|value| if erased { 255 - value } else { value }).collect()
    }

    fn undo(&mut self) -> Vec<u8> {
        assert!(self.canvas.1.undo().unwrap());
        settle(&mut self.canvas.1);
        self.laid()
    }

    fn laid(&mut self) -> Vec<u8> {
        let laid = |value: u8| if self.tool == StrokeTool::Eraser { 255 - value } else { value };
        let Some(mask) = self.mask else {
            let pixels = self.canvas.1.backend_mut().readback_srgb_rgba8().unwrap();
            return pixels.as_chunks::<4>().0.iter().map(|pixel| laid(pixel[3])).collect();
        };
        let mut alphas = vec![0; (EXTENT[0] * EXTENT[1]) as usize];
        for page in [[0, 0], [1, 0], [0, 1], [1, 1]] {
            let bytes = crate::test_support::mask_page_bytes(self.canvas.1.backend(), mask, page);
            for (at, value) in bytes.as_chunks::<4>().0.iter().enumerate() {
                let [x, y] = [at % 256 + page[0] as usize * 256, at / 256 + page[1] as usize * 256];
                alphas[y * 512 + x] = laid((f32::from_le_bytes(*value) * 255.).round() as u8);
            }
        }
        alphas
    }
}

fn levels(alphas: &[u8]) -> BTreeMap<u8, usize> {
    let mut levels = BTreeMap::new();
    for alpha in alphas { *levels.entry(*alpha).or_default() += 1; }
    levels
}

fn pieces(alphas: &[u8]) -> usize {
    let width = EXTENT[0] as usize;
    let mut open: Vec<bool> = alphas.iter().map(|alpha| *alpha > 0).collect();
    let mut pieces = 0;
    for start in 0..open.len() {
        if !open[start] { continue; }
        pieces += 1;
        let mut front = vec![start];
        while let Some(at) = front.pop() {
            if !std::mem::take(&mut open[at]) { continue; }
            let (x, y) = (at % width, at / width);
            for ny in y.saturating_sub(1)..(y + 2).min(EXTENT[1] as usize) {
                front.extend((x.saturating_sub(1)..(x + 2).min(width)).map(|nx| ny * width + nx).filter(|next| open[*next]));
            }
        }
    }
    pieces
}

fn half_selected() -> Selection {
    let bytes = layer_core::SelectionPixels::bytes(EXTENT, [0, 0, EXTENT[0], EXTENT[1]], vec![0x80808080; (EXTENT[0] * EXTENT[1] / 4) as usize]);
    Selection::pixels(std::sync::Arc::new(bytes.unwrap()))
}

fn assert_masks_match_paint(selection: Option<Selection>, ink: Ink, brushes: &[(DefaultBrushPreset, f32)], strokes: &[(&str, Path, f32, f32, BrushAccumulation)]) {
    for &(preset, diameter) in brushes {
        let mut sheets = [false, true].map(|on_mask| Sheet::new(preset, on_mask, false));
        sheets.each_mut().map(|sheet| sheet.select(selection.clone()));
        for &(name, path, opacity, flow, accumulation) in strokes {
            let context = format!("{preset:?} {diameter} px {name} opacity={opacity} flow={flow} {accumulation:?}");
            let mut brush = BrushSnapshot { opacity, flow, ..ink(preset, diameter) };
            brush.rendering.accumulation = accumulation;
            let [paint, mask] = sheets.each_mut().map(|sheet| {
                let laid = sheet.drawn(brush.clone(), |t| (path(t), 0.8));
                sheet.undo();
                laid
            });
            assert_eq!(pieces(&mask), 1, "{context}");
            let apart = paint.iter().zip(&mask).map(|(paint, mask)| paint.abs_diff(*mask)).max().unwrap();
            assert!(apart <= 1, "{context}: {apart} levels apart");
        }
    }
}

#[test]
fn soft_ink_covers_a_mask_like_a_paint_layer() {
    use BrushAccumulation::{Flow, Uniform};
    assert_masks_match_paint(None, strong, &[(GPen, 1.), (GPen, 12.), (WetInk, 30.), (Eraser, 12.), (BlockEraser, 24.)], &[
        ("slow", slow, 1., 1., Uniform), ("fast", fast, 1., 0.6, Uniform), ("slow", slow, 1., 0.6, Flow),
    ]);
    assert_masks_match_paint(None, soft, &[(GPen, 1.), (GPen, 2.), (GPen, 6.), (CalligraphyPen, 14.), (Eraser, 12.), (BlockEraser, 24.)], &[
        ("slow", slow, 1., 1., Uniform), ("slow", slow, 1., 0.6, Uniform), ("slow", slow, 1., 0.6, Flow),
        ("fast", fast, 1., 1., Uniform), ("fast", fast, 1., 0.6, Uniform), ("fast", fast, 1., 0.6, Flow),
    ]);
}

#[test]
fn a_line_at_half_opacity_is_as_even_on_a_mask_as_on_a_paint_layer() {
    assert_masks_match_paint(None, soft, &[(GPen, 6.), (Eraser, 12.), (BlockEraser, 24.)], &[("fast", fast, 0.5, 1., BrushAccumulation::Uniform)]);
}

#[test]
fn ink_in_a_half_selected_area_covers_a_mask_like_a_paint_layer() {
    use BrushAccumulation::{Flow, Uniform};
    assert_masks_match_paint(Some(half_selected()), soft, &[(GPen, 6.), (Eraser, 12.)],
        &[("slow", slow, 1., 1., Uniform), ("slow", slow, 1., 0.6, Uniform), ("slow", slow, 1., 0.6, Flow)]);
}

#[test]
fn each_mirrored_copy_hides_its_own_share_of_a_half_selected_pixel() {
    let mut sheet = Sheet::new(GPen, true, false);
    crate::symmetry_tests::set_guide(&mut sheet.canvas, Some(crate::symmetry_tests::guide_at(256., layer_core::SymmetryMode::Mirror, 2)));
    sheet.select(Some(half_selected()));
    let drawn = sheet.drawn(hard(GPen, 12.), |t| ([256., 100. + 300. * t], 0.8));
    assert_eq!(levels(&drawn).into_keys().collect::<Vec<_>>(), [0, 192], "two copies of one half");
}

#[test]
fn turned_copies_of_a_rough_pen_leave_no_notches_in_a_mask() {
    let [paint, mask] = [false, true].map(|on_mask| {
        let mut sheet = Sheet::new(WetInk, on_mask, false);
        crate::symmetry_tests::set_guide(&mut sheet.canvas, Some(crate::symmetry_tests::guide_at(256., layer_core::SymmetryMode::Rotate, 4)));
        let brush = BrushSnapshot { mappings: default_brush(WetInk).mappings, ..soft(WetInk, 150.) };
        sheet.drawn(brush.normalized_for_mask(), |t| (tap(t), 0.3 + 0.5 * t))
    });
    let missing = paint.iter().zip(&mask).map(|(paint, mask)| paint.saturating_sub(*mask)).max().unwrap();
    assert!(missing <= 8, "the mask misses {missing} levels");
}

#[test]
fn hard_ink_paints_whole_pixels_in_unbroken_lines_at_any_strength() {
    for (preset, on_mask) in SHEETS {
        let mut sheet = Sheet::new(preset, on_mask, false);
        for (name, diameter, path) in JOURNEYS {
            let context = format!("{preset:?} on_mask={on_mask} {name}");
            let full = sheet.drawn(hard(preset, diameter), |t| (path(t), 0.8));
            assert!(levels(&full).into_keys().eq([0, 255]), "{context}: {:?}", levels(&full));
            assert_eq!(pieces(&full), 1, "{context}");
            assert_eq!(levels(&sheet.undo()).len(), 1, "{context}: undo clears the layer");
            let mut build_up = hard(preset, diameter);
            build_up.rendering.accumulation = BrushAccumulation::Flow;
            build_up.flow = 0.5;
            let built = sheet.drawn(build_up, |t| (path(t), 0.8));
            assert!(built.iter().zip(&full).all(|(built, full)| built <= full), "{context}: build-up stays inside the outline");
            assert_eq!(pieces(&built), 1, "{context}: build-up");
            sheet.undo();
            for by_flow in [false, true] {
                let mut brush = hard(preset, diameter);
                *(if by_flow { &mut brush.flow } else { &mut brush.opacity }) = 0.5;
                let half = sheet.drawn(brush, |t| (path(t), 0.8));
                assert!(half.iter().zip(&full).all(|(half, full)| half.abs_diff(full / 2) <= 1), "{context} by_flow={by_flow}: {:?}", levels(&half));
                sheet.undo();
            }
        }
    }
}

#[test]
fn medium_and_strong_edges_are_as_wide_as_in_clip_studio() {
    use AntiAliasingStrength::{Medium, Strong, Weak};
    let mut sheet = Sheet::new(GPen, false, false);
    for (name, brush, slack) in [("ink", (|size| soft(GPen, size)) as fn(f32) -> BrushSnapshot, 0.07), ("stamps", round_stamp, 0.03)] {
        for diameter in [10., 30.] {
            let [weak, medium, strong] = [(Weak, 1.), (Medium, 2.5), (Strong, 3.5)].map(|(strength, ramp)| {
                let mut brush = brush(diameter);
                brush.rendering.anti_aliasing_strength = strength;
                let drawn = sheet.drawn(brush, |t| (level(t), 1.));
                sheet.undo();
                let rows: Vec<_> = (236..276).map(|y| (230..290).map(|x| f32::from(drawn[y * 512 + x]) / 255.).sum::<f32>() / 60.).collect();
                let apart = rows.iter().zip(236..).map(|(ink, y)| (ink - clip_studio_line((y as f32 - 255.5).abs(), diameter, ramp)).powi(2)).sum::<f32>();
                let apart = (apart / (diameter + 4.)).sqrt();
                assert!(strength == Weak || apart < slack, "{name} {diameter} px {strength:?}: {apart} from Clip Studio");
                rows.iter().sum::<f32>()
            });
            assert!(weak > medium + 0.2 && medium > strong + 0.2, "{name} {diameter} px: {weak} {medium} {strong}");
        }
    }
}

#[test]
fn a_softer_edge_selects_what_it_paints() {
    use AntiAliasingStrength::{Medium, Strong, Weak};
    let mut sheet = Sheet::new(GPen, false, false);
    for (name, brush) in [("ink", (|size| soft(GPen, size)) as fn(f32) -> BrushSnapshot), ("stamps", round_stamp)] {
        let apart = [Weak, Medium, Strong].map(|strength| {
            let mut brush = brush(12.);
            brush.rendering.anti_aliasing_strength = strength;
            let path = |t| (level(t), 1.);
            let selected = sheet.selected(brush.clone(), path);
            let drawn = sheet.drawn(brush, path);
            sheet.undo();
            let across = |pixels: &[u8]| (236..276).map(|y| pixels[y * 512 + 256]).collect::<Vec<_>>();
            across(&selected).iter().zip(across(&drawn)).map(|(selected, drawn)| selected.abs_diff(drawn)).max().unwrap()
        });
        assert!(apart[0] == 0 && apart.iter().all(|apart| *apart < 40), "{name}: {apart:?}");
    }
}

#[test]
fn ink_that_builds_up_keeps_one_edge_at_every_level() {
    let mut sheet = Sheet::new(GPen, false, false);
    let [weak, strong] = [soft(GPen, 20.), strong(GPen, 20.)].map(|mut brush| {
        brush.rendering.accumulation = BrushAccumulation::Flow;
        brush.flow = 0.5;
        let drawn = sheet.drawn(brush, |t| (slow(t), 0.8));
        sheet.undo();
        drawn
    });
    assert!(weak == strong);
}

#[test]
fn hard_ink_selects_whole_pixels() {
    for preset in [GPen, Eraser, BlockEraser] {
        let mut sheet = Sheet::new(preset, false, false);
        for (name, diameter, path) in JOURNEYS {
            let context = format!("{preset:?} {name}");
            let selected = sheet.selected(hard(preset, diameter), |t| (path(t), 0.8));
            assert!(levels(&selected).into_keys().eq([0, 255]), "{context}: {:?}", levels(&selected));
            assert_eq!(pieces(&selected), 1, "{context}");
            let painted = sheet.drawn(hard(preset, diameter), |t| (path(t), 0.8));
            let apart = selected.iter().zip(&painted).filter(|(selected, painted)| selected != painted).count();
            assert!(apart <= 2, "{context}: {apart} pixels differ from a paint layer");
            sheet.undo();
        }
    }
}

#[test]
fn ink_keeps_its_pixels_from_the_live_stroke_through_undo_and_redo() {
    let hard_sheets = SHEETS.map(|sheet| (sheet, hard as Ink));
    let soft_masks = [GPen, BlockEraser].map(|preset| ((preset, true), soft as Ink));
    let strong_sheets = [(GPen, false), (WetInk, false), (BlockEraser, true)].map(|sheet| (sheet, strong as Ink));
    for ((preset, on_mask), ink) in hard_sheets.into_iter().chain(soft_masks).chain(strong_sheets) {
        let mut sheet = Sheet::new(preset, on_mask, true);
        for (name, diameter, path) in JOURNEYS {
            for flow in [1., 0.6] {
                let brush = BrushSnapshot { flow, ..ink(preset, diameter) };
                let soft_edges = brush.rendering.anti_aliasing;
                let context = format!("{preset:?} on_mask={on_mask} anti_aliasing={soft_edges} {name} flow={flow}");
                sheet.canvas.1.set_brush(brush).unwrap();
                settle(&mut sheet.canvas.1);
                let events = sheet.events(|t| (path((1.25 * t).min(1.)), 0.8));
                let (held, lift) = events.split_at(SAMPLES - 1);
                let live = sheet.held(held);
                let committed = sheet.feed(lift);
                let rounding = u8::from(!on_mask && soft_edges);
                assert!(live.iter().zip(&committed).all(|(live, committed)| live.abs_diff(*committed) <= rounding), "{context}: pen-up moved pixels");
                let stored = tiles(&sheet.canvas.1);
                assert_eq!(levels(&sheet.undo()).len(), 1, "{context}: undo clears the layer");
                assert!(sheet.canvas.1.redo().unwrap());
                settle(&mut sheet.canvas.1);
                assert!(sheet.laid() == committed && tiles(&sheet.canvas.1) == stored, "{context}: redo");
                sheet.undo();
            }
        }
    }
}

#[test]
fn mirrored_hard_ink_is_as_flat_as_the_stroke_itself() {
    for (preset, on_mask) in SHEETS {
        let mut sheet = Sheet::new(preset, on_mask, false);
        crate::symmetry_tests::set_guide(&mut sheet.canvas, Some(crate::symmetry_tests::guide_at(256., layer_core::SymmetryMode::Mirror, 2)));
        let brush = BrushSnapshot { flow: 0.5, ..hard(preset, 12.) };
        let drawn = sheet.drawn(brush, |t| ([tight_turn(t)[0] - 80., tight_turn(t)[1]], 0.8));
        assert_eq!(levels(&drawn).len(), 2, "{preset:?} on_mask={on_mask}: {:?}", levels(&drawn));
        assert_eq!(pieces(&drawn), 2, "{preset:?} on_mask={on_mask}");
        assert!(drawn.chunks(512).all(|row| row.iter().eq(row.iter().rev())), "{preset:?} on_mask={on_mask}: the halves match");
    }
}
