use super::*;
use layer_core::authored::{Affine64, OccurrenceHandle, SourceTarget, vector::{PathItem, Position}};
use layer_core::{AlignError, AlignOp, AlignRounding, DocumentError, Edit, LayerKind, Point, Rect, Selection, align_boxes};
use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub(super) enum AlignRefusal {
    Message(MessageId),
    Locked(OccurrenceHandle),
}

#[derive(Clone, Copy)]
pub(super) enum AlignAvailability {
    Ready(usize),
    Refused(AlignRefusal),
}

impl AlignAvailability {
    pub(super) fn refusal(self, op: AlignOp) -> Option<AlignRefusal> {
        match self {
            Self::Refused(reason) => Some(reason),
            Self::Ready(count) if op.is_distribute() && count < 3 => {
                Some(AlignRefusal::Message(MessageId::COMMANDS_SPACE_EVENLY_NEEDS_THREE))
            }
            Self::Ready(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AlignGroup {
    pub(super) primary: OccurrenceHandle,
    pub(super) followers: Vec<OccurrenceHandle>,
}

struct AlignQueue {
    owner: u64,
    revision: u64,
    checkpoint: u64,
    selection: Option<Selection>,
    roots: Vec<OccurrenceHandle>,
    groups: Vec<AlignGroup>,
    measured: Vec<(OccurrenceHandle, Rect)>,
    ops: VecDeque<(AlignOp, bool)>,
}

#[derive(Default)]
pub(super) struct AlignState {
    pub(super) to_canvas: bool,
    queue: Option<AlignQueue>,
}

impl AlignState {
    pub(super) fn clear_queue(&mut self) -> bool {
        self.queue.take().is_some()
    }
}

pub(super) fn align_op(command: CommandId) -> Option<AlignOp> {
    Some(match command {
        CommandId::AlignLeft => AlignOp::Left,
        CommandId::AlignCenter => AlignOp::Center,
        CommandId::AlignRight => AlignOp::Right,
        CommandId::AlignTop => AlignOp::Top,
        CommandId::AlignMiddle => AlignOp::Middle,
        CommandId::AlignBottom => AlignOp::Bottom,
        CommandId::SpaceEvenlyAcross => AlignOp::SpaceEvenlyAcross,
        CommandId::SpaceEvenlyDown => AlignOp::SpaceEvenlyDown,
        _ => return None,
    })
}

fn align_error_message(error: AlignError) -> MessageId {
    match error {
        AlignError::Empty => MessageId::COMMANDS_ALIGN_NOTHING_TO_MOVE,
        AlignError::NeedThreeItems => MessageId::COMMANDS_SPACE_EVENLY_NEEDS_THREE,
        AlignError::OverlapReversesOrder => MessageId::COMMANDS_SPACE_EVENLY_OVERLAP_REVERSES,
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn align_shape_layer(&self) -> Option<OccurrenceHandle> {
        if self.layer_interaction.tool != LayerCanvasTool::Move {
            return None;
        }
        let doc = self.engine.document();
        let active = doc.active_alone()?;
        if !doc.layer_is_visible(active) {
            return None;
        }
        let selection = doc.working.vector_items.as_ref().filter(|s| s.layer == active && !s.items.is_empty())?;
        let object = doc.scene().vector_layer(active)?;
        let any = if object.has_tree_or_text() {
            object.topmost_items(&selection.items).into_iter().any(|id| object.item_bounds(id).is_some())
        } else {
            object.selected_paths(&selection.items).iter().any(|(_, path)| !path.hidden)
        };
        any.then_some(active)
    }

    fn selected_visible_shapes(&self, layer: OccurrenceHandle) -> Vec<(Position, PathItem)> {
        let doc = self.engine.document();
        let Some(selection) = doc.working.vector_items.as_ref().filter(|s| s.layer == layer) else {
            return Vec::new();
        };
        let Some(object) = doc.scene().vector_layer(layer) else {
            return Vec::new();
        };
        object
            .selected_paths(&selection.items)
            .into_iter()
            .filter(|(_, path)| !path.hidden)
            .map(|(pos, path)| (pos, path.clone()))
            .collect()
    }

    pub(super) fn align_layer_groups(&self) -> Result<Vec<AlignGroup>, MessageId> {
        let doc = self.engine.document();
        let scene = doc.scene();
        let roots = doc.selected_roots();
        let mut non_empty_groups = BTreeSet::new();
        if roots.iter().any(|&h| scene.occurrence(h).is_some_and(|o| o.kind() == LayerKind::Group)) {
            for &h in scene.order() {
                if scene.occurrence(h).is_some_and(|o| matches!(o.kind(), LayerKind::Paint | LayerKind::Object))
                    && doc.layer_is_visible(h)
                {
                    let mut parent = scene.parent(h);
                    while let Some(group) = parent {
                        if !non_empty_groups.insert(group) {
                            break;
                        }
                        parent = scene.parent(group);
                    }
                }
            }
        }
        let candidates: Vec<OccurrenceHandle> = roots
            .into_iter()
            .filter(|&h| {
                let Some(occ) = scene.occurrence(h) else { return false; };
                if !occ.positioned() || !doc.layer_is_visible(h) {
                    return false;
                }
                if occ.kind() == LayerKind::Group {
                    return non_empty_groups.contains(&h);
                }
                true
            })
            .collect();
        if candidates.is_empty() {
            return Err(MessageId::COMMANDS_ALIGN_SELECT_ITEMS);
        }
        let candidate_set: BTreeSet<OccurrenceHandle> = candidates.iter().copied().collect();
        let mut groups: Vec<AlignGroup> = Vec::new();
        let mut clipped_followers: Vec<(OccurrenceHandle, OccurrenceHandle)> = Vec::new();
        for h in candidates {
            if scene.occurrence(h).is_some_and(|o| o.attachment.is_clip())
                && let Some(base) = doc.clipping_base(h)
                && candidate_set.contains(&base)
            {
                clipped_followers.push((base, h));
            } else {
                groups.push(AlignGroup { primary: h, followers: Vec::new() });
            }
        }
        for (base, follower) in clipped_followers {
            if let Some(group) = groups.iter_mut().find(|g| g.primary == base) {
                group.followers.push(follower);
            }
        }
        Ok(groups)
    }

    fn check_align_groups_writable(&self, groups: &[AlignGroup]) -> Result<Vec<OccurrenceHandle>, AlignRefusal> {
        let doc = self.engine.document();
        let all_roots: Vec<OccurrenceHandle> = groups
            .iter()
            .flat_map(|g| std::iter::once(g.primary).chain(g.followers.iter().copied()))
            .collect();
        doc.layer_move_targets(&all_roots).map_err(|err| self.align_doc_refusal(err))
    }

    fn align_doc_refusal(&self, err: DocumentError) -> AlignRefusal {
        match err {
            DocumentError::ProtectedOccurrence(h) => AlignRefusal::Locked(h),
            DocumentError::InvalidLayerOperation("Wait for the current edit") => AlignRefusal::Message(MessageId::COMMANDS_WAIT_FOR_CURRENT_EDIT),
            _ => AlignRefusal::Message(MessageId::COMMANDS_ALIGN_SELECT_ITEMS),
        }
    }

    fn align_refusal_text(&self, refusal: AlignRefusal) -> Arc<str> {
        let l = self.localization();
        match refusal {
            AlignRefusal::Message(id) => l.text(id),
            AlignRefusal::Locked(h) => super::notices::protected_position_text(self.engine.document(), h, l),
        }
    }

    fn align_reference(&self, item_count: usize, to_canvas: bool) -> Option<[f64; 4]> {
        let doc = self.engine.document();
        let [w, h] = doc.composition().size;
        let canvas = [0., 0., f64::from(w), f64::from(h)];
        if to_canvas {
            return Some(canvas);
        }
        if item_count > 1 {
            return None;
        }
        if let Some(selection) = doc.working.selection.as_ref().filter(|s| !s.inverted) {
            let bounds = selection.coverage_bounds();
            if !bounds.is_empty() {
                return Some([
                    f64::from(bounds.min.x),
                    f64::from(bounds.min.y),
                    f64::from(bounds.max.x),
                    f64::from(bounds.max.y),
                ]);
            }
        }
        Some(canvas)
    }

    pub(super) fn align_availability(&self) -> AlignAvailability {
        let doc = self.engine.document();
        if let Some(layer) = self.align_shape_layer() {
            if doc.is_position_locked(layer) {
                return AlignAvailability::Refused(AlignRefusal::Locked(layer));
            }
            let count = if let Some(object) = doc.scene().vector_layer(layer)
                && let Some(selection) = doc.working.vector_items.as_ref().filter(|s| s.layer == layer)
            {
                if object.has_tree_or_text() {
                    object.topmost_items(&selection.items).into_iter().filter(|&id| object.item_bounds(id).is_some()).take(3).count()
                } else {
                    object.selected_paths(&selection.items).into_iter().filter(|(_, p)| !p.hidden).take(3).count()
                }
            } else { 0 };
            return if count == 0 {
                AlignAvailability::Refused(AlignRefusal::Message(MessageId::COMMANDS_ALIGN_NOTHING_TO_MOVE))
            } else {
                AlignAvailability::Ready(count)
            };
        }
        let groups = match self.align_layer_groups() {
            Ok(groups) => groups,
            Err(reason) => return AlignAvailability::Refused(AlignRefusal::Message(reason)),
        };
        if let Err(reason) = self.check_align_groups_writable(&groups) {
            return AlignAvailability::Refused(reason);
        }
        AlignAvailability::Ready(groups.len())
    }

    pub(super) fn align_refusal(&self, op: AlignOp) -> Option<AlignRefusal> {
        self.align_availability().refusal(op)
    }

    pub(super) fn align_disabled_reason(&self, command: CommandId, availability: Option<AlignAvailability>) -> Option<Arc<str>> {
        let op = align_op(command)?;
        let availability = availability.unwrap_or_else(|| self.align_availability());
        availability.refusal(op).map(|refusal| self.align_refusal_text(refusal))
    }

    pub(super) fn align_submenu(&self, layer_scoped: bool) -> ContextMenuItem {
        let item = |id: CommandId| {
            let state = self.published_command(id);
            let action = UiAction::Invoke { command: id };
            let action = if layer_scoped {
                UiAction::layer_edit(self.layer_working_target(), action)
            } else {
                action
            };
            ContextMenuItem {
                enabled: state.enabled,
                selected: id.is_toggle().then_some(state.selected),
                ..ContextMenuItem::command(state.label.as_ref(), action)
            }
        };
        ContextMenuItem::submenu(
            self.localization().text(MessageId::MENU_ALIGN).as_ref(),
            vec![
                [CommandId::AlignLeft, CommandId::AlignCenter, CommandId::AlignRight].map(item).into(),
                [CommandId::AlignTop, CommandId::AlignMiddle, CommandId::AlignBottom].map(item).into(),
                [CommandId::SpaceEvenlyAcross, CommandId::SpaceEvenlyDown].map(item).into(),
                vec![item(CommandId::AlignToCanvas)],
            ],
        )
    }

    pub(super) fn align_queue_matches(&self, wet_handoff: bool) -> bool {
        let Some(queue) = &self.align.queue else { return false; };
        let doc = self.engine.document();
        let edit_unchanged = if wet_handoff || self.content_bounds.wet_align_pending() {
            self.engine.checkpoint() == queue.checkpoint
        } else {
            doc.revision == queue.revision
        };
        doc.owner == queue.owner
            && edit_unchanged
            && doc.working.selection == queue.selection
            && doc.selected_roots() == queue.roots
    }

    pub(super) fn invoke_align(&mut self, op: AlignOp) -> Result<(), String> {
        self.require_document_idle()?;
        if let Some(reason) = self.align_refusal(op) {
            return Err(self.align_refusal_text(reason).to_string());
        }
        if let Some(layer) = self.align_shape_layer() {
            return self.align_shapes(layer, op);
        }
        if self.align_queue_matches(false) {
            let to_canvas = self.align.to_canvas;
            if let Some(queue) = &mut self.align.queue {
                if op.is_distribute() && queue.groups.len() < 3 {
                    return Err(self.localization().text(MessageId::COMMANDS_SPACE_EVENLY_NEEDS_THREE).to_string());
                }
                queue.ops.push_back((op, to_canvas));
                return Ok(());
            }
        }
        self.align.clear_queue();
        let groups = self.align_layer_groups().map_err(|id| self.localization().text(id).to_string())?;
        let members = self.check_align_groups_writable(&groups).map_err(|r| self.align_refusal_text(r).to_string())?;
        let doc = self.engine.document();
        let writes: Vec<SourceTarget> = members
            .iter()
            .flat_map(|&h| {
                [
                    doc.scene().source_target(h),
                    doc.scene().occurrence(h).and_then(|o| o.mask.as_ref()).map(|m| SourceTarget::Coverage(m.source)),
                ]
            })
            .flatten()
            .collect();
        let first_primary = groups[0].primary;
        let queue = AlignQueue {
            owner: doc.owner,
            revision: doc.revision,
            checkpoint: self.engine.checkpoint(),
            selection: doc.working.selection.clone(),
            roots: doc.selected_roots(),
            groups,
            measured: Vec::new(),
            ops: VecDeque::from([(op, self.align.to_canvas)]),
        };
        if let Some(capture) = self.handoff_for(Some(&writes), &[])? {
            self.align.queue = Some(queue);
            self.start_align_wet(first_primary, capture, writes);
            return Ok(());
        }
        self.align.queue = Some(queue);
        if let Err(err) = self.start_align_scan(first_primary) {
            self.align.clear_queue();
            return Err(err);
        }
        Ok(())
    }

    pub(super) fn continue_align_after_wet(&mut self) -> Result<(), String> {
        let Some(queue) = &mut self.align.queue else { return Ok(()); };
        queue.revision = self.engine.document().revision;
        queue.checkpoint = self.engine.checkpoint();
        let Some(first) = queue.groups.first().map(|g| g.primary) else {
            self.align.clear_queue();
            return Ok(());
        };
        self.start_align_scan(first)
    }

    pub(super) fn finish_align_measurement(&mut self, handle: OccurrenceHandle, bounds: Rect) -> Result<(), String> {
        let next = {
            let Some(queue) = &mut self.align.queue else { return Ok(()); };
            let index = queue.measured.len();
            if queue.groups.get(index).is_none_or(|g| g.primary != handle) {
                self.align.clear_queue();
                return Ok(());
            }
            queue.measured.push((handle, bounds));
            queue.groups.get(index + 1).map(|g| g.primary)
        };
        if let Some(next_handle) = next {
            return self.start_align_scan(next_handle);
        }
        self.drain_align_queue()
    }

    fn drain_align_queue(&mut self) -> Result<(), String> {
        while let Some((op, to_canvas)) = self.align.queue.as_mut().and_then(|q| q.ops.pop_front()) {
            if let Err(err) = self.apply_measured_align(op, to_canvas) {
                self.align.clear_queue();
                return Err(err);
            }
        }
        self.align.clear_queue();
        Ok(())
    }

    fn apply_measured_align(&mut self, op: AlignOp, to_canvas: bool) -> Result<(), String> {
        let (active_indices, boxes): (Vec<usize>, Vec<[f64; 4]>) = {
            let Some(queue) = &self.align.queue else { return Ok(()); };
            queue
                .measured
                .iter()
                .enumerate()
                .filter(|(_, (_, rect))| !rect.is_empty())
                .map(|(idx, (_, rect))| {
                    (idx, [f64::from(rect.min.x), f64::from(rect.min.y), f64::from(rect.max.x), f64::from(rect.max.y)])
                })
                .unzip()
        };
        if boxes.is_empty() {
            return Err(self.localization().text(MessageId::COMMANDS_ALIGN_NOTHING_TO_MOVE).to_string());
        }
        let reference = self.align_reference(boxes.len(), to_canvas);
        let deltas = align_boxes(&boxes, op, reference, AlignRounding::Integer)
            .map_err(|err| self.localization().text(align_error_message(err)).to_string())?;
        let integer_deltas: Vec<[i64; 2]> = deltas.iter().map(|d| [d[0] as i64, d[1] as i64]).collect();
        if integer_deltas.iter().all(|&d| d == [0; 2]) {
            return Ok(());
        }
        let moves: Vec<(OccurrenceHandle, [i64; 2])> = {
            let Some(queue) = &self.align.queue else { return Ok(()); };
            active_indices
                .iter()
                .zip(&integer_deltas)
                .flat_map(|(&idx, &delta)| {
                    let group = &queue.groups[idx];
                    std::iter::once((group.primary, delta))
                        .chain(group.followers.iter().copied().map(move |f| (f, delta)))
                })
                .collect()
        };
        let mut candidate = self.engine.document().clone();
        let all_roots: Vec<_> = moves.iter().map(|&(h, _)| h).collect();
        let members = candidate
            .layer_move_targets(&all_roots)
            .map_err(|err| self.align_refusal_text(self.align_doc_refusal(err)).to_string())?;
        let move_edit = candidate
            .move_layers_edit(&moves)
            .map_err(|err| self.align_refusal_text(self.align_doc_refusal(err)).to_string())?;
        candidate.apply(move_edit.clone()).map_err(error)?;
        let sources: Vec<SourceTarget> = members
            .iter()
            .flat_map(|h| {
                [
                    candidate.scene().source_target(*h),
                    candidate.scene().occurrence(*h).and_then(|o| o.mask.as_ref()).map(|m| SourceTarget::Coverage(m.source)),
                ]
            })
            .flatten()
            .collect();
        let mut edits = vec![move_edit];
        edits.extend(candidate.paint_extent_plan(&sources, layer_core::ProjectLimits::default()).map_err(error)?);
        self.layer_edit(Edit::Batch(edits))?;
        if let Some(queue) = &mut self.align.queue {
            for (&idx, &delta) in active_indices.iter().zip(&integer_deltas) {
                if delta != [0; 2] {
                    queue.measured[idx].1 = queue.measured[idx].1.translated(Point { x: delta[0] as f32, y: delta[1] as f32 });
                }
            }
            queue.revision = self.engine.document().revision;
            queue.checkpoint = self.engine.checkpoint();
        }
        Ok(())
    }

    fn align_shapes(&mut self, layer: OccurrenceHandle, op: AlignOp) -> Result<(), String> {
        let doc = self.engine.document();
        let [ox, oy] = doc.scene().occurrence_offset64(layer);
        let object = doc.scene().vector_layer(layer).ok_or("The vector layer was removed")?;
        if object.has_tree_or_text() {
            let selection = doc.working.vector_items.as_ref().filter(|s| s.layer == layer).ok_or("Select paths first")?;
            let aligned_ids = super::text_balloon::without_linked_balloon_texts(object, (*selection.items).clone());
            let items: Vec<_> = object.topmost_items(&aligned_ids).into_iter().filter_map(|id| {
                let [x0, y0, x1, y1] = object.item_bounds(id)?;
                Some((id, [x0 + ox, y0 + oy, x1 + ox, y1 + oy]))
            }).collect();
            if items.is_empty() { return Err(self.localization().text(MessageId::COMMANDS_ALIGN_NOTHING_TO_MOVE).to_string()); }
            let boxes: Vec<_> = items.iter().map(|(_, b)| *b).collect();
            let deltas = align_boxes(&boxes, op, self.align_reference(boxes.len(), self.align.to_canvas), AlignRounding::VectorGrid)
                .map_err(|err| self.localization().text(align_error_message(err)).to_string())?;
            if deltas.iter().all(|&d| d == [0.; 2]) { return Ok(()); }
            let moves: Vec<_> = items.into_iter().zip(deltas)
                .filter(|(_, d)| *d != [0.; 2])
                .map(|((id, _), delta)| (id, object.layer_to_local_delta(Affine64([1., 0., 0., 1., delta[0], delta[1]]))))
                .collect();
            let updated = object.transform_each_item(moves, false).map_err(str::to_string)?;
            return if updated == *object { Ok(()) } else { self.layer_edit(doc.vector_object_edit(layer, updated).map_err(error)?) };
        }
        let paths = self.selected_visible_shapes(layer);
        if paths.is_empty() {
            return Err(self.localization().text(MessageId::COMMANDS_ALIGN_NOTHING_TO_MOVE).to_string());
        }
        let doc = self.engine.document();
        let [ox, oy] = doc.scene().occurrence_offset64(layer);
        let object = doc.scene().vector_layer(layer).ok_or("The vector layer was removed")?;
        let (transform, inverse) = (object.transform(), object.inverse_transform());
        let boxes: Vec<[f64; 4]> = paths
            .iter()
            .map(|(_, path)| {
                let [x0, y0, x1, y1] = path.visual_bounds_transformed(transform);
                [x0 + ox, y0 + oy, x1 + ox, y1 + oy]
            })
            .collect();
        let reference = self.align_reference(boxes.len(), self.align.to_canvas);
        let deltas = align_boxes(&boxes, op, reference, AlignRounding::VectorGrid)
            .map_err(|err| self.localization().text(align_error_message(err)).to_string())?;
        if deltas.iter().all(|&d| d == [0.; 2]) {
            return Ok(());
        }
        let mut updates = Vec::new();
        for ((pos, path), delta) in paths.into_iter().zip(deltas) {
            if delta == [0.; 2] {
                continue;
            }
            let local_delta = inverse.map_vector(delta);
            let moved = path
                .transformed(Affine64([1., 0., 0., 1., local_delta[0], local_delta[1]]), false)
                .map_err(str::to_string)?;
            if moved != path {
                updates.push((pos, moved));
            }
        }
        if updates.is_empty() {
            return Ok(());
        }
        let doc = self.engine.document();
        let object = doc.scene().vector_layer(layer).ok_or("The vector layer was removed")?;
        let updated = object.with_paths(updates).map_err(str::to_string)?;
        if updated == *object {
            return Ok(());
        }
        let edit = doc.vector_object_edit(layer, updated).map_err(error)?;
        self.layer_edit(edit)
    }
}
