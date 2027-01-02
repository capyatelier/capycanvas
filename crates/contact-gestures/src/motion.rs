type Point = [f32; 2];
fn delta(a: Point, b: Point) -> Point { [a[0] - b[0], a[1] - b[1]] }
fn length([x, y]: Point) -> f32 { x.hypot(y) }
fn center([a, b]: [Point; 2]) -> Point { [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5] }
fn dot(a: Point, b: Point) -> f32 { a[0] * b[0] + a[1] * b[1] }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis { Horizontal, Vertical }
impl Axis {
    pub const fn along(self, v: Point) -> f32 { match self { Self::Horizontal => v[0], Self::Vertical => v[1] } }
    pub const fn vector(self, length: f32) -> Point { match self { Self::Horizontal => [length, 0.0], Self::Vertical => [0.0, length] } }
    pub fn of_delta(d: Point) -> Self {
        if d[0].abs() > d[1].abs() * 1.15 { Self::Horizontal } else { Self::Vertical }
    }
    pub fn motion(origin: Point, position: Point, slop: f32) -> Option<Self> {
        let d = delta(position, origin);
        (length(d) >= slop).then(|| Self::of_delta(d))
    }
}

pub const QUICK_PINCH_MAX_NS: u64 = 300_000_000;
pub const QUICK_PINCH_LIFT_NS: u64 = 100_000_000;
pub const QUICK_PINCH_IN_MAX: f32 = 0.75;
pub const QUICK_PINCH_OUT_MIN: f32 = 1.3333334;
pub const QUICK_PINCH_MAX_SIN_TURN: f32 = 0.45;
const QUICK_PINCH_MAX_REVERSAL: f32 = 1.05;
const QUICK_PINCH_MAX_DRIFT_SLOP: f32 = 3.0;
const CROSSING_TURN: f64 = std::f64::consts::PI * 5.0 / 6.0;

#[derive(Clone, Copy, Debug)]
pub struct PairMotion { pub origins: [Point; 2], pub current: [Point; 2] }
impl PairMotion {
    pub fn converged(self, slop: f32, ratio: f32) -> bool {
        let [a, b] = self.origins;
        let [c, d] = self.current;
        let axis = delta(b, a);
        let start = length(axis);
        start >= slop * 4. && length(delta(d, c)) < start * ratio
            && dot(delta(c, a), axis) > slop * start && dot(delta(d, b), axis) < -slop * start
    }
    pub(super) fn quick_pinch(self, slop: f32) -> Option<bool> {
        let [a, b] = self.origins;
        let [c, d] = self.current;
        let from = delta(b, a);
        let to = delta(d, c);
        let (before, after) = (length(from), length(to));
        let travel = (before - after).abs();
        (before >= slop * 4. && travel >= slop * 2. && !(QUICK_PINCH_IN_MAX..QUICK_PINCH_OUT_MIN).contains(&(after / before))
            && length(delta(center(self.current), center(self.origins))) <= travel * 0.5
            && (from[0] * to[1] - from[1] * to[0]).abs() <= before * after * QUICK_PINCH_MAX_SIN_TURN
            && length(delta(c, a)) >= slop && length(delta(d, b)) >= slop).then_some(after > before)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ScaleQuickPinch {
    start_ns: u64,
    last_ns: u64,
    last_move_ns: Option<u64>,
    scale: f32,
    min_scale: f32,
    max_scale: f32,
    rotation: f32,
    max_turn: f32,
    drift: Point,
    max_drift: f32,
    rejected: bool,
}

impl ScaleQuickPinch {
    pub const fn new(start_ns: u64) -> Self {
        Self {
            start_ns, last_ns: start_ns, last_move_ns: None,
            scale: 1.0, min_scale: 1.0, max_scale: 1.0,
            rotation: 0.0, max_turn: 0.0, drift: [0.0, 0.0], max_drift: 0.0, rejected: false,
        }
    }

    pub fn update(&mut self, scale: f32, delta: Point, rotation: f32, time_ns: u64) {
        if self.rejected || time_ns < self.last_ns || !scale.is_finite() || scale <= 0.0
            || !rotation.is_finite() || !delta[0].is_finite() || !delta[1].is_finite()
        {
            self.rejected = true;
            return;
        }
        self.last_ns = time_ns;
        if (scale - self.scale).abs() > 1e-4 { self.last_move_ns = Some(time_ns); }
        self.scale = scale;
        (self.min_scale, self.max_scale) = (self.min_scale.min(scale), self.max_scale.max(scale));
        self.rotation += rotation;
        self.max_turn = self.max_turn.max(self.rotation.abs());
        self.drift = [self.drift[0] + delta[0], self.drift[1] + delta[1]];
        self.max_drift = self.max_drift.max(length(self.drift));
    }

    pub fn finish(&self, time_ns: u64, cancelled: bool, slop: f32) -> Option<bool> {
        let last_move = self.last_move_ns?;
        if cancelled || self.rejected || time_ns < self.last_ns || !slop.is_finite() || slop <= 0.0
            || time_ns - self.start_ns > QUICK_PINCH_MAX_NS || time_ns - last_move > QUICK_PINCH_LIFT_NS
            || self.max_turn > QUICK_PINCH_MAX_SIN_TURN.asin() || self.max_drift > slop * QUICK_PINCH_MAX_DRIFT_SLOP
        {
            return None;
        }
        if self.scale < QUICK_PINCH_IN_MAX {
            (self.max_scale <= QUICK_PINCH_MAX_REVERSAL && self.scale <= self.min_scale * QUICK_PINCH_MAX_REVERSAL).then_some(false)
        } else if self.scale >= QUICK_PINCH_OUT_MIN {
            (self.min_scale * QUICK_PINCH_MAX_REVERSAL >= 1.0 && self.max_scale <= self.scale * QUICK_PINCH_MAX_REVERSAL).then_some(true)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Transform { pub from: Point, pub to: Point, pub scale: f32, pub rotation: f32 }
impl Transform {
    pub(super) fn is_non_identity(self) -> bool {
        self.to != self.from || self.scale != 1.0 || self.rotation != 0.0
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TransformAccum {
    pan: [f64; 2],
    zoom: f64,
    rotation: f64,
}
impl Default for TransformAccum {
    fn default() -> Self { Self { pan: [0.0; 2], zoom: 1.0, rotation: 0.0 } }
}
impl TransformAccum {
    pub fn step(&mut self, pair: [(Point, Point); 2], slop: f32) -> Option<Transform> {
        let step = reduce_transform(pair)?;
        self.pan[0] += step.pan[0];
        self.pan[1] += step.pan[1];
        self.zoom *= step.scale;
        self.rotation += step.rotation;
        let slop = f64::from(slop);
        let pan_motion = self.pan[0].hypot(self.pan[1]);
        let zoom_motion = (1.0 - self.zoom).abs() * step.prev_radius;
        let rotation_motion = self.rotation.abs() * step.prev_radius;
        (pan_motion > slop || zoom_motion > slop || rotation_motion > slop)
            .then(|| self.ending_at(step.transform.to))
    }

    fn ending_at(self, to: Point) -> Transform {
        let from = [0, 1].map(|axis| (f64::from(to[axis]) - self.pan[axis]) as f32);
        Transform { from, to, scale: self.zoom as f32, rotation: self.rotation as f32 }
    }
}

pub(super) struct TransformStep {
    pub transform: Transform,
    pub prev_radius: f64,
    pub pan: [f64; 2],
    pub scale: f64,
    pub rotation: f64,
}

pub(super) fn opposing_motion(a0: Point, a1: Point, b0: Point, b1: Point, slop: f32) -> bool {
    let da = delta(a1, a0);
    let db = delta(b1, b0);
    length(da) >= slop && length(db) >= slop && dot(da, db) < 0.0
}

pub(super) fn reduce_transform([(a0, b0), (a1, b1)]: [(Point, Point); 2]) -> Option<TransformStep> {
    if ![a0[0], a0[1], b0[0], b0[1], a1[0], a1[1], b1[0], b1[1]].into_iter().all(f32::is_finite) {
        return None;
    }
    let (px, py) = (0.5 * (f64::from(a0[0]) + f64::from(a1[0])), 0.5 * (f64::from(a0[1]) + f64::from(a1[1])));
    let (qx, qy) = (0.5 * (f64::from(b0[0]) + f64::from(b1[0])), 0.5 * (f64::from(b0[1]) + f64::from(b1[1])));
    let (ux, uy) = (f64::from(a1[0]) - px, f64::from(a1[1]) - py);
    let (vx, vy) = (f64::from(b1[0]) - qx, f64::from(b1[1]) - qy);
    let (prev_radius, curr_radius) = (ux.hypot(uy), vx.hypot(vy));
    let scale = if prev_radius > 0.0 && curr_radius > 0.0 {
        let ratio = curr_radius / prev_radius;
        if ratio.is_finite() && (ratio as f32).is_finite() && (ratio as f32) > 0.0 { ratio } else { 1.0 }
    } else {
        1.0
    };
    let rotation = if prev_radius > 0.0 && curr_radius > 0.0 {
        let turn = (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
        if turn.abs() <= CROSSING_TURN { turn } else { 0.0 }
    } else {
        0.0
    };
    let pan = [qx - px, qy - py];
    if !pan[0].is_finite() || !pan[1].is_finite() || !rotation.is_finite() || !prev_radius.is_finite() {
        return None;
    }
    Some(TransformStep {
        transform: Transform {
            from: [px as f32, py as f32],
            to: [qx as f32, qy as f32],
            scale: scale as f32,
            rotation: rotation as f32,
        },
        prev_radius,
        pan,
        scale,
        rotation,
    })
}
