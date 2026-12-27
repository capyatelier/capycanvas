//! Document-space drawing guides. Snapping is geometry, never pixel rendering.
use crate::{Affine, DocumentError, Point, Rect, Symmetry, SymmetryMode};
use serde::{Deserialize, Serialize};
use std::f32::consts::{FRAC_PI_2, PI};

pub(crate) const MAX_RULERS: usize = 1024;
pub const MAX_PERSPECTIVE_SLOTS: usize = 6;
pub const MAX_PERSPECTIVE_LINES: usize = 12;
pub const PERSPECTIVE_CHOOSE_PX: f32 = 6.;
pub const CURVE_FILL_TOLERANCE_PX: f64 = 0.1;
const GUIDE_LINE_TOLERANCE_PX: f64 = 0.25;
const PERSPECTIVE_ON_POINT_SCORE: f32 = 0.26;
const PERSPECTIVE_SIDE_GAP: f32 = 0.1;
const PERSPECTIVE_SIDE_LIMIT: f32 = 40.;
const PERSPECTIVE_UPRIGHT_LIMIT: f32 = 60.;
const ISO_COS30: f32 = 0.866_025_4;
const FULL_FRAME_DIAGONAL_MM: f64 = 43.27;
pub const PERSPECTIVE_LENS_MIN_MM: f32 = 10.;
pub const PERSPECTIVE_LENS_MAX_MM: f32 = 500.;
const GRID_MIN_SCREEN_PX: f64 = 4.;
const GRID_MAX_LINES_PER_AXIS: i64 = 4096;
const ELLIPSE_RING_DEAD_ZONE_FRAC: f64 = 0.02;
const ELLIPSE_RING_DEAD_ZONE_PX: f32 = 4.;
const ELLIPSE_RING_HORIZON_CUTOFF: f64 = 0.995;
const ELLIPSE_RING_MIN_GAP_PX: f32 = 12.;

fn is_false(v: &bool) -> bool { !*v }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RulerKind {
    #[default]
    #[serde(alias = "parallel")]
    Straight,
    Radial,
    Symmetry,
    Perspective,
    Ellipse,
}
impl RulerKind {
    pub fn exclusive(self) -> bool { self == Self::Symmetry }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActiveGuide {
    #[default]
    Auto,
    None,
    Guide(crate::authored::PortableId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PerspectiveDirection { Depth, Across, Left, Right, Upright }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PerspectivePreset { OnePoint, TwoPoint, ThreePoint, Isometric }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PerspectiveFace { Floor, Left, Right }
impl PerspectiveFace {
    pub const ALL: [Self; 3] = [Self::Floor, Self::Left, Self::Right];
    pub fn index(self) -> usize {
        match self { Self::Floor => 0, Self::Left => 1, Self::Right => 2 }
    }
    pub fn slots(self) -> [usize; 2] {
        match self { Self::Floor => [0, 1], Self::Left => [0, 2], Self::Right => [1, 2] }
    }
    pub fn from_slots(a: usize, b: usize) -> Option<Self> {
        match (a.min(b), a.max(b)) { (0, 1) => Some(Self::Floor), (0, 2) => Some(Self::Left), (1, 2) => Some(Self::Right), _ => None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PerspectiveGrid {
    pub face: PerspectiveFace,
    pub corner: Point,
    pub size: f32,
    #[serde(default)]
    pub snap: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PerspectiveLine {
    pub slot: u8,
    pub through: Point,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PerspectiveFisheye {
    pub active: bool,
    pub center: Point,
    pub radius: f32,
    pub bend: f32,
}

fn default_squares() -> [f32; 3] { Perspective::DEFAULT_SQUARES }
fn is_default_squares(s: &[f32; 3]) -> bool { *s == Perspective::DEFAULT_SQUARES }
fn is_default_extra(e: &[Option<Point>; 3]) -> bool { e.iter().all(Option::is_none) }
fn is_default_lines(l: &[Option<PerspectiveLine>; MAX_PERSPECTIVE_LINES]) -> bool { l.iter().all(Option::is_none) }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PerspectiveCamera {
    pub center: Point,
    pub d: f32,
    pub eye: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PerspectiveOff(u8);
impl PerspectiveOff {
    pub const EMPTY: Self = Self(0);
    pub fn is_empty(&self) -> bool { self.0 == 0 }
    pub fn contains(self, slot: usize) -> bool { slot < MAX_PERSPECTIVE_SLOTS && (self.0 & (1 << slot)) != 0 }
    pub fn set(&mut self, slot: usize, off: bool) { if slot < MAX_PERSPECTIVE_SLOTS { if off { self.0 |= 1 << slot; } else { self.0 &= !(1 << slot); } } }
    pub fn toggle(&mut self, slot: usize) { if slot < MAX_PERSPECTIVE_SLOTS { self.0 ^= 1 << slot; } }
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
    pub fn needs_eye(self) -> bool {
        matches!(
            self,
            Self::One { .. }
                | Self::Two { left: None, .. }
                | Self::Two { right: None, .. }
                | Self::Three { left: None, .. }
                | Self::Three { right: None, .. }
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PerspectiveTarget { Point(Point), Parallel(Point) }

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Perspective {
    pub place: Affine,
    pub points: PerspectivePoints,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eye: Option<f32>,
    #[serde(default)]
    pub off: PerspectiveOff,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid: Option<PerspectiveGrid>,
    #[serde(default = "default_squares", skip_serializing_if = "is_default_squares")]
    pub squares: [f32; 3],
    #[serde(default, skip_serializing_if = "is_default_extra")]
    pub extra: [Option<Point>; 3],
    #[serde(default, skip_serializing_if = "PerspectiveOff::is_empty")]
    pub locked: PerspectiveOff,
    #[serde(default, skip_serializing_if = "is_default_lines")]
    pub lines: [Option<PerspectiveLine>; MAX_PERSPECTIVE_LINES],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fisheye: Option<PerspectiveFisheye>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum WireRulerGeometry {
    Straight { start: Point, end: Point },
    Parallel { start: Point, end: Point },
    Radial { center: Point },
    Symmetry { center: Point, end: Point, mode: SymmetryMode, sections: u8 },
    Perspective(Box<Perspective>),
    Ellipse {
        center: Point,
        axis_a: Point,
        axis_b: Point,
        #[serde(default, skip_serializing_if = "is_false")]
        rings: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wall_center: Option<Point>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "WireRulerGeometry", into = "WireRulerGeometry")]
#[expect(clippy::large_enum_variant, reason = "Rulers are copied as plain values and a document holds only a few")]
pub enum RulerGeometry {
    Straight { start: Point, end: Point, parallel: bool },
    Radial { center: Point },
    Symmetry { center: Point, end: Point, mode: SymmetryMode, sections: u8 },
    Perspective(Perspective),
    Ellipse {
        center: Point,
        axis_a: Point,
        axis_b: Point,
        rings: bool,
        wall_center: Option<Point>,
    },
}

impl From<WireRulerGeometry> for RulerGeometry {
    fn from(wire: WireRulerGeometry) -> Self {
        match wire {
            WireRulerGeometry::Straight { start, end } => Self::Straight { start, end, parallel: false },
            WireRulerGeometry::Parallel { start, end } => Self::Straight { start, end, parallel: true },
            WireRulerGeometry::Radial { center } => Self::Radial { center },
            WireRulerGeometry::Symmetry { center, end, mode, sections } => Self::Symmetry { center, end, mode, sections },
            WireRulerGeometry::Perspective(p) => Self::Perspective(*p),
            WireRulerGeometry::Ellipse { center, axis_a, axis_b, rings, wall_center } => Self::Ellipse { center, axis_a, axis_b, rings, wall_center },
        }
    }
}

impl From<RulerGeometry> for WireRulerGeometry {
    fn from(geometry: RulerGeometry) -> Self {
        match geometry {
            RulerGeometry::Straight { start, end, parallel: false } => Self::Straight { start, end },
            RulerGeometry::Straight { start, end, parallel: true } => Self::Parallel { start, end },
            RulerGeometry::Radial { center } => Self::Radial { center },
            RulerGeometry::Symmetry { center, end, mode, sections } => Self::Symmetry { center, end, mode, sections },
            RulerGeometry::Perspective(p) => Self::Perspective(Box::new(p)),
            RulerGeometry::Ellipse { center, axis_a, axis_b, rings, wall_center } => Self::Ellipse { center, axis_a, axis_b, rings, wall_center },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GuideCurve {
    Ellipse { center: Point, axis_a: Point, axis_b: Point },
    Fisheye { place: Affine, center: Point, f: f64, c: [f64; 3], d: [f64; 2], limit: f64 },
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
pub enum RulerPath {
    Ray { origin: Point, direction: Point },
    Curve { origin: Point, curve: GuideCurve },
}
impl RulerPath {
    pub fn striped_segments(
        self,
        bounds: Rect,
        doc_per_px: f32,
        map: impl Fn(Point) -> [f32; 2],
    ) -> Vec<([f32; 2], [f32; 2], f32)> {
        const PERIOD: f32 = 6.;
        let len2 = |a: [f32; 2], b: [f32; 2]| (b[0] - a[0]).hypot(b[1] - a[1]);
        let phase = |d: f32| PERIOD + d.rem_euclid(PERIOD);
        match self {
            Self::Ray { origin, direction } => {
                let Some([a, b]) = clip_ray(origin, direction, bounds) else { return Vec::new() };
                let (la, lb, lo) = (map(a), map(b), map(origin));
                let (dx, dy) = (lb[0] - la[0], lb[1] - la[1]);
                let len = dx.hypot(dy);
                if len <= 1e-4 { return Vec::new(); }
                let d0 = ((la[0] - lo[0]) * dx + (la[1] - lo[1]) * dy) / len;
                vec![(la, lb, phase(d0))]
            }
            Self::Curve { origin, curve } => {
                let tol = GUIDE_LINE_TOLERANCE_PX * f64::from(doc_per_px.max(1e-4));
                if let Some(limit) = curve.limit() {
                    let n = curve.steps(-limit, limit, tol).min(4096);
                    let t_anchor = curve.follow(None, origin).clamp(-limit, limit);
                    let mut pts = Vec::with_capacity(n + 1);
                    let mut cums = Vec::with_capacity(n + 1);
                    let mut prev = map(curve.at(-limit));
                    pts.push(prev);
                    cums.push(0.0_f32);
                    let mut cum_anchor = None;
                    for i in 1..=n {
                        let t = -limit + 2. * limit * (i as f64 / n as f64);
                        let next = map(curve.at(t));
                        let prev_cum = *cums.last().unwrap();
                        if cum_anchor.is_none() && t >= t_anchor {
                            cum_anchor = Some(prev_cum + len2(prev, map(curve.at(t_anchor))));
                        }
                        cums.push(prev_cum + len2(prev, next));
                        pts.push(next);
                        prev = next;
                    }
                    let anchor_d = cum_anchor.unwrap_or(0.);
                    return (0..n)
                        .filter(|&i| len2(pts[i], pts[i + 1]) > 1e-4)
                        .map(|i| (pts[i], pts[i + 1], phase(cums[i] - anchor_d)))
                        .collect();
                }
                if let GuideCurve::Ellipse { center, axis_a, axis_b } = curve {
                    let (rx, ry) = (axis_a.x.abs() + axis_b.x.abs(), axis_a.y.abs() + axis_b.y.abs());
                    if center.x + rx < bounds.min.x || center.x - rx > bounds.max.x
                        || center.y + ry < bounds.min.y || center.y - ry > bounds.max.y
                    {
                        return Vec::new();
                    }
                }
                let t0 = curve.follow(None, origin);
                let n = curve.steps(t0, t0 + std::f64::consts::TAU, tol).min(4096);
                let mut out = Vec::with_capacity(n);
                let mut prev = curve.at(t0);
                let mut prev_l = map(prev);
                let mut cum = 0.0_f32;
                for i in 1..=n {
                    let next = curve.at(t0 + std::f64::consts::TAU * (i as f64 / n as f64));
                    let next_l = map(next);
                    if let Some([c0, c1]) = clip_segment([prev, next], bounds) {
                        let (l0, l1) = (map(c0), map(c1));
                        if len2(l0, l1) > 1e-4 {
                            out.push((l0, l1, phase(cum + len2(prev_l, l0))));
                        }
                    }
                    cum += len2(prev_l, next_l);
                    prev = next;
                    prev_l = next_l;
                }
                out
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RulerConstraint {
    pub origin: Point,
    pub direction: Option<Point>,
    choices: [Point; MAX_PERSPECTIVE_SLOTS],
    choice_origins: [Point; MAX_PERSPECTIVE_SLOTS],
    choice_count: u8,
    on_point: bool,
    curve: Option<GuideCurve>,
    progress: Option<f64>,
    fisheye: Option<(Affine, PerspectiveFisheye)>,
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
fn clip_segment([a, b]: [Point; 2], bounds: Rect) -> Option<[Point; 2]> {
    let d = sub(b, a);
    let mut range = [0.0f32, 1.0f32];
    for (o, v, lo, hi) in [(a.x, d.x, bounds.min.x, bounds.max.x), (a.y, d.y, bounds.min.y, bounds.max.y)] {
        if v.abs() < 1e-6 {
            if o < lo || o > hi { return None; }
        } else {
            let (t0, t1) = ((lo - o) / v, (hi - o) / v);
            range[0] = range[0].max(t0.min(t1));
            range[1] = range[1].min(t0.max(t1));
        }
    }
    (range[0] <= range[1]).then(|| range.map(|t| add(a, d, t)))
}
fn horizon_place(through: Point, axis: Point, page: Point) -> Affine {
    let h = if axis.x < 0. || (axis.x == 0. && axis.y < 0.) { Point { x: -axis.x, y: -axis.y } } else { axis };
    let v = Point { x: -h.y, y: h.x };
    let mid = Point { x: page.x * 0.5, y: page.y * 0.5 };
    let o = add(through, h, dot(sub(mid, through), h));
    Affine([h.x, h.y, v.x, v.y, o.x, o.y])
}
pub fn match_edges_coincide(a: [Point; 2], b: [Point; 2], tol: f32) -> bool {
    let (Some(da), Some(db)) = (unit(sub(a[1], a[0])), unit(sub(b[1], b[0]))) else { return true };
    let perp = |o: Point, d: Point, p: Point| cross(sub(p, o), d).abs();
    perp(a[0], da, b[0]).max(perp(a[0], da, b[1])) <= tol
        || perp(b[0], db, a[0]).max(perp(b[0], db, a[1])) <= tol
}
pub fn match_pair(a: [Point; 2], b: [Point; 2], page_width: f32) -> Option<PerspectiveTarget> {
    let (d0, d1) = (unit(sub(a[1], a[0]))?, unit(sub(b[1], b[0]))?);
    let c = cross(d0, d1);
    let limit = PERSPECTIVE_UPRIGHT_LIMIT * page_width.max(1.);
    if c.abs() >= 0.0087 {
        let t = cross(sub(b[0], a[0]), d1) / c;
        let pt = add(a[0], d0, t);
        let mid = Point { x: (a[0].x + a[1].x + b[0].x + b[1].x) * 0.25, y: (a[0].y + a[1].y + b[0].y + b[1].y) * 0.25 };
        if (pt.x * pt.x + pt.y * pt.y).is_finite() && pt.distance(mid) <= limit {
            return Some(PerspectiveTarget::Point(pt));
        }
    }
    let aligned = if dot(d0, d1) < 0. { Point { x: -d1.x, y: -d1.y } } else { d1 };
    unit(add(d0, aligned, 1.)).map(PerspectiveTarget::Parallel)
}
struct MatchedSides {
    place: Affine,
    left: Option<f32>,
    right: Option<f32>,
    slots: [usize; 2],
}
fn matched_sides(t0: PerspectiveTarget, t1: PerspectiveTarget, page: Point) -> Option<MatchedSides> {
    match (t0, t1) {
        (PerspectiveTarget::Point(p0), PerspectiveTarget::Point(p1)) => {
            let place = horizon_place(p0, unit(sub(p1, p0))?, page);
            let inv = place.inverse()?;
            let (x0, x1) = (inv.map(p0).x, inv.map(p1).x);
            let (left, right, slots) = if x0 <= x1 { (Some(x0), Some(x1), [0, 1]) } else { (Some(x1), Some(x0), [1, 0]) };
            Some(MatchedSides { place, left, right, slots })
        }
        (PerspectiveTarget::Point(pt), PerspectiveTarget::Parallel(u))
        | (PerspectiveTarget::Parallel(u), PerspectiveTarget::Point(pt)) => {
            let place = horizon_place(pt, u, page);
            let x = place.inverse()?.map(pt).x;
            let (left, right, sp, sr) = if x < 0. { (Some(x), None, 0, 1) } else { (None, Some(x), 1, 0) };
            let slots = if matches!(t0, PerspectiveTarget::Point(_)) { [sp, sr] } else { [sr, sp] };
            Some(MatchedSides { place, left, right, slots })
        }
        (PerspectiveTarget::Parallel(_), PerspectiveTarget::Parallel(_)) => None,
    }
}

struct GridFrame {
    map: crate::Projective,
    inv: [f64; 9],
    size: f64,
    min_doc: f64,
    fisheye: Option<(Affine, Affine, PerspectiveFisheye)>,
}
impl GridFrame {
    fn new(map: crate::Projective, size: f64, doc_per_px: f64, fisheye: Option<(Affine, Affine, PerspectiveFisheye)>) -> Option<Self> {
        let inv = crate::Projective::invert(map.wide())?;
        if !(size > 0. && size.is_finite() && doc_per_px > 0. && doc_per_px.is_finite()) { return None; }
        Some(Self { map, inv, size, min_doc: GRID_MIN_SCREEN_PX * doc_per_px, fisheye })
    }
    fn t_at(&self, [x, y]: [f64; 2]) -> f64 { self.inv[6] * x + self.inv[7] * y + self.inv[8] }
    fn to_flat(&self, [x, y]: [f64; 2], sign: f64) -> Option<[f64; 2]> {
        let t = self.t_at([x, y]);
        (t * sign >= crate::projective::MIN_WEIGHT_RATIO).then(|| [
            (self.inv[0] * x + self.inv[1] * y + self.inv[2]) / t,
            (self.inv[3] * x + self.inv[4] * y + self.inv[5]) / t,
        ])
    }
    fn bent_grad_norm(&self, pt: [f64; 2], gx: f64, gy: f64) -> Option<f64> {
        let Some((place, inv_place, fe)) = self.fisheye else { return Some(gx.hypot(gy)) };
        let g = affine_f64(inv_place, pt, true);
        let (dx, dy) = (g[0] - f64::from(fe.center.x), g[1] - f64::from(fe.center.y));
        let r = dx.hypot(dy);
        let Some(f) = fe.focal() else { return (r <= f64::from(fe.radius) + 1e-3).then(|| gx.hypot(gy)) };
        if f * (r / f).atan() > f64::from(fe.radius) + 1e-3 { return None; }
        if r < 1e-7 { return Some(gx.hypot(gy)); }
        let wg = [f64::from(place.0[0]) * gx + f64::from(place.0[1]) * gy, f64::from(place.0[2]) * gx + f64::from(place.0[3]) * gy];
        let (inv_r, inv_t) = (1. + (r / f).powi(2), r / (f * (r / f).atan()));
        let proj = (wg[0] * dx + wg[1] * dy) / (r * r);
        let wb_g = [inv_t * wg[0] + (inv_r - inv_t) * proj * dx, inv_t * wg[1] + (inv_r - inv_t) * proj * dy];
        let wb = [
            f64::from(inv_place.0[0]) * wb_g[0] + f64::from(inv_place.0[1]) * wb_g[1],
            f64::from(inv_place.0[2]) * wb_g[0] + f64::from(inv_place.0[3]) * wb_g[1],
        ];
        Some(wb[0].hypot(wb[1]))
    }
    fn line_margin_at(&self, axis: usize, k: f64, pt: [f64; 2], sign: f64) -> f64 {
        let (gx, gy) = self.line_gradient(axis, k);
        let Some(gnorm) = self.bent_grad_norm(pt, gx, gy) else { return -1. };
        self.t_at(pt) * sign - crate::projective::MIN_WEIGHT_RATIO.max(self.min_doc * gnorm / self.size)
    }
    fn bent_line_can_be_drawn(&self, axis: usize, k: f64, p0: [f64; 2], p1: [f64; 2]) -> bool {
        let Some((place, inv_place, fe)) = self.fisheye else { return true };
        let Some(f) = fe.focal() else { return true };
        let [a, b] = [p0, p1].map(|p| { let g = affine_f64(inv_place, p, true); [g[0] - f64::from(fe.center.x), g[1] - f64::from(fe.center.y)] });
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        let d = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
        let (start, near) = (a[0] * d[0] + a[1] * d[1], (a[0] * d[1] - a[1] * d[0]).abs());
        let far = a[0].hypot(a[1]).max(b[0].hypot(b[1])).max(near);
        let slope = (self.t_at(p1) - self.t_at(p0)) / len;
        let t_near = self.t_at(p0) - slope * start;
        let (gx, gy) = self.line_gradient(axis, k);
        let [m0, m1, m2, m3, ..] = place.0.map(f64::from);
        let least = self.min_doc * (m0 * gx + m1 * gy).hypot(m2 * gx + m3 * gy) / (self.size * affine_norm(place));
        let crowding = std::f64::consts::FRAC_2_PI.max(near / f) / f;
        [near, (1. / crowding).clamp(near, far), far].into_iter().any(|r| t_near + slope.abs() * r >= least * (r * crowding).max(1.))
    }
    fn line_gradient(&self, axis: usize, k: f64) -> (f64, f64) {
        let (row, coord) = (axis * 3, k * self.size);
        (self.inv[row] - coord * self.inv[6], self.inv[row + 1] - coord * self.inv[7])
    }
    fn line_drawn_at(&self, axis: usize, k: f64, pt: [f64; 2], sign: f64) -> bool {
        self.line_margin_at(axis, k, pt, sign) >= -1e-9
    }
    fn count_t_min(&self, axis: usize, bounds: Rect) -> f64 {
        let row = axis * 3;
        let (a0, a1, a2) = (self.inv[row], self.inv[row + 1], self.inv[row + 2]);
        let (t0, t1, t2) = (self.inv[6], self.inv[7], self.inv[8]);
        let gt = t0.hypot(t1);
        let floor = crate::projective::MIN_WEIGHT_RATIO;
        if gt <= 1e-12 {
            return floor.max(self.min_doc * a0.hypot(a1) / self.size);
        }
        let cross = a0 * t1 - a1 * t0;
        let (wx0, wy0) = (t2 * a0 - a2 * t0, t2 * a1 - a2 * t1);
        let w_min = if cross.abs() <= 1e-12 {
            wx0.hypot(wy0)
        } else {
            let x_vp = (wy0 / cross).clamp(f64::from(bounds.min.x), f64::from(bounds.max.x));
            let y_vp = (-wx0 / cross).clamp(f64::from(bounds.min.y), f64::from(bounds.max.y));
            (cross * y_vp + wx0).hypot(-cross * x_vp + wy0)
        };
        floor
            .max(self.min_doc * (cross.abs() / gt) / self.size)
            .max((self.min_doc * w_min / self.size).sqrt())
    }
}

fn grid_corner_scale(map: crate::Projective) -> f64 {
    let m = map.wide();
    let (g, h) = (m[6], m[7]);
    let l0 = (m[0] - m[2] * g).hypot(m[3] - m[5] * g);
    let l1 = (m[1] - m[2] * h).hypot(m[4] - m[5] * h);
    l0.max(l1)
}

impl Perspective {
    pub const DEFAULT_SQUARES: [f32; 3] = [1.; 3];
    pub fn new(place: Affine, points: PerspectivePoints) -> Self {
        Self { place, points, eye: None, off: PerspectiveOff::EMPTY, grid: None, squares: Self::DEFAULT_SQUARES, extra: [None; 3], locked: PerspectiveOff::EMPTY, lines: [None; MAX_PERSPECTIVE_LINES], fisheye: None }
    }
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
    pub fn target(self, slot: usize) -> Option<PerspectiveTarget> {
        if slot < 3 { Some(self.targets()[slot]) } else { self.extra.get(slot - 3).copied().flatten().map(|p| PerspectiveTarget::Point(self.place.map(p))) }
    }
    pub fn has_point(self, slot: usize) -> bool { matches!(self.target(slot), Some(PerspectiveTarget::Point(_))) }
    pub fn is_settable(self, slot: usize) -> bool { self.settable().contains(&slot) || (3..MAX_PERSPECTIVE_SLOTS).contains(&slot) && self.extra[slot - 3].is_some() }
    pub fn settable_slots(self) -> impl Iterator<Item = usize> {
        self.settable().iter().copied().chain((0..3).filter(move |&i| self.extra[i].is_some()).map(|i| i + 3))
    }
    pub fn active_slots(self) -> impl Iterator<Item = usize> {
        (0..3).chain((0..3).filter(move |&i| self.extra[i].is_some()).map(|i| i + 3))
    }
    pub fn can_move_slot(self, slot: usize) -> bool { self.is_settable(slot) && !self.locked.contains(slot) }
    pub fn can_change_lens(self) -> bool {
        !self.is_isometric() && (self.point_count() < 2 || (0..3).all(|s| !self.has_point(s) || self.can_move_slot(s)))
    }
    pub fn can_change_turn(self) -> bool {
        matches!(self.points, PerspectivePoints::Two { .. } | PerspectivePoints::Three { .. })
            && self.can_move_slot(0) && self.can_move_slot(1) && (!self.has_point(2) || self.can_move_slot(2))
    }
    pub fn active_fisheye(self) -> Option<PerspectiveFisheye> { self.fisheye.filter(|f| f.active) }
    pub fn fisheye_active(self) -> bool { self.active_fisheye().is_some() }
    pub fn toggle_fisheye(mut self, page: Point) -> Self {
        if let Some(fe) = &mut self.fisheye { fe.active = !fe.active; return self; }
        let Some(inv) = self.place.inverse() else { return self };
        let radius = (0.45 * f64::from(page.x.min(page.y).max(1.)) / affine_norm(self.place).max(1e-6)) as f32;
        if radius.is_finite() && radius > 0. { self.fisheye = Some(PerspectiveFisheye { active: true, center: inv.map(Point { x: page.x * 0.5, y: page.y * 0.5 }), radius, bend: 1. }); }
        self
    }
    pub fn with_fisheye_bend(mut self, bend: f32) -> Self {
        if let Some(fe) = &mut self.fisheye && bend.is_finite() { fe.bend = bend.clamp(0., 1.); }
        self
    }
    pub fn move_fisheye_center(mut self, press: Point, current: Point, page: Point, catch_doc: f32) -> Self {
        let (Some(mut fe), Some(inv)) = (self.active_fisheye(), self.place.inverse()) else { return self };
        let mid = Point { x: page.x * 0.5, y: page.y * 0.5 };
        let mut next = add(fe.center, sub(inv.map(current), inv.map(press)), 1.);
        if self.place.map(next).distance(mid) < catch_doc { next = inv.map(mid); }
        if (next.x * next.x + next.y * next.y).is_finite() { fe.center = next; self.fisheye = Some(fe); }
        self
    }
    pub fn size_fisheye_rim(mut self, press: Point, current: Point, unit: f32) -> Self {
        let (Some(mut fe), Some(inv)) = (self.active_fisheye(), self.place.inverse()) else { return self };
        let min_r = (16. * unit / affine_norm(self.place).max(1e-6) as f32).max(0.01);
        let next = (fe.radius + inv.map(current).distance(fe.center) - inv.map(press).distance(fe.center)).max(min_r);
        if next.is_finite() && next > 0. { fe.radius = next; self.fisheye = Some(fe); }
        self
    }
    pub fn fisheye_rim_distance(self, doc: Point) -> Option<(Point, f32)> {
        let (fe, inv) = (self.active_fisheye()?, self.place.inverse()?);
        let d = sub(inv.map(doc), fe.center);
        let r = d.x.hypot(d.y);
        let on = self.place.map(if r > 1e-6 { add(fe.center, d, fe.radius / r) } else { Point { x: fe.center.x + fe.radius, y: fe.center.y } });
        Some((on, on.distance(doc)))
    }
    pub fn carry_fisheye(mut self, from: Self) -> Self {
        let (Some(fe), Some(inv)) = (from.fisheye, self.place.inverse()) else { return self };
        let (center, radius) = (inv.map(from.place.map(fe.center)), fe.radius * (affine_norm(from.place) / affine_norm(self.place).max(1e-6)) as f32);
        if (center.x * center.x + center.y * center.y).is_finite() && radius.is_finite() && radius > 0. { self.fisheye = Some(PerspectiveFisheye { center, radius, ..fe }); }
        self
    }
    fn warp_doc_f64(self, doc: [f64; 2], inverse: bool, clamp: bool) -> Option<[f64; 2]> {
        let Some(fe) = self.active_fisheye() else { return Some(doc) };
        if !inverse && fe.bend <= 1e-5 { return Some(doc); }
        Some(affine_f64(self.place, fe.warp_g(affine_f64(self.place.inverse()?, doc, true), inverse, clamp)?, true))
    }
    pub fn bend_point(self, doc: Point) -> Point {
        self.warp_doc_f64([f64::from(doc.x), f64::from(doc.y)], false, false).map_or(doc, |[x, y]| Point { x: x as f32, y: y as f32 })
    }
    pub fn unbend_point(self, doc: Point) -> Option<Point> {
        self.warp_doc_f64([f64::from(doc.x), f64::from(doc.y)], true, false).map(|[x, y]| Point { x: x as f32, y: y as f32 })
    }
    pub fn unbend_clamped(self, doc: Point) -> Point {
        self.warp_doc_f64([f64::from(doc.x), f64::from(doc.y)], true, true).map_or(doc, |[x, y]| Point { x: x as f32, y: y as f32 })
    }
    pub fn curve_for_ray(self, flat_doc: Point, flat_dir: Point) -> Option<GuideCurve> {
        let (fe, inv) = (self.active_fisheye().filter(|f| f.bend > 1e-5)?, self.place.inverse()?);
        let (g, dg) = (affine_f64(inv, [f64::from(flat_doc.x), f64::from(flat_doc.y)], true), affine_f64(inv, [f64::from(flat_dir.x), f64::from(flat_dir.y)], false));
        GuideCurve::fisheye(self.place, fe.center, fe.radius, fe.bend, Point { x: (g[0] - f64::from(fe.center.x)) as f32, y: (g[1] - f64::from(fe.center.y)) as f32 }, Point { x: dg[0] as f32, y: dg[1] as f32 })
    }
    pub fn bend_piece(self, a: Point, b: Point, bounds: Option<Rect>, doc_per_px: f32) -> Vec<[Point; 2]> {
        let Some(fe) = self.active_fisheye() else {
            return match bounds { Some(r) => clip_ray(a, b, r).into_iter().collect(), None => vec![[a, b]] };
        };
        let Some(inv) = self.place.inverse() else { return Vec::new() };
        let ga = affine_f64(inv, [f64::from(a.x), f64::from(a.y)], true);
        let (dg, span) = if bounds.is_some() { (affine_f64(inv, [f64::from(b.x), f64::from(b.y)], false), None) } else {
            let gb = affine_f64(inv, [f64::from(b.x), f64::from(b.y)], true);
            let len = (gb[0] - ga[0]).hypot(gb[1] - ga[1]);
            if len <= 1e-7 { return Vec::new(); }
            ([(gb[0] - ga[0]) / len, (gb[1] - ga[1]) / len], Some((0., len)))
        };
        let (rel0, d_len) = ([ga[0] - f64::from(fe.center.x), ga[1] - f64::from(fe.center.y)], dg[0].hypot(dg[1]));
        if !(d_len.is_finite() && d_len > 1e-9) { return Vec::new(); }
        let d = [dg[0] / d_len, dg[1] / d_len];
        let proj = rel0[0] * d[0] + rel0[1] * d[1];
        let Some(f) = fe.focal() else {
            let disc = proj * proj - (rel0[0] * rel0[0] + rel0[1] * rel0[1] - f64::from(fe.radius).powi(2));
            if disc <= 0. { return Vec::new(); }
            let (lo, hi) = match span { Some((s0, s1)) => ((-proj - disc.sqrt()).max(s0), (-proj + disc.sqrt()).min(s1)), None => (-proj - disc.sqrt(), -proj + disc.sqrt()) };
            let at = |s: f64| { let [x, y] = affine_f64(self.place, [ga[0] + d[0] * s, ga[1] + d[1] * s], true); Point { x: x as f32, y: y as f32 } };
            return if hi > lo + 1e-7 { vec![[at(lo), at(hi)]] } else { Vec::new() };
        };
        let closest = [rel0[0] - d[0] * proj, rel0[1] - d[1] * proj];
        let Some(curve) = GuideCurve::fisheye(self.place, fe.center, fe.radius, fe.bend, Point { x: closest[0] as f32, y: closest[1] as f32 }, Point { x: d[0] as f32, y: d[1] as f32 }) else { return Vec::new() };
        let limit = curve.limit().unwrap();
        let (t0, t1) = span.map_or((-limit, limit), |(s0, s1)| {
            let h = closest[0].hypot(closest[1]).hypot(f);
            (((proj + s0) / h).atan().clamp(-limit, limit), ((proj + s1) / h).atan().clamp(-limit, limit))
        });
        curve.sample_segments(t0, t1, doc_per_px)
    }
    pub fn fisheye_circle_segments(self, doc_per_px: f32) -> Vec<[Point; 2]> {
        let Some(fe) = self.active_fisheye() else { return Vec::new() };
        let curve = GuideCurve::Ellipse { center: self.place.map(fe.center), axis_a: linear(self.place, Point { x: fe.radius, y: 0. }), axis_b: linear(self.place, Point { x: 0., y: fe.radius }) };
        curve.sample_segments(0., std::f64::consts::TAU, doc_per_px)
    }
    pub fn bend_path(self, geom: &crate::authored::vector::PathGeometry, offset: Point, tolerance: f64) -> Option<crate::authored::vector::PathGeometry> {
        use crate::authored::vector::{Anchor, AnchorKind, PathGeometry, Segment, Subpath};
        if !self.active_fisheye().is_some_and(|fe| fe.bend > 1e-5) { return Some(geom.clone()); }
        let (tol, ox, oy) = (tolerance.max(1e-3), f64::from(offset.x), f64::from(offset.y));
        let map_pt = |p: [f64; 2]| { let [bx, by] = self.warp_doc_f64([p[0] + ox, p[1] + oy], false, false).unwrap(); [bx - ox, by - oy] };
        fn fit(f: &impl Fn(f64) -> [f64; 2], t0: f64, t1: f64, tol: f64, depth: u8, out: &mut Vec<([[f64; 2]; 3], bool)>) {
            let (p0, p1, p2, p3) = (f(t0), f(t0 + (t1 - t0) / 3.), f(t0 + 2. * (t1 - t0) / 3.), f(t1));
            let c1 = std::array::from_fn(|i| (-5. * p0[i] + 18. * p1[i] - 9. * p2[i] + 2. * p3[i]) / 6.);
            let c2 = std::array::from_fn(|i| (2. * p0[i] - 9. * p1[i] + 18. * p2[i] - 5. * p3[i]) / 6.);
            let seg = Segment { from: p0, control: [c1, c2], to: p3 };
            if depth >= 6 || [0.25, 0.5, 0.75].into_iter().all(|u| { let (a, b) = (seg.point(u), f(t0 + (t1 - t0) * u)); (a[0] - b[0]).hypot(a[1] - b[1]) <= tol }) {
                out.push(([c1, c2, p3], false));
            } else {
                let mid = 0.5 * (t0 + t1);
                fit(f, t0, mid, tol, depth + 1, out);
                if let Some(last) = out.last_mut() { last.1 = true; }
                fit(f, mid, t1, tol, depth + 1, out);
            }
        }
        let subpaths = geom.subpaths().iter().map(|subpath| {
            let mut raw = Vec::new();
            for i in 0..subpath.segment_count() {
                let (seg, start_kind, end_kind) = (subpath.segment(i), subpath.anchor(i).kind, subpath.anchor((i + 1) % subpath.len()).kind);
                if raw.is_empty() { raw.push((map_pt(seg.from), [0.; 2], [0.; 2], start_kind)); }
                let mut cubics = Vec::new();
                fit(&|t| map_pt(seg.point(t)), 0., 1., tol, 0, &mut cubics);
                for ([c1, c2, p3], smooth) in cubics {
                    let prev = raw.last_mut().unwrap();
                    prev.2 = [c1[0] - prev.0[0], c1[1] - prev.0[1]];
                    raw.push((p3, [c2[0] - p3[0], c2[1] - p3[1]], [0.; 2], if smooth { AnchorKind::SMOOTH } else { end_kind }));
                }
            }
            if subpath.closed && raw.len() > 1 { raw[0].1 = raw.pop().unwrap().1; }
            Subpath::new(&raw.into_iter().map(|(p, i, o, k)| Anchor::new(p, i, o, k)).collect::<Vec<_>>(), subpath.closed)
        }).collect();
        PathGeometry::new(subpaths).ok()
    }
    pub fn can_match_picture(self, target: Option<usize>) -> bool {
        !self.fisheye_active()
            && target.map_or_else(|| (0..3).all(|s| !self.is_settable(s) || self.can_move_slot(s)), |slot| self.can_move_slot(slot))
    }
    pub fn next_extra_slot(self) -> Option<usize> { self.extra.iter().position(Option::is_none).map(|i| i + 3) }
    pub fn snap_extra_point(self, p: Point, catch_doc: f32) -> Point {
        let targets = self.targets();
        [0usize, 1].into_iter().filter_map(|slot| {
            let PerspectiveTarget::Point(vp) = targets[slot] else { return None };
            let d = Self::target_direction(targets[2], vp)?;
            let perp = cross(sub(p, vp), d).abs();
            (perp <= catch_doc).then(|| (perp, add(vp, d, dot(sub(p, vp), d))))
        }).min_by(|a, b| a.0.total_cmp(&b.0)).map_or(p, |(_, snapped)| snapped)
    }
    pub fn add_extra_point(mut self, doc_pt: Point) -> Option<(Self, usize)> {
        let (slot, pt) = (self.next_extra_slot()?, self.place.inverse()?.map(doc_pt));
        self.extra[slot - 3] = Some(pt);
        self.off.set(slot, false);
        self.locked.set(slot, false);
        self.validate().ok()?;
        Some((self, slot))
    }
    pub fn toggle_lock(mut self, slot: usize) -> Self { if self.has_point(slot) { self.locked.toggle(slot); } self }
    pub fn line_count(self) -> usize { self.lines.iter().filter(|l| l.is_some()).count() }
    pub fn line_ray(self, index: usize) -> Option<(Point, Point)> {
        let line = self.lines.get(index).copied().flatten()?;
        let PerspectiveTarget::Point(pt) = self.target(usize::from(line.slot))? else { return None };
        Some((pt, unit(sub(self.place.map(line.through), pt))?))
    }
    pub fn line_segment(self, index: usize, bounds: Rect) -> Option<[Point; 2]> {
        let (pt, dir) = self.line_ray(index)?;
        clip_ray(pt, dir, bounds)
    }
    pub fn add_line(mut self, slot: usize, doc_pt: Point) -> Option<Self> {
        let (PerspectiveTarget::Point(pt), Some(idx), Some(inv)) = (self.target(slot)?, self.lines.iter().position(Option::is_none), self.place.inverse()) else { return None };
        if pt.distance(doc_pt) < 1. { return None; }
        self.lines[idx] = Some(PerspectiveLine { slot: slot as u8, through: inv.map(doc_pt) });
        self.validate().ok()?;
        Some(self)
    }
    pub fn swing_line(mut self, index: usize, doc_pt: Point) -> Self {
        if let Some(line) = self.lines.get(index).copied().flatten()
            && let (Some(PerspectiveTarget::Point(pt)), Some(inv)) = (self.target(usize::from(line.slot)), self.place.inverse())
            && pt.distance(doc_pt) >= 1.
        {
            let through = inv.map(doc_pt);
            if (through.x * through.x + through.y * through.y).is_finite() { self.lines[index] = Some(PerspectiveLine { slot: line.slot, through }); }
        }
        self
    }
    pub fn delete_line(mut self, index: usize) -> Self {
        if index < MAX_PERSPECTIVE_LINES { self.lines[index] = None; self.pack_lines(); }
        self
    }
    fn pack_lines(&mut self) {
        let mut next = [None; MAX_PERSPECTIVE_LINES];
        for (dst, line) in next.iter_mut().zip(self.lines.into_iter().flatten().filter(|l| self.has_point(usize::from(l.slot)))) { *dst = Some(line); }
        self.lines = next;
    }
    pub fn carry_extras(mut self, from: Self, swap_sides: bool) -> Self {
        let Some(inv) = self.place.inverse() else { return self };
        let map = |pt: Point| { let p = inv.map(from.place.map(pt)); (p.x * p.x + p.y * p.y).is_finite().then_some(p) };
        for i in 0..3 {
            if let Some(pt) = from.extra[i].and_then(map) {
                self.extra[i] = Some(pt);
                self.off.set(i + 3, from.off.contains(i + 3));
                self.locked.set(i + 3, from.locked.contains(i + 3));
            }
        }
        for (dst, line) in self.lines.iter_mut().zip(from.lines) {
            if let Some(l) = line && let Some(through) = map(l.through) {
                *dst = Some(PerspectiveLine { slot: if swap_sides && l.slot < 2 { 1 - l.slot } else { l.slot }, through });
            }
        }
        self.pack_lines();
        self
    }
    pub fn fan_slots(self) -> &'static [usize] {
        match self.points {
            PerspectivePoints::One { .. } => &[0],
            PerspectivePoints::Two { .. } | PerspectivePoints::Three { upright: None, .. } => &[0, 1],
            PerspectivePoints::Three { upright: Some(_), .. } | PerspectivePoints::Isometric => &[0, 1, 2],
        }
    }
    pub fn can_delete_point(self, slot: usize) -> bool {
        if (3..MAX_PERSPECTIVE_SLOTS).contains(&slot) {
            return self.extra[slot - 3].is_some();
        }
        match (self.points, slot) {
            (PerspectivePoints::Two { left, right } | PerspectivePoints::Three { left, right, .. }, 0 | 1) => left.is_some() && right.is_some(),
            (PerspectivePoints::Three { upright, .. }, 2) => upright.is_some(),
            _ => false,
        }
    }
    pub fn delete_point(mut self, slot: usize) -> Self {
        if !self.can_delete_point(slot) { return self; }
        if (3..MAX_PERSPECTIVE_SLOTS).contains(&slot) {
            self.extra[slot - 3] = None;
            self.off.set(slot, false);
            self.locked.set(slot, false);
            self.pack_lines();
            return self;
        }
        let last_d = self.camera_d().or(self.eye);
        match (&mut self.points, slot) {
            (PerspectivePoints::Two { left, .. } | PerspectivePoints::Three { left, .. }, 0) => { *left = None; self.eye = last_d; }
            (PerspectivePoints::Two { right, .. } | PerspectivePoints::Three { right, .. }, 1) => { *right = None; self.eye = last_d; }
            (PerspectivePoints::Three { upright, .. }, 2) => *upright = None,
            _ => {}
        }
        self.locked.set(slot, false);
        self.pack_lines();
        self
    }
    fn camera_m(self) -> f32 {
        match self.points {
            PerspectivePoints::One { depth } => depth,
            PerspectivePoints::Two { left: Some(p), right: None }
            | PerspectivePoints::Two { left: None, right: Some(p) }
            | PerspectivePoints::Three { left: Some(p), right: None, .. }
            | PerspectivePoints::Three { left: None, right: Some(p), .. } => p,
            PerspectivePoints::Three { upright: Some(up), .. } => up.x,
            _ => 0.,
        }
    }
    fn camera_d(self) -> Option<f32> {
        let (l, r) = match self.points {
            PerspectivePoints::Two { left: Some(l), right: Some(r) }
            | PerspectivePoints::Three { left: Some(l), right: Some(r), .. } => (l, r),
            _ => return None,
        };
        let m = f64::from(self.camera_m());
        let d_sq = -(f64::from(l) - m) * (f64::from(r) - m);
        (d_sq > 1e-6 && d_sq.is_finite()).then(|| d_sq.sqrt() as f32)
    }
    fn default_eye(place: Affine, page_width: f32) -> f32 {
        1.5 * page_width.max(1.) / place.0[0].hypot(place.0[1]).max(1e-6)
    }
    pub fn camera(self, page_width: f32) -> Option<PerspectiveCamera> {
        if self.is_isometric() { return None; }
        let eye = if self.points.needs_eye() { f64::from(self.eye.unwrap_or_else(|| Self::default_eye(self.place, page_width))) } else { f64::from(self.camera_d()?) };
        let d_sq = eye * eye;
        if !(d_sq > 1e-6 && d_sq.is_finite()) { return None; }
        let up_y = match self.points { PerspectivePoints::Three { upright: Some(u), .. } => Some(f64::from(u.y)), _ => None };
        let (v, d) = match up_y {
            Some(u) => {
                if u.abs() <= 1e-6 { return None; }
                let v = d_sq / u;
                let f_sq = d_sq - v * v;
                if !(f_sq > 1e-6 * d_sq && f_sq.is_finite()) { return None; }
                (v, f_sq.sqrt())
            }
            None => (0., eye),
        };
        Some(PerspectiveCamera { center: Point { x: self.camera_m(), y: v as f32 }, d: d as f32, eye: eye as f32 })
    }
    fn guide_diagonal(self, page: Point) -> Option<f64> {
        let inv = self.place.inverse()?;
        let (w, h) = (page.x.max(1.), page.y.max(1.));
        let (a, b) = (linear(inv, Point { x: w, y: h }), linear(inv, Point { x: w, y: -h }));
        let sq = 0.5 * (f64::from(a.x).powi(2) + f64::from(a.y).powi(2) + f64::from(b.x).powi(2) + f64::from(b.y).powi(2));
        (sq > 1e-12 && sq.is_finite()).then(|| sq.sqrt())
    }
    pub fn lens_mm(self, page: Point) -> Option<f32> {
        let mm = FULL_FRAME_DIAGONAL_MM * f64::from(self.camera(page.x)?.d) / self.guide_diagonal(page)?;
        (mm.is_finite() && mm > 0.).then_some(mm as f32)
    }
    pub fn with_lens(mut self, mm: f32, page: Point) -> Self {
        if !self.can_change_lens() || !(mm.is_finite() && mm > 0.) { return self; }
        let Some(diag) = self.guide_diagonal(page) else { return self };
        let d_new = f64::from(mm) * diag / FULL_FRAME_DIAGONAL_MM;
        if !(d_new > 1e-6 && d_new.is_finite()) { return self; }
        if let Some(cam) = self.camera(page.x) {
            let k = d_new / f64::from(cam.d);
            let (m, v) = (f64::from(cam.center.x), f64::from(cam.center.y));
            let scale_x = |x: f32| (m + k * (f64::from(x) - m)) as f32;
            if v != 0. {
                let dy = (v * (1. - k)) as f32;
                let shift = linear(self.place, Point { x: 0., y: dy });
                self = self.transformed(Affine::translation(shift));
                if let Some(fe) = &mut self.fisheye { fe.center.y -= dy; }
                for pt in self.extra.iter_mut().flatten() { pt.y -= dy; }
                for line in self.lines.iter_mut().flatten().filter(|l| l.slot >= 3) { line.through.y -= dy; }
            }
            match &mut self.points {
                PerspectivePoints::Two { left, right } | PerspectivePoints::Three { left, right, .. } => {
                    *left = left.map(scale_x);
                    *right = right.map(scale_x);
                }
                _ => {}
            }
            if let PerspectivePoints::Three { upright: Some(up), .. } = &mut self.points {
                *up = Point { x: scale_x(up.x), y: (k * f64::from(up.y)) as f32 };
            }
            if self.points.needs_eye() { self.eye = Some((k * f64::from(cam.eye)) as f32); }
            return self;
        }
        let (m, old_d) = (f64::from(self.camera_m()), self.camera_d().map(f64::from));
        let place_sides = |left: &mut Option<f32>, right: &mut Option<f32>, eye: &mut Option<f32>, target_d: f64| {
            if let (Some(l), Some(r)) = (*left, *right) {
                if let Some(old_d) = old_d {
                    let s = target_d / old_d;
                    (*left, *right) = (Some((m + s * (f64::from(l) - m)) as f32), Some((m + s * (f64::from(r) - m)) as f32));
                } else {
                    (*left, *right) = (Some((m - target_d) as f32), Some((m + target_d) as f32));
                }
                *eye = None;
            } else {
                *eye = Some(target_d as f32);
            }
        };
        match &mut self.points {
            PerspectivePoints::One { .. } => self.eye = Some(d_new as f32),
            PerspectivePoints::Two { left, right } | PerspectivePoints::Three { left, right, upright: None } => {
                place_sides(left, right, &mut self.eye, d_new);
            }
            PerspectivePoints::Three { left, right, upright: Some(up) } => {
                let sign = if up.y < 0. { -1. } else { 1. };
                let v = sign * 0.35 * d_new;
                let eye = d_new.hypot(v);
                *up = Point { x: m as f32, y: (eye * eye / v) as f32 };
                place_sides(left, right, &mut self.eye, eye);
            }
            PerspectivePoints::Isometric => {}
        }
        self
    }
    pub fn turn_angle(self, page_width: f32) -> Option<f32> {
        let (left, right) = match self.points {
            PerspectivePoints::Two { left, right } | PerspectivePoints::Three { left, right, .. } => (left, right),
            _ => return None,
        };
        let cam = self.camera(page_width)?;
        match (left, right) {
            (None, Some(_)) => Some(0.),
            (Some(_), None) => Some(FRAC_PI_2),
            (Some(_), Some(r)) => Some((f64::from(r - cam.center.x) / f64::from(cam.eye)).atan() as f32),
            (None, None) => None,
        }
    }
    pub fn with_turn(mut self, angle: f32, page_width: f32) -> Self {
        if !angle.is_finite() || !self.can_change_turn() {
            return self;
        }
        let cam = self.camera(page_width);
        let m = f64::from(cam.map_or_else(|| self.camera_m(), |c| c.center.x));
        let eye = f64::from(cam.map(|c| c.eye).or_else(|| self.camera_d()).or(self.eye).unwrap_or_else(|| Self::default_eye(self.place, page_width)));
        if !(eye > 1e-6 && eye.is_finite()) { return self; }
        let (t, half_pi, eps) = (f64::from(angle).clamp(0., std::f64::consts::FRAC_PI_2), std::f64::consts::FRAC_PI_2, 0.05f64.to_radians());
        let (new_left, new_right) = if t <= eps {
            (None, Some(m as f32))
        } else if half_pi - t <= eps {
            (Some(m as f32), None)
        } else {
            let tan = t.tan();
            (Some((m - eye / tan) as f32), Some((m + eye * tan) as f32))
        };
        match &mut self.points {
            PerspectivePoints::Two { left, right } => (*left, *right) = (new_left, new_right),
            PerspectivePoints::Three { left, right, upright } => {
                (*left, *right) = (new_left, new_right);
                if let Some(up) = upright {
                    up.x = m as f32;
                    if f64::from(up.y).abs() <= eye * 1.001 {
                        up.y = ((if up.y < 0. { -1. } else { 1. }) * eye / 0.35) as f32;
                    }
                }
            }
            _ => return self,
        }
        self.eye = self.points.needs_eye().then_some(eye as f32);
        self.pack_lines();
        self
    }
    pub fn station_point(self, page_width: f32) -> Option<Point> {
        let cam = self.camera(page_width)?;
        let sign = if cam.center.y < 0. { -1. } else { 1. };
        Some(self.place.map(Point { x: cam.center.x, y: sign * cam.eye }))
    }
    pub fn move_station(self, press: Point, current: Point, page: Point) -> Self {
        let (Some(cam), Some(inv), Some(old_mm)) = (self.camera(page.x), self.place.inverse(), self.lens_mm(page)) else { return self };
        let dv = f64::from(inv.map(current).y - inv.map(press).y);
        let sign = if cam.center.y < 0. { -1. } else { 1. };
        let denom = sign * f64::from(cam.eye) - f64::from(cam.center.y);
        if denom.abs() <= 1e-6 { return self; }
        let k = (1. + dv / denom).max(0.);
        let next_mm = (f64::from(old_mm) * k).clamp(f64::from(PERSPECTIVE_LENS_MIN_MM), f64::from(PERSPECTIVE_LENS_MAX_MM)) as f32;
        self.with_lens(next_mm, page)
    }
    pub fn from_matched(
        pairs: &[PerspectiveTarget],
        page: Point,
        single: Option<(Self, usize)>,
    ) -> Option<(Self, [Option<usize>; 3])> {
        let (next, slots) = if let Some((base, slot)) = single {
            if !base.can_move_slot(slot) { return None; }
            let [target] = *pairs else { return None };
            if (3..MAX_PERSPECTIVE_SLOTS).contains(&slot) {
                let PerspectiveTarget::Point(pt) = target else { return None };
                let inv = base.place.inverse()?;
                let mut next = base;
                next.extra[slot - 3] = Some(inv.map(pt));
                (next, [Some(slot), None, None])
            } else if slot == 2 {
                let PerspectivePoints::Three { left, right, .. } = base.points else { return None };
                let inv = base.place.inverse()?;
                let upright = match target { PerspectiveTarget::Point(pt) => Some(inv.map(pt)), PerspectiveTarget::Parallel(_) => None };
                let mut next = Self { points: PerspectivePoints::Three { left, right, upright }, grid: None, ..base }.carry_grid(base, page);
                if upright.is_none() { next.locked.set(2, false); }
                next.pack_lines();
                (next, [Some(2), None, None])
            } else {
                if slot >= 2 || !matches!(base.points, PerspectivePoints::Two { .. } | PerspectivePoints::Three { .. }) { return None; }
                let MatchedSides { place, left, right, slots: [landed, _] } = matched_sides(target, base.targets()[1 - slot], page)?;
                let inv = place.inverse()?;
                let up = match base.points { PerspectivePoints::Three { upright: Some(u), .. } => Some(inv.map(base.place.map(u))), _ => None };
                let points = match base.points {
                    PerspectivePoints::Two { .. } => PerspectivePoints::Two { left, right },
                    _ => PerspectivePoints::Three { left, right, upright: up },
                };
                let eye = points.needs_eye().then(|| base.camera_d().or(base.eye).unwrap_or_else(|| Self::default_eye(base.place, page.x)));
                let (mut off, mut locked, mut squares) = (base.off, base.locked, base.squares);
                if landed != slot {
                    for mask in [&mut off, &mut locked] {
                        let (a, b) = (mask.contains(0), mask.contains(1));
                        mask.set(0, b);
                        mask.set(1, a);
                    }
                    squares.swap(1, 2);
                }
                let mut next = Self { eye, off, locked, squares, ..Self::new(place, points) }.carry_extras(base, landed != slot).carry_fisheye(base);
                for s in 0..3 { if !next.has_point(s) { next.locked.set(s, false); } }
                if let Some(g) = base.grid {
                    let face = if landed != slot { match g.face { PerspectiveFace::Left => PerspectiveFace::Right, PerspectiveFace::Right => PerspectiveFace::Left, f => f } } else { g.face };
                    next = next.carry_grid_as(base, face, page);
                }
                (next, [Some(landed), None, None])
            }
        } else {
            let t0 = *pairs.first()?;
            match pairs.get(1).copied() {
                None => {
                    let PerspectiveTarget::Point(p0) = t0 else { return None };
                    let place = horizon_place(p0, Point { x: 1., y: 0. }, page);
                    let depth = place.inverse()?.map(p0).x;
                    (Self { eye: Some(Self::default_eye(place, page.x)), ..Self::new(place, PerspectivePoints::One { depth }) }, [Some(0), None, None])
                }
                Some(t1) => {
                    let MatchedSides { place, left, right, slots: [s0, s1] } = matched_sides(t0, t1, page)?;
                    let t2 = pairs.get(2).copied();
                    let points = match t2 {
                        Some(PerspectiveTarget::Point(p2)) => PerspectivePoints::Three { left, right, upright: Some(place.inverse()?.map(p2)) },
                        _ => PerspectivePoints::Two { left, right },
                    };
                    let eye = points.needs_eye().then(|| Self::default_eye(place, page.x));
                    (Self { eye, ..Self::new(place, points) }, [Some(s0), Some(s1), t2.map(|_| 2)])
                }
            }
        };
        next.validate().ok()?;
        Some((next, slots))
    }
    pub fn face_enabled(self, face: PerspectiveFace) -> bool {
        let [a, b] = face.slots();
        !self.off.contains(a) && !self.off.contains(b)
    }
    pub fn has_face(self) -> bool {
        PerspectiveFace::ALL.into_iter().any(|face| self.face_enabled(face))
    }
    pub fn constraint(self, point: Point, grid: Option<(f32, f32)>, reach: f32) -> Option<RulerConstraint> {
        let fe = self.active_fisheye();
        let flat_point = self.unbend_point(point)?;
        let curved_fe = fe.filter(|f| f.bend > 1e-5);
        if reach > 0.
            && let Some((_, chosen)) = self.lines.iter().enumerate().filter_map(|(i, line)| {
                let (pt, dir) = (!self.off.contains(usize::from((*line)?.slot))).then(|| self.line_ray(i)).flatten()?;
                if let Some(fe) = curved_fe {
                    let curve = self.curve_for_ray(pt, dir)?;
                    let t = curve.follow(None, point);
                    let on = curve.at(t);
                    let d = on.distance(point);
                    (d <= reach).then_some((d, RulerConstraint { fisheye: Some((self.place, fe)), ..RulerConstraint::curved(on, curve, Some(t)) }))
                } else {
                    let d = cross(sub(flat_point, pt), dir).abs();
                    let on = add(pt, dir, dot(sub(flat_point, pt), dir));
                    (d <= reach).then_some((d, RulerConstraint::single(on, Some(dir))))
                }
            }).min_by(|a, b| a.0.total_cmp(&b.0))
        {
            return Some(chosen);
        }
        let grid = grid.and_then(|(w, u)| Some((self.grid.filter(|g| g.snap)?.face, self.grid_frame(w, u)?)));
        let (mut choices, mut choice_origins, mut choice_count, mut on_point) = ([Point::default(); MAX_PERSPECTIVE_SLOTS], [point; MAX_PERSPECTIVE_SLOTS], 0usize, false);
        for slot in self.active_slots() {
            if self.off.contains(slot) { continue; }
            let Some(target) = self.target(slot) else { continue };
            let snapped = grid.as_ref().and_then(|(face, frame)| {
                let const_axis = 1 - face.slots().iter().position(|&s| s == slot)?;
                let fl = frame.to_flat([f64::from(flat_point.x), f64::from(flat_point.y)], 1.)?;
                let base = (fl[const_axis] / frame.size).floor();
                [base, base + 1.].into_iter().filter_map(|k| {
                    let mut pt = fl;
                    pt[const_axis] = k * frame.size;
                    let xy = frame.map.map_f64(pt)?;
                    if !frame.line_drawn_at(const_axis, k, xy, 1.) { return None; }
                    let at = Point { x: xy[0] as f32, y: xy[1] as f32 };
                    let d = Self::target_direction(target, at)?;
                    let dist = if curved_fe.is_some() { self.bend_point(at).distance(point) } else { cross(sub(flat_point, at), d).abs() };
                    Some((dist, at, d))
                }).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, at, d)| (at, d))
            });
            match snapped.or_else(|| Self::target_direction(target, flat_point).map(|d| (flat_point, d))) {
                Some((at_flat, d_flat)) => {
                    let (at, d) = if curved_fe.is_some() {
                        let Some(curve) = self.curve_for_ray(at_flat, d_flat) else { continue };
                        let at = self.bend_point(at_flat);
                        let Some(d) = curve_tangent(curve, curve.follow(None, at)) else { continue };
                        (at, d)
                    } else { (at_flat, d_flat) };
                    if !choices[..choice_count].iter().any(|&c| cross(c, d).abs() < 1e-3) {
                        (choices[choice_count], choice_origins[choice_count]) = (d, at);
                        choice_count += 1;
                    }
                }
                None => on_point = true,
            }
        }
        if choice_count == 0 && !on_point { return None; }
        let single_now = choice_count == 1 && !on_point && choice_origins[0].distance(point) <= 1e-3;
        let curve = curved_fe.filter(|_| single_now).and_then(|fe| fisheye_curve_from_bent(self.place, fe, point, choices[0]));
        Some(RulerConstraint {
            origin: point, direction: (single_now && curved_fe.is_none()).then_some(choices[0]),
            choices, choice_origins, choice_count: choice_count as u8, on_point,
            curve, progress: curve.map(|c| c.follow(None, point)), fisheye: curved_fe.map(|fe| (self.place, fe)),
        })
    }
    pub fn ray_path(self, origin: Point, slot: usize) -> Option<RulerPath> {
        let flat = self.unbend_clamped(origin);
        let dir = Self::target_direction(self.target(slot)?, flat)?;
        if self.active_fisheye().is_some_and(|fe| fe.bend > 1e-5) {
            Some(RulerPath::Curve { origin, curve: self.curve_for_ray(flat, dir)? })
        } else {
            Some(RulerPath::Ray { origin, direction: dir })
        }
    }
    pub fn snap_grid_crossing(self, point: Point, page_width: f32, doc_per_px: f32) -> Option<Point> {
        let frame = self.grid.filter(|g| g.snap).and_then(|_| self.grid_frame(page_width, doc_per_px))?;
        let [u, v] = frame.to_flat([f64::from(point.x), f64::from(point.y)], 1.)?;
        let (u0, v0) = ((u / frame.size).floor(), (v / frame.size).floor());
        [(0., 0.), (1., 0.), (0., 1.), (1., 1.)].into_iter().filter_map(|(du, dv)| {
            let (ku, kv) = (u0 + du, v0 + dv);
            let xy = frame.map.map_f64([ku * frame.size, kv * frame.size])?;
            (frame.line_drawn_at(0, ku, xy, 1.) && frame.line_drawn_at(1, kv, xy, 1.))
                .then_some(Point { x: xy[0] as f32, y: xy[1] as f32 })
        }).min_by(|a, b| a.distance(point).total_cmp(&b.distance(point)))
    }
    pub fn snap_grid_along(self, origin: Point, dir: Point, raw: Point, page_width: f32, doc_per_px: f32) -> Option<Point> {
        let (g, frame) = (self.grid.filter(|g| g.snap)?, self.grid_frame(page_width, doc_per_px)?);
        let targets = self.targets();
        let axis = (0..2).find(|&ax| Self::target_direction(targets[g.face.slots()[ax]], origin).is_some_and(|d| cross(d, dir).abs() < 1e-2))?;
        let proj = add(origin, dir, dot(sub(raw, origin), dir));
        let flat = frame.to_flat([f64::from(proj.x), f64::from(proj.y)], 1.)?;
        let other = 1 - axis;
        let k_other = flat[other] / frame.size;
        let base = (flat[axis] / frame.size).floor();
        [base, base + 1.].into_iter().filter_map(|k| {
            let mut pt = flat;
            pt[axis] = k * frame.size;
            let xy = frame.map.map_f64(pt)?;
            (frame.line_drawn_at(axis, k, xy, 1.) && frame.line_drawn_at(other, k_other, xy, 1.))
                .then_some(Point { x: xy[0] as f32, y: xy[1] as f32 })
        }).min_by(|a, b| a.distance(proj).total_cmp(&b.distance(proj)))
    }
    fn face_map_with_ratio(self, face: PerspectiveFace, start: Point, page_width: f32, ratio: f64) -> Option<crate::Projective> {
        let inv = self.place.inverse()?;
        let targets = self.targets();
        let [s0, s1] = face.slots();
        let (d0, d1) = (Self::target_direction(targets[s0], start)?, Self::target_direction(targets[s1], start)?);
        if cross(d0, d1).abs() < 0.005 { return None; }
        let sg = inv.map(start);
        let (cx, cy, d) = self.camera(page_width)
            .map_or((f64::from(self.camera_m()), 0., f64::from(Self::default_eye(self.place, page_width))), |c| (f64::from(c.center.x), f64::from(c.center.y), f64::from(c.d)));
        let point_col = |ax: f64, ay: f64| {
            let len = ((ax - cx).powi(2) + (ay - cy).powi(2) + d * d).sqrt();
            [ax / len, ay / len, 1. / len]
        };
        let guide_col = |slot: usize| -> [f64; 3] {
            match (self.points, slot) {
                (PerspectivePoints::Isometric, 0) => [-f64::from(ISO_COS30), -0.5, 0.],
                (PerspectivePoints::Isometric, 1) => [f64::from(ISO_COS30), -0.5, 0.],
                (PerspectivePoints::Isometric, _) => [0., 1., 0.],
                (PerspectivePoints::One { depth }, 0) => point_col(f64::from(depth), 0.),
                (PerspectivePoints::One { .. }, 1) => [1., 0., 0.],
                (PerspectivePoints::Two { left: Some(x), .. } | PerspectivePoints::Three { left: Some(x), .. }, 0) => point_col(f64::from(x), 0.),
                (PerspectivePoints::Two { right: Some(x), .. } | PerspectivePoints::Three { right: Some(x), .. }, 1) => point_col(f64::from(x), 0.),
                (PerspectivePoints::Two { .. } | PerspectivePoints::Three { .. }, 0 | 1) => [1., 0., 0.],
                (PerspectivePoints::Three { upright: Some(up), .. }, 2) => {
                    let col = point_col(f64::from(up.x), f64::from(up.y));
                    if up.y < sg.y { col.map(|v| -v) } else { col }
                }
                _ => [0., 1., 0.],
            }
        };
        let [a, b, c, dd, tx, ty] = self.place.0.map(f64::from);
        let apply = |[x, y, w]: [f64; 3]| [a * x + c * y + tx * w, b * x + dd * y + ty * w, w];
        let proj = crate::Projective::from_cols([
            apply(guide_col(s0)),
            apply(guide_col(s1).map(|v| v * ratio)),
            apply([f64::from(sg.x), f64::from(sg.y), 1.]),
        ])?;
        proj.inverse()?;
        Some(proj)
    }
    fn face_map(self, face: PerspectiveFace, start: Point, page_width: f32) -> Option<crate::Projective> {
        self.face_map_with_ratio(face, start, page_width, f64::from(self.squares[face.index()]))
    }
    pub fn face(self, face: PerspectiveFace, start: Point, page_width: f32) -> Option<crate::Projective> {
        self.face_enabled(face).then(|| self.face_map(face, start, page_width)).flatten()
    }
    pub fn has_square_mark(self, face: PerspectiveFace) -> bool {
        (self.squares[face.index()] - 1.).abs() > 1e-4
    }
    pub fn grid_corner(self) -> Option<Point> {
        self.grid.map(|g| self.place.map(g.corner))
    }
    pub fn grid_map(self, page_width: f32) -> Option<crate::Projective> {
        let g = self.grid?;
        self.face_map(g.face, self.place.map(g.corner), page_width)
    }
    fn grid_frame(self, page_width: f32, doc_per_px: f32) -> Option<GridFrame> {
        let g = self.grid?;
        let fisheye = self.active_fisheye().and_then(|fe| Some((self.place, self.place.inverse()?, fe)));
        GridFrame::new(self.grid_map(page_width)?, f64::from(g.size), f64::from(doc_per_px.max(1e-4)), fisheye)
    }
    pub fn grid_size_px(self, page_width: f32) -> Option<f32> {
        let g = self.grid?;
        let scale = grid_corner_scale(self.grid_map(page_width)?);
        let px = f64::from(g.size) * scale;
        (px.is_finite() && px > 0.).then_some(px as f32)
    }
    pub fn with_grid_size_px(mut self, px: f32, page_width: f32) -> Self {
        if !(px.is_finite() && px > 0.) { return self; }
        let Some(map) = self.grid_map(page_width) else { return self };
        let scale = grid_corner_scale(map);
        if let Some(g) = &mut self.grid && scale > 1e-6 {
            let next = (f64::from(px) / scale) as f32;
            if next.is_finite() && next > 0. { g.size = next; }
        }
        self
    }
    fn place_grid(mut self, face: PerspectiveFace, preferred: Option<Point>, px: Option<f32>, snap: bool, page: Point) -> Self {
        let Some(inv) = self.place.inverse() else { return self };
        let floor = face == PerspectiveFace::Floor && !self.is_isometric();
        let start = if floor { Point { x: page.x * 0.5, y: page.y * 0.875 } } else { Point { x: page.x * 0.25, y: page.y * 0.75 } };
        let candidates = [
            preferred,
            Some(start),
            Some(Point { x: page.x * 0.5, y: page.y * 0.875 }),
            Some(Point { x: page.x * 0.25, y: page.y * 0.75 }),
            Some(Point { x: page.x * 0.75, y: page.y * 0.75 }),
            Some(Point { x: page.x * 0.5, y: page.y * 0.25 }),
            Some(Point { x: page.x * 0.5, y: page.y * 0.5 }),
        ];
        let Some((corner_doc, map)) = candidates.into_iter().flatten().find_map(|pt| {
            self.face_map(face, pt, page.x).map(|map| (pt, map))
        }) else { return self };
        let px = px.unwrap_or_else(|| (page.x.min(page.y) / if floor { 6. } else { 12. }).round().max(1.));
        let scale = grid_corner_scale(map);
        let size = (f64::from(px) / scale) as f32;
        if scale > 1e-6 && size.is_finite() && size > 0. {
            self.grid = Some(PerspectiveGrid { face, corner: inv.map(corner_doc), size, snap });
        }
        self
    }
    pub fn with_grid_face(mut self, face: Option<PerspectiveFace>, page: Point) -> Self {
        let Some(face) = face else { self.grid = None; return self; };
        if self.grid.is_some_and(|g| g.face == face) { return self; }
        let (corner, px, snap) = (self.grid.map(|g| self.place.map(g.corner)), self.grid_size_px(page.x), self.grid.is_some_and(|g| g.snap));
        self.place_grid(face, corner, px, snap, page)
    }
    pub fn carry_grid(self, from: Self, page: Point) -> Self {
        match from.grid {
            Some(g) => self.carry_grid_as(from, g.face, page),
            None => self,
        }
    }
    fn carry_grid_as(mut self, from: Self, face: PerspectiveFace, page: Point) -> Self {
        let Some(g) = from.grid else { return self };
        self.grid = None;
        self.place_grid(face, Some(from.place.map(g.corner)), from.grid_size_px(page.x), g.snap, page)
    }
    pub fn move_grid_corner(mut self, target_doc: Point, page_width: f32, doc_per_px: f32) -> Self {
        let (Some(mut g), Some(inv_place), Some(frame)) = (self.grid, self.place.inverse(), self.grid_frame(page_width, doc_per_px)) else { return self };
        let (mut x, mut y) = (f64::from(target_doc.x), f64::from(target_doc.y));
        let sign = if frame.t_at([x, y]) < 0. { -1. } else { 1. };
        let both_drawn = |pt: [f64; 2]| {
            frame.to_flat(pt, sign).is_some_and(|[u, v]| {
                frame.line_drawn_at(0, u / frame.size, pt, sign) && frame.line_drawn_at(1, v / frame.size, pt, sign)
            })
        };
        if !both_drawn([x, y]) {
            let grad_sq = frame.inv[6] * frame.inv[6] + frame.inv[7] * frame.inv[7];
            if grad_sq <= 1e-24 { return self; }
            let (dx, dy) = (sign * frame.inv[6] / grad_sq, sign * frame.inv[7] / grad_sq);
            let mut lo = (crate::projective::MIN_WEIGHT_RATIO - frame.t_at([x, y]) * sign).max(0.);
            let mut hi = lo + 0.05;
            while !both_drawn([x + dx * hi, y + dy * hi]) {
                lo = hi;
                hi *= 2.;
                if hi > 1e6 { return self; }
            }
            for _ in 0..32 {
                let mid = (lo + hi) * 0.5;
                if both_drawn([x + dx * mid, y + dy * mid]) { hi = mid; } else { lo = mid; }
            }
            let step = hi + 1e-4;
            x += dx * step;
            y += dy * step;
        }
        let next_size = (frame.size * frame.t_at([x, y]).abs()) as f32;
        let next_doc = Point { x: x as f32, y: y as f32 };
        if !(next_size.is_finite() && next_size > 0. && (next_doc.x * next_doc.x + next_doc.y * next_doc.y).is_finite()) {
            return self;
        }
        g.corner = inv_place.map(next_doc);
        g.size = next_size;
        let cand = Self { grid: Some(g), ..self };
        if cand.grid_map(page_width).is_some() { self = cand; }
        self
    }
    fn mark_square_fit(mut self, start: Point, end: Point, page_width: f32, doc_per_px: f32) -> Option<(Self, [Point; 4])> {
        let (mut g, inv_place) = (self.grid?, self.place.inverse()?);
        let m0 = self.face_map_with_ratio(g.face, start, page_width, 1.)?;
        let (_, c1) = Self::fit_face_rect(m0, start, end, |e| (Point::default(), e))?;
        let (au, av) = (f64::from(c1.x).abs(), f64::from(c1.y).abs());
        if !(au > 1e-3 && av > 1e-3 && au.is_finite() && av.is_finite()) { return None; }
        let (ratio, size) = ((av / au) as f32, au as f32);
        if !(ratio.is_finite() && ratio > 0. && size.is_finite() && size > 0.) { return None; }
        self.squares[g.face.index()] = ratio;
        g.corner = inv_place.map(start);
        g.size = size;
        self.grid = Some(g);
        self.validate().ok()?;
        let frame = self.grid_frame(page_width, doc_per_px)?;
        let (su, sv) = (if c1.x < 0. { -1. } else { 1. }, if c1.y < 0. { -1. } else { 1. });
        let far = frame.map.map_f64([su * frame.size, sv * frame.size])?;
        if !frame.line_drawn_at(0, su, far, 1.) || !frame.line_drawn_at(1, sv, far, 1.) {
            return None;
        }
        let s = g.size;
        let (su, sv) = (su as f32, sv as f32);
        let corners = [Point::default(), Point { x: su * s, y: 0. }, Point { x: su * s, y: sv * s }, Point { x: 0., y: sv * s }];
        let mut quad = [Point::default(); 4];
        for (dst, pt) in quad.iter_mut().zip(corners) { *dst = frame.map.map(pt)?; }
        Some((self, quad))
    }
    pub fn mark_square_quad(self, start: Point, end: Point, page_width: f32, doc_per_px: f32) -> Option<[Point; 4]> {
        self.mark_square_fit(start, end, page_width, doc_per_px).map(|(_, quad)| quad)
    }
    pub fn mark_square(self, start: Point, end: Point, page_width: f32, doc_per_px: f32) -> Option<Self> {
        self.mark_square_fit(start, end, page_width, doc_per_px).map(|(p, _)| p)
    }
    pub fn reset_square(mut self, face: PerspectiveFace) -> Self {
        self.squares[face.index()] = 1.;
        self
    }
    pub fn grid_lines(self, bounds: Rect, page_width: f32, doc_per_px: f32) -> Vec<(usize, [Point; 2])> {
        let Some(frame) = self.grid_frame(page_width, doc_per_px) else { return Vec::new() };
        let bounds = self.active_fisheye().map_or(bounds, |fe| {
            let r = fe.focal().map_or(f64::from(fe.radius), |f| (f * (std::f64::consts::FRAC_PI_2 * f64::from(fe.bend)).min(std::f64::consts::FRAC_PI_2 - 0.05).tan()).min(f64::from(fe.radius) * 10.)) as f32;
            Rect::around([(-r, -r), (r, -r), (r, r), (-r, r)].map(|(dx, dy)| self.place.map(Point { x: fe.center.x + dx, y: fe.center.y + dy })))
        });
        let corners = bounds.corners().map(|p| [f64::from(p.x), f64::from(p.y)]);
        let mut out = Vec::new();
        for const_axis in 0..2 {
            let t_count = (frame.count_t_min(const_axis, bounds) - 1e-9).max(crate::projective::MIN_WEIGHT_RATIO);
            let poly = crate::projective::clip_convex(&corners, |pt| frame.t_at(pt) - t_count);
            if poly.len() < 3 { continue; }
            let flat: Vec<[f64; 2]> = poly.iter().filter_map(|&pt| frame.to_flat(pt, 1.)).collect();
            if flat.len() < 3 { continue; }
            let other = 1 - const_axis;
            let (lo, hi) = flat.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), p| (a.min(p[const_axis]), b.max(p[const_axis])));
            let k_lo = (lo / frame.size).ceil() as i64;
            let k_hi = (hi / frame.size).floor() as i64;
            if k_lo > k_hi || k_hi.saturating_sub(k_lo) > GRID_MAX_LINES_PER_AXIS { continue; }
            for k in k_lo..=k_hi {
                let c = (k as f64) * frame.size;
                let (mut a, mut b) = (f64::INFINITY, f64::NEG_INFINITY);
                for i in 0..flat.len() {
                    let (p, q) = (flat[i], flat[(i + 1) % flat.len()]);
                    let (dp, dq) = (p[const_axis] - c, q[const_axis] - c);
                    if dp.abs() <= 1e-9 { a = a.min(p[other]); b = b.max(p[other]); }
                    if (dp < 0. && dq > 0.) || (dp > 0. && dq < 0.) {
                        let v = p[other] + (q[other] - p[other]) * (-dp / (dq - dp));
                        a = a.min(v);
                        b = b.max(v);
                    }
                }
                if b - a <= 1e-6 { continue; }
                let mk = |o| if const_axis == 0 { [c, o] } else { [o, c] };
                let (Some(pa), Some(pb)) = (frame.map.map_f64(mk(a)), frame.map.map_f64(mk(b))) else { continue };
                let (p0, p1) = (Point { x: pa[0] as f32, y: pa[1] as f32 }, Point { x: pb[0] as f32, y: pb[1] as f32 });
                if p0.distance(p1) <= 1e-3 || !frame.bent_line_can_be_drawn(const_axis, k as f64, pa, pb) { continue; }
                let margin = |q: Point| {
                    let fl = self.unbend_clamped(q);
                    frame.line_margin_at(const_axis, k as f64, [f64::from(fl.x), f64::from(fl.y)], 1.)
                };
                let mut shared = None;
                for [mut s0, mut s1] in self.bend_piece(p0, p1, None, doc_per_px) {
                    let (m0, m1) = (shared.unwrap_or_else(|| margin(s0)), margin(s1));
                    shared = Some(m1);
                    if m0 < -1e-9 && m1 < -1e-9 { continue; }
                    if m0 < -1e-9 || m1 < -1e-9 {
                        let frac = (-m0 / (m1 - m0)).clamp(0., 1.) as f32;
                        let cut = Point { x: s0.x + (s1.x - s0.x) * frac, y: s0.y + (s1.y - s0.y) * frac };
                        if m0 < -1e-9 { s0 = cut; } else { s1 = cut; }
                    }
                    if s0.distance(s1) > 1e-3 { out.push((other, [s0, s1])); }
                }
            }
        }
        out
    }
    pub fn fit_face_rect(
        map: crate::Projective,
        start: Point,
        end: Point,
        constrain: impl Fn(Point) -> (Point, Point),
    ) -> Option<(Point, Point)> {
        let ratio = 2. * crate::projective::MIN_WEIGHT_RATIO;
        let inv = map.inverse()?;
        let sw = inv.homogeneous_f64([f64::from(start.x), f64::from(start.y)])[2];
        if !(sw > 0. && sw.is_finite()) { return None; }
        let ew = inv.homogeneous_f64([f64::from(end.x), f64::from(end.y)])[2];
        let end_doc = if ew < ratio * sw {
            let t = ((sw - ratio * sw) / (sw - ew)).clamp(0., 1.);
            [
                f64::from(start.x) + (f64::from(end.x) - f64::from(start.x)) * t,
                f64::from(start.y) + (f64::from(end.y) - f64::from(start.y)) * t,
            ]
        } else {
            [f64::from(end.x), f64::from(end.y)]
        };
        let [fx, fy] = inv.map_f64(end_doc)?;
        let (mut c0, mut c1) = constrain(Point { x: fx as f32, y: fy as f32 });
        let m = map.wide();
        if !(m[8] > 0. && m[8].is_finite()) { return None; }
        let (g, h) = (m[6] / m[8], m[7] / m[8]);
        let (mut a_min, mut a_max) = (f64::INFINITY, f64::NEG_INFINITY);
        for (x, y) in [(c0.x, c0.y), (c1.x, c0.y), (c1.x, c1.y), (c0.x, c1.y)] {
            let a = g * f64::from(x) + h * f64::from(y);
            a_min = a_min.min(a);
            a_max = a_max.max(a);
        }
        let denom = ratio * a_max - a_min;
        if denom > 0. {
            let t = ((1. - ratio) / denom).min(1.);
            if t < 1. {
                let t = t as f32;
                c0 = Point { x: c0.x * t, y: c0.y * t };
                c1 = Point { x: c1.x * t, y: c1.y * t };
            }
        }
        let rect = Rect {
            min: Point { x: c0.x.min(c1.x), y: c0.y.min(c1.y) },
            max: Point { x: c0.x.max(c1.x), y: c0.y.max(c1.y) },
        };
        (rect.is_empty() || map.covers(rect)).then_some((c0, c1))
    }
    pub fn face_for_drag(
        self,
        start: Point,
        end: Point,
        page_width: f32,
        square: bool,
        last: Option<PerspectiveFace>,
    ) -> Option<PerspectiveFace> {
        if !self.has_face() { return None; }
        if square {
            let mut best: Option<(bool, f32, PerspectiveFace)> = None;
            for face in PerspectiveFace::ALL {
                if !self.face_enabled(face) { continue; }
                let Some(map) = self.face(face, start, page_width) else { continue };
                let Some(inv) = map.inverse() else { continue };
                let behind = inv.map(end).is_none();
                let Some((_, c1)) = Self::fit_face_rect(map, start, end, |e| {
                    (Point::default(), crate::FigureShape::Rectangle.constrained_end(Point::default(), e))
                }) else { continue };
                let Some(corner) = map.map(c1) else { continue };
                let dist = corner.distance(end);
                if best.is_none_or(|(b_behind, b_dist, _)| (behind, dist) < (b_behind, b_dist)) {
                    best = Some((behind, dist, face));
                }
            }
            return best.map(|(_, _, face)| face);
        }
        let drag = unit(sub(end, start))?;
        let mut raw = Vec::with_capacity(6);
        for (slot, target) in self.targets().into_iter().enumerate() {
            if self.off.contains(slot) { continue; }
            if let Some(d) = Self::target_direction(target, start) {
                raw.push((d.y.atan2(d.x), slot, true));
                raw.push(((-d.y).atan2(-d.x), slot, false));
            }
        }
        raw.sort_by(|a, b| a.0.total_cmp(&b.0));
        let angle_diff = |a: f32, b: f32| {
            let mut d = (a - b).rem_euclid(2. * PI);
            if d > PI { d -= 2. * PI; }
            d.abs()
        };
        let mut rays: Vec<(f32, usize, bool)> = Vec::with_capacity(raw.len());
        for ray in raw {
            if let Some(prev) = rays.last_mut() && angle_diff(prev.0, ray.0) < 1e-3 {
                if ray.2 && !prev.2 { *prev = ray; }
            } else {
                rays.push(ray);
            }
        }
        if rays.len() >= 2 && angle_diff(rays[0].0, rays.last().unwrap().0) < 1e-3 {
            let tail = rays.pop().unwrap();
            if tail.2 && !rays[0].2 { rays[0] = tail; }
        }
        if rays.len() < 2 { return None; }
        let drag_angle = drag.y.atan2(drag.x);
        if rays.iter().any(|r| angle_diff(r.0, drag_angle) < 0.015)
            && let Some(prev) = last
            && self.face_enabled(prev)
            && self.face(prev, start, page_width).is_some()
        {
            return Some(prev);
        }
        let hi = rays.partition_point(|r| r.0 <= drag_angle) % rays.len();
        let lo = (hi + rays.len() - 1) % rays.len();
        let face = PerspectiveFace::from_slots(rays[lo].1, rays[hi].1)?;
        self.face(face, start, page_width).map(|_| face)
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
        nearest_direction(m, among.iter().copied().filter_map(|i| self.target(i).map(|t| (i, Self::target_direction(t, from))))).map(|(i, _)| i)
    }
    pub fn horizon_line(self, bounds: Rect) -> Option<[Point; 2]> {
        (!self.is_isometric()).then(|| clip_ray(self.origin(), self.horizon_axis()?, bounds)).flatten()
    }
    pub fn fan_lines(self, slot: usize, bounds: Rect, count: u8, doc_per_px: f32) -> Vec<[Point; 2]> {
        if count == 0 { return Vec::new(); }
        let Some(target) = self.target(slot) else { return Vec::new() };
        let (corners, mid) = (bounds.corners(), Point { x: (bounds.min.x + bounds.max.x) * 0.5, y: (bounds.min.y + bounds.max.y) * 0.5 });
        let mut out = Vec::new();
        if let Some(fe) = self.active_fisheye() {
            let Some(inv) = self.place.inverse() else { return out };
            let (r, f) = (f64::from(fe.radius), fe.focal().unwrap_or(1e4 * f64::from(fe.radius)));
            let [cx, cy] = [f64::from(fe.center.x), f64::from(fe.center.y)];
            let d = match target {
                PerspectiveTarget::Parallel(dir) => { let Some(dg) = unit(linear(inv, dir)) else { return out }; [f64::from(dg.x), f64::from(dg.y), 0.] }
                PerspectiveTarget::Point(pt) => {
                    let [px, py] = affine_f64(inv, [f64::from(pt.x), f64::from(pt.y)], true);
                    let l = (px - cx).hypot(py - cy).hypot(f);
                    [(px - cx) / l, (py - cy) / l, f / l]
                }
            };
            let h = d[0].hypot(d[1]);
            let t = if h > 1e-9 { [-d[1] / h, d[0] / h, 0.] } else { [0., 1., 0.] };
            let s = [-d[2] * t[1], d[2] * t[0], d[0] * t[1] - d[1] * t[0]];
            let phi_max = ((r / f).sin() / s[2].abs()).min(1.).asin();
            let step = 2. * phi_max / f64::from(count);
            if step <= 1e-9 { return out; }
            let phi_0 = if !self.is_isometric() && slot < 2 {
                let (ht, hs) = (f * t[1], f * s[1] + cy * s[2]);
                if ht < 0. { (-hs).atan2(-ht) } else { hs.atan2(ht) }
            } else { 0. };
            for k in (((-phi_max - phi_0) / step - 1e-9).ceil() as i32)..=(((phi_max - phi_0) / step + 1e-9).floor() as i32) {
                let phi = phi_0 + f64::from(k) * step;
                if phi <= -phi_max + 1e-7 || phi > phi_max + 1e-7 || (phi_max < std::f64::consts::FRAC_PI_2 - 1e-7 && phi >= phi_max - 1e-7) { continue; }
                let (sp, cp) = phi.sin_cos();
                let [nx, ny, nz] = [cp * t[0] + sp * s[0], cp * t[1] + sp * s[1], sp * s[2]];
                let n2 = nx * nx + ny * ny;
                if n2 <= 1e-12 { continue; }
                let (a, b) = (affine_f64(self.place, [cx - f * nz * nx / n2, cy - f * nz * ny / n2], true), affine_f64(self.place, [-ny, nx], false));
                out.extend(self.bend_piece(Point { x: a[0] as f32, y: a[1] as f32 }, Point { x: b[0] as f32, y: b[1] as f32 }, Some(bounds), doc_per_px));
            }
            return out;
        }
        match target {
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
        let mut next = match kind {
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
                let eye = Some(was.and_then(|g| g.camera_d().or(g.eye)).unwrap_or_else(|| Self::default_eye(place, w)));
                Self { eye, ..Self::new(place, PerspectivePoints::One { depth }) }
            }
            PerspectivePreset::TwoPoint => {
                let place = was.map_or(Affine::translation(mid), |g| g.place);
                let (sx, side) = (scale_x(place), Self::default_eye(place, w));
                let gw = side / 1.5;
                let (left, right) = match was.map(|g| g.points) {
                    Some(PerspectivePoints::Two { left, right } | PerspectivePoints::Three { left, right, .. }) => match (left, right) {
                        (Some(l), Some(r)) => (Some(l), Some(r)),
                        (Some(l), None) => (Some(l), Some(side.max(l + 0.1 * gw))),
                        (None, Some(r)) => (Some((-side).min(r - 0.1 * gw)), Some(r)),
                        (None, None) => (Some(-side), Some(side)),
                    },
                    Some(PerspectivePoints::One { depth }) => {
                        let kept = (depth.abs() * sx > 1.).then_some(depth);
                        (if kept.is_some_and(|k| k < 0.) { kept } else { Some(-side) }, if kept.is_some_and(|k| k > 0.) { kept } else { Some(side) })
                    }
                    _ => (Some(-side), Some(side)),
                };
                Self::new(place, PerspectivePoints::Two { left, right })
            }
            PerspectivePreset::ThreePoint => {
                let (u, v, hy) = tilted(was);
                let lift = if was.is_some_and(|g| !g.is_isometric()) && hy > 0.12 * h { 0.36 * h } else { -0.36 * h };
                let f = (1.05 * w).max(0.8 * h);
                let side = f.hypot(lift);
                let origin = add(mid, v, lift);
                Self::new(
                    Affine([u.x, u.y, v.x, v.y, origin.x, origin.y]),
                    PerspectivePoints::Three { left: Some(-side), right: Some(side), upright: Some(Point { x: 0., y: -(f * f / lift + lift) }) },
                )
            }
            PerspectivePreset::Isometric => {
                let (u, v, hy) = tilted(was);
                let origin = add(mid, v, hy);
                Self::new(Affine([u.x, u.y, v.x, v.y, origin.x, origin.y]), PerspectivePoints::Isometric)
            }
        };
        if let Some(prev) = was { next = next.carry_grid(prev, page_size).carry_extras(prev, false).carry_fisheye(prev); }
        next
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
        if !self.can_move_slot(slot) { return self; }
        let Some(inv) = self.place.inverse() else { return self };
        let (a, b) = (inv.map(press), inv.map(current));
        let (du, dv) = (b.x - a.x, b.y - a.y);
        let (sx, sy) = (self.place.0[0].hypot(self.place.0[1]).max(1e-6), self.place.0[2].hypot(self.place.0[3]).max(1e-6));
        let (gw, gh) = (page.x.max(1.) / sx, page.x.max(1.) / sy);
        if (3..MAX_PERSPECTIVE_SLOTS).contains(&slot) && let Some(pt) = self.extra[slot - 3] {
            let moved_doc = self.snap_extra_point(add(self.place.map(pt), sub(current, press), 1.), catch_doc);
            self.extra[slot - 3] = Some(Self::limit_upright(inv.map(moved_doc), gw, gh));
            return self;
        }
        let settle = |v: f32, to: f32| if (v - to).abs() < catch_doc / sx { to } else { v };
        match (&mut self.points, slot) {
            (PerspectivePoints::One { depth }, 0) => {
                let mid_x = inv.map(Point { x: page.x * 0.5, y: page.y * 0.5 }).x;
                if let Some(next) = Self::limit_side(settle(*depth + du, mid_x), None, false, gw) { *depth = next; }
                self = self.transformed(Affine::translation(Point { x: self.place.0[2] * dv, y: self.place.0[3] * dv }));
                if let Some(fe) = &mut self.fisheye { fe.center.y -= dv; }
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
        let mut next = self.transformed(Affine::translation(Point { x: self.place.0[0] * du + self.place.0[2] * dv, y: self.place.0[1] * du + self.place.0[3] * dv }));
        if let Some(fe) = &mut next.fisheye { fe.center.x -= du; fe.center.y -= dv; }
        next
    }
    pub fn set_edge(mut self, dir: usize, start: Point, end: Point, chosen: Option<usize>, page_width: f32, doc_per_px: f32) -> Self {
        if !self.can_move_slot(dir) { return self; }
        let Some(inv) = self.place.inverse() else { return self };
        let (a, b) = (inv.map(start), inv.map(end));
        let Some(m) = unit(sub(b, a)) else { return self };
        let (scale_x, scale_y) = (self.place.0[0].hypot(self.place.0[1]).max(1e-6), self.place.0[2].hypot(self.place.0[3]).max(1e-6));
        let (gw, gh) = (page_width.max(1.) / scale_x, page_width.max(1.) / scale_y);
        if dir < 2 {
            if m.y.abs() < 0.022 {
                let last_d = self.camera_d().or(self.eye);
                if chosen == Some(dir) && let PerspectivePoints::Two { left, right } | PerspectivePoints::Three { left, right, .. } = &mut self.points {
                    if dir == 0 && right.is_some() { *left = None; self.eye = Some(last_d.unwrap_or_else(|| Self::default_eye(self.place, page_width))); self.pack_lines(); }
                    else if dir == 1 && left.is_some() { *right = None; self.eye = Some(last_d.unwrap_or_else(|| Self::default_eye(self.place, page_width))); self.pack_lines(); }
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
                    if !self.points.needs_eye() { self.eye = None; }
                }
                _ => {}
            }
        } else if dir == 2 && let PerspectivePoints::Three { upright, .. } = &mut self.points {
            if a.x.abs() * scale_x < 8. * doc_per_px { return self; }
            let lean = if m.y.abs() < 1e-9 { f32::INFINITY } else { m.x / m.y };
            if lean.abs() < 0.012 {
                *upright = None;
                self.pack_lines();
                return self;
            }
            let y = a.y - a.x * m.y / m.x;
            if y.is_finite() { *upright = Some(Self::limit_upright(Point { x: 0., y }, gw, gh)); }
        }
        self
    }
    pub fn validate(self) -> Result<(), DocumentError> {
        let finite_pt = |p: Point| (p.x * p.x + p.y * p.y).is_finite();
        if self.place.inverse().is_none() || self.off.0 > 63 || self.locked.0 > 63 || !finite_pt(self.origin()) {
            return Err(DocumentError::InvalidRuler("Invalid perspective guide"));
        }
        if let Some(eye) = self.eye && (!(eye.is_finite() && eye > 0.) || !self.points.needs_eye()) {
            return Err(DocumentError::InvalidRuler("Invalid perspective eye distance"));
        }
        if !self.squares.iter().all(|s| s.is_finite() && *s > 0.) {
            return Err(DocumentError::InvalidRuler("Invalid perspective square ratio"));
        }
        if let Some(grid) = self.grid && (!finite_pt(grid.corner) || !(grid.size.is_finite() && grid.size > 0.)) {
            return Err(DocumentError::InvalidRuler("Invalid perspective grid"));
        }
        if let Some(fe) = self.fisheye && (!finite_pt(fe.center) || !(fe.radius.is_finite() && fe.radius > 0.) || !(fe.bend.is_finite() && (0. ..=1.).contains(&fe.bend))) {
            return Err(DocumentError::InvalidRuler("Invalid perspective fisheye"));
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
        for slot in 0..MAX_PERSPECTIVE_SLOTS {
            if slot >= 3 && let Some(pt) = self.extra[slot - 3] && (!finite_pt(pt) || !finite_pt(self.place.map(pt))) {
                return Err(DocumentError::InvalidRuler("Invalid ruler coordinates"));
            }
            if (slot >= 3 && self.extra[slot - 3].is_none() && self.off.contains(slot))
                || (self.locked.contains(slot) && !self.has_point(slot))
            {
                return Err(DocumentError::InvalidRuler("Invalid perspective guide"));
            }
        }
        if self.lines.into_iter().flatten().any(|l| !self.has_point(usize::from(l.slot)) || !finite_pt(l.through) || !finite_pt(self.place.map(l.through))) {
            return Err(DocumentError::InvalidRuler("Invalid perspective line"));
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

fn affine_norm(affine: Affine) -> f64 {
    let [a, b, c, d, _, _] = affine.0.map(f64::from);
    let (p, q, r) = (a * a + b * b, c * c + d * d, a * c + b * d);
    (0.5 * (p + q + (p - q).hypot(2. * r))).sqrt()
}

fn affine_f64(a: Affine, p: [f64; 2], translate: bool) -> [f64; 2] {
    let t = if translate { [f64::from(a.0[4]), f64::from(a.0[5])] } else { [0., 0.] };
    [f64::from(a.0[0]) * p[0] + f64::from(a.0[2]) * p[1] + t[0], f64::from(a.0[1]) * p[0] + f64::from(a.0[3]) * p[1] + t[1]]
}

impl PerspectiveFisheye {
    fn focal(self) -> Option<f64> {
        (self.bend > 1e-5).then(|| 2. * f64::from(self.radius) / (std::f64::consts::PI * f64::from(self.bend)))
    }
    fn warp_g(self, g: [f64; 2], inverse: bool, clamp: bool) -> Option<[f64; 2]> {
        let (dx, dy, rad) = (g[0] - f64::from(self.center.x), g[1] - f64::from(self.center.y), f64::from(self.radius));
        let r = dx.hypot(dy);
        if inverse && !clamp && r >= rad { return None; }
        let s = match self.focal() {
            Some(f) if r >= 1e-7 => if inverse { f * (r / f).min(std::f64::consts::FRAC_PI_2 - 1e-4).tan() / r } else { f * (r / f).atan() / r },
            _ => 1.,
        };
        Some([f64::from(self.center.x) + dx * s, f64::from(self.center.y) + dy * s])
    }
}

fn curve_tangent(curve: GuideCurve, t: f64) -> Option<Point> {
    let lim = curve.limit().unwrap_or(f64::INFINITY);
    let (a, b) = (curve.at_f64((t - 1e-4).max(-lim)), curve.at_f64((t + 1e-4).min(lim)));
    unit(Point { x: (b[0] - a[0]) as f32, y: (b[1] - a[1]) as f32 })
}

fn fisheye_curve_from_bent(place: Affine, fe: PerspectiveFisheye, bent_doc: Point, bent_dir_doc: Point) -> Option<GuideCurve> {
    let (inv, f) = (place.inverse()?, fe.focal()?);
    let (gb, vb) = (affine_f64(inv, [f64::from(bent_doc.x), f64::from(bent_doc.y)], true), affine_f64(inv, [f64::from(bent_dir_doc.x), f64::from(bent_dir_doc.y)], false));
    let (ux, uy) = (gb[0] - f64::from(fe.center.x), gb[1] - f64::from(fe.center.y));
    let r = ux.hypot(uy).min(f64::from(fe.radius) * (1. - 1e-4));
    let (gf, df) = if r < 1e-7 { ([ux, uy], vb) } else {
        let (st, ct) = (r / f).min(std::f64::consts::FRAC_PI_2 - 1e-4).sin_cos();
        let (h, rad) = (f * st / (ct * r), (ux * vb[0] + uy * vb[1]) / (r * r));
        let k = 1. / (ct * ct) - h;
        ([ux * h, uy * h], [h * vb[0] + k * rad * ux, h * vb[1] + k * rad * uy])
    };
    GuideCurve::fisheye(place, fe.center, fe.radius, fe.bend, Point { x: gf[0] as f32, y: gf[1] as f32 }, Point { x: df[0] as f32, y: df[1] as f32 })
}

fn orthogonal_axes(u: Point, v: Point) -> (Point, Point) {
    let (lu, lv) = (u.x.hypot(u.y), v.x.hypot(v.y));
    if lu > 0. && lv > 0. && dot(u, v).abs() <= 1e-5 * lu * lv { return (u, v); }
    let (ux, uy, vx, vy) = (f64::from(u.x), f64::from(u.y), f64::from(v.x), f64::from(v.y));
    let (s00, s01, s11) = (ux * ux + vx * vx, ux * uy + vx * vy, uy * uy + vy * vy);
    let (tr, diff) = (0.5 * (s00 + s11), 0.5 * (s00 - s11));
    let rad = diff.hypot(s01);
    let ((rx, ry), (sin, cos)) = (((tr + rad).max(0.).sqrt(), (tr - rad).max(0.).sqrt()), (0.5 * s01.atan2(diff)).sin_cos());
    let flip = if ux * vy - uy * vx < 0. { -1. } else { 1. };
    (Point { x: (rx * cos) as f32, y: (rx * sin) as f32 }, Point { x: (-ry * sin * flip) as f32, y: (ry * cos * flip) as f32 })
}

impl GuideCurve {
    pub fn fisheye(place: Affine, center: Point, radius: f32, bend: f32, closest: Point, dir: Point) -> Option<Self> {
        if !(radius.is_finite() && radius > 0. && bend.is_finite() && bend > 0. && bend <= 1.) { return None; }
        let (dx, dy) = (f64::from(dir.x), f64::from(dir.y));
        let d_len = dx.hypot(dy);
        if !(d_len.is_finite() && d_len >= 1e-6) { return None; }
        let d = [dx / d_len, dy / d_len];
        let (cx, cy) = (f64::from(closest.x), f64::from(closest.y));
        let proj = cx * d[0] + cy * d[1];
        let (cx, cy) = (cx - d[0] * proj, cy - d[1] * proj);
        let f = 2. * f64::from(radius) / (std::f64::consts::PI * f64::from(bend));
        let h = cx.hypot(cy).hypot(f);
        if !(h.is_finite() && h > 0.) { return None; }
        let c = [cx / h, cy / h, f / h];
        let cos_rim = (std::f64::consts::FRAC_PI_2 * f64::from(bend)).cos().max(0.);
        if c[2] <= cos_rim { return None; }
        let limit = (cos_rim / c[2]).clamp(0., 1.).acos();
        (limit.is_finite() && limit > 1e-9).then_some(Self::Fisheye { place, center, f, c, d, limit })
    }
    pub fn translated(self, delta: Point) -> Self {
        match self {
            Self::Ellipse { center, axis_a, axis_b } => Self::Ellipse { center: add(center, delta, 1.), axis_a, axis_b },
            Self::Fisheye { mut place, center, f, c, d, limit } => {
                place.0[4] += delta.x; place.0[5] += delta.y;
                Self::Fisheye { place, center, f, c, d, limit }
            }
        }
    }
    pub fn limit(self) -> Option<f64> { match self { Self::Ellipse { .. } => None, Self::Fisheye { limit, .. } => Some(limit) } }
    fn at_f64(self, progress: f64) -> [f64; 2] {
        match self {
            Self::Ellipse { center, axis_a, axis_b } => {
                let (sin, cos) = progress.sin_cos();
                [f64::from(center.x) + f64::from(axis_a.x) * cos + f64::from(axis_b.x) * sin,
                 f64::from(center.y) + f64::from(axis_a.y) * cos + f64::from(axis_b.y) * sin]
            }
            Self::Fisheye { place, center, f, c, d, limit } => {
                let (sin, cos) = progress.clamp(-limit, limit).sin_cos();
                let (px, py, pz) = (c[0] * cos + d[0] * sin, c[1] * cos + d[1] * sin, c[2] * cos);
                let rho = px.hypot(py);
                let scale = if rho < 1e-7 { f * (1. + rho * rho / 6.) } else { f * rho.atan2(pz) / rho };
                let (gx, gy) = (f64::from(center.x) + px * scale, f64::from(center.y) + py * scale);
                let [a, b, c0, d0, tx, ty] = place.0.map(f64::from);
                [a * gx + c0 * gy + tx, b * gx + d0 * gy + ty]
            }
        }
    }
    pub fn at(self, progress: f64) -> Point { let [x, y] = self.at_f64(progress); Point { x: x as f32, y: y as f32 } }
    pub fn second_deriv_bound(self) -> f64 {
        match self {
            Self::Ellipse { axis_a, axis_b, .. } => f64::from(axis_a.x).hypot(f64::from(axis_a.y)).max(f64::from(axis_b.x).hypot(f64::from(axis_b.y))),
            Self::Fisheye { place, f, c, .. } => f * std::f64::consts::FRAC_PI_2.min(2. * c[0].hypot(c[1])) * affine_norm(place),
        }
    }
    pub fn steps(self, from: f64, to: f64, tolerance_doc: f64) -> usize {
        let span = (to - from).abs();
        if !(span > 0. && span.is_finite()) { return 0; }
        ((span * (self.second_deriv_bound() / (8. * tolerance_doc.max(1e-6))).sqrt()).ceil() as usize).clamp(1, 65_536)
    }
    pub fn between(self, from: f64, to: f64, tolerance_doc: f64) -> impl Iterator<Item = (f32, Point)> {
        let n = self.steps(from, to, tolerance_doc);
        (1..n).map(move |i| { let u = i as f64 / n as f64; (u as f32, self.at(from + (to - from) * u)) })
    }
    pub fn sample_segments(self, from: f64, to: f64, doc_per_px: f32) -> Vec<[Point; 2]> {
        if (to - from).abs() <= 1e-7 { return Vec::new(); }
        let n = self.steps(from, to, GUIDE_LINE_TOLERANCE_PX * f64::from(doc_per_px.max(1e-4)));
        let mut pts = Vec::with_capacity(n + 1);
        for i in 0..=n { pts.push(self.at(from + (to - from) * (i as f64 / n as f64))); }
        pts.windows(2).map(|w| [w[0], w[1]]).collect()
    }
    pub fn sample_segments_clipped(self, from: f64, to: f64, bounds: Rect, doc_per_px: f32) -> Vec<[Point; 2]> {
        if (to - from).abs() <= 1e-7 { return Vec::new(); }
        if let Self::Ellipse { center, axis_a, axis_b } = self {
            let rx = axis_a.x.abs() + axis_b.x.abs();
            let ry = axis_a.y.abs() + axis_b.y.abs();
            if center.x + rx < bounds.min.x || center.x - rx > bounds.max.x
                || center.y + ry < bounds.min.y || center.y - ry > bounds.max.y
            {
                return Vec::new();
            }
        }
        let n = self.steps(from, to, GUIDE_LINE_TOLERANCE_PX * f64::from(doc_per_px.max(1e-4))).min(4096);
        let mut out = Vec::new();
        let mut prev = self.at(from);
        for i in 1..=n {
            let next = self.at(from + (to - from) * (i as f64 / n as f64));
            if let Some(seg) = clip_segment([prev, next], bounds) { out.push(seg); }
            prev = next;
        }
        out
    }
    pub fn follow(self, last: Option<f64>, point: Point) -> f64 {
        const PHI: f64 = 0.618_033_988_749_894_9;
        let ((px, py), limit) = ((f64::from(point.x), f64::from(point.y)), self.limit());
        let clamp = |t: f64| limit.map_or(t, |l| t.clamp(-l, l));
        let dist2 = |t: f64| { let [x, y] = self.at_f64(t); (x - px) * (x - px) + (y - py) * (y - py) };
        let narrow = |lo: f64, hi: f64, start_t: f64, start_d: f64| {
            let (mut a, mut b) = if lo <= hi { (lo, hi) } else { (hi, lo) };
            let (mut c, mut d) = (b - PHI * (b - a), a + PHI * (b - a));
            let (mut fc, mut fd) = (dist2(c), dist2(d));
            for _ in 0..60 {
                if b - a <= 1e-12 * a.abs().max(b.abs()).max(1.) { break; }
                if fc < fd { (b, d, fd) = (d, c, fc); c = b - PHI * (b - a); fc = dist2(c); }
                else { (a, c, fc) = (c, d, fd); d = a + PHI * (b - a); fd = dist2(d); }
            }
            let (mut best_t, mut best_d, tol) = (start_t, start_d, 1e-12 * start_d.max(1.));
            for t in [a, 0.5 * (a + b), b] { let dt = dist2(t); if dt + tol < best_d { (best_t, best_d) = (t, dt); } }
            best_t
        };
        let t0 = match last {
            Some(prev) => clamp(prev),
            None => match limit {
                None => (0..64).map(|i| f64::from(i) * (std::f64::consts::TAU / 64.)).min_by(|a, b| dist2(*a).total_cmp(&dist2(*b))).unwrap_or(0.),
                Some(l) => (0..=64).map(|i| -l + 2. * l * (f64::from(i) / 64.)).min_by(|a, b| dist2(*a).total_cmp(&dist2(*b))).unwrap_or(0.),
            },
        };
        let (d0, probe) = (dist2(t0), limit.map_or(1e-4, |l| (l * 0.25).min(1e-4)));
        if probe <= 0. || !probe.is_finite() { return t0; }
        let (tm, tp) = (clamp(t0 - probe), clamp(t0 + probe));
        let ((dm, dp), flat) = ((dist2(tm), dist2(tp)), 1e-12 * d0.max(1.));
        let dir = match (dm + flat < d0, dp + flat < d0) {
            (true, true) => if dp <= dm { 1. } else { -1. },
            (false, true) => 1.,
            (true, false) => -1.,
            (false, false) => return narrow(tm, tp, t0, d0),
        };
        let (mut prev_t, mut curr_t, mut curr_d) = if dir > 0. { (t0, tp, dp) } else { (t0, tm, dm) };
        let (mut step, max_step) = (probe, limit.map_or(0.05, |l| (l * 0.05).max(probe)));
        for _ in 0..512 {
            step = (step * 2.).min(max_step);
            let next_t = clamp(curr_t + dir * step);
            if next_t == curr_t { return narrow(prev_t, curr_t, curr_t, curr_d); }
            let next_d = dist2(next_t);
            if next_d >= curr_d { return narrow(prev_t, next_t, curr_t, curr_d); }
            (prev_t, curr_t, curr_d) = (curr_t, next_t, next_d);
        }
        curr_t
    }
}

struct EllipseWall {
    center: Point,
    axis_a: Point,
    axis_b: Point,
    a2: f64,
    b2: f64,
    s: f64,
    ct: f64,
    st: f64,
    hub: Point,
}

impl EllipseWall {
    fn new(center: Point, axis_a: Point, axis_b: Point, wall_center: Option<Point>) -> Option<Self> {
        let a2 = f64::from(axis_a.x).powi(2) + f64::from(axis_a.y).powi(2);
        let b2 = f64::from(axis_b.x).powi(2) + f64::from(axis_b.y).powi(2);
        if !(a2.is_finite() && b2.is_finite() && a2 > 1e-12 && b2 > 1e-12) { return None; }
        let (s, ct, st, hub) = if let Some(wc) = wall_center {
            let (dx, dy) = (f64::from(wc.x - center.x), f64::from(wc.y - center.y));
            let p = (dx * f64::from(axis_a.x) + dy * f64::from(axis_a.y)) / a2;
            let q = (dx * f64::from(axis_b.x) + dy * f64::from(axis_b.y)) / b2;
            let s = p.hypot(q);
            if !s.is_finite() || s >= 1.0 - 1e-6 { return None; }
            if s > 1e-6 { (s, p / s, q / s, wc) } else { (0.0, 1.0, 0.0, center) }
        } else {
            (0.0, 1.0, 0.0, center)
        };
        Some(Self { center, axis_a, axis_b, a2, b2, s, ct, st, hub })
    }

    fn radius(&self, point: Point) -> Option<f64> {
        let (dx, dy) = (f64::from(point.x - self.center.x), f64::from(point.y - self.center.y));
        let x = (dx * f64::from(self.axis_a.x) + dy * f64::from(self.axis_a.y)) / self.a2;
        let y = (dx * f64::from(self.axis_b.x) + dy * f64::from(self.axis_b.y)) / self.b2;
        if self.s == 0.0 {
            let r = x.hypot(y);
            return r.is_finite().then_some(r);
        }
        let xp = self.ct * x + self.st * y;
        let yp = -self.st * x + self.ct * y;
        let denom = 1.0 - self.s * xp;
        if denom <= 1e-9 { return None; }
        let u = (xp - self.s) / denom;
        let v = (1.0 - self.s * self.s).sqrt() * yp / denom;
        let r = u.hypot(v);
        (r.is_finite() && r * self.s < ELLIPSE_RING_HORIZON_CUTOFF).then_some(r)
    }

    fn curve(&self, r: f64) -> Option<GuideCurve> {
        if !(r > 0.0 && r.is_finite() && r * self.s < ELLIPSE_RING_HORIZON_CUTOFF) { return None; }
        if self.s == 0.0 {
            let f = r as f32;
            return Some(GuideCurve::Ellipse {
                center: self.center,
                axis_a: Point { x: self.axis_a.x * f, y: self.axis_a.y * f },
                axis_b: Point { x: self.axis_b.x * f, y: self.axis_b.y * f },
            });
        }
        let rs = r * self.s;
        let k = 1.0 - rs * rs;
        let one_s2 = 1.0 - self.s * self.s;
        let xc = self.s * (1.0 - r * r) / k;
        let rx = r * one_s2 / k;
        let ry = r * (one_s2 / k).sqrt();
        let (ax, ay, bx, by) = (f64::from(self.axis_a.x), f64::from(self.axis_a.y), f64::from(self.axis_b.x), f64::from(self.axis_b.y));
        let (ux, uy) = (self.ct * ax + self.st * bx, self.ct * ay + self.st * by);
        let (vx, vy) = (-self.st * ax + self.ct * bx, -self.st * ay + self.ct * by);
        let center_r = Point {
            x: self.center.x + (xc * ux) as f32,
            y: self.center.y + (xc * uy) as f32,
        };
        let (axis_a, axis_b) = orthogonal_axes(
            Point { x: (rx * ux) as f32, y: (rx * uy) as f32 },
            Point { x: (ry * vx) as f32, y: (ry * vy) as f32 },
        );
        if !(center_r.x.is_finite() && center_r.y.is_finite()
            && axis_a.x.hypot(axis_a.y) > 1e-6 && axis_b.x.hypot(axis_b.y) > 1e-6)
        {
            return None;
        }
        Some(GuideCurve::Ellipse { center: center_r, axis_a, axis_b })
    }

    fn wall_point(&self, u: f64, v: f64) -> Option<Point> {
        let denom = 1.0 + self.s * u;
        if denom <= 1e-9 { return None; }
        let xp = (u + self.s) / denom;
        let yp = (1.0 - self.s * self.s).sqrt() * v / denom;
        let x = self.ct * xp - self.st * yp;
        let y = self.st * xp + self.ct * yp;
        let pt = Point {
            x: self.center.x + (x * f64::from(self.axis_a.x) + y * f64::from(self.axis_b.x)) as f32,
            y: self.center.y + (x * f64::from(self.axis_a.y) + y * f64::from(self.axis_b.y)) as f32,
        };
        (pt.x.is_finite() && pt.y.is_finite()).then_some(pt)
    }

    fn ring_gap(&self, r1: f64, r2: f64) -> f32 {
        [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)]
            .into_iter()
            .filter_map(|(du, dv)| Some(self.wall_point(du * r1, dv * r1)?.distance(self.wall_point(du * r2, dv * r2)?)))
            .fold(f32::INFINITY, f32::min)
    }
}

fn repeat_stride(base_gap: f32, min_gap: f32) -> i32 {
    let mut stride = 1i32;
    while base_gap * (stride as f32) < min_gap && stride < (1 << 20) {
        stride *= 2;
    }
    stride
}

impl RulerGeometry {
    pub fn kind(self) -> RulerKind {
        match self {
            Self::Straight { .. } => RulerKind::Straight,
            Self::Radial { .. } => RulerKind::Radial,
            Self::Symmetry { .. } => RulerKind::Symmetry,
            Self::Perspective(_) => RulerKind::Perspective,
            Self::Ellipse { .. } => RulerKind::Ellipse,
        }
    }
    pub fn handles(self) -> (Point, Option<Point>) {
        match self {
            Self::Straight { start, end, .. } => (start, Some(end)),
            Self::Radial { center } => (center, None),
            Self::Symmetry { center, end, .. } => (center, Some(end)),
            Self::Perspective(p) => (p.origin(), None),
            Self::Ellipse { center, axis_a, .. } => (center, Some(add(center, axis_a, 1.))),
        }
    }
    pub fn center(self) -> Option<Point> {
        match self {
            Self::Radial { center } | Self::Symmetry { center, .. } => Some(center),
            Self::Ellipse { center, wall_center, .. } => Some(wall_center.unwrap_or(center)),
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
    pub fn ellipse(self) -> Option<(Point, Point, Point)> {
        let Self::Ellipse { center, axis_a, axis_b, .. } = self else { return None };
        Some((center, axis_a, axis_b))
    }
    pub fn is_parallel(self) -> bool {
        matches!(self, Self::Straight { parallel: true, .. })
    }
    pub fn ellipse_rings(self) -> bool {
        matches!(self, Self::Ellipse { rings: true, .. })
    }
    pub fn has_repeat_lines(self) -> bool {
        self.is_parallel() || self.ellipse_rings()
    }
    pub fn is_page_wide(self) -> bool {
        matches!(
            self,
            Self::Straight { parallel: true, .. }
                | Self::Radial { .. }
                | Self::Perspective(_)
                | Self::Ellipse { rings: true, .. }
        )
    }
    pub fn ellipse_wall_center(self) -> Option<Point> {
        let Self::Ellipse { wall_center, .. } = self else { return None };
        wall_center
    }
    pub fn ellipse_from_live_shape(shape: crate::authored::vector::LiveShape) -> Self {
        Self::ellipse_from_live_shape_on_wall(shape, None)
    }
    pub fn ellipse_from_live_shape_on_wall(shape: crate::authored::vector::LiveShape, wall_center: Option<Point>) -> Self {
        let (sin, cos) = shape.rotation.sin_cos();
        let (rx, ry) = (shape.size[0] * 0.5, shape.size[1] * 0.5);
        let center = Point { x: shape.center[0] as f32, y: shape.center[1] as f32 };
        let axis_a = Point { x: (rx * cos) as f32, y: (rx * sin) as f32 };
        let axis_b = Point { x: (-ry * sin) as f32, y: (ry * cos) as f32 };
        let wall_center = wall_center.filter(|&wc| {
            EllipseWall::new(center, axis_a, axis_b, Some(wc))
                .is_some_and(|w| w.s >= 1e-4 && w.s < 1.0 - 1e-4)
        });
        Self::Ellipse { center, axis_a, axis_b, rings: false, wall_center }
    }
    pub fn ellipse_ring_curve(self, point: Point, doc_per_px: f32) -> Option<GuideCurve> {
        let Self::Ellipse { center, axis_a, axis_b, rings: true, wall_center } = self else { return None };
        let wall = EllipseWall::new(center, axis_a, axis_b, wall_center)?;
        let r = wall.radius(point)?;
        if r <= ELLIPSE_RING_DEAD_ZONE_FRAC || point.distance(wall.hub) <= ELLIPSE_RING_DEAD_ZONE_PX * doc_per_px {
            return None;
        }
        wall.curve(r)
    }
    pub fn repeat_lines(self, bounds: Rect, count: u8, doc_per_px: f32) -> Vec<[Point; 2]> {
        if count == 0 { return Vec::new(); }
        let min_gap = ELLIPSE_RING_MIN_GAP_PX * doc_per_px.max(1e-4);
        match self {
            Self::Straight { start, end, parallel: true } => {
                let Some(d) = unit(sub(end, start)) else { return Vec::new() };
                let across = Point { x: -d.y, y: d.x };
                let [min, max] = bounds.corners().iter()
                    .map(|&c| dot(sub(c, start), across))
                    .fold([f32::INFINITY, f32::NEG_INFINITY], |[a, b], v| [a.min(v), b.max(v)]);
                let span = max - min;
                if !(span > 0. && span.is_finite()) { return Vec::new(); }
                let base_gap = span / f32::from(count + 2);
                let step = base_gap * repeat_stride(base_gap, min_gap) as f32;
                let (m0, m1) = ((min / step).ceil() as i32, (max / step).floor() as i32);
                (m0..=m1)
                    .filter(|&m| m != 0)
                    .filter_map(|m| clip_ray(add(start, across, m as f32 * step), d, bounds))
                    .filter(|&[a, b]| a.distance(b) > 1e-3)
                    .collect()
            }
            Self::Ellipse { center, axis_a, axis_b, rings: true, wall_center } => {
                let Some(wall) = EllipseWall::new(center, axis_a, axis_b, wall_center) else { return Vec::new() };
                let horizon_cap = if wall.s > 0.0 { (ELLIPSE_RING_HORIZON_CUTOFF - 1e-4) / wall.s } else { f64::INFINITY };
                let mut max_r = 1.0_f64;
                for corner in bounds.corners() {
                    match wall.radius(corner) {
                        Some(r) => max_r = max_r.max(r),
                        None if wall.s > 0.0 => max_r = horizon_cap,
                        None => {}
                    }
                }
                max_r = max_r.min(horizon_cap);
                let dr = if max_r > 1.0 + 1e-3 {
                    (max_r - 1.0) / f64::from(count + 1)
                } else {
                    1.0 / f64::from(count + 1)
                };
                let inner_dr = dr.min(1.0 / f64::from(count + 1).min(2.0));
                let hub_min = min_gap.max(ELLIPSE_RING_DEAD_ZONE_PX * doc_per_px);
                let mut radii = Vec::new();
                for k in 1i32..=64 {
                    let r = 1.0 - f64::from(k) * inner_dr;
                    if r <= ELLIPSE_RING_DEAD_ZONE_FRAC { break; }
                    let local_gap = wall.ring_gap(r, r + inner_dr);
                    let stride = repeat_stride(local_gap, min_gap);
                    if k % stride == 0 && wall.ring_gap(0.0, r) >= hub_min {
                        radii.push(r);
                    }
                }
                for k in 1i32..=64 {
                    let r = 1.0 + f64::from(k) * dr;
                    if r > max_r + 1e-6 || r * wall.s >= ELLIPSE_RING_HORIZON_CUTOFF { break; }
                    let local_gap = wall.ring_gap(r - dr, r);
                    let stride = repeat_stride(local_gap, min_gap);
                    if k % stride == 0 {
                        radii.push(r);
                    }
                }
                let mut out = Vec::new();
                for r in radii {
                    if let Some(curve) = wall.curve(r) {
                        out.extend(curve.sample_segments_clipped(0., std::f64::consts::TAU, bounds, doc_per_px));
                    }
                }
                out
            }
            _ => Vec::new(),
        }
    }
    pub fn from_drag(kind: RulerKind, start: Point, end: Point) -> Self {
        match kind {
            RulerKind::Straight => Self::Straight { start, end, parallel: false },
            RulerKind::Radial => Self::Radial { center: start },
            RulerKind::Symmetry => Self::Symmetry { center: start, end, mode: SymmetryMode::Mirror, sections: 2 },
            RulerKind::Perspective => Self::Perspective(Perspective::new(Affine::translation(start), PerspectivePoints::One { depth: 0. })),
            RulerKind::Ellipse => Self::Ellipse {
                center: Point { x: (start.x + end.x) * 0.5, y: (start.y + end.y) * 0.5 },
                axis_a: Point { x: (end.x - start.x).abs() * 0.5, y: 0. },
                axis_b: Point { x: 0., y: (end.y - start.y).abs() * 0.5 },
                rings: false,
                wall_center: None,
            },
        }
    }
    pub fn with_handles(self, start: Point, end: Point) -> Self {
        match self {
            Self::Straight { parallel, .. } => Self::Straight { start, end, parallel },
            Self::Symmetry { mode, sections, .. } => Self::Symmetry { center: start, end, mode, sections },
            Self::Perspective(p) => Self::Perspective(p.transformed(Affine::translation(sub(start, p.origin())))),
            Self::Ellipse { center, axis_a, axis_b, rings, wall_center } => {
                let delta = sub(start, center);
                Self::Ellipse { center: start, axis_a, axis_b, rings, wall_center: wall_center.map(|wc| add(wc, delta, 1.)) }
            }
            _ => Self::from_drag(self.kind(), start, end),
        }
    }
    pub fn angle(self) -> Option<f32> {
        if let Self::Perspective(p) = self { return Some(p.angle()); }
        if let Self::Ellipse { axis_a, .. } = self { return Some(axis_a.y.atan2(axis_a.x)); }
        let (a, b) = self.handles();
        b.map(|b| (b.y - a.y).atan2(b.x - a.x))
    }
    pub fn turned_to(self, angle: f32, pivot: Point) -> Self {
        if let Self::Perspective(p) = self {
            return Self::Perspective(p.transformed(Affine::around(pivot, [1., 1.], angle - p.angle(), Point::default())));
        }
        if let Self::Ellipse { center, axis_a, axis_b, rings, wall_center } = self {
            let (sin, cos) = (angle - axis_a.y.atan2(axis_a.x)).sin_cos();
            let rot = |v: Point| Point { x: v.x * cos - v.y * sin, y: v.x * sin + v.y * cos };
            let wall_center = wall_center.map(|wc| add(center, rot(sub(wc, center)), 1.));
            return Self::Ellipse { center, axis_a: rot(axis_a), axis_b: rot(axis_b), rings, wall_center };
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
        if let Self::Ellipse { center, axis_a, axis_b, rings, wall_center } = self {
            return Self::Ellipse { center: add(center, delta, 1.), axis_a, axis_b, rings, wall_center: wall_center.map(|wc| add(wc, delta, 1.)) };
        }
        let (a, b) = self.handles();
        let shift = |p: Point| Point { x: p.x + delta.x, y: p.y + delta.y };
        self.with_handles(shift(a), shift(b.unwrap_or(a)))
    }
    pub fn transformed(self, affine: Affine) -> Self {
        if let Self::Perspective(p) = self { return Self::Perspective(p.transformed(affine)); }
        if let Self::Ellipse { center, axis_a, axis_b, rings, wall_center } = self {
            let (axis_a, axis_b) = orthogonal_axes(linear(affine, axis_a), linear(affine, axis_b));
            return Self::Ellipse { center: affine.map(center), axis_a, axis_b, rings, wall_center: wall_center.map(|wc| affine.map(wc)) };
        }
        let (a, b) = self.handles();
        self.with_handles(affine.map(a), affine.map(b.unwrap_or(a)))
    }
    pub fn validate(self) -> Result<(), DocumentError> {
        if let Self::Perspective(p) = self { return p.validate(); }
        if let Self::Ellipse { center, axis_a, axis_b, wall_center, .. } = self {
            let finite = |p: Point| (p.x * p.x + p.y * p.y).is_finite();
            if !finite(center) || !finite(axis_a) || !finite(axis_b) || wall_center.is_some_and(|wc| !finite(wc)) {
                return Err(DocumentError::InvalidRuler("Invalid ruler coordinates"));
            }
            let (la, lb) = (axis_a.x.hypot(axis_a.y), axis_b.x.hypot(axis_b.y));
            if la < 0.001 || lb < 0.001 || dot(axis_a, axis_b).abs() > 1e-3 * la * lb {
                return Err(DocumentError::InvalidRuler("Invalid ellipse ruler"));
            }
            if wall_center.is_some() && EllipseWall::new(center, axis_a, axis_b, wall_center).is_none() {
                return Err(DocumentError::InvalidRuler("Invalid ellipse ruler"));
            }
            return Ok(());
        }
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
        if let Self::Ellipse { center, axis_a, axis_b, .. } = self {
            let curve = GuideCurve::Ellipse { center, axis_a, axis_b };
            return curve.at(curve.follow(None, point)).distance(point);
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
        Self { origin, direction, choices: [Point::default(); MAX_PERSPECTIVE_SLOTS], choice_origins: [origin; MAX_PERSPECTIVE_SLOTS], choice_count: 0, on_point: false, curve: None, progress: None, fisheye: None }
    }
    pub fn curved(origin: Point, curve: GuideCurve, progress: Option<f64>) -> Self {
        Self { curve: Some(curve), progress, ..Self::single(origin, None) }
    }
    pub fn curve(self) -> Option<GuideCurve> { self.curve }
    pub fn is_curved(self) -> bool { self.curve.is_some() || self.fisheye.is_some() }
    pub fn reset_choice(&mut self, origin: Point) { (self.origin, self.direction, self.curve, self.progress) = (origin, None, None, None); }
    pub fn progress(self) -> Option<f64> { self.progress }
    pub fn follow(&mut self, point: Point) -> Option<(Option<f64>, f64, Point)> {
        let curve = self.curve?;
        let prev = self.progress;
        let next = curve.follow(prev, point);
        self.progress = Some(next);
        Some((prev, next, curve.at(next)))
    }
    pub fn is_perspective(self) -> bool { self.choice_count > 0 || self.on_point }
    pub fn has_choices(self) -> bool { self.choice_count > 1 || self.on_point }
    pub fn has_grid_snap(self) -> bool {
        (0..self.choice_count as usize).any(|i| self.choice_origins[i].distance(self.origin) > 1e-3)
    }
    fn candidate_distance(self, index: usize, point: Point) -> f32 {
        if let Some((place, fe)) = self.fisheye {
            return fisheye_curve_from_bent(place, fe, self.origin, self.choices[index])
                .map_or(f32::INFINITY, |c| c.at(c.follow(None, point)).distance(point));
        }
        cross(self.choices[index], sub(point, self.origin)).abs()
    }
    pub fn nearest_choice(self, point: Point) -> Option<usize> {
        (0..self.choice_count as usize)
            .map(|i| (i, self.candidate_distance(i, point)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }
    pub fn better_choice(self, current: usize, point: Point, screen_per_doc: f32, margin_px: f32) -> Option<usize> {
        if current >= self.choice_count as usize { return None; }
        let best = self.nearest_choice(point)?;
        if best == current { return None; }
        let gain_px = (self.candidate_distance(current, point) - self.candidate_distance(best, point)) * screen_per_doc;
        (gain_px > margin_px).then_some(best)
    }
    pub fn resolved_choice(mut self, index: usize) -> Option<Self> {
        if index >= self.choice_count as usize { return None; }
        self.origin = self.choice_origins[index];
        if let Some((place, fe)) = self.fisheye {
            let curve = fisheye_curve_from_bent(place, fe, self.origin, self.choices[index])?;
            self.direction = None;
            self.progress = Some(curve.follow(None, self.origin));
            self.curve = Some(curve);
        } else {
            self.direction = Some(self.choices[index]);
            self.curve = None;
            self.progress = None;
        }
        Some(self)
    }
    pub fn same_resolved(self, other: Self, point: Point, screen_per_doc: f32, tolerance_px: f32) -> bool {
        let scale = screen_per_doc.max(1e-6);
        if let (
            Some(a @ GuideCurve::Ellipse { center: ca, axis_a: aa, axis_b: ba }),
            Some(b @ GuideCurve::Ellipse { center: cb, axis_a: ab, axis_b: bb }),
        ) = (self.curve, other.curve)
        {
            let tol = tolerance_px / scale;
            let fits = |c, x, y, target: GuideCurve| {
                [add(c, x, 1.), add(c, x, -1.), add(c, y, 1.), add(c, y, -1.)]
                    .into_iter()
                    .all(|pt| target.at(target.follow(None, pt)).distance(pt) <= tol)
            };
            return fits(ca, aa, ba, b) && fits(cb, ab, bb, a);
        }
        if self.curve.is_some() != other.curve.is_some() || self.origin.distance(other.origin) > 1e-3 {
            return false;
        }
        let tangent = |c: Self| match (c.curve, c.direction) {
            (Some(curve @ GuideCurve::Fisheye { .. }), _) => curve_tangent(curve, curve.follow(None, c.origin)),
            (None, Some(dir)) => Some(dir),
            _ => None,
        };
        let (Some(ta), Some(tb)) = (tangent(self), tangent(other)) else { return false };
        if self.on_point {
            cross(ta, tb).abs() * (point.distance(self.origin) * scale).max(tolerance_px / PERSPECTIVE_ON_POINT_SCORE) <= tolerance_px
        } else {
            cross(ta, tb).abs() <= 1e-3
        }
    }
    pub fn resolve(&mut self, point: Point) { self.resolve_at(point, 1.); }
    pub fn resolve_at(&mut self, point: Point, screen_per_doc: f32) {
        let _ = self.resolve_choice_at(point, screen_per_doc);
    }
    pub fn resolve_choice_at(&mut self, point: Point, screen_per_doc: f32) -> Option<Option<usize>> {
        if self.direction.is_some() || self.curve.is_some() { return None; }
        if !self.is_perspective() {
            self.direction = unit(sub(point, self.origin));
            return self.direction.map(|_| None);
        }
        if point.distance(self.origin) * screen_per_doc <= PERSPECTIVE_CHOOSE_PX { return None; }
        let m = unit(sub(point, self.origin))?;
        let (idx, d) = if self.on_point {
            nearest_direction(
                m,
                (0..self.choice_count as usize).map(|i| (Some(i), Some(self.choices[i]))).chain(std::iter::once((None, None))),
            )?
        } else {
            let i = self.nearest_choice(point)?;
            (Some(i), self.choices[i])
        };
        self.origin = match idx {
            Some(i) => self.choice_origins[i],
            None if self.choice_count == 0 && self.on_point => self.choice_origins[0],
            None => self.origin,
        };
        if let Some((place, fe)) = self.fisheye {
            let curve = fisheye_curve_from_bent(place, fe, self.origin, d)?;
            self.progress = Some(curve.follow(None, self.origin));
            self.curve = Some(curve);
        } else {
            self.direction = Some(d);
        }
        Some(idx)
    }
    fn unresolved_origin(self) -> Point {
        if self.choice_count == 0 && self.on_point { self.choice_origins[0] } else { self.origin }
    }
    pub fn project(self, point: Point) -> Point {
        if let Some(curve) = self.curve { return curve.at(curve.follow(self.progress, point)); }
        let Some(d) = self.direction else { return if self.is_perspective() { self.unresolved_origin() } else { point }; };
        add(self.origin, d, dot(sub(point, self.origin), d))
    }
    pub fn transform(self, m: [f32; 6]) -> [f32; 6] {
        if self.is_curved() { return m; }
        let Some(d) = self.direction else {
            return if self.is_perspective() {
                let o = self.unresolved_origin();
                [0., 0., 0., 0., o.x, o.y]
            } else {
                m
            };
        };
        let (x, y) = (dot(d, Point { x: m[0], y: m[1] }), dot(d, Point { x: m[2], y: m[3] }));
        let t = self.project(Point { x: m[4], y: m[5] });
        [d.x * x, d.y * x, d.x * y, d.y * y, t.x, t.y]
    }
    pub fn clipped(self, bounds: Rect) -> Option<[Point; 2]> { clip_ray(self.origin, self.direction?, bounds) }
    pub fn paths(self) -> Vec<RulerPath> {
        if let Some(curve) = self.curve {
            return vec![RulerPath::Curve { origin: self.origin, curve }];
        }
        if let Some((place, fe)) = self.fisheye {
            return (0..self.choice_count as usize)
                .filter_map(|i| {
                    let origin = self.choice_origins[i];
                    let curve = fisheye_curve_from_bent(place, fe, origin, self.choices[i])?;
                    Some(RulerPath::Curve { origin, curve })
                })
                .collect();
        }
        if let Some(direction) = self.direction {
            return vec![RulerPath::Ray { origin: self.origin, direction }];
        }
        (0..self.choice_count as usize)
            .map(|i| RulerPath::Ray { origin: self.choice_origins[i], direction: self.choices[i] })
            .collect()
    }
    pub fn clipped_lines(self, bounds: Rect, doc_per_px: f32) -> Vec<[Point; 2]> {
        self.paths()
            .into_iter()
            .flat_map(|path| match path {
                RulerPath::Ray { origin, direction } => clip_ray(origin, direction, bounds).into_iter().collect(),
                RulerPath::Curve { curve, .. } => match curve.limit() {
                    Some(l) => curve.sample_segments(-l, l, doc_per_px),
                    None => curve.sample_segments_clipped(0., std::f64::consts::TAU, bounds, doc_per_px),
                },
            })
            .collect()
    }
}

pub fn choose_ruler<I: IntoIterator<Item = R>, R: std::borrow::Borrow<Ruler>>(
    rulers: I,
    point: Point,
    reach: f32,
    grid: Option<(f32, f32)>,
) -> Option<RulerConstraint>
where
    I::IntoIter: DoubleEndedIterator,
{
    if !point.x.is_finite() || !point.y.is_finite() || !reach.is_finite() || reach < 0. { return None; }
    let mut local: Option<(f32, RulerConstraint)> = None;
    let mut wide: Option<RulerConstraint> = None;
    let mut saw_wide = false;
    for r in rulers.into_iter().rev() {
        let r = r.borrow();
        let (a, b) = r.geometry.handles();
        let delta = sub(point, a);
        match r.geometry {
            RulerGeometry::Straight { parallel: false, .. } => {
                let distance = r.geometry.distance(point);
                if distance <= reach
                    && local.is_none_or(|(best, _)| distance < best)
                    && let Some(b) = b
                    && let Some(d) = unit(sub(b, a))
                {
                    let on = add(a, d, dot(sub(point, a), d));
                    local = Some((distance, RulerConstraint::single(on, Some(d))));
                }
            }
            RulerGeometry::Ellipse { center, axis_a, axis_b, rings: false, .. } => {
                let curve = GuideCurve::Ellipse { center, axis_a, axis_b };
                let t = curve.follow(None, point);
                let on = curve.at(t);
                let distance = on.distance(point);
                if distance <= reach && local.is_none_or(|(best, _)| distance < best) {
                    local = Some((distance, RulerConstraint::curved(on, curve, Some(t))));
                }
            }
            RulerGeometry::Straight { parallel: true, .. } if !saw_wide => {
                saw_wide = true;
                if let Some(b) = b {
                    wide = Some(RulerConstraint::single(point, unit(sub(b, a))));
                }
            }
            RulerGeometry::Radial { .. } if !saw_wide => {
                saw_wide = true;
                let dist = delta.x.hypot(delta.y);
                let constraint = if dist <= reach * (PERSPECTIVE_CHOOSE_PX / 12.) || unit(delta).is_none() {
                    RulerConstraint {
                        origin: point,
                        choice_origins: [a; MAX_PERSPECTIVE_SLOTS],
                        on_point: true,
                        ..RulerConstraint::single(point, None)
                    }
                } else {
                    RulerConstraint::single(point, unit(delta))
                };
                wide = Some(constraint);
            }
            RulerGeometry::Perspective(guide) if !saw_wide => {
                saw_wide = true;
                if let Some(c) = guide.constraint(point, grid, reach) {
                    if !c.is_perspective() {
                        let d = if let Some(dir) = c.direction { cross(sub(point, c.origin), dir).abs() }
                            else { point.distance(c.origin) };
                        if local.is_none_or(|(best, _)| d < best) {
                            local = Some((d, c));
                        }
                    } else {
                        wide = Some(c);
                    }
                }
            }
            RulerGeometry::Ellipse { rings: true, .. } if !saw_wide => {
                saw_wide = true;
                if let Some(curve) = r.geometry.ellipse_ring_curve(point, reach / 12.) {
                    let t = curve.follow(None, point);
                    wide = Some(RulerConstraint::curved(curve.at(t), curve, Some(t)));
                }
            }
            _ => {}
        }
    }
    local.map(|(_, c)| c).or(wide)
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
    pub fn default_page_guide(&self) -> Option<Ruler> {
        self.active_layer_rulers()
            .rev()
            .filter(|r| r.geometry.is_page_wide())
            .min_by_key(|r| self.ruler_distance(r, self.working.occurrence))
    }
    pub fn page_guide(&self, active: ActiveGuide) -> Option<Ruler> {
        match active {
            ActiveGuide::None => None,
            ActiveGuide::Guide(id) => self
                .active_layer_rulers()
                .find(|r| r.id == id && r.geometry.is_page_wide())
                .or_else(|| self.default_page_guide()),
            ActiveGuide::Auto => self.default_page_guide(),
        }
    }
    pub fn working_rulers_for(&self, active: ActiveGuide) -> impl DoubleEndedIterator<Item = Ruler> + '_ {
        let enabled = active != ActiveGuide::None;
        let page = self.page_guide(active).map(|r| r.id);
        self.active_layer_rulers().filter(move |r| {
            enabled
                && r.geometry.kind() != RulerKind::Symmetry
                && (!r.geometry.is_page_wide() || Some(r.id) == page)
        })
    }
    pub fn working_rulers(&self) -> impl DoubleEndedIterator<Item = Ruler> + '_ {
        self.working_rulers_for(ActiveGuide::Auto)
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
        let working = |r: &Ruler| !r.paused && r.geometry.kind() == RulerKind::Symmetry && (r.layer == Some(to) || self.ruler_reaches(r, target));
        let kept = self.leading_guide(RulerKind::Symmetry).filter(|lead| after.iter().any(|r| r.id == lead.id && working(r))).or_else(|| after.iter().copied().find(working));
        for ruler in after.iter_mut().filter(|r| working(r) && Some(r.id) != kept.map(|k| k.id)) { ruler.paused = true; }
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
        let line = Ruler::new(identity(1), RulerGeometry::Straight { start: p(0., 10.), end: p(100., 10.), parallel: false });
        assert!(choose_ruler([line], p(30., 40.), 12., None).is_none());
        let snap = choose_ruler([line], p(30., 14.), 12., None).unwrap();
        near(snap.project(p(200., 60.)), p(200., 10.));
        let parallel = Ruler::new(identity(2), RulerGeometry::Straight { start: p(0., 0.), end: p(10., 10.), parallel: true });
        let snap = choose_ruler([parallel, line], p(30., 40.), 12., None).unwrap();
        near(snap.project(p(40., 40.)), p(35., 45.));
        let snap = choose_ruler([parallel, line], p(30., 14.), 12., None).unwrap();
        near(snap.project(p(40., 80.)), p(40., 10.));
        let radial = Ruler::new(identity(3), RulerGeometry::Radial { center: p(5., 5.) });
        let mut snap = choose_ruler([radial], p(5., 5.), 12., None).unwrap();
        assert_eq!(snap.direction, None);
        assert!(snap.has_choices());
        snap.resolve(p(9., 5.));
        assert_eq!(snap.direction, None);
        snap.resolve(p(15., 15.));
        snap.resolve(p(0., 50.));
        near(snap.project(p(25., 5.)), p(15., 15.));
        let mut beside = choose_ruler([radial], p(9., 5.), 12., None).unwrap();
        assert_eq!(beside.direction, None);
        assert!(beside.has_choices());
        near(beside.project(p(9., 5.)), p(5., 5.));
        beside.resolve(p(9., 10.));
        assert_eq!(beside.direction, None);
        beside.resolve(p(9., 13.));
        near(beside.direction.unwrap(), p(0., 1.));
        near(beside.project(p(9., 30.)), p(5., 30.));
        let outside = choose_ruler([radial], p(15., 5.), 12., None).unwrap();
        assert!(!outside.has_choices());
        near(outside.direction.unwrap(), p(1., 0.));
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
        let line = Ruler::new(identity(1), RulerGeometry::Straight { start: p(0., 10.), end: p(100., 10.), parallel: false });
        let mirror = Ruler::new(identity(2), RulerGeometry::from_drag(RulerKind::Symmetry, p(50., 50.), p(50., 0.)));
        assert!(choose_ruler([mirror], p(50., 50.), 12., None).is_none());
        assert!(choose_ruler([line, mirror], p(50., 10.), 12., None).is_some());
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
        let line = RulerGeometry::Straight { start: p(0., 10.), end: p(100., 10.), parallel: false }.turned_to(std::f32::consts::FRAC_PI_2, p(50., 10.));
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
        let ruler = Ruler::new(identity(1), RulerGeometry::Straight { start: p(0., 0.), end: p(10., 20.), parallel: false });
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
            vec![Ruler::new(identity(2), RulerGeometry::Straight { start: p(0., 0.), end: p(0., 0.), parallel: false })],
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
        let ruler = Ruler::new(identity(1), RulerGeometry::Straight { start: p(0., 0.), end: p(10., 20.), parallel: false });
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
        let mut snap = choose_ruler([r1], start, 12., None).unwrap();
        assert!(snap.has_choices() && snap.direction.is_none());
        near(snap.project(p(204., 402.)), start);
        snap.resolve_at(p(205., 400.), 1.);
        assert!(snap.direction.is_none(), "within 6 screen px stays undecided");
        snap.resolve_at(p(207., 400.), 1.);
        near(snap.direction.unwrap(), p(1., 0.));

        let mut on_vp = choose_ruler([r1], p(400., 250.), 12., None).unwrap();
        assert!(on_vp.has_choices());
        on_vp.resolve_at(p(400., 260.), 1.);
        near(on_vp.direction.unwrap(), p(0., 1.));
        let mut on_vp_diag = choose_ruler([r1], p(400., 250.), 12., None).unwrap();
        on_vp_diag.resolve_at(p(410., 260.), 1.);
        near(on_vp_diag.direction.unwrap(), unit(p(1., 1.)).unwrap());

        let mut horizon_only = g1;
        horizon_only.off.set(2, true);
        let snap = choose_ruler([Ruler::new(identity(2), RulerGeometry::Perspective(horizon_only))], p(200., 250.), 12., None).unwrap();
        assert!(snap.is_perspective() && !snap.has_choices() && snap.direction.is_some(), "coinciding depth and across count as one");

        let mut single_dir = g1;
        single_dir.off.set(1, true);
        single_dir.off.set(2, true);
        let single_snap = choose_ruler([Ruler::new(identity(5), RulerGeometry::Perspective(single_dir))], start, 12., None).unwrap();
        assert!(single_snap.is_perspective() && !single_snap.has_choices() && single_snap.direction.is_some());
        assert_eq!(single_snap.clipped_lines(Rect { min: p(0., 0.), max: page }, 1.).len(), 1);

        let mut all_off = g1;
        for slot in 0..3 { all_off.off.set(slot, true); }
        assert!(choose_ruler([Ruler::new(identity(3), RulerGeometry::Perspective(all_off))], start, 12., None).is_none());

        let straight = Ruler::new(identity(4), RulerGeometry::Straight { start: p(0., 400.), end: p(800., 400.), parallel: false });
        let beat = choose_ruler([r1, straight], p(200., 403.), 12., None).unwrap();
        assert!(!beat.is_perspective() && !beat.has_choices() && beat.direction == Some(p(1., 0.)));

        let bounds = Rect { min: p(0., 0.), max: page };
        assert!(g1.fan_lines(0, bounds, 0, 1.).is_empty());
        assert!(!g1.fan_lines(0, bounds, 10, 1.).is_empty());
        let g2 = Perspective::preset(PerspectivePreset::TwoPoint, page, None);
        assert!(!g2.fan_lines(0, bounds, 10, 1.).is_empty());
        let iso = Perspective::preset(PerspectivePreset::Isometric, page, None);
        assert!(!iso.fan_lines(0, bounds, 10, 1.).is_empty());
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
        assert_eq!(unpaused, vec![identity(1), identity(2), identity(3)]);
        let mut merged_doc = editor.document().clone();
        merged_doc.working.occurrence = Some(first_layer);
        assert_eq!(merged_doc.working_rulers().map(|r| r.id).collect::<Vec<_>>(), vec![identity(3)]);
    }
    #[test]
    fn page_wide_guides_use_last_chosen_and_local_guides_win_within_reach() {
        let mut doc = Document::new(PortableId::random(), 800, 600, crate::DocumentNames { paint: "A".into(), paper: "Paper".into() });
        let p_horiz = Ruler::new(identity(1), RulerGeometry::Straight { start: p(200., 200.), end: p(250., 200.), parallel: true });
        let p_vert = Ruler::new(identity(2), RulerGeometry::Straight { start: p(700., 500.), end: p(700., 550.), parallel: true });
        let radial = Ruler::new(identity(3), RulerGeometry::Radial { center: p(100., 100.) });
        let ring = Ruler::new(identity(4), RulerGeometry::Ellipse { center: p(400., 300.), axis_a: p(80., 0.), axis_b: p(0., 50.), rings: true, wall_center: None });
        let straight = Ruler::new(identity(5), RulerGeometry::Straight { start: p(0., 350.), end: p(800., 350.), parallel: false });
        let oval = Ruler::new(identity(6), RulerGeometry::Ellipse { center: p(400., 120.), axis_a: p(60., 0.), axis_b: p(0., 40.), rings: false, wall_center: None });
        let mirror = Ruler::new(identity(7), RulerGeometry::from_drag(RulerKind::Symmetry, p(400., 300.), p(400., 100.)));
        assert!(p_horiz.geometry.is_page_wide() && radial.geometry.is_page_wide() && ring.geometry.is_page_wide());
        assert!(!straight.geometry.is_page_wide() && !oval.geometry.is_page_wide() && !mirror.geometry.is_page_wide());

        let mut editor = Editor::new(doc);
        editor.perform(editor.document().ruler_edit(vec![p_horiz, p_vert, straight, oval, mirror]).unwrap()).unwrap();
        doc = editor.document().clone();

        assert_eq!(doc.page_guide(ActiveGuide::Auto).map(|r| r.id), Some(identity(2)));
        assert_eq!(doc.working_rulers().map(|r| r.id).collect::<Vec<_>>(), vec![identity(2), identity(5), identity(6)]);
        let near_first_origin = p(205., 205.);
        let snap_auto = choose_ruler(doc.working_rulers(), near_first_origin, 12., None).unwrap();
        near(snap_auto.direction.unwrap(), p(0., 1.));

        let snap_chosen = choose_ruler(doc.working_rulers_for(ActiveGuide::Guide(identity(1))), near_first_origin, 12., None).unwrap();
        near(snap_chosen.direction.unwrap(), p(1., 0.));

        let snap_local_straight = choose_ruler(doc.working_rulers_for(ActiveGuide::Guide(identity(2))), p(300., 355.), 12., None).unwrap();
        near(snap_local_straight.direction.unwrap(), p(1., 0.));
        let snap_local_oval = choose_ruler(doc.working_rulers_for(ActiveGuide::Guide(identity(2))), p(400., 164.), 12., None).unwrap();
        assert!(snap_local_oval.is_curved());

        assert!(doc.working_rulers_for(ActiveGuide::None).next().is_none());
        assert!(choose_ruler(doc.working_rulers_for(ActiveGuide::None), p(300., 355.), 12., None).is_none());
        assert!(doc.symmetry().is_some());

        assert!(choose_ruler([p_horiz, ring], p(400., 300.), 12., None).is_none());
        let chosen_wide = choose_ruler([p_horiz, p_vert], near_first_origin, 12., None).unwrap();
        near(chosen_wide.direction.unwrap(), p(0., 1.));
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
    #[test]
    fn perspective_camera_solves_level_leaning_single_side_and_invalid_points() {
        let g3 = Perspective::new(Affine::default(), PerspectivePoints::Three { left: Some(-5.), right: Some(5.), upright: Some(p(0., 6.25)) });
        let cam = g3.camera(10.).unwrap();
        assert!((cam.eye - 5.).abs() < 1e-5);
        assert!((cam.d - 3.).abs() < 1e-5);
        near(cam.center, p(0., 4.));

        let leaning = Perspective::new(Affine::default(), PerspectivePoints::Three { left: Some(-3.), right: Some(13.), upright: Some(p(1., 12.)) });
        let cam_l = leaning.camera(10.).unwrap();
        let d_sq = 48.0f32;
        assert!((cam_l.eye - d_sq.sqrt()).abs() < 1e-4);
        assert!((cam_l.d - 32.0f32.sqrt()).abs() < 1e-4);
        near(cam_l.center, p(1., 4.));
        let ray = |a: Point| [a.x - cam_l.center.x, a.y - cam_l.center.y, cam_l.d];
        let dot3 = |u: [f32; 3], v: [f32; 3]| u[0] * v[0] + u[1] * v[1] + u[2] * v[2];
        let [rl, rr, ru] = [ray(p(-3., 0.)), ray(p(13., 0.)), ray(p(1., 12.))];
        assert!(dot3(rl, rr).abs() < 1e-3 && dot3(rl, ru).abs() < 1e-3 && dot3(rr, ru).abs() < 1e-3);

        let same_side = Perspective::new(Affine::default(), PerspectivePoints::Two { left: Some(100.), right: Some(500.) });
        assert!(same_side.camera(800.).is_none());
        assert!(same_side.face(PerspectiveFace::Floor, p(0., 200.), 800.).is_some());

        let too_close_up = Perspective::new(Affine::default(), PerspectivePoints::Three { left: Some(-500.), right: Some(500.), upright: Some(p(0., 300.)) });
        assert!(too_close_up.camera(800.).is_none());
        assert!(too_close_up.face(PerspectiveFace::Left, p(100., 200.), 800.).is_some());

        let page = p(800., 600.);
        let g1_new = Perspective::preset(PerspectivePreset::OnePoint, page, None);
        assert_eq!(g1_new.eye, Some(1200.));
        assert_eq!(g1_new.camera(page.x).unwrap().d, 1200.);
        let g1_step1 = Perspective { eye: None, ..g1_new };
        assert_eq!(g1_step1.camera(page.x).unwrap().d, 1200.);

        let g2 = Perspective::new(Affine::translation(p(400., 300.)), PerspectivePoints::Two { left: Some(-400.), right: Some(900.) });
        let expected_d = (400.0f32 * 900.).sqrt();
        let deleted = g2.delete_point(0);
        assert!((deleted.eye.unwrap() - expected_d).abs() < 1e-3);
        let back1 = Perspective::preset(PerspectivePreset::OnePoint, page, Some(g2));
        assert!((back1.eye.unwrap() - expected_d).abs() < 1e-3);
        let edged = g2.set_edge(0, p(400., 400.), p(500., 400.), Some(0), page.x, 1.);
        assert!((edged.eye.unwrap() - expected_d).abs() < 1e-3);
        let restored = edged.set_edge(0, p(400., 400.), p(300., 350.), Some(0), page.x, 1.);
        assert_eq!(restored.eye, None);
    }
    #[test]
    fn perspective_face_squares_on_floor_walls_and_isometric_have_exact_corners() {
        let g1 = Perspective { eye: Some(1000.), ..Perspective::new(Affine::translation(p(400., 300.)), PerspectivePoints::One { depth: 0. }) };
        let floor1 = g1.face(PerspectiveFace::Floor, p(400., 500.), 800.).unwrap();
        let [c0, c1, c2, c3] = [p(0., 0.), p(200., 0.), p(200., 200.), p(0., 200.)].map(|q| floor1.map(q).unwrap());
        near(c0, p(400., 500.));
        near(c3, p(600., 500.));
        near(c1, p(400., 300. + 200. / 1.2));
        near(c2, p(400. + 200. / 1.2, 300. + 200. / 1.2));
        let horizon_x = c0.x + (300. - c0.y) * (c2.x - c0.x) / (c2.y - c0.y);
        assert!((horizon_x - 1400.).abs() < 1e-2, "1-pt square diagonal meets distance point, got {horizon_x}");

        let g2 = Perspective::new(Affine::translation(p(400., 300.)), PerspectivePoints::Two { left: Some(-1000.), right: Some(1000.) });
        let floor2 = g2.face(PerspectiveFace::Floor, p(400., 500.), 800.).unwrap();
        let [f0, f1, f2, f3] = [p(0., 0.), p(200., 0.), p(200., 200.), p(0., 200.)].map(|q| floor2.map(q).unwrap());
        near(f0, p(400., 500.));
        assert!((f1.y - f3.y).abs() < 1e-3 && ((f1.x + f3.x) * 0.5 - 400.).abs() < 1e-3);
        assert!((f2.x - 400.).abs() < 1e-3 && f2.y < f1.y && f2.y > 300.);

        for (face, vp_x) in [(PerspectiveFace::Left, -600.0f32), (PerspectiveFace::Right, 1400.0f32)] {
            let wall = g2.face(face, p(400., 400.), 800.).unwrap();
            let [w0, w1, w2, w3] = [p(0., 0.), p(200., 0.), p(200., 200.), p(0., 200.)].map(|q| wall.map(q).unwrap());
            near(w0, p(400., 400.));
            near(w3, p(400., 600.));
            assert!((w1.x - w2.x).abs() < 1e-3, "2-pt wall back edge stays vertical");
            let ratio = (w2.y - w1.y) / (w3.y - w0.y);
            let expected = 1. / (1. + 200. / (1000. * 2.0f32.sqrt()));
            assert!((ratio - expected).abs() < 1e-3);
            let top_on_horizon = w0.x + (300. - w0.y) * (w1.x - w0.x) / (w1.y - w0.y);
            assert!((top_on_horizon - vp_x).abs() < 0.1);
        }

        let iso = Perspective::preset(PerspectivePreset::Isometric, p(800., 600.), None);
        for face in PerspectiveFace::ALL {
            let m = iso.face(face, p(400., 300.), 800.).unwrap();
            let [a, b, c, d] = [p(0., 0.), p(100., 0.), p(100., 100.), p(0., 100.)].map(|q| m.map(q).unwrap());
            for (u, v) in [(a, b), (b, c), (c, d), (d, a)] {
                assert!((u.distance(v) - 100.).abs() < 1e-3, "isometric {face:?} side length");
            }
        }
    }
    #[test]
    fn perspective_wheel_maps_to_editable_ellipse_tangent_to_all_four_sides() {
        use crate::authored::vector::{ItemId, LiveShape, PathGeometry, PathItem, ShapeKind, Style, Subpath, Anchor};
        let g2 = Perspective::new(Affine::translation(p(400., 300.)), PerspectivePoints::Two { left: Some(-900.), right: Some(1100.) });
        let g3 = Perspective::preset(PerspectivePreset::ThreePoint, p(800., 600.), None);
        let iso = Perspective::preset(PerspectivePreset::Isometric, p(800., 600.), None);
        let cases = [
            ("2pt left wall", g2, PerspectiveFace::Left, p(450., 420.)),
            ("2pt floor", g2, PerspectiveFace::Floor, p(400., 460.)),
            ("3pt right wall", g3, PerspectiveFace::Right, p(380., 320.)),
            ("isometric floor", iso, PerspectiveFace::Floor, p(400., 300.)),
        ];
        for (name, guide, face, start) in cases {
            let map = guide.face(face, start, 800.).unwrap();
            let flat = LiveShape { kind: ShapeKind::Ellipse, center: [80., 80.], size: [160., 160.], rotation: 0. };
            let (geom, live) = flat.projected(map, 0.25).unwrap();
            let ellipse = live.expect("wheel stays an editable Ellipse");
            assert_eq!(ellipse.kind, ShapeKind::Ellipse, "{name}");
            let dummy = PathItem::new(
                ItemId(1),
                std::sync::Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([0., 0.]), Anchor::corner([1., 0.])], false)]).unwrap()),
                std::sync::Arc::new(Style::new(Vec::new())),
            );
            let item = dummy.with_shape(ellipse).unwrap();
            assert_eq!(item.shape.as_deref(), Some(&ellipse), "{name}: with_shape preserves Ellipse");
            assert_eq!(item.geometry.as_ref(), &geom, "{name}: returned geometry matches Ellipse");

            let quad = [[0., 0.], [160., 0.], [160., 160.], [0., 160.]].map(|q| map.map_f64(q).unwrap());
            let mut pts = Vec::new();
            for seg in geom.segments() { seg.flatten(0.02, |q, _| pts.push(q)); }
            let [cx, cy] = ellipse.center;
            let [rx, ry] = ellipse.size.map(|v| v * 0.5);
            let (sin, cos) = ellipse.rotation.sin_cos();
            let signed_dist_edge = |a: [f64; 2], b: [f64; 2], q: [f64; 2]| {
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                let l = dx.hypot(dy);
                ((q[0] - a[0]) * dy - (q[1] - a[1]) * dx) / l
            };
            for i in 0..4 {
                let (a, b) = (quad[i], quad[(i + 1) % 4]);
                let sign = signed_dist_edge(a, b, [cx, cy]).signum();
                let mut min_d = f64::INFINITY;
                for k in 0..720 {
                    let ang = std::f64::consts::TAU * f64::from(k) / 720.;
                    let (lx, ly) = (rx * ang.cos(), ry * ang.sin());
                    let q = [cx + lx * cos - ly * sin, cy + lx * sin + ly * cos];
                    let d = signed_dist_edge(a, b, q) * sign;
                    assert!(d >= -1e-2, "{name}: ellipse crosses edge {i} by {d}");
                    min_d = min_d.min(d);
                }
                assert!(min_d.abs() < 0.05, "{name}: ellipse must touch edge {i}, min gap {min_d}");
            }
            assert!(pts.len() >= 16);
        }
    }
    #[test]
    fn perspective_rounded_rectangle_maps_straight_sides_and_splits_corners_without_handles() {
        use crate::authored::vector::{LiveShape, ShapeKind};
        let g2 = Perspective::preset(PerspectivePreset::TwoPoint, p(800., 600.), None);
        let map = g2.face(PerspectiveFace::Floor, p(400., 480.), 800.).unwrap();
        let sharp = LiveShape { kind: ShapeKind::Rectangle { radii: [0.; 4] }, center: [80., 60.], size: [160., 120.], rotation: 0. };
        let (sharp_geom, sharp_live) = sharp.projected(map, 0.25).unwrap();
        assert!(sharp_live.is_none());
        assert_eq!(sharp_geom.anchor_count(), 4);
        assert!(sharp_geom.segments().all(|s| s.is_line()));

        let rounded = LiveShape { kind: ShapeKind::Rectangle { radii: [20.; 4] }, center: [80., 60.], size: [160., 120.], rotation: 0. };
        let (round_geom, round_live) = rounded.projected(map, 0.25).unwrap();
        assert!(round_live.is_none());
        assert!(round_geom.anchor_count() > 8, "rounded corners are subdivided");
        assert!(round_geom.segments().all(|s| s.is_line()), "never maps Bezier handles as points");
        let flat_geom = rounded.geometry().unwrap();
        for seg in flat_geom.segments() {
            if !seg.is_line() {
                for step in 1..10 {
                    let exact = map.map_f64(seg.point(f64::from(step) / 10.)).unwrap();
                    let min_dist = round_geom.segments().map(|s| {
                        let (dx, dy) = (s.to[0] - s.from[0], s.to[1] - s.from[1]);
                        let t = (((exact[0] - s.from[0]) * dx + (exact[1] - s.from[1]) * dy) / (dx * dx + dy * dy).max(1e-18)).clamp(0., 1.);
                        (exact[0] - (s.from[0] + dx * t)).hypot(exact[1] - (s.from[1] + dy * t))
                    }).fold(f64::INFINITY, f64::min);
                    assert!(min_dist <= 0.3, "split rounded corner stayed within tolerance, got {min_dist}");
                }
            }
        }
    }
    #[test]
    fn perspective_face_choosing_covers_every_preset_diagonals_rays_edge_on_and_off() {
        let page = p(800., 600.);
        for preset in [PerspectivePreset::OnePoint, PerspectivePreset::TwoPoint, PerspectivePreset::ThreePoint, PerspectivePreset::Isometric] {
            let guide = Perspective::preset(preset, page, None);
            let start = p(260., 440.);
            let floor_drag = match preset {
                PerspectivePreset::OnePoint => p(80., 60.),
                _ => p(-80., 80.),
            };
            let right_drag = match preset {
                PerspectivePreset::OnePoint => p(80., 60.),
                _ => p(80., -60.),
            };
            let straight_cases = [
                ("floor tile", PerspectiveFace::Floor, floor_drag),
                ("left window", PerspectiveFace::Left, p(80., -60.)),
                ("right door", PerspectiveFace::Right, right_drag),
            ];
            for (name, face, local) in straight_cases {
                let map = guide.face(face, start, page.x).unwrap();
                let end = map.map(local).unwrap();
                assert_eq!(guide.face_for_drag(start, end, page.x, false, None), Some(face), "{preset:?} {name}");
            }
            for face in PerspectiveFace::ALL {
                let map = guide.face(face, start, page.x).unwrap();
                for local in [p(80., 80.), p(80., -80.)] {
                    let diag = map.map(local).unwrap();
                    assert_eq!(guide.face_for_drag(start, diag, page.x, true, None), Some(face), "{preset:?} 1:1 diagonal {face:?} {local:?}");
                }
            }
        }
        let g2 = Perspective::preset(PerspectivePreset::TwoPoint, page, None);
        let start = p(400., 450.);
        let on_upright = p(400., 350.);
        assert_eq!(g2.face_for_drag(start, on_upright, page.x, false, Some(PerspectiveFace::Left)), Some(PerspectiveFace::Left), "on a ray keeps last face");
        assert_eq!(g2.face_for_drag(start, on_upright, page.x, false, Some(PerspectiveFace::Right)), Some(PerspectiveFace::Right), "on a ray keeps last face");
        assert_eq!(g2.face_for_drag(start, on_upright, page.x, true, None), Some(PerspectiveFace::Floor), "1:1 along vertical picks Floor square diagonal");

        assert!(g2.face(PerspectiveFace::Floor, p(400., 300.), page.x).is_none(), "Floor is edge-on at the horizon");
        let mut one_dir = g2;
        one_dir.off.set(0, true);
        one_dir.off.set(1, true);
        assert_eq!(one_dir.face_for_drag(start, p(500., 380.), page.x, false, None), None, "fewer than two directions draws flat");
    }
    #[test]
    fn perspective_face_holds_end_at_horizon_while_wall_window_crosses_eye_level() {
        let page = p(800., 600.);
        let g2 = Perspective::preset(PerspectivePreset::TwoPoint, page, None);
        let start = p(400., 460.);
        let floor = g2.face(PerspectiveFace::Floor, start, page.x).unwrap();
        let (c0, c1) = Perspective::fit_face_rect(floor, start, p(460., 120.), |e| (Point::default(), e)).unwrap();
        let rect = Rect { min: p(c0.x.min(c1.x), c0.y.min(c1.y)), max: p(c0.x.max(c1.x), c0.y.max(c1.y)) };
        assert!(floor.covers(rect), "clamped floor stays covered");
        for corner in rect.corners() {
            let mapped = floor.map(corner).unwrap();
            assert!(mapped.y > 300., "every floor corner stays below the horizon, got {mapped:?}");
        }
        let end_mapped = floor.map(c1).unwrap();
        assert!(end_mapped.y < 305., "clamped end holds just short of the horizon, got {end_mapped:?}");

        let wall = g2.face(PerspectiveFace::Left, p(400., 420.), page.x).unwrap();
        let (w0, w1) = Perspective::fit_face_rect(wall, p(400., 420.), p(280., 180.), |e| (Point::default(), e)).unwrap();
        let wrect = Rect { min: p(w0.x.min(w1.x), w0.y.min(w1.y)), max: p(w0.x.max(w1.x), w0.y.max(w1.y)) };
        assert!(wall.covers(wrect));
        near(wall.map(w1).unwrap(), p(280., 180.));
    }
    #[test]
    fn perspective_crop_and_stretch_keep_eye_guide_on_picture() {
        let page = p(800., 600.);
        let g1 = Perspective::preset(PerspectivePreset::OnePoint, page, None);
        let start = p(400., 480.);
        let before_map = g1.face(PerspectiveFace::Floor, start, page.x).unwrap();
        let square = [p(0., 0.), p(150., 0.), p(150., 150.), p(0., 150.)];
        let before: Vec<_> = square.into_iter().map(|q| before_map.map(q).unwrap()).collect();

        for (name, affine, new_w) in [
            ("crop", Affine::translation(p(-120., -80.)), 520.),
            ("stretch", Affine([1.7, 0.15, -0.1, 0.65, 40., -20.]), 1360.),
        ] {
            let moved = g1.transformed(affine);
            let after_map = moved.face(PerspectiveFace::Floor, affine.map(start), new_w).unwrap();
            for (orig, q) in before.iter().zip(square) {
                near(after_map.map(q).unwrap(), affine.map(*orig));
            }
            assert_eq!(moved.eye, g1.eye, "{name}: eye stays in guide units");
        }
    }
    #[test]
    fn perspective_lens_reads_scales_about_center_and_recovers_invalid_points() {
        let page = p(800., 600.);
        let g1 = Perspective::preset(PerspectivePreset::OnePoint, page, None);
        assert!((g1.lens_mm(page).unwrap() - 43.27 * 1.2).abs() < 0.05);
        let floor_before = g1.face(PerspectiveFace::Floor, p(400., 480.), page.x).unwrap().map(p(120., 120.)).unwrap();
        let g1_wide = g1.with_lens(24., page);
        assert_eq!(g1_wide.place, g1.place);
        assert_eq!(g1_wide.points, g1.points);
        assert!((g1_wide.lens_mm(page).unwrap() - 24.).abs() < 0.05);
        let floor_after = g1_wide.face(PerspectiveFace::Floor, p(400., 480.), page.x).unwrap().map(p(120., 120.)).unwrap();
        assert!(floor_before.distance(floor_after) > 10., "1-point Lens changes square depth without moving the point");

        let g2 = Perspective::preset(PerspectivePreset::TwoPoint, page, None);
        let cropped = g2.transformed(Affine::translation(p(-200., -150.)));
        assert!((cropped.lens_mm(p(400., 300.)).unwrap() - g2.lens_mm(page).unwrap() * 2.).abs() < 0.1, "crop halves diagonal so Lens doubles");
        let resized = g2.transformed(Affine([2., 0., 0., 2., 0., 0.]));
        assert!((resized.lens_mm(p(1600., 1200.)).unwrap() - g2.lens_mm(page).unwrap()).abs() < 0.05, "resize keeps Lens unchanged");
        assert!(Perspective::preset(PerspectivePreset::Isometric, page, None).lens_mm(page).is_none());

        let g3 = Perspective::preset(PerspectivePreset::ThreePoint, page, None);
        let cam_before = g3.camera(page.x).unwrap();
        let center_doc = g3.place.map(cam_before.center);
        let g3_long = g3.with_lens(85., page);
        assert!(g3_long.validate().is_ok());
        assert!((g3_long.lens_mm(page).unwrap() - 85.).abs() < 0.05);
        let cam_after = g3_long.camera(page.x).unwrap();
        near(g3_long.place.map(cam_after.center), center_doc);
        let ratio = cam_after.d / cam_before.d;
        for (a, b) in g3.targets().into_iter().zip(g3_long.targets()) {
            let (PerspectiveTarget::Point(pa), PerspectiveTarget::Point(pb)) = (a, b) else { panic!("expected 3 points") };
            near(pb, Point { x: center_doc.x + (pa.x - center_doc.x) * ratio, y: center_doc.y + (pa.y - center_doc.y) * ratio });
        }

        let bad_two = Perspective::new(Affine::translation(p(400., 300.)), PerspectivePoints::Two { left: Some(50.), right: Some(250.) });
        assert!(bad_two.lens_mm(page).is_none());
        let fixed_two = bad_two.with_lens(50., page);
        assert!(fixed_two.validate().is_ok());
        assert!((fixed_two.lens_mm(page).unwrap() - 50.).abs() < 0.05);

        let bad_three = Perspective::new(Affine::translation(p(400., 150.)), PerspectivePoints::Three { left: Some(-600.), right: Some(1200.), upright: Some(p(0., 300.)) });
        assert!(bad_three.lens_mm(page).is_none());
        let fixed_three = bad_three.with_lens(35., page);
        assert!(fixed_three.validate().is_ok());
        assert!((fixed_three.lens_mm(page).unwrap() - 35.).abs() < 0.05);
        assert!(fixed_three.turn_angle(page.x).unwrap() > 50f32.to_radians(), "preserves side turn when recovering upright");
    }
    #[test]
    fn perspective_turn_holds_camera_makes_sides_parallel_and_clamps_to_ninety() {
        let page = p(800., 600.);
        let mut g3 = Perspective::preset(PerspectivePreset::ThreePoint, page, None);
        g3.off.set(0, true);
        let cam0 = g3.camera(page.x).unwrap();
        let lens0 = g3.lens_mm(page).unwrap();
        assert!((g3.turn_angle(page.x).unwrap() - std::f32::consts::FRAC_PI_4).abs() < 1e-4);

        let g30 = g3.with_turn(30f32.to_radians(), page.x);
        assert!(g30.validate().is_ok());
        let cam30 = g30.camera(page.x).unwrap();
        assert!((cam30.eye - cam0.eye).abs() < 1e-2 && (cam30.d - cam0.d).abs() < 1e-2);
        near(cam30.center, cam0.center);
        assert!((g30.lens_mm(page).unwrap() - lens0).abs() < 0.05);
        let PerspectivePoints::Three { left: Some(l), right: Some(r), .. } = g30.points else { panic!() };
        assert!((l - (cam0.center.x - cam0.eye / 30f32.to_radians().tan())).abs() < 0.1);
        assert!((r - (cam0.center.x + cam0.eye * 30f32.to_radians().tan())).abs() < 0.1);
        assert!(g30.off.contains(0) && !g30.off.contains(1));

        let at0 = g3.with_turn(0., page.x);
        assert!(matches!(at0.points, PerspectivePoints::Three { left: None, right: Some(r), .. } if (r - cam0.center.x).abs() < 1e-3));
        assert!((at0.lens_mm(page).unwrap() - lens0).abs() < 0.05);
        assert_eq!(at0.turn_angle(page.x), Some(0.));
        assert_eq!(g3.with_turn(-20f32.to_radians(), page.x), at0);

        let at90 = g3.with_turn(FRAC_PI_2, page.x);
        assert!(matches!(at90.points, PerspectivePoints::Three { left: Some(l), right: None, .. } if (l - cam0.center.x).abs() < 1e-3));
        assert!((at90.lens_mm(page).unwrap() - lens0).abs() < 0.05);
        assert!((at90.turn_angle(page.x).unwrap() - FRAC_PI_2).abs() < 1e-4);
        assert_eq!(g3.with_turn(110f32.to_radians(), page.x), at90);
        assert!(at0.off.contains(0) && at90.off.contains(0));
        assert!(Perspective::preset(PerspectivePreset::OnePoint, page, None).turn_angle(page.x).is_none());
    }
    #[test]
    fn perspective_station_point_sits_at_d_and_only_changes_lens() {
        let page = p(800., 600.);
        let g2 = Perspective::preset(PerspectivePreset::TwoPoint, page, None);
        let cam = g2.camera(page.x).unwrap();
        let sp = g2.station_point(page.x).unwrap();
        near(sp, p(400., 300. + cam.eye));
        let turn_before = g2.turn_angle(page.x).unwrap();
        let moved = g2.move_station(sp, p(sp.x + 250., sp.y - 300.), page);
        assert!((moved.turn_angle(page.x).unwrap() - turn_before).abs() < 1e-4, "horizontal motion leaves Turn unchanged");
        near(moved.station_point(page.x).unwrap(), p(400., sp.y - 300.));
        assert!(moved.lens_mm(page).unwrap() < g2.lens_mm(page).unwrap());

        let g3 = Perspective::preset(PerspectivePreset::ThreePoint, page, None);
        let sp3 = g3.station_point(page.x).unwrap();
        let center3 = g3.place.map(g3.camera(page.x).unwrap().center);
        let moved3 = g3.move_station(sp3, p(sp3.x, sp3.y - 120.), page);
        near(moved3.place.map(moved3.camera(page.x).unwrap().center), center3);
        near(moved3.station_point(page.x).unwrap(), p(sp3.x, sp3.y - 120.));
    }
    #[test]
    fn perspective_match_picture_solves_pairs_parallel_tilted_and_single_direction() {
        let page = p(800., 600.);
        assert!(match_edges_coincide([p(100., 200.), p(300., 200.)], [p(400., 202.), p(600., 201.)], 8.));
        assert!(!match_edges_coincide([p(100., 200.), p(300., 200.)], [p(100., 240.), p(300., 240.)], 8.));

        let t_left = match_pair([p(200., 400.), p(0., 350.)], [p(200., 200.), p(0., 250.)], page.x).unwrap();
        let PerspectiveTarget::Point(vp_l) = t_left else { panic!() };
        near(vp_l, p(-200., 300.));

        let (one, slots1) = Perspective::from_matched(&[t_left], page, None).unwrap();
        assert_eq!(one.active_preset(), PerspectivePreset::OnePoint);
        assert!(one.shown_angle().abs() < 1e-5, "single pair sets a level horizon");
        assert_eq!(slots1, [Some(0), None, None]);
        assert_eq!(one.targets()[0], PerspectiveTarget::Point(vp_l));

        let t_right = match_pair([p(600., 400.), p(800., 340.)], [p(600., 160.), p(800., 180.)], page.x).unwrap();
        let PerspectiveTarget::Point(vp_r) = t_right else { panic!() };
        let (two, slots2) = Perspective::from_matched(&[t_left, t_right], page, None).unwrap();
        assert_eq!(two.active_preset(), PerspectivePreset::TwoPoint);
        assert_eq!(slots2, [Some(0), Some(1), None]);
        let (PerspectiveTarget::Point(l2), PerspectiveTarget::Point(r2)) = (two.targets()[0], two.targets()[1]) else { panic!() };
        near(l2, vp_l);
        near(r2, vp_r);
        assert!(two.shown_angle().abs() > 0.01, "two points at different heights tilt the horizon");

        let t_par = match_pair([p(100., 200.), p(300., 240.)], [p(100., 300.), p(300., 340.)], page.x).unwrap();
        assert!(matches!(t_par, PerspectiveTarget::Parallel(_)));
        assert!(Perspective::from_matched(&[t_par], page, None).is_none());
        assert!(Perspective::from_matched(&[t_par, t_par], page, None).is_none());

        let (par_tilted, _) = Perspective::from_matched(&[t_par, t_left], page, None).unwrap();
        assert_eq!(par_tilted.active_preset(), PerspectivePreset::OnePoint);
        assert!(matches!(par_tilted.points, PerspectivePoints::Two { left: Some(_), right: None } | PerspectivePoints::Two { left: None, right: Some(_) }), "parallel side stays Two");
        assert!(par_tilted.turn_angle(page.x).is_some());
        let PerspectiveTarget::Point(tp0) = par_tilted.targets()[0] else { panic!() };
        near(tp0, vp_l);
        assert!((par_tilted.shown_angle() - (40f32).atan2(200.)).abs() < 1e-4, "parallel pair gives horizon slope");

        let t_up = match_pair([p(300., 100.), p(340., 300.)], [p(500., 100.), p(460., 300.)], page.x).unwrap();
        let PerspectiveTarget::Point(vp_u) = t_up else { panic!() };
        let (three, slots3) = Perspective::from_matched(&[t_left, t_right, t_up], page, None).unwrap();
        assert_eq!(three.active_preset(), PerspectivePreset::ThreePoint);
        assert_eq!(slots3, [Some(0), Some(1), Some(2)]);
        let PerspectiveTarget::Point(u3) = three.targets()[2] else { panic!() };
        near(u3, vp_u);

        let (tower, _) = Perspective::from_matched(&[t_left, t_par, t_up], page, None).unwrap();
        assert_eq!(tower.active_preset(), PerspectivePreset::TwoPoint, "1 side point + 1 parallel + upright reads 2 points");

        let off_mid_up = PerspectiveTarget::Point(p(620., 1100.));
        let (only_up, up_slots) = Perspective::from_matched(&[off_mid_up], page, Some((three, 2))).unwrap();
        assert_eq!(up_slots, [Some(2), None, None]);
        assert_eq!(only_up.place, three.place, "single Upright keeps horizon and side points");
        let PerspectiveTarget::Point(ou) = only_up.targets()[2] else { panic!() };
        near(ou, p(620., 1100.));

        let moved_right = PerspectiveTarget::Point(p(1100., 180.));
        let (only_right, r_slots) = Perspective::from_matched(&[moved_right], page, Some((three, 1))).unwrap();
        assert_eq!(r_slots, [Some(1), None, None]);
        let (PerspectiveTarget::Point(ol), PerspectiveTarget::Point(or), PerspectiveTarget::Point(ou2)) =
            (only_right.targets()[0], only_right.targets()[1], only_right.targets()[2]) else { panic!() };
        near(ol, vp_l);
        near(or, p(1100., 180.));
        near(ou2, vp_u);
    }
    #[test]
    fn perspective_grid_map_cutoff_corner_move_marked_square_and_line_budget() {
        let page = p(800., 600.);
        let bounds = Rect { min: Point::default(), max: page };
        let g2 = Perspective::preset(PerspectivePreset::TwoPoint, page, None)
            .with_grid_face(Some(PerspectiveFace::Floor), page)
            .with_grid_size_px(64., page.x);
        assert!((g2.grid_size_px(page.x).unwrap() - 64.).abs() < 1e-2);
        let lines = g2.grid_lines(bounds, page.x, 1.);
        assert!(!lines.is_empty());
        assert!(lines.iter().any(|(a, _)| *a == 0) && lines.iter().any(|(a, _)| *a == 1));
        let frame = g2.grid_frame(page.x, 1.).unwrap();
        for &(axis, [a, b]) in &lines {
            assert!(a.y > 300. && b.y > 300., "floor grid stops before the horizon");
            let const_axis = 1 - axis;
            for pt in [a, b] {
                let xy = [f64::from(pt.x), f64::from(pt.y)];
                let fl = frame.to_flat(xy, 1.).unwrap();
                let k = (fl[const_axis] / frame.size).round();
                assert!(frame.line_margin_at(const_axis, k, xy, 1.) >= -1e-4);
            }
        }

        let map0 = g2.grid_map(page.x).unwrap();
        let s0 = g2.grid.unwrap().size;
        let next_corner = map0.map(p(s0 * 2., s0)).unwrap();
        let moved = g2.move_grid_corner(next_corner, page.x, 1.);
        near(moved.grid_corner().unwrap(), next_corner);
        assert!(moved.grid_size_px(page.x).unwrap() < 64., "squares shrink toward the horizon");
        let map1 = moved.grid_map(page.x).unwrap();
        let s1 = moved.grid.unwrap().size;
        near(map1.map(p(s1, s1)).unwrap(), map0.map(p(s0 * 3., s0 * 2.)).unwrap());
        let moved_lines = moved.grid_lines(bounds, page.x, 1.);
        assert_eq!(moved_lines.len(), lines.len(), "moving corner keeps the same drawn lines");
        for ((a0, [p0, q0]), (a1, [p1, q1])) in lines.iter().zip(&moved_lines) {
            assert_eq!(a0, a1);
            assert!((p0.distance(*p1) < 0.25 && q0.distance(*q1) < 0.25) || (p0.distance(*q1) < 0.25 && q0.distance(*p1) < 0.25), "cutoff stays fixed when moving corner");
        }

        let held_floor = g2.move_grid_corner(p(400., 302.), page.x, 1.);
        let held_corner = held_floor.grid_corner().unwrap();
        assert!(held_corner.y > 305., "near horizon on floor side stays held off horizon");
        let cxy = [f64::from(held_corner.x), f64::from(held_corner.y)];
        let [cu, cv] = frame.to_flat(cxy, 1.).unwrap();
        assert!(frame.line_drawn_at(0, cu / frame.size, cxy, 1.) && frame.line_drawn_at(1, cv / frame.size, cxy, 1.));

        let held_ceil = g2.move_grid_corner(p(400., 298.), page.x, 1.);
        assert!(held_ceil.grid_corner().unwrap().y < 295., "past horizon stays held off on ceiling side");
        let ceil = g2.move_grid_corner(p(400., 75.), page.x, 1.);
        near(ceil.grid_corner().unwrap(), p(400., 75.));
        assert!((ceil.grid_size_px(page.x).unwrap() - 64.).abs() < 0.2, "mirrored ceiling keeps real size");
        let ceil_lines = ceil.grid_lines(bounds, page.x, 1.);
        assert!(!ceil_lines.is_empty() && ceil_lines.iter().all(|(_, [a, b])| a.y < 300. && b.y < 300.), "ceiling grid lies above horizon");

        let no_cam = Perspective::new(Affine::translation(p(400., 300.)), PerspectivePoints::Two { left: Some(50.), right: Some(250.) })
            .with_grid_face(Some(PerspectiveFace::Floor), page);
        assert!(no_cam.camera(page.x).is_none());
        let start = p(400., 480.);
        let end = p(560., 420.);
        let marked = no_cam.mark_square(start, end, page.x, 1.).unwrap();
        assert!(marked.has_square_mark(PerspectiveFace::Floor));
        let face_map = marked.face(PerspectiveFace::Floor, start, page.x).unwrap();
        let end_flat = face_map.inverse().unwrap().map(end).unwrap();
        assert!((end_flat.x.abs() - end_flat.y.abs()).abs() < 1e-2, "marked square feeds directly into face() so 1:1 matches it");
        let marked_off = marked.with_grid_face(None, page);
        assert_eq!(marked_off.squares, marked.squares, "marked square survives turning grid off");

        let affine = Affine([1.2, 0.1, -0.05, 0.85, -40., 30.]);
        let stretched = g2.transformed(affine);
        let p_before = g2.grid_map(page.x).unwrap().map(p(s0, s0)).unwrap();
        let p_after = stretched.grid_map(page.x).unwrap().map(p(stretched.grid.unwrap().size, stretched.grid.unwrap().size)).unwrap();
        near(p_after, affine.map(p_before));

        let iso = Perspective::preset(PerspectivePreset::Isometric, page, None)
            .with_grid_face(Some(PerspectiveFace::Floor), page)
            .with_grid_size_px(40., page.x);
        assert!(!iso.grid_lines(bounds, page.x, 1.).is_empty());
        assert!(iso.grid_lines(bounds, page.x, 12.).is_empty(), "parallel grid hides when zoomed below 4 px");

        let big = p(4000., 4000.);
        let small_grid = Perspective::preset(PerspectivePreset::TwoPoint, big, None)
            .with_grid_face(Some(PerspectiveFace::Floor), big)
            .with_grid_size_px(24., big.x);
        let big_bounds = Rect { min: Point::default(), max: big };
        let zoomed_out = small_grid.grid_lines(big_bounds, big.x, 5.);
        assert!(zoomed_out.len() < 400, "small grid on 4000x4000 page zoomed out stays bounded: {}", zoomed_out.len());
        let pan_slice = Rect { min: p(1200., 2200.), max: p(2400., 3000.) };
        let zoomed_in = small_grid.grid_lines(pan_slice, big.x, 1.);
        assert!(zoomed_in.len() < 400, "small grid on 4000x4000 page zoomed in stays bounded: {}", zoomed_in.len());
    }
    #[test]
    fn perspective_grid_carry_square_mark_lifetime_and_snapping() {
        let page = p(800., 600.);
        let mut base = Perspective::preset(PerspectivePreset::TwoPoint, page, None)
            .with_grid_face(Some(PerspectiveFace::Floor), page)
            .with_grid_size_px(60., page.x);
        base.grid.as_mut().unwrap().snap = true;
        let corner0 = base.grid_corner().unwrap();
        let marked = base.mark_square(p(400., 480.), p(540., 440.), page.x, 1.).unwrap();
        assert!(marked.has_square_mark(PerspectiveFace::Floor));
        let mark_val = marked.squares;
        let px0 = marked.grid_size_px(page.x).unwrap();

        for preset in [PerspectivePreset::OnePoint, PerspectivePreset::ThreePoint, PerspectivePreset::Isometric] {
            let switched = Perspective::preset(preset, page, Some(marked));
            assert_eq!(switched.squares, Perspective::DEFAULT_SQUARES, "preset {preset:?} resets marked squares");
            let g = switched.grid.expect("preset carries grid");
            assert_eq!(g.face, PerspectiveFace::Floor);
            assert!(g.snap, "preset preserves snap");
            assert!((switched.grid_size_px(page.x).unwrap() - px0).abs() < 0.5, "preset {preset:?} preserves px size at corner");
        }
        let one_carried = Perspective::preset(PerspectivePreset::OnePoint, page, Some(base));
        near(one_carried.grid_corner().unwrap(), corner0);
        assert!((one_carried.grid_size_px(page.x).unwrap() - 60.).abs() < 0.5);

        let moved_pt = marked.move_point(0, p(0., 300.), p(60., 300.), page, 9.);
        assert_eq!(moved_pt.squares, mark_val, "moving a point keeps marked square");
        let lensed = marked.with_lens(35., page);
        assert_eq!(lensed.squares, mark_val, "Lens keeps marked square");
        let turned = marked.with_turn(0.6, page.x);
        assert_eq!(turned.squares, mark_val, "Turn keeps marked square");
        let sp = marked.station_point(page.x).unwrap();
        let stationed = marked.move_station(sp, p(sp.x, sp.y + 40.), page);
        assert_eq!(stationed.squares, mark_val, "station point keeps marked square");

        let t_left = match_pair([p(200., 400.), p(0., 350.)], [p(200., 200.), p(0., 250.)], page.x).unwrap();
        let t_right = match_pair([p(600., 400.), p(800., 340.)], [p(600., 160.), p(800., 180.)], page.x).unwrap();
        let (matched_all, _) = Perspective::from_matched(&[t_left, t_right], page, None).unwrap();
        assert_eq!(matched_all.squares, Perspective::DEFAULT_SQUARES, "full match resets marked squares");
        let carried_match = matched_all.carry_grid(marked, page);
        assert_eq!(carried_match.grid.unwrap().face, PerspectiveFace::Floor);
        assert!(carried_match.grid.unwrap().snap);
        assert!((carried_match.grid_size_px(page.x).unwrap() - px0).abs() < 0.5, "carry_grid preserves px size");

        let (matched_one, _) = Perspective::from_matched(&[t_right], page, Some((marked, 1))).unwrap();
        assert_eq!(matched_one.squares, mark_val, "matching one direction keeps marked square");
        assert!(matched_one.grid.is_some());
        assert!((matched_one.grid_size_px(page.x).unwrap() - px0).abs() < 0.5, "single-direction match preserves grid px size");

        let probe = p(435., 490.);
        let snap = base.constraint(probe, Some((page.x, 1.)), 0.).unwrap();
        assert!(snap.has_grid_snap());
        let frame = base.grid_frame(page.x, 1.).unwrap();
        for (i, origin) in snap.choice_origins.iter().enumerate().take(2) {
            let [u, v] = frame.to_flat([f64::from(origin.x), f64::from(origin.y)], 1.).unwrap();
            let coord = if i == 0 { v } else { u };
            assert!((coord / frame.size - (coord / frame.size).round()).abs() < 1e-3, "grid choice {i} sits on grid line");
        }
        near(snap.choice_origins[2], probe);

        let crossing = base.snap_grid_crossing(probe, page.x, 1.).unwrap();
        let [cu, cv] = frame.to_flat([f64::from(crossing.x), f64::from(crossing.y)], 1.).unwrap();
        assert!((cu / frame.size - (cu / frame.size).round()).abs() < 1e-3);
        assert!((cv / frame.size - (cv / frame.size).round()).abs() < 1e-3);

        let dir0 = Perspective::target_direction(base.targets()[0], crossing).unwrap();
        let along = base.snap_grid_along(crossing, dir0, p(crossing.x + dir0.x * 100., crossing.y + dir0.y * 100.), page.x, 1.).unwrap();
        let [au, av] = frame.to_flat([f64::from(along.x), f64::from(along.y)], 1.).unwrap();
        assert!((au / frame.size - (au / frame.size).round()).abs() < 1e-3);
        assert!((av / frame.size - (av / frame.size).round()).abs() < 1e-3);
        let dir_up = Perspective::target_direction(base.targets()[2], crossing).unwrap();
        assert!(base.snap_grid_along(crossing, dir_up, p(crossing.x, crossing.y - 80.), page.x, 1.).is_none(), "non-grid direction does not snap");

        let past_cutoff = p(400., 302.);
        assert!(!base.constraint(past_cutoff, Some((page.x, 1.)), 0.).unwrap().has_grid_snap(), "past cutoff catches nothing");
        assert!(base.snap_grid_crossing(past_cutoff, page.x, 1.).is_none());
        assert!(base.snap_grid_along(past_cutoff, dir0, past_cutoff, page.x, 1.).is_none());

        let mut unsnapped = base;
        unsnapped.grid.as_mut().unwrap().snap = false;
        assert!(!unsnapped.constraint(probe, Some((page.x, 1.)), 0.).unwrap().has_grid_snap());
        assert!(unsnapped.snap_grid_crossing(probe, page.x, 1.).is_none());
    }

    #[test]
    fn perspective_grid_per_line_spacing_and_starting_place() {
        let seg_dist = |[a, b]: [Point; 2], [c, d]: [Point; 2]| -> f32 {
            let pt_seg = |q: Point, u: Point, v: Point| -> f32 {
                let (dx, dy) = (v.x - u.x, v.y - u.y);
                let len2 = dx * dx + dy * dy;
                let t = if len2 > 1e-9 { ((q.x - u.x) * dx + (q.y - u.y) * dy) / len2 } else { 0. }.clamp(0., 1.);
                q.distance(p(u.x + dx * t, u.y + dy * t))
            };
            pt_seg(a, c, d).min(pt_seg(b, c, d)).min(pt_seg(c, a, b)).min(pt_seg(d, a, b))
        };
        let check_neighbors = |guide: Perspective, page: Point, tag: &str| {
            let bounds = Rect { min: p(0., 0.), max: page };
            let lines = guide.grid_lines(bounds, page.x, 1.);
            for axis in 0..2 {
                let segs: Vec<[Point; 2]> = lines.iter().filter(|(a, _)| *a == axis).map(|(_, s)| *s).collect();
                assert!(segs.len() >= 2, "{tag} axis {axis}: expected drawn lines");
                for pair in segs.windows(2) {
                    let gap = seg_dist(pair[0], pair[1]);
                    assert!(gap >= 3.9, "{tag} axis {axis}: neighbor gap {gap:.2} px < 4 px between {:?} and {:?}", pair[0], pair[1]);
                }
            }
            lines
        };

        let page1440 = p(1440., 960.);
        let one = Perspective::preset(PerspectivePreset::OnePoint, page1440, None)
            .with_grid_face(Some(PerspectiveFace::Floor), page1440);
        let one_corner = one.grid_corner().unwrap();
        near(one_corner, p(720., 840.));
        assert!((one.grid_size_px(page1440.x).unwrap() - 160.).abs() < 0.5);
        assert!(one_corner.distance(p(720., 480.)) > 100.);

        let one_lines = check_neighbors(one, page1440, "1pt floor 1440");
        let row_min_y = one_lines.iter().filter(|(a, _)| *a == 1).map(|(_, [x, y])| x.y.min(y.y)).fold(f32::INFINITY, f32::min);
        let mid_ray_min_y = one_lines.iter().filter(|(a, [x, y])| *a == 0 && (x.x - 720.).abs().min((y.x - 720.).abs()) < 150.)
            .map(|(_, [x, y])| x.y.min(y.y)).fold(f32::INFINITY, f32::min);
        let corner_ray_min_y = one_lines.iter().filter(|(a, [x, y])| *a == 0 && (x.x < 120. || y.x < 120.))
            .map(|(_, [x, y])| x.y.min(y.y)).fold(f32::INFINITY, f32::min);
        assert!(mid_ray_min_y > 480. && mid_ray_min_y < row_min_y - 10., "center rays reach closer to horizon than last row: mid={mid_ray_min_y} row={row_min_y}");
        assert!(corner_ray_min_y > mid_ray_min_y + 2., "corner rays stop earlier than center rays: corner={corner_ray_min_y} mid={mid_ray_min_y}");
        check_neighbors(one.with_grid_size_px(32., page1440.x), page1440, "1pt floor 1440 dense");

        let mut one_snap = one;
        one_snap.grid.as_mut().unwrap().snap = true;
        let frame = one_snap.grid_frame(page1440.x, 1.).unwrap();
        let strip_y = (mid_ray_min_y + row_min_y) * 0.5;
        let strip = p(740., strip_y);
        let c = one_snap.constraint(strip, Some((page1440.x, 1.)), 0.).unwrap();
        assert!(c.choice_origins[0].distance(strip) > 1e-2, "depth stroke catches drawn ray in ray-only strip");
        near(c.choice_origins[1], strip);
        assert!(one_snap.snap_grid_crossing(strip, page1440.x, 1.).is_none(), "crossings need both directions");
        let dir0 = Perspective::target_direction(one_snap.targets()[0], strip).unwrap();
        assert!(one_snap.snap_grid_along(strip, dir0, strip, page1440.x, 1.).is_none(), "along-line crossings need both directions");
        let clamped = one_snap.move_grid_corner(strip, page1440.x, 1.).grid_corner().unwrap();
        let cxy = [f64::from(clamped.x), f64::from(clamped.y)];
        let [cu, cv] = frame.to_flat(cxy, 1.).unwrap();
        assert!(frame.line_drawn_at(0, cu / frame.size, cxy, 1.) && frame.line_drawn_at(1, cv / frame.size, cxy, 1.));
        assert!(clamped.y > strip.y, "corner handle cannot enter ray-only strip");

        let side = Perspective::preset(PerspectivePreset::OnePoint, page1440, None)
            .with_grid_face(Some(PerspectiveFace::Left), page1440);
        let side_c0 = side.grid_corner().unwrap();
        let side_px0 = side.grid_size_px(page1440.x).unwrap();
        let mirrored_side = p(page1440.x - side_c0.x, side_c0.y);
        let right_wall = side.move_grid_corner(mirrored_side, page1440.x, 1.);
        near(right_wall.grid_corner().unwrap(), mirrored_side);
        assert!((right_wall.grid_size_px(page1440.x).unwrap() - side_px0).abs() < 0.2, "mirrored side wall keeps size");
        let right_lines = right_wall.grid_lines(Rect { min: p(0., 0.), max: page1440 }, page1440.x, 1.);
        assert!(!right_lines.is_empty() && right_lines.iter().all(|(_, [a, b])| a.x > 720. && b.x > 720.), "right wall grid lies on pen's side");
        let back_left = right_wall.move_grid_corner(side_c0, page1440.x, 1.);
        near(back_left.grid_corner().unwrap(), side_c0);
        assert!((back_left.grid_size_px(page1440.x).unwrap() - side_px0).abs() < 0.2);
        let left_lines = back_left.grid_lines(Rect { min: p(0., 0.), max: page1440 }, page1440.x, 1.);
        assert!(!left_lines.is_empty() && left_lines.iter().all(|(_, [a, b])| a.x < 720. && b.x < 720.), "left wall grid lies back on pen's side");

        for (preset, name) in [(PerspectivePreset::OnePoint, "1pt"), (PerspectivePreset::TwoPoint, "2pt"), (PerspectivePreset::ThreePoint, "3pt")] {
            for face in PerspectiveFace::ALL {
                let g = Perspective::preset(preset, page1440, None).with_grid_face(Some(face), page1440);
                check_neighbors(g, page1440, &format!("{name} {face:?}"));
            }
        }

        for (size_page, floor_px, wall_px) in [(p(90., 60.), 10., 5.), (p(3600., 2400.), 400., 200.)] {
            let pf = Perspective::preset(PerspectivePreset::TwoPoint, size_page, None)
                .with_grid_face(Some(PerspectiveFace::Floor), size_page);
            near(pf.grid_corner().unwrap(), p(size_page.x * 0.5, size_page.y * 0.875));
            assert!((pf.grid_size_px(size_page.x).unwrap() - floor_px).abs() < 0.5);
            for face in [PerspectiveFace::Left, PerspectiveFace::Right] {
                let pw = Perspective::preset(PerspectivePreset::TwoPoint, size_page, None)
                    .with_grid_face(Some(face), size_page);
                near(pw.grid_corner().unwrap(), p(size_page.x * 0.25, size_page.y * 0.75));
                assert!((pw.grid_size_px(size_page.x).unwrap() - wall_px).abs() < 0.5);
            }
            for face in PerspectiveFace::ALL {
                let iso = Perspective::preset(PerspectivePreset::Isometric, size_page, None)
                    .with_grid_face(Some(face), size_page);
                near(iso.grid_corner().unwrap(), p(size_page.x * 0.25, size_page.y * 0.75));
                assert!((iso.grid_size_px(size_page.x).unwrap() - wall_px).abs() < 0.5);
            }
        }
        let page = p(800., 600.);
        for face in [PerspectiveFace::Left, PerspectiveFace::Right] {
            let one_face = Perspective::preset(PerspectivePreset::OnePoint, page, None)
                .with_grid_face(Some(face), page);
            near(one_face.grid_corner().unwrap(), p(200., 450.));
            assert!((one_face.grid_size_px(page.x).unwrap() - 50.).abs() < 0.5);
        }
    }

    #[test]
    fn perspective_extra_points_locks_and_added_lines_behave_as_specified() {
        let page = p(800., 600.);
        let bounds = Rect { min: Point::default(), max: page };
        let g2 = Perspective::new(
            Affine::translation(p(400., 300.)),
            PerspectivePoints::Two { left: Some(-200.), right: Some(200.) },
        );
        let snapped = g2.snap_extra_point(p(206., 120.), 9.);
        near(snapped, p(200., 120.));
        let (g2, s4) = g2.add_extra_point(snapped).unwrap();
        let (g2, s5) = g2.add_extra_point(p(520., 140.)).unwrap();
        let (mut g2, s6) = g2.add_extra_point(p(640., 180.)).unwrap();
        assert_eq!([s4, s5, s6], [3, 4, 5]);
        assert!(g2.add_extra_point(p(100., 100.)).is_none(), "at most three extra points");

        g2.off.set(4, true);
        g2 = g2.toggle_lock(4).add_line(3, p(400., 400.)).unwrap().add_line(4, p(400., 400.)).unwrap();
        let after_del = g2.delete_point(3);
        assert!(after_del.extra[0].is_none() && after_del.extra[1].is_some() && after_del.extra[2].is_some());
        assert!(after_del.off.contains(4) && after_del.locked.contains(4), "deleting Point 4 preserves Point 5 off/lock");
        assert_eq!(after_del.line_count(), 1, "deleting Point 4 removes only Point 4's line");
        assert_eq!(after_del.lines[0].unwrap().slot, 4);
        assert_eq!(after_del.next_extra_slot(), Some(3), "reuses freed slot 4");

        let g3 = Perspective::preset(PerspectivePreset::ThreePoint, page, None);
        let PerspectiveTarget::Point(l3) = g3.targets()[0] else { panic!() };
        let up_dir = Perspective::target_direction(g3.targets()[2], l3).unwrap();
        let on_up = add(l3, up_dir, 180.);
        let perp = Point { x: -up_dir.y, y: up_dir.x };
        near(g3.snap_extra_point(add(on_up, perp, 5.), 9.), on_up);
        let (g3_extra, _) = g3.add_extra_point(p(500., 180.)).unwrap();
        let g3_lensed = g3_extra.with_lens(35., page);
        let PerspectiveTarget::Point(ex_after) = g3_lensed.target(3).unwrap() else { panic!() };
        near(ex_after, p(500., 180.));

        let locked = g2.toggle_lock(0);
        assert!(!locked.can_move_slot(0) && locked.can_move_slot(1));
        assert!(!locked.can_change_lens() && !locked.can_change_turn());
        assert!(!locked.can_match_picture(None) && !locked.can_match_picture(Some(0)) && locked.can_match_picture(Some(1)));
        assert_eq!(locked.move_point(0, p(200., 300.), p(100., 300.), page, 9.), locked);
        assert_eq!(locked.set_edge(0, p(400., 400.), p(300., 320.), Some(0), page.x, 1.), locked);
        assert_eq!(locked.with_lens(35., page), locked);
        assert_eq!(locked.with_turn(0.5, page.x), locked);
        assert!(Perspective::from_matched(&[PerspectiveTarget::Point(p(100., 300.))], page, Some((locked, 0))).is_none());
        let moved_horizon = locked.move_horizon(p(400., 300.), p(400., 360.), page, 9.);
        let PerspectiveTarget::Point(l_moved) = moved_horizon.target(0).unwrap() else { panic!() };
        near(l_moved, p(200., 360.));

        let far = Perspective::new(
            Affine::translation(p(400., 300.)),
            PerspectivePoints::Two { left: Some(-2400.), right: Some(2400.) },
        ).add_line(0, p(400., 500.)).unwrap();
        let [seg_a, seg_b] = far.line_segment(0, bounds).unwrap();
        let (ray_pt, ray_dir) = far.line_ray(0).unwrap();
        assert!(cross(sub(seg_a, ray_pt), ray_dir).abs() < 1e-2 && cross(sub(seg_b, ray_pt), ray_dir).abs() < 1e-2);

        let on_page = Perspective::new(
            Affine::translation(p(400., 300.)),
            PerspectivePoints::One { depth: 0. },
        ).add_line(0, p(500., 400.)).unwrap();
        let [pa, pb] = on_page.line_segment(0, bounds).unwrap();
        assert!(pa.x < 400. && pb.x > 400., "added line runs both ways past its point");
        let c_neg = on_page.constraint(p(300., 200.), None, 12.).unwrap();
        let c_pos = on_page.constraint(p(500., 400.), None, 12.).unwrap();
        assert!(!c_neg.is_perspective() && !c_pos.is_perspective(), "added line catches on both sides like a Straight ruler");
        assert!(on_page.constraint(p(100., 500.), None, 12.).unwrap().is_perspective(), "away from line uses perspective directions");

        let straight = Ruler::new(crate::authored::PortableId::random(), RulerGeometry::Straight { start: p(200., 204.), end: p(600., 204.), parallel: false });
        let persp = Ruler::new(crate::authored::PortableId::random(), RulerGeometry::Perspective(on_page));
        let chosen_straight = choose_ruler([persp, straight], p(305., 204.), 12., None).unwrap();
        assert!(chosen_straight.direction.unwrap().y.abs() < 1e-4, "closer Straight ruler beats added line");
        let chosen_line = choose_ruler([persp, straight], p(500., 400.), 12., None).unwrap();
        assert!((chosen_line.direction.unwrap().x.abs() - chosen_line.direction.unwrap().y.abs()).abs() < 1e-3, "added line wins when closer");

        let mut capped = on_page;
        for k in 1..MAX_PERSPECTIVE_LINES {
            capped = capped.add_line(0, p(400. + 80., 300. + 20. * k as f32)).unwrap();
        }
        assert_eq!(capped.line_count(), MAX_PERSPECTIVE_LINES);
        assert!(capped.add_line(0, p(200., 450.)).is_none(), "at most 12 added lines");
    }

    #[test]
    fn guide_curve_ellipse_and_fisheye_follow_subdivide_and_bound_curvature() {
        let oval = GuideCurve::Ellipse { center: p(200., 150.), axis_a: p(100., 0.), axis_b: p(0., 1.) };
        let t_top = oval.follow(None, p(200., 151.));
        assert!((t_top - std::f64::consts::FRAC_PI_2).abs() < 1e-6);
        let t_cross = oval.follow(Some(t_top), p(200., 149.));
        assert!((t_cross - t_top).abs() < 1e-6, "crossing center of 100x1 oval stays on top side: {t_cross} vs {t_top}");

        let mut t = oval.follow(None, p(300., 150.));
        for step in 1..=300 {
            let ang = f64::from(step) * (5. * std::f64::consts::PI / 300.);
            let target = p(200. + (100. * ang.cos()) as f32, 150. + ang.sin() as f32);
            let next = oval.follow(Some(t), target);
            assert!((next - ang).abs() < 1e-5, "step {step}: {next} vs {ang}");
            t = next;
        }
        assert!(t > 2. * std::f64::consts::TAU);

        let circle = GuideCurve::Ellipse { center: p(100., 100.), axis_a: p(80., 0.), axis_b: p(0., 80.) };
        assert_eq!(circle.follow(Some(1.25), p(100., 100.)), 1.25);
        assert!((circle.follow(Some(0.), p(20., 100.)).abs() - std::f64::consts::PI).abs() < 1e-6);
        assert!((circle.follow(Some(0.), p(100. + 80. * 2.4f32.cos(), 100. + 80. * 2.4f32.sin())) - 2.4).abs() < 1e-6);

        let place = Affine([1.2, 0.3, -0.25, 0.9, 300., 220.]);
        let radius = 240.0f32;
        assert!(GuideCurve::fisheye(place, p(0., 0.), radius, 0., p(40., 0.), p(0., 1.)).is_none());
        let h = 1e-4;
        for bend in [0.05f32, 0.4, 0.85, 1.0] {
            let f = 2. * f64::from(radius) / (std::f64::consts::PI * f64::from(bend));
            for offset_frac in [0.0f32, 0.15, 0.5, 0.85, 0.98] {
                let r_flat = if bend < 1. {
                    (f * (std::f64::consts::FRAC_PI_2 * f64::from(bend) * f64::from(offset_frac)).tan()) as f32
                } else {
                    radius * offset_frac * 4.
                };
                let curve = GuideCurve::fisheye(place, p(10., -15.), radius, bend, p(0., r_flat), p(1., 0.)).unwrap();
                let limit = curve.limit().unwrap();
                let bound = curve.second_deriv_bound();
                for j in 1..40 {
                    let t = -limit + 2. * limit * f64::from(j) / 40.;
                    let (p0, p1, p2) = (curve.at_f64(t - h), curve.at_f64(t), curve.at_f64(t + h));
                    let d2 = ((p2[0] - 2. * p1[0] + p0[0]) / (h * h)).hypot((p2[1] - 2. * p1[1] + p0[1]) / (h * h));
                    assert!(d2 <= bound * 1.002 + 1e-3, "bend={bend} off={offset_frac} t={t}: {d2} > {bound}");
                }
                let rim = curve.at(limit);
                let inv_rim = place.inverse().unwrap().map(rim);
                assert!((inv_rim.distance(p(10., -15.)) - radius).abs() < 1e-2, "bend={bend} rim radius");
                let far = place.map(p(10. + radius * 3., -15.));
                let t_far = curve.follow(Some(0.), far);
                assert!((t_far - limit).abs() < 1e-4, "follow clamps at fisheye rim");
            }
        }

        let fish = GuideCurve::fisheye(place, p(0., 0.), 240., 1., p(0., 120.), p(1., 0.)).unwrap();
        for zoom in [0.1f64, 1.0, 64.0] {
            let tol = 0.05 / zoom;
            for (curve, a, b) in [
                (GuideCurve::Ellipse { center: p(200., 200.), axis_a: p(180., 20.), axis_b: p(-10., 90.) }, 0.0, 2.0),
                (fish, -1.2, 1.2),
            ] {
                let mut pts = vec![(0.0f32, curve.at(a))];
                pts.extend(curve.between(a, b, tol));
                pts.push((1.0, curve.at(b)));
                for w in pts.windows(2) {
                    let mid_t = a + (b - a) * f64::from(0.5 * (w[0].0 + w[1].0));
                    let mid_curve = curve.at_f64(mid_t);
                    let mid_chord = [0.5 * f64::from(w[0].1.x + w[1].1.x), 0.5 * f64::from(w[0].1.y + w[1].1.y)];
                    let err = (mid_curve[0] - mid_chord[0]).hypot(mid_curve[1] - mid_chord[1]);
                    assert!(err <= tol * 1.05 + 1e-4, "zoom={zoom} err={err} > tol={tol}");
                }
            }
        }
    }

    #[test]
    fn ellipse_ruler_transforms_validates_and_competes_like_straight() {
        let ellipse = RulerGeometry::Ellipse { center: p(200., 200.), axis_a: p(80., 0.), axis_b: p(0., 40.), rings: false, wall_center: None };
        assert!(ellipse.validate().is_ok());
        assert_eq!(ellipse.center(), Some(p(200., 200.)));
        let sheared = ellipse.transformed(Affine([1.5, 0.4, 0.3, 0.8, 10., -20.]));
        assert!(sheared.validate().is_ok());
        let (c, a, b) = sheared.ellipse().unwrap();
        assert!(dot(a, b).abs() < 1e-2 * a.x.hypot(a.y) * b.x.hypot(b.y));
        let curve = GuideCurve::Ellipse { center: c, axis_a: a, axis_b: b };
        for k in 0..16 {
            let ang = f64::from(k) * std::f64::consts::TAU / 16.;
            let orig_pt = p(200. + (80. * ang.cos()) as f32, 200. + (40. * ang.sin()) as f32);
            let mapped = Affine([1.5, 0.4, 0.3, 0.8, 10., -20.]).map(orig_pt);
            assert!(curve.at(curve.follow(None, mapped)).distance(mapped) < 0.05);
        }

        let r_ellipse = Ruler::new(identity(1), ellipse);
        let r_straight = Ruler::new(identity(2), RulerGeometry::Straight { start: p(100., 246.), end: p(300., 246.), parallel: false });
        assert!(choose_ruler([r_ellipse], p(200., 200.), 12., None).is_none());
        let near_oval = choose_ruler([r_ellipse, r_straight], p(200., 241.), 12., None).unwrap();
        assert!(near_oval.is_curved());
        let near_straight = choose_ruler([r_ellipse, r_straight], p(200., 245.), 12., None).unwrap();
        assert!(!near_straight.is_curved());
    }

    #[test]
    fn perspective_fisheye_formula_circle_bend_piece_bend_path_and_constraint() {
        let page = p(800., 600.);
        let base = Perspective::preset(PerspectivePreset::TwoPoint, page, None);
        assert!(base.can_match_picture(None));

        let fish = base.toggle_fisheye(page);
        let fe = fish.active_fisheye().unwrap();
        assert!((fe.bend - 1.).abs() < 1e-6);
        assert!((fe.radius - 0.45 * 600.).abs() < 1e-2);
        assert!(fish.place.map(fe.center).distance(p(400., 300.)) < 1e-2);
        assert!(!fish.can_match_picture(None));

        let rot = fish.transformed(Affine::around(p(400., 300.), [1.2, 0.9], 0.35, p(15., -10.)));
        let rot_inv = rot.place.inverse().unwrap();
        for bend in [0.25f32, 0.6, 1.0] {
            let g = rot.with_fisheye_bend(bend);
            let rfe = g.active_fisheye().unwrap();
            let f = 2. * f64::from(rfe.radius) / (std::f64::consts::PI * f64::from(bend));
            for &(dx, dy) in &[(0., 0.), (80., 30.), (-180., 220.), (600., -400.)] {
                let flat_g = p(rfe.center.x + dx, rfe.center.y + dy);
                let flat_doc = g.place.map(flat_g);
                let bent_doc = g.bend_point(flat_doc);
                let bent_g = rot_inv.map(bent_doc);
                let r = f64::from(dx).hypot(f64::from(dy));
                let exp_r = if r < 1e-6 { 0. } else { f * (r / f).atan() };
                assert!((f64::from(bent_g.distance(rfe.center)) - exp_r).abs() < 1e-2, "bend={bend} r={r}");
                if exp_r < f64::from(rfe.radius) - 1e-2 {
                    assert!(g.unbend_point(bent_doc).unwrap().distance(flat_doc) < 0.05, "roundtrip bend={bend}");
                } else {
                    assert!(g.unbend_point(bent_doc).is_none());
                    assert!(g.unbend_clamped(bent_doc).distance(flat_doc) < 0.05, "clamped unbend bend={bend}");
                }
            }
            let outside = g.place.map(p(rfe.center.x + rfe.radius + 5., rfe.center.y));
            assert!(g.unbend_point(outside).is_none());
            assert!(g.constraint(outside, None, 12.).is_none());
        }

        let flat_fe = fish.with_fisheye_bend(0.);
        assert!(flat_fe.curve_for_ray(p(400., 300.), p(1., 0.)).is_none());
        assert_eq!(flat_fe.bend_point(p(460., 330.)), p(460., 330.));
        assert_eq!(flat_fe.unbend_point(p(460., 330.)), Some(p(460., 330.)));
        assert!(flat_fe.unbend_point(p(780., 300.)).is_none());
        let c_flat = flat_fe.constraint(p(460., 330.), None, 12.).unwrap();
        assert!(!c_flat.is_curved());

        let rim_r = f64::from(fe.radius);
        for offset_y in [-200., -40., 0., 90., 300.] {
            let segs = fish.bend_piece(p(400., 300. + offset_y), p(1., 0.), Some(Rect { min: p(0., 0.), max: page }), 1.);
            assert!(!segs.is_empty());
            let (first, last) = (segs[0][0], segs.last().unwrap()[1]);
            assert!(first.distance(p(400. - fe.radius, 300.)) < 0.5 || first.distance(p(400. + fe.radius, 300.)) < 0.5);
            assert!(last.distance(p(400. - fe.radius, 300.)) < 0.5 || last.distance(p(400. + fe.radius, 300.)) < 0.5);
            for [a, b] in segs {
                assert!(f64::from(a.distance(p(400., 300.))) <= rim_r + 0.2);
                assert!(f64::from(b.distance(p(400., 300.))) <= rim_r + 0.2);
            }
        }

        let moved = fish.move_fisheye_center(p(400., 300.), p(450., 320.), page, 9.);
        assert!(moved.place.map(moved.active_fisheye().unwrap().center).distance(p(450., 320.)) < 1e-2);
        assert_eq!(moved.targets()[0], fish.targets()[0]);
        let sized = moved.size_fisheye_rim(p(450. + fe.radius, 320.), p(450. + fe.radius - 40., 320.), 1.);
        assert!((sized.active_fisheye().unwrap().radius - (fe.radius - 40.)).abs() < 1e-2);
        let kept = sized.with_fisheye_bend(0.6).toggle_fisheye(page);
        assert!(!kept.fisheye_active() && kept.can_match_picture(None));
        let restored = kept.toggle_fisheye(page);
        assert_eq!(restored.active_fisheye(), sized.with_fisheye_bend(0.6).active_fisheye());

        let shifted_h = fish.move_horizon(p(400., 300.), p(400., 220.), page, 9.);
        assert!(shifted_h.place.map(shifted_h.active_fisheye().unwrap().center).distance(p(400., 300.)) < 1e-2);
        let carried = Perspective::preset(PerspectivePreset::ThreePoint, page, Some(moved));
        assert!(carried.place.map(carried.active_fisheye().unwrap().center).distance(p(450., 320.)) < 0.5);

        let mut bad = fish;
        bad.fisheye.as_mut().unwrap().bend = 1.5;
        assert!(bad.validate().is_err());
        bad.fisheye.as_mut().unwrap().bend = 0.5;
        bad.fisheye.as_mut().unwrap().radius = 0.;
        assert!(bad.validate().is_err());

        let with_grid = fish.with_grid_face(Some(PerspectiveFace::Floor), page);
        let bounds = Rect { min: p(0., 0.), max: page };
        assert!(!with_grid.grid_lines(bounds, page.x, 1.).is_empty());
        assert!(!fish.fan_lines(0, bounds, 8, 1.).is_empty());
        assert!(!fish.fisheye_circle_segments(1.).is_empty());

        let rect_shape = crate::authored::vector::LiveShape {
            kind: crate::authored::vector::ShapeKind::Rectangle { radii: [0.; 4] },
            center: [400., 350.],
            size: [220., 140.],
            rotation: 0.,
        };
        let flat_geom = rect_shape.geometry().unwrap();
        let bent_geom = fish.bend_path(&flat_geom, p(20., -15.), 0.25).unwrap();
        for seg in bent_geom.segments() {
            let mid = seg.point(0.5);
            let doc_mid = p(mid[0] as f32 + 20., mid[1] as f32 - 15.);
            assert!(doc_mid.distance(p(400., 300.)) < fe.radius);
        }

        let start = p(400., 420.);
        let mut c = fish.constraint(start, None, 12.).unwrap();
        assert!(c.is_curved() && c.curve().is_none() && c.has_choices());
        let upright_t = c.choices[2];
        c.resolve_at(add(start, upright_t, 20.), 1.);
        let curve = c.curve().unwrap();
        assert!(c.progress().is_some());
        let (_, t_out, at_rim) = c.follow(p(400., 950.)).unwrap();
        assert!((t_out.abs() - curve.limit().unwrap()).abs() < 1e-3);
        assert!((at_rim.distance(p(400., 300.)) - fe.radius).abs() < 0.5);
        let (_, t_back, at_back) = c.follow(p(400., 480.)).unwrap();
        assert!(t_back.abs() < curve.limit().unwrap() - 0.05);
        assert!(at_back.distance(p(400., 480.)) < 1.0);

        let with_line = fish.add_line(0, p(400., 420.)).unwrap();
        let straight = Ruler::new(identity(9), RulerGeometry::Straight { start: p(100., 428.), end: p(700., 428.), parallel: false });
        let persp = Ruler::new(identity(10), RulerGeometry::Perspective(with_line));
        let bent_hit = choose_ruler([persp, straight], with_line.bend_point(p(400., 420.)), 12., None).unwrap();
        assert!(bent_hit.is_curved() && !bent_hit.is_perspective());
    }

    #[test]
    fn perspective_fisheye_fan_meridians_tolerance_bent_grid_and_smooth_anchors() {
        use crate::authored::vector::{AnchorKind, LiveShape, ShapeKind};
        let page = p(800., 600.);
        let bounds = Rect { min: Point::default(), max: page };
        let two = Perspective::preset(PerspectivePreset::TwoPoint, page, None).toggle_fisheye(page);

        for slot in [0, 1] {
            let segs = two.fan_lines(slot, bounds, 10, 1.);
            let mut ys = Vec::new();
            for [a, b] in &segs {
                let (da, db) = (a.x - 400., b.x - 400.);
                if (da <= 0. && db >= 0.) || (da >= 0. && db <= 0.) {
                    let t = if (db - da).abs() > 1e-6 { -da / (db - da) } else { 0.5 };
                    let y = a.y + (b.y - a.y) * t;
                    if (y - 300.).abs() < two.active_fisheye().unwrap().radius - 1.
                        && ys.iter().all(|prev: &f32| (prev - y).abs() > 0.5)
                    {
                        ys.push(y);
                    }
                }
            }
            ys.sort_by(|a, b| a.total_cmp(b));
            assert!(ys.len() >= 9, "slot {slot}: expected at least 9 crossings on center upright, got {ys:?}");
            assert!(ys.iter().any(|&y| (y - 300.).abs() < 0.25), "slot {slot}: one fan line lies on horizon");
            let gaps: Vec<f32> = ys.windows(2).map(|w| w[1] - w[0]).collect();
            let mean = gaps.iter().sum::<f32>() / gaps.len() as f32;
            for g in &gaps {
                assert!((g - mean).abs() / mean <= 0.10, "slot {slot}: uneven fan gaps {gaps:?}");
            }
        }

        let seg_dist = |q: Point, [a, b]: [Point; 2]| -> f32 {
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let t = if dx * dx + dy * dy > 1e-9 { ((q.x - a.x) * dx + (q.y - a.y) * dy) / (dx * dx + dy * dy) } else { 0. }.clamp(0., 1.);
            q.distance(p(a.x + dx * t, a.y + dy * t))
        };
        let shifted_one = Perspective::preset(PerspectivePreset::OnePoint, page, None)
            .toggle_fisheye(page)
            .move_fisheye_center(p(400., 300.), p(440., 350.), page, 0.);
        let iso = Perspective::preset(PerspectivePreset::Isometric, page, None).toggle_fisheye(page);
        for (tag, guide, slots) in [
            ("2pt", two, &[0usize, 1, 2][..]),
            ("1pt shifted", shifted_one, &[0, 1, 2]),
            ("iso", iso, &[0, 1, 2]),
        ] {
            for &slot in slots {
                let s0 = guide.with_fisheye_bend(0.).fan_lines(slot, bounds, 10, 1.);
                let s1 = guide.with_fisheye_bend(0.01).fan_lines(slot, bounds, 10, 1.);
                assert!(!s0.is_empty() && !s1.is_empty(), "{tag} slot {slot}");
                for &[a, b] in &s1 {
                    let mid = p(0.5 * (a.x + b.x), 0.5 * (a.y + b.y));
                    for q in [a, mid, b] {
                        let d = s0.iter().map(|&seg| seg_dist(q, seg)).fold(f32::INFINITY, f32::min);
                        assert!(d < 1.0, "{tag} slot {slot}: bend 1% point {q:?} is {d:.3} px from bend 0%");
                    }
                }
                for &[a, b] in &s0 {
                    let mid = p(0.5 * (a.x + b.x), 0.5 * (a.y + b.y));
                    for q in [a, mid, b] {
                        let d = s1.iter().map(|&seg| seg_dist(q, seg)).fold(f32::INFINITY, f32::min);
                        assert!(d < 1.0, "{tag} slot {slot}: bend 0% point {q:?} is {d:.3} px from bend 1%");
                    }
                }
            }
        }

        for doc_per_px in [0.25f32, 1.0, 4.0] {
            let segs = two.fisheye_circle_segments(doc_per_px);
            let r = f64::from(two.active_fisheye().unwrap().radius);
            let tol = GUIDE_LINE_TOLERANCE_PX * f64::from(doc_per_px);
            for [a, b] in &segs {
                let mid = [0.5 * f64::from(a.x + b.x) - 400., 0.5 * f64::from(a.y + b.y) - 300.];
                let sagitta = (r - mid[0].hypot(mid[1])).abs();
                assert!(sagitta <= tol * 1.05 + 1e-4, "doc_per_px={doc_per_px}: circle sagitta {sagitta} > {tol}");
            }
        }
        let tiny_oval = GuideCurve::Ellipse { center: p(50., 50.), axis_a: p(4., 0.), axis_b: p(0., 3.) };
        assert!(tiny_oval.sample_segments(0., std::f64::consts::TAU, 1.).len() < 24);

        let mut grid_fish = two.with_grid_face(Some(PerspectiveFace::Floor), page).with_grid_size_px(48., page.x);
        grid_fish.grid.as_mut().unwrap().snap = true;
        let frame = grid_fish.grid_frame(page.x, 1.).unwrap();
        let grid_segs = grid_fish.grid_lines(bounds, page.x, 1.);
        assert!(!grid_segs.is_empty());
        assert!(!grid_fish.with_fisheye_bend(0.).grid_lines(bounds, page.x, 1.).is_empty());
        assert!(!grid_fish.with_fisheye_bend(0.5).grid_lines(bounds, page.x, 1.).is_empty());
        for &(axis, [a, b]) in &grid_segs {
            let const_axis = 1 - axis;
            let mid_bent = p(0.5 * (a.x + b.x), 0.5 * (a.y + b.y));
            let mid_flat = grid_fish.unbend_clamped(mid_bent);
            let mxy = [f64::from(mid_flat.x), f64::from(mid_flat.y)];
            let fl = frame.to_flat(mxy, 1.).unwrap();
            let k = (fl[const_axis] / frame.size).round();
            assert!(frame.line_margin_at(const_axis, k, mxy, 1.) >= -0.05, "drawn grid segment violated bent spacing at {mid_bent:?}");
        }
        let fe = grid_fish.active_fisheye().unwrap();
        let near_rim_bent = p(400. - fe.radius + 15., 340.);
        let near_rim_flat = grid_fish.unbend_point(near_rim_bent).unwrap();
        let nr_xy = [f64::from(near_rim_flat.x), f64::from(near_rim_flat.y)];
        let nr_fl = frame.to_flat(nr_xy, 1.).unwrap();
        let nr_k = (nr_fl[0] / frame.size).round();
        assert!(GridFrame { fisheye: None, ..frame }.line_drawn_at(0, nr_k, nr_xy, 1.), "flat spacing would have drawn near rim");
        assert!(!frame.line_drawn_at(0, nr_k, nr_xy, 1.), "bent spacing stops before rim");
        assert!(!grid_fish.constraint(near_rim_bent, Some((page.x, 1.)), 0.).unwrap().has_grid_snap());
        assert!(grid_fish.constraint(p(400., 430.), Some((page.x, 1.)), 0.).unwrap().has_grid_snap());

        let mut skewed = grid_fish;
        skewed.place = Affine([1.3, 0.4, -0.2, 0.7, 60., -40.]);
        for (guide, unit) in [(grid_fish, 1.), (grid_fish, 0.25), (grid_fish.with_fisheye_bend(0.4), 1.), (skewed, 1.)] {
            let frame = guide.grid_frame(page.x, unit).unwrap();
            let (mut drawn, mut kept, mut all) = (0, 0, 0);
            for axis in 0..2 {
                for k in -400..=400 {
                    let at = |o: f64| { let c = f64::from(k) * frame.size; frame.map.map_f64(if axis == 0 { [c, o] } else { [o, c] }) };
                    let line: Vec<_> = (-600..=600).filter_map(|i| at(f64::from(i) * 0.5 * frame.size)).filter(|&q| frame.t_at(q) > crate::projective::MIN_WEIGHT_RATIO).collect();
                    let (Some(&a), Some(&b)) = (line.first(), line.last()) else { continue };
                    if (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-3 { continue; }
                    let drawable = line.iter().any(|&q| frame.line_drawn_at(axis, f64::from(k), q, 1.));
                    let can = frame.bent_line_can_be_drawn(axis, f64::from(k), a, b);
                    assert!(can || !drawable, "axis {axis} line {k} would be missing");
                    (drawn, kept, all) = (drawn + usize::from(drawable), kept + usize::from(can), all + 1);
                }
            }
            assert!(drawn > 10 && kept * 5 < all, "{drawn} drawable, {kept} bent, {all} in all");
        }

        let floor_map = two.face(PerspectiveFace::Floor, p(400., 430.), page.x).unwrap();
        let (ellipse_geom, _) = LiveShape { kind: ShapeKind::Ellipse, center: [60., 60.], size: [120., 120.], rotation: 0. }
            .projected(floor_map, 0.25).unwrap();
        let bent_ellipse = two.bend_path(&ellipse_geom, Point::default(), 0.25).unwrap();
        assert!(bent_ellipse.subpaths()[0].anchors().all(|a| a.kind != AnchorKind::CORNER));
        assert_eq!(bent_ellipse.subpaths()[0].anchors().filter(|a| a.kind == AnchorKind::SYMMETRIC).count(), 4);

        let (rect_geom, _) = LiveShape { kind: ShapeKind::Rectangle { radii: [0.; 4] }, center: [60., 60.], size: [120., 120.], rotation: 0. }
            .projected(floor_map, 0.25).unwrap();
        let bent_rect = two.bend_path(&rect_geom, Point::default(), 0.25).unwrap();
        assert_eq!(bent_rect.subpaths()[0].anchors().filter(|a| a.kind == AnchorKind::CORNER).count(), 4);
    }

    #[test]
    fn same_resolved_matches_perspective_radial_fisheye_and_ellipse_rings() {
        let page = p(1600., 1000.);
        let two = Perspective::preset(PerspectivePreset::TwoPoint, page, None);
        let at = p(800., 600.);
        let base = two.constraint(at, None, 0.).unwrap();
        let vp0 = base.resolved_choice(0).unwrap();
        let vp1 = base.resolved_choice(1).unwrap();
        assert!(vp0.same_resolved(vp0, p(at.x - 12., at.y), 1., 6.));
        assert!(!vp0.same_resolved(vp1, p(at.x + 12., at.y), 1., 6.));

        let shifted = RulerConstraint::single(p(at.x + 2., at.y), vp0.direction);
        assert!(!vp0.same_resolved(shifted, p(at.x - 12., at.y), 1., 6.));

        let center = p(500., 500.);
        let ray = |d| RulerConstraint { on_point: true, ..RulerConstraint::single(center, d) };
        let up = ray(Some(p(0., -1.)));
        let wobble = ray(unit(p(2., -21.)));
        let down = ray(Some(p(0., 1.)));
        let tilted = ray(unit(p(4., -12.)));
        assert!(up.same_resolved(wobble, p(502., 479.), 1., 6.));
        assert!(up.same_resolved(down, p(500., 520.), 1., 6.));
        assert!(!up.same_resolved(tilted, p(504., 488.), 1., 6.));

        let fe = two.toggle_fisheye(page);
        let fe_at = p(480., 620.);
        let fe_base = fe.constraint(fe_at, None, 0.).unwrap();
        let fe0 = fe_base.resolved_choice(0).unwrap();
        let fe1 = fe_base.resolved_choice(1).unwrap();
        assert!(fe0.same_resolved(fe0, p(fe_at.x - 15., fe_at.y), 1., 6.));
        assert!(!fe0.same_resolved(fe1, p(fe_at.x + 15., fe_at.y), 1., 6.));

        let ring_a = GuideCurve::Ellipse { center, axis_a: p(100., 0.), axis_b: p(0., 60.) };
        let ring_b = GuideCurve::Ellipse { center, axis_a: p(120., 0.), axis_b: p(0., 72.) };
        let ca = RulerConstraint::curved(ring_a.at(0.), ring_a, Some(0.));
        let cb = RulerConstraint::curved(ring_b.at(0.), ring_b, Some(0.));
        assert!(ca.same_resolved(ca, ring_a.at(0.3), 1., 6.));
        assert!(!ca.same_resolved(cb, ring_b.at(0.3), 1., 6.));
    }

    #[test]
    fn ellipse_rings_follow_flat_and_perspective_wall_with_dead_zone_horizon_cutoff_and_min_gap() {
        use crate::authored::vector::{LiveShape, ShapeKind};
        let tilt = 0.5_f32;
        let (sin, cos) = tilt.sin_cos();
        let flat = RulerGeometry::Ellipse {
            center: p(400., 300.),
            axis_a: p(100. * cos, 100. * sin),
            axis_b: p(-50. * sin, 50. * cos),
            rings: true,
            wall_center: None,
        };
        assert!(flat.validate().is_ok());
        assert!(flat.ellipse_ring_curve(p(400., 300.), 1.).is_none());
        assert!(flat.ellipse_ring_curve(p(400. + 1.5 * cos, 300. + 1.5 * sin), 1.).is_none(), "within 2% is freehand");
        let small = RulerGeometry::Ellipse { center: p(400., 300.), axis_a: p(60., 0.), axis_b: p(0., 60.), rings: true, wall_center: None };
        assert!(small.ellipse_ring_curve(p(403.5, 300.), 1.).is_none(), "within 4px is freehand even past 2%");
        assert!(small.ellipse_ring_curve(p(405.0, 300.), 1.).is_some());

        for r in [0.4_f32, 1.0, 2.3] {
            let start = p(400. + r * 100. * cos, 300. + r * 100. * sin);
            let curve = flat.ellipse_ring_curve(start, 1.).unwrap();
            for step in 0..16 {
                let a = step as f32 * std::f32::consts::TAU / 16.;
                let expected = p(
                    400. + r * (100. * cos * a.cos() - 50. * sin * a.sin()),
                    300. + r * (100. * sin * a.cos() + 50. * cos * a.sin()),
                );
                let on = curve.at(curve.follow(None, expected));
                assert!(on.distance(expected) < 1e-2, "flat ring r={r} step={step}: {on:?} vs {expected:?}");
            }
        }

        let page = p(800., 600.);
        let two = Perspective::preset(PerspectivePreset::TwoPoint, page, None);
        let floor_map = two.face(PerspectiveFace::Floor, p(400., 460.), page.x).unwrap();
        let wall_c = p(220., 220.);
        let wall_r = 200.;
        let (_, live) = LiveShape {
            kind: ShapeKind::Ellipse,
            center: [f64::from(wall_c.x), f64::from(wall_c.y)],
            size: [f64::from(wall_r * 2.), f64::from(wall_r * 2.)],
            rotation: 0.,
        }.projected(floor_map, 0.25).unwrap();
        let proj_wc = floor_map.map(wall_c).unwrap();
        let mut wall_ellipse = RulerGeometry::ellipse_from_live_shape_on_wall(live.unwrap(), Some(proj_wc));
        assert!(!wall_ellipse.ellipse_rings());
        assert!(wall_ellipse.ellipse_wall_center().is_some(), "perspective floor saves wall_center even with Rings off");
        assert_eq!(wall_ellipse.center(), Some(proj_wc));
        let (center, axis_a, axis_b) = wall_ellipse.ellipse().unwrap();
        assert!(proj_wc.distance(center) > 1.0, "foreshortened wall center shifts away from screen center");
        if let RulerGeometry::Ellipse { rings, .. } = &mut wall_ellipse { *rings = true; }
        assert!(wall_ellipse.validate().is_ok());

        for r in [0.35_f32, 0.65, 1.5, 2.2] {
            let start = floor_map.map(p(wall_c.x + r * wall_r * 0.6_f32.cos(), wall_c.y + r * wall_r * 0.6_f32.sin())).unwrap();
            let curve = wall_ellipse.ellipse_ring_curve(start, 1.).expect("ring before horizon");
            for step in 0..24 {
                let a = step as f32 * std::f32::consts::TAU / 24.;
                let expected = floor_map.map(p(wall_c.x + r * wall_r * a.cos(), wall_c.y + r * wall_r * a.sin())).unwrap();
                let on = curve.at(curve.follow(None, expected));
                assert!(on.distance(expected) < 0.05, "wall ring r={r} step={step}: err={}", on.distance(expected));
            }
        }

        assert!(wall_ellipse.ellipse_ring_curve(proj_wc, 1.).is_none(), "wall center is freehand");
        assert!(wall_ellipse.ellipse_ring_curve(p(proj_wc.x + 3.5, proj_wc.y), 1.).is_none(), "within 4px of wall center is freehand");
        assert!(wall_ellipse.ellipse_ring_curve(p(400., 50.), 1.).is_none(), "above horizon is freehand");

        let wall = EllipseWall::new(center, axis_a, axis_b, wall_ellipse.ellipse_wall_center()).unwrap();
        let past_r = 0.997 / wall.s;
        let past_pt = wall.wall_point(past_r, 0.).unwrap();
        assert!(wall_ellipse.ellipse_ring_curve(past_pt, 1.).is_none(), "r*s >= 0.995 is freehand");
        let near_r = 0.98 / wall.s;
        let near_pt = wall.wall_point(near_r, 0.).unwrap();
        assert!(wall_ellipse.ellipse_ring_curve(near_pt, 1.).is_some(), "r*s < 0.995 snaps");

        let bounds = Rect { min: p(0., 0.), max: page };
        assert!(wall_ellipse.repeat_lines(bounds, 0, 1.).is_empty());
        let fine = wall_ellipse.repeat_lines(bounds, 10, 1.);
        let coarse = wall_ellipse.repeat_lines(bounds, 10, 4.);
        assert!(!fine.is_empty());
        assert!(coarse.len() < fine.len(), "zooming out skips crowded faint rings");
        for [a, b] in &fine {
            for pt in [*a, *b] {
                assert!(pt.x >= -0.01 && pt.x <= page.x + 0.01 && pt.y >= -0.01 && pt.y <= page.y + 0.01);
                let r = wall.radius(pt).expect("no faint ring past horizon cutoff");
                assert!(r * wall.s < ELLIPSE_RING_HORIZON_CUTOFF);
            }
        }

        let moved = wall_ellipse.translated(p(20., -15.));
        assert!(moved.validate().is_ok() && moved.ellipse_rings());
        assert_eq!(moved.ellipse_wall_center(), Some(p(proj_wc.x + 20., proj_wc.y - 15.)));
        let turned = wall_ellipse.turned_to(0.4, p(400., 300.));
        assert!(turned.validate().is_ok() && turned.ellipse_rings());
        let scaled = wall_ellipse.transformed(Affine([1.2, 0.1, -0.05, 0.9, 10., 20.]));
        assert!(scaled.validate().is_ok() && scaled.ellipse_rings());

        let bad_wc = RulerGeometry::Ellipse {
            center: p(100., 100.), axis_a: p(50., 0.), axis_b: p(0., 30.),
            rings: true, wall_center: Some(p(160., 100.)),
        };
        assert!(bad_wc.validate().is_err(), "wall_center outside ellipse is invalid");
    }

    #[test]
    fn parallel_and_rings_repeat_lines_work_at_low_counts_and_stay_fixed_while_zooming() {
        let bounds = Rect { min: p(0., 0.), max: p(1000., 1000.) };
        let par = RulerGeometry::Straight { start: p(100., 500.), end: p(900., 500.), parallel: true };
        assert!(par.repeat_lines(bounds, 0, 1.).is_empty());
        for count in [1u8, 2, 10, 24] {
            let base = par.repeat_lines(bounds, count, 1.);
            assert!(!base.is_empty(), "parallel count={count} must show lines");
            for &[a, b] in &base {
                assert!((a.y - 500.).abs() > 1., "never duplicates the placed guide line");
                assert!((a.y - b.y).abs() < 1e-3);
            }
            for zoom in [2.0f32, 4.0, 8.0, 16.0] {
                let zoomed = par.repeat_lines(bounds, count, zoom);
                assert!(zoomed.len() <= base.len());
                for &[a, _] in &zoomed {
                    assert!(
                        base.iter().any(|&[ba, _]| (ba.y - a.y).abs() < 1e-3),
                        "parallel count={count} zoom={zoom}: line y={} moved off base positions",
                        a.y
                    );
                }
            }
        }
        assert!(par.repeat_lines(bounds, 24, 8.).len() < par.repeat_lines(bounds, 24, 1.).len());

        let ring = RulerGeometry::Ellipse { center: p(500., 500.), axis_a: p(50., 0.), axis_b: p(0., 35.), rings: true, wall_center: None };
        let radii_of = |segs: &[[Point; 2]]| -> Vec<f32> {
            let inside = |pt: Point| pt.x > 1. && pt.x < 999. && pt.y > 1. && pt.y < 999.;
            let mut rs: Vec<f32> = segs
                .iter()
                .flat_map(|&[a, b]| [a, b])
                .filter(|&pt| inside(pt))
                .map(|a| ((a.x - 500.) / 50.).hypot((a.y - 500.) / 35.))
                .collect();
            rs.sort_by(f32::total_cmp);
            rs.dedup_by(|a, b| (*a - *b).abs() < 1e-3);
            rs
        };
        for count in [1u8, 2, 10, 24] {
            let base = radii_of(&ring.repeat_lines(bounds, count, 1.));
            assert!(!base.is_empty(), "rings count={count} must show rings");
            for zoom in [2.0f32, 4.0, 8.0] {
                let zoomed = radii_of(&ring.repeat_lines(bounds, count, zoom));
                assert!(zoomed.len() <= base.len());
                for r in &zoomed {
                    assert!(
                        base.iter().any(|br| (br - r).abs() < 1e-3),
                        "rings count={count} zoom={zoom}: ring r={r} moved off base radii {base:?}"
                    );
                }
            }
        }
        assert!(radii_of(&ring.repeat_lines(bounds, 24, 8.)).len() < radii_of(&ring.repeat_lines(bounds, 24, 1.)).len());
    }

    #[test]
    fn ruler_kind_and_geometry_keep_parallel_wire_format() {
        assert_eq!(serde_json::from_str::<RulerKind>("\"parallel\"").unwrap(), RulerKind::Straight);
        assert_eq!(serde_json::to_string(&RulerKind::Straight).unwrap(), "\"straight\"");
        let par = RulerGeometry::Straight { start: p(1., 2.), end: p(3., 4.), parallel: true };
        let str_g = RulerGeometry::Straight { start: p(1., 2.), end: p(3., 4.), parallel: false };
        let par_json = serde_json::to_string(&par).unwrap();
        let str_json = serde_json::to_string(&str_g).unwrap();
        assert!(par_json.contains("\"kind\":\"parallel\""), "{par_json}");
        assert!(str_json.contains("\"kind\":\"straight\""), "{str_json}");
        assert_eq!(serde_json::from_str::<RulerGeometry>(&par_json).unwrap(), par);
        assert_eq!(serde_json::from_str::<RulerGeometry>(&str_json).unwrap(), str_g);
        let moved = par.with_handles(p(10., 20.), p(30., 40.));
        assert_eq!(moved, RulerGeometry::Straight { start: p(10., 20.), end: p(30., 40.), parallel: true });
    }

    #[test]
    fn striped_paths_are_continuous_across_ring_and_fisheye_and_anchored_at_origin() {
        let bounds = Rect { min: p(0., 0.), max: p(1000., 1000.) };
        let id_map = |pt: Point| [pt.x, pt.y];
        let len2 = |a: [f32; 2], b: [f32; 2]| (b[0] - a[0]).hypot(b[1] - a[1]);

        let ray = RulerPath::Ray { origin: p(300., 250.), direction: p(1., 0.) };
        let segs = ray.striped_segments(bounds, 1., id_map);
        assert_eq!(segs.len(), 1);
        let (a, b, d0) = segs[0];
        assert!((6. ..12.).contains(&d0));
        let along_origin = 300. - a[0];
        assert!(((along_origin + d0).rem_euclid(6.)).min(6. - (along_origin + d0).rem_euclid(6.)) < 1e-3);
        assert!((b[0] - 1000.).abs() < 1e-3);

        let ring = RulerPath::Curve {
            origin: p(620., 500.),
            curve: GuideCurve::Ellipse { center: p(500., 500.), axis_a: p(120., 0.), axis_b: p(0., 80.) },
        };
        let rsegs = ring.striped_segments(bounds, 1., id_map);
        assert!(rsegs.len() > 20);
        assert!((rsegs[0].2 - 6.).abs() < 1e-3, "ring starts anchored at origin: {}", rsegs[0].2);
        for w in rsegs.windows(2) {
            assert!((6. ..12.).contains(&w[0].2));
            if len2(w[0].1, w[1].0) < 1e-3 {
                let expected = 6. + (w[0].2 + len2(w[0].0, w[0].1)).rem_euclid(6.);
                let diff = (expected - w[1].2).rem_euclid(6.);
                assert!(diff < 1e-3 || (6. - diff) < 1e-3, "ring joint discontinuity: {} vs {}", expected, w[1].2);
            }
        }

        let clipped_ring = RulerPath::Curve {
            origin: p(500., 200.),
            curve: GuideCurve::Ellipse { center: p(500., 500.), axis_a: p(600., 0.), axis_b: p(0., 300.) },
        };
        let csegs = clipped_ring.striped_segments(bounds, 1., id_map);
        assert!(!csegs.is_empty());
        for w in csegs.windows(2) {
            if len2(w[0].1, w[1].0) < 1e-3 {
                let expected = 6. + (w[0].2 + len2(w[0].0, w[0].1)).rem_euclid(6.);
                let diff = (expected - w[1].2).rem_euclid(6.);
                assert!(diff < 1e-3 || (6. - diff) < 1e-3);
            }
        }

        let persp = Perspective::preset(PerspectivePreset::TwoPoint, p(1000., 800.), None).toggle_fisheye(p(1000., 800.));
        let fe_path = persp.ray_path(p(450., 450.), 0).expect("fisheye ray path");
        let fsegs = fe_path.striped_segments(bounds, 1., id_map);
        assert!(fsegs.len() > 8);
        for w in fsegs.windows(2) {
            assert!((6. ..12.).contains(&w[0].2));
            let expected = 6. + (w[0].2 + len2(w[0].0, w[0].1)).rem_euclid(6.);
            let diff = (expected - w[1].2).rem_euclid(6.);
            assert!(diff < 1e-3 || (6. - diff) < 1e-3, "fisheye joint discontinuity: {} vs {}", expected, w[1].2);
        }
    }
}
