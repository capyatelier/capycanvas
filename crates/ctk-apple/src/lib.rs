#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
mod a11y;
#[cfg(target_os = "macos")]
mod appkit;
#[cfg(target_vendor = "apple")]
mod clock;
#[cfg(target_vendor = "apple")]
mod device_status;
#[cfg(target_vendor = "apple")]
mod errors;
#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
mod display;
mod drop;
#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
mod gallery_fs;
#[cfg(target_vendor = "apple")]
mod layers;
#[cfg(target_os = "macos")]
mod menu_bar;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod menu_role;
#[cfg(target_vendor = "apple")]
mod native;
#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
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
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
mod placement;
#[cfg(target_vendor = "apple")]
mod presented;
#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
mod services;
#[cfg(target_vendor = "apple")]
mod shell;
#[cfg(any(target_os = "ios", test))]
mod system_overlays;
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
pub use menu_role::MenuRole;
#[cfg(target_os = "ios")]
pub use uikit::{is_ipad, run_app, terminate_app};
#[cfg(target_vendor = "apple")]
pub use clock::{raise_input_thread, thread_cpu_ms, uptime_ns, wait_until_uptime_ns};
#[cfg(target_vendor = "apple")]
pub use device_status::{InternalBattery, internal_battery, local_time_text, thermal_state};
#[cfg(target_vendor = "apple")]
pub use presented::{PresentationFeedback, PresentedSink};
pub use display::{DisplayColor, DisplaySample};
pub use gallery_fs::{
    AppleCloudStatus, BOOKMARK_TOKEN_PREFIX, classify_cloud_status, decode_bookmark_token,
    encode_bookmark_token, should_use_icloud_container,
};
#[cfg(target_vendor = "apple")]
pub use gallery_fs::{
    bundle_identifier, bundle_resource_dir, create_folder_bookmark, icloud_documents_dir, probe_cloud_status,
    resolve_folder_bookmark, start_cloud_download, watch_gallery_dirs,
};
pub use services::on_opened_files;
#[cfg(target_vendor = "apple")]
pub use shell::{AppleEmbeddedSurface, AppleRuntimePlatform};
#[cfg(target_vendor = "apple")]
pub use vsync::DisplayTiming;
