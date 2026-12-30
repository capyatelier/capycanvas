#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TrailPoint {
    pub screen: [i32; 2],
    pub time_ms: u32,
}

impl TrailPoint {
    pub(crate) fn from_history(x: i32, y: i32, time_ms: u32) -> Self {
        Self { screen: [x, y].map(|value| i32::from(value as i16)), time_ms }
    }
}

pub(crate) fn skipped_points(routed: TrailPoint, newest_first: &[TrailPoint]) -> Vec<TrailPoint> {
    let fresh = newest_first
        .iter()
        .take_while(|point| **point != routed && point.time_ms.wrapping_sub(routed.time_ms) as i32 >= 0)
        .count();
    newest_first[..fresh].iter().skip(1).rev().copied().collect()
}

const SYSTEM_TICK_NS: u64 = 16_000_000;

pub(crate) fn latest_made_ns(tick_ns: u64, now_ns: u64) -> u64 {
    tick_ns.saturating_add(SYSTEM_TICK_NS).min(now_ns)
}

pub(crate) fn times_between(routed_ns: u64, first_tick_ns: u64, end_ns: u64, count: usize) -> impl Iterator<Item = u64> {
    let begin_ns = routed_ns.max(first_tick_ns.saturating_sub(SYSTEM_TICK_NS));
    let step = end_ns.saturating_sub(begin_ns) / (count as u64 + 1);
    (1..=count as u64).map(move |index| begin_ns + step * index)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trail(points: &[(i32, i32, u32)]) -> Vec<TrailPoint> {
        points.iter().map(|&(x, y, time_ms)| TrailPoint::from_history(x, y, time_ms)).collect()
    }

    #[test]
    fn points_moved_since_the_last_routed_one_return_in_the_order_they_were_made() {
        let history = trail(&[(50, 5, 32), (40, 4, 32), (30, 3, 16), (20, 2, 16), (10, 1, 0)]);
        assert_eq!(skipped_points(history[3], &history), [history[2], history[1]]);
        assert_eq!(skipped_points(history[1], &history), []);
        assert_eq!(skipped_points(history[0], &history), [], "a repeated message moves nothing");
    }

    #[test]
    fn a_trail_longer_than_the_history_stops_at_points_older_than_the_last_routed_one() {
        let history = trail(&[(50, 5, 4), (40, 4, u32::MAX - 3), (30, 3, u32::MAX - 19)]);
        let routed = TrailPoint::from_history(35, 3, u32::MAX - 10);
        assert_eq!(skipped_points(routed, &history), [history[1]]);
    }

    #[test]
    fn history_left_of_and_above_the_first_monitor_is_negative() {
        assert_eq!(TrailPoint::from_history(65_436, 65_535, 1).screen, [-100, -1]);
    }

    #[test]
    fn skipped_points_are_spread_between_the_routed_ones() {
        const MS: u64 = 1_000_000;
        let times = |routed, first_tick, end, count| times_between(routed * MS, first_tick * MS, end * MS, count).map(|ns| ns / MS).collect::<Vec<_>>();
        assert_eq!(times(100, 90, 140, 3), [110, 120, 130]);
        assert_eq!(times(100, 90, 140, 0), []);
        assert_eq!(times(100, 516, 540, 3), [510, 520, 530], "a rest before the first point stays a rest");
        assert_eq!(times(100, 108, 108, 3), [102, 104, 106], "one clock tick covers several points");
    }

    #[test]
    fn a_press_that_waited_leaves_time_for_the_points_after_it() {
        const MS: u64 = 1_000_000;
        assert_eq!(latest_made_ns(100 * MS, 105 * MS), 105 * MS);
        let press = latest_made_ns(100 * MS, 180 * MS);
        assert_eq!(press, 116 * MS);
        let points: Vec<_> = times_between(press, 116 * MS, 180 * MS, 3).collect();
        assert_eq!(points, [132 * MS, 148 * MS, 164 * MS]);
    }
}
