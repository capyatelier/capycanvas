use super::*;
use super::{filter_handles::{append_handle_marker, filter_handle_contains}, filter_trial::{FilterTrialBase, ScenePreviewOwner}, text_layout_queue::{TextChange, TextEditMode}, transform_frame::translation};
use layer_core::{Document, Perspective, Point, PerspectiveFace, authored::{Affine64, text::{FrameKind, ResultMode, StepOp, TextItem, TextState}, vector::{BEND_STYLES, ItemId, VectorObject, map::{PlaneMap, bend_limits}}}};
use layer_render::CursorSegment;

pub(crate) const TEXT_BEND: &str = "text_bend";
const OPENING_BEND: f64 = 0.3;
const GRIP_TEST_BEND: f64 = 0.2;

type Spot = [f64; 2];

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum TextShapeAction {
    Bend,
    Distort,
    Style { style: u8 },
    Down { down: bool },
    Reset,
    Apply,
    Cancel,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Shaping { Bend, Distort }

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Bend { pub style: u8, pub down: bool, pub amount: f64 }

struct Grab { id: u64, kind: PointerKind, corner: Option<usize>, start: [f32; 2], offset: Spot, moved: bool, before: (VectorObject, Bend) }

pub(super) struct ShapeDraft {
    pub(super) id: u32,
    base: FilterTrialBase,
    layer: OccurrenceHandle,
    item: ItemId,
    to_canvas: Affine64,
    room: [f64; 4],
    original: VectorObject,
    shown: VectorObject,
    pub(super) candidate: Document,
    pub(super) shaping: Shaping,
    pub(super) bend: Bend,
    limits: [f64; 2],
    grip: Spot,
    pub(super) perspective: bool,
    grab: Option<Grab>,
    pinch: Option<(VectorObject, Affine64)>,
}

fn through(maps: &[PlaneMap], at: Spot) -> Option<Spot> { maps.iter().try_fold(at, |at, map| map.map(at)) }
fn apart(a: Spot, b: Spot) -> f64 { (a[0] - b[0]).hypot(a[1] - b[1]) }
fn canvas_point([x, y]: Spot) -> Point { Point { x: x as f32, y: y as f32 } }

fn bend_grip(op: &StepOp) -> Spot {
    let StepOp::Bend { style, vertical, hd, vd, rect: rect @ [x, y, w, h], .. } = op else { return [0.; 2] };
    let bent = |bend| PlaneMap::new(&StepOp::Bend { style: *style, vertical: *vertical, bend, hd: *hd, vd: *vd, rect: *rect });
    let (flat, up) = (bent(0.), bent(GRIP_TEST_BEND));
    let places = [[0.5, 0.], [0.5, 1.], [0., 0.5], [1., 0.5], [0.25, 0.], [0.75, 0.], [0., 0.25], [0., 0.75], [0., 0.], [1., 0.], [1., 1.], [0., 1.], [0.5, 0.25], [0.25, 0.5]].map(|[u, v]| [x + w * u, y + h * v]);
    let moves = places.map(|at| {
        let ends = flat.as_ref().and_then(|map| map.map(at)).zip(up.as_ref().and_then(|map| map.map(at)));
        ends.map_or(0., |(from, to)| apart(from, to))
    });
    let most = moves.iter().copied().fold(0., f64::max);
    places.into_iter().zip(moves).find(|(_, moved)| *moved >= most * 0.6).map_or(places[0], |(at, _)| at)
}

impl ShapeDraft {
    fn text(&self) -> Option<&TextItem> { self.shown.text_item(self.item) }
    fn op(&self, bend: Bend) -> Option<StepOp> { self.text()?.bent(bend.style, bend.down, bend.amount) }
    pub(super) fn bends(&self) -> bool { self.text().is_some_and(|text| !on_path(text)) }
    pub(super) fn reshaped(&self) -> bool {
        self.text().is_some_and(|text| match self.shaping {
            Shaping::Bend => text.bend().is_some(),
            Shaping::Distort => text.steps.as_ref().is_some_and(|steps| steps.entries.iter().any(|entry| matches!(entry, layer_core::authored::text::StepEntry::Map { op, .. } if matches!(**op, StepOp::Perspective { .. })))),
        })
    }

    fn measure(&mut self) {
        let Some(op) = self.op(self.bend) else { return };
        self.limits = bend_limits(&op, self.room);
        self.grip = bend_grip(&op);
    }
    fn bend_to(&mut self, bend: Bend) -> bool {
        let amount = bend.amount.clamp(self.limits[0], self.limits[1]);
        let Ok(shown) = self.shown.bend_text(self.item, Some((bend.style, bend.down, amount))) else { return false };
        (self.bend, self.shown) = (Bend { amount, ..bend }, shown);
        true
    }
    fn restyle(&mut self, style: u8, down: bool) {
        self.bend = Bend { style, down, ..self.bend };
        self.measure();
        if self.text().is_some_and(|text| text.bend().is_some()) { self.bend_to(self.bend); }
    }

    fn grip_at(&self, bend: Bend) -> Option<Spot> {
        let mut maps = vec![PlaneMap::new(&self.op(bend)?)?];
        maps.extend(self.text()?.maps_after_bend());
        through(&maps, self.grip).map(|at| self.to_canvas.map(at))
    }
    fn corners(&self) -> Option<[Spot; 4]> {
        let (text, mut out) = (self.text()?, [[0.; 2]; 4]);
        let later = text.maps_after_corners();
        for (out, corner) in out.iter_mut().zip(text.corners()?) { *out = self.to_canvas.map(through(&later, corner)?); }
        Some(out)
    }
    fn handles(&self) -> Vec<Spot> {
        match self.shaping {
            Shaping::Bend => self.grip_at(self.bend).into_iter().collect(),
            Shaping::Distort => self.corners().map_or_else(Vec::new, Vec::from),
        }
    }

    fn pull_grip(&mut self, to: Spot) -> bool {
        let steps = |limit: f64| (limit * 100.).round() as i32;
        let nearest = (steps(self.limits[0])..=steps(self.limits[1])).filter_map(|percent| {
            let bend = Bend { amount: f64::from(percent) / 100., ..self.bend };
            Some((apart(self.grip_at(bend)?, to), bend))
        }).min_by(|(a, _), (b, _)| a.total_cmp(b));
        nearest.is_some_and(|(_, bend)| self.bend_to(bend))
    }
    fn place_corners(&mut self, corners: [Spot; 4]) -> bool {
        let (Some(inverse), Some(text)) = (self.to_canvas.inverse(), self.text()) else { return false };
        let later = text.maps_after_corners();
        let Some(room) = text.corners().map(|corners| corners.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |[x0, y0, x1, y1], [x, y]| [x0.min(*x), y0.min(*y), x1.max(*x), y1.max(*y)])) else { return false };
        let back = corners.map(|corner| later.iter().rev().try_fold(inverse.map(corner), |at, map| map.unmap(at, room)));
        let [Some(a), Some(b), Some(c), Some(d)] = back else { return false };
        let Ok(shown) = self.shown.distort_text(self.item, Some([a, b, c, d])) else { return false };
        self.shown = shown;
        true
    }

    fn finished(&self) -> VectorObject {
        let straight = matches!(self.text().and_then(TextItem::bend), Some(StepOp::Bend { bend: 0., hd: 0., vd: 0., .. }));
        if straight && let Ok(shown) = self.shown.bend_text(self.item, None) { shown } else { self.shown.clone() }
    }
}

pub(super) fn on_path(text: &TextItem) -> bool { matches!(text.state(), TextState::Editable { frame, .. } if frame.kind == FrameKind::Path) }

fn corners_on_guide(guide: Perspective, faces: &[PerspectiveFace], width: f32, corner: usize, now: [Spot; 4]) -> Option<[Spot; 4]> {
    let (anchor, end) = (canvas_point(now[(corner + 2) % 4]), canvas_point(now[corner]));
    let sheets = faces.iter().filter_map(|face| {
        let map = guide.face(*face, anchor, width)?;
        let (from, to) = Perspective::fit_face_rect(map, anchor, end, |end| (Point::default(), end))?;
        let mut on = [[0.; 2]; 4];
        for (out, at) in on.iter_mut().zip([from, Point { x: to.x, y: from.y }, to, Point { x: from.x, y: to.y }]) {
            let p = map.map(at)?;
            *out = [f64::from(p.x), f64::from(p.y)];
        }
        let turn = (on[1][0] - on[0][0]) * (on[2][1] - on[1][1]) - (on[1][1] - on[0][1]) * (on[2][0] - on[1][0]);
        if turn < 0. { on.swap(1, 3); }
        on.rotate_right((corner + 2) % 4);
        Some(on)
    });
    let off = |on: &[Spot; 4]| on.iter().zip(&now).map(|(a, b)| apart(*a, *b)).sum::<f64>();
    sheets.min_by(|a, b| off(a).total_cmp(&off(b)))
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(crate) fn text_bend_setting(&self) -> Option<ToolSetting> {
        let draft = self.text_shape.as_ref().filter(|draft| draft.shaping == Shaping::Bend)?;
        let [min, max] = draft.limits;
        Some(ToolSetting {
            preview: false,
            id: TEXT_BEND,
            label: self.localization().text(MessageId::TEXT_BEND),
            label_id: MessageId::TEXT_BEND,
            group_id: "",
            group: "".into(),
            numeric: NumericControl { min, max, soft_min: min, soft_max: max, digits: 0, resolution: 0.01, ..NumericControl::percent() },
            value: draft.bend.amount as f32,
            details: Default::default(),
        })
    }

    fn text_to_shape(&self, command: CommandId) -> Result<(OccurrenceHandle, ItemId), Option<MessageId>> {
        let (layer, item) = self.selected_text().ok_or(MessageId::COMMANDS_SELECT_A_TEXT)?;
        let document = self.engine.document();
        if document.is_locked(layer) { return Err(Some(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED)); }
        let text = document.scene().vector_layer(layer).and_then(|object| object.text_item(item)).ok_or(None)?;
        if command == CommandId::BendText && on_path(text) { return Err(Some(MessageId::TEXT_PATH_BENDS_IT)); }
        match text.state() {
            TextState::Editable { result: Some(result), .. } if result.playback.stamp.mode != ResultMode::SourcePixels || self.text_layout_ref().is_some() => Ok((layer, item)),
            TextState::Editable { .. } => Err(None),
            TextState::Settled { .. } => Err(Some(MessageId::TEXT_SHOWN_ONLY)),
        }
    }
    pub(super) fn text_shape_enabled(&self, command: CommandId) -> bool { self.text_to_shape(command).is_ok() }
    pub(super) fn text_shape_refusal(&self, command: CommandId) -> Option<MessageId> { self.text_to_shape(command).err().flatten() }

    pub(super) fn open_text_shape(&mut self, command: CommandId) -> Result<(), String> {
        self.require_document_idle()?;
        if self.text_shape.is_some() { return self.text_shape_action(if command == CommandId::BendText { TextShapeAction::Bend } else { TextShapeAction::Distort }); }
        let (layer, item) = self.text_to_shape(command).map_err(|reason| self.localization().text(reason.unwrap_or(MessageId::COMMANDS_SELECT_A_TEXT)).to_string())?;
        let _ = self.discard_trial_internal();
        let original = self.engine.document().scene().vector_layer(layer).ok_or("The vector layer was removed")?.clone();
        let text = original.text_item(item).ok_or("The text was removed")?;
        if let TextState::Editable { story, frame, result: Some(result) } = text.state() && result.playback.stamp.mode == ResultMode::SourcePixels {
            let words = TextChange { item, story: story.clone(), frame: frame.clone(), placement: text.placement, first_baseline: None };
            return self.queue_text_edits(layer, vec![words], TextEditMode::Shape(command), false).map(drop);
        }
        self.start_text_shape(command, layer, item, original)
    }

    pub(super) fn start_text_shape(&mut self, command: CommandId, layer: OccurrenceHandle, item: ItemId, original: VectorObject) -> Result<(), String> {
        if !matches!(self.text_to_shape(command), Ok(selected) if selected == (layer, item)) { return Ok(()); }
        let shaping = if command == CommandId::BendText { Shaping::Bend } else { Shaping::Distort };
        let document = self.engine.document();
        let text = original.text_item(item).ok_or("The text was removed")?;
        let outer = original.outer_placement(item).ok_or("The text has no place")?;
        let bend = match text.bend() { Some(StepOp::Bend { style, vertical, bend, .. }) => Bend { style: *style, down: *vertical, amount: *bend }, _ => Bend { style: 1, down: false, amount: 0. } };
        let mut draft = ShapeDraft {
            id: crate::next_dialog_id(),
            base: FilterTrialBase::capture(self),
            layer, item, shaping, bend,
            to_canvas: translation(document.scene().occurrence_offset64(layer)).compose(outer).compose(text.placement),
            room: original.text_room(item).ok_or("The words have no layout")?,
            shown: original.clone(),
            original,
            candidate: document.clone(),
            limits: [-1., 1.],
            grip: [0.; 2],
            perspective: operation::Operation::DEFAULT_PERSPECTIVE,
            grab: None,
            pinch: None,
        };
        draft.measure();
        if shaping == Shaping::Bend && draft.text().is_some_and(|text| text.bend().is_none()) { draft.bend_to(Bend { amount: OPENING_BEND, ..bend }); }
        self.text_shape = Some(Box::new(draft));
        self.show_text_shape();
        self.refresh_commands();
        let _ = self.invalidate_controls(control_offers::SurfaceMask::SETTINGS_BAR | control_offers::SurfaceMask::PHONE_RAILS);
        Ok(())
    }

    fn show_text_shape(&mut self) {
        let Some(draft) = &mut self.text_shape else { return };
        let Some(handle) = draft.candidate.scene().vector_handle(draft.layer) else { return };
        let Some(slot) = draft.candidate.artwork.vectors.get_mut(handle) else { return };
        *slot = draft.shown.clone();
        let (above, scene) = (draft.layer, draft.candidate.scene().snapshot());
        self.claim_scene_preview(ScenePreviewOwner::TextShape, above, scene);
        self.layer_interaction.changed = true;
    }

    pub(super) fn set_text_bend(&mut self, amount: f32) -> Result<(), String> {
        let setting = self.text_bend_setting().ok_or("Bend is not open")?;
        setting.numeric.validate(amount, &*setting.label).map_err(|reason| reason.message(&self.state.localization))?;
        let amount = f64::from((amount * 100.).round()) / 100.;
        if let Some(draft) = self.text_shape.as_mut() && draft.bend.amount != amount && draft.bend_to(Bend { amount, ..draft.bend }) { self.show_text_shape(); }
        Ok(())
    }

    pub(super) fn text_shape_action(&mut self, action: TextShapeAction) -> Result<(), String> {
        let draft = self.text_shape.as_mut().ok_or("Bend and Distort are not open")?;
        match action {
            TextShapeAction::Bend if draft.bends() => draft.shaping = Shaping::Bend,
            TextShapeAction::Bend => return Err(self.localization().text(MessageId::TEXT_PATH_BENDS_IT).to_string()),
            TextShapeAction::Distort => draft.shaping = Shaping::Distort,
            TextShapeAction::Style { style } if (1..=BEND_STYLES).contains(&style) => draft.restyle(style, draft.bend.down),
            TextShapeAction::Style { .. } => return Err("Unknown bend style".into()),
            TextShapeAction::Down { down } => draft.restyle(draft.bend.style, down),
            TextShapeAction::Reset => {
                draft.shown = match draft.shaping { Shaping::Bend => draft.shown.bend_text(draft.item, None)?, Shaping::Distort => draft.shown.distort_text(draft.item, None)? };
                if draft.shaping == Shaping::Bend { draft.bend.amount = 0.; draft.measure(); }
            }
            TextShapeAction::Cancel => { self.discard_text_shape(); return Ok(()); }
            TextShapeAction::Apply => return self.apply_text_shape(),
        }
        self.show_text_shape();
        self.refresh_commands();
        let _ = self.invalidate_controls(control_offers::SurfaceMask::SETTINGS_BAR | control_offers::SurfaceMask::PHONE_RAILS);
        Ok(())
    }
    fn apply_text_shape(&mut self) -> Result<(), String> {
        self.require_document_idle()?;
        if self.text_shape.is_none() { return Err("Bend and Distort are not open".into()); }
        self.defer_retire_controls_str(control_offers::RetireEnd::Finish, |s, e| s.holds_setting(e, TEXT_BEND))?;
        let (draft, _) = self.close_text_shape().ok_or("Bend and Distort are not open")?;
        let shaped = draft.finished();
        if shaped == draft.original { return Ok(()); }
        let edit = self.engine.document().vector_object_edit(draft.layer, shaped).map_err(error)?;
        self.layer_edit(edit)
    }

    pub(super) fn reconcile_text_shape(&mut self) -> u32 {
        if self.text_shape.as_ref().is_none_or(|draft| self.filter_trial.is_none() && draft.base.matches(self)) { return 0; }
        self.discard_text_shape()
    }
    pub(super) fn discard_text_shape(&mut self) -> u32 {
        if self.text_shape.is_none() { return 0; }
        let cancelled = self.retire_controls(control_offers::RetireEnd::Cancel, |s, e| s.holds_setting(e, TEXT_BEND)).map_or(0, |c| c.regions);
        cancelled | self.close_text_shape().map_or(0, |(_, regions)| regions)
    }
    fn close_text_shape(&mut self) -> Option<(ShapeDraft, u32)> {
        let draft = *self.text_shape.take()?;
        self.release_scene_preview(ScenePreviewOwner::TextShape);
        self.layer_interaction.changed = true;
        let regions = regions::DOCUMENT | regions::BRUSH | regions::COMMANDS
            | self.retire_settings_bar() | self.invalidate_controls(control_offers::SurfaceMask::PHONE_RAILS);
        self.refresh_commands();
        self.defer_publication(UiChange { regions, canvas_wake: true, ..Default::default() });
        Some((draft, regions))
    }

    pub(super) fn text_shape_guide(&self) -> Option<Perspective> {
        let guide = self.engine.document().working_rulers().find_map(|ruler| ruler.geometry.perspective());
        guide.filter(|guide| self.rulers.visible && guide.has_face() && !guide.fisheye_active())
    }
    pub(super) fn text_shape_handles(&self) -> Vec<[f32; 2]> {
        let to_logical = self.document_to_logical();
        self.text_shape.as_ref().map_or_else(Vec::new, |draft| draft.handles().into_iter().map(|at| to_logical(canvas_point(at))).collect())
    }
    fn text_shape_handle_at(&self, kind: PointerKind, position: [f32; 2]) -> Option<usize> {
        let at = position.map(|v| v / self.surface_scale());
        let far = |handle: &[f32; 2]| (handle[0] - at[0]).hypot(handle[1] - at[1]);
        self.text_shape_handles().into_iter().enumerate().filter(|(_, handle)| filter_handle_contains(*handle, at, kind))
            .min_by(|(_, a), (_, b)| far(a).total_cmp(&far(b))).map(|(index, _)| index)
    }
    pub(super) fn begin_text_shape_drag(&mut self, id: u64, kind: PointerKind, position: [f32; 2]) -> bool {
        let Some(index) = self.text_shape_handle_at(kind, position) else { return false };
        let pointer = self.pointer64(position);
        let Some(draft) = &mut self.text_shape else { return false };
        let at = draft.handles()[index];
        draft.grab = Some(Grab {
            id, kind, corner: (draft.shaping == Shaping::Distort).then_some(index), start: position,
            offset: [at[0] - pointer[0], at[1] - pointer[1]], moved: false, before: (draft.shown.clone(), draft.bend),
        });
        true
    }
    pub(super) fn text_distort_active(&self) -> bool { self.text_shape.as_ref().is_some_and(|d| d.shaping == Shaping::Distort) }
    pub(super) fn active_text_distort_box(&self) -> Option<(u32, [[f64; 2]; 4])> {
        self.text_shape.as_ref().filter(|d| d.shaping == Shaping::Distort).and_then(|d| Some((d.id, d.corners()?)))
    }
    pub(super) fn text_distort_pinch_begin(&mut self, id: u32) -> bool {
        let Some(d) = self.text_shape.as_mut().filter(|d| d.id == id && d.shaping == Shaping::Distort) else { return false };
        d.pinch = Some((d.shown.clone(), d.to_canvas));
        true
    }
    pub(super) fn text_distort_pinch_apply(&mut self, id: u32, sim: Affine64) -> Result<bool, String> {
        let Some(d) = self.text_shape.as_mut().filter(|d| d.id == id && d.shaping == Shaping::Distort) else { return Ok(false) };
        let Some((base, to_canvas)) = d.pinch.as_ref() else { return Ok(false) };
        let Some(pl) = base.text_item(d.item).map(|t| t.placement) else { return Ok(false) };
        let Some(inv) = to_canvas.inverse() else { return Ok(false) };
        let next = pl.compose(inv).compose(sim).compose(*to_canvas).canonical();
        let Ok(moved) = base.place_item(d.item, next) else { return Ok(false) };
        (d.shown, d.to_canvas) = (moved, sim.compose(*to_canvas));
        self.show_text_shape();
        Ok(true)
    }
    pub(super) fn text_distort_pinch_end(&mut self, id: u32, apply: bool) -> Result<bool, String> {
        let Some((base, to_canvas)) = self.text_shape.as_mut().filter(|d| d.id == id).and_then(|d| d.pinch.take()) else { return Ok(false) };
        if !apply && let Some(d) = self.text_shape.as_mut() { (d.shown, d.to_canvas) = (base, to_canvas); self.show_text_shape(); }
        Ok(true)
    }
    pub(super) fn text_shape_dragging(&self) -> bool { self.text_shape.as_ref().is_some_and(|draft| draft.grab.is_some()) }
    pub(super) fn text_shape_input(&mut self, id: u64, kind: PointerKind, phase: ContactPhase, position: [f32; 2]) -> Option<UiChange> {
        self.text_shape.as_ref()?.grab.as_ref().filter(|grab| grab.id == id && grab.kind == kind)?;
        match phase {
            ContactPhase::Down => return Some(self.changed(0, true)),
            ContactPhase::Move => self.drag_text_shape(position),
            ContactPhase::Up => {
                self.drag_text_shape(position);
                if let Some(draft) = &mut self.text_shape { draft.grab = None; }
                self.interaction.pointer = None;
            }
            ContactPhase::Cancel => {
                self.cancel_text_shape_drag();
                self.interaction.pointer = None;
            }
        }
        Some(self.changed(regions::SETTINGS_BAR, true))
    }
    pub(super) fn cancel_text_shape_drag(&mut self) -> bool {
        let Some(draft) = &mut self.text_shape else { return false };
        let Some(grab) = draft.grab.take() else { return false };
        (draft.shown, draft.bend) = grab.before;
        self.show_text_shape();
        true
    }
    fn drag_text_shape(&mut self, position: [f32; 2]) {
        let pointer = self.pointer64(position);
        let guide = self.text_shape_guide().filter(|_| self.rulers.snapping).map(|guide| {
            let faces = self.active_face(guide).map_or_else(|| PerspectiveFace::ALL.to_vec(), |face| vec![face]);
            (guide, faces, self.page_size().x)
        });
        let shift = self.interaction.modifiers.shift;
        let Some(draft) = &mut self.text_shape else { return };
        let Some(grab) = &mut draft.grab else { return };
        if !pointer.iter().all(|v| v.is_finite()) || (!grab.moved && position == grab.start) { return; }
        grab.moved = true;
        let to = [pointer[0] + grab.offset[0], pointer[1] + grab.offset[1]];
        let Some(corner) = grab.corner else {
            if draft.pull_grip(to) { self.show_text_shape(); }
            return;
        };
        let now = std::mem::replace(&mut draft.shown, grab.before.0.clone());
        let Some(before) = draft.corners() else { draft.shown = now; return };
        let mut pulled = before;
        pulled[corner] = to;
        let on_wall = guide.and_then(|(guide, faces, width)| corners_on_guide(guide, &faces, width, corner, pulled));
        if on_wall.is_none() && (draft.perspective || shift) { mirror(&mut pulled, before, corner, draft.to_canvas); }
        if draft.place_corners(on_wall.unwrap_or(pulled)) { self.show_text_shape(); } else { draft.shown = now; }
    }
    pub(super) fn toggle_text_perspective(&mut self) -> bool {
        let Some(draft) = self.text_shape.as_mut().filter(|draft| draft.shaping == Shaping::Distort) else { return false };
        draft.perspective = !draft.perspective;
        true
    }
    pub(super) fn text_perspective(&self) -> Option<bool> { self.text_shape.as_ref().filter(|draft| draft.shaping == Shaping::Distort).map(|draft| draft.perspective) }

    pub(super) fn append_text_shape_overlay(&self, segments: &mut Vec<CursorSegment>) {
        let Some(draft) = &self.text_shape else { return };
        let to_logical = self.document_to_logical();
        let outline = match draft.shaping {
            Shaping::Bend => draft.shown.text_outline(draft.item).map(|outline| outline.into_iter().map(|at| draft.to_canvas.map(at)).collect()),
            Shaping::Distort => draft.corners().map(Vec::from),
        };
        let points: Vec<[f32; 2]> = outline.unwrap_or_default().into_iter().map(|at| to_logical(canvas_point(at))).collect();
        let mut distance = 0.;
        for (from, to) in points.iter().zip(points.iter().cycle().skip(1)) {
            segments.push(CursorSegment { from: *from, to: *to, distance, marker: 0., scale: 1. });
            distance += (to[0] - from[0]).hypot(to[1] - from[1]);
        }
        for handle in self.text_shape_handles() { append_handle_marker(segments, handle, draft.shaping == Shaping::Bend); }
    }
}

fn mirror(pulled: &mut [Spot; 4], before: [Spot; 4], corner: usize, to_canvas: Affine64) {
    let Some(inverse) = to_canvas.inverse() else { return };
    let (from, to) = (inverse.map(before[corner]), inverse.map(pulled[corner]));
    let [along, down] = [to[0] - from[0], to[1] - from[1]];
    let level = along.abs() >= down.abs();
    let (neighbour, by) = if level { ([1, 0, 3, 2][corner], [along, 0.]) } else { ([3, 2, 1, 0][corner], [0., down]) };
    let other = inverse.map(before[neighbour]);
    pulled[corner] = to_canvas.map([from[0] + by[0], from[1] + by[1]]);
    pulled[neighbour] = to_canvas.map([other[0] - by[0], other[1] - by[1]]);
}
