use super::*;
use crate::interaction::{Restore, TouchGesture};
use crate::shortcut_page::{PencilAction, resolve_pencil_gesture, triggers};

impl<R: CanvasRenderer> UiSession<R> {
    pub fn decline_indirect_finger_hold(&mut self, id: u64) {
        self.touch.contacts.decline_single_hold(id);
    }
    pub fn set_finger_display_dpi(&mut self, vertical_dpi: f32) {
        let scale = self.surface_scale();
        let height = (vertical_dpi.is_finite() && vertical_dpi > 0.).then_some([vertical_dpi / scale, 25.4]);
        self.set_finger_loupe_offset(crate::finger_loupe_offset(height, scale));
    }
    pub fn set_finger_loupe_offset(&mut self, offset: f32) {
        self.eyedropper.finger_offset = (offset.is_finite() && offset > 0.).then_some(offset);
    }
    pub fn touch_policy(&self) -> TouchPolicy { self.interaction.touch_policy }
    pub fn set_touch_policy(&mut self, policy: TouchPolicy) -> Result<(), String> {
        if policy.hold_ms == 0
            || policy.double_tap_ms < contact_gestures::MIN_DOUBLE_TAP_MS
            || !(policy.slop.is_finite() && policy.slop > 0.)
        {
            return Err("Invalid touch policy".into());
        }
        self.interaction.touch_policy = policy;
        Ok(())
    }

    pub(super) fn touch_canvas_idle(&self) -> bool {
        !(self.painted_selections.has_contact()
            || self.deferred_contact().unwrap_or(self.pen_contact)
            || !self.path_allows_navigation())
    }

    pub(super) fn recognize_touch_gesture(&mut self, input: &UiInput) -> Option<(TouchGesture, u64)> {
        match *input {
            UiInput::Pointer { id, phase, kind: PointerKind::Touch, position, time_ns, .. }
            | UiInput::TrackpadTouch { id, phase, position, time_ns } => {
                let indirect = matches!(input, UiInput::TrackpadTouch { .. });
                let known = self.touch.contacts.contact_position(id).is_some();
                let calibration = self.eyedropper.picking.previous.is_some()
                    && self.eyedropper.calibration.is_some()
                    && !indirect;
                if !indirect && phase == ContactPhase::Down && !known && !self.navigation_idle() && !self.finger.recognizing() && !self.pinch_owns_touch() && !calibration {
                    return None;
                }
                if phase == ContactPhase::Down {
                    self.navigation.indirect_pinch = None;
                }
                if phase == ContactPhase::Down && !self.touch.contacts.active()
                    && self.navigation.pinch.take().is_some()
                    && let Some((_, fit)) = &mut self.navigation.quick_fit
                {
                    *fit = self.state.camera.view();
                }
                let nav_pointer = !indirect && self.interaction.pointer.is_some_and(|p| p.kind == PointerKind::Touch && p.navigation.is_some());
                let distort_touch = !indirect && self.text_distort_active() && self.finger_may_grab_handle(false);
                let eligible = !self.workspace_transition
                    && !self.workspace_read_only()
                    && !self.state.settings_open
                    && !self.interaction.facts.popup_open
                    && self.state.command_search.is_none()
                    && (self.interaction.pointer.is_none() || self.finger.recognizing() || self.pinch_owns_touch() || nav_pointer || (distort_touch && self.text_shape_dragging()))
                    && (self.eyedropper.picking.previous.is_none() || (calibration
                        && (self.touch.contacts.only(id) || !self.touch.contacts.active())))
                    && (self.touch_canvas_idle() || self.finger.recognizing() || self.pinch_owns_touch())
                    && (self.finger.recognizing() || self.pinch_owns_touch() || distort_touch || indirect || phase != ContactPhase::Down || self.finger_mode() == FingerDrawing::MoveCanvas || self.touch.navigation_only || self.touch.contacts.active() || !self.object_touch_hit(position));
                if phase == ContactPhase::Down && eligible && self.eyedropper.picking.previous.is_none() {
                    if !self.touch.contacts.active() {
                        self.capture_gesture_camera(!indirect);
                    }
                    if !indirect {
                        self.add_gesture_camera_member(id, position);
                    }
                }
                let policy = self.interaction.touch_policy;
                let recognized = self.touch.sample(id, phase, position, time_ns, policy, eligible)
                    .filter(|gesture| (!indirect || matches!(gesture, TouchGesture::Scrub | TouchGesture::QuickPinch { .. }))
                        && !(nav_pointer && *gesture == TouchGesture::Tap(1)))
                    .map(|gesture| (gesture, time_ns));
                if !indirect && matches!(phase, ContactPhase::Down | ContactPhase::Move) {
                    self.quick_menu_update_tap_midpoint();
                }
                recognized
            }
            UiInput::Pointer { phase: ContactPhase::Down, .. } => {
                self.navigation.pinch = None;
                self.navigation.indirect_pinch = None;
                self.touch.contacts.cancel();
                None
            }
            _ => None,
        }
    }

    pub(super) fn perform_touch_gesture(&mut self, gesture: TouchGesture, time_ns: u64, reply: &mut InputReply) -> Result<(), String> {
        let action = match gesture {
            TouchGesture::Drag(_) | TouchGesture::Transform => return Ok(()),
            TouchGesture::Scrub => UiAction::Invoke { command: CommandId::ClearLayer },
            TouchGesture::QuickPinch { outward } => {
                if let Some(change) = self.quick_pinch(outward, time_ns) {
                    reply.handled = true;
                    reply.change = reply.change.merged(change);
                }
                return Ok(());
            }
            TouchGesture::Hold => {
                let Some(command) = self.touch_repeat_command() else { return Ok(()); };
                UiAction::Invoke { command }
            }
            TouchGesture::Tap(1) => {
                let at = self.interaction.gesture_camera.as_ref().and_then(|snapshot| snapshot.members.first()).map(|(_, at)| *at);
                if self.finger.raw.is_none() && let Some(at) = at && self.finger_tap(at, self.touch.contacts.first_down_ns(), time_ns)? {
                    reply.handled = true;
                    reply.change = reply.change.merged(self.changed(regions::DOCUMENT | regions::COMMANDS | regions::BRUSH | regions::CANVAS_BAR, true));
                    return Ok(());
                }
                if self.finger_drawing() || !self.brush_settings.as_ref().is_some_and(|s| s.anchored && s.page == LibraryPage::Brush) {
                    return Ok(());
                }
                UiAction::Customize { action: CustomizationAction::CloseExpanded }
            }
            TouchGesture::Tap(fingers) => {
                let trigger = match fingers { 2 => "touch.tap.2", 3 => "touch.tap.3", 4 => "touch.tap.4", _ => return Ok(()) };
                if let Some(menu) = self.state.settings.quick_menu_for_gesture(trigger, self.state.platform) {
                    UiAction::QuickMenu { action: QuickMenuAction::Toggle { menu, origin: self.quick_menu.tap_midpoint } }
                } else {
                    let Some(action) = self.trigger_action(self.state.settings.gesture_binding(trigger)) else { return Ok(()); };
                    action
                }
            }
        };
        if let Some(snapshot) = self.interaction.gesture_camera.take()
            && let Some(change) = self.restore_gesture_camera(snapshot)
        {
            reply.change = reply.change.merged(change);
        }
        self.run_trigger_action(action, false, reply)?;
        if matches!(gesture, TouchGesture::Tap(_)) {
            for (id, position) in self.live_touch_contacts() {
                self.capture_gesture_camera(true);
                self.add_gesture_camera_member(id, position);
            }
        }
        Ok(())
    }

    fn finger_working_on_object(&self) -> bool {
        self.vector_moves.working_on_object() || self.balloons.working_on_object()
            || self.objects.working_on_object() || self.rulers.working_on_object()
            || self.typing.working_on_letters() || self.pending_letter_handle()
    }

    fn finger_hold_contact(&self) -> Option<(u64, [f32; 2])> {
        if self.touch.navigation_only || self.touch.contacts.scope() != 0 || self.mode_open() || self.finger_working_on_object() { return None; }
        self.touch.contacts.single_hold_contact()
    }

    pub(super) fn touch_repeat_pending(&self) -> bool {
        self.finger_hold_contact().is_some() || (self.touch.contacts.repeat_pending() && self.touch_repeat_command().is_some())
    }

    fn touch_repeat_command(&self) -> Option<CommandId> {
        let trigger = match self.touch.contacts.repeat_fingers() { 2 => "touch.tap.2", 3 => "touch.tap.3", _ => return None };
        let cmd = match self.state.settings.gesture_binding(trigger) {
            "command.Undo" => CommandId::Undo,
            "command.Redo" => CommandId::Redo,
            _ => return None,
        };
        if self.local_transform_history(cmd == CommandId::Redo) == Some(super::transform_steps::LocalStepHistory::Disabled) {
            return None;
        }
        Some(cmd)
    }

    pub(super) fn advance_due_touch(&mut self, time_ns: u64) -> Result<UiChange, String> {
        match self.touch.contacts.repeat_deadline() {
            Some(due) if due <= time_ns => self.advance_touch_gestures(time_ns),
            _ => Ok(UiChange::default()),
        }
    }

    pub(super) fn advance_touch_gestures(&mut self, now_ns: u64) -> Result<UiChange, String> {
        let mut reply = InputReply::default();
        if self.state.settings_open || self.interaction.facts.popup_open || self.state.command_search.is_some()
            || self.workspace_transition || self.workspace_read_only() || (!self.touch_canvas_idle() && !self.finger.recognizing() && !self.pinch_owns_touch()) {
            self.touch.contacts.cancel();
            let change = self.pinch_cancel(true)?;
            reply.change = reply.change.merged(change);
        }
        if !self.touch_repeat_pending() { return Ok(reply.change); }
        let single = self.finger_hold_contact();
        if let Some(gesture) = self.touch.contacts.advance(now_ns) {
            if let Some((id, position)) = single {
                return self.hold_finger_picker(id, position, now_ns);
            }
            if self.pinch_owns_touch() {
                let change = self.pinch_cancel(false)?;
                reply.change = reply.change.merged(change);
            }
            self.perform_touch_gesture(gesture, now_ns, &mut reply)?;
        }
        Ok(reply.change)
    }

    pub(super) fn pen_button(&mut self, button: PenButton, pressed: bool, position: Option<[f32; 2]>, reply: &mut InputReply) -> Result<(), String> {
        let trigger = button.trigger();
        if !pressed {
            let pick_armed = self.interaction.pen_picker_release.take_if(|b| *b == button).is_some();
            let was_suppressed = self.release_suppressed_input(trigger);
            if was_suppressed {
                reply.handled = true;
                return Ok(());
            }
            if pick_armed
                && let Some(pos) = position.filter(|p| p.iter().all(|v| v.is_finite()))
                && self.eyedropper.picking.previous.is_some()
                && !self.eyedropper.picking.finishing
                && self.eyedropper.calibration.is_none()
                && self.interaction.holds.last().map(|(t, _)| t.as_str()) == Some(trigger)
            {
                self.finish_picker(pos);
                reply.change = reply.change.merged(self.changed(regions::COLOR_PREVIEW, true));
                reply.handled = true;
            }
            if self.interaction.navigation.as_ref().map(|(token, _)| token.as_str()) == Some(trigger) {
                self.interaction.navigation = None;
                reply.handled = true;
            }
            let closed = self.release_held_quick_menu(|src| *src == HeldQuickMenuOpener::PenButton(button))?;
            if closed != 0 {
                reply.change = reply.change.merged(self.changed(closed, false));
                reply.handled = true;
            }
            reply.handled |= self.release_hold(trigger);
            return Ok(());
        }
        if let Some(menu) = self.state.preferences.quick_menu_capture_id()
            && self.state.settings_open
        {
            reply.handled = true;
            if self.input_suppressed(trigger) {
                return Ok(());
            }
            if triggers(self.state.platform).any(|t| t.id == trigger) {
                let change = self.capture_pressed_input(
                    Some(trigger),
                    PreferenceAction::PickQuickMenuOpener {
                        menu,
                        opener: QuickMenuOpener::Gesture { trigger: trigger.into() },
                    },
                )?;
                reply.change = reply.change.merged(change);
            } else {
                self.suppress_input(trigger);
            }
            return Ok(());
        }
        if self.input_suppressed(trigger) {
            reply.handled = true;
            return Ok(());
        }
        if self.state.settings_open || self.interaction.facts.popup_open || self.state.command_search.is_some() {
            return Ok(());
        }
        self.interaction.pen_picker_release = None;
        if let Some(menu) = self.state.settings.quick_menu_for_gesture(trigger, self.state.platform) {
            reply.handled = true;
            let change = self.trigger_quick_menu_opener(
                menu,
                None,
                false,
                &QuickMenuOpener::Gesture { trigger: trigger.into() },
                HeldQuickMenuOpener::PenButton(button),
            )?;
            reply.change = reply.change.merged(change);
            return Ok(());
        }
        let category = self.binding_category();
        let Some(target) = self.state.settings.pen_actions(trigger).remove(&category) else {
            return Ok(());
        };
        let id = crate::shortcuts::hold_id(&target).unwrap_or(target);
        let Some((definition, _)) = crate::shortcuts::definitions(self.state.platform).iter().find(|(d, _)| d.id == id).cloned()
        else {
            return Ok(());
        };
        reply.handled = true;
        if !self.binding_enabled(&definition.action) {return Ok(());}
        match definition.action {
            ShortcutAction::Navigate { mode } => {
                let closed = self.close_quick_menu_for_canvas_input()?;
                reply.change = reply.change.merged(closed);
                self.interaction.navigation = Some((trigger.into(), mode));
            }
            ShortcutAction::Hold { action } => {
                let closed = self.close_quick_menu_for_canvas_input()?;
                reply.change = reply.change.merged(closed);
                if *action == (UiAction::Invoke { command: CommandId::Eyedropper })
                    && self.canvas_idle()
                    && !self.operation.active()
                    && !self.interaction.pointer.is_some_and(|p| p.navigation.is_some())
                {
                    self.interaction.pen_picker_release = Some(button);
                }
                self.press_hold(trigger.into(), *action);
            }
            ShortcutAction::Momentary { action } => {
                let change = self.press_momentary(trigger.into(), *action)?;
                reply.change = reply.change.merged(change);
            }
            ShortcutAction::Action { action } => self.run_trigger_action(*action, true, reply)?,
            ShortcutAction::Gallery { .. } => {}
        }
        Ok(())
    }

    fn trigger_action(&self, id: &str) -> Option<UiAction> {
        if id.is_empty() {
            return None;
        }
        crate::shortcuts::definitions(self.state.platform).iter().find_map(|(d, _)| match &d.action {
            ShortcutAction::Action { action } if d.id == id => Some((**action).clone()),
            _ => None,
        })
    }

    fn run_trigger_action(&mut self, action: UiAction, allow_deferred: bool, reply: &mut InputReply) -> Result<(), String> {
        reply.handled = true;
        if !matches!(action, UiAction::Invoke { command } if !self.command(command).enabled && !(allow_deferred && self.defers(&action))) {
            let closes = crate::quick_menus::action_closes_quick_menu(&action);
            let change = self.dispatch_shortcut(action, closes)?;
            reply.change = reply.change.merged(change);
        }
        Ok(())
    }

    pub(super) fn set_pencil_settings(&mut self, settings: PencilSettings, reply: &mut InputReply) {
        reply.handled = true;
        if self.state.preferences.pencil_settings == Some(settings) {
            return;
        }
        self.state.preferences.pencil_settings = Some(settings);
        self.state.preferences.refresh_capture(&self.state.settings, self.state.platform, &self.state.localization);
        self.refresh_commands();
        reply.change = reply.change.merged(self.changed(regions::SETTINGS | regions::COMMANDS, false));
    }

    pub(super) fn pencil_gesture(&mut self, gesture: PencilGesture, position: Option<[f32; 2]>, reply: &mut InputReply) -> Result<(), String> {
        if let Some(menu) = self.state.preferences.quick_menu_capture_id()
            && self.state.settings_open
        {
            reply.handled = true;
            if self.state.preferences.pencil_settings.is_some() {
                let change = self.capture_pressed_input(
                    None,
                    PreferenceAction::PickQuickMenuOpener {
                        menu,
                        opener: QuickMenuOpener::Gesture { trigger: crate::shortcuts::pencil_trigger(gesture).into() },
                    },
                )?;
                reply.change = reply.change.merged(change);
            }
            return Ok(());
        }
        if self.state.settings_open || self.interaction.facts.popup_open || self.state.command_search.is_some() || !self.quick_menu_drawing_open() {
            return Ok(());
        }
        let Some(pencil) = self.state.preferences.pencil_settings else {
            return Ok(());
        };
        match resolve_pencil_gesture(&self.state.settings, pencil, gesture, self.state.platform, &self.state.localization).action {
            PencilAction::Blocked(_) | PencilAction::Nothing => Ok(()),
            action @ (PencilAction::SwitchEraser | PencilAction::SwitchPrevious) => {
                self.note_tool();
                let restore = match (action, self.interaction.tools[1]) {
                    (PencilAction::SwitchEraser, _) if !self.command(CommandId::Eraser).selected => Restore::Toggle(CommandId::Eraser, true),
                    (_, Some(choice)) => Restore::Tool(choice),
                    (_, None) => return Ok(()),
                };
                reply.handled = true;
                let closed = self.close_quick_menu_for_canvas_input()?;
                reply.change = reply.change.merged(closed);
                self.interaction.restores.push(restore);
                self.settle_holds_into(reply)
            }
            PencilAction::QuickMenu { menu, tab, .. } => {
                if !self.canvas_idle() {
                    return Ok(());
                }
                reply.handled = true;
                let origin = self.quick_menu_pencil_origin(position);
                let change = self.trigger_quick_menu(menu, tab, Some(origin), false)?;
                reply.change = reply.change.merged(change);
                Ok(())
            }
            PencilAction::Action { id, .. } => match self.trigger_action(&id) {
                Some(action) => self.run_trigger_action(action, true, reply),
                None => Ok(()),
            },
        }
    }

    pub(super) fn navigation_axes(&mut self, pan: [f32; 2], zoom: f32, reply: &mut InputReply) -> Result<(), String> {
        reply.handled = true;
        reply.change.canvas_wake |= self.interaction.axes.set(pan, zoom)?;
        Ok(())
    }

    pub(super) fn advance_axes(&mut self, now_ns: u64) -> Result<u32, String> {
        let Some((pan, zoom)) = self.interaction.axes.advance(now_ns) else {
            return Ok(0);
        };
        if self.require_idle().is_err() || self.interaction.pointer.is_some() || self.touch.is_active() {
            return Ok(0);
        }
        let viewport = self.state.camera.viewport.map(|v| v as f32);
        let center = [viewport[0] / 2., viewport[1] / 2.];
        let speed = 1.5 * viewport[0].max(viewport[1]) * self.state.settings.pan_speed;
        self.navigation.free = None;
        let from = self.zoom_anchor(center);
        let to = [from[0] - pan[0] * speed, from[1] - pan[1] * speed];
        let scale = (zoom * 2. * self.state.settings.zoom_speed).exp();
        let mut camera = self.state.camera.clone();
        camera.gesture(from, to, scale, 0.)?;
        self.show_camera(camera, to);
        Ok(regions::CAMERA)
    }
}
