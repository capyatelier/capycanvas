use crate::state::{CompMsg, CompSender, RuntimeCore, ShellUiMsg, ShellUiSender};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Lifecycle {
    #[default]
    Active,
    Inactive,
    Hidden,
    Suspended,
}

impl Lifecycle {
    pub const fn presents(self) -> bool {
        matches!(self, Self::Active | Self::Inactive)
    }

    pub(crate) const fn from_raw(raw: u8) -> Self {
        match raw {
            0 => Self::Active,
            1 => Self::Inactive,
            2 => Self::Hidden,
            _ => Self::Suspended,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryPressure {
    Moderate,
    Critical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlatformEvent {
    Lifecycle(Lifecycle),
    MemoryPressure(MemoryPressure),
}

impl PlatformEvent {
    pub fn publish(self, shared: &RuntimeCore, comp_tx: &CompSender, ui_tx: &ShellUiSender) {
        if let Self::Lifecycle(state) = self {
            if !shared.shell.set_lifecycle(state) {
                return;
            }
            let _ = comp_tx.send(CompMsg::Lifecycle(state));
        }
        ui_tx.send(ShellUiMsg::Platform(self));
    }
}
