use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

pub(crate) const DEFAULT_INITIAL_TIME_NS: u64 = 1_000_000_000;
pub(crate) const DEFAULT_REFRESH_HZ: f64 = 120.0;

pub struct SyntheticClock {
    now_ns: AtomicU64,
    period_ns: AtomicU64,
    live: Option<(Instant, u64)>,
}

impl SyntheticClock {
    pub(crate) fn new(initial_ns: u64, refresh_hz: f64) -> Self {
        let clamped_hz = if refresh_hz.is_finite() && refresh_hz >= 1.0 {
            refresh_hz
        } else {
            DEFAULT_REFRESH_HZ
        };
        let period_ns = (1_000_000_000.0 / clamped_hz).round().max(1_000_000.0) as u64;
        Self {
            now_ns: AtomicU64::new(initial_ns.max(1)),
            period_ns: AtomicU64::new(period_ns),
            live: None,
        }
    }

    pub(crate) fn live(mut self) -> Self {
        self.live = Some((Instant::now(), self.now_ns()));
        self
    }

    pub fn now_ns(&self) -> u64 {
        match self.live {
            Some((started, initial_ns)) => initial_ns + started.elapsed().as_nanos() as u64,
            None => self.now_ns.load(Ordering::Acquire),
        }
    }

    pub fn period_ns(&self) -> u64 {
        self.period_ns.load(Ordering::Acquire)
    }

    pub(crate) fn refresh_hz(&self) -> f64 {
        1_000_000_000.0 / self.period_ns().max(1) as f64
    }

    pub fn set_refresh_hz(&self, refresh_hz: f64) {
        if refresh_hz.is_finite() && refresh_hz >= 1.0 {
            let period_ns = (1_000_000_000.0 / refresh_hz).round().max(1_000_000.0) as u64;
            self.period_ns.store(period_ns, Ordering::Release);
        }
    }

    pub fn advance_ns(&self, delta_ns: u64) -> u64 {
        if self.live.is_some() { return self.now_ns(); }
        self.now_ns
            .fetch_add(delta_ns, Ordering::AcqRel)
            .saturating_add(delta_ns)
    }

    pub(crate) fn advance_to(&self, target_ns: u64) -> u64 {
        if self.live.is_some() { return self.now_ns(); }
        let clamped = target_ns.max(1);
        self.now_ns
            .fetch_max(clamped, Ordering::AcqRel)
            .max(clamped)
    }

    pub fn advance_ms(&self, delta_ms: u64) -> u64 {
        self.advance_ns(delta_ms.saturating_mul(1_000_000))
    }

    pub fn advance_frame(&self) -> u64 {
        self.advance_ns(self.period_ns())
    }
}

impl ctk_runtime::platform::RuntimeClock for SyntheticClock {
    fn now_ns(&self) -> u64 {
        SyntheticClock::now_ns(self)
    }
}

impl Default for SyntheticClock {
    fn default() -> Self {
        Self::new(DEFAULT_INITIAL_TIME_NS, DEFAULT_REFRESH_HZ)
    }
}
