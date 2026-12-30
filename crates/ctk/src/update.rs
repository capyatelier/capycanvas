use accesskit::NodeId;
use ctk_scene::CursorIcon;

use crate::dispatch::{CaptureAction, Effect};
use crate::window_chrome::WindowCommand;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeSerial {
    pub seat_id: u32,
    pub serial: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PressAuthority {
    pub contact_id: u64,
    pub press_gen: u64,
    pub native_serial: Option<NativeSerial>,
}

impl PressAuthority {
    pub const fn new(contact_id: u64, press_gen: u64) -> Self {
        Self { contact_id, press_gen, native_serial: None }
    }

    pub const fn with_native_serial(self, seat_id: u32, serial: u32) -> Self {
        Self { native_serial: Some(NativeSerial { seat_id, serial }), ..self }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct PressGrant(PressAuthority);

impl PressGrant {
    pub const fn from_native_boundary(authority: PressAuthority) -> Self {
        Self(authority)
    }

    pub const fn authority(&self) -> PressAuthority {
        self.0
    }

    pub const fn into_authority(self) -> PressAuthority {
        self.0
    }

    pub const fn serial(&self) -> Option<u32> {
        match self.0.native_serial {
            Some(native) => Some(native.serial),
            None => None,
        }
    }
}

#[derive(Debug)]
pub enum OutcomeOp<A> {
    Action(A),
    Effect(Effect),
    WindowCommand(WindowCommand),
}

impl<A> OutcomeOp<A> {
    pub fn map_action<B>(self, map: impl FnOnce(A) -> B) -> OutcomeOp<B> {
        match self {
            Self::Action(action) => OutcomeOp::Action(map(action)),
            Self::Effect(effect) => OutcomeOp::Effect(effect),
            Self::WindowCommand(command) => OutcomeOp::WindowCommand(command),
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum UpdateOp<I> {
    Intent(I),
    Effect(Effect),
    Focus(NodeId),
    Blur(NodeId),
    InitialTextFocus(NodeId),
    WindowCommand(WindowCommand),
}

impl<I> UpdateOp<I> {
    pub fn map_intent<J>(self, f: impl FnOnce(I) -> J) -> UpdateOp<J> {
        match self {
            Self::Intent(i) => UpdateOp::Intent(f(i)),
            Self::Effect(e) => UpdateOp::Effect(e),
            Self::Focus(n) => UpdateOp::Focus(n),
            Self::Blur(n) => UpdateOp::Blur(n),
            Self::InitialTextFocus(n) => UpdateOp::InitialTextFocus(n),
            Self::WindowCommand(c) => UpdateOp::WindowCommand(c),
        }
    }
}

#[must_use]
#[derive(Debug)]
pub struct Update<I = ()> {
    pub ops: Vec<UpdateOp<I>>,
    pub consumed: bool,
    pub rebuild: bool,
    pub ime_changed: bool,
    pub a11y_changed: bool,
    pub(crate) capture: CaptureAction,
    pub(crate) long_press: bool,
    pub(crate) dismiss_menu: bool,
    pub(crate) surfaces_dismissed: Vec<ctk_scene::SurfaceId>,
    pub(crate) button_press: bool,
    pub(crate) tap_vetoed: bool,
    pub(crate) pointer_tick: Option<u64>,
}

impl<I> Default for Update<I> {
    fn default() -> Self {
        Self::ignored()
    }
}

impl<I> Update<I> {
    pub const fn ignored() -> Self {
        Self {
            ops: Vec::new(),
            consumed: false,
            rebuild: false,
            ime_changed: false,
            a11y_changed: false,
            capture: CaptureAction::None,
            long_press: false,
            dismiss_menu: false,
            surfaces_dismissed: Vec::new(),
            button_press: false,
            tap_vetoed: false,
            pointer_tick: None,
        }
    }

    pub const fn consumed() -> Self { let mut u = Self::ignored(); u.consumed = true; u }

    pub fn intent(intent: I) -> Self {
        Self { ops: vec![UpdateOp::Intent(intent)], consumed: true, ..Self::ignored() }
    }

    pub fn intents(intents: impl IntoIterator<Item = I>) -> Self {
        let ops: Vec<_> = intents.into_iter().map(UpdateOp::Intent).collect();
        let consumed = !ops.is_empty();
        Self { ops, consumed, ..Self::ignored() }
    }

    pub fn push_intent(&mut self, intent: I) {
        self.ops.push(UpdateOp::Intent(intent));
        self.consumed = true;
    }

    pub fn push_effect(&mut self, effect: Effect) {
        self.ops.push(UpdateOp::Effect(effect));
    }

    pub fn push_focus(&mut self, node: NodeId) {
        self.ops.push(UpdateOp::Focus(node));
    }

    pub fn push_window_command(&mut self, cmd: WindowCommand) {
        self.ops.push(UpdateOp::WindowCommand(cmd));
        self.consumed = true;
    }

    pub fn with_intent(mut self, intent: I) -> Self {
        self.push_intent(intent);
        self
    }

    pub fn with_consumed(mut self, consumed: bool) -> Self {
        self.consumed |= consumed;
        self
    }

    pub fn with_rebuild(mut self) -> Self {
        self.rebuild = true;
        self
    }

    pub fn with_ime_changed(mut self) -> Self {
        self.ime_changed = true;
        self.rebuild = true;
        self
    }

    pub fn with_a11y_changed(mut self) -> Self {
        self.a11y_changed = true;
        self.rebuild = true;
        self
    }

    pub fn with_pointer_cursor_capture(mut self) -> Self {
        self.capture = CaptureAction::FollowPointerCursor;
        self
    }

    pub fn with_capture(mut self) -> Self {
        self.capture = CaptureAction::Request;
        self.consumed = true;
        self
    }

    pub fn with_capture_cursor(mut self, cursor: CursorIcon) -> Self {
        self.capture = CaptureAction::FixedCursor(cursor);
        self.consumed = true;
        self
    }

    pub fn with_long_press(mut self) -> Self {
        self.long_press = true;
        self
    }

    pub fn veto_tap(mut self) -> Self { self.tap_vetoed = true; self }

    pub fn with_pointer_tick(mut self, due_ns: u64) -> Self {
        self.pointer_tick = self.pointer_tick.into_iter().chain([due_ns]).min();
        self
    }

    pub(crate) fn with_menu_dismissal(mut self) -> Self {
        self.dismiss_menu = true;
        self
    }

    pub fn with_scroll_capture(mut self, key: crate::ScrollAreaKey) -> Self {
        self.capture = CaptureAction::Scroll;
        self.consumed = true;
        self.with_effect(Effect::CancelFling(key))
    }

    pub fn with_release(mut self) -> Self {
        self.capture = CaptureAction::Release;
        self
    }

    pub fn with_effect(mut self, effect: Effect) -> Self {
        self.push_effect(effect);
        self
    }

    pub fn with_window_command(mut self, cmd: WindowCommand) -> Self {
        self.push_window_command(cmd);
        self
    }

    pub fn with_focus(mut self, node: NodeId) -> Self {
        self.push_focus(node);
        self
    }

    pub fn with_blur(mut self, node: NodeId) -> Self {
        self.ops.push(UpdateOp::Blur(node));
        self
    }

    pub fn with_initial_text_focus(mut self, node: NodeId) -> Self {
        self.ops.push(UpdateOp::InitialTextFocus(node));
        self
    }

    pub(crate) fn resolve_initial_focus(&mut self, input: crate::PrimaryInput) {
        self.ops.retain_mut(|op| {
            if let UpdateOp::InitialTextFocus(node) = op {
                if input == crate::PrimaryInput::Touch { return false; }
                *op = UpdateOp::Focus(*node);
            }
            true
        });
    }

    pub fn requests_capture(&self) -> bool {
        matches!(
            self.capture,
            CaptureAction::Request
                | CaptureAction::FollowPointerCursor
                | CaptureAction::FixedCursor(_)
                | CaptureAction::Scroll
        )
    }

    pub fn releases_capture(&self) -> bool {
        self.capture == CaptureAction::Release
    }

    pub fn has_intents(&self) -> bool {
        self.ops.iter().any(|op| matches!(op, UpdateOp::Intent(_)))
    }

    pub fn has_effects(&self) -> bool {
        self.ops.iter().any(|op| matches!(op, UpdateOp::Effect(_)))
    }

    pub fn last_focus(&self) -> Option<NodeId> {
        self.ops.iter().rev().find_map(|op| match op {
            UpdateOp::Focus(node) => Some(*node),
            _ => None,
        })
    }

    pub fn blurred(&self) -> Option<NodeId> {
        self.ops.iter().rev().find_map(|op| match op {
            UpdateOp::Blur(node) => Some(*node),
            _ => None,
        })
    }

    pub fn first_window_command(&self) -> Option<&WindowCommand> {
        self.ops.iter().find_map(|op| match op {
            UpdateOp::WindowCommand(cmd) => Some(cmd),
            _ => None,
        })
    }

    pub fn intents_iter(&self) -> impl Iterator<Item = &I> {
        self.ops.iter().filter_map(|op| match op {
            UpdateOp::Intent(i) => Some(i),
            _ => None,
        })
    }

    pub fn into_intents(self) -> impl Iterator<Item = I> {
        self.ops.into_iter().filter_map(|op| match op {
            UpdateOp::Intent(i) => Some(i),
            _ => None,
        })
    }

    pub fn effects_iter(&self) -> impl Iterator<Item = &Effect> {
        self.ops.iter().filter_map(|op| match op {
            UpdateOp::Effect(e) => Some(e),
            _ => None,
        })
    }

    #[cfg(test)]
    pub(crate) fn intents_vec(&self) -> Vec<I>
    where
        I: Clone,
    {
        self.intents_iter().cloned().collect()
    }

    #[cfg(test)]
    pub(crate) fn effects_vec(&self) -> Vec<Effect> {
        self.effects_iter().cloned().collect()
    }

    pub fn retain_intents(&mut self, mut keep: impl FnMut(&I) -> bool) {
        self.ops.retain(|op| match op {
            UpdateOp::Intent(i) => keep(i),
            _ => true,
        });
    }

    pub fn map<J>(self, mut f: impl FnMut(I) -> J) -> Update<J> {
        Update {
            ops: self.ops.into_iter().map(|op| op.map_intent(&mut f)).collect(),
            consumed: self.consumed,
            rebuild: self.rebuild,
            ime_changed: self.ime_changed,
            a11y_changed: self.a11y_changed,
            capture: self.capture,
            long_press: self.long_press,
            dismiss_menu: self.dismiss_menu,
            surfaces_dismissed: self.surfaces_dismissed,
            button_press: self.button_press,
            tap_vetoed: self.tap_vetoed,
            pointer_tick: self.pointer_tick,
        }
    }

    pub fn flat_map<J>(self, mut f: impl FnMut(I) -> Update<J>) -> Update<J> {
        let mut out = Update {
            ops: Vec::with_capacity(self.ops.len()), consumed: self.consumed, rebuild: self.rebuild,
            ime_changed: self.ime_changed, a11y_changed: self.a11y_changed, capture: self.capture, long_press: self.long_press, dismiss_menu: self.dismiss_menu,
            surfaces_dismissed: self.surfaces_dismissed,
            button_press: self.button_press, tap_vetoed: self.tap_vetoed, pointer_tick: self.pointer_tick,
        };
        for op in self.ops {
            match op {
                UpdateOp::Intent(i) => out.merge(f(i)),
                UpdateOp::Effect(e) => out.push_effect(e),
                UpdateOp::Focus(n) => out.push_focus(n),
                UpdateOp::Blur(n) => out.ops.push(UpdateOp::Blur(n)),
                UpdateOp::InitialTextFocus(n) => out.ops.push(UpdateOp::InitialTextFocus(n)),
                UpdateOp::WindowCommand(cmd) => out.ops.push(UpdateOp::WindowCommand(cmd)),
            }
        }
        out
    }

    pub fn merge(&mut self, other: Self) {
        self.ops.extend(other.ops);
        self.consumed |= other.consumed;
        self.rebuild |= other.rebuild;
        self.ime_changed |= other.ime_changed;
        self.a11y_changed |= other.a11y_changed;
        self.long_press |= other.long_press;
        self.dismiss_menu |= other.dismiss_menu;
        self.surfaces_dismissed.extend(other.surfaces_dismissed);
        self.button_press |= other.button_press;
        self.tap_vetoed |= other.tap_vetoed;
        self.pointer_tick = self.pointer_tick.into_iter().chain(other.pointer_tick).min();
        if other.capture != CaptureAction::None {
            self.capture = other.capture;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_a_field_is_not_a_focus_request_on_touch_primary_hosts() {
        for (input, initial) in [(crate::PrimaryInput::Mouse, Some(NodeId(2))), (crate::PrimaryInput::Touch, None)] {
            let mut update = Update::<()>::consumed().with_initial_text_focus(NodeId(2)).with_ime_changed();
            update.resolve_initial_focus(input);
            assert_eq!(update.last_focus(), initial);
            assert!(update.rebuild && update.ime_changed);
            let mut direct = Update::<()>::consumed().with_focus(NodeId(2));
            direct.resolve_initial_focus(input);
            assert_eq!(direct.last_focus(), Some(NodeId(2)));
        }
    }

    #[test]
    fn flat_map_preserves_original_and_expanded_operation_order_and_flags() {
        let input = Update::ignored().with_focus(NodeId(1)).with_intent(2u8)
            .with_effect(Effect::CancelFling(crate::ScrollAreaKey(1))).with_capture().with_ime_changed();
        let mapped = input.flat_map(|id| Update::intent(id as u64).with_focus(NodeId(3)));
        assert!(mapped.consumed && mapped.rebuild && mapped.ime_changed && mapped.requests_capture());
        assert_eq!(mapped.ops, vec![UpdateOp::Focus(NodeId(1)), UpdateOp::Intent(2u64),
            UpdateOp::Focus(NodeId(3)), UpdateOp::Effect(Effect::CancelFling(crate::ScrollAreaKey(1)))]);
        let released = Update::intent(1u8).with_capture().flat_map(|_| Update::<()>::ignored().with_release());
        assert!(released.releases_capture());
    }
}
