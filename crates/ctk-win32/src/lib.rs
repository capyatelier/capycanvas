#![cfg_attr(not(target_os = "windows"), allow(dead_code))]

pub mod clock;
mod ime;
pub mod keys;
mod mouse_trail;
mod pen_id;
pub mod protocol;
mod transfer;

#[cfg(target_os = "windows")]
pub mod a11y;
#[cfg(target_os = "windows")]
pub mod dcomp;
#[cfg(target_os = "windows")]
mod clipboard;
#[cfg(target_os = "windows")]
mod file_chooser;
#[cfg(target_os = "windows")]
mod instance;
#[cfg(target_os = "windows")]
mod services;
#[cfg(target_os = "windows")]
pub mod shell;

pub use clock::{qpc_now_ns, qpc_ticks_to_ns};
#[cfg(target_os = "windows")]
pub use clock::raise_input_thread;
pub use protocol::SingleInstance;

#[cfg(target_os = "windows")]
pub use instance::{InstanceClaim, claim_or_forward};
#[cfg(target_os = "windows")]
pub use shell::{OpenFileHandler, Win32EmbeddedSurface, Win32RuntimePlatform};
