//! The recovery seam the owner drives. Every call that touches storage is
//! async, so a browser store can answer it; native hosts recover from the
//! released session folders, and a target without storage recovers nothing.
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
    pub const WEB: Self = Self { manifest: "", lock: "", per_window: true };

    pub fn released(platform: layer_ui::Platform) -> Option<Self> {
        match platform {
            layer_ui::Platform::Gtk => Some(Self::GTK),
            layer_ui::Platform::Windows => Some(Self::WINDOWS),
            layer_ui::Platform::Mac | layer_ui::Platform::Ios => Some(Self::APPLE),
            layer_ui::Platform::Android => Some(Self::ANDROID),
            layer_ui::Platform::Web | layer_ui::Platform::WebApple => Some(Self::WEB),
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

pub type Pending<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + 'a>>;

#[cfg(not(target_arch = "wasm32"))]
pub trait SessionThread: Send {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send> SessionThread for T {}
#[cfg(target_arch = "wasm32")]
pub trait SessionThread {}
#[cfg(target_arch = "wasm32")]
impl<T> SessionThread for T {}

pub trait RecoverySession: SessionThread {
    fn stores(&self) -> &SessionStores;
    fn last_screen(&self) -> Option<layer_ui::gallery::ScreenMode> { None }
    fn had_saved_session(&self) -> bool { false }
    fn set_last_screen(&mut self, _screen: Option<layer_ui::gallery::ScreenMode>) {}
    fn next(&self, live: &[&str]) -> RecoveryStep;
    fn begin<'a>(&'a mut self, key: &'a str) -> Pending<'a, Result<RestoreTicket, String>>;
    fn restore<'a>(&'a mut self, ticket: &'a RestoreTicket) -> Pending<'a, Result<Option<Restored>, String>>;
    fn end<'a>(&'a mut self, ticket: &'a RestoreTicket, result: Result<u64, String>) -> Pending<'a, Result<(), String>>;
    fn end_unsaved<'a>(&'a mut self, ticket: &'a RestoreTicket) -> Pending<'a, Result<(), String>>;
    fn choose<'a>(&'a mut self, key: &'a str, choice: RestoreChoice) -> Pending<'a, Result<(), String>>;
    fn checkpoint<'a>(&'a mut self, live: Vec<SessionDrawing>, active: u64, clean_exit: bool, captures: Vec<Capture>) -> Pending<'a, Result<(), String>>;
    fn close<'a>(&'a mut self, key: &'a str) -> Pending<'a, Result<(), String>>;
    fn discard_set_aside<'a>(&'a self, list: &'a Path) -> Pending<'a, Result<(), String>>;
    fn take_warnings(&mut self) -> Vec<String>;
}

pub type Opened = Result<(Box<dyn RecoverySession>, Opening), OpenFailure>;

#[cfg(not(target_arch = "wasm32"))]
pub fn open(sessions: &Path, layout: SessionLayout) -> Pending<'_, Option<Opened>> {
    Box::pin(std::future::ready(Some(crate::session_recovery::open_native(sessions, layout))))
}

#[cfg(target_arch = "wasm32")]
pub fn open(_sessions: &Path, _layout: SessionLayout) -> Pending<'_, Option<Opened>> {
    Box::pin(async { Some(crate::browser_recovery::open().await) })
}

#[cfg(not(target_arch = "wasm32"))]
pub fn sessions(roots: Option<&crate::StorageRoots>) -> Option<PathBuf> { roots.map(crate::StorageRoots::sessions) }

#[cfg(target_arch = "wasm32")]
pub fn sessions(_roots: Option<&crate::StorageRoots>) -> Option<PathBuf> { Some(PathBuf::new()) }
