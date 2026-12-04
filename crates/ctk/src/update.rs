use accesskit::NodeId;
use ctk_scene::TransformId;

use crate::dispatch::{CaptureAction, Effect};
use crate::window_chrome::WindowCommand;

#[derive(Debug, PartialEq, Eq)]
pub struct PressGrant {
    serial: u32,
}

impl PressGrant {
    pub fn issue(serial: u32) -> Self {
        Self { serial }
    }

    pub const fn serial(&self) -> u32 {
        self.serial
    }
}

#[must_use]
#[derive(Debug)]
pub struct Update<I = ()> {
    pub intents: Vec<I>,
    pub effects: Vec<Effect>,
    pub window_command: Option<WindowCommand>,
    pub focus: Option<NodeId>,
    pub consumed: bool,
    pub(crate) capture: CaptureAction,
}

impl<I> Default for Update<I> {
    fn default() -> Self {
        Self::ignored()
    }
}

impl<I> Update<I> {
    pub const fn ignored() -> Self {
        Self {
            intents: Vec::new(),
            effects: Vec::new(),
            window_command: None,
            focus: None,
            consumed: false,
            capture: CaptureAction::None,
        }
    }

    pub const fn consumed() -> Self {
        Self {
            intents: Vec::new(),
            effects: Vec::new(),
            window_command: None,
            focus: None,
            consumed: true,
            capture: CaptureAction::None,
        }
    }

    pub fn intent(intent: I) -> Self {
        Self { intents: vec![intent], consumed: true, ..Self::ignored() }
    }

    pub fn intents(intents: impl IntoIterator<Item = I>) -> Self {
        let intents: Vec<I> = intents.into_iter().collect();
        let consumed = !intents.is_empty();
        Self { intents, consumed, ..Self::ignored() }
    }

    pub fn with_intent(mut self, intent: I) -> Self {
        self.intents.push(intent);
        self.consumed = true;
        self
    }

    pub fn with_consumed(mut self, consumed: bool) -> Self {
        self.consumed |= consumed;
        self
    }

    pub fn with_capture(mut self) -> Self {
        self.capture = CaptureAction::Request;
        self.consumed = true;
        self
    }

    pub fn with_release(mut self) -> Self {
        self.capture = CaptureAction::Release;
        self
    }

    pub fn with_effect(mut self, effect: Effect) -> Self {
        self.effects.push(effect);
        self
    }

    pub fn with_clear_override_opt(mut self, tx: Option<TransformId>) -> Self {
        if let Some(tx) = tx {
            self.effects.push(Effect::ClearOverride(tx));
        }
        self
    }

    pub fn with_window_command(mut self, cmd: WindowCommand) -> Self {
        self.window_command = Some(cmd);
        self.consumed = true;
        self
    }

    pub fn with_focus(mut self, node: NodeId) -> Self {
        self.focus = Some(node);
        self
    }

    pub fn requests_capture(&self) -> bool {
        self.capture == CaptureAction::Request
    }

    pub fn releases_capture(&self) -> bool {
        self.capture == CaptureAction::Release
    }

    pub fn map<J>(self, f: impl FnMut(I) -> J) -> Update<J> {
        Update {
            intents: self.intents.into_iter().map(f).collect(),
            effects: self.effects,
            window_command: self.window_command,
            focus: self.focus,
            consumed: self.consumed,
            capture: self.capture,
        }
    }

    pub fn merge(&mut self, other: Self) {
        self.intents.extend(other.intents);
        self.effects.extend(other.effects);
        if self.window_command.is_none() {
            self.window_command = other.window_command;
        }
        if other.focus.is_some() {
            self.focus = other.focus;
        }
        self.consumed |= other.consumed;
        if other.capture != CaptureAction::None {
            self.capture = other.capture;
        }
    }
}
