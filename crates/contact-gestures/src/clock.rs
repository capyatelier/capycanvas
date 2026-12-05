use std::cell::Cell;

#[derive(Default)]
pub struct DeviceMillisClock {
    reference: Cell<Option<(u32, u64)>>,
}

impl DeviceMillisClock {
    pub fn timestamp_ns(&self, ms: u32, receipt_ns: u64, absolute_ns: Option<u64>) -> u64 {
        let (previous, reference_ns) = self.reference.get().unwrap_or((ms, receipt_ns));
        let delta_ms = i64::from(ms.wrapping_sub(previous) as i32);
        let ns = absolute_ns.unwrap_or_else(|| {
            let projected = reference_ns.saturating_add_signed(delta_ms * 1_000_000);
            if delta_ms < 0 { projected } else { projected.min(receipt_ns) }
        });
        if delta_ms >= 0 { self.reference.set(Some((ms, ns))); }
        ns
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_queued_release_and_older_history_keep_device_intervals_across_wrap() {
        let clock = DeviceMillisClock::default();
        let base = 3_000_000_000;
        assert_eq!(clock.timestamp_ns(u32::MAX - 39, base, None), base);
        assert_eq!(clock.timestamp_ns(0, base + 80_000_000, None), base + 40_000_000);
        assert_eq!(clock.timestamp_ns(50, base + 540_000_000, None), base + 90_000_000);
        assert_eq!(clock.timestamp_ns(11, base + 541_000_000, None), base + 51_000_000);
        assert_eq!(clock.timestamp_ns(52, base + 542_000_000, None), base + 92_000_000);
    }
}
