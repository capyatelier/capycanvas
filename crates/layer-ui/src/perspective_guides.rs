use crate::*;
use super::rulers::{AWAY_INSET, AWAY_MARK, AWAY_OPACITY, Grab, away_chevron, away_mark, guide_choice};
use layer_core::{
    Affine, PERSPECTIVE_CHOOSE_PX, Perspective, PerspectiveFace, PerspectiveOff, PerspectivePoints,
    PerspectivePreset, PerspectiveTarget, Point, Projective, Rect, Ruler, RulerConstraint,
    RulerGeometry, match_edges_coincide, match_pair,
};
use layer_core::authored::PortableId;
use layer_engine::{PenEvent, PenPhase};
use layer_render::{CanvasRenderer, CursorSegment};
use super::ruler_choosing::{RECHOOSE_REST_PX, ReturnToStart};

pub(super) const PERSPECTIVE_POINT_REACH: f32 = 20.;
const PERSPECTIVE_HORIZON_REACH: f32 = 11.;
pub(super) const PERSPECTIVE_CATCH_PX: f32 = 9.;
pub(super) const PERSPECTIVE_POINT_SLOP: f32 = 4.;
const BEND_LEG_PX: f32 = 24.;
const BEND_BAND_PX: f32 = 6.;
const STATION_UPRIGHT_CLEAR: f32 = 28.;
const STATION_AWAY_OFFSET: f32 = 14.;
const MATCH_MIN_EDGE_PX: f32 = 12.;
const MATCH_COINCIDE_PX: f32 = 8.;
const MATCH_HANDLE_INSET_PX: f32 = 32.;

fn match_edge_valid(other: Option<[Point; 2]>, cand: [Point; 2], unit: f32) -> bool {
    cand[0].distance(cand[1]) >= MATCH_MIN_EDGE_PX * unit
        && !other.is_some_and(|prev| match_edges_coincide(prev, cand, MATCH_COINCIDE_PX * unit))
}

fn match_handle_pos(edge: [Point; 2], end_index: usize, inset: f32) -> Point {
    let (a, b) = (edge[end_index], edge[1 - end_index]);
    let len = a.distance(b);
    if len <= 1e-6 || inset <= 0. { return a; }
    let t = (inset.min(len / 3.)) / len;
    Point { x: a.x + (b.x - a.x) * t, y: a.y + (b.y - a.y) * t }
}

pub(super) fn perspective_point_reach_pt(tool: layer_engine::ToolKind) -> f32 {
    if tool == layer_engine::ToolKind::Finger {
        (super::transform_frame::FINGER_HANDLE_REACH_PT as f32).max(PERSPECTIVE_POINT_REACH)
    } else {
        PERSPECTIVE_POINT_REACH
    }
}

pub(super) fn perspective_point_reach(unit: f32, reach: super::transform_frame::HandleReach) -> f32 {
    (reach.full as f32).max(PERSPECTIVE_POINT_REACH * unit)
}

#[derive(Clone, Copy)]
pub(super) enum PromptKind { MarkSquare, AddPoint, AddLine(usize) }

#[derive(Clone, Copy)]
pub(super) struct PerspectivePrompt {
    pub(super) guide: PortableId,
    pub(super) kind: PromptKind,
    drag: Option<[Point; 2]>,
}
impl PerspectivePrompt {
    pub(super) fn valid(self, p: Perspective) -> bool {
        match self.kind {
            PromptKind::MarkSquare => p.grid.is_some() && !p.fisheye_active(),
            PromptKind::AddPoint => p.next_extra_slot().is_some(),
            PromptKind::AddLine(slot) => p.has_point(slot) && p.line_count() < layer_core::MAX_PERSPECTIVE_LINES,
        }
    }
}

#[derive(Clone, Copy)]
enum MatchDrag {
    New { start: Point, end: Point },
    End { edge: usize, end_index: usize, press: Point, current: Point },
}

#[derive(Clone)]
pub(super) struct PerspectiveMatch {
    pub(super) ruler: Ruler,
    pub(super) target: Option<usize>,
    pub(super) edges: Vec<[Point; 2]>,
    pub(super) history: Vec<Vec<[Point; 2]>>,
    pub(super) active_pair: usize,
    slots: [Option<usize>; 3],
    drag: Option<MatchDrag>,
}
impl PerspectiveMatch {
    fn max_edges(&self) -> usize { if self.target.is_some() { 2 } else { 6 } }
    fn edge_is_finished(&self, index: usize) -> bool {
        index < (self.edges.len() / 2) * 2
    }
    fn draft_edges(&self, unit: f32) -> Option<Vec<[Point; 2]>> {
        match self.drag? {
            MatchDrag::New { start, end } => {
                let cand = [start, end];
                match_edge_valid(self.edges.last().copied(), cand, unit).then(|| {
                    let mut next = self.edges.clone();
                    next.push(cand);
                    next
                })
            }
            MatchDrag::End { edge, end_index, press, current } => {
                let mut next = self.edges.clone();
                let orig = next[edge][end_index];
                next[edge][end_index] = Point { x: orig.x + (current.x - press.x), y: orig.y + (current.y - press.y) };
                match_edge_valid(next.get(edge ^ 1).copied(), next[edge], unit).then_some(next)
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
enum FaceBend {
    #[default]
    Start,
    Leg { first: usize, elbow: Point },
    Bent(PerspectiveFace),
    Straight,
}

#[derive(Clone, Copy)]
pub(super) struct ShapeDrag {
    pub(super) guide: Option<Perspective>,
    pub(super) line: Option<RulerConstraint>,
    pub(super) start: Point,
    pub(super) moved: bool,
    held: bool,
    corridor: u8,
    bend: FaceBend,
    last_face: Option<PerspectiveFace>,
    back: ReturnToStart,
}

pub(super) struct StationMark {
    pub(super) ruler: Ruler,
    pub(super) at: Point,
    pub(super) away: Option<[[Point; 2]; 2]>,
}

fn away_mark_on_ray(from: Point, to: Point, view: Rect, covers: &[Bounds]) -> Option<(Point, [[Point; 2]; 2])> {
    let mut ray = RulerConstraint::single(from, None);
    ray.resolve(to);
    let [a, b] = ray.clipped(view)?;
    let (span, len) = (a.distance(b), to.distance(from));
    if len <= 1e-6 { return None; }
    let dir = Point { x: (to.x - from.x) / len, y: (to.y - from.y) / len };
    let tip_at = |d: f32| Point { x: b.x - dir.x * d, y: b.y - dir.y * d };
    let mut back = AWAY_INSET.min(span);
    while back < span && covers.iter().any(|c| c.distance_to([tip_at(back).x, tip_at(back).y]) < AWAY_INSET) {
        back = (back + AWAY_MARK).min(span);
    }
    let tip = tip_at(back);
    Some((tip, away_chevron(tip, dir)))
}

pub(super) fn grab_perspective(perspective: Perspective, p: Point, unit: f32, reach: super::transform_frame::HandleReach, handles_only: bool) -> Option<(Point, Grab)> {
    let point_reach = if handles_only { reach.full as f32 } else { perspective_point_reach(unit, reach) };
    let grid_corner = (!handles_only).then(|| perspective.grid_corner()).flatten()
        .map(|pt| perspective.bend_point(pt)).filter(|pt| pt.distance(p) <= point_reach).map(|pt| (pt, Grab::PerspectiveGridCorner));
    let fe_center = perspective.active_fisheye().map(|fe| perspective.place.map(fe.center))
        .filter(|pt| pt.distance(p) <= point_reach).map(|pt| (pt, Grab::PerspectiveFisheyeCenter));
    let point = perspective.settable_slots().filter_map(|slot| match perspective.target(slot)? {
        PerspectiveTarget::Point(pt) => {
            let at = perspective.bend_point(pt);
            (at.distance(p) <= point_reach).then_some((at, Grab::PerspectivePoint(slot)))
        }
        _ => None,
    }).chain(grid_corner).chain(fe_center).min_by(|(a, _), (b, _)| a.distance(p).total_cmp(&b.distance(p)));
    if point.is_some() || handles_only { return point; }
    grab_perspective_line(perspective, p, unit)
}

pub(super) fn grab_perspective_line(perspective: Perspective, p: Point, unit: f32) -> Option<(Point, Grab)> {
    let line_reach = PERSPECTIVE_HORIZON_REACH * unit;
    let ray_hit = |pt: Point, dir: Point| -> Option<Point> {
        if let Some(curve) = perspective.curve_for_ray(pt, dir) {
            let on = curve.at(curve.follow(None, p));
            return (on.distance(p) <= line_reach).then_some(on);
        }
        perspective.unbend_point(p)?;
        let perp = ((p.x - pt.x) * dir.y - (p.y - pt.y) * dir.x).abs();
        let along = (p.x - pt.x) * dir.x + (p.y - pt.y) * dir.y;
        (perp <= line_reach).then_some(Point { x: pt.x + dir.x * along, y: pt.y + dir.y * along })
    };
    if let Some((at, idx)) = perspective.lines.iter().enumerate().filter_map(|(i, _)| {
        let (pt, dir) = perspective.line_ray(i)?;
        Some((ray_hit(pt, dir)?, i))
    }).min_by(|(a, _), (b, _)| a.distance(p).total_cmp(&b.distance(p))) {
        return Some((at, Grab::PerspectiveLine(idx)));
    }
    if !perspective.is_isometric() && let Some(u) = perspective.horizon_axis() && let Some(at) = ray_hit(perspective.origin(), u) {
        return Some((at, Grab::PerspectiveHorizon));
    }
    perspective.fisheye_rim_distance(p).filter(|(_, d)| *d <= line_reach).map(|(on, _)| (on, Grab::PerspectiveFisheyeRim))
}

pub(super) fn center_perspective(mut p: Perspective, middle: Point, turn: f32) -> Perspective {
    let origin = p.origin();
    p = p.transformed(Affine::around(origin, [1., 1.], -turn, Point { x: middle.x - origin.x, y: middle.y - origin.y }));
    if let PerspectivePoints::One { depth } = &mut p.points { *depth = 0.; }
    p
}

impl<B: CanvasRenderer> UiSession<B> {
    pub(super) fn selected_perspective_point(&self, p: Perspective) -> Option<usize> {
        self.rulers.edge_target.filter(|&slot| p.is_settable(slot))
    }
    pub(super) fn active_edge_target(&self, p: Perspective) -> Option<usize> {
        self.selected_perspective_point(p).filter(|_| p.settable_slots().count() > 1)
    }
    pub(super) fn selected_perspective_line(&self, p: Perspective) -> Option<usize> {
        self.rulers.selected_line.filter(|&i| p.lines.get(i).is_some_and(Option::is_some))
    }
    pub(super) fn toggle_edge_target(&mut self, slot: usize) {
        self.rulers.selected_line = None;
        let ok = self.selected_ruler().and_then(|r| r.geometry.perspective()).is_some_and(|p| p.is_settable(slot));
        self.rulers.edge_target = (ok && self.rulers.edge_target != Some(slot)).then_some(slot);
    }
    pub(super) fn toggle_selected_line(&mut self, index: usize) {
        self.rulers.edge_target = None;
        let ok = self.selected_ruler().and_then(|r| r.geometry.perspective()).is_some_and(|p| p.lines.get(index).is_some_and(Option::is_some));
        self.rulers.selected_line = (ok && self.rulers.selected_line != Some(index)).then_some(index);
    }
    pub(super) fn add_perspective(&mut self, copy: Option<Perspective>) -> Result<(), String> {
        let geometry = copy.map_or_else(
            || Perspective::preset(PerspectivePreset::OnePoint, self.page_size(), None),
            |p| Perspective { off: PerspectiveOff::EMPTY, ..p },
        );
        let guide = Ruler { layer: self.new_guide_layer(RulerKind::Perspective), ..Ruler::new(PortableId::random(), RulerGeometry::Perspective(geometry)) };
        self.put_ruler(guide)?;
        self.select_ruler(guide);
        Ok(())
    }
    pub(super) fn perspective_label(&self, preset: PerspectivePreset) -> std::sync::Arc<str> {
        self.localization().text(match preset {
            PerspectivePreset::OnePoint => MessageId::TOOL_PERSPECTIVE_ONE_POINT,
            PerspectivePreset::TwoPoint => MessageId::TOOL_PERSPECTIVE_TWO_POINTS,
            PerspectivePreset::ThreePoint => MessageId::TOOL_PERSPECTIVE_THREE_POINTS,
            PerspectivePreset::Isometric => MessageId::TOOL_PERSPECTIVE_ISOMETRIC,
        })
    }
    pub(super) fn perspective_menu(&self) -> Vec<Vec<ContextMenuItem>> {
        let Some(guide) = self.selected_ruler().and_then(|r| r.geometry.perspective()) else { return Vec::new() };
        let active = guide.active_preset();
        let presets = [PerspectivePreset::OnePoint, PerspectivePreset::TwoPoint, PerspectivePreset::ThreePoint, PerspectivePreset::Isometric]
            .into_iter()
            .map(|preset| ContextMenuItem::command(self.perspective_label(preset).as_ref(), UiAction::Ruler { action: RulerAction::PerspectivePreset { preset } }).radio(active == preset))
            .collect();
        let cmd = |id, action, enabled| ContextMenuItem {
            enabled,
            ..ContextMenuItem::command(self.localization().text(id).as_ref(), UiAction::Ruler { action })
        };
        vec![presets, vec![
            ContextMenuItem { selected: Some(guide.fisheye_active()), ..cmd(MessageId::TOOL_PERSPECTIVE_FISHEYE, RulerAction::ToggleFisheye, true) },
            cmd(MessageId::TOOL_PERSPECTIVE_MATCH_PICTURE, RulerAction::StartMatchPicture, guide.can_match_picture(self.active_edge_target(guide))),
            cmd(MessageId::TOOL_PERSPECTIVE_ADD_POINT, RulerAction::StartAddPoint, guide.next_extra_slot().is_some()),
        ]]
    }
    fn perspective_direction_label(&self, p: Perspective, slot: usize) -> std::sync::Arc<str> {
        let l = self.localization();
        if slot >= 3 {
            let mut args = localization::FluentArgs::new();
            args.set("number", (slot + 1) as i64);
            return l.format(MessageId::TOOL_PERSPECTIVE_EXTRA_POINT, &args).into();
        }
        let pos = p.display_slots().iter().position(|&s| s == slot).unwrap_or(slot);
        let ids = match p.points {
            PerspectivePoints::One { .. } => [MessageId::TOOL_PERSPECTIVE_DEPTH, MessageId::TOOL_PERSPECTIVE_ACROSS, MessageId::TOOL_PERSPECTIVE_UPRIGHT],
            _ => [MessageId::TOOL_PERSPECTIVE_LEFT, MessageId::TOOL_PERSPECTIVE_RIGHT, MessageId::TOOL_PERSPECTIVE_UPRIGHT],
        };
        l.text(ids[pos])
    }
    pub(super) fn perspective_direction_items(&self, guide: Perspective) -> Vec<ToolSetItem> {
        let slots = guide.display_slots().into_iter().chain((3..layer_core::MAX_PERSPECTIVE_SLOTS).filter(|&s| guide.extra[s - 3].is_some()));
        slots.map(|slot| ToolSetItem {
            enabled: true, disabled_reason: None, tooltip: None, label: self.perspective_direction_label(guide, slot), icon: "",
            selected: !guide.off.contains(slot), action: UiAction::Ruler { action: RulerAction::PerspectiveDirection { slot: slot as u8 } },
            tap_action: None, preview: None, changed: false,
        }).collect()
    }
    pub(super) fn perspective_directions(&self) -> Option<ToolOption> {
        let guide = self.selected_ruler()?.geometry.perspective()?;
        Some(ToolOption::Checklist {
            id: "perspective-directions",
            label: self.localization().text(MessageId::TOOL_PERSPECTIVE_DIRECTIONS),
            before: None,
            items: self.perspective_direction_items(guide),
        })
    }
    pub(super) fn perspective_edge_sets(&self) -> Option<ToolOption> {
        let guide = self.selected_ruler()?.geometry.perspective()?;
        let settable: Vec<_> = guide.display_slots().into_iter().filter(|&s| guide.settable().contains(&s))
            .chain((3..layer_core::MAX_PERSPECTIVE_SLOTS).filter(|&s| guide.extra[s - 3].is_some())).collect();
        if settable.len() <= 1 { return None; }
        let chosen = self.active_edge_target(guide);
        let item = |label: std::sync::Arc<str>, slot: Option<usize>| ToolSetItem {
            enabled: true, disabled_reason: None, tooltip: None, label, icon: "",
            selected: chosen == slot, action: UiAction::Ruler { action: RulerAction::PerspectiveEdge { slot: slot.map(|s| s as u8) } },
            tap_action: None, preview: None, changed: false,
        };
        let items = std::iter::once(item(self.localization().text(MessageId::TOOL_PERSPECTIVE_NEAREST), None))
            .chain(settable.into_iter().map(|slot| item(self.perspective_direction_label(guide, slot), Some(slot))))
            .collect();
        Some(guide_choice("perspective-edge-sets", self.localization().text(MessageId::TOOL_PERSPECTIVE_EDGE_SETS), None, items))
    }
    pub(super) fn shape_uses_perspective_face(&self) -> bool {
        matches!(
            self.layer_interaction.tool,
            LayerCanvasTool::Figure { shape: FigureShape::Rectangle | FigureShape::Ellipse | FigureShape::Polygon | FigureShape::Star, .. }
                | LayerCanvasTool::Selection { kind: SelectionTool::Rectangle | SelectionTool::Ellipse }
                | LayerCanvasTool::Ruler { kind: RulerKind::Ellipse }
        )
    }
    pub(super) fn shape_perspective(&self) -> Option<Perspective> {
        let g = self.working_perspective().filter(|g| g.has_face())?;
        if matches!(self.layer_interaction.tool, LayerCanvasTool::Ruler { kind: RulerKind::Ellipse }) && g.fisheye_active() { return None; }
        Some(g)
    }
    pub(super) fn active_face(&self, guide: Perspective) -> Option<PerspectiveFace> {
        self.rulers.face.filter(|&face| guide.face_enabled(face))
    }
    pub(super) fn effective_face(&self, guide: Perspective) -> Option<PerspectiveFace> {
        self.active_face(guide).or_else(|| guide.grid.map(|g| g.face).filter(|&f| guide.face_enabled(f)))
    }
    fn perspective_face_items(&self, guide: Perspective, none: MessageId, chosen: Option<PerspectiveFace>, action: impl Fn(Option<PerspectiveFace>) -> RulerAction) -> Vec<ToolSetItem> {
        let l = self.localization();
        let item = |id, face: Option<PerspectiveFace>| ToolSetItem {
            enabled: face.is_none_or(|f| guide.face_enabled(f)), disabled_reason: None, tooltip: None, label: l.text(id), icon: "",
            selected: chosen == face, action: UiAction::Ruler { action: action(face) }, tap_action: None, preview: None, changed: false,
        };
        let (first, second, a, b) = match guide.points {
            PerspectivePoints::One { .. } => (MessageId::TOOL_PERSPECTIVE_SIDE_WALL, MessageId::TOOL_PERSPECTIVE_FRONT, PerspectiveFace::Left, PerspectiveFace::Right),
            _ => {
                let [left, right, _] = guide.display_slots();
                (MessageId::TOOL_PERSPECTIVE_LEFT_WALL, MessageId::TOOL_PERSPECTIVE_RIGHT_WALL, PerspectiveFace::from_slots(left, 2).unwrap(), PerspectiveFace::from_slots(right, 2).unwrap())
            }
        };
        vec![item(none, None), item(MessageId::TOOL_PERSPECTIVE_FLOOR, Some(PerspectiveFace::Floor)), item(first, Some(a)), item(second, Some(b))]
    }
    pub(super) fn perspective_face_option(&self) -> Option<ToolOption> {
        let guide = self.shape_perspective().filter(|_| self.shape_uses_perspective_face())?;
        let items = self.perspective_face_items(guide, MessageId::TOOL_PERSPECTIVE_AUTO, self.active_face(guide), |face| RulerAction::PerspectiveFace { face });
        Some(guide_choice("perspective-face", self.localization().text(MessageId::TOOL_PERSPECTIVE_FACE), None, items).with_choice_reset(Some(ChoiceReset::Item(0))))
    }
    pub(super) fn perspective_grid_options(&self) -> Vec<ToolOption> {
        let Some(guide) = self.selected_ruler().and_then(|r| r.geometry.perspective()) else { return Vec::new() };
        let l = self.localization();
        let items = self.perspective_face_items(guide, MessageId::SETTINGS_OFF, guide.grid.map(|g| g.face), |face| RulerAction::PerspectiveGrid { face });
        let mut out = vec![guide_choice("perspective-grid", l.text(MessageId::TOOL_PERSPECTIVE_GRID), None, items).with_choice_reset(Some(ChoiceReset::Item(0)))];
        let Some(grid) = guide.grid else { return out };
        let item = |label: std::sync::Arc<str>, selected, action| ToolSetItem {
            enabled: true, disabled_reason: None, tooltip: None, label, icon: "", selected,
            action: UiAction::Ruler { action }, tap_action: None, preview: None, changed: false,
        };
        let (label_id, action, enabled) = if guide.has_square_mark(grid.face) {
            (MessageId::TOOL_PERSPECTIVE_RESET_SQUARE, RulerAction::ResetPerspectiveSquare, true)
        } else {
            (MessageId::TOOL_PERSPECTIVE_MARK_SQUARE, RulerAction::StartMarkSquare, !guide.fisheye_active())
        };
        out.push(ToolOption::Button { id: "perspective-grid-square", before: Some("ruler_angle"), item: ToolSetItem { enabled, ..item(l.text(label_id), false, action) } });
        out.push(ToolOption::Checklist { id: "perspective-grid-snap", label: std::sync::Arc::from(""), before: Some("ruler_angle"), items: vec![item(l.text(MessageId::TOOL_PERSPECTIVE_SNAP_TO_GRID), grid.snap, RulerAction::PerspectiveGridSnap)] });
        out
    }
    pub(super) fn shape_drag_square(&self) -> bool {
        match self.layer_interaction.tool {
            LayerCanvasTool::Figure { .. } => self.figure_options.square || self.interaction.modifiers.shift,
            LayerCanvasTool::Ruler { kind: RulerKind::Ellipse } => {
                self.rulers.ellipse_circle || self.interaction.modifiers.shift
            }
            LayerCanvasTool::Ruler { .. } | LayerCanvasTool::Move => {
                (self.selected_ruler().is_some_and(|r| r.geometry.kind() == RulerKind::Ellipse) && self.rulers.ellipse_circle)
                    || self.interaction.modifiers.shift
            }
            LayerCanvasTool::Selection { .. } => {
                let (mods, opts) = (self.selection_geometry_modifiers(), &self.selection_tools.options);
                mods.shift || (opts.constraint == SelectionConstraint::Ratio && opts.ratio[0] == opts.ratio[1])
            }
            _ => false,
        }
    }
    pub(super) fn shape_waiting(&self) -> bool {
        self.rulers.shape_drag.is_some_and(|d| d.held || (d.guide.is_some_and(|g| self.effective_face(g).is_none()) && !d.moved))
    }
    pub(super) fn grid_crossing(&self, guide: Perspective, face: Option<PerspectiveFace>, p: Point) -> Point {
        guide.grid.filter(|g| g.snap && face.is_none_or(|f| g.face == f))
            .and_then(|_| guide.snap_grid_crossing(guide.unbend_point(p)?, self.page_size().x, self.ruler_unit()))
            .map_or(p, |snapped| guide.bend_point(snapped))
    }
    pub(super) fn grid_crossing_along(&self, snap: RulerConstraint, origin: Point, raw: Point) -> Point {
        let Some(dir) = snap.direction.filter(|_| snap.is_perspective()) else { return raw };
        self.working_perspective()
            .and_then(|g| g.snap_grid_along(origin, dir, raw, self.page_size().x, self.ruler_unit()))
            .unwrap_or(raw)
    }
    pub(super) fn begin_shape_drag(&mut self, p: Point, is_line: bool) -> Point {
        let (guide, line, start) = if is_line {
            (None, self.choose_tool_ruler(p, true), p)
        } else {
            let guide = self.shape_perspective().filter(|g| g.unbend_point(p).is_some());
            let start = guide.map_or(p, |g| self.effective_face(g).map_or(p, |f| self.grid_crossing(g, Some(f), p)));
            (guide, None, start)
        };
        self.rulers.shape_drag = (guide.is_some() || line.is_some()).then(|| ShapeDrag {
            guide, line, start, moved: false, held: false,
            corridor: guide.map_or(0, |g| 7 & !g.off.mask()),
            bend: if guide.is_some() { FaceBend::Start } else { FaceBend::Straight },
            last_face: None, back: ReturnToStart::default(),
        });
        start
    }
    pub(super) fn update_shape_drag(&mut self, p: Point, shift: bool, is_up: bool) {
        let (px_per_doc, page_w, square) = (1. / self.ruler_unit(), self.page_size().x, self.shape_drag_square());
        let locked = self.rulers.shape_drag.and_then(|d| d.guide).and_then(|g| self.effective_face(g));
        let Some(drag) = self.rulers.shape_drag.as_mut() else { return };
        let dist_px = drag.start.distance(p) * px_per_doc;
        if drag.held {
            if is_up || dist_px <= RECHOOSE_REST_PX { return; }
            drag.held = false;
        }
        if let Some(line) = &mut drag.line {
            if !shift {
                if line.has_choices() { drag.back.sample(p, dist_px, px_per_doc); }
                line.resolve_at(p, px_per_doc);
            }
            drag.moved |= dist_px > PERSPECTIVE_CHOOSE_PX;
            return;
        }
        let Some(guide) = drag.guide else { return };
        if locked.is_some() { drag.moved = true; return; }
        drag.back.sample(p, dist_px, px_per_doc);
        drag.moved |= dist_px > PERSPECTIVE_CHOOSE_PX;
        let (start_f, p_f) = (guide.unbend_clamped(drag.start), guide.unbend_clamped(p));
        let (targets, delta) = (guide.targets(), Point { x: p_f.x - start_f.x, y: p_f.y - start_f.y });
        match drag.bend {
            FaceBend::Start => {
                let mut best: Option<(f32, usize)> = None;
                for (slot, target) in targets.into_iter().enumerate() {
                    if (drag.corridor & (1 << slot)) == 0 { continue; }
                    let Some(d) = Perspective::target_direction(target, start_f) else { drag.corridor &= !(1 << slot); continue; };
                    let (along, perp) = ((delta.x * d.x + delta.y * d.y).abs() * px_per_doc, (delta.x * d.y - delta.y * d.x).abs() * px_per_doc);
                    if perp > BEND_BAND_PX { drag.corridor &= !(1 << slot); }
                    else if along >= BEND_LEG_PX && best.is_none_or(|(b, _)| perp < b) { best = Some((perp, slot)); }
                }
                if let Some((_, first)) = best { drag.bend = FaceBend::Leg { first, elbow: p }; }
                else if drag.corridor == 0 { drag.bend = FaceBend::Straight; }
            }
            FaceBend::Leg { first, ref mut elbow } => {
                let Some(d) = Perspective::target_direction(targets[first], start_f) else { drag.bend = FaceBend::Straight; return; };
                if (delta.x * d.y - delta.y * d.x).abs() * px_per_doc <= BEND_BAND_PX {
                    *elbow = p;
                } else if elbow.distance(p) * px_per_doc > PERSPECTIVE_CHOOSE_PX {
                    let enabled: Vec<usize> = (0..3).filter(|&s| !guide.off.contains(s)).collect();
                    drag.bend = match guide.choose_slot(guide.unbend_clamped(*elbow), p_f, &enabled) {
                        Some(second) if second != first => PerspectiveFace::from_slots(first, second).map_or(FaceBend::Straight, |face| {
                            drag.last_face = Some(face);
                            FaceBend::Bent(face)
                        }),
                        _ => FaceBend::Straight,
                    };
                }
            }
            FaceBend::Bent(_) | FaceBend::Straight => {}
        }
        if !matches!(drag.bend, FaceBend::Bent(_)) && drag.moved
            && let Some(face) = guide.face_for_drag(start_f, p_f, page_w, square, drag.last_face)
        {
            drag.last_face = Some(face);
        }
    }
    pub(super) fn shape_drag_deadline(&self) -> Option<Option<u64>> {
        self.rulers.shape_drag.as_ref()?.back.deadline()
    }
    pub(super) fn advance_shape_drag(&mut self, now_ns: u64) -> bool {
        let Some(drag) = self.rulers.shape_drag.as_mut() else { return false };
        if !drag.back.advance(now_ns) { return false; }
        (drag.held, drag.moved, drag.back, drag.last_face) = (true, false, ReturnToStart::default(), None);
        if let Some(line) = &mut drag.line && line.has_choices() { line.reset_choice(drag.start); }
        else if let Some(guide) = drag.guide { (drag.corridor, drag.bend) = (7 & !guide.off.mask(), FaceBend::Start); }
        self.layer_interaction.changed = true;
        true
    }
    pub(super) fn shape_drag_discards(&self) -> bool {
        let Some(drag) = self.rulers.shape_drag else { return false };
        if drag.held { return true; }
        let end = self.layer_interaction.path.last().copied().unwrap_or(drag.start);
        let dist_px = drag.start.distance(end) / self.ruler_unit();
        if let Some(guide) = drag.guide { self.effective_face(guide).is_none() && (drag.back.returned_near_start(dist_px) || !drag.moved) }
        else { !self.interaction.modifiers.shift && drag.line.is_some_and(|l| l.has_choices()) && drag.back.returned_near_start(dist_px) }
    }
    pub(super) fn shape_face(&self, start: Point, end: Point, square: bool) -> Option<(PerspectiveFace, Projective, Perspective)> {
        let (drag, page_w) = (self.rulers.shape_drag?, self.page_size().x);
        let guide = drag.guide?;
        let (flat_start, flat_end) = (guide.unbend_point(start)?, guide.unbend_clamped(end));
        let face = self.effective_face(guide).or_else(|| match drag.bend {
            FaceBend::Bent(face) => Some(face),
            _ => guide.face_for_drag(flat_start, flat_end, page_w, square, drag.last_face),
        })?;
        Some((face, guide.face(face, flat_start, page_w)?, guide))
    }
    pub(super) fn shape_plane_slots(face: Option<PerspectiveFace>) -> impl Iterator<Item = usize> {
        let pair = face.map(PerspectiveFace::slots);
        (0..3).filter(move |slot| pair.is_none_or(|slots| slots.contains(slot)))
    }
    pub(super) fn append_shape_drag_overlay(&self, segments: &mut Vec<CursorSegment>, bounds: Rect) -> bool {
        let Some(drag) = self.rulers.shape_drag else { return false };
        if let Some(line) = drag.line {
            if !self.interaction.modifiers.shift { self.append_striped_constraint(segments, line, bounds); }
            return true;
        }
        let Some(guide) = drag.guide else { return false };
        let mut emit_slot = |origin, slot| {
            if let Some(path) = guide.ray_path(origin, slot) {
                self.append_striped_path(segments, path, bounds);
            }
        };
        let end = self.layer_interaction.path.last().copied().unwrap_or(drag.start);
        if self.shape_waiting() {
            for slot in Self::shape_plane_slots(self.effective_face(guide)) {
                if !guide.off.contains(slot) { emit_slot(drag.start, slot); }
            }
        } else if let FaceBend::Leg { first, elbow } = drag.bend && self.effective_face(guide).is_none() {
            emit_slot(drag.start, first);
            for slot in Self::shape_plane_slots(None) {
                if slot != first && !guide.off.contains(slot) { emit_slot(elbow, slot); }
            }
        } else if let Some((face, _, _)) = self.shape_face(drag.start, end, self.shape_drag_square()) {
            for slot in Self::shape_plane_slots(Some(face)) { emit_slot(drag.start, slot); }
        }
        true
    }
    pub(super) fn perspective_away_marks(&self, p: Perspective) -> Vec<(usize, Point, [[Point; 2]; 2])> {
        let (map, view) = (self.document_to_logical(), self.logical_work_area());
        let to_pt = |pt: Point| { let [x, y] = map(pt); Point { x, y } };
        let (o, covers) = (to_pt(p.bend_point(p.origin())), self.canvas_covers());
        p.settable_slots().filter_map(|slot| {
            let PerspectiveTarget::Point(pt) = p.target(slot)? else { return None };
            let at = to_pt(p.bend_point(pt));
            if (view.min.x..=view.max.x).contains(&at.x) && (view.min.y..=view.max.y).contains(&at.y) { return None; }
            if slot < 2 && let Some((tip, away)) = away_mark_on_ray(o, at, view, &covers) {
                return Some((slot, tip, away));
            }
            let away = away_mark(&[[at; 2]], view, || covers.clone())?;
            Some((slot, away[0][1], away))
        }).collect()
    }
    pub(super) fn station_mark(&self) -> Option<StationMark> {
        if self.rulers.matching.is_some()
            || self.rulers.prompt.is_some()
            || !self.rulers.station_point
            || !matches!(self.layer_interaction.tool, LayerCanvasTool::Ruler { .. })
        {
            return None;
        }
        let ruler = self.selected_ruler()?;
        let guide = ruler.geometry.perspective().filter(|p| p.can_change_lens())?;
        let page_w = self.page_size().x;
        let (cam, sp) = (guide.camera(page_w)?, guide.bend_point(guide.station_point(page_w)?));
        let (view, map) = (self.logical_work_area(), self.document_to_logical());
        let to_pt = |pt: Point| { let [x, y] = map(pt); Point { x, y } };
        let at = to_pt(sp);
        if (view.min.x..=view.max.x).contains(&at.x) && (view.min.y..=view.max.y).contains(&at.y) {
            return Some(StationMark { ruler, at: sp, away: None });
        }
        let (from, mut covers) = (to_pt(guide.bend_point(guide.place.map(Point { x: cam.center.x, y: 0. }))), self.canvas_covers());
        if let Some((_, up_tip, _)) = self.perspective_away_marks(guide).into_iter().find(|(slot, _, _)| *slot == 2) {
            let half = (STATION_UPRIGHT_CLEAR - AWAY_INSET).max(0.);
            covers.push(Bounds { x: up_tip.x - half, y: up_tip.y - half, width: 2. * half, height: 2. * half });
        }
        let (tip, away) = away_mark_on_ray(from, at, view, &covers)
            .or_else(|| away_mark(&[[at; 2]], view, || covers).map(|away| (away[0][1], away)))?;
        let mid = Point { x: (away[0][0].x + away[1][0].x) * 0.5, y: (away[0][0].y + away[1][0].y) * 0.5 };
        let dir = Point { x: (tip.x - mid.x) / AWAY_MARK, y: (tip.y - mid.y) / AWAY_MARK };
        let cross = Point { x: tip.x - dir.x * STATION_AWAY_OFFSET, y: tip.y - dir.y * STATION_AWAY_OFFSET };
        let dpi = self.surface_scale();
        let at_doc = self.state.camera.input_transform().map(Point { x: cross.x * dpi, y: cross.y * dpi });
        Some(StationMark { ruler, at: at_doc, away: Some(away) })
    }
    pub(super) fn perspective_away_hit(&self, p: Point, reach_pt: f32) -> Option<(Ruler, usize, f32)> {
        let selected = self.selected_ruler()?;
        let [lx, ly] = self.document_to_logical()(p);
        let at = Point { x: lx, y: ly };
        self.perspective_away_marks(selected.geometry.perspective()?)
            .into_iter()
            .filter_map(|(slot, tip, _)| {
                let dist = tip.distance(at);
                (dist <= reach_pt).then_some((selected, slot, dist))
            })
            .min_by(|a, b| a.2.total_cmp(&b.2))
    }
    pub(super) fn picked_perspective_slot(&self, ruler: &Ruler, p: Perspective) -> Option<usize> {
        if let Some(m) = &self.rulers.matching {
            return (m.ruler.id == ruler.id).then(|| self.match_active_slot()).flatten();
        }
        (self.guide_bar_tool() && self.rulers.selected == Some(ruler.id)).then(|| {
            self.rulers.drag.as_ref().and_then(|d| match d.part {
                Grab::PerspectivePoint(slot) | Grab::PerspectiveEdge { dir: Some(slot), .. } => Some(slot),
                _ => None,
            }).or_else(|| self.selected_perspective_point(p))
        }).flatten()
    }
    fn enter_perspective_mode(&mut self, saved: Ruler) -> Result<(), String> {
        if !matches!(self.layer_interaction.tool, LayerCanvasTool::Ruler { .. }) {
            self.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Ruler { kind: RulerKind::Perspective } })?;
            self.select_ruler(saved);
        }
        (self.rulers.drag, self.rulers.preview, self.rulers.matching, self.rulers.prompt) = (None, None, None, None);
        Ok(())
    }
    pub(super) fn start_match_picture(&mut self) -> Result<(), String> {
        let ruler = self.selected_ruler().ok_or("Select a guide first")?;
        let guide = ruler.geometry.perspective().ok_or("Select a guide first")?;
        let target = self.active_edge_target(guide);
        if !guide.can_match_picture(target) { return Err("Unlock locked points first".into()); }
        let saved = self.engine.document().rulers().find(|r| r.id == ruler.id).unwrap_or(ruler);
        self.enter_perspective_mode(saved)?;
        self.rulers.matching = Some(PerspectiveMatch {
            ruler: saved, target, edges: Vec::new(), history: Vec::new(), active_pair: 0, slots: [None; 3], drag: None,
        });
        Ok(())
    }
    pub(super) fn match_can_done(&self) -> bool {
        self.rulers.matching.as_ref().is_some_and(|m| m.drag.is_none() && m.edges.len().is_multiple_of(2))
            && self.rulers.preview.is_some()
    }
    fn match_active_slot(&self) -> Option<usize> {
        let m = self.rulers.matching.as_ref()?;
        m.slots[m.active_pair.min(2)].or(m.target).or_else(|| (m.active_pair == 2).then_some(2))
    }
    fn sync_match_preview(&mut self) {
        let (page, unit) = (self.page_size(), self.ruler_unit());
        let Some(m) = self.rulers.matching.as_ref() else { return };
        let edges = m.draft_edges(unit).unwrap_or_else(|| m.edges.clone());
        let pairs: Vec<_> = edges.as_chunks::<2>().0.iter().filter_map(|pair| match_pair(pair[0], pair[1], page.x)).collect();
        let base = m.ruler.geometry.perspective();
        let single = base.zip(m.target);
        let solved = Perspective::from_matched(&pairs, page, single).map(|(g, slots)| {
            let g = if single.is_none() && let Some(prev) = base { g.carry_grid(prev, page).carry_extras(prev, false) } else { g };
            (g, slots)
        });
        let ruler = m.ruler;
        self.rulers.preview = solved.map(|(g, _)| Ruler { geometry: RulerGeometry::Perspective(g), ..ruler });
        if let Some(m) = self.rulers.matching.as_mut() {
            m.slots = solved.map_or([None; 3], |(_, slots)| slots);
        }
    }
    pub(super) fn finish_match_picture(&mut self, apply: bool) -> Result<bool, String> {
        if !apply { return Ok(self.cancel_match_picture()); }
        if !self.match_can_done() {
            return Err("Draw a pair of edges for a vanishing point first".into());
        }
        let Some(updated) = self.rulers.preview.take() else { return Ok(false) };
        self.rulers.matching = None;
        self.put_ruler(updated)?;
        self.select_ruler(updated);
        self.refresh_tools();
        self.layer_interaction.changed = true;
        Ok(true)
    }
    pub(super) fn cancel_match_picture(&mut self) -> bool {
        if self.rulers.matching.take().is_none() { return false; }
        self.rulers.preview = None;
        self.layer_interaction.changed = true;
        true
    }
    pub(super) fn undo_match_edge(&mut self) -> bool {
        let Some(m) = self.rulers.matching.as_mut() else { return false };
        let Some(prev) = m.history.pop() else { return false };
        m.edges = prev;
        m.drag = None;
        m.active_pair = m.edges.len().saturating_sub(1) / 2;
        self.sync_match_preview();
        self.refresh_tools();
        self.layer_interaction.changed = true;
        true
    }
    pub(super) fn start_perspective_prompt(&mut self, kind: PromptKind, err: &str) -> Result<(), String> {
        let prompt = |guide| PerspectivePrompt { guide, kind, drag: None };
        let ruler = self.selected_ruler().filter(|r| r.geometry.perspective().is_some_and(|p| prompt(r.id).valid(p))).ok_or(err)?;
        let saved = self.engine.document().rulers().find(|r| r.id == ruler.id).unwrap_or(ruler);
        self.enter_perspective_mode(saved)?;
        self.rulers.prompt = Some(prompt(saved.id));
        Ok(())
    }
    pub(super) fn cancel_perspective_prompt(&mut self) -> bool {
        let was = self.rulers.prompt.take().is_some();
        if was { self.layer_interaction.changed = true; }
        was
    }
    pub(super) fn perspective_prompt_caption(&self) -> Option<MessageId> {
        self.rulers.prompt.map(|prompt| match prompt.kind {
            PromptKind::MarkSquare => MessageId::TOOL_PERSPECTIVE_MARK_SQUARE_PROMPT,
            PromptKind::AddPoint => MessageId::TOOL_PERSPECTIVE_ADD_POINT_PROMPT,
            PromptKind::AddLine(_) => MessageId::TOOL_PERSPECTIVE_ADD_LINE_PROMPT,
        })
    }
    pub(super) fn prompt_pen(&mut self, event: PenEvent, p: Point) -> Result<(), String> {
        let Some(mut prompt) = self.rulers.prompt else { return Ok(()) };
        if event.phase == PenPhase::Hover { return Ok(()); }
        let (unit, page_w) = (self.ruler_unit(), self.page_size().x);
        match event.phase {
            PenPhase::Down => { prompt.drag = Some([p, p]); self.rulers.prompt = Some(prompt); }
            PenPhase::Move => { if let Some([s, _]) = prompt.drag { prompt.drag = Some([s, p]); self.rulers.prompt = Some(prompt); } }
            PenPhase::Cancel => { prompt.drag = None; self.rulers.prompt = Some(prompt); }
            PenPhase::Up => {
                let landed = prompt.drag.and_then(|[start, _]| {
                    let saved = self.engine.document().rulers().find(|r| r.id == prompt.guide)?;
                    let g = saved.geometry.perspective()?;
                    match prompt.kind {
                        PromptKind::MarkSquare if start.distance(p) >= MATCH_MIN_EDGE_PX * unit => g.mark_square(start, p, page_w, unit).map(|u| (saved, u, None)),
                        PromptKind::AddPoint => g.unbend_point(p).and_then(|fp| g.add_extra_point(g.snap_extra_point(fp, PERSPECTIVE_CATCH_PX * unit))).map(|(u, s)| (saved, u, Some(s))),
                        PromptKind::AddLine(slot) => g.unbend_point(p).and_then(|fp| g.add_line(slot, fp)).map(|u| (saved, u, None)),
                        _ => None,
                    }
                });
                if let Some((saved, updated, pick)) = landed {
                    self.rulers.prompt = None;
                    let next = Ruler { geometry: RulerGeometry::Perspective(updated), ..saved };
                    self.put_ruler(next)?;
                    self.select_ruler(next);
                    if let Some(slot) = pick { (self.rulers.edge_target, self.rulers.selected_line) = (Some(slot), None); }
                    self.refresh_tools();
                } else {
                    prompt.drag = None;
                    self.rulers.prompt = Some(prompt);
                }
            }
            PenPhase::Hover => return Ok(()),
        }
        self.layer_interaction.changed = true;
        Ok(())
    }
    pub(super) fn append_prompt_overlay(&self, segments: &mut Vec<CursorSegment>) {
        let Some(prompt) = self.rulers.prompt else { return };
        let Some(p) = self.engine.document().rulers().find(|r| r.id == prompt.guide).and_then(|r| r.geometry.perspective()) else { return };
        let (map, bounds, look, unit) = (self.document_to_logical(), self.page_bounds(), self.state.settings.guide_look, self.ruler_unit());
        let at = prompt.drag.map(|[_, b]| b).or_else(|| self.cursor.event.filter(|e| e.phase == PenPhase::Hover).map(|e| self.state.camera.input_transform().map(e.surface_position)));
        match prompt.kind {
            PromptKind::MarkSquare => if let Some([start, end]) = prompt.drag && let Some(quad) = p.mark_square_quad(start, end, self.page_size().x, unit) {
                for i in 0..4 { segments.push(CursorSegment::guide(map(quad[i]), map(quad[(i + 1) % 4]), look.color.0, look.opacity, look.thickness * 1.5)); }
            },
            PromptKind::AddPoint => if let Some(pos) = at.and_then(|pt| p.unbend_point(pt)) {
                let snapped = p.snap_extra_point(pos, PERSPECTIVE_CATCH_PX * unit);
                if snapped.distance(pos) > 1e-3 && let Some(d) = Perspective::target_direction(p.targets()[2], snapped) {
                    for [a, b] in p.bend_piece(snapped, d, Some(bounds), unit) {
                        segments.push(CursorSegment::guide(map(a), map(b), look.color.0, look.opacity * 0.6, look.thickness));
                    }
                }
                super::filter_handles::append_square_handle(segments, map(p.bend_point(snapped)), super::operation::HANDLE_HALF_SIZE, true);
            },
            PromptKind::AddLine(slot) => if let Some(pos) = at.and_then(|pt| p.unbend_point(pt)) && let Some(PerspectiveTarget::Point(vp)) = p.target(slot) && let Some(d) = Perspective::target_direction(PerspectiveTarget::Point(pos), vp) {
                for [a, b] in p.bend_piece(vp, d, Some(bounds), unit) {
                    segments.push(CursorSegment::guide(map(a), map(b), look.color.0, look.opacity, look.thickness * 1.5));
                }
            },
        }
    }
    pub(super) fn match_picture_key(&mut self, key: &str) -> Result<bool, String> {
        if self.rulers.prompt.is_some() {
            if key == "escape" { self.cancel_perspective_prompt(); self.refresh_tools(); return Ok(true); }
            return Ok(false);
        }
        if self.rulers.matching.is_none() { return Ok(false); }
        match key {
            "enter" => if self.match_can_done() { self.finish_match_picture(true)?; },
            "escape" => { self.finish_match_picture(false)?; self.refresh_tools(); }
            "backspace" => { self.undo_match_edge(); }
            _ => return Ok(false),
        }
        Ok(true)
    }
    pub(super) fn match_caption(&self) -> Option<(MessageId, Option<std::sync::Arc<str>>)> {
        let m = self.rulers.matching.as_ref()?;
        if let Some(slot) = m.target {
            let base = m.ruler.geometry.perspective()?;
            let name = self.perspective_direction_label(base, slot);
            return Some(match m.edges.len() {
                0 => (MessageId::TOOL_PERSPECTIVE_MATCH_DIRECTION_FIRST, Some(name)),
                1 => (MessageId::TOOL_PERSPECTIVE_MATCH_DIRECTION_SECOND, Some(name)),
                _ => (MessageId::TOOL_PERSPECTIVE_MATCH_DONE, None),
            });
        }
        Some((match m.edges.len() {
            0 => MessageId::TOOL_PERSPECTIVE_MATCH_FIRST,
            1 | 3 | 5 => MessageId::TOOL_PERSPECTIVE_MATCH_SECOND,
            2 => MessageId::TOOL_PERSPECTIVE_MATCH_OTHER_SIDE,
            4 => MessageId::TOOL_PERSPECTIVE_MATCH_UPRIGHTS,
            _ => MessageId::TOOL_PERSPECTIVE_MATCH_DONE,
        }, None))
    }
    pub(super) fn match_hit_points(&self) -> Vec<Point> {
        let Some(m) = &self.rulers.matching else { return Vec::new() };
        let inset = MATCH_HANDLE_INSET_PX * self.ruler_unit();
        let mut out = Vec::with_capacity(m.edges.len() * 4);
        for (i, &edge) in m.edges.iter().enumerate() {
            out.extend(edge);
            if m.edge_is_finished(i) {
                out.push(match_handle_pos(edge, 0, inset));
                out.push(match_handle_pos(edge, 1, inset));
            }
        }
        out
    }
    pub(super) fn match_pen(&mut self, event: PenEvent, p: Point) -> Result<(), String> {
        let unit = self.ruler_unit();
        let reach = perspective_point_reach(unit, self.handle_reach(event.tool));
        let inset = MATCH_HANDLE_INSET_PX * unit;
        let Some(m) = self.rulers.matching.as_mut() else { return Ok(()) };
        let can_draw_more = m.edges.len() < m.max_edges();
        match event.phase {
            PenPhase::Down => {
                let mut best: Option<(f32, usize, usize, MatchDrag)> = None;
                let mut consider = |at: Point, prio: usize, pair: usize, drag: MatchDrag| {
                    let dist = at.distance(p);
                    if dist <= reach && best.is_none_or(|(bd, bp, ..)| dist.total_cmp(&bd).then(prio.cmp(&bp)).is_lt()) {
                        best = Some((dist, prio, pair, drag));
                    }
                };
                for (i, &edge) in m.edges.iter().enumerate() {
                    let finished = m.edge_is_finished(i);
                    for end_index in 0..2 {
                        let tip = edge[end_index];
                        let square = if finished { match_handle_pos(edge, end_index, inset) } else { tip };
                        let sq_prio = if !finished { usize::from(i / 2 != m.active_pair) } else { 3 + usize::from(i / 2 != m.active_pair) };
                        let end_drag = MatchDrag::End { edge: i, end_index, press: p, current: p };
                        consider(square, sq_prio, i / 2, end_drag);
                        if finished {
                            if can_draw_more {
                                consider(tip, 2, m.edges.len() / 2, MatchDrag::New { start: tip, end: p });
                            } else {
                                consider(tip, usize::from(i / 2 != m.active_pair), i / 2, end_drag);
                            }
                        }
                    }
                }
                if let Some((_, _, pair, drag)) = best {
                    m.active_pair = pair;
                    m.drag = Some(drag);
                } else if can_draw_more {
                    m.active_pair = m.edges.len() / 2;
                    m.drag = Some(MatchDrag::New { start: p, end: p });
                }
            }
            PenPhase::Move => match &mut m.drag {
                Some(MatchDrag::New { end, .. }) => *end = p,
                Some(MatchDrag::End { current, .. }) => *current = p,
                None => return Ok(()),
            },
            PenPhase::Up => {
                match &mut m.drag {
                    Some(MatchDrag::New { end, .. }) => *end = p,
                    Some(MatchDrag::End { current, .. }) => *current = p,
                    None => {}
                }
                let was_new = matches!(m.drag, Some(MatchDrag::New { .. }));
                if let Some(next) = m.draft_edges(unit) && next != m.edges {
                    m.history.push(std::mem::replace(&mut m.edges, next));
                }
                m.drag = None;
                if was_new { m.active_pair = m.edges.len().saturating_sub(1) / 2; }
            }
            PenPhase::Cancel => {
                let was_new = matches!(m.drag.take(), Some(MatchDrag::New { .. }));
                if was_new { m.active_pair = m.edges.len().saturating_sub(1) / 2; }
            }
            PenPhase::Hover => return Ok(()),
        }
        self.sync_match_preview();
        self.layer_interaction.changed = true;
        if event.phase != PenPhase::Move { self.refresh_tools(); }
        Ok(())
    }
    pub(super) fn append_match_overlay(&self, segments: &mut Vec<CursorSegment>) {
        let Some(m) = &self.rulers.matching else { return };
        let (map, look, half, inset) = (
            self.document_to_logical(),
            self.state.settings.guide_look,
            super::operation::HANDLE_HALF_SIZE,
            MATCH_HANDLE_INSET_PX * self.ruler_unit(),
        );
        let mut emit = |edge: [Point; 2], strong: bool, finished: bool| {
            let alpha = if strong { look.opacity } else { look.opacity * 0.35 };
            let width = look.thickness * if strong { 1.5 } else { 1. };
            segments.push(CursorSegment::guide(map(edge[0]), map(edge[1]), look.color.0, alpha, width));
            for end_index in 0..2 {
                let pos = if finished { match_handle_pos(edge, end_index, inset) } else { edge[end_index] };
                let pt = map(pos);
                if strong {
                    super::filter_handles::append_square_handle(segments, pt, half, true);
                } else {
                    super::rulers::append_guide_handle(segments, pt, false, false);
                }
            }
        };
        for (i, &orig) in m.edges.iter().enumerate() {
            let mut edge = orig;
            if let Some(MatchDrag::End { edge: de, end_index, press, current }) = m.drag && de == i {
                edge[end_index] = Point { x: orig[end_index].x + (current.x - press.x), y: orig[end_index].y + (current.y - press.y) };
            }
            emit(edge, i / 2 == m.active_pair, m.edge_is_finished(i));
        }
        if let Some(MatchDrag::New { start, end }) = m.drag { emit([start, end], true, false); }
    }
    pub(super) fn visible_page_bounds(&self, bounds: Rect) -> Rect {
        let [w, h] = self.state.camera.viewport;
        if w == 0 || h == 0 { return bounds; }
        let inv = self.state.camera.input_transform();
        let corners = [
            Point { x: 0., y: 0. },
            Point { x: w as f32, y: 0. },
            Point { x: w as f32, y: h as f32 },
            Point { x: 0., y: h as f32 },
        ].map(|p| inv.map(p));
        let view = Rect::around(corners);
        let min = Point { x: bounds.min.x.max(view.min.x), y: bounds.min.y.max(view.min.y) };
        let max = Point { x: bounds.max.x.min(view.max.x), y: bounds.max.y.min(view.max.y) };
        if min.x >= max.x || min.y >= max.y { Rect::default() } else { Rect { min, max } }
    }
    pub(super) fn append_perspective_overlay(&self, segments: &mut Vec<CursorSegment>, ruler: &Ruler, p: Perspective, color: HexColor, bounds: Rect, view: Rect) {
        let (map, look, editing, unit) = (self.document_to_logical(), self.state.settings.guide_look, self.guide_bar_tool(), self.ruler_unit());
        let picked = self.picked_perspective_slot(ruler, p);
        if p.fisheye_active() {
            let rim_drag = editing && self.rulers.selected == Some(ruler.id) && self.rulers.drag.as_ref().is_some_and(|d| d.part == Grab::PerspectiveFisheyeRim);
            for [from, to] in p.fisheye_circle_segments(unit) {
                segments.push(CursorSegment::guide(map(from), map(to), color.0, look.opacity, look.thickness * if rim_drag { 1.35 } else { 1. }));
            }
        }
        if let Some(grid) = p.grid {
            let visible = self.visible_page_bounds(bounds);
            if !visible.is_empty() {
                let slots = grid.face.slots();
                let width = (look.thickness * 0.85).max(0.75);
                for (axis, [from, to]) in p.grid_lines(visible, self.page_size().x, unit) {
                    let alpha = look.opacity * if picked == Some(slots[axis]) { 0.55 } else { 0.3 };
                    segments.push(CursorSegment::guide(map(from), map(to), color.0, alpha, width));
                }
            }
        } else {
            let fan_slots = p.fan_slots().iter().copied().chain((3..layer_core::MAX_PERSPECTIVE_SLOTS).filter(|&s| p.extra[s - 3].is_some()));
            for slot in fan_slots {
                let alpha = look.opacity * if picked == Some(slot) { 0.55 } else { 0.25 };
                for [from, to] in p.fan_lines(slot, bounds, look.lines, unit) {
                    segments.push(CursorSegment::guide(map(from), map(to), color.0, alpha, (look.thickness * 0.85).max(0.75)));
                }
            }
        }
        for (i, line) in p.lines.iter().enumerate() {
            let Some(line) = line else { continue };
            let Some((pt, dir)) = p.line_ray(i) else { continue };
            let active = editing && self.rulers.selected == Some(ruler.id)
                && (self.rulers.selected_line == Some(i) || self.rulers.drag.as_ref().is_some_and(|d| d.part == Grab::PerspectiveLine(i)));
            let alpha = if p.off.contains(usize::from(line.slot)) { look.opacity * 0.3 } else if active { look.opacity } else { look.opacity * 0.85 };
            for [from, to] in p.bend_piece(pt, dir, Some(bounds), unit) {
                segments.push(CursorSegment::guide(map(from), map(to), color.0, alpha, look.thickness * if active { 1.5 } else { 1. }));
            }
        }
        if !p.fisheye_active() && editing && self.rulers.selected == Some(ruler.id) && let Some(horizon) = p.horizon_line(bounds) && let Some(u) = p.horizon_axis() {
            let (o, targets) = (p.origin(), p.targets());
            for &slot in p.settable().iter().filter(|&&s| s < 2) {
                if let PerspectiveTarget::Point(pt) = targets[slot]
                    && (pt.x < bounds.min.x || pt.x > bounds.max.x || pt.y < bounds.min.y || pt.y > bounds.max.y)
                {
                    let at = map(pt);
                    if (view.min.x..=view.max.x).contains(&at[0]) && (view.min.y..=view.max.y).contains(&at[1]) {
                        let end = horizon[usize::from((pt.x - o.x) * u.x + (pt.y - o.y) * u.y >= 0.)];
                        segments.push(CursorSegment::guide(map(end), at, color.0, look.opacity * 0.6, look.thickness));
                    }
                }
            }
        }
    }
    pub(super) fn append_perspective_edge_overlay(&self, segments: &mut Vec<CursorSegment>, bounds: Rect) {
        let Some(drag) = self.rulers.drag.as_ref() else { return };
        let Grab::PerspectiveEdge { dir, target } = drag.part else { return };
        let Some(p) = drag.original.geometry.perspective() else { return };
        let (map, look, unit) = (self.document_to_logical(), self.state.settings.guide_look, self.ruler_unit());
        let (press, curr) = (p.unbend_clamped(drag.press), p.unbend_clamped(drag.current));
        let mut dirs = Vec::new();
        if dir.is_some() {
            if let Some(d) = Perspective::target_direction(PerspectiveTarget::Point(curr), press) {
                dirs.extend(p.bend_piece(press, d, Some(bounds), unit));
            }
        } else {
            let targets = p.targets();
            for &slot in target.as_ref().map_or(p.settable(), std::slice::from_ref) {
                if slot < 3 && p.can_move_slot(slot) && let Some(d) = Perspective::target_direction(targets[slot], press) {
                    dirs.extend(p.bend_piece(press, d, Some(bounds), unit));
                }
            }
        }
        for [from, to] in dirs { segments.push(CursorSegment::guide(map(from), map(to), look.color.0, look.opacity, look.thickness)); }
    }
    pub(super) fn append_perspective_handles(&self, segments: &mut Vec<CursorSegment>, ruler: &Ruler, p: Perspective, color: HexColor, view: Rect) {
        let (map, look, selected) = (self.document_to_logical(), self.state.settings.guide_look, self.rulers.selected == Some(ruler.id));
        let picked = self.picked_perspective_slot(ruler, p);
        let busy = self.rulers.matching.is_some() || self.rulers.prompt.is_some();
        for slot in p.settable_slots() {
            let Some(PerspectiveTarget::Point(pt)) = p.target(slot) else { continue };
            let at = map(p.bend_point(pt));
            if (view.min.x..=view.max.x).contains(&at[0]) && (view.min.y..=view.max.y).contains(&at[1]) {
                if !selected || busy {
                    super::rulers::append_guide_handle(segments, at, false, false);
                } else if p.locked.contains(slot) {
                    super::rulers::append_guide_handle(segments, at, false, false);
                    if picked == Some(slot) {
                        super::filter_handles::append_square_handle(segments, at, super::operation::HANDLE_HALF_SIZE + 2., false);
                    }
                } else {
                    let is_picked = picked == Some(slot);
                    let half = super::operation::HANDLE_HALF_SIZE;
                    super::filter_handles::append_square_handle(segments, at, half, picked.is_none() || is_picked);
                    if is_picked {
                        super::filter_handles::append_square_handle(segments, at, half + 3., false);
                    }
                }
            }
        }
        if selected && !busy && matches!(self.layer_interaction.tool, LayerCanvasTool::Ruler { .. }) && let Some(corner) = p.grid_corner() {
            let at = map(p.bend_point(corner));
            if (view.min.x..=view.max.x).contains(&at[0]) && (view.min.y..=view.max.y).contains(&at[1]) {
                let half = super::operation::HANDLE_HALF_SIZE;
                super::filter_handles::append_square_handle(segments, at, half, true);
                if self.rulers.drag.as_ref().is_some_and(|d| d.part == Grab::PerspectiveGridCorner) {
                    super::filter_handles::append_square_handle(segments, at, half + 3., false);
                }
            }
        }
        if !busy && let Some(fe) = p.active_fisheye() {
            let at = map(p.place.map(fe.center));
            if (view.min.x..=view.max.x).contains(&at[0]) && (view.min.y..=view.max.y).contains(&at[1]) {
                super::rulers::append_guide_handle(segments, at, selected, true);
            }
        }
        if selected {
            for (slot, _, away) in self.perspective_away_marks(p) {
                let active = picked == Some(slot);
                for [from, to] in away {
                    segments.push(CursorSegment::guide([from.x, from.y], [to.x, to.y], color.0, if active { 1. } else { look.opacity.max(AWAY_OPACITY) }, look.thickness * if active { 1.5 } else { 1. }));
                }
            }
            if let Some(mark) = self.station_mark().filter(|m| m.ruler.id == ruler.id) {
                super::rulers::append_guide_handle(segments, map(mark.at), true, true);
                if let Some(away) = mark.away {
                    let active = self.rulers.drag.as_ref().is_some_and(|d| d.part == Grab::PerspectiveStation);
                    for [from, to] in away {
                        segments.push(CursorSegment::guide([from.x, from.y], [to.x, to.y], color.0, if active { 1. } else { look.opacity.max(AWAY_OPACITY) }, look.thickness * if active { 1.5 } else { 1. }));
                    }
                }
            }
        }
    }
}
