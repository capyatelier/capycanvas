#![no_main]
use layer_host::brush_files::{BrushJobBudget, classify_prefix, detect_brush_format, read_abr};
use std::sync::atomic::AtomicBool;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if data.len() > 2 * 1024 * 1024 { return; }
    let prefix = &data[..data.len().min(8192)];
    let _ = classify_prefix(prefix, "fuzz.abr");
    let _ = detect_brush_format(prefix, "fuzz.abr");
    let _ = psd_format::abr::parse_within(data, 4 * 1024 * 1024);
    let mut budget = BrushJobBudget::for_process().with_max_bytes(4 * 1024 * 1024);
    let _ = read_abr(data, "fuzz.abr", &mut budget, &AtomicBool::new(false));
});
