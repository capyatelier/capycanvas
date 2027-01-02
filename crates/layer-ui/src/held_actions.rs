use super::*;
use crate::interaction::Restore;

pub(super) const ERASER_END: &str = "pen.eraser";
pub(super) const FINGER_TOOL: &str = "finger.tool";

fn hold_token(chord: &KeyChord) -> String {
    let mut token = String::new();
    for (on, part) in [(chord.command, "primary+"), (chord.shift, "shift+"), (chord.alt, "alt+")] {
        if on {
            token.push_str(part);
        }
    }
    token + &chord.key
}

pub(super) fn selects_tool(action: &UiAction) -> bool {
    match action.unscoped() {
        UiAction::Invoke { command } => CommandId::TOOLS.contains(command),
        UiAction::Layer {
            action: LayerAction::Tool { .. },
        }
        | UiAction::SelectBrush { .. }
        | UiAction::SelectEraserBrush { .. }
        | UiAction::SelectToolGroup { .. }
        | UiAction::SelectBrushSet { .. }
        | UiAction::SelectLibrarySet { .. }
        | UiAction::CycleTool { .. } => true,
        _ => false,
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn temporary_tool(&self) -> bool {
        self.interaction.applying_hold || self.interaction.hold_base.is_some() || self.interaction.spring.is_some()
            || self.finger.object_applying
            || self.interaction.restores.iter().any(|restore| matches!(restore, Restore::Tool(..)))
    }
    pub(super) fn settled_toggle(&self, command: CommandId, live: bool) -> bool {
        let held = &self.interaction;
        held.restores.iter().chain(held.momentary.iter().map(|(_, restore)| restore)).chain(held.spring.iter().map(|spring| &spring.restore))
            .find_map(|restore| match restore {
                Restore::Toggle(toggled, selected) if *toggled == command => Some(*selected),
                _ => None,
            })
            .unwrap_or(live)
    }

    pub(super) fn press_hold(&mut self, token: String, action: UiAction) {
        self.interaction.holds.retain(|(t, _)| *t != token);
        self.interaction.holds.push((token, action));
    }

    pub(super) fn dispatch_shortcut(&mut self, action: UiAction, close_quick_menu: bool) -> Result<UiChange, String> {
        let prev = std::mem::replace(&mut self.quick_menu.shortcut_dispatch, true);
        let result = self.dispatch(action);
        self.quick_menu.shortcut_dispatch = prev;
        let mut change = result?;
        if close_quick_menu {
            change = change.merged(self.close_quick_menu_for_canvas_input()?);
        }
        Ok(change)
    }

    pub(super) fn press_momentary(&mut self, token: String, action: UiAction) -> Result<UiChange, String> {
        let disabled = matches!(action, UiAction::Invoke { command } if !self.command(command).enabled);
        if disabled || self.interaction.momentary.iter().any(|(t, _)| *t == token) {
            return Ok(UiChange::default());
        }
        let restore = match action {
            UiAction::Invoke { command } => Restore::Toggle(command, self.command(command).selected),
            _ => Restore::Slot(self.state.colors.slot),
        };
        let change = self.dispatch_shortcut(action, true)?;
        self.interaction.momentary.push((token, restore));
        Ok(change)
    }

    pub(super) fn release_hold(&mut self, token: &str) -> bool {
        let count = self.interaction.holds.len() + self.interaction.momentary.len();
        self.interaction.holds.retain(|(t, _)| t != token);
        let (released, kept) = std::mem::take(&mut self.interaction.momentary).into_iter().partition(|(t, _)| t == token);
        self.interaction.momentary = kept;
        self.interaction.restores.extend(released.into_iter().map(|(_, restore): (String, Restore)| restore));
        count != self.interaction.holds.len() + self.interaction.momentary.len()
    }

    /// What pressing this key's action replaces, so holding it can return.
    pub(super) fn spring_restore(&self, action: &UiAction) -> Option<Restore> {
        if self.interaction.spring.is_some() || self.interaction.hold_base.is_some() {
            return None;
        }
        match action {
            UiAction::Invoke { command } if crate::shortcuts::MOMENTARY_COMMANDS.contains(command) => {
                Some(Restore::Toggle(*command, self.command(*command).selected))
            }
            UiAction::Color { action: ColorAction::ToggleTransparent } => Some(Restore::Slot(self.state.colors.slot)),
            action if selects_tool(action) => Some(Restore::Tool(self.current_tool_choice())),
            _ => None,
        }
    }

    pub(super) fn dispatch_spring(&mut self, key: String, action: UiAction, repeat: bool) -> Result<UiChange, String> {
        if repeat
            && let UiAction::Invoke { command: cmd @ (CommandId::Undo | CommandId::Redo) } = action
            && self.local_transform_history(cmd == CommandId::Redo) == Some(super::transform_steps::LocalStepHistory::Disabled)
        {
            return Ok(UiChange::default());
        }
        if let UiAction::Invoke { command: command @ (CommandId::Undo | CommandId::Redo) } = action {
            let redo = command == CommandId::Redo;
            let library = self.library_step(redo).is_some();
            let waits = !self.deferred_edits.is_empty() && self.brush_history.meets_drawing(redo, self.state.document_file.drawing);
            if repeat && (waits || library != self.interaction.undoing_library) { return Ok(UiChange::default()); }
            self.interaction.undoing_library = library;
        }
        if let UiAction::Invoke { command } = action
            && let Some(mode) = navigation::command_mode(command)
        {
            if repeat {
                return Ok(UiChange::default());
            }
            let change = self.close_quick_menu_for_canvas_input()?;
            self.interaction.navigation = Some((key, mode));
            self.interaction.navigation_tap = true;
            return Ok(change);
        }
        let closes = crate::quick_menus::action_closes_quick_menu(&action);
        if repeat && self.quick_menu_is_open() && closes {
            return Ok(UiChange::default());
        }
        let restore = (!repeat).then(|| self.spring_restore(&action)).flatten();
        let started = restore.is_some();
        if let Some(restore) = restore {
            self.interaction.spring = Some(crate::interaction::Spring { key, restore, used: false });
        }
        match self.dispatch_shortcut(action, !repeat && closes) {
            Ok(change) => Ok(change),
            Err(error) => {
                if started { self.interaction.spring = None; }
                self.notify(error);
                Ok(self.changed(0, false))
            }
        }
    }

    pub(super) fn commit_spring_memory(&mut self) -> GateResult<UiChange> {
        let preset = self.state.brush.preset;
        let erasing = self.is_erasing();
        let is_paint = self.layer_interaction.tool == LayerCanvasTool::Paint;
        let brush_changed = if is_paint {
            self.mutate_session(|m| if erasing { m.tools.remember_eraser(preset) } else { m.tools.remember(preset) })?
        } else {
            false
        };
        let memory = self.state.tool_slots.snapshot();
        self.remember_tool_slots()?;
        Ok(if brush_changed || self.state.tool_slots != memory {
            self.changed(regions::BRUSH | regions::COMMANDS, false)
        } else {
            self.changed(0, false)
        })
    }

    pub(super) fn release_spring(&mut self, key: &str) -> UiChange {
        if !self.interaction.spring.as_ref().is_some_and(|s| s.key == key) { return UiChange::default(); }
        let spring = self.interaction.spring.take().unwrap();
        if spring.used {
            self.interaction.restores.push(spring.restore);
            return UiChange::default();
        }
        if matches!(spring.restore, Restore::Tool(..)) { self.explain_chosen_tool(); }
        match self.commit_spring_memory() {
            Ok(change) => change,
            Err(GateError::Deferred) => {
                self.queue_brush_input_if_pending(crate::brush_library::QueuedBrushInput::CommitSpring);
                UiChange::default()
            }
            Err(GateError::Failed(_)) => UiChange::default(),
        }
    }

    pub(super) fn apply_modifiers(&mut self, next: Modifiers) -> Result<UiChange, String> {
        let previous = self.interaction.modifiers;
        if next == previous { return Ok(UiChange::default()); }
        let mut before = Vec::new();
        self.append_layer_overlay(&mut before);
        let before_cursor = self.canvas_system_cursor();
        self.interaction.modifiers = next;
        let mut change = self.refresh_selection_modifiers(previous);
        let drag = self.update_ruler_preview() || self.update_transform_drag()? || self.update_crop_drag();
        let mut after = Vec::new();
        self.append_layer_overlay(&mut after);
        if drag || after != before || self.canvas_system_cursor() != before_cursor {
            change = change.merged(self.changed(regions::DOCUMENT | regions::BRUSH, true));
        }
        Ok(change)
    }

    pub(super) fn release_keys(&mut self) -> Result<UiChange, String> {
        let had_straight_line = self.navigation_mode() == Some(NavigationMode::StraightLine);
        if self.interaction.navigation.as_ref().is_some_and(|(key, _)| self.interaction.pressed.contains(key)) {
            self.interaction.navigation = None;
        }
        self.interaction.navigation_tap = false;
        self.interaction.keys.clear();
        self.interaction.pressed.clear();
        self.interaction.capture_suppressed.retain(|k| k.starts_with("pen.button."));
        self.interaction.secondary_pointer = None;
        let mut change = self.apply_modifiers(Modifiers::default())?;
        let (mod_change, _) = self.sync_modifier_keys(false)?;
        change = change.merged(mod_change);
        if had_straight_line {
            change = change.merged(self.changed(0, true));
        }
        if let Some(key) = self.interaction.spring.as_ref().map(|spring| spring.key.clone()) {
            change = change.merged(self.release_spring(&key));
        }
        let closed = self.release_held_quick_menu(|src| matches!(src, HeldQuickMenuOpener::Key(_)))?;
        if closed != 0 {
            change = change.merged(self.changed(closed, false));
        }
        if self.finish_transform_nudge(true)? {
            change = change.merged(self.changed(regions::BRUSH | regions::DOCUMENT | regions::COMMANDS, true));
        }
        if self.objects.placing() && self.objects.nudging() && self.finish_object_gesture(true)? {
            change = change.merged(self.changed(regions::BRUSH | regions::DOCUMENT | regions::COMMANDS, true));
        }
        Ok(change)
    }

    pub(super) fn suppress_input(&mut self, token: &str) {
        if !self.interaction.capture_suppressed.iter().any(|k| k == token) {
            self.interaction.capture_suppressed.push(token.to_owned());
        }
    }

    pub(super) fn release_suppressed_input(&mut self, token: &str) -> bool {
        let before = self.interaction.capture_suppressed.len();
        self.interaction.capture_suppressed.retain(|k| k != token);
        self.interaction.capture_suppressed.len() != before
    }

    pub(super) fn input_suppressed(&self, token: &str) -> bool {
        self.interaction.capture_suppressed.iter().any(|k| k == token)
    }

    pub(super) fn clear_pen_button_suppression(&mut self) {
        self.interaction.capture_suppressed.retain(|k| !k.starts_with("pen.button."));
    }

    pub(super) fn capture_pressed_input(
        &mut self,
        token: Option<&str>,
        action: PreferenceAction,
    ) -> Result<UiChange, String> {
        if let Some(token) = token {
            self.suppress_input(token);
        }
        self.dispatch(UiAction::Preferences { action })
    }

    /// Put the modifier keys that are fully held into effect; more specific
    /// combinations replace the keys they contain.
    pub(super) fn in_modifier_hold(&self, name: &str) -> bool {
        self.interaction.modifier_holds.iter().any(|(token, _)| {
            token.split('+').any(|part| part == name || (part == "primary" && matches!(name, "control" | "meta")))
        })
    }

    pub(super) fn sync_modifier_keys(&mut self, allowed: bool) -> Result<(UiChange, bool), String> {
        let platform = self.state.platform;
        let category = self.binding_category();
        let pressed = &self.interaction.pressed;
        let parts = |chord: &KeyChord| {
            let mut parts = vec![chord.key.clone()];
            parts.extend(chord.command.then(|| if platform.apple() { "meta" } else { "control" }.to_string()));
            parts.extend(chord.shift.then(|| "shift".to_string()));
            parts.extend(chord.alt.then(|| "alt".to_string()));
            parts
        };
        let mut active: Vec<(Vec<String>, String, String)> = if allowed && !pressed.is_empty() {
            self.state
                .settings
                .hold_keys(platform)
                .into_iter()
                .filter_map(|hold| {
                    let target = hold.actions.get(&category)?.clone();
                    if crate::shortcuts::brush_size_drag(&target).is_some() && !self.can_drag_brush_size() { return None; }
                    if target == crate::shortcuts::PICK_LAYER && self.cropping() { return None; }
                    if target == crate::shortcuts::STRAIGHT_LINE && !self.can_draw_straight_line() { return None; }
                    let keys = parts(&hold.key);
                    if self.quick_menu_is_open() && keys.len() == 1 && keys[0] == "shift" { return None; }
                    keys.iter().all(|k| pressed.contains(k)).then(|| (keys, hold_token(&hold.key), target))
                })
                .collect()
        } else {
            Vec::new()
        };
        self.interaction.suppressed.retain(|token| {
            active.iter().any(|(_, t, _)| t == token) || pressed.contains(token)
        });
        active.retain(|(keys, token, _)| {
            !self.interaction.suppressed.contains(token)
                && !keys.iter().any(|k| {
                    self.interaction.suppressed.contains(k)
                        || self.interaction.capture_suppressed.contains(k)
                })
        });
        let snapshot = active.clone();
        active.retain(|(keys, _, _)| {
            !snapshot.iter().any(|(other, _, _)| other.len() > keys.len() && keys.iter().all(|k| other.contains(k)))
        });
        active.sort_by_key(|(keys, _, _)| keys.iter().filter_map(|k| pressed.iter().position(|p| p == k)).max());
        let desired: Vec<(String, String)> = active.into_iter().map(|(_, token, target)| (token, target)).collect();
        if desired == self.interaction.modifier_holds {
            return Ok((UiChange::default(), false));
        }
        let had_straight_line = self.interaction.navigation.as_ref().is_some_and(|(_, m)| *m == NavigationMode::StraightLine);
        let mut change = UiChange::default();
        for (token, target) in std::mem::take(&mut self.interaction.modifier_holds) {
            if !desired.contains(&(token.clone(), target)) {
                if self.interaction.navigation.as_ref().map(|(token, _)| token.as_str()) == Some(&token) {
                    self.interaction.navigation = None;
                }
                self.release_hold(&token);
            }
        }
        let definitions = crate::shortcuts::definitions(platform);
        for (token, target) in &desired {
            if self.interaction.holds.iter().any(|(t, _)| t == token)
                || self.interaction.momentary.iter().any(|(t, _)| t == token)
                || self.interaction.navigation.as_ref().map(|(token, _)| token.as_str()) == Some(token)
            {
                continue;
            }
            let Some(hold) = crate::shortcuts::hold_id(target) else { continue };
            let Some((definition, _)) = definitions.iter().find(|(d, _)| d.id == hold) else { continue };
            match &definition.action {
                ShortcutAction::Navigate { mode } => {
                    if !(token == crate::shortcuts::RIGHT_MOUSE_BUTTON
                        && crate::quick_menus::is_pan_hold_target(target)
                        && self.state.settings.quick_menu_for_right_click(platform).is_some())
                    {
                        change = change.merged(self.close_quick_menu_for_canvas_input()?);
                    }
                    self.interaction.navigation = Some((token.clone(), *mode));
                    self.interaction.navigation_tap = false;
                }
                ShortcutAction::Hold { action } => {
                    change = change.merged(self.close_quick_menu_for_canvas_input()?);
                    self.press_hold(token.clone(), (**action).clone());
                }
                ShortcutAction::Momentary { action } => {
                    change = change.merged(self.press_momentary(token.clone(), (**action).clone())?);
                }
                ShortcutAction::Action { .. } | ShortcutAction::Gallery { .. } => {}
            }
        }
        self.interaction.modifier_holds = desired;
        let has_straight_line = self.interaction.navigation.as_ref().is_some_and(|(_, m)| *m == NavigationMode::StraightLine);
        if had_straight_line != has_straight_line {
            change = change.merged(self.changed(0, true));
        }
        Ok((change, true))
    }

    pub(super) fn eraser_end_tool(&self, event: &layer_engine::PenEvent) -> layer_engine::ToolKind {
        if event.tool == layer_engine::ToolKind::Eraser && !self.state.settings.eraser_end.erases() { layer_engine::ToolKind::Pen } else { event.tool }
    }

    /// Use the eraser end's tool while that end is in use, then go back.
    pub(super) fn eraser_end(&mut self, event: &mut layer_engine::PenEvent) {
        let eraser = event.tool == layer_engine::ToolKind::Eraser;
        let config = self.state.settings.eraser_end;
        event.tool = self.eraser_end_tool(event);
        let target = config.tool.filter(|_| eraser).map(|command| UiAction::Invoke { command });
        match (target, self.interaction.eraser_end) {
            (Some(action), false) => {
                self.press_hold(ERASER_END.into(), action);
                self.interaction.eraser_end = true;
            }
            (None, true) => {
                self.release_hold(ERASER_END);
                self.interaction.eraser_end = false;
            }
            _ => {}
        }
        if event.phase == layer_engine::PenPhase::Down
            && let Ok(Some(change)) = self.settle_holds()
        {
            self.interaction.hold_regions |= change.regions;
        }
    }

    pub(super) fn held_modifiers(&self, mut modifiers: Modifiers) -> Modifiers {
        for (token, _) in &self.interaction.modifier_holds {
            match KeyChord::modifier_name(token) {
                Some("shift") => modifiers.shift = false,
                Some("alt") => modifiers.alt = false,
                Some("control") if !self.state.platform.apple() => modifiers.command = false,
                _ => (),
            }
        }
        modifiers
    }

    pub(super) fn binding_category(&self) -> ToolCategory {
        match self.interaction.hold_base {
            Some(choice) => Self::tool_category(choice.canvas, if choice.erasing { Tool::Eraser } else { self.tools.tool_of(choice.preset).unwrap_or(self.state.brush.tool) }),
            None => Self::tool_category(self.layer_interaction.tool, self.state.brush.tool),
        }
    }

    /// The bindings of a pressed key, most specific first. Keys with held
    /// modifiers fall back to the chord without them.
    pub(super) fn held_shortcut_matches_with_chord(&self, key: &str, modifiers: Modifiers, canvas: bool) -> (KeyChord, Vec<ShortcutDefinition>) {
        let context = canvas.then(|| self.binding_category());
        let settings = &self.state.settings;
        let primary = KeyChord::new(key, modifiers);
        let matches = settings.shortcut_matches(&primary, self.state.platform, context);
        let released = self.held_modifiers(modifiers);
        if matches.is_empty() && released != modifiers {
            let fallback = KeyChord::new(key, released);
            let matches = settings.shortcut_matches(&fallback, self.state.platform, context);
            return (fallback, matches);
        }
        (primary, matches)
    }

    pub(super) fn held_shortcut_matches(&self, key: &str, modifiers: Modifiers, canvas: bool) -> Vec<ShortcutDefinition> {
        self.held_shortcut_matches_with_chord(key, modifiers, canvas).1
    }

    /// Whether a key binding would do anything now. Dispatch skips disabled
    /// bindings so a less specific one can run instead.
    pub(super) fn binding_enabled(&self, action: &ShortcutAction) -> bool {
        match action {
            ShortcutAction::Action { .. } if self.stroke_contact_held() => false,
            ShortcutAction::Action { action } => match &**action {
                UiAction::Invoke { command } => if navigation::command_mode(*command).is_some() { self.navigation_idle() }
                    else { self.command_flags(*command).0 || self.defers(action) },
                UiAction::StepToolSetting { id, .. } | UiAction::SetToolSetting { id, .. } => self.step_tool_setting_target(id).is_some(),
                UiAction::PreviousTool => self.previous_tool_restore().is_some(),
                UiAction::Layer { action: LayerAction::ToggleActiveAlphaLock } => self.active_alpha_lock_layer().is_some(),
                UiAction::Layer { action: LayerAction::ToggleActivePositionLock } => self.active_partial_lock_layer(layer_core::LayerLock::Position).is_some(),
                UiAction::Layer { action: LayerAction::ToggleActivePixelsLock } => self.active_partial_lock_layer(layer_core::LayerLock::Pixels).is_some(),
                UiAction::Layer { action: LayerAction::ToggleActiveClip } => self.active_clip_action().is_some(),
                UiAction::Layer { action: LayerAction::SelectAdjacent { above } } => self.adjacent_layer_row(*above).is_some(),
                _ => true,
            },
            ShortcutAction::Navigate { mode } if mode.resizes_brush() => self.can_drag_brush_size(),
            ShortcutAction::Navigate { .. } | ShortcutAction::Hold { .. } | ShortcutAction::Momentary { .. } => true,
            ShortcutAction::Gallery { .. } => false,
        }
    }

    fn hold_active(&self, action: &UiAction) -> bool {
        *action != UiAction::Invoke { command: CommandId::Eyedropper } || self.eyedropper.picking.previous.is_some()
    }

    fn restore_action(restore: Restore) -> UiAction {
        match restore {
            Restore::Tool(choice) if choice.canvas == LayerCanvasTool::Paint => tools::select_brush_action(choice.preset, choice.erasing),
            Restore::Tool(choice) => UiAction::Layer { action: LayerAction::Tool { tool: choice.canvas } },
            Restore::Toggle(command, _) => UiAction::Invoke { command },
            Restore::Slot(slot) => UiAction::Color { action: ColorAction::Select { slot } },
        }
    }

    pub(super) fn restore(&mut self, restore: Restore) -> Result<UiChange, String> {
        match restore {
            Restore::Tool(choice) if self.current_tool_choice() != choice => {
                if choice.canvas != LayerCanvasTool::Paint && (self.state.brush.preset != choice.preset || self.is_erasing() != choice.erasing) {
                    let brush_action = tools::select_brush_action(choice.preset, choice.erasing);
                    match self.select_brush_preserving_recent(choice.preset, choice.erasing) {
                        Ok(()) => {}
                        Err(GateError::Deferred) => {
                            self.queue_brush_input_if_pending(crate::brush_library::QueuedBrushInput::Action(brush_action));
                        }
                        Err(GateError::Failed(error)) => return Err(error),
                    }
                }
                let action = self.recall_action(Self::restore_action(restore));
                self.dispatch(action)
            }
            Restore::Toggle(command, selected) if self.command(command).selected != selected => self.dispatch(Self::restore_action(restore)),
            Restore::Slot(slot) if self.state.colors.slot != slot => self.dispatch(Self::restore_action(restore)),
            _ => Ok(UiChange::default()),
        }
    }

    pub(super) fn note_tool(&mut self) -> bool {
        let tool = Some(self.current_tool_choice());
        if self.interaction.hold_base.is_none() && self.finger.object.is_none() && !self.finger.object_applying && !self.operation.active() && self.interaction.tools[0] != tool {
            if matches!(
                (self.interaction.tools[0].map(|t| t.canvas), tool.map(|t| t.canvas)),
                (Some(LayerCanvasTool::Ruler { .. }), Some(LayerCanvasTool::Ruler { .. }))
            ) {
                self.interaction.tools[0] = tool;
            } else {
                self.interaction.tools = [tool, self.interaction.tools[0]];
            }
            return true;
        }
        false
    }

    pub(super) fn previous_tool_restore(&self) -> Option<Restore> {
        (!self.temporary_tool()
            && self.interaction.holds.is_empty()
            && self.interaction.navigation.is_none()
            && self.document_idle_reason().is_none())
            .then_some(self.interaction.tools[1])
            .flatten()
            .map(Restore::Tool)
    }

    pub(super) fn holds_ready(&self, target: Option<&UiAction>, settled: bool, at_front: bool) -> bool {
        let idle = if at_front { !self.paint_contact_busy() && !self.pen_contact && self.live_contact_idle(false) } else { self.require_idle().is_ok() };
        let deferred = |action: &UiAction| self.conflicts(self.edit_action(action).places) || if at_front { self.live_defers(action) } else { self.defers(action) };
        idle && !self.picking_contact() && !self.operation.active()
            && !self.interaction.pointer.is_some_and(|pointer| pointer.navigation.is_some())
            && !self.interaction.restores.iter().any(|&r| deferred(&Self::restore_action(r)))
            && (settled || (!(self.interaction.held_tool.is_some()
                && self.interaction.hold_base.is_some_and(|c| deferred(&Self::restore_action(Restore::Tool(c)))))
                && !target.is_some_and(deferred)))
    }
    pub(super) fn pending_holds_ready(&self) -> bool {
        let releasing = self.finger_tool_releasing();
        (releasing || !self.interaction.restores.is_empty()) && self.holds_ready(self.interaction.holds.last().map(|(_, a)| a), !releasing, false)
    }

    pub(super) fn picker_hold_releasing(&self) -> bool {
        self.eyedropper.picking.previous.is_none()
            && self.interaction.held_tool == Some(UiAction::Invoke { command: CommandId::Eyedropper })
            && self.interaction.holds.last().map(|(_, a)| a) != self.interaction.held_tool.as_ref()
    }

    pub(super) fn finish_pending_picker_holds(&mut self) -> Result<u32, String> {
        let mut changed = 0;
        if self.picker_hold_releasing()
            && let Some(change) = self.settle_holds_with(true)?
        {
            changed |= change.regions;
        }
        changed |= self.poll_deferred_edits(true);
        Ok(changed)
    }

    pub(super) fn settle_holds(&mut self) -> Result<Option<UiChange>, String> {
        self.settle_holds_with(false)
    }

    pub(super) fn settle_holds_with(&mut self, at_front: bool) -> Result<Option<UiChange>, String> {
        let target = self.interaction.holds.last().map(|(_, action)| action.clone());
        let settled = target == self.interaction.held_tool && target.as_ref().is_none_or(|a| self.hold_active(a));
        if (settled && self.interaction.restores.is_empty()) || !self.holds_ready(target.as_ref(), settled, at_front) {
            return Ok(None);
        }
        let mut change = UiChange::default();
        self.interaction.applying_hold = true;
        for restore in std::mem::take(&mut self.interaction.restores) {
            let restored = self.restore(restore);
            change = change.merged(restored.inspect_err(|_| self.interaction.applying_hold = false)?);
        }
        self.interaction.applying_hold = false;
        if !settled {
            self.interaction.applying_hold = true;
            let switched = self.switch_hold(target);
            self.interaction.applying_hold = false;
            change = change.merged(switched?);
        }
        Ok(Some(change))
    }

    pub(super) fn settle_holds_into(&mut self, reply: &mut InputReply) -> Result<(), String> {
        if let Some(change) = self.settle_holds()? {
            reply.change = reply.change.merged(change);
        }
        Ok(())
    }

    pub(super) fn secondary_hold_button(&self) -> PointerButton {
        let matched = self.interaction.modifier_holds.iter().rev().find(|(token, _)| {
            token.split('+').any(|part| part == crate::shortcuts::RIGHT_MOUSE_BUTTON)
        });
        if let Some((_, target)) = matched {
            let view_toggle = crate::shortcuts::MOMENTARY_COMMANDS.iter().any(|command| {
                *command != CommandId::CloneSourceArm && command.shortcut_id() == *target
            });
            return if view_toggle { PointerButton::Other } else { PointerButton::Primary };
        }
        let has_saved_right = self
            .state
            .settings
            .hold_keys(self.state.platform)
            .iter()
            .any(|hold| hold.key.key == crate::shortcuts::RIGHT_MOUSE_BUTTON);
        if has_saved_right { PointerButton::Other } else { PointerButton::Pan }
    }

    pub(super) fn release_secondary_pointer(&mut self, reply: &mut InputReply) -> Result<(), String> {
        self.interaction.pressed.retain(|k| k != crate::shortcuts::RIGHT_MOUSE_BUTTON);
        let allowed = !self.state.settings_open
            && !self.interaction.facts.popup_open
            && self.state.command_search.is_none();
        let (change, changed) = self.sync_modifier_keys(allowed)?;
        reply.change = reply.change.merged(change);
        reply.handled |= changed;
        self.settle_holds_into(reply)?;
        Ok(())
    }

    pub(super) fn end_holds_for_tool_choice(&mut self, action: &UiAction) {
        if !self.interaction.applying_hold && self.interaction.hold_base.is_some() && selects_tool(action) {
            let held: Vec<String> = self.interaction.holds.drain(..).map(|(token, _)| token).collect();
            self.interaction.modifier_holds.retain(|(token, _)| !held.contains(token));
            self.interaction.suppressed.extend(held);
            if self.interaction.held_tool.take() == Some(UiAction::Invoke { command: CommandId::Eyedropper }) {
                self.cancel_picker();
            }
            self.interaction.hold_base = None;
            self.finger.tool_hold = None;
        }
    }

    fn switch_hold(&mut self, target: Option<UiAction>) -> Result<UiChange, String> {
        let mut change = UiChange::default();
        if let Some(held) = self.interaction.held_tool.take() {
            if held == (UiAction::Invoke { command: CommandId::Eyedropper }) && self.cancel_picker() {
                change = self.changed(
                    regions::BRUSH | regions::COMMANDS | regions::CUSTOMIZATION | regions::COLOR_PREVIEW,
                    true,
                );
            }
            if let Some(choice) = self.interaction.hold_base {
                change = change.merged(self.restore(Restore::Tool(choice))?);
            }
        }
        match target {
            Some(action) => {
                if self.interaction.hold_base.is_none() {
                    self.interaction.hold_base = Some(self.current_tool_choice());
                }
                let reuse_picker = action == (UiAction::Invoke { command: CommandId::Eyedropper })
                    && self.eyedropper.picking.previous.is_some()
                    && !self.eyedropper.picking.finishing;
                if !reuse_picker {
                    change = change.merged(self.dispatch(action.clone())?);
                }
                self.interaction.held_tool = Some(action);
            }
            None => self.interaction.hold_base = None,
        }
        Ok(change)
    }
}
