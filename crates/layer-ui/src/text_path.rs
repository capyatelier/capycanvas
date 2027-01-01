use super::{
    filter_handles::append_handle_marker, text_layout_queue::TextEditMode, text_shape::on_path,
    transform_frame::translation, vector_points::distance, *,
};
use layer_core::{Point, authored::{Affine64, text::{Frame, Length, TextResult, TextState}, vector::{ItemId, PathGeometry, PathItem, Record, TextPlane, VectorObject}}};
use layer_render::CursorSegment;
use layer_text::curve::MeasuredCurve;
use std::{cell::RefCell, sync::Arc};

const REVERSED: u8 = 1;
const SHORTEST_WINDOW: f64 = 0.02;
const GRIP_BELOW_PT: f64 = 14.;
const GRIP_INSIDE_PT: f64 = 8.;
const BRACKET_PT: f64 = 22.;
const HOOK_PT: f64 = 6.;
const PLUS_PT: f64 = 4.;

type Spot = [f64; 2];
type Item = (OccurrenceHandle, ItemId);

#[derive(Default)]
pub(super) struct TextPaths {
    choosing: Option<Item>,
    measured: RefCell<Option<Measured>>,
}

struct Measured { from: Arc<PathGeometry>, reversed: bool, curve: Arc<MeasuredCurve> }

struct Track { curve: Arc<MeasuredCurve>, frame: Arc<Frame>, plane: TextPlane, cut: bool }

struct Bracket { end: bool, foot: Spot, grip: Spot, top: Spot, hook: Spot }

enum Follow { Write(Item), Choose(Item), Join { text: Item, path: Item } }

pub(super) fn cut_off(result: &TextResult, words: &str) -> bool { result.consumed.start + result.consumed.len < words.len() as u64 }
pub(super) fn toward(from: Spot, to: Spot) -> Spot { let far = distance(from, to).max(1e-12); [(to[0] - from[0]) / far, (to[1] - from[1]) / far] }
fn beside(at: Spot, steps: &[(Spot, f64)]) -> Spot { steps.iter().fold(at, |[x, y], ([dx, dy], by)| [x + dx * by, y + dy * by]) }
pub(super) fn append_cut_plus(
    segments: &mut Vec<CursorSegment>,
    place: impl Fn(Spot) -> [f32; 2],
    middle: Spot,
    axis_a: Spot,
    axis_b: Spot,
    unit: f64,
) {
    let arm = |way: Spot| CursorSegment {
        from: place(beside(middle, &[(way, -PLUS_PT * unit)])),
        to: place(beside(middle, &[(way, PLUS_PT * unit)])),
        distance: 0.,
        marker: 1.,
        scale: 1.,
    };
    segments.extend([arm(axis_a), arm(axis_b)]);
}

impl Track {
    fn window(&self) -> [f64; 2] {
        let (start, length) = self.curve.resolve_window(self.frame.start, self.frame.end);
        [start, start + length]
    }
    fn with_window(&self, [start, stop]: [f64; 2]) -> Frame {
        let length = self.curve.total_length();
        let open_end = if self.curve.is_closed() { stop - start } else { stop } >= length * (1. - 1e-6);
        let part = |at: f64| Some(Length::fraction(at / length));
        Frame { start: part(start).filter(|_| start.abs() > length * 1e-6), end: part(stop).filter(|_| !open_end), ..(*self.frame).clone() }
    }
    fn slid(&self, end: bool, to: f64) -> Frame {
        let (length, [start, stop]) = (self.curve.total_length(), self.window());
        let least = length * SHORTEST_WINDOW;
        self.with_window(match (self.curve.is_closed(), end) {
            (false, false) => [to.min(stop - least).max(0.), stop],
            (false, true) => [start, to.max(start + least).min(length)],
            (true, false) if self.frame.end.is_none() => [to, to + length],
            (true, false) => [to, to + (stop - to).rem_euclid(length).max(least)],
            (true, true) => [start, start + (to - start).rem_euclid(length).max(least)],
        })
    }
    fn flipped(&self) -> Frame {
        let (length, [start, stop]) = (self.curve.total_length(), self.window());
        let turned = length - stop;
        let turned = if self.curve.is_closed() { turned.rem_euclid(length) } else { turned.max(0.) };
        let flags = self.frame.path_flags.unwrap_or(0) ^ REVERSED;
        Frame { path_flags: (flags != 0).then_some(flags), ..self.with_window([turned, turned + stop - start]) }
    }
    fn station(&self, point: Spot) -> f64 {
        const PARTS: u32 = 512;
        let (length, closed) = (self.curve.total_length(), self.curve.is_closed());
        let far = |at: f64| self.plane.map(self.curve.sample(at).pos).map_or(f64::INFINITY, |spot| distance(spot, point));
        let step = length / f64::from(PARTS);
        let near = (0..=PARTS).map(|part| step * f64::from(part)).min_by(|a, b| far(*a).total_cmp(&far(*b))).unwrap_or(0.);
        let (mut low, mut high) = if closed { (near - step, near + step) } else { ((near - step).max(0.), (near + step).min(length)) };
        for _ in 0..40 {
            let third = (high - low) / 3.;
            if far(low + third) < far(high - third) { high -= third } else { low += third }
        }
        let at = (low + high) * 0.5;
        if closed { at.rem_euclid(length) } else { at }
    }
    fn bracket(&self, end: bool, unit: f64) -> Option<Bracket> {
        let sample = self.curve.sample(self.window()[usize::from(end)]);
        let ([along, down], by) = (sample.tangent, self.curve.total_length() * 1e-4);
        let foot = self.plane.map(sample.pos)?;
        let up = toward(foot, self.plane.map(beside(sample.pos, &[([down, -along], by)]))?);
        let inside = toward(foot, self.plane.map(beside(sample.pos, &[(sample.tangent, if end { -by } else { by })]))?);
        let top = beside(foot, &[(up, BRACKET_PT * unit)]);
        Some(Bracket {
            end, foot, top,
            grip: beside(foot, &[(up, -GRIP_BELOW_PT * unit), (inside, GRIP_INSIDE_PT * unit)]),
            hook: beside(top, &[(inside, HOOK_PT * unit)]),
        })
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    fn measured_curve(&self, frame: &Frame) -> Option<Arc<MeasuredCurve>> {
        let curve = frame.curve.as_ref()?;
        let reversed = frame.path_flags.unwrap_or(0) & REVERSED != 0;
        let mut kept = self.text_paths.measured.borrow_mut();
        if let Some(kept) = &*kept && kept.reversed == reversed && (Arc::ptr_eq(&kept.from, curve) || kept.from == *curve) { return Some(kept.curve.clone()); }
        let measured = Arc::new(MeasuredCurve::from_geometry(curve, reversed).ok()?);
        *kept = Some(Measured { from: curve.clone(), reversed, curve: measured.clone() });
        Some(measured)
    }
    fn track(&self, frame: Arc<Frame>, plane: TextPlane, cut: bool) -> Option<Track> {
        Some(Track { curve: self.measured_curve(&frame)?, frame, plane, cut })
    }
    fn text_track(&self) -> Option<Track> {
        if self.text_paths.choosing.is_some() || !self.vector_selection_idle() { return None; }
        if self.typing.open() {
            let (frame, plane, cut) = self.typing_path()?;
            return self.track(frame, plane, cut);
        }
        self.vector_move_layer()?;
        let (layer, item) = self.selected_text()?;
        self.engine.document().scene().vector_layer(layer)?.text_item(item).filter(|text| on_path(text))?;
        let now = self.editable_text_with_transforms(layer, item)?;
        self.track(now.frame, now.plane, cut_off(&now.result, &now.story.text))
    }

    fn brackets(&self, track: &Track, unit: f64) -> Vec<Bracket> {
        if self.letter_box().is_some() { return Vec::new(); }
        [false, true].into_iter().filter_map(|end| track.bracket(end, unit)).collect()
    }
    pub(super) fn text_bracket_at(&self, point: Spot, tool: layer_engine::ToolKind) -> Option<(bool, Spot)> {
        let (track, unit) = (self.text_track()?, self.document_per_logical_point());
        let far = |bracket: &Bracket| distance(bracket.grip, point);
        let near = self.brackets(&track, unit).into_iter().min_by(|a, b| far(a).total_cmp(&far(b)))?;
        (far(&near) <= self.handle_reach(tool).full).then(|| (near.end, [near.foot[0] - point[0], near.foot[1] - point[1]]))
    }
    pub(super) fn text_bracket_grips(&self) -> Vec<Spot> {
        let unit = self.document_per_logical_point();
        self.text_track().map_or_else(Vec::new, |track| self.brackets(&track, unit).into_iter().map(|bracket| bracket.grip).collect())
    }
    pub(super) fn path_window(&self, frame: &Frame) -> Option<f64> { Some(self.measured_curve(frame)?.resolve_window(frame.start, frame.end).1) }
    pub(super) fn text_slid(&self, end: bool, foot: Spot) -> Option<Arc<Frame>> {
        let track = self.text_track()?;
        Some(Arc::new(track.slid(end, track.station(foot))))
    }
    pub(super) fn slide_selected_text(&mut self, end: bool, foot: Spot) -> Result<(), String> {
        let Some(frame) = self.text_slid(end, foot) else { return Ok(()) };
        self.frame_selected_text(frame, TextEditMode::Preview)
    }
    fn frame_selected_text(&mut self, frame: Arc<Frame>, mode: TextEditMode) -> Result<(), String> {
        let Some((layer, item)) = self.selected_text() else { return Ok(()) };
        let Some(now) = self.editable_text_with_transforms(layer, item) else { return Ok(()) };
        self.queue_text_edit((layer, item), (*now.story).clone(), frame, now.placement, mode, false).map(|_| ())
    }

    fn line_under(&self, point: Spot, reach: f64) -> Option<(Item, Affine64)> {
        let document = self.engine.document();
        let (scene, anywhere) = (document.scene(), self.text_paths.choosing.is_some());
        let others = scene.order().iter().copied().filter(|_| anywhere);
        document.working.occurrence.into_iter().chain(others).find_map(|layer| {
            let object = scene.vector_layer(layer).filter(|_| scene.visible(layer) && (anywhere || !document.is_locked(layer)))?;
            let [ox, oy] = scene.occurrence_offset64(layer);
            let (item, plane) = self.with_vector_index(layer, |idx| idx.line_at(object, [point[0] - ox, point[1] - oy], reach))?;
            let fits = anywhere || object.path_for_text(item).is_some_and(|path| path.geometry.subpaths().len() == 1);
            fits.then(|| ((layer, item), translation([ox, oy]).compose(plane)))
        })
    }
    pub(super) fn begin_text_near(&mut self, point: Spot, reach: f64) -> Result<bool, String> {
        let Some((path, _)) = self.line_under(point, reach) else { return Ok(false) };
        self.begin_text_on_path(path, Some(point)).map(|()| true)
    }
    fn begin_text_on_path(&mut self, (layer, item): Item, near: Option<Spot>) -> Result<(), String> {
        let document = self.engine.document();
        let offset = document.scene().occurrence_offset64(layer);
        let object = document.scene().vector_layer(layer).ok_or("The vector layer was removed")?;
        let geometry = object.path_for_text(item).ok_or("The path was removed")?.geometry.clone();
        let outer = translation(offset).compose(object.outer_placement(item).ok_or("The path has no place")?);
        let frame = Arc::new(Frame::path(geometry.clone()));
        let start = near.and_then(|near| {
            let track = self.track(frame.clone(), TextPlane::new(Vec::new(), geometry.hull(), outer), false)?;
            let at = track.station(near);
            Some(Arc::new(track.with_window([at, if track.curve.is_closed() { at + track.curve.total_length() } else { track.curve.total_length() }])))
        });
        if self.engine.document().working.vector_items.is_some() { self.deselect_vector_items()?; }
        self.open_text_on_path((layer, item), outer, start.unwrap_or(frame))
    }
    fn follow_path(&mut self, (layer, text): Item, (path_layer, path): Item, near: Option<Spot>) -> Result<(), String> {
        let now = self.editable_text_with_transforms(layer, text).ok_or("The words have no layout")?;
        let scene = self.engine.document().scene();
        let object = scene.vector_layer(path_layer).ok_or("The vector layer was removed")?;
        let to_canvas = translation(scene.occurrence_offset64(path_layer)).compose(object.outer_placement(path).ok_or("The path has no place")?);
        let line = object.path_item(path).ok_or("The path was removed")?;
        let subpath = near.zip(to_canvas.inverse()).and_then(|(near, inverse)| line.nearest_segment(inverse.map(near), inverse.max_scale() * 0.1)).map_or(0, |hit| hit.subpath as usize);
        let into = now.to_doc.inverse().ok_or("The text has no place")?.compose(to_canvas);
        let curve = PathGeometry::new(vec![line.geometry.subpaths()[subpath].clone()])?.transformed(|p| into.map(p))?;
        self.queue_text_edit((layer, text), (*now.story).clone(), Arc::new(Frame::path(Arc::new(curve))), now.placement, TextEditMode::Commit, true).map(|_| ())
    }

    fn follow(&self) -> Result<Follow, Option<MessageId>> {
        let selection = self.selected_vector_items().ok_or(Some(MessageId::COMMANDS_SELECT_A_TEXT_OR_PATH))?;
        let document = self.engine.document();
        if document.is_locked(selection.layer) { return Err(Some(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED)); }
        if selection.items.len() > 2 { return Err(Some(MessageId::COMMANDS_SELECT_A_TEXT_OR_PATH)); }
        let object = document.scene().vector_layer(selection.layer).ok_or(None)?;
        let (texts, others): (Vec<ItemId>, Vec<ItemId>) = selection.items.iter().partition(|item| object.text_item(**item).is_some());
        let at = |item: ItemId| (selection.layer, item);
        if let &[text] = &*texts {
            let text = object.text_item(text).ok_or(None)?;
            match text.state() {
                TextState::Settled { .. } => return Err(Some(MessageId::TEXT_SHOWN_ONLY)),
                TextState::Editable { result: None, .. } => return Err(None),
                TextState::Editable { .. } if text.steps.is_some() => return Err(Some(MessageId::TEXT_RESET_SHAPE_FIRST)),
                TextState::Editable { .. } => (),
            }
        }
        match (&*texts, &*others) {
            (&[text], &[]) => Ok(Follow::Choose(at(text))),
            (&[text], &[path]) if object.path_item(path).is_some() => Ok(Follow::Join { text: at(text), path: at(path) }),
            (&[], &[path]) => match object.path_for_text(path) {
                Some(line) if line.geometry.subpaths().len() == 1 => Ok(Follow::Write(at(path))),
                Some(_) => Err(Some(MessageId::TEXT_RELEASE_COMPOUND_FIRST)),
                None => Err(Some(MessageId::COMMANDS_SELECT_A_TEXT_OR_PATH)),
            },
            _ => Err(Some(MessageId::COMMANDS_SELECT_A_TEXT_OR_PATH)),
        }
    }
    fn side_to_flip(&self) -> Result<Item, Option<MessageId>> {
        let (layer, item) = self.selected_text().ok_or(Some(MessageId::COMMANDS_SELECT_A_TEXT))?;
        let document = self.engine.document();
        if document.is_locked(layer) { return Err(Some(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED)); }
        let text = document.scene().vector_layer(layer).and_then(|object| object.text_item(item)).ok_or(None)?;
        if on_path(text) { Ok((layer, item)) } else { Err(Some(MessageId::TEXT_NOT_ON_A_PATH)) }
    }
    pub(super) fn text_path_refusal(&self, command: CommandId) -> Result<(), Option<MessageId>> {
        if command == CommandId::FlipTextSide { self.side_to_flip().map(|_| ()) } else { self.follow().map(|_| ()) }
    }
    pub(super) fn text_path_command(&mut self, command: CommandId) -> Result<(), String> {
        if command == CommandId::FlipTextSide {
            self.object_tool(LayerCanvasTool::Move)?;
            let Some(track) = self.text_track() else { return Ok(()) };
            return self.frame_selected_text(Arc::new(track.flipped()), TextEditMode::Commit);
        }
        match self.follow().map_err(|_| "Nothing here can follow a path")? {
            Follow::Write(path) => self.begin_text_on_path(path, None),
            Follow::Join { text, path } => self.follow_path(text, path, None),
            Follow::Choose(text) => {
                self.object_tool(LayerCanvasTool::Move)?;
                self.preload_text_fonts(text.0, &[text.1]);
                self.text_paths.choosing = Some(text);
                self.layer_interaction.changed = true;
                Ok(())
            }
        }
    }

    pub(super) fn selected_text_on_path(&self) -> bool {
        self.selected_text().and_then(|(layer, item)| self.engine.document().scene().vector_layer(layer)?.text_item(item)).is_some_and(on_path)
    }
    pub(super) fn choosing_text_path(&self) -> bool { self.text_paths.choosing.is_some() }
    pub(super) fn cancel_text_path_choice(&mut self) -> bool {
        let was = self.text_paths.choosing.take().is_some();
        if was { self.layer_interaction.changed = true; }
        was
    }
    pub(super) fn reconcile_text_path_choice(&mut self) -> u32 {
        let stays = self.vector_move_layer().is_some() && !self.typing.open() && self.selected_text() == self.text_paths.choosing;
        if stays || !self.cancel_text_path_choice() { 0 } else { regions::CANVAS_BAR }
    }
    pub(super) fn choose_text_path(&mut self, point: Spot, reach: f64) -> Result<bool, String> {
        let Some(text) = self.text_paths.choosing else { return Ok(false) };
        let Some((path, _)) = self.line_under(point, reach) else { return Ok(true) };
        self.cancel_text_path_choice();
        self.follow_path(text, path, Some(point))?;
        self.refresh_tools();
        Ok(true)
    }

    pub(super) fn text_curve(&self, layer: OccurrenceHandle) -> Option<VectorObject> {
        let (_, item) = self.selected_text().filter(|(at, _)| *at == layer)?;
        let scene = self.engine.document().scene();
        scene.vector_layer(layer)?.text_item(item).filter(|text| on_path(text) && text.steps.is_none())?;
        let now = self.editable_text_with_transforms(layer, item)?;
        let [ox, oy] = scene.occurrence_offset64(layer);
        let path = PathItem::new(item, now.frame.curve.clone()?, Arc::default());
        VectorObject::from_records(vec![Record::Path(path)]).with_transform(translation([-ox, -oy]).compose(now.to_doc)).ok()
    }
    pub(super) fn reshape_text_curve(&mut self, curve: &VectorObject, mode: TextEditMode) -> Result<(), String> {
        let Some((layer, item)) = self.selected_text() else { return Ok(()) };
        let Some(now) = self.editable_text_with_transforms(layer, item) else { return Ok(()) };
        let Some(path) = curve.path_item(item) else { return Ok(()) };
        let frame = Frame { curve: Some(path.geometry.clone()), ..(*now.frame).clone() };
        if self.measured_curve(&frame).is_none() { return Ok(()); }
        self.frame_selected_text(Arc::new(frame), mode)
    }

    pub(super) fn append_text_path_overlay(&self, segments: &mut Vec<CursorSegment>) {
        let to_logical = self.document_to_logical();
        let place = |[x, y]: Spot| to_logical(Point { x: x as f32, y: y as f32 });
        let writes = self.layer_interaction.tool == LayerCanvasTool::Text && !self.typing.open();
        if (writes || self.text_paths.choosing.is_some())
            && let Some(event) = self.cursor.event.filter(|event| event.phase == PenPhase::Hover && event.tool != layer_engine::ToolKind::Finger)
        {
            let at = self.state.camera.input_transform().map(event.surface_position);
            let (point, reach) = ([f64::from(at.x), f64::from(at.y)], self.vector_pick_reach(event.tool));
            if (!writes || self.text_under(point, reach).is_none())
                && let Some(((layer, item), plane)) = self.line_under(point, reach)
                && let Some(path) = self.engine.document().scene().vector_layer(layer).and_then(|object| object.record(object.find(item)?)?.path())
            {
                self.append_lit_path(&path.geometry, plane, segments);
            }
        }
        let Some(track) = self.text_track() else { return };
        let mut dashes = 0.;
        let mut last: Option<[f32; 2]> = None;
        let (length, unit) = (track.curve.total_length(), self.document_per_logical_point());
        let parts = (length / (unit * 4.)).clamp(16., 1024.).ceil();
        for part in 0..=parts as u32 {
            let next = track.plane.map(track.curve.sample(length * f64::from(part) / parts).pos).map(place);
            if let (Some(from), Some(to)) = (last, next) {
                segments.push(CursorSegment { from, to, distance: dashes, marker: 0., scale: 1. });
                dashes += (to[0] - from[0]).hypot(to[1] - from[1]);
            }
            last = next;
        }
        for bracket in self.brackets(&track, unit) {
            let line = |from, to| CursorSegment { from: place(from), to: place(to), distance: 0., marker: 1., scale: 1. };
            let base = beside(bracket.grip, &[(toward(bracket.top, bracket.hook), -GRIP_INSIDE_PT * unit)]);
            segments.extend([line(bracket.hook, bracket.top), line(bracket.top, base), line(base, bracket.grip)]);
            if bracket.end && track.cut {
                let (up, out) = (toward(bracket.foot, bracket.top), toward(bracket.hook, bracket.top));
                let middle = beside(bracket.top, &[(out, 2. * PLUS_PT * unit)]);
                append_cut_plus(segments, place, middle, up, out, unit);
            }
            if self.typing.open() || self.vector_paths_editable() {
                append_handle_marker(segments, place(bracket.grip), false);
            }
        }
    }
}
