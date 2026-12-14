use super::*;
use std::collections::BTreeSet;
use std::sync::Arc;
use crate::brush_library::{
    apply_library_set_tiles, build_destinations, build_set_context_menu,
    build_workspace_tile_options, layout_has_library_tool, library_tool, library_tool_icon,
    library_tool_label, AboutBrushField, AddBrushesCandidate, AddBrushesGroup, BrushKind,
    BrushLibraryAction, BrushLibraryOp, BrushLibraryReceipt, BrushLibrarySheet,
    BrushLibrarySheetView, BrushLibraryView, BrushOpEffect, BrushSwipePolicy,
    ImportSheetBrushView, ImportSheetDestinationOption, ImportSheetFileView, LibraryBrushRow,
    LibraryPage, LibrarySetDestination, LibrarySetRow, LibrarySource, LibraryToolOption,
    PendingBrushOpKind, QueuedBrushInput, ResolvedLibrary, RestoreTileRowView, SetKey,
    WorkspaceTileOption, LIBRARY_TOOLS,
};
use crate::brush_pack::{
    BrushExportTarget, BrushLibraryHostRequest, ImportFileChoice, ImportFileDestination,
    StagedBrushBackup, StagedBrushImport, TileDiffKind, default_import_destination, file_stem_set_name,
    selected_import_assets,
};
use crate::brush_settings::{self, BrushSettingsSession};

fn import_capacity_error(capacity: crate::paper_library::BrushAssetCapacity, needed_entries: usize, needed_bytes: u64, l: &Localizer) -> Option<String> {
    if capacity.fits(needed_entries, needed_bytes) { return None; }
    if needed_entries > capacity.remaining_entries() {
        let mut args = fluent_bundle::FluentArgs::new();
        args.set("remaining", capacity.remaining_entries() as i64);
        Some(l.format(MessageId::BRUSH_LIBRARY_IMPORT_CAPACITY_ROOM, &args))
    } else {
        Some(l.text(MessageId::BRUSH_LIBRARY_IMPORT_CAPACITY_FULL).to_string())
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn share_preferred(&self) -> bool {
        matches!(self.state.platform, Platform::Android | Platform::Ios)
    }

    fn open_library_sheet(&mut self, sheet: BrushLibrarySheet, force_library: bool) -> UiChange {
        let (tool, set) = self.brush_location(self.state.brush.preset);
        let s = self.brush_settings.get_or_insert_with(|| BrushSettingsSession {
            page: LibraryPage::Library, browsing_tool: tool, source: LibrarySource::Set { tool, set },
            ..BrushSettingsSession::default()
        });
        if force_library { s.page = LibraryPage::Library; }
        (s.focused, s.undo_focus, s.library_sheet) = (true, true, Some(sheet));
        self.refresh_brush_settings();
        self.refresh_commands();
        self.changed(crate::regions::BRUSH | crate::regions::COMMANDS, false)
    }

    pub fn open_brush_import_sheet(&mut self, staged: StagedBrushImport) -> UiChange {
        for (kind, id, w, h, pixels) in staged.preview_assets {
            match kind {
                crate::paper_library::BrushAssetKind::Tip => { let _ = self.papers.keep_tip(&id, w, h, pixels); }
                crate::paper_library::BrushAssetKind::Texture => { let _ = self.papers.keep_texture(&id, w, h, pixels); }
            }
        }
        self.evict_excess_brush_masks();
        self.open_library_sheet(BrushLibrarySheet::Import {
            token: staged.token, files: staged.files, capacity: staged.capacity,
            mixed_other_files: staged.mixed_other_files, previews: staged.preview_brushes.into_iter().collect(),
        }, true)
    }

    pub fn open_brush_restore_sheet(&mut self, staged: StagedBrushBackup) -> UiChange {
        self.open_library_sheet(BrushLibrarySheet::RestoreBackup {
            token: staged.token, source_name: staged.source_name, asset_count: staged.asset_count, asset_bytes: staged.asset_bytes,
            capacity: staged.capacity, mixed_other_files: staged.mixed_other_files, mode: crate::brush_pack::RestoreBackupMode::Merge,
        }, true)
    }
    pub(super) fn run_brush_library_op(&mut self, op: BrushLibraryOp) -> GateResult<u32> {
        if self.managed_workspace.is_some() {
            self.request_pending_brush_op(
                PendingBrushOpKind::Brush,
                WorkspaceCommand::BrushLibraryOp { op: Box::new(op) },
            )?;
            return Ok(crate::regions::HOST);
        }
        let receipt = self.try_mutate_session(|m| op.apply(m.tools, m.tool_slots, m.localization))?;
        self.publish_brush_op(receipt)
    }

    fn drain_queued_brush_actions(&mut self) -> UiChange {
        let mut combined = UiChange::default();
        while let Some(input) = self.pop_queued_brush_input() {
            let res: GateResult<UiChange> = match input {
                QueuedBrushInput::Action(action) => {
                    let was_read_only = std::mem::replace(&mut self.workspace_read_only, false);
                    let result = self.dispatch(action).map_err(GateError::Failed);
                    self.workspace_read_only = was_read_only;
                    result
                }
                QueuedBrushInput::TipImported { preset, target, asset, replace_first } => self
                    .apply_imported_tip_to_brush(preset, target, asset, replace_first)
                    .map(|()| {
                        self.refresh_brush_settings();
                        self.changed(crate::regions::BRUSH | crate::regions::SETTINGS | crate::regions::HOST, true)
                    }),
                QueuedBrushInput::TextureImported { preset, asset } => self
                    .apply_imported_texture_to_brush(preset, asset)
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
                Err(GateError::Failed(error)) => { self.notify(error); combined = combined.merged(self.changed(crate::regions::BRUSH, false)); }
            }
        }
        combined
    }

    fn finish_tools_sync(
        &mut self,
        active_before: u32,
        active_tool_before: Tool,
        brush_before: Option<layer_core::BrushSnapshot>,
        notify_dropped: bool,
    ) -> Result<(), String> {
        let active_after = self.state.brush.preset;
        if !self.tools.exists(active_after) {
            let fallback = self.tools.deleted.get(&active_after).copied()
                .filter(|&id| self.tools.exists(id))
                .unwrap_or_else(|| self.tools.tool(active_tool_before));
            match self.select_brush_preserving_recent(fallback) {
                Ok(()) => {}
                Err(GateError::Deferred) => {
                    self.queue_brush_input_if_pending(QueuedBrushInput::Action(UiAction::SelectBrush { id: fallback }));
                }
                Err(GateError::Failed(error)) => return Err(error),
            }
        } else if active_after == active_before {
            let brush_after = self.tools.brush_in(active_after, self.engine.document().composition().color.space).ok();
            let tool_after = self.tools.tool_of(active_after);
            if brush_after != brush_before || tool_after.is_some_and(|t| t != active_tool_before) {
                self.activate_brush_keeping_memory(active_after)?;
                if notify_dropped {
                    self.on_live_brush_switched();
                }
            }
        }
        let dropped = self.brush_history.revalidate(&self.tools, &self.state.localization);
        if dropped || notify_dropped {
            self.retire_brush_notice_unless(self.brush_history.latest_step_id().unwrap_or(0));
        }
        self.reconcile_library_session_after_mutation(None);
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
        let brush_before = self.tools.brush_in(active_before, self.engine.document().composition().color.space).ok();
        self.sync_accept_brush_op(tools, tool_slots, &receipt);
        let publish_regions = self.publish_brush_op(receipt).unwrap_or(0);
        let _ = self.finish_tools_sync(active_before, active_tool_before, brush_before, false);
        let change = self.changed(crate::regions::BRUSH | crate::regions::COMMANDS | crate::regions::HOST | publish_regions, false);
        Ok(change.merged(self.drain_queued_brush_actions()))
    }

    pub fn apply_tools_reload(&mut self, tools: ToolMemory, tool_slots: ToolSlotMemory) -> Result<UiChange, String> {
        let (active, active_tool) = (self.state.brush.preset, self.state.brush.tool);
        let before_brush = self.tools.brush_in(active, self.engine.document().composition().color.space).ok();
        self.sync_reload_tools(tools, tool_slots);
        self.finish_tools_sync(active, active_tool, before_brush, true)?;
        Ok(self.changed(crate::regions::BRUSH | crate::regions::COMMANDS | crate::regions::HOST, false))
    }

    pub fn finish_rejected_brush_op(&mut self, history_step: Option<u64>) -> UiChange {
        self.sync_reject_brush_op();
        self.pending_brush_export = None;
        if let Some(step_id) = history_step {
            self.brush_history.reject_step(step_id, &self.tools, &self.state.localization);
            self.retire_brush_notice_unless(self.brush_history.latest_step_id().unwrap_or(0));
            self.refresh_brush_settings();
            self.refresh_commands();
        }
        let change = self.changed(crate::regions::BRUSH | crate::regions::COMMANDS, false);
        change.merged(self.drain_queued_brush_actions())
    }

    fn finish_accepted_library_tiles(&mut self, head: Option<LayoutHead>, notice: String, close_restore: bool) -> (UiChange, Option<u64>) {
        let mut regions = 0;
        let revision = self.sync_accept_library_tile(head);
        let installed = revision.is_some();
        if close_restore && let Some(s) = self.brush_settings.as_mut()
            && matches!(s.library_sheet, Some(BrushLibrarySheet::RestoreTiles { .. }))
        {
            s.library_sheet = None;
            regions |= crate::regions::BRUSH;
        }
        if let Some(revision) = revision {
            self.notify_workspace_tile_change(notice, revision);
            self.refresh_tools();
            self.refresh_brush_settings();
            self.refresh_commands();
            regions |= crate::regions::LAYOUT | crate::regions::CUSTOMIZATION | crate::regions::BRUSH | crate::regions::COMMANDS | crate::regions::HOST;
        }
        let head_gen = installed.then(|| self.workspace_layout_generation()).flatten();
        (self.changed(regions, false).merged(self.drain_queued_brush_actions()), head_gen)
    }

    pub fn apply_accepted_library_tile(&mut self, head: Option<LayoutHead>, set_name: &str, added: bool) -> (UiChange, Option<u64>) {
        let msg = if added { MessageId::BRUSH_LIBRARY_NOTICE_ADDED_TILE } else { MessageId::BRUSH_LIBRARY_NOTICE_REMOVED_TILE };
        let mut args = fluent_bundle::FluentArgs::new();
        args.set("name", set_name);
        let text = self.state.localization.format(msg, &args);
        self.finish_accepted_library_tiles(head, text, false)
    }

    pub fn apply_accepted_library_tiles(&mut self, head: Option<LayoutHead>) -> (UiChange, Option<u64>) {
        let text = self.state.localization.text(MessageId::BRUSH_LIBRARY_NOTICE_UPDATED_TILES).to_string();
        self.finish_accepted_library_tiles(head, text, true)
    }

    pub(super) fn publish_brush_op(&mut self, receipt: BrushLibraryReceipt) -> GateResult<u32> {
        if matches!(receipt.effect, BrushOpEffect::EnsuredUids { .. }) {
            return if let Some(target) = self.pending_brush_export.take() {
                self.request(HostRequestKind::BrushLibrary { request: BrushLibraryHostRequest::Export { target } })?;
                Ok(crate::regions::HOST)
            } else { Ok(0) };
        }
        if let BrushOpEffect::RestoredBackup { mode, tiles, notice } = receipt.effect {
            let before_active = self.state.brush.preset;
            if let Some(s) = self.brush_settings.as_mut() { s.library_sheet = None; s.selected_brushes.clear(); }
            if !self.tools.exists(before_active) {
                self.select_brush_preserving_recent(self.tools.tool(self.state.brush.tool))?;
            } else {
                self.activate_brush_keeping_memory(before_active)?;
                self.on_live_brush_switched();
            }
            self.reconcile_library_session_after_mutation(None);
            let resolved_now = ResolvedLibrary::of(&self.tools);
            let ws_id = self.managed_workspace.as_ref().map(|w| w.id.as_str()).or(Some("current"));
            let (entries, skipped_other_workspaces) = crate::brush_pack::compute_restore_tiles_diff(&self.state.workspace.layout, &resolved_now, ws_id, mode, &tiles);
            if !entries.is_empty() {
                let workspace_name = self.managed_workspace.as_ref().map(|w| w.name.clone())
                    .unwrap_or_else(|| self.state.localization.text(MessageId::WORKSPACE_MENU).to_string());
                let _ = self.open_library_sheet(BrushLibrarySheet::RestoreTiles { workspace_name, entries, skipped_other_workspaces }, true);
            }
            if receipt.changed {
                let step_id = self.brush_history.record_patch(
                    receipt.label, receipt.target_brush, receipt.target_set, receipt.patch, Vec::new(), receipt.slot_changes, before_active, None, &self.tools,
                );
                self.retire_brush_notice_unless(step_id);
                self.notify_brush_window_undo(notice, step_id);
            } else {
                self.notify_window(notice);
            }
            self.refresh_tools();
            self.refresh_brush_settings();
            self.refresh_commands();
            return Ok(crate::regions::BRUSH | crate::regions::COMMANDS | crate::regions::HOST);
        }
        if !receipt.changed { return Ok(0); }
        if let BrushOpEffect::History { redo, step_id, applied_values } = receipt.effect {
            let committed = self.brush_history.commit_step(redo, step_id, &self.tools);
            if let Some(session) = self.brush_settings.as_mut() {
                session.curve_drag = None;
                session.curve_epoch = session.curve_epoch.wrapping_add(1);
                session.naming = false;
                session.renaming_set = None;
                session.highlight_brush = receipt.target_brush;
                session.highlight_set = receipt.target_set;
            }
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
                    self.activate_brush_keeping_memory(preset)?;
                    self.on_live_brush_values_step(values_delta.as_ref());
                }
                else { self.refresh_tools(); }
            } else {
                let current = self.state.brush.preset;
                let removed_current = !self.tools.exists(current);
                let next = if removed_current {
                    (if redo { fallback_active } else { before_active })
                        .filter(|id| self.tools.exists(*id))
                        .or_else(|| receipt.target_brush.filter(|id| self.tools.exists(*id)))
                        .unwrap_or_else(|| self.tools.tool(self.state.brush.tool))
                } else if !redo && fallback_active == Some(current) && let Some(prev) = before_active.filter(|id| self.tools.exists(*id)) {
                    prev
                } else {
                    current
                };
                if removed_current && next != current {
                    self.select_brush_preserving_recent(next)?;
                } else {
                    self.activate_brush_keeping_memory(next)?;
                }
                self.reconcile_library_session_after_mutation(None);
                self.refresh_tools();
            }
            self.retire_brush_notice_unless(self.brush_history.latest_step_id().unwrap_or(0));
            self.refresh_brush_settings();
            self.refresh_commands();
            return Ok(crate::regions::BRUSH | crate::regions::COMMANDS | crate::regions::HOST);
        }

        let before_active = self.state.brush.preset;
        let mut deleted_bookmarks = Vec::new();
        let mut fallback_active = None;
        let mut delete_notice = None;
        let mut import_notice: Option<(String, Option<u32>)> = None;
        match receipt.effect {
            BrushOpEffect::CreatedSet(tool, key) => {
                if let Some(s) = self.brush_settings.as_mut() {
                    s.browsing_tool = tool;
                    s.source = LibrarySource::Set { tool, set: key };
                    s.selected_brushes.clear();
                    s.renaming_set = Some(key);
                }
                self.sync_active_brush_tool_after_library_change()?;
            }
            BrushOpEffect::MovedSet(tool, set) => {
                if let Some(s) = self.brush_settings.as_mut() {
                    s.browsing_tool = tool;
                    if matches!(s.source, LibrarySource::Set { set: cur, .. } if cur == set) {
                        s.source = LibrarySource::Set { tool, set };
                    }
                }
                self.sync_active_brush_tool_after_library_change()?;
            }
            BrushOpEffect::RenamedSet(set) => {
                if let Some(s) = self.brush_settings.as_mut() && s.renaming_set == Some(set) { s.renaming_set = None; }
                self.sync_active_brush_tool_after_library_change()?;
            }
            BrushOpEffect::ClearedSelection => {
                if let Some(s) = self.brush_settings.as_mut() {
                    s.selected_brushes.clear();
                    s.library_sheet = None;
                    if receipt.target_brush.is_some() { s.highlight_brush = receipt.target_brush; }
                    if receipt.target_set.is_some() { s.highlight_set = receipt.target_set; }
                }
                self.sync_active_brush_tool_after_library_change()?;
            }
            BrushOpEffect::Unselected(ids) => {
                if let Some(s) = self.brush_settings.as_mut() {
                    for id in ids { s.selected_brushes.remove(&id); }
                }
                self.sync_active_brush_tool_after_library_change()?;
            }
            BrushOpEffect::RenamedBrush(id) => {
                if id == self.state.brush.preset && let Some(s) = self.brush_settings.as_mut() { s.naming = false; }
                self.sync_active_brush_tool_after_library_change()?;
            }
            BrushOpEffect::UpdatedDefault(id) => {
                if id == self.state.brush.preset {
                    self.activate_brush_keeping_memory(id)?;
                } else {
                    self.sync_active_brush_tool_after_library_change()?;
                }
            }
            BrushOpEffect::DuplicatedBrush(copy) => {
                if self.tools.exists(copy) {
                    self.select_brush_preserving_recent(copy)?;
                    if let Some(s) = self.brush_settings.as_mut() {
                        s.page = LibraryPage::Brush;
                        s.naming = true;
                    }
                } else {
                    let fallback = self.tools.deleted.get(&copy).copied()
                        .filter(|&id| self.tools.exists(id))
                        .unwrap_or_else(|| self.tools.tool(self.state.brush.tool));
                    self.select_brush_preserving_recent(fallback)?;
                    self.reconcile_library_session_after_mutation(None);
                }
            }
            BrushOpEffect::Deleted { brushes, source_tool, notice } => {
                for &(id, _) in &brushes {
                    if let Some(bm) = self.forget_bookmarks(id)? { deleted_bookmarks.push((id, bm)); }
                }
                if let Some(&(_, base)) = brushes.iter().find(|(id, _)| *id == before_active) {
                    let fallback = source_tool.map(|t| self.tools.tool(t)).unwrap_or(base);
                    fallback_active = Some(fallback);
                    self.select_brush_preserving_recent(fallback)?;
                } else {
                    self.sync_active_brush_tool_after_library_change()?;
                }
                if let Some(s) = self.brush_settings.as_mut() { s.library_sheet = None; }
                self.reconcile_library_session_after_mutation(source_tool);
                delete_notice = Some(notice);
            }
            BrushOpEffect::Imported { first_brush, first_set, notice, .. } => {
                let resolved_now = ResolvedLibrary::of(&self.tools);
                if let Some(s) = self.brush_settings.as_mut() {
                    s.library_sheet = None;
                    s.selected_brushes.clear();
                    s.highlight_brush = first_brush;
                    s.highlight_set = first_set;
                    if let Some(set) = first_set
                        && let Some(tool) = resolved_now.tool_of_set(set)
                    {
                        s.browsing_tool = tool;
                        s.source = LibrarySource::Set { tool, set };
                    }
                }
                self.sync_active_brush_tool_after_library_change()?;
                import_notice = Some((notice, first_brush));
            }
            BrushOpEffect::None | BrushOpEffect::History { .. } | BrushOpEffect::EnsuredUids { .. } | BrushOpEffect::RestoredBackup { .. } => {
                if let Some(s) = self.brush_settings.as_mut() { s.library_sheet = None; }
                self.sync_active_brush_tool_after_library_change()?;
            }
        }
        let step_id = self.brush_history.record_patch(
            receipt.label, receipt.target_brush, receipt.target_set, receipt.patch,
            deleted_bookmarks, receipt.slot_changes, before_active, fallback_active, &self.tools,
        );
        self.retire_brush_notice_unless(step_id);
        if let Some((text, first_brush)) = import_notice {
            self.notify_brush_import(text, first_brush, step_id);
        } else if let Some(text) = delete_notice {
            self.notify_brush_window_undo(text, step_id);
        }
        self.refresh_tools();
        self.refresh_brush_settings();
        self.refresh_commands();
        Ok(crate::regions::BRUSH | crate::regions::COMMANDS | crate::regions::HOST)
    }

    fn brush_location(&self, id: u32) -> (Tool, SetKey) {
        let resolved = &self.state.library_faces.resolved;
        let set = resolved.set_of(id).unwrap_or_else(|| SetKey::Builtin(tools::group(self.tools.base_id(id))));
        let tool = resolved.tool_of_set(set).unwrap_or_else(|| library_tool(self.tools.tool_of(id).unwrap_or(Tool::Pen)));
        (tool, set)
    }

    fn apply_library_tiles(&mut self, changes: Vec<(SetKey, bool)>, single: Option<(SetKey, bool)>) -> GateResult<u32> {
        if changes.is_empty() { return Ok(0); }
        if self.managed_workspace.is_some() {
            let cmd = match single {
                Some((set, add)) => WorkspaceCommand::SetLibraryTile { set, add },
                None => WorkspaceCommand::ApplyLibraryTiles { changes },
            };
            self.request_pending_brush_op(PendingBrushOpKind::Tile, cmd)?;
            return Ok(crate::regions::HOST);
        }
        let resolved = self.state.library_faces.resolved.clone();
        let before = self.state.workspace.snapshot();
        let changed = self.try_mutate_session(|m| {
            if !apply_library_set_tiles(&mut m.workspace.layout, &changes, |s| resolved.tool_of_set(s).is_some())? { return Ok(false); }
            m.workspace_history.record(before, m.workspace);
            Ok(true)
        })?;
        if !changed { return Ok(0); }
        let workspace = self.state.workspace.snapshot();
        let revision = self.capture_workspace_history(&workspace).head.current.id.clone();
        let text = match single {
            Some((set, add)) => {
                let set_name = resolved.set_label(&self.tools, set, &self.state.localization);
                let mut args = fluent_bundle::FluentArgs::new();
                args.set("name", set_name.as_ref());
                self.state.localization.format(if add { MessageId::BRUSH_LIBRARY_NOTICE_ADDED_TILE } else { MessageId::BRUSH_LIBRARY_NOTICE_REMOVED_TILE }, &args)
            }
            None => self.state.localization.text(MessageId::BRUSH_LIBRARY_NOTICE_UPDATED_TILES).to_string(),
        };
        self.notify_workspace_tile_change(text, revision);
        self.refresh_commands();
        Ok(crate::regions::LAYOUT | crate::regions::CUSTOMIZATION | crate::regions::COMMANDS | crate::regions::HOST)
    }

    pub(super) fn sync_brush_drawer(&mut self) -> u32 {
        let mut extra = 0u32;
        if let Some(family) = self.state.customization.drawer.as_ref().and_then(|d| d.brush_family) {
            let needs_open = self.brush_settings.as_ref().is_none_or(|s| !s.anchored || s.family != Some(family));
            if needs_open {
                let resolved = &self.state.library_faces.resolved;
                let active_set = resolved.set_of(self.state.brush.preset)
                    .filter(|&set| resolved.family_of_set(set) == Some(family) && !resolved.is_set_hidden(set))
                    .or_else(|| resolved.first_visible_set_of_family(family))
                    .unwrap_or_else(|| family.default_set());
                let tool = resolved.tool_of_set(active_set).unwrap_or_else(|| family.default_tool());
                let prev = self.brush_settings.take();
                let mut session = BrushSettingsSession {
                    page: LibraryPage::Library,
                    source: LibrarySource::Set { tool, set: active_set },
                    browsing_tool: tool,
                    family: Some(family),
                    anchored: true,
                    show_hidden: prev.as_ref().is_some_and(|s| s.show_hidden),
                    section: prev.as_ref().map_or_else(brush_settings::BrushSettingsSection::default, |s| s.section),
                    focused: true,
                    undo_focus: true,
                    ..BrushSettingsSession::default()
                };
                if let Some(prev) = prev {
                    session.open_inputs = prev.open_inputs;
                    session.curve_choice = prev.curve_choice;
                    session.curve_epoch = prev.curve_epoch;
                }
                self.brush_settings = Some(session);
                self.brush_history.seed(self.state.brush.preset, &self.tools.values(self.state.brush.preset));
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
            self.brush_settings = None;
            self.state.brush_settings = None;
            self.refresh_commands();
            extra |= crate::regions::BRUSH | crate::regions::COMMANDS;
        }
        extra
    }

    pub(super) fn brush_library_action(&mut self, action: BrushLibraryAction) -> GateResult<UiChange> {
        let mut extra_regions = 0;
        let touches_panel = !matches!(
            action,
            BrushLibraryAction::AddSetTile { .. }
                | BrushLibraryAction::RemoveSetTile { .. }
                | BrushLibraryAction::RequestImport { .. }
                | BrushLibraryAction::RequestExport { .. }
                | BrushLibraryAction::ConfirmRestoreTiles { .. }
        );
        let scoped_op = match &action {
            BrushLibraryAction::ReorderSet { set, to_index } => {
                let (family, include_hidden) = self.brush_settings.as_ref()
                    .map_or((None, false), |s| (s.family, s.show_hidden));
                Some(BrushLibraryOp::ReorderSet { set: *set, to_index: *to_index, family, include_hidden })
            }
            BrushLibraryAction::StepSet { set, delta } => {
                let (family, include_hidden) = self.brush_settings.as_ref()
                    .map_or((None, false), |s| (s.family, s.show_hidden));
                Some(BrushLibraryOp::StepSet { set: *set, delta: *delta, family, include_hidden })
            }
            BrushLibraryAction::NewBrushFromCurrent => {
                if !self.tools.exists(self.state.brush.preset) {
                    return Err("Choose a brush first".into());
                }
                Some(BrushLibraryOp::DuplicateBrush { id: self.state.brush.preset, save_as_new: false })
            }
            _ => None,
        };
        if let Some(op) = scoped_op {
            extra_regions |= self.run_brush_library_op(op)?;
        } else {
            match action.into_op() {
            Ok(op) => { extra_regions |= self.run_brush_library_op(op)?; }
            Err(action) => match action {
                BrushLibraryAction::OpenLibrary => {
                    let (tool, set) = self.brush_location(self.state.brush.preset);
                    let s = self.brush_settings.get_or_insert_with(BrushSettingsSession::default);
                    let anchored = s.anchored;
                    (s.page, s.browsing_tool, s.source, s.focused, s.undo_focus) = (LibraryPage::Library, tool, LibrarySource::Set { tool, set }, true, true);
                    (s.naming, s.renaming_set, s.highlight_brush, s.highlight_set) = (false, None, None, None);
                    if !anchored && self.phone_layout().is_some() && self.state.customization.drawer.take().is_some() {
                        extra_regions |= crate::regions::CUSTOMIZATION | crate::regions::LAYOUT;
                    }
                    self.refresh_commands();
                    extra_regions |= crate::regions::COMMANDS;
                }
                BrushLibraryAction::OpenBrush { id } => {
                    if !self.tools.exists(id) { return Err("Unknown brush".into()); }
                    let (tool, set) = self.brush_location(id);
                    self.select_brush_for_painting(id)?;
                    let was_open = self.brush_settings.is_some();
                    let s = self.brush_settings.get_or_insert_with(BrushSettingsSession::default);
                    let anchored = s.anchored;
                    if !was_open { (s.browsing_tool, s.source) = (tool, LibrarySource::Set { tool, set }); }
                    (s.page, s.focused, s.undo_focus, s.naming, s.renaming_set, s.highlight_brush, s.highlight_set) = (LibraryPage::Brush, true, true, false, None, None, None);
                    self.brush_history.seed(id, &self.tools.values(id));
                    if !anchored && self.phone_layout().is_some() && self.state.customization.drawer.take().is_some() {
                        extra_regions |= crate::regions::CUSTOMIZATION | crate::regions::LAYOUT;
                    }
                    self.refresh_commands();
                    extra_regions |= crate::regions::COMMANDS;
                }
                BrushLibraryAction::BackToLibrary => {
                    self.cancel_active_live_slider();
                    self.cancel_active_live_curve();
                    let (active_tool, active_set) = self.brush_location(self.state.brush.preset);
                    let resolved = &self.state.library_faces.resolved;
                    let s = self.brush_settings.as_mut().ok_or("Brush Library is closed")?;
                    (s.page, s.naming, s.renaming_set, s.curve_drag) = (LibraryPage::Library, false, None, None);
                    if let LibrarySource::Set { set, .. } = s.source && resolved.tool_of_set(set).is_none() {
                        (s.browsing_tool, s.source) = (active_tool, LibrarySource::Set { tool: active_tool, set: active_set });
                    }
                }
                BrushLibraryAction::KeepOpen => {
                    if !self.brush_settings.as_ref().is_some_and(|s| s.anchored) {
                        return Ok(UiChange::default());
                    }
                    let viewport = self.logical_viewport.or_else(|| self.brush_settings.as_ref().and_then(|s| s.last_viewport));
                    let start = self.state.customization.drawer.as_ref()
                        .and_then(|drawer| viewport.and_then(|vp| self.state.customization.drawer_placement(drawer, &self.layout_resolve_input(), vp, &[])))
                        .map(|p| p.bounds);
                    self.state.customization.drawer = None;
                    if let Some(s) = self.brush_settings.as_mut() {
                        s.anchored = false;
                        s.family = None;
                        s.focused = true;
                        s.undo_focus = true;
                        if let Some(bounds) = start {
                            s.frame.bounds = Some(bounds);
                        }
                    }
                    self.refresh_commands();
                    extra_regions |= crate::regions::CUSTOMIZATION | crate::regions::LAYOUT | crate::regions::COMMANDS;
                }
                BrushLibraryAction::ClearRecent { id } => {
                    self.mutate_session(|m| m.tools.clear_recent(id))?;
                }
                BrushLibraryAction::EnterSelectWith { id } => {
                    if !self.visible_library_brush_ids().contains(&id) { return Err("Brush is not visible in this list".into()); }
                    let s = self.brush_settings.as_mut().ok_or("Brush Library is closed")?;
                    s.select_mode = true;
                    s.selected_brushes.insert(id);
                }
                BrushLibraryAction::BrowseTool { tool } => {
                    let tool = library_tool(tool);
                    let resolved = &self.state.library_faces.resolved;
                    let s = self.brush_settings.as_mut().ok_or("Brush Library is closed")?;
                    let set = resolved.visible_sets_of(tool, s.show_hidden).into_iter().next()
                        .or_else(|| resolved.sets_of(tool).first().copied()).ok_or("Unknown tool")?;
                    (s.browsing_tool, s.source, s.renaming_set, s.highlight_brush, s.highlight_set) = (tool, LibrarySource::Set { tool, set }, None, None, None);
                    s.selected_brushes.clear();
                }
                BrushLibraryAction::SelectSet { set } => {
                    let tool = self.state.library_faces.resolved.tool_of_set(set).ok_or("Unknown brush set")?;
                    let s = self.brush_settings.as_mut().ok_or("Brush Library is closed")?;
                    (s.browsing_tool, s.source, s.renaming_set, s.highlight_brush, s.highlight_set) = (tool, LibrarySource::Set { tool, set }, None, None, None);
                    s.selected_brushes.clear();
                }
                BrushLibraryAction::SelectRecent => {
                    let s = self.brush_settings.as_mut().ok_or("Brush Library is closed")?;
                    (s.source, s.renaming_set, s.highlight_brush, s.highlight_set) = (LibrarySource::Recent, None, None, None);
                    s.selected_brushes.clear();
                }
                BrushLibraryAction::SetSearch { query } => {
                    let resolved = &self.state.library_faces.resolved;
                    let s = self.brush_settings.as_mut().ok_or("Brush Library is closed")?;
                    s.source = if query.trim().is_empty() {
                        if let Some(family) = s.family {
                            let set = resolved.set_of(self.state.brush.preset)
                                .filter(|&set| resolved.family_of_set(set) == Some(family) && (s.show_hidden || !resolved.is_set_hidden(set)))
                                .or_else(|| resolved.visible_sets_of_family(family, s.show_hidden).into_iter().next())
                                .or_else(|| resolved.sets_of_family(family).first().copied())
                                .unwrap_or_else(|| family.default_set());
                            let tool = resolved.tool_of_set(set).unwrap_or_else(|| family.default_tool());
                            s.browsing_tool = tool;
                            LibrarySource::Set { tool, set }
                        } else {
                            let tool = library_tool(s.browsing_tool);
                            let set = resolved.visible_sets_of(tool, s.show_hidden).into_iter().next()
                                .or_else(|| resolved.sets_of(tool).first().copied()).unwrap_or(SetKey::Builtin(ToolGroup::Pen));
                            LibrarySource::Set { tool, set }
                        }
                    } else { LibrarySource::Search { query } };
                    s.selected_brushes.clear();
                    s.renaming_set = None;
                }
                BrushLibraryAction::SetPreviewSize { size } => {
                    self.mutate_session(|m| m.tools.preview_size = size)?;
                }
                BrushLibraryAction::ToggleShowHidden => {
                    let resolved = &self.state.library_faces.resolved;
                    let s = self.brush_settings.as_mut().ok_or("Brush Library is closed")?;
                    s.show_hidden = !s.show_hidden;
                    if !s.show_hidden { s.selected_brushes.retain(|id| !resolved.is_brush_hidden(*id)); }
                }
                BrushLibraryAction::SetSelectMode { active } => {
                    let s = self.brush_settings.as_mut().ok_or("Brush Library is closed")?;
                    s.select_mode = active;
                    if !active { s.selected_brushes.clear(); }
                }
                BrushLibraryAction::SelectRows { ids } => {
                    let visible = self.visible_library_brush_ids();
                    self.brush_settings.as_mut().ok_or("Brush Library is closed")?.selected_brushes = ids.into_iter().filter(|id| visible.contains(id)).collect();
                }
                BrushLibraryAction::ToggleRowSelection { id } => {
                    if !self.visible_library_brush_ids().contains(&id) { return Err("Brush is not visible in this list".into()); }
                    let s = self.brush_settings.as_mut().ok_or("Brush Library is closed")?;
                    if !s.selected_brushes.remove(&id) { s.selected_brushes.insert(id); }
                }
                BrushLibraryAction::BeginRenameSet { set } => {
                    let SetKey::Own(id) = set else { return Err("Built-in brush sets keep their name".into()); };
                    if !self.tools.sets.contains_key(&id) { return Err("Unknown brush set".into()); }
                    self.brush_settings.as_mut().ok_or("Brush Library is closed")?.renaming_set = Some(set);
                }
                BrushLibraryAction::CancelRenameSet => if let Some(s) = self.brush_settings.as_mut() { s.renaming_set = None; },
                BrushLibraryAction::AddSetTile { set } => { extra_regions |= self.apply_library_tiles(vec![(set, true)], Some((set, true)))?; }
                BrushLibraryAction::RemoveSetTile { set } => { extra_regions |= self.apply_library_tiles(vec![(set, false)], Some((set, false)))?; }
                BrushLibraryAction::ShowInLibrary { id } => {
                    if !self.tools.exists(id) { return Err("Unknown brush".into()); }
                    let (tool, set) = self.brush_location(id);
                    let hidden = self.state.library_faces.resolved.is_set_hidden(set)
                        || self.state.library_faces.resolved.is_brush_hidden(id);
                    let s = self.brush_settings.get_or_insert_with(BrushSettingsSession::default);
                    let anchored = s.anchored;
                    (s.page, s.browsing_tool, s.source) = (LibraryPage::Library, tool, LibrarySource::Set { tool, set });
                    if hidden { s.show_hidden = true; }
                    s.selected_brushes.clear();
                    (s.renaming_set, s.library_sheet, s.highlight_brush, s.highlight_set) = (None, None, Some(id), Some(set));
                    if !anchored && self.phone_layout().is_some() && self.state.customization.drawer.take().is_some() {
                        extra_regions |= crate::regions::CUSTOMIZATION | crate::regions::LAYOUT;
                    }
                    self.refresh_commands();
                    extra_regions |= crate::regions::COMMANDS;
                }
                BrushLibraryAction::PromptDeleteSet { set } => {
                    if !set.is_own() { return Err("Built-in brush sets can't be deleted".into()); }
                    let resolved = &self.state.library_faces.resolved;
                    let tool = resolved.tool_of_set(set).ok_or("Unknown brush set")?;
                    let kind = BrushKind::of_tool(tool);
                    let tools_same_first = std::iter::once(tool)
                        .chain(LIBRARY_TOOLS.into_iter().filter(|&t| t != tool && BrushKind::of_tool(t) == kind));
                    let default_dest = tools_same_first.clone()
                        .flat_map(|t| resolved.visible_sets_of(t, false))
                        .find(|&c| c != set)
                        .or_else(|| tools_same_first
                            .flat_map(|t| resolved.sets_of(t).iter().copied()).find(|&c| c != set));
                    let expected_generation = self.tools.set_generation(set);
                    let s = self.brush_settings.get_or_insert_with(BrushSettingsSession::default);
                    s.page = LibraryPage::Library;
                    s.library_sheet = Some(BrushLibrarySheet::DeleteSet { set, destination: default_dest, expected_generation });
                }
                BrushLibraryAction::SetDeleteSetDestination { destination } => {
                    if let Some(s) = self.brush_settings.as_mut()
                        && let Some(BrushLibrarySheet::DeleteSet { set, destination: current, .. }) = &mut s.library_sheet
                    {
                        if let Some(dest) = destination {
                            let resolved = &self.state.library_faces.resolved;
                            let src_tool = resolved.tool_of_set(*set).ok_or("Unknown brush set")?;
                            let dst_tool = resolved.tool_of_set(dest).ok_or("Unknown brush set")?;
                            if dest == *set || BrushKind::of_tool(src_tool) != BrushKind::of_tool(dst_tool) {
                                return Err("Destination set is incompatible".into());
                            }
                        }
                        *current = destination;
                    }
                }
                BrushLibraryAction::OpenAddBrushes { set } => {
                    if self.state.library_faces.resolved.tool_of_set(set).is_none() { return Err("Unknown brush set".into()); }
                    let s = self.brush_settings.get_or_insert_with(BrushSettingsSession::default);
                    s.page = LibraryPage::Library;
                    s.library_sheet = Some(BrushLibrarySheet::AddBrushes { destination: set, query: String::new(), selected: BTreeSet::new() });
                }
                BrushLibraryAction::UpdateAddBrushesQuery { query } => {
                    if let Some(BrushLibrarySheet::AddBrushes { query: current, .. }) = self.brush_settings.as_mut().and_then(|s| s.library_sheet.as_mut()) {
                        *current = query;
                    }
                }
                BrushLibraryAction::ToggleAddBrushesCandidate { id } => {
                    if !self.tools.exists(id) { return Err("Unknown brush".into()); }
                    if let Some(BrushLibrarySheet::AddBrushes { selected, .. }) = self.brush_settings.as_mut().and_then(|s| s.library_sheet.as_mut())
                        && !selected.remove(&id)
                    {
                        selected.insert(id);
                    }
                }
                BrushLibraryAction::PromptRestoreLayout => {
                    let s = self.brush_settings.get_or_insert_with(BrushSettingsSession::default);
                    s.page = LibraryPage::Library;
                    s.library_sheet = Some(BrushLibrarySheet::RestoreLayout);
                }
                BrushLibraryAction::CloseSheet => {
                    if let Some(s) = self.brush_settings.as_mut() { s.library_sheet = None; }
                }
                BrushLibraryAction::RequestImport { destination } => {
                    if let Some(set) = destination && self.state.library_faces.resolved.tool_of_set(set).is_none() { return Err("Unknown brush set".into()); }
                    self.request(HostRequestKind::BrushLibrary { request: BrushLibraryHostRequest::PickImport { destination } })?;
                    extra_regions |= crate::regions::HOST;
                }
                BrushLibraryAction::RequestExport { target } => {
                    match &target {
                        BrushExportTarget::Brush { id } if !self.tools.exists(*id) => return Err("Unknown brush".into()),
                        BrushExportTarget::Brushes { ids, .. } if !ids.iter().any(|&id| self.tools.exists(id)) => return Err("Choose at least one brush to export".into()),
                        BrushExportTarget::Set { set } if self.state.library_faces.resolved.tool_of_set(*set).is_none() => return Err("Unknown brush set".into()),
                        _ => {}
                    }
                    let (brushes, sets) = self.tools.ids_needing_uids(&target);
                    if !brushes.is_empty() || !sets.is_empty() {
                        self.pending_brush_export = Some(target);
                        extra_regions |= self.run_brush_library_op(BrushLibraryOp::EnsureUids { brushes, sets })?;
                    } else {
                        self.request(HostRequestKind::BrushLibrary { request: BrushLibraryHostRequest::Export { target } })?;
                        extra_regions |= crate::regions::HOST;
                    }
                }
                BrushLibraryAction::PromptExportAbr { target } => {
                    let manifest = self.tools.capture_abr_pack(&target, &self.state.localization)?;
                    let name = manifest.name.clone().unwrap_or_else(|| library_tool_label(Tool::Brush, &self.state.localization).to_string());
                    let notes = crate::brush_pack::abr_export_loss_notes(&manifest, &self.state.localization);
                    let _ = self.open_library_sheet(BrushLibrarySheet::ExportAbr { target, name, notes }, false);
                }
                BrushLibraryAction::ConfirmExportAbr { target } => {
                    let _ = self.tools.capture_abr_pack(&target, &self.state.localization)?;
                    if let Some(s) = self.brush_settings.as_mut() { s.library_sheet = None; }
                    self.request(HostRequestKind::BrushLibrary { request: BrushLibraryHostRequest::ExportAbr { target } })?;
                    extra_regions |= crate::regions::HOST;
                }
                BrushLibraryAction::OpenAboutBrush { id } => {
                    if !self.tools.exists(id) { return Err("Unknown brush".into()); }
                    let _ = self.open_library_sheet(BrushLibrarySheet::AboutBrush { id }, false);
                }
                BrushLibraryAction::ToggleImportBrush { file_index, uid } => {
                    if let Some(BrushLibrarySheet::Import { files, .. }) = self.brush_settings.as_mut().and_then(|s| s.library_sheet.as_mut())
                        && let Some(b) = files.iter_mut().find(|f| f.file_index == file_index).and_then(|f| f.brushes.iter_mut().find(|b| b.uid == uid)) { b.selected = !b.selected; }
                }
                BrushLibraryAction::SetImportFileAll { file_index, selected } => {
                    if let Some(BrushLibrarySheet::Import { files, .. }) = self.brush_settings.as_mut().and_then(|s| s.library_sheet.as_mut())
                        && let Some(f) = files.iter_mut().find(|f| f.file_index == file_index) { f.brushes.iter_mut().for_each(|b| b.selected = selected); }
                }
                BrushLibraryAction::SetImportDestination { file_index, destination } => {
                    if let ImportFileDestination::ExistingSet { set } = destination && self.state.library_faces.resolved.tool_of_set(set).is_none() { return Err("Unknown brush set".into()); }
                    if let Some(BrushLibrarySheet::Import { files, .. }) = self.brush_settings.as_mut().and_then(|s| s.library_sheet.as_mut())
                        && let Some(f) = files.iter_mut().find(|f| f.file_index == file_index) { (f.destination, f.dropped_refusal) = (destination, None); }
                }
                BrushLibraryAction::ConfirmImportSheet => {
                    let Some(BrushLibrarySheet::Import { token, files, capacity, .. }) = self.brush_settings.as_ref().and_then(|s| s.library_sheet.as_ref()) else { return Err("Import sheet is closed".into()); };
                    let mut choices = Vec::new();
                    for f in files.iter().filter(|f| f.unreadable_reason.is_none()) {
                        let selected_brushes: Vec<PortableId> = f.brushes.iter().filter(|b| b.selected).map(|b| b.uid).collect();
                        if !selected_brushes.is_empty() { choices.push(ImportFileChoice { file_index: f.file_index, selected_brushes, destination: f.destination.clone() }); }
                    }
                    if choices.is_empty() { return Err("Choose at least one brush to import".into()); }
                    let (entries, bytes) = selected_import_assets(files);
                    if let Some(err) = import_capacity_error(*capacity, entries, bytes, &self.state.localization) { return Err(err.into()); }
                    let token = *token;
                    if let Some(s) = self.brush_settings.as_mut() { s.library_sheet = None; }
                    self.request(HostRequestKind::BrushLibrary { request: BrushLibraryHostRequest::CommitImport { token, files: choices } })?;
                    extra_regions |= crate::regions::HOST;
                }
                BrushLibraryAction::SetRestoreBackupMode { mode } => {
                    if let Some(BrushLibrarySheet::RestoreBackup { mode: current, .. }) = self.brush_settings.as_mut().and_then(|s| s.library_sheet.as_mut()) { *current = mode; }
                }
                BrushLibraryAction::ConfirmRestoreBackupSheet => {
                    let Some(BrushLibrarySheet::RestoreBackup { token, mode, asset_count, asset_bytes, capacity, .. }) = self.brush_settings.as_ref().and_then(|s| s.library_sheet.as_ref()) else { return Err("Restore sheet is closed".into()); };
                    if let Some(err) = import_capacity_error(*capacity, *asset_count, *asset_bytes, &self.state.localization) { return Err(err.into()); }
                    let (token, mode) = (*token, *mode);
                    if let Some(s) = self.brush_settings.as_mut() { s.library_sheet = None; }
                    self.request(HostRequestKind::BrushLibrary { request: BrushLibraryHostRequest::CommitRestoreBackup { token, mode } })?;
                    extra_regions |= crate::regions::HOST;
                }
                BrushLibraryAction::ToggleRestoreTile { set } => {
                    if let Some(BrushLibrarySheet::RestoreTiles { entries, .. }) = self.brush_settings.as_mut().and_then(|s| s.library_sheet.as_mut())
                        && let Some(e) = entries.iter_mut().find(|e| e.set == set) { e.checked = !e.checked; }
                }
                BrushLibraryAction::ConfirmRestoreTiles { changes } => {
                    if let Some(s) = self.brush_settings.as_mut() { s.library_sheet = None; }
                    extra_regions |= self.apply_library_tiles(changes, None)?;
                }
                _ => {}
            }
            }
        }
        if touches_panel && let Some(s) = self.brush_settings.as_mut() {
            (s.focused, s.undo_focus) = (true, true);
        }
        self.refresh_brush_settings();
        Ok(self.changed(crate::regions::BRUSH | extra_regions, false))
    }

    pub(super) fn sync_active_brush_tool_after_library_change(&mut self) -> Result<(), String> {
        if let Some(next_tool) = self.tools.tool_of(self.state.brush.preset) && self.state.brush.tool != next_tool {
            self.state.brush.tool = next_tool;
            self.apply_brush()?;
        }
        Ok(())
    }

    pub(super) fn reconcile_library_session_after_mutation(&mut self, fallback_tool: Option<Tool>) {
        let resolved = crate::brush_library::ResolvedLibrary::of(&self.tools);
        let active_set = resolved.set_of(self.state.brush.preset).unwrap_or_else(|| SetKey::Builtin(tools::group(self.state.brush.base)));
        let active_tool = resolved.tool_of_set(active_set).unwrap_or_else(|| fallback_tool.unwrap_or(Tool::Pen));
        if let Some(s) = self.brush_settings.as_mut() {
            if let LibrarySource::Set { set, .. } = s.source && resolved.tool_of_set(set).is_none() {
                if let Some(family) = s.family {
                    let next_set = resolved.first_visible_set_of_family(family)
                        .or_else(|| resolved.sets_of_family(family).first().copied())
                        .unwrap_or_else(|| family.default_set());
                    let tool = resolved.tool_of_set(next_set).unwrap_or_else(|| family.default_tool());
                    (s.browsing_tool, s.source) = (tool, LibrarySource::Set { tool, set: next_set });
                } else {
                    let tool = fallback_tool.map(library_tool).unwrap_or(active_tool);
                    let next_set = resolved.first_visible_set_of(tool).or_else(|| resolved.sets_of(tool).first().copied()).unwrap_or(active_set);
                    (s.browsing_tool, s.source) = (tool, LibrarySource::Set { tool, set: next_set });
                }
            }
            if s.renaming_set.is_some_and(|set| resolved.tool_of_set(set).is_none()) { s.renaming_set = None; }
            if let Some(sheet) = &mut s.library_sheet {
                match sheet {
                    BrushLibrarySheet::DeleteSet { set, destination, expected_generation } => {
                        if resolved.tool_of_set(*set).is_none() || self.tools.set_generation(*set) != *expected_generation {
                            s.library_sheet = None;
                        } else if destination.is_some_and(|d| resolved.tool_of_set(d).is_none()) {
                            *destination = None;
                        }
                    }
                    BrushLibrarySheet::AddBrushes { destination, selected, .. } => {
                        if resolved.tool_of_set(*destination).is_none() {
                            s.library_sheet = None;
                        } else {
                            selected.retain(|id| self.tools.exists(*id));
                        }
                    }
                    BrushLibrarySheet::RestoreLayout | BrushLibrarySheet::RestoreBackup { .. } => {}
                    BrushLibrarySheet::Import { files, .. } => {
                        for file in files {
                            if let ImportFileDestination::ExistingSet { set } = file.destination && resolved.tool_of_set(set).is_none() {
                                file.destination = default_import_destination(file.pack_name.as_deref(), &file.source_name, &file.sets, &file.brushes, &self.state.localization);
                            }
                        }
                    }
                    BrushLibrarySheet::RestoreTiles { entries, .. } => {
                        entries.retain(|e| e.kind == TileDiffKind::Remove || resolved.tool_of_set(e.set).is_some());
                        if entries.is_empty() { s.library_sheet = None; }
                    }
                    BrushLibrarySheet::AboutBrush { id } if !self.tools.exists(*id) => { s.library_sheet = None; }
                    BrushLibrarySheet::AboutBrush { .. } => {}
                    BrushLibrarySheet::ExportAbr { target, .. } => {
                        let valid = match target {
                            BrushExportTarget::Brush { id } => self.tools.exists(*id),
                            BrushExportTarget::Brushes { ids, .. } => ids.iter().any(|&id| self.tools.exists(id)),
                            BrushExportTarget::Set { set } => resolved.tool_of_set(*set).is_some() && !resolved.brushes_of(*set).is_empty(),
                            BrushExportTarget::LibraryBackup => false,
                        };
                        if !valid { s.library_sheet = None; }
                    }
                }
            }
            s.selected_brushes.retain(|id| self.tools.exists(*id));
            if s.page == LibraryPage::Brush && !self.tools.exists(self.state.brush.preset) { s.page = LibraryPage::Library; }
        }
    }

    pub(super) fn apply_brush_window_step(&mut self, redo: bool) -> GateResult<u32> {
        self.check_session_gate()?;
        self.cancel_active_live_slider();
        let op = self.brush_history.take_op(redo).ok_or("There is nothing to undo in this window")?;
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
        let mut change = self.restore_editing(editing)?;
        let dropped = self.brush_history.revalidate(&self.tools, &self.state.localization);
        self.retire_brush_notice_unless(self.brush_history.latest_step_id().unwrap_or(0));
        self.reconcile_library_session_after_mutation(None);
        if dropped { self.raise_message_notice(MessageId::BRUSH_LIBRARY_CHANGED_IN_OTHER_WINDOW); }
        self.refresh_tools();
        self.refresh_brush_settings();
        self.refresh_commands();
        change.regions |= crate::regions::BRUSH | crate::regions::COMMANDS | crate::regions::HOST;
        Ok(change)
    }

    pub(super) fn visible_library_brush_ids(&self) -> Vec<u32> {
        let Some(s) = self.brush_settings.as_ref() else { return Vec::new(); };
        let resolved = &self.state.library_faces.resolved;
        match &s.source {
            LibrarySource::Set { set, .. } => resolved.visible_brushes_of(*set, s.show_hidden),
            LibrarySource::Recent => resolved.recent_brushes_in(&self.tools, s.family).into_iter().map(|(id, _)| id).collect(),
            LibrarySource::Search { query } => self.search_library_brushes(query, s.show_hidden, s.family),
        }
    }

    fn search_library_brushes(&self, query: &str, include_hidden: bool, family: Option<crate::brush_library::BrushSetFamily>) -> Vec<u32> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() { return Vec::new(); }
        let resolved = &self.state.library_faces.resolved;
        let mut results = Vec::new();
        let sets: Vec<SetKey> = match family {
            Some(family) => resolved.sets_of_family(family).to_vec(),
            None => LIBRARY_TOOLS.into_iter().flat_map(|tool| resolved.sets_of(tool).iter().copied()).collect(),
        };
        for set in sets {
            if !include_hidden && resolved.is_set_hidden(set) { continue; }
            let set_hit = resolved.set_label(&self.tools, set, &self.state.localization).to_lowercase().contains(&needle);
            for &id in resolved.brushes_of(set) {
                if !include_hidden && resolved.is_brush_directly_hidden(id) { continue; }
                if set_hit || self.tools.label(id, &self.state.localization).unwrap_or_default().to_lowercase().contains(&needle) {
                    results.push(id);
                }
            }
        }
        results
    }

    pub fn workspace_tile_options(&self, set: SetKey, workspaces: &[(String, String, bool, &DockLayout)]) -> Vec<WorkspaceTileOption> {
        let resolved = &self.state.library_faces.resolved;
        let Some(tool) = resolved.tool_of_set(set) else { return Vec::new(); };
        build_workspace_tile_options(set, tool, Some(resolved), workspaces, &self.state.localization)
    }

    fn current_workspace_tile_options(&self, set: SetKey) -> Vec<WorkspaceTileOption> {
        let empty = DockLayout::default();
        let mut entries: Vec<(String, String, bool, &DockLayout)> = Vec::new();
        if let Some(managed) = &self.managed_workspace {
            entries.push((managed.id.clone(), managed.name.clone(), true, &self.state.workspace.layout));
            for choice in &managed.switcher {
                if choice.id != managed.id {
                    entries.push((choice.id.clone(), choice.name.clone(), false, &empty));
                }
            }
        } else {
            entries.push(("current".into(), self.state.localization.text(MessageId::WORKSPACE_MENU).to_string(), true, &self.state.workspace.layout));
        }
        self.workspace_tile_options(set, &entries)
    }

    fn build_library_sheet_view(&self, resolved: &ResolvedLibrary, sheet: &BrushLibrarySheet) -> Option<BrushLibrarySheetView> {
        let l = &self.state.localization;
        match sheet {
            BrushLibrarySheet::DeleteSet { set, destination, expected_generation } => {
                let source_tool = resolved.tool_of_set(*set)?;
                let kind = BrushKind::of_tool(source_tool);
                let set_label = resolved.set_label(&self.tools, *set, l);
                let has_brushes = !resolved.brushes_of(*set).is_empty();
                let destinations: Vec<LibrarySetDestination> = LIBRARY_TOOLS.into_iter()
                    .filter(|&t| BrushKind::of_tool(t) == kind)
                    .flat_map(|t| resolved.visible_sets_of(t, false).into_iter().filter(|&k| k != *set).map(move |key| LibrarySetDestination {
                        key, tool: t, label: resolved.set_label(&self.tools, key, l), own: key.is_own(), hidden: resolved.is_set_hidden(key),
                    }))
                    .collect();
                let chosen = destination.filter(|d| destinations.iter().any(|cand| cand.key == *d))
                    .or_else(|| destinations.iter().find(|d| d.tool == source_tool).map(|d| d.key))
                    .or_else(|| destinations.first().map(|d| d.key));
                let destination_name = chosen.and_then(|key| destinations.iter().find(|d| d.key == key))
                    .map(|d| format!("{} › {}", library_tool_label(d.tool, l), d.label))
                    .unwrap_or_default();
                let mut args = fluent_bundle::FluentArgs::new();
                args.set("name", set_label.as_ref());
                let title = l.format(MessageId::BRUSH_LIBRARY_DELETE_SET_TITLE, &args);
                let (body, delete_label) = if has_brushes {
                    (
                        l.text(MessageId::BRUSH_LIBRARY_DELETE_SET_OWN_BODY),
                        l.text(MessageId::BRUSH_LIBRARY_DELETE_SET_AND_BRUSHES),
                    )
                } else {
                    (
                        Arc::from(""),
                        Arc::from(l.text(MessageId::BRUSH_LIBRARY_DELETE_SET).trim_end_matches(['…', '.'])),
                    )
                };
                Some(BrushLibrarySheetView::DeleteSet {
                    set: *set, set_label, has_brushes, expected_generation: *expected_generation, title,
                    body,
                    delete_label,
                    move_label: l.text(MessageId::BRUSH_LIBRARY_MOVE_BRUSHES_AND_DELETE),
                    destination_label: l.text(MessageId::BRUSH_LIBRARY_DELETE_SET_DESTINATION),
                    destination: chosen, destination_name,
                    no_destination_reason: destinations.is_empty().then(|| l.text(MessageId::BRUSH_LIBRARY_DELETE_SET_NO_DESTINATION)),
                    destinations,
                })
            }
            BrushLibrarySheet::AddBrushes { destination, query, selected } => {
                let dest_tool = resolved.tool_of_set(*destination)?;
                let kind = BrushKind::of_tool(dest_tool);
                let set_name = resolved.set_label(&self.tools, *destination, l);
                let needle = query.trim().to_lowercase();
                let mut groups = Vec::new();
                for tool in LIBRARY_TOOLS {
                    if BrushKind::of_tool(tool) != kind { continue; }
                    let tool_label = library_tool_label(tool, l);
                    for set in resolved.visible_sets_of(tool, false) {
                        if set == *destination { continue; }
                        let s_label = resolved.set_label(&self.tools, set, l);
                        let mut brushes = Vec::new();
                        for id in resolved.visible_brushes_of(set, false) {
                            let Some(label) = self.tools.label(id, l) else { continue };
                            if !needle.is_empty()
                                && !label.to_lowercase().contains(&needle)
                                && !s_label.to_lowercase().contains(&needle)
                                && !tool_label.to_lowercase().contains(&needle)
                            {
                                continue;
                            }
                            brushes.push(AddBrushesCandidate { id, label, icon: tools::icon(self.tools.base_id(id)), selected: selected.contains(&id) });
                        }
                        if !brushes.is_empty() {
                            let heading = format!("{tool_label} · {s_label}");
                            groups.push(AddBrushesGroup { tool_label: tool_label.clone(), set_label: s_label, heading, brushes });
                        }
                    }
                }
                let selected_ids: Vec<u32> = selected.iter().copied().collect();
                let selected_count = selected_ids.len();
                let mut title_args = fluent_bundle::FluentArgs::new();
                title_args.set("set", set_name.as_ref());
                let mut count_args = fluent_bundle::FluentArgs::new();
                count_args.set("count", selected_count as i64);
                let accessible_title = l.format(MessageId::BRUSH_LIBRARY_ADD_BRUSHES_TITLE, &title_args);
                Some(BrushLibrarySheetView::AddBrushes {
                    destination: *destination,
                    title: Arc::from(l.text(MessageId::BRUSH_LIBRARY_ADD_BRUSHES).trim_end_matches(['…', '.'])),
                    set_label: set_name,
                    accessible_title,
                    query: query.clone(),
                    search_placeholder: l.text(MessageId::BRUSH_LIBRARY_SEARCH),
                    groups, selected_ids, selected_count,
                    confirm_label: l.format(MessageId::BRUSH_LIBRARY_COPY_SELECTED, &count_args),
                })
            }
            BrushLibrarySheet::RestoreLayout => Some(BrushLibrarySheetView::RestoreLayout {
                title: Arc::from(l.text(MessageId::BRUSH_LIBRARY_RESTORE_BUILTIN_LAYOUT).trim_end_matches('…')),
                body: l.text(MessageId::BRUSH_LIBRARY_RESTORE_LAYOUT_BODY),
                confirm_label: l.text(MessageId::BRUSH_LIBRARY_RESTORE_LAYOUT_CONFIRM),
            }),
            BrushLibrarySheet::Import { files, capacity, mixed_other_files, .. } => {
                let (mut file_views, mut selected_count) = (Vec::with_capacity(files.len()), 0usize);
                for file in files {
                    let brushes: Vec<_> = file.brushes.iter().map(|b| ImportSheetBrushView { uid: b.uid, swatch_id: b.swatch_id, label: b.name.clone(), icon: b.icon, selected: b.selected }).collect();
                    let file_selected = brushes.iter().filter(|b| b.selected).count();
                    let all_selected = !brushes.is_empty() && file_selected == brushes.len();
                    if file.unreadable_reason.is_none() { selected_count += file_selected; }
                    let kinds: BTreeSet<BrushKind> = file.brushes.iter().map(|b| b.kind).collect();
                    let default_name = file.pack_name.as_deref().map(str::trim).filter(|s| !s.is_empty())
                        .map(|s| s.chars().take(crate::SET_NAME_LIMIT).collect::<String>())
                        .unwrap_or_else(|| file_stem_set_name(&file.source_name, &l.text(MessageId::BRUSH_LIBRARY_NEW_SET)));
                    let mut args = fluent_bundle::FluentArgs::new();
                    args.set("name", default_name.as_str());
                    let new_set_str = l.format(MessageId::BRUSH_LIBRARY_IMPORT_NEW_SET, &args);
                    let mut opts = Vec::new();
                    if file.sets.len() > 1 || kinds.len() > 1 {
                        opts.push(ImportSheetDestinationOption { label: l.text(MessageId::BRUSH_LIBRARY_IMPORT_KEEP_SETS).to_string(), destination: ImportFileDestination::KeepPackSets, selected: file.destination == ImportFileDestination::KeepPackSets, enabled: true });
                    }
                    let primary_kind = kinds.iter().next().copied().unwrap_or(BrushKind::Draw);
                    for tool in LIBRARY_TOOLS.into_iter().filter(|&t| BrushKind::of_tool(t) == primary_kind) {
                        opts.push(ImportSheetDestinationOption { label: format!("{} › {new_set_str}", library_tool_label(tool, l)), destination: ImportFileDestination::NewSet { tool, name: default_name.clone() }, selected: matches!(&file.destination, ImportFileDestination::NewSet { tool: t, .. } if *t == tool), enabled: true });
                    }
                    for tool in LIBRARY_TOOLS.into_iter().filter(|&t| kinds.is_empty() || kinds.contains(&BrushKind::of_tool(t))) {
                        let tl = library_tool_label(tool, l);
                        for set in resolved.visible_sets_of(tool, false) {
                            let dest = ImportFileDestination::ExistingSet { set };
                            opts.push(ImportSheetDestinationOption { label: format!("{tl} › {}", resolved.set_label(&self.tools, set, l)), selected: file.destination == dest, destination: dest, enabled: true });
                        }
                    }
                    let destination_label = opts.iter().find(|o| o.selected).map(|o| o.label.clone()).unwrap_or_else(|| match &file.destination {
                        ImportFileDestination::KeepPackSets => l.text(MessageId::BRUSH_LIBRARY_IMPORT_KEEP_SETS).to_string(),
                        ImportFileDestination::NewSet { tool, .. } => format!("{} › {new_set_str}", library_tool_label(*tool, l)),
                        ImportFileDestination::ExistingSet { set } => format!("{} › {}", resolved.tool_of_set(*set).map(|t| library_tool_label(t, l)).unwrap_or_default(), resolved.set_label(&self.tools, *set, l)),
                    });
                    let dropped_refusal = file.dropped_refusal.as_ref().map(|(s, r)| {
                        let mut a = fluent_bundle::FluentArgs::new(); a.set("set", s.as_str()); a.set("reason", r.as_str());
                        l.format(MessageId::BRUSH_LIBRARY_IMPORT_DROP_UNAVAILABLE, &a)
                    });
                    file_views.push(ImportSheetFileView {
                        file_index: file.file_index,
                        source_name: file.source_name.clone(),
                        unreadable_reason: file.unreadable_reason.map(|r| r.message(l)),
                        dropped_refusal,
                        notes: file.notes.iter().map(|n| n.message(l)).collect(),
                        destination_label,
                        destination_options: opts,
                        brushes,
                        all_selected,
                    });
                }
                let (needed_entries, needed_bytes) = selected_import_assets(files);
                let capacity_error = import_capacity_error(*capacity, needed_entries, needed_bytes, l);
                let mut args = fluent_bundle::FluentArgs::new();
                args.set("count", selected_count as i64);
                Some(BrushLibrarySheetView::Import {
                    title: l.text(MessageId::BRUSH_LIBRARY_IMPORT_SHEET_TITLE), mixed_note: mixed_other_files.then(|| l.text(MessageId::BRUSH_LIBRARY_IMPORT_MIXED_NOTE)),
                    can_confirm: selected_count > 0 && capacity_error.is_none(), capacity_error,
                    files: file_views, selected_count, confirm_label: l.format(MessageId::BRUSH_LIBRARY_IMPORT_CONFIRM, &args),
                    destination_field_label: l.text(MessageId::BRUSH_LIBRARY_IMPORT_DESTINATION), select_all_label: l.text(MessageId::BRUSH_LIBRARY_IMPORT_SELECT_ALL), select_none_label: l.text(MessageId::BRUSH_LIBRARY_IMPORT_SELECT_NONE),
                })
            }
            BrushLibrarySheet::RestoreBackup { source_name, asset_count, asset_bytes, capacity, mixed_other_files, mode, .. } => {
                let capacity_error = import_capacity_error(*capacity, *asset_count, *asset_bytes, l);
                let confirm_label = l.text(match mode {
                    crate::brush_pack::RestoreBackupMode::Merge => MessageId::BRUSH_LIBRARY_RESTORE_MERGE_CONFIRM,
                    crate::brush_pack::RestoreBackupMode::Replace => MessageId::BRUSH_LIBRARY_RESTORE_REPLACE_CONFIRM,
                });
                Some(BrushLibrarySheetView::RestoreBackup {
                    title: l.text(MessageId::BRUSH_LIBRARY_RESTORE_TITLE), body: l.text(MessageId::BRUSH_LIBRARY_RESTORE_BODY), source_name: source_name.clone(), mode: *mode,
                    merge_label: l.text(MessageId::BRUSH_LIBRARY_RESTORE_MERGE), merge_detail: l.text(MessageId::BRUSH_LIBRARY_RESTORE_MERGE_DETAIL),
                    replace_label: l.text(MessageId::BRUSH_LIBRARY_RESTORE_REPLACE), replace_detail: l.text(MessageId::BRUSH_LIBRARY_RESTORE_REPLACE_DETAIL),
                    mixed_note: mixed_other_files.then(|| l.text(MessageId::BRUSH_LIBRARY_IMPORT_MIXED_NOTE)), can_confirm: capacity_error.is_none(), capacity_error,
                    confirm_label,
                })
            }
            BrushLibrarySheet::RestoreTiles { workspace_name, entries, skipped_other_workspaces } => {
                let mut body_args = fluent_bundle::FluentArgs::new(); body_args.set("workspace", workspace_name.as_str());
                let rows: Vec<_> = entries.iter().map(|entry| {
                    let name = resolved.set_label(&self.tools, entry.set, l);
                    let mut args = fluent_bundle::FluentArgs::new(); args.set("name", name.as_ref());
                    let label = match entry.kind {
                        TileDiffKind::Add => { let tl = resolved.tool_of_set(entry.set).map(|t| library_tool_label(t, l)).unwrap_or_default(); args.set("tool", tl.as_ref()); l.format(MessageId::BRUSH_LIBRARY_RESTORE_TILES_ADD, &args) }
                        TileDiffKind::Remove => l.format(MessageId::BRUSH_LIBRARY_RESTORE_TILES_REMOVE, &args),
                    };
                    RestoreTileRowView { set: entry.set, label, add: entry.kind == TileDiffKind::Add, checked: entry.checked }
                }).collect();
                let can_confirm = rows.iter().any(|r| r.checked);
                Some(BrushLibrarySheetView::RestoreTiles {
                    title: l.text(MessageId::BRUSH_LIBRARY_RESTORE_TILES_TITLE), body: l.format(MessageId::BRUSH_LIBRARY_RESTORE_TILES_BODY, &body_args),
                    rows, skipped_note: skipped_other_workspaces.then(|| l.text(MessageId::BRUSH_LIBRARY_RESTORE_TILES_SKIPPED)), confirm_label: l.text(MessageId::BRUSH_LIBRARY_RESTORE_TILES_APPLY), can_confirm,
                })
            }
            BrushLibrarySheet::AboutBrush { id } => {
                let name = self.tools.label(*id, l)?;
                let mut args = fluent_bundle::FluentArgs::new(); args.set("name", name.as_ref());
                let fields: Vec<_> = self.tools.brushes.get(id).and_then(|o| o.meta.as_ref()).into_iter().flat_map(|m| [
                    (MessageId::BRUSH_LIBRARY_ABOUT_MAKER, m.maker.as_deref()), (MessageId::BRUSH_LIBRARY_ABOUT_PACK, m.pack.as_deref()),
                    (MessageId::BRUSH_LIBRARY_ABOUT_ORIGINAL_NAME, m.original_name.as_deref()), (MessageId::BRUSH_LIBRARY_ABOUT_SOURCE_FILE, m.source_file.as_deref()),
                ]).filter_map(|(msg, v)| v.filter(|s| !s.trim().is_empty()).map(|s| AboutBrushField { label: l.text(msg), value: s.to_string() })).collect();
                let empty_note = fields.is_empty().then(|| l.text(MessageId::BRUSH_LIBRARY_ABOUT_NONE));
                Some(BrushLibrarySheetView::AboutBrush { title: l.format(MessageId::BRUSH_LIBRARY_ABOUT_TITLE, &args), fields, empty_note })
            }
            BrushLibrarySheet::ExportAbr { target, name, notes } => {
                let mut args = fluent_bundle::FluentArgs::new();
                args.set("name", name.as_str());
                let body = l.format(
                    if notes.is_empty() { MessageId::BRUSH_LIBRARY_EXPORT_ABR_LOSSLESS } else { MessageId::BRUSH_LIBRARY_EXPORT_ABR_BODY },
                    &args,
                );
                let bullet_notes = notes.iter().map(|n| format!("• {n}")).collect();
                Some(BrushLibrarySheetView::ExportAbr {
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
        let resolved = &self.state.library_faces.resolved;
        let tool = resolved.tool_of_set(set).ok_or("Unknown brush set")?;
        let l = &self.state.localization;
        let show_hidden = self.brush_settings.as_ref().is_some_and(|s| s.show_hidden);
        let keys = resolved.visible_sets_of(tool, show_hidden);
        let index = keys.iter().position(|&k| k == set).unwrap_or(0);
        let label = resolved.set_label(&self.tools, set, l);
        let hidden = resolved.is_set_hidden(set);
        let row = LibrarySetRow {
            key: set, tool, label: label.clone(), icon: resolved.set_icon(&self.tools, set),
            count: resolved.visible_brushes_of(set, show_hidden).len(), own: set.is_own(), hidden,
            selected: false, highlighted: false,
            has_tile: self.state.workspace.layout.panels.iter().flat_map(|p| p.tiles())
                .any(|t| t.control == ToolbarControl::BrushSet { set } && t.library_added),
            accessible_name: label.to_string(),
            swipe_actions: BrushSwipePolicy::set_actions(set, hidden, l),
            workspace_options: self.current_workspace_tile_options(set),
        };
        let destinations = if show_hidden {
            build_destinations(&self.tools, resolved, true, l)
        } else {
            self.state.library_faces.destinations.clone()
        };
        build_set_context_menu(&row, index, keys.len(), &destinations, self.share_preferred(), l).ok_or_else(|| "Unknown brush set".into())
    }

    pub(super) fn build_brush_library_view(&self, session: &BrushSettingsSession) -> BrushLibraryView {
        let l = &self.state.localization;
        let resolved = &self.state.library_faces.resolved;
        let browsing_tool = library_tool(session.browsing_tool);
        let current_ws_name = self.managed_workspace.as_ref().map(|w| w.name.clone());
        let tools_list = LIBRARY_TOOLS.into_iter().map(|tool| {
            let mut workspaces = Vec::new();
            if let Some(name) = &current_ws_name
                && layout_has_library_tool(&self.state.workspace.layout, Some(resolved), tool)
            {
                workspaces.push(name.clone());
            }
            LibraryToolOption {
                tool, label: library_tool_label(tool, l), icon: library_tool_icon(tool),
                kind: BrushKind::of_tool(tool), selected: tool == browsing_tool, workspaces,
            }
        }).collect();
        let set_keys = match session.family {
            Some(family) => resolved.visible_sets_of_family(family, session.show_hidden),
            None => resolved.visible_sets_of(browsing_tool, session.show_hidden),
        };
        let sets: Vec<LibrarySetRow> = set_keys.iter().enumerate().map(|(index, &key)| {
            let label = resolved.set_label(&self.tools, key, l);
            let hidden = resolved.is_set_hidden(key);
            let row_tool = resolved.tool_of_set(key).unwrap_or(browsing_tool);
            let tool_name = library_tool_label(row_tool, l);
            let has_tile = self.state.workspace.layout.panels.iter().flat_map(|p| p.tiles())
                .any(|t| t.control == ToolbarControl::BrushSet { set: key } && t.library_added);
            let mut args = fluent_bundle::FluentArgs::new();
            args.set("name", label.as_ref());
            args.set("tool", tool_name.as_ref());
            args.set("position", index + 1);
            args.set("total", set_keys.len());
            let accessible_name = l.format(MessageId::BRUSH_LIBRARY_A11Y_SET, &args);
            LibrarySetRow {
                key, tool: row_tool, label, icon: resolved.set_icon(&self.tools, key),
                count: resolved.visible_brushes_of(key, session.show_hidden).len(), own: key.is_own(), hidden,
                selected: matches!(session.source, LibrarySource::Set { set, .. } if set == key),
                highlighted: session.highlight_set == Some(key), has_tile,
                accessible_name,
                swipe_actions: BrushSwipePolicy::set_actions(key, hidden, l),
                workspace_options: self.current_workspace_tile_options(key),
            }
        }).collect();

        let (set_title, set_own, brush_ids, show_location, search_query) = match &session.source {
            LibrarySource::Set { set, .. } => (resolved.set_label(&self.tools, *set, l), set.is_own(), resolved.visible_brushes_of(*set, session.show_hidden), false, String::new()),
            LibrarySource::Recent => (l.text(MessageId::BRUSH_LIBRARY_RECENT), false, resolved.recent_brushes_in(&self.tools, session.family).into_iter().map(|(id, _)| id).collect(), true, String::new()),
            LibrarySource::Search { query } => (l.text(MessageId::BRUSH_LIBRARY_SEARCH), false, self.search_library_brushes(query, session.show_hidden, session.family), true, query.clone()),
        };
        let is_recent = matches!(session.source, LibrarySource::Recent);
        let share_preferred = self.share_preferred();
        let total = brush_ids.len();
        let brushes: Vec<LibraryBrushRow> = brush_ids.into_iter().enumerate().filter_map(|(index, id)| {
            let (label, set) = (self.tools.label(id, l)?, resolved.set_of(id)?);
            let tool = resolved.tool_of_set(set)?;
            let (set_name, tool_name) = (resolved.set_label(&self.tools, set, l), library_tool_label(tool, l));
            let (own, hidden) = (self.tools.brushes.contains_key(&id), resolved.is_brush_hidden(id));
            let pinned = self.tools.pins.contains(&id);
            let mut args = fluent_bundle::FluentArgs::new();
            args.set("name", label.as_ref());
            args.set("tool", tool_name.as_ref());
            args.set("set", set_name.as_ref());
            args.set("position", index + 1);
            args.set("total", total);
            let accessible_name = l.format(MessageId::BRUSH_LIBRARY_A11Y_BRUSH, &args);
            let swipe_actions = if is_recent {
                BrushSwipePolicy::recent_brush_actions(id, pinned, l)
            } else {
                BrushSwipePolicy::brush_actions(id, own, hidden, share_preferred, l)
            };
            Some(LibraryBrushRow {
                id, set, tool, label, location: show_location.then(|| set_name.to_string()),
                icon: tools::icon(self.tools.base_id(id)), own, hidden, changed: self.tools.has_changes(id),
                pinned, active: id == self.state.brush.preset,
                selected: session.selected_brushes.contains(&id), highlighted: session.highlight_brush == Some(id),
                source_file: self.tools.brushes.get(&id).and_then(|o| o.meta.as_ref()?.source_file.clone()),
                accessible_name,
                swipe_actions,
            })
        }).collect();
        let destinations = if session.show_hidden {
            build_destinations(&self.tools, resolved, true, l)
        } else {
            self.state.library_faces.destinations.clone()
        };
        let sheet = session.library_sheet.as_ref().and_then(|s| self.build_library_sheet_view(resolved, s));

        let selected_ids: Vec<u32> = session.selected_brushes.iter().copied().collect();
        let has_own_selected = brushes.iter().any(|r| r.selected && r.own);
        let mut sel_args = fluent_bundle::FluentArgs::new();
        sel_args.set("count", selected_ids.len() as i64);
        let selected_count_label = l.format(MessageId::BRUSH_LIBRARY_SELECTED_COUNT, &sel_args);

        let eyebrow = session.family.map_or_else(|| l.text(MessageId::BRUSH_LIBRARY_TITLE), |f| f.title(l));
        BrushLibraryView {
            eyebrow, tool: browsing_tool,
            tool_label: library_tool_label(browsing_tool, l), tool_icon: library_tool_icon(browsing_tool),
            family: session.family, anchored: session.anchored,
            tools: tools_list, source: session.source.clone(), sets, set_title, set_count: brushes.len(), set_own,
            renaming_set: session.renaming_set,
            set_name_check: session.renaming_set.and_then(|s| Some(resolved.set_name_check(&self.tools, Some(s), resolved.tool_of_set(s)?, l))),
            brushes, search_query, preview_size: self.tools.preview_size, show_hidden: session.show_hidden,
            select_mode: session.select_mode, selected_ids, has_own_selected, selected_count_label,
            can_undo: self.brush_history.can(false), can_redo: self.brush_history.can(true),
            undo_tooltip: brush_settings::undo_step_tooltip(&self.brush_history, false, l),
            redo_tooltip: brush_settings::undo_step_tooltip(&self.brush_history, true, l),
            active_brush_hidden: resolved.is_brush_hidden(self.state.brush.preset),
            share_preferred: self.share_preferred(),
            destinations, sheet,
        }
    }
}
