use ctk_runtime::pacing::FrameTarget;

pub(crate) const FALLBACK_PERIOD_NS: u64 = 16_666_667;

pub(crate) fn seconds_to_ns(seconds: f64) -> u64 {
    (seconds.max(0.0) * 1_000_000_000.0).round() as u64
}

pub(crate) fn display_link_target(timestamp_s: f64, target_timestamp_s: f64) -> FrameTarget {
    let period_ns = seconds_to_ns(target_timestamp_s - timestamp_s);
    let period_ns = if (1_000_000..=100_000_000).contains(&period_ns) { period_ns } else { FALLBACK_PERIOD_NS };
    let expected_present_ns = seconds_to_ns(target_timestamp_s);
    FrameTarget { expected_present_ns, deadline_ns: expected_present_ns, period_ns }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_4_display_link_timestamps_become_frame_targets_with_a_fallback_period() {
        assert_eq!(display_link_target(10.0, 10.008_333_333),
            FrameTarget { expected_present_ns: 10_008_333_333, deadline_ns: 10_008_333_333, period_ns: 8_333_333 });
        assert_eq!(display_link_target(10.0, 10.0).period_ns, FALLBACK_PERIOD_NS);
        assert_eq!(display_link_target(10.0, 10.5).period_ns, FALLBACK_PERIOD_NS);
        assert_eq!(display_link_target(10.0, 9.9), FrameTarget { expected_present_ns: 9_900_000_000, deadline_ns: 9_900_000_000, period_ns: FALLBACK_PERIOD_NS });
    }
}
