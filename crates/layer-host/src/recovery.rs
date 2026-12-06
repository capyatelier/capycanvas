//! The recovery seam the owner drives. Native hosts recover from the
//! released session folders; a target without that storage recovers nothing.
use crate::session_stores::{CapturePreparation, SessionStores};
use layer_ui::session_recovery::{RecoveryStep, RestoreChoice, RestoreTicket, SessionCapture, SessionDrawing, SessionRestore, SessionStamp};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionLayout { pub manifest: &'static str, pub lock: &'static str, pub per_window: bool }

impl SessionLayout {
    pub const GTK: Self = Self { manifest: ".json", lock: ".lock", per_window: false };
    pub const WINDOWS: Self = Self { manifest: "session.json", lock: "owner.lock", per_window: true };
    pub const APPLE: Self = Self { manifest: "window.json", lock: ".lock", per_window: true };
    pub const ANDROID: Self = Self { manifest: "session.json", lock: "owner.lock", per_window: true };

    pub fn released(platform: layer_ui::Platform) -> Option<Self> {
        match platform {
            layer_ui::Platform::Gtk => Some(Self::GTK),
            layer_ui::Platform::Windows => Some(Self::WINDOWS),
            layer_ui::Platform::Mac | layer_ui::Platform::Ios => Some(Self::APPLE),
            layer_ui::Platform::Android => Some(Self::ANDROID),
            layer_ui::Platform::Web => None,
        }
    }

    pub fn manifest_path(self, packed: &Path, key: &str) -> PathBuf {
        if self.per_window { packed.join(key).join(self.manifest) } else { packed.join(format!("{key}{}", self.manifest)) }
    }
    pub fn lock_path(self, packed: &Path, key: &str) -> PathBuf {
        if self.per_window { packed.join(key).join(self.lock) } else { packed.join(format!("{key}{}", self.lock)) }
    }
    pub fn stores_path(self, packed: &Path, key: &str) -> PathBuf {
        if self.per_window { packed.join(key) } else { packed.to_path_buf() }
    }
}

#[derive(Debug)]
pub struct Notice { pub path: PathBuf, pub error: String }

#[derive(Debug, Default)]
pub struct Opening { pub set_aside: Vec<Notice>, pub unreadable: Vec<Notice>, pub others: usize }

#[derive(Debug)]
pub struct OpenFailure { pub error: String, pub opening: Opening }

pub struct Restored { pub drawing: SessionDrawing, pub restore: Box<SessionRestore>, pub recovered: bool }

pub struct Capture { pub drawing: SessionDrawing, pub capture: SessionCapture, pub stamp: SessionStamp, pub prepare: Option<CapturePreparation> }

pub trait RecoverySession: Send {
    fn stores(&self) -> &SessionStores;
    fn next(&self, live: &[&str]) -> RecoveryStep;
    fn begin(&mut self, key: &str) -> Result<RestoreTicket, String>;
    fn restore(&mut self, ticket: &RestoreTicket) -> Result<Restored, String>;
    fn end(&mut self, ticket: &RestoreTicket, result: Result<u64, String>) -> Result<(), String>;
    fn choose(&mut self, key: &str, choice: RestoreChoice) -> Result<(), String>;
    fn checkpoint(&mut self, live: Vec<SessionDrawing>, active: u64, clean_exit: bool, captures: Vec<Capture>) -> Result<(), String>;
    fn close(&mut self, key: &str) -> Result<(), String>;
    fn discard_set_aside(&self, list: &Path) -> Result<(), String>;
    fn take_warnings(&mut self) -> Vec<String>;
}

pub type Opened = Result<(Box<dyn RecoverySession>, Opening), OpenFailure>;

#[cfg(not(target_arch = "wasm32"))]
pub fn open(sessions: &Path, layout: SessionLayout) -> Option<Opened> {
    Some(crate::session_recovery::open_native(sessions, layout))
}

#[cfg(target_arch = "wasm32")]
pub fn open(_sessions: &Path, _layout: SessionLayout) -> Option<Opened> {
    None
}
