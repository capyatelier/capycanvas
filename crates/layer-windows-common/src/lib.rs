#![deny(unsafe_op_in_unsafe_fn)]
pub mod photo_reader;
pub mod storage;
#[cfg(target_os = "windows")]
pub mod canvas;
