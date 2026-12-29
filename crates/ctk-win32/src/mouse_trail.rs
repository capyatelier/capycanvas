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

pub(crate) fn times_between(begin_ns: u64, now_ns: u64, count: usize) -> impl Iterator<Item = u64> {
    let step = now_ns.saturating_sub(begin_ns) / (count as u64 + 1);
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
        assert_eq!(times_between(100, 500, 3).collect::<Vec<_>>(), [200, 300, 400]);
        assert_eq!(times_between(100, 500, 0).count(), 0);
    }
}
