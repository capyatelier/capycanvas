use ctk_runtime::pacing::FrameTarget;
use std::sync::Mutex;

const DEFAULT_PERIOD_NS: u64 = 16_666_667;

struct TimelineState {
    period_ns: u64,
    target: Option<FrameTarget>,
}

pub struct FrameTimeline {
    state: Mutex<TimelineState>,
}

impl Default for FrameTimeline {
    fn default() -> Self {
        Self { state: Mutex::new(TimelineState { period_ns: DEFAULT_PERIOD_NS, target: None }) }
    }
}

impl FrameTimeline {
    pub fn target(&self) -> Option<FrameTarget> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).target
    }

    pub(crate) fn period_ns(&self) -> u64 {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).period_ns
    }

    pub(crate) fn set_period(&self, period_ns: i64) -> bool {
        let Ok(period_ns @ 1_000_000..=1_000_000_000) = u64::try_from(period_ns) else {
            return false;
        };
        let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let changed = state.period_ns != period_ns;
        state.period_ns = period_ns;
        changed
    }

    pub(crate) fn observe(&self, target: FrameTarget) {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).target = Some(target);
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

    #[test]
    fn refresh_rate_change_keeps_observed_target_coherent_and_signals_change() {
        let timeline = FrameTimeline::default();
        assert!(!timeline.set_period(0));
        assert!(timeline.set_period(11_111_111));
        assert!(!timeline.set_period(11_111_111));
        let ninety = frame_time_target(1_000_000_000, timeline.period_ns());
        timeline.observe(ninety);
        assert_eq!(timeline.target(), Some(ninety));

        assert!(timeline.set_period(8_333_333));
        assert_eq!(timeline.period_ns(), 8_333_333);
        assert_eq!(timeline.target(), Some(ninety));

        let one_twenty = frame_time_target(1_011_111_111, timeline.period_ns());
        timeline.observe(one_twenty);
        assert_eq!(timeline.target(), Some(one_twenty));
    }
}
