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
    size: f32,
    hardness: f32,
    opacity: f32,
}
impl Default for SelectionBrushOptions {
    fn default() -> Self {
        Self {
            subtract: false,
            pressure_size: false,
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
    pub fn controls(&self, localizer: &Localizer) -> Vec<ToolSetting> {
        self.fields().into_iter()
        .map(|(id, label, value, numeric)| ToolSetting { preview: false,
            id,
            label: localizer.text(label),
            label_id: label,
            value,
            numeric,
            group_id: "",
            group: std::sync::Arc::from(""),
            details: Default::default(),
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
}
struct Gesture {
    unfilled:Option<region_tools::EnclosurePaint>,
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
}
impl<R: CanvasRenderer> UiSession<R> {
    fn selection_paint_brush(&self) -> BrushSnapshot {
        if matches!(self.layer_interaction.tool,LayerCanvasTool::PaintUnfilled {..}) {return SelectionBrushOptions {size:self.region_tools.unfilled_size,..Default::default()}.brush();}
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
        tool.selection_tool() == Some(SelectionTool::Brush) || matches!(tool, LayerCanvasTool::PaintUnfilled {..})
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
        let footprint=unfilled && !self.painted_selections.gestures.is_empty();
        let active = visible && (target.is_some() || self.selection_brush_active() || footprint);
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
            protected: target.is_some() && self.grayscale_masks(),
            saved_protected: self.grayscale_masks(),
        });
        let refined = self.selection_masks.refine.as_ref().and_then(|d| d.preview(target)).cloned();
        let selection = if let Some(target) = target {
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
        self.painted_selections.gestures.pop_back();
        if self.painted_selections.gestures.is_empty() {
            self.engine.backend_mut().cancel_selection_paint();
        }
        true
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
            }else{refused(self.mask_brush_reason())?;}
            let physical_eraser =
                event.tool == ToolKind::Eraser || event.flags.contains(SampleFlags::INVERTED);
            let subtract = !unfilled && (physical_eraser
                || (self.effective_selection_mode() == SelectionMode::Subtract));
            let target = self
                .selection_masks
                .target()
                .unwrap_or(SelectionTarget::Current);
            let mask = self.selection_masks.target().is_some();
            if !mask
                && subtract
                && self.engine.document().working.selection.is_none()
                && self.painted_selections.gestures.is_empty()
            {
                return Ok(());
            }
            self.painted_selections.next_id = self.painted_selections.next_id.wrapping_add(1);
            let id = self.painted_selections.next_id;
            let stroke = SelectionStroke::new(
                id,
                self.selection_paint_brush(),
                self.state.camera.input_transform(),
                self.engine.configured_pressure_curve().clone(),
                (!mask && !unfilled).then_some(
                    6. * self
                        .logical_viewport
                        .map_or(1., |v| self.state.camera.viewport[0] as f32 / v[0]),
                ),
                self.working_symmetry(),
            );
            let paint=unfilled.then(||self.capture_enclosure_paint());
            self.painted_selections.gestures.push_back(Gesture {
                unfilled:paint,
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
                opacity: if mask || unfilled {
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
        let areas = gesture.stroke.push(event, dabs);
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
            .is_some_and(|g| g.capturing && (g.unfilled.is_none() || !(self.region_tools.busy() || self.region_tools.publishing_edit())))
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
            if let Some(paint)=gesture.unfilled {
                self.engine.backend_mut().cancel_selection_paint();
                if result.changed {self.enclose_painted_footprint(Selection::pixels(result.pixels),paint);}
            } else if result.changed {
                let selection = Selection::pixels(result.pixels);
                let edit = self
                    .engine
                    .document()
                    .selection_edit(gesture.target, selection)
                    .map_err(error)?;
                self.layer_edit(edit)?;
                changed |= regions::DOCUMENT | regions::COMMANDS;
            } else {
                self.engine.backend_mut().cancel_selection_paint();
            }
        }
        if let Some(target) = self
            .painted_selections
            .gestures
            .front()
            .filter(|g| g.before.is_none())
            .map(|g| g.target)
        {
            let before = Arc::new(if self.painted_selections.gestures.front().unwrap().unfilled.is_some() {Selection::empty()}else{self.mask_coverage(target)?});
            self.painted_selections.gestures.front_mut().unwrap().before = Some(before);
        }
        if let Some(gesture) = self
            .painted_selections
            .gestures
            .front_mut()
            .filter(|g| !g.capturing)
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
        self.raise_message_notice(MessageId::DOCUMENTS_TOO_LARGE_MEMORY);
        regions::COMMANDS
    }
}
