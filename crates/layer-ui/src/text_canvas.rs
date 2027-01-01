use super::*;
use crate::{Bounds, CanvasSystemCursor, TILE_SIZE, session::{canvas_bar::settings_bar_area, filter_handles::append_handle_marker, text_letters::{BoxSize, FINGER_BOX, LetterBox, LetterDrag, LetterGeometry, POINTER_BOX, overlap, picked_frame}, transform_frame::{FINGER_HANDLE_REACH_PT, FrameHandle, HandleReach, inside_quad}}};
use layer_core::authored::{text::FrameKind, vector::VectorObject};
use layer_engine::ToolKind;

const OUTLINE_GAP_PT: f64 = 6.;
const GRIP_RADIUS: f32 = 6.;
const GRIP_REACH_PT: f64 = FINGER_HANDLE_REACH_PT;
const CARET_ROOM: f32 = 28.;
const BAR_ROOM: f32 = TILE_SIZE + 24.;
const LETTER_REACH_PT: f64 = 12.;
const DRAWER_GAP: f32 = 12.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Edge { Border, Side { end: bool } }

pub(super) enum Press {
    Pending { start: [f64; 2], tool: ToolKind, taps: u8 },
    Draw { start: [f64; 2], end: [f64; 2] },
    Slide { end: bool, start: [f64; 2], foot: [f64; 2], dragged: bool, changed: bool, before: Option<(OccurrenceHandle, VectorObject)> },
    Select { start: [f64; 2], grip: [f64; 2], dragged: bool, still: LetterMarks },
    Edge { edge: Edge, start: [f64; 2], held: Held, tap: TextReach, dragged: bool, changed: bool, before: Option<(OccurrenceHandle, VectorObject)> },
    Letters { drag: Box<LetterDrag>, tap: Option<TextReach>, start: [f64; 2], dragged: bool, changed: bool, before: Option<(OccurrenceHandle, VectorObject)> },
    ReadingTap { start: [f64; 2], dragged: bool },
    Outside,
}

#[derive(Clone, Default)]
pub(super) struct LetterMarks { around: Option<LetterBox>, grips: Vec<Grip>, grabbed: Option<bool> }

struct ShownLetters { laid: Arc<Laid>, plane: TextPlane, highlighted: Option<TextRange> }
impl ShownLetters {
    fn geometry(&self) -> Option<&LetterGeometry> { self.laid.letters() }
    fn letter_at(&self, point: Spot, reach: f64) -> Option<TextRange> { self.geometry()?.letter_at(self.laid.result.as_deref(), &self.plane, point, reach) }
    fn holds(&self, letter: TextRange) -> bool { self.highlighted.is_some_and(|highlighted| overlap(highlighted, letter)) }
}

impl TextTyping {
    pub(in crate::session) fn layer_before_drag(&self) -> Option<(OccurrenceHandle, VectorObject)> {
        if let Some(pinch) = &self.pinch { return pinch.before.clone(); }
        match self.press.as_ref()? {
            Press::Edge { dragged: true, before, .. } | Press::Slide { dragged: true, before, .. } | Press::Letters { dragged: true, before, .. } => before.clone(),
            _ => None,
        }
    }
    pub(in crate::session) fn working_on_letters(&self) -> bool {
        matches!(self.press, Some(Press::Letters { tap: None, .. } | Press::Letters { dragged: true, .. } | Press::Select { dragged: true, .. }))
    }
}

pub(super) struct Held { frame: Arc<Frame>, placement: Affine64, first_baseline: Option<[f64; 2]>, slip: [f64; 2], plane: TextPlane }

const CURVE_PARTS: u32 = 24;
type Spot = [f64; 2];

fn between(a: Spot, b: Spot, t: f64) -> Spot { [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t] }
fn parts(plane: &TextPlane) -> impl Iterator<Item = f64> + Clone + use<> {
    let parts = if plane.is_flat() { 1 } else { CURVE_PARTS };
    (0..=parts).map(move |part| f64::from(part) / f64::from(parts))
}
fn corners([x0, y0, x1, y1]: [f64; 4]) -> [Spot; 4] { [[x0, y0], [x1, y0], [x1, y1], [x0, y1]] }
pub(super) fn caret_ends(edit: &EditMap, plane: &TextPlane, pos: CaretPos) -> Option<[Spot; 2]> {
    let caret = edit.caret_at(pos);
    plane.map_caret([caret.start_point(), caret.end_point()])
}

struct NearSide { side: usize, far: f64, at: Spot }
impl NearSide {
    fn of(plane: &TextPlane, bounds: [f64; 4], point: Spot) -> Option<Self> {
        let corners = corners(bounds);
        (0..4).filter_map(|side| {
            let drawn: Vec<(Spot, Spot)> = parts(plane).filter_map(|t| { let at = between(corners[side], corners[(side + 1) % 4], t); Some((at, plane.map(at)?)) }).collect();
            drawn.windows(2).map(|pair| {
                let ((from, a), (to, b)) = (pair[0], pair[1]);
                let along = minus(b, a);
                let t = ((point[0] - a[0]) * along[0] + (point[1] - a[1]) * along[1]) / (along[0] * along[0] + along[1] * along[1]).max(f64::MIN_POSITIVE);
                let t = t.clamp(0., 1.);
                Self { side, far: far(between(a, b, t), point), at: between(from, to, t) }
            }).min_by(|a, b| a.far.total_cmp(&b.far))
        }).min_by(|a, b| a.far.total_cmp(&b.far))
    }
}

#[derive(Clone, Copy)]
struct Grip { ball: [f64; 2], stem: [[f64; 2]; 2], end: bool }
impl Grip {
    fn foot(&self) -> [f64; 2] { self.stem[usize::from(self.end)] }
}

fn far(from: [f64; 2], to: [f64; 2]) -> f64 { (to[0] - from[0]).hypot(to[1] - from[1]) }

impl Visit {
    pub(super) fn shown_selection(&self) -> SelectionRange {
        if self.settled() { self.words.selection } else { self.shown.as_ref().map_or(self.words.selection, |shown| shown.caret.selection) }
    }
    pub(super) fn shown_marked(&self) -> Option<(u64, u64)> {
        if self.settled() { self.words.marked } else { self.shown.as_ref().and_then(|shown| shown.laid.words.marked) }
    }
    pub(super) fn shown_bounds(&self, shown: &Laid, include_pulled: bool) -> [f64; 4] {
        let mut bounds = match (shown.frame.size, shown.map.text_bounds()) {
            (Some([width, height]), _) => [0., 0., width, height],
            (None, Some(bounds)) => bounds,
            (None, None) => shown.map.caret_at(self.shown_selection().focus_pos()).bounds(),
        };
        if include_pulled && let Some(req) = self.frame.size {
            let axis = self.line_axis();
            let rel = origin_shift(shown.placement, self.placement);
            if self.pulled_sides[0] { bounds[axis] = rel[axis]; }
            if self.pulled_sides[1] { bounds[2 + axis] = rel[axis] + req[axis]; }
        }
        bounds
    }
    pub(super) fn bounds(&self) -> [f64; 4] {
        self.shown.as_ref().map_or([0.; 4], |shown| self.shown_bounds(&shown.laid, false))
    }
    pub(super) fn on_path(&self) -> bool { self.frame.kind == FrameKind::Path }
    pub(super) fn is_area(&self) -> bool { self.frame.kind == FrameKind::Area }
    fn wraps(&self) -> bool { !self.is_area() && (self.frame.size.is_some() || !self.on_path() && !self.words.blank()) }
    fn held(&self, edge: Edge, plane: TextPlane) -> Held {
        if edge == Edge::Border || self.frame.size.is_some() {
            return Held { frame: self.frame.clone(), placement: self.placement, first_baseline: self.first_baseline, slip: self.slip, plane };
        }
        let Some(shown) = self.shown.as_ref().map(|s| &s.laid) else {
            return Held { frame: self.frame.clone(), placement: self.placement, first_baseline: self.first_baseline, slip: self.slip, plane };
        };
        let [x0, y0, x1, y1] = self.shown_bounds(shown, false);
        let first_baseline = shown.map.lines.first().map(|line| minus(line.baseline_origin, [x0, y0]));
        Held { frame: Arc::new(text_box([x1 - x0, y1 - y0])), placement: shown.placement.compose(translation([x0, y0])), first_baseline, slip: plus(shown.slip, [x0, y0]), plane }
    }
    fn shown_outline(&self, shown: &Laid, logical_point: f64) -> [f64; 4] {
        let gap = if shown.frame.size.is_some() { 0. } else { OUTLINE_GAP_PT * logical_point / self.outer.compose(shown.placement).max_scale().max(1e-9) };
        let [x0, y0, x1, y1] = self.shown_bounds(shown, true);
        [x0 - gap, y0 - gap, x1 + gap, y1 + gap]
    }
    fn side_handles(&self, outline: [f64; 4]) -> [(Spot, bool); 2] {
        let axis = self.line_axis();
        [(0, false), (2, true)].map(|(side, end)| {
            let mut middle = [(outline[0] + outline[2]) * 0.5, (outline[1] + outline[3]) * 0.5];
            middle[axis] = outline[side + axis];
            (middle, end)
        })
    }
    fn line_axis(&self) -> usize { usize::from(self.words.story.writing.is_some_and(|writing| writing != WritingMode::HorizontalTb)) }

    fn drag_side(&mut self, end: bool, [from, to]: [Spot; 2], Held { frame, placement, first_baseline, slip, plane }: &Held, least: f64) -> bool {
        let (Some(mut size), Some((from, to))) = (frame.size, plane.unmap(from).zip(plane.unmap(to))) else { return false };
        let axis = self.line_axis();
        let along = to[axis] - from[axis];
        let was = size[axis];
        let next = (was + if end { along } else { -along }).max(least);
        if (self.frame.size.map_or(was, |cur| cur[axis]) - next).abs() <= 1e-6 { return false; }
        size[axis] = next;
        let mut shift = [0.; 2];
        if !end { shift[axis] = was - size[axis]; }
        self.frame = Arc::new(Frame { size: Some(size), ..(**frame).clone() });
        (self.placement, self.first_baseline, self.slip) = (placement.compose(translation(shift)), *first_baseline, plus(*slip, shift));
        self.pulled_sides[usize::from(end)] = true;
        self.reframed();
        true
    }
    pub(super) fn reframed(&mut self) {
        self.revision += 1;
        self.burst = None;
        self.redo.clear();
        self.follow = TextFollow::Stay;
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    fn shown_letters(&self) -> Option<ShownLetters> {
        let visit = self.typing.visit.as_ref().filter(|visit| !self.reading_open() && visit.shown_marked().is_none())?;
        let laid = visit.shown.as_ref().map(|shown| &shown.laid).filter(|laid| !laid.waits())?.clone();
        let (start, end) = visit.shown_selection().ordered();
        let highlighted = laid.letters()?.whole_letters(TextRange::new(start, end - start));
        Some(ShownLetters { laid, plane: self.typing_plane()?, highlighted })
    }
    fn letter_box_size(&self) -> BoxSize { if self.typing.touched { FINGER_BOX } else { POINTER_BOX } }
    fn box_around(&self, ShownLetters { laid, plane, highlighted }: &ShownLetters) -> Option<LetterBox> {
        let picked = (*highlighted)?;
        let story = &laid.words.story;
        let letters = picked_frame(story, laid.letters()?, picked, plane)?;
        let starts_right = story.writing == Some(WritingMode::VerticalRl)
            || story.writing.is_none_or(|writing| writing == WritingMode::HorizontalTb) && laid.map.caret_at(CaretPos::downstream(picked.start)).bidi_level % 2 == 1;
        let shown = LetterBox::new(letters, self.letter_box_size(), self.document_per_logical_point(), self.typing.touched.then_some(starts_right));
        let (scale, reach) = (self.surface_scale(), self.letter_box_size().reach as f32);
        let [left, top, width, height] = self.state.camera.work_area.map(|edge| edge / scale);
        let bar = if self.state.workspace.layout.settings_bar_position.is_top() { BAR_ROOM } else { 0. };
        let fits = |shown: LetterBox| {
            let [x0, y0, x1, y1] = self.logical_ends([shown.turn_stem()[1]], reach);
            left <= x0 && top + bar <= y0 && x1 <= left + width && y1 <= top + height
        };
        let below = shown.turned_from_below();
        Some(if !fits(shown) && fits(below) { below } else { shown })
    }
    pub(in crate::session) fn letter_box(&self) -> Option<LetterBox> {
        match &self.typing.press {
            Some(Press::Letters { drag, .. }) => return Some(drag.shown),
            Some(Press::Select { still, .. }) => return still.around,
            _ => (),
        }
        let waiting = self.typing.visit.as_ref().filter(|visit| !visit.settled()).and_then(|visit| visit.released_letters.filter(|(revision, _)| *revision == visit.revision));
        waiting.map(|(_, around)| around).or_else(|| self.box_around(&self.shown_letters()?))
    }
    fn moves_letters(&self) -> bool { matches!(&self.typing.press, Some(Press::Letters { drag, dragged: true, .. }) if drag.handle == FrameHandle::Move) }
    pub(in crate::session) fn pending_letter_handle(&self) -> bool {
        let Some(Press::Pending { start, .. }) = self.typing.press else { return false };
        let marks = self.letter_marks();
        marks.around.is_some_and(|a| self.letter_handle_at(a, start).is_some())
            || marks.grips.iter().any(|g| far(g.ball, start) <= GRIP_REACH_PT * self.document_per_logical_point())
    }
    fn letter_handle_at(&self, around: LetterBox, point: Spot) -> Option<FrameHandle> { around.hit(point, self.letter_box_size().reach * self.document_per_logical_point()) }
    fn letter_under(&self, point: Spot, reach: f64) -> Option<TextRange> {
        self.shown_letters()?.letter_at(point, reach)
    }
    fn moved_letter_under(&self, point: Spot) -> bool {
        self.letter_under(point, 0.).zip(self.typing.visit.as_ref()).is_some_and(|(letter, visit)| visit.words.story.treatment_at(letter).is_some())
    }
    fn letter_reach(&self, reach: f64) -> f64 { reach.min(LETTER_REACH_PT * self.document_per_logical_point()) }

    fn press_letters(&mut self, point: Spot, reach: f64, tap: TextReach) -> Result<bool, String> {
        if self.letter_box().is_some() { self.settle_text()?; }
        let Some(shown) = self.shown_letters() else { return Ok(false) };
        let (Some(letters), Some(picked), Some(around)) = (shown.geometry(), shown.highlighted, self.box_around(&shown)) else { return Ok(false) };
        let held = if let Some(handle) = self.letter_handle_at(around, point) {
            Some((handle, None))
        } else if !self.interaction.modifiers.shift && shown.letter_at(point, self.letter_reach(reach)).is_some_and(|letter| shown.holds(letter)) {
            Some((FrameHandle::Move, Some(tap)))
        } else {
            None
        };
        let Some((handle, tap)) = held else { return Ok(false) };
        let Some(drag) = LetterDrag::new(&shown.laid.words.story, letters, picked, (shown.plane.clone(), around), (handle, point)) else { return Ok(false) };
        self.typing.press = Some(Press::Letters { drag: Box::new(drag), tap, start: point, dragged: false, changed: false, before: self.open_text_layer() });
        Ok(true)
    }
    fn apply_letter_drag(&mut self, next: impl FnOnce(&mut LetterDrag) -> Option<Story>) -> bool {
        let (Some(Press::Letters { drag, changed, .. }), Some(v)) = (&mut self.typing.press, &mut self.typing.visit) else { return false };
        let Some(story) = next(drag) else { return false };
        if story != *v.words.story {
            if !std::mem::replace(changed, true) { v.step += 1; }
            v.words.story = Arc::new(story);
            v.reframed();
        }
        true
    }
    fn drag_letters(&mut self, point: Spot) {
        let (modifiers, unit) = (self.interaction.modifiers, self.document_per_logical_point());
        self.apply_letter_drag(|drag| drag.to(point, modifiers, unit));
    }
    fn finish_letters(&mut self, drag: LetterDrag, dismiss_keyboard: bool) {
        let keyboard_open = dismiss_keyboard && self.state.phone.keyboard > 0.;
        if let Some(visit) = &mut self.typing.visit {
            visit.released_letters = Some((visit.revision, drag.shown));
            if keyboard_open && visit.words.story != *drag.story() { visit.wants_keyboard = false; }
        }
    }
    fn undo_text_step(&mut self) -> Result<bool, String> {
        if !self.typing.visit.as_ref().is_some_and(|v| v.committed == Some(v.step) && v.place.is_some() && !v.undo.is_empty()) { return Ok(false); }
        self.text_history(false)?;
        if let Some(visit) = &mut self.typing.visit { visit.redo.clear(); }
        Ok(true)
    }
    pub(in crate::session) fn take_back_letters(&mut self) -> Result<bool, String> {
        let Some(Press::Letters { drag, changed, .. }) = self.typing.press.take_if(|press| matches!(press, Press::Letters { .. })) else { return Ok(false) };
        self.layer_interaction.changed = true;
        if !changed || self.undo_text_step()? { return Ok(true); }
        if let Some(visit) = self.typing.visit.as_mut() {
            visit.token = Arc::default();
            visit.words.story = drag.story().clone();
            visit.reframed();
        }
        Ok(true)
    }
    pub(in crate::session) fn capture_text_draft(&self) -> Option<TextDraft> {
        self.typing.visit.as_ref().map(|v| TextDraft { id: v.id, story: v.words.story.clone(), caret: v.words.caret(), follow: v.follow, frame: v.frame.clone(), placement: v.placement, slip: v.slip, first_baseline: v.first_baseline, pulled_sides: v.pulled_sides, waiting: v.waiting.len(), step: v.step })
    }
    pub(in crate::session) fn restore_text_draft(&mut self, d: TextDraft) -> Result<(), String> {
        let Some(v) = self.typing.visit.as_mut().filter(|v| v.id == d.id) else { return Ok(()) };
        let mut idx = 0;
        v.waiting.retain(|a| { let keep = idx < d.waiting || !matches!(a, TextAction::Reach { .. }); idx += 1; keep });
        let own_step = v.words.story == d.story && v.step == d.step + 1 && v.committed == Some(v.step);
        if !(own_step && self.undo_text_step()?) && let Some(v) = self.typing.visit.as_mut().filter(|v| v.id == d.id) {
            if (v.frame != d.frame) || v.placement != d.placement || v.slip != d.slip || v.first_baseline != d.first_baseline || v.pulled_sides != d.pulled_sides {
                (v.frame, v.placement, v.slip, v.first_baseline, v.pulled_sides) = (d.frame, d.placement, d.slip, d.first_baseline, d.pulled_sides);
                v.revision += 1;
            }
            (v.token, v.asked) = (Arc::default(), 0);
        }
        if let Some(v) = self.typing.visit.as_mut().filter(|v| v.id == d.id && v.words.story == d.story) {
            (v.words.selection, v.words.style, v.follow) = (d.caret.selection, d.caret.style, d.follow);
            if v.settled() && let Some(s) = v.shown.as_mut() { s.caret = v.words.caret(); }
        }
        Ok(())
    }
    pub(in crate::session) fn active_letter_box(&self) -> Option<(u32, TextRange, [[f64; 2]; 4])> {
        let v = self.typing.visit.as_ref().filter(|v| !self.reading_open() && v.place.is_none_or(|p| !self.engine.document().is_locked(p.layer)))?;
        Some((v.id, self.shown_letters()?.highlighted?, self.letter_box()?.frame().corners()))
    }
    pub(in crate::session) fn letters_body_offset(&self, id: u32, range: TextRange) -> Option<[f64; 2]> {
        self.typing.visit.as_ref().filter(|v| v.id == id)?;
        let Some(Press::Letters { drag, dragged: true, .. }) = self.typing.press.as_ref() else { return None };
        (drag.picked == range && drag.handle == FrameHandle::Move).then(|| drag.move_offset())
    }
    pub(in crate::session) fn letters_pinch_begin(&mut self, id: u32, range: TextRange, join_move: bool) -> bool {
        if self.typing.visit.as_ref().is_none_or(|v| v.id != id) { return false; }
        if join_move {
            let Some(Press::Letters { drag, tap, dragged: true, .. }) = &mut self.typing.press else { return false };
            return (drag.picked == range && drag.handle == FrameHandle::Move).then(|| *tap = None).is_some();
        }
        if self.settle_text().is_err() { return false; }
        let Some(shown) = self.shown_letters().filter(|s| s.highlighted == Some(range)) else { return false };
        let Some(drag) = shown.geometry().zip(self.box_around(&shown))
            .and_then(|(l, a)| LetterDrag::new(&shown.laid.words.story, l, range, (shown.plane.clone(), a), (FrameHandle::Move, [0.; 2])))
        else { return false };
        self.typing.press = Some(Press::Letters { drag: Box::new(drag), tap: None, start: [0.; 2], dragged: true, changed: false, before: self.open_text_layer() });
        true
    }
    pub(in crate::session) fn letters_pinch_apply(&mut self, id: u32, sim: Affine64) -> Result<bool, String> {
        Ok(self.typing.visit.as_ref().is_some_and(|v| v.id == id) && self.apply_letter_drag(|drag| drag.apply_delta(sim)))
    }
    pub(in crate::session) fn letters_pinch_end(&mut self, apply: bool) -> Result<bool, String> {
        let unchanged = matches!(&self.typing.press, Some(Press::Letters { drag, changed: true, .. }) if self.typing.visit.as_ref().is_some_and(|v| *v.words.story == **drag.story()));
        if !apply || unchanged { return self.take_back_letters(); }
        let Some(Press::Letters { drag, changed, .. }) = self.typing.press.take_if(|p| matches!(p, Press::Letters { .. })) else { return Ok(false) };
        if changed { self.finish_letters(*drag, false); }
        Ok(changed)
    }
    pub(in crate::session) fn active_text_box(&self) -> Option<(u32, [[f64; 2]; 4])> {
        let v = self.typing.visit.as_ref().filter(|v| !self.reading_open() && !v.is_area()
            && v.place.is_none_or(|p| !self.engine.document().is_locked(p.layer) && !self.engine.document().is_position_locked(p.layer)))?;
        let (shown, plane) = (self.shown_laid()?, self.typing_plane()?);
        let (cs, to_canvas, plane) = (corners(v.shown_bounds(shown, true)), v.outer.compose(shown.placement), &plane);
        let inv = to_canvas.inverse()?;
        let r = (0..4).flat_map(|s| parts(plane).filter_map(move |t| plane.map(between(cs[s], cs[(s + 1) % 4], t))))
            .fold([f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY], |r, p| {
                let [x, y] = inv.map(p);
                [r[0].min(x), r[1].min(y), r[2].max(x), r[3].max(y)]
            });
        (r[0] <= r[2] && r[1] <= r[3]).then(|| (v.id, corners(r).map(|p| to_canvas.map(p))))
    }
    pub(in crate::session) fn text_body_offset(&self, id: u32) -> Option<[f64; 2]> {
        let v = self.typing.visit.as_ref().filter(|v| v.id == id)?;
        let Some(Press::Edge { edge: Edge::Border, held, dragged: true, .. }) = self.typing.press.as_ref() else { return None };
        Some(minus(v.outer.compose(v.placement).map([0.; 2]), v.outer.compose(held.placement).map([0.; 2])))
    }
    pub(in crate::session) fn text_pinch_begin(&mut self, id: u32, join_move: bool) -> bool {
        if self.typing.visit.as_ref().is_none_or(|v| v.id != id) { return false; }
        let (base, joined, before) = if join_move {
            let Some(Press::Edge { edge: Edge::Border, held, dragged: true, changed, before, .. }) =
                self.typing.press.take_if(|p| matches!(p, Press::Edge { edge: Edge::Border, dragged: true, .. })) else { return false };
            (held.placement, changed, before)
        } else {
            if self.settle_text().is_err() { return false; }
            (self.typing.visit.as_ref().filter(|v| v.id == id).map_or_else(Affine64::default, |v| v.placement), false, self.open_text_layer())
        };
        let Some(restore) = self.typing.visit.as_ref().filter(|v| v.id == id).map(|v| v.placement) else { return false };
        self.typing.pinch = Some(TextPinch { base, restore, joined, before });
        true
    }
    pub(in crate::session) fn text_pinch_apply(&mut self, id: u32, sim: Affine64) -> Result<bool, String> {
        let (Some(v), Some(p)) = (self.typing.visit.as_ref().filter(|v| v.id == id), self.typing.pinch.as_ref()) else { return Ok(false) };
        let Some(inv) = v.outer.inverse() else { return Ok(false) };
        self.preview_text_placement(inv.compose(sim).compose(v.outer).compose(p.base))
    }
    pub(in crate::session) fn text_pinch_end(&mut self, id: u32, apply: bool) -> Result<bool, String> {
        let Some(pinch) = self.typing.pinch.take() else { return Ok(false) };
        let current = self.typing.visit.as_ref().filter(|v| v.id == id).map(|v| v.placement);
        let _ = self.preview_text_placement(pinch.restore);
        if apply && let Some(next) = current { self.settle_text()?; return self.place_text(next, !pinch.joined); }
        if !apply && pinch.joined && !self.undo_text_step()? { let _ = self.preview_text_placement(pinch.base); }
        Ok(!apply && pinch.joined)
    }
    pub(super) fn preview_text_placement(&mut self, next: Affine64) -> Result<bool, String> {
        let next = next.canonical();
        if !next.0.iter().all(|v| v.is_finite()) || next.inverse().is_none() { return Ok(false); }
        if let Some(p) = self.typing.visit.as_ref().and_then(|v| v.place) && let Some(obj) = self.engine.document().scene().vector_layer(p.layer) {
            let Ok(moved) = obj.place_item(p.item, next) else { return Ok(false) };
            self.engine.preview_edit(self.engine.document().vector_object_edit(p.layer, moved).map_err(error)?).map_err(error)?;
        }
        if let Some(v) = self.typing.visit.as_mut() {
            v.placement = next;
            if let Some(s) = v.shown.as_mut() { s.laid = Arc::new(Laid { placement: next, ..(*s.laid).clone() }); }
        }
        self.layer_interaction.changed = true;
        Ok(true)
    }
    fn place_text(&mut self, next: Affine64, new_step: bool) -> Result<bool, String> {
        let next = next.canonical();
        let moved = self.typing.visit.as_mut().and_then(|v| {
            if next.0.iter().zip(v.placement.0).all(|(a, b)| (a - b).abs() <= 1e-9) { return None; }
            if new_step { v.step += 1; }
            v.placement = next;
            if v.settled() && !v.waits() && let Some(laid) = v.shown.as_ref().filter(|s| s.laid.result.is_some() || v.place.is_none()).map(|s| (*s.laid).clone()) {
                v.reframed();
                v.asked = v.revision;
                return Some(Some(Laid { placement: next, revision: v.revision, step: v.step, ..laid }));
            }
            v.pulled_sides = [false; 2];
            v.reframed();
            Some(None)
        });
        if let Some(immediate) = moved { if let Some(laid) = immediate { self.show_text(laid)?; } return Ok(true); }
        Ok(false)
    }

    fn text_edge(&self, point: [f64; 2], tool: ToolKind) -> Option<Option<Edge>> {
        if !self.on_side_handle(point) && self.moved_letter_under(point) { return Some(None); }
        let reach = self.vector_pick_reach(tool);
        let side = if tool == ToolKind::Finger { self.handle_reach(tool) } else { HandleReach { full: reach, near: reach } };
        self.frame_edge(point, reach, side).or_else(|| {
            let inside = self.letter_box().is_some_and(|around| inside_quad(&around.frame().corners(), point));
            (inside || self.letter_under(point, self.letter_reach(reach)).is_some()).then_some(None)
        })
    }
    fn on_side_handle(&self, point: [f64; 2]) -> bool {
        let small = f64::from(crate::session::operation::HANDLE_HALF_SIZE) * self.document_per_logical_point();
        matches!(self.frame_edge(point, small, HandleReach { full: small, near: small }), Some(Some(Edge::Side { .. })))
    }
    fn frame_edge(&self, point: [f64; 2], reach: f64, side_reach: HandleReach) -> Option<Option<Edge>> {
        let (visit, shown, plane) = (self.typing.visit.as_ref()?, self.shown_laid()?, self.typing_plane()?);
        let bounds @ [x0, y0, x1, y1] = visit.shown_bounds(shown, true);
        if visit.is_area() {
            if let Some(bv) = visit.balloon
                && self.balloon_body_under(point).is_some_and(|(l, p, k)| l == bv.layer && p == bv.path_id && (bv.body_key == 0 || k == bv.body_key))
            {
                return Some(None);
            }
            if let Some(bv) = visit.balloon
                && bv.body_key == 0
                && self.closed_shape_under(point).is_some_and(|(l, p, _, _)| l == bv.layer && p == bv.path_id)
            {
                return Some(None);
            }
            if plane.unmap(point).is_some_and(|[x, y]| (x0..=x1).contains(&x) && (y0..=y1).contains(&y)) {
                return Some(None);
            }
            return None;
        }
        let boxed = self.letter_box().is_some();
        let wraps = visit.wraps() && !boxed;
        let outline = visit.shown_outline(shown, self.document_per_logical_point());
        let handles = wraps.then(|| visit.side_handles(outline));
        let limit = corners(outline).into_iter().map(|c| plane.map(c)).collect::<Option<Vec<_>>>()
            .and_then(|c| <[Spot; 4]>::try_from(c).ok())
            .map_or(side_reach.full, |quad| side_reach.scale_reach(quad, [2., 2.], point).1);
        let grabbed = handles.into_iter().flatten().filter_map(|(at, end)| Some((far(plane.map(at)?, point), end)))
            .filter(|(far, _)| *far <= limit).min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, end)) = grabbed { return Some(Some(Edge::Side { end })); }
        if plane.unmap(point).is_some_and(|[x, y]| (x0..=x1).contains(&x) && (y0..=y1).contains(&y)) { return Some(None); }
        let near = NearSide::of(&plane, bounds, point)?;
        if near.far > OUTLINE_GAP_PT * self.document_per_logical_point() + reach { return None; }
        if boxed { return Some(None); }
        let side = wraps && near.side % 2 != visit.line_axis();
        Some(Some(if side { Edge::Side { end: matches!(near.side, 1 | 2) } } else { Edge::Border }))
    }
    pub(super) fn typed_spot(&self, point: Spot) -> Option<Spot> {
        let (visit, shown, plane) = (self.typing.visit.as_ref()?, self.shown_laid()?, self.typing_plane()?);
        plane.unmap(point).or_else(|| NearSide::of(&plane, visit.shown_bounds(shown, false), point).map(|near| near.at))
    }

    fn letter_marks(&self) -> LetterMarks {
        let (still, dragged) = match &self.typing.press {
            Some(Press::Select { still, dragged, .. }) => (still, *dragged),
            _ => { let around = self.letter_box(); return LetterMarks { around, grips: self.text_grips(around), grabbed: None } }
        };
        let mut marks = still.clone();
        for grip in marks.grips.iter_mut().filter(|grip| dragged && still.grabbed == Some(grip.end)) {
            let Some(stem) = self.typing.visit.as_ref().and_then(|visit| self.caret_stem(visit.shown_selection().focus_pos())) else { continue };
            let from = grip.foot();
            grip.stem = stem;
            grip.ball = plus(grip.ball, minus(grip.foot(), from));
        }
        marks
    }
    fn caret_stem(&self, pos: CaretPos) -> Option<[Spot; 2]> { caret_ends(&self.shown_laid()?.map, &self.typing_plane()?, pos) }
    fn text_grips(&self, around: Option<LetterBox>) -> Vec<Grip> {
        let Some(visit) = self.typing.visit.as_ref().filter(|visit| self.typing.touched && !visit.shown_selection().is_empty()) else { return Vec::new() };
        if self.shown_laid().is_none_or(|shown| shown.revision == 0) { return Vec::new(); }
        let (start, end) = visit.shown_selection().ordered();
        let radius = f64::from(GRIP_RADIUS) * self.document_per_logical_point();
        [(CaretPos::downstream(start), false), (CaretPos::upstream(end), true)].into_iter().filter_map(|(pos, end)| {
            let stem = self.caret_stem(pos)?;
            let (near, away) = if end { (stem[1], stem[0]) } else { (stem[0], stem[1]) };
            let length = far(away, near).max(1e-9);
            let ball = around.and_then(|around| around.grip(end)).unwrap_or_else(|| std::array::from_fn(|axis| near[axis] + (near[axis] - away[axis]) / length * radius));
            Some(Grip { ball, stem, end })
        }).collect()
    }
    fn text_holds(&self, position: [f32; 2]) -> bool {
        let point = self.text_point(position);
        let marks = self.letter_marks();
        self.text_edge(point, ToolKind::Finger).is_some() || self.text_bracket_at(point, ToolKind::Finger).is_some()
            || marks.around.is_some_and(|around| self.letter_handle_at(around, point).is_some())
            || marks.grips.iter().any(|grip| far(grip.ball, point) <= GRIP_REACH_PT * self.document_per_logical_point())
    }
    fn text_point(&self, [x, y]: [f32; 2]) -> [f64; 2] {
        let p = self.state.camera.input_transform().map(Point { x, y });
        [f64::from(p.x), f64::from(p.y)]
    }
    pub(in crate::session) fn finger_types(&self, position: [f32; 2]) -> bool {
        self.layer_interaction.tool == LayerCanvasTool::Text && match self.finger_effective_mode() {
            FingerDrawing::On => true,
            FingerDrawing::Object | FingerDrawing::MoveCanvas => self.text_holds(position),
            _ => false,
        }
    }
    fn grab_text_grip(&mut self, point: [f64; 2], still: &LetterMarks) -> bool {
        let reach = GRIP_REACH_PT * self.document_per_logical_point();
        let grip = still.grips.iter().copied().min_by(|a, b| far(a.ball, point).total_cmp(&far(b.ball, point))).filter(|grip| far(grip.ball, point) <= reach);
        let (Some(grip), Some(visit)) = (grip, &mut self.typing.visit) else { return false };
        let (start, end) = visit.words.selection.ordered();
        if grip.end { visit.words.select(start, CaretPos::upstream(end)) } else { visit.words.select(end, CaretPos::downstream(start)) }
        let offset = std::array::from_fn(|axis| (grip.stem[0][axis] + grip.stem[1][axis]) * 0.5 - point[axis]);
        self.typing.press = Some(Press::Select { start: point, grip: offset, dragged: true, still: LetterMarks { grabbed: Some(grip.end), ..still.clone() } });
        true
    }

    pub(in crate::session) fn open_text_layer(&self) -> Option<(OccurrenceHandle, VectorObject)> {
        let layer = self.typing.visit.as_ref()?.place?.layer;
        Some((layer, self.engine.document().scene().vector_layer(layer)?.clone()))
    }
    fn press_text(&mut self, point: [f64; 2], tool: ToolKind, taps: u8) -> Result<(), String> {
        if self.reading_open() {
            self.typing.press = Some(Press::ReadingTap { start: point, dragged: false });
            return Ok(());
        }
        let reach = self.vector_pick_reach(tool);
        let still = self.letter_marks();
        let select = |still| Press::Select { start: point, grip: [0.; 2], dragged: false, still };
        if !self.typing.open() {
            let Some((layer, item)) = self.text_under(point, reach) else {
                self.typing.press = Some(Press::Draw { start: point, end: point });
                return Ok(());
            };
            self.edit_text(layer, item, Some(point))?;
            self.typing.press = Some(select(still));
            return Ok(());
        }
        self.finish_open_word(true);
        if taps == 1 && self.grab_text_grip(point, &still) { return Ok(()); }
        let extend = self.interaction.modifiers.shift;
        let tap = match taps { 2 => TextReach::Word, 3.. => TextReach::Paragraph, _ if extend => TextReach::Extend, _ => TextReach::Caret };
        if self.press_letters(point, reach, tap)? { return Ok(()); }
        if let Some((end, foot)) = self.text_bracket_at(point, tool) {
            self.typing.press = Some(Press::Slide { end, start: point, foot, dragged: false, changed: false, before: self.open_text_layer() });
            return Ok(());
        }
        let Some(edge) = self.text_edge(point, tool) else {
            self.typing.press = Some(Press::Outside);
            return Ok(());
        };
        if let (Some(edge), Some(visit), Some(plane)) = (edge, &self.typing.visit, self.typing_plane()) {
            self.typing.press = Some(Press::Edge { edge, start: point, held: visit.held(edge, plane), tap, dragged: false, changed: false, before: self.open_text_layer() });
            return Ok(());
        }
        self.text_reach(point, tap)?;
        self.typing.press = Some(select(still));
        Ok(())
    }
    fn resolve_pending(&mut self, point: Option<[f64; 2]>) -> Result<bool, String> {
        let slop = f64::from(self.interaction.touch_policy.slop) * self.document_per_surface_pixel();
        let Some(Press::Pending { start, tool, taps }) = self.typing.press.take_if(|p| matches!(*p, Press::Pending { start, .. } if point.is_none_or(|pt| far(start, pt) >= slop))) else { return Ok(false) };
        self.press_text(start, tool, taps)?;
        Ok(true)
    }
    fn drag_text(&mut self, point: [f64; 2]) -> Result<(), String> {
        let (threshold, least) = (self.vector_drag_threshold(), self.text_size());
        self.resolve_pending(Some(point))?;
        if let Some(Press::Slide { end, start, foot, dragged, changed, .. }) = &self.typing.press && (*dragged || far(*start, point) > threshold) {
            let (end, foot, already_changed) = (*end, *foot, *changed);
            let frame = self.text_slid(end, [point[0] + foot[0], point[1] + foot[1]]);
            if let Some(Press::Slide { dragged, .. }) = &mut self.typing.press { *dragged = true; }
            if let (Some(visit), Some(frame)) = (&mut self.typing.visit, frame) && frame != visit.frame {
                if !already_changed {
                    visit.step += 1;
                    if let Some(Press::Slide { changed, .. }) = &mut self.typing.press { *changed = true; }
                }
                visit.frame = frame;
                visit.reframed();
            }
            return Ok(());
        }
        if let Some(Press::Letters { start, dragged, .. }) = &mut self.typing.press {
            *dragged |= far(*start, point) > threshold;
            if *dragged { self.drag_letters(point); }
            return Ok(());
        }
        match &mut self.typing.press {
            Some(Press::Draw { end, .. }) => *end = point,
            Some(Press::Select { start, grip, dragged, .. }) => {
                *dragged |= far(*start, point) > threshold;
                let to = [point[0] + grip[0], point[1] + grip[1]];
                if *dragged { self.text_reach(to, TextReach::Extend)?; }
            }
            Some(Press::Edge { edge: Edge::Border, start, held, dragged, changed, .. }) if *dragged || far(*start, point) > threshold => {
                *dragged = true;
                let (from, held_placement, already_changed) = (*start, held.placement, *changed);
                let next = if point == from { Some(held_placement) } else {
                    self.typing.visit.as_ref().and_then(|v| Some(v.outer.inverse()?.compose(translation(minus(point, from))).compose(v.outer).compose(held_placement)))
                };
                if let Some(next) = next && self.place_text(next, !already_changed)?
                    && let Some(Press::Edge { changed, .. }) = &mut self.typing.press { *changed = true; }
            }
            Some(Press::Edge { edge: Edge::Side { end }, start, held, dragged, changed, .. }) if *dragged || far(*start, point) > threshold => {
                *dragged = true;
                if let Some(visit) = &mut self.typing.visit && visit.drag_side(*end, [*start, point], held, least) && !std::mem::replace(changed, true) {
                    visit.step += 1;
                }
            }
            Some(Press::ReadingTap { start, dragged }) => *dragged |= far(*start, point) > threshold,
            Some(Press::Pending { .. } | Press::Edge { .. } | Press::Slide { .. } | Press::Letters { .. } | Press::Outside) | None => (),
        }
        Ok(())
    }
    fn release_text(&mut self, point: [f64; 2], reach: f64) -> Result<(), String> {
        let press = self.typing.press.take();
        let placed = matches!(press, Some(Press::Draw { .. } | Press::Edge { dragged: true, .. } | Press::Slide { dragged: true, .. } | Press::Letters { dragged: true, .. }));
        let caret_tap = matches!(press, Some(Press::Select { dragged: false, .. } | Press::Edge { dragged: false, .. } | Press::Letters { dragged: false, tap: Some(_), .. }));
        if caret_tap {
            self.typing.tapped += 1;
            if let Some(visit) = &mut self.typing.visit { visit.wants_keyboard = true; }
        }
        match press {
            Some(Press::Draw { start, .. }) => {
                let size = [(point[0] - start[0]).abs(), (point[1] - start[1]).abs()];
                if size[0].max(size[1]) <= self.vector_drag_threshold() {
                    if self.begin_text_near(start, reach)? { return Ok(()); }
                    if self.begin_text_in_closed_shape(start)? { return Ok(()); }
                    return self.begin_text(start, None);
                }
                let least = self.text_size();
                self.begin_text([start[0].min(point[0]), start[1].min(point[1])], Some(size.map(|side| side.max(least))))
            }
            Some(Press::Edge { tap, dragged: false, .. } | Press::Letters { tap: Some(tap), dragged: false, .. }) => self.text_reach(point, tap),
            Some(Press::Letters { drag, changed: true, .. }) => { self.finish_letters(*drag, true); Ok(()) }
            Some(Press::ReadingTap { dragged: false, .. }) => self.tap_during_reading(point, reach),
            Some(Press::Outside) => self.leave_text(),
            _ => Ok(()),
        }?;
        if placed {
            if let Some(visit) = &mut self.typing.visit { visit.follow = TextFollow::Stay; }
        } else if self.typing.visit.as_ref().is_some_and(|visit| visit.follow == TextFollow::Words) {
            let moved = self.bring_into_view(None);
            if moved != 0 {
                let change = self.changed(moved, true);
                self.defer_publication(change);
            }
        }
        Ok(())
    }
    pub(in crate::session) fn text_pen(&mut self, event: PenEvent, p: Point) -> Result<bool, String> {
        if self.layer_interaction.tool != LayerCanvasTool::Text { return Ok(false); }
        let point = [f64::from(p.x), f64::from(p.y)];
        let (device, position) = (Self::vector_tap_device(event.tool), self.vector_tap_pos(&event));
        match event.phase {
            PenPhase::Down => {
                let spec = contact_gestures::TapSpec { clock: contact_gestures::TapClock::DownToDown, min_gap_ns: 0, max_count: 3, ..self.vector_tap_spec(event.tool) };
                let taps = self.typing.taps.down(None, device, event.device_id, position, event.timestamp_ns, spec).map_or(1, |hit| hit.count);
                self.typing.touched = event.tool == ToolKind::Finger || self.typing.touched && self.typing.open();
                if event.tool == ToolKind::Finger && self.typing.open() && !self.reading_open() {
                    if self.typing.visit.as_ref().is_some_and(|v| v.words.marked.is_none()) { self.finish_open_word(true); }
                    self.typing.press = Some(Press::Pending { start: point, tool: event.tool, taps });
                } else {
                    self.press_text(point, event.tool, taps)?;
                }
            }
            PenPhase::Move => {
                self.typing.taps.moved(device, event.device_id, position, event.timestamp_ns);
                self.drag_text(point)?;
            }
            PenPhase::Up => {
                self.typing.taps.up(device, event.device_id, position, event.timestamp_ns, true);
                self.drag_text(point)?;
                self.resolve_pending(None)?;
                self.release_text(point, self.vector_pick_reach(event.tool))?;
            }
            PenPhase::Cancel if self.take_back_letters()? => (),
            PenPhase::Cancel => self.typing.press = None,
            PenPhase::Hover => (),
        }
        if !matches!(event.phase, PenPhase::Move | PenPhase::Hover) {
            self.layer_interaction.changed = true;
        }
        Ok(true)
    }

    pub(in crate::session) fn text_cursor(&self) -> Option<CanvasSystemCursor> {
        if self.layer_interaction.tool != LayerCanvasTool::Text { return None; }
        let over = || {
            let event = self.cursor.event.filter(|event| event.phase == PenPhase::Hover)?;
            let p = self.state.camera.input_transform().map(event.surface_position);
            let point = [f64::from(p.x), f64::from(p.y)];
            let on_letters = || {
                let shown = self.shown_letters()?;
                Some(shown.letter_at(point, 0.).is_some_and(|letter| shown.holds(letter)) || self.letter_handle_at(self.box_around(&shown)?, point).is_some())
            };
            if self.text_bracket_at(point, event.tool).is_some() || on_letters() == Some(true) { return Some(Edge::Border); }
            self.text_edge(point, event.tool).flatten()
        };
        let edge = match &self.typing.press {
            Some(Press::Edge { edge, .. }) => Some(*edge),
            Some(Press::Slide { .. } | Press::Letters { .. }) => Some(Edge::Border),
            Some(_) => None,
            None => over(),
        };
        let across = self.typing.visit.as_ref().is_some_and(|visit| visit.line_axis() == 0);
        Some(match edge {
            Some(Edge::Side { .. }) if across => CanvasSystemCursor::EwResize,
            Some(_) => CanvasSystemCursor::Grab,
            None => CanvasSystemCursor::Text,
        })
    }

    pub(in crate::session) fn typing_area(&self) -> Option<Bounds> {
        let resolved = self.layout(self.logical_viewport?);
        let mut area = settings_bar_area(&resolved);
        let room = BAR_ROOM.min(area.height * 0.5);
        if resolved.phone.is_none() && resolved.settings_bar_position.is_top() { area.y += room; }
        area.height -= room;
        if self.typing.reading.is_some() && (self.state.phone.keyboard > 0. || resolved.phone.is_some()) {
            let dock = 148.0_f32.min(area.height * 0.5);
            area.height -= dock;
        }
        Some(area)
    }
    fn typing_popover(&self) -> Option<Bounds> {
        if !self.typing.open() { return None; }
        if self.state.phone.sheet == Some(PhoneSheetKind::Bar { slot: CanvasBarSlot::Settings })
            && let Some(phone) = self.phone_layout()
        {
            return Some(phone.sheet_layout(false).open);
        }
        self.interaction.facts.settings_bar_popover.filter(|b| b.width > 0. && b.height > 0.)
    }
    fn letter_handles_rect(&self) -> Option<[f32; 4]> {
        let around = self.letter_box()?;
        let [x0, y0, x1, y1] = self.logical_ends(around.frame().corners().into_iter().chain([around.turn_stem()[1]]), self.letter_box_size().reach as f32);
        Some([x0, y0, x1 - x0, y1 - y0])
    }
    fn logical_ends(&self, points: impl IntoIterator<Item = Spot>, reach: f32) -> [f32; 4] {
        let map = self.document_to_logical();
        points.into_iter().map(|[x, y]| map(Point { x: x as f32, y: y as f32 })).fold([f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY],
            |[x0, y0, x1, y1], [x, y]| [x0.min(x - reach), y0.min(y - reach), x1.max(x + reach), y1.max(y + reach)])
    }
    pub(in crate::session) fn selected_words_bounds(&self) -> Option<[f32; 4]> {
        let (from, to) = self.typing.visit.as_ref().map(|visit| visit.shown_selection().ordered()).filter(|(from, to)| from < to)?;
        let (laid, plane) = (self.shown_laid()?, self.typing_plane()?);
        self.range_screen_bounds(&laid.map, &plane, from, to)
    }
    fn free_typing_area(&self, target: [f32; 4]) -> Option<Bounds> {
        let area = self.typing_area()?;
        let Some(d) = self.typing_popover() else { return Some(area); };
        if target[0] + target[2] <= d.x && d.x > area.x {
            return Some(Bounds { width: d.x - area.x, ..area });
        }
        if target[0] >= d.x + d.width && area.x + area.width > d.x + d.width {
            return Some(Bounds { x: d.x + d.width, width: area.x + area.width - (d.x + d.width), ..area });
        }
        let above = (d.y - DRAWER_GAP - area.y).max(0.);
        let below = (area.y + area.height - (d.y + d.height + DRAWER_GAP)).max(0.);
        let vert = if above >= below {
            Bounds { height: above, ..area }
        } else {
            Bounds { y: d.y + d.height + DRAWER_GAP, height: below, ..area }
        };
        if vert.height >= target[3] { return Some(vert); }
        let left = (d.x - DRAWER_GAP - area.x).max(0.);
        let right = (area.x + area.width - (d.x + d.width + DRAWER_GAP)).max(0.);
        if left >= right && left >= target[2] { return Some(Bounds { width: left, ..area }); }
        if right >= target[2] { return Some(Bounds { x: d.x + d.width + DRAWER_GAP, width: right, ..area }); }
        Some(if vert.height > 0. { vert } else { area })
    }
    fn bring_into_view(&mut self, fallback: Option<[f32; 4]>) -> u32 {
        if self.typing.press.is_some() || self.quiet_preview_active() || !self.typing.visit.as_ref().is_some_and(Visit::settled) { return 0; }
        let handles = self.letter_handles_rect();
        let Some(probe) = handles.or(fallback) else { return 0 };
        let Some(area) = self.free_typing_area(probe) else { return 0 };
        let shift = [(0, area.x, area.width), (1, area.y, area.height)].map(|(axis, start, extent)| {
            let handles = handles.filter(|rect| rect[axis + 2] <= extent);
            let Some((rect, room)) = handles.map(|rect| (rect, 0.)).or(fallback.map(|rect| (rect, CARET_ROOM))) else { return 0. };
            let (at, size) = (rect[axis], rect[axis + 2]);
            let end = start + extent - size;
            let (low, high) = (start.min(end), start.max(end));
            let room = room.min((high - low) * 0.5);
            if at < low { low + room - at } else if at > high { high - room - at } else { 0. }
        });
        if shift == [0.; 2] { return 0; }
        let (before, scale) = (self.state.camera.clone(), self.surface_scale());
        let mut after = before.clone();
        for axis in 0..2 { after.translation[axis] += shift[axis] * scale; }
        let mut after = after.bounded(self.view_bounds(), after.view_center());
        if (0..2).all(|axis| (after.translation[axis] - before.translation[axis]).abs() < 0.5) { return 0; }
        after.revision += 1;
        let start = self.typing.lifted.take().filter(|lift| lift.after == before.revision).map_or(before.translation, |lift| lift.before);
        let center = after.view_center();
        self.show_camera(after, center);
        if self.state.phone.keyboard > 0. { self.typing.lifted = Some(Lift { before: start, after: self.state.camera.revision }); }
        regions::CAMERA
    }
    pub(super) fn show_caret(&mut self) -> u32 {
        let Some(view) = self.text_typing_view() else { return 0 };
        self.bring_into_view(Some(view.reading.as_ref().map_or(view.caret_rect, |r| r.anchor_rect)))
    }
    pub(in crate::session) fn show_words(&mut self) -> u32 {
        let follows = self.typing.visit.as_ref().is_some_and(|visit| match visit.follow {
            TextFollow::Stay => false,
            TextFollow::OffScreen => !self.words_in_view(),
            TextFollow::Words => !self.selected_words_in_view(),
        });
        if !follows { return 0; }
        let fallback = self.selected_words_bounds()
            .or_else(|| self.text_typing_view().map(|v| v.reading.as_ref().map_or(v.caret_rect, |r| r.anchor_rect)));
        self.bring_into_view(fallback)
    }
    pub(in crate::session) fn show_words_for_popover(&mut self) -> u32 {
        let Some(drawer) = self.typing_popover() else { return 0 };
        let fallback = self.selected_words_bounds().or_else(|| self.text_typing_view().map(|v| v.caret_rect));
        let Some(target) = self.letter_handles_rect().or(fallback) else { return 0 };
        if (Bounds { x: target[0], y: target[1], width: target[2], height: target[3] }).intersection(drawer).is_none() { return 0; }
        self.bring_into_view(fallback)
    }
    fn quads_in_bounds(&self, plane: &TextPlane, quads: &[layer_text::SelectionQuad], area: Bounds) -> bool {
        quads.iter().any(|quad| {
            self.screen_bounds(plane, std::slice::from_ref(quad)).is_some_and(|[x, y, width, height]| {
                Bounds { x, y, width: width.max(1.), height: height.max(1.) }.intersection(area).is_some()
            })
        })
    }
    fn words_in_view(&self) -> bool {
        let Some(viewport) = self.logical_viewport else { return true };
        let view = settings_bar_area(&self.layout(viewport));
        let (Some(laid), Some(plane)) = (self.shown_laid(), self.typing_plane()) else { return true };
        let drawer = self.typing_popover();
        let visible = |words: Bounds| words.intersection(view).is_some_and(|seen| {
            !drawer.is_some_and(|d| d.contains(seen.x, seen.y) && d.contains(seen.x + seen.width, seen.y + seen.height))
        });
        let quads = laid.map.selection_shapes(0, laid.words.text().len() as u64);
        if !quads.is_empty() {
            return quads.iter().any(|quad| {
                self.screen_bounds(&plane, std::slice::from_ref(quad)).is_some_and(|[x, y, width, height]| visible(Bounds { x, y, width, height }))
            });
        }
        self.typed_view().is_none_or(visible)
    }
    pub(in crate::session) fn selected_words_in_view(&self) -> bool {
        let Some((from, to)) = self.typing.visit.as_ref().map(|visit| visit.shown_selection().ordered()).filter(|(from, to)| from < to) else { return false };
        let (Some(laid), Some(plane), Some(area)) = (self.shown_laid(), self.typing_plane(), self.typing_area()) else { return false };
        let quads = laid.map.selection_shapes(from, to);
        self.quads_in_bounds(&plane, &quads, area) && !self.typing_popover().is_some_and(|drawer| self.quads_in_bounds(&plane, &quads, drawer))
    }
    pub(in crate::session) fn keyboard_moved(&mut self) -> u32 {
        if self.state.phone.keyboard > 0. { return self.show_caret(); }
        if self.typing_popover().is_some() { return self.show_words_for_popover(); }
        let Some(lift) = self.typing.lifted.take().filter(|lift| lift.after == self.state.camera.revision) else { return 0 };
        let mut camera = self.free_camera();
        camera.translation = lift.before;
        camera.revision += 1;
        let center = camera.view_center();
        self.show_camera(camera, center);
        regions::CAMERA
    }

    pub(super) fn range_screen_bounds(&self, edit: &EditMap, plane: &TextPlane, from: u64, to: u64) -> Option<[f32; 4]> {
        self.screen_bounds(plane, &edit.selection_shapes(from, to))
    }
    fn screen_bounds(&self, plane: &TextPlane, quads: &[layer_text::SelectionQuad]) -> Option<[f32; 4]> {
        let map = self.document_to_logical();
        let logical = |[x, y]: Spot| map(Point { x: x as f32, y: y as f32 });
        let mut bounds: Option<[f32; 4]> = None;
        for quad in quads {
            let [a, b, c, d] = quad.corners();
            for t in parts(plane) {
                for p in [between(a, b, t), between(d, c, t)] {
                    if let Some(mapped) = plane.map(p) {
                        let [x, y] = logical(mapped);
                        bounds = Some(match bounds {
                            Some([x0, y0, x1, y1]) => [x0.min(x), y0.min(y), x1.max(x), y1.max(y)],
                            None => [x, y, x, y],
                        });
                    }
                }
            }
        }
        let [x0, y0, x1, y1] = bounds?;
        Some([x0, y0, (x1 - x0).max(1.), (y1 - y0).max(1.)])
    }

    pub(in crate::session) fn append_text_overlay(&self, segments: &mut Vec<CursorSegment>) {
        let map = self.document_to_logical();
        let logical = |[x, y]: Spot| map(Point { x: x as f32, y: y as f32 });
        let place = |plane: &TextPlane, p: Spot| plane.map(p).map(logical);
        let outline = |plane: &TextPlane, bounds: [f64; 4], segments: &mut Vec<CursorSegment>| {
            let corners = corners(bounds);
            let drawn: Vec<_> = (0..4).flat_map(|side| parts(plane).skip(usize::from(side > 0)).filter_map(move |t| place(plane, between(corners[side], corners[(side + 1) % 4], t)))).collect();
            let mut distance = 0.;
            for pair in drawn.windows(2) {
                let (from, to) = (pair[0], pair[1]);
                segments.push(CursorSegment { from, to, distance, marker: 0., scale: 1. });
                distance += (to[0] - from[0]).hypot(to[1] - from[1]);
            }
        };
        if let Some(Press::Draw { start, end }) = self.typing.press.as_ref().filter(|press| matches!(press, Press::Draw { start, end } if start != end)) {
            outline(&TextPlane::new(Vec::new(), [0.; 4], Affine64::default()), [start[0], start[1], end[0], end[1]], segments);
        }
        let (Some(visit), Some(shown), Some(plane)) = (&self.typing.visit, self.shown_laid(), self.typing_plane()) else { return };
        let marks = self.letter_marks();
        if visit.wraps() && marks.around.is_none() {
            let bounds = visit.shown_outline(shown, self.document_per_logical_point());
            outline(&plane, bounds, segments);
            for (middle, _) in visit.side_handles(bounds) {
                if let Some(middle) = place(&plane, middle) { append_handle_marker(segments, middle, false); }
            }
        }
        if shown.revision == 0 { return; }
        let edit = &shown.map;
        let selection = visit.shown_selection();
        let (start, end) = selection.ordered();
        let strip = |[a, b, c, d]: [Spot; 4]| parts(&plane).filter_map(|t| Some([place(&plane, between(a, b, t))?, place(&plane, between(d, c, t))?])).collect::<Vec<_>>();
        let mut paint_band = |from: u64, to: u64, tint: [u8; 3], opacity: f32| {
            for quad in edit.selection_shapes(from, to) {
                for pair in strip(quad.corners()).windows(2) {
                    let middle = |[p, q]: [[f32; 2]; 2]| [(p[0] + q[0]) * 0.5, (p[1] + q[1]) * 0.5];
                    let height = |[p, q]: [[f32; 2]; 2]| (p[0] - q[0]).hypot(p[1] - q[1]);
                    segments.push(CursorSegment::band(middle(pair[0]), middle(pair[1]), tint, opacity, (height(pair[0]) + height(pair[1])) * 0.5));
                }
            }
        };
        if let Some(draft) = &self.typing.reading {
            if let Some((ss, se)) = draft.scope_selection {
                paint_band(ss as u64, se as u64, SELECTION_TINT, SELECTION_OPACITY * 0.45);
            }
            paint_band(draft.target.0 as u64, draft.target.1 as u64, SELECTION_TINT, (SELECTION_OPACITY * 1.15).min(0.6));
            if let Some((es, ee)) = draft.base_error_range() {
                paint_band(es as u64, ee as u64, self.state.palette.error.0, 0.45);
            }
        } else {
            paint_band(start, end, SELECTION_TINT, SELECTION_OPACITY);
        }
        if let Some((from, to)) = visit.shown_marked() {
            for quad in edit.selection_shapes(from, to) {
                segments.extend(strip(quad.corners()).windows(2).map(|pair| CursorSegment { from: pair[0][1], to: pair[1][1], distance: 0., marker: 1., scale: 1. }));
            }
            if start < end && start >= from && end <= to {
                for quad in edit.selection_shapes(start, end) {
                    segments.extend(strip(quad.corners()).windows(2).map(|pair| CursorSegment { from: pair[0][1], to: pair[1][1], distance: 0., marker: 1., scale: 2.5 }));
                }
            }
        }
        if selection.is_empty() && let Some(ends) = caret_ends(edit, &plane, selection.focus_pos()) {
            let [from, to] = ends.map(logical);
            segments.push(CursorSegment { from, to, distance: 0., marker: 1., scale: 1. });
        }
        self.append_letter_box(marks.around, logical, segments);
        for grip in marks.grips.iter().filter(|_| !self.moves_letters()) {
            let [from, to, foot, ball] = [grip.stem[0], grip.stem[1], grip.foot(), grip.ball].map(logical);
            if marks.around.is_some() { segments.push(CursorSegment { from: foot, to: ball, distance: 0., marker: 1., scale: 1. }); }
            segments.push(CursorSegment { from, to, distance: 0., marker: 1., scale: 1. });
            segments.push(CursorSegment::ball(ball, GRIP_RADIUS));
        }
    }

    fn append_letter_box(&self, around: Option<LetterBox>, logical: impl Fn(Spot) -> [f32; 2], segments: &mut Vec<CursorSegment>) {
        let Some(around) = around else { return };
        let corners = around.frame().corners().map(&logical);
        segments.extend((0..4).map(|side| CursorSegment { from: corners[side], to: corners[(side + 1) % 4], distance: 0., marker: 0., scale: 1. }));
        if self.moves_letters() { return; }
        let [from, to] = around.turn_stem().map(&logical);
        segments.push(CursorSegment { from, to, distance: 0., marker: 1., scale: 1. });
        for at in around.resize_handles().map(|(_, at)| logical(at)).chain([to]) { append_handle_marker(segments, at, false); }
    }
}
