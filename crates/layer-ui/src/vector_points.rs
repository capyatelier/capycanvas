use super::{text_layout_queue::TextEditMode, vector_moves::VectorTapKey};
use super::*;
use layer_core::{Point, authored::vector::{Anchor, AnchorKind, AnchorRef, ItemId, PathGeometry, PathItem, Position, Record, SegmentHit, VectorObject}};
use layer_render::CursorSegment;
use std::{borrow::Cow, collections::{BTreeMap, BTreeSet}, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct PointRef { path: ItemId, at: AnchorRef }

#[derive(Clone, Copy)]
enum Part { Anchor(PointRef), Handle(PointRef, bool), Segment(ItemId, SegmentHit) }

#[derive(Clone)]
enum Gesture {
    Drag { layer: OccurrenceHandle, part: Part, press: [f64; 2], original: VectorObject, moved: bool, latest: Option<([f64; 2], Modifiers)>, edited: Option<BTreeMap<Position, PathItem>>, can_tap: bool },
    Marquee { layer: OccurrenceHandle, start: [f64; 2], end: [f64; 2], adding: bool },
}

#[derive(Clone, Default)]
pub(super) struct VectorPoints { gesture: Option<Gesture>, selected: BTreeSet<PointRef>, layer: Option<OccurrenceHandle>, geometries: BTreeMap<ItemId, Arc<PathGeometry>> }
impl VectorPoints {
    pub(super) fn gesturing(&self) -> bool { self.gesture.is_some() }
    pub(super) fn waiting(&self) -> bool { matches!(self.gesture, Some(Gesture::Drag { latest: Some(_), .. })) }
}

fn path_of(object: &VectorObject, id: ItemId) -> Option<&PathItem> { object.record(object.find(id)?)?.path() }
fn path_plane(object: &VectorObject, id: ItemId) -> layer_core::authored::Affine64 {
    if object.has_tree_or_text() { object.outer_placement(id).unwrap_or_else(|| object.transform()) } else { object.transform() }
}
fn anchor_of(object: &VectorObject, r: PointRef) -> Option<Anchor> {
    let subpath = path_of(object, r.path)?.geometry.subpaths().get(r.at.subpath as usize)?;
    ((r.at.anchor as usize) < subpath.len()).then(|| *subpath.anchor(r.at.anchor as usize))
}
pub(super) fn distance(a: [f64; 2], b: [f64; 2]) -> f64 { (a[0] - b[0]).hypot(a[1] - b[1]) }
fn bend_anchor(anchor: Anchor, outgoing: bool, push: [f64; 2]) -> Anchor {
    let current = if outgoing { anchor.out_handle() } else { anchor.in_handle() };
    let handle = [current[0] + push[0], current[1] + push[1]];
    let other = if outgoing { anchor.in_handle() } else { anchor.out_handle() };
    let (kind, other) = match anchor.kind {
        AnchorKind::SMOOTH | AnchorKind::SYMMETRIC => {
            let length = other[0].hypot(other[1]);
            let h = handle[0].hypot(handle[1]);
            let aligned = if h > 1e-9 && length > 0. { [-handle[0] / h * length, -handle[1] / h * length] } else { other };
            (AnchorKind::SMOOTH, aligned)
        }
        kind => (kind, other),
    };
    let (incoming, outgoing) = if outgoing { (other, handle) } else { (handle, other) };
    Anchor::new(anchor.point(), incoming, outgoing, kind)
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn points_layer(&self) -> Option<OccurrenceHandle> {
        self.editing_vector_layer().filter(|_| self.layer_interaction.tool == LayerCanvasTool::EditPoints)
    }
    pub(super) fn points_object(&self, layer: OccurrenceHandle) -> Option<Cow<'_, VectorObject>> {
        self.text_curve(layer)
            .or_else(|| self.balloon_body_curve(layer))
            .map(Cow::Owned)
            .or_else(|| self.engine.document().scene().vector_layer(layer).map(Cow::Borrowed))
    }
    fn put_points(&mut self, layer: OccurrenceHandle, updated: VectorObject) -> Result<(), String> {
        if self.text_curve(layer).is_some() { return self.reshape_text_curve(&updated, TextEditMode::Commit); }
        if self.balloon_body_curve(layer).is_some() { return self.reshape_balloon_body(&updated, TextEditMode::Commit); }
        let edit = self.engine.document().vector_object_edit(layer, updated).map_err(|e| e.to_string())?;
        self.layer_edit(edit)
    }
    pub(super) fn hash_vector_points_hits(&self, state: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        (self.vector_points.layer, &self.vector_points.selected).hash(state);
        for (id, g) in &self.vector_points.geometries { (id, Arc::as_ptr(g) as usize).hash(state); }
        if let Some(Gesture::Drag { edited: Some(edited), .. }) = &self.vector_points.gesture {
            (1u8, edited.len()).hash(state);
            for (pos, path) in edited {
                (pos, path.id).hash(state);
                for a in path.geometry.subpaths().iter().flat_map(|s| s.anchors()) {
                    (a.point().map(f64::to_bits), a.in_handle().map(f64::to_bits), a.out_handle().map(f64::to_bits)).hash(state);
                }
            }
        } else { 0u8.hash(state); }
    }

    pub(super) fn vector_points_hit_data(&self, object: &VectorObject) -> (Vec<[f64; 2]>, Vec<(PathItem, layer_core::authored::Affine64)>) {
        let handles = self.vector_points.selected.iter()
            .filter(|r| self.point_selected(object, **r)).filter_map(|r| anchor_of(object, *r).map(|a| (r.path, a)))
            .flat_map(|(path, a)| [(path, a.incoming(), a.in_handle()), (path, a.outgoing(), a.out_handle())])
            .filter(|(_, _, offset)| *offset != [0.; 2]).map(|(path, at, _)| path_plane(object, path).map(at)).collect();
        let paths = self.edited_paths(object).into_iter().map(|path| (path.clone(), path_plane(object, path.id))).collect();
        (handles, paths)
    }
    fn edited_paths<'a>(&'a self, object: &'a VectorObject) -> Vec<&'a PathItem> {
        let replaced = match &self.vector_points.gesture { Some(Gesture::Drag { edited: Some(edited), .. }) => Some(edited), _ => None };
        let mut paths: Vec<&PathItem> = self.selected_vector_items().map(|selection| object.selected_paths(&selection.items).into_iter()
            .map(|(position, path)| replaced.and_then(|replaced| replaced.get(&position)).unwrap_or(path)).collect()).unwrap_or_default();
        paths.sort_by_key(|path| path.id);
        paths
    }
    fn local_point(&self, layer: OccurrenceHandle, p: Point) -> [f64; 2] {
        let [ox, oy] = self.engine.document().scene().occurrence_offset64(layer);
        [f64::from(p.x) - ox, f64::from(p.y) - oy]
    }
    fn point_selected(&self, object: &VectorObject, r: PointRef) -> bool {
        self.vector_points.layer == self.points_layer() && self.vector_points.selected.contains(&r)
            && self.selected_vector_items().is_some_and(|selection| selection.items.contains(&r.path))
            && self.vector_points.geometries.get(&r.path).zip(path_of(object, r.path)).is_some_and(|(geometry, path)| Arc::ptr_eq(geometry, &path.geometry) || *geometry == path.geometry)
    }
    fn remember_vector_points(&mut self, layer: OccurrenceHandle) {
        self.vector_points.layer = Some(layer);
        self.vector_points.geometries = self.points_object(layer).map(|object| self.vector_points.selected.iter()
            .filter_map(|r| path_of(&object, r.path).map(|path| (r.path, path.geometry.clone()))).collect()).unwrap_or_default();
    }
    fn point_part(&self, object: &VectorObject, point: [f64; 2], line_reach: f64, handle_reach: super::transform_frame::HandleReach) -> Option<Part> {
        let handles = self.vector_points.selected.iter().filter(|r| self.point_selected(object, **r)).filter_map(|r| anchor_of(object, *r).map(|a| (*r, a)))
            .flat_map(|(r, a)| [(Part::Handle(r, false), a.incoming(), a.in_handle(), r.path), (Part::Handle(r, true), a.outgoing(), a.out_handle(), r.path)])
            .filter(|(_, _, offset, _)| *offset != [0.; 2]).map(|(part, at, _, pid)| (part, path_plane(object, pid).map(at)));
        let paths = self.edited_paths(object);
        let anchors = paths.iter().flat_map(|path| {
            let plane = path_plane(object, path.id);
            path.geometry.subpaths().iter().enumerate().flat_map(move |(s, subpath)| subpath.anchors().enumerate()
                .map(move |(i, a)| (Part::Anchor(PointRef { path: path.id, at: AnchorRef { subpath: s as u32, anchor: i as u32 } }), plane.map(a.point()))))
        });
        let segment = paths.iter().filter_map(|path| {
            let plane = path_plane(object, path.id);
            let inv = plane.inverse()?;
            let local_tol = (line_reach * 0.1 * inv.max_scale()).max(1e-6);
            path.nearest_segment(inv.map(point), local_tol).map(|hit| {
                let seg = path.geometry.subpaths()[hit.subpath as usize].segment(hit.segment as usize);
                let at = seg.point(hit.t);
                (path.id, distance(plane.map(at), point), hit, seg, plane, local_tol)
            })
        }).filter(|(_, d, ..)| *d <= line_reach).min_by(|a, b| a.1.total_cmp(&b.1));
        let point_reach = segment.map_or(handle_reach.full, |(_, _, _, seg, plane, tol)| {
            let (mut length, mut last) = (0., plane.map(seg.from));
            seg.flatten(tol, |p, _| { let next = plane.map(p); length += distance(last, next); last = next; });
            (length * 0.25).clamp(handle_reach.near, handle_reach.full)
        });
        handles.chain(anchors).map(|(part, at)| (distance(at, point), part)).filter(|(d, _)| *d <= point_reach)
            .min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, part)| part)
            .or_else(|| segment.map(|(id, _, hit, ..)| Part::Segment(id, hit)))
    }
    pub(super) fn remember_vector_points_after_commit(&mut self, layer: OccurrenceHandle) {
        self.remember_vector_points(layer);
    }
    pub(super) fn vector_points_pen(&mut self, event: PenEvent, p: Point) -> Result<bool, String> {
        if self.drain_vector_tap(&event)? { return Ok(true); }
        let Some(layer) = self.points_layer() else { return Ok(false) };
        let point = self.local_point(layer, p);
        let tap_pos = self.vector_tap_pos(&event);
        let dev = Self::vector_tap_device(event.tool);
        match event.phase {
            PenPhase::Down => {
                self.cancel_vector_points();
                if self.engine.document().is_locked(layer) { return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string()); }
                let object = self.points_object(layer).ok_or("The vector layer was removed")?.into_owned();
                let line_reach = self.vector_pick_reach(event.tool);
                let handle_reach = if event.tool == layer_engine::ToolKind::Finger {
                    self.handle_reach(event.tool)
                } else {
                    super::transform_frame::HandleReach { full: line_reach, near: line_reach }
                };
                let selected: BTreeSet<_> = self.vector_points.selected.iter().copied().filter(|r| self.point_selected(&object, *r) && anchor_of(&object, *r).is_some()).collect();
                if selected != self.vector_points.selected || self.vector_points.layer != Some(layer) { self.vector_taps.clear_sequence(); }
                self.vector_points.selected = selected;
                let Some(part) = self.point_part(&object, point, line_reach, handle_reach) else {
                    self.vector_taps.clear_sequence();
                    let hit = self.engine.document().scene().vector_layer(layer).and_then(|object| self.with_vector_index(layer, |idx| idx.hit(object, point, line_reach)));
                    if let Some(id) = hit {
                        self.vector_points.selected.clear();
                        self.select_vector_items(layer, [id].into())?;
                        return Ok(true);
                    }
                    self.vector_points.gesture = Some(Gesture::Marquee { layer, start: point, end: point, adding: self.interaction.modifiers.shift });
                    return Ok(true);
                };
                let shift = self.interaction.modifiers.shift;
                if let Part::Anchor(r) = part {
                    if shift {
                        self.vector_taps.clear_sequence();
                        if !self.vector_points.selected.remove(&r) { self.vector_points.selected.insert(r); }
                    } else {
                        if !self.vector_points.selected.contains(&r) {
                            self.vector_points.selected = [r].into();
                        }
                        self.remember_vector_points(layer);
                        let spec = self.vector_tap_spec(event.tool);
                        if self.vector_taps.sequence.down(VectorTapKey::Anchor(layer, r), dev, event.device_id, tap_pos, event.timestamp_ns, spec).is_some() {
                            self.switch_anchor_kind(layer, &object, r, self.finger.has_contact())?;
                            self.vector_taps.drained = Some((dev, event.device_id));
                            self.layer_interaction.changed = true;
                            return Ok(true);
                        }
                    }
                } else {
                    self.vector_taps.clear_sequence();
                }
                self.remember_vector_points(layer);
                let can_tap = !shift && matches!(part, Part::Anchor(_));
                self.vector_points.gesture = Some(Gesture::Drag { layer, part, press: point, original: object, moved: false, latest: None, edited: None, can_tap });
            }
            PenPhase::Move | PenPhase::Up => {
                let modifiers = self.interaction.modifiers;
                let drag_threshold = self.vector_drag_threshold();
                if event.phase == PenPhase::Move {
                    self.vector_taps.sequence.moved(dev, event.device_id, tap_pos, event.timestamp_ns);
                }
                let mut clear_click = false;
                match &mut self.vector_points.gesture {
                    Some(Gesture::Marquee { end, .. }) => *end = point,
                    Some(Gesture::Drag { press, moved, latest, .. }) => {
                        *moved |= distance(point, *press) >= drag_threshold;
                        clear_click = *moved;
                        *latest = Some((point, modifiers));
                    }
                    None => return Ok(false),
                }
                if clear_click { self.vector_taps.clear_sequence(); }
                if event.phase == PenPhase::Up {
                    self.take_points_sample()?;
                    self.finish_vector_points(dev, event.device_id, tap_pos, event.timestamp_ns)?;
                    self.layer_interaction.changed = true;
                }
            }
            PenPhase::Cancel => {
                self.vector_taps.clear_sequence();
                self.cancel_vector_points();
            }
            PenPhase::Hover => return Ok(false),
        }
        if event.phase == PenPhase::Down { self.layer_interaction.changed = true; }
        Ok(true)
    }
    pub(super) fn sync_vector_points(&mut self) -> Result<(), String> {
        if !self.take_points_sample()? { return Ok(()); }
        let items = self.selected_vector_items().map(|selection| selection.items.clone()).unwrap_or_default();
        let Some(Gesture::Drag { layer, original, edited: Some(edited), .. }) = &self.vector_points.gesture else { return Ok(()) };
        if self.text_curve(*layer).is_some() {
            let curve = original.with_paths(edited.clone())?;
            return self.reshape_text_curve(&curve, TextEditMode::Preview);
        }
        if self.balloon_body_curve(*layer).is_some() {
            let curve = original.with_paths(edited.clone())?;
            return self.reshape_balloon_body(&curve, TextEditMode::Preview);
        }
        let shown: Arc<[PathItem]> = original.selected_paths(&items).into_iter().map(|(position, path)| edited.get(&position).unwrap_or(path).clone()).collect();
        let layer = *layer;
        self.preview_vector_paths(layer, items, shown);
        Ok(())
    }
    fn take_points_sample(&mut self) -> Result<bool, String> {
        let Some(Gesture::Drag { latest, .. }) = &mut self.vector_points.gesture else { return Ok(false) };
        let Some((point, modifiers)) = latest.take() else { return Ok(false) };
        self.drag_vector_points(point, modifiers)
    }
    fn drag_vector_points(&mut self, point: [f64; 2], modifiers: Modifiers) -> Result<bool, String> {
        let selected = self.vector_points.selected.clone();
        let Some(Gesture::Drag { part, press, original, moved: true, edited, .. }) = &mut self.vector_points.gesture else { return Ok(false) };
        let mut delta = [point[0] - press[0], point[1] - press[1]];
        if modifiers.shift && matches!(part, Part::Anchor(_)) {
            let end = FigureShape::Line.constrained_end(Point { x: 0., y: 0. }, Point { x: delta[0] as f32, y: delta[1] as f32 });
            delta = [f64::from(end.x), f64::from(end.y)];
        }
        if delta == [0.; 2] { *edited = Some(BTreeMap::new()); return Ok(true); }
        let mut changes: BTreeMap<ItemId, Vec<(AnchorRef, Anchor)>> = BTreeMap::new();
        match *part {
            Part::Anchor(_) => for r in &selected {
                let Some(a) = anchor_of(original, *r) else { continue };
                let Some(inv) = path_plane(original, r.path).inverse() else { continue };
                let local_delta = inv.map_vector(delta);
                let p = a.point();
                changes.entry(r.path).or_default().push((r.at, Anchor::new([p[0] + local_delta[0], p[1] + local_delta[1]], a.in_handle(), a.out_handle(), a.kind)));
            },
            Part::Handle(r, outgoing) => {
                let a = anchor_of(original, r).ok_or("The anchor was removed")?;
                let inv = path_plane(original, r.path).inverse().ok_or("Singular group placement")?;
                let p = a.point();
                let local_point = inv.map(point);
                let handle = [local_point[0] - p[0], local_point[1] - p[1]];
                let other = if outgoing { a.in_handle() } else { a.out_handle() };
                let length = other[0].hypot(other[1]);
                let (kind, other) = match a.kind {
                    _ if modifiers.alt => (AnchorKind::CORNER, other),
                    AnchorKind::SYMMETRIC => (a.kind, [-handle[0], -handle[1]]),
                    AnchorKind::SMOOTH => { let h = handle[0].hypot(handle[1]).max(1e-9); (a.kind, [-handle[0] / h * length, -handle[1] / h * length]) }
                    kind => (kind, other),
                };
                let (incoming, outgoing) = if outgoing { (other, handle) } else { (handle, other) };
                changes.entry(r.path).or_default().push((r.at, Anchor::new(p, incoming, outgoing, kind)));
            }
            Part::Segment(id, hit) => {
                let path = path_of(original, id).ok_or("The path was removed")?;
                let inv = path_plane(original, id).inverse().ok_or("Singular group placement")?;
                let local_delta = inv.map_vector(delta);
                let subpath = &path.geometry.subpaths()[hit.subpath as usize];
                let (a, b) = (hit.segment as usize, (hit.segment as usize + 1) % subpath.len());
                let t = hit.t.clamp(0.1, 0.9);
                let k = 1. / (3. * t * (1. - t));
                let push = [local_delta[0] * k, local_delta[1] * k];
                let (first, second) = (*subpath.anchor(a), *subpath.anchor(b));
                let at = |anchor| AnchorRef { subpath: hit.subpath, anchor: anchor as u32 };
                changes.entry(id).or_default().extend([
                    (at(a), bend_anchor(first, true, push)),
                    (at(b), bend_anchor(second, false, push)),
                ]);
            }
        }
        let mut replaced = BTreeMap::new();
        for (id, anchors) in changes {
            let Some(position) = original.find(id) else { continue };
            replaced.insert(position, path_of(original, id).ok_or("The path was removed")?.with_anchors(anchors).map_err(str::to_string)?);
        }
        *edited = Some(replaced);
        Ok(true)
    }
    fn commit_vector_points(&mut self, layer: OccurrenceHandle, original: VectorObject, edited: BTreeMap<Position, PathItem>) -> Result<(), String> {
        if edited.iter().all(|(position, path)| original.record(*position).and_then(Record::path) == Some(path)) { self.end_points_preview(); return Ok(()); }
        self.end_path_preview();
        let updated = original.edit_paths_tree(edited.into_iter().map(|(pos, path)| (pos, Some(path))).collect()).map_err(str::to_string);
        if let Err(err) = updated.and_then(|updated| self.put_points(layer, updated)) {
            self.end_points_preview();
            return Err(err);
        }
        self.remember_vector_points(layer);
        Ok(())
    }
    fn finish_vector_points(&mut self, dev: contact_gestures::TapDevice, source_id: u64, tap_pos: [f32; 2], up_ns: u64) -> Result<(), String> {
        let Some(gesture) = self.vector_points.gesture.take() else { return Ok(()) };
        match gesture {
            Gesture::Drag { layer, original, edited: Some(edited), .. } => {
                self.vector_taps.clear_sequence();
                self.commit_vector_points(layer, original, edited)
            }
            Gesture::Drag { layer, part: Part::Segment(id, hit), original, edited: None, .. } => {
                self.vector_taps.clear_sequence();
                let path = path_of(&original, id).ok_or("The path was removed")?.with_anchor_inserted(hit.subpath, hit.segment, hit.t).map_err(str::to_string)?;
                let position = original.find(id).ok_or("The path was removed")?;
                self.put_points(layer, original.edit_paths_tree(BTreeMap::from([(position, Some(path))])).map_err(str::to_string)?)?;
                self.vector_points.selected = [PointRef { path: id, at: AnchorRef { subpath: hit.subpath, anchor: hit.segment + 1 } }].into();
                self.remember_vector_points(layer);
                Ok(())
            }
            Gesture::Drag { layer, part: Part::Anchor(r), original, moved: false, edited: None, can_tap: true, .. } => {
                if self.vector_taps.sequence.up(dev, source_id, tap_pos, up_ns, true).is_some() {
                    return self.switch_anchor_kind(layer, &original, r, false);
                }
                Ok(())
            }
            Gesture::Drag { .. } => {
                self.vector_taps.clear_sequence();
                Ok(())
            }
            Gesture::Marquee { layer, start, end, adding } => {
                self.vector_taps.clear_sequence();
                let reach = self.vector_drag_threshold();
                let area = [start[0].min(end[0]), start[1].min(end[1]), start[0].max(end[0]), start[1].max(end[1])];
                let swept = area[2] - area[0] > reach || area[3] - area[1] > reach;
                if !swept && !adding {
                    self.vector_points.selected.clear();
                    return self.deselect_vector_items();
                }
                let object = self.points_object(layer).ok_or("The vector layer was removed")?;
                let inside = |p: [f64; 2]| p[0] >= area[0] && p[0] <= area[2] && p[1] >= area[1] && p[1] <= area[3];
                let mut found = Vec::new();
                for path in self.edited_paths(&object) {
                    let plane = path_plane(&object, path.id);
                    for (s, subpath) in path.geometry.subpaths().iter().enumerate() {
                        found.extend(subpath.anchors().enumerate().filter(|(_, a)| inside(plane.map(a.point()))).map(|(i, _)| PointRef { path: path.id, at: AnchorRef { subpath: s as u32, anchor: i as u32 } }));
                    }
                }
                if !adding { self.vector_points.selected.clear(); }
                self.vector_points.selected.extend(found);
                self.remember_vector_points(layer);
                Ok(())
            }
        }
    }
    fn switch_anchor_kind(&mut self, layer: OccurrenceHandle, object: &VectorObject, r: PointRef, provisional: bool) -> Result<(), String> {
        let original = path_of(object, r.path).ok_or("The path was removed")?;
        let path = original.with_anchor_kind_switched(r.at).map_err(str::to_string)?;
        self.vector_taps.clear_sequence();
        if path.geometry == original.geometry { return Ok(()); }
        let position = object.find(r.path).ok_or("The path was removed")?;
        self.end_path_preview();
        let updated = object.edit_paths_tree(BTreeMap::from([(position, Some(path))])).map_err(str::to_string)?;
        if self.text_curve(layer).is_some() {
            self.reshape_text_curve(&updated, TextEditMode::Commit)?;
            self.remember_vector_points(layer);
            return Ok(());
        }
        if self.balloon_body_curve(layer).is_some() {
            self.reshape_balloon_body(&updated, TextEditMode::Commit)?;
            self.remember_vector_points(layer);
            return Ok(());
        }
        let edit = self.engine.document().vector_object_edit(layer, updated.clone()).map_err(|e| e.to_string())?;
        if provisional {
            self.engine.preview_edit(edit).map_err(error)?;
            self.vector_taps.provisional_anchor = Some((layer, object.clone(), updated));
        } else {
            self.layer_edit(edit)?;
        }
        self.remember_vector_points(layer);
        Ok(())
    }
    pub(super) fn cancel_vector_points(&mut self) -> bool {
        let Some(gesture) = self.vector_points.gesture.take() else { return false };
        self.vector_taps.clear_sequence();
        if matches!(gesture, Gesture::Drag { edited: Some(_), .. }) || self.balloons.prop_preview.is_some() { self.end_points_preview(); }
        self.layer_interaction.changed = true;
        true
    }
    fn end_points_preview(&mut self) {
        self.end_path_preview();
        if self.points_layer().is_some_and(|layer| self.text_curve(layer).is_some() || self.balloon_body_curve(layer).is_some()) {
            self.cancel_pending_text_edit();
        }
        self.cancel_balloon_prop_preview();
    }
    pub(super) fn selected_points(&self) -> BTreeMap<ItemId, BTreeSet<AnchorRef>> {
        let mut grouped: BTreeMap<ItemId, BTreeSet<AnchorRef>> = BTreeMap::new();
        if self.points_layer().is_none() { return grouped; }
        let edited = self.selected_vector_items().map(|selection| selection.items.clone()).unwrap_or_default();
        let object = self.points_layer().and_then(|layer| self.points_object(layer));
        for r in self.vector_points.selected.iter().filter(|r| edited.contains(&r.path) && object.as_deref().is_some_and(|object| self.point_selected(object, **r))) { grouped.entry(r.path).or_default().insert(r.at); }
        grouped
    }
    pub(super) fn vector_points_split(&self) -> bool {
        let Some(object) = self.points_layer().and_then(|layer| self.engine.document().scene().vector_layer(layer)) else { return false };
        self.selected_points().iter().any(|(id, anchors)| path_of(object, *id).is_some_and(|path| anchors.iter().any(|at| path.cuts_at(*at))))
    }
    pub(super) fn vector_point_anchor_kinds(&self) -> Option<(bool, bool)> {
        let object = self.points_object(self.points_layer()?)?;
        let grouped = self.selected_points();
        if grouped.is_empty() { return None; }
        let (mut any, mut all_smooth, mut all_corner) = (false, true, true);
        for (id, anchors) in grouped {
            for at in anchors {
                let Some(anchor) = anchor_of(&object, PointRef { path: id, at }) else { continue };
                any = true;
                all_smooth &= anchor.kind != AnchorKind::CORNER;
                all_corner &= anchor.kind == AnchorKind::CORNER;
            }
        }
        any.then_some((all_smooth, all_corner))
    }
    pub(super) fn set_selected_vector_point_kind(&mut self, smooth: bool) -> Result<(), String> {
        let grouped = self.selected_points();
        let Some(layer) = self.points_layer().filter(|_| !grouped.is_empty()) else { return Ok(()) };
        let object = self.points_object(layer).ok_or("The vector layer was removed")?;
        let mut changes = BTreeMap::new();
        for (id, anchors) in grouped {
            let (Some(position), Some(path)) = (object.find(id), path_of(&object, id)) else { continue };
            let updated = path.with_anchor_kind(anchors, smooth).map_err(str::to_string)?;
            if updated != *path {
                changes.insert(position, Some(updated));
            }
        }
        if changes.is_empty() { return Ok(()); }
        let updated = object.edit_paths_tree(changes).map_err(str::to_string)?;
        self.put_points(layer, updated)?;
        self.remember_vector_points(layer);
        Ok(())
    }
    pub(super) fn take_selected_vector_points(&mut self) -> BTreeMap<ItemId, BTreeSet<AnchorRef>> {
        let points = self.selected_points();
        self.vector_points.selected.clear();
        points
    }
    pub(super) fn delete_selected_vector_points(&mut self) -> Result<bool, String> {
        let grouped = self.selected_points();
        if self.points_layer().is_some() && grouped.is_empty() && !self.vector_points.selected.is_empty() { self.vector_points.selected.clear(); return Ok(true); }
        let Some(layer) = self.points_layer().filter(|_| !grouped.is_empty()) else { return Ok(false) };
        let object = self.points_object(layer).ok_or("The vector layer was removed")?;
        let mut changes = BTreeMap::new();
        for (id, anchors) in grouped {
            let (Some(position), Some(path)) = (object.find(id), path_of(&object, id)) else { continue };
            changes.insert(position, path.without_anchors(&anchors).map_err(str::to_string)?);
        }
        let updated = object.edit_paths_tree(changes).map_err(str::to_string)?;
        self.vector_points.selected.clear();
        self.put_points(layer, updated)?;
        Ok(true)
    }
    pub(super) fn append_vector_points_overlay(&self, segments: &mut Vec<CursorSegment>) {
        let Some(layer) = self.points_layer() else { return };
        let doc = self.engine.document();
        let Some(object) = self.points_object(layer) else { return };
        if self.vector_points.gesture.is_none() {
            self.append_hovered_vector_path(layer, segments);
        }
        let map = self.document_to_logical();
        let [ox, oy] = doc.scene().occurrence_offset64(layer);
        let layer_point = |p: [f64; 2]| map(Point { x: (p[0] + ox) as f32, y: (p[1] + oy) as f32 });
        let half = super::operation::HANDLE_HALF_SIZE;
        let mut handles = Vec::new();
        for path in self.edited_paths(&object) {
            let id = path.id;
            let plane = path_plane(&object, id);
            let point = |p: [f64; 2]| layer_point(plane.map(p));
            let simplified = self.vector_simplify.as_ref().and_then(|draft| draft.simplified(id));
            let path = simplified.unwrap_or(path);
            for (s, subpath) in path.geometry.subpaths().iter().enumerate() {
                for (i, anchor) in subpath.anchors().enumerate() {
                    let r = PointRef { path: id, at: AnchorRef { subpath: s as u32, anchor: i as u32 } };
                    let selected = simplified.is_none() && self.point_selected(&object, r);
                    super::filter_handles::append_square_handle(segments, point(anchor.point()), half, selected);
                    if selected { handles.push((plane, *anchor)); }
                }
            }
        }
        for (plane, anchor) in handles {
            let point = |p: [f64; 2]| layer_point(plane.map(p));
            for (handle, offset) in [(anchor.incoming(), anchor.in_handle()), (anchor.outgoing(), anchor.out_handle())] {
                if offset == [0.; 2] { continue; }
                segments.push(CursorSegment { from: point(anchor.point()), to: point(handle), distance: 0., marker: 1., scale: 1. });
                let at = point(handle);
                segments.push(CursorSegment { from: [at[0] - half * 0.6, at[1] - half * 0.6], to: [at[0] + half * 0.6, at[1] + half * 0.6], distance: 0., marker: 2., scale: 1. });
            }
        }
        if let Some(Gesture::Marquee { start, end, .. }) = &self.vector_points.gesture {
            let corners = [[start[0], start[1]], [end[0], start[1]], [end[0], end[1]], [start[0], end[1]]].map(layer_point);
            for i in 0..4 { segments.push(CursorSegment { from: corners[i], to: corners[(i + 1) % 4], distance: 0., marker: 0., scale: 1. }); }
        }
    }
}
