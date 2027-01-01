//! Shared ruler creation, editing and display. Hosts only render the projection.
use crate::*;
use layer_core::{Catch, Perspective, PerspectiveFace, PerspectivePreset, Point, Rect, Ruler, RulerConstraint, RulerGeometry, SymmetryMode};
use layer_core::authored::PortableId;
use layer_engine::{PenEvent, PenPhase};
use layer_render::{CanvasRenderer, CursorSegment};
use super::filter_handles::append_handle_marker;
use super::perspective_guides::{
    PERSPECTIVE_CATCH_PX, PERSPECTIVE_POINT_SLOP, center_perspective,
    grab_perspective, perspective_point_reach, perspective_point_reach_pt,
};
use super::ruler_choosing::ReturnToStart;
use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI, TAU};

pub(crate) const HIT_DISTANCE: f32 = 12.;
const OVERLAP: f32 = 0.25;
const TURN_STEP: f64 = std::f64::consts::FRAC_PI_4;
const ANGLE_ERROR: f32 = 1e-5;
const DRAG_CATCH: Catch = Catch { hold: 4., reach: 14. };
const GUIDE_BLUE: HexColor = HexColor([0x1c, 0x71, 0xd8]);
const GUIDE_GRAY: HexColor = HexColor([0x77, 0x76, 0x7b]);
const RADIAL_MARK: f32 = 6.;
const ELLIPSE_HANDLE_MIN_PX: f32 = 40.;
const ELLIPSE_REMOTE_PX: f32 = 48.;
pub(super) const AWAY_MARK: f32 = 6.;
pub(super) const AWAY_OPACITY: f32 = 0.6;
pub(super) const AWAY_INSET: f32 = 12.;
const DEFAULT_GUIDE_LINES: u8 = 10;
pub(super) const GUIDE_COLOR: &str = "guide-color";
pub(super) const GUIDE_OPACITY: &str = "guide_opacity";
pub(super) const GUIDE_THICKNESS: &str = "guide_thickness";
pub(super) const GUIDE_LINES: &str = "guide_lines";

fn default_guide_lines() -> u8 { DEFAULT_GUIDE_LINES }
fn is_default_guide_lines(lines: &u8) -> bool { *lines == DEFAULT_GUIDE_LINES }

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum RulerAction {
    Symmetry { mode: SymmetryMode, sections: u8 },
    PerspectivePreset { preset: PerspectivePreset },
    PerspectiveDirection { slot: u8 },
    PerspectiveEdge { slot: Option<u8> },
    PerspectiveFace { face: Option<PerspectiveFace> },
    PerspectiveGrid { face: Option<PerspectiveFace> },
    PerspectiveGridSnap,
    StartMarkSquare,
    ResetPerspectiveSquare,
    ToggleStationPoint,
    ToggleFisheye,
    StartMatchPicture,
    StartAddPoint,
    ToggleLockPoint { slot: u8 },
    StartAddLine { slot: u8 },
    DeletePerspectiveLine { index: u8 },
    DeletePerspectivePoint { slot: u8 },
    ToggleParallel,
    ToggleEllipseCircle,
    ToggleEllipseRings,
    Select { guide: PortableId },
    ChooseNone,
    AdjustGuides,
    Layer { layer: Option<PortableId> },
    Color { color: HexColor },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GuideLook {
    pub color: HexColor,
    pub opacity: f32,
    pub thickness: f32,
    #[serde(default = "default_guide_lines", skip_serializing_if = "is_default_guide_lines")]
    pub lines: u8,
}
impl Default for GuideLook {
    fn default() -> Self { Self { color: GUIDE_BLUE, opacity: 1., thickness: 1., lines: DEFAULT_GUIDE_LINES } }
}
impl GuideLook {
    pub fn is_default(&self) -> bool { *self == Self::default() }
    fn opacity_control() -> NumericControl {
        NumericControl { min: 0.1, soft_min: 0.1, default_value: Some(1.), ..NumericControl::percent() }
    }
    fn thickness_control() -> NumericControl {
        NumericControl { default_value: Some(1.), ..NumericControl::number(1., 6., 0.5, 1).unit("px") }
    }
    fn lines_control() -> NumericControl {
        NumericControl { kind: NumericKind::Slider, default_value: Some(f64::from(DEFAULT_GUIDE_LINES)), ..NumericControl::number(0., 24., 1., 0) }
    }
    pub(crate) fn validate(&self) -> Result<(), NumericError> {
        Self::opacity_control().validate(self.opacity, MessageId::TOOL_SETTING_OPACITY)?;
        Self::thickness_control().validate(self.thickness, MessageId::BRUSH_SETTINGS_THICKNESS)?;
        Self::lines_control().validate(f32::from(self.lines), MessageId::TOOL_CONTROL_RULER_LINES)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Grab {
    Start,
    End,
    Body,
    EllipseCreate,
    EllipseCenter,
    EllipseAxis { axis: u8, sign: f32, stem: f32 },
    PerspectivePoint(usize),
    PerspectiveHorizon,
    PerspectiveEdge { dir: Option<usize>, target: Option<usize> },
    PerspectiveAway(usize),
    PerspectiveStation,
    PerspectiveGridCorner,
    PerspectiveLine(usize),
    PerspectiveFisheyeCenter,
    PerspectiveFisheyeRim,
}
impl Grab {
    fn is_body(self) -> bool { matches!(self, Self::Body | Self::PerspectiveHorizon | Self::PerspectiveLine(_) | Self::PerspectiveFisheyeRim) }
}
pub(super) struct Drag {
    pub(super) original: Ruler,
    existing: bool,
    pub(super) part: Grab,
    pub(super) press: Point,
    pub(super) current: Point,
    moved: bool,
    tapped: Ruler,
    back: ReturnToStart,
}
impl Drag {
    fn turns(&self) -> bool {
        match self.part {
            Grab::Start => self.original.geometry.center().is_none(),
            Grab::End => self.original.geometry.handles().1.is_some(),
            _ => false,
        }
    }

    fn geometry(&self, exact: bool, unit: f32, page: Point) -> RulerGeometry {
        let geometry = self.original.geometry;
        if let RulerGeometry::Perspective(perspective) = geometry {
            let unbend = |pt: Point| perspective.unbend_clamped(pt);
            return RulerGeometry::Perspective(match self.part {
                Grab::PerspectiveFisheyeCenter => perspective.move_fisheye_center(self.press, self.current, page, PERSPECTIVE_CATCH_PX * unit),
                Grab::PerspectiveFisheyeRim => perspective.size_fisheye_rim(self.press, self.current, unit),
                Grab::PerspectivePoint(slot) => {
                    let (a, b) = match perspective.target(slot) {
                        Some(layer_core::PerspectiveTarget::Point(pt)) => {
                            let at = perspective.bend_point(pt);
                            (pt, unbend(Point { x: at.x + self.current.x - self.press.x, y: at.y + self.current.y - self.press.y }))
                        }
                        _ => (unbend(self.press), unbend(self.current)),
                    };
                    perspective.move_point(slot, a, b, page, PERSPECTIVE_CATCH_PX * unit)
                }
                Grab::PerspectiveHorizon => perspective.move_horizon(unbend(self.press), unbend(self.current), page, PERSPECTIVE_CATCH_PX * unit),
                Grab::PerspectiveEdge { dir: Some(dir), target } => perspective.set_edge(dir, unbend(self.press), unbend(self.current), target, page.x, unit),
                Grab::PerspectiveStation => perspective.move_station(unbend(self.press), unbend(self.current), page),
                Grab::PerspectiveGridCorner => {
                    let corner = perspective.grid_corner().map_or(self.press, |c| perspective.bend_point(c));
                    let target = Point { x: corner.x + (self.current.x - self.press.x), y: corner.y + (self.current.y - self.press.y) };
                    perspective.move_grid_corner(unbend(target), page.x, unit)
                }
                Grab::PerspectiveLine(index) => perspective.swing_line(index, unbend(self.current)),
                _ => perspective,
            });
        }
        let delta = Point { x: self.current.x - self.press.x, y: self.current.y - self.press.y };
        let follow = |p: Point| Point { x: p.x + delta.x, y: p.y + delta.y };
        if let RulerGeometry::Ellipse { center, axis_a, axis_b, rings, wall_center } = geometry {
            if let Grab::EllipseAxis { axis, sign, stem } = self.part {
                let (orig_v, other_v) = if axis == 0 { (axis_a, axis_b) } else { (axis_b, axis_a) };
                let (orig_len, other_len) = (orig_v.x.hypot(orig_v.y).max(1e-6), other_v.x.hypot(other_v.y).max(1e-6));
                let orig_u = Point { x: orig_v.x * sign / orig_len, y: orig_v.y * sign / orig_len };
                let grip_at = Point { x: center.x + orig_u.x * (orig_len + stem), y: center.y + orig_u.y * (orig_len + stem) };
                let target = follow(grip_at);
                let eased = if exact { target } else { caught_end(center, grip_at, target, unit) };
                let (vx, vy) = (eased.x - center.x, eased.y - center.y);
                let v_len = vx.hypot(vy);
                let u = if v_len >= 1e-3 { Point { x: vx / v_len, y: vy / v_len } } else { orig_u };
                let min_len = (0.5 * unit).max(0.01);
                let new_len = (v_len - stem).max(min_len);
                let new_other = if exact { (other_len * (new_len / orig_len)).max(min_len) } else { other_len };
                let orient = if orig_u.x * other_v.y - orig_u.y * other_v.x >= 0. { 1. } else { -1. };
                let d_vec = Point { x: u.x * new_len * sign, y: u.y * new_len * sign };
                let o_vec = Point { x: -u.y * orient * new_other, y: u.x * orient * new_other };
                let (new_a, new_b) = if axis == 0 { (d_vec, o_vec) } else { (o_vec, d_vec) };
                let wall_center = wall_center.map(|wc| {
                    let d = Point { x: wc.x - center.x, y: wc.y - center.y };
                    let a2 = (axis_a.x * axis_a.x + axis_a.y * axis_a.y).max(1e-12);
                    let b2 = (axis_b.x * axis_b.x + axis_b.y * axis_b.y).max(1e-12);
                    let p = (d.x * axis_a.x + d.y * axis_a.y) / a2;
                    let q = (d.x * axis_b.x + d.y * axis_b.y) / b2;
                    Point { x: center.x + new_a.x * p + new_b.x * q, y: center.y + new_a.y * p + new_b.y * q }
                });
                return RulerGeometry::Ellipse { center, axis_a: new_a, axis_b: new_b, rings, wall_center };
            }
            if self.part == Grab::EllipseCreate {
                let end = if exact { FigureShape::Ellipse.constrained_end(self.press, self.current) } else { self.current };
                let mut created = RulerGeometry::from_drag(RulerKind::Ellipse, self.press, end);
                if let RulerGeometry::Ellipse { rings: r, .. } = &mut created { *r = rings; }
                return created;
            }
            let hub = wall_center.unwrap_or(center);
            let to = caught_center(geometry, self.existing.then_some(hub), follow(hub), unit, page);
            return geometry.translated(Point { x: to.x - hub.x, y: to.y - hub.y });
        }
        if let (a, Some(b)) = geometry.handles() && self.turns() {
            let (fixed, held) = if self.part == Grab::Start { (b, a) } else { (a, b) };
            let end = if exact { FigureShape::Line.constrained_end(fixed, follow(held)) } else { caught_end(fixed, held, follow(held), unit) };
            return if self.part == Grab::Start { geometry.with_handles(end, b) } else { geometry.with_handles(a, end) };
        }
        let Some(center) = geometry.center() else { return geometry.translated(delta) };
        let to = caught_center(geometry, self.existing.then_some(center), follow(center), unit, page);
        geometry.translated(Point { x: to.x - center.x, y: to.y - center.y })
    }
}

fn ellipse_handles(center: Point, axis_a: Point, axis_b: Point, wall_center: Option<Point>, unit: f32, active: Option<(u8, f32, f32)>) -> Vec<(Point, Grab, Option<Point>)> {
    let (la, lb) = (axis_a.x.hypot(axis_a.y), axis_b.x.hypot(axis_b.y));
    let mut out = vec![(wall_center.unwrap_or(center), Grab::EllipseCenter, None)];
    if la.min(lb) >= ELLIPSE_HANDLE_MIN_PX * unit && !active.is_some_and(|(_, _, s)| s > 0.) {
        for (axis, v) in [(0, axis_a), (1, axis_b)] {
            for sign in [1., -1.] {
                out.push((Point { x: center.x + v.x * sign, y: center.y + v.y * sign }, Grab::EllipseAxis { axis, sign, stem: 0. }, None));
            }
        }
        return out;
    }
    for (axis, v, len) in [(0u8, axis_a, la), (1u8, axis_b, lb)] {
        let (sign, stem) = active.filter(|(a, _, _)| *a == axis).map_or((1., (ELLIPSE_REMOTE_PX * unit - len).max(0.)), |(_, sg, st)| (sg, st));
        let end = Point { x: center.x + v.x * sign, y: center.y + v.y * sign };
        let at = Point { x: end.x + v.x * sign / len.max(1e-6) * stem, y: end.y + v.y * sign / len.max(1e-6) * stem };
        out.push((at, Grab::EllipseAxis { axis, sign, stem }, (stem > 0.5 * unit).then_some(end)));
    }
    out
}

#[derive(Debug)]
struct GuideGrip { unit: f32, reach: super::transform_frame::HandleReach, bounds: Rect, handles_only: bool }
impl GuideGrip {
    fn grab(&self, geometry: RulerGeometry, p: Point) -> Option<(Point, Grab)> {
        if let RulerGeometry::Perspective(perspective) = geometry {
            return grab_perspective(perspective, p, self.unit, self.reach, self.handles_only);
        }
        let handle_reach = self.reach.full as f32;
        let nearest = |spots: &mut dyn Iterator<Item = (Point, Grab)>| {
            spots.filter(|(at, _)| at.distance(p) <= handle_reach).min_by(|(a, _), (b, _)| a.distance(p).total_cmp(&b.distance(p)))
        };
        if let RulerGeometry::Ellipse { center, axis_a, axis_b, wall_center, .. } = geometry {
            let handles = ellipse_handles(center, axis_a, axis_b, wall_center, self.unit, None);
            return nearest(&mut handles.into_iter().map(|(at, grab, _)| (at, grab))).or_else(|| (!self.handles_only).then(|| self.body(geometry, p)).flatten());
        }
        let (a, b) = geometry.handles();
        nearest(&mut [b.map(|b| (b, Grab::End)), Some((a, Grab::Start))].into_iter().flatten())
            .or_else(|| (!self.handles_only).then(|| self.body(geometry, p)).flatten())
    }
    fn body(&self, geometry: RulerGeometry, p: Point) -> Option<(Point, Grab)> {
        let line_reach = self.reach.near as f32;
        match geometry {
            RulerGeometry::Perspective(perspective) => super::perspective_guides::grab_perspective_line(perspective, p, self.unit),
            RulerGeometry::Ellipse { center, axis_a, axis_b, .. } => {
                let curve = layer_core::GuideCurve::Ellipse { center, axis_a, axis_b };
                let on = curve.at(curve.follow(None, p));
                (on.distance(p) <= line_reach).then_some((on, Grab::Body))
            }
            _ => guide_lines(geometry, self.bounds, self.unit, true).into_iter()
                .map(|line| (nearest_on(line, p), Grab::Body))
                .filter(|(at, _)| at.distance(p) <= line_reach)
                .min_by(|(a, _), (b, _)| a.distance(p).total_cmp(&b.distance(p))),
        }
    }
}

#[derive(Debug)]
pub(super) struct GuideHits { guides: Vec<RulerGeometry>, grip: GuideGrip, points: Vec<Point> }
impl GuideHits {
    pub(super) fn contains(&self, p: Point) -> bool {
        let reach = perspective_point_reach(self.grip.unit, self.grip.reach);
        self.points.iter().any(|at| at.distance(p) <= reach)
            || self.guides.iter().any(|&geometry| self.grip.grab(geometry, p).is_some())
    }
}

fn nearest_on([a, b]: [Point; 2], p: Point) -> Point {
    let (x, y) = (b.x - a.x, b.y - a.y);
    let t = (((p.x - a.x) * x + (p.y - a.y) * y) / (x * x + y * y).max(f32::MIN_POSITIVE)).clamp(0., 1.);
    Point { x: a.x + x * t, y: a.y + y * t }
}

fn page_middle(page: Point) -> Point { Point { x: page.x * 0.5, y: page.y * 0.5 } }

pub(super) fn caught_angle(pull: Catch, start: f64, free: f64, radius: f64, unit: f64) -> f64 {
    let across = unit / radius.max(f64::MIN_POSITIVE);
    let catch = Catch { hold: (pull.hold * across).min(Catch::TURN.hold), reach: (pull.reach * across).min(Catch::TURN.reach) };
    let eased = catch.free_near(start, TURN_STEP) - start;
    catch.near(free + eased, TURN_STEP)
}

fn caught_end(fixed: Point, held: Point, free: Point, unit: f32) -> Point {
    let angle = |p: Point| f64::from(p.y - fixed.y).atan2(f64::from(p.x - fixed.x));
    let length = f64::from(free.x - fixed.x).hypot(f64::from(free.y - fixed.y));
    let (sin, cos) = caught_angle(DRAG_CATCH, angle(held), angle(free), length, f64::from(unit)).sin_cos();
    Point { x: fixed.x + (length * cos) as f32, y: fixed.y + (length * sin) as f32 }
}

fn caught_center(geometry: RulerGeometry, held: Option<Point>, free: Point, unit: f32, page: Point) -> Point {
    let middle = page_middle(page);
    let eased = |axis: Point| {
        let offset = |p: Point| f64::from(((p.x - middle.x) * axis.x + (p.y - middle.y) * axis.y) / unit);
        let undone = held.map_or(0., |held| DRAG_CATCH.free(offset(held)) - offset(held));
        ((DRAG_CATCH.apply(offset(free) + undone) - offset(free)) * f64::from(unit)) as f32
    };
    let toward = |p: Point, axis: Point| { let by = eased(axis); Point { x: p.x + axis.x * by, y: p.y + axis.y * by } };
    match geometry.symmetry().filter(|guide| guide.mode == SymmetryMode::Mirror && guide.sections == 2) {
        Some(guide) => toward(free, Point { x: -guide.axis.y, y: guide.axis.x }),
        None => toward(toward(free, Point { x: 1., y: 0. }), Point { x: 0., y: 1. }),
    }
}

pub(super) fn guide_lines(geometry: RulerGeometry, bounds: Rect, unit: f32, gapped: bool) -> Vec<[Point; 2]> {
    if let RulerGeometry::Perspective(perspective) = geometry {
        if perspective.is_isometric() { return Vec::new(); }
        return perspective.horizon_axis().map_or_else(Vec::new, |u| perspective.bend_piece(perspective.origin(), u, Some(bounds), unit));
    }
    if let RulerGeometry::Ellipse { center, axis_a, axis_b, .. } = geometry {
        return layer_core::GuideCurve::Ellipse { center, axis_a, axis_b }.sample_segments(0., std::f64::consts::TAU, unit);
    }
    let line = |origin, direction| RulerConstraint::single(origin, Some(direction)).clipped(bounds);
    let Some(guide) = geometry.symmetry() else {
        let (origin, Some(end)) = geometry.handles() else { return Vec::new() };
        let mut axis = RulerConstraint::single(origin, None);
        axis.resolve(end);
        return axis.clipped(bounds).into_iter().collect();
    };
    if guide.sections == 2 { return line(guide.center, guide.axis).into_iter().collect(); }
    let gap = if gapped { 1.5 * unit / (PI / f32::from(guide.sections)).sin() } else { 0. };
    guide.rays().filter_map(|ray| {
        let along = |p: Point| (p.x - guide.center.x) * ray.x + (p.y - guide.center.y) * ray.y;
        let ends = line(guide.center, ray)?.map(|p| along(p).max(gap));
        (ends[1] > ends[0]).then(|| ends.map(|t| Point { x: guide.center.x + ray.x * t, y: guide.center.y + ray.y * t }))
    }).collect()
}

const MAX_RECENT_GUIDES: usize = 32;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum GuideChoice {
    #[default]
    Auto,
    None,
    Recent(Vec<PortableId>),
}
impl GuideChoice {
    pub(super) fn promote(&mut self, ruler: Ruler) {
        if ruler.geometry.kind() == RulerKind::Symmetry { return; }
        if !ruler.geometry.is_page_wide() {
            if *self == Self::None { *self = Self::Auto; }
            return;
        }
        let mut ids = match std::mem::take(self) {
            Self::Recent(ids) => ids,
            Self::Auto | Self::None => Vec::new(),
        };
        ids.retain(|&id| id != ruler.id);
        ids.insert(0, ruler.id);
        ids.truncate(MAX_RECENT_GUIDES);
        *self = Self::Recent(ids);
    }
    pub(super) fn saved(&self, doc: &layer_core::Document) -> Option<crate::session_recovery::SavedGuideChoice> {
        match self {
            Self::Auto => None,
            Self::None => Some(crate::session_recovery::SavedGuideChoice::None),
            Self::Recent(ids) => ids
                .iter()
                .copied()
                .find(|&id| doc.rulers().any(|r| r.id == id && !r.paused && r.geometry.is_page_wide()))
                .map(crate::session_recovery::SavedGuideChoice::Guide),
        }
    }
    pub(super) fn from_saved(saved: Option<crate::session_recovery::SavedGuideChoice>) -> Self {
        match saved {
            None => Self::Auto,
            Some(crate::session_recovery::SavedGuideChoice::None) => Self::None,
            Some(crate::session_recovery::SavedGuideChoice::Guide(id)) => Self::Recent(vec![id]),
        }
    }
}

pub(super) struct RulerInteraction {
    pub kind: RulerKind,
    pub selected: Option<PortableId>,
    pub(super) recent_symmetry: Option<PortableId>,
    pub(super) choice: GuideChoice,
    last_layer: Option<layer_core::OccurrenceHandle>,
    pub(super) edge_target: Option<usize>,
    pub(super) selected_line: Option<usize>,
    pub(super) face: Option<PerspectiveFace>,
    pub(super) station_point: bool,
    pub(super) parallel: bool,
    pub(super) rings: bool,
    pub(super) ellipse_circle: bool,
    pub visible: bool,
    pub snapping: bool,
    pub(super) preview: Option<Ruler>,
    pub(super) drag: Option<Drag>,
    pub(super) matching: Option<super::perspective_guides::PerspectiveMatch>,
    pub(super) prompt: Option<super::perspective_guides::PerspectivePrompt>,
    pub(super) shape_drag: Option<super::perspective_guides::ShapeDrag>,
    pub(super) choosing: super::ruler_choosing::RulerChoosing,
}
impl RulerInteraction {
    pub(super) fn working_on_object(&self) -> bool { self.drag.as_ref().is_some_and(|d| d.existing && (d.moved || (!d.part.is_body() && !matches!(d.part, Grab::PerspectiveEdge { .. })))) }
}
impl Default for RulerInteraction {
    fn default() -> Self {
        Self {
            kind: RulerKind::Straight,
            selected: None,
            recent_symmetry: None,
            choice: GuideChoice::Auto,
            last_layer: None,
            edge_target: None,
            selected_line: None,
            face: None,
            station_point: false,
            parallel: false,
            rings: false,
            ellipse_circle: false,
            visible: true,
            snapping: true,
            preview: None,
            drag: None,
            matching: None,
            prompt: None,
            shape_drag: None,
            choosing: Default::default(),
        }
    }
}

impl<B: CanvasRenderer> UiSession<B> {
    pub(super) fn active_guide(&self) -> layer_core::ActiveGuide {
        match &self.rulers.choice {
            GuideChoice::Auto => layer_core::ActiveGuide::Auto,
            GuideChoice::None => layer_core::ActiveGuide::None,
            GuideChoice::Recent(ids) => {
                let doc = self.engine.document();
                ids.iter()
                    .copied()
                    .find(|&id| {
                        doc.rulers().any(|r| {
                            r.id == id
                                && !r.paused
                                && doc.ruler_reaches_active_layer(&r)
                                && r.geometry.is_page_wide()
                        })
                    })
                    .map_or(layer_core::ActiveGuide::Auto, layer_core::ActiveGuide::Guide)
            }
        }
    }
    fn recent_guide_of(&self, kind: RulerKind) -> Option<Ruler> {
        let doc = self.engine.document();
        if kind == RulerKind::Symmetry {
            return doc.rulers().find(|r| Some(r.id) == self.rulers.recent_symmetry && r.geometry.kind() == kind);
        }
        let GuideChoice::Recent(ids) = &self.rulers.choice else { return None };
        ids.iter().find_map(|&id| doc.rulers().find(|r| r.id == id && r.geometry.kind() == kind))
    }
    pub(super) fn sync_ruler_snapping(&mut self) {
        if let Some(id) = self.rulers.selected
            && let Some(ruler) = self.engine.document().rulers().find(|r| r.id == id)
        {
            match ruler.geometry {
                RulerGeometry::Straight { parallel, .. } => self.rulers.parallel = parallel,
                RulerGeometry::Ellipse { rings, .. } => self.rulers.rings = rings,
                _ => {}
            }
        }
        self.engine.set_ruler_snapping(
            (self.rulers.visible && self.rulers.snapping).then(|| HIT_DISTANCE * self.ruler_unit()),
        );
        self.engine.set_active_guide(self.active_guide());
    }
    pub(super) fn repeat_on(&self, kind: RulerKind) -> bool {
        match kind {
            RulerKind::Straight => self.rulers.parallel,
            RulerKind::Ellipse => self.rulers.rings,
            _ => false,
        }
    }
    pub(super) fn selected_ruler(&self) -> Option<Ruler> {
        let id = self.rulers.selected.filter(|_| self.rulers.visible)?;
        let saved = self.engine.document().rulers().find(|r| r.id == id)?;
        Some(self.rulers.preview.filter(|r| r.id == id).map_or(saved, |preview| Ruler { geometry: preview.geometry, ..saved }))
    }
    pub(super) fn select_ruler(&mut self, ruler: Ruler) {
        if self.rulers.selected != Some(ruler.id) {
            self.rulers.edge_target = None;
            self.rulers.selected_line = None;
        }
        self.rulers.selected = Some(ruler.id);
        self.rulers.kind = ruler.geometry.kind();
        if self.rulers.kind == RulerKind::Symmetry {
            self.rulers.recent_symmetry = Some(ruler.id);
        } else if !ruler.paused {
            self.rulers.choice.promote(ruler);
        }
        if let LayerCanvasTool::Ruler { kind } = &mut self.layer_interaction.tool { *kind = self.rulers.kind; }
        self.rulers.visible = true;
        self.sync_ruler_snapping();
    }
    pub(super) fn choose_ruler_kind(&mut self, kind: RulerKind) {
        self.rulers.kind = kind;
        match self.find_guide(kind) {
            Some(guide) => self.select_ruler(guide),
            None => {
                self.rulers.selected = None;
                self.rulers.edge_target = None;
                self.rulers.selected_line = None;
            }
        }
    }
    pub(super) fn ruler_command(&mut self, command: CommandId) -> Result<(), String> {
        self.require_idle()?;
        match command {
            CommandId::ShowRulers => self.rulers.visible = !self.rulers.visible,
            CommandId::SnapRulers => self.rulers.snapping = !self.rulers.snapping,
            CommandId::PauseRuler => self.change_ruler(|ruler| ruler.paused = !ruler.paused)?,
            CommandId::CenterRuler => {
                let middle = self.page_middle();
                self.change_ruler(|ruler| match ruler.geometry {
                    RulerGeometry::Perspective(p) => ruler.geometry = RulerGeometry::Perspective(center_perspective(p, middle, shown_angle(ruler.geometry).unwrap_or(0.))),
                    _ => if let Some(center) = ruler.geometry.center() {
                        ruler.geometry = ruler.geometry.translated(Point { x: middle.x - center.x, y: middle.y - center.y });
                    }
                })?;
            }
            CommandId::NewSymmetryRuler => self.add_symmetry()?,
            CommandId::NewPerspectiveRuler => {
                let copy = self.selected_ruler()
                    .or_else(|| self.engine.document().page_guide(self.active_guide()))
                    .or_else(|| self.engine.document().leading_guide(RulerKind::Perspective))
                    .and_then(|r| r.geometry.perspective());
                self.add_perspective(copy)?;
            }
            CommandId::DeleteRuler => {
                let held_ruler = self.finger_object_kind(super::finger_input::FingerObjectKind::Ruler);
                let selected = self.selected_ruler().filter(|_| self.guide_bar_tool() || held_ruler).ok_or("Select a guide first")?;
                self.edit_rulers(|rulers| rulers.retain(|r| r.id != selected.id))?;
                self.rulers.selected = None;
                self.rulers.edge_target = None;
                self.rulers.selected_line = None;
                if held_ruler { self.let_go_of_finger_object(true); }
            }
            _ => return Err("Unknown ruler action".into()),
        }
        self.sync_ruler_snapping();
        self.refresh_tools();
        self.layer_interaction.changed = true;
        Ok(())
    }
    pub(super) fn ruler_action(&mut self, action: RulerAction) -> Result<(), String> {
        self.require_idle()?;
        match action {
            RulerAction::Symmetry { mode, sections } => self.change_ruler(|ruler| {
                ruler.geometry = repeating(ruler.geometry, mode, sections);
            })?,
            RulerAction::PerspectivePreset { preset } => {
                let page = self.page_size();
                self.change_ruler(|ruler| if let RulerGeometry::Perspective(p) = &mut ruler.geometry && p.active_preset() != preset {
                    *p = Perspective::preset(preset, page, Some(*p));
                })?;
                self.rulers.edge_target = None;
                self.rulers.selected_line = None;
            }
            RulerAction::PerspectiveDirection { slot } => {
                let slot = usize::from(slot);
                if slot >= layer_core::MAX_PERSPECTIVE_SLOTS { return Err("Unknown ruler action".into()); }
                let target = if self.guide_bar_tool() {
                    self.selected_ruler().filter(|r| r.geometry.perspective().is_some())
                } else {
                    self.engine
                        .document()
                        .page_guide(self.active_guide())
                        .filter(|r| r.geometry.perspective().is_some())
                        .or_else(|| self.selected_ruler().filter(|r| r.geometry.perspective().is_some()))
                };
                let mut ruler = target.ok_or("Select a guide first")?;
                if let RulerGeometry::Perspective(p) = &mut ruler.geometry && p.target(slot).is_some() {
                    p.off.toggle(slot);
                }
                self.put_ruler(ruler)?;
            }
            RulerAction::PerspectiveEdge { slot } => {
                let p = self.selected_ruler().and_then(|r| r.geometry.perspective()).ok_or("Select a guide first")?;
                self.rulers.edge_target = (p.settable_slots().count() > 1)
                    .then(|| slot.map(usize::from).filter(|&s| p.is_settable(s)))
                    .flatten();
                self.rulers.selected_line = None;
            }
            RulerAction::PerspectiveFace { face } => {
                self.rulers.face = face;
            }
            RulerAction::PerspectiveGrid { face } => {
                let page = self.page_size();
                self.change_ruler(|r| if let RulerGeometry::Perspective(p) = &mut r.geometry { *p = p.with_grid_face(face, page); })?;
            }
            RulerAction::PerspectiveGridSnap => self.change_ruler(|r| if let RulerGeometry::Perspective(p) = &mut r.geometry && let Some(g) = &mut p.grid { g.snap = !g.snap; })?,
            RulerAction::StartMarkSquare => self.start_perspective_prompt(super::perspective_guides::PromptKind::MarkSquare, "Turn the grid on first")?,
            RulerAction::ResetPerspectiveSquare => self.change_ruler(|r| if let RulerGeometry::Perspective(p) = &mut r.geometry && let Some(g) = p.grid { *p = p.reset_square(g.face); })?,
            RulerAction::ToggleStationPoint => self.rulers.station_point = !self.rulers.station_point,
            RulerAction::ToggleFisheye => {
                let page = self.page_size();
                self.change_ruler(|r| if let RulerGeometry::Perspective(p) = &mut r.geometry { *p = p.toggle_fisheye(page); })?;
            }
            RulerAction::StartMatchPicture => self.start_match_picture()?,
            RulerAction::StartAddPoint => self.start_perspective_prompt(super::perspective_guides::PromptKind::AddPoint, "At most three extra points")?,
            RulerAction::ToggleLockPoint { slot } => self.change_ruler(|r| if let RulerGeometry::Perspective(p) = &mut r.geometry { *p = p.toggle_lock(usize::from(slot)); })?,
            RulerAction::StartAddLine { slot } => self.start_perspective_prompt(super::perspective_guides::PromptKind::AddLine(usize::from(slot)), "Cannot add another line")?,
            RulerAction::DeletePerspectiveLine { index } => {
                self.change_ruler(|r| if let RulerGeometry::Perspective(p) = &mut r.geometry { *p = p.delete_line(usize::from(index)); })?;
                self.rulers.selected_line = None;
            }
            RulerAction::DeletePerspectivePoint { slot } => {
                let slot = usize::from(slot);
                self.change_ruler(|ruler| if let RulerGeometry::Perspective(p) = &mut ruler.geometry { *p = p.delete_point(slot); })?;
                if self.rulers.edge_target == Some(slot) { self.rulers.edge_target = None; }
                self.rulers.selected_line = None;
            }
            RulerAction::ToggleParallel => {
                let on = !self.repeat_on(RulerKind::Straight);
                if self.selected_ruler().is_some_and(|r| r.geometry.kind() == RulerKind::Straight) {
                    self.change_ruler(|r| if let RulerGeometry::Straight { parallel, .. } = &mut r.geometry { *parallel = on; })?;
                } else {
                    self.rulers.parallel = on;
                }
            }
            RulerAction::ToggleEllipseCircle => self.rulers.ellipse_circle = !self.rulers.ellipse_circle,
            RulerAction::ToggleEllipseRings => {
                let on = !self.repeat_on(RulerKind::Ellipse);
                if self.selected_ruler().is_some_and(|r| r.geometry.kind() == RulerKind::Ellipse) {
                    self.change_ruler(|r| if let RulerGeometry::Ellipse { rings, .. } = &mut r.geometry { *rings = on; })?;
                } else {
                    self.rulers.rings = on;
                }
            }
            RulerAction::Select { guide } => {
                let ruler = self.engine.document().rulers().find(|r| r.id == guide).ok_or("Select a guide first")?;
                if !self.guide_bar_tool() {
                    self.rulers.snapping = true;
                }
                self.select_ruler(ruler);
            }
            RulerAction::ChooseNone => {
                self.rulers.choice = GuideChoice::None;
                self.sync_ruler_snapping();
            }
            RulerAction::AdjustGuides => {
                let guide = self.adjust_target_guide().ok_or("Select a guide first")?;
                self.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Ruler { kind: guide.geometry.kind() } })?;
                self.select_ruler(guide);
                self.refresh_document();
            }
            RulerAction::Layer { layer } => self.change_ruler(|ruler| ruler.layer = layer)?,
            RulerAction::Color { color } => self.state.settings.guide_look.color = color,
        }
        self.refresh_tools();
        self.layer_interaction.changed = true;
        Ok(())
    }
    pub(super) fn recall_action(&mut self, action: UiAction) -> UiAction {
        let UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Ruler { kind } } } = action else { return action };
        self.rulers.kind = kind;
        UiAction::Invoke { command: CommandId::Ruler }
    }
    pub(super) fn guide_bar_tool(&self) -> bool {
        matches!(self.layer_interaction.tool, LayerCanvasTool::Ruler { .. } | LayerCanvasTool::Move)
    }
    pub(super) fn page_size(&self) -> Point {
        let [width, height] = self.engine.document().composition().size;
        Point { x: width as f32, y: height as f32 }
    }
    fn page_middle(&self) -> Point { page_middle(self.page_size()) }
    pub(super) fn page_bounds(&self) -> Rect { Rect { min: Point::default(), max: self.page_size() } }
    fn edit_rulers(&mut self, change: impl FnOnce(&mut Vec<Ruler>)) -> Result<(), String> {
        let before = self.engine.document().rulers().collect::<Vec<_>>();
        let mut rulers = before.clone();
        change(&mut rulers);
        if rulers == before { return Ok(()); }
        let edit = self.engine.document().ruler_edit(rulers).map_err(|e| e.to_string())?;
        self.layer_edit(edit)
    }
    fn change_ruler(&mut self, change: impl FnOnce(&mut Ruler)) -> Result<(), String> {
        let selected = self.selected_ruler().ok_or("Select a guide first")?.id;
        let mut ruler = self.engine.document().rulers().find(|r| r.id == selected).ok_or("Select a guide first")?;
        change(&mut ruler);
        self.put_ruler(ruler)
    }
    pub(super) fn put_ruler(&mut self, ruler: Ruler) -> Result<(), String> {
        let doc = self.engine.document();
        let kind = ruler.geometry.kind();
        let existed = doc.rulers().find(|r| r.id == ruler.id);
        let rivals: Vec<_> = if kind.exclusive() && !ruler.paused {
            doc.rulers().filter(|r| r.id != ruler.id && !r.paused && r.geometry.kind() == kind && doc.rulers_share_a_layer(r, &ruler)).map(|r| r.id).collect()
        } else { Vec::new() };
        self.edit_rulers(|rulers| {
            for rival in rulers.iter_mut().filter(|r| rivals.contains(&r.id)) { rival.paused = true; }
            match rulers.iter_mut().find(|r| r.id == ruler.id) {
                Some(saved) => *saved = ruler,
                None => rulers.push(ruler),
            }
        })?;
        let created = existed.is_none();
        let became_page_wide = existed.is_some_and(|old| !old.geometry.is_page_wide() && ruler.geometry.is_page_wide());
        let unpaused = existed.is_some_and(|old| old.paused && !ruler.paused);
        if (created && !ruler.paused) || became_page_wide || unpaused {
            self.rulers.choice.promote(ruler);
        }
        self.sync_ruler_snapping();
        Ok(())
    }
    pub(super) fn new_guide_layer(&self, kind: RulerKind) -> Option<PortableId> {
        let doc = self.engine.document();
        let lead = if kind == RulerKind::Perspective {
            doc.page_guide(self.active_guide())
                .filter(|r| r.geometry.kind() == kind)
                .or_else(|| doc.leading_guide(kind))
        } else {
            doc.leading_guide(kind)
        };
        if let Some(lead) = lead { return lead.layer; }
        let elsewhere = doc.rulers().any(|r| !r.paused && r.geometry.kind() == kind);
        elsewhere.then(|| doc.working.occurrence.and_then(|at| doc.artwork.occurrences.id(at))).flatten()
    }
    fn add_symmetry(&mut self) -> Result<(), String> {
        let (center, bounds) = (self.page_middle(), self.page_bounds());
        let mut taken: Vec<_> = self.engine.document().rulers().filter(|r| r.geometry.kind() == RulerKind::Symmetry)
            .flat_map(|r| guide_lines(r.geometry, bounds, 1., false)).filter_map(|[from, to]| {
                let angle = (to.y - from.y).atan2(to.x - from.x);
                let apart = (center.x - from.x) * angle.sin() - (center.y - from.y) * angle.cos();
                (apart.abs() < 1.).then(|| wrapped(angle, PI))
            }).collect();
        taken.sort_by(f32::total_cmp);
        let free = |index: usize| taken.get(index + 1).copied().unwrap_or(taken[0] + PI) - taken[index];
        let widest = (0..taken.len()).reduce(|best, next| if free(next) > free(best) + ANGLE_ERROR { next } else { best });
        let angle = widest.map_or(FRAC_PI_2, |index| wrapped(taken[index] + free(index) * 0.5, PI));
        let upright = RulerGeometry::from_drag(RulerKind::Symmetry, center, Point { x: center.x, y: center.y * 0.5 });
        let geometry = if angle == FRAC_PI_2 { upright } else { upright.turned_to(if angle == 0. { 0. } else { angle - PI }, center) };
        let guide = Ruler { layer: self.new_guide_layer(RulerKind::Symmetry), ..Ruler::new(PortableId::random(), geometry) };
        self.put_ruler(guide)?;
        self.select_ruler(guide);
        Ok(())
    }
    fn find_guide(&self, kind: RulerKind) -> Option<Ruler> {
        let doc = self.engine.document();
        let saved = || doc.rulers().filter(|r| r.geometry.kind() == kind);
        let working = match kind {
            RulerKind::Symmetry => doc.leading_guide(kind).or_else(|| saved().find(|r| !r.paused)),
            RulerKind::Perspective => doc
                .page_guide(self.active_guide())
                .filter(|r| r.geometry.kind() == kind)
                .or_else(|| doc.leading_guide(kind))
                .or_else(|| saved().find(|r| !r.paused)),
            _ => None,
        };
        working
            .or_else(|| saved().find(|r| Some(r.id) == self.rulers.selected))
            .or_else(|| self.recent_guide_of(kind))
            .or_else(|| saved().next_back())
    }
    pub(super) fn choose_guide(&mut self, kind: RulerKind) -> Result<(), String> {
        match self.find_guide(kind) {
            Some(guide) => self.select_ruler(guide),
            None if kind == RulerKind::Symmetry => self.add_symmetry()?,
            None if kind == RulerKind::Perspective => self.add_perspective(None)?,
            None => return Ok(()),
        }
        self.refresh_tools();
        self.layer_interaction.changed = true;
        Ok(())
    }
    pub(super) fn working_symmetry(&self) -> Option<layer_core::Symmetry> {
        (self.rulers.visible && self.rulers.snapping && self.tool_mirrors()).then(|| self.engine.document().symmetry()).flatten()
    }
    pub(super) fn symmetry_within(&self, [x, y]: [f64; 2]) -> Option<layer_core::Symmetry> {
        self.working_symmetry().map(|guide| guide.translated(Point { x: -x as f32, y: -y as f32 }))
    }
    fn tool_mirrors(&self) -> bool {
        use LayerCanvasTool as Tool;
        match self.layer_interaction.tool {
            Tool::Paint => self.engine.configured_brush().execution.mirrors(),
            Tool::LassoFill | Tool::Figure { .. } | Tool::Region { .. } | Tool::EncloseFill { .. } | Tool::PaintUnfilled { .. } | Tool::Select | Tool::RefineEdge => true,
            Tool::Selection { kind } => kind != SelectionTool::Tonal,
            _ => false,
        }
    }
    fn guide_leads(&self, ruler: &Ruler) -> bool {
        if ruler.geometry.kind() == RulerKind::Symmetry {
            return self.engine.document().leading_guide(RulerKind::Symmetry).is_none_or(|leader| leader.id == ruler.id);
        }
        if let Some(drag) = self.rulers.drag.as_ref().filter(|d| !d.existing) {
            if drag.original.id == ruler.id {
                return true;
            }
            if drag.original.geometry.is_page_wide() && ruler.geometry.is_page_wide() {
                return false;
            }
        }
        if self.rulers.choice == GuideChoice::None {
            return false;
        }
        !ruler.geometry.is_page_wide()
            || self.engine.document().page_guide(self.active_guide()).is_some_and(|leader| leader.id == ruler.id)
    }
    pub(super) fn tool_uses_ruler(&self, kind: RulerKind) -> bool {
        use LayerCanvasTool as Tool;
        match self.layer_interaction.tool {
            Tool::Transform => self.operation.snapping && kind != RulerKind::Symmetry,
            Tool::Move if kind != RulerKind::Symmetry => self.operation.snapping,
            Tool::Move | Tool::Ruler { .. } | Tool::Hand | Tool::Zoom | Tool::RotateView | Tool::PickVisible | Tool::PickLayer => self.rulers.snapping,
            _ if !self.rulers.snapping => false,
            _ if kind == RulerKind::Symmetry => self.tool_mirrors(),
            Tool::Paint => true,
            Tool::Figure { shape: FigureShape::Line | FigureShape::Path, .. } => kind != RulerKind::Ellipse,
            Tool::Figure { .. } | Tool::Selection { kind: SelectionTool::Rectangle | SelectionTool::Ellipse } => {
                kind == RulerKind::Perspective
                    && (!matches!(self.layer_interaction.tool, Tool::Selection { .. }) || self.selection_tools.options.constraint != SelectionConstraint::Size)
            }
            _ => false,
        }
    }
    pub(super) fn working_perspective(&self) -> Option<Perspective> {
        if !self.rulers.visible || !self.tool_uses_ruler(RulerKind::Perspective) || self.selection_masks.target().is_some() {
            return None;
        }
        self.engine.document().working_rulers_for(self.active_guide()).find_map(|r| r.geometry.perspective())
    }
    fn tool_uses_geometry(&self, g: RulerGeometry) -> bool {
        self.tool_uses_ruler(g.kind()) && !(matches!(self.layer_interaction.tool, LayerCanvasTool::Figure { shape: FigureShape::Line | FigureShape::Path, .. }) && g.perspective().is_some_and(Perspective::fisheye_active))
    }
    pub(super) fn guide_works(&self, ruler: &Ruler) -> bool {
        !ruler.paused && self.engine.document().ruler_reaches_active_layer(ruler) && self.guide_leads(ruler) && self.tool_uses_geometry(ruler.geometry)
    }
    fn guide_rest(&self, ruler: &Ruler, sole: bool) -> Option<std::sync::Arc<str>> {
        if self.guide_works(ruler) { return None; }
        let l = self.localization();
        if ruler.paused { return Some(l.text(MessageId::TOOL_RULER_PAUSED)); }
        let doc = self.engine.document();
        if doc.ruler_reaches_active_layer(ruler) { return self.guide_leads(ruler).then(|| l.text(MessageId::TOOL_RULER_SNAP_OFF)); }
        let layer = doc.scene().occurrence(doc.artwork.occurrences.resolve(ruler.layer?)?)?;
        if !sole { return Some(layer.name.as_ref().into()); }
        let mut args = localization::FluentArgs::new();
        args.set("layer", layer.name.as_ref());
        Some(l.format(MessageId::TOOL_RULER_ONLY_ON, &args).into())
    }
    pub(super) fn snapping_rulers(&self) -> impl Iterator<Item = Ruler> + '_ {
        self.engine.document().working_rulers_for(self.active_guide()).filter(|_| self.rulers.visible)
    }
    pub(super) fn ruler_controls(&self) -> Vec<ToolSetting> {
        let geometry = self.selected_ruler().map(|r| r.geometry);
        let l = self.localization();
        let setting = |id, label_id, numeric, value| ToolSetting {
            preview: false, id, label: l.text(label_id), label_id, group_id: "", group: std::sync::Arc::from(""), numeric, value, details: Default::default(),
        };
        let sections = geometry.and_then(|g| g.symmetry()).map(|guide| {
            let step = if guide.mode == SymmetryMode::Mirror { 2. } else { 1. };
            setting("ruler_sections", MessageId::TOOL_CONTROL_RULER_SECTIONS, NumericControl::number(2., f64::from(layer_core::MAX_SYMMETRY_SECTIONS), step, 0), f32::from(guide.sections))
        });
        let angle = geometry.and_then(|g| {
            let angle = shown_angle(g)?;
            let numeric = if g.perspective().is_some() {
                NumericControl { soft_min: -f64::from(FRAC_PI_4), soft_max: f64::from(FRAC_PI_4), default_value: Some(0.), ..NumericControl::degrees(-f64::from(PI), f64::from(PI)) }
            } else {
                NumericControl::degrees(0., angle_range(g).into())
            };
            Some(setting("ruler_angle", MessageId::TOOL_CONTROL_TRANSFORM_ANGLE, numeric, angle))
        });
        let page = self.page_size();
        let grid_size = matches!(self.layer_interaction.tool, LayerCanvasTool::Ruler { .. })
            .then(|| geometry.and_then(|g| g.perspective()).and_then(|p| p.grid_size_px(page.x))).flatten()
            .map(|px| {
                let soft_max = (f64::from(page.x.min(page.y)) * 0.5).floor().clamp(2., 65_536.);
                let soft_min = 4f64.min(soft_max * 0.5).max(1.);
                let control = NumericControl {
                    kind: NumericKind::Slider,
                    mapping: NumericMapping::Log,
                    soft_min,
                    soft_max,
                    ..NumericControl::whole_pixels(1., 65_536.)
                };
                setting("ruler_grid_size", MessageId::TOOL_PERSPECTIVE_GRID_SIZE, control, px.clamp(1., 65_536.))
            });
        let lens = geometry.and_then(|g| g.perspective()).filter(|p| !p.is_isometric()).map(|p| {
            let mm = p.lens_mm(page);
            let numeric = NumericControl {
                kind: NumericKind::Slider,
                mapping: NumericMapping::Log,
                soft_min: 14.,
                soft_max: 200.,
                unset: mm.is_none(),
                ..NumericControl::number(f64::from(layer_core::PERSPECTIVE_LENS_MIN_MM), f64::from(layer_core::PERSPECTIVE_LENS_MAX_MM), 1., 0).unit("mm")
            };
            let mut s = setting("ruler_lens", MessageId::TOOL_PERSPECTIVE_LENS, numeric, mm.unwrap_or(50.));
            s.details.disabled = !p.can_change_lens();
            s
        });
        let turn = geometry.and_then(|g| g.perspective()).filter(|p| matches!(p.points, layer_core::PerspectivePoints::Two { .. } | layer_core::PerspectivePoints::Three { .. })).map(|p| {
            let rad = p.turn_angle(page.x);
            let numeric = NumericControl {
                unset: rad.is_none(),
                ..NumericControl::degrees(0., f64::from(FRAC_PI_2))
            };
            let mut s = setting("ruler_turn", MessageId::TOOL_PERSPECTIVE_TURN, numeric, rad.unwrap_or(FRAC_PI_4));
            s.details.disabled = !p.can_change_turn();
            s
        });
        let bend = geometry.and_then(|g| g.perspective()).and_then(|p| p.active_fisheye()).map(|fe| {
            setting("ruler_bend", MessageId::TOOL_PERSPECTIVE_BEND, NumericControl { default_value: Some(1.), ..NumericControl::percent() }, fe.bend)
        });
        let look = matches!(self.layer_interaction.tool, LayerCanvasTool::Ruler { .. }).then_some(self.state.settings.guide_look);
        let look_items = look.into_iter().flat_map(|look| {
            [
                Some(setting(GUIDE_OPACITY, MessageId::TOOL_SETTING_OPACITY, GuideLook::opacity_control(), look.opacity)),
                Some(setting(GUIDE_THICKNESS, MessageId::BRUSH_SETTINGS_THICKNESS, GuideLook::thickness_control(), look.thickness)),
                (geometry.and_then(|g| g.perspective()).is_some_and(|p| p.grid.is_none())
                    || geometry.is_some_and(RulerGeometry::has_repeat_lines))
                    .then(|| setting(GUIDE_LINES, MessageId::TOOL_CONTROL_RULER_LINES, GuideLook::lines_control(), f32::from(look.lines))),
            ].into_iter().flatten()
        });
        if self.rulers.matching.is_some() || self.rulers.prompt.is_some() { return look_items.collect(); }
        sections.into_iter().chain(grid_size).chain(angle).chain(lens).chain(turn).chain(bend).chain(look_items).collect()
    }
    pub(super) fn set_guide_look(&mut self, id: &str, value: f32) -> Result<bool, String> {
        let control = self.ruler_controls().into_iter().find(|c| c.id == id).ok_or("Choose the Ruler tool first")?;
        control.numeric.validate(value, control.label.as_ref()).map_err(|reason| reason.message(self.localization()))?;
        let look = &mut self.state.settings.guide_look;
        match id {
            GUIDE_OPACITY => look.opacity = value,
            GUIDE_THICKNESS => look.thickness = value,
            GUIDE_LINES => look.lines = value.round() as u8,
            _ => return Err("Choose the Ruler tool first".into()),
        }
        self.refresh_tools();
        self.layer_interaction.changed = true;
        Ok(control.value != value)
    }
    pub(super) fn set_ruler_control(&mut self, id: &str, value: f32, commit: bool) -> Result<(), String> {
        self.require_idle()?;
        let control = self.ruler_controls().into_iter().find(|c| c.id == id).ok_or("Select a guide first")?;
        if control.details.disabled { return Err("Unlock locked points first".into()); }
        control.numeric.validate(value, control.label.as_ref()).map_err(|reason| reason.message(self.localization()))?;
        let mut ruler = self.engine.document().rulers().find(|r| Some(r.id) == self.rulers.selected).ok_or("Select a guide first")?;
        let value = if id == "ruler_angle"
            && ruler.geometry.perspective().is_some()
            && (!commit || self.rulers.preview.is_some())
            && value.abs() < 2f32.to_radians()
        {
            0.
        } else {
            value
        };
        ruler.geometry = match (ruler.geometry.symmetry(), ruler.geometry.perspective(), shown_angle(ruler.geometry), ruler.geometry.angle()) {
            (Some(guide), ..) if id == "ruler_sections" => repeating(ruler.geometry, guide.mode, value as u8),
            (_, Some(perspective), ..) if id == "ruler_grid_size" => RulerGeometry::Perspective(perspective.with_grid_size_px(value, self.page_size().x)),
            (_, Some(perspective), ..) if id == "ruler_lens" => RulerGeometry::Perspective(perspective.with_lens(value, self.page_size())),
            (_, Some(perspective), ..) if id == "ruler_turn" => RulerGeometry::Perspective(perspective.with_turn(value, self.page_size().x)),
            (_, Some(perspective), ..) if id == "ruler_bend" => RulerGeometry::Perspective(perspective.with_fisheye_bend(value)),
            (_, _, Some(shown), Some(angle)) if id == "ruler_angle" && wrapped(value - shown, TAU) > ANGLE_ERROR => ruler.geometry.turned_to(angle + value - shown, self.page_middle()),
            _ => ruler.geometry,
        };
        self.rulers.preview = Some(ruler);
        if commit { self.commit_ruler_preview(false)?; }
        self.refresh_file_state();
        self.refresh_tools();
        self.layer_interaction.changed = true;
        Ok(())
    }
    pub(super) fn has_changed_ruler_preview(&self) -> bool {
        let Some(preview) = self.rulers.preview else { return false };
        match self.engine.document().rulers().find(|r| r.id == preview.id) {
            Some(saved) => preview.geometry != saved.geometry,
            None => self.rulers.drag.as_ref().is_some_and(|d| !d.existing && d.moved && preview.geometry.validate().is_ok()),
        }
    }
    pub(super) fn commit_ruler_preview(&mut self, creates: bool) -> Result<bool, String> {
        let Some(preview) = self.rulers.preview.take() else { return Ok(false) };
        let saved = self.engine.document().rulers().find(|r| r.id == preview.id);
        match saved {
            Some(saved) => self.put_ruler(Ruler { geometry: preview.geometry, ..saved })?,
            None if creates => self.put_ruler(preview)?,
            None => {}
        }
        self.refresh_file_state();
        Ok(true)
    }
    pub(super) fn cancel_ruler_preview(&mut self) -> bool {
        let canceled = self.rulers.preview.take().is_some();
        if canceled {
            self.refresh_file_state();
            self.refresh_tools();
            self.layer_interaction.changed = true;
        }
        canceled
    }
    pub(super) fn drop_missing_ruler(&mut self) {
        if self.rulers.drag.is_some() { return; }
        let active = self.engine.document().working.occurrence;
        let layer_changed = active != self.rulers.last_layer;
        self.rulers.last_layer = active;
        let missing = |id: PortableId| !self.engine.document().rulers().any(|r| r.id == id);
        let (preview, selected) = (self.rulers.preview.is_some_and(|r| missing(r.id)), self.rulers.selected.is_some_and(missing));
        let matching = self.rulers.matching.as_ref().is_some_and(|m| missing(m.ruler.id));
        let prompt = self.rulers.prompt.is_some_and(|prompt| {
            !self.engine.document().rulers().any(|r| r.id == prompt.guide && r.geometry.perspective().is_some_and(|g| prompt.valid(g)))
        });
        if matching { self.cancel_match_picture(); }
        if prompt { self.cancel_perspective_prompt(); }
        if preview {
            self.try_retire_controls(control_offers::RetireEnd::Cancel, |s, e| {
                matches!(e.owner, control_offers::Owner::Setting(key) if s.controls.setting(key).is_some_and(|a| a.setting_id.starts_with("ruler_")))
            });
            self.cancel_ruler_preview();
        }
        if selected { self.rulers.selected = None; }
        let switched = layer_changed && self.follow_layer_guide();
        if switched { self.layer_interaction.changed = true; }
        let face_stale = self.shape_uses_perspective_face()
            && self.state.tool_extra.iter().find(|o| matches!(o, ToolOption::Choice { id: "perspective-face", .. })) != self.perspective_face_option().as_ref();
        let brush_guides_stale = self.layer_interaction.tool == LayerCanvasTool::Paint
            && !self.retouching()
            && self.state.tool_actions.iter().find(|a| a.command == CommandId::SnapRulers).and_then(|a| a.menu.as_deref())
                != self.brush_guides_menu().as_ref();
        let prev_repeat = (self.rulers.parallel, self.rulers.rings);
        self.sync_ruler_snapping();
        let repeat_changed = (self.rulers.parallel, self.rulers.rings) != prev_repeat;
        if matching || prompt || preview || selected || switched || face_stale || brush_guides_stale || repeat_changed { self.refresh_tools(); }
    }
    fn follow_layer_guide(&mut self) -> bool {
        let Some(selected) = self.rulers.selected.and_then(|id| self.engine.document().rulers().find(|r| r.id == id)) else { return false };
        let lead = if selected.geometry.kind() == RulerKind::Symmetry {
            self.engine.document().leading_guide(RulerKind::Symmetry)
        } else if selected.geometry.is_page_wide() {
            self.engine
                .document()
                .page_guide(self.active_guide())
                .filter(|r| r.geometry.kind() == selected.geometry.kind())
        } else {
            None
        };
        let Some(lead) = lead else { return false };
        if lead.id == selected.id { return false; }
        if self.rulers.preview.is_some_and(|r| r.id == selected.id) { self.rulers.preview = None; }
        self.rulers.selected = Some(lead.id);
        self.rulers.edge_target = None;
        self.rulers.selected_line = None;
        if lead.geometry.kind() == RulerKind::Symmetry { self.rulers.recent_symmetry = Some(lead.id); }
        true
    }
    pub(super) fn ruler_options(&self) -> Vec<ToolOption> {
        if self.rulers.matching.is_some() || self.rulers.prompt.is_some() { return vec![self.guide_colors()]; }
        let ruler = matches!(self.layer_interaction.tool, LayerCanvasTool::Ruler { .. });
        let saved = ruler.then(|| self.saved_guides()).flatten();
        saved
            .into_iter()
            .chain(self.symmetry_modes())
            .chain(self.perspective_directions())
            .chain(ruler.then(|| self.perspective_edge_sets()).flatten())
            .chain(ruler.then(|| self.perspective_grid_options()).into_iter().flatten())
            .chain(self.ellipse_circle_option())
            .chain(self.repeat_option())
            .chain(self.guide_layers())
            .chain(ruler.then(|| self.guide_colors()))
            .collect()
    }
    fn ellipse_circle_option(&self) -> Option<ToolOption> {
        let ellipse = self.layer_interaction.tool == LayerCanvasTool::Ruler { kind: RulerKind::Ellipse }
            || (matches!(self.layer_interaction.tool, LayerCanvasTool::Ruler { .. })
                && self.selected_ruler().is_some_and(|r| r.geometry.kind() == RulerKind::Ellipse));
        if !ellipse { return None; }
        Some(ToolOption::Checklist {
            id: "ellipse-circle",
            label: std::sync::Arc::from(""),
            before: Some(GUIDE_OPACITY),
            items: vec![ToolSetItem {
                enabled: true, disabled_reason: None, tooltip: None,
                label: self.localization().text(MessageId::TOOLBAR_1_1), icon: "",
                selected: self.rulers.ellipse_circle,
                action: UiAction::Ruler { action: RulerAction::ToggleEllipseCircle },
                tap_action: None, preview: None, changed: false,
            }],
        })
    }
    fn repeat_option(&self) -> Option<ToolOption> {
        if !matches!(self.layer_interaction.tool, LayerCanvasTool::Ruler { .. }) { return None; }
        let kind = self.selected_ruler().map_or(self.rulers.kind, |r| r.geometry.kind());
        let (id, label, action) = match kind {
            RulerKind::Straight => ("straight-parallel", MessageId::TOOL_RULERS_PARALLEL, RulerAction::ToggleParallel),
            RulerKind::Ellipse => ("ellipse-rings", MessageId::TOOL_RULER_RINGS, RulerAction::ToggleEllipseRings),
            _ => return None,
        };
        Some(ToolOption::Checklist {
            id,
            label: std::sync::Arc::from(""),
            before: Some(GUIDE_OPACITY),
            items: vec![ToolSetItem {
                enabled: true, disabled_reason: None, tooltip: None,
                label: self.localization().text(label), icon: "",
                selected: self.repeat_on(kind),
                action: UiAction::Ruler { action },
                tap_action: None, preview: None, changed: false,
            }],
        })
    }
    pub(super) fn guide_layers(&self) -> Option<ToolOption> {
        let chosen = self.selected_ruler()?.layer;
        let l = self.localization();
        let doc = self.engine.document();
        let scene = doc.scene();
        let active = doc.working.occurrence;
        let folder = active.and_then(|at| scene.parent(at));
        let item = |label: std::sync::Arc<str>, icon, layer: Option<PortableId>, enabled| ToolSetItem {
            enabled, disabled_reason: None, tooltip: None, label, icon, selected: enabled && layer == chosen,
            action: UiAction::Ruler { action: RulerAction::Layer { layer } }, tap_action: None, preview: None, changed: false,
        };
        let named = |at| {
            let occurrence = scene.occurrence(at)?;
            let group = occurrence.kind() == layer_core::LayerKind::Group;
            let (kind, icon) = if group { (MessageId::RESOURCES_LAYER_TYPE_GROUP, "folder") } else { (MessageId::RESOURCES_FILTER_SCOPE_LAYER, "layers") };
            Some(item(format!("{} · {}", l.text(kind), occurrence.name).into(), icon, doc.artwork.occurrences.id(at), true))
        };
        let elsewhere = chosen.and_then(|layer| doc.artwork.occurrences.resolve(layer)).filter(|at| Some(*at) != active && Some(*at) != folder);
        let group = folder.and_then(named).unwrap_or_else(|| item(l.text(MessageId::RESOURCES_LAYER_TYPE_GROUP), "folder", None, false));
        let items = std::iter::once(item(l.text(MessageId::RESOURCES_LAYER_ALL_LAYERS), "layers", None, true))
            .chain(elsewhere.and_then(named)).chain(active.and_then(named)).chain([group]).collect();
        let before = matches!(self.layer_interaction.tool, LayerCanvasTool::Ruler { .. }).then_some(GUIDE_OPACITY);
        Some(guide_choice("ruler-layer", l.text(MessageId::WORKSPACE_PANEL_LAYERS), before, items))
    }
    fn guide_colors(&self) -> ToolOption {
        let l = self.localization();
        let look = self.state.settings.guide_look;
        let items = std::iter::once((0, GUIDE_BLUE)).chain(crate::ACCENTS.iter().enumerate().take(crate::ACCENTS.len() - 1).skip(1).map(|(index, &(_, color))| (index, color)))
            .map(|(index, color)| ToolSetItem {
                enabled: true, disabled_reason: None, tooltip: None, label: crate::settings::accent_label(index, l).into(), icon: "palette", selected: look.color == color,
                action: UiAction::Ruler { action: RulerAction::Color { color } }, tap_action: None, preview: None, changed: false,
            }).collect();
        ToolOption::Choice {
            id: GUIDE_COLOR, label: l.text(MessageId::BRUSH_SETTINGS_SECTION_COLOR), segmented: false, labeled: false,
            columns: None, beside: None, before: Some(GUIDE_OPACITY), heading: Some(l.text(MessageId::SETTINGS_PAGE_APPEARANCE)), reset: Some(crate::ChoiceReset::Item(0)), items,
        }
    }
    pub(crate) fn has_brush_guides(&self) -> bool {
        let doc = self.engine.document();
        self.rulers.visible && doc.rulers().any(|r| !r.paused && doc.ruler_reaches_active_layer(&r))
    }
    pub(crate) fn brush_guides_active(&self) -> bool {
        self.layer_interaction.tool == LayerCanvasTool::Paint && !self.retouching() && self.has_brush_guides()
    }
    fn guide_display_name(&self, ruler: &Ruler) -> String {
        let key = (ruler.geometry.kind(), ruler.geometry.is_parallel());
        let same = || self.engine.document().rulers().filter(move |other| (other.geometry.kind(), other.geometry.is_parallel()) == key);
        let name = if key.1 {
            self.localization().text(MessageId::TOOL_RULERS_PARALLEL).to_string()
        } else {
            ToolVariant::Ruler { kind: key.0 }.label(self.localization())
        };
        let place = same().take_while(|other| other.id != ruler.id).count() + 1;
        if same().nth(1).is_none() { name } else { format!("{name} {place}") }
    }
    fn adjust_target_guide(&self) -> Option<Ruler> {
        let doc = self.engine.document();
        doc.page_guide(self.active_guide())
            .or_else(|| self.selected_ruler().filter(|r| !r.paused && doc.ruler_reaches_active_layer(r)))
            .or_else(|| {
                doc.rulers()
                    .rev()
                    .find(|r| !r.paused && doc.ruler_reaches_active_layer(r) && r.geometry.kind() != RulerKind::Symmetry)
            })
            .or_else(|| doc.symmetry_guide())
            .or_else(|| doc.rulers().next_back())
    }
    pub(crate) fn brush_guides_menu_sections(&self) -> Vec<Vec<ContextMenuItem>> {
        if !self.has_brush_guides() { return Vec::new(); }
        let doc = self.engine.document();
        let l = self.localization();
        let mut sections = Vec::new();
        let mut guides: Vec<ContextMenuItem> = doc
            .rulers()
            .filter(|r| !r.paused && doc.ruler_reaches_active_layer(r) && r.geometry.kind() != RulerKind::Symmetry)
            .map(|ruler| ContextMenuItem {
                selected: Some(self.guide_leads(&ruler)),
                exclusive: ruler.geometry.is_page_wide(),
                ..ContextMenuItem::command(
                    self.guide_display_name(&ruler),
                    UiAction::Ruler { action: RulerAction::Select { guide: ruler.id } },
                )
            })
            .collect();
        if !guides.is_empty() {
            guides.push(
                ContextMenuItem::command(
                    l.text(MessageId::SETTINGS_NONE).as_ref(),
                    UiAction::Ruler { action: RulerAction::ChooseNone },
                )
                .radio(self.rulers.choice == GuideChoice::None),
            );
            sections.push(guides);
        }
        if let Some(p) = doc.page_guide(self.active_guide()).and_then(|r| r.geometry.perspective()) {
            let dirs: Vec<_> = self
                .perspective_direction_items(p)
                .into_iter()
                .map(|item| ContextMenuItem {
                    selected: Some(item.selected),
                    exclusive: false,
                    ..ContextMenuItem::command(item.label.as_ref(), item.action)
                })
                .collect();
            if !dirs.is_empty() {
                sections.push(dirs);
            }
        }
        sections.push(vec![ContextMenuItem::command(
            l.text(MessageId::TOOL_RULER_ADJUST_GUIDES).as_ref(),
            UiAction::Ruler { action: RulerAction::AdjustGuides },
        )]);
        sections
    }
    pub(crate) fn brush_guides_menu(&self) -> Option<ContextMenu> {
        self.brush_guides_active().then(|| ContextMenu {
            title: self.localization().text(MessageId::TOOL_RULER_GUIDES).to_string(),
            sections: self.brush_guides_menu_sections(),
        })
    }
    pub(super) fn saved_guides(&self) -> Option<ToolOption> {
        let selected = self.selected_ruler();
        let resting = selected.is_some_and(|ruler| ruler.paused || !self.engine.document().ruler_reaches_active_layer(&ruler));
        let sole = selected.is_some() && self.engine.document().rulers().count() == 1;
        let items: Vec<_> = self.engine.document().rulers().map(|ruler| {
            let icon = if ruler.geometry.is_parallel() { "ruler-parallel" } else { ToolVariant::Ruler { kind: ruler.geometry.kind() }.icon() };
            let name = self.guide_display_name(&ruler);
            ToolSetItem {
                enabled: true, disabled_reason: None, tooltip: None, icon,
                label: match self.guide_rest(&ruler, sole) {
                    Some(rest) if sole => rest,
                    Some(rest) => format!("{rest} · {name}").into(),
                    None => name.into(),
                },
                action: UiAction::Ruler { action: RulerAction::Select { guide: ruler.id } },
                tap_action: None, selected: selected.is_some_and(|r| r.id == ruler.id), preview: None, changed: false,
            }
        }).collect();
        (items.len() > usize::from(selected.is_some() && !resting)).then(|| guide_choice("ruler-guide", self.localization().text(MessageId::TOOL_CONTROL_RULER_GUIDE), None, items))
    }
    pub(super) fn symmetry_label(&self, mode: SymmetryMode, sections: u8) -> std::sync::Arc<str> {
        let label = match mode { SymmetryMode::Mirror => MessageId::TOOL_SYMMETRY_MIRROR, SymmetryMode::Rotate => MessageId::TOOL_SYMMETRY_ROTATE };
        format!("{} ×{sections}", self.localization().text(label)).into()
    }
    pub(super) fn symmetry_modes(&self) -> Option<ToolOption> {
        let guide = self.selected_ruler()?.geometry.symmetry()?;
        let l = self.localization();
        let item = |mode, label, icon| ToolSetItem {
            enabled: true, disabled_reason: None, tooltip: None, label: l.text(label), icon,
            action: UiAction::Ruler { action: RulerAction::Symmetry { mode, sections: guide.sections } },
            tap_action: None, selected: guide.mode == mode, preview: None, changed: false,
        };
        Some(ToolOption::Choice {
            id: "symmetry-mode", label: l.text(MessageId::TOOL_RULERS_SYMMETRY), segmented: true, labeled: false,
            columns: None, beside: None, before: Some("ruler_sections"), heading: None, reset: None,
            items: vec![
                item(SymmetryMode::Mirror, MessageId::TOOL_SYMMETRY_MIRROR, "flip-horizontal"),
                item(SymmetryMode::Rotate, MessageId::TOOL_SYMMETRY_ROTATE, "rotate-right"),
            ],
        })
    }
    pub(super) fn symmetry_menu(&self) -> Vec<Vec<ContextMenuItem>> {
        let Some(guide) = self.selected_ruler().and_then(|r| r.geometry.symmetry()) else { return Vec::new() };
        let row = |label: &str, selected, mode, sections| {
            ContextMenuItem::command(label, UiAction::Ruler { action: RulerAction::Symmetry { mode, sections } }).radio(selected)
        };
        let modes = [(SymmetryMode::Mirror, MessageId::TOOL_SYMMETRY_MIRROR), (SymmetryMode::Rotate, MessageId::TOOL_SYMMETRY_ROTATE)];
        vec![
            modes.map(|(mode, label)| row(&self.localization().text(label), guide.mode == mode, mode, guide.sections)).into(),
            (2..=layer_core::MAX_SYMMETRY_SECTIONS).filter(|n| guide.mode.admits(*n))
                .map(|n| row(&format!("×{n}"), guide.sections == n, guide.mode, n)).collect(),
        ]
    }
    pub(super) fn ruler_edge_deadline(&self) -> Option<Option<u64>> {
        let drag = self.rulers.drag.as_ref()?;
        matches!(drag.part, Grab::PerspectiveEdge { dir: Some(_), .. }).then(|| drag.back.deadline()).flatten()
    }
    pub(super) fn advance_ruler_edge(&mut self, now_ns: u64) -> bool {
        let Some(drag) = self.rulers.drag.as_mut() else { return false };
        let Grab::PerspectiveEdge { dir, .. } = &mut drag.part else { return false };
        if dir.is_none() || !drag.back.advance(now_ns) { return false; }
        (*dir, drag.back, drag.moved) = (None, ReturnToStart::default(), false);
        self.rulers.preview = Some(drag.original);
        self.layer_interaction.changed = true;
        true
    }
    pub(super) fn ruler_pen(&mut self, event: PenEvent, p: Point) -> Result<(), String> {
        if self.rulers.matching.is_some() { return self.match_pen(event, p); }
        if self.rulers.prompt.is_some() { return self.prompt_pen(event, p); }
        self.ruler_contact(event, p, false).map(|_| ())
    }
    pub(super) fn operation_ruler_pen(&mut self, event: PenEvent, p: Point) -> Result<bool, String> {
        if (event.phase != PenPhase::Down && self.rulers.drag.is_none())
            || self.finger.object.as_ref().is_some_and(|h| h.kind != super::finger_input::FingerObjectKind::Ruler)
        { return Ok(false); }
        self.ruler_contact(event, p, true)
    }
    pub(super) fn ruler_line_at(&self, p: Point) -> Option<PortableId> {
        if !self.rulers.visible || self.rulers.prompt.is_some() { return None; }
        let grip = self.guide_grip(false, layer_engine::ToolKind::Finger);
        self.engine.document().rulers().rev().find(|r| grip.body(r.geometry, p).is_some()).map(|r| r.id)
    }
    pub(super) fn guide_hits(&self) -> Option<GuideHits> {
        let held = self.finger.object.as_ref();
        ((self.guide_bar_tool() || self.finger_object_kind(super::finger_input::FingerObjectKind::Ruler)) && self.rulers.visible && self.rulers.prompt.is_none()
            && held.is_none_or(|h| h.kind == super::finger_input::FingerObjectKind::Ruler)).then(|| {
            let mut points: Vec<_> = held.is_none().then(|| self.station_mark().map(|m| m.at)).flatten().into_iter().collect();
            if held.is_none() { points.extend(self.match_hit_points()); }
            let guides = if self.rulers.matching.is_some() { Vec::new() }
                else if held.is_some() { self.selected_ruler().map(|r| r.geometry).into_iter().collect() }
                else { self.engine.document().rulers().map(|r| r.geometry).collect() };
            GuideHits { guides, grip: self.guide_grip(self.finger_object_tool() == LayerCanvasTool::Move, layer_engine::ToolKind::Finger), points }
        }).filter(|hits| !hits.guides.is_empty() || !hits.points.is_empty())
    }
    fn guide_grip(&self, handles_only: bool, tool: layer_engine::ToolKind) -> GuideGrip {
        GuideGrip { unit: self.ruler_unit(), reach: self.handle_reach(tool), bounds: self.page_bounds(), handles_only }
    }
    pub(super) fn rulers_at(&self, p: Point, handles_only: bool, tool: layer_engine::ToolKind) -> Vec<(Ruler, Grab)> {
        if !self.rulers.visible { return Vec::new(); }
        let grip = self.guide_grip(handles_only, tool);
        let held = self.finger.object.is_some();
        let mut found: Vec<_> = self.engine.document().rulers().rev().filter(|r| !held || Some(r.id) == self.rulers.selected).filter_map(|r| {
            grip.grab(r.geometry, p).map(|(at, part)| (at, r, part))
        }).collect();
        found.sort_by(|a, b| a.2.is_body().cmp(&b.2.is_body()).then(a.0.distance(p).total_cmp(&b.0.distance(p))));
        if let Some(&(nearest, _, part)) = found.first()
            && let Some(place) = found.iter().position(|(at, r, other)| Some(r.id) == self.rulers.selected && at.distance(nearest) <= OVERLAP * grip.reach.near as f32 && other.is_body() == part.is_body()) {
            found[..=place].rotate_right(1);
        }
        found.into_iter().map(|(_, r, part)| (r, part)).collect()
    }
    fn ruler_contact(&mut self, event: PenEvent, p: Point, existing_only: bool) -> Result<bool, String> {
        let unit = self.ruler_unit();
        match event.phase {
            PenPhase::Down => {
                self.rulers.drag = None;
                let hits = self.rulers_at(p, existing_only, event.tool);
                let edge_hit = (!existing_only).then(|| {
                    let map = self.document_to_logical();
                    let at = { let [x, y] = map(p); Point { x, y } };
                    let edge_reach = perspective_point_reach_pt(event.tool);
                    let station = self.station_mark().and_then(|mark| {
                        let cross = { let [x, y] = map(mark.at); Point { x, y } };
                        let mut dist = cross.distance(at);
                        if let Some(away) = mark.away { dist = dist.min(away[0][1].distance(at)); }
                        (dist <= edge_reach).then_some((dist, mark.ruler, Grab::PerspectiveStation))
                    });
                    let away = self.perspective_away_hit(p, edge_reach).map(|(r, slot, dist)| (dist, r, Grab::PerspectiveAway(slot)));
                    [station, away].into_iter().flatten().min_by(|a, b| a.0.total_cmp(&b.0))
                }).flatten();
                if let Some((_, selected, part)) = edge_hit {
                    self.start_ruler_drag(selected, true, part, p, false, selected);
                } else if hits.is_empty() {
                    if existing_only {
                        if self.rulers.selected.take().is_some() {
                            self.rulers.edge_target = None;
                            self.rulers.selected_line = None;
                            self.refresh_tools();
                            self.layer_interaction.changed = true;
                        }
                        return Ok(false);
                    }
                    if let Some(selected) = self.selected_ruler() && let Some(g) = selected.geometry.perspective().filter(|g| !g.settable().is_empty() && g.unbend_point(p).is_some()) {
                        let target = self.active_edge_target(g);
                        self.start_ruler_drag(selected, true, Grab::PerspectiveEdge { dir: None, target }, p, false, selected);
                    } else if matches!(self.rulers.kind, RulerKind::Symmetry | RulerKind::Perspective) && self.engine.document().rulers().any(|r| r.geometry.kind() == self.rulers.kind) {
                        return Ok(true);
                    } else if self.rulers.kind == RulerKind::Perspective {
                        self.add_perspective(None)?;
                    } else if self.rulers.kind == RulerKind::Ellipse {
                        let rings = self.repeat_on(RulerKind::Ellipse);
                        let start = if self.shape_perspective().is_some() { self.begin_shape_drag(p, false) } else { p };
                        let mut geometry = RulerGeometry::from_drag(RulerKind::Ellipse, start, start);
                        if let RulerGeometry::Ellipse { rings: on, .. } = &mut geometry { *on = rings; }
                        let guide = Ruler::new(PortableId::random(), geometry);
                        self.start_ruler_drag(guide, false, Grab::EllipseCreate, start, self.rulers.shape_drag.is_none(), guide);
                    } else {
                        let parallel = self.rulers.kind == RulerKind::Straight && self.repeat_on(RulerKind::Straight);
                        let start = if self.rulers.kind == RulerKind::Symmetry {
                            caught_center(RulerGeometry::Radial { center: p }, None, p, unit, self.page_size())
                        } else { p };
                        let mut geometry = RulerGeometry::from_drag(self.rulers.kind, start, start);
                        if let RulerGeometry::Straight { parallel: on, .. } = &mut geometry { *on = parallel; }
                        let guide = Ruler::new(PortableId::random(), geometry);
                        self.start_ruler_drag(guide, false, Grab::End, p, true, guide);
                    }
                } else {
                    let (original, part) = hits[0];
                    let stacked: Vec<_> = self.engine.document().rulers().filter(|r| hits.iter().any(|(hit, _)| hit.id == r.id)).collect();
                    let tapped = stacked.iter().position(|r| self.rulers.selected == Some(r.id)).map_or(original, |place| stacked[(place + 1) % stacked.len()]);
                    self.start_ruler_drag(original, true, part, p, false, tapped);
                }
            }
            PenPhase::Move | PenPhase::Up => {
                let slop = self.interaction.touch_policy.slop / self.state.camera.zoom;
                let creating_ellipse = self.rulers.drag.as_ref().is_some_and(|d| d.part == Grab::EllipseCreate);
                if creating_ellipse {
                    if self.layer_interaction.path.len() == 2 { self.layer_interaction.path[1] = p; }
                    else { self.layer_interaction.path.push(p); }
                    self.update_shape_drag(p, self.interaction.modifiers.shift, event.phase == PenPhase::Up);
                }
                let waiting = self.shape_waiting();
                if let Some(drag) = &mut self.rulers.drag {
                    drag.current = p;
                    let dist = p.distance(drag.press);
                    match &mut drag.part {
                        Grab::PerspectiveEdge { dir, target } => {
                            let dist_px = dist / unit;
                            if dir.is_none() && dist_px > layer_core::PERSPECTIVE_CHOOSE_PX
                                && let Some(g) = drag.original.geometry.perspective()
                            {
                                let among: Vec<_> = match *target {
                                    Some(s) => (s < 3 && g.can_move_slot(s)).then_some(s).into_iter().collect(),
                                    None => g.settable().iter().copied().filter(|&s| g.can_move_slot(s)).collect(),
                                };
                                (*dir, drag.back) = (g.choose_slot(g.unbend_clamped(drag.press), g.unbend_clamped(p), &among), ReturnToStart::default());
                            }
                            if dir.is_some() { drag.back.sample(p, dist_px, 1. / unit); }
                            drag.moved = dir.is_some();
                        }
                        Grab::PerspectivePoint(_) | Grab::PerspectiveAway(_) | Grab::PerspectiveStation | Grab::PerspectiveGridCorner | Grab::PerspectiveLine(_) | Grab::PerspectiveFisheyeCenter | Grab::PerspectiveFisheyeRim => drag.moved |= dist >= PERSPECTIVE_POINT_SLOP * unit,
                        Grab::EllipseCreate if self.rulers.shape_drag.is_some() => drag.moved = !waiting,
                        _ => drag.moved |= dist > slop,
                    }
                }
                self.update_ruler_preview();
                if event.phase == PenPhase::Up {
                    let discard_shape = creating_ellipse && self.shape_drag_discards();
                    self.rulers.shape_drag = None;
                    if let Some(mut drag) = self.rulers.drag.take() {
                        if (matches!(drag.part, Grab::PerspectiveEdge { .. }) && drag.back.returned_near_start(drag.current.distance(drag.press) / unit)) || discard_shape {
                            drag.moved = false;
                        }
                        if !drag.moved {
                            self.rulers.preview = None;
                            match drag.part {
                                Grab::PerspectiveAway(slot) => self.toggle_edge_target(slot),
                                Grab::PerspectivePoint(slot) if !existing_only => self.toggle_edge_target(slot),
                                Grab::PerspectiveLine(index) if !existing_only => self.toggle_selected_line(index),
                                _ if drag.existing => self.select_ruler(drag.tapped),
                                _ => self.rulers.selected = None,
                            }
                        } else if self.rulers.preview.is_some_and(|r| r.geometry.validate().is_ok()) {
                            self.commit_ruler_preview(!drag.existing)?;
                        } else {
                            self.rulers.preview = None;
                            if !drag.existing { self.rulers.selected = None; }
                        }
                        if self.refresh_file_modified() { self.files.pending_modified_change = true; }
                    }
                    self.layer_interaction.path.clear();
                }
            }
            PenPhase::Cancel => {
                self.cancel_ruler_gesture();
                self.layer_interaction.path.clear();
            }
            PenPhase::Hover => return Ok(false),
        }
        if event.phase != PenPhase::Move {
            self.refresh_tools();
            self.layer_interaction.changed = true;
        }
        Ok(true)
    }
    fn start_ruler_drag(&mut self, original: Ruler, existing: bool, part: Grab, press: Point, moved: bool, tapped: Ruler) {
        self.layer_interaction.path = vec![press];
        if existing {
            if !matches!(part, Grab::PerspectiveAway(_) | Grab::PerspectiveEdge { .. }) { self.select_ruler(original); }
        } else {
            self.rulers.selected = Some(original.id);
            self.rulers.kind = original.geometry.kind();
            self.rulers.edge_target = None;
            self.rulers.selected_line = None;
            self.rulers.visible = true;
        }
        if !matches!(part, Grab::PerspectiveAway(_)) { self.rulers.preview = Some(original); }
        self.rulers.drag = Some(Drag { original, existing, part, press, current: press, moved, tapped, back: ReturnToStart::default() });
    }
    pub(super) fn logical_work_area(&self) -> Rect {
        let [x, y, width, height] = self.state.camera.work_area;
        let scale = self.logical_viewport.map_or(1., |v| v[0] / self.state.camera.viewport[0] as f32);
        Rect { min: Point { x: x * scale, y: y * scale }, max: Point { x: (x + width) * scale, y: (y + height) * scale } }
    }
    pub(super) fn ruler_unit(&self) -> f32 {
        let scale = self
            .logical_viewport
            .map_or(1., |v| self.state.camera.viewport[0] as f32 / v[0]);
        scale / self.state.camera.zoom
    }
    pub(super) fn update_ruler_preview(&mut self) -> bool {
        let (exact, square, unit, page) = (self.interaction.modifiers.shift, self.shape_drag_square(), self.ruler_unit(), self.page_size());
        let Some(drag) = &self.rulers.drag else { return false };
        if drag.part == Grab::EllipseCreate && self.rulers.shape_drag.is_some() {
            if self.shape_waiting() {
                self.rulers.preview = None;
                return true;
            }
            let threshold = (0.5 / self.state.camera.zoom).max(0.001);
            let projected = self.projected_on_face(
                |e| (Point::default(), if square { FigureShape::Ellipse.constrained_end(Point::default(), e) } else { e }),
                threshold, Point::default(),
                |c0, c1, _| self.figure_options.shape(FigureShape::Ellipse, [c0.x.into(), c0.y.into()], [c1.x.into(), c1.y.into()]),
            );
            let original = self.rulers.drag.as_ref().unwrap().original;
            let rings = original.geometry.ellipse_rings();
            self.rulers.preview = projected.and_then(|(_, live, wc)| live.map(|live| {
                let mut geometry = RulerGeometry::ellipse_from_live_shape_on_wall(live, wc);
                if let RulerGeometry::Ellipse { rings: on, .. } = &mut geometry { *on = rings; }
                Ruler { geometry, ..original }
            }));
            return true;
        }
        let drag = self.rulers.drag.as_ref().unwrap();
        let exact = if drag.original.geometry.ellipse().is_some() { square } else { exact };
        if drag.moved { self.rulers.preview = Some(Ruler { geometry: drag.geometry(exact, unit, page), ..drag.original }); }
        if self.refresh_file_modified() { self.files.pending_modified_change = true; }
        true
    }
    pub(super) fn cancel_ruler_gesture(&mut self) {
        self.rulers.shape_drag = None;
        let Some(drag) = self.rulers.drag.take() else { return };
        self.rulers.preview = None;
        if !drag.existing { self.rulers.selected = None; }
        if self.refresh_file_modified() { self.files.pending_modified_change = true; }
    }
    pub(super) fn choose_tool_ruler(&self, point: Point, grid: bool) -> Option<RulerConstraint> {
        if !self.rulers.visible || !self.rulers.snapping { return None; }
        let rulers: Vec<_> = self.engine.document().working_rulers_for(self.active_guide()).filter(|r| self.tool_uses_geometry(r.geometry)).collect();
        layer_core::choose_ruler(rulers, point, HIT_DISTANCE * self.ruler_unit(), grid.then(|| (self.page_size().x, self.ruler_unit())))
    }
    pub(super) fn hover_ruler_constraint(&self) -> Option<RulerConstraint> {
        let tool = self.layer_interaction.tool;
        let uses_all = matches!(tool, LayerCanvasTool::Paint | LayerCanvasTool::Figure { shape: FigureShape::Line | FigureShape::Path, .. });
        let uses_face = self.shape_uses_perspective_face();
        if !self.rulers.visible || !self.rulers.snapping || (!uses_all && !uses_face)
            || self.stroke_contact_held() || self.rulers.shape_drag.is_some()
            || self.selection_masks.target().is_some()
            || self.cursor_hidden(false, false, Self::draws_with_brush(tool))
        {
            return None;
        }
        let event = self.cursor.event.filter(|e| e.phase == PenPhase::Hover)?;
        if tool.draws() && self.tool_cursor_blocked(&event) { return None; }
        let cursor = self.state.camera.input_transform().map(event.surface_position);
        let bounds = self.page_bounds();
        if cursor.x < bounds.min.x || cursor.x > bounds.max.x || cursor.y < bounds.min.y || cursor.y > bounds.max.y { return None; }
        if uses_face {
            if matches!(tool, LayerCanvasTool::Ruler { .. }) && (self.rulers.drag.is_some() || !self.rulers_at(cursor, false, event.tool).is_empty()) {
                return None;
            }
            let mut guide = self.shape_perspective()?;
            let eff = self.effective_face(guide);
            let at = eff.map_or(cursor, |f| self.grid_crossing(guide, Some(f), cursor));
            for slot in 0..layer_core::MAX_PERSPECTIVE_SLOTS {
                if !Self::shape_plane_slots(eff).any(|s| s == slot) {
                    guide.off.set(slot, true);
                }
            }
            return guide.constraint(at, None, 0.);
        }
        match tool {
            LayerCanvasTool::Figure { shape: FigureShape::Path, .. } => self.vector_path_ruler(cursor, event.tool),
            LayerCanvasTool::Figure { shape: FigureShape::Line, .. } if self.interaction.modifiers.shift => None,
            _ => self.choose_tool_ruler(cursor, true),
        }
    }
    pub(super) fn append_striped_path(&self, segments: &mut Vec<CursorSegment>, path: layer_core::RulerPath, bounds: Rect) {
        let map = self.document_to_logical();
        let unit = self.ruler_unit();
        for (from, to, distance) in path.striped_segments(bounds, unit, map) {
            segments.push(CursorSegment { from, to, distance, marker: 0., scale: 1. });
        }
    }
    pub(super) fn append_striped_constraint(&self, segments: &mut Vec<CursorSegment>, snap: RulerConstraint, bounds: Rect) {
        for path in snap.paths() {
            self.append_striped_path(segments, path, bounds);
        }
    }
    pub(super) fn active_ruler_constraint(&self) -> Option<RulerConstraint> {
        self.held_perspective_constraint()
            .or_else(|| self.engine.active_ruler_constraint())
            .or_else(|| self.vector_lines.active_ruler())
    }
    pub(super) fn append_ruler_overlay(&self, segments: &mut Vec<CursorSegment>) {
        if !self.rulers.visible { return; }
        let (map, bounds, view, look, editing) = (self.document_to_logical(), self.page_bounds(), self.logical_work_area(), self.state.settings.guide_look, self.guide_bar_tool());
        let mark = |from, to, color: HexColor, opacity| CursorSegment::guide(from, to, color.0, opacity, look.thickness);
        let line = |from, to, color| mark(from, to, color, look.opacity);
        let preview = self.rulers.preview;
        let hide_matching = self.rulers.matching.as_ref().filter(|m| preview.is_none() && m.target.is_none()).map(|m| m.ruler.id);
        let mut rulers: Vec<_> = self.engine.document().rulers().filter(|r| preview.is_none_or(|p| p.id != r.id) && hide_matching != Some(r.id)).chain(preview).collect();
        rulers.sort_by_key(|ruler| self.guide_works(ruler));
        let shade = |ruler: &Ruler| if self.guide_works(ruler) { look.color } else { GUIDE_GRAY };
        let unit = self.ruler_unit();
        for ruler in &rulers {
            let color = shade(ruler);
            if let RulerGeometry::Perspective(perspective) = ruler.geometry {
                self.append_perspective_overlay(segments, ruler, perspective, color, bounds, view);
            }
            if ruler.geometry.has_repeat_lines() && self.guide_works(ruler) {
                let width = (look.thickness * 0.85).max(0.75);
                let alpha = look.opacity * 0.25;
                for [from, to] in ruler.geometry.repeat_lines(bounds, look.lines, unit) {
                    segments.push(CursorSegment::guide(map(from), map(to), color.0, alpha, width));
                }
            }
            for [from, to] in guide_lines(ruler.geometry, bounds, unit, true) { segments.push(line(map(from), map(to), color)); }
            if let RulerGeometry::Radial { center } = ruler.geometry && !editing {
                let [x, y] = map(center);
                segments.push(line([x - RADIAL_MARK, y], [x + RADIAL_MARK, y], color));
                segments.push(line([x, y - RADIAL_MARK], [x, y + RADIAL_MARK], color));
            }
        }
        let repeating = self.working_symmetry().is_some();
        if let Some(guide) = rulers.iter().find(|r| if editing { self.rulers.selected == Some(r.id) } else { repeating && r.geometry.kind() == RulerKind::Symmetry && self.guide_works(r) }) {
            let shown = if let RulerGeometry::Radial { center } = guide.geometry { vec![[center; 2]] } else { guide_lines(guide.geometry, bounds, unit, false) };
            let lines: Vec<_> = shown.into_iter().map(|line| line.map(|p| { let [x, y] = map(p); Point { x, y } })).collect();
            if let Some(away) = away_mark(&lines, view, || self.canvas_covers()) {
                for [from, to] in away { segments.push(mark([from.x, from.y], [to.x, to.y], shade(guide), look.opacity.max(AWAY_OPACITY))); }
            }
        }
        self.append_perspective_edge_overlay(segments, bounds);
        if !self.append_shape_drag_overlay(segments, bounds)
            && let Some(snap) = self.active_ruler_constraint().or_else(|| self.hover_ruler_constraint())
        {
            self.append_striped_constraint(segments, snap, bounds);
        }
        for ruler in rulers.iter().filter(|r| editing || (self.finger_object_kind(super::finger_input::FingerObjectKind::Ruler) && self.rulers.selected == Some(r.id))) {
            let selected = self.rulers.selected == Some(ruler.id);
            if let RulerGeometry::Perspective(perspective) = ruler.geometry {
                self.append_perspective_handles(segments, ruler, perspective, shade(ruler), view);
                continue;
            }
            if let RulerGeometry::Ellipse { center, axis_a, axis_b, wall_center, .. } = ruler.geometry {
                let active = self.rulers.drag.as_ref().filter(|d| d.original.id == ruler.id).and_then(|d| match d.part {
                    Grab::EllipseAxis { axis, sign, stem } => Some((axis, sign, stem)),
                    _ => None,
                });
                let color = shade(ruler);
                for (at, grab, stem_from) in ellipse_handles(center, axis_a, axis_b, wall_center, unit, active) {
                    if let Some(end) = stem_from { segments.push(mark(map(end), map(at), color, look.opacity * 0.6)); }
                    append_guide_handle(segments, map(at), selected, grab == Grab::EllipseCenter);
                }
                continue;
            }
            let (a, b) = ruler.geometry.handles();
            for (at, center) in [(Some(a), ruler.geometry.center().is_some()), (b, false)] {
                if let Some(at) = at.map(&map) { append_guide_handle(segments, at, selected, center); }
            }
        }
        self.append_match_overlay(segments);
        self.append_prompt_overlay(segments);
    }
}

pub(super) fn append_guide_handle(segments: &mut Vec<CursorSegment>, at: [f32; 2], selected: bool, sight: bool) {
    if selected {
        append_handle_marker(segments, at, sight);
    } else {
        segments.push(CursorSegment { from: at.map(|v| v - 2.), to: at.map(|v| v + 2.), distance: 0., marker: 2., scale: 1. });
    }
}

pub(super) fn away_mark(lines: &[[Point; 2]], view: Rect, covers: impl FnOnce() -> Vec<Bounds>) -> Option<[[Point; 2]; 2]> {
    let shows = |&[a, b]: &[Point; 2]| {
        if (view.min.x..=view.max.x).contains(&a.x) && (view.min.y..=view.max.y).contains(&a.y) { return true; }
        let mut seen = RulerConstraint::single(a, None);
        seen.resolve(b);
        seen.clipped(view).is_some_and(|[c, d]| {
            let along = |p: Point| (p.x - a.x) * (b.x - a.x) + (p.y - a.y) * (b.y - a.y);
            along(c).min(along(d)) <= along(b) && along(c).max(along(d)) >= 0.
        })
    };
    if lines.iter().any(shows) { return None; }
    let middle = Point { x: (view.min.x + view.max.x) * 0.5, y: (view.min.y + view.max.y) * 0.5 };
    let nearest = lines.iter().map(|&line| nearest_on(line, middle)).min_by(|a, b| a.distance(middle).total_cmp(&b.distance(middle)))?;
    let reach = nearest.distance(middle);
    let (x, y) = ((nearest.x - middle.x) / reach, (nearest.y - middle.y) / reach);
    let room = |half: f32, step: f32| (half - AWAY_INSET).max(0.) / step.abs().max(f32::MIN_POSITIVE);
    let mut out = room((view.max.x - view.min.x) * 0.5, x).min(room((view.max.y - view.min.y) * 0.5, y));
    let covers = covers();
    while out > 0. && covers.iter().any(|cover| cover.distance_to([middle.x + x * out, middle.y + y * out]) < AWAY_INSET) {
        out = (out - AWAY_MARK).max(0.);
    }
    let tip = Point { x: middle.x + x * out, y: middle.y + y * out };
    Some(away_chevron(tip, Point { x, y }))
}

pub(super) fn away_chevron(tip: Point, dir: Point) -> [[Point; 2]; 2] {
    [1., -1.].map(|side| [Point { x: tip.x - (dir.x + dir.y * side) * AWAY_MARK, y: tip.y - (dir.y - dir.x * side) * AWAY_MARK }, tip])
}

pub(super) fn guide_choice(id: &'static str, label: std::sync::Arc<str>, before: Option<&'static str>, items: Vec<ToolSetItem>) -> ToolOption {
    ToolOption::Choice { id, label, segmented: false, labeled: false, columns: None, beside: None, before, heading: None, reset: None, items }
}

fn repeating(mut geometry: RulerGeometry, mode: SymmetryMode, sections: u8) -> RulerGeometry {
    if let RulerGeometry::Symmetry { mode: m, sections: n, .. } = &mut geometry {
        (*m, *n) = (mode, if mode == SymmetryMode::Mirror { sections.next_multiple_of(2) } else { sections });
    }
    geometry
}

fn angle_range(geometry: RulerGeometry) -> f32 {
    if geometry.symmetry().is_some_and(|guide| guide.mode == SymmetryMode::Rotate) { TAU } else { PI }
}

fn shown_angle(geometry: RulerGeometry) -> Option<f32> {
    if let Some(p) = geometry.perspective() { return Some(p.shown_angle()); }
    let angle = geometry.angle()?;
    let shown = wrapped(angle, angle_range(geometry));
    Some(if shown < ANGLE_ERROR && angle.abs() > FRAC_PI_2 { PI } else { shown })
}

fn wrapped(angle: f32, range: f32) -> f32 {
    let angle = angle.rem_euclid(range);
    if range - angle < ANGLE_ERROR { 0. } else { angle }
}
