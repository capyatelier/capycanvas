use super::*;
use crate::brush_library::{
    apply_library_set_tile, BrushLibraryAction, BrushLibraryOp, BrushLibraryReceipt,
    BrushLibraryView, BrushOpEffect, BrushSwipePolicy, LibraryBrushRow, LibraryPage, LibrarySetRow,
    LibrarySource, LibraryToolOption, PendingBrushOpKind, QueuedBrushInput, SetKey,
    WorkspaceTileOption, LIBRARY_TOOLS, library_tool, library_tool_icon, library_tool_label,
};
use crate::brush_settings::{self, BrushSettingsSession};

impl<R: CanvasRenderer> UiSession<R> {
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
            let res = match input {
                QueuedBrushInput::Action(action) => {
                    let was_read_only = std::mem::replace(&mut self.workspace_read_only, false);
                    let result = self.dispatch(action);
                    self.workspace_read_only = was_read_only;
                    result
                }
                QueuedBrushInput::TipImported { preset, asset } => self
                    .apply_imported_tip_to_brush(preset, asset)
                    .map(|()| {
                        self.refresh_brush_settings();
                        self.changed(crate::regions::BRUSH | crate::regions::SETTINGS | crate::regions::HOST, true)
                    })
                    .map_err(GateError::into_message),
                QueuedBrushInput::TextureImported { preset, asset } => self
                    .apply_imported_texture_to_brush(preset, asset)
                    .map(|()| {
                        self.refresh_brush_settings();
                        self.changed(crate::regions::BRUSH | crate::regions::SETTINGS | crate::regions::HOST, true)
                    })
                    .map_err(GateError::into_message),
                QueuedBrushInput::CommitSpring => self.commit_spring_memory().map_err(GateError::into_message),
                QueuedBrushInput::ResetBrushes => self.reset_brushes(),
                QueuedBrushInput::RememberToolSlots => self
                    .remember_tool_slots()
                    .map(|()| self.changed(crate::regions::BRUSH | crate::regions::COMMANDS, false))
                    .map_err(GateError::into_message),
                QueuedBrushInput::CancelWorkspaceGesture => self
                    .cancel_workspace_gesture_on_blur()
                    .map_err(GateError::into_message),
            };
            match res {
                Ok(change) => combined = combined.merged(change),
                Err(error) => { self.notify(error); combined = combined.merged(self.changed(crate::regions::BRUSH, false)); }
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
            self.select_brush_preserving_recent(fallback).map_err(GateError::into_message)?;
        } else if active_after == active_before {
            let brush_after = self.tools.brush_in(active_after, self.engine.document().composition().color.space).ok();
            let tool_after = self.tools.tool_of(active_after);
            if brush_after != brush_before || tool_after.is_some_and(|t| t != active_tool_before) {
                self.activate_brush_keeping_memory(active_after)?;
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
        if let Some(step_id) = history_step {
            self.brush_history.reject_step(step_id, &self.tools, &self.state.localization);
            self.retire_brush_notice_unless(self.brush_history.latest_step_id().unwrap_or(0));
            self.refresh_brush_settings();
            self.refresh_commands();
        }
        let change = self.changed(crate::regions::BRUSH | crate::regions::COMMANDS, false);
        change.merged(self.drain_queued_brush_actions())
    }

    fn notify_library_tile_result(&mut self, set_name: &str, added: bool, revision: String) {
        let msg_id = if added {
            MessageId::BRUSH_LIBRARY_NOTICE_ADDED_TILE
        } else {
            MessageId::BRUSH_LIBRARY_NOTICE_REMOVED_TILE
        };
        let mut args = fluent_bundle::FluentArgs::new();
        args.set("name", set_name);
        let text = self.state.localization.format(msg_id, &args);
        self.notify_workspace_tile_change(text, revision);
    }

    pub fn apply_accepted_library_tile(
        &mut self,
        head: Option<LayoutHead>,
        set_name: &str,
        added: bool,
    ) -> (UiChange, Option<u64>) {
        let mut regions = 0;
        let revision = self.sync_accept_library_tile(head);
        let installed = revision.is_some();
        if let Some(revision) = revision {
            self.notify_library_tile_result(set_name, added, revision);
            self.refresh_tools();
            self.refresh_brush_settings();
            self.refresh_commands();
            regions |= crate::regions::LAYOUT | crate::regions::CUSTOMIZATION | crate::regions::BRUSH | crate::regions::COMMANDS | crate::regions::HOST;
        }
        let head_gen = installed.then(|| self.workspace_layout_generation()).flatten();
        let change = self.changed(regions, false);
        (change.merged(self.drain_queued_brush_actions()), head_gen)
    }

    pub(super) fn publish_brush_op(&mut self, receipt: BrushLibraryReceipt) -> GateResult<u32> {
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
            let (before_active, fallback_active) = if let Some(c) = committed {
                let mut settings_changed = false;
                for (id, bm) in c.restore_bookmarks {
                    self.state.settings.slider_bookmarks.insert(id.to_string(), bm);
                    settings_changed = true;
                }
                for id in c.forget_bookmarks {
                    settings_changed |= self.state.settings.slider_bookmarks.remove(&id.to_string()).is_some();
                }
                if settings_changed { self.request_settings_save()?; }
                (c.before_active, c.fallback_active)
            } else { (None, None) };

            if let Some(preset) = applied_values {
                if preset == self.state.brush.preset { self.activate_brush_keeping_memory(preset)?; }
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
                if let Some(s) = self.brush_settings.as_mut() { s.selected_brushes.clear(); }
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
                self.reconcile_library_session_after_mutation(source_tool);
                delete_notice = Some(notice);
            }
            BrushOpEffect::None | BrushOpEffect::History { .. } => {
                self.sync_active_brush_tool_after_library_change()?;
            }
        }
        let step_id = self.brush_history.record_patch(
            receipt.label, receipt.target_brush, receipt.target_set, receipt.patch,
            deleted_bookmarks, receipt.slot_changes, before_active, fallback_active, &self.tools,
        );
        self.retire_brush_notice_unless(step_id);
        if let Some(text) = delete_notice { self.notify_brush_window_undo(text, step_id); }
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

    fn set_library_tile(&mut self, set: SetKey, add: bool) -> GateResult<u32> {
        if self.managed_workspace.is_some() {
            self.request_pending_brush_op(
                PendingBrushOpKind::Tile,
                WorkspaceCommand::SetLibraryTile { set, add },
            )?;
            return Ok(crate::regions::HOST);
        }
        let exists = self.state.library_faces.resolved.tool_of_set(set).is_some();
        let before = self.state.workspace.snapshot();
        let changed = self.try_mutate_session(|m| {
            if !apply_library_set_tile(&mut m.workspace.layout, set, add, exists)? {
                return Ok(false);
            }
            m.workspace_history.record(before, m.workspace);
            Ok(true)
        })?;
        if !changed { return Ok(0); }
        let set_name = self.state.library_faces.resolved.set_label(&self.tools, set, &self.state.localization).to_string();
        let workspace = self.state.workspace.snapshot();
        let revision = self.capture_workspace_history(&workspace).head.current.id.clone();
        self.notify_library_tile_result(&set_name, add, revision);
        self.refresh_commands();
        Ok(crate::regions::LAYOUT | crate::regions::CUSTOMIZATION | crate::regions::COMMANDS | crate::regions::HOST)
    }

    pub(super) fn brush_library_action(&mut self, action: BrushLibraryAction) -> GateResult<UiChange> {
        let mut extra_regions = 0;
        let touches_panel = !matches!(action, BrushLibraryAction::AddSetTile { .. } | BrushLibraryAction::RemoveSetTile { .. });
        match action.into_op() {
            Ok(op) => { extra_regions |= self.run_brush_library_op(op)?; }
            Err(action) => match action {
                BrushLibraryAction::OpenLibrary => {
                    let (tool, set) = self.brush_location(self.state.brush.preset);
                    let s = self.brush_settings.get_or_insert_with(BrushSettingsSession::default);
                    (s.page, s.browsing_tool, s.source, s.focused, s.undo_focus) = (LibraryPage::Library, tool, LibrarySource::Set { tool, set }, true, true);
                    (s.naming, s.renaming_set, s.highlight_brush, s.highlight_set) = (false, None, None, None);
                    if self.phone_layout().is_some() && self.state.customization.drawer.take().is_some() {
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
                    if !was_open { (s.browsing_tool, s.source) = (tool, LibrarySource::Set { tool, set }); }
                    (s.page, s.focused, s.undo_focus, s.naming, s.renaming_set, s.highlight_brush, s.highlight_set) = (LibraryPage::Brush, true, true, false, None, None, None);
                    self.brush_history.seed(id, &self.tools.values(id));
                    if self.phone_layout().is_some() && self.state.customization.drawer.take().is_some() {
                        extra_regions |= crate::regions::CUSTOMIZATION | crate::regions::LAYOUT;
                    }
                    self.refresh_commands();
                    extra_regions |= crate::regions::COMMANDS;
                }
                BrushLibraryAction::BackToLibrary => {
                    let (active_tool, active_set) = self.brush_location(self.state.brush.preset);
                    let resolved = &self.state.library_faces.resolved;
                    let s = self.brush_settings.as_mut().ok_or("Brush Library is closed")?;
                    (s.page, s.naming, s.renaming_set, s.curve_drag) = (LibraryPage::Library, false, None, None);
                    if let LibrarySource::Set { set, .. } = s.source && resolved.tool_of_set(set).is_none() {
                        (s.browsing_tool, s.source) = (active_tool, LibrarySource::Set { tool: active_tool, set: active_set });
                    }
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
                        let tool = library_tool(s.browsing_tool);
                        let set = resolved.visible_sets_of(tool, s.show_hidden).into_iter().next()
                            .or_else(|| resolved.sets_of(tool).first().copied()).unwrap_or(SetKey::Builtin(ToolGroup::Pen));
                        LibrarySource::Set { tool, set }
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
                BrushLibraryAction::AddSetTile { set } => { extra_regions |= self.set_library_tile(set, true)?; }
                BrushLibraryAction::RemoveSetTile { set } => { extra_regions |= self.set_library_tile(set, false)?; }
                _ => {}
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
                let tool = fallback_tool.map(library_tool).unwrap_or(active_tool);
                let next_set = resolved.first_visible_set_of(tool).or_else(|| resolved.sets_of(tool).first().copied()).unwrap_or(active_set);
                (s.browsing_tool, s.source) = (tool, LibrarySource::Set { tool, set: next_set });
            }
            if s.renaming_set.is_some_and(|set| resolved.tool_of_set(set).is_none()) { s.renaming_set = None; }
            s.selected_brushes.retain(|id| self.tools.exists(*id));
            if s.page == LibraryPage::Brush && !self.tools.exists(self.state.brush.preset) { s.page = LibraryPage::Library; }
        }
    }

    pub(super) fn apply_brush_window_step(&mut self, redo: bool) -> GateResult<u32> {
        self.check_session_gate()?;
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
            LibrarySource::Recent => resolved.recent_brushes(&self.tools).into_iter().map(|(id, _)| id).collect(),
            LibrarySource::Search { query } => self.search_library_brushes(query, s.show_hidden),
        }
    }

    fn search_library_brushes(&self, query: &str, include_hidden: bool) -> Vec<u32> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() { return Vec::new(); }
        let resolved = &self.state.library_faces.resolved;
        let mut results = Vec::new();
        for tool in LIBRARY_TOOLS {
            for &set in resolved.sets_of(tool) {
                if !include_hidden && resolved.is_set_hidden(set) { continue; }
                let set_hit = resolved.set_label(&self.tools, set, &self.state.localization).to_lowercase().contains(&needle);
                for &id in resolved.brushes_of(set) {
                    if !include_hidden && resolved.is_brush_directly_hidden(id) { continue; }
                    if set_hit || self.tools.label(id, &self.state.localization).unwrap_or_default().to_lowercase().contains(&needle) {
                        results.push(id);
                    }
                }
            }
        }
        results
    }

    pub fn workspace_tile_options(&self, set: SetKey, workspaces: &[(String, String, bool, &DockLayout)]) -> Vec<WorkspaceTileOption> {
        let Some(tool) = self.state.library_faces.resolved.tool_of_set(set) else { return Vec::new(); };
        let l = &self.state.localization;
        let tool_name = library_tool_label(tool, l);
        let control = ToolbarControl::BrushSet { set };
        workspaces.iter().map(|(id, ws_name, current, layout)| {
            let has_tool = layout.panels.iter().flat_map(|p| p.tiles()).any(|t| match t.control {
                ToolbarControl::Command { command } => command.paint_tool().map(library_tool) == Some(tool),
                ToolbarControl::ToolSlot { slot } => slot.variants().iter().any(|v| v.command().paint_tool().map(library_tool) == Some(tool)),
                _ => false,
            });
            let has_tile = layout.panels.iter().flat_map(|p| p.tiles()).any(|t| t.control == control && t.library_added);
            let mut args = fluent_bundle::FluentArgs::new();
            args.set("workspace", ws_name.as_str());
            args.set("tool", tool_name.as_ref());
            let (msg, enabled, added, action) = if has_tile && *current {
                (MessageId::BRUSH_LIBRARY_REMOVE_FROM_WORKSPACE, true, true, Some(UiAction::BrushLibrary { action: BrushLibraryAction::RemoveSetTile { set } }))
            } else if has_tool {
                (MessageId::BRUSH_LIBRARY_ALREADY_IN_WORKSPACE, false, has_tile, None)
            } else if *current {
                (MessageId::BRUSH_LIBRARY_ADD_TO_WORKSPACE, true, false, Some(UiAction::BrushLibrary { action: BrushLibraryAction::AddSetTile { set } }))
            } else {
                (MessageId::BRUSH_LIBRARY_OPEN_WORKSPACE_TO_ADD, false, has_tile, None)
            };
            WorkspaceTileOption { workspace_id: id.clone(), label: l.format(msg, &args), enabled, added, current: *current, action }
        }).collect()
    }

    pub(super) fn build_brush_library_view(&self, session: &BrushSettingsSession) -> BrushLibraryView {
        let l = &self.state.localization;
        let resolved = &self.state.library_faces.resolved;
        let browsing_tool = library_tool(session.browsing_tool);
        let tools_list = LIBRARY_TOOLS.into_iter().map(|tool| LibraryToolOption {
            tool, label: library_tool_label(tool, l), icon: library_tool_icon(tool),
            kind: crate::brush_library::BrushKind::of_tool(tool), selected: tool == browsing_tool, workspaces: Vec::new(),
        }).collect();
        let set_keys = resolved.visible_sets_of(browsing_tool, session.show_hidden);
        let tool_name = library_tool_label(browsing_tool, l);
        let sets: Vec<LibrarySetRow> = set_keys.iter().enumerate().map(|(index, &key)| {
            let label = resolved.set_label(&self.tools, key, l);
            let hidden = resolved.is_set_hidden(key);
            let has_tile = self.state.workspace.layout.panels.iter().flat_map(|p| p.tiles())
                .any(|t| t.control == ToolbarControl::BrushSet { set: key } && t.library_added);
            let mut args = fluent_bundle::FluentArgs::new();
            args.set("name", label.as_ref());
            args.set("tool", tool_name.as_ref());
            args.set("position", index + 1);
            args.set("total", set_keys.len());
            let accessible_name = l.format(MessageId::BRUSH_LIBRARY_A11Y_SET, &args);
            LibrarySetRow {
                key, tool: browsing_tool, label, icon: resolved.set_icon(&self.tools, key),
                count: resolved.visible_brushes_of(key, session.show_hidden).len(), own: key.is_own(), hidden,
                selected: matches!(session.source, LibrarySource::Set { set, .. } if set == key),
                highlighted: session.highlight_set == Some(key), has_tile,
                accessible_name,
                swipe_actions: BrushSwipePolicy::set_actions(key, hidden, l),
            }
        }).collect();

        let (set_title, set_own, brush_ids, show_location, search_query) = match &session.source {
            LibrarySource::Set { set, .. } => (resolved.set_label(&self.tools, *set, l), set.is_own(), resolved.visible_brushes_of(*set, session.show_hidden), false, String::new()),
            LibrarySource::Recent => (l.text(MessageId::BRUSH_LIBRARY_RECENT), false, resolved.recent_brushes(&self.tools).into_iter().map(|(id, _)| id).collect(), true, String::new()),
            LibrarySource::Search { query } => (l.text(MessageId::BRUSH_LIBRARY_SEARCH), false, self.search_library_brushes(query, session.show_hidden), true, query.clone()),
        };
        let total = brush_ids.len();
        let brushes: Vec<LibraryBrushRow> = brush_ids.into_iter().enumerate().filter_map(|(index, id)| {
            let (label, set) = (self.tools.label(id, l)?, resolved.set_of(id)?);
            let tool = resolved.tool_of_set(set)?;
            let (set_name, tool_name) = (resolved.set_label(&self.tools, set, l), library_tool_label(tool, l));
            let (own, hidden) = (self.tools.brushes.contains_key(&id), resolved.is_brush_hidden(id));
            let mut args = fluent_bundle::FluentArgs::new();
            args.set("name", label.as_ref());
            args.set("tool", tool_name.as_ref());
            args.set("set", set_name.as_ref());
            args.set("position", index + 1);
            args.set("total", total);
            let accessible_name = l.format(MessageId::BRUSH_LIBRARY_A11Y_BRUSH, &args);
            Some(LibraryBrushRow {
                id, set, tool, label, location: show_location.then(|| format!("{tool_name} · {set_name}")),
                icon: tools::icon(self.tools.base_id(id)), own, hidden, changed: self.tools.has_changes(id),
                pinned: self.tools.pins.contains(&id), active: id == self.state.brush.preset,
                selected: session.selected_brushes.contains(&id), highlighted: session.highlight_brush == Some(id),
                source_file: self.tools.brushes.get(&id).and_then(|o| o.meta.as_ref()?.source_file.clone()),
                accessible_name,
                swipe_actions: BrushSwipePolicy::brush_actions(id, own, hidden, l),
            })
        }).collect();

        BrushLibraryView {
            eyebrow: l.text(MessageId::BRUSH_LIBRARY_TITLE), tool: browsing_tool,
            tool_label: library_tool_label(browsing_tool, l), tool_icon: library_tool_icon(browsing_tool),
            tools: tools_list, source: session.source.clone(), sets, set_title, set_count: brushes.len(), set_own,
            renaming_set: session.renaming_set,
            set_name_check: session.renaming_set.and_then(|s| Some(resolved.set_name_check(&self.tools, Some(s), resolved.tool_of_set(s)?, l))),
            brushes, search_query, preview_size: self.tools.preview_size, show_hidden: session.show_hidden,
            select_mode: session.select_mode, selected_ids: session.selected_brushes.iter().copied().collect(),
            can_undo: self.brush_history.can(false), can_redo: self.brush_history.can(true),
            undo_tooltip: brush_settings::undo_step_tooltip(&self.brush_history, false, l),
            redo_tooltip: brush_settings::undo_step_tooltip(&self.brush_history, true, l),
            active_brush_hidden: resolved.is_brush_hidden(self.state.brush.preset),
        }
    }
}
