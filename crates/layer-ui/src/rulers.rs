//! Shared ruler creation, editing and display. Hosts only render the projection.
use crate::*;
use layer_core::{Catch, Point, Rect, Ruler, RulerConstraint, RulerGeometry, SymmetryMode};
use layer_core::authored::PortableId;
use layer_engine::{PenEvent, PenPhase};
use layer_render::{CanvasRenderer, CursorSegment};
use super::filter_handles::append_handle_marker;
use std::f32::consts::{FRAC_PI_2, PI, TAU};

pub(crate) const HIT_DISTANCE: f32 = 12.;
const OVERLAP: f32 = 0.25;
const TURN_STEP: f64 = std::f64::consts::FRAC_PI_4;
const ANGLE_ERROR: f32 = 1e-5;
const DRAG_CATCH: Catch = Catch { hold: 4., reach: 14. };
const GUIDE_BLUE: [u8; 3] = [0x1c, 0x71, 0xd8];
const GUIDE_GRAY: [u8; 3] = [0x77, 0x76, 0x7b];
const RADIAL_MARK: f32 = 6.;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum RulerAction {
    Symmetry { mode: SymmetryMode, sections: u8 },
    Select { guide: PortableId },
}

#[derive(Clone, Copy, PartialEq)]
enum Grab {
    Start,
    End,
    Body,
}
struct Drag {
    original: Ruler,
    existing: bool,
    part: Grab,
    press: Point,
    current: Point,
    moved: bool,
    tapped: Ruler,
}
impl Drag {
    fn turns(&self) -> bool {
        match self.part {
            Grab::Start => self.original.geometry.center().is_none(),
            Grab::End => self.original.geometry.handles().1.is_some(),
            Grab::Body => false,
        }
    }

    fn geometry(&self, exact: bool, unit: f32, page: Point) -> RulerGeometry {
        let geometry = self.original.geometry;
        let delta = Point { x: self.current.x - self.press.x, y: self.current.y - self.press.y };
        let follow = |p: Point| Point { x: p.x + delta.x, y: p.y + delta.y };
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

#[derive(Debug)]
struct GuideGrip { reach: f32, bounds: Rect, handles_only: bool }
impl GuideGrip {
    fn grab(&self, geometry: RulerGeometry, p: Point) -> Option<(Point, Grab)> {
        let (a, b) = geometry.handles();
        let nearest = |spots: &mut dyn Iterator<Item = (Point, Grab)>| {
            spots.filter(|(at, _)| apart(*at, p) <= self.reach).min_by(|(a, _), (b, _)| apart(*a, p).total_cmp(&apart(*b, p)))
        };
        nearest(&mut [b.map(|b| (b, Grab::End)), Some((a, Grab::Start))].into_iter().flatten()).or_else(|| {
            if self.handles_only { return None; }
            let lines = guide_lines(geometry, self.bounds, center_gap(self.reach / HIT_DISTANCE));
            nearest(&mut lines.into_iter().map(|line| (nearest_on(line, p), Grab::Body)))
        })
    }
}

#[derive(Debug)]
pub(super) struct GuideHits { guides: Vec<RulerGeometry>, grip: GuideGrip }
impl GuideHits {
    pub(super) fn contains(&self, p: Point) -> bool {
        self.guides.iter().any(|&geometry| self.grip.grab(geometry, p).is_some())
    }
}

fn center_gap(unit: f32) -> f32 { 1.5 * unit }

fn apart(a: Point, b: Point) -> f32 { (a.x - b.x).hypot(a.y - b.y) }

fn nearest_on([a, b]: [Point; 2], p: Point) -> Point {
    let (x, y) = (b.x - a.x, b.y - a.y);
    let t = (((p.x - a.x) * x + (p.y - a.y) * y) / (x * x + y * y).max(f32::MIN_POSITIVE)).clamp(0., 1.);
    Point { x: a.x + x * t, y: a.y + y * t }
}

fn page_middle(page: Point) -> Point { Point { x: page.x * 0.5, y: page.y * 0.5 } }

fn caught_end(fixed: Point, held: Point, free: Point, unit: f32) -> Point {
    let angle = |p: Point| f64::from(p.y - fixed.y).atan2(f64::from(p.x - fixed.x));
    let length = f64::from(free.x - fixed.x).hypot(f64::from(free.y - fixed.y));
    let across = f64::from(unit) / length.max(f64::MIN_POSITIVE);
    let catch = Catch { hold: (DRAG_CATCH.hold * across).min(Catch::TURN.hold), reach: (DRAG_CATCH.reach * across).min(Catch::TURN.reach) };
    let eased = catch.free_near(angle(held), TURN_STEP) - angle(held);
    let (sin, cos) = catch.near(angle(free) + eased, TURN_STEP).sin_cos();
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

pub(super) fn guide_lines(geometry: RulerGeometry, bounds: Rect, gap: f32) -> Vec<[Point; 2]> {
    let line = |origin, direction| RulerConstraint { origin, direction: Some(direction) }.clipped(bounds);
    let Some(guide) = geometry.symmetry() else {
        let (origin, Some(end)) = geometry.handles() else { return Vec::new() };
        let mut axis = RulerConstraint { origin, direction: None };
        axis.resolve(end);
        return axis.clipped(bounds).into_iter().collect();
    };
    if guide.sections == 2 { return line(guide.center, guide.axis).into_iter().collect(); }
    let gap = gap / (PI / f32::from(guide.sections)).sin();
    guide.rays().filter_map(|ray| {
        let along = |p: Point| (p.x - guide.center.x) * ray.x + (p.y - guide.center.y) * ray.y;
        let ends = line(guide.center, ray)?.map(|p| along(p).max(gap));
        (ends[1] > ends[0]).then(|| ends.map(|t| Point { x: guide.center.x + ray.x * t, y: guide.center.y + ray.y * t }))
    }).collect()
}
pub(super) struct RulerInteraction {
    pub kind: RulerKind,
    pub selected: Option<PortableId>,
    pub visible: bool,
    pub snapping: bool,
    pub(super) preview: Option<Ruler>,
    drag: Option<Drag>,
}
impl Default for RulerInteraction {
    fn default() -> Self {
        Self {
            kind: RulerKind::Straight,
            selected: None,
            visible: true,
            snapping: true,
            preview: None,
            drag: None,
        }
    }
}

impl<B: CanvasRenderer> UiSession<B> {
    pub(super) fn ruler_reach(&self) -> f32 {
        let scale = self
            .logical_viewport
            .map_or(1., |v| self.state.camera.viewport[0] as f32 / v[0]);
        HIT_DISTANCE * scale / self.state.camera.zoom
    }
    pub(super) fn sync_ruler_snapping(&mut self) {
        self.engine.set_ruler_snapping(
            (self.rulers.visible && self.rulers.snapping).then(|| self.ruler_reach()),
        );
    }
    pub(super) fn selected_ruler(&self) -> Option<Ruler> {
        let id = self.rulers.selected.filter(|_| self.rulers.visible)?;
        let saved = self.engine.document().rulers().find(|r| r.id == id)?;
        Some(self.rulers.preview.filter(|r| r.id == id).map_or(saved, |preview| Ruler { geometry: preview.geometry, ..saved }))
    }
    fn select_ruler(&mut self, ruler: Ruler) {
        self.rulers.selected = Some(ruler.id);
        self.rulers.kind = ruler.geometry.kind();
        if let LayerCanvasTool::Ruler { kind } = &mut self.layer_interaction.tool { *kind = self.rulers.kind; }
        self.rulers.visible = true;
        self.sync_ruler_snapping();
    }
    pub(super) fn choose_ruler_kind(&mut self, kind: RulerKind) {
        self.rulers.kind = kind;
        let selected = self.rulers.selected;
        if !self.engine.document().rulers().any(|r| Some(r.id) == selected && r.geometry.kind() == kind) { self.rulers.selected = None; }
    }
    pub(super) fn ruler_command(&mut self, command: CommandId) -> Result<(), String> {
        self.require_idle()?;
        match command {
            CommandId::ShowRulers => self.rulers.visible = !self.rulers.visible,
            CommandId::SnapRulers => self.rulers.snapping = !self.rulers.snapping,
            CommandId::PauseRuler => self.change_ruler(|ruler| ruler.paused = !ruler.paused)?,
            CommandId::CenterRuler => {
                let middle = self.page_middle();
                self.change_ruler(|ruler| if let Some(center) = ruler.geometry.center() {
                    ruler.geometry = ruler.geometry.translated(Point { x: middle.x - center.x, y: middle.y - center.y });
                })?;
            }
            CommandId::DeleteRuler => {
                let selected = self.selected_ruler().ok_or("Select a guide first")?;
                self.edit_rulers(|rulers| rulers.retain(|r| r.id != selected.id))?;
                self.rulers.selected = None;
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
            RulerAction::Select { guide } => {
                let ruler = self.engine.document().rulers().find(|r| r.id == guide).ok_or("Select a guide first")?;
                self.select_ruler(ruler);
            }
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
    fn page_size(&self) -> Point {
        let [width, height] = self.engine.document().composition().size;
        Point { x: width as f32, y: height as f32 }
    }
    fn page_middle(&self) -> Point { page_middle(self.page_size()) }
    fn page_bounds(&self) -> Rect { Rect { min: Point::default(), max: self.page_size() } }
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
        self.edit_rulers(|rulers| if let Some(ruler) = rulers.iter_mut().find(|r| r.id == selected) { change(ruler); })
    }
    pub(super) fn choose_guide(&mut self, kind: RulerKind) -> Result<(), String> {
        let saved = || self.engine.document().rulers().filter(|r| r.geometry.kind() == kind);
        let found = saved().find(|r| kind == RulerKind::Symmetry && !r.paused).or_else(|| saved().find(|r| Some(r.id) == self.rulers.selected)).or_else(|| saved().next_back());
        let guide = match found {
            Some(guide) => guide,
            None if kind != RulerKind::Symmetry => return Ok(()),
            None => {
                let center = self.page_middle();
                let guide = Ruler::new(PortableId::random(), RulerGeometry::from_drag(RulerKind::Symmetry, center, Point { x: center.x, y: center.y * 0.5 }));
                self.edit_rulers(|rulers| rulers.push(guide))?;
                guide
            }
        };
        self.select_ruler(guide);
        self.refresh_tools();
        self.layer_interaction.changed = true;
        Ok(())
    }
    pub(super) fn working_symmetry(&self) -> Option<layer_core::Symmetry> {
        (self.rulers.visible && self.rulers.snapping && self.tool_mirrors()).then(|| self.engine.document().symmetry()).flatten()
    }
    fn tool_mirrors(&self) -> bool {
        match self.layer_interaction.tool {
            LayerCanvasTool::Paint => self.editing_vector_layer().is_none() && self.engine.configured_brush().execution.mirrors(),
            LayerCanvasTool::LassoFill | LayerCanvasTool::Figure { .. } => self.vector_figure_layer().is_none(),
            _ => false,
        }
    }
    fn guide_works(&self, ruler: &Ruler) -> bool {
        use LayerCanvasTool as Tool;
        let symmetry = ruler.geometry.kind() == RulerKind::Symmetry;
        !ruler.paused && match self.layer_interaction.tool {
            Tool::Transform => self.operation.snapping && !symmetry,
            Tool::Move if !symmetry => self.operation.snapping,
            Tool::Move | Tool::Ruler { .. } | Tool::Hand | Tool::Zoom | Tool::RotateView | Tool::PickVisible | Tool::PickLayer => self.rulers.snapping,
            tool => self.rulers.snapping && if symmetry { self.tool_mirrors() } else { tool == Tool::Paint },
        }
    }
    pub(super) fn snapping_rulers(&self) -> impl Iterator<Item = Ruler> + '_ {
        self.engine.document().rulers().filter(|ruler| self.rulers.visible && !ruler.paused)
    }
    pub(super) fn ruler_controls(&self) -> Vec<ToolSetting> {
        let Some(geometry) = self.selected_ruler().map(|r| r.geometry) else { return Vec::new() };
        let l = self.localization();
        let setting = |id, label_id, numeric, value| ToolSetting {
            preview: false, id, label: l.text(label_id), label_id, group_id: "", group: std::sync::Arc::from(""), numeric, value, details: Default::default(),
        };
        let sections = geometry.symmetry().map(|guide| {
            let step = if guide.mode == SymmetryMode::Mirror { 2. } else { 1. };
            setting("ruler_sections", MessageId::TOOL_CONTROL_RULER_SECTIONS, NumericControl::number(2., f64::from(layer_core::MAX_SYMMETRY_SECTIONS), step, 0), f32::from(guide.sections))
        });
        let angle = shown_angle(geometry).map(|angle| {
            setting("ruler_angle", MessageId::TOOL_CONTROL_TRANSFORM_ANGLE, NumericControl::degrees(0., angle_range(geometry).into()), angle)
        });
        sections.into_iter().chain(angle).collect()
    }
    pub(super) fn set_ruler_control(&mut self, id: &str, value: f32, commit: bool) -> Result<(), String> {
        self.require_idle()?;
        let control = self.ruler_controls().into_iter().find(|c| c.id == id).ok_or("Select a guide first")?;
        control.numeric.validate(value, control.label.as_ref()).map_err(|reason| reason.message(self.localization()))?;
        let mut ruler = self.engine.document().rulers().find(|r| Some(r.id) == self.rulers.selected).ok_or("Select a guide first")?;
        ruler.geometry = match (ruler.geometry.symmetry(), shown_angle(ruler.geometry), ruler.geometry.angle()) {
            (Some(guide), ..) if id == "ruler_sections" => repeating(ruler.geometry, guide.mode, value as u8),
            (_, Some(shown), Some(angle)) if wrapped(value - shown, TAU) > ANGLE_ERROR => ruler.geometry.turned_to(angle + value - shown),
            _ => ruler.geometry,
        };
        self.rulers.preview = Some(ruler);
        if commit { self.commit_ruler_preview(false)?; }
        self.refresh_tools();
        self.layer_interaction.changed = true;
        Ok(())
    }
    pub(super) fn commit_ruler_preview(&mut self, creates: bool) -> Result<bool, String> {
        let Some(preview) = self.rulers.preview.take() else { return Ok(false) };
        self.edit_rulers(|rulers| match rulers.iter_mut().find(|r| r.id == preview.id) {
            Some(ruler) => ruler.geometry = preview.geometry,
            None if creates => rulers.push(preview),
            None => {}
        })?;
        Ok(true)
    }
    pub(super) fn cancel_ruler_preview(&mut self) -> bool {
        let canceled = self.rulers.preview.take().is_some();
        if canceled {
            self.refresh_tools();
            self.layer_interaction.changed = true;
        }
        canceled
    }
    pub(super) fn undo_ruler_preview(&mut self) -> bool {
        if self.rulers.preview.is_none() { return false; }
        if let Some(surface) = self.controls.active_setting.as_ref().map(|edit| edit.surface) { self.invalidate_controls(surface.bit()); }
        self.cancel_ruler_preview();
        true
    }
    pub(super) fn drop_missing_ruler(&mut self) {
        if self.rulers.drag.is_some() { return; }
        let missing = |id: PortableId| !self.engine.document().rulers().any(|r| r.id == id);
        let (preview, selected) = (self.rulers.preview.is_some_and(|r| missing(r.id)), self.rulers.selected.is_some_and(missing));
        if preview { self.undo_ruler_preview(); }
        if selected { self.rulers.selected = None; }
        if preview || selected { self.refresh_tools(); }
    }
    pub(super) fn ruler_options(&self) -> Vec<ToolOption> {
        let saved = matches!(self.layer_interaction.tool, LayerCanvasTool::Ruler { .. }).then(|| self.saved_guides()).flatten();
        saved.into_iter().chain(self.symmetry_modes()).collect()
    }
    pub(super) fn saved_guides(&self) -> Option<ToolOption> {
        let selected = self.selected_ruler().map(|r| r.id);
        let mut counts = std::collections::HashMap::new();
        let items: Vec<_> = self.engine.document().rulers().map(|ruler| {
            let variant = ToolVariant::Ruler { kind: ruler.geometry.kind() };
            let count = counts.entry(variant).and_modify(|n| *n += 1).or_insert(1);
            let name = variant.label(self.localization());
            ToolSetItem {
                enabled: true, disabled_reason: None, tooltip: None, icon: variant.icon(),
                label: if *count == 1 { name.into() } else { format!("{name} {count}").into() },
                action: UiAction::Ruler { action: RulerAction::Select { guide: ruler.id } },
                tap_action: None, selected: selected == Some(ruler.id), preview: None, changed: false,
            }
        }).collect();
        (items.len() > usize::from(selected.is_some())).then(|| ToolOption::Choice {
            id: "ruler-guide", label: self.localization().text(MessageId::TOOL_CONTROL_RULER_GUIDE), segmented: false, labeled: false,
            columns: None, beside: None, before: None, heading: None, reset: None, items,
        })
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
    pub(super) fn ruler_pen(&mut self, event: PenEvent, p: Point) -> Result<(), String> {
        self.ruler_contact(event, p, false).map(|_| ())
    }
    pub(super) fn operation_ruler_pen(
        &mut self,
        event: PenEvent,
        p: Point,
    ) -> Result<bool, String> {
        if event.phase != PenPhase::Down && self.rulers.drag.is_none() {
            return Ok(false);
        }
        self.ruler_contact(event, p, true)
    }
    pub(super) fn guide_hits(&self) -> Option<GuideHits> {
        (self.guide_bar_tool() && self.rulers.visible).then(|| GuideHits {
            guides: self.engine.document().rulers().map(|r| r.geometry).collect(),
            grip: self.guide_grip(self.layer_interaction.tool == LayerCanvasTool::Move),
        }).filter(|hits| !hits.guides.is_empty())
    }
    fn guide_grip(&self, handles_only: bool) -> GuideGrip { GuideGrip { reach: self.ruler_reach(), bounds: self.page_bounds(), handles_only } }
    fn rulers_at(&self, p: Point, handles_only: bool) -> Vec<(Ruler, Grab)> {
        if !self.rulers.visible { return Vec::new(); }
        let grip = self.guide_grip(handles_only);
        let mut found: Vec<_> = self.engine.document().rulers().rev().filter_map(|r| {
            grip.grab(r.geometry, p).map(|(at, part)| (at, r, part))
        }).collect();
        found.sort_by(|a, b| (a.2 == Grab::Body).cmp(&(b.2 == Grab::Body)).then(apart(a.0, p).total_cmp(&apart(b.0, p))));
        if let Some(&(nearest, _, part)) = found.first()
            && let Some(place) = found.iter().position(|(at, r, other)| Some(r.id) == self.rulers.selected && apart(*at, nearest) <= OVERLAP * grip.reach && (*other == Grab::Body) == (part == Grab::Body)) {
            found[..=place].rotate_right(1);
        }
        found.into_iter().map(|(_, r, part)| (r, part)).collect()
    }
    fn ruler_contact(
        &mut self,
        event: PenEvent,
        p: Point,
        existing_only: bool,
    ) -> Result<bool, String> {
        match event.phase {
            PenPhase::Down => {
                self.rulers.drag = None;
                let hits = self.rulers_at(p, existing_only);
                if hits.is_empty() {
                    if existing_only {
                        if self.rulers.selected.take().is_some() {
                            self.refresh_tools();
                            self.layer_interaction.changed = true;
                        }
                        return Ok(false);
                    }
                    if self.rulers.kind == RulerKind::Symmetry
                        && self.engine.document().rulers().any(|r| r.geometry.kind() == RulerKind::Symmetry) {
                        return Ok(true);
                    }
                }
                self.layer_interaction.path = vec![p];
                let (original, part, existing) = match hits.first() {
                    Some(&(ruler, part)) => (ruler, part, true),
                    None => {
                        let start = if self.rulers.kind == RulerKind::Symmetry {
                            caught_center(RulerGeometry::Radial { center: p }, None, p, self.ruler_unit(), self.page_size())
                        } else { p };
                        (Ruler::new(PortableId::random(), RulerGeometry::from_drag(self.rulers.kind, start, start)), Grab::End, false)
                    }
                };
                let stacked: Vec<_> = self.engine.document().rulers().filter(|r| hits.iter().any(|(hit, _)| hit.id == r.id)).collect();
                let tapped = stacked.iter().position(|r| self.rulers.selected == Some(r.id)).map_or(original, |place| stacked[(place + 1) % stacked.len()]);
                self.select_ruler(original);
                self.rulers.preview = Some(original);
                self.rulers.drag = Some(Drag { original, existing, part, press: p, current: p, moved: !existing, tapped });
            }
            PenPhase::Move | PenPhase::Up => {
                let slop = self.interaction.touch_policy.slop / self.state.camera.zoom;
                if let Some(drag) = &mut self.rulers.drag {
                    drag.current = p;
                    drag.moved |= (p.x - drag.press.x).hypot(p.y - drag.press.y) > slop;
                }
                self.update_ruler_preview();
                if event.phase == PenPhase::Up {
                    if let Some(drag) = self.rulers.drag.take() {
                        if !drag.moved {
                            self.rulers.preview = None;
                            self.select_ruler(drag.tapped);
                        } else if self.rulers.preview.is_some_and(|r| r.geometry.validate().is_ok()) {
                            self.commit_ruler_preview(!drag.existing)?;
                        } else {
                            self.rulers.preview = None;
                            if !drag.existing { self.rulers.selected = None; }
                        }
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
    fn ruler_unit(&self) -> f32 { self.ruler_reach() / HIT_DISTANCE }
    pub(super) fn update_ruler_preview(&mut self) -> bool {
        let (exact, unit, page) = (self.interaction.modifiers.shift, self.ruler_unit(), self.page_size());
        let Some(drag) = &mut self.rulers.drag else {
            return false;
        };
        if drag.moved { self.rulers.preview = Some(Ruler { geometry: drag.geometry(exact, unit, page), ..drag.original }); }
        true
    }
    pub(super) fn cancel_ruler_gesture(&mut self) {
        let Some(drag) = self.rulers.drag.take() else { return };
        self.rulers.preview = None;
        if !drag.existing { self.rulers.selected = None; }
    }
    pub(super) fn append_ruler_overlay(&self, segments: &mut Vec<CursorSegment>) {
        if !self.rulers.visible {
            return;
        }
        let map = self.document_to_logical();
        let bounds = self.page_bounds();
        let mut line = |from, to, color: [u8; 3]| segments.push(CursorSegment::guide(from, to, color, 1., 1.));
        let editing = self.guide_bar_tool();
        let preview = self.rulers.preview;
        let rulers: Vec<_> = self.engine.document().rulers().filter(|r| preview.is_none_or(|p| p.id != r.id)).chain(preview).collect();
        for ruler in &rulers {
            let color = if self.guide_works(ruler) { GUIDE_BLUE } else { GUIDE_GRAY };
            for [from, to] in guide_lines(ruler.geometry, bounds, center_gap(self.ruler_unit())) {
                line(map(from), map(to), color);
            }
            if let RulerGeometry::Radial { center } = ruler.geometry && !editing {
                let [x, y] = map(center);
                line([x - RADIAL_MARK, y], [x + RADIAL_MARK, y], color);
                line([x, y - RADIAL_MARK], [x, y + RADIAL_MARK], color);
            }
        }
        if let Some([from, to]) = self.engine.active_ruler_constraint().and_then(|snap| snap.clipped(bounds)) {
            line(map(from), map(to), GUIDE_BLUE);
        }
        for ruler in rulers.iter().filter(|_| editing) {
            let selected = self.rulers.selected == Some(ruler.id);
            let (a, b) = ruler.geometry.handles();
            for (at, center) in [(Some(a), ruler.geometry.center().is_some()), (b, false)] {
                let Some(at) = at.map(&map) else { continue };
                if selected { append_handle_marker(segments, at, center); }
                else { segments.push(CursorSegment { from: at.map(|v| v - 2.), to: at.map(|v| v + 2.), distance: 0., marker: 2., scale: 1. }); }
            }
        }
    }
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
    let angle = geometry.angle()?;
    let shown = wrapped(angle, angle_range(geometry));
    Some(if shown < ANGLE_ERROR && angle.abs() > FRAC_PI_2 { PI } else { shown })
}

fn wrapped(angle: f32, range: f32) -> f32 {
    let angle = angle.rem_euclid(range);
    if range - angle < ANGLE_ERROR { 0. } else { angle }
}
