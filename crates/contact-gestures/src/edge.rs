use std::hash::{Hash, Hasher};

pub const EDGE_REACH: f32 = 36.0;
pub const SCROLLING_EDGE_REACH: f32 = 24.0;
pub const EDGE_GRAB_DISTANCE: f32 = EDGE_REACH / 3.0;
pub const EDGE_GRAB_CATCH_UP_MS: f32 = 150.0;

pub const fn inward_edge_reach(scrolls_along: bool) -> f32 {
    if scrolls_along { SCROLLING_EDGE_REACH } else { EDGE_REACH }
}

pub fn edge_claim(delta: [f32; 2], along: usize, closing_sign: Option<f32>, distance: f32) -> Option<bool> {
    let along = along.min(1);
    let main = delta[along];
    let cross = delta[1 - along].abs();
    let main_abs = main.abs();
    if !main_abs.is_finite() || !cross.is_finite() || !distance.is_finite() {
        return Some(false);
    }
    if main_abs < distance && cross < distance {
        return None;
    }
    let aligned = main_abs >= distance && main_abs >= cross * 2.0;
    let direction_ok = closing_sign.is_none_or(|sign| main * sign > 0.0);
    Some(aligned && direction_ok)
}

pub trait EdgeAxes: Copy {
    fn axes(self) -> [bool; 2];
}

impl EdgeAxes for crate::Axis {
    fn axes(self) -> [bool; 2] { [self == crate::Axis::Horizontal, self == crate::Axis::Vertical] }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeReach<T> {
    pub target: T,
    pub line: [f32; 2],
    pub distance: f32,
}

impl<T> EdgeReach<T> {
    pub fn across(target: T, along: usize, [start, extent]: [f32; 2], [cross, length]: [f32; 2], point: [f32; 2],
        reach: impl FnOnce(bool) -> f32) -> Option<Self> {
        if !(cross..=cross + length).contains(&point[1 - along]) { return None; }
        let low = point[along] < start;
        let distance = if low { start - point[along] } else { (point[along] - start - extent).max(0.) };
        if distance > reach(low) { return None; }
        let mut line = point;
        line[along] = start + extent * 0.5;
        Some(Self { target, line, distance })
    }

    pub fn nearer(a: Option<Self>, b: Option<Self>) -> Option<Self> {
        match (a, b) {
            (Some(a), Some(b)) => Some(if b.distance < a.distance { b } else { a }),
            (a, b) => a.or(b),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeGrab<T> {
    pub origin: [f32; 2],
    pub edges: [Option<EdgeReach<T>>; 2],
    pub corner: Option<EdgeReach<T>>,
    pub must_cross: bool,
    pub claimed: Option<EdgeReach<T>>,
    pub heading: [f32; 2],
    pub caught: [bool; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdgeGrabProgress<T> {
    Pending,
    Claimed(T),
    Abandoned,
}

impl<T: EdgeAxes> EdgeGrab<T> {
    pub fn new(origin: [f32; 2], edges: [Option<EdgeReach<T>>; 2], corner: Option<EdgeReach<T>>) -> Option<Self> {
        (edges.iter().any(Option::is_some) || corner.is_some())
            .then_some(Self { origin, edges, corner, must_cross: false, claimed: None, heading: [0.; 2], caught: [false; 2] })
    }

    pub fn origin(&self) -> [f32; 2] { self.origin }

    pub fn source_revision(&self, revision: u64) -> u64 where T: Hash {
        let mut state = std::collections::hash_map::DefaultHasher::new();
        let stamp = |r: EdgeReach<T>| {
            let axes = r.target.axes();
            (r.target, [0, 1].map(|i| axes[i].then(|| r.line[i].to_bits())))
        };
        (revision, self.must_cross, self.edges.map(|r| r.map(stamp)), self.corner.map(stamp)).hash(&mut state);
        state.finish()
    }

    pub fn resizes(self, axis: impl Into<crate::Axis>) -> bool {
        self.edges[usize::from(axis.into() == crate::Axis::Vertical)].is_some() || self.corner.is_some()
    }

    pub fn track(&mut self, point: [f32; 2]) -> EdgeGrabProgress<T> {
        if let Some(reach) = self.claimed { return EdgeGrabProgress::Claimed(reach.target); }
        let delta = [0, 1].map(|i| point[i] - self.origin[i]);
        let along = usize::from(delta[1].abs() > delta[0].abs());
        let to_cross = self.edges[along].filter(|_| self.must_cross).map(|edge| edge.line[along] - self.origin[along]);
        let aligned = match self.corner {
            Some(_) => (delta[0].hypot(delta[1]) >= EDGE_GRAB_DISTANCE).then_some(true),
            None => edge_claim(delta, along, to_cross, EDGE_GRAB_DISTANCE),
        };
        let Some(aligned) = aligned else { return EdgeGrabProgress::Pending };
        let Some(reach) = self.corner.or(self.edges[along]).filter(|_| aligned) else { return EdgeGrabProgress::Abandoned };
        if to_cross.is_some_and(|gap| delta[along].abs() < gap.abs()) { return EdgeGrabProgress::Pending; }
        self.claimed = Some(reach);
        self.heading = delta.map(f32::signum);
        EdgeGrabProgress::Claimed(reach.target)
    }

    pub fn anchor(self, point: [f32; 2]) -> [f32; 2] {
        let mut grab = self;
        grab.position(point, 0.)
    }

    pub fn position(&mut self, point: [f32; 2], elapsed_ms: f32) -> [f32; 2] {
        let Some(reach) = self.claimed else { return point };
        let t = (elapsed_ms / EDGE_GRAB_CATCH_UP_MS).clamp(0., 1.);
        let eased = 1. - (1. - t).powi(3);
        let axes = reach.target.axes();
        let mut position = point;
        for i in (0..2).filter(|i| axes[*i]) {
            self.caught[i] |= (point[i] - reach.line[i]) * self.heading[i] >= 0.;
            position[i] = if self.caught[i] { reach.line[i] + (point[i] - reach.line[i]) * eased } else { reach.line[i] };
        }
        position
    }
}

#[derive(Clone, Copy, Debug)]
pub struct EdgeMotion<T> {
    grab: EdgeGrab<T>,
    pub point: [f32; 2],
    start_ns: Option<u64>,
    settled: bool,
}

impl<T: EdgeAxes> EdgeMotion<T> {
    pub fn new(grab: EdgeGrab<T>, point: [f32; 2], time_ns: u64) -> Self {
        Self { grab, point, start_ns: (time_ns != 0).then_some(time_ns), settled: false }
    }
    pub fn moving(&self) -> bool { !self.settled }
    pub fn sample(&mut self, now_ns: u64) -> [f32; 2] {
        if self.settled { return self.grab.position(self.point, EDGE_GRAB_CATCH_UP_MS); }
        if self.start_ns.is_none() && now_ns == 0 { return self.grab.anchor(self.point); }
        let start = *self.start_ns.get_or_insert(now_ns);
        let elapsed_ms = std::time::Duration::from_nanos(now_ns.saturating_sub(start)).as_secs_f32() * 1000.;
        self.settled |= elapsed_ms >= EDGE_GRAB_CATCH_UP_MS;
        self.grab.position(self.point, elapsed_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_claim_checks_distance_two_to_one_ratio_direction_and_finiteness() {
        assert_eq!(edge_claim([0.0, 11.9], 1, Some(1.0), EDGE_GRAB_DISTANCE), None);
        assert_eq!(edge_claim([6.0, 12.0], 1, Some(1.0), EDGE_GRAB_DISTANCE), Some(true));
        assert_eq!(edge_claim([6.1, 12.0], 1, Some(1.0), EDGE_GRAB_DISTANCE), Some(false));
        assert_eq!(edge_claim([0.0, -12.0], 1, Some(1.0), EDGE_GRAB_DISTANCE), Some(false));
        assert_eq!(edge_claim([0.0, -12.0], 1, None, EDGE_GRAB_DISTANCE), Some(true));
        assert_eq!(edge_claim([-12.0, 5.0], 0, Some(-1.0), EDGE_GRAB_DISTANCE), Some(true));
        assert_eq!(edge_claim([12.0, 0.0], 0, Some(-1.0), EDGE_GRAB_DISTANCE), Some(false));
        assert_eq!(edge_claim([f32::NAN, 20.0], 1, None, EDGE_GRAB_DISTANCE), Some(false));
        assert_eq!(edge_claim([0.0, 20.0], 1, None, f32::INFINITY), Some(false));
    }
}
