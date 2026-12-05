use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct CountingAlloc;

thread_local! {
    static ALLOC_TRACKING: Cell<bool> = const { Cell::new(false) };
    static ALLOC_COUNT: Cell<usize> = const { Cell::new(0) };
}

fn record_alloc() {
    let _ = ALLOC_TRACKING.try_with(|active| {
        if active.get() {
            let _ = ALLOC_COUNT.try_with(|count| count.set(count.get() + 1));
        }
    });
}

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record_alloc();
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        record_alloc();
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        record_alloc();
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static TEST_ALLOC: CountingAlloc = CountingAlloc;

struct AllocGuard;

impl Drop for AllocGuard {
    fn drop(&mut self) {
        ALLOC_TRACKING.with(|active| active.set(false));
    }
}

pub(crate) fn count_heap_allocs<R>(f: impl FnOnce() -> R) -> (R, usize) {
    ALLOC_COUNT.with(|count| count.set(0));
    ALLOC_TRACKING.with(|active| active.set(true));
    let guard = AllocGuard;
    let result = f();
    drop(guard);
    let count = ALLOC_COUNT.with(Cell::get);
    (result, count)
}
