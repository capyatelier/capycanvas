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
        (before >= slop * 4. && travel >= slop * 2. && !(0.75..1.3333334).contains(&(after / before))
            && length(delta(center(self.current), center(self.origins))) <= travel * 0.5
            && (from[0] * to[1] - from[1] * to[0]).abs() <= before * after * 0.45
            && length(delta(c, a)) >= slop && length(delta(d, b)) >= slop).then_some(after > before)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Transform { pub from: Point, pub to: Point, pub scale: f32, pub rotation: f32 }
impl Transform {
    pub(super) fn is_non_identity(self) -> bool {
        self.to != self.from || self.scale != 1.0 || self.rotation != 0.0
    }
}

pub(super) struct TransformStep {
    pub transform: Transform,
    pub prev_radius: f64,
    pub pan: [f64; 2],
    pub scale: f64,
    pub rotation: f64,
}

pub(super) fn reduce_transform<I>(pairs: I) -> Option<TransformStep>
where
    I: Iterator<Item = (Point, Point)> + Clone,
{
    let mut count = 0usize;
    let (mut px, mut py, mut qx, mut qy) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    for (a, b) in pairs.clone() {
        if !a[0].is_finite() || !a[1].is_finite() || !b[0].is_finite() || !b[1].is_finite() {
            return None;
        }
        px += f64::from(a[0]);
        py += f64::from(a[1]);
        qx += f64::from(b[0]);
        qy += f64::from(b[1]);
        count += 1;
    }
    if count < 2 { return None; }
    let n = count as f64;
    let (px, py) = (px / n, py / n);
    let (qx, qy) = (qx / n, qy / n);
    let (mut prev_dist, mut curr_dist) = (0.0f64, 0.0f64);
    let (mut rot_sum, mut rot_weight) = (0.0f64, 0.0f64);
    for (a, b) in pairs {
        let (ux, uy) = (f64::from(a[0]) - px, f64::from(a[1]) - py);
        let (vx, vy) = (f64::from(b[0]) - qx, f64::from(b[1]) - qy);
        prev_dist += ux.hypot(uy);
        curr_dist += vx.hypot(vy);
        let weight = 0.5 * (ux + vx).hypot(uy + vy);
        if weight > 0.0 {
            let cross = ux * vy - uy * vx;
            let dot = ux * vx + uy * vy;
            rot_sum += cross.atan2(dot) * weight;
            rot_weight += weight;
        }
    }
    let prev_radius = prev_dist / n;
    let curr_radius = curr_dist / n;
    let scale = if prev_radius > 0.0 && curr_radius > 0.0 {
        let ratio = curr_radius / prev_radius;
        if ratio.is_finite() && (ratio as f32).is_finite() && (ratio as f32) > 0.0 { ratio } else { 1.0 }
    } else {
        1.0
    };
    let rotation = if rot_weight > 0.0 { rot_sum / rot_weight } else { 0.0 };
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
