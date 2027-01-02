use super::*;
use layer_core::Edit;
use layer_core::authored::{Occurrence, OccurrenceHandle, RecordChange, SourceTarget};
use std::collections::BTreeSet;

pub(super) struct Placement {
    pub(super) members: Vec<(OccurrenceHandle, Occurrence)>,
    selected: BTreeSet<OccurrenceHandle>,
    roots: Vec<OccurrenceHandle>,
}
impl Placement {
    fn repeat_delta(&self, t: &Transaction) -> Option<Projective> {
        if t.start.mesh.as_ref() != t.mapped_mesh() { return None; }
        let before = t.start.outer()?;
        let after = t.outer()?;
        if before == after { return None; }
        Projective::from_affine(t.basis.inverse()?).then(before.inverse()?)?.then(after)?
            .then(Projective::from_affine(t.basis))
    }
    pub(super) fn count(&self) -> usize {
        self.roots.len()
    }
    pub(super) fn single_leaf(&self) -> bool {
        self.members.len() == 1 && self.members[0].1.kind() == LayerKind::Paint
    }
    pub(super) fn targets(&self, doc: &Document) -> Vec<SourceTarget> {
        member_targets(doc, &self.members)
    }
    pub(super) fn preview_occurrences(&self, doc: &Document, map: &LayerPlacement, moves_only: &str) -> Result<Vec<(OccurrenceHandle, Occurrence)>, String> {
        let delta = map.as_affine().filter(|affine| map.mesh.is_none() && affine.0[..4] == Affine::IDENTITY.0[..4])
            .and_then(|affine| layer_core::offsets::rounded(Point { x: affine.0[4], y: affine.0[5] }))
            .ok_or_else(|| moves_only.to_string())?;
        let mut candidate = doc.clone();
        candidate.apply(Edit::Batch(replacement_edits(&candidate, &self.members)?)).map_err(error)?;
        let moves: Vec<_> = self.roots.iter().map(|&h| (h, delta)).collect();
        let edit = candidate.move_layers_edit(&moves).map_err(error)?;
        candidate.apply(edit).map_err(error)?;
        self.members.iter().map(|(handle, _)| {
            let occurrence = candidate.scene().occurrence(*handle).cloned().ok_or("The transformed layer was removed")?;
            Ok((*handle, occurrence))
        }).collect()
    }
}
pub(super) fn replacement_edits(doc: &Document, members: &[(OccurrenceHandle, Occurrence)]) -> Result<Vec<Edit>, String> {
    members.iter().map(|(handle, occurrence)| RecordChange::replace(&doc.artwork.occurrences, *handle, Some(occurrence.clone())).map(Edit::Occurrence).map_err(str::to_owned)).collect()
}
fn member_targets(doc: &Document, members: &[(OccurrenceHandle, Occurrence)]) -> Vec<SourceTarget> {
    let scene = doc.scene();
    members.iter().flat_map(|(h, o)| [scene.source_target(*h), o.mask.as_ref().map(|m| SourceTarget::Coverage(m.source))]).flatten().collect::<BTreeSet<_>>().into_iter().collect()
}
fn batch_bounds(doc: &Document, members: &[(OccurrenceHandle, Occurrence)]) -> Rect {
    members.iter().filter(|(_, o)| matches!(o.kind(), LayerKind::Paint | LayerKind::Object)).fold(Rect::EMPTY, |bounds, (handle, _)| {
        let offset = layer_core::offsets::point(doc.layer_offset(*handle));
        let frame = source_frame(doc, *handle);
        bounds.union(Rect { min: add(frame.min, offset), max: add(frame.max, offset) })
    })
}

impl<R: CanvasRenderer> UiSession<R> {
    /// Start moving the checked layers, or the active one, by whole pixels.
    pub(super) fn begin_layer_move(&mut self) -> Result<(), String> {
        if self.operation.active() { return Err("Finish the current transform first".into()); }
        let doc = self.engine.document();
        let selected = self.selected_layers().clone();
        let roots = doc.selected_roots();
        let ids = doc.layer_move_targets(&roots).map_err(error)?;
        let members: Vec<_> = ids.iter().map(|id| doc.scene().occurrence(*id).cloned()
            .map(|o| (*id, o)).ok_or("The transformed layer was removed")).collect::<Result<_, _>>()?;
        let (active, _) = members.iter().find(|(_, o)| matches!(o.kind(), LayerKind::Paint | LayerKind::Object))
            .ok_or("The layers have no pixels to transform")?;
        let active = *active;
        let single = members.len() == 1;
        let objects = members.iter().any(|(_, o)| o.kind() == LayerKind::Object);
        let bounds = self.measured_target_bounds().filter(|_| !objects).unwrap_or_else(||
            if single { source_frame(doc, active) } else { batch_bounds(doc, &members) });
        if bounds.is_empty() { return Err("The layers have no pixels to transform".into()); }
        let basis = if single { Affine::translation(layer_core::offsets::point(doc.layer_offset(active))) } else { Affine::IDENTITY };
        let mut transaction = Transaction::new(self.operation.serial.wrapping_add(1), ResolvedTransform::default(), None,
            doc.revision, basis, bounds, Pose::identity());
        transaction.source = source_frame(doc, active);
        transaction.layer_move = true;
        transaction.geometry.pivot = center(transaction.geometry.frame);
        transaction.start = transaction.geometry.clone();
        transaction.accepted = transaction.geometry.clone();
        self.operation.serial = self.operation.serial.wrapping_add(1);
        self.operation.current = Some(Transaction {
            placement: Some(Placement { members, selected, roots }),
            ..transaction
        });
        if let Err(cause) = self.update_transform() {
            self.operation.current = None;
            self.operation.changed = true;
            self.refresh_tools();
            self.refresh_commands();
            return Err(cause);
        }
        self.operation.aspect = true;
        self.engine.backend_mut().prepare_moving_layer(Some(active));
        self.layer_interaction.tool = LayerCanvasTool::Move;
        self.state.layer_tools.tool = LayerCanvasTool::Move;
        self.layer_interaction.changed = true;
        self.refresh_tools();
        self.refresh_commands();
        Ok(())
    }

    pub(super) fn finish_layer_placement(&mut self, apply: bool) -> Result<(), String> {
        let t = self.operation.current.as_ref().ok_or("No active placement")?;
        let placement = t.placement.as_ref().ok_or("No active placement")?;
        let doc = self.engine.document();
        let (mut back, mut edits, mut missing, mut locked) = (Vec::new(), Vec::new(), false, None);
        for (handle, saved) in &placement.members {
            let Some(live) = doc.scene().occurrence(*handle) else { missing = true; continue; };
            if locked.is_none() && doc.is_position_locked(*handle) { locked = Some(*handle); }
            if live.offset != saved.offset {
                let mut restored = live.clone();
                restored.offset = saved.offset;
                back.push(Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences, *handle, Some(restored))?));
                edits.push(Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences, *handle, Some(live.clone()))?));
            }
        }
        let changed = !back.is_empty();
        let mut failure = if !apply { None }
            else if let Some(handle) = locked { Some(crate::session::notices::protected_position_text(doc, handle, self.localization()).to_string()) }
            else if missing || t.revision != doc.revision { Some(self.localization().text(MessageId::COMMANDS_MOVE_CANCELLED_DRAWING_CHANGED).to_string()) }
            else { None };
        if apply && changed && failure.is_none() {
            match doc.paint_extent_plan(&member_targets(doc, &placement.members), layer_core::ProjectLimits::default()) {
                Ok(extents) => edits.extend(extents),
                Err(cause) => failure = Some(error(cause)),
            }
        }
        let (selected, repeat) = (placement.selected.clone(), placement.repeat_delta(t));
        if changed {
            self.engine.preview_edit(Edit::Batch(back)).map_err(error)?;
            if apply && failure.is_none() && let Err(cause) = self.engine.apply_edit(Edit::Batch(edits)) {
                failure = Some(error(cause));
            }
        }
        if apply && failure.is_none() && changed && let Some(delta) = repeat { self.operation.last_transform = Some(delta); }
        self.operation.nudging = None;
        self.operation.current = None;
        self.engine.backend_mut().prepare_moving_layer(None);
        let _ = self.set_selected_layers(selected);
        self.layer_interaction.path.clear();
        self.layer_interaction.tool = LayerCanvasTool::Move;
        self.state.layer_tools.tool = LayerCanvasTool::Move;
        self.layer_interaction.changed = true;
        self.operation.changed = true;
        self.refresh_document();
        self.refresh_tools();
        self.refresh_commands();
        failure.map_or(Ok(()), Err)
    }
}
