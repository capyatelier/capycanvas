use ctk_runtime::platform::RuntimeClock;

const ORIGIN_OFFSET_MS: f64 = 1_000.0;

thread_local! {
    static PERFORMANCE: Option<web_sys::Performance> = web_sys::window().and_then(|window| window.performance());
}

pub struct WebClock;

impl RuntimeClock for WebClock {
    fn now_ns(&self) -> u64 {
        now_ns()
    }
}

pub fn now_ns() -> u64 {
    event_ns(PERFORMANCE.with(|performance| performance.as_ref().map_or(0.0, web_sys::Performance::now)))
}

pub fn event_ns(time_stamp_ms: f64) -> u64 {
    ((time_stamp_ms + ORIGIN_OFFSET_MS).max(0.0) * 1_000_000.0) as u64
}
