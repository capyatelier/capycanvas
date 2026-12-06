use ctk_runtime::platform::RuntimeClock;

fn clock_ns(clock: libc::clockid_t) -> u64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    if unsafe { libc::clock_gettime(clock, &mut time) } != 0 {
        return 0;
    }
    (time.tv_sec.max(0) as u64).saturating_mul(1_000_000_000).saturating_add(time.tv_nsec.max(0) as u64)
}

pub fn uptime_ns() -> u64 {
    clock_ns(libc::CLOCK_UPTIME_RAW)
}

pub fn thread_cpu_ms() -> f64 {
    clock_ns(libc::CLOCK_THREAD_CPUTIME_ID) as f64 / 1_000_000.0
}

pub(crate) fn seconds_to_ns(seconds: f64) -> u64 {
    (seconds.max(0.0) * 1_000_000_000.0).round() as u64
}

pub(crate) struct AppleClock;

impl RuntimeClock for AppleClock {
    fn now_ns(&self) -> u64 {
        uptime_ns()
    }
}
