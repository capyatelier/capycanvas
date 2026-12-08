use layer_canvas_host::display_color;
pub mod canvas;
pub mod clock;
pub mod gallery_watch;
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub mod heap;
pub mod photo_reader;
pub mod storage;
pub mod system_status;
pub mod wayland;
