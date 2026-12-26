use crate::*;
use super::rulers::{AWAY_INSET, AWAY_MARK, AWAY_OPACITY, Grab, HIT_DISTANCE, away_chevron, away_mark, guide_choice};
use layer_core::{
    Affine, PERSPECTIVE_CHOOSE_PX, Perspective, PerspectiveFace, PerspectiveOff, PerspectivePoints,
    PerspectivePreset, PerspectiveTarget, Point, Projective, Rect, Ruler, RulerConstraint,
    RulerGeometry,
};
use layer_core::authored::PortableId;
use layer_render::{CanvasRenderer, CursorSegment};
use super::ruler_choosing::{RECHOOSE_REST_PX, ReturnToStart};

pub(super) const PERSPECTIVE_POINT_REACH: f32 = 20.;
const PERSPECTIVE_HORIZON_REACH: f32 = 11.;
pub(super) const PERSPECTIVE_CATCH_PX: f32 = 9.;
pub(super) const PERSPECTIVE_POINT_SLOP: f32 = 4.;
const BEND_LEG_PX: f32 = 24.;
const BEND_BAND_PX: f32 = 6.;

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

pub(super) fn grab_perspective(perspective: Perspective, p: Point, reach: f32, handles_only: bool) -> Option<(Point, Grab)> {
    let targets = perspective.targets();
    let point_reach = if handles_only { reach } else { reach * (PERSPECTIVE_POINT_REACH / HIT_DISTANCE) };
    let point = perspective.settable().iter().copied().filter_map(|slot| match targets[slot] {
        PerspectiveTarget::Point(pt) => (pt.distance(p) <= point_reach).then_some((pt, Grab::PerspectivePoint(slot))),
        _ => None,
    }).min_by(|(a, _), (b, _)| a.distance(p).total_cmp(&b.distance(p)));
    if point.is_some() || handles_only { return point; }
    let (Some(u), false) = (perspective.horizon_axis(), perspective.is_isometric()) else { return None };
    let o = perspective.origin();
    let perp = ((p.x - o.x) * u.y - (p.y - o.y) * u.x).abs();
    if perp > reach * (PERSPECTIVE_HORIZON_REACH / HIT_DISTANCE) { return None; }
    let along = (p.x - o.x) * u.x + (p.y - o.y) * u.y;
    Some((Point { x: o.x + u.x * along, y: o.y + u.y * along }, Grab::PerspectiveHorizon))
}

pub(super) fn center_perspective(mut p: Perspective, middle: Point, turn: f32) -> Perspective {
    let origin = p.origin();
    p = p.transformed(Affine::around(origin, [1., 1.], -turn, Point { x: middle.x - origin.x, y: middle.y - origin.y }));
    if let PerspectivePoints::One { depth } = &mut p.points { *depth = 0.; }
    p
}

impl<B: CanvasRenderer> UiSession<B> {
    pub(super) fn active_edge_target(&self, p: Perspective) -> Option<usize> {
        self.rulers.edge_target.filter(|slot| p.settable().len() > 1 && p.settable().contains(slot))
    }
    pub(super) fn deletable_perspective_point(&self) -> Option<usize> {
        let p = self.selected_ruler()?.geometry.perspective()?;
        self.active_edge_target(p).filter(|&slot| p.can_delete_point(slot))
    }
    pub(super) fn toggle_edge_target(&mut self, slot: usize) {
        if !self.selected_ruler().and_then(|r| r.geometry.perspective()).is_some_and(|p| p.settable().len() > 1) {
            self.rulers.edge_target = None;
            return;
        }
        self.rulers.edge_target = if self.rulers.edge_target == Some(slot) { None } else { Some(slot) };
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
        vec![[PerspectivePreset::OnePoint, PerspectivePreset::TwoPoint, PerspectivePreset::ThreePoint, PerspectivePreset::Isometric]
            .into_iter()
            .map(|preset| ContextMenuItem::command(self.perspective_label(preset).as_ref(), UiAction::Ruler { action: RulerAction::PerspectivePreset { preset } }).radio(active == preset))
            .collect()]
    }
    fn perspective_direction_labels(&self, p: Perspective) -> [std::sync::Arc<str>; 3] {
        let l = self.localization();
        match p.points {
            PerspectivePoints::One { .. } => [MessageId::TOOL_PERSPECTIVE_DEPTH, MessageId::TOOL_PERSPECTIVE_ACROSS, MessageId::TOOL_PERSPECTIVE_UPRIGHT],
            _ => [MessageId::TOOL_PERSPECTIVE_LEFT, MessageId::TOOL_PERSPECTIVE_RIGHT, MessageId::TOOL_PERSPECTIVE_UPRIGHT],
        }.map(|id| l.text(id))
    }
    pub(super) fn perspective_directions(&self) -> Option<ToolOption> {
        let guide = self.selected_ruler()?.geometry.perspective()?;
        let names = self.perspective_direction_labels(guide);
        let items = guide.display_slots().into_iter().enumerate().map(|(pos, slot)| ToolSetItem {
            enabled: true, disabled_reason: None, tooltip: None, label: names[pos].clone(), icon: "",
            selected: !guide.off.contains(slot), action: UiAction::Ruler { action: RulerAction::PerspectiveDirection { slot: slot as u8 } },
            tap_action: None, preview: None, changed: false,
        }).collect();
        Some(ToolOption::Checklist { id: "perspective-directions", label: self.localization().text(MessageId::TOOL_PERSPECTIVE_DIRECTIONS), items })
    }
    pub(super) fn perspective_edge_sets(&self) -> Option<ToolOption> {
        let guide = self.selected_ruler()?.geometry.perspective()?;
        let settable = guide.settable();
        if settable.len() <= 1 { return None; }
        let names = self.perspective_direction_labels(guide);
        let chosen = self.active_edge_target(guide);
        let item = |label: std::sync::Arc<str>, slot: Option<usize>| ToolSetItem {
            enabled: true, disabled_reason: None, tooltip: None, label, icon: "",
            selected: chosen == slot, action: UiAction::Ruler { action: RulerAction::PerspectiveEdge { slot: slot.map(|s| s as u8) } },
            tap_action: None, preview: None, changed: false,
        };
        let items = std::iter::once(item(self.localization().text(MessageId::TOOL_PERSPECTIVE_NEAREST), None))
            .chain(guide.display_slots().into_iter().enumerate().filter(|&(_, slot)| settable.contains(&slot)).map(|(pos, slot)| item(names[pos].clone(), Some(slot))))
            .collect();
        Some(guide_choice("perspective-edge-sets", self.localization().text(MessageId::TOOL_PERSPECTIVE_EDGE_SETS), None, items))
    }
    pub(super) fn shape_uses_perspective_face(&self) -> bool {
        matches!(
            self.layer_interaction.tool,
            LayerCanvasTool::Figure { shape: FigureShape::Rectangle | FigureShape::Ellipse | FigureShape::Polygon | FigureShape::Star, .. }
                | LayerCanvasTool::Selection { kind: SelectionTool::Rectangle | SelectionTool::Ellipse }
        )
    }
    pub(super) fn shape_perspective(&self) -> Option<Perspective> {
        self.working_perspective().filter(|g| g.has_face())
    }
    pub(super) fn active_face(&self, guide: Perspective) -> Option<PerspectiveFace> {
        self.rulers.face.filter(|&face| guide.face_enabled(face))
    }
    pub(super) fn perspective_face_option(&self) -> Option<ToolOption> {
        let guide = self.shape_perspective().filter(|_| self.shape_uses_perspective_face())?;
        let (l, chosen) = (self.localization(), self.active_face(guide));
        let item = |id, face: Option<PerspectiveFace>| {
            let enabled = face.is_none_or(|f| guide.face_enabled(f));
            ToolSetItem {
                enabled, disabled_reason: None, tooltip: None, label: l.text(id), icon: "",
                selected: chosen == face, action: UiAction::Ruler { action: RulerAction::PerspectiveFace { face } },
                tap_action: None, preview: None, changed: false,
            }
        };
        let (first, second, a, b) = match guide.points {
            PerspectivePoints::One { .. } => (MessageId::TOOL_PERSPECTIVE_SIDE_WALL, MessageId::TOOL_PERSPECTIVE_FRONT, PerspectiveFace::Left, PerspectiveFace::Right),
            _ => {
                let [left, right, _] = guide.display_slots();
                (MessageId::TOOL_PERSPECTIVE_LEFT_WALL, MessageId::TOOL_PERSPECTIVE_RIGHT_WALL, PerspectiveFace::from_slots(left, 2).unwrap(), PerspectiveFace::from_slots(right, 2).unwrap())
            }
        };
        let items = vec![
            item(MessageId::TOOL_PERSPECTIVE_AUTO, None),
            item(MessageId::TOOL_PERSPECTIVE_FLOOR, Some(PerspectiveFace::Floor)),
            item(first, Some(a)),
            item(second, Some(b)),
        ];
        Some(guide_choice("perspective-face", l.text(MessageId::TOOL_PERSPECTIVE_FACE), None, items).with_choice_reset(Some(ChoiceReset::Item(0))))
    }
    pub(super) fn shape_drag_square(&self) -> bool {
        match self.layer_interaction.tool {
            LayerCanvasTool::Figure { .. } => self.figure_options.square || self.interaction.modifiers.shift,
            LayerCanvasTool::Selection { .. } => {
                let (mods, opts) = (self.selection_geometry_modifiers(), &self.selection_tools.options);
                mods.shift || (opts.constraint == SelectionConstraint::Ratio && opts.ratio[0] == opts.ratio[1])
            }
            _ => false,
        }
    }
    pub(super) fn shape_waiting(&self) -> bool {
        self.rulers.shape_drag.is_some_and(|d| d.held || (d.guide.is_some_and(|g| self.active_face(g).is_none()) && !d.moved))
    }
    pub(super) fn begin_shape_drag(&mut self, p: Point, is_line: bool) {
        let (guide, line) = if is_line {
            let snap = (self.rulers.visible && self.tool_uses_ruler(RulerKind::Straight))
                .then(|| layer_core::choose_ruler(self.engine.document().working_rulers(), p, self.ruler_reach()))
                .flatten();
            (None, snap)
        } else {
            (self.shape_perspective(), None)
        };
        self.rulers.shape_drag = (guide.is_some() || line.is_some()).then(|| ShapeDrag {
            guide, line, start: p, moved: false, held: false,
            corridor: guide.map_or(0, |g| 7 & !g.off.mask()),
            bend: if guide.is_some() { FaceBend::Start } else { FaceBend::Straight },
            last_face: None, back: ReturnToStart::default(),
        });
    }
    pub(super) fn update_shape_drag(&mut self, p: Point, shift: bool, is_up: bool) {
        let (px_per_doc, page_w, square) = (1. / self.ruler_unit(), self.page_size().x, self.shape_drag_square());
        let locked = self.rulers.shape_drag.and_then(|d| d.guide).and_then(|g| self.active_face(g));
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
        let (targets, delta) = (guide.targets(), Point { x: p.x - drag.start.x, y: p.y - drag.start.y });
        match drag.bend {
            FaceBend::Start => {
                let mut best: Option<(f32, usize)> = None;
                for (slot, target) in targets.into_iter().enumerate() {
                    if (drag.corridor & (1 << slot)) == 0 { continue; }
                    let Some(d) = Perspective::target_direction(target, drag.start) else { drag.corridor &= !(1 << slot); continue; };
                    let (along, perp) = ((delta.x * d.x + delta.y * d.y).abs() * px_per_doc, (delta.x * d.y - delta.y * d.x).abs() * px_per_doc);
                    if perp > BEND_BAND_PX { drag.corridor &= !(1 << slot); }
                    else if along >= BEND_LEG_PX && best.is_none_or(|(b, _)| perp < b) { best = Some((perp, slot)); }
                }
                if let Some((_, first)) = best { drag.bend = FaceBend::Leg { first, elbow: p }; }
                else if drag.corridor == 0 { drag.bend = FaceBend::Straight; }
            }
            FaceBend::Leg { first, ref mut elbow } => {
                let Some(d) = Perspective::target_direction(targets[first], drag.start) else { drag.bend = FaceBend::Straight; return; };
                if (delta.x * d.y - delta.y * d.x).abs() * px_per_doc <= BEND_BAND_PX {
                    *elbow = p;
                } else if elbow.distance(p) * px_per_doc > PERSPECTIVE_CHOOSE_PX {
                    let enabled: Vec<usize> = (0..3).filter(|&s| !guide.off.contains(s)).collect();
                    drag.bend = match guide.choose_slot(*elbow, p, &enabled) {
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
            && let Some(face) = guide.face_for_drag(drag.start, p, page_w, square, drag.last_face)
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
        if let Some(line) = &mut drag.line && line.has_choices() { line.direction = None; }
        else if let Some(guide) = drag.guide { (drag.corridor, drag.bend) = (7 & !guide.off.mask(), FaceBend::Start); }
        self.layer_interaction.changed = true;
        true
    }
    pub(super) fn shape_drag_discards(&self) -> bool {
        let Some(drag) = self.rulers.shape_drag else { return false };
        if drag.held { return true; }
        let end = self.layer_interaction.path.last().copied().unwrap_or(drag.start);
        let dist_px = drag.start.distance(end) / self.ruler_unit();
        if let Some(guide) = drag.guide { self.active_face(guide).is_none() && (drag.back.discards(dist_px) || !drag.moved) }
        else { !self.interaction.modifiers.shift && drag.line.is_some_and(|l| l.has_choices()) && drag.back.discards(dist_px) }
    }
    pub(super) fn shape_face(&self, start: Point, end: Point, square: bool) -> Option<(PerspectiveFace, Projective, Perspective)> {
        let (drag, page_w) = (self.rulers.shape_drag?, self.page_size().x);
        let guide = drag.guide?;
        let face = self.active_face(guide).or_else(|| match drag.bend {
            FaceBend::Bent(face) => Some(face),
            _ => guide.face_for_drag(start, end, page_w, square, drag.last_face),
        })?;
        Some((face, guide.face(face, start, page_w)?, guide))
    }
    pub(super) fn append_shape_drag_overlay(&self, segments: &mut Vec<CursorSegment>, bounds: Rect) -> bool {
        let Some(drag) = self.rulers.shape_drag else { return false };
        let (map, look) = (self.document_to_logical(), self.state.settings.guide_look);
        let mut emit = |from, to| segments.push(CursorSegment::guide(map(from), map(to), look.color.0, look.opacity, look.thickness));
        if let Some(line) = drag.line {
            if !self.interaction.modifiers.shift { for [a, b] in line.clipped_lines(bounds) { emit(a, b); } }
            return true;
        }
        let Some(guide) = drag.guide else { return false };
        let targets = guide.targets();
        let mut emit_slot = |origin, slot| {
            if let Some(d) = Perspective::target_direction(targets[slot], origin)
                && let Some([a, b]) = RulerConstraint::single(origin, Some(d)).clipped(bounds)
            {
                emit(a, b);
            }
        };
        let end = self.layer_interaction.path.last().copied().unwrap_or(drag.start);
        if self.shape_waiting() {
            for slot in 0..3 { if !guide.off.contains(slot) { emit_slot(drag.start, slot); } }
        } else if let FaceBend::Leg { first, elbow } = drag.bend && self.active_face(guide).is_none() {
            emit_slot(drag.start, first);
            for slot in 0..3 { if slot != first && !guide.off.contains(slot) { emit_slot(elbow, slot); } }
        } else if let Some((face, _, _)) = self.shape_face(drag.start, end, self.shape_drag_square()) {
            for slot in face.slots() { emit_slot(drag.start, slot); }
        }
        true
    }
    pub(super) fn perspective_away_marks(&self, p: Perspective) -> Vec<(usize, Point, [[Point; 2]; 2])> {
        let (map, view, targets) = (self.document_to_logical(), self.logical_work_area(), p.targets());
        let to_pt = |pt: Point| { let [x, y] = map(pt); Point { x, y } };
        let (o, covers) = (to_pt(p.origin()), self.canvas_covers());
        p.settable().iter().copied().filter_map(|slot| {
            let PerspectiveTarget::Point(pt) = targets[slot] else { return None };
            let at = to_pt(pt);
            if (view.min.x..=view.max.x).contains(&at.x) && (view.min.y..=view.max.y).contains(&at.y) { return None; }
            if slot < 2 {
                let mut ray = RulerConstraint::single(o, None);
                ray.resolve(at);
                if let Some([a, b]) = ray.clipped(view) {
                    let (span, len) = (a.distance(b), at.distance(o));
                    let dir = Point { x: (at.x - o.x) / len, y: (at.y - o.y) / len };
                    let tip_at = |d: f32| Point { x: b.x - dir.x * d, y: b.y - dir.y * d };
                    let mut back = AWAY_INSET.min(span);
                    while back < span && covers.iter().any(|c| c.distance_to([tip_at(back).x, tip_at(back).y]) < AWAY_INSET) {
                        back = (back + AWAY_MARK).min(span);
                    }
                    let tip = tip_at(back);
                    return Some((slot, tip, away_chevron(tip, dir)));
                }
            }
            let away = away_mark(&[[at; 2]], view, || covers.clone())?;
            Some((slot, away[0][1], away))
        }).collect()
    }
    pub(super) fn perspective_away_hit(&self, p: Point) -> Option<(Ruler, usize)> {
        let selected = self.selected_ruler()?;
        let [lx, ly] = self.document_to_logical()(p);
        self.perspective_away_marks(selected.geometry.perspective()?)
            .into_iter()
            .find(|(_, tip, _)| tip.distance(Point { x: lx, y: ly }) <= PERSPECTIVE_POINT_REACH)
            .map(|(slot, _, _)| (selected, slot))
    }
    pub(super) fn picked_perspective_slot(&self, ruler: &Ruler, p: Perspective) -> Option<usize> {
        (self.guide_bar_tool() && self.rulers.selected == Some(ruler.id)).then(|| {
            self.rulers.drag.as_ref().and_then(|d| match d.part {
                Grab::PerspectivePoint(slot) | Grab::PerspectiveEdge { dir: Some(slot), .. } => Some(slot),
                _ => None,
            }).or_else(|| self.active_edge_target(p))
        }).flatten()
    }
    pub(super) fn append_perspective_overlay(&self, segments: &mut Vec<CursorSegment>, ruler: &Ruler, p: Perspective, color: HexColor, bounds: Rect, view: Rect) {
        let (map, look, editing) = (self.document_to_logical(), self.state.settings.guide_look, self.guide_bar_tool());
        let picked = self.picked_perspective_slot(ruler, p);
        for &slot in p.fan_slots() {
            let alpha = look.opacity * if picked == Some(slot) { 0.55 } else { 0.25 };
            for [from, to] in p.fan_lines(slot, bounds, look.lines) {
                segments.push(CursorSegment::guide(map(from), map(to), color.0, alpha, (look.thickness * 0.85).max(0.75)));
            }
        }
        if editing && self.rulers.selected == Some(ruler.id) && let Some(horizon) = p.horizon_line(bounds) && let Some(u) = p.horizon_axis() {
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
        let (map, look) = (self.document_to_logical(), self.state.settings.guide_look);
        let mut dirs = Vec::new();
        if dir.is_some() {
            let mut ray = RulerConstraint::single(drag.press, None);
            ray.resolve(drag.current);
            dirs.extend(ray.clipped(bounds));
        } else {
            let targets = p.targets();
            for &slot in target.as_ref().map_or(p.settable(), std::slice::from_ref) {
                dirs.extend(Perspective::target_direction(targets[slot], drag.press).and_then(|d| RulerConstraint::single(drag.press, Some(d)).clipped(bounds)));
            }
        }
        for [from, to] in dirs { segments.push(CursorSegment::guide(map(from), map(to), look.color.0, look.opacity, look.thickness)); }
    }
    pub(super) fn append_perspective_handles(&self, segments: &mut Vec<CursorSegment>, ruler: &Ruler, p: Perspective, color: HexColor, view: Rect) {
        let (map, look, selected) = (self.document_to_logical(), self.state.settings.guide_look, self.rulers.selected == Some(ruler.id));
        let (targets, picked) = (p.targets(), self.picked_perspective_slot(ruler, p));
        for &slot in p.settable() {
            let PerspectiveTarget::Point(pt) = targets[slot] else { continue };
            let at = map(pt);
            if (view.min.x..=view.max.x).contains(&at[0]) && (view.min.y..=view.max.y).contains(&at[1]) {
                if !selected {
                    super::rulers::append_guide_handle(segments, at, false, false);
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
        if selected {
            for (slot, _, away) in self.perspective_away_marks(p) {
                let active = picked == Some(slot);
                for [from, to] in away {
                    segments.push(CursorSegment::guide([from.x, from.y], [to.x, to.y], color.0, if active { 1. } else { look.opacity.max(AWAY_OPACITY) }, look.thickness * if active { 1.5 } else { 1. }));
                }
            }
        }
    }
}
