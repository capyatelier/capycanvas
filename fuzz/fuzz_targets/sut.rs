#![no_main]
use layer_host::brush_files::{BrushJobBudget, classify_prefix, detect_brush_format, read_sut};
use std::sync::atomic::AtomicBool;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if data.len() > 2 * 1024 * 1024 { return; }
    let prefix = &data[..data.len().min(8192)];
    let _ = classify_prefix(prefix, "fuzz.sut");
    let _ = detect_brush_format(prefix, "fuzz.sutg");
    let mut budget = BrushJobBudget::for_process().with_max_bytes(4 * 1024 * 1024);
    let _ = read_sut(data, "fuzz.sutg", None, &mut budget, &AtomicBool::new(false));
});
