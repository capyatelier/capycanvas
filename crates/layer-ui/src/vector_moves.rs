use super::*;
use layer_core::{Edit, Point, authored::{Affine64, VectorItemSelection, vector::{ItemId, PathGeometry, PathItem, Record, VectorIndex, VectorObject}}};
use layer_render::CursorSegment;
use std::{cell::RefCell, collections::{BTreeMap, BTreeSet}, sync::Arc};
use super::{figures::{drawn_paths, joined_overlaps, one_path, path_copies}, text_convert::CONVERSIONS, text_layout_queue::TextEditMode, transform_frame::{Frame, FrameHandle, FrameTurn, about, translation}, vector_points::distance, vector_properties::{PathStyles, VectorRestyleScrub}};

pub(super) const JOIN_TOLERANCE_PX: f64 = 6.;
pub(super) const PICK_FINGER_PT: f64 = 12.;
pub(super) const PICK_PRECISE_PT: f64 = 6.;
pub(super) const DRAG_THRESHOLD_PT: f64 = 3.;

fn affine_steps(steps: Option<&layer_core::authored::text::StepList>) -> Affine64 {
    let mut acc = Affine64::default();
    for entry in steps.iter().flat_map(|list| list.entries.iter()) {
        if let layer_core::authored::text::StepEntry::Map { op, .. } = entry
            && let layer_core::authored::text::StepOp::Affine(m) = op.as_ref()
        {
            acc = m.compose(acc);
        }
    }
    acc
}

fn vector_rotation_start(object: &VectorObject, items: &BTreeSet<ItemId>) -> f64 {
    if items.len() != 1 { return 0.; }
    let Some(&id) = items.iter().next() else { return 0. };
    let Some(record) = object.find(id).and_then(|at| object.record(at)) else { return 0. };
    let outer = object.outer_placement(id).unwrap_or_default();
    match record {
        Record::Text(text) => {
            let m = outer.compose(text.placement).compose(affine_steps(text.steps.as_deref()));
            m.0[1].atan2(m.0[0])
        }
        Record::Path(path) => path.shape.as_deref().map_or(0., |shape| {
            let (sin, cos) = shape.rotation.sin_cos();
            let u = outer.map_vector([cos, sin]);
            u[1].atan2(u[0])
        }),
        Record::Group(group) => {
            let m = outer.compose(group.placement).compose(affine_steps(group.steps.as_deref()));
            m.0[1].atan2(m.0[0])
        }
        _ => 0.,
    }
}

#[derive(Clone)]
pub(super) struct OpenLine { path: PathItem, subpath: usize, at_end: bool, pub(super) near: [f64; 2], pub(super) far: [f64; 2] }

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum VectorTapKey {
    Path(OccurrenceHandle, ItemId),
    Anchor(OccurrenceHandle, super::vector_points::PointRef),
}

#[derive(Default)]
pub(super) struct VectorTaps {
    pub(super) sequence: contact_gestures::TapSequence<VectorTapKey>,
    pub(super) drained: Option<(contact_gestures::TapDevice, u64)>,
    pub(super) narrowed_from: Option<BTreeSet<ItemId>>,
    pub(super) provisional_anchor: Option<(OccurrenceHandle, VectorObject, VectorObject)>,
}

impl VectorTaps {
    pub(super) fn clear_sequence(&mut self) {
        self.sequence.clear();
        self.narrowed_from = None;
    }

    pub(super) fn clear_all(&mut self) {
        self.clear_sequence();
        self.drained = None;
    }
}

type GroupScope = (OccurrenceHandle, Vec<ItemId>);

enum Gesture {
    Drag { layer: OccurrenceHandle, items: Arc<BTreeSet<ItemId>>, motion_items: Arc<BTreeSet<ItemId>>, start: [f64; 2], offset: [f64; 2], nudge: Option<String>, copy: bool, original: Option<VectorObject>, narrow: Option<ItemId>, moved: bool, tap_item: Option<ItemId>, tap_local: Option<([f64; 2], f64)>, narrowed_from: Option<BTreeSet<ItemId>>, previous_working: Option<(layer_core::WorkingState, Option<GroupScope>)> },
    Marquee { layer: OccurrenceHandle, start: [f64; 2], end: [f64; 2], adding: bool },
    Transform { layer: OccurrenceHandle, items: Arc<BTreeSet<ItemId>>, motion_items: Arc<BTreeSet<ItemId>>, frame: Frame, handle: FrameHandle, press: [f64; 2], start_angle: f64, original: VectorObject, latest: Option<([f64; 2], Modifiers)>, delta: Option<Affine64>, balloon_words: bool, balloons: BTreeSet<ItemId>, tap_item: Option<ItemId>, tap_local: Option<([f64; 2], f64)>, strayed: bool },
    Bracket { end: bool, foot: [f64; 2], start: [f64; 2], moved: bool },
}

#[derive(Clone, Default)]
pub(super) struct SelectedPaths { bounds: Option<[f64; 4]>, count: usize, closable: bool, joinable: usize, compound: bool, styles: Option<PathStyles> }
impl SelectedPaths {
    fn of(object: &VectorObject, items: &BTreeSet<ItemId>) -> Self {
        let paths = object.selected_paths(items);
        let transform = object.transform();
        let mut facts = paths.iter().fold(Self::default(), |facts, (_, path)| Self {
            bounds: Some(layer_core::authored::vector::union(facts.bounds, path.visual_bounds_transformed(transform))),
            count: facts.count + 1,
            closable: facts.closable || path.can_close(),
            joinable: facts.joinable + usize::from(path.joinable()),
            compound: facts.compound || path.geometry.subpaths().len() > 1,
            styles: None,
        });
        if object.has_tree_or_text() {
            facts.bounds = object.items_bounds(items);
        }
        Self { styles: PathStyles::of(paths.iter().map(|(_, path)| *path)), ..facts }
    }
}

type CachedSelection = (VectorObject, Arc<BTreeSet<ItemId>>, SelectedPaths);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CanvasObjectPick {
    Vector { layer: OccurrenceHandle, item: ItemId, balloon_body: Option<(ItemId, u64)> },
    Image { layer: OccurrenceHandle, object: layer_core::authored::ImageObjectHandle },
}
impl CanvasObjectPick {
    pub(super) fn layer(self) -> OccurrenceHandle {
        match self { Self::Vector { layer, .. } | Self::Image { layer, .. } => layer }
    }
}

#[derive(Default)]
pub(super) struct VectorIndices { owner: u64, pub(super) by_layer: std::collections::HashMap<OccurrenceHandle, VectorIndex> }
impl VectorIndices {
    pub(super) fn with<T>(&mut self, doc: &Document, layer: OccurrenceHandle, f: impl FnOnce(&mut VectorIndex) -> T) -> T {
        if self.owner != doc.owner { self.by_layer.clear(); self.owner = doc.owner; }
        else if self.by_layer.len() > 16 { self.by_layer.retain(|&h, _| doc.scene().vector_layer(h).is_some()); }
        f(self.by_layer.entry(layer).or_default())
    }
}

#[derive(Default)]
pub(super) struct VectorMoves {
    gesture: Option<Gesture>,
    selected: RefCell<Option<CachedSelection>>,
    group_scope: Option<GroupScope>,
    pub(super) shown_styles: Option<PathStyles>,
    pub(super) index: RefCell<VectorIndices>,
    context: (bool, bool, Option<u32>, usize),
    pub(super) color_scrub: Option<VectorRestyleScrub>,
    pub(super) width_scrub: Option<VectorRestyleScrub>,
}

impl VectorMoves {
    pub(super) fn gesturing(&self) -> bool { self.gesture.is_some() }
    pub(super) fn transform_waiting(&self) -> bool { matches!(self.gesture, Some(Gesture::Transform { latest: Some(_), .. })) }
    pub(super) fn working_on_object(&self) -> bool {
        matches!(self.gesture, Some(Gesture::Transform { .. } | Gesture::Bracket { .. } | Gesture::Drag { moved: true, nudge: None, .. }))
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn single_vector_layer(&self) -> Option<OccurrenceHandle> {
        self.editing_vector_layer().filter(|_| self.engine.document().layer_roots(self.selected_layers()).len() <= 1)
    }
    pub(super) fn vector_move_layer(&self) -> Option<OccurrenceHandle> {
        self.single_vector_layer().filter(|_| self.finger_object_tool() == LayerCanvasTool::Move
            && self.finger.object.as_ref().is_none_or(|h| h.kind == super::finger_input::FingerObjectKind::Vector))
    }
    pub(super) fn with_vector_index<T>(&self, layer: OccurrenceHandle, f: impl FnOnce(&mut VectorIndex) -> T) -> T {
        self.vector_moves.index.borrow_mut().with(self.engine.document(), layer, f)
    }
    pub(super) fn object_picks_all_layers(&self) -> bool {
        !self.state.settings.object_current_layer_only
    }
    pub(super) fn pick_canvas_object_in(&self, layer: OccurrenceHandle, point: [f64; 2], reach: f64, scoped: bool) -> Option<CanvasObjectPick> {
        let doc = self.engine.document();
        if !doc.layer_is_visible(layer) || doc.is_locked(layer) { return None; }
        let scene = doc.scene();
        if let Some(object) = scene.vector_layer(layer) {
            let [ox, oy] = scene.occurrence_offset64(layer);
            let scope = if scoped && doc.working.occurrence == Some(layer) { self.vector_group_scope(layer) } else { Vec::new() };
            return self.pick_in_scope(layer, object, [point[0] - ox, point[1] - oy], reach, &scope)
                .map(|(item, balloon_body)| CanvasObjectPick::Vector { layer, item, balloon_body });
        }
        doc.pick_image_object_in(layer, point).map(|object| CanvasObjectPick::Image { layer, object })
    }
    pub(super) fn pick_canvas_object(&self, point: [f64; 2], reach: f64, all_layers: bool) -> Option<CanvasObjectPick> {
        let doc = self.engine.document();
        let active = doc.working.occurrence;
        if let Some(layer) = active && let Some(hit) = self.pick_canvas_object_in(layer, point, reach, true) {
            return Some(hit);
        }
        if !all_layers { return None; }
        doc.scene().order().iter().copied()
            .filter(|&layer| Some(layer) != active)
            .find_map(|layer| self.pick_canvas_object_in(layer, point, reach, false))
    }
    pub(super) fn select_canvas_object_pick(&mut self, pick: CanvasObjectPick) -> Result<(), String> {
        if self.selection_masks.target().is_some() { self.return_to_artwork()?; }
        match pick {
            CanvasObjectPick::Vector { layer, item, balloon_body } => {
                if self.engine.document().working.occurrence != Some(layer) {
                    self.clear_vector_group_scope();
                }
                self.layer_action(LayerAction::SelectContent { id: occurrence_token(layer) })?;
                self.select_vector_items(layer, BTreeSet::from([item]))?;
                if let Some((bid, bkey)) = balloon_body { self.set_active_balloon_body(layer, bid, bkey); }
            }
            CanvasObjectPick::Image { layer, object } => {
                self.clear_vector_group_scope();
                self.select_objects(layer, BTreeSet::from([object]))?;
            }
        }
        Ok(())
    }
    pub(super) fn vector_hit_snapshot(&self) -> Option<super::canvas_hits::VectorHit> {
        let doc = self.engine.document();
        let scene = doc.scene();
        let move_layer = self.vector_move_layer().filter(|&layer| doc.layer_is_visible(layer) && !doc.is_locked(layer));
        let points_layer = self.points_layer().filter(|&layer| doc.layer_is_visible(layer) && !doc.is_locked(layer));
        let primary = move_layer.or(points_layer);
        let mut layers: Vec<(VectorObject, [f64; 2])> = Vec::new();
        if let Some(layer) = primary && let Some(object) = scene.vector_layer(layer) {
            layers.push((object.clone(), scene.occurrence_offset64(layer)));
        }
        let move_all = points_layer.is_none()
            && self.finger.object.is_none()
            && self.object_picks_all_layers()
            && self.object_move_picks_on_down(layer_engine::ToolKind::Finger);
        if move_all {
            for &layer in scene.order() {
                if Some(layer) == primary || !doc.layer_is_visible(layer) || doc.is_locked(layer) { continue; }
                if let Some(object) = scene.vector_layer(layer) {
                    layers.push((object.clone(), scene.occurrence_offset64(layer)));
                }
            }
        }
        if layers.is_empty() { return None; }
        let unit = f64::from(self.ruler_unit());
        let handle_reach = self.handle_reach(layer_engine::ToolKind::Finger);
        let frame = move_layer.filter(|_| self.selected_single_balloon().is_none()).and_then(|_| self.vector_frame()).map(|f| (f, unit, handle_reach));
        let (point_handles, balloon_handles, edited_paths) = if let Some(layer) = points_layer {
            let object = self.points_object(layer)?;
            let (handles, paths) = self.vector_points_hit_data(&object);
            (handles, None, paths)
        } else if let Some(layer) = move_layer {
            let offset = scene.occurrence_offset64(layer);
            let brackets = self.text_bracket_grips()
                .into_iter()
                .map(|at| [at[0] - offset[0], at[1] - offset[1]])
                .collect();
            let balloon = self.balloon_handle_hit_data().map(|(corners, handles)| (
                corners.map(|at| [at[0] - offset[0], at[1] - offset[1]]),
                handles.into_iter().map(|(at, is_body)| ([at[0] - offset[0], at[1] - offset[1]], is_body)).collect(),
            ));
            (brackets, balloon, Vec::new())
        } else {
            (Vec::new(), None, Vec::new())
        };
        let selected = self.finger.object.is_some().then(|| self.selected_vector_items().map(|s| s.items.clone()).unwrap_or_default());
        Some(super::canvas_hits::VectorHit {
            layers, reach: self.vector_pick_reach(layer_engine::ToolKind::Finger), handle_reach,
            frame, point_handles, balloon_handles, edited_paths, picks_texts: points_layer.is_none(), selected,
        })
    }
    pub(super) fn selected_vector_items(&self) -> Option<&VectorItemSelection> {
        let layer = self.single_vector_layer()?;
        self.engine.document().working.vector_items.as_ref().filter(|selection| selection.layer == layer)
    }
    pub(super) fn select_vector_items(&mut self, layer: OccurrenceHandle, items: BTreeSet<ItemId>) -> Result<Arc<BTreeSet<ItemId>>, String> {
        let current = self.engine.document().working.vector_items.clone();
        if let Some(current) = current.filter(|c| c.layer == layer && *c.items == items) { return Ok(current.items); }
        let items = Arc::new(items);
        let mut working = self.engine.document().working.clone();
        working.vector_items = (!items.is_empty()).then(|| VectorItemSelection { layer, items: items.clone() });
        self.layer_edit(Edit::Working(working))?;
        self.layer_interaction.changed = true;
        Ok(items)
    }
    pub(super) fn vector_group_scope(&self, layer: OccurrenceHandle) -> Vec<ItemId> {
        self.vector_moves.group_scope.as_ref().filter(|(l, _)| *l == layer)
            .and_then(|(_, stack)| Some(self.engine.document().scene().vector_layer(layer)?.valid_group_scope(stack)))
            .unwrap_or_default()
    }
    pub(super) fn clear_vector_group_scope(&mut self) { self.vector_moves.group_scope = None; }
    pub(super) fn vector_group_scope_bounds(&self) -> Option<[f32; 4]> {
        let layer = self.single_vector_layer()?;
        self.vector_items_bounds(layer, &BTreeSet::from([*self.vector_group_scope(layer).last()?]))
    }
    fn selected_vector_object(&self) -> Option<(&VectorObject, &VectorItemSelection)> {
        let selection = self.selected_vector_items()?;
        Some((self.engine.document().scene().vector_layer(selection.layer)?, selection))
    }
    fn selected_single_group(&self) -> Option<(OccurrenceHandle, ItemId)> {
        let (object, s) = self.selected_vector_object().filter(|(_, s)| s.items.len() == 1)?;
        let item = *s.items.first()?;
        object.is_group(item).then_some((s.layer, item))
    }
    fn selected_only_groups(&self) -> bool {
        self.selected_vector_object().is_some_and(|(o, s)| s.items.iter().all(|id| o.is_group(*id)))
    }
    pub(super) fn pick_in_scope(&self, layer: OccurrenceHandle, object: &VectorObject, local: [f64; 2], reach: f64, scope: &[ItemId]) -> Option<(ItemId, Option<(ItemId, u64)>)> {
        let (resolved, mut body) = if let Some(raw) = self.with_vector_index(layer, |idx| idx.hit(object, local, reach)) {
            if let Some((bid, bkey)) = super::text_balloon::balloon_for_text(object, raw) {
                (bid, Some((bid, bkey)))
            } else if let Some(path) = object.path_item(raw) && path.balloon.is_some() {
                let body_local = object.outer_placement(raw).and_then(Affine64::inverse).map_or(local, |inv| inv.map(local));
                (raw, super::text_balloon::balloon_body_at_local(path, body_local).map(|k| (raw, k)))
            } else {
                (raw, None)
            }
        } else {
            let [ox, oy] = self.engine.document().scene().occurrence_offset64(layer);
            let (id, key) = self.balloon_body_in_layer(layer, [local[0] + ox, local[1] + oy])?;
            (id, Some((id, key)))
        };
        let target = object.direct_child_in_scope(resolved, scope)?;
        if target != resolved { body = None; }
        Some((target, body))
    }
    fn enter_vector_group(&mut self, layer: OccurrenceHandle, group: ItemId, click: Option<([f64; 2], f64)>) -> Result<(), String> {
        let mut scope = self.vector_group_scope(layer);
        let mut picked_body = None;
        let initial = {
            let object = self.engine.document().scene().vector_layer(layer).ok_or("The vector layer was removed")?;
            if !object.is_group(group) || object.direct_child_in_scope(group, &scope) != Some(group) { return Ok(()); }
            scope.push(group);
            match click {
                Some((local, reach)) => self.pick_in_scope(layer, object, local, reach, &scope).map(|(id, body)| {
                    picked_body = body;
                    id
                }).into_iter().collect(),
                None => {
                    let c = super::text_balloon::without_linked_balloon_texts(object, object.pickable_children_in_scope(&scope));
                    if c.len() == 1 { c } else { BTreeSet::new() }
                }
            }
        };
        self.vector_moves.group_scope = Some((layer, scope));
        self.vector_taps.clear_sequence();
        if let Some((bid, bkey)) = picked_body {
            self.set_active_balloon_body(layer, bid, bkey);
        }
        self.select_vector_items(layer, initial)?;
        self.refresh_commands();
        self.refresh_tools();
        Ok(())
    }
    pub(super) fn leave_vector_group(&mut self) -> Result<bool, String> {
        let Some(layer) = self.single_vector_layer() else { self.clear_vector_group_scope(); return Ok(false); };
        let mut scope = self.vector_group_scope(layer);
        let Some(left) = scope.pop() else { self.clear_vector_group_scope(); return Ok(false); };
        self.vector_moves.group_scope = (!scope.is_empty()).then_some((layer, scope));
        self.vector_taps.clear_sequence();
        self.select_vector_items(layer, BTreeSet::from([left]))?;
        self.refresh_commands();
        self.refresh_tools();
        Ok(true)
    }
    fn apply_vector_object_and_select(&mut self, layer: OccurrenceHandle, next: VectorObject, items: BTreeSet<ItemId>) -> Result<(), String> {
        let doc = self.engine.document();
        let mut working = doc.working.clone();
        working.vector_items = (!items.is_empty()).then(|| VectorItemSelection { layer, items: Arc::new(items) });
        self.layer_edit(Edit::Batch(vec![doc.vector_object_edit(layer, next).map_err(|e| e.to_string())?, Edit::Working(working)]))?;
        self.layer_interaction.changed = true;
        Ok(())
    }
    fn path_facts(&self, selection: &VectorItemSelection) -> Option<SelectedPaths> {
        let object = self.engine.document().scene().vector_layer(selection.layer)?;
        let mut cached = self.vector_moves.selected.borrow_mut();
        if !cached.as_ref().is_some_and(|(root, items, _)| root.same_root(object) && Arc::ptr_eq(items, &selection.items)) {
            *cached = Some((object.clone(), selection.items.clone(), SelectedPaths::of(object, &selection.items)));
        }
        cached.as_ref().map(|(_, _, facts)| facts.clone())
    }
    pub(super) fn selected_path_facts(&self) -> Option<SelectedPaths> { self.path_facts(self.selected_vector_items()?) }
    pub(super) fn path_styles(&self) -> Option<PathStyles> {
        let document = self.engine.document();
        let selection = document.working.vector_items.as_ref().filter(|selection| Some(selection.layer) == document.working.occurrence)?;
        self.path_facts(selection)?.styles
    }
    pub(super) fn selected_vector_bounds(&self) -> Option<[f32; 4]> {
        let selection = self.selected_vector_items()?;
        self.vector_items_bounds(selection.layer, &selection.items)
    }
    pub(super) fn vector_items_bounds(&self, layer: OccurrenceHandle, items: &BTreeSet<ItemId>) -> Option<[f32; 4]> {
        let scene = self.engine.document().scene();
        let [x0, y0, x1, y1] = self.selected_path_facts().filter(|_| self.selected_vector_items().is_some_and(|selection| selection.layer == layer && *selection.items == *items)).and_then(|f| f.bounds)
            .or_else(|| scene.vector_layer(layer)?.items_bounds(items))?;
        let [ox, oy] = scene.occurrence_offset64(layer);
        Some([(x0 + ox) as f32, (y0 + oy) as f32, (x1 + ox) as f32, (y1 + oy) as f32])
    }
    pub(super) fn vector_frame(&self) -> Option<Frame> {
        let selection = self.selected_vector_items()?;
        let [x0, y0, x1, y1] = self.selected_path_facts().and_then(|f| f.bounds)
            .or_else(|| self.engine.document().scene().vector_layer(selection.layer)?.items_bounds(&selection.items))?;
        let [ox, oy] = self.engine.document().scene().occurrence_offset64(selection.layer);
        let (min, size) = ([x0 + ox, y0 + oy], [(x1 - x0).max(1e-3), (y1 - y0).max(1e-3)]);
        Some(Frame { unit: Affine64([size[0], 0., 0., size[1], min[0], min[1]]), pivot: [min[0] + size[0] * 0.5, min[1] + size[1] * 0.5], corners: None })
    }
    fn start_vector_transform_gesture(
        &mut self,
        layer: OccurrenceHandle,
        items: Arc<BTreeSet<ItemId>>,
        frame: Frame,
        handle: FrameHandle,
        press: [f64; 2],
        tap: Option<(ItemId, ([f64; 2], f64))>,
    ) -> Option<Gesture> {
        let original = self.engine.document().scene().vector_layer(layer)?.clone();
        let motion_items = super::text_balloon::motion_items_with_balloon_texts(&original, &items);
        let mut balloons = original.subtree_balloon_ids(&items);
        let balloon_words = self.text_layout_ref().is_some() && original.has_links() && super::text_balloon::balloons_have_words(&original, &balloons);
        balloons.retain(|id| items.contains(id));
        let start_angle = vector_rotation_start(&original, &items);
        let (tap_item, tap_local) = tap.map_or((None, None), |(id, local)| (Some(id), Some(local)));
        self.engine.backend_mut().set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: motion_items.clone(), transform: translation([0.; 2]) }));
        Some(Gesture::Transform { layer, items, motion_items, frame, handle, press, start_angle, original, latest: None, delta: None, balloon_words, balloons, tap_item, tap_local, strayed: false })
    }
    fn begin_vector_transform(&mut self, layer: OccurrenceHandle, point: [f64; 2], tool: layer_engine::ToolKind, tap: Option<(ItemId, ([f64; 2], f64))>) -> Option<Gesture> {
        if self.selected_single_balloon().is_some() { return None; }
        let frame = self.vector_frame()?;
        let handle = frame.hit(point, f64::from(self.ruler_unit()), self.handle_reach(tool)).filter(|handle| matches!(handle, FrameHandle::Scale(_) | FrameHandle::Rotate))?;
        let items = self.selected_vector_items()?.items.clone();
        self.start_vector_transform_gesture(layer, items, frame, handle, point, tap)
    }
    pub(super) fn sync_vector_transform(&mut self) {
        let Some(Gesture::Transform { latest, .. }) = &mut self.vector_moves.gesture else { return };
        let Some((point, modifiers)) = latest.take() else { return };
        self.transform_vector_items(point, modifiers);
    }
    fn transform_vector_items(&mut self, point: [f64; 2], modifiers: Modifiers) {
        let unit = f64::from(self.ruler_unit());
        let Some(Gesture::Transform { frame, handle, press, start_angle, .. }) = &self.vector_moves.gesture else { return };
        let Some(transform) = frame.delta(*handle, *press, point, modifiers, false, FrameTurn { start: *start_angle, unit }) else { return };
        self.apply_vector_transform(transform);
    }
    fn apply_vector_transform(&mut self, transform: Affine64) -> bool {
        let Some(Gesture::Transform { layer, items, original, motion_items, handle, balloon_words, balloons, .. }) = &self.vector_moves.gesture else { return false };
        let layer = *layer;
        let motion = layer_render::VectorMotion { owner: layer, items: motion_items.clone(), transform };
        let reshaped = if *balloon_words && !transform.is_turn_and_even_scale() {
            let Ok(moved) = self.transformed_vector_items(layer, original, items, transform) else { return false };
            if !super::text_balloon::balloons_keep_room(original, &moved) { return false; }
            (!moved.texts_to_lay_out(original).is_empty()).then(|| (original.clone(), moved))
        } else {
            let local = self.vector_delta(layer, original, transform);
            if matches!(handle, FrameHandle::Scale(_)) && !balloons.iter().all(|&id| original.balloon_stays_whole(id, local)) { return false; }
            None
        };
        if let Some(Gesture::Transform { delta, .. }) = &mut self.vector_moves.gesture { *delta = Some(transform); }
        if let Some((original, moved)) = reshaped {
            self.engine.backend_mut().set_vector_motion(None);
            if let Err(error) = self.show_moved_object(layer, original, moved, TextEditMode::Preview) { self.notify(error); }
            return true;
        }
        if self.text_edits.has_pending_move() { self.cancel_pending_text_edit(); }
        self.engine.backend_mut().set_vector_motion(Some(motion));
        true
    }
    pub(super) fn active_vector_box(&self) -> Option<(VectorItemSelection, [[f64; 2]; 4])> {
        if self.typing.open() || self.choosing_text_path() || self.choosing_balloon_target() { return None; }
        let layer = self.vector_move_layer()?;
        if self.engine.document().is_locked(layer) || self.engine.document().is_position_locked(layer) { return None; }
        let sel = self.selected_vector_items().filter(|s| s.layer == layer && !s.items.is_empty())?;
        let shift = match &self.vector_moves.gesture {
            Some(Gesture::Drag { layer: l, offset, moved: true, .. }) if *l == layer => *offset,
            _ => [0.; 2],
        };
        let corners = if let Some((blayer, _, c)) = self.balloon_active_body_corners() && blayer == layer {
            c
        } else {
            self.vector_frame()?.corners()
        };
        Some((sel.clone(), corners.map(|[x, y]| [x + shift[0], y + shift[1]])))
    }
    pub(super) fn vector_body_offset(&self, layer: OccurrenceHandle, items: &BTreeSet<ItemId>) -> Option<[f64; 2]> {
        let Gesture::Drag { layer: l, items: cur, offset, nudge: None, copy: false, original: None, moved: true, .. } = self.vector_moves.gesture.as_ref()? else {
            return None;
        };
        (*l == layer && **cur == *items).then_some(*offset)
    }
    pub(super) fn vector_scale_limits(&self) -> Option<[f64; 2]> {
        Some([self.vector_frame()?.min_uniform_scale(), 1e6])
    }
    pub(super) fn vector_pinch_begin(&mut self, layer: OccurrenceHandle, items: &BTreeSet<ItemId>, join_move: bool) -> bool {
        if self.engine.document().is_locked(layer) || self.engine.document().is_position_locked(layer) { return false; }
        if matches!(self.vector_moves.gesture, Some(Gesture::Drag { nudge: Some(_), .. })) {
            let _ = self.finish_vector_move(None);
        }
        let joined_offset = if join_move {
            match self.vector_moves.gesture.take() {
                Some(Gesture::Drag { layer: l, items: cur, offset, nudge: None, copy: false, original: None, moved: true, .. }) if l == layer && *cur == *items => {
                    Some(offset)
                }
                other => { self.vector_moves.gesture = other; return false; }
            }
        } else {
            if self.vector_moves.gesture.is_some() { return false; }
            None
        };
        let Some(sel) = self.selected_vector_items().filter(|s| s.layer == layer && *s.items == *items) else { return false; };
        let items = sel.items.clone();
        let Some(frame) = self.vector_frame() else { return false; };
        let press = frame.unit.map([0.5, 0.5]);
        let Some(gesture) = self.start_vector_transform_gesture(layer, items, frame, FrameHandle::Scale([1., 1.]), press, None) else {
            return false;
        };
        self.vector_taps.clear_sequence();
        self.vector_moves.gesture = Some(gesture);
        if let Some(offset) = joined_offset {
            self.apply_vector_transform(translation(offset));
        }
        true
    }
    pub(super) fn vector_pinch_apply(&mut self, layer: OccurrenceHandle, sim: Affine64) -> Result<bool, String> {
        if !matches!(&self.vector_moves.gesture, Some(Gesture::Transform { layer: l, .. }) if *l == layer) {
            return Ok(false);
        }
        let accepted = self.apply_vector_transform(sim);
        if accepted { self.layer_interaction.changed = true; }
        Ok(accepted)
    }
    pub(super) fn vector_pinch_end(&mut self, apply: bool) -> Result<bool, String> {
        if self.vector_moves.gesture.is_none() { return Ok(false); }
        if apply {
            self.finish_vector_move(None)?;
            Ok(true)
        } else {
            Ok(self.cancel_vector_move())
        }
    }
    fn vector_delta(&self, layer: OccurrenceHandle, original: &VectorObject, delta: Affine64) -> Affine64 {
        let [ox, oy] = self.engine.document().scene().occurrence_offset64(layer);
        original.layer_to_local_delta(translation([-ox, -oy]).compose(delta).compose(translation([ox, oy])))
    }
    fn transformed_vector_items(&self, layer: OccurrenceHandle, original: &VectorObject, items: &BTreeSet<ItemId>, delta: Affine64) -> Result<VectorObject, &'static str> {
        original.transform_items(items, self.vector_delta(layer, original, delta), !self.state.settings.keep_outline_widths)
    }
    pub(super) fn document_per_surface_pixel(&self) -> f64 {
        let [m0, m1, m2, m3, _, _] = self.state.camera.input_transform().surface_to_document;
        f64::from((m0 * m3 - m1 * m2).abs().sqrt()).max(1e-6)
    }
    pub(super) fn document_per_logical_point(&self) -> f64 {
        f64::from(self.surface_scale()) * self.document_per_surface_pixel()
    }
    pub(super) fn vector_pick_reach(&self, tool: layer_engine::ToolKind) -> f64 {
        (if tool == layer_engine::ToolKind::Finger { PICK_FINGER_PT } else { PICK_PRECISE_PT }) * self.document_per_logical_point()
    }
    pub(super) fn vector_drag_threshold(&self) -> f64 {
        DRAG_THRESHOLD_PT * self.document_per_logical_point()
    }
    pub(super) fn vector_tap_device(tool: layer_engine::ToolKind) -> contact_gestures::TapDevice {
        match tool {
            layer_engine::ToolKind::Finger => contact_gestures::TapDevice::Touch,
            layer_engine::ToolKind::Mouse => contact_gestures::TapDevice::Mouse,
            _ => contact_gestures::TapDevice::Pen,
        }
    }
    pub(super) fn vector_tap_pos(&self, event: &PenEvent) -> [f32; 2] {
        let scale = self.surface_scale().max(f32::EPSILON);
        [event.surface_position.x / scale, event.surface_position.y / scale]
    }
    pub(super) fn vector_tap_spec(&self, tool: layer_engine::ToolKind) -> contact_gestures::TapSpec {
        let scale = self.surface_scale().max(f32::EPSILON);
        let slop = self.interaction.touch_policy.slop / scale;
        let is_mouse = tool == layer_engine::ToolKind::Mouse;
        let distance = if tool == layer_engine::ToolKind::Finger { PICK_FINGER_PT as f32 } else { PICK_PRECISE_PT as f32 };
        contact_gestures::TapSpec {
            clock: if is_mouse { contact_gestures::TapClock::UpToUp } else { contact_gestures::TapClock::UpToDown },
            min_gap_ns: if is_mouse { 0 } else { contact_gestures::MIN_DOUBLE_TAP_NS },
            max_gap_ns: if is_mouse {
                self.mouse_double_click_ns.unwrap_or(contact_gestures::DEFAULT_DOUBLE_CLICK_NS)
            } else {
                self.interaction.touch_policy.double_tap_ns()
            },
            max_hold_ns: self.interaction.touch_policy.hold_ns(),
            distance,
            inclusive_distance: true,
            axis: None,
            slop: if is_mouse { contact_gestures::TapSlop::Strict(slop) } else { contact_gestures::TapSlop::Inclusive(slop) },
            max_count: 2,
        }
    }
    pub(super) fn cancel_provisional_vector_anchor(&mut self) -> Result<(), String> {
        let Some((layer, original, _)) = self.vector_taps.provisional_anchor.take() else { return Ok(()) };
        let edit = self.engine.document().vector_object_edit(layer, original).map_err(|e| e.to_string())?;
        self.engine.preview_edit(edit).map_err(error)?;
        self.layer_interaction.changed = true;
        Ok(())
    }
    pub(super) fn drain_vector_tap(&mut self, event: &PenEvent) -> Result<bool, String> {
        let dev = Self::vector_tap_device(event.tool);
        if self.vector_taps.drained != Some((dev, event.device_id)) { return Ok(false); }
        match event.phase {
            PenPhase::Down => {
                self.vector_taps.drained = None;
                self.cancel_provisional_vector_anchor()?;
                Ok(false)
            }
            PenPhase::Move => Ok(true),
            PenPhase::Up => {
                self.vector_taps.drained = None;
                if let Some((layer, original, updated)) = self.vector_taps.provisional_anchor.take() {
                    let restore = self.engine.document().vector_object_edit(layer, original).map_err(|e| e.to_string())?;
                    self.engine.preview_edit(restore).map_err(error)?;
                    let edit = self.engine.document().vector_object_edit(layer, updated).map_err(|e| e.to_string())?;
                    self.layer_edit(edit)?;
                    self.remember_vector_points_after_commit(layer);
                }
                Ok(true)
            }
            PenPhase::Cancel => {
                self.vector_taps.drained = None;
                self.cancel_provisional_vector_anchor()?;
                Ok(true)
            }
            PenPhase::Hover => Ok(false),
        }
    }
    fn enter_vector_edit_points(&mut self, layer: OccurrenceHandle, item: ItemId, click: Option<([f64; 2], f64)>) -> Result<(), String> {
        if self.engine.document().scene().vector_layer(layer).is_some_and(|o| o.is_group(item)) {
            self.vector_taps.narrowed_from = None;
            return self.enter_vector_group(layer, item, click);
        }
        let selected: BTreeSet<ItemId> = self.selected_vector_items().map(|s| (*s.items).clone()).unwrap_or_default();
        let edit_items = if let Some(whole) = self.vector_taps.narrowed_from.take().filter(|whole| whole.contains(&item)) {
            whole
        } else if selected.contains(&item) {
            selected
        } else {
            [item].into()
        };
        self.select_vector_items(layer, edit_items)?;
        self.object_tool(LayerCanvasTool::EditPoints)
    }
    pub(super) fn begin_picked_vector_drag(&mut self, event: PenEvent, p: Point, layer: OccurrenceHandle) -> Result<bool, String> {
        self.cancel_vector_move();
        let previous = self.engine.document().working.clone();
        let previous_scope = self.vector_moves.group_scope.take();
        let mut working = previous.clone();
        working.occurrence = Some(layer);
        working.layer_selection = BTreeSet::from([layer]);
        working.layer_anchor = Some(layer);
        working.target = None;
        working.inspect_mask = None;
        working.vector_items = None;
        self.engine.preview_edit(Edit::Working(working)).map_err(error)?;
        match self.vector_move_pen(event, p) {
            Ok(took) => {
                if let Some(Gesture::Drag { previous_working, .. }) = &mut self.vector_moves.gesture {
                    *previous_working = Some((previous, previous_scope));
                }
                Ok(took)
            }
            Err(err) => {
                let _ = self.engine.preview_edit(Edit::Working(previous));
                self.vector_moves.group_scope = previous_scope;
                Err(err)
            }
        }
    }
    pub(super) fn vector_move_pen(&mut self, event: PenEvent, p: Point) -> Result<bool, String> {
        if self.drain_vector_tap(&event)? { return Ok(true); }
        if !self.choosing_balloon_target() && self.balloon_handle_pen(event, p)? { return Ok(true); }
        let point = [f64::from(p.x), f64::from(p.y)];
        let tap_pos = self.vector_tap_pos(&event);
        let dev = Self::vector_tap_device(event.tool);
        match event.phase {
            PenPhase::Down => {
                self.cancel_vector_move();
                let Some(layer) = self.vector_move_layer() else { return Ok(false) };
                if self.engine.document().is_locked(layer) { return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string()); }
                let reach = self.vector_pick_reach(event.tool);
                if self.choose_text_path(point, reach)? || self.choose_balloon_target(point, reach)? {
                    self.vector_taps.drained = Some((dev, event.device_id));
                    return Ok(true);
                }
                if let Some((end, foot)) = self.text_bracket_at(point, event.tool) {
                    self.vector_taps.clear_sequence();
                    self.vector_moves.gesture = Some(Gesture::Bracket { end, foot, start: point, moved: false });
                    return Ok(true);
                }
                let scope = self.vector_group_scope(layer);
                let doc = self.engine.document();
                let object = doc.scene().vector_layer(layer).ok_or("The vector layer was removed")?;
                let offset = doc.scene().occurrence_offset64(layer);
                let local = [point[0] - offset[0], point[1] - offset[1]];
                let picked = self.pick_in_scope(layer, object, local, reach, &scope);
                let hit = picked.map(|(id, _)| id);
                let picked_balloon_body = picked.and_then(|(_, body)| body);
                let is_balloon = hit.is_some_and(|id| object.path_item(id).is_some_and(|p| p.balloon.is_some()));
                let adding = self.interaction.modifiers.shift;
                let alt = self.interaction.modifiers.alt;
                let spec = self.vector_tap_spec(event.tool);
                let mut mouse_transform_tap = None;
                if !adding && !alt && self.finger.object.is_none() && let Some(id) = hit {
                    let key = VectorTapKey::Path(layer, id);
                    if !is_balloon && self.vector_taps.sequence.down(key, dev, event.device_id, tap_pos, event.timestamp_ns, spec).is_some() {
                        self.enter_vector_edit_points(layer, id, Some((local, reach)))?;
                        self.vector_taps.drained = Some((dev, event.device_id));
                        return Ok(true);
                    }
                    if !is_balloon && self.vector_taps.sequence.seed_key() == Some(&key) {
                        mouse_transform_tap = Some(id);
                    }
                } else {
                    self.vector_taps.clear_sequence();
                }
                if let Some((bid, bkey)) = picked_balloon_body {
                    self.set_active_balloon_body(layer, bid, bkey);
                }
                let selected: BTreeSet<ItemId> = self.selected_vector_items().map(|s| (*s.items).clone()).unwrap_or_default();
                if let Some(gesture) = self.begin_vector_transform(layer, point, event.tool, mouse_transform_tap.map(|id| (id, (local, reach)))) {
                    if let Some((lock, holder)) = self.engine.document().position_lock_holder(layer) {
                        self.engine.backend_mut().set_vector_motion(None);
                        return Err(super::notices::lock_holder_text(self.engine.document(), lock, holder, MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED, self.localization()).to_string());
                    }
                    if mouse_transform_tap.is_none() { self.vector_taps.clear_sequence(); }
                    self.vector_moves.gesture = Some(gesture);
                    return Ok(true);
                }
                let Some(id) = hit else {
                    self.vector_taps.clear_sequence();
                    self.vector_moves.gesture = Some(Gesture::Marquee { layer, start: point, end: point, adding });
                    return Ok(true);
                };
                let narrowed_from = (selected.contains(&id) && !adding && !alt && selected.len() > 1).then(|| selected.clone());
                let narrow = narrowed_from.is_some().then_some(id);
                let items = match (selected.contains(&id), adding) {
                    (true, false) => selected,
                    (true, true) => selected.into_iter().filter(|item| *item != id).collect(),
                    (false, true) => selected.into_iter().chain([id]).collect(),
                    (false, false) => [id].into(),
                };
                let items = self.select_vector_items(layer, items)?;
                if items.contains(&id) {
                    let pos_locked = self.engine.document().is_position_locked(layer);
                    let copy = self.move_leaves_copy();
                    let motion_items = self
                        .engine
                        .document()
                        .scene()
                        .vector_layer(layer)
                        .map(|o| super::text_balloon::motion_items_with_balloon_texts(o, &items))
                        .unwrap_or_else(|| items.clone());
                    if !pos_locked {
                        self.engine.backend_mut().set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: motion_items.clone(), transform: translation([0.; 2]) }));
                    }
                    let tap_item = (!adding && !alt).then_some(id);
                    let tap_local = tap_item.map(|_| (local, reach));
                    self.vector_moves.gesture = Some(Gesture::Drag { layer, items, motion_items, start: point, offset: [0.; 2], nudge: None, copy, original: None, narrow, moved: false, tap_item, tap_local, narrowed_from, previous_working: None });
                }
                Ok(true)
            }
            PenPhase::Move | PenPhase::Up => {
                let modifiers = self.interaction.modifiers;
                let drag_threshold = self.vector_drag_threshold();
                if event.phase == PenPhase::Move {
                    self.vector_taps.sequence.moved(dev, event.device_id, tap_pos, event.timestamp_ns);
                }
                let Some(gesture) = &mut self.vector_moves.gesture else { return Ok(false) };
                if let Gesture::Bracket { end, foot, start, moved } = gesture {
                    *moved |= distance(*start, point) > drag_threshold;
                    let slides = moved.then_some((*end, [point[0] + foot[0], point[1] + foot[1]]));
                    if let Some((end, foot)) = slides { self.slide_selected_text(end, foot)?; }
                    if event.phase == PenPhase::Up { self.finish_vector_move(None)?; }
                    return Ok(true);
                }
                let mut motion = None;
                let mut clear_click = false;
                let mut apply_transform = false;
                let mut refused_drag = None;
                let mut start_copy = None;
                match gesture {
                    Gesture::Drag { layer, items, motion_items, start, offset, copy, original, moved, .. } => {
                        *offset = [point[0] - start[0], point[1] - start[1]];
                        if offset[0].hypot(offset[1]) > drag_threshold {
                            *moved = true;
                            clear_click = true;
                            if self.engine.document().is_position_locked(*layer) {
                                refused_drag = Some(*layer);
                            } else if *copy && original.is_none() {
                                start_copy = Some((*layer, items.clone()));
                            }
                        }
                        if (!*copy || *moved) && refused_drag.is_none() && start_copy.is_none() && !self.engine.document().is_position_locked(*layer) {
                            motion = Some(layer_render::VectorMotion { owner: *layer, items: motion_items.clone(), transform: translation(*offset) });
                        }
                    }
                    Gesture::Marquee { end, .. } => *end = point,
                    Gesture::Bracket { .. } => (),
                    Gesture::Transform { press, latest, delta, tap_item, strayed, .. } => {
                        let mut active = true;
                        if tap_item.is_some() {
                            if (point[0] - press[0]).hypot(point[1] - press[1]) > drag_threshold {
                                *strayed = true;
                                clear_click = true;
                            }
                            active = *strayed || delta.is_some();
                        } else if point == *press {
                            active = delta.is_some();
                        }
                        if active {
                            if event.phase == PenPhase::Move { *latest = Some((point, modifiers)); } else { apply_transform = true; }
                        }
                    }
                }
                if let Some(layer) = refused_drag {
                    self.cancel_vector_move();
                    if let Some((lock, holder)) = self.engine.document().position_lock_holder(layer) {
                        return Err(super::notices::lock_holder_text(self.engine.document(), lock, holder, MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED, self.localization()).to_string());
                    }
                }
                if let Some((layer, items)) = start_copy {
                    let (copies, orig) = match self.preview_vector_copies(layer, &items) {
                        Ok(pair) => pair,
                        Err(err) => { self.cancel_vector_move(); return Err(err); }
                    };
                    let copy_motion = self.engine.document().scene().vector_layer(layer)
                        .map(|o| super::text_balloon::motion_items_with_balloon_texts(o, &copies))
                        .unwrap_or_else(|| copies.clone());
                    if let Some(Gesture::Drag { items, motion_items, offset, original, .. }) = &mut self.vector_moves.gesture {
                        *items = copies;
                        *motion_items = copy_motion.clone();
                        *original = orig;
                        motion = Some(layer_render::VectorMotion { owner: layer, items: copy_motion, transform: translation(*offset) });
                    }
                }
                if clear_click { self.vector_taps.clear_sequence(); }
                if apply_transform { self.transform_vector_items(point, modifiers); }
                if event.phase == PenPhase::Up { return self.finish_vector_move(Some((dev, event.device_id, tap_pos, event.timestamp_ns))).map(|()| true); }
                if let Some(motion) = motion { self.engine.backend_mut().set_vector_motion(Some(motion)); }
                Ok(true)
            }
            PenPhase::Cancel => {
                self.vector_taps.clear_sequence();
                Ok(self.cancel_vector_move())
            }
            _ => Ok(self.vector_moves.gesture.is_some()),
        }
    }
    fn preview_vector_copies(&mut self, layer: OccurrenceHandle, items: &BTreeSet<ItemId>) -> Result<(Arc<BTreeSet<ItemId>>, Option<VectorObject>), String> {
        let target_parent = self.vector_group_scope(layer).last().copied();
        let doc = self.engine.document();
        let object = doc.scene().vector_layer(layer).ok_or("The vector layer was removed")?.clone();
        let expanded = super::text_balloon::with_linked_balloon_texts(&object, items);
        let (copies, updated) = object.copy_items_into_parent(&expanded, &object, None, target_parent)?;
        let copies = super::text_balloon::without_linked_balloon_texts(&updated, copies);
        let edit = doc.vector_object_edit(layer, updated).map_err(|e| e.to_string())?;
        self.engine.preview_edit(edit).map_err(|e| e.to_string())?;
        Ok((Arc::new(copies), Some(object)))
    }
    fn restore_vector_original(&mut self, layer: OccurrenceHandle, original: Option<VectorObject>) -> Result<(), String> {
        let Some(original) = original else { return Ok(()) };
        let edit = self.engine.document().vector_object_edit(layer, original).map_err(|e| e.to_string())?;
        self.engine.preview_edit(edit).map_err(|e| e.to_string())
    }
    pub(super) fn vector_nudge(&mut self, key: &str, pressed: bool, allowed: bool, modifiers: Modifiers) -> Result<bool, String> {
        let held = match &self.vector_moves.gesture { Some(Gesture::Drag { nudge: Some(held), .. }) => Some(held.clone()), _ => None };
        if !pressed { return if held.as_deref() == Some(key) { self.finish_vector_move(None).map(|()| true) } else { Ok(false) }; }
        if allowed && key == "escape" && (self.cancel_text_path_choice() || self.cancel_balloon_pick()) { self.refresh_tools(); return Ok(true); }
        if allowed && key == "escape" && held.is_some() { return Ok(self.cancel_vector_move()); }
        if allowed && !modifiers.command && !modifiers.alt && !modifiers.shift && self.vector_moves.gesture.is_none() && !self.quiet_preview_active() && self.editing_vector_layer().is_some() {
            if key == "escape" && self.layer_interaction.tool == LayerCanvasTool::EditPoints {
                return self.object_tool(LayerCanvasTool::Move).map(|()| true);
            }
            if key == "escape" && self.layer_interaction.tool == LayerCanvasTool::Move && self.leave_vector_group()? {
                return Ok(true);
            }
            if self.selected_vector_items().is_some() {
                match (key, self.layer_interaction.tool) {
                    ("enter", LayerCanvasTool::Move) if self.only_texts_selected() => return self.edit_selected_text().map(|()| true),
                    ("enter", LayerCanvasTool::Move) if let Some((layer, group)) = self.selected_single_group() => {
                        return self.enter_vector_group(layer, group, None).map(|()| true);
                    }
                    ("enter", LayerCanvasTool::Move) => return self.object_tool(LayerCanvasTool::EditPoints).map(|()| true),
                    ("escape", LayerCanvasTool::Move) if self.finger.object.is_none() => return self.deselect_vector_items().map(|()| true),
                    _ => {}
                }
            }
        }
        let step = if modifiers.shift { 10. } else { 1. };
        let delta = match key { "arrowleft" => [-step, 0.], "arrowright" => [step, 0.], "arrowup" => [0., -step], "arrowdown" => [0., step], _ => return Ok(false) };
        if !allowed || modifiers.command || modifiers.alt || (self.vector_moves.gesture.is_some() && held.is_none()) || self.vector_move_layer().is_none() || !self.vector_paths_editable() { return Ok(false); }
        if held.as_deref().is_some_and(|held| held != key) { self.finish_vector_move(None)?; }
        let selection = self.selected_vector_items().cloned().ok_or("Select paths first")?;
        if let Some((lock, holder)) = self.engine.document().position_lock_holder(selection.layer) {
            self.notify_lock_refusal(lock, holder, MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED);
            return Ok(true);
        }
        let motion_items = self.engine.document().scene().vector_layer(selection.layer)
            .map(|o| super::text_balloon::motion_items_with_balloon_texts(o, &selection.items))
            .unwrap_or_else(|| selection.items.clone());
        let gesture = self.vector_moves.gesture.get_or_insert_with(|| Gesture::Drag { layer: selection.layer, items: selection.items.clone(), motion_items, start: [0.; 2], offset: [0.; 2], nudge: None, copy: false, original: None, narrow: None, moved: true, tap_item: None, tap_local: None, narrowed_from: None, previous_working: None });
        let Gesture::Drag { layer, motion_items, offset, nudge, .. } = gesture else { return Ok(false) };
        *nudge = Some(key.into());
        *offset = [offset[0] + delta[0], offset[1] + delta[1]];
        let motion = layer_render::VectorMotion { owner: *layer, items: motion_items.clone(), transform: translation(*offset) };
        self.engine.backend_mut().set_vector_motion(Some(motion));
        Ok(true)
    }
    pub(super) fn cancel_vector_move(&mut self) -> bool {
        let balloon_cancelled = self.cancel_balloon_handle_drag();
        let Some(gesture) = self.vector_moves.gesture.take() else { return balloon_cancelled };
        self.vector_taps.clear_sequence();
        self.engine.backend_mut().set_vector_motion(None);
        match gesture {
            Gesture::Drag { layer, original, previous_working, .. } => {
                let _ = self.restore_vector_original(layer, original);
                if let Some((previous, scope)) = previous_working {
                    let _ = self.engine.preview_edit(Edit::Working(previous));
                    self.vector_moves.group_scope = scope;
                }
            }
            Gesture::Bracket { moved: true, .. } => { self.cancel_pending_text_edit(); }
            Gesture::Transform { .. } if self.text_edits.has_pending_move() => { self.cancel_pending_text_edit(); }
            _ => (),
        }
        self.layer_interaction.changed = true;
        true
    }
    fn complete_vector_move_tap(
        &mut self,
        layer: OccurrenceHandle,
        release: Option<(contact_gestures::TapDevice, u64, [f32; 2], u64)>,
        tap_item: Option<ItemId>,
        tap_local: Option<([f64; 2], f64)>,
        narrowed_from: Option<BTreeSet<ItemId>>,
        record_miss: bool,
    ) -> Result<(), String> {
        let (Some((dev, source_id, pos, up_ns)), Some(item)) = (release, tap_item) else {
            self.vector_taps.clear_sequence();
            return Ok(());
        };
        if self.vector_taps.sequence.up(dev, source_id, pos, up_ns, true).is_some() {
            return self.enter_vector_edit_points(layer, item, tap_local);
        }
        if record_miss && self.vector_taps.sequence.seed_key() == Some(&VectorTapKey::Path(layer, item)) {
            self.vector_taps.narrowed_from = narrowed_from;
        } else {
            self.vector_taps.clear_sequence();
        }
        Ok(())
    }
    fn finish_vector_move(&mut self, release: Option<(contact_gestures::TapDevice, u64, [f32; 2], u64)>) -> Result<(), String> {
        let Some(mut gesture) = self.vector_moves.gesture.take() else { return Ok(()) };
        let mut rollback = match &mut gesture {
            Gesture::Drag { layer, original, .. } => original.take().map(|o| (*layer, o)),
            _ => None,
        };
        let copied = rollback.is_some();
        let result = match gesture {
            Gesture::Drag { layer, narrow: Some(target), moved: false, tap_item, tap_local, narrowed_from, .. } => (|| {
                self.select_vector_items(layer, [target].into())?;
                self.complete_vector_move_tap(layer, release, tap_item, tap_local, narrowed_from, true)
            })(),
            Gesture::Drag { layer, items, offset, copy, moved, previous_working, .. } if offset != [0.; 2] && (!copy || moved) => (|| {
                self.vector_taps.clear_sequence();
                if let Some((lock, holder)) = self.engine.document().position_lock_holder(layer) {
                    if let Some((previous, scope)) = previous_working {
                        let _ = self.engine.preview_edit(Edit::Working(previous));
                        self.vector_moves.group_scope = scope;
                    }
                    return Err(super::notices::lock_holder_text(self.engine.document(), lock, holder, MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED, self.localization()).to_string());
                }
                let object = self.engine.document().scene().vector_layer(layer).ok_or("The vector layer was removed")?.clone();
                let local = object.layer_to_local_delta(Affine64([1., 0., 0., 1., offset[0], offset[1]]));
                let moved = object.transform_items(&items, local, true).map_err(str::to_string)?;
                let joined = self.try_join_dropped_balloon(&moved, &items);
                let (final_object, joined_target) = match joined {
                    Some((joined_obj, dst_id, body_key)) => (joined_obj, Some((dst_id, body_key))),
                    None => (moved, None),
                };
                if let Some((layer, original)) = rollback.take() { self.restore_vector_original(layer, Some(original))?; }
                let edit = self.engine.document().vector_object_edit(layer, final_object).map_err(|e| e.to_string())?;
                self.layer_edit(edit)?;
                if let Some((dst_id, body_key)) = joined_target {
                    self.set_active_balloon_body(layer, dst_id, body_key);
                    self.select_vector_items(layer, BTreeSet::from([dst_id]))?;
                } else if copied {
                    self.select_vector_items(layer, (*items).clone())?;
                }
                Ok(())
            })(),
            Gesture::Drag { layer, moved, tap_item, tap_local, narrowed_from, .. } => (|| {
                if moved {
                    self.vector_taps.clear_sequence();
                    return Ok(());
                }
                self.complete_vector_move_tap(layer, release, tap_item, tap_local, narrowed_from, true)
            })(),
            Gesture::Transform { layer, items, original, delta: Some(delta), .. } => (|| {
                self.vector_taps.clear_sequence();
                if self.text_edits.has_pending_move() { return self.commit_pending_text_edit().map(|_| ()); }
                let transformed = self.transformed_vector_items(layer, &original, &items, delta)?;
                if transformed == original { return Ok(()); }
                self.show_moved_object(layer, original, transformed, TextEditMode::Commit)
            })(),
            Gesture::Transform { layer, tap_item, tap_local, strayed, .. } => {
                if strayed {
                    self.vector_taps.clear_sequence();
                    Ok(())
                } else {
                    self.complete_vector_move_tap(layer, release, tap_item, tap_local, None, false)
                }
            }
            Gesture::Bracket { moved, .. } => if moved { self.commit_pending_text_edit().map(|_| ()) } else { Ok(()) },
            Gesture::Marquee { layer, start, end, adding } => {
                self.vector_taps.clear_sequence();
                let reach = self.vector_drag_threshold();
                let scope = self.vector_group_scope(layer);
                let doc = self.engine.document();
                let offset = doc.scene().occurrence_offset64(layer);
                let area = [start[0].min(end[0]) - offset[0], start[1].min(end[1]) - offset[1], start[0].max(end[0]) - offset[0], start[1].max(end[1]) - offset[1]];
                let swept = area[2] - area[0] > reach || area[3] - area[1] > reach;
                let found: BTreeSet<ItemId> = match doc.scene().vector_layer(layer) {
                    Some(object) if swept => {
                        let raw = self.with_vector_index(layer, |idx| idx.within(object, area));
                        object.direct_children_in_scope(&raw, &scope)
                    }
                    _ => BTreeSet::new(),
                };
                let kept = if adding { self.selected_vector_items().map(|s| (*s.items).clone()).unwrap_or_default() } else { BTreeSet::new() };
                self.select_vector_items(layer, kept.into_iter().chain(found).collect()).map(|_| ())
            }
        };
        if let Some((layer, original)) = rollback {
            let _ = self.restore_vector_original(layer, Some(original));
        }
        self.engine.backend_mut().set_vector_motion(None);
        self.layer_interaction.changed = true;
        result
    }
    pub(super) fn selected_open_lines(&self, layer: OccurrenceHandle, point: [f64; 2], reach: f64) -> impl Iterator<Item = OpenLine> + use<R> {
        let selection = self.selected_vector_items().filter(|selection| selection.layer == layer);
        let selected = self.engine.document().scene().vector_layer(layer).zip(selection)
            .map(|(object, selection)| (object.transform(), object.selected(&selection.items)));
        let mut found: Vec<_> = selected.iter().flat_map(|(transform, paths)| paths.iter().flat_map(move |path| path.geometry.subpaths().iter().enumerate().filter_map(move |(subpath, line)| {
            let [start, end] = line.open_ends()?;
            let [start, end] = [transform.map(start), transform.map(end)];
            let at_end = distance(end, point) <= distance(start, point);
            let [near, far] = if at_end { [end, start] } else { [start, end] };
            if distance(near, point) > reach { return None; }
            Some(OpenLine { path: path.released().ok()?.swap_remove(subpath), subpath, at_end, near, far })
        }))).collect();
        found.sort_by(|a, b| distance(a.near, point).total_cmp(&distance(b.near, point)));
        found.into_iter()
    }
    fn continued_paths(&self, layer: OccurrenceHandle, path: &PathItem, symmetry: Option<layer_core::Symmetry>, continues: OpenLine, close: bool) -> Result<(BTreeSet<ItemId>, Vec<PathItem>), String> {
        let object = self.engine.document().scene().vector_layer(layer).ok_or("The vector layer was removed")?;
        let inverse = object.inverse_transform();
        let identity = object.transform().is_identity();
        let tolerance = JOIN_TOLERANCE_PX * self.document_per_surface_pixel();
        let local_tolerance = tolerance * inverse.max_scale();
        let far = Point { x: continues.far[0] as f32, y: continues.far[1] as f32 };
        let mut continues = Some(continues);
        let (mut longer, mut added) = (BTreeMap::new(), Vec::new());
        for (copy, path) in layer_core::SymmetryCopy::all(symmetry).zip(path_copies(path, symmetry)?) {
            let far = copy.point(far);
            let far = [far.x.into(), far.y.into()];
            let twin = || self.selected_open_lines(layer, path.open_ends()?[0], tolerance).filter(|line| !longer.contains_key(&(line.path.id, line.subpath)))
                .min_by(|a, b| { let gap = |line: &OpenLine| distance(line.far, far); gap(a).total_cmp(&gap(b)) });
            let line = continues.take().or_else(twin);
            let local_path = if identity { path } else { path.transformed(inverse, true)? };
            let Some(line) = line else {
                let local_far = inverse.map(far);
                added.push((if close { local_path.reaching(local_far)? } else { local_path }, copy.mirrored()));
                continue;
            };
            let whole = line.path.joined_ends(&local_path, line.at_end, false, local_tolerance)?;
            longer.insert((line.path.id, line.subpath), (if close { whole.closed()? } else { whole }, copy.mirrored()));
        }
        let touched: BTreeSet<_> = longer.keys().map(|(id, _)| *id).collect();
        let mut parts = Vec::new();
        for path in object.selected(&touched) {
            let mut lines: Vec<_> = path.released()?.into_iter().enumerate().map(|(subpath, line)| longer.remove(&(path.id, subpath)).unwrap_or((line, false))).collect();
            parts.push(if lines.len() == 1 { lines.remove(0) } else { (PathItem { fill_rule: path.fill_rule, ..one_path(lines)? }, false) });
        }
        Ok((touched, joined_overlaps(parts.into_iter().chain(added).collect())?))
    }
    pub(super) fn add_paths(&mut self, layer: OccurrenceHandle, path: PathItem, symmetry: Option<layer_core::Symmetry>, continues: Option<OpenLine>, close: bool) -> Result<BTreeSet<ItemId>, String> {
        let (touched, paths) = match continues {
            Some(line) => self.continued_paths(layer, &path, symmetry, line, close)?,
            None => {
                let object = self.engine.document().scene().vector_layer(layer).ok_or("The vector layer was removed")?;
                let drawn = object.into_local_paths(drawn_paths(&path, symmetry)?)?;
                (BTreeSet::new(), drawn)
            }
        };
        let document = self.engine.document();
        let object = document.scene().vector_layer(layer).ok_or("The vector layer was removed")?;
        let drawn = paths.iter().map(|path| path.id).collect();
        let (longer, added): (Vec<_>, Vec<_>) = paths.into_iter().partition(|path| touched.contains(&path.id));
        let mut changes: BTreeMap<_, _> = touched.iter().filter_map(|id| Some((object.find(*id)?, None))).collect();
        for path in longer { changes.insert(object.find(path.id).ok_or("The path was removed")?, Some(path)); }
        let replaced = object.edit_paths_tree(changes).map_err(str::to_string)?;
        let edit = document.vector_object_edit(layer, replaced.insert_front(added.into_iter().map(Record::Path).collect())).map_err(|e| e.to_string())?;
        self.layer_edit(edit)?;
        Ok(drawn)
    }
    pub(super) fn deselect_vector_items(&mut self) -> Result<(), String> {
        self.vector_taps.clear_sequence();
        let mut working = self.engine.document().working.clone();
        working.vector_items = None;
        working.selection = None;
        self.layer_edit(Edit::Working(working))?;
        self.layer_interaction.changed = true;
        Ok(())
    }
    pub(super) fn vector_command_enabled(&self, id: CommandId) -> Option<bool> {
        let layer = self.single_vector_layer()?;
        let idle = self.require_document_idle().is_ok();
        let selected = self.selected_vector_items().is_some();
        Some(match id {
            CommandId::SelectAll if self.has_pickable_vector_items(layer) => idle,
            CommandId::Deselect if selected => idle,
            CommandId::ClearSelected if selected => idle && self.vector_paths_editable(),
            CommandId::ScaleRotate => idle && !self.engine.document().is_position_locked(layer),
            CommandId::TransformFlipHorizontal | CommandId::TransformFlipVertical
            | CommandId::TransformRotateLeft | CommandId::TransformRotateRight => idle && self.vector_paths_editable() && !self.engine.document().is_position_locked(layer),
            CommandId::BendText | CommandId::DistortText => idle && self.text_shape_enabled(id),
            CommandId::TextOnPath | CommandId::FlipTextSide => idle && self.text_path_refusal(id).is_ok(),
            CommandId::ConvertToPointText | CommandId::ConvertToTextBox | CommandId::ConvertToPaths => idle && self.text_convert_refusal(id).is_ok(),
            CommandId::EditPoints if self.selected_text_on_path() => idle && self.text_curve(layer).is_some(),
            CommandId::EditPoints if self.finger_object_tool() == LayerCanvasTool::Move && self.selected_single_group().is_some() => idle && self.vector_paths_editable(),
            CommandId::EditPoints if self.finger_object_tool() == LayerCanvasTool::Move && self.selected_only_groups() => false,
            CommandId::GroupObjects => idle && self.vector_paths_editable() && self.selected_vector_object().is_some_and(|(o, s)| if o.has_tree_or_text() { super::text_balloon::can_group_selection(o, &s.items) } else { s.items.len() >= 2 }),
            CommandId::UngroupObjects => idle && self.vector_paths_editable() && self.selected_vector_object().is_some_and(|(o, s)| o.has_groups() && o.topmost_items(&s.items).into_iter().any(|id| o.can_ungroup(id))),
            CommandId::DuplicateVectorPaths => idle && self.vector_paths_editable(),
            CommandId::ReversePath | CommandId::SimplifyPaths => idle && self.vector_paths_editable() && self.selected_path_facts().is_some_and(|p| p.count > 0),
            CommandId::SmoothPoints | CommandId::CornerPoints => {
                idle && self.vector_paths_editable() && self.vector_point_anchor_kinds().is_some()
            }
            CommandId::JoinPaths | CommandId::ClosePath | CommandId::MakeCompoundPath | CommandId::ReleaseCompoundPath => idle && self.vector_paths_editable() && {
                let paths = self.selected_path_facts().unwrap_or_default();
                match id {
                    CommandId::JoinPaths => (paths.count == 1 && paths.closable) || (paths.count == 2 && paths.joinable == 2),
                    CommandId::ClosePath => paths.closable,
                    CommandId::MakeCompoundPath => paths.count > 1,
                    _ => paths.compound,
                }
            },
            CommandId::SplitPath => idle && self.vector_paths_editable() && self.vector_points_split(),
            _ => return None,
        })
    }
    pub(super) fn vector_command_selected(&self, id: CommandId) -> bool {
        match id {
            CommandId::ScaleRotate => {
                if self.fixed_settings_presented() {
                    self.layer_interaction.vector_transform_return.is_some()
                        && self.single_vector_layer().is_some()
                        && self.layer_interaction.tool == LayerCanvasTool::Move
                } else {
                    self.single_vector_layer().is_some()
                        && matches!(self.layer_interaction.tool, LayerCanvasTool::Move | LayerCanvasTool::EditPoints)
                }
            }
            CommandId::SmoothPoints => self.vector_point_anchor_kinds().is_some_and(|(smooth, _)| smooth),
            CommandId::CornerPoints => self.vector_point_anchor_kinds().is_some_and(|(_, corner)| corner),
            _ => false,
        }
    }
    pub(super) fn vector_disabled_reason(&self, id: CommandId) -> Option<Arc<str>> {
        let layer = self.single_vector_layer()?;
        if self.vector_command_enabled(id)? || self.require_document_idle().is_err() { return None; }
        let doc = self.engine.document();
        let l = self.localization();
        if matches!(id, CommandId::BendText | CommandId::DistortText) { return self.text_shape_refusal(id).map(|reason| l.text(reason)); }
        if id == CommandId::EditPoints && self.selected_text_on_path() { return Some(l.text(MessageId::TEXT_RESET_SHAPE_FIRST)); }
        if matches!(id, CommandId::TextOnPath | CommandId::FlipTextSide) { return self.text_path_refusal(id).err().flatten().map(|reason| l.text(reason)); }
        if CONVERSIONS.contains(&id) { return self.text_convert_refusal(id).err().flatten().map(|reason| l.text(reason)); }
        if matches!(id, CommandId::ScaleRotate | CommandId::TransformFlipHorizontal | CommandId::TransformFlipVertical | CommandId::TransformRotateLeft | CommandId::TransformRotateRight)
            && let Some((lock, holder)) = doc.position_lock_holder(layer)
        {
            return Some(super::notices::lock_holder_text(doc, lock, holder, MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED, l));
        }
        Some(l.text(if doc.is_locked(layer) { MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED }
            else if self.selected_vector_items().is_none() { MessageId::COMMANDS_SELECT_PATHS_ON_A_VECTOR_LAYER }
            else {
                match id {
                    CommandId::GroupObjects => MessageId::COMMANDS_SELECT_ITEMS_TO_GROUP,
                    CommandId::UngroupObjects => if self.selected_vector_object().is_some_and(|(o, s)| o.has_groups() && o.topmost_items(&s.items).into_iter().any(|id| o.is_group(id) && !o.can_ungroup(id))) {
                        MessageId::COMMANDS_GROUP_CANNOT_UNGROUP
                    } else {
                        MessageId::COMMANDS_SELECT_A_GROUP_TO_UNGROUP
                    },
                    CommandId::JoinPaths => MessageId::COMMANDS_SELECT_OPEN_PATHS_TO_JOIN,
                    CommandId::ClosePath => MessageId::COMMANDS_SELECT_AN_OPEN_PATH_TO_CLOSE,
                    CommandId::SplitPath => MessageId::COMMANDS_SELECT_AN_ANCHOR_INSIDE_A_PATH_TO_SPLIT,
                    CommandId::MakeCompoundPath => MessageId::COMMANDS_SELECT_PATHS_TO_MAKE_A_COMPOUND_PATH,
                    CommandId::ReleaseCompoundPath => MessageId::COMMANDS_SELECT_A_COMPOUND_PATH_TO_RELEASE,
                    CommandId::SmoothPoints | CommandId::CornerPoints => MessageId::COMMANDS_SELECT_POINTS_FIRST,
                    _ => return None,
                }
            }))
    }
    pub(super) fn vector_command_label(&self, id: CommandId) -> Option<Arc<str>> {
        match id {
            CommandId::ClearSelected if self.selected_vector_items().is_some() => {
                Some(self.localization().text(MessageId::COMMANDS_DELETE_SELECTED_PATHS))
            }
            CommandId::DuplicateVectorPaths if self.only_texts_selected() || self.selected_only_groups() => {
                Some(self.localization().text(MessageId::RESOURCES_LAYER_MENU_DUPLICATE))
            }
            _ => None,
        }
    }
    fn has_pickable_vector_items(&self, layer: OccurrenceHandle) -> bool {
        let scope = self.vector_group_scope(layer);
        self.engine.document().scene().vector_layer(layer)
            .is_some_and(|object| object.has_pickable_in_scope(&scope))
    }
    fn pickable_vector_items(&self, layer: OccurrenceHandle) -> BTreeSet<ItemId> {
        let scope = self.vector_group_scope(layer);
        self.engine.document().scene().vector_layer(layer)
            .map(|object| object.pickable_children_in_scope(&scope))
            .unwrap_or_default()
    }
    pub(super) fn vector_command(&mut self, id: CommandId) -> Option<Result<(), String>> {
        let layer = self.single_vector_layer()?;
        if !self.vector_command_enabled(id)? {
            return Some(Err(self.vector_disabled_reason(id).map_or_else(|| self.localization().text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET).to_string(), |reason| reason.to_string())));
        }
        let quarter = |linear: [f64; 4]| move |pivot: [f64; 2]| about(pivot, linear);
        let turn = match id {
            CommandId::TransformFlipHorizontal => Some(quarter([-1., 0., 0., 1.])),
            CommandId::TransformFlipVertical => Some(quarter([1., 0., 0., -1.])),
            CommandId::TransformRotateLeft => Some(quarter([0., -1., 1., 0.])),
            CommandId::TransformRotateRight => Some(quarter([0., 1., -1., 0.])),
            _ => None,
        };
        Some(match (id, turn) {
            (_, Some(turn)) => (|| {
                let frame = self.vector_frame().ok_or("Select paths first")?;
                let items = self.selected_vector_items().ok_or("Select paths first")?.items.clone();
                let doc = self.engine.document();
                let [ox, oy] = doc.scene().occurrence_offset64(layer);
                let object = doc.scene().vector_layer(layer).ok_or("The vector layer was removed")?;
                let local = object.layer_to_local_delta(translation([-ox, -oy]).compose(turn(frame.pivot)).compose(translation([ox, oy])));
                let turned = object.transform_items(&items, local, true).map_err(str::to_string)?;
                if turned == *object { return Ok(()); }
                let object = object.clone();
                self.show_moved_object(layer, object, turned, TextEditMode::Commit)
            })(),
            (CommandId::SelectAll, _) => {
                let all = self.pickable_vector_items(layer);
                self.select_vector_items(layer, all).and_then(|_| self.object_tool(LayerCanvasTool::Move))
            }
            (CommandId::Deselect, _) => self.deselect_vector_items(),
            (CommandId::ScaleRotate, _) => (|| {
                if self.fixed_settings_presented()
                    && let Some((orig, prev)) = self.layer_interaction.vector_transform_return.take()
                    && orig == layer
                    && self.layer_interaction.tool == LayerCanvasTool::Move
                {
                    return self.layer_action(LayerAction::Tool { tool: prev });
                }
                let previous = self.layer_interaction.tool;
                if self.selected_vector_items().is_none() {
                    let all = self.pickable_vector_items(layer);
                    if !all.is_empty() {
                        self.select_vector_items(layer, all)?;
                    }
                }
                self.object_tool(LayerCanvasTool::Move)?;
                if self.fixed_settings_presented() && previous != LayerCanvasTool::Move {
                    self.layer_interaction.vector_transform_return = Some((layer, previous));
                    self.refresh_tools();
                }
                Ok(())
            })(),
            (CommandId::EditPoints, _) if self.finger_object_tool() == LayerCanvasTool::Move && let Some((group_layer, group_id)) = self.selected_single_group() => {
                self.enter_vector_group(group_layer, group_id, None)
            }
            (CommandId::GroupObjects, _) => (|| {
                let items = self.selected_vector_items().ok_or("Select paths first")?.items.clone();
                let object = self.engine.document().scene().vector_layer(layer).ok_or("The vector layer was removed")?;
                let expanded = super::text_balloon::with_linked_balloon_texts(object, &items);
                let (grouped, group_id) = object.group_items(&expanded).map_err(str::to_string)?;
                self.apply_vector_object_and_select(layer, grouped, BTreeSet::from([group_id]))
            })(),
            (CommandId::UngroupObjects, _) => (|| {
                let items = self.selected_vector_items().ok_or("Select paths first")?.items.clone();
                let object = self.engine.document().scene().vector_layer(layer).ok_or("The vector layer was removed")?;
                let (ungrouped, parts) = object.ungroup_items(&items).map_err(str::to_string)?;
                let select = super::text_balloon::without_linked_balloon_texts(&ungrouped, parts);
                self.apply_vector_object_and_select(layer, ungrouped, select)
            })(),
            (CommandId::DuplicateVectorPaths, _) => (|| {
                let items = self.selected_vector_items().ok_or("Select paths first")?.items.clone();
                let target_parent = self.vector_group_scope(layer).last().copied();
                let object = self.engine.document().scene().vector_layer(layer).ok_or("The vector layer was removed")?;
                let expanded = super::text_balloon::with_linked_balloon_texts(object, &items);
                let (copies, updated) = object.copy_items_into_parent(&expanded, object, None, target_parent)?;
                if copies.is_empty() { return Ok(()); }
                let select = super::text_balloon::without_linked_balloon_texts(&updated, copies);
                self.apply_vector_object_and_select(layer, updated, select)
            })(),
            (CommandId::SmoothPoints, _) => self.set_selected_vector_point_kind(true),
            (CommandId::CornerPoints, _) => self.set_selected_vector_point_kind(false),
            (CommandId::SimplifyPaths, _) => self.open_simplify_paths(),
            (CommandId::BendText | CommandId::DistortText, _) => self.open_text_shape(id),
            (CommandId::TextOnPath | CommandId::FlipTextSide, _) => self.text_path_command(id),
            (CommandId::ConvertToPointText | CommandId::ConvertToTextBox | CommandId::ConvertToPaths, _) => self.convert_text(id),
            (CommandId::JoinPaths | CommandId::ClosePath | CommandId::SplitPath | CommandId::ReversePath | CommandId::MakeCompoundPath | CommandId::ReleaseCompoundPath, _) => self.vector_path_operation(layer, id),
            _ => return None,
        })
    }
    fn vector_path_operation(&mut self, layer: OccurrenceHandle, id: CommandId) -> Result<(), String> {
        let items = self.selected_vector_items().ok_or("Select paths first")?.items.clone();
        let tolerance = JOIN_TOLERANCE_PX * self.document_per_surface_pixel();
        let cuts = if id == CommandId::SplitPath { self.take_selected_vector_points() } else { Default::default() };
        let object = self.engine.document().scene().vector_layer(layer).ok_or("The vector layer was removed")?;
        let join_tolerance = tolerance * object.inverse_transform().max_scale();
        let Some((changed, selection)) = (match id {
            CommandId::JoinPaths => object.join_paths(&items, join_tolerance)?.map(|(o, id)| (o, BTreeSet::from([id]))),
            CommandId::MakeCompoundPath => object.compound_paths(&items)?.map(|(o, id)| (o, BTreeSet::from([id]))),
            CommandId::ReleaseCompoundPath => object.release_paths(&items)?,
            CommandId::SplitPath => object.split_paths(&cuts)?,
            CommandId::ClosePath => object.map_paths(&items, |path| path.can_close().then(|| path.closed()).transpose())?.map(|o| (o, (*items).clone())),
            _ => object.map_paths(&items, |path| path.reversed().map(|reversed| (reversed != *path).then_some(reversed)))?.map(|o| (o, (*items).clone())),
        }) else { return Ok(()) };
        let edit = self.engine.document().vector_object_edit(layer, changed).map_err(|e| e.to_string())?;
        self.layer_edit(edit)?;
        self.select_vector_items(layer, selection).map(|_| ())
    }
    pub(super) fn vector_tool_context_changed(&mut self) -> bool {
        let context = (
            self.selected_vector_items().is_some(),
            self.vector_erasing_layer(false).is_some(),
            self.selected_vector_outline_width().map(f32::to_bits),
            self.editing_vector_layer().map(|l| self.vector_group_scope(l).len()).unwrap_or(0),
        );
        std::mem::replace(&mut self.vector_moves.context, context) != context
    }
    pub(super) fn vector_paths_editable(&self) -> bool {
        self.selected_vector_items().is_some_and(|selection| !self.engine.document().is_locked(selection.layer))
    }
    pub(super) fn arrange_vector_items(&mut self, arrange: layer_core::authored::vector::Arrange) -> Result<(), String> {
        let Some(selection) = self.selected_vector_items().cloned() else { return Ok(()) };
        let doc = self.engine.document();
        let object = doc.scene().vector_layer(selection.layer).ok_or("The vector layer was removed")?;
        let arranged = object.arrange(&selection.items, arrange);
        if arranged.same_root(object) { return Ok(()); }
        let edit = doc.vector_object_edit(selection.layer, arranged).map_err(|e| e.to_string())?;
        self.layer_edit(edit)
    }
    pub(super) fn delete_selected_vector_items(&mut self) -> Result<bool, String> {
        let Some(selection) = self.selected_vector_items().cloned() else { return Ok(false) };
        let doc = self.engine.document();
        let object = doc.scene().vector_layer(selection.layer).ok_or("The vector layer was removed")?;
        let expanded = super::text_balloon::with_linked_balloon_texts(object, &selection.items);
        let removed = object.remove_items(&expanded).map_err(str::to_string)?;
        let edit = doc.vector_object_edit(selection.layer, removed).map_err(|e| e.to_string())?;
        self.layer_edit(edit)?;
        Ok(true)
    }
    fn append_lit_vector_target(&self, layer: OccurrenceHandle, target: ItemId, segments: &mut Vec<CursorSegment>) {
        let doc = self.engine.document();
        let Some(object) = doc.scene().vector_layer(layer) else { return };
        let [ox, oy] = doc.scene().occurrence_offset64(layer);
        if !object.has_tree_or_text() {
            let Some(path) = object.path_item(target) else { return };
            self.append_lit_path(&path.geometry, translation([ox, oy]).compose(object.transform()), segments);
            return;
        }
        let ids = BTreeSet::from([target]);
        let paths = object.subtree_paths_with_transforms(&ids);
        let shift = translation([ox, oy]);
        for (_, path, plane) in &paths {
            self.append_lit_path(&path.geometry, shift.compose(*plane), segments);
        }
        if paths.is_empty() && object.is_group(target) && let Some([x0, y0, x1, y1]) = object.items_bounds(&ids) {
            let map = self.document_to_logical();
            let pt = |x: f64, y: f64| map(Point { x: (x + ox) as f32, y: (y + oy) as f32 });
            let corners = [pt(x0, y0), pt(x1, y0), pt(x1, y1), pt(x0, y1)];
            for i in 0..4 { segments.push(CursorSegment { from: corners[i], to: corners[(i + 1) % 4], distance: 0., marker: 1., scale: 1. }); }
        }
    }
    pub(super) fn append_hovered_vector_path(&self, layer: OccurrenceHandle, segments: &mut Vec<CursorSegment>) {
        if self.finger.object.is_some() { return; }
        let Some(event) = self.cursor.event.filter(|e| e.phase == PenPhase::Hover && e.tool != layer_engine::ToolKind::Finger) else { return };
        let doc = self.engine.document();
        let Some(object) = doc.scene().vector_layer(layer) else { return };
        let [ox, oy] = doc.scene().occurrence_offset64(layer);
        let doc_point = self.state.camera.input_transform().map(event.surface_position);
        let local = [f64::from(doc_point.x) - ox, f64::from(doc_point.y) - oy];
        let slop = self.vector_pick_reach(event.tool);
        let Some(pos) = self.with_vector_index(layer, |idx| idx.hit_position(object, local, slop)) else { return };
        if !object.has_tree_or_text() {
            let Some(path) = object.record(pos).and_then(layer_core::authored::vector::Record::path) else { return };
            self.append_lit_path(&path.geometry, translation([ox, oy]).compose(object.transform()), segments);
            return;
        }
        let Some(raw_id) = object.record(pos).and_then(layer_core::authored::vector::Record::id) else { return };
        let scope = self.vector_group_scope(layer);
        let target = if self.layer_interaction.tool == LayerCanvasTool::EditPoints {
            raw_id
        } else {
            let resolved = super::text_balloon::balloon_for_text(object, raw_id).map_or(raw_id, |(bid, _)| bid);
            let Some(child) = object.direct_child_in_scope(resolved, &scope) else { return };
            child
        };
        self.append_lit_vector_target(layer, target, segments);
    }
    pub(super) fn append_lit_path(&self, geometry: &PathGeometry, to_canvas: Affine64, segments: &mut Vec<CursorSegment>) {
        let map = self.document_to_logical();
        let point = |p: [f64; 2]| { let [x, y] = to_canvas.map(p); map(Point { x: x as f32, y: y as f32 }) };
        let tolerance = 0.5 / (f64::from(self.state.camera.zoom.max(1e-3)) * to_canvas.max_scale().max(1e-3));
        for segment in geometry.segments() {
            let mut last = point(segment.from);
            segment.flatten(tolerance, |p, _| {
                let next = point(p);
                segments.push(CursorSegment { from: last, to: next, distance: 0., marker: 1., scale: 1. });
                last = next;
            });
        }
    }
    pub(super) fn vector_selection_idle(&self) -> bool {
        self.text_shape.is_none()
            && !matches!(self.vector_moves.gesture, Some(Gesture::Drag { .. } | Gesture::Transform { .. } | Gesture::Marquee { .. }))
    }
    pub(super) fn append_vector_move_overlay(&self, segments: &mut Vec<CursorSegment>) {
        if self.finger.object.is_none()
            && self.vector_moves.gesture.is_none() && !self.objects.busy() && !self.trying()
            && let Some(event) = self.cursor.event.filter(|e| e.phase == PenPhase::Hover && e.tool != layer_engine::ToolKind::Finger)
            && self.object_move_picks_on_down(event.tool)
        {
            let p = self.state.camera.input_transform().map(event.surface_position);
            let point = [f64::from(p.x), f64::from(p.y)];
            if !self.object_selected_wins(point, event.tool)
                && let Some(CanvasObjectPick::Vector { layer, item, .. }) = self.pick_canvas_object(point, self.vector_pick_reach(event.tool), self.object_picks_all_layers())
            {
                self.append_lit_vector_target(layer, item, segments);
            }
        }
        if self.vector_move_layer().is_none() { return; }
        let map = self.document_to_logical();
        let point = |x: f64, y: f64| map(Point { x: x as f32, y: y as f32 });
        let mut rect = |[x0, y0, x1, y1]: [f64; 4]| {
            let corners = [point(x0, y0), point(x1, y0), point(x1, y1), point(x0, y1)];
            for i in 0..4 { segments.push(CursorSegment { from: corners[i], to: corners[(i + 1) % 4], distance: 0., marker: 0., scale: 1. }); }
        };
        if let Some(Gesture::Marquee { start, end, .. }) = &self.vector_moves.gesture {
            rect([start[0].min(end[0]), start[1].min(end[1]), start[0].max(end[0]), start[1].max(end[1])]);
            return;
        }
        let idle = self.vector_selection_idle();
        let frame = match &self.vector_moves.gesture {
            Some(Gesture::Transform { frame, delta, .. }) => delta.map_or(*frame, |delta| frame.moved(delta)),
            Some(Gesture::Drag { offset, .. }) => match self.vector_frame() { Some(frame) => frame.moved(translation(*offset)), None => return },
            _ if self.selected_single_balloon().is_some() => return,
            _ => match self.vector_frame() { Some(frame) => frame, None => return },
        };
        let corners = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]].map(|p| { let [x, y] = frame.unit.map(p); point(x, y) });
        for i in 0..4 { segments.push(CursorSegment { from: corners[i], to: corners[(i + 1) % 4], distance: 0., marker: 0., scale: 1. }); }
        if idle && self.vector_paths_editable() { frame.append_handles(f64::from(self.ruler_unit()), |[x, y]| point(x, y), false, segments); }
    }
}
