use layer_core::ProjectLimits;
use layer_psd::{PsdImportLimits, Source, import_psd_source, limits::estimate_import_bytes};
use psd_format::{
    PsdFile,
    builder::{PixelData, PsdBuilder},
    compression::Compression,
    header::Version,
};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::AtomicBool;

struct PeakAlloc;

thread_local! {
    static TRACKING: Cell<bool> = const { Cell::new(false) };
    static LIVE: Cell<i64> = const { Cell::new(0) };
    static PEAK: Cell<i64> = const { Cell::new(0) };
}

fn record(delta: i64) {
    let _ = TRACKING.try_with(|tracking| {
        if tracking.get() {
            let live = LIVE.with(|live| {
                live.set(live.get() + delta);
                live.get()
            });
            PEAK.with(|peak| peak.set(peak.get().max(live)));
        }
    });
}

unsafe impl GlobalAlloc for PeakAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record(layout.size() as i64);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        record(-(layout.size() as i64));
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        record(layout.size() as i64);
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        record(new_size as i64 - layout.size() as i64);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOC: PeakAlloc = PeakAlloc;

fn peak_heap_bytes<R>(run: impl FnOnce() -> R) -> (R, u64) {
    LIVE.with(|live| live.set(0));
    PEAK.with(|peak| peak.set(0));
    TRACKING.with(|tracking| tracking.set(true));
    let result = run();
    TRACKING.with(|tracking| tracking.set(false));
    (result, PEAK.with(Cell::get).max(0) as u64)
}

#[test]
fn raw_merged_image_import_stays_within_the_memory_it_checked() {
    let (width, height) = (256u32, 4096u32);
    let mut seed = 0x9E37_79B9u32;
    let pixels = (0..width * height)
        .flat_map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let [r, g, b, _] = seed.to_le_bytes();
            [r, g, b, 255]
        })
        .collect();
    let mut builder = PsdBuilder::new(width, height).version(Version::Psb).compression(Compression::Raw);
    builder.composite(PixelData::Rgba8(pixels));
    let bytes = builder.to_bytes().unwrap();
    let budget = estimate_import_bytes(&PsdFile::from_bytes(&bytes).unwrap());
    let limits = PsdImportLimits {
        project: ProjectLimits { raster_bytes: budget, ..ProjectLimits::for_import() },
        ..PsdImportLimits::default()
    };
    let source = Source::new(bytes);
    let (outcome, peak) =
        peak_heap_bytes(|| import_psd_source(source, "raw.psb", &limits, &AtomicBool::new(false)).map(drop));
    outcome.expect("the import fits the budget it checked");
    assert!(peak <= budget, "the import peaked at {peak} bytes, over the {budget} it checked");
}
