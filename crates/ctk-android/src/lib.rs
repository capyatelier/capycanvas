#![cfg_attr(not(target_os = "android"), allow(dead_code))]

mod drag;
mod motion;

#[cfg(target_os = "android")]
mod host;
#[cfg(target_os = "android")]
mod looper;
#[cfg(target_os = "android")]
mod shell;

#[cfg(target_os = "android")]
pub use host::NativeWindow;
#[cfg(target_os = "android")]
pub use looper::FrameTimeline;
#[cfg(target_os = "android")]
pub use shell::{AndroidEmbeddedSurface, AndroidRuntimePlatform};
