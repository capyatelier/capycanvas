#![cfg_attr(test, allow(unused_must_use))]
#![recursion_limit = "256"]
pub mod app;
pub mod capy_app;
pub mod owner;
pub mod owner_state;
#[cfg(any(test, feature = "bench"))]
pub mod bench;
mod crash_report;
mod file_delivery;
mod filter_previews;
mod fonts;
mod late_files;
mod tile_images;
mod text_layout;
mod waveform;
mod pixel_work;
mod proof_work;
mod stroke_recording;
mod system_status;
mod brush_textures;

pub use app::{CanvasHostInit, GpuApp, LaunchArgs, MenuActionSender, launch_args};
#[cfg(not(target_arch = "wasm32"))]
pub use app::ForwardedOpens;
#[cfg(any(test, feature = "bench"))]
pub use app::BenchArgs;
pub use layer_ui_kit::components::header::SystemStatus;
pub use ctk::WindowControlOrder;
pub use ctk_runtime::services::FileHandle;
pub use layer_host::{DeviceFonts, PackagedFileError, PackagedFiles, StorageRoots, photo_reader::{Decoder as PhotoDecoder, LayeredDecoder as PhotoLayeredDecoder, PreviewDecoder as PhotoPreviewDecoder}};
pub use layer_host::SettingsStore;
pub use layer_host::gallery::GalleryBackend;
#[cfg(not(target_arch = "wasm32"))]
pub use layer_host::gallery::{GalleryFolderRoot, NativeGalleryBackend, ThumbnailCache};
pub use layer_workspace::HostStore;
pub use capy_app::{
    CapyAction, CapyActionSink, CapyContentSink, CapyCtkApp, CapyGpuFactory, CapySharedState,
    CapyUiEvent, CapyUiMsg, FrameClockAdapter, GalleryFileHandle, GalleryWatchGuard, GalleryWatchWake, HostServices,
    LaunchProbeInfo, headless_pen_device_info, screen_info,
    wayland_pen_device_info, win32_pen_device_info,
};
pub use owner::{OwnerInit, OwnerSender, owner_channel, saved_launch_settings, start_owner_loop};
pub use owner::observe_file_in_worker;
pub use owner_state::{
    OwnerMsg, OwnerQuery, dark_theme_from_env, dark_theme_override_from_env,
};

#[cfg(test)]
pub(crate) fn test_job_lane() -> ctk_runtime::platform::JobLane {
    use ctk_runtime::platform::LoopHost;
    ctk_runtime::platform::ThreadLoopHost::default().job_lane("capy-pixels").unwrap()
}

#[cfg(test)]
pub(crate) fn test_memory_budget() -> layer_core::MemoryBudget {
    const GIB: u64 = 1024 * 1024 * 1024;
    layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts {
        total_bytes: Some(16 * GIB),
        available_bytes: Some(12 * GIB),
        ..Default::default()
    })
}

#[cfg(test)]
pub(crate) fn blank_test_session<R: layer_render::CanvasRenderer>(
    renderer: R,
    viewport: [u32; 2],
    platform: layer_ui::Platform,
    localization: std::sync::Arc<layer_ui::Localizer>,
) -> Result<layer_ui::UiSession<R>, String> {
    layer_ui::UiSession::blank_on_screen(renderer, viewport, platform, localization, None, test_memory_budget())
}
