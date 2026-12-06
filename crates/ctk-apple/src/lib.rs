#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
mod a11y;
#[cfg(target_os = "macos")]
mod appkit;
#[cfg(target_vendor = "apple")]
mod clock;
mod drop;
#[cfg(target_vendor = "apple")]
mod layers;
#[cfg(target_os = "macos")]
mod menu_bar;
#[cfg(target_vendor = "apple")]
mod native;
#[cfg(target_vendor = "apple")]
mod pasteboard;
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
mod fingers;
#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
mod gestures;
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
mod insets;
#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
mod pencil;
#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
mod pacing;
#[cfg(target_vendor = "apple")]
mod presented;
#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
mod services;
#[cfg(target_vendor = "apple")]
mod shell;
#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
mod text_input;
#[cfg(target_os = "ios")]
mod uikit;
#[cfg(target_vendor = "apple")]
mod vsync;

#[cfg(target_os = "macos")]
pub use appkit::{run_app, terminate_app};
#[cfg(target_os = "macos")]
pub use menu_bar::{MenuBarItem, MenuBarSource, MenuKey, install_menu_bar};
#[cfg(target_os = "ios")]
pub use uikit::{run_app, terminate_app};
#[cfg(target_vendor = "apple")]
pub use clock::{thread_cpu_ms, uptime_ns};
#[cfg(target_vendor = "apple")]
pub use presented::{PresentationFeedback, PresentedSink};
pub use services::on_opened_files;
#[cfg(target_vendor = "apple")]
pub use shell::{AppleEmbeddedSurface, AppleRuntimePlatform};
#[cfg(target_vendor = "apple")]
pub use vsync::DisplayTiming;
