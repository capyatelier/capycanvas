use super::*;
use super::operation::Snapping;
use layer_core::{Edit, ImageInterpolation, Point, Rect};
use layer_core::authored::{Affine64, ImageObjectHandle, OccurrenceHandle, SourceTarget};
use layer_engine::{PenEvent, PenPhase};
use layer_render::CursorSegment;
use std::collections::BTreeSet;

type InsertedObjects = (Edit, Vec<ImageObjectHandle>, Vec<(SourceTarget, layer_core::RasterOperation)>);


pub fn object_token(handle: ImageObjectHandle) -> u64 { handle.wire_id() }
pub fn object_handle(token: u64) -> Result<ImageObjectHandle, String> {
    ImageObjectHandle::from_wire_id(token).ok_or_else(|| "Invalid image identity".into())
}

use super::transform_frame::{Frame, FrameHandle as ObjectHandle, about, translation};

struct Gesture {
    handle: ObjectHandle,
    nudge: Option<String>,
    press: [f64; 2],
    setup: Option<(Edit, Edit)>,
    copy: bool,
    start: Vec<(ImageObjectHandle, Affine64)>,
    frame: Frame,
    delta: Affine64,
    snapping: Option<(Snapping, [f64; 2])>,
    moved: bool,
    pivot: bool,
}

#[derive(Clone)]
struct PlacementStep { affines: Vec<Affine64>, frame: Option<Frame>, pivot: Option<[f64; 2]> }
struct Placement { insert: Edit, inverse: Edit, objects: Vec<ImageObjectHandle>, previous: LayerCanvasTool, steps: super::transform_steps::Steps<PlacementStep> }

#[derive(Default)]
pub(super) struct ObjectEditing {
    gesture: Option<Gesture>,
    placement: Option<Placement>,
    frame: Option<(BTreeSet<ImageObjectHandle>, u64, Frame)>,
    session: Option<(OccurrenceHandle, Vec<(ImageObjectHandle, Affine64)>)>,
    last: Option<(u64, u64, Affine64)>,
    pub layer_move: bool,
    pub changed: bool,
}
impl ObjectEditing {
    pub fn dragging(&self) -> bool { self.gesture.as_ref().is_some_and(|gesture| gesture.nudge.is_none()) }
    pub(super) fn working_on_object(&self) -> bool {
        self.gesture.as_ref().is_some_and(|g| g.nudge.is_none() && match g.handle {
            ObjectHandle::Scale(_) | ObjectHandle::Rotate => true, ObjectHandle::Pivot => g.pivot, ObjectHandle::Move => g.moved,
        })
    }
    pub fn nudging(&self) -> bool { self.gesture.as_ref().is_some_and(|gesture| gesture.nudge.is_some()) }
    pub fn busy(&self) -> bool { self.gesture.is_some() }
    pub fn placing(&self) -> bool { self.placement.is_some() }
    pub(super) fn placement_inverse(&self) -> Option<&Edit> { self.placement.as_ref().map(|p| &p.inverse) }
    pub fn placement_step_state(&self) -> (bool, bool, bool) {
        self.placement.as_ref().map_or((false, false, false), |p| p.steps.state(|_| false))
    }
    pub fn snapping(&self) -> Option<&(Snapping, [f64; 2])> { self.gesture.as_ref().and_then(|gesture| gesture.snapping.as_ref()) }
}

fn rect(bounds: [[f64; 2]; 2], origin: [f64; 2]) -> Rect {
    let point = |p: [f64; 2]| Point { x: (p[0] - origin[0]) as f32, y: (p[1] - origin[1]) as f32 };
    Rect { min: point(bounds[0]), max: point(bounds[1]) }
}
pub(super) fn original_size(affine: Affine64, extent: [u32; 2]) -> Affine64 {
    let [a, b, c, d, _, _] = affine.0;
    let sign = if a * d - b * c < 0. { -1. } else { 1. };
    let column = [a + sign * d, b - sign * c];
    let length = column[0].hypot(column[1]);
    let [cos, sin] = if length > 0. { column.map(|v| v / length) } else { [1., 0.] };
    let half = extent.map(|v| f64::from(v) * 0.5);
    let centre = affine.map(half);
    let linear = [cos, sin, -sign * sin, sign * cos];
    Affine64([linear[0], linear[1], linear[2], linear[3],
        centre[0] - (linear[0] * half[0] + linear[2] * half[1]), centre[1] - (linear[1] * half[0] + linear[3] * half[1])])
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn object_placement_layer(&self) -> Option<OccurrenceHandle> {
        self.objects.placement.as_ref().and_then(|placement| placement.objects.first())
            .and_then(|object| self.engine.document().scene().object_owner(*object))
    }
    pub(super) fn object_target(&self) -> Option<OccurrenceHandle> {
        self.object_target_for(self.finger_object_tool())
    }
    pub(super) fn object_target_for(&self, tool: LayerCanvasTool) -> Option<OccurrenceHandle> {
        let doc = self.engine.document();
        let layer = doc.working.occurrence?;
        (self.object_selection_enabled(tool) && doc.scene().object_layer(layer).is_some()).then_some(layer)
    }
    fn object_selection_enabled(&self, tool: LayerCanvasTool) -> bool {
        let doc = self.engine.document();
        let finger_image = self.finger.object.as_ref().map(|h| h.kind == super::finger_input::FingerObjectKind::Image);
        if finger_image == Some(false) { return false; }
        (doc.working.selection.is_none() || finger_image == Some(true))
            && doc.working.layer_selection.iter().all(|h| doc.scene().object_layer(*h).is_some())
            && self.selection_masks.target().is_none()
            && !matches!(doc.working.target, Some(SourceTarget::Coverage(_)))
            && !self.objects.layer_move
            && tool.selection_tool().is_none()
            && !matches!(tool, LayerCanvasTool::Crop | LayerCanvasTool::RefineEdge | LayerCanvasTool::Ruler { .. })
    }
    pub(super) fn object_picking_enabled(&self) -> bool {
        let tool = self.finger_object_tool();
        matches!(tool, LayerCanvasTool::Move | LayerCanvasTool::Transform)
            && self.object_selection_enabled(tool)
            && self.engine.document().working.occurrence.is_none_or(|layer| self.engine.document().scene().object_layer(layer).is_some())
    }
    pub(super) fn selected_objects(&self) -> BTreeSet<ImageObjectHandle> { self.engine.document().selected_objects() }
    fn object_selection_edit(&self, layer: OccurrenceHandle, objects: BTreeSet<ImageObjectHandle>) -> Edit {
        let mut working = self.engine.document().working.clone();
        working.layer_selection = objects.iter().filter_map(|h| self.engine.document().scene().object_owner(*h)).collect();
        working.occurrence = working.layer_selection.contains(&layer).then_some(layer).or_else(|| working.layer_selection.first().copied());
        working.layer_anchor = working.occurrence;
        working.target = None;
        working.inspect_mask = None;
        working.vector_items = None;
        Edit::Working(working)
    }
    pub(super) fn select_objects(&mut self, layer: OccurrenceHandle, objects: BTreeSet<ImageObjectHandle>) -> Result<(), String> {
        let doc = self.engine.document();
        if doc.working.occurrence == Some(layer) && doc.selected_objects() == objects && doc.working.target.is_none() && doc.working.inspect_mask.is_none() { return Ok(()); }
        self.layer_edit(self.object_selection_edit(layer, objects))?;
        self.objects.changed = true;
        Ok(())
    }
    fn session_frame(&self) -> Option<Frame> {
        if let Some(gesture) = &self.objects.gesture { return Some(gesture.frame.moved(gesture.delta)); }
        let doc = self.engine.document();
        let objects = &doc.selected_objects();
        if let Some((selected, revision, frame)) = &self.objects.frame && selected == objects && *revision == doc.revision { return Some(*frame); }
        let unit = if let [object] = objects.iter().copied().collect::<Vec<_>>()[..] {
            let [w, h] = doc.scene().object(object)?.image.extent.map(f64::from);
            doc.object_document_affine(object)?.compose(Affine64([w, 0., 0., h, 0., 0.]))
        } else {
            let [min, max] = doc.object_document_bounds(objects.iter().copied())?;
            Affine64([max[0] - min[0], 0., 0., max[1] - min[1], min[0], min[1]])
        };
        unit.inverse()?;
        Some(Frame { unit, pivot: unit.map([0.5, 0.5]), corners: None })
    }
    fn selected_frame(&self) -> Option<Frame> {
        self.session_frame().filter(|_| !self.selected_objects().is_empty())
    }
    pub(super) fn object_frame_bounds(&self) -> Option<[f32; 4]> {
        let [min, max] = self.selected_frame()?.unit.bounds([1, 1]);
        Some([min[0], min[1], max[0], max[1]].map(|v| v as f32))
    }
    pub(super) fn object_handle_points(&self) -> Vec<[f32; 2]> {
        let map = self.document_to_logical();
        self.selected_frame().map_or_else(Vec::new, |frame| frame.handles(f64::from(self.ruler_unit())).into_iter()
            .map(|(_, [x, y])| map(Point { x: x as f32, y: y as f32 })).collect())
    }
    pub(super) fn object_hit(&self, point: [f64; 2], tool: layer_engine::ToolKind) -> Option<ObjectHandle> {
        let frame = self.session_frame()?;
        frame.hit(point, f64::from(self.ruler_unit()), self.handle_reach(tool))
            .or_else(|| self.selected_objects().iter().any(|h| self.engine.document().object_contains(*h, point)).then_some(ObjectHandle::Move))
    }
    pub(super) fn pointer64(&self, surface: [f32; 2]) -> [f64; 2] {
        self.state.camera.surface_to_document64(surface.map(f64::from))
    }
    pub(super) fn hash_object_hits(&self, h: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        let bits = |f: Frame| (f.unit.0.map(f64::to_bits), f.pivot.map(f64::to_bits));
        (self.objects.layer_move, self.objects.gesture.as_ref().map(|g| bits(g.frame.moved(g.delta))),
            self.objects.frame.as_ref().map(|(_, r, f)| (*r, bits(*f)))).hash(h);
    }

    pub(super) fn object_hit_snapshot(&self) -> Option<super::canvas_hits::ObjectHit> {
        let tool = self.finger_object_tool();
        let transform_pick = tool == LayerCanvasTool::Transform && self.object_picking_enabled();
        let move_pick = tool == LayerCanvasTool::Move && (self.object_picking_enabled() || self.object_move_picks_on_down(layer_engine::ToolKind::Finger));
        if !transform_pick && !move_pick { return None; }
        let (doc, frame) = (self.engine.document(), self.object_target().and_then(|_| self.session_frame()));
        let mut handles: BTreeSet<_> = if frame.is_some() { self.selected_objects() } else { BTreeSet::new() };
        if self.finger.object.is_none() {
            if transform_pick || self.object_picks_all_layers() {
                handles.extend(doc.scene().order().iter().copied().filter(|&l| doc.layer_is_visible(l) && !doc.is_locked(l)).filter_map(|l| doc.scene().object_handle(l)));
            } else if let Some(layer) = doc.working.occurrence.filter(|&l| doc.layer_is_visible(l) && !doc.is_locked(l))
                && let Some(h) = doc.scene().object_handle(layer)
            {
                handles.insert(h);
            }
        }
        let boxes: Vec<_> = handles.into_iter().filter_map(|h| Some((doc.object_document_affine(h)?.inverse()?, doc.scene().object(h)?.image.extent.map(f64::from)))).collect();
        (frame.is_some() || !boxes.is_empty()).then_some((frame, f64::from(self.ruler_unit()), self.handle_reach(layer_engine::ToolKind::Finger), boxes))
    }

    #[cfg(test)]
    pub(super) fn object_touch_target(&self, position: [f32; 2]) -> bool {
        self.object_hit_snapshot().is_some_and(|hit| super::canvas_hits::object_hit_contains(&hit, self.pointer64(position)))
    }
    pub(super) fn object_pen(&mut self, event: PenEvent) -> Result<bool, String> {
        if self.objects.gesture.as_ref().is_some_and(|gesture| gesture.nudge.is_some()) { self.finish_object_gesture(true)?; }
        if self.objects.gesture.is_none() {
            if event.phase == PenPhase::Cancel && self.objects.placing() { return Ok(true); }
            if event.phase != PenPhase::Down || !self.object_picking_enabled() { return Ok(false); }
        }
        let point = self.pointer64([event.surface_position.x, event.surface_position.y]);
        if event.phase != PenPhase::Cancel && !point.iter().all(|v| v.is_finite()) { return Err("Invalid canvas point".into()); }
        match event.phase {
            PenPhase::Down => self.begin_object_gesture(point, event.tool, None)?,
            PenPhase::Move => self.update_object_gesture(point)?,
            PenPhase::Up => { self.update_object_gesture(point)?; self.finish_object_gesture(true)?; }
            PenPhase::Cancel => { self.finish_object_gesture(false)?; }
            PenPhase::Hover => (),
        }
        self.layer_interaction.changed = true;
        Ok(true)
    }
    fn selected_object_position_lock(&self) -> Option<(layer_core::LayerLock, OccurrenceHandle)> {
        let doc = self.engine.document();
        doc.selected_objects().into_iter().filter_map(|h| doc.scene().object_owner(h)).find_map(|owner| doc.position_lock_holder(owner))
    }
    pub(super) fn begin_object_gesture(&mut self, point: [f64; 2], tool: layer_engine::ToolKind, explicit: Option<(OccurrenceHandle, ImageObjectHandle)>) -> Result<(), String> {
        self.require_document_idle_except_placement()?;
        let modifiers = self.interaction.modifiers;
        let picked = explicit.or_else(|| {
            if self.finger_object_tool() == LayerCanvasTool::Transform {
                self.engine.document().pick_image_object(point)
            } else if let Some(super::vector_moves::CanvasObjectPick::Image { layer, object }) = self.pick_canvas_object(point, 0.0, self.object_picks_all_layers()) {
                Some((layer, object))
            } else {
                None
            }
        });
        let doc = self.engine.document();
        let active_opt = doc.working.occurrence;
        let Some(active) = active_opt.or_else(|| picked.map(|(layer, _)| layer)) else { return Ok(()); };
        let selected = doc.selected_objects();
        let hit = self.object_hit(point, tool);
        let (handle, layer, objects) = match hit {
            _ if self.objects.placing() => (hit.unwrap_or(ObjectHandle::Pivot), active, selected.clone()),
            Some(handle) if handle != ObjectHandle::Move || !modifiers.shift => (handle, active, selected.clone()),
            _ if modifiers.shift => match picked {
                Some((layer, object)) => {
                    let mut objects = selected.clone();
                    if !objects.remove(&object) { objects.insert(object); }
                    (ObjectHandle::Pivot, layer, objects)
                }
                None => (ObjectHandle::Pivot, active, selected.clone()),
            },
            _ => match picked {
                Some((layer, object)) if active_opt == Some(layer) && selected.contains(&object) => (ObjectHandle::Move, layer, selected.clone()),
                Some((layer, object)) => (ObjectHandle::Move, layer, BTreeSet::from([object])),
                None => (ObjectHandle::Pivot, active, BTreeSet::new()),
            },
        };
        let setup = if active_opt != Some(layer) || objects != selected || doc.working.target.is_some() || doc.working.inspect_mask.is_some() {
            let edit = self.object_selection_edit(layer, objects.clone());
            let inverse = self.engine.document().clone().apply(edit.clone()).map_err(error)?;
            self.engine.preview_edit(edit.clone()).map_err(error)?;
            Some((edit, inverse))
        } else { None };
        let frame = self.session_frame();
        if objects.is_empty() || frame.is_none() || handle == ObjectHandle::Pivot {
            let pivot = hit == Some(ObjectHandle::Pivot) && setup.is_none() && frame.is_some();
            self.objects.gesture = Some(Gesture { handle: ObjectHandle::Pivot, nudge: None, press: point, setup, copy: false,
                start: Vec::new(), frame: frame.unwrap_or(Frame { unit: Affine64::default(), pivot: point, corners: None }), delta: Affine64::default(), snapping: None, moved: false, pivot });
            self.layer_interaction.changed = true;
            return Ok(());
        }
        let doc = self.engine.document();
        let start = objects.iter().map(|h| Ok((*h, doc.scene().object(*h).ok_or("Unknown image")?.affine))).collect::<Result<Vec<_>, String>>()?;
        let snapping = (handle == ObjectHandle::Move).then(|| self.object_snapping(point.map(f64::round))).flatten();
        let copy = handle == ObjectHandle::Move && self.move_leaves_copy() && !self.objects.placing();
        self.objects.gesture = Some(Gesture { handle, nudge: None, press: point, setup, copy, start,
            frame: frame.unwrap(), delta: Affine64::default(), snapping, moved: false, pivot: false });
        self.layer_interaction.changed = true;
        Ok(())
    }
    fn gesture_delta(&mut self, point: [f64; 2]) -> Option<Affine64> {
        let modifiers = self.interaction.modifiers;
        let aspect = self.operation.aspect;
        let units = self.ruler_unit();
        let gesture = self.objects.gesture.as_mut()?;
        let frame = gesture.frame;
        Some(match gesture.handle {
            ObjectHandle::Move => {
                let mut delta = [point[0] - gesture.press[0], point[1] - gesture.press[1]];
                if modifiers.shift { if delta[0].abs() >= delta[1].abs() { delta[1] = 0. } else { delta[0] = 0. } }
                if let Some((snapping, origin)) = &mut gesture.snapping {
                    let bounds = frame.moved(translation(delta)).unit.bounds([1, 1]);
                    let direction = modifiers.shift.then(|| if delta[0] != 0. { Point { x: 1., y: 0. } } else { Point { x: 0., y: 1. } });
                    let press = Point { x: (gesture.press[0] - origin[0]) as f32, y: (gesture.press[1] - origin[1]) as f32 };
                    let correction = snapping.correction(rect(bounds, *origin), press, direction, None, units);
                    delta = [delta[0] + f64::from(correction.x), delta[1] + f64::from(correction.y)];
                    snapping.retain_guides(rect(frame.moved(translation(delta)).unit.bounds([1, 1]), *origin), units);
                }
                translation(delta)
            }
            handle => return frame.delta(handle, gesture.press, point, modifiers, aspect, super::transform_frame::FrameTurn { start: frame.unit.0[1].atan2(frame.unit.0[0]), unit: f64::from(units) }),
        })
    }
    fn move_objects(&mut self, delta: Affine64) -> Result<(), String> {
        let gesture = self.objects.gesture.as_ref().ok_or("Move an image first")?;
        if !gesture.moved {
            if gesture.copy {
                let doc = self.engine.document();
                let selected: Vec<_> = gesture.start.iter().filter_map(|(h, _)| doc.scene().object_owner(*h)).collect();
                let context = self.engine.evaluation_context(&doc.artwork);
                let (duplicate, copies) = doc.duplicate_layers_edit(&selected, &context).map_err(error)?;
                let mut candidate = doc.clone();
                candidate.apply(duplicate.clone()).map_err(error)?;
                let objects = copies.iter().filter_map(|h| candidate.scene().object_handle(*h)).collect::<Vec<_>>();
                let mut working = candidate.working.clone();
                working.occurrence = copies.first().copied();
                working.layer_anchor = working.occurrence;
                working.layer_selection = copies.into_iter().collect();
                working.target = None;
                working.inspect_mask = None;
                let duplicate = Edit::Batch(vec![duplicate, Edit::Working(working)]);
                let inverse = self.engine.document().clone().apply(duplicate.clone()).map_err(error)?;
                self.engine.preview_edit(duplicate.clone()).map_err(error)?;
                let gesture = self.objects.gesture.as_mut().unwrap();
                gesture.setup = Some(match gesture.setup.take() {
                    Some((forward, backward)) => (Edit::Batch(vec![forward, duplicate]), Edit::Batch(vec![inverse, backward])),
                    None => (duplicate, inverse),
                });
                gesture.start = objects.into_iter().map(|h| (h, self.engine.document().scene().object(h).unwrap().affine)).collect();
            }
            let objects: Vec<_> = self.objects.gesture.as_ref().unwrap().start.iter().map(|(h, _)| *h).collect();
            self.start_object_motion(&objects)?;
            self.objects.gesture.as_mut().unwrap().moved = true;
        }
        if self.preview_object_motion(delta).is_ok() { self.objects.gesture.as_mut().unwrap().delta = delta; }
        Ok(())
    }
    fn update_object_gesture(&mut self, point: [f64; 2]) -> Result<(), String> {
        let Some(gesture) = &self.objects.gesture else { return Ok(()); };
        if gesture.handle == ObjectHandle::Pivot {
            if gesture.pivot { self.objects.gesture.as_mut().unwrap().frame.pivot = point; }
            return Ok(());
        }
        let moved = gesture.moved;
        let past_threshold = (point[0] - gesture.press[0]).hypot(point[1] - gesture.press[1]) > self.vector_drag_threshold();
        if !moved && !self.objects.placing() && let Some((lock, holder)) = self.selected_object_position_lock() {
            if !past_threshold { return Ok(()); }
            self.finish_object_gesture(false)?;
            return Err(super::notices::lock_holder_text(self.engine.document(), lock, holder, MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED, self.localization()).to_string());
        }
        let Some(delta) = self.gesture_delta(point) else { return Ok(()); };
        if !moved && delta == Affine64::default() { return Ok(()); }
        self.move_objects(delta)
    }
    pub(super) fn finish_object_gesture(&mut self, apply: bool) -> Result<bool, String> {
        let Some(gesture) = self.objects.gesture.take() else { return Ok(false); };
        self.objects.changed = true;
        let changed = gesture.moved && gesture.delta != Affine64::default();
        let commit = if apply && changed { Some(self.object_motion_edit(gesture.delta)?) } else { None };
        if gesture.moved {
            let cancelled = self.cancel_object_motion()?;
            self.defer_publication(cancelled);
        }
        if self.objects.placing() {
            if let Some(commit) = commit {
                self.engine.preview_edit(commit).map_err(error)?;
                let doc = self.engine.document();
                self.objects.frame = Some((doc.selected_objects(), doc.revision, gesture.frame.moved(gesture.delta)));
            } else if apply && gesture.pivot {
                let doc = self.engine.document();
                self.objects.frame = Some((doc.selected_objects(), doc.revision, gesture.frame));
            }
            if (apply && self.settle_open_step() != 0) || self.refresh_commands() {
                self.defer_publication(UiChange { regions: regions::COMMANDS, ..Default::default() });
            }
            return Ok(true);
        }
        if let Some((_, inverse)) = &gesture.setup { self.engine.preview_edit(inverse.clone()).map_err(error)?; }
        if !apply { return Ok(true); }
        let edits: Vec<_> = gesture.setup.map(|(forward, _)| forward).into_iter().chain(commit).collect();
        if edits.is_empty() {
            if gesture.pivot {
                let objects = self.selected_objects();
                self.objects.frame = Some((objects, self.engine.document().revision, gesture.frame));
            }
            return Ok(true);
        }
        let frame = gesture.frame.moved(gesture.delta);
        self.layer_edit(Edit::Batch(edits))?;
        if changed {
            self.remember_transform(gesture.delta);
            let doc = self.engine.document();
            self.objects.frame = Some((doc.selected_objects(), doc.revision, frame));
        }
        self.refresh_document();
        self.refresh_commands();
        Ok(true)
    }
    pub(super) fn active_image_box(&self) -> Option<(bool, BTreeSet<ImageObjectHandle>, [[f64; 2]; 4])> {
        if self.object_target().is_none() || !matches!(self.finger_object_tool(), LayerCanvasTool::Move | LayerCanvasTool::Transform) {
            return None;
        }
        let placing = self.objects.placing();
        if !placing && self.selected_object_position_lock().is_some() { return None; }
        let objects = self.selected_objects();
        if objects.is_empty() { return None; }
        Some((placing, objects, self.session_frame()?.corners()))
    }
    pub(super) fn image_body_offset(&self, objects: &BTreeSet<ImageObjectHandle>) -> Option<[f64; 2]> {
        let g = self.objects.gesture.as_ref().filter(|g| g.nudge.is_none() && g.handle == ObjectHandle::Move && g.moved && !g.copy)?;
        (g.start.len() == objects.len() && g.start.iter().all(|(h, _)| objects.contains(h))).then_some([g.delta.0[4], g.delta.0[5]])
    }
    pub(super) fn image_scale_limits(&self) -> Option<[f64; 2]> {
        Some([self.session_frame()?.min_uniform_scale(), 1e6])
    }
    pub(super) fn image_pinch_begin(&mut self, placing: bool, objects: &BTreeSet<ImageObjectHandle>, join_move: bool) -> bool {
        if self.objects.placing() != placing { return false; }
        if !placing && self.selected_object_position_lock().is_some() { return false; }
        if self.objects.gesture.as_ref().is_some_and(|g| g.nudge.is_some()) {
            let _ = self.finish_object_gesture(true);
        }
        if join_move {
            let Some(origin) = self.objects.gesture.as_ref()
                .filter(|g| g.nudge.is_none() && g.handle == ObjectHandle::Move && g.moved && !g.copy
                    && g.start.len() == objects.len() && g.start.iter().all(|(h, _)| objects.contains(h)))
                .map(|g| g.frame.unit.map([0.5, 0.5]).map(f64::round))
            else { return false; };
            let snapping = self.object_snapping(origin);
            if let Some(g) = self.objects.gesture.as_mut() && g.snapping.is_none() {
                g.snapping = snapping;
            }
            return true;
        }
        if self.objects.gesture.is_some() || self.selected_objects() != *objects { return false; }
        if self.require_document_idle_except_placement().is_err() { return false; }
        let Some(frame) = self.session_frame() else { return false; };
        let doc = self.engine.document();
        let Ok(start) = objects.iter().map(|h| Ok((*h, doc.scene().object(*h).ok_or("Unknown image")?.affine))).collect::<Result<Vec<_>, String>>() else { return false; };
        let press = frame.unit.map([0.5, 0.5]);
        let snapping = self.object_snapping(press.map(f64::round));
        self.objects.gesture = Some(Gesture { handle: ObjectHandle::Move, nudge: None, press, setup: None, copy: false, start,
            frame, delta: Affine64::default(), snapping, moved: false, pivot: false });
        self.layer_interaction.changed = true;
        true
    }
    pub(super) fn image_pinch_apply(&mut self, sim: Affine64) -> Result<bool, String> {
        let units = self.ruler_unit();
        let Some(gesture) = self.objects.gesture.as_mut() else { return Ok(false); };
        let mut delta = sim;
        if let Some((snapping, origin)) = &mut gesture.snapping {
            let bounds = gesture.frame.moved(delta).unit.bounds([1, 1]);
            let press = Point { x: (gesture.press[0] - origin[0]) as f32, y: (gesture.press[1] - origin[1]) as f32 };
            let correction = snapping.correction(rect(bounds, *origin), press, None, None, units);
            if correction != Point::default() {
                delta = translation([f64::from(correction.x), f64::from(correction.y)]).compose(delta);
            }
            snapping.retain_guides(rect(gesture.frame.moved(delta).unit.bounds([1, 1]), *origin), units);
        }
        if !gesture.moved && delta == Affine64::default() { return Ok(true); }
        self.move_objects(delta)?;
        let accepted = self.objects.gesture.as_ref().is_some_and(|g| g.delta == delta);
        if accepted { self.objects.changed = true; }
        Ok(accepted)
    }
    pub(super) fn object_snap_targets(&self) -> Vec<(Option<OccurrenceHandle>, [[f64; 2]; 2])> {
        let canvas = self.engine.document().composition().size.map(f64::from);
        let wide = |r: Rect| [[f64::from(r.min.x), f64::from(r.min.y)], [f64::from(r.max.x), f64::from(r.max.y)]];
        std::iter::once((None, [[0.; 2], canvas])).chain(self.measured_snap_bounds().into_iter()
            .map(|(h, bounds)| (Some(h), self.object_layer_bounds64(h).unwrap_or_else(|| wide(bounds))))).collect()
    }
    fn object_snapping(&self, origin: [f64; 2]) -> Option<(Snapping, [f64; 2])> {
        if !self.operation.snapping { return None; }
        let targets = self.object_snap_targets().into_iter().map(|(h, b)| (h, rect(b, origin))).collect();
        let shift = Point { x: -origin[0] as f32, y: -origin[1] as f32 };
        let rulers = self.snapping_rulers().map(|ruler| layer_core::Ruler { geometry: ruler.geometry.translated(shift), ..ruler }).collect();
        Some((Snapping::new(targets, rulers), origin))
    }
    pub(super) fn object_layer_bounds64(&self, layer: OccurrenceHandle) -> Option<[[f64; 2]; 2]> {
        let doc = self.engine.document();
        doc.object_document_bounds([doc.scene().object_handle(layer)?])
    }
    pub(super) fn object_layer_bounds(&self, layer: OccurrenceHandle) -> Option<Rect> {
        self.object_layer_bounds64(layer).map(|bounds| rect(bounds, [0.; 2]))
    }
    pub(super) fn object_nudge(&mut self, key: &str, pressed: bool, allowed: bool, modifiers: Modifiers) -> Result<bool, String> {
        let held = self.objects.gesture.as_ref().and_then(|g| g.nudge.clone());
        if !pressed { return if held.as_deref() == Some(key) { self.finish_object_gesture(true) } else { Ok(false) }; }
        if allowed && key == "escape" && held.is_some() { return self.finish_object_gesture(false); }
        let step = if modifiers.shift { 10. } else { 1. };
        let offset = match key { "arrowleft" => [-step, 0.], "arrowright" => [step, 0.], "arrowup" => [0., -step], "arrowdown" => [0., step], _ => return Ok(false) };
        if !allowed || modifiers.command || modifiers.alt || self.objects.dragging() || self.object_target().is_none() || self.selected_objects().is_empty() { return Ok(false); }
        if !self.objects.placing() && let Some((lock, holder)) = self.selected_object_position_lock() {
            self.notify_lock_refusal(lock, holder, MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED);
            return Ok(true);
        }
        if held.as_deref().is_some_and(|held| held != key) { self.finish_object_gesture(true)?; }
        if self.objects.gesture.is_none() {
            self.require_document_idle_except_placement()?;
            let doc = self.engine.document();
            let start = doc.selected_objects().iter().map(|h| Ok((*h, doc.scene().object(*h).ok_or("Unknown image")?.affine))).collect::<Result<Vec<_>, String>>()?;
            let frame = self.session_frame().ok_or("Select images first")?;
            self.objects.gesture = Some(Gesture { handle: ObjectHandle::Move, nudge: Some(key.into()), press: [0.; 2], setup: None, copy: false, start,
                frame, delta: Affine64::default(), snapping: None, moved: false, pivot: false });
        }
        let delta = translation(offset).compose(self.objects.gesture.as_ref().unwrap().delta);
        self.move_objects(delta)?;
        Ok(true)
    }
    pub(super) fn cancel_object_interaction(&mut self) -> Result<bool, String> {
        if self.finish_object_gesture(false)? { return Ok(true); }
        if self.objects.placing() { self.finish_object_placement(false)?; return Ok(true); }
        Ok(false)
    }
    pub(super) fn clear_object_selection(&mut self) -> Result<bool, String> {
        let Some(layer) = self.object_target().filter(|_| !self.selected_objects().is_empty()) else { return Ok(false); };
        self.select_objects(layer, BTreeSet::new())?;
        Ok(true)
    }
    fn transform_selected(&mut self, delta: Affine64) -> Result<(), String> {
        self.object_target().ok_or("Select images first")?;
        let objects: Vec<_> = self.selected_objects().iter().copied().collect();
        let frame = self.session_frame().map(|frame| frame.moved(delta));
        let begun = self.begin_object_motion(&objects)?;
        self.defer_publication(begun);
        let edit = self.preview_object_motion(delta).and_then(|_| self.object_motion_edit(delta));
        let cancelled = self.cancel_object_motion()?;
        self.defer_publication(cancelled);
        let edit = edit?;
        if self.objects.placing() { self.engine.preview_edit(edit).map_err(error)?; } else { self.layer_edit(edit)?; self.remember_transform(delta); }
        let doc = self.engine.document();
        self.objects.frame = frame.map(|frame| (doc.selected_objects(), doc.revision, frame));
        self.objects.changed = true;
        Ok(())
    }
    fn object_original_size(&mut self) -> Result<(), String> {
        let doc = self.engine.document();
        self.object_target().ok_or("Select images first")?;
        let affines: Vec<_> = doc.selected_objects().iter().map(|h| {
            let object = doc.scene().object(*h).ok_or("Unknown image")?;
            let affine = original_size(object.affine, object.image.extent);
            self.engine.backend().preflight_image_object_affine(doc.scene(), *h, affine, self.engine.view()).map_err(error)?;
            Ok((*h, affine))
        }).collect::<Result<_, String>>()?;
        let edit = doc.set_image_object_affines_edit(&affines).map_err(error)?;
        if self.objects.placing() { self.engine.preview_edit(edit).map_err(error)?; } else { self.layer_edit(edit)?; }
        self.objects.frame = None;
        Ok(())
    }
    pub(super) fn object_command_enabled(&self, id: CommandId) -> Option<bool> {
        self.object_target()?;
        let doc = self.engine.document();
        let idle = self.require_document_idle_except_placement().is_ok();
        let selected = !doc.selected_objects().is_empty();
        let editable = doc.selected_objects().iter().all(|h| doc.scene().object_owner(*h).is_some_and(|owner| doc.objects_editable(owner)));
        let movable = doc.selected_objects().iter().all(|h| doc.scene().object_owner(*h).is_some_and(|owner| doc.objects_movable(owner)));
        Some(match id {
            CommandId::TransformBicubic | CommandId::TransformLanczos
            | CommandId::TransformDistort | CommandId::TransformWarp | CommandId::TransformPerspective => false,
            CommandId::TransformAgain => idle && selected && movable && self.last_transform().is_some(),
            CommandId::TransformFlipHorizontal | CommandId::TransformFlipVertical | CommandId::TransformRotateLeft | CommandId::TransformRotateRight
            | CommandId::PlacementOriginalSize | CommandId::ScaleRotate => idle && selected && movable,
            CommandId::TransformNearest | CommandId::TransformBilinear => idle && selected && editable,
            CommandId::ResetTransform => self.objects.placing() || !self.session_changes().is_empty(),
            CommandId::ApplyTransform | CommandId::CancelTransform if self.objects.placing() => !self.objects.dragging() || (self.pinch_live_edit() && !self.paint_contact_busy()),
            _ => return None,
        })
    }
    pub(super) fn object_command_selected(&self, id: CommandId) -> Option<bool> {
        self.object_target()?;
        let doc = self.engine.document();
        let nearest = |nearest: bool| !doc.selected_objects().is_empty() && doc.selected_objects().iter()
            .all(|h| doc.scene().object(*h).is_some_and(|o| (o.interpolation == ImageInterpolation::Nearest) == nearest));
        match id {
            CommandId::TransformNearest => Some(nearest(true)),
            CommandId::TransformBilinear => Some(nearest(false)),
            _ => None,
        }
    }
    pub(super) fn object_command_label(&self, id: CommandId) -> Option<std::sync::Arc<str>> {
        self.object_target()?;
        let l = self.localization();
        Some(match id {
            CommandId::TransformBilinear => l.text(MessageId::OBJECTS_INTERPOLATION_LINEAR),
            CommandId::PlacementOriginalSize => l.text(MessageId::OBJECTS_ORIGINAL_SIZE),
            _ => return None,
        })
    }
    pub(super) fn object_disabled_reason(&self, id: CommandId) -> Option<std::sync::Arc<str>> {
        let layer = self.object_target()?;
        self.object_command_enabled(id)?;
        let l = self.localization();
        let doc = self.engine.document();
        Some(match id {
            CommandId::TransformBicubic | CommandId::TransformLanczos => l.text(MessageId::OBJECTS_INTERPOLATION_UNAVAILABLE),
            CommandId::TransformDistort | CommandId::TransformWarp | CommandId::TransformPerspective => l.text(MessageId::OBJECTS_DISTORTION_UNAVAILABLE),
            CommandId::TransformAgain if self.last_transform().is_none() => l.text(MessageId::COMMANDS_TRANSFORM_AGAIN_EMPTY),
            CommandId::TransformNearest | CommandId::TransformBilinear if !doc.objects_editable(layer) => l.text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED),
            CommandId::TransformAgain | CommandId::TransformFlipHorizontal | CommandId::TransformFlipVertical
            | CommandId::TransformRotateLeft | CommandId::TransformRotateRight | CommandId::PlacementOriginalSize
            | CommandId::ScaleRotate => {
                if let Some((lock, holder)) = self.selected_object_position_lock().or_else(|| doc.position_lock_holder(layer)) {
                    super::notices::lock_holder_text(doc, lock, holder, MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED, l)
                } else if doc.selected_objects().is_empty() {
                    l.text(MessageId::OBJECTS_SELECT_IMAGES_FIRST)
                } else {
                    return None;
                }
            }
            _ if !doc.objects_editable(layer) && doc.scene().object_layer(layer).is_some() => l.text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED),
            _ if doc.selected_objects().is_empty() => l.text(MessageId::OBJECTS_SELECT_IMAGES_FIRST),
            _ => return None,
        })
    }
    pub(super) fn object_command(&mut self, id: CommandId) -> Option<Result<(), String>> {
        self.object_target()?;
        if !self.object_command_enabled(id).unwrap_or(false) {
            return matches!(id, CommandId::TransformAgain | CommandId::TransformFlipHorizontal | CommandId::TransformFlipVertical
                | CommandId::TransformRotateLeft | CommandId::TransformRotateRight | CommandId::PlacementOriginalSize | CommandId::TransformNearest
                | CommandId::TransformBilinear | CommandId::TransformBicubic | CommandId::TransformLanczos).then(|| Err(self.object_disabled_reason(id).map_or_else(|| self.localization().text(MessageId::OBJECTS_SELECT_IMAGES_FIRST).to_string(), |r| r.to_string())));
        }
        let selected = self.selected_objects();
        let pivot = self.session_frame().map_or([0.; 2], |frame| frame.pivot);
        Some(match id {
            CommandId::TransformAgain => self.last_transform().ok_or_else(|| self.localization().text(MessageId::COMMANDS_TRANSFORM_AGAIN_EMPTY).to_string())
                .and_then(|delta| self.transform_selected(delta)),
            CommandId::ResetTransform => self.reset_object_session(),
            CommandId::TransformFlipHorizontal => self.transform_selected(about(pivot, [-1., 0., 0., 1.])),
            CommandId::TransformFlipVertical => self.transform_selected(about(pivot, [1., 0., 0., -1.])),
            CommandId::TransformRotateLeft => self.transform_selected(about(pivot, [0., -1., 1., 0.])),
            CommandId::TransformRotateRight => self.transform_selected(about(pivot, [0., 1., -1., 0.])),
            CommandId::PlacementOriginalSize => self.object_original_size(),
            CommandId::TransformNearest | CommandId::TransformBilinear => {
                let interpolation = if id == CommandId::TransformNearest { ImageInterpolation::Nearest } else { ImageInterpolation::Linear };
                self.engine.document().set_image_objects_interpolation_edit(&selected, interpolation).map_err(error).and_then(|edit| self.layer_edit(edit))
            }
            CommandId::ScaleRotate => self.object_tool(LayerCanvasTool::Transform),
            _ => return None,
        }.map(|()| { self.objects.changed = true; self.refresh_document(); }))
    }
    pub(super) fn object_tool(&mut self, tool: LayerCanvasTool) -> Result<(), String> {
        if self.layer_interaction.tool != tool {
            self.vector_taps.clear_sequence();
        }
        if !matches!(tool, LayerCanvasTool::Move | LayerCanvasTool::EditPoints | LayerCanvasTool::CorrectLine)
            && !(tool == LayerCanvasTool::Text && self.typing.editing_placed())
        {
            self.clear_vector_group_scope();
        }
        self.set_canvas_tool(tool);
        self.layer_interaction.changed = true;
        self.refresh_tools();
        Ok(())
    }
    pub(super) fn append_object_overlay(&self, segments: &mut Vec<CursorSegment>) {
        if self.object_target().is_none() || !matches!(self.finger_object_tool(), LayerCanvasTool::Move | LayerCanvasTool::Transform) { return; }
        let map = self.document_to_logical();
        let point = |p: [f64; 2]| map(Point { x: p[0] as f32, y: p[1] as f32 });
        if let Some((snapping, origin)) = self.objects.snapping() {
            let shift = |p: Point| point([f64::from(p.x) + origin[0], f64::from(p.y) + origin[1]]);
            segments.extend(snapping.guides.iter().map(|[from, to]| CursorSegment { from: shift(*from), to: shift(*to), distance: 0., marker: 0., scale: 1. }));
        }
        let doc = self.engine.document();
        let mut line = |a: [f32; 2], b: [f32; 2], solid: bool| segments.push(CursorSegment { from: a, to: b, distance: 0., marker: f32::from(solid), scale: 1. });
        let selected = doc.selected_objects();
        for &h in &selected {
            let (Some(affine), Some(object)) = (doc.object_document_affine(h), doc.scene().object(h)) else { continue; };
            let [w, hgt] = object.image.extent.map(f64::from);
            let corners = [[0., 0.], [w, 0.], [w, hgt], [0., hgt]].map(|p| point(affine.map(p)));
            for i in 0..4 { line(corners[i], corners[(i + 1) % 4], selected.len() == 1); }
        }
        let Some(frame) = self.session_frame().filter(|_| !selected.is_empty()) else { return; };
        if selected.len() > 1 {
            let corners = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]].map(|p| point(frame.unit.map(p)));
            for i in 0..4 { line(corners[i], corners[(i + 1) % 4], true); }
        }
        frame.append_handles(f64::from(self.ruler_unit()), point, true, segments);
    }
    pub(super) fn require_document_idle_except_placement(&self) -> Result<(), String> {
        if self.objects.placing() { self.require_idle() } else { self.require_document_idle() }
    }
    fn begin_reserved_object_placement(&mut self, insert: Edit, objects: Vec<ImageObjectHandle>,
        reservation: Option<layer_core::MemoryReservation>) -> Result<(), String> {
        let inverse = self.engine.document().clone().apply(insert.clone()).map_err(error)?;
        if let Some(reservation) = reservation { self.engine.preview_reserved_edit(insert.clone(), reservation) }
        else { self.engine.preview_edit(insert.clone()) }.map_err(error)?;
        let layer = objects.first().and_then(|object| self.engine.document().scene().object_owner(*object));
        self.objects.placement = Some(Placement { insert, inverse, objects, previous: self.layer_interaction.tool, steps: Default::default() });
        self.objects.layer_move = false;
        self.engine.backend_mut().prepare_moving_layer(layer);
        self.object_tool(LayerCanvasTool::Transform)?;
        self.objects.changed = true;
        self.refresh_document();
        let (doc, pivot) = (self.engine.document(), self.session_frame().map(|f| f.pivot));
        if let Some(p) = &mut self.objects.placement {
            let affines = p.objects.iter().filter_map(|h| Some(doc.scene().object(*h)?.affine)).collect();
            p.steps.seed(PlacementStep { affines, frame: None, pivot });
        }
        self.refresh_commands();
        Ok(())
    }
    pub(super) fn settle_placement_step(&mut self) -> bool {
        let (doc, pivot) = (self.engine.document(), self.session_frame().map(|f| f.pivot));
        let frame = self.objects.frame.as_ref().filter(|(s, r, _)| *r == doc.revision && *s == doc.selected_objects()).map(|(_, _, f)| *f);
        let Some(p) = &mut self.objects.placement else { return false };
        let objects = &p.objects;
        p.steps.record_if_changed(
            |cur| cur.affines.len() == objects.len()
                && objects.iter().zip(&cur.affines).all(|(&h, a)| doc.scene().object(h).is_some_and(|o| o.affine.0.iter().zip(a.0).all(|(x, y)| (x - y).abs() <= 1e-6)))
                && match (cur.pivot, pivot) { (Some(a), Some(b)) => (a[0] - b[0]).abs() <= 1e-6 && (a[1] - b[1]).abs() <= 1e-6, (None, None) => true, _ => false },
            || PlacementStep { affines: objects.iter().filter_map(|h| Some(doc.scene().object(*h)?.affine)).collect(), frame, pivot },
        )
    }
    pub(super) fn step_placement_history(&mut self, redo: bool) -> Result<(), String> {
        let Some((objects, step)) = self.objects.placement.as_ref().and_then(|p| Some((p.objects.clone(), p.steps.peek(redo)?.clone()))) else { return Ok(()) };
        let doc = self.engine.document();
        let mut changed = false;
        let affines: Vec<_> = objects.iter().zip(&step.affines).map(|(&h, &affine)| {
            changed |= doc.scene().object(h).ok_or("Unknown image")?.affine != affine;
            self.engine.backend().preflight_image_object_affine(doc.scene(), h, affine, self.engine.view()).map_err(error)?;
            Ok((h, affine))
        }).collect::<Result<_, String>>()?;
        if changed { self.engine.preview_edit(doc.set_image_object_affines_edit(&affines).map_err(error)?).map_err(error)?; }
        let doc = self.engine.document();
        self.objects.frame = step.frame.map(|frame| (doc.selected_objects(), doc.revision, frame));
        self.objects.changed = true;
        if let Some(p) = &mut self.objects.placement { p.steps.commit(redo); }
        self.refresh_document();
        Ok(())
    }
    pub(super) fn finish_object_placement(&mut self, apply: bool) -> Result<(), String> {
        if !apply && self.mode_apply_pending() { self.discard_mode_actions(); }
        self.finish_object_gesture(false)?;
        let Some(placement) = self.objects.placement.as_ref() else { return Err("No active placement".into()); };
        let doc = self.engine.document();
        let affines: Vec<_> = placement.objects.iter().filter_map(|h| Some((*h, doc.scene().object(*h)?.affine))).collect();
        let finish = (apply && affines.len() == placement.objects.len()).then(|| doc.set_image_object_affines_edit(&affines)).transpose().map_err(error)?;
        let inverse = placement.inverse.clone();
        if apply { self.engine.preview_edit(inverse) } else { self.engine.cancel_preview_edit(inverse) }.map_err(error)?;
        let placement = self.objects.placement.take().expect("active placement");
        self.engine.backend_mut().prepare_moving_layer(None);
        self.objects.changed = true;
        if let Some(finish) = finish { self.layer_edit(Edit::Batch(vec![placement.insert, finish]))?; }
        self.object_tool(placement.previous)?;
        self.refresh_document();
        self.refresh_commands();
        Ok(())
    }
    pub(super) fn insert_objects_edit(&self, objects: Vec<(std::sync::Arc<str>, layer_core::ImageObject)>, destination: Option<ImageLayerDestination>, masked: bool) -> Result<InsertedObjects, String> {
        if objects.is_empty() { return Err("Copy an image to paste".into()); }
        let (index, parent) = self.image_layer_destination(destination)?;
        let mut candidate = self.engine.document().clone();
        let offset = candidate.scene().layer_origin(parent).map(|v| -(v as f64));
        let objects = objects.into_iter().map(|(name, object)| (name, layer_core::ImageObject { affine: translation(offset).compose(object.affine), ..object })).collect();
        let (layers, edit) = candidate.import_object_layers_edit(objects, parent, index).map_err(error)?;
        candidate.apply(edit.clone()).map_err(error)?;
        let mut edits = vec![edit];
        let mut operations = Vec::new();
        for &layer in layers.iter().filter(|_| masked) {
            let mut occurrence = candidate.scene().occurrence(layer).ok_or("Unknown layer")?.clone();
            let (coverage, mask, operation) = self.selection_mask(&occurrence, false, parent, candidate.composition().size)?;
            let coverage = layer_core::RecordChange::insert(&candidate.artwork.coverage, coverage.value.ok_or("Missing pasted mask")?);
            operations.extend(operation.map(|mut operation| {
                operation.coverage.target = coverage.handle;
                operation.coverage.use_.source = coverage.handle;
                (SourceTarget::Coverage(coverage.handle), operation)
            }));
            occurrence.mask = Some(layer_core::authored::MaskUse { source: coverage.handle, ..mask });
            let edit = Edit::Batch(vec![Edit::Coverage(coverage), Edit::Occurrence(layer_core::RecordChange::replace(&candidate.artwork.occurrences, layer, Some(occurrence))?)]);
            candidate.apply(edit.clone()).map_err(error)?;
            edits.push(edit);
        }
        let handles = layers.iter().filter_map(|h| candidate.scene().object_handle(*h)).collect();
        let mut working = candidate.working.clone();
        working.occurrence = layers.first().copied();
        working.target = None;
        working.inspect_mask = None;
        working.layer_selection = layers.into_iter().collect();
        working.layer_anchor = working.occurrence;
        working.selection = None;
        edits.push(Edit::Working(working));
        Ok((Edit::Batch(edits), handles, operations))
    }
    pub(super) fn fitted_affine(&self, extent: [u32; 2], centre: [f64; 2], fit: bool) -> Affine64 {
        let canvas = self.engine.document().composition().size.map(f64::from);
        let size = extent.map(f64::from);
        let scale = if fit { 1_f64.min(canvas[0] / size[0]).min(canvas[1] / size[1]) } else { 1. };
        Affine64([scale, 0., 0., scale, centre[0] - size[0] * scale * 0.5, centre[1] - size[1] * scale * 0.5])
    }
    pub(super) fn view_centre64(&self) -> [f64; 2] {
        let camera = &self.state.camera;
        self.pointer64(camera.view_center())
    }
    pub(super) fn place_image_objects(&mut self, sources: impl Into<crate::PreparedImages>, centre: Option<Point>,
        destination: Option<ImageLayerDestination>, interactive: bool, fit: bool) -> Result<(), String> {
        let (sources, reservation, _,_) = sources.into().into_parts();
        self.require_document_idle()?;
        if !self.engine.backend().supports_tiled_sources() { return Err("This renderer does not support tiled photo layers".into()); }
        if sources.is_empty() { return Err("Choose at least one image".into()); }
        let centre = centre.map_or_else(|| if interactive { self.engine.document().composition().size.map(|v| f64::from(v) * 0.5) } else { self.view_centre64() },
            |p| [f64::from(p.x), f64::from(p.y)]);
        if !centre.iter().all(|v| v.is_finite()) { return Err("Invalid drop position".into()); }
        let objects = sources.into_iter().map(|(name, source)| {
            let name = layer_core::bounded_name(&name);
            if name.is_empty() { return Err("Use an image name with 1 to 128 characters".to_string()); }
            let mut object = layer_core::ImageObject::new(layer_core::Image::new(std::sync::Arc::new(source)));
            object.affine = self.fitted_affine(object.image.extent, centre, fit);
            Ok((name, object))
        }).collect::<Result<Vec<_>, String>>()?;
        let (edit, handles, _) = self.insert_objects_edit(objects, destination, false)?;
        self.source_edit_candidates(&edit, Default::default())?;
        if interactive {
            self.begin_reserved_object_placement(edit, handles, reservation)?;
            self.end_finger_object_hold();
            Ok(())
        } else {
            self.layer_edit_reserved(edit, Vec::new(), reservation)?;
            self.finger.object = None;
            self.object_tool(LayerCanvasTool::Move)?;
            self.refresh_document();
            self.refresh_commands();
            Ok(())
        }
    }
    pub(super) fn sync_object_session(&mut self) {
        let doc = self.engine.document();
        let layer = doc.working.occurrence.filter(|_| !doc.selected_objects().is_empty());
        let same = matches!((&self.objects.session, layer), (Some((owner, start)), Some(active))
            if *owner == active && start.iter().map(|(h, _)| *h).eq(doc.selected_objects().iter().copied()));
        if !same {
            self.objects.session = layer.map(|layer| (layer, doc.selected_objects().iter().filter_map(|h| Some((*h, doc.scene().object(*h)?.affine))).collect()));
        }
    }
    fn session_changes(&self) -> Vec<(ImageObjectHandle, Affine64)> {
        let doc = self.engine.document();
        self.objects.session.as_ref().filter(|(layer, _)| doc.working.occurrence == Some(*layer)).map_or_else(Vec::new, |(_, start)| {
            start.iter().copied().filter(|(h, affine)| doc.scene().object(*h).is_some_and(|object| object.affine != *affine)).collect()
        })
    }
    pub(super) fn reset_object_session(&mut self) -> Result<(), String> {
        let changes = self.session_changes();
        if changes.is_empty() { return Ok(()); }
        let edit = self.engine.document().set_image_object_affines_edit(&changes).map_err(error)?;
        if self.objects.placing() { self.engine.preview_edit(edit).map_err(error)?; } else { self.layer_edit(edit)?; }
        self.objects.frame = None;
        self.objects.changed = true;
        Ok(())
    }
    fn remember_transform(&mut self, delta: Affine64) {
        self.objects.last = Some((self.engine.document().owner, self.engine.checkpoint(), delta));
    }
    fn last_transform(&self) -> Option<Affine64> {
        self.objects.last.filter(|(owner, checkpoint, _)| *owner == self.engine.document().owner && self.engine.history_reaches(*checkpoint)).map(|(.., delta)| delta)
    }
}

#[cfg(test)]
#[path = "object_editing_tests.rs"]
mod tests;
