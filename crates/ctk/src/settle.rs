use crate::anim::{AnimProp, Curve, SpringParams};

const RELEASE_LEAD_MAX_NS: u64 = 25_000_000;
const RELEASE_MOVE_EPSILON: f32 = 1e-4;
const VELOCITY_SAMPLES: usize = 20;
const VELOCITY_HORIZON_NS: u64 = 100_000_000;
const VELOCITY_STOPPED_NS: u64 = 40_000_000;
const SCROLL_FLING_MIN: f32 = 50.0;
pub const SCROLL_FLING_MAX: f32 = 8000.0;
pub const SCROLL_GESTURE_GAP_NS: u64 = 40_000_000;
const DECAY_RUN: usize = 12;
const DECAY_SPAN: usize = 4;
const DECAY_RISE: f32 = 0.04;
const DECAY_DROP: f32 = 0.15;
const SPLINE_DECELERATION: f64 = 0.015 * 9.80665 * 39.37 * 160.0 * 0.84;
const SPLINE: [f64; 101] = spline_positions();
pub const RUBBER_BAND: f32 = 0.55;
pub const TRACKPAD_RUBBER_BAND: f32 = 0.075;
const ELASTIC_AMPLITUDE: f32 = 0.31;
const ELASTIC_RATE: f32 = 20.0 / 1.6;
pub const CAROUSEL_SPRING: SpringParams = SpringParams::new(1.0, 0.5, 500.0);

const fn spline_positions() -> [f64; 101] {
    const fn cubic(a: f64, b: f64, s: f64) -> f64 { 3.0 * s * (1.0 - s) * ((1.0 - s) * a + s * b) + s * s * s }
    let mut table = [1.0; 101];
    let mut index = 1;
    while index < 100 {
        let (mut low, mut high, mut step) = (0.0, 1.0, 0);
        while step < 64 {
            let mid = (low + high) * 0.5;
            if cubic(0.175, 0.35, mid) < index as f64 / 100.0 { low = mid } else { high = mid }
            step += 1;
        }
        table[index] = cubic(0.5, 1.0, (low + high) * 0.5);
        index += 1;
    }
    table[0] = 0.0;
    table
}

fn spline_at(progress: f64) -> (f64, f64) {
    if progress >= 1.0 { return (1.0, 0.0); }
    let at = progress.max(0.0) * 100.0;
    let index = (at as usize).min(99);
    let step = SPLINE[index + 1] - SPLINE[index];
    (SPLINE[index] + (at - index as f64) * step, step * 100.0)
}

fn spline_progress(fraction: f64) -> f64 {
    let index = SPLINE.partition_point(|at| *at <= fraction).clamp(1, 100) - 1;
    (index as f64 + (fraction - SPLINE[index]) / (SPLINE[index + 1] - SPLINE[index])) / 100.0
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReleaseHandoff {
    pub from: [f32; 2],
    pub velocity: [f32; 2],
    pub start_ns: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DragVelocity<const N: usize> {
    times: [u64; VELOCITY_SAMPLES],
    positions: [[f32; N]; VELOCITY_SAMPLES],
    len: usize,
    next: usize,
}

impl<const N: usize> Default for DragVelocity<N> {
    fn default() -> Self { Self { times: [0; VELOCITY_SAMPLES], positions: [[0.0; N]; VELOCITY_SAMPLES], len: 0, next: 0 } }
}

impl<const N: usize> DragVelocity<N> {
    pub(crate) fn start(position: [f32; N], device_ns: u64) -> Self {
        let mut velocity = Self::default();
        velocity.move_to(position, device_ns);
        velocity
    }

    fn newest(&self, back: usize) -> (u64, [f32; N]) {
        let index = (self.next + VELOCITY_SAMPLES - 1 - back) % VELOCITY_SAMPLES;
        (self.times[index], self.positions[index])
    }

    pub(crate) fn move_to(&mut self, position: [f32; N], device_ns: u64) {
        let last = (self.len > 0).then(|| self.newest(0).0);
        if last == Some(device_ns) {
            (self.next, self.len) = ((self.next + VELOCITY_SAMPLES - 1) % VELOCITY_SAMPLES, self.len - 1);
        } else if last.is_some_and(|last| device_ns < last || device_ns - last > VELOCITY_STOPPED_NS) {
            self.len = 0;
        }
        (self.times[self.next], self.positions[self.next]) = (device_ns, position);
        (self.next, self.len) = ((self.next + 1) % VELOCITY_SAMPLES, (self.len + 1).min(VELOCITY_SAMPLES));
    }

    pub(crate) fn velocity_at(&self, device_ns: u64) -> [f32; N] {
        let newest_ns = self.newest(0).0;
        if self.len == 0 || device_ns < newest_ns || device_ns - newest_ns > VELOCITY_STOPPED_NS { return [0.0; N]; }
        let count = (0..self.len).take_while(|&back| newest_ns - self.newest(back).0 <= VELOCITY_HORIZON_NS).count();
        let speed_from_work = |work: f64| work.signum() * (2.0 * work.abs()).sqrt();
        std::array::from_fn(|axis| {
            let work = (1..count).rev().fold(0.0, |work, back| {
                let ((from_ns, from), (to_ns, to)) = (self.newest(back), self.newest(back - 1));
                let speed = (to[axis] as f64 - from[axis] as f64) * 1e9 / (to_ns - from_ns) as f64;
                let work = work + (speed - speed_from_work(work)) * speed.abs();
                if back + 1 == count { 0.5 * work } else { work }
            });
            speed_from_work(work) as f32
        })
    }

    pub(crate) fn release(&self, next: Option<[f32; N]>, shown: [f32; N], device_ns: u64, now_ns: u64) -> ReleaseHandoff {
        let pad = |values: [f32; N]| [0, 1].map(|axis| values.get(axis).copied().unwrap_or(0.0));
        let velocity = self.velocity_at(device_ns);
        if let Some(pos) = next && pos.iter().zip(shown).map(|(a, b)| (a - b) * (a - b)).sum::<f32>().sqrt() > RELEASE_MOVE_EPSILON {
            return ReleaseHandoff { from: pad(pos), velocity: pad(velocity), start_ns: now_ns };
        }
        let lead = if velocity.iter().any(|v| *v != 0.0) { device_ns.saturating_sub(self.newest(0).0).min(RELEASE_LEAD_MAX_NS) } else { 0 };
        ReleaseHandoff { from: pad(shown), velocity: pad(velocity), start_ns: now_ns.saturating_sub(lead) }
    }
}

pub fn free_spec(spring: SpringParams) -> SettleSpec {
    SettleSpec { free: [f32::MIN, f32::MAX], below: Zone::Free, above: Zone::Free, detents: Vec::new(), snaps: SnapPoints::Range,
        spring, fling_velocity: 0.0, first_stop_fling: FirstStopFling::Ordinary, no_overshoot: false }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Zone { Free, Resist { max_travel: f32, stiffness: f32 }, Elastic { max_travel: f32, stiffness: f32 }, Locked }

impl Zone {
    fn give(self, over: f32) -> f32 {
        match self {
            Self::Free => over,
            Self::Resist { max_travel, stiffness } | Self::Elastic { max_travel, stiffness } =>
                max_travel * (1.0 - 1.0 / (over * stiffness / max_travel.max(1e-3) + 1.0)),
            Self::Locked => 0.0,
        }
    }

    fn take(self, given: f32) -> f32 {
        match self {
            Self::Free => given,
            Self::Resist { max_travel, stiffness } | Self::Elastic { max_travel, stiffness } =>
                (max_travel / (1.0 - (given / max_travel.max(1e-3)).min(0.999)) - max_travel) / stiffness,
            Self::Locked => 0.0,
        }
    }

    fn rebound(self, spring: SpringParams, over: f32, velocity: f32) -> (Curve, f32) {
        match self {
            Self::Elastic { .. } => (Curve::critical_spring(ELASTIC_RATE), ELASTIC_AMPLITUDE * velocity - ELASTIC_RATE * over),
            _ => (spring.curve(), velocity),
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
pub enum SnapPoints { Range, Scroll, Points(Vec<f32>) }

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FirstStopFling { Ordinary, At(f32), Never }

#[derive(Clone, Debug, PartialEq)]
pub struct SettleSpec {
    pub free: [f32; 2],
    pub below: Zone,
    pub above: Zone,
    pub detents: Vec<Detent>,
    pub snaps: SnapPoints,
    pub spring: SpringParams,
    pub fling_velocity: f32,
    pub first_stop_fling: FirstStopFling,
    pub no_overshoot: bool,
}

impl SettleSpec {
    pub fn stops(mut points: Vec<f32>, spring: SpringParams, fling_velocity: f32) -> Self {
        points.sort_by(f32::total_cmp);
        let free = points.first().copied().zip(points.last().copied()).map_or([0.0, 0.0], |(first, last)| [first, last]);
        Self {
            free,
            below: Zone::Locked,
            above: Zone::Locked,
            detents: Vec::new(),
            snaps: SnapPoints::Points(points),
            spring,
            fling_velocity,
            first_stop_fling: FirstStopFling::Ordinary,
            no_overshoot: false,
        }
    }

    pub fn flinging_to_first_stop_at(self, velocity: f32) -> Self {
        Self { first_stop_fling: FirstStopFling::At(velocity), ..self }
    }

    pub fn never_flinging_to_first_stop(self) -> Self {
        Self { first_stop_fling: FirstStopFling::Never, ..self }
    }

    pub fn no_overshoot(mut self) -> Self {
        self.no_overshoot = true;
        self
    }

    pub fn with_edges(self, below: Zone, above: Zone) -> Self {
        Self { below, above, ..self }
    }

    pub fn overshooting_below(self, max_travel: f32) -> Self {
        Self { below: Zone::Resist { max_travel, stiffness: RUBBER_BAND }, ..self }
    }

    pub fn overshooting_above(self, max_travel: f32) -> Self {
        Self { above: Zone::Resist { max_travel, stiffness: RUBBER_BAND }, ..self }
    }

    pub fn stop_index(&self, target: f32) -> usize {
        let SnapPoints::Points(points) = &self.snaps else { return 0 };
        points
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| (*a - target).abs().total_cmp(&(*b - target).abs()))
            .map_or(0, |(index, _)| index)
    }

    pub(crate) fn edges(&self) -> [f32; 2] { [self.free[0], self.free[1].max(self.free[0])] }

    pub fn reaches_full(&self, extent: f32) -> bool { extent >= self.edges()[1] - 0.5 }

    pub fn present(&self, raw: f32) -> f32 {
        let [low, high] = self.edges();
        if raw > high { high + self.above.give(raw - high) } else if raw < low { low - self.below.give(low - raw) } else { raw }
    }

    pub fn raw(&self, shown: f32) -> f32 {
        let [low, high] = self.edges();
        if shown > high { high + self.above.take(shown - high) } else if shown < low { low - self.below.take(low - shown) } else { shown }
    }

    fn clamp(&self, offset: f32) -> f32 { let [low, high] = self.edges(); offset.clamp(low, high) }

    fn zone_at(&self, offset: f32) -> Zone {
        let [low, high] = self.edges();
        if offset > high { self.above } else if offset < low { self.below } else { Zone::Free }
    }

    pub fn target(&self, offset: f32, velocity: f32) -> Option<f32> {
        match &self.snaps {
            SnapPoints::Range | SnapPoints::Scroll => (self.clamp(offset) != offset).then(|| self.clamp(offset)),
            SnapPoints::Points(points) => {
                let nearest = || points.iter().copied().min_by(|a, b| (a - offset).abs().total_cmp(&(b - offset).abs()));
                let first = points.first().copied();
                if let FirstStopFling::At(fling) = self.first_stop_fling && -velocity >= fling {
                    return first;
                }
                if velocity.abs() < self.fling_velocity { return nearest(); }
                let ahead = points.iter().copied().filter(|p| (p - offset) * velocity > 0.0);
                ahead.min_by(|a, b| (a - offset).abs().total_cmp(&(b - offset).abs()))
                    .filter(|p| self.first_stop_fling != FirstStopFling::Never || Some(*p) != first)
                    .or_else(nearest)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct SpringRun { from: f32, target: f32, velocity: f32, start_ns: u64, spring: Curve, settle_ns: u64, no_overshoot: bool }

impl SpringRun {
    fn new(spring: Curve, from: f32, target: f32, velocity: f32, start_ns: u64) -> Self {
        Self::with_epsilon(spring, from, target, velocity, start_ns, AnimProp::Translation.settle_tolerance().0, false)
    }

    fn with_epsilon(spring: Curve, from: f32, target: f32, velocity: f32, start_ns: u64, epsilon: f32, no_overshoot: bool) -> Self {
        let settle = spring.spring_settle_from(from - target, velocity, epsilon).unwrap_or(0.0);
        let mut settle_ns = (settle * 1e9) as u64;
        if no_overshoot && let Some(zero) = spring.spring_first_zero(from - target, velocity) {
            let zero_ns = if zero.is_finite() && zero >= 0.0 { (zero as f64 * 1e9).ceil() as u64 } else { u64::MAX };
            settle_ns = settle_ns.min(zero_ns);
        }
        Self { from, target, velocity, start_ns, spring, settle_ns, no_overshoot }
    }

    fn end_ns(&self) -> u64 { self.start_ns.saturating_add(self.settle_ns) }

    fn state(&self, now_ns: u64) -> (f32, f32) {
        let elapsed = now_ns.saturating_sub(self.start_ns);
        if elapsed >= self.settle_ns { return (self.target, 0.0); }
        let d0 = self.from - self.target;
        if self.no_overshoot && elapsed == 0 { return (self.from, self.velocity); }
        let Some((d, v)) = self.spring.spring_state(d0, self.velocity, elapsed as f32 * 1e-9) else {
            return (self.target, 0.0);
        };
        if !self.no_overshoot { return (self.target + d, v); }
        if (d0 > 0.0 && d <= 0.0) || (d0 < 0.0 && d >= 0.0) {
            return (self.target, 0.0);
        }
        if (d0 > 0.0 && d > d0) || (d0 < 0.0 && d < d0) {
            return (self.from, 0.0);
        }
        let (lo, hi) = (self.from.min(self.target), self.from.max(self.target));
        ((self.target + d).clamp(lo, hi), v)
    }

    fn toward(&self, target: f32, now_ns: u64) -> Self {
        let (from, velocity) = self.state(now_ns);
        Self::with_epsilon(self.spring, from, target, carried_toward(from, target, velocity), now_ns, AnimProp::Translation.settle_tolerance().0, self.no_overshoot)
    }
}

fn carried_toward(from: f32, target: f32, velocity: f32) -> f32 { if (target - from) * velocity > 0.0 { velocity } else { 0.0 } }

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Rest(f32),
    Held { offset: f32, at_ns: u64 },
    Spring(SpringRun),
    Coast { from: f32, distance: f32, start_ns: u64, duration_ns: u64, edge: Option<(u64, f32, f32, Curve)> },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DragSettle { phase: Phase, committed: Option<Detent> }

impl Default for DragSettle {
    fn default() -> Self { Self::at(0.0) }
}

impl DragSettle {
    pub fn at(offset: f32) -> Self { Self { phase: Phase::Rest(offset), committed: None } }

    pub fn is_held(&self) -> bool { matches!(self.phase, Phase::Held { .. }) }
    pub fn committed(&self) -> Option<Detent> { self.committed }

    pub fn press_at(&mut self, finger: &mut DragVelocity<1>, device_ns: u64, now_ns: u64) -> f32 {
        let offset = self.sample(now_ns);
        (self.phase, self.committed, *finger) = (Phase::Held { offset, at_ns: now_ns }, None, DragVelocity::start([offset], device_ns));
        offset
    }

    pub fn hold_at(&mut self, offset: f32, now_ns: u64) {
        self.phase = Phase::Held { offset, at_ns: now_ns };
        self.committed = None;
    }

    pub fn drag_at(&mut self, finger: &mut DragVelocity<1>, spec: &SettleSpec, raw: f32, device_ns: u64, now_ns: u64, reduced: bool) -> f32 {
        let shown = spec.present(raw);
        finger.move_to([shown], device_ns);
        if let Some(detent) = self.committed {
            if !detent.released(raw) { return self.target(); }
            self.committed = None;
        } else if let Some(detent) = spec.detents.iter().copied().find(|detent| detent.crossed(raw)) {
            self.committed = Some(detent);
            self.spring_to(spec, self.sample(now_ns), detent.target, finger.velocity_at(device_ns)[0], now_ns, reduced);
            return detent.target;
        }
        self.phase = Phase::Held { offset: shown, at_ns: now_ns };
        shown
    }

    pub fn release_handoff(&self, finger: &DragVelocity<1>, spec: &SettleSpec, raw: Option<f32>, device_ns: u64, now_ns: u64) -> ReleaseHandoff {
        finger.release(raw.map(|value| [spec.present(value)]), [self.sample(now_ns)], device_ns, now_ns)
    }

    pub fn release_at(&mut self, finger: &DragVelocity<1>, spec: &SettleSpec, raw: Option<f32>, device_ns: u64, now_ns: u64, reduced: bool) -> f32 {
        if self.committed.take().is_some() {
            if reduced { self.phase = Phase::Rest(self.target()); }
            return self.target();
        }
        let handoff = self.release_handoff(finger, spec, raw, device_ns, now_ns);
        let start_ns = if spec.no_overshoot
            && spec
                .target(handoff.from[0], handoff.velocity[0])
                .is_some_and(|target| carried_toward(handoff.from[0], target, handoff.velocity[0]) == 0.0)
        {
            now_ns
        } else {
            handoff.start_ns
        };
        self.settle_from(spec, handoff.from[0], handoff.velocity[0], start_ns, reduced)
    }

    pub fn settle_from(&mut self, spec: &SettleSpec, offset: f32, velocity: f32, now_ns: u64, reduced: bool) -> f32 {
        self.committed = None;
        match spec.target(offset, velocity) {
            Some(target) => self.spring_to(spec, offset, target, velocity, now_ns, reduced),
            None if spec.snaps == SnapPoints::Scroll && velocity.abs() > SCROLL_FLING_MIN => self.fling(spec, offset, velocity, now_ns, reduced),
            None => self.phase = Phase::Rest(offset),
        }
        self.target()
    }

    pub fn fling(&mut self, spec: &SettleSpec, from: f32, velocity: f32, now_ns: u64, reduced: bool) {
        if let Some(target) = spec.target(from, velocity) { return self.spring_to(spec, from, target, velocity, now_ns, reduced); }
        let rate = 0.78f64.ln() / 0.9f64.ln();
        let decay = (0.35 * velocity.abs() as f64 / SPLINE_DECELERATION).ln() / (rate - 1.0);
        let (duration, distance) = (decay.exp(), (SPLINE_DECELERATION * (rate * decay).exp()).copysign(velocity as f64));
        let duration_ns = (duration * 1e9) as u64;
        if duration_ns == 0 {
            self.phase = Phase::Rest(from);
            return;
        }
        let (edge, zone) = if distance > 0.0 { (spec.edges()[1], spec.above) } else { (spec.edges()[0], spec.below) };
        let edge = ((from as f64 + distance - edge as f64) * distance > 0.0).then(|| {
            let progress = spline_progress((edge - from) as f64 / distance);
            let (spring, carried) = zone.rebound(spec.spring, 0.0, (distance / duration * spline_at(progress).1) as f32);
            let carried = if reduced || zone == Zone::Locked { 0.0 } else { carried };
            (now_ns + (progress * duration * 1e9) as u64, edge, carried, spring)
        });
        self.phase = Phase::Coast { from, distance: distance as f32, start_ns: now_ns, duration_ns, edge };
    }

    pub fn spring_to(&mut self, spec: &SettleSpec, from: f32, target: f32, velocity: f32, now_ns: u64, reduced: bool) {
        self.spring_with(spec, [from, target], velocity, now_ns, reduced, AnimProp::Translation.settle_tolerance().0);
    }

    fn spring_with(&mut self, spec: &SettleSpec, [from, target]: [f32; 2], velocity: f32, now_ns: u64, reduced: bool, epsilon: f32) {
        let (spring, velocity) = spec.zone_at(from).rebound(spec.spring, from - target, velocity);
        let velocity = if spec.no_overshoot { carried_toward(from, target, velocity) } else { velocity };
        let run = SpringRun::with_epsilon(spring, from, target, velocity, now_ns, epsilon, spec.no_overshoot);
        self.phase = if reduced || run.settle_ns == 0 { Phase::Rest(target) } else { Phase::Spring(run) };
    }

    pub fn retarget(&mut self, finger: Option<&DragVelocity<1>>, spec: &SettleSpec, target: f32, now_ns: u64, reduced: bool) {
        self.retarget_with_epsilon(finger, spec, target, now_ns, reduced, AnimProp::Translation.settle_tolerance().0);
    }

    fn retarget_with_epsilon(&mut self, finger: Option<&DragVelocity<1>>, spec: &SettleSpec, target: f32, now_ns: u64, reduced: bool, epsilon: f32) {
        self.committed = None;
        if self.target() == target && !self.is_held() {
            if reduced { self.phase = Phase::Rest(target); }
            return;
        }
        let (from, velocity, start_ns) = match (finger, self.phase) {
            (Some(finger), Phase::Held { offset, at_ns }) => {
                let handoff = finger.release(None, [offset], finger.newest(0).0 + now_ns.saturating_sub(at_ns), now_ns);
                (handoff.from[0], handoff.velocity[0], handoff.start_ns)
            }
            _ => (self.sample(now_ns), self.motion_velocity(now_ns), now_ns),
        };
        let carried = carried_toward(from, target, velocity);
        let start_ns = if carried != 0.0 { start_ns } else { now_ns };
        self.spring_with(spec, [from, target], carried, start_ns, reduced, epsilon);
    }

    pub fn snap(&mut self, offset: f32) {
        self.committed = None;
        self.phase = Phase::Rest(offset);
    }

    pub fn shift(&mut self, by: f32) {
        match &mut self.phase {
            Phase::Rest(offset) | Phase::Held { offset, .. } => *offset += by,
            Phase::Spring(run) => (run.from, run.target) = (run.from + by, run.target + by),
            Phase::Coast { from, edge, .. } => {
                *from += by;
                if let Some((_, edge, _, _)) = edge { *edge += by; }
            }
        }
    }

    pub fn reduced(mut self) -> Self {
        match &mut self.phase {
            Phase::Spring(run) => self.phase = Phase::Rest(run.target),
            Phase::Coast { edge: Some((_, _, carried, _)), .. } => *carried = 0.0,
            _ => {}
        }
        self
    }

    pub fn is_moving(&self) -> bool { matches!(self.phase, Phase::Spring(_) | Phase::Coast { .. }) }

    pub fn motion_velocity(&self, now_ns: u64) -> f32 {
        match self.phase {
            Phase::Rest(_) | Phase::Held { .. } => 0.0,
            Phase::Spring(run) => run.state(now_ns).1,
            Phase::Coast { edge: Some((at, _, carried, spring)), .. } if now_ns >= at =>
                spring.spring_state(0.0, carried, (now_ns - at) as f32 * 1e-9).map_or(0.0, |(_, v)| v),
            Phase::Coast { distance, start_ns, duration_ns, .. } =>
                (distance as f64 * 1e9 / duration_ns as f64 * spline_at(now_ns.saturating_sub(start_ns) as f64 / duration_ns as f64).1) as f32,
        }
    }

    pub fn target(&self) -> f32 {
        match self.phase {
            Phase::Rest(offset) | Phase::Held { offset, .. } => offset,
            Phase::Spring(run) => run.target,
            Phase::Coast { edge: Some((_, edge, _, _)), .. } => edge,
            Phase::Coast { from, distance, .. } => from + distance,
        }
    }

    pub fn settling(&self, now_ns: u64) -> bool {
        match self.phase {
            Phase::Rest(_) | Phase::Held { .. } => false,
            Phase::Spring(run) => now_ns < run.end_ns(),
            Phase::Coast { edge: Some((at, _, velocity, spring)), .. } => {
                let (epsilon, _) = AnimProp::Translation.settle_tolerance();
                now_ns < at + (spring.spring_settle_from(0.0, velocity, epsilon).unwrap_or(0.0) * 1e9) as u64
            }
            Phase::Coast { start_ns, duration_ns, .. } => now_ns < start_ns + duration_ns,
        }
    }

    pub fn sample(&self, now_ns: u64) -> f32 {
        match self.phase {
            Phase::Rest(offset) | Phase::Held { offset, .. } => offset,
            Phase::Spring(run) => run.state(now_ns).0,
            Phase::Coast { from, distance, start_ns, duration_ns, edge } => {
                if let Some((at, edge, edge_velocity, spring)) = edge && now_ns >= at {
                    let (epsilon, _) = AnimProp::Translation.settle_tolerance();
                    let t = (now_ns - at) as f32 * 1e-9;
                    let settle = spring.spring_settle_from(0.0, edge_velocity, epsilon).unwrap_or(0.0);
                    return if t >= settle { edge } else { edge + spring.spring_state(0.0, edge_velocity, t).map_or(0.0, |(d, _)| d) };
                }
                (from as f64 + distance as f64 * spline_at(now_ns.saturating_sub(start_ns) as f64 / duration_ns as f64).0) as f32
            }
        }
    }

    pub fn finish(&mut self, now_ns: u64) -> bool {
        if matches!(self.phase, Phase::Rest(_) | Phase::Held { .. }) || self.settling(now_ns) { return false; }
        self.phase = Phase::Rest(self.target());
        true
    }
}

fn window_speeds(samples: &[(f32, u64); DECAY_RUN]) -> [f32; DECAY_RUN - DECAY_SPAN] {
    std::array::from_fn(|i| {
        let (from, to) = (samples[i].1, samples[i + DECAY_SPAN].1);
        let travel: f32 = samples[i + 1..=i + DECAY_SPAN].iter().map(|sample| sample.0).sum();
        if to > from { travel * 1e9 / (to - from) as f32 } else { 0.0 }
    })
}

fn decaying(speeds: &[f32]) -> bool {
    speeds[0] > 0.0 && speeds.windows(2).all(|pair| pair[1] <= pair[0] * (1.0 + DECAY_RISE))
        && speeds[speeds.len() - 1] <= speeds[0] * (1.0 - DECAY_DROP)
}

#[derive(Clone, Debug)]
pub struct ScrollTracker {
    travel: [f32; 2],
    input_ns: u64,
    now_ns: u64,
    samples: [(f32, u64); DECAY_RUN],
    velocity: DragVelocity<2>,
    held: bool,
    glide: Option<[f32; 2]>,
}

impl ScrollTracker {
    pub fn begin(origin: [f32; 2], input_ns: u64, now_ns: u64) -> Self {
        Self {
            travel: [0.0; 2], input_ns, now_ns, samples: [(0.0, u64::MAX); DECAY_RUN],
            velocity: DragVelocity::start(origin, input_ns), held: false, glide: None,
        }
    }

    pub fn travel(&self) -> [f32; 2] { self.travel }
    pub fn add_travel(&mut self, delta: [f32; 2]) { self.travel = [self.travel[0] + delta[0], self.travel[1] + delta[1]]; }
    pub fn is_system_glide(&self) -> bool { self.glide.is_some() }
    pub fn release_due_ns(&self) -> Option<u64> { (!self.held).then(|| self.now_ns.saturating_add(SCROLL_GESTURE_GAP_NS)) }
    pub fn last_interval(&self) -> (u64, f32) {
        let [.., (_, before), (travel, at)] = self.samples;
        (at.saturating_sub(before), travel)
    }

    fn sampled(&self, mag: f32, input_ns: u64) -> [(f32, u64); DECAY_RUN] {
        let mut samples = self.samples;
        if samples[DECAY_RUN - 1].1 == input_ns { samples[DECAY_RUN - 1].0 += mag; } else {
            samples.rotate_left(1);
            samples[DECAY_RUN - 1] = (mag, input_ns);
        }
        samples
    }

    pub fn is_new_fingers(&self, delta: [f32; 2], gesture: crate::ScrollGesture, input_ns: u64) -> bool {
        match (gesture, self.glide) {
            (crate::ScrollGesture::Held, _) => true,
            (crate::ScrollGesture::Stream, Some(cap)) => {
                delta[0] * cap[0] + delta[1] * cap[1] < 0.0
                    || window_speeds(&self.sampled(delta[0].hypot(delta[1]), input_ns))[DECAY_RUN - DECAY_SPAN - 1] > cap[0].hypot(cap[1])
            }
            _ => false,
        }
    }

    pub fn observe(&mut self, delta: [f32; 2], gesture: crate::ScrollGesture, input_ns: u64, now_ns: u64) -> bool {
        let new_fingers = self.is_new_fingers(delta, gesture, input_ns);
        (self.input_ns, self.now_ns, self.held) = (input_ns, now_ns, gesture == crate::ScrollGesture::Held);
        let mag = delta[0].hypot(delta[1]);
        if mag == 0.0 { return false; }
        self.samples = self.sampled(mag, input_ns);
        let speeds = window_speeds(&self.samples);
        let cap_speed = speeds.iter().copied().fold(0.0, f32::max) * (1.0 + DECAY_DROP);
        let cap = [delta[0] / mag * cap_speed, delta[1] / mag * cap_speed];
        self.glide = match gesture {
            _ if new_fingers => None,
            crate::ScrollGesture::Momentum => self.glide.or(Some(cap)),
            _ => self.glide.or_else(|| decaying(&speeds).then_some(cap)),
        };
        true
    }

    pub fn record_position(&mut self, position: [f32; 2], input_ns: u64) { self.velocity.move_to(position, input_ns); }

    pub fn advance_delta(&mut self, delta: [f32; 2], input_ns: u64) {
        self.add_travel(delta);
        self.velocity.move_to(self.travel, input_ns);
    }

    pub fn release(&self, shown: [f32; 2], now_ns: u64) -> ReleaseHandoff {
        let mut handoff = self.velocity.release(None, shown, self.input_ns, now_ns);
        if self.glide.is_some() { handoff.velocity = [0.0; 2]; }
        handoff
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ScrollCoast {
    settle: DragSettle,
    dir: [f32; 2],
    sampled: f32,
}

impl ScrollCoast {
    pub fn start(velocity: [f32; 2], start_ns: u64, now_ns: u64) -> Option<Self> {
        let raw_speed = velocity[0].hypot(velocity[1]);
        if !raw_speed.is_finite() || raw_speed <= 0.0 { return None; }
        let dir = [velocity[0] / raw_speed, velocity[1] / raw_speed];
        let spec = SettleSpec {
            free: [0.0, f32::MAX], below: Zone::Free, above: Zone::Free, detents: Vec::new(),
            snaps: SnapPoints::Scroll, spring: CAROUSEL_SPRING, fling_velocity: 0.0,
            first_stop_fling: FirstStopFling::Ordinary, no_overshoot: false,
        };
        let mut settle = DragSettle::at(0.0);
        settle.settle_from(&spec, 0.0, raw_speed.min(SCROLL_FLING_MAX), start_ns, false);
        settle.settling(now_ns).then_some(Self { settle, dir, sampled: 0.0 })
    }

    pub fn step(&mut self, now_ns: u64) -> ([f32; 2], bool) {
        let next = self.settle.sample(now_ns);
        let delta = next - self.sampled;
        self.sampled = next;
        let finished = self.settle.finish(now_ns);
        ([self.dir[0] * delta, self.dir[1] * delta], !finished && self.settle.is_moving())
    }

    pub fn target_distance(&self) -> f32 { self.settle.target() }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlideSpec {
    pub bounds: Option<[[f32; 2]; 2]>,
    pub deceleration: f32,
    pub max_speed: f32,
    pub stop_speed: f32,
    pub rebound: f32,
}

impl GlideSpec {
    pub const FREE: Self = Self { bounds: None, deceleration: 0.0, max_speed: 0.0, stop_speed: 0.0, rebound: 0.0 };

    pub fn clamp(&self, point: [f32; 2]) -> [f32; 2] {
        let Some([lo, hi]) = self.bounds else { return point };
        [0, 1].map(|axis| if lo[axis] > hi[axis] { (lo[axis] + hi[axis]) * 0.5 } else { point[axis].clamp(lo[axis], hi[axis]) })
    }

    fn cap_velocity(&self, velocity: [f32; 2]) -> [f32; 2] {
        let speed = velocity[0].hypot(velocity[1]);
        if self.max_speed > 0.0 && speed > self.max_speed {
            let scale = self.max_speed / speed;
            [velocity[0] * scale, velocity[1] * scale]
        } else {
            velocity
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct GlideSegment {
    from: [f32; 2],
    velocity: [f32; 2],
    start_ns: u64,
    end_ns: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum GlidePhase {
    Rest([f32; 2]),
    Held([f32; 2]),
    Coast { segments: [GlideSegment; 4], count: u8, deceleration: f32, target: [f32; 2] },
    Spring([SpringRun; 2]),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DragGlide {
    phase: GlidePhase,
    finger: DragVelocity<2>,
}

impl DragGlide {
    pub fn at(position: [f32; 2]) -> Self {
        Self { phase: GlidePhase::Rest(position), finger: DragVelocity::start(position, 0) }
    }

    pub fn is_held(&self) -> bool { matches!(self.phase, GlidePhase::Held(_)) }
    pub fn is_moving(&self) -> bool { matches!(self.phase, GlidePhase::Coast { .. } | GlidePhase::Spring(_)) }

    pub fn press_at(&mut self, device_ns: u64, now_ns: u64) -> [f32; 2] {
        let position = self.sample(now_ns);
        self.phase = GlidePhase::Held(position);
        self.finger = DragVelocity::start(position, device_ns);
        position
    }

    pub fn drag_at(&mut self, spec: &GlideSpec, raw: [f32; 2], device_ns: u64, _now_ns: u64) -> [f32; 2] {
        let shown = spec.clamp(raw);
        self.finger.move_to(shown, device_ns);
        self.phase = GlidePhase::Held(shown);
        shown
    }

    pub fn release_at(&mut self, spec: &GlideSpec, raw: Option<[f32; 2]>, device_ns: u64, now_ns: u64, reduced: bool) -> ReleaseHandoff {
        let shown = spec.clamp(self.sample(now_ns));
        let next = raw.map(|point| spec.clamp(point));
        let mut handoff = self.finger.release(next, shown, device_ns, now_ns);
        let held = self.finger.newest(0).1;
        let pinned = |axis: usize| spec.bounds.is_some_and(|[lo, hi]| held[axis] <= lo[axis] || held[axis] >= hi[axis]);
        handoff.velocity = if reduced { [0.0; 2] } else { spec.cap_velocity([0, 1].map(|axis| if pinned(axis) { 0.0 } else { handoff.velocity[axis] })) };
        self.glide_from(spec, handoff.from, handoff.velocity, handoff.start_ns, reduced);
        handoff
    }

    pub fn glide_from(&mut self, spec: &GlideSpec, from: [f32; 2], velocity: [f32; 2], start_ns: u64, reduced: bool) {
        let mut pos = spec.clamp(from);
        let mut vel = if reduced { [0.0; 2] } else { spec.cap_velocity(velocity) };
        let k = spec.deceleration;
        let stop = spec.stop_speed.max(1e-3);
        if reduced || k <= 0.0 || vel[0].hypot(vel[1]) < stop {
            self.phase = GlidePhase::Rest(pos);
            return;
        }
        let empty = GlideSegment { from: pos, velocity: [0.0; 2], start_ns, end_ns: start_ns };
        let mut segments = [empty; 4];
        let mut count = 0usize;
        let mut t0 = start_ns;
        let mut target = pos;
        while count < segments.len() {
            if let Some([lo, hi]) = spec.bounds {
                for axis in 0..2 {
                    if lo[axis] >= hi[axis] {
                        vel[axis] = 0.0;
                    } else if (pos[axis] >= hi[axis] && vel[axis] > 0.0)
                        || (pos[axis] <= lo[axis] && vel[axis] < 0.0)
                    {
                        vel[axis] *= -spec.rebound;
                        if vel[axis].abs() < 1e-3 { vel[axis] = 0.0; }
                    }
                }
            }
            let speed = vel[0].hypot(vel[1]);
            if speed < stop { break; }
            let stop_s = (speed / stop).ln() / k;
            let rest = [0, 1].map(|axis| pos[axis] + vel[axis] / k * (1.0 - stop / speed));
            let hit = if let Some([lo, hi]) = spec.bounds {
                let mut earliest: Option<(f32, usize, f32)> = None;
                for axis in 0..2 {
                    if lo[axis] >= hi[axis] { continue; }
                    let edge = if vel[axis] > 0.0 && rest[axis] > hi[axis] { Some(hi[axis]) }
                        else if vel[axis] < 0.0 && rest[axis] < lo[axis] { Some(lo[axis]) }
                        else { None };
                    if let Some(edge) = edge {
                        let decay = 1.0 - (edge - pos[axis]) * k / vel[axis];
                        if decay > 0.0 && decay < 1.0 {
                            let dt = -decay.ln() / k;
                            if dt < stop_s && earliest.is_none_or(|(best, _, _)| dt < best) {
                                earliest = Some((dt, axis, edge));
                            }
                        }
                    }
                }
                earliest
            } else { None };
            match hit {
                Some((dt, axis, edge)) => {
                    let decay = (-k * dt).exp();
                    let end_ns = t0.saturating_add((dt * 1e9) as u64);
                    segments[count] = GlideSegment { from: pos, velocity: vel, start_ns: t0, end_ns };
                    count += 1;
                    pos = [0, 1].map(|i| pos[i] + vel[i] / k * (1.0 - decay));
                    pos[axis] = edge;
                    pos = spec.clamp(pos);
                    vel = [vel[0] * decay, vel[1] * decay];
                    vel[axis] *= -spec.rebound;
                    if vel[axis].abs() < 1e-3 { vel[axis] = 0.0; }
                    target = pos;
                    t0 = end_ns;
                }
                None => {
                    let end_ns = t0.saturating_add((stop_s * 1e9) as u64);
                    segments[count] = GlideSegment { from: pos, velocity: vel, start_ns: t0, end_ns };
                    count += 1;
                    target = spec.clamp(rest);
                    break;
                }
            }
        }
        self.phase = if count == 0 {
            GlidePhase::Rest(target)
        } else {
            GlidePhase::Coast { segments, count: count as u8, deceleration: k, target }
        };
    }

    pub fn spring_from(&mut self, ReleaseHandoff { from, velocity, start_ns }: ReleaseHandoff, target: [f32; 2], spring: SpringParams, reduced: bool) {
        let curve = spring.curve();
        self.spring_runs([0, 1].map(|axis| SpringRun::new(curve, from[axis], target[axis], velocity[axis], start_ns)), reduced);
    }

    fn spring_runs(&mut self, runs: [SpringRun; 2], reduced: bool) {
        self.phase = if reduced || runs.iter().all(|run| run.settle_ns == 0) { GlidePhase::Rest(runs.map(|run| run.target)) } else { GlidePhase::Spring(runs) };
    }

    pub fn retarget(&mut self, target: [f32; 2], now_ns: u64, reduced: bool) {
        match self.phase {
            GlidePhase::Spring(runs) if runs.map(|run| run.target) != target =>
                self.spring_runs([0, 1].map(|axis| runs[axis].toward(target[axis], now_ns)), reduced),
            GlidePhase::Rest(_) => self.phase = GlidePhase::Rest(target),
            _ => {}
        }
    }

    pub fn target(&self) -> [f32; 2] {
        match self.phase {
            GlidePhase::Rest(pos) | GlidePhase::Held(pos) => pos,
            GlidePhase::Coast { target, .. } => target,
            GlidePhase::Spring(runs) => runs.map(|run| run.target),
        }
    }

    pub fn end_ns(&self) -> u64 {
        match self.phase {
            GlidePhase::Coast { segments, count, .. } if count > 0 => segments[count as usize - 1].end_ns,
            GlidePhase::Spring(runs) => runs[0].end_ns().max(runs[1].end_ns()),
            _ => 0,
        }
    }

    pub fn settling(&self, now_ns: u64) -> bool {
        match self.phase {
            GlidePhase::Coast { segments, count, .. } => count > 0 && now_ns < segments[count as usize - 1].end_ns,
            GlidePhase::Spring(runs) => runs.iter().any(|run| now_ns < run.end_ns()),
            GlidePhase::Rest(_) | GlidePhase::Held(_) => false,
        }
    }

    pub fn sample(&self, now_ns: u64) -> [f32; 2] {
        match self.phase {
            GlidePhase::Rest(pos) | GlidePhase::Held(pos) => pos,
            GlidePhase::Spring(runs) => runs.map(|run| run.state(now_ns).0),
            GlidePhase::Coast { segments, count, deceleration, target } => {
                let slice = &segments[..count as usize];
                if slice.is_empty() || now_ns >= slice[slice.len() - 1].end_ns {
                    return target;
                }
                let seg = slice.iter().find(|seg| now_ns < seg.end_ns).unwrap_or(&slice[slice.len() - 1]);
                let t = now_ns.saturating_sub(seg.start_ns) as f32 * 1e-9;
                let factor = (1.0 - (-deceleration * t).exp()) / deceleration;
                [seg.from[0] + seg.velocity[0] * factor, seg.from[1] + seg.velocity[1] * factor]
            }
        }
    }

    pub fn finish(&mut self, now_ns: u64) -> bool {
        if !self.is_moving() || self.settling(now_ns) { return false; }
        self.phase = GlidePhase::Rest(self.target());
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SwipeStep {
    Ignored,
    Held,
    Moved,
    Released { target: f32, index: usize },
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeReveal {
    settle: DragSettle,
    open: bool,
}

impl Default for EdgeReveal {
    fn default() -> Self { Self::new(false) }
}

impl EdgeReveal {
    pub fn new(open: bool) -> Self {
        Self { settle: DragSettle::at(if open { 1.0 } else { 0.0 }), open }
    }

    pub fn set_open(&mut self, open: bool, spring: SpringParams, now_ns: u64, reduced: bool) {
        self.open = open;
        let target = if open { 1.0 } else { 0.0 };
        self.settle.retarget_with_epsilon(
            None,
            &free_spec(spring),
            target,
            now_ns,
            reduced,
            AnimProp::Opacity.settle_tolerance().0,
        );
    }

    pub fn sample(&self, now_ns: u64) -> f32 { self.settle.sample(now_ns) }
    pub fn settling(&self, now_ns: u64) -> bool { self.settle.settling(now_ns) }
    pub fn finish(&mut self, now_ns: u64) -> bool { self.settle.finish(now_ns) }
    pub fn is_open(&self) -> bool { self.open }
    pub fn settle(&self) -> DragSettle { self.settle }
}

const EDGE_BACK_WIDTH: f32 = 28.0;
const EDGE_BACK_PICKUP: f32 = 0.75;
const EDGE_BACK_FLICK_DISTANCE: f32 = 12.0;
const EDGE_BACK_COMMIT: f32 = 56.0;
const EDGE_BACK_FLING_VELOCITY: f32 = 300.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdgeBackStep {
    Ignored,
    Tracking,
    Claimed,
    Dragging,
    Committed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum EdgeBackState {
    #[default]
    Idle,
    Armed { id: u64, origin: [f32; 2], rtl: bool, velocity: DragVelocity<1>, pickup: f32, until_ns: u64 },
    Claimed { id: u64, origin: [f32; 2], rtl: bool, velocity: DragVelocity<1> },
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EdgeBackTrack {
    state: EdgeBackState,
}

impl EdgeBackTrack {
    pub fn reset(&mut self) {
        self.state = EdgeBackState::Idle;
    }

    pub fn is_armed(&self) -> bool {
        matches!(self.state, EdgeBackState::Armed { .. })
    }

    pub fn is_claimed(&self) -> bool {
        matches!(self.state, EdgeBackState::Claimed { .. })
    }

    pub fn is_active(&self) -> bool {
        !matches!(self.state, EdgeBackState::Idle)
    }

    pub fn progress(&self, pos: [f32; 2], viewport_width: f32) -> f32 {
        match self.state {
            EdgeBackState::Claimed { origin, rtl, .. } => {
                let inward = if rtl { origin[0] - pos[0] } else { pos[0] - origin[0] };
                (inward / (viewport_width * 0.5).max(EDGE_BACK_COMMIT)).clamp(0.0, 1.0)
            }
            _ => 0.0,
        }
    }

    pub fn pointer(&mut self, event: &crate::PointerEvent, enabled: bool, rtl: bool, lead_inset: f32) -> EdgeBackStep {
        self.pointer_in(event, enabled, |pos, width| {
            let zone = lead_inset.max(0.0) + EDGE_BACK_WIDTH;
            let near = if rtl { pos[0] >= width - zone } else { pos[0] <= zone };
            near.then_some(rtl)
        })
    }

    pub fn pointer_both_edges(
        &mut self,
        event: &crate::PointerEvent,
        enabled: bool,
        insets: [f32; 2],
        blocked: impl FnOnce([f32; 2]) -> bool,
    ) -> EdgeBackStep {
        self.pointer_in(event, enabled, |pos, width| {
            if blocked(pos) { return None; }
            let left = insets[0].max(0.0) + EDGE_BACK_WIDTH;
            let right = insets[1].max(0.0) + EDGE_BACK_WIDTH;
            if pos[0] <= left {
                Some(false)
            } else if pos[0] >= width - right {
                Some(true)
            } else {
                None
            }
        })
    }

    fn pointer_in(
        &mut self,
        event: &crate::PointerEvent,
        enabled: bool,
        edge_for_down: impl FnOnce([f32; 2], f32) -> Option<bool>,
    ) -> EdgeBackStep {
        use crate::PointerPhase as P;
        let crate::PointerSource::Touch { id } = event.source else {
            if event.phase == P::Down {
                self.state = EdgeBackState::Idle;
            }
            return EdgeBackStep::Ignored;
        };
        match event.phase {
            P::Down => {
                if !matches!(self.state, EdgeBackState::Idle) {
                    let was_claimed = self.is_claimed();
                    self.state = EdgeBackState::Idle;
                    return if was_claimed { EdgeBackStep::Cancelled } else { EdgeBackStep::Ignored };
                }
                if !enabled || event.viewport[0] <= 0.0 {
                    return EdgeBackStep::Ignored;
                }
                if let Some(rtl) = edge_for_down(event.pos, event.viewport[0]) {
                    self.state = EdgeBackState::Armed {
                        id,
                        origin: event.pos,
                        rtl,
                        velocity: DragVelocity::start([event.pos[0]], event.device_ns),
                        pickup: event.policy.slop * EDGE_BACK_PICKUP,
                        until_ns: event.device_ns.saturating_add(event.policy.hold_ns()),
                    };
                    EdgeBackStep::Tracking
                } else {
                    EdgeBackStep::Ignored
                }
            }
            P::Move => match self.state {
                EdgeBackState::Idle => EdgeBackStep::Ignored,
                EdgeBackState::Armed { id: tracked, .. } | EdgeBackState::Claimed { id: tracked, .. } if tracked != id => {
                    EdgeBackStep::Ignored
                }
                EdgeBackState::Armed { id, origin, rtl, mut velocity, pickup, until_ns } => {
                    velocity.move_to([event.pos[0]], event.device_ns);
                    let inward = if rtl { origin[0] - event.pos[0] } else { event.pos[0] - origin[0] };
                    let dy = (event.pos[1] - origin[1]).abs();
                    if !enabled || event.device_ns > until_ns || (dy > inward.abs() && dy > pickup) || inward < -pickup {
                        self.state = EdgeBackState::Idle;
                        EdgeBackStep::Ignored
                    } else if inward > dy && inward > pickup {
                        self.state = EdgeBackState::Claimed { id, origin, rtl, velocity };
                        EdgeBackStep::Claimed
                    } else {
                        self.state = EdgeBackState::Armed { id, origin, rtl, velocity, pickup, until_ns };
                        EdgeBackStep::Tracking
                    }
                }
                EdgeBackState::Claimed { id, origin, rtl, mut velocity } => {
                    velocity.move_to([event.pos[0]], event.device_ns);
                    self.state = EdgeBackState::Claimed { id, origin, rtl, velocity };
                    EdgeBackStep::Dragging
                }
            },
            P::Up => match self.state {
                EdgeBackState::Idle => EdgeBackStep::Ignored,
                EdgeBackState::Armed { id: tracked, .. } | EdgeBackState::Claimed { id: tracked, .. } if tracked != id => {
                    EdgeBackStep::Ignored
                }
                EdgeBackState::Armed { .. } => {
                    self.state = EdgeBackState::Idle;
                    EdgeBackStep::Ignored
                }
                EdgeBackState::Claimed { origin, rtl, velocity, .. } => {
                    self.state = EdgeBackState::Idle;
                    let inward = if rtl { origin[0] - event.pos[0] } else { event.pos[0] - origin[0] };
                    let speed = velocity.velocity_at(event.device_ns)[0] * if rtl { -1.0 } else { 1.0 };
                    let committed = enabled && (inward >= EDGE_BACK_COMMIT || (inward >= EDGE_BACK_FLICK_DISTANCE && speed >= EDGE_BACK_FLING_VELOCITY));
                    if committed { EdgeBackStep::Committed } else { EdgeBackStep::Cancelled }
                }
            },
            P::Cancel | P::Leave => match self.state {
                EdgeBackState::Claimed { id: tracked, .. } if tracked == id => {
                    self.state = EdgeBackState::Idle;
                    EdgeBackStep::Cancelled
                }
                EdgeBackState::Armed { id: tracked, .. } if tracked == id => {
                    self.state = EdgeBackState::Idle;
                    EdgeBackStep::Ignored
                }
                _ => EdgeBackStep::Ignored,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;

    fn scroll() -> SettleSpec {
        let edge = Zone::Resist { max_travel: 600.0, stiffness: RUBBER_BAND };
        SettleSpec { free: [0.0, 1000.0], below: edge, above: edge, detents: Vec::new(), snaps: SnapPoints::Scroll,
            spring: SpringParams::new(1.0, 0.5, 500.0), fling_velocity: 400.0, first_stop_fling: FirstStopFling::Ordinary, no_overshoot: false }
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
        let (mut settle, mut finger) = (DragSettle::at(0.0), DragVelocity::default());
        settle.press_at(&mut finger, 0, 0);
        for (i, at) in [10.0, 22.0, 34.0].iter().enumerate() {
            let t = (i as u64 + 1) * 10 * MS;
            settle.drag_at(&mut finger, &spec, *at, t, t, false);
        }
        assert_eq!(settle.release_at(&finger, &spec, None, 31 * MS, 31 * MS, false), 80.0, "the drag's own velocity picks the snap");
    }

    #[test]
    fn a_fast_release_toward_the_first_snap_goes_there_only_when_the_spec_asks() {
        let spec = snaps(vec![0.0, 80.0, 200.0]).flinging_to_first_stop_at(700.0);
        assert_eq!(spec.target(200.0, -700.0), Some(0.0), "from the last snap");
        assert_eq!(spec.target(140.0, -3000.0), Some(0.0), "from between snaps");
        assert_eq!(spec.target(190.0, -300.0), Some(200.0), "below the fling speed keeps the nearest snap");
        assert_eq!(spec.target(200.0, -699.0), Some(80.0), "below it but past the fling speed steps one snap");
        assert_eq!(spec.target(80.0, 3000.0), Some(200.0), "away from the first snap is unchanged");
        assert_eq!(snaps(vec![0.0, 80.0, 200.0]).target(200.0, -3000.0), Some(80.0), "without it a fling steps one snap");
    }

    #[test]
    fn a_fling_never_reaches_the_first_snap_when_the_spec_skips_it() {
        let spec = snaps(vec![0.0, 80.0, 200.0]).flinging_to_first_stop_at(700.0).never_flinging_to_first_stop();
        assert_eq!(spec.target(150.0, -3000.0), Some(80.0), "a fling still steps to an open snap");
        assert_eq!(spec.target(60.0, -3000.0), Some(80.0), "a fling toward the first snap keeps the nearest open snap");
        assert_eq!(spec.target(30.0, -3000.0), Some(0.0), "a sheet dragged nearest the first snap still goes there");
        assert_eq!(spec.target(30.0, -300.0), Some(0.0), "a slow release keeps the nearest snap");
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
    fn a_shifted_settle_moves_by_the_shift_and_keeps_its_motion() {
        let spec = snaps(vec![0.0, 80.0]);
        let mut springing = DragSettle::at(0.0);
        springing.spring_to(&spec, 30.0, 80.0, 900.0, 0, false);
        let mut shifted = springing;
        shifted.shift(-50.0);
        for at in [0, 20, 60, 400].map(|ms| ms * MS) {
            assert!((shifted.sample(at) - (springing.sample(at) - 50.0)).abs() < 1e-3, "at {at}: the path moves by the shift");
            assert!((shifted.motion_velocity(at) - springing.motion_velocity(at)).abs() < 1e-3, "at {at}: the velocity stays");
        }
        assert_eq!((shifted.target(), shifted.settling(60 * MS)), (30.0, springing.settling(60 * MS)));
        let mut resting = DragSettle::at(12.0);
        resting.shift(8.0);
        assert_eq!((resting.sample(0), resting.target()), (20.0, 20.0));
    }

    fn tracked(samples: &[(f32, u64)], now_ms: Option<u64>) -> (DragSettle, DragVelocity<1>) {
        let spec = free_spec(SpringParams::new(1.0, 1.0, 500.0));
        let (mut settle, mut finger) = (DragSettle::at(samples[0].0), DragVelocity::default());
        settle.press_at(&mut finger, samples[0].1 * MS, samples[0].1 * MS);
        for &(at, ms) in &samples[1..] { settle.drag_at(&mut finger, &spec, at, ms * MS, now_ms.unwrap_or(ms) * MS, false); }
        (settle, finger)
    }

    #[test]
    fn release_velocity_is_the_impulse_of_the_newest_20_samples_within_100_ms_and_forgets_a_pause_over_40_ms() {
        let speed = |samples: &[(f32, u64)], at_ms: u64| tracked(samples, None).1.velocity_at(at_ms * MS)[0];
        let close = |got: f32, want: f32| (got - want).abs() < 1e-2;
        let line: Vec<(f32, u64)> = (0..6).map(|i| (5.0 * i as f32, 8 * i as u64)).collect();
        let back: Vec<(f32, u64)> = line.iter().map(|&(at, ms)| (-at, ms)).collect();
        assert!(close(speed(&line, 40), 625.0) && close(speed(&back, 40), -625.0), "{} {}", speed(&line, 40), speed(&back, 40));
        assert!(close(tracked(&line, Some(40)).1.velocity_at(40 * MS)[0], 625.0), "moves read in one UI tick keep their device times");
        let pushed = speed(&[(0.0, 0), (1.0, 10), (4.0, 20)], 20);
        assert!(close(pushed, 130_000f32.sqrt()), "100 then 300 pt/s carries sqrt(100² + 2 (300 - 100) 300) pt/s, not {pushed}");
        let reversal = speed(&[(0.0, 0), (16.0, 10), (24.0, 20), (24.0, 30), (16.0, 40), (0.0, 50)], 50);
        assert!(close(reversal, -1620.1246), "a reversal reports the newest direction: {reversal}");
        let eased = speed(&[(0.0, 0), (30.0, 10), (50.0, 20), (60.0, 30), (62.0, 40)], 40);
        assert!(eased > 0.0, "a finger easing to rest never reports the way it came: {eased}");
        let repeated = speed(&[(0.0, 0), (5.0, 10), (7.0, 10), (14.0, 20)], 20);
        assert!(close(repeated, 700.0), "a repeated device time replaces its position: {repeated}");
        let ramp = |count: u64| -> Vec<(f32, u64)> { [(30.0, 0)].into_iter().chain((1..count).map(|ms| (ms as f32, ms))).collect() };
        assert!(close(speed(&ramp(21), 20), 1000.0) && !close(speed(&ramp(20), 19), 1000.0), "only the newest 20 samples count");
        let aged = |shift: u64| -> Vec<(f32, u64)> { [(30.0, 0)].into_iter().chain([35, 70, 100].map(|ms| ((ms + shift) as f32, ms + shift))).collect() };
        assert!(!close(speed(&aged(0), 100), 1000.0) && close(speed(&aged(1), 101), 1000.0), "a sample 100 ms old counts and 101 ms old does not");
        let paused = |gap: u64| speed(&[(0.0, 0), (10.0, 10), (20.0, 20), (30.0, 20 + gap), (40.0, 30 + gap)], 30 + gap);
        assert!(!close(paused(40), 1000.0) && close(paused(41), 1000.0), "a move over 40 ms after the last starts the history again");
        let (_, moving) = tracked(&[(0.0, 0), (10.0, 10), (20.0, 20)], None);
        assert!(close(moving.velocity_at(60 * MS)[0], 1000.0) && moving.velocity_at(61 * MS) == [0.0], "a lift over 40 ms after the last move carries nothing");
        assert_eq!(moving.velocity_at(19 * MS), [0.0], "a lift before the last move is not a release");
        assert_eq!(speed(&[(5.0, 0), (5.0, 10), (5.0, 20)], 20), 0.0);

        let spec = free_spec(SpringParams::new(1.0, 1.0, 500.0));
        let (settle, finger) = tracked(&[(0.0, 0), (10.0, 10), (20.0, 20)], None);
        let lifted = settle.release_handoff(&finger, &spec, Some(70.0), 28 * MS, 30 * MS);
        assert!(lifted.from == [70.0, 0.0] && lifted.start_ns == 30 * MS && close(lifted.velocity[0], 1000.0), "a moved lift starts there now at the moves' speed: {lifted:?}");
        let resting = settle.release_handoff(&finger, &spec, Some(20.0), 28 * MS, 30 * MS);
        assert!(resting.from == [20.0, 0.0] && resting.start_ns == 22 * MS && close(resting.velocity[0], 1000.0), "{resting:?}");
        let (settle, finger) = tracked(&[(5.0, 0), (5.0, 10)], None);
        let still = settle.release_handoff(&finger, &spec, None, 12 * MS, 14 * MS);
        assert_eq!((still.velocity, still.start_ns), ([0.0; 2], 14 * MS));

        let mut glide = DragGlide::at([0.0, 0.0]);
        glide.press_at(0, 0);
        glide.drag_at(&GlideSpec::FREE, [1.0, -1.0], 10 * MS, 10 * MS);
        glide.drag_at(&GlideSpec::FREE, [4.0, -4.0], 20 * MS, 20 * MS);
        let thrown = glide.release_at(&GlideSpec::FREE, None, 20 * MS, 20 * MS, false);
        assert!(close(thrown.velocity[0], pushed) && close(thrown.velocity[1], -pushed), "a 2D glide uses the same estimate on each axis: {thrown:?}");
        let walled = GlideSpec { bounds: Some([[0.0, 0.0], [100.0, 1000.0]]), deceleration: 5.0, max_speed: 3200.0, stop_speed: 12.0, rebound: 0.25 };
        let mut pinned = DragGlide::at([40.0, 0.0]);
        pinned.press_at(0, 0);
        for i in 1..=6u64 { pinned.drag_at(&walled, [40.0 + 30.0 * i as f32, 10.0 * i as f32], 16 * i * MS, 16 * i * MS); }
        let released = pinned.release_at(&walled, Some([220.0, 70.0]), 112 * MS, 112 * MS, false);
        assert!(released.velocity[0] == 0.0 && close(released.velocity[1], 625.0), "a glide held against a bound keeps only its free axis: {released:?}");
        for up in [100.0, 101.0] {
            let mut thrown = DragGlide::at([89.0, 0.0]);
            thrown.press_at(0, 0);
            thrown.drag_at(&walled, [99.0, 0.0], 10 * MS, 10 * MS);
            let hit = thrown.release_at(&walled, Some([up, 0.0]), 12 * MS, 12 * MS, false);
            assert!(close(hit.velocity[0], 1000.0) && thrown.is_moving(), "a lift at {up} hits the bound and rebounds: {hit:?}");
        }

        let (mut sheet, mut finger) = (DragSettle::at(100.0), DragVelocity::default());
        sheet.press_at(&mut finger, 0, 1_000 * MS);
        sheet.drag_at(&mut finger, &spec, 90.0, 10 * MS, 1_010 * MS, false);
        sheet.retarget(Some(&finger), &spec, 0.0, 1_010 * MS, false);
        assert!(close(sheet.motion_velocity(1_010 * MS), -1000.0), "closing a held sheet keeps its speed: {}", sheet.motion_velocity(1_010 * MS));
    }

    #[test]
    fn a_scroll_release_coasts_on_androids_spline_for_its_distance_and_lifetime_at_any_frame_rate() {
        let spec = crate::component::scroll_settle_spec(100_000.0, Zone::Resist { max_travel: 400.0, stiffness: RUBBER_BAND });
        let runway = 50_000.0;
        for (speed, distance, lifetime_ns, mid_at, mid_speed) in [
            (300.0, 24.024, 228_800_263u64, 20.7046, 71.8632), (1000.0, 194.3136, 555_181_775, 167.465, 239.544),
            (2000.0, 647.3988, 924_855_398, 557.9468, 479.0879), (4000.0, 2156.9521, 1_540_680_089, 1858.9231, 958.1759),
            (8000.0, 7186.363, 2_566_558_126, 6193.413, 1916.352),
        ] {
            for sign in [1.0f32, -1.0] {
                let case = format!("{} pt/s", sign * speed);
                let mut settle = DragSettle::at(runway);
                let target = settle.settle_from(&spec, runway, sign * speed, 0, false);
                assert!((target - runway - sign * distance).abs() < 0.01, "{case} travels {distance} pt, not {}", target - runway);
                assert!(settle.settling(lifetime_ns - 100_000) && !settle.settling(lifetime_ns + 100_000), "{case} lasts {lifetime_ns} ns");
                let mid = lifetime_ns * 505 / 1000;
                assert!((settle.sample(mid) - runway - sign * mid_at).abs() < 0.02, "{case} at 50.5 %: {}", settle.sample(mid) - runway);
                assert!((settle.motion_velocity(mid) - sign * mid_speed).abs() < 0.05, "{case} at 50.5 %: {} pt/s", settle.motion_velocity(mid));
                assert_eq!((settle.sample(lifetime_ns + 1), settle.motion_velocity(lifetime_ns + 1)), (target, 0.0), "{case} stops exactly at its target");
                let shown = settle.sample(mid);
                assert_eq!(settle.press_at(&mut DragVelocity::default(), mid, mid), shown, "{case}: a regrab takes the shown position");
            }
        }
        let mut slow = DragSettle::at(runway);
        assert!(slow.settle_from(&spec, runway, 50.0, 0, false) == runway && !slow.is_moving(), "50 pt/s does not coast");
        assert!((slow.settle_from(&spec, runway, -51.0, 0, false) - runway + 1.1079).abs() < 0.01 && slow.is_moving(), "51 pt/s coasts");
        for frames in rates() {
            let mut settle = DragSettle::at(1000.0);
            settle.settle_from(&spec, 1000.0, 1000.0, 0, false);
            let (end, path) = run(&mut settle, &frames, 0);
            let longest = frames.iter().copied().max().unwrap();
            assert!(end >= 555_181_775 && end - 555_181_775 <= longest, "the coast ends after 555.2 ms, not {end} ns");
            assert!(path[0] > 1000.0 && path.windows(2).all(|pair| pair[1] >= pair[0]) && *path.last().unwrap() == settle.target(), "{path:?}");
        }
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
        let edge = crate::component::scroll_settle_spec(1000.0, Zone::Resist { max_travel: 600.0, stiffness: RUBBER_BAND });
        let mut hit = DragSettle::at(900.0);
        hit.fling(&edge, 900.0, 3000.0, 0, false);
        let crossing = 33_449_869;
        assert!(hit.sample(crossing - 2_000) < 1000.0 && hit.sample(crossing + 2_000) > 1000.0, "the coast reaches the end 33.45 ms in");
        assert!((hit.motion_velocity(crossing) - 2974.67).abs() < 0.5, "it carries the spline's speed at the end into the rebound: {}", hit.motion_velocity(crossing));
        let mut outward = DragSettle::at(1000.0);
        outward.fling(&edge, 1000.0, 500.0, 0, false);
        assert!((outward.motion_velocity(0) - 499.776).abs() < 0.05 && outward.target() == 1000.0, "a launch at the end rebounds at once: {}", outward.motion_velocity(0));
    }

    #[test]
    fn a_column_gives_a_little_below_its_minimum_commits_closed_at_the_crossover_mid_drag_and_reopens_only_past_its_hysteresis() {
        let spec = column();
        let (mut settle, mut finger) = (DragSettle::at(300.0), DragVelocity::default());
        settle.press_at(&mut finger, 0, 0);
        let mut t = 0;
        let mut drag = |settle: &mut DragSettle, raw: f32| { t += 8 * MS; (settle.drag_at(&mut finger, &spec, raw, t, t, false), t) };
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
        assert_eq!(settle.release_at(&finger, &spec, None, at + MS, at + MS, false), 0.0, "a release while committed closes it");
    }

    #[test]
    fn low_motion_snaps_releases_and_edge_overshoot_while_a_drag_still_follows_the_finger() {
        let spec = scroll();
        let (mut settle, mut finger) = (DragSettle::at(0.0), DragVelocity::default());
        settle.press_at(&mut finger, 0, 0);
        assert!(settle.drag_at(&mut finger, &spec, -150.0, 10 * MS, 10 * MS, true) < 0.0, "overdrag still shows under low motion");
        assert_eq!(settle.release_at(&finger, &spec, None, 11 * MS, 11 * MS, true), 0.0);
        assert_eq!((settle.sample(11 * MS), settle.settling(11 * MS)), (0.0, false));
        settle.fling(&spec, 900.0, 3000.0, 20 * MS, true);
        let path: Vec<f32> = (0..200).map(|i| settle.sample(20 * MS + i * 5 * MS)).collect();
        assert!(path.iter().all(|x| *x <= 1000.0) && *path.last().unwrap() == 1000.0, "a low motion fling stops at the edge without overshoot");
    }

    #[test]
    fn release_handoff_starts_on_the_release_frame_with_monotonically_decreasing_steps_for_1d_and_2d_motion() {
        let assert_strictly_decreasing = |label: &str, last_drag: f32, post: &[f32], dir: f32| {
            let mut prev = last_drag;
            let mut deltas = Vec::new();
            for &pos in post {
                deltas.push((pos - prev) * dir);
                prev = pos;
            }
            let moving = deltas.iter().rposition(|&d| d.abs() > 1e-3).map_or(0, |i| i + 1);
            assert!(moving >= 3, "{label}: expected post-release motion, got {deltas:?}");
            assert!(deltas[0] > 0.0, "{label}: release frame paused or reversed: {deltas:?}");
            for i in 0..moving {
                assert!(deltas[i] > 0.0, "{label}: zero or backwards frame at {i}: {deltas:?}");
                if i > 0 && (i + 1 < moving || deltas[i] > 0.3) {
                    assert!(deltas[i] < deltas[i - 1] + 1e-3, "{label}: step {i} did not decrease: {deltas:?}");
                }
            }
            assert!(deltas[moving - 1] < deltas[0], "{label}: speed did not decay: {deltas:?}");
        };

        let dev_base = 900_000 * MS;
        let now_base = 1_000 * MS;
        for frame_ns in [16_666_667u64, 8_333_333u64] {
            let scroll_spec = scroll();
            let (mut settle, mut finger) = (DragSettle::at(200.0), DragVelocity::default());
            settle.press_at(&mut finger, dev_base, now_base);
            let step = 20.0 * (frame_ns as f32 / 16_666_667.0);
            let mut pos = 200.0;
            for i in 1..=6u64 {
                pos += step;
                let shown = settle.drag_at(&mut finger, &scroll_spec, pos, dev_base + i * frame_ns, now_base + i * frame_ns, false);
                assert!((shown - pos).abs() < 1e-3);
            }
            let up_dev = dev_base + 7 * frame_ns;
            let up_now = now_base + 7 * frame_ns;
            let handoff = settle.release_handoff(&finger, &scroll_spec, Some(pos), up_dev, up_now);
            assert!((handoff.velocity[0] - 1200.0).abs() < 2.0, "duplicate-pos Up keeps full speed: {handoff:?}");
            settle.settle_from(&scroll_spec, handoff.from[0], handoff.velocity[0], handoff.start_ns, false);
            let post: Vec<f32> = (0..120).map(|i| settle.sample(up_now + i * frame_ns)).collect();
            assert_strictly_decreasing("1d scroll coast", pos, &post, 1.0);

            let glide_spec = GlideSpec {
                bounds: Some([[36.0, 36.0], [1564.0, 964.0]]),
                deceleration: 9.048477,
                max_speed: 1080.0,
                stop_speed: 12.0,
                rebound: 0.25,
            };
            let mut glide = DragGlide::at([720.0, 450.0]);
            glide.press_at(dev_base, now_base);
            let mut gpos = [720.0, 450.0];
            for i in 1..=6u64 {
                gpos[0] -= step;
                glide.drag_at(&glide_spec, gpos, dev_base + i * frame_ns, now_base + i * frame_ns);
            }
            let gh = glide.release_at(&glide_spec, Some(gpos), up_dev, up_now, false);
            assert!((gh.velocity[0] + 1080.0).abs() < 1.0, "clamped release speed: {gh:?}");
            let gpost: Vec<f32> = (0..120).map(|i| glide.sample(up_now + i * frame_ns)[0]).collect();
            assert_strictly_decreasing("2d bubble glide", gpos[0], &gpost, -1.0);

            let caught_at = up_now + 2 * frame_ns;
            let mid = glide.sample(caught_at);
            let taken = glide.press_at(up_dev + 2 * frame_ns, caught_at);
            assert_eq!(taken, mid, "catching mid-glide starts at the exact shown position");

            let mut wall_glide = DragGlide::at([1500.0, 450.0]);
            wall_glide.press_at(dev_base, now_base);
            for i in 1..=4u64 {
                wall_glide.drag_at(&glide_spec, [1500.0 + i as f32 * 15.0, 450.0], dev_base + i * frame_ns, now_base + i * frame_ns);
            }
            let _ = wall_glide.release_at(&glide_spec, Some([1560.0, 450.0]), dev_base + 5 * frame_ns, now_base + 5 * frame_ns, false);
            for i in 0..80 {
                let p = wall_glide.sample(now_base + (5 + i) * frame_ns);
                assert!(p[0] >= 36.0 - 1e-3 && p[0] <= 1564.0 + 1e-3, "wall-bounded glide stays inside bounds: {p:?}");
            }

            let mut flush_wall = DragGlide::at([1520.0, 450.0]);
            flush_wall.press_at(dev_base, now_base);
            flush_wall.drag_at(&glide_spec, [1590.0, 450.0], dev_base + frame_ns, now_base + frame_ns);
            flush_wall.drag_at(&glide_spec, [1590.0, 450.0], dev_base + 2 * frame_ns, now_base + 2 * frame_ns);
            let _ = flush_wall.release_at(&glide_spec, Some([1590.0, 450.0]), dev_base + 3 * frame_ns, now_base + 3 * frame_ns, false);
            for i in 0..80 {
                let p = flush_wall.sample(now_base + (3 + i) * frame_ns);
                assert!(p[0] >= 36.0 - 1e-3 && p[0] <= 1564.0 + 1e-3, "flush-wall release stays inside bounds: {p:?}");
            }

            let mut reduced_glide = DragGlide::at([720.0, 450.0]);
            reduced_glide.press_at(dev_base, now_base);
            reduced_glide.drag_at(&glide_spec, [680.0, 450.0], dev_base + frame_ns, now_base + frame_ns);
            let rh = reduced_glide.release_at(&glide_spec, Some([680.0, 450.0]), dev_base + 2 * frame_ns, now_base + 2 * frame_ns, true);
            assert_eq!(rh.velocity, [0.0, 0.0]);
            assert!(!reduced_glide.settling(now_base + 2 * frame_ns));
            assert_eq!(reduced_glide.sample(now_base + 10 * frame_ns), [680.0, 450.0]);

            let swipe_spec = SettleSpec::stops(vec![0.0, 400.0], SpringParams::new(1.0, 1.0, 1000.0), 300.0);
            let mut track = crate::DirectSwipe::press((), 100.0, 1.0, 0.0, dev_base, now_base);
            let swipe_steps = (100 * MS / frame_ns).max(6);
            let fast_step = 252.0 / swipe_steps as f32;
            let mut sx = 100.0;
            for i in 1..=swipe_steps {
                sx += fast_step;
                let mv = crate::PointerEvent::from_source(
                    crate::PointerSource::Touch { id: 1 },
                    crate::PointerPhase::Move,
                    [sx, 200.0],
                    [400.0, 800.0],
                    now_base + i * frame_ns,
                ).with_device_ns(dev_base + i * frame_ns);
                assert_eq!(track.pointer(&swipe_spec, &mv, sx, false), SwipeStep::Moved);
            }
            let last_swipe_offset = track.position(now_base + swipe_steps * frame_ns);
            let swipe_up_dev = dev_base + (swipe_steps + 1) * frame_ns;
            let swipe_up_now = now_base + (swipe_steps + 1) * frame_ns;
            let up_ev = crate::PointerEvent::from_source(
                crate::PointerSource::Touch { id: 1 },
                crate::PointerPhase::Up,
                [sx, 200.0],
                [400.0, 800.0],
                swipe_up_now,
            ).with_device_ns(swipe_up_dev);
            assert_eq!(track.pointer(&swipe_spec, &up_ev, sx, false), SwipeStep::Released { target: 400.0, index: 1 });
            let spost: Vec<f32> = (0..80).map(|i| track.position(swipe_up_now + i * frame_ns)).collect();
            assert_strictly_decreasing("direct swipe spring", last_swipe_offset, &spost, 1.0);
        }
    }

    #[test]
    fn edge_back_track_handles_ltr_rtl_flick_vertical_decline_and_non_touch() {
        let vp = [390.0, 844.0];
        let touch = |phase, pos, t| crate::PointerEvent::from_source(
            crate::PointerSource::Touch { id: 1 }, phase, pos, vp, t,
        ).with_device_ns(t);

        let mut track = EdgeBackTrack::default();
        assert!(!track.is_active() && !track.is_armed() && !track.is_claimed());
        assert_eq!(track.pointer(&touch(crate::PointerPhase::Down, [12.0, 300.0], 0), true, false, 0.0), EdgeBackStep::Tracking);
        assert!(track.is_active() && track.is_armed() && !track.is_claimed());
        assert_eq!(track.pointer(&touch(crate::PointerPhase::Move, [30.0, 302.0], 16 * MS), true, false, 0.0), EdgeBackStep::Claimed);
        assert!(track.is_active() && !track.is_armed() && track.is_claimed());
        assert_eq!(track.pointer(&touch(crate::PointerPhase::Move, [80.0, 304.0], 32 * MS), true, false, 0.0), EdgeBackStep::Dragging);
        assert_eq!(track.pointer(&touch(crate::PointerPhase::Up, [80.0, 304.0], 48 * MS), true, false, 0.0), EdgeBackStep::Committed);
        assert!(!track.is_active() && !track.is_armed() && !track.is_claimed());

        assert_eq!(track.pointer(&touch(crate::PointerPhase::Down, [378.0, 300.0], 100 * MS), true, true, 0.0), EdgeBackStep::Tracking);
        assert_eq!(track.pointer(&touch(crate::PointerPhase::Move, [358.0, 301.0], 116 * MS), true, true, 0.0), EdgeBackStep::Claimed);
        assert_eq!(track.pointer(&touch(crate::PointerPhase::Up, [310.0, 301.0], 132 * MS), true, true, 0.0), EdgeBackStep::Committed);

        assert_eq!(track.pointer(&touch(crate::PointerPhase::Down, [10.0, 300.0], 200 * MS), true, false, 0.0), EdgeBackStep::Tracking);
        assert_eq!(track.pointer(&touch(crate::PointerPhase::Move, [12.0, 320.0], 216 * MS), true, false, 0.0), EdgeBackStep::Ignored);
        assert_eq!(track.pointer(&touch(crate::PointerPhase::Up, [80.0, 320.0], 232 * MS), true, false, 0.0), EdgeBackStep::Ignored);

        assert_eq!(track.pointer(&touch(crate::PointerPhase::Down, [10.0, 300.0], 300 * MS), true, false, 0.0), EdgeBackStep::Tracking);
        assert_eq!(track.pointer(&touch(crate::PointerPhase::Move, [32.0, 300.0], 316 * MS), true, false, 0.0), EdgeBackStep::Claimed);
        assert_eq!(track.pointer(&touch(crate::PointerPhase::Move, [16.0, 300.0], 380 * MS), true, false, 0.0), EdgeBackStep::Dragging);
        assert_eq!(track.pointer(&touch(crate::PointerPhase::Up, [16.0, 300.0], 440 * MS), true, false, 0.0), EdgeBackStep::Cancelled);

        let mouse = |phase, pos, t| crate::PointerEvent::mouse(crate::MouseButton::Primary, phase, pos, vp, t);
        assert_eq!(track.pointer(&mouse(crate::PointerPhase::Down, [10.0, 300.0], 500 * MS), true, false, 0.0), EdgeBackStep::Ignored);
        assert_eq!(track.pointer(&mouse(crate::PointerPhase::Move, [90.0, 300.0], 516 * MS), true, false, 0.0), EdgeBackStep::Ignored);
        assert_eq!(track.pointer(&mouse(crate::PointerPhase::Up, [90.0, 300.0], 532 * MS), true, false, 0.0), EdgeBackStep::Ignored);
        edge_back_arbitrates_like_systemui(false);
    }

    fn edge_back_arbitrates_like_systemui(both_edges: bool) {
        use EdgeBackStep::{Cancelled, Claimed, Committed, Dragging, Ignored, Tracking};
        let default = crate::GesturePolicy::logical(1.0);
        let wide = crate::GesturePolicy { slop: 16.0, hold_ms: 250, ..default };
        let hold = default.hold_ns();
        type Case = (&'static str, crate::GesturePolicy, Vec<(f32, f32, u64)>, Vec<EdgeBackStep>);
        let cases: [Case; 15] = [
            ("6 pt stays pending", default, vec![(0.0, 0.0, 0), (6.0, 0.0, 16 * MS), (6.0, 0.0, 32 * MS)], vec![Tracking, Tracking, Ignored]),
            ("7 pt past 6.5 claims but cannot commit", default, vec![(0.0, 0.0, 0), (7.0, 6.5, 8 * MS), (7.0, 6.5, 16 * MS)], vec![Tracking, Claimed, Cancelled]),
            ("equal axes stay pending", default, vec![(0.0, 0.0, 0), (7.0, 7.0, 16 * MS), (7.0, 7.0, 32 * MS)], vec![Tracking, Tracking, Ignored]),
            ("vertical wins for good", default, vec![(0.0, 0.0, 0), (6.5, 7.0, 16 * MS), (40.0, 7.0, 32 * MS), (80.0, 7.0, 48 * MS)], vec![Tracking, Ignored, Ignored, Ignored]),
            ("outward past 6 declines", default, vec![(0.0, 0.0, 0), (-6.0, 0.0, 16 * MS), (-7.0, 0.0, 24 * MS), (30.0, 0.0, 32 * MS), (30.0, 0.0, 40 * MS)], vec![Tracking, Tracking, Ignored, Ignored, Ignored]),
            ("a wider slop picks up later", wide, vec![(0.0, 0.0, 0), (12.0, 0.0, 16 * MS), (13.0, 0.0, 24 * MS), (13.0, 0.0, 65 * MS)], vec![Tracking, Tracking, Claimed, Cancelled]),
            ("a claim at the hold time", default, vec![(0.0, 0.0, 0), (7.0, 0.0, hold), (7.0, 0.0, hold + MS)], vec![Tracking, Claimed, Cancelled]),
            ("no claim 1 ns after it", default, vec![(0.0, 0.0, 0), (7.0, 0.0, hold + 1), (60.0, 0.0, hold + MS), (60.0, 0.0, hold + 2 * MS)], vec![Tracking, Ignored, Ignored, Ignored]),
            ("the chosen hold time", wide, vec![(0.0, 0.0, 0), (13.0, 0.0, 250 * MS + 1), (13.0, 0.0, 251 * MS)], vec![Tracking, Ignored, Ignored]),
            ("a delayed lift", default, vec![(0.0, 0.0, 0), (0.0, 0.0, 2_000 * MS)], vec![Tracking, Ignored]),
            ("an early claim survives a long hold", default, vec![(0.0, 0.0, 0), (7.0, 0.0, 16 * MS), (8.0, 0.0, 1_016 * MS), (70.0, 0.0, 1_032 * MS), (70.0, 0.0, 1_048 * MS)], vec![Tracking, Claimed, Dragging, Dragging, Committed]),
            ("speed alone commits from 12 pt", default, vec![(0.0, 0.0, 0), (8.0, 0.0, 8 * MS), (16.0, 0.0, 16 * MS), (16.0, 0.0, 24 * MS)], vec![Tracking, Claimed, Dragging, Committed]),
            ("a slow 56 pt commits", default, vec![(0.0, 0.0, 0), (7.0, 0.0, 100 * MS), (30.0, 0.0, 500 * MS), (56.0, 0.0, 900 * MS), (56.0, 0.0, 1_000 * MS)], vec![Tracking, Claimed, Dragging, Dragging, Committed]),
            ("a return under 56 pt cancels", default, vec![(0.0, 0.0, 0), (7.0, 0.0, 16 * MS), (70.0, 0.0, 200 * MS), (50.0, 0.0, 400 * MS), (30.0, 0.0, 420 * MS), (30.0, 0.0, 436 * MS)], vec![Tracking, Claimed, Dragging, Dragging, Dragging, Cancelled]),
            ("a lift on the pickup does not claim", default, vec![(0.0, 0.0, 0), (20.0, 0.0, 16 * MS)], vec![Tracking, Ignored]),
        ];
        for rtl in [false, true] {
            for (name, policy, path, want) in &cases {
                let origin = if rtl { [384.0, 400.0] } else { [6.0, 400.0] };
                let mut track = EdgeBackTrack::default();
                let mut send = |phase, inward: f32, dy: f32, ns: u64| {
                    let pos = [origin[0] + if rtl { -inward } else { inward }, origin[1] + dy];
                    let event = crate::PointerEvent::touch(1, phase, pos, [390.0, 844.0], ns).with_policy(*policy);
                    if both_edges { track.pointer_both_edges(&event, true, [0.0, 0.0], |_| false) } else { track.pointer(&event, true, rtl, 0.0) }
                };
                let steps: Vec<_> = path.iter().enumerate().map(|(index, &(inward, dy, ns))| {
                    let phase = if index == 0 { crate::PointerPhase::Down } else if index + 1 == path.len() { crate::PointerPhase::Up } else { crate::PointerPhase::Move };
                    send(phase, inward, dy, ns)
                }).collect();
                assert_eq!(&steps, want, "{name}, rtl {rtl}, both edges {both_edges}");
                let again = [send(crate::PointerPhase::Down, 0.0, 0.0, 10_000 * MS), send(crate::PointerPhase::Move, 16.0, 0.0, 10_016 * MS)];
                assert_eq!(again, [Tracking, Claimed], "{name}: the next contact arms again, rtl {rtl}, both edges {both_edges}");
            }
        }
    }

    #[test]
    fn settle_spec_stops_sorts_points_configures_edges_and_resolves_stop_index() {
        let spring = SpringParams::new(1.0, 1.0, 500.0);
        let empty = SettleSpec::stops(Vec::new(), spring, 300.0);
        assert_eq!(empty.free, [0.0, 0.0]);
        assert_eq!(empty.stop_index(42.0), 0);
        assert_eq!(scroll().stop_index(400.0), 0);

        let spec = SettleSpec::stops(vec![360.0, 0.0, 140.0], spring, 300.0);
        assert_eq!(spec.free, [0.0, 360.0]);
        assert_eq!(spec.below, Zone::Locked);
        assert_eq!(spec.above, Zone::Locked);
        assert_eq!(spec.snaps, SnapPoints::Points(vec![0.0, 140.0, 360.0]));
        for (value, expected) in [(-10.0, 0), (0.0, 0), (69.0, 0), (71.0, 1), (140.0, 1), (249.0, 1), (251.0, 2), (500.0, 2)] {
            assert_eq!(spec.stop_index(value), expected, "{value}");
        }

        let elastic = spec.clone().overshooting_below(40.0).overshooting_above(32.0);
        assert_eq!(elastic.below, Zone::Resist { max_travel: 40.0, stiffness: RUBBER_BAND });
        assert_eq!(elastic.above, Zone::Resist { max_travel: 32.0, stiffness: RUBBER_BAND });
        assert!(elastic.present(-200.0) < 0.0 && elastic.present(-200.0) > -40.0);
        assert!(elastic.present(560.0) > 360.0 && elastic.present(560.0) < 392.0);

        let custom = spec.with_edges(Zone::Free, Zone::Locked);
        assert_eq!((custom.below, custom.above), (Zone::Free, Zone::Locked));
    }

    #[test]
    fn edge_reveal_springs_between_closed_and_open_retargets_mid_flight_and_snaps_under_reduced_motion() {
        let spring = SpringParams::new(1.0, 1.0, 500.0);
        let closed = EdgeReveal::new(false);
        assert!(!closed.is_open() && !closed.settling(0) && closed.sample(0) == 0.0);
        let open = EdgeReveal::new(true);
        assert!(open.is_open() && !open.settling(0) && open.sample(0) == 1.0);

        let mut reveal = EdgeReveal::new(false);
        reveal.set_open(true, spring, 0, false);
        assert!(reveal.is_open() && reveal.settling(0) && reveal.sample(0) == 0.0);
        let mut prev = 0.0f32;
        let mut last_settling = 0.0f32;
        let mut end = 0u64;
        for step in 1..=120u64 {
            let t = step * 8 * MS;
            let value = reveal.sample(t);
            assert_eq!(value, reveal.settle().sample(t));
            assert!(value >= prev - 1e-5 && value <= 1.0 + 1e-5, "{step}: {value} vs {prev}");
            prev = value;
            if reveal.settling(t) {
                last_settling = value;
            } else {
                end = t;
                break;
            }
        }
        assert!(end > 80 * MS && last_settling > 0.99, "reveals smoothly down to opacity tolerance: end={end} last={last_settling}");
        assert_eq!(reveal.sample(end), 1.0);
        assert!(reveal.finish(end));
        assert!(!reveal.finish(end));

        let mut retarget = EdgeReveal::new(false);
        retarget.set_open(true, spring, 0, false);
        let mid_t = 40 * MS;
        let mid = retarget.sample(mid_t);
        assert!(mid > 0.1 && mid < 0.9, "{mid}");
        retarget.set_open(false, spring, mid_t, false);
        assert!(!retarget.is_open());
        assert!((retarget.sample(mid_t) - mid).abs() < 1e-4);
        assert!(retarget.sample(mid_t + 24 * MS) < mid);
        assert_eq!(retarget.sample(mid_t + 2_000 * MS), 0.0);
        assert!(retarget.finish(mid_t + 2_000 * MS));

        retarget.set_open(true, spring, 3_000 * MS, true);
        assert!(retarget.is_open() && !retarget.settling(3_000 * MS) && retarget.sample(3_000 * MS) == 1.0);
    }

    #[test]
    fn edge_back_both_edges_claims_unblocked_edges_tracks_progress_and_ignores_blocked_or_pen() {
        let vp = [390.0, 844.0];
        let blocked = |pos: [f32; 2]| pos[0] <= 40.0 && (300.0..=540.0).contains(&pos[1]);
        let touch = |phase, pos, t| crate::PointerEvent::touch(1, phase, pos, vp, t);
        let pen = |phase, pos, t| crate::PointerEvent::pen(1, phase, pos, vp, t);
        let cases: [(&str, bool, [f32; 2], f32, EdgeBackStep); 6] = [
            ("left open edge", true, [6.0, 700.0], 90.0, EdgeBackStep::Committed),
            ("right open edge", true, [384.0, 400.0], -90.0, EdgeBackStep::Committed),
            ("blocked slider zone", true, [6.0, 420.0], 90.0, EdgeBackStep::Ignored),
            ("center screen", true, [195.0, 700.0], 90.0, EdgeBackStep::Ignored),
            ("pen on edge", false, [6.0, 700.0], 90.0, EdgeBackStep::Ignored),
            ("right short cancel", true, [384.0, 400.0], -20.0, EdgeBackStep::Cancelled),
        ];
        for (name, is_touch, start, dx, want) in cases {
            let mut track = EdgeBackTrack::default();
            let ev = |phase, pos, t| if is_touch { touch(phase, pos, t) } else { pen(phase, pos, t) };
            let down = track.pointer_both_edges(&ev(crate::PointerPhase::Down, start, 0), true, [0.0, 0.0], blocked);
            if want == EdgeBackStep::Ignored {
                assert_eq!(down, EdgeBackStep::Ignored, "{name}");
                continue;
            }
            assert_eq!(down, EdgeBackStep::Tracking, "{name}");
            let mid = [start[0] + dx.signum() * 16.0, start[1]];
            assert_eq!(track.pointer_both_edges(&ev(crate::PointerPhase::Move, mid, 16 * MS), true, [0.0, 0.0], blocked), EdgeBackStep::Claimed, "{name}");
            let end = [start[0] + dx, start[1]];
            assert_eq!(track.pointer_both_edges(&ev(crate::PointerPhase::Move, end, 40 * MS), true, [0.0, 0.0], blocked), EdgeBackStep::Dragging, "{name}");
            assert!(track.progress(end, vp[0]) > 0.0, "{name}");
            assert_eq!(track.pointer_both_edges(&ev(crate::PointerPhase::Up, end, 120 * MS), true, [0.0, 0.0], blocked), want, "{name}");
        }
        edge_back_arbitrates_like_systemui(true);
    }

    #[test]
    fn no_overshoot_clamps_high_velocity_fling_at_stop_with_continuous_velocity_while_default_overshoots() {
        let plain = SettleSpec::stops(vec![-390.0, 0.0, 390.0], CAROUSEL_SPRING, 300.0);
        let clamped = plain.clone().no_overshoot();
        let curve = CAROUSEL_SPRING.curve();
        let start = 100 * MS;

        for (from, velocity, stop) in [(-320.0f32, -4000.0f32, -390.0f32), (320.0f32, 4000.0f32, 390.0f32)] {
            let mut plain_settle = DragSettle::at(from);
            assert_eq!(plain_settle.settle_from(&plain, from, velocity, start, false), stop);
            let mut plain_overshot = false;
            for step in 1..=200u64 {
                let sample = plain_settle.sample(start + step * MS);
                if (stop < from && sample < stop - 1.0) || (stop > from && sample > stop + 1.0) {
                    plain_overshot = true;
                    break;
                }
            }
            assert!(plain_overshot, "default CAROUSEL_SPRING fling must remain unchanged and overshoot {stop}");

            let mut no_over = DragSettle::at(from);
            assert_eq!(no_over.settle_from(&clamped, from, velocity, start, false), stop);
            let zero_s = curve.spring_first_zero(from - stop, velocity).expect("fast fling crosses target");
            let zero_ns = (zero_s as f64 * 1e9).ceil() as u64;
            let end = start + zero_ns;
            let (lo, hi) = (from.min(stop), from.max(stop));

            assert_eq!(no_over.sample(start), from);
            assert!((no_over.motion_velocity(start) - velocity).abs() < 1e-3);

            let mut prev_pos = from;
            let mut prev_vel = velocity;
            let mut t = start + MS;
            while t < end {
                let dt = (t - start) as f32 * 1e-9;
                let (exp_d, exp_v) = curve.spring_state(from - stop, velocity, dt).unwrap();
                let pos = no_over.sample(t);
                let vel = no_over.motion_velocity(t);
                assert!(no_over.settling(t));
                assert!(pos >= lo && pos <= hi, "out of bounds at dt={dt}: {pos} not in [{lo}, {hi}]");
                if stop < from {
                    assert!(pos <= prev_pos + 1e-5, "non-monotonic toward {stop}: {pos} > {prev_pos}");
                } else {
                    assert!(pos >= prev_pos - 1e-5, "non-monotonic toward {stop}: {pos} < {prev_pos}");
                }
                assert!((pos - (stop + exp_d)).abs() < 1e-3, "position mismatch before stop: {pos} vs {}", stop + exp_d);
                assert!((vel - exp_v).abs() < 1e-2, "velocity mismatch before stop: {vel} vs {exp_v}");
                assert!((vel - prev_vel).abs() < 250.0, "velocity jump before stop: {prev_vel} -> {vel}");
                prev_pos = pos;
                prev_vel = vel;
                t += MS;
            }

            assert!(no_over.settling(end - 1));
            let just_before = no_over.sample(end - 1);
            assert!(just_before >= lo && just_before <= hi);
            assert!(!no_over.settling(end));
            assert_eq!(no_over.sample(end), stop);
            assert_eq!(no_over.motion_velocity(end), 0.0);
            assert!(no_over.finish(end));
            assert!(!no_over.finish(end));
        }

        for (name, spring, from, vel, stop) in [
            ("underdamped", SpringParams::new(0.5, 0.5, 500.0), -200.0f32, -1000.0f32, -390.0f32),
            ("overdamped", SpringParams::new(1.5, 0.5, 500.0), -340.0f32, -6000.0f32, -390.0f32),
        ] {
            let spec = SettleSpec::stops(vec![-390.0, 0.0, 390.0], spring, 300.0).no_overshoot();
            let zero_s = spring.curve().spring_first_zero(from - stop, vel).expect(name);
            let zero_ns = (zero_s as f64 * 1e9).ceil() as u64;
            let mut settle = DragSettle::at(from);
            assert_eq!(settle.settle_from(&spec, from, vel, start, false), stop, "{name}");
            let (lo, hi) = (from.min(stop), from.max(stop));
            for step in 0..=80u64 {
                let sample = settle.sample(start + step * MS);
                assert!(sample >= lo && sample <= hi, "{name} overshot at {step}ms: {sample}");
            }
            assert!(!settle.settling(start + zero_ns), "{name} should finish at zero crossing");
            assert_eq!(settle.sample(start + zero_ns), stop, "{name}");
        }

        let mut at_stop = DragSettle::at(-390.0);
        assert_eq!(at_stop.settle_from(&clamped, -390.0, -2000.0, start, false), -390.0);
        assert!(!at_stop.settling(start));
        assert_eq!(at_stop.sample(start), -390.0);

        let mut away = DragSettle::at(-50.0);
        assert_eq!(away.settle_from(&clamped, -50.0, -200.0, start, false), 0.0);
        for step in 0..=300u64 {
            let sample = away.sample(start + step * MS);
            assert!((-50.0..=0.0).contains(&sample), "velocity away from stop left bounds: {sample}");
        }
        assert_eq!(away.sample(start + 1_000 * MS), 0.0);
    }

    #[test]
    fn no_overshoot_short_sub_fling_release_moves_toward_home_on_first_frame_without_pause() {
        let spec = SettleSpec::stops(vec![-390.0, 0.0, 390.0], CAROUSEL_SPRING, 300.0).no_overshoot();
        let t0 = 100 * MS;

        let mut settle = DragSettle::at(0.0);
        let mut finger = DragVelocity::default();
        let _ = settle.press_at(&mut finger, t0, t0);
        let _ = settle.drag_at(&mut finger, &spec, -10.0, t0 + 40 * MS, t0 + 40 * MS, false);
        let release_ns = t0 + 41 * MS;
        assert_eq!(settle.release_at(&finger, &spec, Some(-10.0), release_ns, release_ns, false), 0.0);
        assert_eq!(settle.sample(release_ns), -10.0);
        let s16 = settle.sample(release_ns + 16 * MS);
        let s32 = settle.sample(release_ns + 32 * MS);
        let s48 = settle.sample(release_ns + 48 * MS);
        assert!(s16 > -10.0 && s16 < 0.0, "expected immediate return toward 0 at 16ms, got {s16}");
        assert!(s32 > s16 && s48 > s32 && s48 <= 0.0, "expected monotonic return: {s16}, {s32}, {s48}");

        let mut pos_settle = DragSettle::at(0.0);
        let _ = pos_settle.press_at(&mut finger, t0, t0);
        let _ = pos_settle.drag_at(&mut finger, &spec, 10.0, t0 + 40 * MS, t0 + 40 * MS, false);
        assert_eq!(pos_settle.release_at(&finger, &spec, Some(10.0), release_ns, release_ns, false), 0.0);
        let p16 = pos_settle.sample(release_ns + 16 * MS);
        let p32 = pos_settle.sample(release_ns + 32 * MS);
        assert!(p16 < 10.0 && p16 > 0.0, "expected immediate return toward 0 at 16ms, got {p16}");
        assert!(p32 < p16 && p32 >= 0.0, "expected monotonic return: {p16}, {p32}");

        let mut inward = DragSettle::at(-200.0);
        assert_eq!(inward.settle_from(&spec, -200.0, -400.0, release_ns, false), -390.0);
        assert!((inward.motion_velocity(release_ns) - -400.0).abs() < 1e-3);
        let i16 = inward.sample(release_ns + 16 * MS);
        assert!((-390.0..-200.0).contains(&i16));
    }
}
