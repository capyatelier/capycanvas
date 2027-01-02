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
    pub(crate) size: f32,
    pub(crate) hardness: f32,
    pub(crate) opacity: f32,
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
        BrushSnapshot { diameter: (self.size * painted_looks::PAINTED_SHARE).max(1.2), hardness: 1., ..self.brush() }
    }
}
const SNAP_MARKS_CAPACITY: usize = 64;
const SNAP_MAX_STROKES: usize = 32;
const SNAP_MARKS_MAX_BYTES: usize = 8 << 20;

struct SnapGesture {
    adding: bool,
    antialias: bool,
    initial_radius: f32,
    source_mode: RegionSource,
    source: Option<layer_render::RegionSource>,
    source_doc_revision: u64,
    before_version: Option<layer_core::raster::ContentStamp>,
    looks: Option<painted_looks::PaintedLooks>,
    pending_path: Vec<[f32; 2]>,
    pending_discs: Vec<[f32; 3]>,
    asking_id: Option<u64>,
    last_area: Option<Arc<layer_render::PaintArea>>,
    last_area_revision: u64,
}
struct Gesture {
    unfilled:Option<region_tools::EnclosurePaint>,
    edge:Option<refine_edge::EdgeStroke>,
    snap: Option<SnapGesture>,
    key: Option<(u64, u64)>,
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
impl Gesture {
    fn waiting(&self) -> bool {
        self.capturing || self.update.is_some() || self.chunks.is_empty() && self.snap.as_ref().is_some_and(|snap|
            snap.pending_path.is_empty() && snap.pending_discs.is_empty() && snap.looks.as_ref().is_some_and(|looks|
                !looks.has_unseen_area(snap.last_area_revision) && (snap.asking_id.is_some() || !self.ended && looks.has_answer())))
    }
    fn sync_snap_input(&mut self) {
        if let Some(snap) = self.snap.as_mut() && let Some(looks) = snap.looks.as_mut() {
            if !snap.pending_path.is_empty() || !snap.pending_discs.is_empty() {
                looks.paint(&std::mem::take(&mut snap.pending_path), &std::mem::take(&mut snap.pending_discs));
            }
            if self.ended && !looks.is_lifted() { looks.lift(); }
        }
    }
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
    next_look_id: u64,
    last_look_source: Option<layer_render::RegionSource>,
    last_look_previous: Option<layer_core::raster::ContentStamp>,
    gestures: VecDeque<Gesture>,
    marks: VecDeque<(layer_core::raster::ContentStamp, Vec<Arc<painted_looks::PaintedStroke>>)>,
}
impl PaintedSelections {
    pub fn renderer_replaced(&mut self) { self.gestures.clear(); self.last_look_source = None; self.last_look_previous = None; }
    pub fn clear_marks(&mut self) { self.marks.clear(); }
    pub fn busy(&self) -> bool { !self.gestures.is_empty() }
    pub fn has_contact(&self) -> bool { self.gestures.back().is_some_and(|g| !g.ended) }
    pub fn has_ended(&self) -> bool { self.gestures.iter().any(|g| g.ended) }
    pub fn has_snap(&self) -> bool { self.gestures.iter().any(|g| g.snap.is_some()) }
    pub fn snap_lifted(&self) -> bool { self.gestures.iter().any(|g| g.ended && g.snap.is_some()) }
    pub fn marks_for(&self, version: layer_core::raster::ContentVersion) -> Option<Vec<Arc<painted_looks::PaintedStroke>>> {
        let id = version.identity();
        self.marks.iter().rev().find(|(v, _)| *v == id).map(|(_, m)| m.clone())
    }
    pub(super) fn retained_mark_bytes(&self) -> usize {
        let mut seen = std::collections::BTreeSet::new();
        self.marks
            .iter()
            .flat_map(|(_, strokes)| strokes.iter())
            .filter(|stroke| seen.insert(Arc::as_ptr(*stroke) as usize))
            .map(|stroke| std::mem::size_of::<painted_looks::PaintedStroke>() + stroke.heap_bytes())
            .sum()
    }
    pub fn remember_marks(&mut self, version: layer_core::raster::ContentVersion, mut marks: Vec<Arc<painted_looks::PaintedStroke>>) {
        let id = version.identity();
        self.marks.retain(|(v, _)| *v != id);
        let mut newest_bytes: usize = marks.iter().map(|s| std::mem::size_of::<painted_looks::PaintedStroke>() + s.heap_bytes()).sum();
        while marks.len() > 1 && newest_bytes > SNAP_MARKS_MAX_BYTES {
            let dropped = marks.remove(0);
            newest_bytes -= std::mem::size_of::<painted_looks::PaintedStroke>() + dropped.heap_bytes();
        }
        self.marks.push_back((id, marks));
        while self.marks.len() > SNAP_MARKS_CAPACITY || (self.marks.len() > 1 && self.retained_mark_bytes() > SNAP_MARKS_MAX_BYTES) {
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
    pub(super) fn selection_size_value(&self, field: &str) -> f32 {
        match field {
            "selection_brush_size" => self.selection_tools.options.brush.size,
            "unfilled_size" => self.region_tools.unfilled_size,
            refine_edge::EDGE_SIZE => self.region_tools.edge_size,
            _ => 0.0,
        }
    }
    pub(super) fn selection_stroke_brush(&self, field: &'static str, snap: bool, size: Option<f32>) -> BrushSnapshot {
        match field {
            "selection_brush_size" => {
                let mut opts = self.selection_tools.options.brush.clone();
                if let Some(size) = size { opts.size = size; }
                if snap { opts.brush_for_snap() } else { opts.brush() }
            }
            "unfilled_size" => SelectionBrushOptions { size: size.unwrap_or(self.region_tools.unfilled_size), ..Default::default() }.brush(),
            refine_edge::EDGE_SIZE => SelectionBrushOptions { size: size.unwrap_or(self.region_tools.edge_size), ..Default::default() }.brush(),
            _ => self.selection_paint_brush(),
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
            key: None,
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
        if self.snap_selection_active() && self.withdraw_waiting_contact() { return true; }
        if !lassos && !self.refining_edge() && !self.painted_selections.has_snap() { return false; }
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
    pub(super) fn clear_look(&mut self) {
        self.painted_selections.last_look_previous = None;
        if self.painted_selections.last_look_source.take().is_some() { self.engine.backend_mut().prepare_look(None); }
    }
    pub(super) fn sync_look_retention(&mut self) {
        if self.painted_selections.has_snap() { return; }
        let source = self.snap_selection_active().then(|| self.snap_reading_source()).flatten();
        let same_source = source.as_ref().zip(self.painted_selections.last_look_source.as_ref()).is_some_and(|(cur, last)| last.same_content(cur));
        let sel_stamp = self.engine.document().working.selection.as_ref().map(|s| s.content_version().identity());
        if same_source && (sel_stamp == self.painted_selections.last_look_previous || sel_stamp.is_none()) {
            if sel_stamp.is_none() { self.painted_selections.last_look_previous = None; }
            return;
        }
        if !same_source { self.clear_look(); }
        let extent = self.engine.document().composition().size;
        let moving = self.animating_view() || self.interaction.axes.active() || self.interaction.pointer.is_some_and(|p| p.navigation.is_some())
            || self.touch.is_active() || self.navigator_drag.is_some() || self.workspace_interaction_active() || self.workspace_transition;
        if let Some(source) = source && !self.painted_selections.busy() && !self.paint_contact_busy() && !self.region_tools.busy()
            && !moving && self.engine.backend().object_weights_loaded() && self.engine.backend().snap_selection_available(extent)
        {
            self.painted_selections.next_look_id = self.painted_selections.next_look_id.wrapping_add(1);
            let previous = self.engine.document().working.selection.clone().map(Arc::new);
            let req = layer_render::LookRequest { id: self.painted_selections.next_look_id, stroke: 0, source: source.clone(), region: [0, 0, extent[0], extent[1]], side: painted_looks::PAGE_INPUT, points: [].into(), marks: [].into(), previous };
            self.painted_selections.last_look_source = Some(source);
            self.painted_selections.last_look_previous = sel_stamp;
            self.engine.backend_mut().prepare_look(Some(&req));
        }
    }
    pub(super) fn fail_snap_strokes(&mut self, notice: Option<MessageId>) -> u32 {
        if self.painted_selections.gestures.front().is_some_and(|g| g.snap.is_some()) {
            self.engine.backend_mut().cancel_selection_paint();
        }
        if self.live_stroke.is_some_and(|s| s.meta.snap) { self.clear_selection_live_stroke(); }
        let before = self.painted_selections.gestures.len();
        self.painted_selections.gestures.retain(|g| g.snap.is_none());
        let removed = before - self.painted_selections.gestures.len();
        for _ in 0..removed { self.selection_stroke_left_nothing(); }
        if removed == 0 { return 0; }
        self.clear_look();
        if let Some(reason) = notice { self.raise_message_notice(reason); regions::COMMANDS } else { 0 }
    }
    fn abandon_front_snap_stroke(&mut self, notice: Option<MessageId>) {
        if let Some(dropped) = self.painted_selections.gestures.pop_front() {
            if let Some(key) = dropped.key { self.end_live_stroke_key(key); }
            self.engine.backend_mut().cancel_selection_paint();
            if dropped.before.is_some() { self.clear_look(); }
            self.selection_stroke_left_nothing();
            if let Some(reason) = notice { self.raise_message_notice(reason); }
        }
    }
    fn drop_last_selection_stroke(&mut self) {
        let was_only = self.painted_selections.gestures.len() == 1;
        let dropped = self.painted_selections.gestures.pop_back();
        if let Some(key) = dropped.as_ref().and_then(|g| g.key) { self.end_live_stroke_key(key); }
        if was_only {
            self.engine.backend_mut().cancel_selection_paint();
            if dropped.is_some_and(|g| g.snap.is_some()) { self.clear_look(); }
        }
    }
    pub(super) fn painting_selection(&self) -> bool {
        self.painted_selections.busy() || self.region_tools.lines.waiting() || self.edge_strokes_waiting() > 0
    }
    pub(super) fn selection_brush_pen(&mut self, event: PenEvent) -> Result<(), String> {
        self.selection_brush_pen_with(event, None, None)
    }
    pub(super) fn selection_brush_pen_with(
        &mut self,
        event: PenEvent,
        start: Option<&deferred_edits::CapturedBrushStart>,
        ink: Option<layer_core::StrokeInk>,
    ) -> Result<(), String> {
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
            let field = deferred_edits::selection_ink_field(self.layer_interaction.tool, mask);
            let mask_paint = deferred_edits::paints_selection_mask(self.layer_interaction.tool, mask);
            let matched_start = start.filter(|bs| bs.selection_meta.is_some_and(|m| m.selection_field == field && m.snap == snap));
            let raw_size = matched_start.and_then(|bs| bs.selection_size).or_else(|| field.map(|f| self.selection_size_value(f)));
            let mut brush = if let Some(bs) = matched_start {
                bs.brush.clone()
            } else if snap {
                self.selection_tools.options.brush.brush_for_snap()
            } else {
                self.selection_paint_brush()
            };
            let mask_target = mask_paint.then_some((self.state.brush.preset, self.is_erasing()));
            if mask_paint && let Some(bs) = start.filter(|bs| deferred_edits::paints_selection_mask(bs.canvas_tool, bs.selection_mask) && Some((bs.preset, bs.brush_tool == Tool::Eraser)) == mask_target) {
                (brush.diameter, brush.flow) = (bs.brush.diameter, bs.brush.flow);
                if brush.execution != layer_core::BrushExecution::Watercolor && bs.brush.execution != layer_core::BrushExecution::Watercolor {
                    if brush.supports_live_hardness() && bs.brush.supports_live_hardness() { brush.hardness = bs.brush.hardness; }
                    (brush.aspect, brush.angle_radians) = (bs.brush.aspect, bs.brush.angle_radians);
                    if brush.is_stamp() && bs.brush.is_stamp() {
                        (brush.path.jitter_along, brush.path.jitter_across, brush.path.shift, brush.mappings) = (bs.brush.path.jitter_along, bs.brush.path.jitter_across, bs.brush.path.shift, bs.brush.mappings.clone());
                    }
                }
            }
            let mask_ink = mask_paint.then(|| layer_core::StrokeInk::from_brush(&brush));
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
                (!snap).then(|| self.working_symmetry()).flatten(),
            );
            let paint=unfilled.then(||self.capture_enclosure_paint());
            let snap_gesture = snap.then(|| SnapGesture {
                adding: !subtract, antialias: self.selection_tools.options.antialias,
                initial_radius: raw_size.unwrap_or(self.selection_tools.options.brush.size) * 0.5,
                source_mode: self.region_tools.source[0], source: None, source_doc_revision: 0,
                before_version: None, looks: None, pending_path: Vec::new(), pending_discs: Vec::new(),
                asking_id: None, last_area: None, last_area_revision: 0,
            });
            self.painted_selections.gestures.push_back(Gesture {
                unfilled:paint,
                edge,
                snap: snap_gesture,
                key: (field.is_some() || mask_paint).then_some((event.device_id, event.sequence)),
                id,
                owner:self.engine.document().owner,
                target,
                mode: if mask {
                    SelectionPaintMode::Gray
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
            if let (Some(field), Some(raw_size)) = (field, raw_size) {
                self.confirm_selection_paint(&event, None, deferred_edits::StrokeInkMeta::for_selection(field, snap), deferred_edits::selection_seed_ink(raw_size));
            } else if let Some(seed) = mask_ink {
                self.confirm_selection_paint(&event, mask_target, deferred_edits::StrokeInkMeta::for_mask(), seed);
            }
        }
        let transform = self.state.camera.input_transform();
        let doc_pos = transform.map(event.surface_position);
        let matched_live = self.painted_selections.gestures.back().filter(|g| !g.ended)
            .is_some_and(|g| g.key.is_some_and(|k| self.live_stroke.is_some_and(|s| s.key == k && s.meta.is_selection())));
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
        gesture.stroke.set_transform(transform);
        let sample_ink = (matches!(event.phase, PenPhase::Move | PenPhase::Up) && matched_live)
            .then_some(ink).flatten()
            .map(|mut v| {
                if gesture.snap.is_some() { v.diameter = (v.diameter * painted_looks::PAINTED_SHARE).max(1.2); v.tip = Default::default(); }
                v
            });
        let areas = gesture.stroke.push_with_ink(event, dabs, sample_ink);
        if let Some(snap) = &mut gesture.snap
            && matches!(event.phase, PenPhase::Down | PenPhase::Move | PenPhase::Up)
            && doc_pos.x.is_finite() && doc_pos.y.is_finite()
        {
            let pt = [doc_pos.x, doc_pos.y];
            if snap.pending_path.last().is_none_or(|last| (last[0] - pt[0]).hypot(last[1] - pt[1]) > 1e-4) {
                snap.pending_path.push(pt);
            }
            for dab in &dabs[before_dabs..] {
                snap.pending_discs.push([dab.center.x, dab.center.y, dab.radii[0].max(dab.radii[1])]);
            }
            if event.phase == PenPhase::Down && dabs.len() == before_dabs {
                snap.pending_discs.push([pt[0], pt[1], (snap.initial_radius * painted_looks::PAINTED_SHARE).max(0.6)]);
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
    pub(super) fn painted_selections_runnable(&self) -> bool {
        self.painted_selections.gestures.front().is_some_and(|gesture| !gesture.waiting()
            || self.snap_waited_on() && gesture.snap.as_ref().and_then(|snap| snap.looks.as_ref()).is_some_and(painted_looks::PaintedLooks::asks_last_look))
    }
    fn snap_waited_on(&self) -> bool {
        self.painted_selections.gestures.len() > 1
            || self.deferred_edits.iter().any(|edit| !self.deferred_edit_retired(edit))
            || self.is_closing_document()
            || self.files.pending.is_some()
            || self.switch_contacts.request.strong_count() > 0
            || self.drawing_switch_pending
            || self.workspace_transition
    }
    fn snap_source_current(&self, snap: &SnapGesture) -> bool {
        let doc = self.engine.document();
        if doc.working.selection.as_ref().map(|s| s.content_version().identity()) != snap.before_version { return false; }
        let Some(source) = &snap.source else { return true; };
        (doc.revision == snap.source_doc_revision && self.region_tools.source[0] == snap.source_mode)
            || self.snap_reading_source_for(snap.source_mode).is_some_and(|cur| source.same_content(&cur))
    }
    pub(super) fn poll_selection_paint(&mut self) -> Result<u32, String> {
        let mut changed = 0;
        if self.painted_selections.gestures.front().is_some_and(|g| g.owner != self.engine.document().owner) {
            self.clear_look();
            self.painted_selections.renderer_replaced();
            self.clear_selection_live_stroke();
            self.engine.backend_mut().cancel_selection_paint();
            return Ok(0);
        }
        if self.engine.backend_mut().take_object_weights_failure() { changed |= self.fail_selection_model_load(); }
        let waited = self.snap_waited_on();
        if let Some(front) = self.painted_selections.gestures.front_mut().filter(|g| !g.capturing) {
            front.sync_snap_input();
            if waited && let Some(snap) = front.snap.as_mut() && let Some(looks) = snap.looks.as_mut().filter(|l| l.asks_last_look()) {
                looks.skip_last_look();
                snap.asking_id = None;
            }
        }
        while let Some(look) = self.engine.backend_mut().take_look() {
            let Some(snap) = self.painted_selections.gestures.front_mut().and_then(|g| g.snap.as_mut().filter(|s| s.asking_id == Some(look.id))) else { continue; };
            snap.asking_id = None;
            if let Some(answer) = painted_looks::Answer::from_look(&look) {
                if let Some(looks) = snap.looks.as_mut() { looks.answer(answer); }
            } else if !snap.looks.as_mut().is_some_and(painted_looks::PaintedLooks::refuse_asking) {
                let reason = if !self.engine.backend().snap_selection_available(self.engine.document().composition().size) {
                    MessageId::COMMANDS_SELECTION_SNAP_UNAVAILABLE
                } else {
                    MessageId::DOCUMENTS_TOO_LARGE_MEMORY
                };
                self.abandon_front_snap_stroke(Some(reason));
                changed |= regions::COMMANDS;
            }
        }
        if let Some(job) = self
            .painted_selections
            .gestures
            .front_mut()
            .and_then(|g| g.region.as_mut())
        {
            if !job.started {
                match self.engine.backend_mut().request_region(layer_render::RegionTask::Mask(job.request.clone())) {
                    Ok(started) => job.started = started,
                    Err(cause) if R::is_renderer_unavailable(&cause) => return Err(error(cause)),
                    Err(cause) => return Ok(changed | self.retire_selection_error(cause)),
                }
                return Ok(changed);
            }
            if !job.paint && self.engine.raster_backing_pending() { return Ok(changed); }
            let Some(result) = self.engine.backend_mut().take_region() else {
                return Ok(changed);
            };
            let result = match result {
                Ok(result) => result,
                Err(cause) if R::is_renderer_unavailable(&cause) => return Err(error(cause)),
                Err(cause) => return Ok(changed | self.retire_selection_error(cause)),
            };
            let layer_render::RegionOutput::Mask(result)=result else{return Err("Unexpected mask region capture".into());};
            if result.request_id != job.request.request_id {
                return Err("Unexpected mask region capture".into());
            }
            if let Some(next) = result.next {
                job.request.continue_at(next);
                job.started = false;
                return Ok(changed);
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
            .is_some_and(|g| g.capturing && (g.unfilled.is_none() || !(self.region_tools.busy() || self.region_tools.publishing_edit())))
            && !self.engine.raster_backing_pending()
            && let Some(result) = self.engine.backend_mut().take_selection_paint()
        {
            let result = match result {
                Ok(result) => result,
                Err(cause) if R::is_renderer_unavailable(&cause) => return Err(error(cause)),
                Err(cause) => return Ok(changed | self.retire_selection_error(cause)),
            };
            let gesture = self.painted_selections.gestures.pop_front().unwrap();
            if result.request_id != gesture.id {
                return Err("Unexpected selection capture".into());
            }
            let snap_valid = gesture.snap.as_ref().is_none_or(|snap| self.snap_source_current(snap));
            if !snap_valid {
                self.engine.backend_mut().cancel_selection_paint();
                self.clear_look();
                self.selection_stroke_left_nothing();
            } else if let Some(stroke) = gesture.edge {
                self.engine.backend_mut().cancel_selection_paint();
                if result.changed { self.push_edge_stroke(stroke, Selection::pixels(result.pixels)); } else { self.selection_stroke_left_nothing(); }
            } else if let Some(paint)=gesture.unfilled {
                self.engine.backend_mut().cancel_selection_paint();
                if result.changed {self.enclose_painted_footprint(Selection::pixels(result.pixels),paint);}
            } else if result.changed {
                let selection = Selection::pixels(result.pixels);
                let version = selection.content_version();
                let edit = self
                    .engine
                    .document()
                    .selection_edit(gesture.target, selection)
                    .map_err(error)?;
                self.layer_changed_edit(edit)?;
                if let Some(snap) = gesture.snap && let Some(looks) = snap.looks {
                    let mut strokes = looks.into_strokes();
                    if strokes.len() > SNAP_MAX_STROKES {
                        strokes.drain(..strokes.len() - SNAP_MAX_STROKES);
                    }
                    self.painted_selections.remember_marks(version, strokes);
                }
                changed |= regions::DOCUMENT | regions::COMMANDS;
            } else {
                self.engine.backend_mut().cancel_selection_paint();
                self.selection_stroke_left_nothing();
            }
        }
        if let Some(front) = self.painted_selections.gestures.front() && front.before.is_some() && let Some(snap) = &front.snap {
            if !self.snap_source_current(snap) {
                self.abandon_front_snap_stroke(None);
            } else if let Some(snap) = self.painted_selections.gestures.front_mut().and_then(|g| g.snap.as_mut()) {
                snap.source_doc_revision = self.engine.document().revision;
            }
        }
        if self.painted_selections.gestures.front().is_some_and(|g| g.before.is_none()) {
            let (target, source_mode, footprint) = {
                let f = self.painted_selections.gestures.front().unwrap();
                (f.target, f.snap.as_ref().map(|s| s.source_mode), f.unfilled.is_some() || f.edge.is_some())
            };
            if let Some(mode) = source_mode {
                let extent = self.engine.document().composition().size;
                let first_on_page = {
                    let front = self.painted_selections.gestures.front_mut().unwrap();
                    let snap = front.snap.as_mut().unwrap();
                    match snap.pending_discs.iter().position(|&d| painted_looks::disc_hits_page(d, extent)) {
                        Some(index) => Some(index),
                        None => {
                            snap.pending_discs.clear();
                            if snap.pending_path.len() > 1 {
                                let last = *snap.pending_path.last().unwrap();
                                snap.pending_path.clear();
                                snap.pending_path.push(last);
                            }
                            front.chunks.clear();
                            None
                        }
                    }
                };
                let Some(first_index) = first_on_page else {
                    if self.painted_selections.gestures.front().is_some_and(|g| g.ended) {
                        self.abandon_front_snap_stroke(None);
                    }
                    return Ok(changed);
                };
                if !self.engine.backend().snap_selection_available(extent) {
                    let reason = self.snap_refusal().unwrap_or(MessageId::DOCUMENTS_TOO_LARGE_MEMORY);
                    self.abandon_front_snap_stroke(Some(reason));
                    changed |= regions::COMMANDS;
                } else if let Some(source) = self.snap_reading_source_for(mode) {
                    let _ = self.engine.backend_mut().take_object_weights_failure();
                    self.region_tools.selection_model_failed = false;
                    self.ensure_selection_model_requested();
                    let before = Arc::new(self.mask_coverage(target)?);
                    let doc = self.engine.document();
                    let (doc_rev, before_version) = (doc.revision, doc.working.selection.as_ref().map(|s| s.content_version().identity()));
                    let starts_empty = doc.working.selection.is_none();
                    let earlier = doc.working.selection.as_ref().and_then(|s| self.painted_selections.marks_for(s.content_version())).unwrap_or_default();
                    let front = self.painted_selections.gestures.front_mut().unwrap();
                    front.before = Some(before);
                    let snap = front.snap.as_mut().unwrap();
                    (snap.source, snap.source_doc_revision, snap.before_version) = (Some(source), doc_rev, before_version);
                    let first_disc = snap.pending_discs[first_index];
                    snap.pending_discs.drain(..=first_index);
                    let mut looks = painted_looks::PaintedLooks::begin(extent, earlier, snap.adding, first_disc).starting_empty(starts_empty);
                    if !snap.pending_path.is_empty() { looks.move_to(snap.pending_path.remove(0)); }
                    snap.looks = Some(looks);
                } else {
                    if self.lines_from(mode) == RegionSource::Reference { self.notify_missing_reference(); }
                    self.abandon_front_snap_stroke(None);
                    return Ok(changed | regions::COMMANDS);
                }
            } else {
                let before = Arc::new(if footprint { Selection::empty() } else { self.mask_coverage(target)? });
                self.painted_selections.gestures.front_mut().unwrap().before = Some(before);
            }
        }
        if self.painted_selections.gestures.front().is_some_and(|g| !g.capturing && g.before.is_some() && g.snap.is_some()) {
            let weights_loaded = self.engine.backend().object_weights_loaded();
            let waited = self.snap_waited_on();
            let front = self.painted_selections.gestures.front_mut().unwrap();
            front.sync_snap_input();
            let snap = front.snap.as_mut().unwrap();
            let looks = snap.looks.as_mut().unwrap();
            if waited { looks.skip_last_look(); }
            if looks.settled() {
                snap.asking_id = None;
            } else if weights_loaded && snap.asking_id.is_none() && let Some(question) = looks.next_question() {
                self.painted_selections.next_look_id = self.painted_selections.next_look_id.wrapping_add(1);
                let id = self.painted_selections.next_look_id;
                snap.asking_id = Some(id);
                let stroke = front.id;
                let previous_sel = self.engine.document().working.selection.clone().map(Arc::new);
                let req = question.into_request(id, stroke, snap.source.clone().unwrap(), previous_sel);
                self.painted_selections.last_look_source = Some(req.source.clone());
                self.painted_selections.last_look_previous = req.previous.as_ref().map(|s| s.content_version().identity());
                self.engine.backend_mut().prepare_look(Some(&req));
            }
        }
        if let Some(gesture) = self.painted_selections.gestures.front_mut().filter(|g| !g.capturing && g.before.is_some()) {
            if gesture.update.is_none() {
                let ready_end = gesture.snap.as_ref().map_or(gesture.ended, |snap| snap.looks.as_ref().unwrap().settled());
                let finish = ready_end && gesture.chunks.len() <= 1;
                let area_changed = !finish && gesture.snap.as_mut().is_some_and(|snap| {
                    snap.looks.as_mut().unwrap().live_area_if_changed(&mut snap.last_area_revision).map(|live| { snap.last_area = Some(live); }).is_some()
                });
                if (ready_end || area_changed) && gesture.chunks.is_empty() { gesture.chunks.push_back((Vec::new(), None)); }
                if let Some((dabs, enclosed)) = gesture.chunks.pop_front() {
                    let area = gesture.snap.as_mut().and_then(|snap| {
                        if finish { snap.looks.as_mut().unwrap().settle_area(snap.source.clone().unwrap(), snap.antialias) } else { snap.last_area.clone() }
                    });
                    gesture.update = Some(SelectionPaint {
                        id: gesture.id, before: gesture.before.clone().unwrap(), mode: gesture.mode,
                        opacity: gesture.opacity, gray: gesture.gray, gradient: gesture.gradient.clone(),
                        style: gesture.stroke.style(), dabs,
                        enclosed: if gesture.snap.is_some() { None } else { enclosed },
                        area, finish, restart: std::mem::take(&mut gesture.restart),
                    });
                }
            }
            if let Some(update) = gesture.update.as_ref() {
                match self.engine.backend_mut().paint_selection(update) {
                    Ok(true) => { gesture.capturing = update.finish; gesture.update = None; }
                    Ok(false) => {}
                    Err(cause) if R::is_renderer_unavailable(&cause) => return Err(error(cause)),
                    Err(cause) => return Ok(changed | self.retire_selection_error(cause)),
                }
            }
        }
        Ok(changed)
    }
    fn retire_selection_error(&mut self, cause: R::Error) -> u32 {
        if let Some(key) = self.painted_selections.gestures.pop_front().and_then(|g| g.key) { self.end_live_stroke_key(key); }
        self.engine.backend_mut().cancel_selection_paint();
        self.clear_look();
        self.selection_stroke_left_nothing();
        if R::is_memory_refusal(&cause) {
            self.raise_message_notice(MessageId::DOCUMENTS_TOO_LARGE_MEMORY);
        } else {
            self.notify(error(cause));
        }
        regions::COMMANDS
    }
}
