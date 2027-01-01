use super::*;
use crate::color::{ColorHeld, ColorHistory, ColorHold, PaintPair};
use crate::interaction::{TouchGesture, TouchGestures};
use layer_core::authored::vector::VectorObject;

#[derive(Default)]
pub(crate) struct ColorHistories {
    artwork: ColorHistory,
    mask: ColorHistory,
    contact: Option<ColorHistoryContact>,
    touches: TouchGestures,
    claimed: bool,
}
impl ColorHistories {
    pub(super) fn has_contact(&self) -> bool { self.contact.is_some() }
    pub(crate) fn active_contact_id(&self) -> Option<ContactId> { self.contact.as_ref().and_then(|c| c.scope).and_then(ColorContactScope::contact) }
    pub(crate) fn bubble_id(&self) -> Option<u32> { self.contact.as_ref().and_then(|c| c.scope).and_then(ColorContactScope::bubble) }
    pub(crate) fn contact_matches(&self, scope: ColorContactScope) -> bool { self.contact.as_ref().is_some_and(|c| c.scope == Some(scope)) }
    pub(crate) fn has_unscoped_contact(&self) -> bool { self.contact.as_ref().is_some_and(|c| c.scope.is_none()) }
    pub(crate) fn contact_mask(&self) -> Option<bool> { self.contact.as_ref().map(|c| c.mask) }
    pub(crate) fn contact_started_transparent(&self) -> Option<bool> { self.contact.as_ref().map(|c| c.start.transparent()) }
    pub(crate) fn committed_colors(&self, mask: bool, live: &ColorState, context: ColorEditContext) -> Option<&ColorState> {
        let c = self.contact.as_ref()?;
        (c.mask == mask && c.start.rgb_space() == live.rgb_space() && c.start.hdr_depth() == live.hdr_depth()
            && c.scope.is_none_or(|scope| scope.same_paint_target(context))).then_some(&c.start)
    }
    pub(crate) fn apply_to_contact_start(&mut self, mask: Option<bool>, action: ColorAction) {
        if let Some(c) = self.contact.as_mut().filter(|c| mask.is_none_or(|m| c.mask == m)) {
            let _ = c.start.apply(action);
        }
    }
    pub(super) fn open_text_before_contact(&self) -> Option<(OccurrenceHandle, VectorObject)> { self.contact.as_ref()?.open_text_before.clone() }
}

struct ColorHistoryContact {
    mask: bool,
    start: ColorState,
    scope: Option<ColorContactScope>,
    held: ColorHeld,
    open_text_before: Option<(OccurrenceHandle, VectorObject)>,
}

pub(super) fn paint_edit(action: &UiAction) -> Option<bool> {
    match action {
        UiAction::Color { action: ColorAction::Undo | ColorAction::Redo } => None,
        UiAction::Color { action } => Some(matches!(action, ColorAction::Swap)),
        UiAction::SetColor { .. } | UiAction::Invoke { command: CommandId::ResetMaskColors } => Some(false),
        UiAction::Invoke { command: CommandId::SwapMaskColors } => Some(true),
        _ => None,
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    fn paint_mask(&self) -> bool {
        self.selection_masks.target().is_some()
    }
    fn paints(&mut self, mask: bool) -> (&mut ColorHistory, &mut ColorState) {
        if mask {
            (&mut self.color_history.mask, &mut self.selection_masks.colors)
        } else {
            (&mut self.color_history.artwork, &mut self.state.colors)
        }
    }
    pub(super) fn paint_before(&self) -> (bool, PaintPair) {
        let mask = self.paint_mask();
        (mask, if mask { &self.selection_masks.colors } else { &self.state.colors }.remembered_paints())
    }
    pub(super) fn record_paint(&mut self, (mask, mut before): (bool, PaintPair), swapped: bool) {
        if self.paint_mask() != mask {
            return;
        }
        let ColorHistories { artwork, mask: masks, contact, .. } = &mut self.color_history;
        let history = if mask { masks } else { artwork };
        let mut start = contact.as_mut().filter(|contact| contact.mask == mask).map(|contact| &mut contact.start);
        if swapped {
            before.swap(0, 1);
            history.swap();
            if let Some(start) = start.as_mut() {
                start.apply(ColorAction::Swap).expect("swap is infallible");
            }
        }
        if start.is_none() {
            history.record(before, if mask { &self.selection_masks.colors } else { &self.state.colors });
        }
    }
    fn take_color_contact(&mut self) -> Option<ColorHistoryContact> {
        let contact = self.color_history.contact.take()?;
        if let Some(scope) = contact.scope { self.bubble_state.clear_wheel_scope(scope); }
        Some(contact)
    }
    pub(super) fn forget_mask_paint_history(&mut self) {
        if self.color_history.contact.as_ref().is_some_and(|contact| contact.mask) { self.take_color_contact(); }
        self.color_history.mask = ColorHistory::default();
    }
    pub(super) fn forget_paint_history(&mut self) {
        self.take_color_contact();
        self.color_history = ColorHistories::default();
    }
    fn paint_history_capabilities(&self) -> [bool; 2] {
        if self.conflicts(control_offers::EditPlaces::COLOR) { return [false, false]; }
        let (history, colors) = if self.paint_mask() { (&self.color_history.mask, &self.selection_masks.colors) }
            else { (&self.color_history.artwork, &self.state.colors) };
        [history.can_step(colors, false), history.can_step(colors, true)]
    }
    pub(crate) fn color_menu_context(&self) -> ColorMenuContext {
        ColorMenuContext { edit: self.color_edit_context(), history: self.paint_history_capabilities() }
    }
    fn paint_restored(&mut self, mask: bool) -> Result<(u32, bool), String> {
        if mask {
            self.refresh_tools();
            return Ok((regions::BRUSH | regions::DOCUMENT, true));
        }
        self.state.brush.color = self.state.colors.preview(self.state.colors.definition());
        self.apply_brush()?;
        Ok((regions::BRUSH, false))
    }
    pub(super) fn track_color_hold(&mut self, action: &ColorAction) {
        let Some(scope) = self.color_history.contact.as_ref().map(|held| held.scope) else { return };
        let held = ColorHeld::of(action, scope.and_then(ColorContactScope::pointer));
        if let Some(contact) = self.color_history.contact.as_mut() { contact.held = held; }
    }
    pub(crate) fn color_hold(&self, scope: Option<ColorContactScope>) -> Option<ColorHold> {
        let held = self.color_history.contact.as_ref().filter(|held| held.scope == scope && held.mask == self.paint_mask())?;
        Some(ColorHold { before: held.start.definition(), held: held.held })
    }
    pub(crate) fn scoped_color_hold(&self) -> Option<(ColorContactScope, ColorHold)> {
        let held = self.color_history.contact.as_ref()?;
        let scope = held.scope.filter(|s| s.bubble().is_none())?;
        Some((scope, self.color_hold(Some(scope))?))
    }
    pub(super) fn end_scoped_color_contact(&mut self) {
        if self.color_history.contact.as_ref().is_some_and(|contact| contact.scope.is_some()) { self.end_color_contact(); }
    }
    pub(super) fn retire_stale_scoped_color_contact(&mut self) -> u32 {
        let scope = self.color_history.contact.as_ref().and_then(|contact| contact.scope);
        if let Some(scope) = scope.filter(|scope| !scope.matches(self.color_edit_context())) {
            self.commit_color_contact(Some(scope))
        } else { 0 }
    }
    pub(super) fn end_color_contact(&mut self) -> bool {
        let mask = self.paint_mask();
        let context = self.color_edit_context();
        let Some(contact) = self.take_color_contact() else { return false };
        if contact.mask == mask && contact.scope.is_none_or(|scope| scope.same_paint_target(context)) {
            let (history, colors) = self.paints(mask);
            history.record(contact.start.remembered_paints(), colors);
            true
        } else { false }
    }
    pub(super) fn commit_color_contact(&mut self, scope: Option<ColorContactScope>) -> u32 {
        if !self.color_history.contact.as_ref().is_some_and(|contact| contact.scope == scope) { return 0; }
        let before = self.paint_history_capabilities();
        let ended = self.end_color_contact();
        let committed = self.commit_vector_color_scrub().unwrap_or(false);
        let mod_changed = self.refresh_file_modified();
        (if ended && self.paint_history_capabilities() != before { regions::BRUSH } else { 0 })
            | if committed || mod_changed { regions::DOCUMENT } else { 0 }
            | if scope.and_then(ColorContactScope::bubble).is_some() { regions::BUBBLES } else { 0 }
    }
    pub(super) fn step_paint(&mut self, redo: bool) -> Result<(u32, bool), String> {
        if self.conflicts(control_offers::EditPlaces::COLOR) { return Ok((0, false)); }
        self.end_color_contact();
        let mask = self.paint_mask();
        let (history, colors) = self.paints(mask);
        if !history.step(colors, redo)? {
            return Ok((0, false));
        }
        self.paint_restored(mask)
    }
    pub(crate) fn end_color_contact_held(&mut self, cancel: bool) -> Result<Option<UiChange>, String> {
        let Some(scope) = self.color_history.contact.as_ref().map(|c| c.scope) else { return Ok(None); };
        let (regions, wake) = self.color_contact_owned(if cancel { ContactPhase::Cancel } else { ContactPhase::Up }, scope)?;
        Ok(Some(self.changed(regions | regions::BRUSH, wake)))
    }
    pub(super) fn color_contact(&mut self, phase: ContactPhase) -> Result<(u32, bool), String> {
        self.color_contact_owned(phase, None)
    }
    fn color_contact_owned(&mut self, phase: ContactPhase, scope: Option<ColorContactScope>) -> Result<(u32, bool), String> {
        if phase != ContactPhase::Down && !self.color_history.contact.as_ref().is_some_and(|c| c.scope == scope) {
            return Ok((0, false));
        }
        let mask = self.paint_mask();
        match phase {
            ContactPhase::Down => {
                self.color_history.contact = Some(ColorHistoryContact { mask, start: self.paints(mask).1.clone(), scope, held: ColorHeld::default(), open_text_before: self.open_text_layer() });
                if !mask { self.begin_vector_color_scrub(); }
                Ok((0, false))
            }
            ContactPhase::Move => Ok((0, false)),
            ContactPhase::Up => {
                let regions = self.commit_color_contact(scope);
                Ok((regions, regions & regions::DOCUMENT != 0))
            }
            ContactPhase::Cancel => {
                let cancelled_vector = self.cancel_vector_color_scrub();
                let taken = self.take_color_contact();
                let doc = if self.refresh_file_modified() { regions::DOCUMENT } else { 0 };
                let Some(ColorHistoryContact { mask: started, start, .. }) = taken else { return Ok((doc, cancelled_vector)); };
                let colors = self.paints(mask).1;
                if started != mask || *colors == start || start.rgb_space() != colors.rgb_space() || start.hdr_depth() != colors.hdr_depth() {
                    return Ok((doc, cancelled_vector));
                }
                *colors = start;
                let (regions, wake) = self.paint_restored(mask)?;
                Ok((regions | doc, wake || cancelled_vector))
            }
        }
    }

    pub(super) fn scoped_color_contact(
        &mut self, scope: ColorContactScope, phase: ContactPhase, action: Option<ColorAction>,
        apply: impl FnOnce(&mut Self, ColorAction) -> crate::session_gate::GateResult<UiChange>,
    ) -> crate::session_gate::GateResult<UiChange> {
        let active = self.color_history.contact_matches(scope);
        if !scope.matches(self.color_edit_context()) {
            let regions = if active { self.commit_color_contact(Some(scope)) } else { 0 };
            return Ok(if regions == 0 { UiChange::default() } else { self.changed(regions, false) });
        }
        match (phase, action) {
            (phase @ (ContactPhase::Down | ContactPhase::Move), Some(action))
                if scope.accepts(&action) && active == (phase == ContactPhase::Move) =>
            {
                let places = self.color_places(Some(&action));
                if phase == ContactPhase::Down {
                    self.color_contact_owned(phase, Some(scope))?;
                }
                let result = self.within_owned_edit(places, |s| apply(s, action));
                if phase == ContactPhase::Down {
                    if result.is_ok() {
                        if let Some(id) = scope.contact() { self.controls.record_contact(id); }
                    } else {
                        if self.color_history.contact_matches(scope) { self.color_history.contact.take(); }
                        self.bubble_state.clear_wheel_scope(scope);
                        self.cancel_vector_color_scrub();
                    }
                }
                result
            }
            (phase @ (ContactPhase::Up | ContactPhase::Cancel), None) if active => {
                let (regions, wake) = self.color_contact_owned(phase, Some(scope))?;
                Ok(self.changed(regions, wake))
            }
            _ => Ok(UiChange::default()),
        }
    }

    pub(super) fn color_touch_input(&mut self, input: UiInput) -> Result<InputReply, String> {
        let UiInput::ColorTouch { surface, id, phase, position, time_ns } = input else { return Ok(InputReply::default()) };
        if phase == ContactPhase::Down && !self.color_history.touches.active() {
            self.color_history.claimed = false;
        }
        if !self.color_history.touches.in_scope(surface, phase.into()) || (phase != ContactPhase::Down && self.color_history.touches.contact_position(id).is_none()) {
            return Ok(InputReply::default());
        }
        let eligible = !self.rendering_suspended
            && !self.workspace_transition
            && !self.workspace_read_only()
            && !self.state.settings_open;
        let gesture = self.color_history.touches.contact(id, phase.into(), Some(position), time_ns, self.interaction.touch_policy.into(), eligible);
        let mut change = UiChange::default();
        if !self.color_history.claimed && self.color_history.touches.repeat_fingers() >= 2 {
            self.color_history.claimed = true;
            change = match self.cancel_bubble_wheel()? {
                Some(change) => change,
                None => self.dispatch(UiAction::ColorContact { phase: ContactPhase::Cancel })?,
            };
        }
        if let Some(TouchGesture::Tap(fingers)) = gesture
            && let Some(action) = self.state.settings.color_history_tap(fingers) {
            change = change.merged(self.dispatch(UiAction::Color { action })?);
        }
        Ok(InputReply { handled: self.color_history.claimed, change, ..Default::default() })
    }
    pub(super) fn forget_color_touches(&mut self) {
        self.color_history.touches.clear();
        self.color_history.claimed = false;
    }

}

impl Settings {
    pub fn color_history_tap(&self, fingers: u8) -> Option<ColorAction> {
        let trigger = match fingers { 2 => "touch.tap.2", 3 => "touch.tap.3", _ => return None };
        match self.gesture_binding(trigger) {
            "command.Undo" => Some(ColorAction::Undo),
            "command.Redo" => Some(ColorAction::Redo),
            _ => None,
        }
    }
}

impl ColorSlot {
    pub(super) fn validate_menu(self, loc: &Localizer) -> Result<(), String> {
        if matches!(self, Self::Foreground | Self::Background) { Ok(()) }
        else { Err(loc.text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET).to_string()) }
    }
}

impl ColorMenuContext {
    pub(crate) fn menu(self, target: ContextTarget, loc: &Localizer) -> Result<ContextMenu, String> {
        let copy = crate::native_copy::ColorCopy::new(loc);
        match target {
            ContextTarget::ColorWheel => Ok(ContextMenu { title: copy.color.to_string(), sections: vec![self.history_items(loc)] }),
            ContextTarget::ColorSlot { slot } => {
                slot.validate_menu(loc)?;
                let mut swap = ContextMenuItem::command(copy.swap.to_string(), UiAction::Color { action: ColorAction::Swap });
                swap.icon = Some("layer-color-swap-symbolic".into());
                Ok(ContextMenu { title: copy.controls.to_string(), sections: vec![vec![
                    ContextMenuItem::command(copy.edit_menu.to_string(), UiAction::ColorSlotMenu { slot, library: false }),
                    ContextMenuItem::command(copy.palettes.to_string(), UiAction::ColorSlotMenu { slot, library: true }),
                    swap,
                ]] })
            }
            _ => Err(loc.text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET).to_string()),
        }
    }
    pub(super) fn history_items(self, loc: &Localizer) -> Vec<ContextMenuItem> {
        [(MessageId::WORKSPACE_COLOR_UNDO, ColorAction::Undo), (MessageId::WORKSPACE_COLOR_REDO, ColorAction::Redo)]
            .into_iter().zip(self.history)
            .map(|((label, action), enabled)| {
                let mut item = ContextMenuItem::command(loc.text(label).to_string(), UiAction::ColorEdit { context: self.edit, action });
                item.enabled = enabled;
                item
            }).collect()
    }
}
