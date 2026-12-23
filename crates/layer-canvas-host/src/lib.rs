#![cfg_attr(test, allow(unused_must_use))]
#![recursion_limit = "256"]
pub mod clock;
pub mod composed;
pub mod display_color;
pub mod frame_clock;
pub mod frame_record;
pub mod glass;
pub mod pacing;
pub mod render_thread;
pub mod retirement;
pub mod surface;
#[cfg(any(test, feature = "bench"))]
pub mod timing;
pub mod platform;
