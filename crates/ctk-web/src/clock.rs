use ctk_runtime::platform::{HostFrame, RuntimeClock};

thread_local! {
    static PERFORMANCE: Option<web_sys::Performance> = web_sys::window().and_then(|window| window.performance());
}

pub struct WebClock;

impl RuntimeClock for WebClock {
    fn now_ns(&self) -> u64 {
        now_ns()
    }

    fn host_frame(&self) -> Option<HostFrame> {
        Some(crate::host::host_frame())
    }
}

pub fn now_ns() -> u64 {
    event_ns(PERFORMANCE.with(|performance| performance.as_ref().map_or(0.0, web_sys::Performance::now)))
}

pub fn event_ns(time_stamp_ms: f64) -> u64 {
    crate::pointer::checked_event_ns(time_stamp_ms).unwrap_or(0)
}
