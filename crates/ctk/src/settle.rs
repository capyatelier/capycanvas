use crate::anim::{AnimProp, Curve, SpringParams};

const COAST_STOP_VELOCITY: f32 = 8.0;
const RELEASE_WINDOW_NS: u64 = 50_000_000;
pub const RUBBER_BAND: f32 = 0.55;
pub const CAROUSEL_SPRING: SpringParams = SpringParams::new(1.0, 0.5, 500.0);

pub fn free_spec(spring: SpringParams) -> SettleSpec {
    SettleSpec { free: [f32::MIN, f32::MAX], below: Zone::Free, above: Zone::Free, detents: Vec::new(), snaps: SnapPoints::Range,
        spring, fling_velocity: 0.0, deceleration: 0.0 }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Zone { Free, Resist { max_travel: f32, stiffness: f32 }, Locked }

impl Zone {
    fn give(self, over: f32) -> f32 {
        match self {
            Self::Free => over,
            Self::Resist { max_travel, stiffness } => max_travel * (1.0 - 1.0 / (over * stiffness / max_travel.max(1e-3) + 1.0)),
            Self::Locked => 0.0,
        }
    }

    fn take(self, given: f32) -> f32 {
        match self {
            Self::Free => given,
            Self::Resist { max_travel, stiffness } => (max_travel / (1.0 - (given / max_travel.max(1e-3)).min(0.999)) - max_travel) / stiffness,
            Self::Locked => 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Detent { pub at: f32, pub back: f32, pub target: f32 }

impl Detent {
    fn crossed(self, raw: f32) -> bool { if self.target < self.at { raw < self.at } else { raw > self.at } }
    fn released(self, raw: f32) -> bool { if self.target < self.at { raw > self.back } else { raw < self.back } }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SnapPoints { Range, Points(Vec<f32>) }

#[derive(Clone, Debug, PartialEq)]
pub struct SettleSpec {
    pub free: [f32; 2],
    pub below: Zone,
    pub above: Zone,
    pub detents: Vec<Detent>,
    pub snaps: SnapPoints,
    pub spring: SpringParams,
    pub fling_velocity: f32,
    pub deceleration: f32,
}

impl SettleSpec {
    fn edges(&self) -> [f32; 2] { [self.free[0], self.free[1].max(self.free[0])] }

    pub fn present(&self, raw: f32) -> f32 {
        let [low, high] = self.edges();
        if raw > high { high + self.above.give(raw - high) } else if raw < low { low - self.below.give(low - raw) } else { raw }
    }

    pub fn raw(&self, shown: f32) -> f32 {
        let [low, high] = self.edges();
        if shown > high { high + self.above.take(shown - high) } else if shown < low { low - self.below.take(low - shown) } else { shown }
    }

    fn clamp(&self, offset: f32) -> f32 { let [low, high] = self.edges(); offset.clamp(low, high) }

    fn edge_zone(&self, edge: f32) -> Zone { if edge <= self.edges()[0] { self.below } else { self.above } }

    pub fn target(&self, offset: f32, velocity: f32) -> Option<f32> {
        match &self.snaps {
            SnapPoints::Range => (self.clamp(offset) != offset).then(|| self.clamp(offset)),
            SnapPoints::Points(points) => {
                let nearest = || points.iter().copied().min_by(|a, b| (a - offset).abs().total_cmp(&(b - offset).abs()));
                if velocity.abs() < self.fling_velocity { return nearest(); }
                let ahead = points.iter().copied().filter(|p| (p - offset) * velocity > 0.0);
                ahead.min_by(|a, b| (a - offset).abs().total_cmp(&(b - offset).abs())).or_else(nearest)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Rest(f32),
    Held { offset: f32 },
    Spring { from: f32, target: f32, velocity: f32, start_ns: u64, spring: Curve, settle_ns: u64 },
    Coast { from: f32, velocity: f32, start_ns: u64, deceleration: f32, stop_ns: u64, edge: Option<(u64, f32, f32, Curve)> },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DragSettle { phase: Phase, committed: Option<Detent>, finger: (f32, u64, f32) }

impl Default for DragSettle {
    fn default() -> Self { Self::at(0.0) }
}

impl DragSettle {
    pub fn at(offset: f32) -> Self { Self { phase: Phase::Rest(offset), committed: None, finger: (offset, 0, 0.0) } }

    pub fn is_held(&self) -> bool { matches!(self.phase, Phase::Held { .. }) }
    pub fn committed(&self) -> Option<Detent> { self.committed }

    pub fn press(&mut self, now_ns: u64) -> f32 {
        let offset = self.sample(now_ns);
        (self.phase, self.committed, self.finger) = (Phase::Held { offset }, None, (offset, now_ns, 0.0));
        offset
    }

    pub fn drag(&mut self, spec: &SettleSpec, raw: f32, now_ns: u64, reduced: bool) -> f32 {
        let shown = spec.present(raw);
        let (last, at, velocity) = self.finger;
        let dt = now_ns.saturating_sub(at);
        let velocity = if dt == 0 { velocity } else { velocity * 0.4 + (shown - last) * 1e9 / dt as f32 * 0.6 };
        if dt > 0 { self.finger = (shown, now_ns, velocity); }
        if let Some(detent) = self.committed {
            if !detent.released(raw) { return self.target(); }
            self.committed = None;
        } else if let Some(detent) = spec.detents.iter().copied().find(|detent| detent.crossed(raw)) {
            self.committed = Some(detent);
            self.spring_to(spec, self.sample(now_ns), detent.target, velocity, now_ns, reduced);
            return detent.target;
        }
        self.phase = Phase::Held { offset: shown };
        shown
    }

    pub fn velocity(&self, now_ns: u64) -> f32 {
        let (_, at, velocity) = self.finger;
        if now_ns.saturating_sub(at) > RELEASE_WINDOW_NS { 0.0 } else { velocity }
    }

    pub fn release(&mut self, spec: &SettleSpec, now_ns: u64, reduced: bool) -> f32 {
        if self.committed.take().is_some() {
            if reduced { self.phase = Phase::Rest(self.target()); }
            return self.target();
        }
        let (offset, velocity) = (self.sample(now_ns), self.velocity(now_ns));
        self.settle_from(spec, offset, velocity, now_ns, reduced)
    }

    pub fn settle_from(&mut self, spec: &SettleSpec, offset: f32, velocity: f32, now_ns: u64, reduced: bool) -> f32 {
        self.committed = None;
        match spec.target(offset, velocity) {
            Some(target) => self.spring_to(spec, offset, target, velocity, now_ns, reduced),
            None if spec.snaps == SnapPoints::Range => self.fling(spec, offset, velocity, now_ns, reduced),
            None => self.phase = Phase::Rest(offset),
        }
        self.target()
    }

    pub fn fling(&mut self, spec: &SettleSpec, from: f32, velocity: f32, now_ns: u64, reduced: bool) {
        if velocity.abs() < COAST_STOP_VELOCITY || spec.deceleration <= 0.0 {
            self.phase = Phase::Rest(spec.clamp(from));
            return;
        }
        let k = spec.deceleration;
        let stop_ns = now_ns + ((velocity.abs() / COAST_STOP_VELOCITY).ln() / k * 1e9) as u64;
        let rest = from + velocity / k * (1.0 - COAST_STOP_VELOCITY / velocity.abs());
        let edge = spec.edges().into_iter()
            .filter(|edge| (edge - from) * velocity > 0.0 && (rest - edge) * velocity > 0.0)
            .find_map(|edge| {
                let decay = 1.0 - (edge - from) * k / velocity;
                (decay > 0.0 && decay < 1.0).then(|| {
                    let at = -decay.ln() / k;
                    let carried = if reduced || spec.edge_zone(edge) == Zone::Locked { 0.0 } else { velocity * decay };
                    (now_ns + (at * 1e9) as u64, edge, carried, spec.spring.curve())
                })
            });
        self.phase = Phase::Coast { from, velocity, start_ns: now_ns, deceleration: k, stop_ns, edge };
    }

    pub fn spring_to(&mut self, spec: &SettleSpec, from: f32, target: f32, velocity: f32, now_ns: u64, reduced: bool) {
        let spring = spec.spring.curve();
        let (epsilon, _) = AnimProp::Translation.settle_tolerance();
        let settle = spring.spring_settle_from(from - target, velocity, epsilon).unwrap_or(0.0);
        self.phase = if reduced || settle <= 0.0 { Phase::Rest(target) } else {
            Phase::Spring { from, target, velocity, start_ns: now_ns, spring, settle_ns: (settle * 1e9) as u64 }
        };
    }

    pub fn retarget(&mut self, spec: &SettleSpec, target: f32, now_ns: u64, reduced: bool) {
        if self.target() == target && !self.is_held() { return; }
        let (from, velocity) = (self.sample(now_ns), if self.is_held() { self.velocity(now_ns) } else { self.motion_velocity(now_ns) });
        self.spring_to(spec, from, target, if (target - from) * velocity > 0.0 { velocity } else { 0.0 }, now_ns, reduced);
    }

    pub fn shift(&mut self, spec: &SettleSpec, by: f32, now_ns: u64, reduced: bool) {
        let (from, target, velocity) = (self.sample(now_ns) + by, self.target(), self.motion_velocity(now_ns));
        self.spring_to(spec, from, target, velocity, now_ns, reduced);
    }

    pub fn snap(&mut self, offset: f32) { self.phase = Phase::Rest(offset); }

    pub fn reduced(mut self) -> Self {
        match self.phase {
            Phase::Spring { target, .. } => self.phase = Phase::Rest(target),
            Phase::Coast { edge: Some((at, edge, _, spring)), from, velocity, start_ns, deceleration, stop_ns } =>
                self.phase = Phase::Coast { edge: Some((at, edge, 0.0, spring)), from, velocity, start_ns, deceleration, stop_ns },
            _ => {}
        }
        self
    }

    pub fn is_moving(&self) -> bool { matches!(self.phase, Phase::Spring { .. } | Phase::Coast { .. }) }

    pub fn motion_velocity(&self, now_ns: u64) -> f32 {
        match self.phase {
            Phase::Rest(_) | Phase::Held { .. } => 0.0,
            Phase::Spring { from, target, velocity, start_ns, spring, .. } =>
                spring.spring_state(from - target, velocity, now_ns.saturating_sub(start_ns) as f32 * 1e-9).map_or(0.0, |(_, v)| v),
            Phase::Coast { edge: Some((at, _, carried, spring)), .. } if now_ns >= at =>
                spring.spring_state(0.0, carried, (now_ns - at) as f32 * 1e-9).map_or(0.0, |(_, v)| v),
            Phase::Coast { velocity, start_ns, deceleration, stop_ns, .. } =>
                if now_ns >= stop_ns { 0.0 } else { velocity * (-deceleration * now_ns.saturating_sub(start_ns) as f32 * 1e-9).exp() },
        }
    }

    pub fn target(&self) -> f32 {
        match self.phase {
            Phase::Rest(offset) | Phase::Held { offset, .. } => offset,
            Phase::Spring { target, .. } => target,
            Phase::Coast { edge: Some((_, edge, _, _)), .. } => edge,
            Phase::Coast { from, velocity, deceleration, .. } => from + velocity / deceleration * (1.0 - COAST_STOP_VELOCITY / velocity.abs()),
        }
    }

    pub fn settling(&self, now_ns: u64) -> bool {
        match self.phase {
            Phase::Rest(_) | Phase::Held { .. } => false,
            Phase::Spring { start_ns, settle_ns, .. } => now_ns < start_ns + settle_ns,
            Phase::Coast { edge: Some((at, _, velocity, spring)), .. } => {
                let (epsilon, _) = AnimProp::Translation.settle_tolerance();
                now_ns < at + (spring.spring_settle_from(0.0, velocity, epsilon).unwrap_or(0.0) * 1e9) as u64
            }
            Phase::Coast { stop_ns, .. } => now_ns < stop_ns,
        }
    }

    pub fn sample(&self, now_ns: u64) -> f32 {
        match self.phase {
            Phase::Rest(offset) | Phase::Held { offset, .. } => offset,
            Phase::Spring { from, target, velocity, start_ns, spring, settle_ns } => {
                let elapsed = now_ns.saturating_sub(start_ns);
                if elapsed >= settle_ns { return target; }
                target + spring.spring_state(from - target, velocity, elapsed as f32 * 1e-9).map_or(0.0, |(d, _)| d)
            }
            Phase::Coast { from, velocity, start_ns, deceleration, stop_ns, edge } => {
                if let Some((at, edge, edge_velocity, spring)) = edge && now_ns >= at {
                    let (epsilon, _) = AnimProp::Translation.settle_tolerance();
                    let t = (now_ns - at) as f32 * 1e-9;
                    let settle = spring.spring_settle_from(0.0, edge_velocity, epsilon).unwrap_or(0.0);
                    return if t >= settle { edge } else { edge + spring.spring_state(0.0, edge_velocity, t).map_or(0.0, |(d, _)| d) };
                }
                let t = (now_ns.min(stop_ns).saturating_sub(start_ns)) as f32 * 1e-9;
                from + velocity / deceleration * (1.0 - (-deceleration * t).exp())
            }
        }
    }

    pub fn finish(&mut self, now_ns: u64) -> bool {
        if matches!(self.phase, Phase::Rest(_) | Phase::Held { .. }) || self.settling(now_ns) { return false; }
        self.phase = Phase::Rest(self.target());
        true
    }
}

pub const SWIPE_FLING_VELOCITY: f32 = 300.0;
pub const SWIPE_OVERSHOOT: f32 = 0.1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SwipeSpec { pub travel: f32, pub spring: SpringParams, pub fling_velocity: f32, pub before: Zone }

impl SwipeSpec {
    pub const fn new(travel: f32, spring: SpringParams) -> Self {
        Self { travel, spring, fling_velocity: SWIPE_FLING_VELOCITY, before: Zone::Locked }
    }

    pub fn overshooting(self) -> Self {
        Self { before: Zone::Resist { max_travel: self.travel * SWIPE_OVERSHOOT, stiffness: RUBBER_BAND }, ..self }
    }

    fn settle(&self) -> SettleSpec {
        SettleSpec { free: [0.0, self.travel], below: self.before, above: Zone::Locked, detents: Vec::new(),
            snaps: SnapPoints::Points(vec![0.0, self.travel]), spring: self.spring, fling_velocity: self.fling_velocity, deceleration: 0.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwipeStep { Ignored, Held, Moved, Released(bool) }

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SwipeTrack { settle: DragSettle, origin: Option<f32> }

impl SwipeTrack {
    pub fn accepts(source: crate::PointerSource) -> bool { source.is_touch() }

    pub fn pointer(&mut self, spec: &SwipeSpec, event: &crate::PointerEvent, along: f32, reduced: bool) -> SwipeStep {
        use crate::PointerPhase as P;
        if !self.tracking() { return SwipeStep::Ignored; }
        match event.phase {
            P::Down => SwipeStep::Held,
            P::Move => { self.drag(spec, along, event.now_ns, reduced); SwipeStep::Moved }
            P::Up => {
                self.drag(spec, along, event.now_ns, reduced);
                SwipeStep::Released(self.release(spec, event.now_ns, reduced) == Some(true))
            }
            P::Cancel | P::Leave => {
                self.release(spec, event.now_ns, true);
                SwipeStep::Released(false)
            }
        }
    }

    pub fn press(&mut self, along: f32, now_ns: u64) {
        let offset = self.settle.press(now_ns);
        self.origin = Some(along - offset);
    }

    pub fn drag(&mut self, spec: &SwipeSpec, along: f32, now_ns: u64, reduced: bool) -> bool {
        let Some(origin) = self.origin else { return false };
        self.settle.drag(&spec.settle(), along - origin, now_ns, reduced);
        true
    }

    pub fn release(&mut self, spec: &SwipeSpec, now_ns: u64, reduced: bool) -> Option<bool> {
        self.origin.take()?;
        Some(self.settle.release(&spec.settle(), now_ns, reduced) >= spec.travel)
    }

    pub fn tracking(&self) -> bool { self.origin.is_some() }
    pub fn offset(&self) -> f32 { self.settle.target() }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;

    fn scroll() -> SettleSpec {
        let edge = Zone::Resist { max_travel: 600.0, stiffness: RUBBER_BAND };
        SettleSpec { free: [0.0, 1000.0], below: edge, above: edge, detents: Vec::new(), snaps: SnapPoints::Range,
            spring: SpringParams::new(1.0, 0.5, 500.0), fling_velocity: 400.0, deceleration: 4.2 }
    }

    fn snaps(points: Vec<f32>) -> SettleSpec { SettleSpec { snaps: SnapPoints::Points(points), ..scroll() } }

    fn column() -> SettleSpec {
        SettleSpec { free: [240.0, 480.0], below: Zone::Resist { max_travel: 16.0, stiffness: RUBBER_BAND }, above: Zone::Locked,
            detents: vec![Detent { at: 150.0, back: 200.0, target: 0.0 }], snaps: SnapPoints::Range, ..scroll() }
    }

    fn run(settle: &mut DragSettle, frames: &[u64], start: u64) -> (u64, Vec<f32>) {
        let (mut now, mut path) = (start, Vec::new());
        for step in frames {
            now += step;
            path.push(settle.sample(now));
            if !settle.settling(now) { break; }
        }
        (now, path)
    }

    fn rates() -> [Vec<u64>; 3] {
        let uneven = [7u64, 23, 4, 16, 41, 9, 2, 33, 12, 17].iter().cycle().take(600).map(|step| step * MS / 2).collect();
        [vec![16_666_667; 300], vec![8_333_333; 600], uneven]
    }

    #[test]
    fn a_resist_zone_gives_less_the_further_it_goes_never_past_its_travel_and_inverts() {
        let spec = scroll();
        let shown: Vec<f32> = [0.0, 50.0, 100.0, 200.0, 400.0, 800.0, 4000.0].iter().map(|over| spec.present(1000.0 + over) - 1000.0).collect();
        assert!(shown.windows(2).all(|pair| pair[1] > pair[0]), "the content keeps following the finger: {shown:?}");
        let gains: Vec<f32> = shown.windows(2).zip([50.0, 50.0, 100.0, 200.0, 400.0, 3200.0]).map(|(pair, step)| (pair[1] - pair[0]) / step).collect();
        assert!(gains.windows(2).all(|pair| pair[1] < pair[0]) && gains[0] < 1.0, "each further pixel moves it less: {gains:?}");
        assert!(shown[6] < 600.0, "it never travels past its zone's max travel");
        assert!((spec.present(-120.0) + (spec.present(1120.0) - 1000.0)).abs() < 1e-3, "both edges resist alike");
        for over in [10.0, 300.0, 900.0] { assert!((spec.raw(spec.present(1000.0 + over)) - 1000.0 - over).abs() < 0.01); }
        assert_eq!(spec.present(400.0), 400.0, "a free zone is the finger");
        assert_eq!(column().present(900.0), 480.0, "a locked zone does not move");
    }

    #[test]
    fn release_picks_the_nearest_snap_when_slow_and_the_next_one_ahead_when_flung() {
        let spec = snaps(vec![0.0, 80.0, 200.0]);
        assert_eq!(spec.target(50.0, 0.0), Some(80.0));
        assert_eq!(spec.target(30.0, 100.0), Some(0.0), "a slow release goes to the nearest snap");
        assert_eq!(spec.target(30.0, 600.0), Some(80.0), "a fling goes to the next snap in its direction");
        assert_eq!(spec.target(70.0, -600.0), Some(0.0));
        assert_eq!(spec.target(100.0, 600.0), Some(200.0));
        assert_eq!(spec.target(260.0, 600.0), Some(200.0), "past the last snap a fling settles on it");
        let mut settle = DragSettle::at(0.0);
        settle.press(0);
        for (i, at) in [10.0, 22.0, 34.0].iter().enumerate() { settle.drag(&spec, *at, (i as u64 + 1) * 10 * MS, false); }
        assert_eq!(settle.release(&spec, 31 * MS, false), 80.0, "the drag's own velocity picks the snap");
    }

    #[test]
    fn springs_reach_their_snap_within_the_analytic_settle_time_at_any_frame_rate() {
        let spec = snaps(vec![0.0, 80.0]);
        let mut paths = Vec::new();
        for frames in rates() {
            let mut settle = DragSettle::at(0.0);
            settle.spring_to(&spec, 30.0, 80.0, 900.0, 0, false);
            let settle_ns = (spec.spring.curve().spring_settle_from(30.0 - 80.0, 900.0, 0.25).unwrap() * 1e9) as u64;
            let (end, path) = run(&mut settle, &frames, 0);
            assert!(end >= settle_ns && end - settle_ns <= frames.iter().copied().max().unwrap(), "settles at {settle_ns} ns, not {end}");
            assert_eq!(settle.sample(end), 80.0);
            assert!(path.iter().all(|x| *x <= 80.0 + 0.25), "a critically damped spring never passes its snap: {path:?}");
            paths.push([30, 90, 160].map(|t| { let mut probe = DragSettle::at(0.0); probe.spring_to(&spec, 30.0, 80.0, 900.0, 0, false); probe.sample(t * MS) }));
        }
        assert!(paths.windows(2).all(|pair| pair[0] == pair[1]), "the spring is solved from elapsed time");
    }

    #[test]
    fn a_fling_into_a_resisting_edge_carries_its_speed_into_the_overshoot_and_returns_without_oscillating() {
        let spec = scroll();
        for frames in rates() {
            let mut settle = DragSettle::at(900.0);
            settle.fling(&spec, 900.0, 3000.0, 0, false);
            let (end, path) = run(&mut settle, &frames, 0);
            let peak = path.iter().copied().fold(f32::MIN, f32::max);
            assert!(peak > 1000.0 + 5.0, "the fling's speed carries past the edge: {peak}");
            let after = path.iter().position(|x| *x == peak).unwrap();
            assert!(path[after..].windows(2).all(|pair| pair[1] <= pair[0] + 1e-3) && path[after..].iter().all(|x| *x >= 1000.0 - 0.25),
                "it returns to the edge without bouncing back past it");
            assert_eq!(settle.sample(end), 1000.0);
            assert!(!settle.settling(end));
        }
        let mut inside = DragSettle::at(100.0);
        inside.fling(&spec, 100.0, 300.0, 0, false);
        assert!(inside.target() < 1000.0 && (inside.sample(10_000 * MS) - inside.target()).abs() < 1e-3, "a fling that stops short coasts to rest");
    }

    #[test]
    fn a_column_gives_a_little_below_its_minimum_commits_closed_at_the_crossover_mid_drag_and_reopens_only_past_its_hysteresis() {
        let spec = column();
        let mut settle = DragSettle::at(300.0);
        settle.press(0);
        let mut t = 0;
        let mut drag = |settle: &mut DragSettle, raw: f32| { t += 8 * MS; (settle.drag(&spec, raw, t, false), t) };
        let gives: Vec<f32> = [240.0, 220.0, 190.0, 160.0, 151.0].iter().map(|raw| 240.0 - drag(&mut settle, *raw).0).collect();
        assert!(gives.windows(2).all(|pair| pair[1] > pair[0]) && gives.iter().all(|give| *give < 16.0), "a heavy, limited give below the minimum: {gives:?}");
        assert_eq!(settle.committed(), None);
        let (closing, at) = drag(&mut settle, 149.0);
        assert_eq!((closing, settle.committed().map(|d| d.target)), (0.0, Some(0.0)), "crossing the crossover commits while the finger is still down");
        assert!(settle.settling(at) && settle.sample(at) > 200.0, "the column springs closed from where it was shown");
        assert_eq!(drag(&mut settle, 190.0).0, 0.0, "dragging back inside the hysteresis band keeps it committed");
        let (reopened, _) = drag(&mut settle, 205.0);
        assert!(settle.committed().is_none() && reopened > 220.0, "dragging back past the hysteresis point reopens it: {reopened}");
        let (_, at) = drag(&mut settle, 140.0);
        assert_eq!(settle.release(&spec, at + MS, false), 0.0, "a release while committed closes it");
    }

    #[test]
    fn low_motion_snaps_releases_and_edge_overshoot_while_a_drag_still_follows_the_finger() {
        let spec = scroll();
        let mut settle = DragSettle::at(0.0);
        settle.press(0);
        assert!(settle.drag(&spec, -150.0, 10 * MS, true) < 0.0, "overdrag still shows under low motion");
        assert_eq!(settle.release(&spec, 11 * MS, true), 0.0);
        assert_eq!((settle.sample(11 * MS), settle.settling(11 * MS)), (0.0, false));
        settle.fling(&spec, 900.0, 3000.0, 20 * MS, true);
        let path: Vec<f32> = (0..200).map(|i| settle.sample(20 * MS + i * 5 * MS)).collect();
        assert!(path.iter().all(|x| *x <= 1000.0) && *path.last().unwrap() == 1000.0, "a low motion fling stops at the edge without overshoot");
    }
}
