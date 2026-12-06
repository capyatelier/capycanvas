use crate::platform::Job;
use crate::state::{CompMsg, CompSender, RuntimeCore, ShellUiMsg, ShellUiSender};
use std::sync::Mutex;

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

#[derive(Default)]
pub struct BackgroundFlush {
    holds: Mutex<Vec<Job>>,
}

impl BackgroundFlush {
    pub fn hold(&self, release: Job) {
        self.holds.lock().unwrap().push(release);
    }

    pub fn release(&self) {
        let holds = std::mem::take(&mut *self.holds.lock().unwrap());
        for release in holds {
            release();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::BackgroundFlush;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn mob_2_background_holds_end_once_when_the_owner_releases_them() {
        let flush = BackgroundFlush::default();
        let ended = Arc::new(AtomicUsize::new(0));
        for _ in 0..2 {
            let ended = Arc::clone(&ended);
            flush.hold(Box::new(move || { ended.fetch_add(1, Ordering::SeqCst); }));
        }
        assert_eq!(ended.load(Ordering::SeqCst), 0);
        flush.release();
        flush.release();
        assert_eq!(ended.load(Ordering::SeqCst), 2);
    }
}
