use super::*;
use layer_core::{
    Point,
    authored::{Affine64, vector::{ItemId, PathItem, Position, Record, VectorObject}},
};
use layer_engine::correct_line::{
    ArcWeights, GrabbedTip, RedrawEnd, SubpathCurve, apply_pinch, apply_redraw, apply_smooth, apply_width_weights,
    redraw_span, smoothstep_falloff,
};
use layer_render::CursorSegment;
use serde::{Deserialize, Serialize};
use std::{collections::{BTreeMap, BTreeSet}, sync::Arc};

pub(super) const CORRECT_MODE: &str = "correct-mode";
pub(super) const DEFAULT_CORRECT_SIZE: f32 = 100.0;
const MIN_CORRECT_SIZE: f64 = 1.0;
const MAX_CORRECT_SIZE: f64 = 2000.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CorrectLineMode {
    #[default]
    Thicken,
    Thin,
    Smooth,
    Pinch,
    Redraw,
}

impl CorrectLineMode {
    pub const ALL: [Self; 5] = [Self::Thicken, Self::Thin, Self::Smooth, Self::Pinch, Self::Redraw];

    pub const fn label_id(self) -> MessageId {
        match self {
            Self::Thicken => MessageId::TOOL_CORRECT_THICKEN,
            Self::Thin => MessageId::TOOL_CORRECT_THIN,
            Self::Smooth => MessageId::TOOL_CORRECT_SMOOTH,
            Self::Pinch => MessageId::TOOL_CORRECT_PINCH,
            Self::Redraw => MessageId::TOOL_CORRECT_REDRAW,
        }
    }

    pub const fn icon(self) -> &'static str {
        match self {
            Self::Thicken => "correct-thicken",
            Self::Thin => "correct-thin",
            Self::Smooth => "correct-smooth",
            Self::Pinch => "correct-pinch",
            Self::Redraw => "correct-redraw",
        }
    }

    pub const fn uses_size(self) -> bool { !matches!(self, Self::Redraw) }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CorrectLineAction { SetMode { mode: CorrectLineMode } }

#[derive(Clone)]
struct HoverTarget { layer: OccurrenceHandle, cursor: [f64; 2], s: f64, curve: SubpathCurve }

#[derive(Clone, Copy, Debug)]
struct MarkedTip { layer: OccurrenceHandle, item: ItemId, subpath_index: usize, tip: GrabbedTip }

#[derive(Clone)]
struct CorrectGesture {
    layer: OccurrenceHandle,
    original: VectorObject,
    pos: Position,
    item: ItemId,
    plane: Affine64,
    stroke_half_w: f64,
    curve: SubpathCurve,
    weights: ArcWeights,
    last_s: f64,
    last_p: f64,
    grab_s: f64,
    grab_pt: [f64; 2],
    grabbed_tip: Option<GrabbedTip>,
    pinch_delta: [f64; 2],
    snapped_tip: Option<[f64; 2]>,
    trace: Vec<[f64; 2]>,
    trace_len: f64,
    redraw_end: Option<RedrawEnd>,
    down_tip: Option<GrabbedTip>,
    cursor: [f64; 2],
    dirty: bool,
    edited: Option<PathItem>,
}

#[derive(Clone)]
pub(super) struct VectorCorrect {
    pub(super) mode: CorrectLineMode,
    pub(super) size: f32,
    hover: Option<Box<HoverTarget>>,
    cursor: Option<[f64; 2]>,
    marked_tip: Option<MarkedTip>,
    gesture: Option<Box<CorrectGesture>>,
}

impl Default for VectorCorrect {
    fn default() -> Self {
        Self { mode: CorrectLineMode::Thicken, size: DEFAULT_CORRECT_SIZE, hover: None, cursor: None, marked_tip: None, gesture: None }
    }
}

impl VectorCorrect {
    pub(super) fn gesturing(&self) -> bool { self.gesture.is_some() }
    pub(super) fn waiting(&self) -> bool { self.gesture.as_ref().is_some_and(|g| g.dirty) }
}

struct PickedTarget {
    pos: Position,
    item: ItemId,
    plane: Affine64,
    stroke_half_w: f64,
    curve: SubpathCurve,
    s: f64,
}

fn path_plane_for(object: &VectorObject, id: ItemId) -> Option<Affine64> {
    if object.has_tree_or_text() { object.outer_placement(id) } else { Some(object.transform()) }
}

fn top_stroke_half_width(path: &PathItem, plane: Affine64) -> Option<f64> {
    let stroke = path.style.strokes().last()?;
    (stroke.width > 0.0).then(|| stroke.width * 0.5 * stroke.profile.as_deref().map_or(1.0, |p| p.max_factor().max(1.0)) * plane.max_scale().max(1e-6))
}

fn path_in_selection(object: &VectorObject, id: ItemId, selected: &BTreeSet<ItemId>) -> bool {
    if selected.contains(&id) { return true; }
    if !object.has_groups() { return false; }
    let mut cur = object.parent_of(id).flatten();
    while let Some(gid) = cur {
        if selected.contains(&gid) { return true; }
        cur = object.parent_of(gid).flatten();
    }
    false
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn correct_layer(&self) -> Option<OccurrenceHandle> {
        self.editing_vector_layer().filter(|_| self.layer_interaction.tool == LayerCanvasTool::CorrectLine)
    }

    pub(super) fn vector_correct_settings(&self) -> Vec<ToolSetting> {
        if !self.vector_correct.mode.uses_size() { return Vec::new(); }
        vec![ToolSetting {
            preview: false,
            id: "size",
            label: self.localization().text(MessageId::TOOL_SETTING_SIZE),
            label_id: MessageId::TOOL_SETTING_SIZE,
            group_id: "",
            group: Arc::from(""),
            numeric: NumericControl {
                min: MIN_CORRECT_SIZE,
                max: MAX_CORRECT_SIZE,
                soft_min: 4.0,
                soft_max: 500.0,
                default_value: Some(f64::from(DEFAULT_CORRECT_SIZE)),
                ..NumericControl::brush_size()
            },
            value: self.vector_correct.size,
            details: Default::default(),
        }]
    }

    pub(super) fn vector_correct_options(&self) -> Vec<ToolOption> {
        let l = self.localization();
        let items = CorrectLineMode::ALL.into_iter().map(|mode| ToolSetItem {
            enabled: true,
            disabled_reason: None,
            tooltip: None,
            label: l.text(mode.label_id()),
            icon: mode.icon(),
            selected: self.vector_correct.mode == mode,
            preview: None,
            changed: false,
            action: UiAction::CorrectLine { action: CorrectLineAction::SetMode { mode } },
            tap_action: None,
        }).collect();
        vec![ToolOption::Choice {
            id: CORRECT_MODE,
            label: l.text(MessageId::TOOL_CORRECT_MODE),
            segmented: true,
            labeled: false,
            columns: None,
            beside: None,
            before: self.vector_correct.mode.uses_size().then_some("size"),
            heading: None,
            reset: Some(ChoiceReset::Item(0)),
            items,
        }]
    }

    pub(super) fn set_correct_line_size(&mut self, value: f32) -> Result<bool, String> {
        if self.layer_interaction.tool != LayerCanvasTool::CorrectLine { return Ok(false); }
        if !self.vector_correct.mode.uses_size() { return Ok(true); }
        if !value.is_finite() { return Err("Invalid brush size".into()); }
        self.vector_correct.size = value.clamp(MIN_CORRECT_SIZE as f32, MAX_CORRECT_SIZE as f32);
        self.refresh_tools();
        self.layer_interaction.changed = true;
        Ok(true)
    }

    pub(super) fn correct_line_action(&mut self, action: CorrectLineAction) -> Result<UiChange, String> {
        match action {
            CorrectLineAction::SetMode { mode } => {
                if self.vector_correct.mode != mode {
                    self.cancel_vector_correct();
                    self.vector_correct.mode = mode;
                    self.vector_correct.hover = None;
                    self.vector_correct.marked_tip = None;
                    self.refresh_tools();
                    self.refresh_commands();
                    self.layer_interaction.changed = true;
                }
                Ok(self.changed(regions::BRUSH | regions::SETTINGS_BAR | regions::COMMANDS, true))
            }
        }
    }

    fn correct_local_point(&self, layer: OccurrenceHandle, p: Point) -> [f64; 2] {
        let [ox, oy] = self.engine.document().scene().occurrence_offset64(layer);
        [f64::from(p.x) - ox, f64::from(p.y) - oy]
    }

    fn pick_correct_target(&self, layer: OccurrenceHandle, object: &VectorObject, point: [f64; 2], reach: f64) -> Option<PickedTarget> {
        let selected = self.selected_vector_items().filter(|s| s.layer == layer && !s.items.is_empty()).map(|s| &s.items);
        let query = object.inverse_transform().map_bounds([point[0] - reach, point[1] - reach, point[0] + reach, point[1] + reach]);
        let candidates = self.vector_moves.index.borrow_mut().near(object, query);
        struct Hit<'a> { pos: Position, path: &'a PathItem, plane: Affine64, stroke_half_w: f64, hit: layer_core::authored::vector::SegmentHit, edge_d: f64 }
        let mut best: Option<Hit<'_>> = None;

        for pos in candidates {
            let Some(Record::Path(path)) = object.record(pos) else { continue };
            if !path.pickable() || path.shape.is_some() || path.balloon.is_some() { continue; }
            if let Some(sel) = selected && !path_in_selection(object, path.id, sel) { continue; }
            let Some(plane) = path_plane_for(object, path.id) else { continue };
            let Some(stroke_half_w) = top_stroke_half_width(path, plane) else { continue };
            let [bx0, by0, bx1, by1] = plane.map_bounds(path.bounds());
            if point[0] < bx0 - reach || point[0] > bx1 + reach || point[1] < by0 - reach || point[1] > by1 + reach { continue; }
            let Some(inv) = plane.inverse() else { continue };
            let max_reach = reach + stroke_half_w;
            let tol = (reach * 0.15 * inv.max_scale()).max(0.25);
            let Some(hit) = path.nearest_segment_within(inv.map(point), tol, max_reach * inv.max_scale()) else { continue };
            let on_curve = plane.map(path.geometry.subpaths()[hit.subpath as usize].segment(hit.segment as usize).point(hit.t));
            let d = (on_curve[0] - point[0]).hypot(on_curve[1] - point[1]);
            let edge_d = (d - stroke_half_w).max(0.0);
            if d <= max_reach && best.as_ref().is_none_or(|b| edge_d + 1e-4 < b.edge_d) {
                best = Some(Hit { pos, path, plane, stroke_half_w, hit, edge_d });
            }
        }
        let win = best?;
        let sub_idx = win.hit.subpath as usize;
        let total_segments: u32 = win.path.geometry.subpaths().iter().map(|s| s.segment_count() as u32).sum();
        let seg_base: u32 = win.path.geometry.subpaths()[..sub_idx].iter().map(|s| s.segment_count() as u32).sum();
        let curve = SubpathCurve::from_subpath(&win.path.geometry.subpaths()[sub_idx], sub_idx, seg_base, total_segments, win.plane)?;
        let s = curve.s_of(win.hit.segment as usize, win.hit.t);
        Some(PickedTarget { pos: win.pos, item: win.path.id, plane: win.plane, stroke_half_w: win.stroke_half_w, curve, s })
    }

    fn find_pinch_snap_target(&self, object: &VectorObject, skip_item: ItemId, skip_subpath: usize, skip_tip: GrabbedTip, pt: [f64; 2], reach: f64) -> Option<[f64; 2]> {
        let pad = reach + 32.0;
        let query = object.inverse_transform().map_bounds([pt[0] - pad, pt[1] - pad, pt[0] + pad, pt[1] + pad]);
        let candidates = self.vector_moves.index.borrow_mut().near(object, query);
        let mut best: Option<([f64; 2], f64)> = None;
        for pos in candidates {
            let Some(Record::Path(path)) = object.record(pos) else { continue };
            if !path.pickable() { continue; }
            let Some(plane) = path_plane_for(object, path.id) else { continue };
            for (sub_idx, sub) in path.geometry.subpaths().iter().enumerate().filter(|(_, s)| !s.closed && s.len() >= 2) {
                for (tip, raw) in [(GrabbedTip::Start, sub.anchor(0).point()), (GrabbedTip::End, sub.anchor(sub.len() - 1).point())] {
                    if path.id == skip_item && sub_idx == skip_subpath && tip == skip_tip { continue; }
                    let doc_pt = plane.map(raw);
                    let d = (doc_pt[0] - pt[0]).hypot(doc_pt[1] - pt[1]);
                    if d <= reach && best.is_none_or(|(_, bd)| d < bd) { best = Some((doc_pt, d)); }
                }
            }
        }
        best.map(|(p, _)| p)
    }

    fn update_correct_hover(&mut self, layer: OccurrenceHandle, point: [f64; 2], reach: f64) {
        self.vector_correct.cursor = Some(point);
        self.vector_correct.hover = if self.engine.document().is_locked(layer) {
            None
        } else {
            self.engine.document().scene().vector_layer(layer)
                .and_then(|object| self.pick_correct_target(layer, object, point, reach))
                .map(|hit| Box::new(HoverTarget { layer, cursor: point, s: hit.s, curve: hit.curve }))
        };
    }

    pub(super) fn hover_vector_correct(&mut self, event: Option<PenEvent>) {
        let Some(event) = event.filter(|e| e.phase == PenPhase::Hover && e.tool != layer_engine::ToolKind::Finger) else {
            self.vector_correct.cursor = None;
            self.vector_correct.hover = None;
            return;
        };
        let Some(layer) = self.correct_layer() else {
            self.vector_correct.cursor = None;
            self.vector_correct.hover = None;
            return;
        };
        let point = self.correct_local_point(layer, self.state.camera.input_transform().map(event.surface_position));
        self.update_correct_hover(layer, point, self.vector_pick_reach(event.tool));
    }

    pub(super) fn vector_correct_pen(&mut self, event: PenEvent, p: Point) -> Result<bool, String> {
        if self.layer_interaction.tool != LayerCanvasTool::CorrectLine { return Ok(false); }
        let Some(layer) = self.correct_layer() else { return Ok(true) };
        let point = self.correct_local_point(layer, p);
        let reach = self.vector_pick_reach(event.tool);
        let radius = f64::from(self.vector_correct.size) * 0.5;
        let pressure = if event.tool == layer_engine::ToolKind::Pen { f64::from(event.pressure).clamp(0.0, 1.0) } else { 1.0 };

        match event.phase {
            PenPhase::Hover => self.update_correct_hover(layer, point, reach),
            PenPhase::Down => {
                self.cancel_vector_correct();
                if self.engine.document().is_locked(layer) {
                    return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string());
                }
                self.vector_correct.cursor = Some(point);
                let Some(object) = self.engine.document().scene().vector_layer(layer).cloned() else { return Ok(true) };
                if let Some(hit) = self.pick_correct_target(layer, &object, point, reach) {
                    let mut weights = ArcWeights::new(&hit.curve, radius);
                    let mode = self.vector_correct.mode;
                    if matches!(mode, CorrectLineMode::Thicken | CorrectLineMode::Thin | CorrectLineMode::Smooth) {
                        weights.sweep(hit.s, pressure, hit.s, pressure);
                    }
                    let near_tip = hit.curve.endpoints().and_then(|(p0, p1)| {
                        let tip_reach = reach + hit.stroke_half_w;
                        let (d0, d1) = ((point[0] - p0[0]).hypot(point[1] - p0[1]), (point[0] - p1[0]).hypot(point[1] - p1[1]));
                        if d0 <= tip_reach && d0 <= d1 { Some(GrabbedTip::Start) } else if d1 <= tip_reach { Some(GrabbedTip::End) } else { None }
                    });
                    let (grab_s, grabbed_tip) = if mode == CorrectLineMode::Pinch && let Some(tip) = near_tip {
                        (if tip == GrabbedTip::Start { 0.0 } else { hit.curve.total_len }, Some(tip))
                    } else {
                        (hit.s, None)
                    };
                    let start_pt = hit.curve.point_at_s(hit.s);
                    self.vector_correct.gesture = Some(Box::new(CorrectGesture {
                        layer, original: object, pos: hit.pos, item: hit.item, plane: hit.plane,
                        stroke_half_w: hit.stroke_half_w, curve: hit.curve, weights, last_s: hit.s, last_p: pressure,
                        grab_s, grab_pt: point, grabbed_tip, pinch_delta: [0.0, 0.0], snapped_tip: None,
                        trace: vec![start_pt], trace_len: 0.0, redraw_end: None,
                        down_tip: (mode == CorrectLineMode::Redraw).then_some(near_tip).flatten(),
                        cursor: point, dirty: true, edited: None,
                    }));
                    self.vector_correct.hover = None;
                    self.sync_vector_correct()?;
                }
                self.layer_interaction.changed = true;
            }
            PenPhase::Move => {
                self.vector_correct.cursor = Some(point);
                self.update_correct_move(point, pressure, radius, reach);
            }
            PenPhase::Up => {
                self.vector_correct.cursor = Some(point);
                self.update_correct_move(point, pressure, radius, reach);
                self.finish_vector_correct()?;
                if event.tool == layer_engine::ToolKind::Finger {
                    self.vector_correct.cursor = None;
                    self.vector_correct.hover = None;
                }
                self.layer_interaction.changed = true;
            }
            PenPhase::Cancel => {
                self.cancel_vector_correct();
                if event.tool == layer_engine::ToolKind::Finger { self.vector_correct.cursor = None; }
            }
        }
        Ok(true)
    }

    fn update_correct_move(&mut self, point: [f64; 2], pressure: f64, radius: f64, reach: f64) {
        match self.vector_correct.mode {
            CorrectLineMode::Redraw => {
                let drag_threshold = self.vector_drag_threshold();
                let marked = self.vector_correct.marked_tip;
                if let Some(g) = &mut self.vector_correct.gesture {
                    g.trace_len += (point[0] - g.cursor[0]).hypot(point[1] - g.cursor[1]);
                    g.cursor = point;
                    if g.trace.last().is_none_or(|&last| (point[0] - last[0]).hypot(point[1] - last[1]) >= 1.5) { g.trace.push(point); }
                    let (end_s, d) = g.curve.nearest_point(point);
                    g.redraw_end = if g.trace_len >= reach.max(drag_threshold)
                        && d <= reach + g.stroke_half_w
                        && g.curve.arc_dist(g.grab_s, end_s) > reach * 0.5
                        && redraw_span(&g.curve, g.grab_s, RedrawEnd::Join { end_s }).is_some()
                    {
                        Some(RedrawEnd::Join { end_s })
                    } else if g.trace_len >= drag_threshold
                        && let Some(m) = marked
                        && m.layer == g.layer && m.item == g.item && m.subpath_index == g.curve.subpath_index
                        && redraw_span(&g.curve, g.grab_s, RedrawEnd::FreeTip(m.tip)).is_some()
                    {
                        Some(RedrawEnd::FreeTip(m.tip))
                    } else {
                        None
                    };
                    g.dirty = true;
                }
            }
            CorrectLineMode::Pinch => {
                let snap_query = self.vector_correct.gesture.as_ref().and_then(|g| {
                    let tip = g.grabbed_tip?;
                    let (p0, p1) = g.curve.endpoints()?;
                    let orig_tip = if tip == GrabbedTip::Start { p0 } else { p1 };
                    let cand = [orig_tip[0] + point[0] - g.grab_pt[0], orig_tip[1] + point[1] - g.grab_pt[1]];
                    Some((g.original.clone(), g.item, g.curve.subpath_index, tip, orig_tip, cand))
                });
                let snapped = snap_query.as_ref().and_then(|(obj, item, sub_idx, tip, _, cand)| {
                    self.find_pinch_snap_target(obj, *item, *sub_idx, *tip, *cand, reach)
                });
                if let Some(g) = &mut self.vector_correct.gesture {
                    g.cursor = point;
                    if let (Some(snap_pt), Some((_, _, _, _, orig_tip, _))) = (snapped, snap_query) {
                        g.pinch_delta = [snap_pt[0] - orig_tip[0], snap_pt[1] - orig_tip[1]];
                        g.snapped_tip = Some(snap_pt);
                    } else {
                        g.pinch_delta = [point[0] - g.grab_pt[0], point[1] - g.grab_pt[1]];
                        g.snapped_tip = None;
                    }
                    g.dirty = true;
                }
            }
            CorrectLineMode::Thicken | CorrectLineMode::Thin | CorrectLineMode::Smooth => {
                if let Some(g) = &mut self.vector_correct.gesture {
                    let step_len = (point[0] - g.cursor[0]).hypot(point[1] - g.cursor[1]);
                    g.cursor = point;
                    let window = step_len + reach * 2.0 + g.stroke_half_w;
                    if let Some(next_s) = g.curve.track_along(g.last_s, point, window, radius.max(reach) + g.stroke_half_w) {
                        g.weights.sweep(g.last_s, g.last_p, next_s, pressure);
                        g.last_s = next_s;
                        g.last_p = pressure;
                        g.dirty = true;
                    }
                }
            }
        }
    }

    pub(super) fn sync_vector_correct(&mut self) -> Result<(), String> {
        let screen_scale = f64::from(self.state.camera.zoom.max(1e-3));
        let radius = f64::from(self.vector_correct.size) * 0.5;
        let mode = self.vector_correct.mode;
        let Some(g) = &mut self.vector_correct.gesture else { return Ok(()) };
        if !g.dirty { return Ok(()); }
        g.dirty = false;
        let Some(Record::Path(orig_path)) = g.original.record(g.pos) else { return Ok(()) };
        let edited = match mode {
            CorrectLineMode::Thicken => apply_width_weights(orig_path, &g.curve, &g.weights, true, screen_scale),
            CorrectLineMode::Thin => apply_width_weights(orig_path, &g.curve, &g.weights, false, screen_scale),
            CorrectLineMode::Smooth => apply_smooth(orig_path, &g.curve, &g.weights, screen_scale),
            CorrectLineMode::Pinch => apply_pinch(orig_path, &g.curve, g.grab_s, g.grabbed_tip, g.pinch_delta, radius, screen_scale),
            CorrectLineMode::Redraw => g.redraw_end.and_then(|end| {
                let mut trace = g.trace.clone();
                if trace.last().is_none_or(|p| (p[0] - g.cursor[0]).hypot(p[1] - g.cursor[1]) > 1e-4) { trace.push(g.cursor); }
                apply_redraw(orig_path, &g.curve, g.grab_s, end, &trace, screen_scale)
            }),
        };
        g.edited = edited.clone();
        let Some(mut preview) = edited else {
            self.end_path_preview();
            return Ok(());
        };
        if g.original.has_tree_or_text() {
            let rel = g.original.inverse_transform().compose(g.plane);
            if !rel.is_identity() && let Ok(baked) = preview.transformed(rel, true) { preview = baked; }
        }
        let (layer, item) = (g.layer, g.item);
        self.preview_vector_paths(layer, Arc::new(BTreeSet::from([item])), Arc::from([preview]));
        Ok(())
    }

    fn finish_vector_correct(&mut self) -> Result<(), String> {
        let drag_threshold = self.vector_drag_threshold();
        if self.vector_correct.mode == CorrectLineMode::Redraw
            && self.vector_correct.gesture.as_ref().is_some_and(|g| g.trace_len < drag_threshold)
        {
            let g = self.vector_correct.gesture.take().unwrap();
            self.end_path_preview();
            if let Some(tip) = g.down_tip {
                let same = self.vector_correct.marked_tip.is_some_and(|m| {
                    m.layer == g.layer && m.item == g.item && m.subpath_index == g.curve.subpath_index && m.tip == tip
                });
                self.vector_correct.marked_tip = (!same).then_some(MarkedTip {
                    layer: g.layer, item: g.item, subpath_index: g.curve.subpath_index, tip,
                });
            }
            return Ok(());
        }
        self.sync_vector_correct()?;
        let Some(g) = self.vector_correct.gesture.take() else { return Ok(()) };
        self.end_path_preview();
        let Some(edited) = g.edited else { return Ok(()) };
        let document = self.engine.document();
        if document.is_locked(g.layer) { return Ok(()); }
        let Some(current) = document.scene().vector_layer(g.layer) else { return Ok(()) };
        if !current.same_root(&g.original) || g.original.record(g.pos).and_then(Record::path).is_some_and(|orig| *orig == edited) {
            return Ok(());
        }
        let updated = g.original.edit_paths_tree(BTreeMap::from([(g.pos, Some(edited))])).map_err(str::to_string)?;
        let edit = document.vector_object_edit(g.layer, updated).map_err(|e| e.to_string())?;
        self.layer_edit(edit)?;
        if matches!(g.redraw_end, Some(RedrawEnd::FreeTip(_))) { self.vector_correct.marked_tip = None; }
        Ok(())
    }

    pub(super) fn cancel_vector_correct(&mut self) -> bool {
        self.vector_correct.hover = None;
        if self.vector_correct.gesture.take().is_none() { return false; }
        self.end_path_preview();
        self.layer_interaction.changed = true;
        true
    }

    pub(super) fn append_vector_correct_overlay(&self, segments: &mut Vec<CursorSegment>) {
        let Some(layer) = self.correct_layer() else { return };
        if self.interaction.navigation.is_some() || self.interaction.facts.popup_open || self.state.settings_open { return; }
        let [ox, oy] = self.engine.document().scene().occurrence_offset64(layer);
        let to_log = self.document_to_logical();
        let map_pt = |pt: [f64; 2]| to_log(Point { x: (pt[0] + ox) as f32, y: (pt[1] + oy) as f32 });
        let push_guide = |segments: &mut Vec<CursorSegment>, pts: &[[f64; 2]], color: [u8; 3], alpha: f32, width: f32| {
            for pair in pts.windows(2) {
                segments.push(CursorSegment::guide(map_pt(pair[0]), map_pt(pair[1]), color, alpha, width));
            }
        };
        let accent = self.state.palette.accent.0;
        let radius = f64::from(self.vector_correct.size) * 0.5;
        let step = (4.0 * self.document_per_logical_point()).max(1.0);

        if self.vector_correct.mode == CorrectLineMode::Redraw
            && let Some(m) = self.vector_correct.marked_tip.filter(|m| m.layer == layer)
            && let Some(obj) = self.engine.document().scene().vector_layer(layer)
            && let Some(p) = obj.path_item(m.item)
            && let Some(plane) = path_plane_for(obj, m.item)
            && let Some(sub) = p.geometry.subpaths().get(m.subpath_index).filter(|s| !s.closed && s.len() >= 2)
        {
            let raw = if m.tip == GrabbedTip::Start { sub.anchor(0).point() } else { sub.anchor(sub.len() - 1).point() };
            segments.push(CursorSegment::ball(map_pt(plane.map(raw)), 6.0));
        }

        if let Some(g) = self.vector_correct.gesture.as_ref().filter(|g| g.layer == layer) {
            match self.vector_correct.mode {
                CorrectLineMode::Redraw => {
                    segments.push(CursorSegment::ball(map_pt(g.curve.point_at_s(g.grab_s)), 5.0));
                    if let Some(end) = g.redraw_end && let Some(span) = redraw_span(&g.curve, g.grab_s, end) {
                        push_guide(segments, &g.curve.sample_span(span.s_a, span.span_len, step), [128, 128, 128], 0.35, 3.0);
                        let end_pt = match end { RedrawEnd::Join { end_s } => g.curve.point_at_s(end_s), RedrawEnd::FreeTip(_) => g.cursor };
                        segments.push(CursorSegment::ball(map_pt(end_pt), 5.0));
                    } else {
                        push_guide(segments, &g.trace, accent, 0.75, 2.0);
                        if let Some(&last) = g.trace.last() { push_guide(segments, &[last, g.cursor], accent, 0.75, 2.0); }
                    }
                }
                CorrectLineMode::Pinch => {
                    let (s0, len) = g.curve.window_span(g.grab_s, radius);
                    let pts: Vec<[f64; 2]> = g.curve.sample_span_with_s(s0, len, step).into_iter().map(|(s, p)| {
                        let w = smoothstep_falloff(g.curve.arc_dist(g.grab_s, s), radius);
                        [p[0] + g.pinch_delta[0] * w, p[1] + g.pinch_delta[1] * w]
                    }).collect();
                    push_guide(segments, &pts, accent, 0.75, 3.0);
                    if let Some(snap_pt) = g.snapped_tip { segments.push(CursorSegment::ball(map_pt(snap_pt), 5.0)); }
                }
                _ => {
                    for (s_lo, s_hi) in g.weights.affected_spans() {
                        push_guide(segments, &g.curve.sample_span(s_lo, (s_hi - s_lo).max(0.0), step), accent, 0.75, 3.0);
                    }
                }
            }
        } else if let Some(h) = self.vector_correct.hover.as_ref().filter(|h| h.layer == layer) {
            if self.vector_correct.mode.uses_size() {
                let (s0, len) = h.curve.window_span(h.s, radius);
                push_guide(segments, &h.curve.sample_span(s0, len, step), accent, 0.55, 2.5);
            } else {
                segments.push(CursorSegment::ball(map_pt(h.curve.point_at_s(h.s)), 4.0));
            }
        }

        let center = self.vector_correct.gesture.as_ref().map(|g| g.snapped_tip.unwrap_or(g.cursor))
            .or_else(|| self.vector_correct.hover.as_ref().map(|h| h.cursor))
            .or(self.vector_correct.cursor);
        if self.vector_correct.mode.uses_size() && let Some(c) = center {
            let steps = 48usize;
            let mut prev = map_pt([c[0] + radius, c[1]]);
            for i in 1..=steps {
                let a = std::f64::consts::TAU * (i as f64 / steps as f64);
                let next = map_pt([c[0] + radius * a.cos(), c[1] + radius * a.sin()]);
                segments.push(CursorSegment { from: prev, to: next, distance: 0.0, marker: 1.0, scale: 1.0 });
                prev = next;
            }
        }
    }
}