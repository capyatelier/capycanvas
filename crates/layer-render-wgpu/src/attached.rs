use crate::{GpuRasterError, WgpuRasterizer};
use layer_core::AssetId;
use layer_render::{CanvasRenderer, FramePacket, HostImage, ReadbackImage, TipOutline};

/// Not a CPU fallback: until a GPU device is attached, only UI/viewport
/// bookkeeping is available. Pixel operations fail explicitly. Keep the large
/// GPU owner on the heap so native render-thread stacks can replace it safely.
#[derive(Default)]
pub struct AttachedRenderer(pub Option<Box<WgpuRasterizer>>);
impl AttachedRenderer {
    fn gpu(&mut self) -> Result<&mut WgpuRasterizer, GpuRasterError> {
        self.0.as_deref_mut().ok_or(GpuRasterError::AdapterUnavailable)
    }
}
impl CanvasRenderer for AttachedRenderer {
    fn discard_wash(&mut self, target: layer_core::authored::SourceTarget) { if let Some(gpu) = self.0.as_deref_mut() { gpu.discard_wash(target); } }
    fn wet_status(&mut self) -> layer_render::WetStatus { self.0.as_deref_mut().map(WgpuRasterizer::wet_status).unwrap_or_default() }
    fn end_wash(&mut self, target: layer_core::authored::SourceTarget, pending: layer_core::raster::RasterIdentity) {
        if let Some(gpu) = self.0.as_deref_mut() { gpu.end_wash(target, pending); }
    }
    fn set_display_rate(&mut self, hertz: u32) { if let Some(gpu) = self.0.as_deref_mut() { gpu.set_display_rate(hertz); } }
    fn set_watercolor_evaporation(&mut self, evaporation: f32) { if let Some(gpu) = self.0.as_deref_mut() { gpu.set_watercolor_evaporation(evaporation); } }
    fn is_preparation_pending(error: &Self::Error) -> bool { WgpuRasterizer::is_preparation_pending(error) }
    fn is_memory_refusal(error: &Self::Error) -> bool { WgpuRasterizer::is_memory_refusal(error) }
    fn is_renderer_unavailable(error: &Self::Error) -> bool { WgpuRasterizer::is_renderer_unavailable(error) }
    fn preflight_image_object_affine(&self, scene: layer_core::SceneView<'_>, object: layer_core::authored::ImageObjectHandle,
        affine: layer_core::authored::Affine64, view: layer_render::ViewState,
    ) -> Result<(), Self::Error> {
        self.0.as_deref().ok_or(GpuRasterError::AdapterUnavailable)?.preflight_image_object_affine(scene, object, affine, view)
    }
    fn shader_input(&mut self) { if let Some(gpu) = &self.0 { gpu.shader_input(); } }
    fn shader_idle(&self, idle: bool, speculative_idle: bool) { if let Some(gpu) = &self.0 { gpu.shader_idle(idle, speculative_idle); } }
    fn preparation_key(&self, document: &layer_core::Document) -> Option<std::sync::Arc<dyn layer_render::PreparationKey>> {
        self.0.as_deref().and_then(|gpu| gpu.preparation_key(document))
    }
    fn prepare_context(&mut self, document: &layer_core::Document, brush: &layer_core::BrushSnapshot, context: layer_render::PreparationContext) {
        if let Some(gpu) = &mut self.0 { gpu.prepare_context(document, brush, context); }
    }
    fn shaders_need_update(&self, document: &layer_core::Document, brush: &layer_core::BrushSnapshot, transform: bool) -> bool {
        self.0.as_ref().is_some_and(|gpu| gpu.startup_needs_update(document, brush, transform))
    }
    fn evaluation_context(&self) -> layer_core::authored::EvaluationContext {
        self.0.as_deref().map(CanvasRenderer::evaluation_context).unwrap_or_default()
    }
    fn seed_evaluation_context(&mut self, context: layer_core::authored::EvaluationContext) {
        if let Some(gpu) = self.0.as_deref_mut() { gpu.seed_evaluation_context(context); }
    }
    fn document_color(&self) -> layer_core::color::DocumentColor {
        self.0.as_deref().map(CanvasRenderer::document_color).unwrap_or_default()
    }
    fn adopt_prepared_color(&mut self, color: layer_core::color::DocumentColor) -> Result<bool, Self::Error> {
        self.gpu()?.adopt_prepared_color(color)
    }
    fn supports_tiled_sources(&self) -> bool {
        self.0.as_deref().is_some_and(CanvasRenderer::supports_tiled_sources)
    }
    fn supports_raster_damage(&self) -> bool {
        self.0.as_deref().is_some_and(CanvasRenderer::supports_raster_damage)
    }
    fn region_fits(&self, extent: [u32; 2]) -> bool {
        self.0.as_deref().is_none_or(|gpu| gpu.region_fits(extent))
    }
    fn snap_selection_available(&self, extent: [u32; 2]) -> bool {
        self.0.as_deref().is_some_and(|gpu| gpu.snap_selection_available(extent))
    }
    fn object_weights_loaded(&self) -> bool {
        self.0.as_deref().is_some_and(|gpu| gpu.object_weights_loaded())
    }
    fn snap_loading_progress(&self) -> Option<(u16, u16)> {
        self.0.as_deref().and_then(CanvasRenderer::snap_loading_progress)
    }
    fn load_object_weights(&mut self, bytes: std::sync::Arc<[u8]>) -> Result<(), Self::Error> {
        self.gpu()?.load_object_weights(bytes)
    }
    fn memory_headroom(&self) -> Option<u64> {
        self.0.as_deref().and_then(CanvasRenderer::memory_headroom)
    }
    fn take_paint_timing(&self) -> Option<(u64, f64, bool)> {
        self.0.as_deref().and_then(CanvasRenderer::take_paint_timing)
    }
    fn new_drawing_working_bytes(&self,viewport:[u32;2])->Option<u64> {
        self.0.as_deref().and_then(|gpu|gpu.new_drawing_working_bytes(viewport))
    }
    fn paint_ready(&self, document: &layer_core::Document, brush: &layer_core::BrushSnapshot, transform: bool) -> bool {
        self.0.as_ref().is_none_or(|gpu| gpu.paint_ready(document, brush, transform))
    }
    fn brush_unavailable(&self, document: &layer_core::Document, brush: &layer_core::BrushSnapshot, transform: bool) -> bool {
        self.0.as_ref().is_some_and(|gpu| gpu.brush_unavailable(document, brush, transform))
    }
    fn brush_loading_progress(&self, document: &layer_core::Document, brush: &layer_core::BrushSnapshot, transform: bool) -> Option<(u16, u16)> {
        self.0.as_ref().and_then(|gpu| gpu.brush_loading_progress(document, brush, transform))
    }
    fn submission_turn(&mut self, packet: FramePacket<'_>, preview: Option<&layer_render::TransformPreview>) -> layer_render::SubmissionTurn<Self::Error> {
        self.0.as_mut().map_or(layer_render::SubmissionTurn::Refused(layer_render::Refusal { stroke: packet.operation(), drawn: 0, hits: 0 }, GpuRasterError::AdapterUnavailable), |gpu| gpu.submission_turn(packet, preview))
    }
    fn submit_ready(&mut self, ready: layer_render::ReadySubmission, packet: FramePacket<'_>) -> Result<(), Self::Error> {
        self.gpu()?.submit_ready(ready, packet)
    }
    fn take_refused_stroke(&mut self) -> Option<layer_render::Refusal> { self.0.as_mut()?.take_refused_stroke() }
    fn can_capture_raster(&self) -> bool {
        self.0.as_ref().is_none_or(|gpu| gpu.can_capture_raster())
    }
    fn poll_pending(&mut self, view: layer_render::ViewState) -> Result<(), Self::Error> {
        if let Some(gpu) = self.0.as_mut() { gpu.poll_pending(view)?; }
        Ok(())
    }
    fn has_pending_submission(&self) -> bool { self.0.as_ref().is_some_and(|gpu| gpu.has_pending_submission()) }
    fn set_stamp_display(&mut self, display: layer_render::StampDisplay) {
        if let Some(gpu) = self.0.as_mut() {
            gpu.set_stamp_display(display);
        }
    }
    fn set_live_edit_frame(&mut self, frame: Option<layer_render::LiveEditFrame>) {
        if let Some(gpu) = self.0.as_mut() {
            gpu.set_live_edit_frame(frame);
        }
    }
    fn set_scene_preview_active(&mut self, active: bool) {
        if let Some(gpu) = self.0.as_mut() {
            gpu.set_scene_preview_active(active);
        }
    }
    fn take_live_edit_outcome(&mut self) -> Option<layer_render::LiveEditOutcome> {
        self.0.as_mut()?.take_live_edit_outcome()
    }
    fn has_live_edit_outcomes(&self) -> bool {
        self.0.as_ref().is_some_and(|gpu| gpu.has_live_edit_outcomes())
    }
    fn expedite_pending_merge(&mut self) {
        if let Some(gpu) = self.0.as_mut() {
            gpu.expedite_pending_merge();
        }
    }
    fn cancel_active_stamp(&mut self, target: layer_core::authored::SourceTarget, stroke_id: layer_core::StrokeId) {
        if let Some(gpu) = self.0.as_mut() {
            gpu.cancel_active_stamp(target, stroke_id);
        }
    }
    fn can_submit(&self) -> bool {
        self.0.as_ref().is_none_or(|gpu| gpu.can_submit())
    }
    fn next_frame(&self) -> layer_render::FrameDemand { self.0.as_ref().map_or(layer_render::FrameDemand::Wait, |gpu| gpu.next_frame()) }
    fn waits_for_frame_slot(&self) -> bool { self.0.as_ref().is_some_and(|gpu| gpu.waits_for_frame_slot()) }
    fn skipped_filter_previews(&self) -> u64 { self.0.as_ref().map_or(0, |gpu| gpu.skipped_filter_previews()) }
    fn refused_filter_bakes(&self) -> u64 { self.0.as_ref().map_or(0, |gpu| gpu.refused_filter_bakes()) }
    fn prepare_moving_layer(&mut self, layer: Option<layer_core::authored::OccurrenceHandle>) {
        if let Some(gpu) = self.0.as_mut() {
            gpu.prepare_moving_layer(layer);
        }
    }
    fn prepare_moving_pixels(&mut self, pixels: Vec<(layer_core::authored::SourceTarget, layer_core::Selection)>) {
        if let Some(gpu) = self.0.as_mut() {
            gpu.prepare_moving_pixels(pixels);
        }
    }
    fn prepare_retouch(&mut self, retouch: Option<&layer_render::RetouchPreparation>) {
        if let Some(gpu) = self.0.as_mut() {
            gpu.prepare_retouch(retouch);
        }
    }
    fn prepare_regions(&mut self, regions:Option<&layer_render::RegionPreparation>) {
        if let Some(gpu)=self.0.as_mut() {gpu.prepare_regions(regions);}
    }
    fn prepare_outline_map(&mut self, wish: Option<&layer_render::OutlineMapWish>) {
        if let Some(gpu) = self.0.as_mut() { gpu.prepare_outline_map(wish); }
    }
    fn take_outline_map(&mut self) -> Option<layer_render::OutlineMap> {
        self.0.as_mut()?.take_outline_map()
    }
    fn warm_looks(&mut self) { if let Some(gpu) = self.0.as_mut() { gpu.warm_looks(); } }
    fn prepare_look(&mut self, request: Option<&layer_render::LookRequest>) { if let Some(gpu) = self.0.as_mut() { gpu.prepare_look(request); } }
    fn take_look(&mut self) -> Option<layer_render::Look> { self.0.as_mut()?.take_look() }
    fn take_retouch_miss(&mut self) -> Option<layer_core::StrokeId> {
        self.0.as_mut()?.take_retouch_miss()
    }
    fn retire_stroke_sources(&mut self) {
        if let Some(gpu) = self.0.as_mut() {
            gpu.retire_stroke_sources();
        }
    }

    fn set_transform_preview(
        &mut self,
        preview: Option<&layer_render::TransformPreview>,
    ) -> Result<(), Self::Error> {
        self.gpu()?.set_transform_preview(preview)
    }
    fn set_fill_preview(&mut self,preview:Option<layer_render::FillPreview>) {if let Some(gpu)=&mut self.0 {gpu.set_fill_preview(preview);}}
    fn fill_preview_ready(&self)->Option<(u64,u64)> {self.0.as_ref().and_then(|gpu|gpu.fill_preview_ready())}
    fn set_fill_reveal(&mut self,reveal:Option<layer_render::FillReveal>) {if let Some(gpu)=&mut self.0 {gpu.set_fill_reveal(reveal);}}
    fn resume_retained(&mut self, document: &layer_core::Document) -> bool { self.0.as_mut().is_some_and(|gpu| gpu.resume_retained(document)) }
    fn showing_drawing(&self) -> bool { self.0.as_ref().is_some_and(|gpu| gpu.showing_drawing()) }
    fn showing_navigator(&self) -> bool { self.0.as_ref().is_some_and(|gpu| gpu.showing_navigator()) }
    fn set_navigator_visible(&mut self, visible: bool) { if let Some(gpu) = &mut self.0 { gpu.set_navigator_visible(visible); } }
    fn follows_contact(&self) -> bool { self.0.as_ref().is_some_and(|gpu| gpu.follows_contact()) }
    fn set_canvas_transition(&mut self, fade: layer_render::CanvasFade) { if let Some(gpu)=&mut self.0 {gpu.set_canvas_transition(fade);} }
    fn request_effect_analysis(&mut self, query: layer_core::ArtworkQuery) -> Result<bool, Self::Error> { self.gpu()?.request_effect_analysis(query) }
    fn take_effect_analysis(&mut self) -> Option<Result<(), Self::Error>> { self.0.as_mut()?.take_effect_analysis() }
    fn accept_effect_analysis(&mut self) -> Result<(), Self::Error> { self.gpu()?.accept_effect_analysis() }
    fn cancel_effect_analysis(&mut self) { if let Some(gpu) = self.0.as_mut() { gpu.cancel_effect_analysis(); } }
    fn retain_effect_analyses(&mut self, layers: &[layer_core::authored::OccurrenceHandle]) -> Result<(), Self::Error> {
        self.0.as_mut().map_or(Ok(()), |gpu| gpu.retain_effect_analyses(layers))
    }
    fn request_snapshot(&mut self, request: layer_render::SnapshotRequest) -> Result<bool, Self::Error> {
        self.gpu()?.request_snapshot(request)
    }
    fn take_snapshot(&mut self) -> Option<Result<layer_render::SnapshotResult, Self::Error>> {
        self.0.as_mut()?.take_snapshot()
    }
    fn cancel_snapshot(&mut self) {
        if let Some(gpu) = self.0.as_mut() { gpu.cancel_snapshot(); }
    }
    fn request_color_sample(
        &mut self,
        request: layer_render::ColorSampleRequest,
    ) -> Result<bool, Self::Error> {
        self.gpu()?.request_color_sample(request)
    }
    fn take_color_sample(&mut self) -> Option<Result<layer_render::ColorSample, Self::Error>> {
        self.0.as_mut()?.take_color_sample()
    }
    fn request_region(
        &mut self,
        request: layer_render::RegionTask,
    ) -> Result<bool, Self::Error> {
        self.gpu()?.request_region(request)
    }
    fn take_region(&mut self) -> Option<Result<layer_render::RegionOutput, Self::Error>> {
        self.0.as_mut()?.take_region()
    }
    fn cancel_region(&mut self) {
        if let Some(gpu) = self.0.as_mut() {
            gpu.cancel_region();
        }
    }
    fn paint_selection(&mut self, update: &layer_render::SelectionPaint) -> Result<bool,Self::Error> {
        self.gpu()?.paint_selection(update)
    }
    fn take_selection_paint(&mut self) -> Option<Result<layer_render::SelectionPaintResult,Self::Error>> {
        (self.0.as_mut()?).take_selection_paint()
    }
    fn cancel_selection_paint(&mut self) {
        if let Some(gpu) = self.0.as_mut() { gpu.cancel_selection_paint(); }
    }
    fn set_quick_mask_thumbnail(&mut self, selection: Option<&layer_core::Selection>) {
        if let Some(gpu) = self.0.as_mut() { gpu.set_quick_mask_thumbnail(selection); }
    }
    fn set_selection_overlay(&mut self, overlay: Option<layer_render::SelectionOverlay>) {
        if let Some(gpu) = self.0.as_mut() { gpu.set_selection_overlay(overlay); }
    }
    fn set_clipping_preview(&mut self, shadows: bool, highlights: bool) {
        if let Some(gpu) = self.0.as_mut() { gpu.set_clipping_preview(shadows, highlights); }
    }
    fn set_vector_preview(&mut self, preview: Option<layer_render::VectorPreview>) {
        if let Some(gpu) = self.0.as_mut() { gpu.set_vector_preview(preview); }
    }
    fn set_vector_selection(&mut self, selection: Option<&layer_core::authored::VectorItemSelection>) {
        if let Some(gpu) = self.0.as_mut() { gpu.set_vector_selection(selection); }
    }
    fn set_working_layer(&mut self, layer: Option<layer_core::OccurrenceHandle>) {
        if let Some(gpu) = self.0.as_mut() { gpu.set_working_layer(layer); }
    }
    fn prepare_liquify(&mut self, targets: Vec<layer_core::SourceTarget>) {
        if let Some(gpu) = self.0.as_mut() { gpu.prepare_liquify(targets); }
    }
    fn set_vector_motion(&mut self, motion: Option<layer_render::VectorMotion>) {
        if let Some(gpu) = self.0.as_mut() { gpu.set_vector_motion(motion); }
    }
    fn set_vector_motion_paths(&mut self, paths: Option<std::sync::Arc<[layer_core::authored::vector::PathItem]>>) {
        if let Some(gpu) = self.0.as_mut() { gpu.set_vector_motion_paths(paths); }
    }
    fn set_edited_layer(&mut self, edited: Option<layer_render::EditedLayer>) {
        if let Some(gpu) = self.0.as_mut() { gpu.set_edited_layer(edited); }
    }
    fn set_paper_overlay(&mut self, overlay: Option<layer_render::PaperOverlay>) {
        if let Some(gpu) = self.0.as_mut() { gpu.set_paper_overlay(overlay); }
    }
    fn paper_overlay_ready(&self, paper: &layer_core::paper::PaperBinding) -> bool {
        self.0.as_ref().is_some_and(|gpu| gpu.paper_overlay_ready(paper))
    }
    fn set_crop_overlay(&mut self, overlay: Option<layer_render::CropOverlay>) {
        if let Some(gpu) = self.0.as_mut() { gpu.set_crop_overlay(overlay); }
    }
    fn set_selection_outline(
        &mut self,
        selection: Option<&layer_core::Selection>,
    ) -> Result<(), Self::Error> {
        self.gpu()?.set_selection_outline(selection)
    }
    fn request_effect_validation(
        &mut self,
        request: layer_render::EffectValidationRequest,
    ) -> Result<bool, Self::Error> {
        self.gpu()?.request_effect_validation(request)
    }
    fn take_effect_validation(&mut self) -> Option<layer_render::EffectValidationResult> {
        self.0.as_mut()?.take_effect_validation()
    }
    fn set_telemetry_enabled(&mut self, enabled: bool) {
        if let Some(gpu) = &mut self.0 {
            gpu.set_telemetry_enabled(enabled);
        }
    }
    fn telemetry(&self) -> layer_render::RendererTelemetry {
        self.0.as_ref().map(|g| g.telemetry()).unwrap_or_default()
    }
    type Error = GpuRasterError;
    fn request_filter_previews(
        &mut self,
        request: layer_render::FilterPreviewRequest,
    ) -> Result<bool, Self::Error> {
        self.gpu()?.request_filter_previews(request)
    }
    fn take_filter_previews(
        &mut self,
    ) -> Option<Result<layer_render::FilterPreviewImage, Self::Error>> {
        self.0.as_mut()?.take_filter_previews()
    }
    fn cancel_filter_previews(&mut self) {
        if let Some(gpu) = &mut self.0 { gpu.cancel_filter_previews(); }
    }
    fn request_thumbnail(
        &mut self,
        id: u64,
        target: layer_render::ThumbnailTarget,
    ) -> Result<(), Self::Error> {
        self.gpu()?.request_thumbnail(id, target)
    }
    fn take_thumbnail(&mut self) -> Option<Result<ReadbackImage, Self::Error>> {
        self.0.as_mut()?.take_thumbnail()
    }
    fn request_brush_stamp(&mut self,id:u64,request:&layer_render::BrushStampRequest)->Result<bool,Self::Error> {
        self.gpu()?.request_brush_stamp(id,request)
    }
    fn take_brush_stamp(&mut self)->Option<Result<ReadbackImage,Self::Error>> {self.0.as_mut()?.take_brush_stamp()}
    fn cancel_brush_stamp(&mut self) { if let Some(gpu) = &mut self.0 { gpu.cancel_brush_stamp(); } }
    fn set_brush_stamp_moving(&mut self, moving: bool) { if let Some(gpu) = &mut self.0 { gpu.set_brush_stamp_moving(moving); } }
    fn tip_outline(&self, id: &AssetId) -> Option<&TipOutline> {
        self.0.as_ref()?.tip_outline(id)
    }
    fn tip_bounds(&self, id: &AssetId) -> Option<layer_render::TipBounds> {
        self.0.as_ref()?.tip_bounds(id)
    }
    fn resize_surface(&mut self, width: u32, height: u32) -> Result<(), Self::Error> {
        if let Some(gpu) = &mut self.0 {
            gpu.resize_surface(width, height)?;
        }
        Ok(())
    }
    fn prepare_asset(&mut self, id: &AssetId, image: HostImage<'_>) -> Result<(), Self::Error> {
        self.gpu()?.prepare_asset(id, image)
    }
    fn prepare_project_asset(&mut self, id: &AssetId, source: layer_core::ProjectAsset) -> Result<(), Self::Error> {
        self.gpu()?.prepare_project_asset(id, source)
    }
    fn release_asset(&mut self, id: &AssetId) {
        if let Some(gpu) = &mut self.0 {
            gpu.release_asset(id);
        }
    }
    fn submit(&mut self, packet: FramePacket<'_>) -> Result<(), Self::Error> {
        self.gpu()?.submit(packet)
    }
}

#[test]
fn attached_renderer_forwards_fill_preview_and_reveal() {
    let document=crate::layer_tests::placement::paint_document([32;2],"Native fill preview");
    let preview=layer_render::FillPreview {transaction:1,revision:2,target:crate::layer_tests::placement::target(&document),
        operations:vec![layer_core::RasterOperation {placement:layer_core::Affine::IDENTITY,
            coverage:crate::layer_tests::placement::reveal_all([32;2],[0;2]),kind:layer_core::RasterOperationKind::Fill {
                color:[1.,0.,0.,1.],texture:Default::default(),alpha_locked:false,edges: None, underfill:None}}]};
    let reveal=layer_render::FillReveal {transaction:1,center:[16.;2],radius:8.};
    let mut renderer=AttachedRenderer(Some(Box::new(WgpuRasterizer::new_native_headless(Default::default()).unwrap())));
    renderer.set_fill_preview(Some(preview.clone()));renderer.set_fill_reveal(Some(reveal));
    assert_eq!(renderer.0.as_ref().unwrap().fill_preview.as_ref().map(layer_render::FillPreview::key),Some(preview.key()));
    assert_eq!(renderer.0.as_ref().unwrap().fill_reveal,Some(reveal));
    assert_eq!(renderer.fill_preview_ready(),None);
    crate::test_support::submit_settled(renderer.0.as_mut().unwrap(),crate::test_support::packet(document.scene(),[32;2]));
    let shown=renderer.0.as_mut().unwrap().readback_srgb_rgba8().unwrap();assert_eq!(&shown[..4],&[255,0,0,255]);
    assert_eq!(renderer.fill_preview_ready(),Some((1,2)));
    renderer.set_fill_preview(None);renderer.set_fill_reveal(None);
    assert_eq!(renderer.fill_preview_ready(),None);
    assert!(renderer.0.as_ref().unwrap().fill_preview.is_none());assert_eq!(renderer.0.as_ref().unwrap().fill_reveal,None);
}

#[test]
fn renderer_replacement_keeps_native_stack_usage_bounded() {
    assert_eq!(std::mem::size_of::<AttachedRenderer>(), std::mem::size_of::<usize>());
}

#[test]
fn analysis_retention_before_device_attachment_needs_no_gpu() {
    let mut renderer=AttachedRenderer::default();
    renderer.retain_effect_analyses(&[layer_core::OccurrenceHandle::from_index(3),layer_core::OccurrenceHandle::from_index(7)]).unwrap();
    renderer.retain_effect_analyses(&[]).unwrap();
    assert!(renderer.0.is_none());
}
