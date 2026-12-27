use super::*;
use super::{filter_trial::ScenePreviewOwner, selection_pixels, transform_steps::Steps};
use layer_core::{
    EffectInstance, EffectValue, SceneSnapshot, Selection, SelectionMode, SelectionTarget,
    authored::{Artwork, EffectApplication, Occurrence, OccurrenceContent, PortableId, SceneScope, SourceTarget, Stack},
    color::{RgbColor, RgbSpace},
    raster::RasterRevision,
};
use layer_render::{ModifyStep, RefineEdgeRequest, RegionRequest, RegionSource, RegionTask, SelectionModify, SelectionRefinement};
use std::{collections::VecDeque, sync::Arc};

pub(super) const EDGE_WIDTH: &str = "refine_edge_width";
pub(super) const EDGE_SIZE: &str = "refine_edge_size";
const MAX_WIDTH: f64 = 100.;
const PREVIEW_TAG: u64 = 1 << 62;
const STEP_BYTES: usize = 512 << 20;
const ROUGH_RESULT_HOLD_NS: u64 = 300_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum EdgeStroke {
    #[default]
    Refine,
    Keep,
    Remove,
    Restore,
}
impl EdgeStroke {
    pub const COMMANDS: [CommandId; 3] = [CommandId::EdgeRefine, CommandId::EdgeKeep, CommandId::EdgeRemove];
    pub fn command(self) -> CommandId {
        match self {
            Self::Refine | Self::Restore => CommandId::EdgeRefine,
            Self::Keep => CommandId::EdgeKeep,
            Self::Remove => CommandId::EdgeRemove,
        }
    }
    fn of(command: CommandId) -> Option<Self> {
        [Self::Refine, Self::Keep, Self::Remove].into_iter().find(|stroke| stroke.command() == command)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EdgeView {
    Original,
    Overlay,
    Below,
    Black,
    White,
    Mask,
}
impl EdgeView {
    pub const ALL: [Self; 6] = [Self::Original, Self::Overlay, Self::Below, Self::Black, Self::White, Self::Mask];
    pub fn command(self) -> CommandId {
        match self {
            Self::Original => CommandId::EdgeViewOriginal,
            Self::Overlay => CommandId::EdgeViewOverlay,
            Self::Below => CommandId::EdgeViewBelow,
            Self::Black => CommandId::EdgeViewBlack,
            Self::White => CommandId::EdgeViewWhite,
            Self::Mask => CommandId::EdgeViewMask,
        }
    }
    fn of(command: CommandId) -> Option<Self> {
        Self::ALL.into_iter().find(|view| view.command() == command)
    }
}

#[derive(Clone, Copy)]
enum Area {
    Original,
    Opening,
    Held,
    Refined,
    Closed,
    Ring,
    Open,
    Stroke,
    Spot,
}
#[derive(Clone, Copy)]
enum AreaJob {
    Ring,
    Combine(Area, Area, SelectionMode, Area),
}
#[derive(Clone, Default)]
struct EdgeStep {
    width: i32,
    stale: bool,
    areas: [Option<Arc<Selection>>; 9],
}
impl EdgeStep {
    fn get(&self, area: Area) -> Option<&Arc<Selection>> {
        self.areas[area as usize].as_ref()
    }
    fn bytes_added(&self, next: &Self) -> usize {
        self.areas.iter().zip(&next.areas).map(|(before, area)| match area.as_ref().map(|area| &area.shape) {
            Some(layer_core::SelectionShape::Pixels(pixels)) if before.as_ref().is_none_or(|before| !Arc::ptr_eq(before, area.as_ref().unwrap())) => pixels.words().len() * 4,
            _ => 0,
        }).sum()
    }
    fn stroke_jobs(&self, stroke: EdgeStroke) -> Vec<AreaJob> {
        use {Area::*, AreaJob::Combine, SelectionMode::*};
        match stroke {
            EdgeStroke::Refine => vec![Combine(Refined, Refined, Add, Stroke)],
            EdgeStroke::Keep => vec![Combine(Opening, Opening, Add, Stroke), Combine(Held, Held, Add, Stroke)],
            EdgeStroke::Remove => vec![Combine(Opening, Opening, Subtract, Stroke), Combine(Held, Held, Add, Stroke)],
            EdgeStroke::Restore => {
                let mut jobs = vec![Combine(Refined, Refined, Subtract, Stroke), Combine(Closed, Closed, Add, Stroke)];
                if self.get(Held).is_some() {
                    jobs.extend([
                        Combine(Spot, Stroke, Subtract, Original),
                        Combine(Opening, Opening, Subtract, Spot),
                        Combine(Spot, Stroke, Intersect, Original),
                        Combine(Opening, Opening, Add, Spot),
                        Combine(Held, Held, Subtract, Stroke),
                    ]);
                }
                jobs
            }
        }
    }
    const OPEN_JOBS: [AreaJob; 3] = {
        use {Area::*, AreaJob::Combine, SelectionMode::*};
        [Combine(Open, Ring, Subtract, Closed), Combine(Open, Open, Add, Refined), Combine(Open, Open, Subtract, Held)]
    };
    fn resolve(&self, job: AreaJob) -> Result<Option<Arc<Selection>>, Box<RegionRequest>> {
        let (source, selection) = match job {
            AreaJob::Ring => {
                let Some(original) = self.get(Area::Original).filter(|_| self.width > 0) else { return Ok(None) };
                let steps = vec![
                    ModifyStep { resize: self.width, ..Default::default() },
                    ModifyStep { resize: -(self.width + 2) / 3, subtract: true, keep_canvas_edges: true, ..Default::default() },
                ];
                (RegionSource::Modify(Arc::new(SelectionModify { selection: original.clone(), steps, preview: None })), None)
            }
            AreaJob::Combine(_, left, mode, right) => match (self.get(left), self.get(right)) {
                (None, right) => return Ok(right.filter(|_| mode == SelectionMode::Add).cloned()),
                (left, None) => return Ok(left.filter(|_| mode != SelectionMode::Intersect).cloned()),
                (Some(left), Some(right)) => (RegionSource::Selection(right.clone()), Some(SelectionRefinement {
                    resize: 0, mode, antialias: true, feather: 0., previous: Some(left.clone()),
                    source_to_document: layer_core::Affine::IDENTITY, keep_canvas_edges: false,
                })),
            },
        };
        Err(Box::new(RegionRequest { trail: None, fill_areas: None, colour_mode: Default::default(), fill: None, reference_count: None, paper: None,
            enclosure: None, request_id: 0, contiguous: false, source, position: [0; 2], tolerance: 0., refinement: Default::default(),
            limit: None, selection }))
    }
    fn settle(&mut self, job: AreaJob, value: Option<Arc<Selection>>) {
        let into = match job { AreaJob::Ring => Area::Ring, AreaJob::Combine(into, ..) => into };
        self.areas[into as usize] = value;
    }
}

struct EdgeResult {
    coverage: Arc<Selection>,
    colors: Option<RasterRevision>,
}
enum Solve {
    Needed,
    Running { rough_from: u64 },
    Rough { rough_from: u64, held: Option<EdgeResult> },
    Finished,
}
pub(super) struct EdgeSession {
    previous: LayerCanvasTool,
    target: SelectionTarget,
    source: Option<OccurrenceHandle>,
    picture: (Arc<SceneSnapshot>, SceneScope),
    pub brush: EdgeStroke,
    pub view: EdgeView,
    pub fringe: bool,
    width: i32,
    steps: Steps<EdgeStep>,
    now: EdgeStep,
    jobs: VecDeque<AreaJob>,
    unrecorded: bool,
    strokes: VecDeque<(EdgeStroke, Arc<Selection>)>,
    result: EdgeResult,
    solve: Solve,
    pub applying: bool,
    shown: Option<u64>,
    views: u64,
}
impl EdgeSession {
    pub fn previous(&self) -> LayerCanvasTool {
        self.previous
    }
    fn start(&mut self, jobs: Vec<AreaJob>) {
        self.jobs = jobs.into_iter().chain(EdgeStep::OPEN_JOBS).collect();
        self.solve = Solve::Needed;
    }
    fn go_to(&mut self, step: EdgeStep) {
        self.width = step.width;
        self.now = step;
        self.jobs.clear();
        self.unrecorded = false;
        self.solve = Solve::Needed;
    }
    fn settled(&self) -> bool {
        matches!(self.solve, Solve::Finished) && self.strokes_waiting() == 0 && self.width == self.now.width && !self.now.stale
    }
    fn strokes_waiting(&self) -> usize {
        self.strokes.len() + usize::from(self.unrecorded)
    }
    fn width_dragged(&self) -> bool {
        self.steps.current().is_some_and(|step| step.width != self.width)
    }
    fn outdated(&self) -> bool {
        match self.solve {
            Solve::Running { .. } => !self.strokes.is_empty(),
            Solve::Rough { .. } => !self.strokes.is_empty() || self.width != self.now.width,
            Solve::Needed | Solve::Finished => false,
        }
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn refining_edge(&self) -> bool {
        self.operation.edge.is_some()
    }
    fn edge_source(&self) -> Option<OccurrenceHandle> {
        let doc = self.engine.document();
        let layer = if self.selection_masks.target().is_some() { self.selection_masks.artwork() } else { doc.active_alone() };
        layer.filter(|&h| matches!(doc.scene().source_target(h), Some(SourceTarget::Paint(_))) || doc.scene().holds_objects(h))
    }
    pub(super) fn begin_refine_edge(&mut self) -> Result<(), String> {
        self.require_document_idle()?;
        if self.refining_edge() { return Ok(()); }
        refused(self.refine_refusal())?;
        if !self.engine.backend().region_fits(self.engine.document().composition().size) { return Err(crate::DRAWING_MEMORY_EXCEEDED.into()); }
        let target = self.selection_masks.target().unwrap_or(SelectionTarget::Current);
        let original = Arc::new(self.mask_coverage(target)?);
        let source = self.edge_source();
        self.cancel_layer_gesture()?;
        let doc = self.engine.document();
        let scope = source.map_or(SceneScope::All, |h| doc.scene().source_target(h).map_or(SceneScope::RawObjects(h), SceneScope::Raw));
        let mut now = EdgeStep::default();
        now.areas[Area::Original as usize] = Some(original.clone());
        now.areas[Area::Opening as usize] = Some(original.clone());
        let mut steps = Steps::default();
        steps.seed(now.clone());
        self.operation.serial = self.operation.serial.wrapping_add(1);
        self.operation.edge = Some(EdgeSession {
            previous: self.layer_interaction.tool,
            target,
            source,
            picture: (doc.snapshot(), scope),
            brush: EdgeStroke::Refine,
            view: if source.is_some() { EdgeView::Below } else { EdgeView::Overlay },
            fringe: false,
            width: 0,
            steps,
            now,
            jobs: VecDeque::new(),
            unrecorded: false,
            strokes: VecDeque::new(),
            result: EdgeResult { coverage: original, colors: None },
            solve: Solve::Finished,
            applying: false,
            shown: None,
            views: 0,
        });
        self.show_mode_tool(LayerCanvasTool::RefineEdge);
        self.refresh_tools();
        Ok(())
    }

    pub(super) fn finish_refine_edge(&mut self, apply: bool) -> Result<(), String> {
        if apply { self.reconcile_refine_edge(); } else { self.discard_mode_actions(); self.cancel_conversion(); }
        let busy = self.painted_selections.busy() || self.conversion_busy();
        let Some(edge) = &mut self.operation.edge else { return Ok(()) };
        if apply {
            edge.applying = true;
            if busy || !edge.settled() { return Ok(()); }
            let (target, coverage, colors, source) = (edge.target, edge.result.coverage.clone(), edge.result.colors.clone(), edge.source);
            let unchanged = edge.steps.current().and_then(|step| step.get(Area::Original)).is_some_and(|original| Arc::ptr_eq(original, &coverage));
            let applied = match source.filter(|_| edge.fringe) {
                Some(source) => self.masked_copy(source, &coverage, colors.as_ref()),
                None if unchanged => Ok(()),
                None => self.set_mask_coverage(target, (*coverage).clone()),
            };
            if let Err(cause) = applied { self.keep_refine_edge(); return Err(cause); }
            if self.conversion_busy() { return Ok(()); }
        }
        self.close_refine_edge();
        Ok(())
    }
    pub(super) fn keep_refine_edge(&mut self) {
        let Some(edge) = &mut self.operation.edge else { return };
        edge.applying = false;
        self.discard_mode_actions();
    }
    pub(super) fn close_refine_edge(&mut self) {
        let Some(edge) = self.operation.edge.take() else { return };
        if self.region_tools.requesting() { self.abandon_region(); }
        if self.painted_selections.busy() {
            self.painted_selections.renderer_replaced();
            self.engine.backend_mut().cancel_selection_paint();
        }
        self.hide_edge_view();
        self.show_mode_tool(edge.previous);
        self.operation.changed = true;
        self.sync_selection_overlay();
        self.refresh_tools();
    }
    pub(super) fn applying_edge(&self) -> bool {
        self.operation.edge.as_ref().is_some_and(|edge| edge.applying)
    }
    pub(super) fn edge_apply_pending(&self) -> bool {
        self.applying_edge() || self.queued_edge_apply().is_some()
    }
    pub(super) fn stop_edge_apply(&mut self) -> bool {
        let applying = self.applying_edge().then_some(0);
        let Some(from) = applying.or_else(|| self.queued_edge_apply()) else { return false };
        self.discard_deferred_from(from);
        if let Some(edge) = &mut self.operation.edge { edge.applying = false; }
        self.cancel_conversion();
        self.refresh_tools();
        true
    }
    pub(super) fn reconcile_refine_edge(&mut self) {
        let doc = self.engine.document();
        if self.operation.edge.as_ref().is_none_or(|edge| (edge.picture.0.owner, edge.picture.0.revision) == (doc.owner, doc.revision)) { return; }
        let _ = self.finish_refine_edge(false);
        self.raise_message_notice(MessageId::COMMANDS_REFINE_EDGE_PICTURE_CHANGED);
    }

    pub(super) fn edge_command(&mut self, command: CommandId) -> Result<(), String> {
        self.require_idle()?;
        if command == CommandId::EdgeRemoveFringe { refused(self.edge_fringe_refusal())?; }
        let closed = self.localization().text(MessageId::COMMANDS_REFINE_EDGE_FIRST);
        let Some(edge) = self.operation.edge.as_mut().filter(|edge| !edge.applying) else { return Err(closed.to_string()) };
        if let Some(stroke) = EdgeStroke::of(command) {
            edge.brush = stroke;
        } else if let Some(view) = EdgeView::of(command) {
            edge.view = view;
            edge.shown = None;
        } else {
            edge.fringe = !edge.fringe;
            edge.solve = Solve::Needed;
            if edge.jobs.is_empty() && self.region_tools.requesting() { self.abandon_region(); }
        }
        self.refresh_tools();
        Ok(())
    }
    pub(super) fn edge_selected(&self, command: CommandId) -> bool {
        self.operation.edge.as_ref().is_some_and(|edge| edge.brush.command() == command || edge.view.command() == command
            || command == CommandId::RefineEdge || edge.fringe && command == CommandId::EdgeRemoveFringe)
    }
    pub(super) fn edge_views(&self) -> Vec<CommandId> {
        let below = self.operation.edge.as_ref().is_some_and(|edge| edge.source.is_some());
        EdgeView::ALL.into_iter().filter(|view| below || *view != EdgeView::Below).map(EdgeView::command).collect()
    }
    pub(super) fn edge_actions(&self) -> Vec<tool_settings::ToolSettingAction> {
        EdgeStroke::COMMANDS.into_iter().chain(self.edge_views())
            .chain([CommandId::EdgeRemoveFringe, CommandId::ResetTransform, CommandId::ApplyTransform, CommandId::CancelTransform])
            .map(|command| tool_settings::ToolSettingAction::new(command, command.is_toggle())).collect()
    }
    pub(super) fn edge_fringe_refusal(&self) -> Option<Arc<str>> {
        let Some(edge) = &self.operation.edge else { return Some(self.localization().text(MessageId::COMMANDS_REFINE_EDGE_FIRST)) };
        let doc = self.engine.document();
        self.selection_to_layer_refusal(false).or_else(|| {
            let ready = edge.source.is_some_and(|h| doc.scene().vector_layer(h).is_none() && doc.layer_is_visible(h) && !doc.is_locked(h));
            (!ready).then(|| self.localization().text(MessageId::COMMANDS_REFINE_EDGE_FRINGE_LAYER))
        })
    }

    pub(super) fn edge_controls(&self) -> Vec<tool_settings::ToolSetting> {
        let Some(edge) = &self.operation.edge else { return Vec::new() };
        let l = self.localization();
        let setting = |id, label, numeric, value| tool_settings::ToolSetting { preview: false, id, label: l.text(label), label_id: label,
            group_id: "", group: Arc::from(""), numeric, value, details: Default::default() };
        vec![
            setting(EDGE_SIZE, MessageId::TOOL_CONTROL_SELECTION_BRUSH_SIZE, NumericControl::brush_size(), self.region_tools.edge_size),
            setting(EDGE_WIDTH, MessageId::TOOL_CONTROL_EDGE_WIDTH, NumericControl::whole_pixels(0., MAX_WIDTH), edge.width as f32),
        ]
    }
    pub(super) fn set_edge_control(&mut self, id: &str, value: f32) -> Result<(), String> {
        if id == EDGE_SIZE {
            self.region_tools.edit(id, value, &self.state.localization)?;
        } else {
            let control = self.edge_controls().into_iter().find(|c| c.id == id).ok_or("No edge setting")?;
            control.numeric.validate(value, control.label.as_ref()).map_err(|reason| reason.message(self.localization()))?;
            if !self.edge_apply_pending() && let Some(edge) = &mut self.operation.edge { edge.width = value.round() as i32; }
        }
        self.refresh_tools();
        Ok(())
    }

    pub(super) fn edge_step_state(&self) -> (bool, bool, bool) {
        let Some(edge) = &self.operation.edge else { return (false, false, false) };
        let (undo, redo, dragged) = edge.steps.state(|_| edge.width_dragged());
        let newer = self.edge_history_waits() || dragged;
        let applying = self.edge_apply_pending();
        (undo || newer || applying, redo && !newer && !applying, dragged)
    }
    pub(super) fn edge_history_waits(&self) -> bool {
        self.refining_edge() && (self.painting_selection() || self.holding_input() || self.edge_width_waits())
    }
    pub(super) fn edge_strokes_waiting(&self) -> usize {
        self.operation.edge.as_ref().map_or(0, EdgeSession::strokes_waiting)
    }
    pub(super) fn withdraw_edge_stroke(&mut self) {
        if self.operation.edge.as_mut().is_some_and(|edge| edge.strokes.pop_back().is_none()) { self.restore_edge_cursor(); }
    }
    pub(super) fn step_edge_history(&mut self, redo: bool) {
        if !redo && self.cancel_selection_contact() { return; }
        self.settle_edge_width();
        let Some(edge) = self.operation.edge.as_mut().filter(|edge| edge.steps.peek(redo).is_some()) else { return self.refresh_tools() };
        edge.steps.commit(redo);
        self.restore_edge_cursor();
    }
    pub(super) fn settle_edge_width(&mut self) -> bool {
        if self.painting_selection() { return false; }
        let Some(edge) = self.operation.edge.as_mut().filter(|edge| edge.width_dragged()) else { return false };
        edge.steps.record_if_changed(|_| false, || EdgeStep { width: edge.width, stale: true, ..edge.now.clone() })
    }
    pub(super) fn restore_edge_cursor(&mut self) {
        let Some(edge) = &mut self.operation.edge else { return };
        if let Some(step) = edge.steps.current().cloned() { edge.go_to(step); }
        if self.region_tools.requesting() { self.abandon_region(); }
        self.refresh_tools();
    }
    pub(super) fn reset_refine_edge(&mut self) {
        let Some(edge) = &mut self.operation.edge else { return };
        let original = edge.now.get(Area::Original).cloned();
        edge.now = EdgeStep::default();
        edge.now.areas[Area::Original as usize] = original.clone();
        edge.now.areas[Area::Opening as usize] = original;
        edge.width = 0;
        edge.unrecorded = true;
        edge.start(Vec::new());
        if self.region_tools.requesting() { self.abandon_region(); }
        self.refresh_tools();
    }

    pub(super) fn edge_stroke_for(&self, erases: bool) -> Option<EdgeStroke> {
        let edge = self.operation.edge.as_ref()?;
        Some(if erases || self.interaction.modifiers.alt { EdgeStroke::Restore } else { edge.brush })
    }
    pub(super) fn push_edge_stroke(&mut self, stroke: EdgeStroke, footprint: Selection) {
        if let Some(edge) = &mut self.operation.edge { edge.strokes.push_back((stroke, Arc::new(footprint))); }
    }
    pub(super) fn advance_refine_edge(&mut self) -> u32 {
        let requesting = self.region_tools.requesting();
        let capturing = self.painted_selections.busy();
        let now = self.frame_clock.map_or(0, |(now, _)| now);
        let Some(edge) = &mut self.operation.edge else { return 0 };
        if let Solve::Rough { rough_from, held } = &mut edge.solve && now >= *rough_from && let Some(rough) = held.take() {
            edge.result = rough;
            edge.shown = None;
        }
        if requesting && !edge.outdated() { return 0; }
        let mut changed = 0;
        loop {
            while let Some(&job) = edge.jobs.front() {
                match edge.now.resolve(job) {
                    Ok(value) => { edge.now.settle(job, value); edge.jobs.pop_front(); }
                    Err(request) => {
                        self.queue_edge_task(RegionTask::Mask(*request));
                        return changed;
                    }
                }
            }
            if std::mem::take(&mut edge.unrecorded) {
                edge.now.areas[Area::Stroke as usize] = None;
                edge.now.areas[Area::Spot as usize] = None;
                edge.steps.record_if_changed(|_| false, || edge.now.clone());
                edge.steps.keep_newest_within(STEP_BYTES, EdgeStep::bytes_added);
                changed |= regions::COMMANDS;
            } else if let Some(step) = edge.steps.current_mut().filter(|step| step.stale && !edge.now.stale && step.width == edge.now.width) {
                *step = edge.now.clone();
                edge.steps.keep_newest_within(STEP_BYTES, EdgeStep::bytes_added);
            }
            if let Some((stroke, footprint)) = edge.strokes.pop_front() {
                edge.now.areas[Area::Stroke as usize] = Some(footprint);
                let jobs = edge.now.stroke_jobs(stroke);
                edge.unrecorded = true;
                edge.start(jobs);
            } else if (edge.width != edge.now.width || edge.now.stale) && !capturing {
                (edge.now.width, edge.now.stale) = (edge.width, false);
                edge.start(vec![AreaJob::Ring]);
            } else {
                break;
            }
        }
        if !matches!(edge.solve, Solve::Finished) {
            let opening = edge.now.get(Area::Opening).cloned().unwrap_or_else(|| Arc::new(Selection::empty()));
            if let Some(open) = edge.now.get(Area::Open).cloned() {
                edge.solve = Solve::Running { rough_from: now.saturating_add(ROUGH_RESULT_HOLD_NS) };
                let (snapshot, scope) = edge.picture.clone();
                let request = RefineEdgeRequest { request_id: 0, source: RegionSource::Scene { snapshot, scope }, opening, open, colors: edge.fringe };
                self.queue_edge_task(RegionTask::RefineEdge(Box::new(request)));
                return changed;
            }
            edge.solve = Solve::Finished;
            edge.result = EdgeResult { coverage: opening, colors: None };
            edge.shown = None;
        }
        if edge.applying && let Err(cause) = self.finish_refine_edge(true) { self.notify(cause); }
        changed
    }
    pub(super) fn edge_area_found(&mut self, pixels: Arc<layer_core::SelectionPixels>) {
        let Some(edge) = &mut self.operation.edge else { return };
        let Some(job) = edge.jobs.pop_front() else { return };
        let [x0, y0, x1, y1] = pixels.bounds();
        edge.now.settle(job, (x0 < x1 && y0 < y1).then(|| Arc::new(Selection::pixels(pixels))));
    }
    pub(super) fn edge_solved(&mut self, result: layer_render::RefineEdgeResult) {
        let Some(edge) = &mut self.operation.edge else { return };
        let solved = EdgeResult { coverage: Arc::new(Selection::pixels(result.pixels)), colors: result.colors };
        edge.solve = match edge.solve {
            Solve::Running { rough_from } | Solve::Rough { rough_from, .. } if !result.finished => Solve::Rough { rough_from, held: Some(solved) },
            _ => {
                edge.result = solved;
                edge.shown = None;
                Solve::Finished
            }
        };
    }
    pub(super) fn rough_edge_deadline(&self) -> Option<u64> {
        let Solve::Rough { rough_from, held: Some(_) } = self.operation.edge.as_ref()?.solve else { return None };
        Some(rough_from)
    }
    pub(super) fn edge_job_failed(&mut self) {
        let Some(edge) = &mut self.operation.edge else { return };
        if !std::mem::take(&mut edge.fringe) && !edge.unrecorded && !edge.width_dragged() { edge.steps.commit(false); }
        self.keep_refine_edge();
        self.restore_edge_cursor();
    }

    fn hide_edge_view(&mut self) {
        self.engine.set_fill_preview(None);
        self.release_scene_preview(ScenePreviewOwner::RefineEdge);
    }
    pub(super) fn sync_edge_view(&mut self) {
        let shown = Some(self.engine.document().revision);
        let Some(edge) = self.operation.edge.as_mut().filter(|edge| edge.shown != shown) else { return };
        edge.shown = shown;
        edge.views += 1;
        if edge.view == EdgeView::Original { return self.hide_edge_view(); }
        match self.edge_view_scene() {
            Ok((scene, above, preview)) => {
                #[cfg_attr(target_arch="wasm32",expect(clippy::arc_with_non_send_sync,reason="Shared scene ownership includes single-threaded Wasm Liquify fields"))]
                let scene = Arc::new(scene);
                self.claim_scene_preview(ScenePreviewOwner::RefineEdge, layer_engine::ScenePreview { above, scene, full_replace: false });
                self.engine.set_fill_preview(preview);
            }
            Err(cause) => self.notify(cause),
        }
    }
    fn edge_view_scene(&self) -> Result<(layer_core::SceneSnapshot, OccurrenceHandle, Option<layer_render::FillPreview>), String> {
        let edge = self.operation.edge.as_ref().ok_or("No edge to show")?;
        let (doc, id) = (self.engine.document(), PortableId::random);
        let size = doc.composition().size;
        let mut artwork = doc.artwork.clone();
        let mut mask = None;
        let mut masked = |artwork: &mut Artwork, owner: &mut Occurrence, parent, hide| -> Result<(), String> {
            let (coverage, mask_use, operation) = selection_pixels::selection_mask_for(doc, Some(&edge.result.coverage), owner, hide, parent, size)?;
            artwork.coverage.insert(coverage.id, coverage.value.ok_or("Missing mask")?)?;
            owner.mask = Some(mask_use);
            mask = operation.map(|operation| (SourceTarget::Coverage(coverage.handle), operation));
            Ok(())
        };
        let alone = edge.source.is_some() && matches!(edge.view, EdgeView::Black | EdgeView::White);
        let covers: &[([f32; 4], Option<bool>)] = match edge.view {
            EdgeView::Original | EdgeView::Below => &[],
            EdgeView::Overlay => &[(self.selection_tools.options.display.color, Some(false))],
            EdgeView::Black => &[([0., 0., 0., 1.], (!alone).then_some(true))],
            EdgeView::White => &[([1.; 4], (!alone).then_some(true))],
            EdgeView::Mask => &[([0., 0., 0., 1.], None), ([1.; 4], Some(false))],
        };
        let root = doc.composition().result;
        let mut above = None;
        for &([r, g, b, opacity], hide) in covers {
            let mut fill = EffectInstance::new(layer_core::bundled_effect_catalog().get("solid_color").ok_or("Solid Color is missing")?.program());
            fill.values = vec![EffectValue::Color(RgbColor::new(RgbSpace::Srgb, [r, g, b, 1.])?)];
            let effect = artwork.effects.insert(id(), EffectApplication::new(fill.program, fill.values, size))?;
            let mut cover = Occurrence { opacity, ..Occurrence::new(OccurrenceContent::Effect(effect), "") };
            if let Some(hide) = hide { masked(&mut artwork, &mut cover, None, hide)?; }
            let cover = artwork.occurrences.insert(id(), cover)?;
            artwork.stacks.get_mut(root).ok_or("Missing layer stack")?.entries.insert(0, cover);
            above = Some(cover);
        }
        if let Some(source) = edge.source.filter(|_| alone || edge.view == EdgeView::Below || edge.result.colors.is_some()) {
            let parent = doc.scene().parent(source);
            let origin = doc.scene().layer_origin(parent);
            let layer = doc.scene().occurrence(source).ok_or("Unknown layer")?;
            let mut entries = vec![source];
            if let Some(colors) = &edge.result.colors { entries.insert(0, selection_pixels::clipped_colors(&mut artwork, colors, size, origin)?); }
            let group = Occurrence::new(OccurrenceContent::Stack(artwork.stacks.insert(id(), Stack { entries })?), "");
            let mut group = if alone { Occurrence { opacity: layer.opacity, offset: origin, ..group } }
                else { Occurrence { visible: layer.visible, opacity: layer.opacity, blend: layer.blend, attachment: layer.attachment, ..group } };
            if alone || edge.view == EdgeView::Below { masked(&mut artwork, &mut group, parent.filter(|_| !alone), false)?; }
            let inner = artwork.occurrences.get_mut(source).ok_or("Unknown layer")?;
            (inner.visible, inner.opacity, inner.blend, inner.attachment) = (true, 1., layer_core::LayerBlend::Normal, layer_core::Attachment::None);
            let group = artwork.occurrences.insert(id(), group)?;
            let slot = if alone {
                let vacated = Occurrence::new(OccurrenceContent::Stack(artwork.stacks.insert(id(), Stack { entries: Vec::new() })?), "");
                artwork.occurrences.insert(id(), Occurrence { visible: false, attachment: layer.attachment, ..vacated })?
            } else { group };
            let entries = &mut doc.scene().stack(source).and_then(|stack| artwork.stacks.get_mut(stack)).ok_or("Missing containing stack")?.entries;
            *entries.iter_mut().find(|h| **h == source).ok_or("Unknown layer")? = slot;
            if alone { artwork.stacks.get_mut(root).ok_or("Missing layer stack")?.entries.insert(0, group); }
            above = Some(group);
        }
        let preview = mask.map(|(target, operation)| layer_render::FillPreview {
            transaction: PREVIEW_TAG | self.operation.serial(), revision: edge.views, target, operations: vec![operation],
        });
        Ok((selection_pixels::derived_document(doc, artwork)?.scene().snapshot(), above.ok_or("No edge to show")?, preview))
    }
}
