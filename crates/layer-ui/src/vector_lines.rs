use super::*;
use super::{figures::drawn_paths, vector_moves::OpenLine};
use layer_core::{Point, Symmetry, SymmetryCopy, authored::vector::{Cap, Eraser, ItemId, Join, Paint, PaintEntry, PathGeometry, PathItem, Record, Stroke, Style, VectorObject, remap_ink_to_geometry}};
use layer_engine::{SampleFlags, SnappedCandidate, SnappedShapeKind, SnappedShapeSet, VectorSample, VectorStroke};
use std::{collections::BTreeSet, sync::Arc};

const LINE_TOLERANCE: f64 = 0.5;
const SNAP_HOLD_NS: u64 = 500_000_000;
const SNAP_STILL_RADIUS_PX: f32 = 8.0;
const SNAP_MIN_LENGTH_PX: f32 = 24.0;

struct Line {
    layer: OccurrenceHandle,
    stroke: VectorStroke,
    paint: Paint,
    shown: Vec<VectorSample>,
    shown_paint: u64,
    continues: Option<OpenLine>,
    symmetry: Option<Symmetry>,
    surface_length: f32,
    last_surface: [f32; 2],
    still_anchor: [f32; 2],
    still_event_ns: Option<u64>,
    still_frame_ns: Option<u64>,
    snapped: Option<(SnappedShapeSet, Stroke, Option<Arc<PathGeometry>>)>,
    snapped_shown: bool,
}
impl Line {
    fn allows_shape_snap(&self) -> bool {
        self.snapped.is_none()
            && self.continues.is_none()
            && !self.stroke.ruler().is_some_and(|r| r.is_perspective() || r.is_curved())
            && self.surface_length >= SNAP_MIN_LENGTH_PX
    }
    fn restart_hold(&mut self, time_ns: Option<u64>) { (self.still_anchor, self.still_event_ns, self.still_frame_ns) = (self.last_surface, time_ns, None); }
}

pub(super) struct RecentSnap {
    pub(super) layer: OccurrenceHandle,
    pub(super) items: BTreeSet<ItemId>,
    pub(super) revision: u64,
    pub(super) set: SnappedShapeSet,
    stroke: Stroke,
    source: Option<Arc<PathGeometry>>,
    symmetry: Option<Symmetry>,
}

type EraseTail = (f64, Vec<([f64; 2], f64)>);

pub(super) struct Erasing { symmetry: Option<Symmetry>, ruler: Option<layer_core::RulerConstraint>, layer: OccurrenceHandle, original: VectorObject, pub(super) current: VectorObject, shown: VectorObject, last: [f64; 2], pending: Vec<[f64; 2]>, radius: f64, tail: Option<EraseTail>, mode: layer_core::authored::vector::EraseMode }

#[derive(Default)]
pub(super) struct VectorLines {
    line: Option<Line>,
    pub(super) erasing: Option<Erasing>,
    revision: u64,
    pen: Option<u32>,
    restore: Option<(u32, u32)>,
    on_vector: bool,
    pub(super) other_brushes_expanded: bool,
    pub(super) recent_snap: Option<RecentSnap>,
}
impl VectorLines {
    pub fn active(&self) -> bool { self.line.is_some() }
    pub fn erasing(&self) -> bool { self.erasing.is_some() }
    pub fn erase_waiting(&self) -> bool {
        self.erasing.as_ref().is_some_and(|erasing| !erasing.pending.is_empty() || erasing.tail.as_ref().is_some_and(|(_, tail)| !tail.is_empty()))
    }
    pub fn active_ruler(&self) -> Option<layer_core::RulerConstraint> {
        self.line.as_ref().and_then(|line| line.stroke.ruler()).or_else(|| self.erasing.as_ref().and_then(|erasing| erasing.ruler))
    }
    #[cfg(test)]
    pub(super) fn active_samples_for_test(&self) -> Vec<VectorSample> {
        self.line.as_ref().map(|l| l.stroke.samples()).unwrap_or_default()
    }
    #[cfg(test)]
    pub(super) fn erasing_tail_is_none_for_test(&self) -> bool {
        self.erasing.as_ref().is_some_and(|e| e.tail.is_none())
    }
}

fn apply_vector_ink(stroke: &mut Stroke, geometry: &PathGeometry, live: &VectorStroke, preview: bool) -> Result<(), &'static str> {
    let Some(stops) = live.ink_stops(geometry, preview) else { return Ok(()) };
    let segs = geometry.segment_count();
    if segs > 0 { return stroke.set_ink(stops, segs); }
    if let (Some(last), Paint::Color { color, .. }) = (stops.last(), &mut stroke.paint) {
        let rgba = [last.rgba[0], last.rgba[1], last.rgba[2], (f64::from(last.rgba[3]) * f64::from(last.flow)) as f32];
        *color = layer_core::color::RgbColor::from_linear(color.space, rgba).map_err(|_| "Ink color exceeds supported color range")?;
    }
    Ok(())
}

fn path(id: ItemId, paint: &Paint, line: (PathGeometry, Option<layer_core::authored::vector::WidthProfile>, f64), live: &VectorStroke, preview: bool) -> Result<PathItem, &'static str> {
    let (geometry, profile, width) = line;
    let mut stroke = Stroke::new(paint.clone(), width);
    stroke.cap = Cap::Round;
    stroke.join = Join::Round;
    stroke.profile = profile.map(Arc::new);
    apply_vector_ink(&mut stroke, &geometry, live, preview)?;
    Ok(PathItem::new(id, Arc::new(geometry), Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)]))))
}

fn snapped_path(id: ItemId, base: &Stroke, source: Option<&PathGeometry>, candidate: &SnappedCandidate) -> Result<PathItem, &'static str> {
    let mut stroke = base.clone();
    if let (Some(src), Some(ip)) = (source, stroke.ink_profile.as_deref()) {
        stroke.set_ink(remap_ink_to_geometry(src, &candidate.geometry, ip), candidate.geometry.segment_count())?;
    }
    let mut item = PathItem::new(id, Arc::new(candidate.geometry.clone()), Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])));
    item.shape = candidate.shape.map(Arc::new);
    Ok(item)
}

pub(super) fn snapped_kind_label(kind: SnappedShapeKind, l: &Localizer) -> Arc<str> {
    l.text(match kind {
        SnappedShapeKind::Line => MessageId::TOOL_FIGURES_LINE,
        SnappedShapeKind::Arc => MessageId::TOOL_FIGURES_ARC,
        SnappedShapeKind::Ellipse => MessageId::TOOL_FIGURES_ELLIPSE,
        SnappedShapeKind::Circle => MessageId::TOOL_FIGURES_CIRCLE,
        SnappedShapeKind::Rectangle => MessageId::TOOL_FIGURES_RECTANGLE,
        SnappedShapeKind::Square => MessageId::TOOL_FIGURES_SQUARE,
        SnappedShapeKind::Triangle => MessageId::TOOL_FIGURES_TRIANGLE,
        SnappedShapeKind::Polygon(_) => MessageId::TOOL_FIGURES_POLYGON,
        SnappedShapeKind::Polyline => MessageId::TOOL_FIGURES_POLYLINE,
    })
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn vector_contact(&self) -> bool {
        self.vector_lines.active() || self.vector_lines.erasing() || self.vector_moves.gesturing() || self.balloons.dragging() || self.vector_points.gesturing() || self.vector_correct.gesturing() || self.vector_paths.placing() || self.vector_taps.provisional_anchor.is_some()
    }
    pub(super) fn editing_vector_layer(&self) -> Option<OccurrenceHandle> {
        self.engine.document().working_vector_layer().filter(|_| self.selection_masks.target().is_none())
    }
    fn draws_paths(&self, id: u32) -> bool {
        self.tools.tool_of(id) == Some(Tool::Eraser)
            || self.prepared_brush_in_for(id, layer_core::color::RgbSpace::Srgb, false).is_ok_and(|brush| brush.draws_vector_lines())
    }
    pub(super) fn vector_pen(&self) -> Option<u32> {
        self.vector_lines.pen.into_iter().chain(tools::group_presets(ToolGroup::Pen)).chain(tools::brush_ids())
            .find(|id| self.tools.tool_of(*id).is_some_and(|tool| tool != Tool::Eraser) && self.draws_paths(*id))
    }
    pub(super) fn vector_figure_pen(&self) -> Option<u32> {
        self.editing_vector_layer()?;
        self.vector_pen()
    }
    pub(super) fn vector_figure_width(&self) -> f32 {
        self.vector_figure_pen()
            .and_then(|id| self.prepared_brush_in_for(id, self.engine.document().composition().color.space, false).ok())
            .map_or(self.state.brush.diameter, |brush| brush.diameter)
    }
    pub(super) fn set_vector_figure_width(&mut self, value: f32) -> crate::session_gate::GateResult<bool> {
        if !matches!(self.layer_interaction.tool, LayerCanvasTool::Figure { .. }) { return Ok(false); }
        let Some(pen) = self.vector_figure_pen() else { return Ok(false); };
        NumericControl::outline_width()
            .validate(value, MessageId::RESOURCES_PATH_WIDTH)
            .map_err(|reason| reason.message(&self.state.localization))?;
        self.try_mutate_session(|m| m.tools.set_override(pen, "size", value, m.localization))?;
        if self.state.brush.preset == pen {
            self.state.brush.diameter = value;
            self.apply_brush()?;
        } else {
            self.refresh_tools();
        }
        Ok(true)
    }
    pub(super) fn path_brush_refusal(&self, action: &UiAction) -> Option<Arc<str>> {
        self.painter_vector_layer()?;
        let any_draws_paths = |set| self.state.library_faces.resolved.brushes_of(set).iter().any(|&id| self.draws_paths(id));
        let usable = match *action {
            UiAction::SelectBrush { id } => self.draws_paths(id),
            UiAction::SelectToolGroup { group } | UiAction::SelectBrushSet { group } => any_draws_paths(crate::brush_library::SetKey::Builtin(group)),
            UiAction::SelectLibrarySet { set } => any_draws_paths(set),
            _ => true,
        };
        if usable { return None; }
        let l = self.localization();
        let blocker = match *action {
            UiAction::SelectBrush { id } => {
                let prepared = self.prepared_tools_for(id);
                prepared.path_blocker(id).and_then(|setting| {
                    crate::tool_settings::controls(self.tools.base_id(id), &prepared.brush(id).ok()?, l).into_iter().find(|control| control.id == setting).map(|control| control.label)
                })
            }
            _ => None,
        };
        Some(match blocker {
            Some(setting) => {
                let mut args = FluentArgs::new(); args.set("setting", setting.as_ref());
                l.format(MessageId::OBJECTS_VECTOR_UNAVAILABLE_SETTING, &args).into()
            }
            None => l.text(MessageId::OBJECTS_VECTOR_UNAVAILABLE),
        })
    }
    pub(super) fn mark_path_brushes(&self, mut view: ToolSetView) -> ToolSetView {
        for item in view.groups.iter_mut().chain(&mut view.subtools) {
            if let Some(reason) = self.path_brush_refusal(&item.action) { item.disabled_reason = Some(reason); }
            if let Some(set) = item.set_key() {
                item.tap_action = self.brush_for_shown_tool(&[set]);
                if item.disabled_reason.is_none() { item.enabled = item.tap_action.is_some(); }
            }
        }
        view
    }
    pub(super) fn fold_path_brushes(&self, view: &mut ToolSetView) {
        if self.painter_vector_layer().is_none() { return; }
        let is_brush_choice = |action: &UiAction| matches!(
            action,
            UiAction::SelectBrush { .. }
                | UiAction::SelectToolGroup { .. }
                | UiAction::SelectBrushSet { .. }
                | UiAction::ChooseToolVariant { variant: ToolVariant::BrushPreset { .. } | ToolVariant::BrushGroup { .. }, .. }
        );
        if !view.subtools.iter().any(|item| is_brush_choice(&item.action)) { return; }
        let expanded = self.vector_lines.other_brushes_expanded;
        let hidden_groups = view.groups.iter().any(|item| item.disabled_reason.is_some());
        if !expanded && hidden_groups {
            view.groups.retain(|item| item.disabled_reason.is_none());
            view.drop_lone_group();
        } else if expanded && hidden_groups {
            let (mut usable_groups, other_groups): (Vec<_>, Vec<_>) =
                std::mem::take(&mut view.groups).into_iter().partition(|item| item.disabled_reason.is_none());
            usable_groups.extend(other_groups);
            view.groups = usable_groups;
        }
        let mut usable = Vec::new();
        let mut other = Vec::new();
        for item in std::mem::take(&mut view.subtools) {
            let keep_visible = item.disabled_reason.is_none()
                || (item.selected && item.brush_preset_id().is_some_and(|id| self.prepared_tools_for(id).path_blocker(id).is_some()));
            if keep_visible || !is_brush_choice(&item.action) {
                usable.push(item);
            } else {
                other.push(item);
            }
        }
        if !other.is_empty() || hidden_groups {
            usable.push(ToolSetItem {
                enabled: true,
                disabled_reason: None,
                tooltip: Some(self.localization().text(MessageId::TOOL_OTHER_BRUSHES_PAINT_ON_PAINT_LAYER)),
                label: self.localization().text(MessageId::TOOL_OTHER_BRUSHES),
                icon: if expanded { "chevron-down" } else { "go-next" },
                action: UiAction::ToggleOtherBrushes,
                tap_action: None,
                selected: false,
                preview: None,
                changed: false,
            });
            if expanded {
                usable.extend(other);
            }
        }
        view.subtools = usable;
    }
    pub(super) fn vector_eraser_modes(&self) -> Vec<ToolSetItem> {
        let erasing = self.state.brush.tool == Tool::Eraser || self.state.colors.transparent();
        if self.painter_vector_layer().is_none() || !erasing || self.layer_interaction.tool != LayerCanvasTool::Paint { return Vec::new(); }
        [CommandId::EraseTouchedPart, CommandId::EraseWholePaths, CommandId::EraseToIntersection].into_iter().map(|command| ToolSetItem {
            enabled: true, disabled_reason: None, tooltip: None, label: command.localized_label(self.localization()), icon: command.icon().unwrap_or("eraser"),
            action: UiAction::Invoke { command }, tap_action: None, selected: super::vector_eraser(command) == Some(self.state.settings.vector_eraser), preview: None, changed: false,
        }).collect()
    }
    pub(super) fn vector_path_tools(&self) -> Vec<ToolSetItem> {
        if self.editing_vector_layer().is_none() { return Vec::new(); }
        [(CommandId::Move, LayerCanvasTool::Move), (CommandId::EditPoints, LayerCanvasTool::EditPoints), (CommandId::CorrectLine, LayerCanvasTool::CorrectLine)]
            .into_iter().map(|(command, tool)| {
                let state = self.published_command(command);
                ToolSetItem { selected: self.layer_interaction.tool == tool, ..state.choice_item(state.label.clone()) }
            }).collect()
    }
    pub(super) fn applies_to_paths(&self, setting: &str) -> bool {
        if self.painter_vector_layer().is_none() || self.layer_interaction.tool != LayerCanvasTool::Paint { return true; }
        if tool_settings::needs_pixels(setting) { return false; }
        if self.state.brush.tool == Tool::Eraser || self.state.colors.transparent() {
            return setting == "size" && self.state.settings.vector_eraser != VectorEraser::ToIntersection;
        }
        !self.engine.configured_brush().draws_vector_lines() || !matches!(setting, "spacing" | "angle" | "rotation_jitter")
    }
    pub(super) fn remember_vector_pen(&mut self, id: u32) {
        if self.state.brush.tool != Tool::Eraser && self.engine.configured_brush().draws_vector_lines() { self.vector_lines.pen = Some(id); }
    }
    pub(super) fn forget_brush_restore(&mut self) {
        self.vector_lines.restore = None;
    }
    pub(super) fn follow_layer_brush(&mut self) -> bool {
        if self.finger.object.is_some() || self.finger.object_applying { return false; }
        let vector = self.editing_vector_layer().is_some();
        if std::mem::replace(&mut self.vector_lines.on_vector, vector) == vector { return false; }
        self.vector_lines.other_brushes_expanded = false;
        if self.layer_interaction.tool != LayerCanvasTool::Paint {
            self.forget_brush_restore();
            return false;
        }
        let current = self.state.brush.preset;
        if !vector {
            if let Some((brush, pen)) = self.vector_lines.restore.take() && pen == current { return self.select_brush(brush).is_ok(); }
        } else if self.state.brush.tool != Tool::Eraser && !self.engine.configured_brush().draws_vector_lines()
            && let Some(pen) = self.vector_pen() && self.select_brush(pen).is_ok() {
            self.vector_lines.restore = Some((current, pen));
            return true;
        }
        false
    }
    pub(super) fn vector_drawing_layer(&self) -> Option<OccurrenceHandle> {
        self.vector_drawing_layer_for(None)
    }
    pub(super) fn vector_drawing_layer_for(&self, down: Option<&layer_engine::ContactSettings>) -> Option<OccurrenceHandle> {
        let layer = self.editing_vector_layer()?;
        let (erasing, draws) = match down {
            Some(d) => (d.tool() == StrokeTool::Eraser, d.brush().draws_vector_lines()),
            None => (self.state.brush.tool == Tool::Eraser || self.state.colors.transparent(), self.engine.configured_brush().draws_vector_lines()),
        };
        (!erasing && draws).then_some(layer)
    }
    pub(super) fn vector_brush_accepts(&self, erasing: bool) -> bool {
        self.vector_drawing_layer().or_else(|| self.vector_erasing_layer(erasing)).is_some_and(|layer| !self.engine.document().is_locked(layer))
    }
    pub(super) fn erasing_event(&self, event: &PenEvent) -> bool {
        event.tool == layer_engine::ToolKind::Eraser || event.flags.contains(SampleFlags::INVERTED)
    }
    pub(super) fn vector_erasing_layer(&self, eraser_end: bool) -> Option<OccurrenceHandle> {
        let layer = self.editing_vector_layer()?;
        let erasing = eraser_end || self.state.brush.tool == Tool::Eraser || self.state.colors.transparent();
        (erasing && self.layer_interaction.tool == LayerCanvasTool::Paint).then_some(layer)
    }
    pub(super) fn vector_erasing_layer_for(&self, event: &PenEvent, down: Option<&layer_engine::ContactSettings>) -> Option<OccurrenceHandle> {
        let Some(down) = down else { return self.vector_erasing_layer(self.erasing_event(event)); };
        let layer = self.editing_vector_layer()?;
        (down.tool_for(event) == StrokeTool::Eraser && self.layer_interaction.tool == LayerCanvasTool::Paint).then_some(layer)
    }
    pub(super) fn vector_erase_pen(&mut self, event: PenEvent, down: Option<&layer_engine::ContactSettings>, eraser: VectorEraser, ink: Option<layer_core::StrokeInk>) -> Result<(), String> {
        if event.flags.contains(SampleFlags::PREDICTED) || event.flags.contains(SampleFlags::CORRECTION) { return Ok(()); }
        let raw = self.state.camera.input_transform().map(event.surface_position);
        match event.phase {
            PenPhase::Down => {
                self.cancel_vector_erase();
                let override_ruler = self.engine.take_ruler_override(event.sequence);
                let Some(layer) = self.vector_erasing_layer_for(&event, down) else { return Ok(()) };
                if self.engine.document().is_locked(layer) { return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string()); }
                let document = self.engine.document();
                let object = document.scene().vector_layer(layer).ok_or("The vector layer was removed")?.clone();
                let offset = document.scene().occurrence_offset64(layer);
                let ruler = override_ruler.or_else(|| self.choose_tool_ruler(raw, false));
                let p = ruler.map_or(raw, |r| r.project(raw));
                let local = [f64::from(p.x) - offset[0], f64::from(p.y) - offset[1]];
                let mode = eraser.mode();
                let radius = if eraser == VectorEraser::ToIntersection {
                    super::vector_moves::JOIN_TOLERANCE_PX * self.document_per_surface_pixel()
                } else {
                    f64::from(down.map_or_else(|| self.engine.configured_brush().diameter, |d| d.brush().diameter)).max(1.) * 0.5
                };
                let symmetry = self.symmetry_within(offset);
                self.vector_lines.erasing = Some(Erasing { symmetry, ruler, layer, original: object.clone(), current: object.clone(), shown: object, last: local, pending: vec![local], radius, tail: None, mode });
                Ok(())
            }
            PenPhase::Move => { self.queue_vector_erase(raw, ink); Ok(()) }
            PenPhase::Up => {
                self.queue_vector_erase(raw, ink);
                self.erase_queued_samples();
                self.finish_vector_erase()
            }
            PenPhase::Cancel => { self.cancel_vector_erase(); Ok(()) }
            PenPhase::Hover => Ok(()),
        }
    }
    fn queue_vector_erase(&mut self, raw: Point, ink: Option<layer_core::StrokeInk>) {
        let unit = self.ruler_unit().max(1e-6);
        let scale = 1. / unit;
        let tol = layer_core::CURVE_FILL_TOLERANCE_PX * f64::from(unit);
        let Some(erasing) = &mut self.vector_lines.erasing else { return };
        if erasing.mode != layer_core::authored::vector::EraseMode::ToIntersection
            && let Some(diameter) = ink.map(|v| v.diameter).filter(|d| d.is_finite())
        {
            let next = f64::from(diameter).max(1.) * 0.5;
            if let Some((current, _)) = &mut erasing.tail {
                *current = next;
            } else if next != erasing.radius {
                erasing.tail = Some((next, Vec::new()));
            }
        }
        let offset = self.engine.document().scene().occurrence_offset64(erasing.layer);
        let mut push = |local: [f64; 2]| match &mut erasing.tail {
            Some((radius, tail)) => tail.push((local, *radius)),
            None => erasing.pending.push(local),
        };
        let p = if let Some(ruler) = erasing.ruler.as_mut() {
            ruler.resolve_at(raw, scale);
            if let Some(curve) = ruler.curve() && let Some((prev, next, on)) = ruler.follow(raw) {
                if let Some(from) = prev {
                    for (_, mid) in curve.between(from, next, tol) {
                        push([f64::from(mid.x) - offset[0], f64::from(mid.y) - offset[1]]);
                    }
                }
                on
            } else {
                ruler.project(raw)
            }
        } else {
            raw
        };
        push([f64::from(p.x) - offset[0], f64::from(p.y) - offset[1]]);
    }
    fn erase_queued_samples(&mut self) {
        let Some(erasing) = &mut self.vector_lines.erasing else { return };
        let inverse = erasing.current.inverse_transform();
        let scale = inverse.max_scale();
        let down_radius = erasing.radius;
        let prefix = std::mem::take(&mut erasing.pending).into_iter().map(move |local| (local, down_radius));
        let suffix = erasing.tail.as_mut().map(|(_, tail)| std::mem::take(tail)).into_iter().flatten();
        let erasers: Vec<Eraser> = prefix.chain(suffix).flat_map(|(local, radius)| {
            let from = std::mem::replace(&mut erasing.last, local);
            let radius = radius * scale;
            SymmetryCopy::all(erasing.symmetry).map(move |copy| {
                let place = |[x, y]: [f64; 2]| {
                    let p = copy.point(Point { x: x as f32, y: y as f32 });
                    inverse.map([p.x.into(), p.y.into()])
                };
                Eraser { from: place(from), to: place(local), radius }
            })
        }).collect();
        if erasers.is_empty() { return; }
        if let Some(erased) = self.vector_moves.index.borrow_mut().with(self.engine.document(), erasing.layer, |idx| erasing.current.erase_along(idx, &erasers, erasing.mode)) { erasing.current = erased; }
    }
    pub(super) fn sync_vector_erase(&mut self) -> Result<(), String> {
        self.erase_queued_samples();
        let Some(erasing) = self.vector_lines.erasing.as_mut().filter(|erasing| !erasing.shown.same_root(&erasing.current)) else { return Ok(()) };
        erasing.shown = erasing.current.clone();
        let edit = self.engine.document().vector_object_edit(erasing.layer, erasing.current.clone()).map_err(|e| e.to_string())?;
        self.engine.preview_edit(edit).map_err(|e| e.to_string())
    }
    fn finish_vector_erase(&mut self) -> Result<(), String> {
        let Some(erasing) = self.vector_lines.erasing.take() else { return Ok(()) };
        if erasing.current.same_root(&erasing.original) { return Ok(()); }
        if !erasing.shown.same_root(&erasing.original) {
            let restore = self.engine.document().vector_object_edit(erasing.layer, erasing.original).map_err(|e| e.to_string())?;
            self.engine.preview_edit(restore).map_err(|e| e.to_string())?;
        }
        let edit = self.engine.document().vector_object_edit(erasing.layer, erasing.current).map_err(|e| e.to_string())?;
        self.layer_edit(edit)
    }
    pub(super) fn cancel_vector_erase(&mut self) {
        let Some(erasing) = self.vector_lines.erasing.take() else { return };
        if erasing.shown.same_root(&erasing.original) { return; }
        if let Ok(edit) = self.engine.document().vector_object_edit(erasing.layer, erasing.original) { let _ = self.engine.preview_edit(edit); }
        self.layer_interaction.changed = true;
    }
    pub(super) fn vector_line_pen(&mut self, event: PenEvent, down: Option<&layer_engine::ContactSettings>, ink: Option<layer_core::StrokeInk>) -> Result<(), String> {
        if event.flags.contains(SampleFlags::PREDICTED) {
            if event.phase == PenPhase::Move && self.vector_lines.line.as_ref().is_some_and(|l| l.snapped.is_none()) {
                self.push_vector_sample(event, None);
            }
            return Ok(());
        }
        match event.phase {
            PenPhase::Down => {
                self.cancel_vector_line();
                self.vector_lines.recent_snap = None;
                let Some(layer) = self.vector_drawing_layer_for(down) else { self.engine.take_ruler_override(event.sequence); return Ok(()) };
                if self.engine.document().is_locked(layer) { self.engine.take_ruler_override(event.sequence); return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string()); }
                let brush = down.map_or_else(|| self.engine.configured_brush(), |d| d.brush());
                let space = self.engine.document().composition().color.space;
                let [r, g, b, a] = brush.color_rgba_linear;
                let color = layer_core::color::RgbColor::from_linear(space, [r, g, b, (a * brush.opacity).clamp(0., 1.)]).map_err(|e| e.to_string())?;
                let offset = self.engine.document().scene().occurrence_offset64(layer);
                let p = self.state.camera.input_transform().map(event.surface_position);
                let local = [f64::from(p.x) - offset[0], f64::from(p.y) - offset[1]];
                let continues = self.selected_open_lines(layer, local, super::vector_moves::JOIN_TOLERANCE_PX * self.document_per_surface_pixel()).next();
                let tol = LINE_TOLERANCE * self.document_per_surface_pixel();
                let stroke = match down {
                    Some(down) => self.engine.begin_vector_stroke_with(self.vector_lines.revision + 1, event, offset, tol, down),
                    None => self.engine.begin_vector_stroke(self.vector_lines.revision + 1, event, offset, tol),
                };
                let surface = [event.surface_position.x, event.surface_position.y];
                self.vector_lines.line = Some(Line {
                    layer,
                    stroke,
                    paint: Paint::color(color),
                    shown: Vec::new(),
                    shown_paint: 0,
                    continues,
                    symmetry: self.symmetry_within(offset),
                    surface_length: 0.,
                    last_surface: surface,
                    still_anchor: surface,
                    still_event_ns: Some(event.timestamp_ns),
                    still_frame_ns: None,
                    snapped: None,
                    snapped_shown: false,
                });
            }
            PenPhase::Move => {
                let surface = [event.surface_position.x, event.surface_position.y];
                let mut should_snap = false;
                let held_control = self.vector_line_control_held();
                if let Some(line) = &mut self.vector_lines.line {
                    if line.snapped.is_some() {
                        return Ok(());
                    }
                    let step = (surface[0] - line.last_surface[0]).hypot(surface[1] - line.last_surface[1]);
                    line.surface_length += step;
                    line.last_surface = surface;
                    let drift = (surface[0] - line.still_anchor[0]).hypot(surface[1] - line.still_anchor[1]);
                    if held_control {
                        line.restart_hold(None);
                    } else if drift > SNAP_STILL_RADIUS_PX {
                        line.restart_hold(Some(event.timestamp_ns));
                    } else if line.allows_shape_snap()
                        && event.timestamp_ns.saturating_sub(*line.still_event_ns.get_or_insert(event.timestamp_ns)) >= SNAP_HOLD_NS
                    {
                        should_snap = true;
                    }
                }
                self.push_vector_sample(event, ink);
                if should_snap {
                    self.try_snap_active_line();
                }
            }
            PenPhase::Up => {
                if self.vector_lines.line.as_ref().is_some_and(|l| l.snapped.is_none()) {
                    self.push_vector_sample(event, ink);
                }
                self.finish_vector_line()?;
            }
            PenPhase::Cancel => self.cancel_vector_line(),
            PenPhase::Hover => {}
        }
        Ok(())
    }
    fn push_vector_sample(&mut self, event: PenEvent, ink: Option<layer_core::StrokeInk>) {
        let Some(line) = &mut self.vector_lines.line else { return };
        self.engine.push_vector_stroke_with(&mut line.stroke, event, ink);
    }
    fn try_snap_active_line(&mut self) -> bool {
        let Some(line) = &mut self.vector_lines.line else { return false };
        if !line.allows_shape_snap() {
            return false;
        }
        let samples = line.stroke.samples();
        let points: Vec<[f64; 2]> = samples.iter().map(|s| s.0).collect();
        let Some(set) = layer_engine::snap_stroke(&points) else { return false };
        let max_width = f64::from(line.stroke.max_diameter()).max(0.5);
        let width = if samples.is_empty() {
            max_width
        } else {
            (2. * samples.iter().map(|s| s.1).sum::<f64>() / samples.len() as f64).clamp(0.5, max_width)
        };
        let mut snap_stroke = Stroke::new(line.paint.clone(), width.max(0.5));
        (snap_stroke.cap, snap_stroke.join) = (Cap::Round, Join::Round);
        let source = if line.stroke.paint_revision() > 0 && let Some((src_geo, _, _)) = line.stroke.fitted().or_else(|| layer_engine::polyline(&samples)) {
            if apply_vector_ink(&mut snap_stroke, &src_geo, &line.stroke, false).is_err() { return false; }
            snap_stroke.ink_profile.is_some().then(|| Arc::new(src_geo))
        } else { None };
        let owner = line.layer;
        let Ok(paths) = snapped_path(ItemId(1), &snap_stroke, source.as_deref(), set.current()).and_then(|item| drawn_paths(&item, line.symmetry)) else { return false };
        let paths = match self.engine.document().scene().vector_layer(owner) {
            Some(object) => {
                let Ok(paths) = object.into_local_paths(paths) else { return false };
                paths
            }
            None => paths,
        };
        line.snapped = Some((set, snap_stroke, source));
        line.snapped_shown = true;
        self.vector_lines.revision += 1;
        let preview = layer_render::VectorPreview { owner, paths: paths.into(), revision: self.vector_lines.revision };
        self.engine.backend_mut().set_vector_preview(Some(preview));
        true
    }
    pub(super) fn restart_vector_line_hold(&mut self) { if let Some(l) = self.vector_lines.line.as_mut().filter(|l| l.snapped.is_none()) { l.restart_hold(None); } }
    fn vector_line_control_held(&self) -> bool {
        let Some(meta) = self.live_stroke.map(|s| s.meta).filter(|m| m.vector == Some(deferred_edits::VectorInk::Line)) else { return false };
        self.held_edits().into_iter().filter(|e| e.id.is_none_or(|id| !self.deferred_contact_ended(id))).map(|e| e.places)
            .chain(self.open_queued_downs().into_iter().map(|(_, _, p)| p))
            .any(|places| meta.accepts_place(places))
    }
    pub(super) fn snap_held_vector_line(&mut self, held_until_ns: u64) {
        if self.live_stroke.is_some_and(|s| s.meta.vector == Some(deferred_edits::VectorInk::Line) && self.has_queued_pen_end(s.key.0)) { return; }
        let held_control = self.vector_line_control_held();
        let should_snap = self.vector_lines.line.as_mut().is_some_and(|line| {
            if held_control { if line.snapped.is_none() { line.restart_hold(None); } return false; }
            if !line.allows_shape_snap() {
                return false;
            }
            let since = *line.still_frame_ns.get_or_insert(held_until_ns);
            held_until_ns.saturating_sub(since) >= SNAP_HOLD_NS
        });
        if should_snap { self.try_snap_active_line(); }
    }
    pub(super) fn sync_vector_line_preview(&mut self, now_ns: u64, presentation_ns: u64) {
        let Some(line) = &mut self.vector_lines.line else { return };
        if line.snapped.is_some() {
            return;
        }
        let samples = line.stroke.preview(Some(now_ns), Some(presentation_ns));
        let paint_rev = line.stroke.paint_revision();
        if samples == line.shown && paint_rev == line.shown_paint { return; }
        let Some(preview) = layer_engine::polyline(&samples) else { return };
        let Ok(paths) = path(ItemId(1), &line.paint, preview, &line.stroke, true).and_then(|item| drawn_paths(&item, line.symmetry)) else { return };
        let owner = line.layer;
        let paths = match self.engine.document().scene().vector_layer(owner) {
            Some(object) => {
                let Ok(paths) = object.into_local_paths(paths) else { return };
                paths
            }
            None => paths,
        };
        line.shown = samples;
        line.shown_paint = paint_rev;
        self.vector_lines.revision += 1;
        let preview = layer_render::VectorPreview { owner, paths: paths.into(), revision: self.vector_lines.revision };
        self.engine.backend_mut().set_vector_preview(Some(preview));
    }
    pub(super) fn cancel_vector_stroke(&mut self) -> bool {
        let active = self.vector_lines.active() || self.vector_lines.erasing();
        self.cancel_vector_line();
        self.cancel_vector_erase();
        if active { self.clear_vector_live_stroke(); }
        active
    }
    pub(super) fn cancel_vector_line(&mut self) {
        if self.vector_lines.line.take().is_some() { self.engine.backend_mut().set_vector_preview(None); }
    }
    fn finish_vector_line(&mut self) -> Result<(), String> {
        let Some(line) = self.vector_lines.line.take() else { return Ok(()) };
        let result = (|| {
            let id = self.engine.document().scene().vector_layer(line.layer).ok_or("The vector layer was removed")?.allocate_id();
            if let Some((set, stroke, source)) = line.snapped {
                let item = snapped_path(id, &stroke, source.as_deref(), set.current()).map_err(str::to_string)?;
                let items = self.add_paths(line.layer, item, line.symmetry, None, false)?;
                self.vector_lines.recent_snap = (set.candidates.len() > 1).then(|| RecentSnap {
                    layer: line.layer,
                    items,
                    revision: self.engine.document().revision,
                    set,
                    stroke,
                    source,
                    symmetry: line.symmetry,
                });
                self.layer_interaction.changed = true;
                return Ok(());
            }
            let Some(fitted) = line.stroke.fitted() else { return Ok(()) };
            let item = path(id, &line.paint, fitted, &line.stroke, false).map_err(str::to_string)?;
            self.add_paths(line.layer, item, line.symmetry, line.continues, false)?;
            self.layer_interaction.changed = true;
            Ok(())
        })();
        self.engine.backend_mut().set_vector_preview(None);
        result
    }
    pub(super) fn active_recent_snap(&self) -> Option<&RecentSnap> {
        let snap = self.vector_lines.recent_snap.as_ref()?;
        let document = self.engine.document();
        if snap.revision != document.revision || self.editing_vector_layer() != Some(snap.layer) || document.is_locked(snap.layer) || snap.set.candidates.len() <= 1 {
            return None;
        }
        let object = document.scene().vector_layer(snap.layer)?;
        snap.items.iter().all(|id| object.find(*id).is_some()).then_some(snap)
    }
    pub(super) fn recent_snap_bounds(&self) -> Option<[f32; 4]> {
        let snap = self.active_recent_snap()?;
        let document = self.engine.document();
        let object = document.scene().vector_layer(snap.layer)?;
        let (_, path) = object.paths().find(|(_, p)| Some(&p.id) == snap.items.first())?;
        let [ox, oy] = document.scene().occurrence_offset64(snap.layer);
        let [x0, y0, x1, y1] = object.transform().map_bounds(path.bounds());
        Some([(x0 + ox) as f32, (y0 + oy) as f32, (x1 + ox) as f32, (y1 + oy) as f32])
    }
    pub(super) fn clear_recent_snap(&mut self) -> bool {
        let had = self.active_recent_snap().is_some();
        self.vector_lines.recent_snap = None;
        had
    }
    pub(super) fn choose_snapped_shape(&mut self, index: usize) -> Result<(), String> {
        let (layer, items, shapes) = {
            let Some(snap) = self.active_recent_snap() else {
                return Ok(());
            };
            let Some(candidate) = snap.set.candidates.get(index).cloned() else {
                return Ok(());
            };
            if snap.set.chosen == index {
                return Ok(());
            }
            let item = snapped_path(snap.items.first().copied().ok_or("The shape was removed")?, &snap.stroke, snap.source.as_deref(), &candidate).map_err(str::to_string)?;
            (snap.layer, snap.items.clone(), drawn_paths(&item, snap.symmetry)?)
        };
        let document = self.engine.document();
        let object = document.scene().vector_layer(layer).ok_or("The vector layer was removed")?;
        let shapes = object.into_local_paths(shapes)?;
        let drawn = shapes.iter().map(|shape| shape.id).collect();
        let mut shapes = Some(shapes.into_iter().map(Record::Path).collect::<Vec<_>>());
        let changes = object.selected_paths(&items).into_iter().map(|(position, _)| (position, shapes.take().unwrap_or_default())).collect();
        let edit = document.vector_object_edit(layer, object.splice(changes)).map_err(|e| e.to_string())?;
        self.layer_edit(edit)?;
        if let Some(snap) = self.vector_lines.recent_snap.as_mut() {
            snap.set.chosen = index;
            snap.items = drawn;
            snap.revision = self.engine.document().revision;
        }
        self.layer_interaction.changed = true;
        Ok(())
    }
    pub(super) fn correct_vector_line(&mut self, event: PenEvent) -> bool {
        let Some(line) = self.vector_lines.line.as_mut().filter(|line| line.snapped.is_none() && line.stroke.corrects(&event)) else { return false };
        self.engine.push_vector_stroke(&mut line.stroke, event);
        true
    }
}
