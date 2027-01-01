use crate::Modifiers;
use layer_core::authored::Affine64;
use layer_render::CursorSegment;

const UNIT_HANDLES: [[f64; 2]; 8] = [[0., 0.], [0.5, 0.], [1., 0.], [1., 0.5], [1., 1.], [0.5, 1.], [0., 1.], [0., 0.5]];
const UNIT_CORNERS: [[f64; 2]; 4] = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]];
const SHIFT_TURN_STEP: f64 = std::f64::consts::PI / 12.;
const HANDLE_CATCH: layer_core::Catch = layer_core::Catch { hold: 8., reach: 28. };
const PULL_FULL_PX: f64 = 40.;
const PULL_ZERO_PX: f64 = 120.;

pub(super) const FINGER_HANDLE_REACH_PT: f64 = 22.;
pub(super) const ROTATE_HANDLE_OFFSET_PT: f64 = 30.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct HandleReach {
    pub(super) full: f64,
    pub(super) near: f64,
}
impl HandleReach {
    pub(super) fn for_unit(unit: f64, tool: layer_engine::ToolKind) -> Self {
        let near = f64::from(super::rulers::HIT_DISTANCE) * unit;
        let full = if tool == layer_engine::ToolKind::Finger { FINGER_HANDLE_REACH_PT * unit } else { near };
        Self { full, near }
    }
    pub(super) fn scale_reach(self, corners: [[f64; 2]; 4], cells: [f64; 2], point: [f64; 2]) -> (f64, f64) {
        if !inside_quad(&corners, point) { return (self.full, self.full); }
        let [a, b, c, d] = corners;
        let dist = |p: [f64; 2], q: [f64; 2]| (q[0] - p[0]).hypot(q[1] - p[1]);
        let mid = |p: [f64; 2], q: [f64; 2]| [(p[0] + q[0]) * 0.5, (p[1] + q[1]) * 0.5];
        let u = [dist(a, b), dist(c, d), dist(mid(a, d), mid(b, c))]
            .into_iter().fold(f64::INFINITY, f64::min) / cells[0].max(1.);
        let v = [dist(b, c), dist(d, a), dist(mid(a, b), mid(d, c))]
            .into_iter().fold(f64::INFINITY, f64::min) / cells[1].max(1.);
        let room = u.min(v) * 0.5;
        (self.full.min(room), self.full.min(room.max(self.near)))
    }
}

impl<R: layer_render::CanvasRenderer> super::UiSession<R> {
    pub(super) fn handle_reach(&self, tool: layer_engine::ToolKind) -> HandleReach {
        HandleReach::for_unit(f64::from(self.ruler_unit()), tool)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum FrameHandle { Move, Scale([f64; 2]), Rotate, Pivot }

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct FrameTurn { pub start: f64, pub unit: f64 }

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Frame {
    pub unit: Affine64,
    pub pivot: [f64; 2],
    pub corners: Option<[[f64; 2]; 4]>,
}
impl Frame {
    pub fn moved(self, delta: Affine64) -> Self { Self { unit: delta.compose(self.unit), pivot: delta.map(self.pivot), corners: self.corners.map(|corners| corners.map(|p| delta.map(p))) } }
    pub fn padded(self, [across, down]: [f64; 2]) -> Self {
        let [a, b, c, d, _, _] = self.unit.0;
        let area = (a * d - b * c).abs().max(f64::MIN_POSITIVE);
        let unit = self.unit.compose(about([0.5; 2], [1. + 2. * across * c.hypot(d) / area, 0., 0., 1. + 2. * down * a.hypot(b) / area]));
        let corners = self.corners.map(|corners| std::array::from_fn(|corner| {
            let (from, to) = (self.unit.map(UNIT_CORNERS[corner]), unit.map(UNIT_CORNERS[corner]));
            [0, 1].map(|axis| corners[corner][axis] + to[axis] - from[axis])
        }));
        Self { unit, corners, ..self }
    }
    pub fn at(self, [u, v]: [f64; 2]) -> [f64; 2] {
        let Some([a, b, c, d]) = self.corners else { return self.unit.map([u, v]) };
        [0, 1].map(|axis| (a[axis] * (1. - u) + b[axis] * u) * (1. - v) + (d[axis] * (1. - u) + c[axis] * u) * v)
    }
    pub fn handles(self, unit: f64) -> Vec<(FrameHandle, [f64; 2])> {
        let top = self.at([0.5, 0.]);
        let centre = self.at([0.5, 0.5]);
        let outward = [top[0] - centre[0], top[1] - centre[1]];
        let length = outward[0].hypot(outward[1]).max(f64::MIN_POSITIVE);
        let offset = ROTATE_HANDLE_OFFSET_PT * unit;
        let rotate = [top[0] + outward[0] / length * offset, top[1] + outward[1] / length * offset];
        UNIT_HANDLES.into_iter().map(|unit| (FrameHandle::Scale(unit), self.at(unit)))
            .chain([(FrameHandle::Rotate, rotate), (FrameHandle::Pivot, self.pivot)]).collect()
    }
    pub fn corners(self) -> [[f64; 2]; 4] {
        self.corners.unwrap_or_else(|| UNIT_CORNERS.map(|u| self.unit.map(u)))
    }
    pub fn min_uniform_scale(self) -> f64 {
        let [a, b, c, d, _, _] = self.unit.0;
        (1. / a.hypot(b).max(f64::MIN_POSITIVE)).max(1. / c.hypot(d).max(f64::MIN_POSITIVE)).min(1.)
    }
    pub fn hit(self, point: [f64; 2], unit: f64, reach: HandleReach) -> Option<FrameHandle> {
        let (edge, other) = reach.scale_reach(self.corners(), [2., 2.], point);
        self.handles(unit).into_iter().map(|(handle, at)| ((at[0] - point[0]).hypot(at[1] - point[1]), handle))
            .filter(|(distance, handle)| *distance <= match handle { FrameHandle::Scale(_) => edge, FrameHandle::Pivot => reach.near, _ => other })
            .min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, handle)| handle)
    }
    pub fn delta(self, handle: FrameHandle, press: [f64; 2], point: [f64; 2], modifiers: Modifiers, aspect: bool, turn: FrameTurn) -> Option<Affine64> {
        Some(match handle {
            FrameHandle::Rotate => {
                let angle = rotate_turn(turn.start, self.pivot, press, point, modifiers.shift, turn.unit);
                if angle == 0. { return Some(Affine64::default()); }
                let (sin, cos) = angle.sin_cos();
                about(self.pivot, [cos, sin, -sin, cos])
            }
            FrameHandle::Scale(handle) => {
                let inverse = self.unit.inverse()?;
                let anchor = if modifiers.alt { inverse.map(self.pivot) } else { handle.map(|v| 1. - v) };
                let q = inverse.map(point);
                let mut scale = [0, 1].map(|axis| {
                    let span = handle[axis] - anchor[axis];
                    if handle[axis] == 0.5 || span == 0. { 1. } else { (q[axis] - anchor[axis]) / span }
                });
                if (aspect || modifiers.shift) && handle[0] != 0.5 && handle[1] != 0.5 {
                    let factor = if (scale[0] - 1.).abs() >= (scale[1] - 1.).abs() { scale[0] } else { scale[1] };
                    scale = [factor; 2];
                }
                if scale.iter().any(|v| !v.is_finite()) { return None; }
                let [a, b, c, d, _, _] = self.unit.0;
                let sides = [a.hypot(b), c.hypot(d)];
                let scale = [0, 1].map(|axis| {
                    let least = (1. / sides[axis]).min(1.);
                    if scale[axis].abs() >= least { scale[axis] } else if scale[axis] < 0. { -least } else { least }
                });
                self.unit.compose(about(anchor, [scale[0], 0., 0., scale[1]])).compose(inverse)
            }
            FrameHandle::Move | FrameHandle::Pivot => return None,
        })
    }
    pub fn append_handles(self, unit: f64, point: impl Fn([f64; 2]) -> [f32; 2], pivot: bool, segments: &mut Vec<CursorSegment>) {
        let handles = self.handles(unit);
        if let Some((_, rotate)) = handles.iter().find(|(handle, _)| *handle == FrameHandle::Rotate) {
            segments.push(CursorSegment { from: point(self.at([0.5, 0.])), to: point(*rotate), distance: 0., marker: 1., scale: 1. });
        }
        for (handle, at) in handles.into_iter().filter(|(handle, _)| pivot || *handle != FrameHandle::Pivot) {
            let [x, y] = point(at);
            let half = super::operation::HANDLE_HALF_SIZE;
            segments.push(CursorSegment { from: [x - half, y - half], to: [x + half, y + half], distance: 0., marker: if handle == FrameHandle::Pivot { 5. } else { 2. }, scale: 1. });
        }
    }
}

pub(super) fn rotate_turn(start: f64, pivot: [f64; 2], press: [f64; 2], point: [f64; 2], shift: bool, unit: f64) -> f64 {
    if point == press { return 0.; }
    let angle = |p: [f64; 2]| (p[1] - pivot[1]).atan2(p[0] - pivot[0]);
    let raw = angle(point) - angle(press);
    let free = start + raw;
    if shift { return (free / SHIFT_TURN_STEP).round() * SHIFT_TURN_STEP - start; }
    if raw == 0. { return 0.; }
    let press_r = (press[0] - pivot[0]).hypot(press[1] - pivot[1]);
    let point_r = (point[0] - pivot[0]).hypot(point[1] - pivot[1]);
    let unit = unit.max(f64::MIN_POSITIVE);
    let beyond = (point_r - press_r) / unit;
    let strength = if beyond <= PULL_FULL_PX {
        1.
    } else if beyond >= PULL_ZERO_PX {
        0.
    } else {
        let t = (beyond - PULL_FULL_PX) / (PULL_ZERO_PX - PULL_FULL_PX);
        1. - t * t * (3. - 2. * t)
    };
    let caught = super::rulers::caught_angle(HANDLE_CATCH, start, free, press_r, unit);
    free + strength * (caught - free) - start
}
pub(super) fn inside_quad(quad: &[[f64; 2]; 4], p: [f64; 2]) -> bool {
    let side = |a: [f64; 2], b: [f64; 2]| (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
    let sides = [0, 1, 2, 3].map(|i| side(quad[i], quad[(i + 1) % 4]));
    if sides.iter().any(|s| *s != 0.) && (sides.iter().all(|s| *s >= 0.) || sides.iter().all(|s| *s <= 0.)) { return true; }
    let mut inside = false;
    for i in 0..4 {
        let (a, b) = (quad[i], quad[(i + 1) % 4]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]) { inside = !inside; }
    }
    inside
}
pub(super) fn translation(delta: [f64; 2]) -> Affine64 { Affine64([1., 0., 0., 1., delta[0], delta[1]]) }
pub(super) fn about(pivot: [f64; 2], linear: [f64; 4]) -> Affine64 {
    translation(pivot).compose(Affine64([linear[0], linear[1], linear[2], linear[3], 0., 0.])).compose(translation([-pivot[0], -pivot[1]]))
}
