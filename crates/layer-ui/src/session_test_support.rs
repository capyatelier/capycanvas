use super::*;
use layer_core::{AssetId, Point, OccurrenceHandle, SourceTarget, RasterOperation, SceneSnapshot};
use layer_engine::{SampleFlags, ToolKind};
use layer_render::{BackendError, FilterPreviewImage, FilterPreviewRequest, FramePacket, HostImage};

thread_local! {
    pub(super) static LAYOUT_RESOLVES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static COMMAND_REFRESHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static DOCUMENT_REFRESHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static FILTER_DOCUMENT_PREPARATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static FILTER_BAR_SOURCE_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Protocol recorder only: no canvas storage or software rasterization.
#[derive(Default)]
pub(crate) struct Recorder {
    pub(crate) analysis_requests: Vec<layer_core::ArtworkQuery>,
    pub(crate) analysis_reply: Option<Result<(), BackendError>>,
    pub(crate) analysis_accepts: usize,
    pub(crate) analysis_cancels: usize,
    pub(crate) analysis_retain_fails: bool,
    pub(crate) analysis_retained: Vec<Vec<OccurrenceHandle>>,
    pub(crate) clipping_previews: Vec<(bool,bool)>,
    pub(crate) settling: bool,
    pub(crate) pending_root_publishes_on_scan: std::cell::Cell<bool>,
    pub(crate) stamp_display: layer_render::StampDisplay,
    pub(crate) hold_captures: bool,
    pub(crate) held_publications: Vec<(SourceTarget, layer_core::raster::RasterRevision)>,
    pub(crate) live_edit_frame: Option<layer_render::LiveEditFrame>,
    pub(crate) live_edit_outcomes: std::collections::VecDeque<layer_render::LiveEditOutcome>,
    pub(crate) live_preview_submits: usize,
    pub(crate) live_settle_submits: usize,
    pub(crate) refuse_memory: bool,
    pub(crate) refining: bool,
    pub(crate) shader_inputs: usize,
    pub(crate) yield_idle_calls: usize,
    pub(crate) shader_idle: std::cell::Cell<(bool, bool)>,
    pub(crate) contexts: Vec<layer_render::PreparationContext>,
    pub(crate) color: layer_core::color::DocumentColor,
    pub(crate) prepared_color: Option<layer_core::color::DocumentColor>,
    pub(crate) tiled_sources: bool,
    pub(crate) supports_tiled_sources_calls: std::cell::Cell<usize>,
    pub(crate) telemetry_enabled: bool,
    pub(crate) pending_operations: Vec<(SourceTarget, RasterOperation)>,
    pub(crate) last_style: Option<layer_render::DabStyle>,
    pub(crate) recorded_dabs: Vec<layer_render::Dab>,
    pub(crate) canvas_batches: Vec<(layer_core::StrokeId, layer_render::DabStyle, Vec<layer_render::Dab>)>,
    pub(crate) restored_rasters: Vec<(SourceTarget, layer_core::raster::RasterIdentity)>,
    pub(crate) reset_submits: usize,
    pub(crate) liquify_amount_batches: Vec<f32>,
    pub(crate) prepared_liquify: Vec<SourceTarget>,
    pub(crate) recorded_liquify_batches: Vec<layer_render::DabBatch>,
    pub(crate) dabs: usize,
    pub(crate) composites: usize,
    pub(crate) sample_requests: Vec<layer_render::ColorSampleRequest>,
    pub(crate) sample_reply: Option<layer_render::ColorSample>,
    pub(crate) sample_error: Option<&'static str>,
    pub(crate) selection_updates: Vec<layer_render::SelectionPaint>,
    pub(crate) selection_reply: Option<layer_render::SelectionPaintResult>,
    pub(crate) selection_refusal: bool,
    pub(crate) selection_paint_refusal: bool,
    pub(crate) selection_paint_error: Option<&'static str>,
    pub(crate) selection_capture_error: Option<&'static str>,
    pub(crate) selection_wait: bool,
    pub(crate) region_requests: Vec<layer_render::RegionRequest>,
    pub(crate) region_fill_seed:Option<(SourceTarget,Point)>,
    pub(crate) flat_requests: Vec<layer_render::RegionRequest>,
    pub(crate) strip_requests: Vec<layer_render::EdgeStripRequest>,
    pub(crate) refine_edge_requests: Vec<layer_render::RefineEdgeRequest>,
    pub(crate) snap_unavailable: bool,
    pub(crate) snap_loading: Option<(u16, u16)>,
    pub(crate) object_weights_loaded: Option<bool>,
    pub(crate) object_weights_load_fails: bool,
    pub(crate) object_weights_failed: bool,
    pub(crate) loaded_object_weights: Vec<std::sync::Arc<[u8]>>,
    pub(crate) region_request_refusal: bool,
    pub(crate) region_reply_refusal: bool,
    pub(crate) selection_cancels: usize,
    pub(crate) look_requests: Vec<layer_render::LookRequest>,
    pub(crate) look_wish: Option<layer_render::LookRequest>,
    pub(crate) look_replies: std::collections::VecDeque<layer_render::Look>,
    pub(crate) look_cleared: usize,
    pub(crate) outline_map_wish: Option<layer_render::OutlineMapWish>,
    pub(crate) outline_map_reply: Option<layer_render::OutlineMap>,
    pub(crate) outline_map_requests: usize,
    pub(crate) region_output: Option<layer_render::RegionOutput>,
    pub(crate) region_preparation: Option<layer_render::RegionPreparation>,
    pub(crate) region_preparation_sends: usize,
    pub(crate) region_reply: Option<layer_render::RegionResult>,
    pub(crate) fill_preview: Option<layer_render::FillPreview>,
    pub(crate) fill_reveal: Option<layer_render::FillReveal>,
    pub(crate) showing_drawing: bool,
    pub(crate) canvas_transition: layer_render::CanvasFade,
    pub(crate) submitted_canvas_transition: Option<layer_render::CanvasFade>,
    pub(crate) showing_navigator: bool,
    pub(crate) canvas_transition_updates: usize,
    pub(crate) region_fails: bool,
    pub(crate) region_cancels: usize,
    pub(crate) bounds_requests: Vec<layer_core::ContentBoundsRequest>,
    pub(crate) bounds_reply: Option<Result<layer_core::Rect, BackendError>>,
    pub(crate) bounds_cancels: usize,
    pub(crate) bounds_wait: bool,
    pub(crate) bounds_fails: bool,
    pub(crate) bounds_attempts: usize,
    pub(crate) snapshot_requests: Vec<layer_render::SnapshotRequest>,
    pub(crate) snapshot_reply: Option<Result<layer_render::SnapshotResult, BackendError>>,
    pub(crate) snapshot_cancels: usize,
    pub(crate) snapshot_wait: bool,
    pub(crate) snapshot_fails: bool,
    pub(crate) transform: Option<layer_render::TransformPreview>,
    pub(crate) moving_layer: Option<OccurrenceHandle>,
    pub(crate) image_affine_requests:std::cell::RefCell<Vec<(layer_core::ImageObjectHandle,layer_core::Affine64,layer_render::ViewState)>>,
    pub(crate) image_affine_error:Option<BackendError>,
    pub(crate) moving_pixels: Vec<(SourceTarget, layer_core::Selection)>,
    pub(crate) overlay: Option<layer_render::SelectionOverlay>,
    pub(crate) filter_preview: Option<FilterPreviewRequest>,
    pub(crate) filter_preview_ready: Option<Result<FilterPreviewImage, BackendError>>,
    pub(crate) filter_preview_requests: usize,
    pub(crate) filter_preview_takes: usize,
    pub(crate) filter_preview_cancels: usize,
    pub(crate) reject_filter_previews: bool,
    pub(crate) preparing_filter_previews: bool,
    pub(crate) region_pixels: Option<u64>,
    pub(crate) crop_overlay: Option<layer_render::CropOverlay>,
    pub(crate) paper_overlay: Option<layer_render::PaperOverlay>,
    pub(crate) paper_overlay_pending: bool,
    pub(crate) frame_scene: Option<SceneSnapshot>,
    pub(crate) rebuilds: usize,
    pub(crate) painting_unready: bool,
    pub(crate) ready_brush: Option<layer_core::BrushSnapshot>,
    pub(crate) live_colors_unready: bool,
    pub(crate) clear_painting_unready_on_submit: bool,
    pub(crate) brush_unavailable: bool,
    pub(crate) brush_progress: Option<(u16, u16)>,
    pub(crate) prepare_asset_fails: bool,
    pub(crate) released_assets: Vec<AssetId>,
    pub(crate) raster_dependencies_blocked: bool,
    pub(crate) vector_preview: Option<layer_render::VectorPreview>,
    pub(crate) vector_motion: Option<layer_render::VectorMotion>,
    pub(crate) vector_motion_paths: Option<std::sync::Arc<[layer_core::authored::vector::PathItem]>>,
    pub(crate) edited_layer: Option<layer_render::EditedLayer>,
    pub(crate) motion_path_updates: usize,
    pub(crate) memory_refusal_next_frame: bool,
    pub(crate) memory_refusals: Vec<layer_render::Refusal>,
    pub(crate) filter_limits: [u64; 2],
    pub(crate) capture_failure: Option<&'static str>,
    pub(crate) wet: layer_render::WetStatus,
    pub(crate) ended: Vec<(layer_core::authored::SourceTarget, layer_core::raster::RasterIdentity)>,
    pub(crate) watercolor_evaporations: Vec<f32>,
    pub(crate) scene_preview_active: bool,
}
const MEMORY_REFUSAL: &str = "Not enough memory to finish this edit";
impl CanvasRenderer for Recorder {
    fn wet_status(&mut self) -> layer_render::WetStatus {
        layer_render::WetStatus {
            wet: self.wet.wet.clone(), dropped: std::mem::take(&mut self.wet.dropped), quiet: std::mem::take(&mut self.wet.quiet),
            unowned: std::mem::take(&mut self.wet.unowned), restores: self.wet.restores.as_mut().map(std::mem::take),
        }
    }
    fn end_wash(&mut self, target: layer_core::authored::SourceTarget, pending: layer_core::raster::RasterIdentity) { self.ended.push((target, pending)); }
    fn cancel_active_stamp(&mut self, _target: SourceTarget, stroke_id: layer_core::StrokeId) {
        self.canvas_batches.retain(|(id, _, _)| *id != stroke_id);
    }
    fn set_display_rate(&mut self, _: u32) {}
    fn set_watercolor_evaporation(&mut self, evaporation: f32) { self.watercolor_evaporations.push(evaporation); }
    type Error = BackendError;
    fn is_memory_refusal(error: &Self::Error) -> bool { error.0 == MEMORY_REFUSAL }
    fn is_renderer_unavailable(error: &Self::Error) -> bool { error.0 == "Selection worker unavailable" }
    fn take_refused_stroke(&mut self) -> Option<layer_render::Refusal> { (!self.memory_refusals.is_empty()).then(|| self.memory_refusals.remove(0)) }
    fn skipped_filter_previews(&self) -> u64 { self.filter_limits[0] }
    fn refused_filter_bakes(&self) -> u64 { self.filter_limits[1] }
    fn poll_pending(&mut self, _view: layer_render::ViewState) -> Result<(), Self::Error> {
        if std::mem::take(&mut self.memory_refusal_next_frame) || !self.memory_refusals.is_empty() { return Err(BackendError(MEMORY_REFUSAL)); }
        match self.capture_failure {
            Some(error) if self.frame_scene.as_ref().is_some_and(|scene| {
                let scene = scene.view();
                scene.targets().filter_map(|target| scene.raster(target)).any(|raster| raster.failed())
            }) => Err(BackendError(error)),
            _ => Ok(()),
        }
    }
    fn prepare_regions(&mut self, preparation: Option<&layer_render::RegionPreparation>) {
        if self.region_preparation.as_ref() != preparation {
            self.region_preparation_sends += 1;
            self.region_preparation = preparation.cloned();
        }
    }
    fn prepare_look(&mut self, request: Option<&layer_render::LookRequest>) {
        match request {
            Some(req) => {
                self.look_requests.push(req.clone());
                self.look_wish = Some(req.clone());
            }
            None => {
                self.look_wish = None;
                self.look_cleared += 1;
            }
        }
    }
    fn take_look(&mut self) -> Option<layer_render::Look> { self.look_replies.pop_front() }
    fn prepare_outline_map(&mut self, wish: Option<&layer_render::OutlineMapWish>) {
        let changed = match (&self.outline_map_wish, wish) {
            (Some(old), Some(new)) => !old.same_target(new),
            (None, None) => false,
            _ => true,
        };
        if changed && wish.is_some() { self.outline_map_requests += 1; }
        self.outline_map_wish = wish.cloned();
    }
    fn take_outline_map(&mut self) -> Option<layer_render::OutlineMap> { self.outline_map_reply.take() }
    fn object_weights_loaded(&self) -> bool { self.object_weights_loaded.unwrap_or(true) }
    fn load_object_weights(&mut self, bytes: std::sync::Arc<[u8]>) -> Result<(), Self::Error> {
        if self.object_weights_load_fails {
            return Err(BackendError("selection model load failed"));
        }
        self.loaded_object_weights.push(bytes);
        self.object_weights_loaded = Some(true);
        Ok(())
    }
    fn take_object_weights_failure(&mut self) -> bool {
        if std::mem::take(&mut self.object_weights_failed) {
            self.object_weights_loaded = Some(false);
            true
        } else {
            false
        }
    }
    fn set_clipping_preview(&mut self, shadows:bool, highlights:bool) {self.clipping_previews.push((shadows,highlights));}
    fn set_vector_preview(&mut self, preview: Option<layer_render::VectorPreview>) { self.vector_preview = preview; }
    fn set_vector_motion(&mut self, motion: Option<layer_render::VectorMotion>) { self.vector_motion = motion; }
    fn set_edited_layer(&mut self, edited: Option<layer_render::EditedLayer>) { self.edited_layer = edited; }
    fn set_vector_motion_paths(&mut self, paths: Option<std::sync::Arc<[layer_core::authored::vector::PathItem]>>) {
        self.motion_path_updates += usize::from(paths.is_some());
        self.vector_motion_paths = paths;
    }
    fn has_pending_submission(&self) -> bool { self.settling || self.pending_root_publishes_on_scan.get() }
    fn set_stamp_display(&mut self, display: layer_render::StampDisplay) {
        self.stamp_display = display;
    }
    fn paint_ready(&self, document: &Document, brush: &layer_core::BrushSnapshot, _transform: bool) -> bool {
        !self.painting_unready
            && self.ready_brush.as_ref().is_none_or(|ready| {
                layer_render_wgpu::ShaderBrushKey::new(document, ready) == layer_render_wgpu::ShaderBrushKey::new(document, brush)
            })
    }
    fn live_colors_ready(&mut self) -> bool { !self.live_colors_unready }
    fn brush_unavailable(&self, _document: &Document, _brush: &layer_core::BrushSnapshot, _transform: bool) -> bool { self.brush_unavailable }
    fn brush_loading_progress(&self, _document: &Document, _brush: &layer_core::BrushSnapshot, _transform: bool) -> Option<(u16, u16)> {
        self.painting_unready.then_some(self.brush_progress).flatten()
    }
    fn next_frame(&self) -> layer_render::FrameDemand {
        self.pending_root_publishes_on_scan.set(false);
        if self.refining || self.settling { layer_render::FrameDemand::Work } else { layer_render::FrameDemand::Wait }
    }
    fn shader_input(&mut self) { self.shader_inputs += 1; }
    fn yield_idle_work(&mut self) { self.yield_idle_calls += 1; }
    fn shader_idle(&self, idle: bool, speculative_idle: bool) { self.shader_idle.set((idle, speculative_idle)); }
    fn preparation_key(&self, document: &Document) -> Option<std::sync::Arc<dyn layer_render::PreparationKey>> {
        Some(std::sync::Arc::new(layer_render_wgpu::ShaderDocument::new(document)))
    }
    fn prepare_context(&mut self, _document: &Document, _brush: &layer_core::BrushSnapshot, context: layer_render::PreparationContext) { self.contexts.push(context); }
    fn can_submit(&self) -> bool { !self.settling }
    fn submission_turn(&mut self, packet: FramePacket<'_>, _preview: Option<&layer_render::TransformPreview>) -> layer_render::SubmissionTurn<Self::Error> {
        if self.refuse_memory {
            layer_render::SubmissionTurn::Refused(
                layer_render::Refusal { stroke: packet.operation(), drawn: 0, hits: 0 },
                BackendError(MEMORY_REFUSAL),
            )
        } else if self.raster_dependencies_blocked {
            layer_render::SubmissionTurn::Held
        } else {
            layer_render::SubmissionTurn::Ready(layer_render::ReadySubmission::new(0, packet))
        }
    }
    fn set_selection_overlay(&mut self, overlay: Option<layer_render::SelectionOverlay>) {self.overlay=overlay;}
    fn document_color(&self) -> layer_core::color::DocumentColor { self.color }
    fn adopt_prepared_color(&mut self, color: layer_core::color::DocumentColor) -> Result<bool, Self::Error> {
        if self.prepared_color != Some(color) { return Ok(false); }
        self.prepared_color = None;
        self.color = color;
        Ok(true)
    }
    fn supports_tiled_sources(&self) -> bool {
        self.supports_tiled_sources_calls
            .set(self.supports_tiled_sources_calls.get() + 1);
        self.tiled_sources
    }
    fn region_fits(&self, extent: [u32; 2]) -> bool { self.region_pixels.is_none_or(|limit| u64::from(extent[0]) * u64::from(extent[1]) <= limit) }
    fn snap_loading_progress(&self) -> Option<(u16, u16)> { self.snap_loading }
    fn snap_selection_available(&self, extent: [u32; 2]) -> bool { !self.snap_unavailable && self.region_fits(extent) }
    fn preflight_image_object_affine(&self,_scene:layer_core::SceneView<'_>,object:layer_core::ImageObjectHandle,affine:layer_core::Affine64,view:layer_render::ViewState)->Result<(),Self::Error> {
        self.image_affine_requests.borrow_mut().push((object,affine,view));
        self.image_affine_error.clone().map_or(Ok(()),Err)
    }
    fn set_crop_overlay(&mut self, overlay: Option<layer_render::CropOverlay>) { self.crop_overlay = overlay; }
    fn set_paper_overlay(&mut self, overlay: Option<layer_render::PaperOverlay>) { self.paper_overlay = overlay; }
    fn paper_overlay_ready(&self, _paper: &layer_core::paper::PaperBinding) -> bool { !self.paper_overlay_pending }
    fn set_telemetry_enabled(&mut self, enabled: bool) {
        self.telemetry_enabled = enabled;
    }
    fn set_live_edit_frame(&mut self, frame: Option<layer_render::LiveEditFrame>) {
        self.live_edit_frame = frame;
    }
    fn set_scene_preview_active(&mut self, active: bool) {
        self.scene_preview_active = active;
    }
    fn take_live_edit_outcome(&mut self) -> Option<layer_render::LiveEditOutcome> {
        self.live_edit_outcomes.pop_front()
    }
    fn has_live_edit_outcomes(&self) -> bool {
        !self.live_edit_outcomes.is_empty()
    }
    fn set_transform_preview(
        &mut self,
        preview: Option<&layer_render::TransformPreview>,
    ) -> Result<(), Self::Error> {
        self.transform = preview.cloned();
        Ok(())
    }
    fn prepare_moving_layer(&mut self, layer: Option<OccurrenceHandle>) {
        self.moving_layer = layer;
    }
    fn prepare_moving_pixels(&mut self, pixels: Vec<(SourceTarget, layer_core::Selection)>) {
        self.moving_pixels = pixels;
    }
    fn prepare_liquify(&mut self, targets: Vec<SourceTarget>) {
        self.prepared_liquify = targets;
    }
    fn paint_selection(&mut self,update:&layer_render::SelectionPaint)->Result<bool,Self::Error> {
        self.selection_updates.push(update.clone());
        if let Some(msg) = self.selection_paint_error.take() { return Err(BackendError(msg)); }
        if std::mem::take(&mut self.selection_paint_refusal) { return Err(BackendError(MEMORY_REFUSAL)); }
        Ok(!self.selection_wait)
    }
    fn take_selection_paint(&mut self)->Option<Result<layer_render::SelectionPaintResult,Self::Error>> {
        if let Some(msg) = self.selection_capture_error.take() { return Some(Err(BackendError(msg))); }
        if std::mem::take(&mut self.selection_refusal) {return Some(Err(BackendError(MEMORY_REFUSAL)));}
        self.selection_reply.take().map(Ok)
    }
    fn cancel_selection_paint(&mut self) {
        self.selection_cancels += 1;
    }
    fn set_fill_preview(&mut self,preview:Option<layer_render::FillPreview>) {self.fill_preview=preview;}
    fn fill_preview_ready(&self)->Option<(u64,u64)> {self.fill_preview.as_ref().filter(|_|!self.settling).map(|preview|(preview.transaction,preview.revision))}
    fn set_fill_reveal(&mut self,reveal:Option<layer_render::FillReveal>) {self.fill_reveal=reveal;}
    fn showing_drawing(&self)->bool {self.showing_drawing}
    fn showing_navigator(&self) -> bool { self.showing_navigator }
    fn set_canvas_transition(&mut self,fade:layer_render::CanvasFade) {self.canvas_transition=fade;self.canvas_transition_updates+=1;}
    fn request_region(
        &mut self,
        request: layer_render::RegionTask,
    ) -> Result<bool, Self::Error> {
        if std::mem::take(&mut self.region_request_refusal) {
            return Err(BackendError(MEMORY_REFUSAL));
        }
        match request {
            layer_render::RegionTask::Fill {request,target,position}=>{self.region_fill_seed=Some((target,position));self.region_requests.push(request);},
            layer_render::RegionTask::Mask(request)=>self.region_requests.push(request),
            layer_render::RegionTask::FlatAreas(request)=>self.flat_requests.push(request),
            layer_render::RegionTask::EdgeStrip(request) => self.strip_requests.push(request),
            layer_render::RegionTask::RefineEdge(request) => self.refine_edge_requests.push(*request),
        }
        Ok(true)
    }
    fn take_region(&mut self) -> Option<Result<layer_render::RegionOutput, Self::Error>> {
        if std::mem::take(&mut self.region_reply_refusal) {
            return Some(Err(BackendError(MEMORY_REFUSAL)));
        }
        let fails = self.region_fails;
        self.region_output.take().or_else(||self.region_reply.take().map(layer_render::RegionOutput::Mask)).map(|reply| if fails { Err(BackendError("readback failed")) } else { Ok(reply) })
    }
    fn cancel_region(&mut self) {
        self.region_cancels += 1;
    }
    fn request_effect_analysis(&mut self, query: layer_core::ArtworkQuery) -> Result<bool, Self::Error> {self.analysis_requests.push(query);Ok(true)}
    fn take_effect_analysis(&mut self) -> Option<Result<(), Self::Error>> {self.analysis_reply.take()}
    fn accept_effect_analysis(&mut self) -> Result<(), Self::Error> {self.analysis_accepts+=1;Ok(())}
    fn cancel_effect_analysis(&mut self) {self.analysis_cancels+=1;self.analysis_reply=None;}
    fn retain_effect_analyses(&mut self, layers:&[OccurrenceHandle]) -> Result<(),Self::Error> {self.analysis_retained.push(layers.to_vec());if self.analysis_retain_fails {Err(BackendError("retain failed"))} else {Ok(())}}
    fn request_snapshot(&mut self, request: layer_render::SnapshotRequest) -> Result<bool, Self::Error> {
        if self.snapshot_fails { return Err(BackendError("snapshot request failed")); }
        if self.snapshot_wait { return Ok(false); }
        self.snapshot_requests.push(request);
        Ok(true)
    }
    fn take_snapshot(&mut self) -> Option<Result<layer_render::SnapshotResult, Self::Error>> {
        self.snapshot_reply.take()
    }
    fn cancel_snapshot(&mut self) {
        self.snapshot_cancels += 1;
        self.snapshot_reply = None;
    }
    fn request_content_bounds(&mut self, request: layer_core::ContentBoundsRequest) -> Result<bool, Self::Error> {
        self.bounds_attempts += 1;
        if self.bounds_fails { return Err(BackendError("bounds request failed")); }
        let scene = request.snapshot.view();
        if scene.targets().any(|target| scene.operations(target).is_some_and(|operations| !operations.is_empty())) {
            return Err(BackendError("Wait for the current edit before transferring"));
        }
        if self.bounds_wait { return Ok(false); }
        self.bounds_requests.push(request);
        Ok(true)
    }
    fn take_content_bounds(&mut self) -> Option<Result<layer_core::Rect, Self::Error>> {
        self.bounds_reply.take()
    }
    fn cancel_content_bounds(&mut self) {
        self.bounds_cancels += 1;
        self.bounds_reply = None;
        self.cancel_snapshot();
    }
    fn request_color_sample(
        &mut self,
        request: layer_render::ColorSampleRequest,
    ) -> Result<bool, Self::Error> {
        self.sample_requests.push(request);
        Ok(true)
    }
    fn take_color_sample(&mut self) -> Option<Result<layer_render::ColorSample, Self::Error>> {
        if let Some(msg) = self.sample_error.take() {
            return Some(Err(BackendError(msg)));
        }
        self.sample_reply.take().map(Ok)
    }
    fn request_filter_previews(&mut self, request: FilterPreviewRequest) -> Result<bool, Self::Error> {
        if self.reject_filter_previews {
            return Err(BackendError("preview unavailable"));
        }
        if self.preparing_filter_previews { return Ok(false); }
        assert!(self.filter_preview.is_none(), "only one request may be in flight");
        self.filter_preview_requests += 1;
        self.filter_preview = Some(request);
        Ok(true)
    }
    fn take_filter_previews(&mut self) -> Option<Result<FilterPreviewImage, Self::Error>> {
        self.filter_preview_takes += 1;
        let ready = self.filter_preview_ready.take()?;
        self.filter_preview = None;
        Some(ready)
    }
    fn cancel_filter_previews(&mut self) {
        self.filter_preview_cancels += 1;
        self.filter_preview = None;
        self.filter_preview_ready = None;
    }
    fn tip_outline(&self, asset: &AssetId) -> Option<&layer_render::TipOutline> {
        static OUTLINE: std::sync::OnceLock<layer_render::TipOutline> =
            std::sync::OnceLock::new();
        (asset == &AssetId::from("cursor-test")).then(|| {
            OUTLINE.get_or_init(|| {
                vec![vec![[-1.0, -0.5], [0.5, -0.5], [-1.0, 0.5], [-1.0, -0.5]]]
            })
        })
    }
    fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> {
        Ok(())
    }
    fn prepare_asset(&mut self, _: &AssetId, _: HostImage<'_>) -> Result<(), Self::Error> {
        if self.prepare_asset_fails { Err(BackendError("asset upload failed")) } else { Ok(()) }
    }
    fn release_asset(&mut self, asset: &AssetId) {
        self.released_assets.push(asset.clone());
    }
    fn submit(&mut self, packet: FramePacket<'_>) -> Result<(), Self::Error> {
        if std::mem::take(&mut self.clear_painting_unready_on_submit) {
            self.painting_unready = false;
        }
        self.rebuilds += usize::from(packet.reset_layers);
        self.submitted_canvas_transition = Some(self.canvas_transition);
        self.frame_scene = Some(packet.scene.snapshot());
        self.liquify_amount_batches = packet.dab_batches.iter()
            .filter_map(|batch| batch.style.liquify.as_ref()?.amount).collect();
        self.recorded_liquify_batches.extend(
            packet.dab_batches.iter().filter(|batch| batch.style.liquify.is_some()).cloned()
        );
        self.pending_operations.clear();
        for batch in packet.dab_batches {
            if let layer_render::DabBatchKind::RasterOperation(index) = batch.kind {
                self.pending_operations.push((batch.target, packet.scene.operations(batch.target).unwrap()[index as usize].clone()));
            }
            if let (SourceTarget::Paint(handle), Some(context)) = (batch.target, batch.style.liquify.as_ref())
                && let Some(source) = packet.scene.paint(handle)
            {
                if context.amount.is_some_and(|amount| amount > 0.)
                    && let Some(field) = &context.field
                {
                    source.raster.set_liquify(std::sync::Arc::new(layer_core::liquify::State::new(
                        context.original.clone(), field.clone(), source, batch.style.alpha_locked)));
                } else if context.amount.is_none()
                    && batch.kind == layer_render::DabBatchKind::Persistent
                    && batch.stroke_end
                    && source.raster.liquify().is_none()
                {
                    #[derive(Debug)]
                    struct RecordedField;
                    impl layer_core::liquify::Field for RecordedField {
                        fn content_version(&self) -> layer_core::raster::ContentVersion {
                            layer_core::raster::ContentVersion::derive(0, &[])
                        }
                        fn as_any(&self) -> &dyn std::any::Any { self }
                        fn resources(&self, visit: &mut dyn FnMut(u64, usize)) { visit(988, 4096); }
                        fn tiles(&self) -> Vec<[u32; 2]> { vec![[0, 0]] }
                    }
                    let field = context.field.clone().unwrap_or_else(|| std::sync::Arc::new(RecordedField));
                    source.raster.set_liquify(std::sync::Arc::new(layer_core::liquify::State::new(
                        context.original.clone(), field, source, batch.style.alpha_locked)));
                }
            }
        }
        self.dabs += packet.dabs.len();
        if let Some(live) = self.live_edit_frame {
            match live.mode {
                layer_render::LiveEditFrameMode::Preview => {
                    if packet.dab_batches.iter().any(|b| b.kind == layer_render::DabBatchKind::Preview) {
                        self.live_preview_submits += 1;
                        if packet.commit_rasters {
                            self.live_edit_outcomes.push_back(live.outcome(layer_render::LiveEditOutcomeKind::Rendered));
                        }
                    }
                }
                layer_render::LiveEditFrameMode::IntentionalEmpty => {
                    self.live_edit_outcomes.push_back(live.outcome(layer_render::LiveEditOutcomeKind::IntentionalEmpty));
                }
                layer_render::LiveEditFrameMode::Settle => {
                    if packet.dab_batches.iter().any(|b| b.kind == layer_render::DabBatchKind::Persistent) {
                        self.live_settle_submits += 1;
                    }
                }
                layer_render::LiveEditFrameMode::Restore => {}
            }
        }
        if let Some(batch) = packet.dab_batches.iter().rev().find(|b| b.dab_count > 0) {
            self.last_style = Some(batch.style.clone());
        }
        if packet.reset_layers {
            self.reset_submits += 1;
            self.canvas_batches.clear();
        }
        if !packet.restore_rasters.is_empty() {
            self.canvas_batches.clear();
            self.restored_rasters.extend(packet.restore_rasters.iter().map(|(t, r)| (*t, r.identity())));
        }
        for batch in packet.dab_batches {
            if batch.kind == layer_render::DabBatchKind::Persistent && batch.dab_count > 0 {
                let start = batch.first_dab as usize;
                let end = start + batch.dab_count as usize;
                self.canvas_batches.push((batch.stroke_id, batch.style.clone(), packet.dabs[start..end].to_vec()));
            }
        }
        self.recorded_dabs.extend_from_slice(packet.dabs);
        if packet.commit_rasters
            && self.hold_captures
            && let Some((target, revision)) = packet.stamp_publication
        {
            self.held_publications.push((target, revision.clone()));
        }
        let held = if packet.commit_rasters && !self.hold_captures {
            std::mem::take(&mut self.held_publications)
        } else {
            Vec::new()
        };
        for (target, revision) in packet.scene.targets()
            .filter_map(|target| packet.scene.raster(target).map(|revision| (target, revision)))
            .chain(packet.stamp_publication)
            .chain(held.iter().map(|(target, revision)| (*target, revision)))
            .filter(|_| packet.commit_rasters && !self.hold_captures)
        {
            if revision.try_data().is_none() {
                use layer_core::raster::*;
                let plane = if target.is_coverage() { RasterPlane::Mask } else { RasterPlane::Color };
                let descriptor = plane.descriptor(self.document_color());
                let bytes = vec![if descriptor.sample == layer_core::color::SampleType::Float { 0 } else { 128 }; descriptor.byte_len([TILE_SIZE; 2]).unwrap()];
                let mut data = RasterData::default();
                let tile = if self.capture_failure.is_some() { RasterTile::pending(descriptor) } else { RasterTile::backed(TileBlob::encode(descriptor, &bytes).unwrap()) };
                data.tiles.insert(TileKey { plane, coordinate: [0, 0] }, tile);
                revision.publish(Ok(data)).unwrap();
            }
        }
        self.composites += usize::from(packet.composite_all);
        Ok(())
    }
}
/// The selection that a pending or just submitted Coverage operation stores in `mask`.
pub(crate) fn stored_selection(s: &mut UiSession<Recorder>, mask: layer_core::authored::CoverageHandle) -> Option<layer_core::Selection> {
    let target = SourceTarget::Coverage(mask);
    let pending = s.engine.document().artwork.coverage.get(mask).and_then(|source| source.operations.first().cloned());
    pending.or_else(|| s.renderer_mut().pending_operations.iter().find(|(t, _)| *t == target).map(|(_, op)| op.clone()))
        .filter(|op| op.kind == layer_core::RasterOperationKind::Coverage).and_then(|op| op.coverage.selection)
}
pub(crate) fn session(platform: Platform) -> UiSession<Recorder> {
    session_with(Recorder::default(), platform)
}
pub(crate) fn session_with<R: CanvasRenderer>(renderer: R, platform: Platform) -> UiSession<R> {
    let mut session = UiSession::new(
        renderer,
        Document::new(layer_core::PortableId::random(), 1000, 1000, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() }),
        [1000, 1000],
        platform,
    )
    .unwrap();
    session.mutate_session(|m| *m.workspace = WorkspaceState::default()).unwrap();
    session.project_quick_menu_panels();
    session = launched(session);
    session.refresh_panel_copy(false);
    session.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 }).unwrap();
    session
}
pub(crate) fn launched<R: CanvasRenderer>(mut session: UiSession<R>) -> UiSession<R> {
    session.launch_finished = true;
    session
}
pub(crate) fn launching_session(platform: Platform) -> UiSession<Recorder> {
    let mut session = session(platform);
    session.launch_finished = false;
    session
}
pub(crate) struct StampRecorder {
    pub(crate) inner: Recorder,
    pub(crate) requests: Vec<(u64,layer_render::BrushStampRequest)>,
    pub(crate) cancels: usize,
    pub(crate) moving: bool,
    pub(crate) reply: Option<Result<layer_render::ReadbackImage,layer_render::BackendError>>,
    pub(crate) accepts: bool,
    pub(crate) error: bool,
}
impl Default for StampRecorder {
    fn default()->Self {Self{inner:Recorder::default(),requests:Vec::new(),cancels:0,moving:false,reply:None,accepts:true,error:false}}
}
impl StampRecorder {
    pub(crate) fn complete(&mut self,id:u64,value:u8)->*const u8 {
        let bytes=vec![value;4];let pointer=bytes.as_ptr();
        self.reply=Some(Ok(layer_render::ReadbackImage{request_id:id,width:2,height:2,stride:2,bytes}));pointer
    }
}
impl CanvasRenderer for StampRecorder {
    fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
    fn end_wash(&mut self, _: layer_core::authored::SourceTarget, _: layer_core::raster::RasterIdentity) {}
    fn set_display_rate(&mut self, _: u32) {}
    type Error=layer_render::BackendError;
    fn resize_surface(&mut self,w:u32,h:u32)->Result<(),Self::Error>{self.inner.resize_surface(w,h)}
    fn prepare_asset(&mut self,id:&AssetId,image:layer_render::HostImage<'_>)->Result<(),Self::Error>{self.inner.prepare_asset(id,image)}
    fn release_asset(&mut self,id:&AssetId){self.inner.release_asset(id)}
    fn submit(&mut self,packet:layer_render::FramePacket<'_>)->Result<(),Self::Error>{self.inner.submit(packet)}
    fn request_brush_stamp(&mut self,id:u64,request:&layer_render::BrushStampRequest)->Result<bool,Self::Error>{
        if self.error {return Err(layer_render::BackendError("stamp request failed"));}
        self.requests.push((id,request.clone()));Ok(self.accepts)
    }
    fn take_brush_stamp(&mut self)->Option<Result<layer_render::ReadbackImage,Self::Error>>{self.reply.take()}
    fn cancel_brush_stamp(&mut self){self.cancels+=1;}
    fn set_brush_stamp_moving(&mut self,moving:bool){self.moving=moving;}
}
#[derive(Clone, Copy)]
pub(crate) struct TestKey<'a>(pub(crate) &'a str, pub(crate) Option<&'a str>);
impl<'a> From<&'a str> for TestKey<'a> {
    fn from(key: &'a str) -> Self { Self(key, None) }
}
impl<'a> From<(&'a str, &'a str)> for TestKey<'a> {
    fn from((key, latin): (&'a str, &'a str)) -> Self { Self(key, Some(latin)) }
}
pub(crate) fn key<'a>(
    s: &mut UiSession<Recorder>,
    name: impl Into<TestKey<'a>>,
    pressed: bool,
    command: bool,
    editing: bool,
) -> InputReply {
    let TestKey(name, latin) = name.into();
    s.input(UiInput::Key {
        key: name.into(),
        latin: latin.map(str::to_owned),
        pressed,
        repeat: false,
        modifiers: Modifiers {
            command,
            ..Modifiers::default()
        },
        editing,
        divider: None,
    })
    .unwrap()
}
pub(crate) fn pointer_input(id: u64, phase: ContactPhase, kind: PointerKind, button: PointerButton, position: [f32; 2], time_ns: u64) -> UiInput {
    UiInput::Pointer { id, phase, kind, button, position, time_ns }
}
pub(crate) fn pointer(
    s: &mut UiSession<Recorder>,
    id: u64,
    phase: ContactPhase,
    position: [f32; 2],
    button: PointerButton,
) -> InputReply {
    s.input(pointer_input(id, phase, PointerKind::Pen, button, position, 0))
    .unwrap()
}
pub(crate) fn chrome(s: &mut UiSession<Recorder>, event: ChromeEvent, facts: ChromeFacts) -> InputReply {
    s.input(UiInput::Chrome {
        event,
        facts,
        viewport: [1200.0, 900.0],
    })
    .unwrap()
}
pub(crate) fn invoke(session: &mut UiSession<Recorder>, command: CommandId) -> UiChange {
    let mut change = session.dispatch(UiAction::Invoke { command }).unwrap();
    let prepare_move = command == CommandId::Move || (matches!(command, CommandId::Undo | CommandId::Redo)
        && session.layer_interaction.tool == LayerCanvasTool::Move);
    if prepare_move { change.regions |= session.frame(1, 1).unwrap().regions; }
    if command == CommandId::ScaleRotate || prepare_move {
        change.regions |= finish_fixture_content_bounds(session);
    }
    change
}
pub(crate) fn finish_fixture_content_bounds(session: &mut UiSession<Recorder>) -> u32 {
    let mut regions = 0;
    for tick in 1..=4 {
        if !session.content_bounds.busy() { break; }
        regions |= session.frame(tick, tick).unwrap().regions;
        if session.content_bounds.diagnostics()["scan"]["submitted"] != true { continue; }
        let request = session.engine.backend().bounds_requests.last().unwrap();
        let layer_core::ContentScope::Target(target) = request.scope else { panic!("fixture target bounds"); };
        let scene = request.snapshot.view();
        let bounds = request.selection.as_ref().map_or_else(
            || layer_core::Rect::from_extent(scene.target_extent(target)),
            |selection| selection.coverage_bounds().translated(layer_core::offsets::point(scene.target_offset(target).map(|v| -v))),
        );
        session.engine.backend_mut().bounds_reply = Some(Ok(bounds));
        regions |= session.frame(tick + 1, tick + 1).unwrap().regions;
    }
    assert!(!session.content_bounds.busy(), "fixture bounds did not finish");
    regions
}
pub(crate) fn layer(s: &mut UiSession<Recorder>, action: LayerAction) {
    s.dispatch(UiAction::Layer { action }).unwrap();
}
pub(crate) fn customize(s: &mut UiSession<Recorder>, action: CustomizationAction) -> UiChange {
    s.dispatch(UiAction::Customize { action }).unwrap()
}
pub(crate) fn drag(
    s: &mut UiSession<Recorder>,
    item: DockItem,
    phase: ContactPhase,
    position: [f32; 2],
    viewport: [f32; 2],
) -> UiChange {
    s.dispatch(UiAction::DragWorkspace { item, phase, position, viewport, tabs: Default::default(), drop_under: crate::DropSurface::Canvas }).unwrap()
}
pub(crate) fn find_group(
    s: &UiSession<Recorder>,
    viewport: [f32; 2],
    find: impl Fn(&GroupPlacement) -> bool,
) -> GroupPlacement {
    s.layout(viewport).groups.into_iter().find(|g| find(g)).unwrap()
}
pub(crate) fn event(
    session: &UiSession<Recorder>,
    sequence: u64,
    phase: PenPhase,
    pressure: f32,
) -> PenEvent {
    PenEvent {
        device_id: 1,
        sequence,
        timestamp_ns: sequence * 10_000_000,
        view_revision: session.state.camera.revision,
        surface_position: Point {
            x: 200.0 + sequence as f32 * 25.0,
            y: 300.0,
        },
        pressure,
        tilt_radians: [0.0; 2],
        twist_radians: 0.0,
        distance: 0.0,
        phase,
        tool: ToolKind::Pen,
        flags: SampleFlags::PRIMARY,
    }
}
pub(crate) fn preference(s: &mut UiSession<Recorder>, action: PreferenceAction) {
    s.dispatch(UiAction::Preferences { action }).unwrap();
}
pub(crate) fn edit_preference(s: &mut UiSession<Recorder>, id: PreferenceId, value: PreferenceValue) {
    preference(s, PreferenceAction::Edit { id, value });
}
pub(crate) fn record_shortcut<'a>(s: &mut UiSession<Recorder>, id: &str, name: impl Into<TestKey<'a>>, command: bool) {
    let name = name.into();
    preference(s, PreferenceAction::BeginShortcut { id: id.into() });
    assert!(key(s, name, true, command, true).handled);
    key(s, name, false, command, true);
}

impl UiSession<Recorder> {
    pub(crate) fn set_platform(&mut self, platform: Platform) {
        if self.state.platform != platform {
            self.platform_prediction_available = None;
        }
        self.state.platform = platform;
        self.refresh_feedback_config();
        self.state.palette = self
            .state
            .settings
            .palette(self.state.theme, platform, self.system_accent);
        self.refresh_commands();
        self.refresh_shortcuts(true);
    }
}

pub(crate) fn on_surface(s: &UiSession<Recorder>, p: Point) -> Point {
    let m = s.state.camera.document_to_surface();
    Point { x: m[0] * p.x + m[2] * p.y + m[4], y: m[1] * p.x + m[3] * p.y + m[5] }
}

pub(crate) fn pen_at(s: &mut UiSession<Recorder>, sequence: u64, phase: PenPhase, p: [f32; 2]) {
    let mut e = event(s, sequence, phase, 1.);
    e.surface_position = on_surface(s, Point { x: p[0], y: p[1] });
    s.pen(e);
}

pub(crate) fn tile_ids(layout: &DockLayout, panel: Panel) -> Vec<u32> {
    layout.panel(panel).unwrap().tiles().iter().map(|tile| tile.id).collect()
}

pub(crate) fn rectangle([x0, y0, x1, y1]: [f32; 4]) -> layer_core::Selection {
    layer_core::Selection::polygon(vec![
        Point { x: x0, y: y0 }, Point { x: x1, y: y0 },
        Point { x: x1, y: y1 }, Point { x: x0, y: y1 },
    ]).unwrap()
}

pub(crate) fn select(s: &mut UiSession<Recorder>, selection: impl Into<Option<layer_core::Selection>>) {
    let mut working = s.engine.document().working.clone();
    working.selection = selection.into();
    s.layer_edit(layer_core::Edit::Working(working)).unwrap();
    s.frame(1, 1).unwrap();
}

pub(crate) fn notice_text(s: &UiSession<Recorder>) -> Option<&str> {
    s.state.notice.as_ref().map(|n| n.text.as_str())
}

pub(crate) fn custom_filter(id: &str) -> layer_core::EffectDefinition {
    fn literal(value: &mut serde_json::Value) {
        if let Some(message)=value.get("message").and_then(serde_json::Value::as_str) {*value=serde_json::Value::String(message.into());}
        else {match value {serde_json::Value::Object(fields)=>fields.values_mut().for_each(literal),
            serde_json::Value::Array(items)=>items.iter_mut().for_each(literal),_=>{}}}
    }
    let original=layer_core::bundled_effect_catalog().get(id).unwrap();
    let mut value=serde_json::to_value(original).unwrap();literal(&mut value);
    value["program"]["id"]=serde_json::json!(format!("test:{id}"));
    let mut definition:layer_core::EffectDefinition=serde_json::from_value(value).unwrap();
    std::sync::Arc::make_mut(&mut definition.program).wgsl=original.program.wgsl.clone();
    std::sync::Arc::make_mut(&mut definition.program).lookups=original.program.lookups.clone();
    definition
}

pub(crate) fn package_json(categories: Vec<layer_core::EffectCategory>, filters: Vec<layer_core::EffectDefinition>) -> String {
    serde_json::to_string(&layer_core::EffectPackage { format: 2, categories, filters }).unwrap()
}

pub(crate) fn insert_effect(s: &mut UiSession<Recorder>, effect: &str) {
    s.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: effect.into() } }).unwrap();
}

pub(crate) fn add_custom_filters(s: &mut UiSession<Recorder>, filters: Vec<layer_core::EffectDefinition>) {
    let catalog = s.effect_catalog.clone();
    let mut definitions = catalog.filters().to_vec();
    definitions.extend(filters);
    let package = layer_core::EffectPackage::parse(&package_json(catalog.categories().to_vec(), definitions)).unwrap();
    s.effect_catalog = package.resolve(|_| panic!("inline sources")).unwrap();
    s.state.filter_catalog_revision = s.state.filter_catalog_revision.wrapping_add(1);
    s.state.adjustments = effects::catalog(&s.effect_catalog, &s.state.filter_picker, &s.state.localization);
    s.state.filter_categories = effects::categories(&s.effect_catalog, &s.state.localization);
}

pub(crate) fn tile_anchor(layout: &DockLayout, control: ToolbarControl) -> TileAnchor {
    layout.panels.iter().find_map(|panel| panel.tiles().iter()
        .find(|tile| tile.control == control)
        .map(|tile| TileAnchor { panel: panel.id, tile: tile.id })).unwrap()
}

pub(crate) fn assert_operation_undo_redo(s: &mut UiSession<Recorder>, target: SourceTarget, queued: usize, committed: u64, frames: [u64; 2]) {
    invoke(s, CommandId::Undo);
    s.frame(frames[0], frames[0]).unwrap();
    assert_eq!(s.engine.document().target_operations(target).unwrap().len(), queued);
    invoke(s, CommandId::Redo);
    s.frame(frames[1], frames[1]).unwrap();
    assert_eq!(s.engine.document().target_raster(target).unwrap().identity(), committed);
}

pub(crate) fn abandon_layer_drag(s: &mut UiSession<Recorder>, cancel: u8) -> bool {
    pen_at(s, 1, PenPhase::Down, [30., 40.]);
    pen_at(s, 1, PenPhase::Move, [90., 100.]);
    let handled = match cancel {
        0 => { pen_at(s, 1, PenPhase::Cancel, [90., 100.]); true }
        1 => {
            let handled = key(s, "escape", true, false, false).handled;
            key(s, "escape", false, false, false);
            handled
        }
        _ => { s.input(UiInput::Blur).unwrap(); true }
    };
    pen_at(s, 1, PenPhase::Up, [90., 100.]);
    handled
}


pub(crate) fn reopen_capture(capture: &layer_core::ArtworkCapture) -> Document {
    use layer_core::package::{ImmutableBacking, codec::{PreparedPackage, OpenOutcome}};
    let cancelled = std::sync::atomic::AtomicBool::new(false);
    let prepared = PreparedPackage::prepare(capture, None, &cancelled).unwrap();
    let mut bytes = Vec::new(); prepared.write(&mut bytes, &cancelled).unwrap();
    let chunks = bytes.chunks(layer_core::package::MAX_RANGE_BYTES).map(std::sync::Arc::<[u8]>::from).collect();
    let source = layer_core::package::transport::ChunkedBytes::new(chunks).unwrap();
    let backing = ImmutableBacking::new(std::sync::Arc::new(source)).unwrap();
    let OpenOutcome::Candidate { artwork, .. } = layer_core::package::codec::open(backing, Default::default(), &cancelled).unwrap() else { panic!("editable artwork"); };
    let document = Document::from_artwork(artwork).unwrap();
    let capture = layer_core::Editor::new(document.clone()).capture(0, document.output().context.clone()).unwrap();
    let rewritten = PreparedPackage::prepare(&capture, None, &cancelled).unwrap();
    assert_eq!(rewritten.manifest(), prepared.manifest());
    document
}
pub(crate) fn package_roundtrip(document: &Document) -> Document {
    let capture = layer_core::Editor::new(document.clone()).capture(0, document.output().context.clone()).unwrap();
    reopen_capture(&capture)
}
pub(crate) fn assert_live_artwork_eq(actual: &Document, expected: &Document) {
    let actual = &actual.artwork; let expected = &expected.artwork;
    assert_eq!(actual.id, expected.id);
    assert_eq!(actual.root, expected.root);
    assert_eq!(actual.default_output, expected.default_output);
    assert_eq!(actual.metadata, expected.metadata);
    assert_eq!(actual.extensions, expected.extensions);
    macro_rules! records { ($($store:ident),+) => { $(assert_eq!(actual.$store.iter().collect::<Vec<_>>(), expected.$store.iter().collect::<Vec<_>>(), stringify!($store));)+ }; }
    records!(compositions, stacks, occurrences, paint, objects, coverage, effects, selections, guides, outputs);
}

pub(crate) fn package_bytes(capture: &layer_core::ArtworkCapture) -> Vec<u8> {
    let cancelled = std::sync::atomic::AtomicBool::new(false);
    let prepared = layer_core::package::codec::PreparedPackage::prepare(capture, None, &cancelled).unwrap();
    let mut bytes = Vec::new(); prepared.write(&mut bytes, &cancelled).unwrap();
    bytes
}

pub(crate) fn effect_insertion(document: &Document, draft: layer_core::EffectInstance, name: &str) -> (OccurrenceHandle, layer_core::Edit) {
    use layer_core::authored::{EffectApplication, Occurrence, OccurrenceContent, RecordChange};
    let artwork=&document.artwork;

    let effect=RecordChange::insert(&artwork.effects,EffectApplication::new(draft.program, draft.values, document.composition().size));
    let occurrence=RecordChange::insert(&artwork.occurrences,Occurrence::new(OccurrenceContent::Effect(effect.handle),name));
    let handle=occurrence.handle;
    let stack_handle=document.composition().result;
    let mut stack=artwork.stacks.get(stack_handle).unwrap().clone(); stack.entries.insert(0,handle);
    (handle,layer_core::Edit::Batch(vec![layer_core::Edit::Effect(effect),layer_core::Edit::Occurrence(occurrence),
        layer_core::Edit::Stack(RecordChange::replace(&artwork.stacks,stack_handle,Some(stack)).unwrap())]))
}

pub(crate) fn publish_unbacked_held(s: &mut UiSession<Recorder>) -> (SourceTarget, layer_core::raster::RasterRevision, layer_core::raster::RasterTile) {
    use layer_core::raster::{RasterData, RasterPlane, RasterTile, TileKey};
    let (target, rev) = s.renderer_mut().held_publications.pop().expect("held stamp publication");
    let plane = if target.is_coverage() { RasterPlane::Mask } else { RasterPlane::Color };
    let descriptor = plane.descriptor(s.engine.document().composition().color);
    let tile = RasterTile::pending(descriptor);
    let mut data = RasterData::default();
    data.tiles.insert(TileKey { plane, coordinate: [0, 0] }, tile.clone());
    rev.publish(Ok(data)).unwrap();
    (target, rev, tile)
}

pub(crate) fn back_held_tile(tile: &layer_core::raster::RasterTile, fill: u8) {
    let bytes = vec![fill; tile.descriptor().byte_len([layer_core::raster::TILE_SIZE; 2]).unwrap()];
    tile.publish(Ok(layer_core::raster::TileBlob::encode(tile.descriptor(), &bytes).unwrap())).unwrap();
}
