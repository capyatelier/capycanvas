#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]

mod a11y;
#[cfg(target_arch = "wasm32")]
mod clock;
#[cfg(target_arch = "wasm32")]
mod files;
#[cfg(any(test, target_arch = "wasm32"))]
mod formats;
#[cfg(target_arch = "wasm32")]
mod gpu;
#[cfg(target_arch = "wasm32")]
mod host;
mod ime;
#[cfg(any(test, target_arch = "wasm32"))]
mod languages;
#[cfg(target_arch = "wasm32")]
mod launch;
#[cfg(target_arch = "wasm32")]
mod services;
#[cfg(target_arch = "wasm32")]
mod shell;
#[cfg(target_arch = "wasm32")]
mod workers;

#[cfg(target_arch = "wasm32")]
pub use clock::{WebClock, event_ns, now_ns};
#[cfg(target_arch = "wasm32")]
pub use files::on_launch_files;
#[cfg(target_arch = "wasm32")]
pub use gpu::WebGpu;
#[cfg(target_arch = "wasm32")]
pub use host::{FrameLoopHost, frame_target, wake};
#[cfg(target_arch = "wasm32")]
pub use services::WebServices;
#[cfg(target_arch = "wasm32")]
pub use shell::{WebEmbedded, WebPlatform};
#[cfg(target_arch = "wasm32")]
pub use launch::{launch, report_panics};
#[cfg(target_arch = "wasm32")]
pub use workers::{ctk_run_worker_job, set_glue_url};
