use ctk_runtime::pacing::FrameTarget;
use std::sync::atomic::{AtomicU64, Ordering};

const DEFAULT_PERIOD_NS: u64 = 16_666_667;

pub struct FrameTimeline {
    expected_present_ns: AtomicU64,
    deadline_ns: AtomicU64,
    period_ns: AtomicU64,
}

impl Default for FrameTimeline {
    fn default() -> Self {
        Self { expected_present_ns: AtomicU64::new(0), deadline_ns: AtomicU64::new(0), period_ns: AtomicU64::new(DEFAULT_PERIOD_NS) }
    }
}

impl FrameTimeline {
    pub fn target(&self) -> Option<FrameTarget> {
        let expected_present_ns = self.expected_present_ns.load(Ordering::Acquire);
        (expected_present_ns > 0).then(|| FrameTarget {
            expected_present_ns,
            deadline_ns: self.deadline_ns.load(Ordering::Acquire),
            period_ns: self.period_ns(),
        })
    }

    pub(crate) fn period_ns(&self) -> u64 {
        self.period_ns.load(Ordering::Acquire)
    }

    pub(crate) fn set_period(&self, period_ns: i64) {
        if let Ok(period_ns @ 1_000_000..=1_000_000_000) = u64::try_from(period_ns) {
            self.period_ns.store(period_ns, Ordering::Release);
        }
    }

    pub(crate) fn observe(&self, target: FrameTarget) {
        self.deadline_ns.store(target.deadline_ns, Ordering::Release);
        self.expected_present_ns.store(target.expected_present_ns, Ordering::Release);
    }
}

pub(crate) fn frame_time_target(frame_time_ns: i64, period_ns: u64) -> FrameTarget {
    let frame_time_ns = frame_time_ns.max(0) as u64;
    FrameTarget { expected_present_ns: frame_time_ns + 2 * period_ns, deadline_ns: frame_time_ns + period_ns, period_ns }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_4_choreographer_periods_and_frame_times_become_frame_targets() {
        let timeline = FrameTimeline::default();
        assert_eq!(timeline.target(), None);
        for refused in [-1, 0, 999_999, 1_000_000_001] {
            timeline.set_period(refused);
            assert_eq!(timeline.period_ns(), 16_666_667, "{refused}");
        }
        timeline.set_period(8_333_333);
        let target = frame_time_target(1_000_000_000, timeline.period_ns());
        assert_eq!(target, FrameTarget { expected_present_ns: 1_016_666_666, deadline_ns: 1_008_333_333, period_ns: 8_333_333 });
        timeline.observe(target);
        assert_eq!(timeline.target(), Some(target));
        assert_eq!(frame_time_target(-5, 8_333_333).deadline_ns, 8_333_333);
    }
}
