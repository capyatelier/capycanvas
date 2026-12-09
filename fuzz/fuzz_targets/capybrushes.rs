#![no_main]
use layer_host::brush_files::{BrushJobBudget, classify_prefix, read_capybrushes};
use std::io::Cursor;
use std::sync::atomic::AtomicBool;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if data.len() > 2 * 1024 * 1024 { return; }
    let _ = classify_prefix(&data[..data.len().min(8192)], "fuzz.capybrushes");
    let mut budget = BrushJobBudget::for_process().with_max_bytes(4 * 1024 * 1024);
    let _ = read_capybrushes(&mut Cursor::new(data), &mut budget, &AtomicBool::new(false));
});
