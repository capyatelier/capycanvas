//! Ordered selection gestures. Completed contacts survive asynchronous capture;
//! subsequent contacts resolve their base only after preceding edits commit.
use layer_engine::PressureCurve;
use crate::localization::{Localizer, MessageId};
use super::*;
use layer_core::{BrushSnapshot, Selection, SelectionTarget};
use layer_engine::{SampleFlags, SelectionStroke, ToolKind};
use layer_render::{Dab, SelectionOverlay, SelectionPaint, SelectionPaintMode};
use std::{collections::VecDeque, sync::Arc};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SelectionBrushOptions {
    pub subtract: bool,
    pub pressure_size: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub snap: bool,
    size: f32,
    hardness: f32,
    opacity: f32,
}
impl Default for SelectionBrushOptions {
    fn default() -> Self {
        Self {
            subtract: false,
            pressure_size: false,
            snap: false,
            size: 32.,
            hardness: 1.,
            opacity: 1.,
        }
    }
}
impl SelectionBrushOptions {
    pub(crate) fn mode_command(subtract: bool) -> CommandId {
        if subtract { CommandId::SelectionSubtract } else { CommandId::SelectionAdd }
    }
    pub fn validate(&self) -> Result<(), NumericError> {
        for (_, label, value, numeric) in self.fields() { numeric.validate(value, label)?; }
        Ok(())
    }
    pub(super) fn fields(&self) -> [(&'static str, MessageId, f32, NumericControl); 3] {
        [
            (
                "selection_brush_size",
                MessageId::TOOL_CONTROL_SELECTION_BRUSH_SIZE,
                self.size,
                NumericControl::brush_size(),
            ),
            (
                "selection_brush_hardness",
                MessageId::TOOL_CONTROL_SELECTION_BRUSH_HARDNESS,
                self.hardness,
                NumericControl::percent(),
            ),
            (
                "selection_brush_opacity",
                MessageId::TOOL_CONTROL_SELECTION_BRUSH_OPACITY,
                self.opacity,
                NumericControl::percent(),
            ),
        ]
    }
    pub fn controls(&self, localizer: &Localizer, snap: bool) -> Vec<ToolSetting> {
        self.fields().into_iter()
        .map(|(id, label, value, numeric)| {
            let mut details = crate::ToolSettingDetails::default();
            if snap && matches!(id, "selection_brush_hardness" | "selection_brush_opacity") {
                details.disabled = true;
            }
            ToolSetting {
                preview: false,
                id,
                label: localizer.text(label),
                label_id: label,
                value,
                numeric,
                group_id: "",
                group: std::sync::Arc::from(""),
                details,
            }
        })
        .collect()
    }
    pub fn edit(&mut self, id: &str, value: f32, localizer: &Localizer) -> Result<(), String> {
        let (_, label, _, numeric) = self.fields().into_iter().find(|field| field.0 == id).ok_or("Unknown Paint selection setting")?;
        numeric.validate(value, label).map_err(|reason| reason.message(localizer))?;
        match id {
            "selection_brush_size" => self.size = value,
            "selection_brush_hardness" => self.hardness = value,
            _ => self.opacity = value,
        }
        Ok(())
    }
    fn brush(&self) -> BrushSnapshot {
        BrushSnapshot {
            diameter: self.size,
            hardness: self.hardness,
            flow: 1.,
            spacing: 0.08,
            color_rgba_linear: [1.; 4],
            mappings: if self.pressure_size {
                Arc::from([layer_core::BrushMapping::pressure_size()])
            } else {
                Arc::from([])
            },
            ..Default::default()
        }
    }
    fn brush_for_snap(&self) -> BrushSnapshot {
        BrushSnapshot {
            diameter: (self.size * SNAP_PAINTED_SHARE).max(1.2),
            hardness: 1.,
            flow: 1.,
            spacing: 0.08,
            color_rgba_linear: [1.; 4],
            mappings: if self.pressure_size {
                Arc::from([layer_core::BrushMapping::pressure_size()])
            } else {
                Arc::from([])
            },
            ..Default::default()
        }
    }
}
const SNAP_PAINTED_SHARE: f32 = 0.8;
const SNAP_MARKS_CAPACITY: usize = 64;
pub(super) const SNAP_MAX_STROKES: usize = 32;
pub(super) const SNAP_MAX_POINTS: usize = 24;

#[derive(Clone, Default)]
pub(super) struct SnapMarks {
    pub points: Vec<layer_render::SnapPoint>,
    pub strokes: Vec<layer_render::SnapStroke>,
}
pub(super) struct SnapCapture {
    pub adding: bool,
    pub path: Vec<[f32; 2]>,
    pub max_radius: f32,
}
pub(super) fn snap_points_along(path: &[[f32; 2]], max_radius: f32, max_side: u32) -> Vec<[f32; 2]> {
    if path.is_empty() {
        return Vec::new();
    }
    if path.len() == 1 {
        return vec![path[0]];
    }
    let mut lengths = Vec::with_capacity(path.len());
    lengths.push(0.0f32);
    for w in path.windows(2) {
        let len = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
        lengths.push(lengths.last().unwrap() + len);
    }
    let total = *lengths.last().unwrap();
    if total <= 1e-6 {
        return vec![path[0]];
    }
    let step = (max_radius * 1.5).max(max_side as f32 / 20.0);
    let count = ((total / step).round_ties_even() as usize + 1).clamp(2, 5);
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let target = (i as f32 + 0.5) / count as f32 * total;
        let idx = lengths.partition_point(|&l| l < target).saturating_sub(1).min(path.len() - 2);
        let seg = lengths[idx + 1] - lengths[idx];
        let t = if seg > 1e-6 { ((target - lengths[idx]) / seg).clamp(0.0, 1.0) } else { 0.0 };
        out.push([
            path[idx][0] + (path[idx + 1][0] - path[idx][0]) * t,
            path[idx][1] + (path[idx + 1][1] - path[idx][1]) * t,
        ]);
    }
    out
}
pub(super) fn snap_keep_points(
    points: &[layer_render::SnapPoint],
    adding: bool,
    area: &Selection,
    new_points: &[[f32; 2]],
) -> Vec<layer_render::SnapPoint> {
    let mut kept: Vec<_> = points
        .iter()
        .copied()
        .filter(|p| {
            p.adding == adding
                || area.coverage_at(layer_core::Point { x: p.x.round() + 0.5, y: p.y.round() + 0.5 }) <= 0.5
        })
        .collect();
    for &[x, y] in new_points {
        kept.push(layer_render::SnapPoint { x, y, adding });
    }
    kept
}
struct Gesture {
    unfilled:Option<region_tools::EnclosurePaint>,
    edge:Option<refine_edge::EdgeStroke>,
    snap: Option<SnapCapture>,
    id: u64,
    owner: u64,
    target: SelectionTarget,
    mode: SelectionPaintMode,
    opacity: f32,
    gray: f32,
    gradient: Option<layer_render::SelectionGradient>,
    region: Option<RegionJob>,
    stroke: SelectionStroke,
    before: Option<Arc<Selection>>,
    chunks: VecDeque<(Vec<Dab>, Option<Arc<Selection>>)>,
    ended: bool,
    capturing: bool,
    restart: bool,
    update: Option<SelectionPaint>,
}
struct RegionJob {
    request: layer_render::RegionRequest,
    basis: layer_core::Affine,
    started: bool,
    paint: bool,
}
#[derive(Default)]
pub(super) struct PaintedSelections {
    next_id: u64,
    gestures: VecDeque<Gesture>,
    marks: VecDeque<(layer_core::raster::ContentStamp, SnapMarks)>,
}
impl PaintedSelections {
    pub fn renderer_replaced(&mut self) {
        self.gestures.clear();
    }
    pub fn busy(&self) -> bool {
        !self.gestures.is_empty()
    }
    pub fn has_contact(&self) -> bool {
        self.gestures.back().is_some_and(|g| !g.ended)
    }
    pub fn snap_lifted(&self) -> bool {
        self.gestures.iter().any(|g| g.ended && g.snap.is_some())
    }
    pub fn marks_for(&self, version: layer_core::raster::ContentVersion) -> Option<SnapMarks> {
        let id = version.identity();
        self.marks.iter().rev().find(|(v, _)| *v == id).map(|(_, m)| m.clone())
    }
    pub fn remember_marks(&mut self, version: layer_core::raster::ContentVersion, marks: SnapMarks) {
        let id = version.identity();
        self.marks.retain(|(v, _)| *v != id);
        self.marks.push_back((id, marks));
        while self.marks.len() > SNAP_MARKS_CAPACITY {
            self.marks.pop_front();
        }
    }
}
impl<R: CanvasRenderer> UiSession<R> {
    pub(crate) fn brush_in_hand(&self) -> BrushSnapshot {
        if self.lasso_snap_distance().is_some() { SelectionBrushOptions::default().brush() }
        else if self.selection_stroke_active() { self.selection_paint_brush() }
        else { self.shown_brush() }
    }
    fn selection_paint_brush(&self) -> BrushSnapshot {
        if let Some(distance) = self.lasso_snap_distance() { return SelectionBrushOptions { size: 2. * distance, ..Default::default() }.brush(); }
        match self.layer_interaction.tool {
            LayerCanvasTool::PaintUnfilled {..}=>return SelectionBrushOptions {size:self.region_tools.unfilled_size,..Default::default()}.brush(),
            LayerCanvasTool::RefineEdge=>return SelectionBrushOptions {size:self.region_tools.edge_size,..Default::default()}.brush(),
            _=>{}
        }
        if self.selection_masks.target().is_some() {
            let mut brush = self.engine.configured_brush().clone();
            brush.color_rgba_linear = [1.; 4];
            brush
        } else {
            self.selection_tools.options.brush.brush()
        }
    }
    pub(super) fn queue_mask_fill(
        &mut self,
        target: SelectionTarget,
        area: Selection,
    ) -> Result<(), String> {
        if self.painted_selections.gestures.len() >= 32 {
            return Err("Selection capture is still catching up".into());
        }
        // Validate the destination before accepting an asynchronous operation.
        self.engine
            .document()
            .selection_edit(target, self.mask_coverage(target)?)
            .map_err(error)?;
        self.painted_selections.next_id = self.painted_selections.next_id.wrapping_add(1);
        let id = self.painted_selections.next_id;
        self.painted_selections.gestures.push_back(Gesture {
            unfilled:None,
            edge:None,
            snap: None,
            id,
            owner:self.engine.document().owner,
            target,
            mode: SelectionPaintMode::Gray,
            opacity: self.state.brush.opacity,
            gray: self.mask_paint_value(self.state.brush.tool == Tool::Eraser),
            gradient: None,
            region: None,
            stroke: SelectionStroke::new(
                id,
                BrushSnapshot::default(),
                self.state.camera.input_transform(),
                PressureCurve::default(),
                None,
                None,
            ),
            before: None,
            chunks: VecDeque::from([(Vec::new(), Some(Arc::new(area)))]),
            ended: true,
            capturing: false,
            restart: false,
            update: None,
        });
        Ok(())
    }
    pub(super) fn queue_mask_gradient(
        &mut self,
        target: SelectionTarget,
        gradient: layer_render::SelectionGradient,
    ) -> Result<(), String> {
        self.queue_mask_fill(target, Selection::full())?;
        self.painted_selections
            .gestures
            .back_mut()
            .unwrap()
            .gradient = Some(gradient);
        Ok(())
    }
    pub(super) fn queue_mask_region(
        &mut self,
        target: SelectionTarget,
        mut request: layer_render::RegionRequest,
        basis: layer_core::Affine,
        paint: bool,
    ) -> Result<(), String> {
        self.queue_mask_fill(target, Selection::empty())?;
        let gesture = self.painted_selections.gestures.back_mut().unwrap();
        gesture.chunks.clear();
        request.request_id = gesture.id;
        gesture.region = Some(RegionJob {
            request,
            basis,
            started: false,
            paint,
        });
        Ok(())
    }
    pub(super) fn selection_brush_cursor(&self, event: PenEvent) -> Vec<Dab> {
        if let Some(gesture) = self.painted_selections.gestures.back().filter(|g| !g.ended) {
            gesture.stroke.cursor(event)
        } else {
            SelectionStroke::new(
                0,
                self.selection_paint_brush(),
                self.state.camera.input_transform(),
                self.engine.configured_pressure_curve().clone(),
                None,
                None,
            )
            .cursor(event)
        }
    }
    pub(super) fn draws_with_brush(tool: LayerCanvasTool) -> bool { tool == LayerCanvasTool::Paint || Self::strokes_selection(tool) }
    fn strokes_selection(tool: LayerCanvasTool) -> bool {
        tool.selection_tool() == Some(SelectionTool::Brush) || matches!(tool, LayerCanvasTool::PaintUnfilled {..} | LayerCanvasTool::RefineEdge)
    }
    pub(super) fn selection_stroke_active(&self) -> bool { Self::strokes_selection(self.layer_interaction.tool) }
    pub(super) fn selection_brush_active(&self) -> bool {
        self.layer_interaction.tool.selection_tool() == Some(SelectionTool::Brush)
    }
    pub(super) fn sync_selection_overlay(&mut self) {
        let display = &self.selection_tools.options.display;
        let properties = self.mask_properties();
        let target = self.selection_masks.target();
        let visible = match target {
            Some(SelectionTarget::Saved(id)) => self
                .engine
                .document()
                .scene().occurrence(id)
                .is_some_and(|_| self.engine.document().layer_is_visible(id)),
            Some(SelectionTarget::Current) => self.selection_masks.quick_visible,
            _ => true,
        };
        let unfilled=matches!(self.layer_interaction.tool,LayerCanvasTool::PaintUnfilled {..});
        let edge=self.refining_edge();
        let footprint=(unfilled || edge) && !self.painted_selections.gestures.is_empty();
        let active = if edge {footprint} else {visible && (target.is_some() || self.selection_brush_active() || footprint)};
        let overlay = (display.overlay || footprint).then_some(SelectionOverlay {
            active,
            editing: match target {
                Some(SelectionTarget::Saved(id)) => Some(id),
                _ => None,
            },
            color: if footprint {let [r,g,b]=self.state.palette.accent.0.map(|v|f32::from(v)/255.);[r,g,b,0.35]}else if target.is_some() {
                let mut color = properties.color.encoded_in(layer_core::color::RgbSpace::Srgb).unwrap_or(properties.color.rgba);
                color[3] *= properties.opacity; color
            } else { display.color },
            protected: target.is_some() && !edge && self.grayscale_masks(),
            saved_protected: self.grayscale_masks(),
        });
        let refined = self.selection_masks.refine.as_ref().and_then(|d| d.preview(target)).cloned();
        let selection = if edge {
            Some(None)
        } else if let Some(target) = target {
            Some(if display.overlay && active {
                refined.or_else(|| self.mask_coverage(target).ok())
            } else {
                None
            })
        } else if let Some(outline) = self.operation.outline_selection() {
            Some(Some(outline))
        } else if !display.outline && !self.selection_brush_active() {
            Some(None)
        } else {
            refined.map(Some)
        };
        let quick = self.selection_masks.quick().then(|| self.current_selection().unwrap_or_else(Selection::empty));
        self.engine.backend_mut().set_quick_mask_thumbnail(quick.as_ref());
        self.engine.set_selection_display(selection);
        self.engine.backend_mut().set_selection_overlay(overlay);
    }
    pub(super) fn cancel_selection_contact(&mut self) -> bool {
        if self
            .painted_selections
            .gestures
            .back()
            .is_none_or(|g| g.ended && g.unfilled.is_none())
        {
            return false;
        }
        self.drop_last_selection_stroke();
        self.selection_tools.gesture_mode = None;
        self.selection_tools.start_modifiers = Modifiers::default();
        true
    }
    pub(super) fn withdraw_selection_stroke(&mut self) -> bool {
        if self.stop_edge_apply() { return true; }
        let lassos = self.region_tools.lines.waiting();
        if !lassos && !self.region_tools.snapping() && !self.refining_edge() && self.painted_selections.gestures.iter().all(|g| g.snap.is_none()) { return false; }
        if !self.withdraw_waiting_contact() {
            match self.painted_selections.gestures.back() {
                Some(g) if g.ended => {
                    self.drop_last_selection_stroke();
                    self.spend_stroke_undo(0);
                }
                Some(_) => return false,
                None if lassos => {
                    if !self.withdraw_snapped_line() { return false; }
                    self.spend_stroke_undo(0);
                }
                None if self.edge_strokes_waiting() > 0 => {
                    self.withdraw_edge_stroke();
                    self.spend_stroke_undo(0);
                }
                None if self.refining_edge() => return false,
                None => self.abandon_region(),
            }
        }
        true
    }
    pub(super) fn selection_stroke_left_nothing(&mut self) {
        self.spend_stroke_undo(self.painted_selections.gestures.len() + self.region_tools.lines.closed());
    }
    fn drop_last_selection_stroke(&mut self) {
        self.painted_selections.gestures.pop_back();
        if self.painted_selections.gestures.is_empty() {
            self.engine.backend_mut().cancel_selection_paint();
        }
    }
    pub(super) fn painting_selection(&self) -> bool {
        self.painted_selections.busy() || self.region_tools.snapping() || self.region_tools.lines.waiting() || self.edge_strokes_waiting() > 0
    }
    pub(super) fn selection_brush_pen(&mut self, event: PenEvent) -> Result<(), String> {
        if event.flags.contains(SampleFlags::PREDICTED)
            || event.flags.contains(SampleFlags::CORRECTION)
        {
            return Ok(());
        }
        if event.phase == PenPhase::Cancel {
            self.cancel_selection_contact();
            return Ok(());
        }
        let unfilled=matches!(self.layer_interaction.tool,LayerCanvasTool::PaintUnfilled {..});
        if event.phase == PenPhase::Down {
            if self.painted_selections.has_contact() {self.cancel_selection_contact();}
            if self.painted_selections.gestures.len() >= 32 {
                return Err("Selection capture is still catching up".into());
            }
            if unfilled {
                if self.engine.document().drawing_content().is_none() && !self.vector_tool_accepts() {self.notify_drawing_refusal();return Ok(());}
            }else if !self.refining_edge() {refused(self.mask_brush_reason())?;}
            let physical_eraser =
                event.tool == ToolKind::Eraser || event.flags.contains(SampleFlags::INVERTED);
            let edge = self.edge_stroke_for(physical_eraser);
            let footprint = unfilled || edge.is_some();
            let mut subtract = !footprint && (physical_eraser
                || (self.effective_selection_mode() == SelectionMode::Subtract));
            let target = self
                .selection_masks
                .target()
                .unwrap_or(SelectionTarget::Current);
            let mask = edge.is_none() && self.selection_masks.target().is_some();
            let snap = !footprint && !mask && self.snap_selection_active();
            if !mask
                && subtract
                && self.engine.document().working.selection.is_none()
                && self.painted_selections.gestures.is_empty()
                && !self.region_tools.busy()
            {
                if physical_eraser || !std::mem::take(&mut self.selection_tools.options.brush.subtract) { return Ok(()); }
                subtract = false;
                self.refresh_tools();
            }
            self.painted_selections.next_id = self.painted_selections.next_id.wrapping_add(1);
            let id = self.painted_selections.next_id;
            let brush = if snap {
                self.selection_tools.options.brush.brush_for_snap()
            } else {
                self.selection_paint_brush()
            };
            let stroke = SelectionStroke::new(
                id,
                brush,
                self.state.camera.input_transform(),
                self.engine.configured_pressure_curve().clone(),
                (!mask && !footprint && !snap).then_some(
                    6. * self
                        .logical_viewport
                        .map_or(1., |v| self.state.camera.viewport[0] as f32 / v[0]),
                ),
                self.working_symmetry(),
            );
            let paint=unfilled.then(||self.capture_enclosure_paint());
            let snap_capture = snap.then(|| SnapCapture {
                adding: !subtract,
                path: Vec::new(),
                max_radius: if self.selection_tools.options.brush.pressure_size {
                    0.0
                } else {
                    self.selection_tools.options.brush.size * 0.5
                },
            });
            self.painted_selections.gestures.push_back(Gesture {
                unfilled:paint,
                edge,
                snap: snap_capture,
                id,
                owner:self.engine.document().owner,
                target,
                mode: if mask {
                    SelectionPaintMode::Gray
                } else if snap {
                    SelectionPaintMode::Add
                } else if subtract {
                    SelectionPaintMode::Subtract
                } else {
                    SelectionPaintMode::Add
                },
                opacity: if mask || footprint || snap {
                    1.
                } else {
                    self.selection_tools.options.brush.opacity
                },
                gradient: None,
                region: None,
                gray: self.mask_paint_value(physical_eraser || self.state.brush.tool == Tool::Eraser),
                stroke,
                before: None,
                chunks: VecDeque::new(),
                ended: false,
                capturing: false,
                restart: false,
                update: None,
            });
        }
        let extent = self.engine.document().composition().size;
        let doc_pos = self.state.camera.input_transform().map(event.surface_position);
        let Some(gesture) = self
            .painted_selections
            .gestures
            .back_mut()
            .filter(|g| !g.ended)
        else {
            return Ok(());
        };
        if gesture.stroke.input_budget_exhausted() {
            self.cancel_selection_contact();
            return Err("Stroke exceeded the live input budget and was canceled".into());
        }
        if gesture.chunks.back().is_none_or(|(_, area)| area.is_some()) {
            gesture.chunks.push_back((Vec::new(), None));
        }
        let (dabs, _) = gesture.chunks.back_mut().unwrap();
        let before_dabs = dabs.len();
        let areas = gesture.stroke.push(event, dabs);
        if let Some(snap) = &mut gesture.snap
            && matches!(event.phase, PenPhase::Down | PenPhase::Move | PenPhase::Up)
            && doc_pos.x.is_finite()
            && doc_pos.y.is_finite()
        {
            let max_x = extent[0].saturating_sub(1) as f32;
            let max_y = extent[1].saturating_sub(1) as f32;
            let pt = [(doc_pos.x - 0.5).clamp(0.0, max_x), (doc_pos.y - 0.5).clamp(0.0, max_y)];
            if snap.path.last().is_none_or(|last| (last[0] - pt[0]).hypot(last[1] - pt[1]) > 1e-4) {
                snap.path.push(pt);
            }
            for dab in &dabs[before_dabs..] {
                let r = dab.radii[0].max(dab.radii[1]) / SNAP_PAINTED_SHARE;
                if r > snap.max_radius {
                    snap.max_radius = r;
                }
            }
        }
        for area in areas {
            gesture.chunks.push_back((Vec::new(), Some(Arc::new(area))));
        }
        if event.phase == PenPhase::Up {
            if let Some(dabs) = gesture.stroke.finished_replay() {
                gesture.chunks.clear();
                gesture.chunks.push_back((dabs, None));
                // An already submitted chunk must retain its acknowledgement.
                // The final replay follows it and replaces the GPU footprint.
                gesture.restart = true;
            }
            gesture.ended = true;
        }
        self.initial_fit = false;
        Ok(())
    }
    pub(super) fn poll_selection_paint(&mut self) -> Result<u32, String> {
        let mut changed = 0;
        if self.painted_selections.gestures.front().is_some_and(|g|g.owner!=self.engine.document().owner) {
            self.painted_selections.renderer_replaced();self.engine.backend_mut().cancel_selection_paint();return Ok(0);
        }
        if let Some(job) = self
            .painted_selections
            .gestures
            .front_mut()
            .and_then(|g| g.region.as_mut())
        {
            if !job.started {
                job.started = self
                    .engine
                    .backend_mut()
                    .request_region(layer_render::RegionTask::Mask(job.request.clone()))
                    .map_err(error)?;
                return Ok(0);
            }
            if !job.paint && self.engine.raster_backing_pending() { return Ok(0); }
            let Some(result) = self.engine.backend_mut().take_region() else {
                return Ok(0);
            };
            let result = match result {
                Err(cause) if R::is_memory_refusal(&cause) => return Ok(self.refuse_selection_memory()),
                result => result.map_err(error)?,
            };
            let layer_render::RegionOutput::Mask(result)=result else{return Err("Unexpected mask region capture".into());};
            if result.request_id != job.request.request_id {
                return Err("Unexpected mask region capture".into());
            }
            if let Some(next) = result.next {
                job.request.continue_at(next);
                job.started = false;
                return Ok(0);
            }
            let selection = Selection::pixels(result.pixels)
                .transformed(job.basis)
                .map_err(error)?;
            if job.paint {
                let gesture = self.painted_selections.gestures.front_mut().unwrap();
                gesture.region = None;
                gesture
                    .chunks
                    .push_back((Vec::new(), Some(Arc::new(selection))));
            } else {
                let target = self.painted_selections.gestures.pop_front().unwrap().target;
                self.set_mask_coverage(target, selection)?;
                changed |= regions::DOCUMENT | regions::COMMANDS;
            }
        }
        if self
            .painted_selections
            .gestures
            .front()
            .is_some_and(|g| g.capturing && ((g.unfilled.is_none() && g.snap.is_none()) || !(self.region_tools.busy() || self.region_tools.publishing_edit())))
            && !self.engine.raster_backing_pending()
            && let Some(result) = self.engine.backend_mut().take_selection_paint()
        {
            let gesture = self.painted_selections.gestures.pop_front().unwrap();
            let result = match result {
                Err(cause) if R::is_memory_refusal(&cause) => return Ok(changed | self.refuse_selection_memory()),
                result => result.map_err(error)?,
            };
            if result.request_id != gesture.id {
                return Err("Unexpected selection capture".into());
            }
            if let Some(stroke) = gesture.edge {
                self.engine.backend_mut().cancel_selection_paint();
                if result.changed { self.push_edge_stroke(stroke, Selection::pixels(result.pixels)); } else { self.selection_stroke_left_nothing(); }
            } else if let Some(paint)=gesture.unfilled {
                self.engine.backend_mut().cancel_selection_paint();
                if result.changed {self.enclose_painted_footprint(Selection::pixels(result.pixels),paint);}
            } else if result.changed && gesture.snap.is_none() {
                let selection = Selection::pixels(result.pixels);
                let edit = self
                    .engine
                    .document()
                    .selection_edit(gesture.target, selection)
                    .map_err(error)?;
                self.layer_edit(edit)?;
                changed |= regions::DOCUMENT | regions::COMMANDS;
            } else if let Some(snap) = gesture.snap && result.changed && self.request_snap_selection(Selection::pixels(result.pixels), snap) {
            } else {
                self.engine.backend_mut().cancel_selection_paint();
                self.selection_stroke_left_nothing();
            }
        }
        if let Some(target) = self
            .painted_selections
            .gestures
            .front()
            .filter(|g| g.before.is_none() && (g.snap.is_some() || !self.region_tools.snapping()))
            .map(|g| g.target)
        {
            let front = self.painted_selections.gestures.front().unwrap();
            let before = Arc::new(if front.unfilled.is_some() || front.snap.is_some() || front.edge.is_some() {Selection::empty()}else{self.mask_coverage(target)?});
            self.painted_selections.gestures.front_mut().unwrap().before = Some(before);
        }
        if let Some(gesture) = self
            .painted_selections
            .gestures
            .front_mut()
            .filter(|g| !g.capturing && g.before.is_some())
        {
            if gesture.update.is_none() {
                if gesture.ended && gesture.chunks.is_empty() {
                    gesture.chunks.push_back((Vec::new(), None));
                }
                let finish = gesture.ended && gesture.chunks.len() == 1;
                if let Some((dabs, area)) = gesture.chunks.pop_front() {
                    gesture.update = Some(SelectionPaint {
                        id: gesture.id,
                        before: gesture.before.clone().unwrap(),
                        mode: gesture.mode,
                        opacity: gesture.opacity,
                        gray: gesture.gray,
                        gradient: gesture.gradient.clone(),
                        style: gesture.stroke.style(),
                        dabs,
                        enclosed: area,
                        finish,
                        restart: std::mem::take(&mut gesture.restart),
                    });
                }
            }
            if let Some(update) = gesture.update.as_ref() {
                match self.engine.backend_mut().paint_selection(update) {
                    Ok(true) => {
                        gesture.capturing = update.finish;
                        gesture.update = None;
                    }
                    Ok(false) => {}
                    Err(cause) if R::is_memory_refusal(&cause) => return Ok(changed | self.refuse_selection_memory()),
                    Err(cause) => return Err(error(cause)),
                }
            }
        }
        Ok(changed)
    }
    fn refuse_selection_memory(&mut self) -> u32 {
        self.painted_selections.renderer_replaced();
        self.engine.backend_mut().cancel_selection_paint();
        self.selection_stroke_left_nothing();
        self.raise_message_notice(MessageId::DOCUMENTS_TOO_LARGE_MEMORY);
        regions::COMMANDS
    }
}
