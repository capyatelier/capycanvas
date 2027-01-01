use std::collections::BTreeSet;
use std::sync::Arc;

use super::*;
use crate::brush_library::{
    library_tool, library_tool_icon, library_tool_label,
    BrushLibraryAction, BrushLibraryOp, BrushLibraryReceipt, BrushLibrarySheet,
    BrushLibrarySheetView, BrushLibraryView, BrushOpEffect, BrushSetFamily, BrushSwipeAction,
    LibraryBrushRow, LibraryHeading, LibraryKey, LibraryPage, LibraryRename, LibraryReveal, LibrarySetRow, LibrarySideRow, LibrarySource,
    DrawingPoint, QueuedBrushInput, ResolvedLibrary, RowMark, RowSteps, SetKey, ERASER_HOME,
};
use crate::row_group::{GroupRow, LibraryGroup};
use crate::library_destinations::{SetListKey, SetListPurpose, SetListRow, SetListSession, SetListView};
use crate::brush_pack::{BrushExportTarget, BrushLibraryHostRequest, StagedBrushBackup};
use crate::brush_settings::{self, BrushSettingsSession};

pub fn import_capacity_error(
    capacity: crate::paper_library::BrushAssetCapacity,
    needed_entries: usize,
    needed_bytes: u64,
    l: &Localizer,
) -> Option<String> {
    if capacity.fits(needed_entries, needed_bytes) { return None; }
    if needed_entries > capacity.remaining_entries() {
        let mut args = fluent_bundle::FluentArgs::new();
        args.set("remaining", capacity.remaining_entries() as i64);
        Some(l.format(MessageId::BRUSH_LIBRARY_IMPORT_CAPACITY_ROOM, &args))
    } else {
        Some(l.text(MessageId::BRUSH_LIBRARY_IMPORT_CAPACITY_FULL).to_string())
    }
}

fn browsing_tool_for(family: Option<BrushSetFamily>, tool: Tool) -> Tool {
    match family {
        Some(f) if BrushSetFamily::of_tool(tool) != Some(f) => f.default_tool(),
        _ => library_tool(tool),
    }
}

fn listed_sets<'a>(resolved: &'a ResolvedLibrary, session: &BrushSettingsSession) -> &'a [SetKey] {
    match session.family {
        Some(family) => resolved.sets_of_family(family),
        None => resolved.sets_of(browsing_tool_for(None, session.browsing_tool)),
    }
}

fn shown_sets(resolved: &ResolvedLibrary, session: &BrushSettingsSession) -> Vec<SetKey> {
    listed_sets(resolved, session).iter().copied().filter(|&set| resolved.shows_library_of(set)).collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Landing { #[default] Opens, OpensDrawer, Stays, Named(LibraryRename) }

#[derive(Default)]
struct PublishedStep { arrived: BTreeSet<SetListKey>, landing: Landing, notice: Option<String>, undo: Option<u64> }

fn copied_brush_ids(tools: &ToolMemory, op: &BrushLibraryOp, out: &mut Vec<u32>) {
    match op {
        BrushLibraryOp::DuplicateBrush { id, .. } => out.push(*id),
        BrushLibraryOp::CopyBrushes { ids, .. } => out.extend_from_slice(ids),
        BrushLibraryOp::DuplicateSet { set } => out.extend_from_slice(ResolvedLibrary::of(tools).brushes_of(*set)),
        BrushLibraryOp::Each { ops } => for op in ops { copied_brush_ids(tools, op, out); },
        _ => {}
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn share_preferred(&self) -> bool {
        self.state.platform.prefers_share()
    }

    fn open_library_sheet(&mut self, sheet: BrushLibrarySheet, force_library: bool) -> UiChange {
        let (tool, set) = self.brush_location(self.state.brush.preset);
        let family = self.state.library_faces.brush_family(self.state.brush.preset, self.state.brush.tool);
        let s = self.brush_settings.get_or_insert_with(|| BrushSettingsSession {
            page: LibraryPage::Library,
            browsing_tool: tool,
            family,
            source: LibrarySource::Set { set },
            ..BrushSettingsSession::default()
        });
        if force_library { s.page = LibraryPage::Library; }
        (s.focused, s.undo_focus, s.library_sheet) = (true, true, Some(sheet));
        self.refresh_brush_settings();
        self.refresh_commands();
        self.changed(crate::regions::BRUSH | crate::regions::COMMANDS, false)
    }

    pub fn request_brush_drop(&mut self) -> Result<(u32, UiChange), String> {
        let id = self.reserve_request_id()?;
        self.queue_host_request(id, HostRequestKind::BrushLibrary { request: BrushLibraryHostRequest::PickImport });
        Ok((id, self.changed(crate::regions::HOST, false)))
    }

    pub fn open_brush_restore_sheet(&mut self, staged: StagedBrushBackup) -> UiChange {
        self.open_library_sheet(BrushLibrarySheet::RestoreBackup {
            id: crate::next_dialog_id(),
            token: staged.token,
            source_name: staged.source_name,
            asset_count: staged.asset_count,
            asset_bytes: staged.asset_bytes,
            capacity: staged.capacity,
            mixed_other_files: staged.mixed_other_files,
            mode: crate::brush_pack::RestoreBackupMode::Merge,
        }, true)
    }

    fn label_of(&self, target: LibraryRename) -> Arc<str> {
        let resolved = ResolvedLibrary::of(&self.tools);
        match target {
            LibraryRename::Set(set) => resolved.set_label(&self.tools, set, self.localization()),
            LibraryRename::Library(library) => resolved.library_label(&self.tools, library, self.localization()),
        }
    }

    fn finish_kept_name(&mut self, op: &BrushLibraryOp) -> bool {
        let session = self.brush_settings.as_ref();
        let opened = |target| session.is_some_and(|s| s.renaming == Some(target));
        let (name, now, open) = match op {
            BrushLibraryOp::RenameBrush { id, name } => {
                (name, self.tools.brushes.get(id).map(|own| own.name.as_str().into()), *id == self.state.brush.preset && session.is_some_and(|s| s.naming))
            }
            BrushLibraryOp::RenameSet { set, name } => (name, Some(self.label_of(LibraryRename::Set(*set))), opened(LibraryRename::Set(*set))),
            BrushLibraryOp::RenameLibrary { library, name } => (name, Some(self.label_of(LibraryRename::Library(*library))), opened(LibraryRename::Library(*library))),
            _ => return false,
        };
        let before = session.filter(|_| open).map(|s| Arc::clone(&s.name_before));
        if ![now, before].into_iter().flatten().any(|kept| *kept == *name.trim()) { return false; }
        if let Some(s) = self.brush_settings.as_mut() { (s.naming, s.renaming) = (false, None); }
        self.brush_history.break_coalescing();
        self.refresh_brush_settings();
        true
    }

    fn op_conflicts_held_presets(&self, op: &BrushLibraryOp, held: &[u32]) -> bool {
        use BrushLibraryOp::*;
        let hit = |ids: &[u32]| ids.iter().any(|id| held.contains(id));
        match op {
            DeleteBrush { id } | UpdateDefault { id } | ReorderBrush { id, .. } => held.contains(id),
            NewSet { brushes, .. } | StepBrushes { ids: brushes, .. } => hit(brushes),
            DeleteSet { set, brushes } => hit(brushes) || hit(ResolvedLibrary::of(&self.tools).brushes_of(*set)),
            DeleteLibrary { sets, brushes, .. } => hit(brushes) || {
                let r = ResolvedLibrary::of(&self.tools);
                sets.iter().any(|s| hit(r.brushes_of(*s)))
            },
            MoveBrushes { ids, destination, index, .. } => {
                let r = ResolvedLibrary::of(&self.tools);
                r.brushes_to_send(ids, *destination).is_ok_and(|u| u.iter().any(|id| (index.is_some() || r.set_of(*id) != Some(*destination)) && held.contains(id)))
            }
            ApplyHistory { .. } | ApplyValuesHistory { .. } => self.conflicts(control_offers::EditPlaces::BRUSH.union(control_offers::EditPlaces::BRUSH_CURVE)),
            RestoreBackup { pack, mode, .. } => crate::brush_pack::restore_backup_conflicts(&self.tools, pack, *mode, held, &self.state.localization),
            Each { ops } => ops.iter().any(|inner| self.op_conflicts_held_presets(inner, held)),
            RenameSet { .. } | DuplicateSet { .. } | ShowSetUnder { .. } | SetSetIcon { .. } | NewLibrary { .. }
            | RenameLibrary { .. } | MergeLibrary { .. } | MoveSets { .. } | ReorderLibrary { .. } | StepSet { .. }
            | CopyBrushes { .. } | SetPin { .. } | DuplicateBrush { .. } | RenameBrush { .. } | EnsureUids { .. }
            | ImportPack { .. } => false,
        }
    }

    fn brush_op_conflicts_held(&self, op: &BrushLibraryOp) -> bool {
        let held = self.occupied_brush_presets();
        self.op_conflicts_held_presets(op, &held)
    }

    pub(super) fn finish_copy_sources(&mut self, ids: &[u32]) -> GateResult<()> {
        if !ids.is_empty() && !self.replaying_brush_input() {
            self.defer_retire_controls(control_offers::RetireEnd::Finish, |s, e| ids.iter().any(|&id| s.holds_brush_preset(e, id)))?;
        }
        Ok(())
    }

    pub(super) fn run_brush_library_op(&mut self, op: BrushLibraryOp) -> GateResult<u32> {
        if self.brush_op_conflicts_held(&op) { return Ok(0); }
        if self.finish_kept_name(&op) { return Ok(crate::regions::BRUSH); }
        let mut copied = Vec::new();
        copied_brush_ids(&self.tools, &op, &mut copied);
        self.finish_copy_sources(&copied)?;
        self.check_session_gate()?;
        let at = self.drawing_point();
        let result = if self.managed_workspace.is_some() {
            self.request_pending_brush_op(WorkspaceCommand::BrushLibraryOp { op: Box::new(op) }).map(|()| crate::regions::HOST)
        } else {
            self.try_mutate_session(|m| op.apply(m.tools, m.tool_slots, m.localization)).and_then(|receipt| self.publish_brush_op(receipt, at))
        };
        if matches!(result, Err(GateError::Failed(_))) { self.close_sprung(); }
        result
    }

    fn close_sprung(&mut self) {
        if self.has_queued_brush_input() { return; }
        if let Some(session) = self.brush_settings.as_mut() { session.sprung.clear(); }
    }

    pub(crate) fn drain_queued_brush_actions(&mut self) -> UiChange {
        let mut combined = UiChange::default();
        let mut replayed = false;
        while let Some((input, (stroke, ink))) = self.pop_queued_brush_input() {
            replayed = true;
            let before = self.drawing_point_now();
            if let QueuedBrushInput::Action(UiAction::Invoke { command: command @ (CommandId::Undo | CommandId::Redo) }) = &input
                && !self.drawing_point().meets(before) && self.library_step(*command == CommandId::Redo).is_none() { continue; }
            let res: GateResult<UiChange> = match input {
                QueuedBrushInput::Action(action) => {
                    let closing = self.workspace_access == crate::WorkspaceAccess::Closed;
                    if closing { self.workspace_access = crate::WorkspaceAccess::Writable; }
                    let carried = match (ink, stroke.filter(|&k| self.live_stroke.is_some_and(|s| s.key == k)).and_then(|k| self.take_pending_press_ink(k.0, Some(k)))) {
                        (Some(mut a), Some(b)) => { a.merge(b); Some(a) }
                        (a, b) => a.or(b),
                    };
                    let result = self.replay_with_stroke_ink(stroke, carried, |session| session.dispatch(action).map_err(GateError::Failed));
                    if closing { self.workspace_access = crate::WorkspaceAccess::Closed; }
                    result
                }
                QueuedBrushInput::TipImported { preset, target, asset, kind, replace_first } => self
                    .apply_imported_tip_to_brush(preset, target, asset, kind, replace_first)
                    .map(|()| {
                        self.refresh_brush_settings();
                        self.changed(crate::regions::BRUSH | crate::regions::SETTINGS | crate::regions::HOST, true)
                    }),
                QueuedBrushInput::TextureImported { preset, target, asset } => self
                    .apply_imported_texture_to_brush(preset, target, asset)
                    .map(|()| {
                        self.refresh_brush_settings();
                        self.changed(crate::regions::BRUSH | crate::regions::SETTINGS | crate::regions::HOST, true)
                    }),
                QueuedBrushInput::CommitSpring => self.commit_spring_memory(),
                QueuedBrushInput::ResetBrushes => self.reset_brushes().map_err(GateError::Failed),
                QueuedBrushInput::RememberToolSlots => self
                    .remember_tool_slots()
                    .map(|()| self.changed(crate::regions::BRUSH | crate::regions::COMMANDS, false)),
                QueuedBrushInput::CancelWorkspaceGesture => self.cancel_workspace_gesture_on_blur(),
            };
            match res {
                Ok(change) => combined = combined.merged(change),
                Err(GateError::Deferred) => {}
                Err(GateError::Failed(error)) => { self.notify(error); combined = combined.merged(self.changed(crate::regions::BRUSH | crate::regions::HOST, false)); }
            }
            self.move_queued_brush_inputs(before, self.drawing_point_now());
        }
        if replayed && self.refresh_commands() { combined = combined.merged(self.changed(crate::regions::COMMANDS, false)); }
        self.release_pressed_offers_if_idle();
        combined
    }

    fn brush_curve_drag_valid(&self) -> bool {
        self.brush_settings.as_ref().and_then(|s| s.curve_drag.as_ref()).is_some_and(|d| {
            d.preset == self.state.brush.preset
                && self.tools.curve_points(d.preset, d.key).ok().is_some_and(|stored| brush_settings::same_curve_points(&stored, &d.baseline))
        })
    }

    fn revalidate_brush_curve_drag(&mut self) -> bool {
        let had = self.brush_settings.as_ref().is_some_and(|s| s.curve_drag.is_some());
        if had && !self.brush_curve_drag_valid() {
            if let Some(s) = self.brush_settings.as_mut() { s.curve_drag = None; s.curve_epoch = s.curve_epoch.wrapping_add(1); }
            self.controls.active_brush_curve = None;
            return true;
        }
        false
    }

    fn finish_tools_sync(
        &mut self,
        active_before: u32,
        active_tool_before: Tool,
        brush_before: Option<layer_core::BrushSnapshot>,
        notify_dropped: bool,
    ) -> Result<(), String> {
        let previews_dropped = self.revalidate_brush_previews() | self.revalidate_brush_curve_drag();
        let (active_after, before) = (self.state.brush.preset, Arc::clone(&self.state.library_faces.resolved));
        let erasing = active_tool_before == Tool::Eraser;
        if !self.tools.exists(active_after) || (erasing && !self.tools.can_erase(active_after)) {
            let fallback = self.tools.fallback_brush_for(active_after, active_tool_before, erasing);
            match self.select_brush_preserving_recent(fallback, erasing) {
                Ok(()) => {}
                Err(GateError::Deferred) => {
                    self.queue_brush_input_if_pending(QueuedBrushInput::Action(tools::select_brush_action(fallback, erasing)));
                }
                Err(GateError::Failed(error)) => return Err(error),
            }
        } else if active_after == active_before {
            let brush_after = self.tools.brush_in_for(active_after, self.engine.document().composition().color.space, erasing).ok();
            let tool_after = if erasing { Some(Tool::Eraser) } else { self.tools.tool_of(active_after) };
            let has_curve_drag = self.brush_settings.as_ref().and_then(|s| s.curve_drag.as_ref()).is_some_and(|d| d.preset == active_after);
            if brush_after != brush_before || tool_after.is_some_and(|t| t != active_tool_before) {
                self.activate_brush_keeping_memory(active_after, erasing)?;
                if notify_dropped {
                    self.on_live_brush_switched();
                }
            } else if previews_dropped || has_curve_drag || self.has_brush_preview_for(active_after, erasing) {
                self.reconfigure_active_brush_with(false)?;
            }
        }
        let dropped = self.brush_history.revalidate(&self.tools, &self.state.localization);
        if dropped || notify_dropped {
            self.retire_brush_notice_unless(self.brush_history.latest_step_id().unwrap_or(0));
        }
        self.reconcile_library_session_after_mutation(&before, None);
        if notify_dropped && dropped { self.raise_message_notice(MessageId::BRUSH_LIBRARY_CHANGED_IN_OTHER_WINDOW); }
        self.refresh_tools();
        self.refresh_brush_settings();
        self.refresh_commands();
        Ok(())
    }

    pub fn apply_accepted_brush_op(
        &mut self,
        tools: Option<ToolMemory>,
        tool_slots: Option<ToolSlotMemory>,
        receipt: BrushLibraryReceipt,
    ) -> Result<UiChange, String> {
        let (active_before, active_tool_before) = (self.state.brush.preset, self.state.brush.tool);
        let space = self.engine.document().composition().color.space;
        let brush_before = self.tools.brush_in_for(active_before, space, active_tool_before == Tool::Eraser).ok();
        if tools.as_ref().is_some_and(|t| t.brush_in_for(active_before, space, active_tool_before == Tool::Eraser).ok() != brush_before) {
            self.defer_retire_controls_str(control_offers::RetireEnd::Finish, |s, e| s.holds_brush(e) && !s.holds_brush_preview(e))?;
        }
        let at = self.sync_accept_brush_op(tools, tool_slots, &receipt);
        let publish_regions = self.publish_brush_op(receipt, at).unwrap_or(0);
        let _ = self.finish_tools_sync(active_before, active_tool_before, brush_before, false);
        let change = self.changed(crate::regions::BRUSH | crate::regions::COMMANDS | crate::regions::HOST | publish_regions, false);
        Ok(change.merged(self.drain_queued_brush_actions()))
    }

    pub fn apply_tools_reload(&mut self, tools: ToolMemory, tool_slots: ToolSlotMemory) -> Result<UiChange, String> {
        let (active, active_tool) = (self.state.brush.preset, self.state.brush.tool);
        let space = self.engine.document().composition().color.space;
        let before_brush = self.tools.brush_in_for(active, space, active_tool == Tool::Eraser).ok();
        if tools.brush_in_for(active, space, active_tool == Tool::Eraser).ok() != before_brush {
            self.defer_retire_controls_str(control_offers::RetireEnd::Finish, |s, e| s.holds_brush(e) && !s.holds_brush_preview(e))?;
        }
        self.sync_reload_tools(tools, tool_slots);
        self.finish_tools_sync(active, active_tool, before_brush, true)?;
        Ok(self.changed(crate::regions::BRUSH | crate::regions::COMMANDS | crate::regions::HOST, false))
    }

    pub fn finish_rejected_brush_op(&mut self, history_step: Option<u64>) -> UiChange {
        self.sync_reject_brush_op();
        self.pending_brush_export = None;
        self.close_sprung();
        if let Some(step_id) = history_step {
            self.brush_history.reject_step(step_id, &self.tools, &self.state.localization);
            self.retire_brush_notice_unless(self.brush_history.latest_step_id().unwrap_or(0));
            self.refresh_brush_settings();
            self.refresh_commands();
        }
        let change = self.changed(crate::regions::BRUSH | crate::regions::COMMANDS, false);
        change.merged(self.drain_queued_brush_actions())
    }

    pub(super) fn publish_brush_op(&mut self, receipt: BrushLibraryReceipt, at: DrawingPoint) -> GateResult<u32> {
        if matches!(receipt.effect, BrushOpEffect::EnsuredUids { .. }) {
            return if let Some(target) = self.pending_brush_export.take() {
                self.request(HostRequestKind::BrushLibrary { request: BrushLibraryHostRequest::Export { target } })?;
                Ok(crate::regions::HOST)
            } else { Ok(0) };
        }
        let landed = receipt.target_set.filter(|_| receipt.changed).map(|set| ResolvedLibrary::of(&self.tools).library_of(set));
        let landed = landed.filter(|library| self.brush_settings.as_ref().is_some_and(|s| s.sprung.contains(library)));
        self.close_sprung();
        if !receipt.changed && !matches!(receipt.effect, BrushOpEffect::RestoredBackup { .. }) { return Ok(0); }
        if let Some(library) = landed { self.mutate_session(|m| m.tools.folded_libraries.remove(&library))?; }
        let (before, moved, target_set, label) = (Arc::clone(&self.state.library_faces.resolved), receipt.target_brush, receipt.target_set, receipt.label.clone());
        let step = self.publish_brush_step(receipt, at)?;
        self.reconcile_library_session_after_mutation(&before, moved);
        let extra_regions = self.show_brush_step(step, target_set, label)?;
        self.refresh_tools();
        self.refresh_brush_settings();
        self.refresh_commands();
        Ok(crate::regions::BRUSH | crate::regions::COMMANDS | crate::regions::HOST | extra_regions)
    }

    fn publish_brush_step(&mut self, receipt: BrushLibraryReceipt, at: DrawingPoint) -> GateResult<PublishedStep> {
        if let BrushOpEffect::RestoredBackup { notice } = receipt.effect {
            let before_active = self.state.brush.preset;
            let erasing = self.is_erasing();
            if let Some(s) = self.brush_settings.as_mut() { s.library_sheet = None; }
            if !self.tools.exists(before_active) || (erasing && !self.tools.can_erase(before_active)) {
                let fallback = self.tools.fallback_brush_for(before_active, self.state.brush.tool, erasing);
                self.select_brush_preserving_recent(fallback, erasing)?;
            } else {
                self.activate_brush_keeping_memory(before_active, erasing)?;
                self.on_live_brush_switched();
            }
            let arrived = receipt.patch.arrivals(true);
            let undo = if receipt.changed {
                let step_id = self.brush_history.record_patch(
                    receipt.label, receipt.target_brush, receipt.target_set, receipt.patch, Vec::new(), receipt.slot_changes, before_active, None, &self.tools, at,
                );
                self.retire_brush_notice_unless(step_id);
                Some(step_id)
            } else { None };
            return Ok(PublishedStep { arrived, notice: Some(notice), undo, ..PublishedStep::default() });
        }
        if let BrushOpEffect::History { redo, step_id, applied_values } = receipt.effect {
            let committed = self.brush_history.commit_step(redo, step_id, &self.tools, at);
            let (named, arrived) = committed.as_ref().map(|step| (step.named.clone(), step.arrived.clone())).unwrap_or_default();
            let keep_curve = self.brush_curve_drag_valid();
            if let Some(session) = self.brush_settings.as_mut() {
                if !keep_curve { session.curve_drag = None; session.curve_epoch = session.curve_epoch.wrapping_add(1); }
                (session.naming, session.renaming) = (false, None);
            }
            if !keep_curve { self.controls.active_brush_curve = None; }
            let (before_active, fallback_active, values_delta) = if let Some(c) = committed {
                let mut settings_changed = false;
                for (id, bm) in c.restore_bookmarks {
                    self.state.settings.slider_bookmarks.insert(id.to_string(), bm);
                    settings_changed = true;
                }
                for id in c.forget_bookmarks {
                    settings_changed |= self.state.settings.slider_bookmarks.remove(&id.to_string()).is_some();
                }
                if settings_changed { self.request_settings_save()?; }
                (c.before_active, c.fallback_active, c.values_delta)
            } else { (None, None, None) };

            if let Some(preset) = applied_values {
                if preset == self.state.brush.preset {
                    let erasing = self.is_erasing();
                    if erasing && !self.tools.can_erase(preset) {
                        let fallback = self.tools.fallback_brush_for(preset, self.state.brush.tool, true);
                        self.select_brush_preserving_recent(fallback, true)?;
                    } else {
                        self.activate_brush_keeping_memory(preset, erasing)?;
                        self.on_live_brush_values_step(values_delta.as_ref());
                    }
                }
            } else {
                let current = self.state.brush.preset;
                let erasing = self.is_erasing();
                let removed_current = !self.tools.exists(current) || (erasing && !self.tools.can_erase(current));
                let valid = |id: u32| self.tools.exists(id) && (!erasing || self.tools.can_erase(id));
                let next = if removed_current {
                    (if redo { fallback_active } else { before_active })
                        .filter(|id| valid(*id))
                        .or_else(|| receipt.target_brush.filter(|id| valid(*id)))
                        .unwrap_or_else(|| self.tools.fallback_brush_for(current, self.state.brush.tool, erasing))
                } else if !redo && fallback_active == Some(current) && let Some(prev) = before_active.filter(|id| valid(*id)) {
                    prev
                } else {
                    current
                };
                if removed_current && next != current {
                    self.select_brush_preserving_recent(next, erasing)?;
                } else {
                    self.activate_brush_keeping_memory(next, erasing)?;
                }
            }
            self.retire_brush_notice_unless(self.brush_history.latest_step_id().unwrap_or(0));
            let text = if redo { MessageId::BRUSH_LIBRARY_REDONE } else { MessageId::BRUSH_LIBRARY_UNDONE };
            let notice = named.map(|step| brush_settings::step_text(text, &step, &self.state.localization));
            return Ok(PublishedStep { arrived, notice, ..PublishedStep::default() });
        }

        if let Some(s) = self.brush_settings.as_mut() { s.group = None; }
        let before_active = self.state.brush.preset;
        let mut deleted_bookmarks = Vec::new();
        let mut fallback_active = None;
        let mut step = PublishedStep { arrived: receipt.patch.arrivals(true), ..PublishedStep::default() };
        match receipt.effect {
            BrushOpEffect::CreatedSet(_, key) => {
                step.landing = Landing::Named(LibraryRename::Set(key));
                self.sync_active_brush_tool_after_library_change()?;
            }
            BrushOpEffect::CreatedLibrary(library) => step.landing = Landing::Named(LibraryRename::Library(library)),
            BrushOpEffect::Renamed(target) => {
                if let Some(s) = self.brush_settings.as_mut() && s.renaming == Some(target) { s.renaming = None; }
                self.sync_active_brush_tool_after_library_change()?;
            }
            BrushOpEffect::Moved(notice) => {
                if let Some(s) = self.brush_settings.as_mut() { s.library_sheet = None; }
                self.sync_active_brush_tool_after_library_change()?;
                (step.landing, step.notice) = (Landing::Stays, Some(notice));
            }
            BrushOpEffect::RenamedBrush(id) => {
                if id == self.state.brush.preset && let Some(s) = self.brush_settings.as_mut() { s.naming = false; }
                self.sync_active_brush_tool_after_library_change()?;
            }
            BrushOpEffect::UpdatedDefault(id) => {
                if id == self.state.brush.preset {
                    self.activate_brush_keeping_memory(id, self.is_erasing())?;
                } else {
                    self.sync_active_brush_tool_after_library_change()?;
                }
            }
            BrushOpEffect::DuplicatedBrush(copy) => {
                let erasing = self.is_erasing();
                if self.tools.exists(copy) && (!erasing || self.tools.can_erase(copy)) {
                    self.select_brush_preserving_recent(copy, erasing)?;
                    if let Some(set) = receipt.target_set { self.reveal_library(ResolvedLibrary::of(&self.tools).library_of(set))?; }
                    let name = self.tools.brushes.get(&copy).map_or_else(|| Arc::from(""), |own| Arc::from(own.name.as_str()));
                    if let Some(s) = self.brush_settings.as_mut() {
                        s.page = LibraryPage::Brush;
                        (s.naming, s.name_before) = (true, name);
                    }
                } else {
                    let fallback = self.tools.fallback_brush_for(copy, self.state.brush.tool, erasing);
                    self.select_brush_preserving_recent(fallback, erasing)?;
                }
            }
            BrushOpEffect::Deleted { brushes, source_tool, notice } => {
                let erasing = self.is_erasing();
                for &(id, _) in &brushes {
                    if let Some(bm) = self.forget_bookmarks(id)? { deleted_bookmarks.push((id, bm)); }
                }
                if let Some(&(_, base)) = brushes.iter().find(|(id, _)| *id == before_active) {
                    let fallback = if erasing {
                        self.tools.fallback_brush_for(before_active, self.state.brush.tool, true)
                    } else {
                        source_tool.map(|t| self.tools.tool(t)).unwrap_or(base)
                    };
                    fallback_active = Some(fallback);
                    self.select_brush_preserving_recent(fallback, erasing)?;
                } else {
                    self.sync_active_brush_tool_after_library_change()?;
                }
                if let Some(s) = self.brush_settings.as_mut() { s.library_sheet = None; }
                step.notice = Some(notice);
            }
            BrushOpEffect::Imported { notice } => {
                self.sync_active_brush_tool_after_library_change()?;
                (step.landing, step.notice) = (Landing::OpensDrawer, Some(notice));
            }
            BrushOpEffect::None | BrushOpEffect::History { .. } | BrushOpEffect::EnsuredUids { .. } | BrushOpEffect::RestoredBackup { .. } => {
                if let Some(s) = self.brush_settings.as_mut() { s.library_sheet = None; }
                self.sync_active_brush_tool_after_library_change()?;
            }
        }
        let step_id = self.brush_history.record_patch(
            receipt.label, receipt.target_brush, receipt.target_set, receipt.patch,
            deleted_bookmarks, receipt.slot_changes, before_active, fallback_active, &self.tools, at,
        );
        if let Landing::Named(target) = step.landing { self.brush_history.join_name_of(target); }
        self.retire_brush_notice_unless(step_id);
        Ok(PublishedStep { undo: Some(step_id), ..step })
    }

    fn show_brush_step(&mut self, step: PublishedStep, target_set: Option<SetKey>, label: String) -> GateResult<u32> {
        let resolved = ResolvedLibrary::of(&self.tools);
        let here = |key: SetListKey| step.arrived.contains(&key);
        let first = |sets: &[SetKey], family: Option<BrushSetFamily>| {
            let brush = |set: SetKey| resolved.brushes_of_in_family(set, family).into_iter().find(|&id| here(SetListKey::Brush(id)));
            sets.iter().find_map(|&set| Some((set, Some(brush(set)?)))).or_else(|| sets.iter().find(|&&set| here(SetListKey::Set(set))).map(|&set| (set, None)))
        };
        let drawer = self.brush_settings.as_ref().filter(|s| s.lists_brushes());
        let arrived = first(&resolved.grouped_sets(), None);
        let listed = drawer.and_then(|s| first(&shown_sets(&resolved, s), s.family)).map(|(set, _)| set);
        let mut in_view = drawer.is_some_and(|s| s.page == LibraryPage::Library || here(SetListKey::Brush(self.state.brush.preset))) && match step.landing {
            Landing::Stays => arrived.is_some_and(|(set, _)| drawer.is_some_and(|s| s.source == LibrarySource::Set { set })),
            _ => listed.is_some(),
        };
        let mut regions = 0;
        match step.landing {
            Landing::Stays => {}
            Landing::Named(target) => {
                in_view = true;
                regions |= self.begin_library_rename(target, target_set)?;
                if let LibraryRename::Set(set) = target { self.look_at_set(set)?; }
            }
            Landing::Opens | Landing::OpensDrawer => if let Some(set) = listed {
                self.look_at_set(set)?;
            } else if let Some((set, brush)) = arrived.filter(|&(set, _)| step.landing == Landing::OpensDrawer && resolved.shows_library_of(set)) {
                regions |= self.reveal_library_target(set, brush)?;
                in_view = true;
            },
        }
        let with_library = resolved.libraries.iter().filter(|&&library| here(SetListKey::Library(library))).flat_map(|&library| resolved.sets_of_library(library));
        let hidden = arrived.is_some() && !in_view;
        if step.landing != Landing::Stays && !hidden {
            self.bring_rows_into_view(with_library.map(|&set| SetListKey::Set(set)).chain(step.arrived.iter().copied()));
        }
        let told = step.notice.filter(|_| hidden || arrived.is_none() || step.landing != Landing::Stays);
        if let Some(text) = told.or(hidden.then_some(label)) {
            let show = arrived.filter(|_| hidden).map(|(set, brush)| match brush {
                Some(id) => BrushLibraryAction::ShowInLibrary { id },
                None => BrushLibraryAction::ShowSet { set },
            });
            self.notify_brush_step(text, show, step.undo);
        }
        Ok(regions)
    }

    fn look_at_set(&mut self, set: SetKey) -> GateResult<()> {
        let resolved = ResolvedLibrary::of(&self.tools);
        self.reveal_library(resolved.library_of(set))?;
        if let Some(s) = self.brush_settings.as_mut() {
            s.browsing_tool = browsing_tool_for(s.family, resolved.primary_tool_of_set(set).unwrap_or(s.browsing_tool));
            (s.source, s.search_return_source) = (LibrarySource::Set { set }, None);
        }
        Ok(())
    }

    fn bring_rows_into_view(&mut self, rows: impl IntoIterator<Item = SetListKey>) {
        if !self.brush_settings.as_ref().is_some_and(BrushSettingsSession::lists_brushes) { return; }
        let rows: BTreeSet<_> = rows.into_iter().collect();
        if rows.is_empty() { return; }
        self.library_reveal = LibraryReveal { epoch: self.library_reveal.epoch.wrapping_add(1), rows };
    }

    pub(super) fn show_chosen_brush(&mut self, previous: u32) {
        let id = self.state.brush.preset;
        if id == previous || self.temporary_tool() { return; }
        let Some(session) = self.brush_settings.as_mut().filter(|session| session.clicked != Some(GroupRow::Brush(id))) else { return };
        session.clicked = None;
        let set = ResolvedLibrary::of(&self.tools).set_of(id).map(SetListKey::Set);
        self.bring_rows_into_view(set.into_iter().chain([SetListKey::Brush(id)]));
    }

    fn matching_brush_drawer_for(&self, anchor: &crate::DrawerAnchor, family: BrushSetFamily) -> Option<crate::ContentDrawer> {
        let layout = &self.state.workspace.layout;
        let fixed = layout.fixed_settings_at(*anchor);
        match anchor {
            crate::DrawerAnchor::Header { .. } => layout.header.entries().find_map(|entry| {
                let crate::HeaderItem::Tool { control } = entry.item else { return None };
                let control = self.state.resolve_group(control, fixed).map_or(control, |(_, _, _, resolved)| resolved);
                (control.drawer_brush_family_in(fixed) == Some(family))
                    .then(|| crate::ContentDrawer::for_control_in(control, crate::DrawerAnchor::Header { id: entry.id }, fixed).ok())
                    .flatten()
            }),
            crate::DrawerAnchor::Phone { .. } => {
                let grid = self.state.effective_phone_grid();
                let tile_anchor = grid.tiles.iter().find_map(|tile| {
                    let raw = tile.kind.control()?;
                    let anchor = crate::DrawerAnchor::Phone {
                        anchor: crate::PhoneDrawerAnchor::Tool(tile.id),
                    };
                    let control = self.state.resolve_group(raw, fixed).map_or(raw, |(_, _, _, resolved)| resolved);
                    let matches = raw.drawer_brush_family_in(fixed) == Some(family)
                        || control.drawer_brush_family_in(fixed) == Some(family);
                    matches.then_some(anchor)
                });
                let next_anchor = tile_anchor.unwrap_or(crate::DrawerAnchor::Phone {
                    anchor: crate::PhoneDrawerAnchor::Sheet,
                });
                Some(crate::ContentDrawer::for_picker(
                    crate::DrawerPicker::Brush { family },
                    next_anchor,
                ))
            }
            crate::DrawerAnchor::Tile { panel, .. } => layout.panel(*panel).ok().and_then(|p| p.tiles().iter().find_map(|tile| {
                let control = self.state.resolve_group(tile.control, fixed).map_or(tile.control, |(_, _, _, resolved)| resolved);
                (control.drawer_brush_family_in(fixed) == Some(family))
                    .then(|| crate::ContentDrawer::for_control_in(control, crate::DrawerAnchor::Tile { panel: *panel, tile: tile.id }, fixed).ok())
                    .flatten()
            })),
            crate::DrawerAnchor::Column { .. } | crate::DrawerAnchor::Button { .. } | crate::DrawerAnchor::QuickMenu { .. } => None,
        }
    }

    pub(super) fn reveal_library(&mut self, library: LibraryKey) -> GateResult<()> {
        let shown = self.tools.shown_library.filter(|&shown| self.tools.has_library(shown));
        if shown == Some(library) || (shown.is_none() && !self.tools.folded_libraries.contains(&library)) { return Ok(()); }
        self.mutate_session(|m| match shown {
            Some(_) => m.tools.shown_library = Some(library),
            None => { m.tools.folded_libraries.remove(&library); }
        })
    }

    pub(super) fn brush_for_shown_tool(&self, sets: &[SetKey]) -> Option<UiAction> {
        let (tool, resolved, in_use) = (self.state.shown_tool(), &self.state.library_faces.resolved, self.state.brush.preset);
        let action = |id: u32| tools::select_brush_action(id, tool == Tool::Eraser && self.tools.is_borrowed_eraser(id));
        let fits = |id: u32| (id == in_use || resolved.brush_memory_tool(&self.tools, id).map(library_tool) == Some(library_tool(tool)))
            && self.path_brush_refusal(&action(id)).is_none();
        self.tools.brush_among(resolved, sets, Some(in_use), &self.tools.recent, fits).map(|(_, id)| action(id))
    }

    fn begin_library_rename(&mut self, target: LibraryRename, looked_at: Option<SetKey>) -> GateResult<u32> {
        let resolved = ResolvedLibrary::of(&self.tools);
        let library = match target {
            LibraryRename::Set(set) => resolved.library_of(set),
            LibraryRename::Library(library) => library,
        };
        let mut extra = 0;
        let open = self.brush_settings.as_ref().is_some_and(|s| s.page == LibraryPage::Library && s.lists_brushes());
        if let Some(set) = looked_at.or_else(|| resolved.sets_of_library(library).first().copied())
            .or_else(|| resolved.set_of(self.state.brush.preset)).filter(|_| !open)
        {
            extra |= self.reveal_library_target(set, None)?;
        }
        if matches!(target, LibraryRename::Set(_)) || self.tools.shown_library.is_some() { self.reveal_library(library)?; }
        let name = self.label_of(target);
        if let Some(s) = self.brush_settings.as_mut() { (s.renaming, s.name_before) = (Some(target), name); }
        Ok(extra)
    }

    pub(super) fn keep_shown_library_open(&mut self) {
        let resolved = &self.state.library_faces.resolved;
        let Some(session) = self.brush_settings.as_mut() else { return };
        let LibrarySource::Set { set } = session.source else { return };
        let Some(shown) = resolved.shown_library.filter(|&shown| resolved.has_set(set) && resolved.library_of(set) != shown) else { return };
        let candidates = resolved.in_library(listed_sets(resolved, session), shown);
        let (recents, erasers) = (self.tools.recents(session.family), session.family == Some(BrushSetFamily::Eraser));
        session.source = self.tools.brush_among(resolved, &candidates, Some(self.state.brush.preset), recents, |id| !erasers || resolved.can_erase(id))
            .map(|(set, _)| set).or_else(|| candidates.first().copied())
            .map_or(LibrarySource::Recent, |set| LibrarySource::Set { set });
        if let LibrarySource::Set { set } = session.source { self.bring_rows_into_view([SetListKey::Set(set)]); }
    }

    pub(super) fn reveal_library_target(&mut self, set: SetKey, brush: Option<u32>) -> GateResult<u32> {
        let resolved = ResolvedLibrary::of(&self.tools);
        if !resolved.has_set(set) { return Ok(0); }
        self.reveal_library(resolved.library_of(set))?;
        let target_tool = brush.and_then(|id| self.tools.tool_of(id)).map(library_tool)
            .filter(|&t| resolved.set_has_tool(set, t))
            .or_else(|| resolved.primary_tool_of_set(set))
            .unwrap_or(Tool::Brush);
        let current_family = self.brush_settings.as_ref().and_then(|s| s.family);
        let target_family = current_family
            .filter(|&f| resolved.set_in_family(set, f))
            .or_else(|| BrushSetFamily::of_tool(target_tool).filter(|&f| resolved.set_in_family(set, f)))
            .or_else(|| (target_tool == Tool::Eraser && self.fixed_settings_presented()).then_some(BrushSetFamily::Eraser))
            .or_else(|| resolved.primary_family_of_set(set));

        let mut extra = 0u32;
        let previous_opener = self.state.customization.drawer.as_ref().and_then(|d| d.opener);
        let anchored = match self.state.customization.drawer.as_ref().and_then(|d| d.brush_family().map(|f| (d.anchor, f))) {
            Some((_, drawer_family)) if target_family == Some(drawer_family) => true,
            Some((anchor, _)) => {
                if let Some(next_family) = target_family
                    && let Some(mut next_drawer) = self.matching_brush_drawer_for(&anchor, next_family)
                {
                    next_drawer.opener = previous_opener;
                    self.open_drawer(next_drawer);
                    extra |= crate::regions::CUSTOMIZATION | crate::regions::LAYOUT;
                    true
                } else {
                    self.state.customization.drawer = None;
                    extra |= crate::regions::CUSTOMIZATION | crate::regions::LAYOUT;
                    false
                }
            }
            None => {
                if self.phone_layout().is_some() {
                    extra |= self.close_phone_sheets_except(Some(crate::PhoneSheetKind::BrushSettings));
                }
                false
            }
        };

        let s = self.brush_settings.get_or_insert_with(BrushSettingsSession::default);
        let browsing_tool = browsing_tool_for(target_family, target_tool);
        s.anchored = anchored;
        s.page = LibraryPage::Library;
        s.family = target_family;
        s.picker = target_family.filter(|_| anchored).map(|family| crate::DrawerPicker::Brush { family });
        s.browsing_tool = browsing_tool;
        s.source = LibrarySource::Set { set };
        s.search_return_source = None;
        s.renaming = None;
        s.library_sheet = None;
        s.focused = true;
        s.undo_focus = true;
        self.bring_rows_into_view(std::iter::once(SetListKey::Set(set)).chain(brush.map(SetListKey::Brush)));
        Ok(extra | crate::regions::BRUSH | crate::regions::COMMANDS)
    }

    pub(crate) fn search_follows_brush(&mut self) -> bool {
        if self.interaction.applying_hold || self.interaction.hold_base.is_some() { return false; }
        let set = self.brush_location(self.state.brush.preset).1;
        let Some(session) = self.brush_settings.as_ref().filter(|session| session.anchored && matches!(session.source, LibrarySource::Search { .. })) else { return false };
        let Some(family) = BrushSetFamily::of_tool(self.state.brush.tool).filter(|&family| session.family.is_some_and(|shown| shown != family)) else { return false };
        let Some((anchor, opener)) = self.state.customization.drawer.as_ref().map(|drawer| (drawer.anchor, drawer.opener)) else { return false };
        let Some(next) = self.matching_brush_drawer_for(&anchor, family) else { return false };
        self.open_drawer(crate::ContentDrawer { opener, ..next });
        if let Some(session) = self.brush_settings.as_mut() {
            (session.family, session.picker) = (Some(family), Some(crate::DrawerPicker::Brush { family }));
            session.search_return_source = Some(LibrarySource::Set { set });
        }
        true
    }

    fn brush_location(&self, id: u32) -> (Tool, SetKey) {
        let resolved = &self.state.library_faces.resolved;
        let set = resolved.set_of(id).unwrap_or_else(|| SetKey::Builtin(tools::group(self.tools.base_id(id))));
        let tool = resolved.brush_memory_tool(&self.tools, id)
            .or_else(|| self.tools.tool_of(id))
            .map(library_tool)
            .or_else(|| resolved.primary_tool_of_set(set))
            .unwrap_or(Tool::Brush);
        (tool, set)
    }

    pub(super) fn sync_brush_drawer(&mut self) -> u32 {
        let mut extra = 0u32;
        let picker = self.state.customization.drawer.as_ref().and_then(|d| d.picker);
        if picker != Some(crate::DrawerPicker::Fonts) { extra |= self.close_fonts().unwrap_or_default(); }
        if let Some(picker) = picker {
            let needs_open = self.brush_settings.as_ref().is_none_or(|s| !s.anchored || s.picker != Some(picker));
            if needs_open {
                if self.brush_settings.is_some() && let Ok(c) = self.retire_controls(control_offers::RetireEnd::Finish, Self::holds_brush_editor) {
                    extra |= c.regions;
                }
                let prev = self.brush_settings.take();
                let mut session = BrushSettingsSession {
                    page: LibraryPage::Library,
                    picker: Some(picker),
                    anchored: true,
                    section: prev.as_ref().map_or_else(brush_settings::BrushSettingsSection::default, |s| s.section),
                    focused: true,
                    undo_focus: matches!(picker, crate::DrawerPicker::Brush { .. }),
                    ..BrushSettingsSession::default()
                };
                match picker {
                    crate::DrawerPicker::Brush { family } => {
                        let resolved = &self.state.library_faces.resolved;
                        let active_set = (family != BrushSetFamily::Eraser || self.is_erasing())
                            .then(|| resolved.set_of(self.state.brush.preset))
                            .flatten()
                            .filter(|&set| resolved.set_in_family(set, family))
                            .or_else(|| resolved.first_set_of_family(family))
                            .unwrap_or_else(|| family.default_set());
                        session.source = LibrarySource::Set { set: active_set };
                        session.browsing_tool = family.default_tool();
                        session.family = Some(family);
                        self.library_reveal.rows.clear();
                        self.brush_history.seed(self.state.brush.preset, &self.tools.values(self.state.brush.preset));
                    }
                    crate::DrawerPicker::FillAndShape => {
                        let active_set = self.fill_and_shape_active_set();
                        let entry = self.drawer_pickers.entry(picker).or_default();
                        if entry.query.trim().is_empty() {
                            entry.set = Some(crate::DrawerPickerSetKey::Slot { slot: active_set });
                        }
                    }
                    crate::DrawerPicker::Filters => {
                        let active_cat = self.filter_active_category();
                        let entry = self.drawer_pickers.entry(picker).or_default();
                        let phone = self.state.customization.drawer.as_ref().is_some_and(|d| matches!(d.anchor, DrawerAnchor::Phone { .. }));
                        if entry.query.trim().is_empty()
                            && let Some(category) = active_cat
                            && (entry.set.is_none() || (!phone && self.filter_trial.is_some()))
                        {
                            entry.set = Some(crate::DrawerPickerSetKey::FilterCategory { category });
                        }
                    }
                    crate::DrawerPicker::Select => {}
                    crate::DrawerPicker::Fonts => {
                        extra |= self.open_fonts();
                    }
                }
                if let Some(prev) = prev {
                    session.open_inputs = prev.open_inputs;
                    session.expanded_inputs = prev.expanded_inputs;
                    session.curve_choice = prev.curve_choice;
                    session.held_responses = prev.held_responses;
                    session.curve_epoch = prev.curve_epoch;
                }
                self.brush_settings = Some(session);
                self.controls.bump_brush_settings_serial();
                extra |= self.invalidate_controls(control_offers::SurfaceMask::BRUSH_SETTINGS);
                self.refresh_brush_settings();
                self.refresh_commands();
                extra |= crate::regions::BRUSH | crate::regions::COMMANDS;
            }
            let want = match self.brush_settings.as_ref().map(|s| s.page) {
                Some(LibraryPage::Brush) => crate::DrawerDismissal::Explicit,
                _ => crate::DrawerDismissal::OutsideContact,
            };
            if let Some(drawer) = self.state.customization.drawer.as_mut() && drawer.dismissal != want {
                drawer.dismissal = want;
                extra |= crate::regions::CUSTOMIZATION;
            }
        } else if self.brush_settings.as_ref().is_some_and(|s| s.anchored) {
            if let Ok(c) = self.retire_controls(control_offers::RetireEnd::Finish, Self::holds_brush_editor) { extra |= c.regions; }
            self.brush_settings = None;
            self.state.brush_settings = None;
            extra |= self.invalidate_controls(control_offers::SurfaceMask::BRUSH_SETTINGS);
            self.refresh_commands();
            extra |= crate::regions::BRUSH | crate::regions::COMMANDS;
        }
        extra
    }

    pub(super) fn brush_library_action(&mut self, action: BrushLibraryAction) -> GateResult<UiChange> {
        let session_family = self.brush_settings.as_ref().and_then(|s| s.family);
        let scoped_op = match &action {
            BrushLibraryAction::NewSet { tool } => {
                Some(BrushLibraryOp::NewSet { tool: *tool, library: self.library_for_new_set(), keep_tool: !self.fixed_settings_presented(), brushes: Vec::new() })
            }
            BrushLibraryAction::NewSetWith { ids } => {
                let resolved = &self.state.library_faces.resolved;
                let source = ids.first().and_then(|&id| resolved.set_of(id));
                let library = resolved.shown_library.or(source.map(|set| resolved.library_of(set))).unwrap_or_default();
                let tool = ids.iter().find_map(|&id| resolved.brush_memory_tool(&self.tools, id).or_else(|| self.tools.tool_of(id)))
                    .or_else(|| source.and_then(|set| resolved.primary_tool_of_set(set)))
                    .unwrap_or(Tool::Brush);
                Some(BrushLibraryOp::NewSet { tool: library_tool(tool), library, keep_tool: false, brushes: ids.to_vec() })
            }
            BrushLibraryAction::StepSet { set, delta } => {
                let (family, tool) = match self.brush_settings.as_ref() {
                    Some(s) => (s.family, Some(s.browsing_tool)),
                    None => (None, Some(self.state.shown_tool())),
                };
                Some(BrushLibraryOp::StepSet { set: *set, delta: *delta, family, tool })
            }
            BrushLibraryAction::ReorderBrush { id, set, to_index } => {
                Some(BrushLibraryOp::ReorderBrush { id: *id, set: *set, to_index: *to_index, family: session_family })
            }
            BrushLibraryAction::StepBrushes { ids, set, delta } => {
                Some(BrushLibraryOp::StepBrushes { ids: ids.clone(), set: *set, delta: *delta, family: session_family })
            }
            BrushLibraryAction::MoveBrushes { ids, destination, index } => {
                let index = self.state.library_faces.resolved.translate_drop(*destination, *index, session_family);
                Some(BrushLibraryOp::MoveBrushes { ids: ids.to_vec(), destination: *destination, index, family: session_family })
            }
            BrushLibraryAction::CopyBrushes { ids, destination, index } => {
                let index = self.state.library_faces.resolved.translate_drop(*destination, *index, session_family);
                Some(BrushLibraryOp::CopyBrushes { ids: ids.to_vec(), destination: *destination, index })
            }
            BrushLibraryAction::NewBrushFromCurrent => {
                if !self.tools.exists(self.state.brush.preset) {
                    return Err("Choose a brush first".into());
                }
                Some(BrushLibraryOp::DuplicateBrush { id: self.state.brush.preset, save_as_new: false })
            }
            _ => None,
        };
        let keep_set_list = matches!(action, BrushLibraryAction::SearchSetList { .. });
        let lets_go = matches!(action, BrushLibraryAction::LetGo | BrushLibraryAction::OpenLibrary | BrushLibraryAction::SelectSet { .. } | BrushLibraryAction::SelectRecent);
        let dragging = matches!(action, BrushLibraryAction::OpenForDrop { .. } | BrushLibraryAction::SelectSet { .. }
            | BrushLibraryAction::MoveSets { .. } | BrushLibraryAction::MoveBrushes { .. } | BrushLibraryAction::CopyBrushes { .. });
        let touches_panel = !matches!(action, BrushLibraryAction::RequestImport | BrushLibraryAction::RequestExport { .. });
        let op_or_action = match scoped_op {
            Some(op) => Ok(op),
            None => action.into_op(self.state.library_faces.resolved.shown_library.unwrap_or_default()),
        };
        if let Ok(op) = &op_or_action && self.brush_op_conflicts_held(op) {
            return Ok(UiChange::default());
        }
        let mut extra_regions = 0;
        if !keep_set_list { self.set_list = None; }
        let clicked = self.brush_settings.as_mut().and_then(|session| {
            if lets_go { session.group = None; }
            session.clicked.take()
        });
        if let Some(session) = self.brush_settings.as_mut().filter(|_| !dragging) { session.sprung.clear(); }
        match op_or_action {
            Ok(op) => { extra_regions |= self.run_brush_library_op(op)?; }
            Err(BrushLibraryAction::OpenForDrop { library }) => {
                let s = self.brush_settings.as_mut().ok_or("Brushes is closed")?;
                if self.state.library_faces.resolved.has_library(library) && !s.sprung.contains(&library) { s.sprung.push(library); }
            }
            Err(action) => match action {
                    BrushLibraryAction::OpenLibrary => {
                        let (tool, set) = self.brush_location(self.state.brush.preset);
                        let family = self.state.library_faces.brush_family(self.state.brush.preset, self.state.brush.tool);
                        if self.state.customization.drawer.as_ref().is_some_and(crate::ContentDrawer::is_picker) {
                            self.state.customization.drawer = None;
                            extra_regions |= crate::regions::CUSTOMIZATION | crate::regions::LAYOUT;
                        }
                        self.library_reveal.rows.clear();
                        let s = self.brush_settings.get_or_insert_with(BrushSettingsSession::default);
                        s.anchored = false;
                        s.picker = None;
                        (s.page, s.browsing_tool, s.family, s.source, s.focused, s.undo_focus) =
                            (LibraryPage::Library, tool, family, LibrarySource::Set { set }, true, true);
                        (s.naming, s.renaming, s.search_return_source) = (false, None, None);
                        if self.phone_layout().is_some() {
                            extra_regions |= self.close_phone_sheets_except(Some(crate::PhoneSheetKind::BrushSettings));
                        }
                        self.refresh_commands();
                        extra_regions |= crate::regions::COMMANDS;
                    }
                    BrushLibraryAction::OpenBrush { id } | BrushLibraryAction::OpenEraserBrush { id } => {
                        let erasing = matches!(action, BrushLibraryAction::OpenEraserBrush { .. });
                        if !self.tools.exists(id) { return Err("Unknown brush".into()); }
                        if erasing && !self.tools.can_erase(id) { return Err("This brush cannot be used as an eraser".into()); }
                        let (tool, set) = self.brush_location(id);
                        self.select_brush_for_painting(id, erasing)?;
                        let was_open = self.brush_settings.is_some();
                        let initial_family = if erasing {
                            self.fixed_settings_presented().then_some(BrushSetFamily::Eraser)
                        } else {
                            self.state.library_faces.brush_family(id, self.state.brush.tool)
                        };
                        let s = self.brush_settings.get_or_insert_with(BrushSettingsSession::default);
                        let anchored = s.anchored;
                        if !was_open {
                            (s.browsing_tool, s.family, s.source) = (if erasing { Tool::Eraser } else { tool }, initial_family, LibrarySource::Set { set });
                        }
                        (s.page, s.focused, s.undo_focus, s.naming, s.renaming) = (LibraryPage::Brush, true, true, false, None);
                        self.brush_history.seed(id, &self.tools.values(id));
                        if !anchored && self.phone_layout().is_some() {
                            extra_regions |= self.close_phone_sheets_except(Some(crate::PhoneSheetKind::BrushSettings));
                        }
                        self.refresh_commands();
                        extra_regions |= crate::regions::COMMANDS;
                    }
                    BrushLibraryAction::BackToLibrary => {
                        if self.brush_settings.is_none() { return Err("Brushes is closed".into()); }
                        extra_regions |= self.retire_controls(control_offers::RetireEnd::Cancel, Self::holds_live_brush)?.regions;
                        extra_regions |= self.retire_controls(control_offers::RetireEnd::Finish, Self::holds_brush_editor)?.regions;
                        let (active_tool, active_set) = self.brush_location(self.state.brush.preset);
                        let resolved = &self.state.library_faces.resolved;
                        let s = self.brush_settings.as_mut().unwrap();
                        (s.page, s.naming, s.renaming) = (LibraryPage::Library, false, None);
                        if let LibrarySource::Set { set } = s.source && !resolved.has_set(set) {
                            (s.browsing_tool, s.source, s.search_return_source) = (active_tool, LibrarySource::Set { set: active_set }, None);
                        }
                    }
                    BrushLibraryAction::Choose { row, extend } => {
                        let view = self.state.brush_settings.as_ref().and_then(|view| view.library.clone()).ok_or("Brushes is closed")?;
                        let s = self.brush_settings.as_mut().ok_or("Brushes is closed")?;
                        s.group = view.choose(s.group.take().map(|(group, _)| group), clicked, row, extend).map(|group| (group, view.shown_list()));
                    }
                    BrushLibraryAction::LetGo => {}
                    BrushLibraryAction::RowClicked { row } => {
                        self.brush_settings.as_mut().ok_or("Brushes is closed")?.clicked = Some(row);
                    }
                    BrushLibraryAction::SelectSet { set } => {
                        let resolved = &self.state.library_faces.resolved;
                        let tool = resolved.primary_tool_of_set(set).ok_or("Unknown brush set")?;
                        let s = self.brush_settings.as_mut().ok_or("Brushes is closed")?;
                        if s.family.is_some_and(|f| !resolved.set_in_family(set, f)) {
                            return Err("Unknown brush set".into());
                        }
                        let browsing_tool = browsing_tool_for(s.family, tool);
                        (s.browsing_tool, s.source, s.search_return_source, s.renaming) = (browsing_tool, LibrarySource::Set { set }, None, None);
                    }
                    BrushLibraryAction::SelectDrawerPickerSet { key } => {
                        let picker = self.brush_settings.as_ref()
                            .and_then(|s| s.picker)
                            .filter(|p| p.is_tool_picker() && p.has_search())
                            .ok_or("Picker is closed")?;
                        match (picker, &key) {
                            (crate::DrawerPicker::FillAndShape, crate::DrawerPickerSetKey::Slot { slot })
                                if Self::is_fill_and_shape_set(*slot) => {}
                            (crate::DrawerPicker::Filters, crate::DrawerPickerSetKey::FilterCategory { category })
                                if self.effect_catalog.categories().iter().any(|c| c.id == *category) => {}
                            (crate::DrawerPicker::Fonts, crate::DrawerPickerSetKey::FontGroup { .. }) => {}
                            _ => return Err("Unknown tool set".into()),
                        }
                        let st = self.drawer_pickers.entry(picker).or_default();
                        st.set = Some(key);
                        st.query.clear();
                    }
                    BrushLibraryAction::SelectRecent => {
                        let s = self.brush_settings.as_mut().ok_or("Brushes is closed")?;
                        (s.source, s.search_return_source, s.renaming) = (LibrarySource::Recent, None, None);
                    }
                    BrushLibraryAction::SetSearch { query }
                        if self.brush_settings.as_ref().and_then(|s| s.picker).is_some_and(|p| p.is_tool_picker() && p.has_search()) =>
                    {
                        let picker = self.brush_settings.as_ref().and_then(|s| s.picker).unwrap();
                        self.drawer_pickers.entry(picker).or_default().query = query;
                    }
                    BrushLibraryAction::SetSearch { .. }
                        if self.brush_settings.as_ref().and_then(|s| s.picker) == Some(crate::DrawerPicker::Select) => {}
                    BrushLibraryAction::SetSearch { query } => {
                        let resolved = &self.state.library_faces.resolved;
                        let s = self.brush_settings.as_mut().ok_or("Brushes is closed")?;
                        if !matches!(s.source, LibrarySource::Search { .. }) && s.search_return_source.is_none() {
                            s.search_return_source = Some(s.source.clone());
                        }
                        if query.trim().is_empty() {
                            if matches!(s.source, LibrarySource::Search { .. }) {
                                let restored = s.search_return_source.take().filter(|src| match src {
                                    LibrarySource::Set { set } => resolved.has_set(*set)
                                        && s.family.is_none_or(|f| resolved.set_in_family(*set, f)),
                                    LibrarySource::Recent => true,
                                    LibrarySource::Search { .. } => false,
                                });
                                if let Some(src) = restored {
                                    if let LibrarySource::Set { set } = src
                                        && let Some(tool) = resolved.primary_tool_of_set(set)
                                    {
                                        s.browsing_tool = browsing_tool_for(s.family, tool);
                                    }
                                    s.source = src;
                                } else if let Some(family) = s.family {
                                    let set = resolved.set_of(self.state.brush.preset)
                                        .filter(|&set| resolved.set_in_family(set, family))
                                        .or_else(|| resolved.sets_of_family(family).first().copied())
                                        .unwrap_or_else(|| family.default_set());
                                    s.browsing_tool = family.default_tool();
                                    s.source = LibrarySource::Set { set };
                                } else {
                                    let tool = library_tool(s.browsing_tool);
                                    let set = resolved.sets_of(tool).first().copied().unwrap_or(SetKey::Builtin(ToolGroup::Pen));
                                    s.source = LibrarySource::Set { set };
                                }
                            }
                        } else {
                            let listed = listed_sets(resolved, s);
                            let mut order = resolved.all_sets().to_vec();
                            order.sort_by_key(|&set| !listed.contains(&set) || !resolved.shows_library_of(set));
                            (s.source, s.search_order) = (LibrarySource::Search { query }, order);
                        }
                        s.renaming = None;
                    }
                    BrushLibraryAction::BeginRenameSet { set } => {
                        let SetKey::Own(id) = set else { return Err("Built-in brush sets keep their name".into()); };
                        if !self.tools.sets.contains_key(&id) { return Err("Unknown brush set".into()); }
                        extra_regions |= self.begin_library_rename(LibraryRename::Set(set), Some(set))?;
                        self.look_at_set(set)?;
                        self.refresh_tools();
                    }
                    BrushLibraryAction::BeginRenameLibrary { library } => {
                        if !self.state.library_faces.resolved.has_library(library) { return Err("Unknown brush library".into()); }
                        self.brush_history.break_coalescing();
                        extra_regions |= self.begin_library_rename(LibraryRename::Library(library), None)?;
                        self.refresh_tools();
                    }
                    BrushLibraryAction::CancelRename => {
                        if let Some(s) = self.brush_settings.as_mut() { s.renaming = None; }
                        self.brush_history.break_coalescing();
                    }
                    BrushLibraryAction::OpenSetList { purpose } => self.set_list = Some(SetListSession { purpose, query: String::new(), from_drawer: self.brush_settings.is_some() }),
                    BrushLibraryAction::SearchSetList { query } => self.set_list.as_mut().ok_or("The set list is closed")?.query = query,
                    BrushLibraryAction::ShowInLibrary { id } => {
                        if !self.tools.exists(id) { return Err("Unknown brush".into()); }
                        let (_, set) = self.brush_location(id);
                        extra_regions |= self.reveal_library_target(set, Some(id))?;
                        self.refresh_tools();
                        self.refresh_commands();
                    }
                    BrushLibraryAction::ShowSet { set } => {
                        extra_regions |= self.reveal_library_target(set, None)?;
                        self.refresh_tools();
                        self.refresh_commands();
                    }
                    BrushLibraryAction::FoldLibrary { library, folded } => {
                        if !self.state.library_faces.resolved.has_library(library) { return Err("Unknown brush library".into()); }
                        self.mutate_session(|m| if folded { m.tools.folded_libraries.insert(library) } else { m.tools.folded_libraries.remove(&library) })?;
                        self.refresh_tools();
                    }
                    BrushLibraryAction::ShowLibrary { library } => {
                        if library.is_some_and(|library| !self.state.library_faces.resolved.has_library(library)) { return Err("Unknown brush library".into()); }
                        self.mutate_session(|m| m.tools.shown_library = library)?;
                        self.refresh_tools();
                    }
                    BrushLibraryAction::CloseSheet { .. } => {
                        if let Some(s) = self.brush_settings.as_mut() { s.library_sheet = None; }
                    }
                    BrushLibraryAction::RequestImport => {
                        self.request(HostRequestKind::BrushLibrary { request: BrushLibraryHostRequest::PickImport })?;
                        extra_regions |= crate::regions::HOST;
                    }
                    BrushLibraryAction::RequestExport { target } => {
                        match &target {
                            BrushExportTarget::Brush { id } if !self.tools.exists(*id) => return Err("Unknown brush".into()),
                            BrushExportTarget::Set { set } if !self.state.library_faces.resolved.has_set(*set) => return Err("Unknown brush set".into()),
                            BrushExportTarget::Library { library } if !self.state.library_faces.resolved.has_library(*library) => return Err("Unknown brush library".into()),
                            _ => {}
                        }
                        if target != BrushExportTarget::LibraryBackup && let (_, Some(note)) = self.tools.capture_shared(&target, &self.state.localization)? { self.notify_window(note); }
                        let sets = self.tools.sets_needing_uids(&target);
                        if !sets.is_empty() {
                            self.pending_brush_export = Some(target);
                            extra_regions |= self.run_brush_library_op(BrushLibraryOp::EnsureUids { brushes: Vec::new(), sets })?;
                        } else {
                            self.request(HostRequestKind::BrushLibrary { request: BrushLibraryHostRequest::Export { target } })?;
                            extra_regions |= crate::regions::HOST;
                        }
                    }
                    BrushLibraryAction::PromptExportAbr { target } => {
                        let pack = self.tools.capture_abr_pack(&target, &self.state.localization)?;
                        let name = pack.name.clone().unwrap_or_else(|| library_tool_label(Tool::Brush, &self.state.localization).to_string());
                        let notes = crate::brush_pack::abr_export_loss_notes(&pack, &self.state.localization);
                        let _ = self.open_library_sheet(BrushLibrarySheet::ExportAbr { id: crate::next_dialog_id(), target, name, notes }, false);
                    }
                    BrushLibraryAction::ConfirmExportAbr { target, .. } => {
                        let _ = self.tools.capture_abr_pack(&target, &self.state.localization)?;
                        if let Some(s) = self.brush_settings.as_mut() { s.library_sheet = None; }
                        self.request(HostRequestKind::BrushLibrary { request: BrushLibraryHostRequest::ExportAbr { target } })?;
                        extra_regions |= crate::regions::HOST;
                    }
                    BrushLibraryAction::SetRestoreBackupMode { mode, .. } => {
                        if let Some(BrushLibrarySheet::RestoreBackup { mode: current, .. }) = self.brush_settings.as_mut().and_then(|s| s.library_sheet.as_mut()) {
                            *current = mode;
                        }
                    }
                    BrushLibraryAction::ConfirmRestoreBackupSheet { .. } => {
                        let Some(BrushLibrarySheet::RestoreBackup { token, mode, asset_count, asset_bytes, capacity, .. }) =
                            self.brush_settings.as_ref().and_then(|s| s.library_sheet.as_ref())
                        else {
                            return Err("Restore sheet is closed".into());
                        };
                        if let Some(err) = import_capacity_error(*capacity, *asset_count, *asset_bytes, &self.state.localization) {
                            return Err(err.into());
                        }
                        let (token, mode) = (*token, *mode);
                        if let Some(s) = self.brush_settings.as_mut() { s.library_sheet = None; }
                        self.request(HostRequestKind::BrushLibrary { request: BrushLibraryHostRequest::CommitRestoreBackup { token, mode } })?;
                        extra_regions |= crate::regions::HOST;
                    }
                    _ => {}
                },
        }
        if touches_panel && let Some(s) = self.brush_settings.as_mut() {
            (s.focused, s.undo_focus) = (true, true);
        }
        self.refresh_brush_settings();
        Ok(self.changed(crate::regions::BRUSH | extra_regions, false))
    }

    fn library_for_new_set(&self) -> LibraryKey {
        let resolved = &self.state.library_faces.resolved;
        let looked_at = match self.brush_settings.as_ref().map(|s| &s.source) {
            Some(LibrarySource::Set { set }) => Some(*set),
            Some(_) => None,
            None => resolved.set_of(self.state.brush.preset),
        };
        resolved.shown_library.or(looked_at.map(|set| resolved.library_of(set))).unwrap_or_default()
    }

    pub(super) fn sync_active_brush_tool_after_library_change(&mut self) -> Result<(), String> {
        if self.state.brush.tool != Tool::Eraser
            && let Some(next_tool) = self.tools.tool_of(self.state.brush.preset)
            && self.state.brush.tool != next_tool
        {
            self.state.brush.tool = next_tool;
            self.apply_brush()?;
        }
        Ok(())
    }

    pub(super) fn reconcile_library_session_after_mutation(&mut self, before: &ResolvedLibrary, moved: Option<u32>) {
        let resolved = ResolvedLibrary::of(&self.tools);
        if let Some(s) = self.brush_settings.as_mut() {
            let shown = shown_sets(&resolved, s);
            let visible = |set: SetKey| shown.contains(&set);
            if s.renaming.is_some_and(|target| match target {
                LibraryRename::Set(set) => !visible(set),
                LibraryRename::Library(library) => !resolved.has_library(library) || !resolved.has_libraries(),
            }) { s.renaming = None; }
            if let LibrarySource::Set { set } = s.source && !visible(set) {
                let was = listed_sets(before, s);
                let (above, below) = was.split_at(was.iter().position(|&key| key == set).unwrap_or(0));
                let nearest: Vec<_> = below.iter().chain(above.iter().rev()).copied().filter(|&key| visible(key)).collect();
                let followed = moved.and_then(|id| resolved.set_of(id)).filter(|&set| visible(set));
                let next = followed.or_else(|| nearest.iter().copied().find(|&key| before.library_of(key) == before.library_of(set))).or(nearest.first().copied());
                s.source = next.map_or(LibrarySource::Recent, |set| LibrarySource::Set { set });
            }
            if let Some(sheet) = &mut s.library_sheet {
                match sheet {
                    BrushLibrarySheet::RestoreBackup { .. } => {}
                    BrushLibrarySheet::ExportAbr { target, .. } => {
                        let valid = match target {
                            BrushExportTarget::Brush { id } => self.tools.exists(*id),
                            BrushExportTarget::Set { set } => resolved.has_set(*set) && !resolved.brushes_of(*set).is_empty(),
                            BrushExportTarget::Library { .. } | BrushExportTarget::LibraryBackup => false,
                        };
                        if !valid { s.library_sheet = None; }
                    }
                }
            }
            if s.page == LibraryPage::Brush && !self.tools.exists(self.state.brush.preset) { s.page = LibraryPage::Library; }
        }
    }

    pub(crate) fn drawing_point_now(&self) -> DrawingPoint {
        let (stamps, strokes) = self.waiting_undo_steps();
        let waiting = stamps + strokes;
        DrawingPoint { drawing: self.state.document_file.drawing, checkpoint: self.engine.checkpoint_after(waiting), next_redo: self.engine.redo_checkpoint().filter(|_| waiting == 0) }
    }

    pub(super) fn library_step(&self, redo: bool) -> Option<(usize, DrawingPoint)> {
        if !self.deferred_edits.is_empty() || self.local_step_open(redo) { return None; }
        let now = self.drawing_point();
        Some((self.brush_history.step_at(redo, now, &self.tools, &self.state.localization)?, now))
    }

    pub(super) fn library_step_at_drawn_state(&self) -> bool {
        let now = DrawingPoint { drawing: self.state.document_file.drawing, checkpoint: self.engine.checkpoint(), next_redo: None };
        self.brush_history.step_at(false, now, &self.tools, &self.state.localization).is_some()
    }

    pub(super) fn apply_brush_window_step(&mut self, redo: bool, picked: Option<(usize, DrawingPoint)>) -> GateResult<u32> {
        if self.conflicts(control_offers::EditPlaces::BRUSH.union(control_offers::EditPlaces::BRUSH_CURVE)) {
            return Ok(0);
        }
        self.check_session_gate()?;
        if let Some(session) = self.brush_settings.as_mut() { session.pictures.lead.clear(); }
        let op = self.brush_history.take_op(redo, picked).ok_or("There is nothing to undo in this window")?;
        let step_id = op.history_step_id();
        match self.run_brush_library_op(op) {
            Ok(regions) => Ok(regions),
            Err(error) => {
                if let Some(step_id) = step_id {
                    self.brush_history.reject_step(step_id, &self.tools, &self.state.localization);
                }
                Err(error)
            }
        }
    }

    pub fn apply_external_editing_state(&mut self, editing: EditingState) -> Result<UiChange, String> {
        let before = Arc::clone(&self.state.library_faces.resolved);
        let mut change = self.restore_editing(editing)?;
        self.reconcile_eraser_for_layout(None)?;
        let dropped = self.brush_history.revalidate(&self.tools, &self.state.localization);
        self.retire_brush_notice_unless(self.brush_history.latest_step_id().unwrap_or(0));
        self.reconcile_library_session_after_mutation(&before, None);
        if dropped { self.raise_message_notice(MessageId::BRUSH_LIBRARY_CHANGED_IN_OTHER_WINDOW); }
        self.refresh_tools();
        self.refresh_brush_settings();
        self.refresh_commands();
        change.regions |= crate::regions::BRUSH | crate::regions::COMMANDS | crate::regions::HOST;
        Ok(change)
    }

    fn search_library_brushes(&self, query: &str, session: &BrushSettingsSession) -> Vec<u32> {
        let query = crate::search::normalize(query);
        let words: Vec<_> = query.split_whitespace().collect();
        if words.is_empty() { return Vec::new(); }
        let resolved = &self.state.library_faces.resolved;
        let erasers = session.family == Some(BrushSetFamily::Eraser);
        let mut sets = if erasers { listed_sets(resolved, session) } else { resolved.all_sets() }.to_vec();
        sets.sort_by_cached_key(|set| session.search_order.iter().position(|key| key == set).unwrap_or(usize::MAX));
        sets.into_iter().flat_map(|set| {
            let (whole, named) = resolved.named_brushes(&self.tools, &words, set, &self.state.localization);
            if whole { resolved.brushes_of(set).to_vec() } else { named }
        }).filter(|&id| !erasers || resolved.can_erase(id)).collect()
    }

    fn build_library_sheet_view(&self, sheet: &BrushLibrarySheet) -> Option<BrushLibrarySheetView> {
        let l = &self.state.localization;
        match sheet {
            BrushLibrarySheet::RestoreBackup { id, source_name, asset_count, asset_bytes, capacity, mixed_other_files, mode, .. } => {
                let capacity_error = import_capacity_error(*capacity, *asset_count, *asset_bytes, l);
                let confirm_label = l.text(match mode {
                    crate::brush_pack::RestoreBackupMode::Merge => MessageId::BRUSH_LIBRARY_RESTORE_MERGE_CONFIRM,
                    crate::brush_pack::RestoreBackupMode::Replace => MessageId::BRUSH_LIBRARY_RESTORE_REPLACE_CONFIRM,
                });
                Some(BrushLibrarySheetView::RestoreBackup {
                    id: *id,
                    title: l.text(MessageId::BRUSH_LIBRARY_RESTORE_TITLE),
                    body: l.text(MessageId::BRUSH_LIBRARY_RESTORE_BODY),
                    source_name: source_name.clone(),
                    mode: *mode,
                    merge_label: l.text(MessageId::BRUSH_LIBRARY_RESTORE_MERGE),
                    merge_detail: l.text(MessageId::BRUSH_LIBRARY_RESTORE_MERGE_DETAIL),
                    replace_label: l.text(MessageId::BRUSH_LIBRARY_RESTORE_REPLACE),
                    replace_detail: l.text(MessageId::BRUSH_LIBRARY_RESTORE_REPLACE_DETAIL),
                    mixed_note: mixed_other_files.then(|| l.text(MessageId::BRUSH_LIBRARY_IMPORT_MIXED_NOTE)),
                    can_confirm: capacity_error.is_none(),
                    capacity_error,
                    confirm_label,
                })
            }
            BrushLibrarySheet::ExportAbr { id, target, name, notes } => {
                let mut args = fluent_bundle::FluentArgs::new();
                args.set("name", name.as_str());
                let body = l.format(
                    if notes.is_empty() { MessageId::BRUSH_LIBRARY_EXPORT_ABR_LOSSLESS } else { MessageId::BRUSH_LIBRARY_EXPORT_ABR_BODY },
                    &args,
                );
                let bullet_notes = notes.iter().map(|n| format!("• {n}")).collect();
                Some(BrushLibrarySheetView::ExportAbr {
                    id: *id,
                    target: target.clone(),
                    title: l.text(MessageId::BRUSH_LIBRARY_EXPORT_ABR_TITLE),
                    body,
                    notes: bullet_notes,
                    confirm_label: l.text(MessageId::BRUSH_LIBRARY_EXPORT_ABR_CONFIRM),
                })
            }
        }
    }

    pub fn brush_library_set_menu(&self, set: SetKey) -> Result<ContextMenu, String> {
        self.state.library_faces.destinations.set_menu(set, self.share_preferred(), &self.state.localization).ok_or_else(|| "Unknown brush set".into())
    }

    pub(super) fn refresh_set_list(&mut self) -> bool {
        let faces = &self.state.library_faces;
        let drawer = self.brush_settings.is_some();
        self.set_list = self.set_list.take().filter(|list| (drawer || !list.from_drawer) && match &list.purpose {
            SetListPurpose::MoveBrushes { ids } => ids.iter().all(|&id| faces.resolved.set_of(id).is_some()),
            SetListPurpose::ToolSet => self.state.tool_set.strip.is_some(),
        });
        let view = self.set_list.as_ref().map(|list| Arc::new(match &list.purpose {
            SetListPurpose::MoveBrushes { ids } => faces.destinations.move_list(ids, &list.query, &faces.resolved, &self.state.localization),
            SetListPurpose::ToolSet => self.tool_set_list(&list.query),
        }));
        let changed = self.state.set_list != view;
        if changed { self.state.set_list = view; }
        changed
    }

    fn tool_set_list(&self, query: &str) -> SetListView {
        let (faces, tool, l) = (&self.state.library_faces, self.state.shown_tool(), &self.state.localization);
        let resolved = &faces.resolved;
        let in_use = resolved.set_of(self.state.brush.preset);
        let needle = crate::search::normalize(query);
        let words: Vec<_> = needle.split_whitespace().collect();
        let offered = |set| resolved.set_has_tool(set, tool) || in_use == Some(set);
        let mut rows = faces.destinations.set_rows(&words, |set| offered(set.key).then(|| {
            let mark = if in_use == Some(set.key) { RowMark::Accent } else { RowMark::Plain };
            let choice = self.brush_for_shown_tool(&[set.key]);
            SetListRow { mark, enabled: choice.is_some(), action: choice, ..set.row(None) }
        }), |library| self.brush_for_shown_tool(resolved.sets_of_library(library)));
        if !words.is_empty() { rows.extend(self.found_elsewhere(&words, offered)); }
        SetListView::new([MessageId::BRUSH_LIBRARY_TITLE, MessageId::BRUSH_LIBRARY_SEARCH, MessageId::BRUSH_LIBRARY_NO_MATCHES], query, rows, l)
    }

    fn found_elsewhere(&self, words: &[&str], listed: impl Fn(SetKey) -> bool) -> Vec<SetListRow> {
        let (resolved, l) = (&self.state.library_faces.resolved, &self.state.localization);
        let row = |key, label, place, icon, current: bool, action: UiAction| SetListRow {
            key, label, place, icon: Some(icon), mark: if current { RowMark::Accent } else { RowMark::Plain },
            enabled: self.path_brush_refusal(&action).is_none(), action: Some(action),
        };
        let (mut brushes, mut other_sets, mut other_brushes) = (Vec::new(), Vec::new(), Vec::new());
        for &set in resolved.all_sets() {
            let (whole, named) = resolved.named_brushes(&self.tools, words, set, l);
            if whole && !listed(set) && !resolved.brushes_of(set).is_empty() {
                other_sets.push(row(SetListKey::Set(set), resolved.set_label(&self.tools, set, l), resolved.library_place(&self.tools, set, l), resolved.set_icon(&self.tools, set), false, UiAction::SelectLibrarySet { set }));
            }
            for id in named {
                let Some(label) = self.tools.label(id, l) else { continue };
                let here = listed(set) && (!self.is_erasing() || resolved.can_erase(id));
                let erasing = here && self.is_erasing();
                let current = id == self.state.brush.preset && erasing == self.is_erasing();
                if here { &mut brushes } else { &mut other_brushes }.push(row(
                    SetListKey::Brush(id), label, Some(resolved.place(&self.tools, set, l)), tools::icon(self.tools.base_id(id)), current,
                    tools::select_brush_action(id, erasing),
                ));
            }
        }
        [brushes, other_sets, other_brushes].concat()
    }

    fn library_side(&self, session: &BrushSettingsSession) -> (Vec<LibrarySideRow>, Vec<LibraryHeading>, Vec<LibrarySetRow>) {
        let l = &self.state.localization;
        let resolved = &self.state.library_faces.resolved;
        let erasers = session.family == Some(BrushSetFamily::Eraser);
        let several = resolved.has_libraries();
        let listed = listed_sets(resolved, session);
        let looked_at = match session.source { LibrarySource::Set { set } => Some(set), _ => None };
        let in_use = self.tools.effective_set(resolved, self.state.brush.preset)
            .filter(|_| session.family.is_none_or(|_| erasers == self.is_erasing()));
        let mark = |set: SetKey| if Some(set) == in_use { RowMark::Accent } else if Some(set) == looked_at { RowMark::Open } else { RowMark::Plain };
        let group = if let Some((LibraryGroup::Sets(group), _)) = &session.group { Some(&group.rows) } else { None };
        let (mut rows, mut headings, mut sets) = (vec![LibrarySideRow::Recent], Vec::new(), Vec::new());
        for (index, &library) in resolved.libraries.iter().enumerate() {
            if resolved.shown_library.is_some_and(|shown| shown != library) { continue; }
            let keys = resolved.in_library(listed, library);
            if several && resolved.shown_library.is_none() {
                let sprung = session.sprung.contains(&library);
                let folded = !sprung && resolved.folded_libraries.contains(&library);
                rows.push(LibrarySideRow::Heading(headings.len()));
                headings.push(LibraryHeading {
                    key: library, label: resolved.library_label(&self.tools, library, l), folded, sprung,
                    mark: keys.iter().map(|&set| mark(set)).max().filter(|_| folded && group.is_none()).unwrap_or_default(),
                    steps: RowSteps::at(index, resolved.libraries.len()),
                });
                if folded { continue; }
            }
            let fixed = usize::from(erasers && keys.first() == Some(&ERASER_HOME));
            for (index, &key) in keys.iter().enumerate() {
                let label = resolved.set_label(&self.tools, key, l);
                let tool = resolved.primary_tool_of_set(key).unwrap_or(session.browsing_tool);
                let mut args = fluent_bundle::FluentArgs::new();
                args.set("name", label.to_string());
                args.set("tool", library_tool_label(tool, l).to_string());
                args.set("position", index + 1);
                args.set("total", keys.len());
                rows.push(LibrarySideRow::Set(sets.len()));
                sets.push(LibrarySetRow {
                    key, library, tool, label,
                    icon: resolved.set_icon(&self.tools, key),
                    count: resolved.brush_count_in_family(key, session.family),
                    own: key.is_own(),
                    selected: looked_at == Some(key),
                    chosen: group.map_or(looked_at == Some(key), |group| group.contains(&key)),
                    mark: group.map_or_else(|| mark(key), |group| if group.contains(&key) { RowMark::Accent } else { RowMark::Plain }),
                    movable: index >= fixed,
                    steps: if index < fixed { RowSteps::default() } else { RowSteps::at(index - fixed, keys.len() - fixed) },
                    accessible_name: l.format(MessageId::BRUSH_LIBRARY_A11Y_SET, &args),
                    swipe_actions: BrushSwipeAction::set_actions(key, resolved.brushes_of(key), l),
                });
            }
        }
        (rows, headings, sets)
    }

    pub(super) fn build_brush_library_view(&self, session: &BrushSettingsSession) -> BrushLibraryView {
        let l = &self.state.localization;
        let resolved = &self.state.library_faces.resolved;
        let browsing_tool = browsing_tool_for(session.family, session.browsing_tool);
        let (rows, headings, sets) = self.library_side(session);

        let (set_title, brush_ids, show_place, search_query) = match &session.source {
            LibrarySource::Set { set } => (resolved.set_label(&self.tools, *set, l), resolved.brushes_of_in_family(*set, session.family), false, String::new()),
            LibrarySource::Recent => (l.text(MessageId::BRUSH_LIBRARY_RECENT), resolved.recent_brushes_in(&self.tools, session.family).into_iter().map(|(id, _)| id).collect(), true, String::new()),
            LibrarySource::Search { query } => (l.text(MessageId::BRUSH_LIBRARY_SEARCH), self.search_library_brushes(query, session), true, query.clone()),
        };
        let is_recent = matches!(session.source, LibrarySource::Recent);
        let group = if let Some((LibraryGroup::Brushes(group), _)) = &session.group { Some(&group.rows) } else { None };
        let share_preferred = self.share_preferred();
        let total = brush_ids.len();
        let brushes: Vec<LibraryBrushRow> = brush_ids.into_iter().enumerate().filter_map(|(index, id)| {
            let (label, set) = (self.tools.label(id, l)?, resolved.set_of(id));
            let tool = self.tools.tool_of(id).unwrap_or_else(|| tools::tool(self.tools.base_id(id)));
            let (place, tool_name) = (resolved.place(&self.tools, self.tools.effective_set(resolved, id)?, l), library_tool_label(tool, l));
            let own = self.tools.brushes.contains_key(&id);
            let pinned = self.tools.pins.contains(&id);
            let mut args = fluent_bundle::FluentArgs::new();
            args.set("name", label.as_ref());
            args.set("tool", tool_name.as_ref());
            args.set("set", place.full.as_ref());
            args.set("position", index + 1);
            args.set("total", total);
            let accessible_name = l.format(MessageId::BRUSH_LIBRARY_A11Y_BRUSH, &args);
            let swipe_actions = if is_recent {
                BrushSwipeAction::recent_brush_actions(id, pinned, set.is_some(), l)
            } else {
                BrushSwipeAction::brush_actions(id, own, share_preferred, l)
            };
            let active = id == self.state.brush.preset && match session.family {
                Some(BrushSetFamily::Eraser) => self.is_erasing(),
                Some(_) => !self.is_erasing(),
                None => true,
            };
            Some(LibraryBrushRow {
                id,
                set,
                tool,
                label,
                place: show_place.then_some(place),
                icon: tools::icon(self.tools.base_id(id)),
                own,
                changed: self.tools.has_changes(id),
                pinned,
                active,
                chosen: group.map_or(active, |group| group.contains(&id)),
                steps: if matches!(session.source, LibrarySource::Set { .. }) { RowSteps::at(index, total) } else { RowSteps::default() },
                source_file: self.tools.brushes.get(&id).and_then(|o| o.meta.as_ref()?.source_file.clone()),
                accessible_name,
                swipe_actions,
            })
        }).collect();
        let sheet = session.library_sheet.as_ref().and_then(|s| self.build_library_sheet_view(s));
        let eyebrow = match resolved.shown_library {
            Some(library) => resolved.library_label(&self.tools, library, l),
            None => session.family.filter(|_| session.anchored).map_or_else(|| l.text(MessageId::BRUSH_LIBRARY_TITLE), |f| f.title(l)),
        };
        let recent_mark = if is_recent { RowMark::Open } else { RowMark::Plain };
        BrushLibraryView {
            eyebrow,
            tool: browsing_tool,
            tool_label: library_tool_label(browsing_tool, l),
            tool_icon: library_tool_icon(browsing_tool),
            family: session.family,
            anchored: session.anchored,
            source: session.source.clone(),
            choosing: session.group.is_some(),
            recent_mark,
            rows,
            headings,
            sets,
            set_title,
            set_count: brushes.len(),
            renaming: session.renaming,
            name_check: session.renaming.map(|target| match target {
                LibraryRename::Set(set) => resolved.set_name_check(&self.tools, resolved.library_of(set), Some(set), l),
                LibraryRename::Library(library) => resolved.library_name_check(&self.tools, Some(library), l),
            }),
            brushes,
            reveal: self.library_reveal.clone(),
            search_query,
            share_preferred,
            destinations: Arc::clone(&self.state.library_faces.destinations),
            sheet,
        }
    }
}
