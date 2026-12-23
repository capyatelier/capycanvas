#![cfg(target_arch = "wasm32")]

#[cfg(feature = "bench")]
mod bench;
pub mod canvas;
mod host;

pub use host::start;
