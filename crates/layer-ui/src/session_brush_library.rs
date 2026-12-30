use super::*;
use crate::brush_library::{
    build_set_context_menu, library_tool, library_tool_icon, library_tool_label,
    BrushLibraryAction, BrushLibraryOp, BrushLibraryReceipt, BrushLibrarySheet,
    BrushLibrarySheetView, BrushLibraryView, BrushOpEffect, BrushSetFamily, BrushSwipePolicy,
    LibraryBrushRow, LibraryPage, LibrarySetRow, LibrarySideRow, LibrarySource, QueuedBrushInput, ResolvedLibrary,
    RowSteps, SetKey,
};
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

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn share_preferred(&self) -> bool {
        matches!(self.state.platform, Platform::Android | Platform::Ios)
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

    fn finish_kept_name(&mut self, op: &BrushLibraryOp) -> bool {
        let (saved, name) = match op {
            BrushLibraryOp::RenameBrush { id, name } => (self.tools.brushes.get(id).map(|own| &own.name), name),
            BrushLibraryOp::RenameSet { set: SetKey::Own(id), name } => (self.tools.sets.get(id).map(|own| &own.name), name),
            _ => return false,
        };
        if saved.is_none_or(|saved| **saved != *name.trim()) { return false; }
        if let Some(s) = self.brush_settings.as_mut() { (s.naming, s.renaming_set) = (false, None); }
        self.refresh_brush_settings();
        true
    }

    pub(super) fn run_brush_library_op(&mut self, op: BrushLibraryOp) -> GateResult<u32> {
        self.check_session_gate()?;
        if self.finish_kept_name(&op) { return Ok(crate::regions::BRUSH); }
        if self.managed_workspace.is_some() {
            self.request_pending_brush_op(WorkspaceCommand::BrushLibraryOp { op: Box::new(op) })?;
            return Ok(crate::regions::HOST);
        }
        let receipt = self.try_mutate_session(|m| op.apply(m.tools, m.tool_slots, m.localization))?;
        self.publish_brush_op(receipt)
    }

    pub(crate) fn drain_queued_brush_actions(&mut self) -> UiChange {
        let mut combined = UiChange::default();
        while let Some(input) = self.pop_queued_brush_input() {
            let res: GateResult<UiChange> = match input {
                QueuedBrushInput::Action(action) => {
                    let closing = self.workspace_access == crate::WorkspaceAccess::Closed;
                    if closing { self.workspace_access = crate::WorkspaceAccess::Writable; }
                    let result = self.dispatch(action).map_err(GateError::Failed);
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
            if brush_after != brush_before || tool_after.is_some_and(|t| t != active_tool_before) {
                self.activate_brush_keeping_memory(active_after, erasing)?;
                if notify_dropped {
                    self.on_live_brush_switched();
                }
            }
        }
        let dropped = self.brush_history.revalidate(&self.tools, &self.state.localization);
        if dropped || notify_dropped {
            self.retire_brush_notice_unless(self.brush_history.latest_step_id().unwrap_or(0));
        }
        self.reconcile_library_session_after_mutation(None, None);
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
        let brush_before = self.tools.brush_in_for(active_before, self.engine.document().composition().color.space, active_tool_before == Tool::Eraser).ok();
        self.sync_accept_brush_op(tools, tool_slots, &receipt);
        let publish_regions = self.publish_brush_op(receipt).unwrap_or(0);
        let _ = self.finish_tools_sync(active_before, active_tool_before, brush_before, false);
        let change = self.changed(crate::regions::BRUSH | crate::regions::COMMANDS | crate::regions::HOST | publish_regions, false);
        Ok(change.merged(self.drain_queued_brush_actions()))
    }

    pub fn apply_tools_reload(&mut self, tools: ToolMemory, tool_slots: ToolSlotMemory) -> Result<UiChange, String> {
        let (active, active_tool) = (self.state.brush.preset, self.state.brush.tool);
        let before_brush = self.tools.brush_in_for(active, self.engine.document().composition().color.space, active_tool == Tool::Eraser).ok();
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

    pub(super) fn publish_brush_op(&mut self, receipt: BrushLibraryReceipt) -> GateResult<u32> {
        if matches!(receipt.effect, BrushOpEffect::EnsuredUids { .. }) {
            return if let Some(target) = self.pending_brush_export.take() {
                self.request(HostRequestKind::BrushLibrary { request: BrushLibraryHostRequest::Export { target } })?;
                Ok(crate::regions::HOST)
            } else { Ok(0) };
        }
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
            self.reconcile_library_session_after_mutation(None, None);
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
            let history_set = receipt.target_brush
                .or(applied_values)
                .and_then(|id| ResolvedLibrary::of(&self.tools).set_of(id))
                .or(receipt.target_set);
            if let Some(session) = self.brush_settings.as_mut() {
                session.curve_drag = None;
                session.curve_epoch = session.curve_epoch.wrapping_add(1);
                session.naming = false;
                session.renaming_set = None;
                session.highlight_brush = receipt.target_brush;
                session.highlight_set = history_set;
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
                    let erasing = self.is_erasing();
                    if erasing && !self.tools.can_erase(preset) {
                        let fallback = self.tools.fallback_brush_for(preset, self.state.brush.tool, true);
                        self.select_brush_preserving_recent(fallback, true)?;
                    } else {
                        self.activate_brush_keeping_memory(preset, erasing)?;
                        self.on_live_brush_values_step(values_delta.as_ref());
                    }
                } else {
                    self.refresh_tools();
                }
                self.reconcile_library_session_after_mutation(None, history_set);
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
                self.reconcile_library_session_after_mutation(None, history_set);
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
        let mut extra_regions = 0u32;
        match receipt.effect {
            BrushOpEffect::CreatedSet(tool, key) => {
                if let Some(s) = self.brush_settings.as_mut() {
                    s.browsing_tool = tool;
                    s.source = LibrarySource::Set { set: key };
                    s.search_return_source = None;
                    s.renaming_set = Some(key);
                }
                self.sync_active_brush_tool_after_library_change()?;
            }
            BrushOpEffect::RenamedSet(set) => {
                if let Some(s) = self.brush_settings.as_mut() && s.renaming_set == Some(set) { s.renaming_set = None; }
                self.sync_active_brush_tool_after_library_change()?;
            }
            BrushOpEffect::Highlighted => {
                if let Some(s) = self.brush_settings.as_mut() {
                    s.library_sheet = None;
                    if receipt.target_brush.is_some() { s.highlight_brush = receipt.target_brush; }
                    if receipt.target_set.is_some() { s.highlight_set = receipt.target_set; }
                }
                self.reconcile_library_session_after_mutation(None, receipt.target_set);
                self.sync_active_brush_tool_after_library_change()?;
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
                    if let Some(s) = self.brush_settings.as_mut() {
                        s.page = LibraryPage::Brush;
                        s.naming = true;
                    }
                } else {
                    let fallback = self.tools.fallback_brush_for(copy, self.state.brush.tool, erasing);
                    self.select_brush_preserving_recent(fallback, erasing)?;
                    self.reconcile_library_session_after_mutation(None, None);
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
                self.reconcile_library_session_after_mutation(source_tool, None);
                delete_notice = Some(notice);
            }
            BrushOpEffect::Imported { first_brush, first_set, notice, .. } => {
                if let Some(set) = first_set {
                    extra_regions |= self.reveal_library_target(set, first_brush);
                }
                self.sync_active_brush_tool_after_library_change()?;
                import_notice = Some((notice, first_brush));
            }
            BrushOpEffect::None | BrushOpEffect::History { .. } | BrushOpEffect::EnsuredUids { .. } | BrushOpEffect::RestoredBackup { .. } => {
                if let Some(s) = self.brush_settings.as_mut() { s.library_sheet = None; }
                self.reconcile_library_session_after_mutation(None, None);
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
        Ok(crate::regions::BRUSH | crate::regions::COMMANDS | crate::regions::HOST | extra_regions)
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

    pub(super) fn reveal_library_target(&mut self, set: SetKey, brush: Option<u32>) -> u32 {
        let resolved = ResolvedLibrary::of(&self.tools);
        if !resolved.has_set(set) { return 0; }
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
        s.renaming_set = None;
        s.library_sheet = None;
        s.highlight_brush = brush;
        s.highlight_set = Some(set);
        s.focused = true;
        s.undo_focus = true;
        extra | crate::regions::BRUSH | crate::regions::COMMANDS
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
            self.brush_settings = None;
            self.state.brush_settings = None;
            extra |= self.invalidate_controls(control_offers::SurfaceMask::BRUSH_SETTINGS);
            self.refresh_commands();
            extra |= crate::regions::BRUSH | crate::regions::COMMANDS;
        }
        extra
    }

    pub(super) fn brush_library_action(&mut self, action: BrushLibraryAction) -> GateResult<UiChange> {
        let mut extra_regions = 0;
        let touches_panel = !matches!(
            action,
            BrushLibraryAction::RequestImport | BrushLibraryAction::RequestExport { .. }
        );
        let session_family = self.brush_settings.as_ref().and_then(|s| s.family);
        let scoped_op = match &action {
            BrushLibraryAction::ReorderSet { set, to_index } => {
                let (family, tool) = match self.brush_settings.as_ref() {
                    Some(s) => (s.family, Some(s.browsing_tool)),
                    None => (None, Some(self.state.shown_tool())),
                };
                Some(BrushLibraryOp::ReorderSet { set: *set, to_index: *to_index, family, tool })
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
                Some(BrushLibraryOp::MoveBrushes { ids: ids.to_vec(), destination: *destination, index })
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
        if let Some(op) = scoped_op {
            extra_regions |= self.run_brush_library_op(op)?;
        } else {
            match action.into_op() {
                Ok(op) => { extra_regions |= self.run_brush_library_op(op)?; }
                Err(action) => match action {
                    BrushLibraryAction::OpenLibrary => {
                        let (tool, set) = self.brush_location(self.state.brush.preset);
                        let family = self.state.library_faces.brush_family(self.state.brush.preset, self.state.brush.tool);
                        if self.state.customization.drawer.as_ref().is_some_and(crate::ContentDrawer::is_picker) {
                            self.state.customization.drawer = None;
                            extra_regions |= crate::regions::CUSTOMIZATION | crate::regions::LAYOUT;
                        }
                        let s = self.brush_settings.get_or_insert_with(BrushSettingsSession::default);
                        s.anchored = false;
                        s.picker = None;
                        (s.page, s.browsing_tool, s.family, s.source, s.focused, s.undo_focus) =
                            (LibraryPage::Library, tool, family, LibrarySource::Set { set }, true, true);
                        (s.naming, s.renaming_set, s.search_return_source, s.highlight_brush, s.highlight_set) = (false, None, None, None, None);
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
                        (s.page, s.focused, s.undo_focus, s.naming, s.renaming_set, s.highlight_brush, s.highlight_set) =
                            (LibraryPage::Brush, true, true, false, None, None, None);
                        self.brush_history.seed(id, &self.tools.values(id));
                        if !anchored && self.phone_layout().is_some() {
                            extra_regions |= self.close_phone_sheets_except(Some(crate::PhoneSheetKind::BrushSettings));
                        }
                        self.refresh_commands();
                        extra_regions |= crate::regions::COMMANDS;
                    }
                    BrushLibraryAction::BackToLibrary => {
                        self.cancel_active_live_slider();
                        self.cancel_active_live_curve();
                        let (active_tool, active_set) = self.brush_location(self.state.brush.preset);
                        let resolved = &self.state.library_faces.resolved;
                        let s = self.brush_settings.as_mut().ok_or("Brushes is closed")?;
                        (s.page, s.naming, s.renaming_set, s.curve_drag) = (LibraryPage::Library, false, None, None);
                        if let LibrarySource::Set { set } = s.source && !resolved.has_set(set) {
                            (s.browsing_tool, s.source, s.search_return_source) = (active_tool, LibrarySource::Set { set: active_set }, None);
                        }
                    }
                    BrushLibraryAction::SelectSet { set } => {
                        let resolved = &self.state.library_faces.resolved;
                        let tool = resolved.primary_tool_of_set(set).ok_or("Unknown brush set")?;
                        let s = self.brush_settings.as_mut().ok_or("Brushes is closed")?;
                        if s.family.is_some_and(|f| !resolved.set_in_family(set, f)) {
                            return Err("Unknown brush set".into());
                        }
                        let browsing_tool = browsing_tool_for(s.family, tool);
                        (s.browsing_tool, s.source, s.search_return_source, s.renaming_set, s.highlight_brush, s.highlight_set) =
                            (browsing_tool, LibrarySource::Set { set }, None, None, None, None);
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
                        (s.source, s.search_return_source, s.renaming_set, s.highlight_brush, s.highlight_set) =
                            (LibrarySource::Recent, None, None, None, None);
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
                            s.source = LibrarySource::Search { query };
                        }
                        s.renaming_set = None;
                    }
                    BrushLibraryAction::BeginRenameSet { set } => {
                        let SetKey::Own(id) = set else { return Err("Built-in brush sets keep their name".into()); };
                        if !self.tools.sets.contains_key(&id) { return Err("Unknown brush set".into()); }
                        let resolved = &self.state.library_faces.resolved;
                        let tool = resolved.primary_tool_of_set(set).ok_or("Unknown brush set")?;
                        let s = self.brush_settings.as_mut().ok_or("Brushes is closed")?;
                        s.browsing_tool = browsing_tool_for(s.family, tool);
                        s.source = LibrarySource::Set { set };
                        s.search_return_source = None;
                        s.highlight_brush = None;
                        s.highlight_set = None;
                        s.renaming_set = Some(set);
                    }
                    BrushLibraryAction::CancelRenameSet => if let Some(s) = self.brush_settings.as_mut() { s.renaming_set = None; },
                    BrushLibraryAction::ShowInLibrary { id } => {
                        if !self.tools.exists(id) { return Err("Unknown brush".into()); }
                        let (_, set) = self.brush_location(id);
                        extra_regions |= self.reveal_library_target(set, Some(id));
                        self.refresh_commands();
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
        }
        if touches_panel && let Some(s) = self.brush_settings.as_mut() {
            (s.focused, s.undo_focus) = (true, true);
        }
        self.refresh_brush_settings();
        Ok(self.changed(crate::regions::BRUSH | extra_regions, false))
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

    pub(super) fn reconcile_library_session_after_mutation(&mut self, fallback_tool: Option<Tool>, preferred_set: Option<SetKey>) {
        let resolved = ResolvedLibrary::of(&self.tools);
        let active_set = resolved.set_of(self.state.brush.preset).unwrap_or_else(|| SetKey::Builtin(tools::group(self.state.brush.base)));
        let active_tool = self.tools.tool_of(self.state.brush.preset).map(library_tool)
            .or(fallback_tool)
            .unwrap_or(Tool::Brush);
        if let Some(s) = self.brush_settings.as_mut() {
            let browsing_tool = browsing_tool_for(s.family, s.browsing_tool);
            let visible = |set: SetKey| match s.family {
                Some(family) => resolved.set_in_family(set, family),
                None => resolved.sets_of(browsing_tool).contains(&set),
            };
            if let LibrarySource::Set { set } = s.source && !visible(set) {
                if let Some(dest) = preferred_set.filter(|&dest| visible(dest)) {
                    s.source = LibrarySource::Set { set: dest };
                    s.search_return_source = None;
                } else if let Some(family) = s.family {
                    let next_set = resolved.first_set_of_family(family)
                        .or_else(|| resolved.sets_of_family(family).first().copied())
                        .unwrap_or_else(|| family.default_set());
                    (s.browsing_tool, s.source) = (family.default_tool(), LibrarySource::Set { set: next_set });
                } else {
                    let tool = fallback_tool.map(library_tool).unwrap_or(active_tool);
                    let next_set = resolved.first_set_of(tool).or_else(|| resolved.sets_of(tool).first().copied()).unwrap_or(active_set);
                    (s.browsing_tool, s.source) = (tool, LibrarySource::Set { set: next_set });
                }
            }
            if s.renaming_set.is_some_and(|set| !visible(set)) { s.renaming_set = None; }
            if let Some(sheet) = &mut s.library_sheet {
                match sheet {
                    BrushLibrarySheet::RestoreBackup { .. } => {}
                    BrushLibrarySheet::ExportAbr { target, .. } => {
                        let valid = match target {
                            BrushExportTarget::Brush { id } => self.tools.exists(*id),
                            BrushExportTarget::Set { set } => resolved.has_set(*set) && !resolved.brushes_of(*set).is_empty(),
                            BrushExportTarget::LibraryBackup => false,
                        };
                        if !valid { s.library_sheet = None; }
                    }
                }
            }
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
        self.reconcile_eraser_for_layout(None)?;
        let dropped = self.brush_history.revalidate(&self.tools, &self.state.localization);
        self.retire_brush_notice_unless(self.brush_history.latest_step_id().unwrap_or(0));
        self.reconcile_library_session_after_mutation(None, None);
        if dropped { self.raise_message_notice(MessageId::BRUSH_LIBRARY_CHANGED_IN_OTHER_WINDOW); }
        self.refresh_tools();
        self.refresh_brush_settings();
        self.refresh_commands();
        change.regions |= crate::regions::BRUSH | crate::regions::COMMANDS | crate::regions::HOST;
        Ok(change)
    }

    fn search_library_brushes(&self, query: &str, family: Option<BrushSetFamily>) -> Vec<u32> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() { return Vec::new(); }
        let resolved = &self.state.library_faces.resolved;
        let mut results = Vec::new();
        let sets: &[SetKey] = match family {
            Some(family) => resolved.sets_of_family(family),
            None => resolved.all_sets(),
        };
        for &set in sets {
            let set_hit = resolved.set_label(&self.tools, set, &self.state.localization).to_lowercase().contains(&needle);
            for id in resolved.brushes_of_in_family(set, family) {
                if set_hit || self.tools.label(id, &self.state.localization).unwrap_or_default().to_lowercase().contains(&needle) {
                    results.push(id);
                }
            }
        }
        results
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
        let row = self.state.library_faces.destinations.iter().find(|s| s.key == set).ok_or("Unknown brush set")?;
        Ok(build_set_context_menu(row, self.share_preferred(), &self.state.localization))
    }

    pub(super) fn build_brush_library_view(&self, session: &BrushSettingsSession) -> BrushLibraryView {
        let l = &self.state.localization;
        let resolved = &self.state.library_faces.resolved;
        let browsing_tool = browsing_tool_for(session.family, session.browsing_tool);
        let set_keys = match session.family {
            Some(family) => resolved.sets_of_family(family),
            None => resolved.sets_of(browsing_tool),
        };
        let fixed = usize::from(session.family == Some(BrushSetFamily::Eraser)).min(set_keys.len());
        let sets: Vec<LibrarySetRow> = set_keys.iter().enumerate().map(|(index, &key)| {
            let label = resolved.set_label(&self.tools, key, l);
            let row_tool = resolved.primary_tool_of_set(key).unwrap_or(browsing_tool);
            let tool_name = library_tool_label(row_tool, l);
            let mut args = fluent_bundle::FluentArgs::new();
            args.set("name", label.as_ref());
            args.set("tool", tool_name.as_ref());
            args.set("position", index + 1);
            args.set("total", set_keys.len());
            let accessible_name = l.format(MessageId::BRUSH_LIBRARY_A11Y_SET, &args);
            LibrarySetRow {
                key,
                tool: row_tool,
                label,
                icon: resolved.set_icon(&self.tools, key),
                count: resolved.brush_count_in_family(key, session.family),
                own: key.is_own(),
                selected: matches!(session.source, LibrarySource::Set { set } if set == key),
                highlighted: session.highlight_set == Some(key),
                movable: index >= fixed,
                steps: index.checked_sub(fixed).map_or_else(RowSteps::default, |index| RowSteps::at(index, set_keys.len() - fixed)),
                accessible_name,
                swipe_actions: BrushSwipePolicy::set_actions(key, resolved.brushes_of(key), l),
            }
        }).collect();
        let mut rows: Vec<LibrarySideRow> = (0..sets.len()).map(LibrarySideRow::Set).collect();
        rows.insert(fixed, LibrarySideRow::Recent);
        rows.push(LibrarySideRow::NewSet);

        let (set_title, brush_ids, show_location, search_query) = match &session.source {
            LibrarySource::Set { set } => (resolved.set_label(&self.tools, *set, l), resolved.brushes_of_in_family(*set, session.family), false, String::new()),
            LibrarySource::Recent => (l.text(MessageId::BRUSH_LIBRARY_RECENT), resolved.recent_brushes_in(&self.tools, session.family).into_iter().map(|(id, _)| id).collect(), true, String::new()),
            LibrarySource::Search { query } => (l.text(MessageId::BRUSH_LIBRARY_SEARCH), self.search_library_brushes(query, session.family), true, query.clone()),
        };
        let is_recent = matches!(session.source, LibrarySource::Recent);
        let share_preferred = self.share_preferred();
        let total = brush_ids.len();
        let brushes: Vec<LibraryBrushRow> = brush_ids.into_iter().enumerate().filter_map(|(index, id)| {
            let (label, set) = (self.tools.label(id, l)?, resolved.set_of(id));
            let tool = self.tools.tool_of(id).unwrap_or_else(|| tools::tool(self.tools.base_id(id)));
            let (set_name, tool_name) = (resolved.set_label(&self.tools, self.tools.effective_set(resolved, id)?, l), library_tool_label(tool, l));
            let own = self.tools.brushes.contains_key(&id);
            let pinned = self.tools.pins.contains(&id);
            let mut args = fluent_bundle::FluentArgs::new();
            args.set("name", label.as_ref());
            args.set("tool", tool_name.as_ref());
            args.set("set", set_name.as_ref());
            args.set("position", index + 1);
            args.set("total", total);
            let accessible_name = l.format(MessageId::BRUSH_LIBRARY_A11Y_BRUSH, &args);
            let swipe_actions = if is_recent {
                BrushSwipePolicy::recent_brush_actions(id, pinned, set.is_some(), l)
            } else {
                BrushSwipePolicy::brush_actions(id, own, share_preferred, l)
            };
            Some(LibraryBrushRow {
                id,
                set,
                tool,
                label,
                location: show_location.then(|| set_name.to_string()),
                icon: tools::icon(self.tools.base_id(id)),
                own,
                changed: self.tools.has_changes(id),
                pinned,
                active: id == self.state.brush.preset && match session.family {
                    Some(BrushSetFamily::Eraser) => self.is_erasing(),
                    Some(_) => !self.is_erasing(),
                    None => true,
                },
                highlighted: session.highlight_brush == Some(id),
                steps: if matches!(session.source, LibrarySource::Set { .. }) { RowSteps::at(index, total) } else { RowSteps::default() },
                source_file: self.tools.brushes.get(&id).and_then(|o| o.meta.as_ref()?.source_file.clone()),
                accessible_name,
                swipe_actions,
            })
        }).collect();
        let destinations = self.state.library_faces.destinations.clone();
        let sheet = session.library_sheet.as_ref().and_then(|s| self.build_library_sheet_view(s));
        let eyebrow = if session.anchored {
            session.family.map_or_else(|| l.text(MessageId::BRUSH_LIBRARY_TITLE), |f| f.title(l))
        } else {
            l.text(MessageId::BRUSH_LIBRARY_TITLE)
        };
        BrushLibraryView {
            eyebrow,
            tool: browsing_tool,
            tool_label: library_tool_label(browsing_tool, l),
            tool_icon: library_tool_icon(browsing_tool),
            family: session.family,
            anchored: session.anchored,
            source: session.source.clone(),
            rows,
            sets,
            set_title,
            set_count: brushes.len(),
            renaming_set: session.renaming_set,
            set_name_check: session.renaming_set.map(|s| resolved.set_name_check(&self.tools, Some(s), l)),
            brushes,
            search_query,
            share_preferred,
            destinations,
            sheet,
        }
    }
}
