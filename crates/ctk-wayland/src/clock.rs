#[derive(Default)]
pub(crate) struct WaylandEventClock(contact_gestures::DeviceMillisClock);

impl WaylandEventClock {
    pub(crate) fn timestamp_ns(&self, ms: u32, receipt_ns: u64) -> u64 {
        let receipt_ms = receipt_ns / 1_000_000;
        let age_ms = (receipt_ms as u32).wrapping_sub(ms);
        let bucket = (age_ms < 10_000 && u64::from(age_ms) <= receipt_ms).then(|| {
            let start_ns = (receipt_ms - u64::from(age_ms)) * 1_000_000;
            start_ns.saturating_add(999_999).min(receipt_ns)
        });
        self.0.timestamp_ns(ms, receipt_ns, bucket)
    }
}
