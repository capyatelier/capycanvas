//! Document-space drawing guides. Snapping is geometry, never pixel rendering.
use crate::{Affine, DocumentError, Point, Rect, Symmetry, SymmetryMode};
use serde::{Deserialize, Serialize};
use std::f32::consts::{FRAC_PI_2, PI};

pub(crate) const MAX_RULERS: usize = 1024;
pub const PERSPECTIVE_CHOOSE_PX: f32 = 6.;
const PERSPECTIVE_ON_POINT_SCORE: f32 = 0.26;
const PERSPECTIVE_SIDE_GAP: f32 = 0.1;
const PERSPECTIVE_SIDE_LIMIT: f32 = 40.;
const PERSPECTIVE_UPRIGHT_LIMIT: f32 = 60.;
const ISO_COS30: f32 = 0.866_025_4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RulerKind { #[default] Straight, Parallel, Radial, Symmetry, Perspective }
impl RulerKind {
    pub fn exclusive(self) -> bool { matches!(self, Self::Symmetry | Self::Perspective) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PerspectiveDirection { Depth, Across, Left, Right, Upright }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PerspectivePreset { OnePoint, TwoPoint, ThreePoint, Isometric }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PerspectiveOff(u8);
impl PerspectiveOff {
    pub const EMPTY: Self = Self(0);
    pub fn is_empty(self) -> bool { self.0 == 0 }
    pub fn contains(self, slot: usize) -> bool { slot < 3 && (self.0 & (1 << slot)) != 0 }
    pub fn set(&mut self, slot: usize, off: bool) { if slot < 3 { if off { self.0 |= 1 << slot; } else { self.0 &= !(1 << slot); } } }
    pub fn toggle(&mut self, slot: usize) { if slot < 3 { self.0 ^= 1 << slot; } }
    pub fn mask(self) -> u8 { self.0 }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "points", rename_all = "snake_case")]
pub enum PerspectivePoints {
    One { depth: f32 },
    Two { left: Option<f32>, right: Option<f32> },
    Three { left: Option<f32>, right: Option<f32>, upright: Option<Point> },
    Isometric,
}
impl PerspectivePoints {
    pub fn directions(self) -> [PerspectiveDirection; 3] {
        use PerspectiveDirection as D;
        match self {
            Self::One { .. } => [D::Depth, D::Across, D::Upright],
            Self::Two { .. } | Self::Three { .. } | Self::Isometric => [D::Left, D::Right, D::Upright],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PerspectiveTarget { Point(Point), Parallel(Point) }

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Perspective {
    pub place: Affine,
    pub points: PerspectivePoints,
    #[serde(default)]
    pub off: PerspectiveOff,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RulerGeometry {
    Straight { start: Point, end: Point },
    Parallel { start: Point, end: Point },
    Radial { center: Point },
    Symmetry { center: Point, end: Point, mode: SymmetryMode, sections: u8 },
    Perspective(Perspective),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ruler {
    pub id: crate::authored::PortableId,
    pub geometry: RulerGeometry,
    #[serde(default)]
    pub paused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<crate::authored::PortableId>,
}
impl Ruler {
    pub fn new(id: crate::authored::PortableId, geometry: RulerGeometry) -> Self {
        Self { id, geometry, paused: false, layer: None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RulerConstraint {
    pub origin: Point,
    pub direction: Option<Point>,
    choices: [Point; 3],
    choice_count: u8,
    on_point: bool,
}

fn add(a: Point, b: Point, k: f32) -> Point { Point { x: a.x + b.x * k, y: a.y + b.y * k } }
fn sub(a: Point, b: Point) -> Point { Point { x: a.x - b.x, y: a.y - b.y } }
fn unit(d: Point) -> Option<Point> {
    let length = d.x.hypot(d.y);
    if length.is_finite() && length >= 0.001 { Some(Point { x: d.x / length, y: d.y / length }) } else { None }
}
fn dot(a: Point, b: Point) -> f32 { a.x * b.x + a.y * b.y }
fn cross(a: Point, b: Point) -> f32 { a.x * b.y - a.y * b.x }
fn nearest_direction<T: Copy>(m: Point, items: impl IntoIterator<Item = (T, Option<Point>)>) -> Option<(T, Point)> {
    items
        .into_iter()
        .map(|(item, dir)| (dir.map_or(PERSPECTIVE_ON_POINT_SCORE, |d| cross(d, m).abs()), item, dir.unwrap_or(m)))
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, item, dir)| (item, dir))
}
fn linear(affine: Affine, v: Point) -> Point {
    let [a, b, c, d, _, _] = affine.0;
    Point { x: a * v.x + c * v.y, y: b * v.x + d * v.y }
}
fn clip_ray(origin: Point, d: Point, bounds: Rect) -> Option<[Point; 2]> {
    let mut range = [f32::NEG_INFINITY, f32::INFINITY];
    for (o, v, lo, hi) in [(origin.x, d.x, bounds.min.x, bounds.max.x), (origin.y, d.y, bounds.min.y, bounds.max.y)] {
        if v.abs() < 0.000001 {
            if o < lo || o > hi { return None; }
        } else {
            let (a, b) = ((lo - o) / v, (hi - o) / v);
            range[0] = range[0].max(a.min(b));
            range[1] = range[1].min(a.max(b));
        }
    }
    (range[0] <= range[1]).then(|| range.map(|t| add(origin, d, t)))
}

impl Perspective {
    pub fn origin(self) -> Point { self.place.map(Point::default()) }
    pub fn horizon_axis(self) -> Option<Point> { unit(linear(self.place, Point { x: 1., y: 0. })) }
    pub fn angle(self) -> f32 { self.place.0[1].atan2(self.place.0[0]) }
    pub fn shown_angle(self) -> f32 {
        let a = (self.angle() + FRAC_PI_2).rem_euclid(PI) - FRAC_PI_2;
        if a.abs() < 1e-5 { 0. } else { a }
    }
    pub fn transformed(self, affine: Affine) -> Self { Self { place: self.place.then(affine), ..self } }
    pub fn is_isometric(self) -> bool { matches!(self.points, PerspectivePoints::Isometric) }
    pub fn point_count(self) -> usize {
        match self.points {
            PerspectivePoints::One { .. } => 1,
            PerspectivePoints::Two { left, right } => usize::from(left.is_some()) + usize::from(right.is_some()),
            PerspectivePoints::Three { left, right, upright } => usize::from(left.is_some()) + usize::from(right.is_some()) + usize::from(upright.is_some()),
            PerspectivePoints::Isometric => 0,
        }
    }
    pub fn active_preset(self) -> PerspectivePreset {
        match self.point_count() { 0 => PerspectivePreset::Isometric, 1 => PerspectivePreset::OnePoint, 2 => PerspectivePreset::TwoPoint, _ => PerspectivePreset::ThreePoint }
    }
    pub fn sides_swapped(self) -> bool {
        match self.points {
            PerspectivePoints::One { .. } => false,
            PerspectivePoints::Isometric => self.place.0[0] * self.place.0[3] - self.place.0[1] * self.place.0[2] < 0.,
            PerspectivePoints::Two { .. } | PerspectivePoints::Three { .. } => self.place.0[0] < 0. || (self.place.0[0] == 0. && self.place.0[1] < 0.),
        }
    }
    pub fn display_slots(self) -> [usize; 3] { if self.sides_swapped() { [1, 0, 2] } else { [0, 1, 2] } }
    pub fn settable(self) -> &'static [usize] {
        match self.points {
            PerspectivePoints::One { .. } => &[0],
            PerspectivePoints::Two { .. } => &[0, 1],
            PerspectivePoints::Three { .. } => &[0, 1, 2],
            PerspectivePoints::Isometric => &[],
        }
    }
    pub fn fan_slots(self) -> &'static [usize] {
        match self.points {
            PerspectivePoints::One { .. } => &[0],
            PerspectivePoints::Two { .. } | PerspectivePoints::Three { upright: None, .. } => &[0, 1],
            PerspectivePoints::Three { upright: Some(_), .. } | PerspectivePoints::Isometric => &[0, 1, 2],
        }
    }
    pub fn can_delete_point(self, slot: usize) -> bool {
        match (self.points, slot) {
            (PerspectivePoints::Two { left, right } | PerspectivePoints::Three { left, right, .. }, 0 | 1) => left.is_some() && right.is_some(),
            (PerspectivePoints::Three { upright, .. }, 2) => upright.is_some(),
            _ => false,
        }
    }
    pub fn delete_point(mut self, slot: usize) -> Self {
        if !self.can_delete_point(slot) { return self; }
        match (&mut self.points, slot) {
            (PerspectivePoints::Two { left, .. } | PerspectivePoints::Three { left, .. }, 0) => *left = None,
            (PerspectivePoints::Two { right, .. } | PerspectivePoints::Three { right, .. }, 1) => *right = None,
            (PerspectivePoints::Three { upright, .. }, 2) => *upright = None,
            _ => {}
        }
        self
    }
    pub fn targets(self) -> [PerspectiveTarget; 3] {
        let dir = |v: Point| PerspectiveTarget::Parallel(unit(linear(self.place, v)).unwrap_or(v));
        let pt = |p: Point| PerspectiveTarget::Point(self.place.map(p));
        let side = |x: Option<f32>| x.map_or_else(|| dir(Point { x: 1., y: 0. }), |x| pt(Point { x, y: 0. }));
        match self.points {
            PerspectivePoints::One { depth } => [pt(Point { x: depth, y: 0. }), dir(Point { x: 1., y: 0. }), dir(Point { x: 0., y: 1. })],
            PerspectivePoints::Two { left, right } => [side(left), side(right), dir(Point { x: 0., y: 1. })],
            PerspectivePoints::Three { left, right, upright } => [side(left), side(right), upright.map_or_else(|| dir(Point { x: 0., y: 1. }), pt)],
            PerspectivePoints::Isometric => [dir(Point { x: ISO_COS30, y: 0.5 }), dir(Point { x: ISO_COS30, y: -0.5 }), dir(Point { x: 0., y: 1. })],
        }
    }
    pub fn target_direction(target: PerspectiveTarget, from: Point) -> Option<Point> {
        match target {
            PerspectiveTarget::Parallel(d) => Some(d),
            PerspectiveTarget::Point(pt) => (pt.distance(from) >= 1.).then(|| unit(sub(pt, from))).flatten(),
        }
    }
    pub fn choose_slot(self, from: Point, to: Point, among: &[usize]) -> Option<usize> {
        let m = unit(sub(to, from))?;
        let targets = self.targets();
        nearest_direction(m, among.iter().copied().filter(|&i| i < 3).map(|i| (i, Self::target_direction(targets[i], from)))).map(|(i, _)| i)
    }
    pub fn horizon_line(self, bounds: Rect) -> Option<[Point; 2]> {
        (!self.is_isometric()).then(|| clip_ray(self.origin(), self.horizon_axis()?, bounds)).flatten()
    }
    pub fn fan_lines(self, slot: usize, bounds: Rect, count: u8) -> Vec<[Point; 2]> {
        if count == 0 || slot >= 3 { return Vec::new(); }
        let (corners, mid) = (bounds.corners(), Point { x: (bounds.min.x + bounds.max.x) * 0.5, y: (bounds.min.y + bounds.max.y) * 0.5 });
        let mut out = Vec::new();
        match self.targets()[slot] {
            PerspectiveTarget::Parallel(dir) => {
                let side = Point { x: -dir.y, y: dir.x };
                let half = corners.iter().map(|&c| dot(sub(c, mid), side).abs()).fold(0.0f32, f32::max);
                let gap = half * 2. / f32::from(count);
                for k in -((i32::from(count) + 1) / 2)..=(i32::from(count) / 2) {
                    out.extend(clip_ray(add(mid, side, k as f32 * gap), dir, bounds));
                }
            }
            PerspectiveTarget::Point(pt) => {
                let Some(u) = self.horizon_axis() else { return out };
                let inside = pt.x > bounds.min.x && pt.x < bounds.max.x && pt.y > bounds.min.y && pt.y < bounds.max.y;
                let flip = if dot(sub(mid, pt), u) < 0. { -1. } else { 1. };
                let base = (u.y * flip).atan2(u.x * flip);
                let turn = |c: Point| { let mut a = (c.y - pt.y).atan2(c.x - pt.x) - base; while a > PI { a -= 2. * PI; } while a < -PI { a += 2. * PI; } a };
                let (lo, hi, step) = if inside {
                    (0., PI * 0.999, PI / f32::from(count))
                } else {
                    let angles = corners.map(turn);
                    let (lo, hi) = (angles.into_iter().fold(f32::INFINITY, f32::min), angles.into_iter().fold(f32::NEG_INFINITY, f32::max));
                    (lo, hi, (hi - lo) / f32::from(count))
                };
                if step > 1e-6 {
                    let mut k = (lo / step).ceil() as i32;
                    while (k as f32) * step <= hi + 1e-5 {
                        let (sin, cos) = (base + (k as f32) * step).sin_cos();
                        out.extend(clip_ray(pt, Point { x: cos, y: sin }, bounds));
                        k += 1;
                    }
                }
            }
        }
        out
    }
    pub fn preset(kind: PerspectivePreset, page_size: Point, was: Option<Self>) -> Self {
        let (w, h) = (page_size.x.max(1.), page_size.y.max(1.));
        let mid = Point { x: w * 0.5, y: h * 0.5 };
        let scale_x = |place: Affine| place.0[0].hypot(place.0[1]).max(1e-6);
        let tilted = |g: Option<Self>| g.map_or((Point { x: 1., y: 0. }, Point { x: 0., y: 1. }, 0.), |g| {
            let (sin, cos) = g.shown_angle().sin_cos();
            let (u, v) = (Point { x: cos, y: sin }, Point { x: -sin, y: cos });
            (u, v, dot(sub(g.origin(), mid), v))
        });
        match kind {
            PerspectivePreset::OnePoint => {
                let place = was.map_or(Affine::translation(mid), |g| g.place);
                let gw = w / scale_x(place);
                let depth = match was.map(|g| g.points) {
                    None | Some(PerspectivePoints::Isometric) => 0.,
                    Some(PerspectivePoints::One { depth }) => depth,
                    Some(PerspectivePoints::Two { left, right } | PerspectivePoints::Three { left, right, .. }) => {
                        let near = [left, right].into_iter().flatten().min_by(|a, b| a.abs().total_cmp(&b.abs())).unwrap_or(0.);
                        if near.abs() > gw { 0. } else { near }
                    }
                };
                Self { place, points: PerspectivePoints::One { depth }, off: PerspectiveOff::EMPTY }
            }
            PerspectivePreset::TwoPoint => {
                let place = was.map_or(Affine::translation(mid), |g| g.place);
                let (sx, gw) = (scale_x(place), w / scale_x(place));
                let (left, right) = match was.map(|g| g.points) {
                    Some(PerspectivePoints::Two { left, right } | PerspectivePoints::Three { left, right, .. }) => match (left, right) {
                        (Some(l), Some(r)) => (Some(l), Some(r)),
                        (Some(l), None) => (Some(l), Some((1.5 * gw).max(l + 0.1 * gw))),
                        (None, Some(r)) => (Some((-1.5 * gw).min(r - 0.1 * gw)), Some(r)),
                        (None, None) => (Some(-1.5 * gw), Some(1.5 * gw)),
                    },
                    Some(PerspectivePoints::One { depth }) => {
                        let kept = (depth.abs() * sx > 1.).then_some(depth);
                        (if kept.is_some_and(|k| k < 0.) { kept } else { Some(-1.5 * gw) }, if kept.is_some_and(|k| k > 0.) { kept } else { Some(1.5 * gw) })
                    }
                    _ => (Some(-1.5 * gw), Some(1.5 * gw)),
                };
                Self { place, points: PerspectivePoints::Two { left, right }, off: PerspectiveOff::EMPTY }
            }
            PerspectivePreset::ThreePoint => {
                let (u, v, hy) = tilted(was);
                let lift = if was.is_some_and(|g| !g.is_isometric()) && hy > 0.12 * h { 0.36 * h } else { -0.36 * h };
                let f = (1.05 * w).max(0.8 * h);
                let side = f.hypot(lift);
                let origin = add(mid, v, lift);
                Self {
                    place: Affine([u.x, u.y, v.x, v.y, origin.x, origin.y]),
                    points: PerspectivePoints::Three { left: Some(-side), right: Some(side), upright: Some(Point { x: 0., y: -(f * f / lift + lift) }) },
                    off: PerspectiveOff::EMPTY,
                }
            }
            PerspectivePreset::Isometric => {
                let (u, v, hy) = tilted(was);
                let origin = add(mid, v, hy);
                Self { place: Affine([u.x, u.y, v.x, v.y, origin.x, origin.y]), points: PerspectivePoints::Isometric, off: PerspectiveOff::EMPTY }
            }
        }
    }
    fn limit_side(x: f32, other: Option<f32>, is_right: bool, gw: f32) -> Option<f32> {
        let (gap, lim) = (PERSPECTIVE_SIDE_GAP * gw, PERSPECTIVE_SIDE_LIMIT * gw);
        if is_right {
            let lo = other.map_or(-lim, |l| (l + gap).max(-lim));
            (lo <= lim).then(|| x.clamp(lo, lim))
        } else {
            let hi = other.map_or(lim, |r| (r - gap).min(lim));
            (hi >= -lim).then(|| x.clamp(-lim, hi))
        }
    }
    fn limit_upright(p: Point, gw: f32, gh: f32) -> Point {
        Point { x: p.x.clamp(-PERSPECTIVE_SIDE_LIMIT * gw, PERSPECTIVE_SIDE_LIMIT * gw), y: p.y.clamp(-PERSPECTIVE_UPRIGHT_LIMIT * gh, PERSPECTIVE_UPRIGHT_LIMIT * gh) }
    }
    pub fn move_point(mut self, slot: usize, press: Point, current: Point, page: Point, catch_doc: f32) -> Self {
        let Some(inv) = self.place.inverse() else { return self };
        let (a, b) = (inv.map(press), inv.map(current));
        let (du, dv) = (b.x - a.x, b.y - a.y);
        let (sx, sy) = (self.place.0[0].hypot(self.place.0[1]).max(1e-6), self.place.0[2].hypot(self.place.0[3]).max(1e-6));
        let (gw, gh) = (page.x.max(1.) / sx, page.x.max(1.) / sy);
        let settle = |v: f32, to: f32| if (v - to).abs() < catch_doc / sx { to } else { v };
        match (&mut self.points, slot) {
            (PerspectivePoints::One { depth }, 0) => {
                let mid_x = inv.map(Point { x: page.x * 0.5, y: page.y * 0.5 }).x;
                if let Some(next) = Self::limit_side(settle(*depth + du, mid_x), None, false, gw) { *depth = next; }
                self = self.transformed(Affine::translation(Point { x: self.place.0[2] * dv, y: self.place.0[3] * dv }));
            }
            (PerspectivePoints::Two { left: Some(l), right } | PerspectivePoints::Three { left: Some(l), right, .. }, 0) => {
                if let Some(next) = Self::limit_side(*l + du, *right, false, gw) { *l = next; }
            }
            (PerspectivePoints::Two { left, right: Some(r) } | PerspectivePoints::Three { left, right: Some(r), .. }, 1) => {
                if let Some(next) = Self::limit_side(*r + du, *left, true, gw) { *r = next; }
            }
            (PerspectivePoints::Three { upright: Some(up), .. }, 2) => {
                *up = Self::limit_upright(Point { x: settle(up.x + du, 0.), y: up.y + dv }, gw, gh);
            }
            _ => {}
        }
        self
    }
    pub fn move_horizon(self, press: Point, current: Point, page: Point, catch_doc: f32) -> Self {
        let Some(inv) = self.place.inverse() else { return self };
        let (a, b) = (inv.map(press), inv.map(current));
        let (du, dv) = (b.x - a.x, b.y - a.y);
        let (sx, sy) = (self.place.0[0].hypot(self.place.0[1]).max(1e-6), self.place.0[2].hypot(self.place.0[3]).max(1e-6));
        let du = if du.abs() < catch_doc / sx { 0. } else { du };
        let mid_y = inv.map(Point { x: page.x * 0.5, y: page.y * 0.5 }).y;
        let dv = if (dv - mid_y).abs() < catch_doc / sy { mid_y } else { dv };
        self.transformed(Affine::translation(Point { x: self.place.0[0] * du + self.place.0[2] * dv, y: self.place.0[1] * du + self.place.0[3] * dv }))
    }
    pub fn set_edge(mut self, dir: usize, start: Point, end: Point, chosen: Option<usize>, page_width: f32, doc_per_px: f32) -> Self {
        let Some(inv) = self.place.inverse() else { return self };
        let (a, b) = (inv.map(start), inv.map(end));
        let Some(m) = unit(sub(b, a)) else { return self };
        let (scale_x, scale_y) = (self.place.0[0].hypot(self.place.0[1]).max(1e-6), self.place.0[2].hypot(self.place.0[3]).max(1e-6));
        let (gw, gh) = (page_width.max(1.) / scale_x, page_width.max(1.) / scale_y);
        if dir < 2 {
            if m.y.abs() < 0.022 {
                if chosen == Some(dir) && let PerspectivePoints::Two { left, right } | PerspectivePoints::Three { left, right, .. } = &mut self.points {
                    if dir == 0 && right.is_some() { *left = None; } else if dir == 1 && left.is_some() { *right = None; }
                }
                return self;
            }
            let k = a.x - a.y * m.x / m.y;
            if !k.is_finite() { return self; }
            match &mut self.points {
                PerspectivePoints::One { depth } if dir == 0 => {
                    if let Some(next) = Self::limit_side(k, None, false, gw) { *depth = next; }
                }
                PerspectivePoints::Two { left, right } | PerspectivePoints::Three { left, right, .. } => {
                    if dir == 0 && right.is_none_or(|r| k <= r) {
                        if let Some(next) = Self::limit_side(k, *right, false, gw) { *left = Some(next); }
                    } else if dir == 1 && left.is_none_or(|l| k >= l)
                        && let Some(next) = Self::limit_side(k, *left, true, gw)
                    {
                        *right = Some(next);
                    }
                }
                _ => {}
            }
        } else if dir == 2 && let PerspectivePoints::Three { upright, .. } = &mut self.points {
            if a.x.abs() * scale_x < 8. * doc_per_px { return self; }
            let lean = if m.y.abs() < 1e-9 { f32::INFINITY } else { m.x / m.y };
            if lean.abs() < 0.012 {
                *upright = None;
                return self;
            }
            let y = a.y - a.x * m.y / m.x;
            if y.is_finite() { *upright = Some(Self::limit_upright(Point { x: 0., y }, gw, gh)); }
        }
        self
    }
    pub fn validate(self) -> Result<(), DocumentError> {
        let finite_pt = |p: Point| (p.x * p.x + p.y * p.y).is_finite();
        if self.place.inverse().is_none() || self.off.0 > 7 || !finite_pt(self.origin()) {
            return Err(DocumentError::InvalidRuler("Invalid perspective guide"));
        }
        match self.points {
            PerspectivePoints::One { depth } if !depth.is_finite() => return Err(DocumentError::InvalidRuler("Invalid ruler coordinates")),
            PerspectivePoints::Two { left, right } | PerspectivePoints::Three { left, right, .. } => {
                if left.is_none() && right.is_none() { return Err(DocumentError::InvalidRuler("A perspective guide needs at least one side point")); }
                if [left, right].into_iter().flatten().any(|x| !x.is_finite()) { return Err(DocumentError::InvalidRuler("Invalid ruler coordinates")); }
                if let (Some(l), Some(r)) = (left, right) && ((l - r).abs() < 0.001 || self.place.map(Point { x: l, y: 0. }).distance(self.place.map(Point { x: r, y: 0. })) < 0.001) {
                    return Err(DocumentError::InvalidRuler("A ruler needs two distinct points"));
                }
                if let PerspectivePoints::Three { upright: Some(up), .. } = self.points && !finite_pt(up) {
                    return Err(DocumentError::InvalidRuler("Invalid ruler coordinates"));
                }
            }
            _ => {}
        }
        for target in self.targets() {
            match target {
                PerspectiveTarget::Point(p) if !finite_pt(p) => return Err(DocumentError::InvalidRuler("Invalid ruler coordinates")),
                PerspectiveTarget::Parallel(d) if unit(d).is_none() => return Err(DocumentError::InvalidRuler("Invalid perspective guide")),
                _ => {}
            }
        }
        Ok(())
    }
}

impl RulerGeometry {
    pub fn kind(self) -> RulerKind {
        match self {
            Self::Straight { .. } => RulerKind::Straight,
            Self::Parallel { .. } => RulerKind::Parallel,
            Self::Radial { .. } => RulerKind::Radial,
            Self::Symmetry { .. } => RulerKind::Symmetry,
            Self::Perspective(_) => RulerKind::Perspective,
        }
    }
    pub fn handles(self) -> (Point, Option<Point>) {
        match self {
            Self::Straight { start, end } | Self::Parallel { start, end } => (start, Some(end)),
            Self::Radial { center } => (center, None),
            Self::Symmetry { center, end, .. } => (center, Some(end)),
            Self::Perspective(p) => (p.origin(), None),
        }
    }
    pub fn center(self) -> Option<Point> {
        match self {
            Self::Radial { center } | Self::Symmetry { center, .. } => Some(center),
            Self::Perspective(p) => Some(p.origin()),
            _ => None,
        }
    }
    pub fn symmetry(self) -> Option<Symmetry> {
        let Self::Symmetry { center, end, mode, sections } = self else { return None };
        Some(Symmetry { center, axis: unit(sub(end, center))?, mode, sections })
    }
    pub fn perspective(self) -> Option<Perspective> {
        let Self::Perspective(p) = self else { return None };
        Some(p)
    }
    pub fn from_drag(kind: RulerKind, start: Point, end: Point) -> Self {
        match kind {
            RulerKind::Straight => Self::Straight { start, end },
            RulerKind::Parallel => Self::Parallel { start, end },
            RulerKind::Radial => Self::Radial { center: start },
            RulerKind::Symmetry => Self::Symmetry { center: start, end, mode: SymmetryMode::Mirror, sections: 2 },
            RulerKind::Perspective => Self::Perspective(Perspective { place: Affine::translation(start), points: PerspectivePoints::One { depth: 0. }, off: PerspectiveOff::EMPTY }),
        }
    }
    pub fn with_handles(self, start: Point, end: Point) -> Self {
        match self {
            Self::Symmetry { mode, sections, .. } => Self::Symmetry { center: start, end, mode, sections },
            Self::Perspective(p) => Self::Perspective(p.transformed(Affine::translation(sub(start, p.origin())))),
            _ => Self::from_drag(self.kind(), start, end),
        }
    }
    pub fn angle(self) -> Option<f32> {
        if let Self::Perspective(p) = self { return Some(p.angle()); }
        let (a, b) = self.handles();
        b.map(|b| (b.y - a.y).atan2(b.x - a.x))
    }
    pub fn turned_to(self, angle: f32, pivot: Point) -> Self {
        if let Self::Perspective(p) = self {
            return Self::Perspective(p.transformed(Affine::around(pivot, [1., 1.], angle - p.angle(), Point::default())));
        }
        let (a, Some(b)) = self.handles() else { return self };
        let half = if self.center().is_some() { 0. } else { 0.5 };
        let pivot = Point { x: a.x + (b.x - a.x) * half, y: a.y + (b.y - a.y) * half };
        let length = (b.x - a.x).hypot(b.y - a.y);
        let (sin, cos) = angle.sin_cos();
        let along = |t: f32| Point { x: pivot.x + cos * length * t, y: pivot.y + sin * length * t };
        self.with_handles(along(-half), along(1. - half))
    }
    pub fn translated(self, delta: Point) -> Self {
        if let Self::Perspective(p) = self { return Self::Perspective(p.transformed(Affine::translation(delta))); }
        let (a, b) = self.handles();
        let shift = |p: Point| Point { x: p.x + delta.x, y: p.y + delta.y };
        self.with_handles(shift(a), shift(b.unwrap_or(a)))
    }
    pub fn transformed(self, affine: Affine) -> Self {
        if let Self::Perspective(p) = self { return Self::Perspective(p.transformed(affine)); }
        let (a, b) = self.handles();
        self.with_handles(affine.map(a), affine.map(b.unwrap_or(a)))
    }
    pub fn validate(self) -> Result<(), DocumentError> {
        if let Self::Perspective(p) = self { return p.validate(); }
        let (a, b) = self.handles();
        if [a, b.unwrap_or(a)].iter().any(|p| !(p.x * p.x + p.y * p.y).is_finite()) {
            return Err(DocumentError::InvalidRuler("Invalid ruler coordinates"));
        }
        if b.is_some_and(|b| unit(sub(b, a)).is_none()) {
            return Err(DocumentError::InvalidRuler("A ruler needs two distinct points"));
        }
        if matches!(self, Self::Symmetry { mode, sections, .. } if !mode.admits(sections)) {
            return Err(DocumentError::InvalidRuler("Unsupported number of symmetry sections"));
        }
        Ok(())
    }
    pub fn distance(self, point: Point) -> f32 {
        if let Self::Perspective(p) = self {
            let delta = sub(point, p.origin());
            return if p.is_isometric() { delta.x.hypot(delta.y) } else { p.horizon_axis().map_or(delta.x.hypot(delta.y), |u| cross(u, delta).abs()) };
        }
        let (a, b) = self.handles();
        let p = sub(point, a);
        if let Some(symmetry) = self.symmetry() {
            return symmetry.rays().map(|d| {
                let along = dot(p, d);
                if along <= 0. { p.x.hypot(p.y) } else { (p.x * d.y - p.y * d.x).abs() }
            }).fold(f32::INFINITY, f32::min);
        }
        b.and_then(|b| unit(sub(b, a))).map_or(p.x.hypot(p.y), |d| (p.x * d.y - p.y * d.x).abs())
    }
}

impl RulerConstraint {
    pub fn single(origin: Point, direction: Option<Point>) -> Self {
        Self { origin, direction, choices: [Point::default(); 3], choice_count: 0, on_point: false }
    }
    pub fn is_perspective(self) -> bool { self.choice_count > 0 || self.on_point }
    pub fn has_choices(self) -> bool { self.choice_count > 1 || self.on_point }
    pub fn resolve(&mut self, point: Point) { self.resolve_at(point, 1.); }
    pub fn resolve_at(&mut self, point: Point, screen_per_doc: f32) {
        if self.direction.is_some() { return; }
        if !self.is_perspective() {
            self.direction = unit(sub(point, self.origin));
            return;
        }
        if point.distance(self.origin) * screen_per_doc <= PERSPECTIVE_CHOOSE_PX { return; }
        let Some(m) = unit(sub(point, self.origin)) else { return };
        self.direction = nearest_direction(
            m,
            self.choices[..self.choice_count as usize].iter().copied().map(|d| ((), Some(d))).chain(self.on_point.then_some(((), None))),
        ).map(|(_, d)| d);
    }
    pub fn project(self, point: Point) -> Point {
        let Some(d) = self.direction else { return if self.is_perspective() { self.origin } else { point }; };
        add(self.origin, d, dot(sub(point, self.origin), d))
    }
    pub fn transform(self, m: [f32; 6]) -> [f32; 6] {
        let Some(d) = self.direction else { return if self.is_perspective() { [0., 0., 0., 0., self.origin.x, self.origin.y] } else { m }; };
        let (x, y) = (dot(d, Point { x: m[0], y: m[1] }), dot(d, Point { x: m[2], y: m[3] }));
        let t = self.project(Point { x: m[4], y: m[5] });
        [d.x * x, d.y * x, d.x * y, d.y * y, t.x, t.y]
    }
    pub fn clipped(self, bounds: Rect) -> Option<[Point; 2]> { clip_ray(self.origin, self.direction?, bounds) }
    pub fn clipped_lines(self, bounds: Rect) -> Vec<[Point; 2]> {
        if let Some(d) = self.direction { return clip_ray(self.origin, d, bounds).into_iter().collect(); }
        self.choices[..self.choice_count as usize].iter().filter_map(|&d| clip_ray(self.origin, d, bounds)).collect()
    }
}

pub fn choose_ruler<I, R>(rulers: I, point: Point, reach: f32) -> Option<RulerConstraint>
where
    I: IntoIterator<Item = R>,
    I::IntoIter: DoubleEndedIterator,
    R: std::borrow::Borrow<Ruler>,
{
    if !point.x.is_finite() || !point.y.is_finite() || !reach.is_finite() || reach < 0. { return None; }
    rulers.into_iter().rev().filter_map(|r| {
        let r = r.borrow();
        let (a, b) = r.geometry.handles();
        let delta = sub(point, a);
        let (distance, constraint) = match r.geometry {
            RulerGeometry::Straight { .. } => {
                let distance = r.geometry.distance(point);
                if distance > reach { return None; }
                (distance, RulerConstraint::single(a, unit(sub(b?, a))))
            }
            RulerGeometry::Parallel { .. } => (reach + delta.x.hypot(delta.y), RulerConstraint::single(point, unit(sub(b?, a)))),
            RulerGeometry::Radial { .. } => (reach + delta.x.hypot(delta.y), RulerConstraint::single(a, unit(delta))),
            RulerGeometry::Symmetry { .. } => return None,
            RulerGeometry::Perspective(guide) => {
                let (mut choices, mut choice_count, mut on_point) = ([Point::default(); 3], 0usize, false);
                for (slot, target) in guide.targets().into_iter().enumerate() {
                    if guide.off.contains(slot) { continue; }
                    match Perspective::target_direction(target, point) {
                        Some(d) => if !choices[..choice_count].iter().any(|&c| cross(c, d).abs() < 1e-3) { choices[choice_count] = d; choice_count += 1; },
                        None => on_point = true,
                    }
                }
                if choice_count == 0 && !on_point { return None; }
                let direction = (choice_count == 1 && !on_point).then_some(choices[0]);
                let constraint = RulerConstraint { origin: point, direction, choices, choice_count: choice_count as u8, on_point };
                (reach + point.distance(guide.origin()), constraint)
            }
        };
        Some((distance, constraint))
    }).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, snap)| snap)
}

pub(crate) fn validate_rulers<'a>(rulers: impl IntoIterator<Item = &'a Ruler>) -> Result<(), DocumentError> {
    let mut ids = std::collections::BTreeSet::new();
    for r in rulers {
        if ids.len() >= MAX_RULERS {
            return Err(DocumentError::InvalidRuler("Too many rulers"));
        }
        if r.id.bytes() == [0; 16] || !ids.insert(r.id) {
            return Err(DocumentError::InvalidRuler("Invalid or duplicate ruler ID"));
        }
        r.geometry.validate()?;
    }
    Ok(())
}

impl crate::Document {
    pub fn rulers(&self) -> impl DoubleEndedIterator<Item = Ruler> + '_ {
        self.artwork.guides.iter().flat_map(|(_, _, g)| g.rulers.iter().copied())
            .filter(|r| r.layer.is_none_or(|layer| self.artwork.occurrences.resolve(layer).is_some()))
    }
    fn active_layer_rulers(&self) -> impl DoubleEndedIterator<Item = Ruler> + '_ {
        self.rulers().filter(|r| !r.paused && self.ruler_reaches_active_layer(r))
    }
    pub fn working_rulers(&self) -> impl DoubleEndedIterator<Item = Ruler> + '_ {
        let perspective = self.leading_guide(RulerKind::Perspective).map(|r| r.id);
        self.active_layer_rulers().filter(move |r| r.geometry.kind() != RulerKind::Perspective || Some(r.id) == perspective)
    }
    pub fn ruler_reaches_active_layer(&self, ruler: &Ruler) -> bool {
        self.ruler_reaches(ruler, self.working.occurrence)
    }
    fn ruler_reaches(&self, ruler: &Ruler, from: Option<crate::OccurrenceHandle>) -> bool {
        self.ruler_distance(ruler, from).is_some()
    }
    fn ruler_distance(&self, ruler: &Ruler, from: Option<crate::OccurrenceHandle>) -> Option<usize> {
        let Some(layer) = ruler.layer else { return Some(usize::MAX) };
        let (owner, scene) = (self.artwork.occurrences.resolve(layer), self.scene());
        std::iter::successors(from, |at| scene.parent(*at)).position(|at| Some(at) == owner)
    }
    pub fn rulers_share_a_layer(&self, a: &Ruler, b: &Ruler) -> bool {
        let owner = |ruler: &Ruler| ruler.layer.and_then(|layer| self.artwork.occurrences.resolve(layer));
        a.layer.is_none() || b.layer.is_none() || self.ruler_reaches(a, owner(b)) || self.ruler_reaches(b, owner(a))
    }
    pub fn leading_guide(&self, kind: RulerKind) -> Option<Ruler> {
        self.active_layer_rulers().filter(|r| r.geometry.kind() == kind)
            .min_by_key(|r| self.ruler_distance(r, self.working.occurrence))
    }
    pub fn symmetry_guide(&self) -> Option<Ruler> {
        self.leading_guide(RulerKind::Symmetry)
    }
    pub fn symmetry(&self) -> Option<Symmetry> {
        self.symmetry_guide()?.geometry.symmetry()
    }
    pub(crate) fn rulers_moved_to_layer(&self, from: &std::collections::BTreeSet<crate::OccurrenceHandle>, to: crate::authored::PortableId) -> Option<crate::Edit> {
        let before: Vec<_> = self.rulers().collect();
        let moves = |layer| self.artwork.occurrences.resolve(layer).is_some_and(|owner| from.contains(&owner));
        let mut after: Vec<_> = before.iter().map(|r| Ruler { layer: r.layer.map(|layer| if moves(layer) { to } else { layer }), ..*r }).collect();
        let target = self.artwork.occurrences.resolve(to);
        for kind in [RulerKind::Symmetry, RulerKind::Perspective] {
            let working = |r: &Ruler| !r.paused && r.geometry.kind() == kind && (r.layer == Some(to) || self.ruler_reaches(r, target));
            let kept = self.leading_guide(kind).filter(|lead| after.iter().any(|r| r.id == lead.id && working(r))).or_else(|| after.iter().copied().find(working));
            for ruler in after.iter_mut().filter(|r| working(r) && Some(r.id) != kept.map(|k| k.id)) { ruler.paused = true; }
        }
        (after != before).then(|| self.ruler_edit(after).ok()).flatten()
    }
    pub fn ruler_edit(&self, rulers: Vec<Ruler>) -> Result<crate::Edit, DocumentError> {
        use crate::authored::*;
        validate_rulers(&rulers)?;
        let value = (!rulers.is_empty()).then_some(Guides { rulers });
        let mut edits = Vec::new();
        let mut guides = self.artwork.guides.iter();
        if let Some((h, _, _)) = guides.next() {
            edits.push(crate::Edit::Guides(RecordChange::replace(&self.artwork.guides, h, value)?));
            for (h, _, _) in guides {
                edits.push(crate::Edit::Guides(RecordChange::replace(&self.artwork.guides, h, None)?));
            }
        } else if let Some(value) = value {
            edits.push(crate::Edit::Guides(RecordChange::insert(&self.artwork.guides, value)));
        }
        Ok(crate::Edit::Batch(edits))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authored::PortableId;
    use crate::{Document, Edit, Editor};
    fn identity(value: u8) -> PortableId {
        PortableId::from_bytes([value; 16])
    }
    fn p(x: f32, y: f32) -> Point {
        Point { x, y }
    }
    fn near(a: Point, b: Point) {
        assert!((a.x - b.x).hypot(a.y - b.y) < 0.0001, "{a:?} vs {b:?}");
    }
    #[test]
    fn constraints_are_local_stable_and_compose_with_affine_views() {
        let line = Ruler::new(identity(1), RulerGeometry::Straight { start: p(0., 10.), end: p(100., 10.) });
        assert!(choose_ruler([line], p(30., 40.), 12.).is_none());
        let snap = choose_ruler([line], p(30., 14.), 12.).unwrap();
        near(snap.project(p(200., 60.)), p(200., 10.));
        let parallel = Ruler::new(identity(2), RulerGeometry::Parallel { start: p(0., 0.), end: p(10., 10.) });
        let snap = choose_ruler([parallel, line], p(30., 40.), 12.).unwrap();
        near(snap.project(p(40., 40.)), p(35., 45.));
        let snap = choose_ruler([parallel, line], p(30., 14.), 12.).unwrap();
        near(snap.project(p(40., 80.)), p(40., 10.));
        let radial = Ruler::new(identity(3), RulerGeometry::Radial { center: p(5., 5.) });
        let mut snap = choose_ruler([radial], p(5., 5.), 12.).unwrap();
        assert_eq!(snap.direction, None);
        snap.resolve(p(15., 15.));
        snap.resolve(p(0., 50.));
        near(snap.project(p(25., 5.)), p(15., 15.));
        for m in [[1., 0., 0., 1., 0., 0.], [0., -2., 2., 0., 40., 30.], [-0.5, 0., 0., 0.5, -3., 9.]] {
            let transform = |m: [f32; 6], q: Point| p(m[0] * q.x + m[2] * q.y + m[4], m[1] * q.x + m[3] * q.y + m[5]);
            near(transform(snap.transform(m), p(42., -17.)), snap.project(transform(m, p(42., -17.))));
        }
        let clipped = snap.clipped(Rect { min: p(0., 0.), max: p(100., 80.) }).unwrap();
        near(clipped[0], p(0., 0.));
        near(clipped[1], p(80., 80.));
    }
    #[test]
    fn a_symmetry_guide_never_steers_a_stroke() {
        let line = Ruler::new(identity(1), RulerGeometry::Straight { start: p(0., 10.), end: p(100., 10.) });
        let mirror = Ruler::new(identity(2), RulerGeometry::from_drag(RulerKind::Symmetry, p(50., 50.), p(50., 0.)));
        assert!(choose_ruler([mirror], p(50., 50.), 12.).is_none());
        assert!(choose_ruler([line, mirror], p(50., 10.), 12.).is_some());
    }
    #[test]
    fn symmetry_guides_keep_their_sections_while_they_move_and_turn() {
        let guide = RulerGeometry::Symmetry { center: p(50., 50.), end: p(50., 20.), mode: SymmetryMode::Rotate, sections: 5 };
        let moved = guide.translated(p(10., -5.));
        assert_eq!(moved, RulerGeometry::Symmetry { center: p(60., 45.), end: p(60., 15.), mode: SymmetryMode::Rotate, sections: 5 });
        let turned = guide.turned_to(0., p(50., 50.));
        assert_eq!(turned.center(), Some(p(50., 50.)));
        near(turned.handles().1.unwrap(), p(80., 50.));
        assert_eq!(turned.symmetry().unwrap().sections, 5);
        let line = RulerGeometry::Straight { start: p(0., 10.), end: p(100., 10.) }.turned_to(std::f32::consts::FRAC_PI_2, p(50., 10.));
        near(line.handles().0, p(50., -40.));
        near(line.handles().1.unwrap(), p(50., 60.));
        let mirror = RulerGeometry::from_drag(RulerKind::Symmetry, p(50., 50.), p(50., 20.));
        for (point, distance) in [(p(58., 0.), 8.), (p(47., 900.), 3.), (p(50., 50.), 0.)] {
            assert!((mirror.distance(point) - distance).abs() < 0.001);
        }
        let rays = RulerGeometry::Symmetry { center: p(0., 0.), end: p(0., -10.), mode: SymmetryMode::Rotate, sections: 3 };
        assert!((rays.distance(p(0., 30.)) - 30. * (60_f32).to_radians().sin()).abs() < 0.001, "between two rays, not on a full line");
    }
    #[test]
    fn ruler_history_is_validated_atomic_and_does_not_change_paint() {
        let mut editor = Editor::new(Document::new(
            PortableId::random(),
            128,
            128,
            crate::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() },
        ));
        let paint = editor.document().artwork.paint.clone();
        let ruler = Ruler::new(identity(1), RulerGeometry::Straight { start: p(0., 0.), end: p(10., 20.) });
        editor.perform(editor.document().ruler_edit(vec![ruler]).unwrap()).unwrap();
        assert!(editor.next_history_edit(false).is_some_and(|e| !e.changes_image(editor.document())));
        editor.undo().unwrap();
        assert!(editor.document().rulers().next().is_none());
        assert!(editor.next_history_edit(true).is_some_and(|e| !e.changes_image(editor.document())));
        editor.redo().unwrap();
        assert_eq!(editor.document().rulers().collect::<Vec<_>>(), [ruler]);
        let before = editor.document().clone();
        for bad in [
            vec![ruler, ruler],
            vec![Ruler { id: identity(0), ..ruler }],
            vec![Ruler::new(identity(2), RulerGeometry::Straight { start: p(0., 0.), end: p(0., 0.) })],
            vec![Ruler::new(identity(2), RulerGeometry::Radial { center: p(f32::NAN, 0.) })],
            vec![Ruler::new(identity(2), RulerGeometry::Symmetry { center: p(0., 0.), end: p(0., 9.), mode: SymmetryMode::Mirror, sections: 5 })],
            vec![Ruler::new(identity(2), RulerGeometry::Symmetry { center: p(0., 0.), end: p(0., 9.), mode: SymmetryMode::Rotate, sections: 17 })],
        ] {
            let handle = editor.document().artwork.guides.iter().next().unwrap().0;
            let change = crate::authored::RecordChange::replace(
                &editor.document().artwork.guides,
                handle,
                Some(crate::authored::Guides { rulers: bad }),
            )
            .unwrap();
            let empty = crate::authored::RecordChange::replace(
                &editor.document().artwork.guides,
                handle,
                Some(crate::authored::Guides { rulers: Vec::new() }),
            )
            .unwrap();
            assert!(editor.perform(Edit::Batch(vec![Edit::Guides(empty), Edit::Guides(change)])).is_err());
            assert_eq!(editor.document(), &before);
        }
        assert_eq!(editor.document().artwork.paint, paint);
    }
    #[test]
    fn deleting_the_last_ruler_removes_its_record_and_undo_restores_it_exactly() {
        let mut editor = Editor::new(Document::new(
            PortableId::random(), 128, 128,
            crate::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() },
        ));
        let ruler = Ruler::new(identity(1), RulerGeometry::Straight { start: p(0., 0.), end: p(10., 20.) });
        editor.perform(editor.document().ruler_edit(vec![ruler]).unwrap()).unwrap();
        let guides = editor.document().artwork.guides.clone();
        editor.perform(editor.document().ruler_edit(Vec::new()).unwrap()).unwrap();
        assert!(editor.document().artwork.guides.is_empty());
        editor.undo().unwrap();
        assert_eq!(editor.document().artwork.guides, guides);
        editor.redo().unwrap();
        assert!(editor.document().artwork.guides.is_empty());
    }
    #[test]
    fn perspective_presets_keep_horizon_and_points_that_carry_over() {
        let page = p(800., 500.);
        let mut g1 = Perspective::preset(PerspectivePreset::OnePoint, page, None);
        near(g1.origin(), p(400., 250.));
        assert_eq!(g1.active_preset(), PerspectivePreset::OnePoint);
        g1 = g1.transformed(Affine::translation(p(0., 40.)));
        g1.points = PerspectivePoints::One { depth: 180. };
        let g2 = Perspective::preset(PerspectivePreset::TwoPoint, page, Some(g1));
        near(g2.origin(), p(400., 290.));
        assert_eq!(g2.points, PerspectivePoints::Two { left: Some(-1200.), right: Some(180.) });
        assert_eq!(g2.active_preset(), PerspectivePreset::TwoPoint);

        let g3_down = Perspective::preset(PerspectivePreset::ThreePoint, page, Some(g2));
        assert!(g3_down.origin().y < 250., "mid-height horizon looks down");
        let PerspectivePoints::Three { upright: Some(up_down), .. } = g3_down.points else { panic!() };
        assert!(g3_down.place.map(up_down).y > 250., "looking down puts upright point below");
        assert_eq!(g3_down.active_preset(), PerspectivePreset::ThreePoint);

        let low = g2.transformed(Affine::translation(p(0., 120.)));
        let g3_up = Perspective::preset(PerspectivePreset::ThreePoint, page, Some(low));
        assert!(g3_up.origin().y > 250., "low horizon looks up");
        let PerspectivePoints::Three { upright: Some(up_up), .. } = g3_up.points else { panic!() };
        assert!(g3_up.place.map(up_up).y < 250., "looking up puts upright point above");

        let back2 = Perspective::preset(PerspectivePreset::TwoPoint, page, Some(g3_down));
        near(back2.origin(), g3_down.origin());
        let PerspectivePoints::Three { left: l3, right: r3, .. } = g3_down.points else { panic!() };
        assert_eq!(back2.points, PerspectivePoints::Two { left: l3, right: r3 });

        let back1_far = Perspective::preset(PerspectivePreset::OnePoint, page, Some(back2));
        near(back1_far.origin(), back2.origin());
        assert_eq!(back1_far.points, PerspectivePoints::One { depth: 0. });

        let near2 = Perspective { points: PerspectivePoints::Two { left: Some(-1200.), right: Some(250.) }, ..back2 };
        let back1_near = Perspective::preset(PerspectivePreset::OnePoint, page, Some(near2));
        near(back1_near.origin(), near2.origin());
        assert_eq!(back1_near.points, PerspectivePoints::One { depth: 250. });

        let iso = Perspective::preset(PerspectivePreset::Isometric, page, Some(g2));
        assert_eq!(iso.active_preset(), PerspectivePreset::Isometric);
        assert!(iso.is_isometric() && iso.horizon_line(Rect { min: p(0., 0.), max: page }).is_none());
        let dirs: Vec<_> = iso.targets().into_iter().map(|t| match t { PerspectiveTarget::Parallel(d) => d, _ => panic!() }).collect();
        for (a, b) in [(0, 1), (1, 2), (2, 0)] {
            assert!((dot(dirs[a], dirs[b]).abs() - 0.5).abs() < 1e-4, "60 degrees apart");
        }
    }
    #[test]
    fn perspective_edge_setting_never_removes_under_nearest_and_respects_chosen() {
        let page = p(800., 500.);
        let g2 = Perspective::preset(PerspectivePreset::TwoPoint, page, None);
        let moved = g2.set_edge(0, p(400., 400.), p(300., 350.), None, page.x, 1.);
        let PerspectivePoints::Two { left: Some(l), right: Some(r) } = moved.points else { panic!() };
        assert!((l - -300.).abs() < 1e-3 && (r - 1200.).abs() < 1e-3);

        let level_nearest = moved.set_edge(0, p(400., 400.), p(500., 400.), None, page.x, 1.);
        assert_eq!(level_nearest.points, moved.points, "Nearest never removes a point");

        let parallel_left = moved.set_edge(0, p(400., 400.), p(500., 400.), Some(0), page.x, 1.);
        assert_eq!(parallel_left.points, PerspectivePoints::Two { left: None, right: Some(1200.) });
        assert_eq!(parallel_left.active_preset(), PerspectivePreset::OnePoint);

        let keep_last = parallel_left.set_edge(1, p(400., 400.), p(500., 400.), Some(1), page.x, 1.);
        assert_eq!(keep_last.points, parallel_left.points, "one side always keeps its point");

        let restored = parallel_left.set_edge(0, p(400., 400.), p(300., 350.), Some(0), page.x, 1.);
        assert_eq!(restored.points, moved.points, "sloping edge brings the point back");

        let close_left = moved.set_edge(0, p(1600., 400.), p(1600., 300.), Some(0), page.x, 1.);
        let PerspectivePoints::Two { left: Some(cl), right: Some(cr) } = close_left.points else { panic!() };
        assert!(cl <= cr - 0.1 * page.x && close_left.validate().is_ok());

        let g3 = Perspective::preset(PerspectivePreset::ThreePoint, page, None);
        let mid_unchanged = g3.set_edge(2, p(400., 200.), p(420., 400.), None, page.x, 1.);
        assert_eq!(mid_unchanged.points, g3.points, "edge on the middle line changes nothing");
        let down = g3.set_edge(2, p(600., 200.), p(580., 400.), None, page.x, 1.);
        let PerspectivePoints::Three { upright: Some(up_d), .. } = down.points else { panic!() };
        assert!(up_d.x.abs() < 1e-4 && down.place.map(up_d).y > 400.);
        let up = g3.set_edge(2, p(600., 400.), p(580., 200.), None, page.x, 1.);
        let PerspectivePoints::Three { upright: Some(up_u), .. } = up.points else { panic!() };
        assert!(up_u.x.abs() < 1e-4 && up.place.map(up_u).y < 200.);
        let vert_nearest = down.set_edge(2, p(600., 200.), p(600., 400.), None, page.x, 1.);
        assert!(matches!(vert_nearest.points, PerspectivePoints::Three { upright: None, .. }));
        assert_eq!(vert_nearest.active_preset(), PerspectivePreset::TwoPoint);
        let up_again = vert_nearest.set_edge(2, p(600., 200.), p(580., 400.), None, page.x, 1.);
        assert!(matches!(up_again.points, PerspectivePoints::Three { upright: Some(_), .. }));

        assert!(!Perspective::preset(PerspectivePreset::OnePoint, page, None).can_delete_point(0));
        assert!(g3.can_delete_point(2) && matches!(g3.delete_point(2).points, PerspectivePoints::Three { upright: None, .. }));
        let del_left = g2.delete_point(0);
        assert!(matches!(del_left.points, PerspectivePoints::Two { left: None, right: Some(_) }) && !del_left.can_delete_point(1));
    }
    #[test]
    fn perspective_transforms_keep_every_direction_on_the_same_picture_lines() {
        let page = p(800., 500.);
        let mut forms = vec![
            Perspective::preset(PerspectivePreset::OnePoint, page, None),
            Perspective::preset(PerspectivePreset::TwoPoint, page, None),
            Perspective::preset(PerspectivePreset::ThreePoint, page, None),
            Perspective::preset(PerspectivePreset::Isometric, page, None),
        ];
        forms[1].off.set(0, true);
        let transforms = [
            Affine::translation(p(-75., 40.)),
            Affine([1.8, 0., 0., 0.65, 12., -30.]),
            Affine::around(p(400., 250.), [1., 1.], 0.23, p(0., 0.)),
            Affine::around(p(400., 250.), [-1., 1.], 0., p(0., 0.)),
            Affine::around(p(400., 250.), [1., -1.], 0., p(0., 0.)),
            Affine::around(p(400., 250.), [1., 1.], PI, p(0., 0.)),
        ];
        let sample = p(290., 330.);
        for guide in forms {
            for affine in transforms {
                let moved = guide.transformed(affine);
                assert!(moved.validate().is_ok());
                let sample_after = affine.map(sample);
                for (before, after) in guide.targets().into_iter().zip(moved.targets()) {
                    let d0 = Perspective::target_direction(before, sample).unwrap();
                    let d1 = Perspective::target_direction(after, sample_after).unwrap();
                    let expected = unit(sub(affine.map(add(sample, d0, 50.)), sample_after)).unwrap();
                    assert!(cross(d1, expected).abs() < 1e-4, "{d1:?} vs {expected:?}");
                }
            }
        }
        let flipped = Perspective::preset(PerspectivePreset::TwoPoint, page, None)
            .transformed(Affine::around(p(400., 250.), [-1., 1.], 0., p(0., 0.)));
        assert!(flipped.sides_swapped() && flipped.display_slots() == [1, 0, 2]);
        let turned = Perspective::preset(PerspectivePreset::TwoPoint, page, None)
            .transformed(Affine::around(p(400., 250.), [1., 1.], PI, p(0., 0.)));
        assert!(turned.sides_swapped() && turned.display_slots() == [1, 0, 2]);
    }
    #[test]
    fn perspective_choosing_handles_points_coinciding_directions_and_off() {
        let page = p(800., 500.);
        let g1 = Perspective::preset(PerspectivePreset::OnePoint, page, None);
        let r1 = Ruler::new(identity(1), RulerGeometry::Perspective(g1));
        let start = p(200., 400.);
        let mut snap = choose_ruler([r1], start, 12.).unwrap();
        assert!(snap.has_choices() && snap.direction.is_none());
        near(snap.project(p(204., 402.)), start);
        snap.resolve_at(p(205., 400.), 1.);
        assert!(snap.direction.is_none(), "within 6 screen px stays undecided");
        snap.resolve_at(p(207., 400.), 1.);
        near(snap.direction.unwrap(), p(1., 0.));

        let mut on_vp = choose_ruler([r1], p(400., 250.), 12.).unwrap();
        assert!(on_vp.has_choices());
        on_vp.resolve_at(p(400., 260.), 1.);
        near(on_vp.direction.unwrap(), p(0., 1.));
        let mut on_vp_diag = choose_ruler([r1], p(400., 250.), 12.).unwrap();
        on_vp_diag.resolve_at(p(410., 260.), 1.);
        near(on_vp_diag.direction.unwrap(), unit(p(1., 1.)).unwrap());

        let mut horizon_only = g1;
        horizon_only.off.set(2, true);
        let snap = choose_ruler([Ruler::new(identity(2), RulerGeometry::Perspective(horizon_only))], p(200., 250.), 12.).unwrap();
        assert!(snap.is_perspective() && !snap.has_choices() && snap.direction.is_some(), "coinciding depth and across count as one");

        let mut single_dir = g1;
        single_dir.off.set(1, true);
        single_dir.off.set(2, true);
        let single_snap = choose_ruler([Ruler::new(identity(5), RulerGeometry::Perspective(single_dir))], start, 12.).unwrap();
        assert!(single_snap.is_perspective() && !single_snap.has_choices() && single_snap.direction.is_some());
        assert_eq!(single_snap.clipped_lines(Rect { min: p(0., 0.), max: page }).len(), 1);

        let mut all_off = g1;
        for slot in 0..3 { all_off.off.set(slot, true); }
        assert!(choose_ruler([Ruler::new(identity(3), RulerGeometry::Perspective(all_off))], start, 12.).is_none());

        let straight = Ruler::new(identity(4), RulerGeometry::Straight { start: p(0., 400.), end: p(800., 400.) });
        let beat = choose_ruler([r1, straight], p(200., 403.), 12.).unwrap();
        assert!(!beat.is_perspective() && !beat.has_choices() && beat.direction == Some(p(1., 0.)));

        let bounds = Rect { min: p(0., 0.), max: page };
        assert!(g1.fan_lines(0, bounds, 0).is_empty());
        assert!(!g1.fan_lines(0, bounds, 10).is_empty());
        let g2 = Perspective::preset(PerspectivePreset::TwoPoint, page, None);
        assert!(!g2.fan_lines(0, bounds, 10).is_empty());
        let iso = Perspective::preset(PerspectivePreset::Isometric, page, None);
        assert!(!iso.fan_lines(0, bounds, 10).is_empty());
    }
    #[test]
    fn only_one_perspective_guide_works_per_layer() {
        let mut doc = Document::new(PortableId::random(), 256, 256, crate::DocumentNames { paint: "A".into(), paper: "Paper".into() });
        let first_layer = doc.working.occurrence.unwrap();
        let first_id = doc.artwork.occurrences.id(first_layer).unwrap();
        let second_layer = crate::operation_test_support::insert_paint(&mut doc, "B", 0, None);
        doc.working.occurrence = Some(second_layer);
        let second_id = doc.artwork.occurrences.id(second_layer).unwrap();
        let mut editor = Editor::new(doc);
        let g = RulerGeometry::Perspective(Perspective::preset(PerspectivePreset::OnePoint, p(256., 256.), None));
        let all = Ruler::new(identity(1), g);
        let on_first = Ruler { layer: Some(first_id), ..Ruler::new(identity(2), g) };
        let on_second = Ruler { layer: Some(second_id), ..Ruler::new(identity(3), g) };
        editor.perform(editor.document().ruler_edit(vec![all, on_first, on_second]).unwrap()).unwrap();
        assert_eq!(editor.document().leading_guide(RulerKind::Perspective).map(|r| r.id), Some(identity(3)));
        assert_eq!(
            editor.document().working_rulers().map(|r| r.id).collect::<Vec<_>>(),
            vec![identity(3)]
        );
        let move_edit = editor.document().rulers_moved_to_layer(&[first_layer, second_layer].into(), first_id).unwrap();
        editor.perform(move_edit).unwrap();
        let unpaused: Vec<_> = editor.document().rulers().filter(|r| !r.paused).map(|r| r.id).collect();
        assert_eq!(unpaused, vec![identity(3)]);
    }
    #[test]
    fn perspective_point_and_horizon_drags_share_limits_and_catches() {
        let page = p(800., 600.);
        let g1 = Perspective::preset(PerspectivePreset::OnePoint, page, None);
        let far_depth = g1.move_point(0, p(400., 300.), p(100_000., 300.), page, 9.);
        assert_eq!(far_depth.points, PerspectivePoints::One { depth: 40. * 800. });
        let g2 = Perspective::preset(PerspectivePreset::TwoPoint, page, None);
        let pushed = g2.move_point(0, p(0., 300.), p(10_000., 300.), page, 9.);
        let PerspectivePoints::Two { left: Some(l), right: Some(r) } = pushed.points else { panic!() };
        assert!((r - l - 0.1 * 800.).abs() < 1e-2);
        let g3 = Perspective::preset(PerspectivePreset::ThreePoint, page, None);
        let far_up = g3.move_point(2, p(400., 0.), p(404., 100_000.), page, 9.);
        let PerspectivePoints::Three { upright: Some(up), .. } = far_up.points else { panic!() };
        assert_eq!(up, p(0., 60. * 800.));
        let moved_h = g2.move_horizon(p(400., 300.), p(404., 420.), page, 9.);
        assert!((moved_h.origin().x - 400.).abs() < 1e-3 && (moved_h.origin().y - 420.).abs() < 1e-3);
    }
    #[test]
    fn two_point_restores_missing_side_from_three_point() {
        let page = p(800., 600.);
        let stripped = Perspective::preset(PerspectivePreset::ThreePoint, page, None)
            .delete_point(2)
            .delete_point(0);
        assert_eq!(stripped.active_preset(), PerspectivePreset::OnePoint);
        let PerspectivePoints::Three { left: None, right: Some(kept), upright: None } = stripped.points else { panic!() };
        let two = Perspective::preset(PerspectivePreset::TwoPoint, page, Some(stripped));
        assert_eq!(two.active_preset(), PerspectivePreset::TwoPoint);
        let PerspectivePoints::Two { left: Some(l), right: Some(r) } = two.points else { panic!() };
        assert!((r - kept).abs() < 1e-3 && l < r);
    }
    #[test]
    fn flipped_picture_presets_stay_upright() {
        let page = p(800., 600.);
        let mid = p(400., 300.);
        let flip_x = Affine::around(mid, [-1., 1.], 0., p(0., 0.));
        let flipped = Perspective::preset(PerspectivePreset::TwoPoint, page, None).transformed(flip_x);
        assert_eq!(flipped.shown_angle(), 0.);
        let three = Perspective::preset(PerspectivePreset::ThreePoint, page, Some(flipped));
        assert!(three.origin().y < mid.y);
        let PerspectiveTarget::Point(upright) = three.targets()[2] else { panic!() };
        assert!(upright.y > three.origin().y);
        assert_eq!(three.shown_angle(), 0.);

        let shifted = Perspective::preset(PerspectivePreset::TwoPoint, page, None)
            .transformed(Affine::translation(p(0., -80.)))
            .transformed(flip_x);
        let iso = Perspective::preset(PerspectivePreset::Isometric, page, Some(shifted));
        assert!((iso.origin().y - (mid.y - 80.)).abs() < 1e-3);
        assert_eq!(iso.angle(), 0.);
        assert_eq!(iso.shown_angle(), 0.);
    }
    #[test]
    fn isometric_left_always_rises_to_the_left_under_flips_and_half_turn() {
        let page = p(800., 600.);
        let mid = p(400., 300.);
        let base = Perspective::preset(PerspectivePreset::Isometric, page, None);
        let cases = [
            ("identity", Affine::default(), false),
            ("flip_h", Affine::around(mid, [-1., 1.], 0., p(0., 0.)), true),
            ("flip_v", Affine::around(mid, [1., -1.], 0., p(0., 0.)), true),
            ("half_turn", Affine::around(mid, [1., 1.], PI, p(0., 0.)), false),
        ];
        for (name, affine, swapped) in cases {
            let g = base.transformed(affine);
            assert_eq!(g.sides_swapped(), swapped, "{name}");
            let [left_slot, right_slot, _] = g.display_slots();
            let PerspectiveTarget::Parallel(left) = g.targets()[left_slot] else { panic!() };
            let PerspectiveTarget::Parallel(right) = g.targets()[right_slot] else { panic!() };
            assert!(left.x * left.y > 0.1, "{name}: left {left:?} should rise to the left");
            assert!(right.x * right.y < -0.1, "{name}: right {right:?} should rise to the right");
        }
    }
}
