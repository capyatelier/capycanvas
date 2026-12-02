pub mod clock;
pub mod keys;
pub mod protocol;

#[cfg(target_os = "windows")]
pub mod a11y;
#[cfg(target_os = "windows")]
pub mod dcomp;
#[cfg(target_os = "windows")]
pub mod shell;

pub use clock::{Win32Clock, qpc_now_ns, qpc_ticks_to_ns, thread_cpu_ms};
pub use keys::{make_key_press, vk_to_keysym};
pub use protocol::{
    COPYDATA_OPEN_PATHS_TAG, apply_dpi_scale_to_tree_update, decode_open_paths_payload,
    encode_open_paths_payload, instance_window_class, normalize_pen_pressure, place_popup_logical,
    rotation_deg_to_rad, tilt_deg_to_rad,
};

#[cfg(target_os = "windows")]
pub use a11y::{Win32A11yHub, Win32AccessibilityBridge};
#[cfg(target_os = "windows")]
pub use clock::WaitableTimerLoopWaker;
#[cfg(target_os = "windows")]
pub use shell::{
    Win32EmbeddedSurface, Win32RuntimePlatform, try_forward_to_existing_instance,
};
