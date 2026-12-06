#![cfg(target_arch = "wasm32")]

pub mod canvas;
mod host;

pub use host::start;
