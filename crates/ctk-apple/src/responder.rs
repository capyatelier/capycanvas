#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ResponderPresentation {
    immediate: bool,
    requested: bool,
    responder: bool,
    keyboard: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Transition {
    Immediate(bool),
    Responder(bool),
}

impl ResponderPresentation {
    pub(crate) fn request_editing(&mut self, editing: bool) { self.requested = editing; }

    pub(crate) fn keyboard_attached(&mut self, attached: bool) { self.keyboard = attached; }

    pub(crate) fn needs_commit(&self) -> bool {
        let wants_immediate = !(self.requested || self.responder || self.keyboard);
        self.requested != self.responder || self.immediate != wants_immediate
    }

    pub(crate) fn after_commit(&mut self, immediate_expected: bool) -> Option<Transition> {
        if self.immediate && (self.requested || self.responder || self.keyboard) {
            self.immediate = false;
            return Some(Transition::Immediate(false));
        }
        if self.requested != self.responder {
            if immediate_expected { return None; }
            self.responder = self.requested;
            return Some(Transition::Responder(self.responder));
        }
        if !self.immediate && !self.responder && !self.keyboard {
            self.immediate = true;
            return Some(Transition::Immediate(true));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn responder_changes_follow_a_normal_commit_and_keyboard_detach_precedes_immediate_presentation() {
        let mut state = ResponderPresentation::default();
        assert_eq!(state.after_commit(false), Some(Transition::Immediate(true)));
        assert!(!state.needs_commit());
        for _ in 0..3 {
            state.request_editing(true);
            assert!(state.needs_commit());
            assert_eq!(state.after_commit(false), Some(Transition::Immediate(false)));
            assert_eq!(state.after_commit(true), None);
            assert_eq!(state.after_commit(false), Some(Transition::Responder(true)));
            state.keyboard_attached(true);
            assert_eq!(state.after_commit(false), None);
            state.request_editing(false);
            assert_eq!(state.after_commit(false), Some(Transition::Responder(false)));
            assert_eq!(state.after_commit(false), None);
            state.keyboard_attached(false);
            assert_eq!(state.after_commit(false), Some(Transition::Immediate(true)));
            assert!(!state.needs_commit());
        }
    }

    #[test]
    fn hardware_keyboard_and_cancelled_focus_do_not_leave_immediate_presentation_disabled() {
        let mut state = ResponderPresentation::default();
        assert_eq!(state.after_commit(false), Some(Transition::Immediate(true)));
        state.request_editing(true);
        assert_eq!(state.after_commit(false), Some(Transition::Immediate(false)));
        state.request_editing(false);
        assert_eq!(state.after_commit(false), Some(Transition::Immediate(true)));
        state.request_editing(true);
        assert_eq!(state.after_commit(false), Some(Transition::Immediate(false)));
        assert_eq!(state.after_commit(false), Some(Transition::Responder(true)));
        state.request_editing(false);
        assert_eq!(state.after_commit(false), Some(Transition::Responder(false)));
        assert_eq!(state.after_commit(false), Some(Transition::Immediate(true)));
    }
}
