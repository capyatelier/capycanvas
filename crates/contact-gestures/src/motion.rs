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
impl PairMotion {
    pub fn transform(self) -> Option<Transform> {
        let [ab, cd] = [delta(self.origins[1], self.origins[0]), delta(self.current[1], self.current[0])];
        let (a, b) = (length(ab), length(cd));
        (a >= 4. && b >= 4.).then(|| Transform { from: center(self.origins), to: center(self.current), scale: b / a,
            rotation: cd[1].atan2(cd[0]) - ab[1].atan2(ab[0]) })
    }
}
