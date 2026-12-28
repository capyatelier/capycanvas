//! Worker-owned exact document capture. The immutable snapshot shares backing
//! with saving; only the requested region and its dependencies become GPU pixels.
use super::*;
use layer_core::color::source::{SourceChannels, SourceInterpretation};
use layer_core::raster::{RasterData, RasterPlane};
use layer_core::authored::{ArtworkCapture, SceneIndex};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Conservative request planning ceiling, separate from codec/output buffers,
/// retained compressed sources and driver/pipeline memory. This is not a device
/// memory qualification; hosts must also enforce their measured process budget.
const PLANNED_PIXEL_BYTES: u64 = 512 * 1024 * 1024;

/// Share before worker initialization so cancellation also applies to setup.
#[derive(Clone, Default)]
pub struct CaptureControl {
    cancelled: Arc<AtomicBool>,
    pub(super) decode_wake: Arc<std::sync::Mutex<Option<std::task::Waker>>>,
    output_rows: Arc<AtomicU32>,
    allocation_peaks: Option<Arc<std::sync::Mutex<CaptureAllocationPeaks>>>,
}
/// Allocator observations at capture allocation boundaries, including readback
/// staging. Driver-private memory and retained CPU sources are separate charges.
/// With `SnapshotGpu`, these cover the entire shared device; do not add its live
/// canvas allocations a second time when computing an aggregate process bound.
#[derive(Clone, Copy, Debug, Default)]
pub struct CaptureAllocationPeaks {
    pub observations: u64,
    pub allocated_bytes: u64,
    pub reserved_bytes: u64,
}
impl CaptureControl {
    /// Opt-in diagnostics; ordinary capture does not query the GPU allocator.
    pub fn with_allocation_tracking() -> Self {
        Self {
            allocation_peaks: Some(Default::default()),
            ..Self::default()
        }
    }
    pub fn allocation_peaks(&self) -> Option<CaptureAllocationPeaks> {
        self.allocation_peaks.as_ref().map(|p| *p.lock().unwrap())
    }
    fn observe_allocations(&self, device: &wgpu::Device) {
        if let Some(peaks) = &self.allocation_peaks
            && let Some(report) = device.generate_allocator_report()
        {
            let mut peaks = peaks.lock().unwrap();
            peaks.observations += 1;
            peaks.allocated_bytes = peaks.allocated_bytes.max(report.total_allocated_bytes);
            peaks.reserved_bytes = peaks.reserved_bytes.max(report.total_reserved_bytes);
        }
    }
    pub fn cancel(&self) {
        layer_core::cancel(&self.cancelled);
        {
            let wake = self.decode_wake.lock().unwrap().take();
            if let Some(waker) = wake { waker.wake(); }
        }
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
    /// Share cancellation with a source decoder without borrowing its worker job.
    pub fn cancellation_flag(&self) -> &AtomicBool {
        &self.cancelled
    }
    pub fn output_rows(&self) -> u32 {
        self.output_rows.load(Ordering::Relaxed)
    }
    pub(super) fn check(&self) -> Result<(), GpuRasterError> {
        if self.is_cancelled() {
            Err(GpuRasterError::Color("Snapshot capture cancelled".into()))
        } else {
            Ok(())
        }
    }
    pub(super) async fn await_raster(
        &self,
        root: &layer_core::raster::RasterRevision,
    ) -> Result<Arc<RasterData>, GpuRasterError> {
        self.check()?;
        let result = root.await_data_cancellable(&self.cancelled).await;
        self.check()?;
        result.map_err(GpuRasterError::Color)
    }
    pub(super) async fn await_tile(
        &self,
        tile: &layer_core::raster::RasterTile,
    ) -> Result<Arc<layer_core::raster::TileBlob>, GpuRasterError> {
        self.check()?;
        let result = tile.await_backing_cancellable(&self.cancelled).await;
        self.check()?;
        result.map_err(GpuRasterError::Color)
    }
}

/// Sendable device ownership for a snapshot worker. Shares the live device and
/// pipeline cache, never its mutable paint pages, scene buffers or input state.
#[derive(Clone)]
pub struct SnapshotGpu {
    #[cfg(target_arch = "wasm32")]
    encoder: Option<raster::BrowserRasterEncoder>,
    #[cfg(target_arch = "wasm32")]
    image_decoder: Option<crate::BrowserImageDecoder>,
    #[cfg(target_arch = "wasm32")]
    raster_decoder: Option<crate::BrowserRasterDecoder>,
    #[cfg(target_arch = "wasm32")]
    nearest_coordinate_decoder: Option<crate::BrowserNearestCoordinateDecoder>,
    analyses: Vec<Arc<crate::effect_analysis::Prepared>>,
    pub(crate) preparation_wake: Option<Arc<dyn Fn()+Send+Sync>>,
    factory: RendererFactory,
    device: PipelineDevice,
    queue: wgpu::Queue,
}
#[cfg(target_arch="wasm32")]
impl SnapshotGpu {
    fn install_browser_workers(&self,renderer:&mut WgpuRasterizer) {
        if let Some(encoder)=self.encoder.clone() {renderer.set_browser_raster_encoder(encoder);}
        if let Some(decoder)=self.image_decoder.clone() {renderer.set_browser_image_decoder(decoder);}
        if let Some(decoder)=self.raster_decoder.clone() {renderer.set_browser_raster_decoder(decoder);}
        if let Some(decoder)=self.nearest_coordinate_decoder.clone() {renderer.set_browser_nearest_coordinate_decoder(decoder);}
    }
}
impl WgpuRasterizer {
    /// CPU exact source samples shared with this canvas's snapshot workers.
    /// These allocations are separate from GPU allocator reports.
    pub fn source_sample_cache_stats(&self) -> layer_core::raster::DecodedTileCacheStats {
        self.device.source_samples.stats()
    }
    pub fn source_sample_cache(&self) -> Arc<layer_core::raster::DecodedTileCache> { self.device.source_samples.clone() }
    pub fn snapshot_gpu(&self) -> SnapshotGpu {
        SnapshotGpu {
            analyses: self.effect_analyses.clone(),
            preparation_wake: self.preparation_wake.clone(),
            factory: self.factory.clone(),
            #[cfg(target_arch = "wasm32")]
            encoder: self.browser_raster_encoder(),
            #[cfg(target_arch = "wasm32")]
            image_decoder: self.browser_image_decoder.clone(),
            #[cfg(target_arch = "wasm32")]
            raster_decoder: self.browser_raster_decoder.clone(),
            #[cfg(target_arch = "wasm32")]
            nearest_coordinate_decoder: self.browser_nearest_coordinate_decoder.clone(),
            device: self.device.clone(),
            queue: self.queue.clone(),
        }
    }
}
impl SnapshotGpu {
    pub fn memory_snapshot(&self) -> Option<layer_render::MemorySnapshot> { self.factory.memory_snapshot() }
    pub fn budget_snapshot(&self) -> Option<std::sync::Arc<layer_render::MemoryBudgetSummary>> { self.factory.budget_snapshot() }
    #[cfg(feature = "test-support")]
    pub fn on_gpu_done(&self, callback: impl FnOnce() + Send + 'static) { self.device.on_queue_done(&self.queue, callback); }
    pub fn memory_device(&self) -> layer_core::MemoryDevice { self.factory.memory_device() }

    pub fn memory_headroom(&self) -> Option<u64> {
        Some(self.factory.memory_budget().import_headroom_bytes())
    }
    pub fn snap_selection_available(&self, extent: [u32; 2]) -> bool {
        self.factory.snap_selection_available(extent)
    }
    pub fn object_weights_loaded(&self) -> bool {
        self.factory.object_weights_loaded()
    }
    pub fn new_drawing_working_bytes(&self,viewport:[u32;2])->u64 {
        crate::memory::new_drawing_working_bytes(viewport,self.factory.unified_memory())
    }
    pub fn preflight_image_object_affine(&self,scene:SceneView<'_>,object:layer_core::ImageObjectHandle,
        affine:layer_core::Affine64,view:layer_render::ViewState,
    )->Result<(),GpuRasterError> {
        crate::object_sampling::preflight_object_affine(scene,object,affine,view,self.device.limits().max_storage_buffer_binding_size)
    }

    /// Run on the file/inspection worker. Cloned handles keep the device alive
    /// through this job even if its canvas closes; loss still fails the job.
    pub fn capture(&self, capture: ArtworkCapture, control: CaptureControl) -> Result<SnapshotRenderer, GpuRasterError> {
        SnapshotRenderer::construct(scene_from_capture(capture)?, SceneScope::All, control, self)
    }
    pub fn scoped_transfer_artwork(scene:&SceneSnapshot,additional:&[SourceTarget])->layer_core::Artwork {
        let mut required=capture_targets(scene.view(),&scene.scope);
        required.extend_from_slice(additional);
        scene.scoped_transfer_artwork(&required)
    }
    pub fn capture_scene(&self, scene: Arc<SceneSnapshot>, scope: SceneScope, control: CaptureControl) -> Result<SnapshotRenderer, GpuRasterError> {
        SnapshotRenderer::construct(scene, scope, control, self)
    }
    pub async fn capture_scene_async(&self, scene: Arc<SceneSnapshot>, scope: SceneScope, control: CaptureControl) -> Result<SnapshotRenderer, GpuRasterError> {
        SnapshotRenderer::construct_async(scene, scope, control, self).await
    }
}

pub fn scene_from_capture(capture: ArtworkCapture) -> Result<Arc<SceneSnapshot>, GpuRasterError> {
    let index = Arc::new(SceneIndex::build(&capture.artwork).map_err(GpuRasterError::Color)?);
    let context = capture.artwork.outputs.get(capture.artwork.default_output).ok_or(GpuRasterError::InvalidExtent)?.context.clone();
    let mut scene = SceneSnapshot::new((*capture.artwork).clone(), index, capture.checkpoint.owner,
        capture.checkpoint.artwork_generation, context);
    scene.memory = capture.memory().cloned();
    #[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "Shared scene ownership includes single-threaded Wasm Liquify fields"))]
    let scene = Arc::new(scene);
    Ok(scene)
}

pub(super) fn capture_targets(scene: SceneView<'_>, scope: &SceneScope) -> Vec<SourceTarget> {
    if let SceneScope::Reference(leaf) = scope {
        if !scene.visible(*leaf) { return Vec::new(); }
        let all = scene.with_scope(&SceneScope::All);
        let mut contributors = vec![*leaf];
        if let Some(base) = all.clipping_base(*leaf).filter(|&base| all.visible(base)) {
            contributors.push(base);
            contributors.extend(all.descendants(base).into_iter().filter(|&h| all.visible(h)));
        }
        return all.targets().filter(|target| {
            let Some(owner) = all.source_owner(*target) else { return false; };
            let needed = contributors.contains(&owner) || target.is_coverage() && contributors.iter().any(|&h| layer_core::descends_from(all, h, Some(owner)));
            needed && (owner == *leaf || target.is_coverage() || all.visible(owner)) && (!target.is_coverage() || all.mask(owner).is_some_and(|(use_, _)| use_.enabled))
        }).collect();
    }
    let contributors = match scope {
        SceneScope::Raw(target) => return vec![*target],
        SceneScope::EffectInput(before) => layer_core::composite_input_layers(scene, *before),
        _ => scene.order().iter().copied().filter(|&h| scene.visible(h)).collect(),
    };
    scene.targets().filter(|target| {
        let Some(owner) = scene.source_owner(*target) else { return false; };
        let needed = contributors.contains(&owner) || target.is_coverage() && contributors.iter().any(|&h| layer_core::descends_from(scene, h, Some(owner)));
        needed && scene.visible(owner) && (!target.is_coverage() || scene.mask(owner).is_some_and(|(use_,_)| use_.enabled))
    }).collect()
}

fn nesting(scene: SceneView<'_>) -> u64 {
    scene.order().iter().map(|&h| std::iter::successors(Some(h), |&h| scene.evaluation_parent(h)).count()).max().unwrap_or(0) as u64
}

struct RawPlan {
    plan:layer_core::TransformPixelsTarget,
    sources:Vec<(RasterPlane,Arc<scene::placement::Placement>)>,
}
impl std::ops::Deref for RawPlan {type Target=layer_core::TransformPixelsTarget;fn deref(&self)->&Self::Target {&self.plan}}
impl RawPlan {fn planes(&self)->Vec<RasterPlane> {self.sources.iter().map(|(plane,_)|*plane).collect()}}

pub struct SnapshotRenderer {
    scene: Arc<SceneSnapshot>,
    scope: SceneScope,
    offset: layer_core::Point,
    raw_plan: Option<RawPlan>,
    analysis_ready: std::collections::HashSet<OccurrenceHandle>,
    pub(crate) sdr_rendition: Option<layer_core::color::hdr::SdrRendition>,
    local_tone: Option<Arc<layer_core::color::hdr::LocalToneGuide>>,
    gpu_local_tone: Option<Arc<crate::local_tone::GpuToneGuide>>,
    renderer: WgpuRasterizer,
    pipelines_ready: bool,
    scene_pipelines_ready: bool,
    backing: HashMap<SourceTarget, Arc<RasterData>>,
    resident: HashMap<SourceTarget, RasterData>,
    extent: [u32; 2],
    output_extent: [u32; 2],
    output_metadata: layer_color::photo::DeliveryMetadata,
    blend_space: layer_core::BlendSpace,
    time: f32,
    planned_pixel_bytes: u64,
    shade_paper: bool,
    control: CaptureControl,
}
impl SnapshotRenderer {
    fn set_raw_plan(&mut self, plan: layer_core::TransformPixelsTarget) {
        let target = plan.capture_target();
        let planes = match plan.scope {
            layer_core::TransformPixelsScope::Mask => vec![RasterPlane::Mask],
            layer_core::TransformPixelsScope::Paint { linked_mask } => {
                let mut planes = vec![RasterPlane::Color];
                if self.backing[&target].has_plane(RasterPlane::WatercolorWetness) {
                    planes.push(RasterPlane::WatercolorWetness);
                }
                if linked_mask { planes.push(RasterPlane::Mask); }
                planes
            }
        };
        let sources=scene::placement::Placement::capture(&plan,self.scene.view(),&planes);
        self.raw_plan = Some(RawPlan {plan,sources});
    }
    fn raw_coordinates(&self) -> Result<Vec<[u32; 2]>, GpuRasterError> {
        let plan = self.raw_plan.as_ref().unwrap();
        let view = self.scene.view();
        let full = || page_coordinates(PixelRect::full(plan.extent)).collect();
        let mut coordinates = std::collections::BTreeSet::new();
        for (plane,placement) in &plan.sources {
            let plane=*plane;
            let target = if plane == RasterPlane::Mask { plan.coverage.map(SourceTarget::Coverage).unwrap_or(plan.target) }
                else { plan.paint.map(SourceTarget::Paint).unwrap_or(plan.target) };
            let transform = &placement.transform;
            if transform.as_affine().is_none() || plane == RasterPlane::Mask && view.coverage(match target {
                SourceTarget::Coverage(handle) => handle, _ => unreachable!(),
            }).is_some_and(|source| source.default_coverage != 0.) { return Ok(full()); }
            let data = &self.backing[&target];
            let base = (plane == RasterPlane::Color).then(|| view.paint_base(target)).flatten();
            for coordinate in page_coordinates(PixelRect::full(plan.extent)) {
                let pieces=placement.footprints_where(page_rect(coordinate),|coordinate|
                    data.tiles.contains_key(&layer_core::raster::TileKey {plane,coordinate})
                        || base.is_some_and(|base|source_access::paint_base_contains(base,coordinate)))?;
                if pieces.iter().any(|piece| !piece.sources.is_empty()) { coordinates.insert(coordinate); }
            }
        }
        Ok(coordinates.into_iter().collect())
    }
    async fn prepare_pipelines(&mut self) -> Result<(), GpuRasterError> {
        if self.pipelines_ready { return Ok(()); }
        self.control.check()?;
        let r = &mut self.renderer;
        let mut required = compile::Needs::default();
        required.render.extend(startup::SourceKinds::for_scene(self.scene.view().with_scope(&self.scope))
            .pipelines(&r.scene_pipelines.source).cloned());
        if let Some(plan) = &self.raw_plan {
            for (plane,placement) in &plan.sources {
                let plane=*plane;
                required.compute.push(r.transforms.as_ref().unwrap().placement_pipeline(plane != RasterPlane::Color, &placement.transform));
                if placement.mesh.is_some() {required.render.push(r.transforms.as_ref().unwrap().mesh_pipelines()[0].clone());}
            }
            required.compute.extend(r.native_edit.as_ref().unwrap().private_pipelines(r.document_color().depth, &plan.planes()));
        } else {
            required.render.push(r.layer_masks.initialize.clone());
            required.compute.extend(r.selection_clip.pipelines().into_iter().cloned());
        }
        required.prepare(&r.compilation).await.map_err(GpuRasterError::Effect)?;
        self.control.check()?;
        self.pipelines_ready = true;
        Ok(())
    }

    async fn prepare_scene_pipelines(&mut self) -> Result<(), GpuRasterError> {
        self.prepare_pipelines().await?;
        if self.scene_pipelines_ready { return Ok(()); }
        let r = &mut self.renderer;
        let view = self.scene.view().with_scope(&self.scope).with_offset(self.offset);
        let mut required = compile::Needs::capture_scene(r,view,self.backing.values().any(|data|data.watercolor.is_some()));
        let paper_id = if self.shade_paper
            && let Some((sheet, _)) = layer_core::paper::lit_paper(view)
            && let Some(surface) = layer_core::paper::surface(view, sheet)
        {
            required.render.push(r.paper_export.get_or_insert_with(||r.recipes.paper_export.get_or_init(||Arc::new(paper::ExportShade::new(&r.device))).clone()).pipeline.clone());
            let binding = layer_core::paper::PaperBinding { surface: Arc::new(surface), target_offset: [0; 2] };
            let id = r.papers.require(&r.device, Some(&r.compilation), &binding, startup::OTHER)?;
            r.papers.require_slope(&r.device, Some(&r.compilation), &id, startup::OTHER);
            required.render.extend(r.papers.slope_pipelines(&id));
            Some(id)
        } else { None };
        let mut scene = r.scene.take().map(Ok).unwrap_or_else(|| scene::Scene::new(r))?;
        let prepared = (|| {
            if !matches!(self.scope, SceneScope::Raw(_)) {
                for (layers, execution) in scene::effect_chains(view,scene::EffectPreparation::Capture) {
                    scene.effects.prepare(r, view, &layers, execution, self.time, 0, self.blend_space)?;
                }
            }
            Ok::<_, GpuRasterError>(())
        })();
        let effects=scene.effects.needs();
        r.scene = Some(scene);
        prepared?;
        effects.prepare(&r.compilation).await.map_err(GpuRasterError::Effect)?;
        required.prepare(&r.compilation).await.map_err(GpuRasterError::Effect)?;
        self.control.check()?;
        if let Some(id) = paper_id {
            self.renderer.prepare_paper_slope_async(&id, &self.control).await?;
        }
        self.scene_pipelines_ready = true;
        Ok(())
    }

    fn construct(scene: Arc<SceneSnapshot>, scope: SceneScope, control: CaptureControl, gpu: &SnapshotGpu) -> Result<Self, GpuRasterError> {
        control.check()?;
        let time = scene.context.elapsed;
        if !time.is_finite() || scene.context.phases.iter().any(|(_,phase)|!phase.is_finite()) {
            return Err(GpuRasterError::Color("Invalid snapshot viewing state".into()));
        }
        let view = scene.view().with_scope(&scope);
        let mut backing = HashMap::new();
        for target in capture_targets(view, &scope) {
            if let Some(root) = view.raster(target) {
                control.check()?;
                backing.insert(target, root.wait_data_cancellable(control.cancellation_flag()).map_err(GpuRasterError::Color)?);
            }
        }
        Self::from_backing(scene, scope, control, gpu, backing)
    }

    async fn construct_async(scene: Arc<SceneSnapshot>, scope: SceneScope, control: CaptureControl, gpu: &SnapshotGpu) -> Result<Self, GpuRasterError> {
        control.check()?;
        let time = scene.context.elapsed;
        if !time.is_finite() || scene.context.phases.iter().any(|(_,phase)|!phase.is_finite()) {
            return Err(GpuRasterError::Color("Invalid snapshot viewing state".into()));
        }
        let roots: Vec<_> = {
            let view = scene.view().with_scope(&scope);
            capture_targets(view, &scope)
                .into_iter()
                .filter_map(|target| view.raster(target).map(|root| (target, root.clone())))
                .collect()
        };
        let mut backing = HashMap::with_capacity(roots.len());
        for (target, root) in roots {
            backing.insert(target, control.await_raster(&root).await?);
        }
        Self::from_backing(scene, scope, control, gpu, backing)
    }

    fn from_backing(
        scene: Arc<SceneSnapshot>,
        scope: SceneScope,
        control: CaptureControl,
        gpu: &SnapshotGpu,
        backing: HashMap<SourceTarget, Arc<RasterData>>,
    ) -> Result<Self, GpuRasterError> {
        control.check()?;
        let time = scene.context.elapsed;
        let view = scene.view().with_scope(&scope);
        let composition = view.composition();
        let extent = composition.size;
        let color = composition.color;
        let mut renderer = WgpuRasterizer::native_capture_on_factory(gpu.factory.clone(), gpu.device.clone(), color)?;
        renderer.prepare_capture_memory(view, extent);
        #[cfg(target_arch = "wasm32")]
        gpu.install_browser_workers(&mut renderer);

        for &handle in view.order() {
            let Some(effect) = view.effect(handle) else { continue; };
            if let Some(phase) = view.effect_handle(handle).and_then(|h| scene.context.phases.iter().find(|(target, _)| *target == h).map(|(_, phase)| *phase)) {
                renderer.effect_clocks.insert(handle, (effect.program.id.clone(), layer_core::EffectClock::at(effect, time, phase)));
            }
        }
        renderer.submitted_context = Some(scene.context.clone());
        renderer.effect_analyses = gpu.analyses.clone();
        renderer.snapshot_cancelled = Some(control.cancelled.clone());
        { renderer.snapshot_decode_wake = Some(control.decode_wake.clone()); }
        renderer.ensure_document_metadata(extent, view)?;
        let sdr_rendition = color.depth.is_float().then_some(view.output().sdr);
        let blend_space = composition.blend;
        let output_metadata = layer_color::photo::DeliveryMetadata {resolution: composition.resolution, photo: (*scene.artwork.metadata).clone(), policy: Default::default()};
        let shade_paper = matches!(scope, SceneScope::All);
        Ok(Self {scene, scope, offset: Default::default(), raw_plan: None, analysis_ready: Default::default(), sdr_rendition, local_tone: None, gpu_local_tone: None,
            renderer, pipelines_ready: false, scene_pipelines_ready: false, backing, resident: HashMap::new(), extent,
            output_extent: extent,
            output_metadata,
            blend_space, time, planned_pixel_bytes: PLANNED_PIXEL_BYTES, shade_paper, control})
    }

    pub fn set_shade_paper(&mut self, shade: bool) {
        if self.shade_paper != shade {
            self.shade_paper = shade;
            self.scene_pipelines_ready = false;
        }
    }

    pub fn identity_source(&self) -> Option<Arc<layer_core::color::source::SourceImage>> {
        let scene = self.scene.view().with_scope(&self.scope).with_offset(self.offset);
        let mut visible = scene.order().iter().copied().filter(|&h| scene.visible(h)
            && scene.occurrence(h).is_some_and(|o| o.opacity > 0.));
        let handle = visible.next()?;
        let occurrence = scene.occurrence(handle)?;
        let source_target = scene.source_target(handle)?;
        if self.offset != layer_core::Point::default() || visible.next().is_some() || !matches!(source_target, SourceTarget::Paint(_)) || occurrence.opacity != 1.
            || scene.parent(handle).is_some() || occurrence.offset != [0; 2] || occurrence.blend != layer_core::LayerBlend::Normal
            || occurrence.attachment.is_clip() || occurrence.mask.as_ref().is_some_and(|m| m.enabled) || !self.backing[&source_target].tiles.is_empty()
            || crate::color_tone(scene, source_target) != 0 { return None; }
        let base = scene.paint_base(source_target)?;
        let source = base.image.storage();
        (base.offset == [0;2] && source.extent == self.extent).then(|| source.clone())
    }

    pub fn extent(&self) -> [u32; 2] {
        self.extent
    }
    pub fn capture_window(&mut self, origin: [i64; 2], extent: [u32; 2]) -> Result<(), GpuRasterError> {
        Arc::make_mut(&mut self.scene).offset = origin.map(|v| -(v as f64));
        self.extent = extent;
        self.output_extent = extent;
        self.renderer.ensure_document_metadata(extent, self.scene.view().with_scope(&self.scope).with_offset(self.offset)).map(|_| ())
    }
    pub fn color(&self) -> layer_core::color::DocumentColor {
        self.renderer.document_color()
    }
    pub fn control(&self) -> CaptureControl {
        self.control.clone()
    }
    /// Full-resolution committed composite, including visible paper but never
    /// checkerboard, proof, monitor conversion, selection or warning overlays.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn histogram(&mut self) -> Result<layer_core::color::histogram::Histogram, GpuRasterError> {
        pollster::block_on(self.histogram_async())
    }
    pub async fn histogram_async(
        &mut self,
    ) -> Result<layer_core::color::histogram::Histogram, GpuRasterError> {
        let mut result = layer_core::color::histogram::Histogram::new(self.color());
        let mut y = 0;
        while y < self.extent[1] {
            self.check_cancelled()?;
            let (height, pixels) = self.read_band_async(y).await?;
            result
                .add(&pixels)
                .map_err(|e| GpuRasterError::Color(e.into()))?;
            y += height;
        }
        self.check_cancelled()?;
        Ok(result)
    }
    fn check_cancelled(&self) -> Result<(), GpuRasterError> {
        self.control.check()
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn read_band(&mut self, y: u32) -> Result<(u32, Vec<[f32; 4]>), GpuRasterError> {
        pollster::block_on(self.read_band_async(y))
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn read_window_band(&mut self, window: [u32; 4], y: u32) -> Result<(u32, Vec<[f32; 4]>), GpuRasterError> {
        pollster::block_on(self.read_window_band_async(window, y))
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn selection_coverage(
        &mut self,
        selection: &Arc<layer_core::Selection>,
        window: [u32; 4],
    ) -> Result<SelectionCoverage, GpuRasterError> {
        pollster::block_on(self.selection_coverage_async(selection, window))
    }

    /// A file worker shares the canvas queue. Complete at most two tile
    /// columns before yielding it through readback; a full 8K-wide effect band
    /// otherwise blocks presentation for several refresh intervals. Preserve
    /// the row-band cache and exact pixel/halo semantics of read_region.
    async fn read_interactive_band(&mut self, [left, width]: [u32; 2], y: u32, rows: u32) -> Result<Vec<[f32; 4]>, GpuRasterError> {
        let band_bytes = u64::from(width) * u64::from(rows) * 16;
        if band_bytes > self.planned_pixel_bytes {
            return Err(GpuRasterError::CaptureBudget { required: band_bytes, limit: self.planned_pixel_bytes });
        }
        let mut band = vec![[0.; 4]; width as usize * rows as usize];
        let mut x=0;
        while x<width {
            self.check_cancelled()?;
            let columns=(2*PAGE_SIZE-(left+x)%PAGE_SIZE).min(width-x);
            // The assembled CPU band stays alive beside each bounded GPU job.
            self.planned_pixel_bytes -= band_bytes;
            let result = self.read_region_async([left + x, y, columns, rows]).await;
            self.planned_pixel_bytes += band_bytes;
            let pixels = result?;
            for (row, source) in pixels.chunks_exact(columns as usize).enumerate() {
                let start = row * width as usize + x as usize;
                band[start..start + columns as usize].copy_from_slice(source);
            }
            x+=columns;
        }
        Ok(band)
    }

    /// Exact linear-premultiplied document RGB. No display conversion, proof,
    /// mask-area tint, checkerboard or UI overlays participate. Waits on this
    /// capture only; call from the owning file/inspection worker.
    async fn capture_region_gpu<T>(
        &mut self,
        [x, y, width, height]: [u32; 4],
        reserved_bytes: u64,
        consume: impl FnOnce(&PipelineDevice, &wgpu::Texture, &mut submission::CommandEncoder) -> T,
    ) -> Result<T, GpuRasterError> {
        self.capture_output_region_gpu([x, y, width, height], scene::Output::Artwork(None), reserved_bytes, consume).await
    }
    async fn capture_output_region_gpu<T>(&mut self, [x,y,width,height]: [u32;4], output: scene::Output, reserved_bytes:u64,
        consume: impl FnOnce(&PipelineDevice, &wgpu::Texture, &mut submission::CommandEncoder) -> T,
    ) -> Result<T, GpuRasterError> {
        let output=if matches!(output,scene::Output::Artwork(None)) {scene::raw_output(&self.scope).unwrap_or(output)}else{output};
        self.prepare_scene_pipelines().await?;
        let shade_paper = self.shade_paper;
        let paper = if shade_paper {
            layer_core::paper::separate_paper(self.scene.view().with_scope(&self.scope).with_offset(self.offset))
                .filter(|_| matches!(output, scene::Output::Artwork(None)))
                .map(|(paper, _)| paper)
        } else {
            None
        };
        let reserved=reserved_bytes.saturating_add(scene::sources::NORMALIZED_PAGE_BYTES*(1+u64::from(paper.is_some())));
        let control=self.control.clone();
        let (r,packet,region,mut encoder)=self.prepare_region_gpu([x,y,width,height],reserved).await?;
        let (target,_) = create_color_target(&r.device,[width,height],"snapshot region");
        let mut scene=r.scene.take().map(Ok).unwrap_or_else(||scene::Scene::new(r))?;
        let result=async {
            scene.capture_query_tiles(r,packet,region,output,false,SOURCE_SLOTS as u32,None,&mut encoder,|_,view,cell,encoder| {
                copy_snapshot_tile(view,&target,cell,[x,y],encoder);Ok(())
            }).await?;
            let coverage=if let Some(paper)=paper {
                let (coverage,_)=create_color_target(&r.device,[width,height],"paper coverage");
                scene.capture_query_tiles(r,packet,region,scene::Output::Artwork(None),false,SOURCE_SLOTS as u32,Some(paper),&mut encoder,|_,view,cell,encoder| {
                    copy_snapshot_tile(view,&coverage,cell,[x,y],encoder);Ok(())
                }).await?;
                Some(coverage)
            } else {None};
            let target = match output {
                scene::Output::Artwork(None) if shade_paper => {
                    r.shade_paper_export(packet.scene, &target, coverage.as_ref(), [x, y], &mut encoder)?.unwrap_or(target)
                }
                _ => target,
            };
            let result=consume(&r.device,&target,&mut encoder);
            r.uploads.finish(&encoder);encoder.submit(&r.queue);control.observe_allocations(&r.device);Ok(result)
        }.await;
        r.scene=Some(scene);result
    }

    async fn with_region_gpu<T>(
        &mut self, region: [u32; 4], reserved_bytes: u64,
        mut consume: impl FnMut(&mut WgpuRasterizer, FramePacket<'_>, PixelRect, &mut submission::CommandEncoder) -> Result<T, GpuRasterError>,
    ) -> Result<T, GpuRasterError> {
        let result=async {
        self.prepare_pipelines().await?;
        loop {
            let result={
                let (r, packet, region, mut encoder)=self.prepare_region_gpu(region,reserved_bytes).await?;
                match consume(r,packet,region,&mut encoder) {
                    Ok(result)=> {
                        if let Some(scene)=r.scene.as_mut() {scene.release_exact_objects(&encoder);}
                        r.uploads.finish(&encoder);
                        encoder.submit(&r.queue);
                        Ok(result)
                    },
                    Err(error) if error.is_preparation_pending()=> {
                        r.uploads.finish(&encoder);
                        encoder.submit_and_wait(&r.device,&r.queue).await.map_err(GpuRasterError::Color)?;
                        Err(error)
                    },
                    Err(error)=>Err(error),
                }
            };
            match result {
                Err(error) if error.is_preparation_pending()=> {
                    let r=&mut self.renderer;
                    let mut scene=r.scene.take().map(Ok).unwrap_or_else(|| scene::Scene::new(r))?;
                    let result=scene.capture_can_resume(r,&error).await;
                    r.scene=Some(scene);
                    if !result? {return Err(error);}
                    self.control.check()?;
                },
                result=> {
                    self.control.observe_allocations(&self.renderer.device);
                    return result;
                },
            }
        }
        }.await;
        if result.is_err() && let Some(scene)=self.renderer.scene.as_mut() {scene.discard_unencoded_jobs();}
        result
    }

    async fn prepare_region_gpu(&mut self, [x,y,width,height]:[u32;4], reserved_bytes:u64)
        -> Result<(&mut WgpuRasterizer, FramePacket<'_>, PixelRect, submission::CommandEncoder),GpuRasterError> {
        self.check_cancelled()?;
        self.renderer.end_frame_memory();
        let region = PixelRect::new(
            x,
            y,
            x.checked_add(width).ok_or(GpuRasterError::SizeOverflow)?,
            y.checked_add(height).ok_or(GpuRasterError::SizeOverflow)?,
        );
        if region.is_empty() || region.intersect(PixelRect::full(self.extent)) != region {
            return Err(GpuRasterError::InvalidExtent);
        }
        let (window, cold, selected, masks) = {
            let view = self.scene.view().with_scope(&self.scope).with_offset(self.offset);
            let window = scene::Scene::capture_window(view, region, self.extent);
            let mut selected = HashMap::new();
            let mut masks = HashMap::new();
            let material_pages = if self.backing.values().any(|data| data.watercolor.is_some()) {
                scene::Scene::MATERIAL_CACHE_PAGES as u64
            } else { 0 };
            let cold = !matches!(self.scope, SceneScope::Raw(_));
            let mut planned = scene::Scene::capture_plan_bound(&self.renderer, view, region)
                .saturating_add(scene::Scene::geometry_bytes(self.renderer.scene.as_deref()))
                .saturating_add(reserved_bytes)
                .saturating_add(self.renderer.analysis_bytes())
                .saturating_add(region.area().saturating_mul(32))
                .saturating_add((nesting(view) * 3 + 32 + material_pages) * 256 * 256 * 16);
            for id in self.backing.keys().copied() {
                    let mask = id.is_coverage();
                    let extent = view.target_extent(id);
                    let original = &self.backing[&id];
                    let halo = if mask { 0. } else { original.watercolor.map_or(0., |style| 2. * style.edge_width.clamp(1., 16.)) };
                    let local = match &self.raw_plan {
                        Some(plan) => {
                            let plane=if mask {RasterPlane::Mask}else {RasterPlane::Color};
                            let placement=plan.sources.iter().find(|(stored,_)|*stored==plane).map(|(_,placement)|placement)
                                .ok_or(GpuRasterError::Invariant("raw capture source placement is missing"))?;
                            paint_transform::snapshot::source_region(&placement.transform,window.to_rect().outset(halo),extent,placement.mesh.clone())?.intersect(placement.bounds)
                        }
                        None => window.expand(halo.ceil() as u32).translated(view.target_offset(id).map(|v| -v)).in_frame(extent),
                    }.expand(if mask { 1 } else if self.raw_plan.is_none() && original.watercolor.is_none()
                        && view.evaluation_offset64() == [0.; 2] && view.target_origin(id) == [0; 2]
                        && matches!(&self.scope, SceneScope::Raw(target) if *target == id && !id.is_coverage()) {
                        0
                    } else { PAGE_SIZE }, extent);
                    if mask {
                        masks.insert(id, local);
                    }
                    let data = RasterData {
                        watercolor: original.watercolor,
                        tiles: original
                            .tiles
                            .iter()
                            .filter(|(key, _)| !page_rect(key.coordinate).intersect(local).is_empty())
                            .map(|(k, t)| (*k, t.clone()))
                            .collect(),
                    };
                    for key in data.tiles.keys().filter(|key| !cold && key.plane != RasterPlane::Color) {
                        planned = planned.saturating_add(256 * 256 * if key.plane == RasterPlane::WatercolorWetness { 16 } else { 8 });
                    }
                    selected.insert(id, data);
            }
            if planned > self.planned_pixel_bytes {
                return Err(GpuRasterError::CaptureBudget {
                    required: planned,
                    limit: self.planned_pixel_bytes,
                });
            }
            (window, cold, selected, masks)
        };
        for data in selected.values() {
            for tile in data.tiles.values() {
                self.control.await_tile(tile).await?;
            }
        }
        let view = self.scene.view().with_scope(&self.scope).with_offset(self.offset);
        let r = &mut self.renderer;
        let mut scene=r.scene.take().map(Ok).unwrap_or_else(||scene::Scene::new(r))?;
        let source_bytes=scene.capture_source_bytes(view,region);
        r.scene=Some(scene);
        r.prepare_capture_sources(source_bytes?);
        if let Some(scene) = &mut r.scene {
            scene.release_capture_window(window);
        }
        let retained = |id: SourceTarget, plane, coordinate| {
            selected.get(&id).is_some_and(|data| {
                data.tiles
                    .contains_key(&layer_core::raster::TileKey { plane, coordinate })
            })
        };
        for layer in &mut r.paint_layers {
            layer
                .pages
                .retain(|p| retained(layer.id, RasterPlane::Color, p.coordinate));
            layer
                .watercolor_wetness_pages
                .retain(|p| retained(layer.id, RasterPlane::WatercolorWetness, p.coordinate));
        }
        r.layer_masks
            .pages
            .retain(|(id, coordinate), _| retained(*id, RasterPlane::Mask, *coordinate));
        for (id, data) in &mut self.resident {
            data.tiles
                .retain(|key, _| retained(*id, key.plane, key.coordinate));
        }
        r.selection_clip.reset();
        for (id, data) in &selected {
            if self.control.is_cancelled() {
                return Err(GpuRasterError::Color("Snapshot capture cancelled".into()));
            }
            if cold {
                r.publish_cold_raster(*id, &Arc::new(data.clone()))?;
            } else {
                r.restore_live_raster(*id, self.resident.get(id).unwrap_or(&RasterData::default()), &Arc::new(data.clone()))?;
            }
            self.resident.insert(*id, data.clone());
        }
        self.resident = selected;
        let packet = FramePacket {
            commit_rasters: true,
            view: layer_render::ViewState {
                width_px: width,
                height_px: height,
                document_to_surface: [1., 0., 0., 1., 0., 0.],
            },
            document_extent: self.extent,
            scene: view,
            selection_overlays: None,
            inspect_mask: None,
            time_seconds: self.time,
            dabs: &[],
            dab_batches: &[],
            restore_rasters: &[],
            stamp_publication: None,
            reset_layers: false,
            composite_all: true,
            blend_space: self.blend_space,
        };
        let mut encoder = submission::CommandEncoder::new(&r.device, &Default::default());
        r.prepare_uploads(packet, &mut [], &mut encoder)?;
        r.layer_masks.prepare_regions(
            &r.device,
            &mut encoder,
            (view, &[],None),
            self.extent,
            false,
            &mut r.selection_clip,
            Some(&masks),
        )?;
        Ok((r, packet, region, encoder))
    }

    async fn capture_query_gpu(&mut self, output:scene::Output, preview:bool, tiles_per_submission:u32, reserved:u64,
        selection:Option<&Arc<layer_core::Selection>>,
        mut consume:impl FnMut(&mut WgpuRasterizer,&wgpu::TextureView,PixelRect,&mut submission::CommandEncoder)->Result<(),GpuRasterError>,
    )->Result<(),GpuRasterError> {
        self.prepare_pipelines().await?;
        self.prepare_effect_analysis_async(output).await.map_err(GpuRasterError::Effect)?;
        let extent=self.extent;let control=self.control.clone();
        for y in (0..extent[1]).step_by(1024) {for x in (0..extent[0]).step_by(1024) {
            let mut regions=vec![[x,y,(extent[0]-x).min(1024),(extent[1]-y).min(1024)]];
            while let Some(region)=regions.pop() {
                control.check()?;
                let work=async {
                    let (r,packet,region,mut encoder)=self.prepare_region_gpu(region,reserved).await?;
                    if let Some(selection)=selection {r.selection_clip.prepare_region(&r.device,&mut encoder,extent,selection,Some(region))?;}
                    let mut scene=r.scene.take().map(Ok).unwrap_or_else(|| scene::Scene::new(r))?;
                    let result=scene.capture_query_tiles(r,packet,region,output,preview,tiles_per_submission,None,&mut encoder,|r,view,region,encoder| {
                        control.check()?;consume(r,view,region,encoder)
                    }).await;
                    r.scene=Some(scene);result?;
                    r.uploads.finish(&encoder);control.observe_allocations(&r.device);
                    encoder.submit_and_wait(&r.device,&r.queue).await.map_err(GpuRasterError::Color)
                }.await;
                match work {
                    Err(GpuRasterError::CaptureBudget {..}) if region[2].max(region[3])>16=> {
                        let axis=usize::from(region[3]>region[2]);let mut first=region;first[axis+2]/=2;
                        let mut second=region;second[axis]+=first[axis+2];second[axis+2]-=first[axis+2];regions.extend([second,first]);
                    },
                    result=>result?,
                }
            }
        }}
        control.check()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn read_region(&mut self, region: [u32; 4]) -> Result<Vec<[f32; 4]>, GpuRasterError> {
        pollster::block_on(self.read_region_async(region))
    }

    /// Yields to WebGPU while mapping one bounded Float32 region. Callers await
    /// raster backing before creating the immutable capture, and await each
    /// region before submitting the next; no blocking browser device poll.
    pub async fn read_region_async(
        &mut self,
        region: [u32; 4],
    ) -> Result<Vec<[f32; 4]>, GpuRasterError> {
        self.prepare_effect_analysis_async(scene::Output::Artwork(None)).await.map_err(GpuRasterError::Effect)?;
        let readback = self.capture_region_gpu(region, 0, RegionReadback::copy).await?;
        self.finish_region(readback).await
    }

    /// Capture complete tile rows when the dependency budget permits. Sixteen
    /// separate captures of one tile row repeat composition, source decoding and
    /// mapping. The CPU band is at most 32 MiB; planning includes its GPU target
    /// and readback copy. Complex dependencies shrink the band before GPU work.
    pub async fn read_band_async(
        &mut self,
        y: u32,
    ) -> Result<(u32, Vec<[f32; 4]>), GpuRasterError> {
        let [width, height] = self.extent;
        self.read_window_band_async([0, 0, width, height], y).await
    }

    /// `read_band_async` within `[x, y, width, height]` of the document;
    /// `y` is a document row inside the window.
    pub async fn read_window_band_async(
        &mut self,
        [left, top, width, height]: [u32; 4],
        y: u32,
    ) -> Result<(u32, Vec<[f32; 4]>), GpuRasterError> {
        let bottom = top.checked_add(height).ok_or(GpuRasterError::SizeOverflow)?;
        if y < top || y >= bottom || width == 0 || left.saturating_add(width) > self.extent[0] || bottom > self.extent[1] {
            return Err(GpuRasterError::InvalidExtent);
        }
        let maximum = if self.color().depth.is_float() {
            (4 * 1024 * 1024 / (width * 16)).clamp(16, 64)
        } else { (32 * 1024 * 1024 / (width * 16)).clamp(16, PAGE_SIZE) };
        let mut rows = maximum.min(PAGE_SIZE-y%PAGE_SIZE).min(bottom-y);
        loop {
            let result = if width > 512 {
                self.read_interactive_band([left, width], y, rows).await
            } else {
                self.read_region_async([left, y, width, rows]).await
            };
            match result {
                Ok(pixels) => return Ok((rows, pixels)),
                Err(GpuRasterError::CaptureBudget { .. }) if rows > 16 => rows = (rows / 2).max(16),
                Err(error) => return Err(error),
            }
        }
    }

    async fn finish_region(&mut self, readback: RegionReadback) -> Result<Vec<[f32; 4]>, GpuRasterError> {
        #[cfg(not(target_arch = "wasm32"))]
        let (tx, rx) = mpsc::channel();
        #[cfg(target_arch = "wasm32")]
        let (tx, rx) = futures_channel::oneshot::channel();
        readback
            .buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, {let callback=move |result:Result<(),wgpu::BufferAsyncError>| {
                let _ = tx.send(result.map_err(|e| e.to_string()));
            }; self.renderer.device.callback(callback)});
        #[cfg(not(target_arch = "wasm32"))]
        crate::raster::wait_mapping(&self.renderer.device, &rx)
            .map_err(GpuRasterError::MapFailed)?;
        #[cfg(target_arch = "wasm32")]
        rx.await
            .map_err(|e| GpuRasterError::MapFailed(e.to_string()))?
            .map_err(GpuRasterError::MapFailed)?;
        let RegionReadback {
            buffer,
            stride,
            width,
            height,
        } = readback;
        let bytes = buffer
            .slice(..)
            .get_mapped_range()
            .map_err(|e| GpuRasterError::MapFailed(e.to_string()))?;
        let mut pixels = Vec::with_capacity(width as usize * height as usize);
        for row in bytes.chunks_exact(stride as usize) {
            for pixel in row[..width as usize * 16].as_chunks::<16>().0.iter() {
                pixels.push(std::array::from_fn(|c| {
                    f32::from_le_bytes(pixel[c * 4..c * 4 + 4].try_into().unwrap())
                }));
            }
        }
        drop(bytes);
        buffer.unmap();
        self.check_cancelled()?;
        Ok(pixels)
    }
}

fn copy_snapshot_tile(view:&wgpu::TextureView,target:&wgpu::Texture,region:PixelRect,origin:[u32;2],encoder:&mut submission::CommandEncoder) {
    let destination=wgpu::TexelCopyTextureInfo {origin:wgpu::Origin3d {x:region.min_x()-origin[0],y:region.min_y()-origin[1],z:0},..target.as_image_copy()};
    encoder.copy_texture_to_texture(view.texture().as_image_copy(),destination,wgpu::Extent3d {width:region.width(),height:region.height(),depth_or_array_layers:1});
}

struct RegionReadback {
    buffer: wgpu::Buffer,
    stride: u32,
    width: u32,
    height: u32,
}
impl RegionReadback {
    fn copy(device: &PipelineDevice, target: &wgpu::Texture, encoder: &mut submission::CommandEncoder) -> Self {
        let [width, height] = [target.width(), target.height()];
        let stride = (width * 16).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("snapshot region readback"),
            size: stride as u64 * height as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: None,
                },
            },
            target.size(),
        );
        Self { buffer, stride, width, height }
    }
}

impl SnapshotRenderer {
    /// The selection's coverage of `[x, y, width, height]`, rasterized by the
    /// same GPU rules that clip brushes and clear pixels.
    pub async fn selection_coverage_async(
        &mut self,
        selection: &Arc<layer_core::Selection>,
        [x, y, width, height]: [u32; 4],
    ) -> Result<SelectionCoverage, GpuRasterError> {
        self.check_cancelled()?;
        self.renderer.compilation.prepare_all(self.renderer.selection_clip.pipelines())
            .await.map_err(GpuRasterError::Effect)?;
        let region = PixelRect::new(
            x,
            y,
            x.checked_add(width).ok_or(GpuRasterError::SizeOverflow)?,
            y.checked_add(height).ok_or(GpuRasterError::SizeOverflow)?,
        );
        if region.is_empty() || region.intersect(PixelRect::full(self.extent)) != region {
            return Err(GpuRasterError::InvalidExtent);
        }
        let r = &mut self.renderer;
        let mut encoder = submission::CommandEncoder::new(&r.device, &Default::default());
        r.selection_clip.prepare_region(&r.device, &mut encoder, self.extent, selection, Some(region))?;
        let packed = r.selection_clip.buffer.as_ref().ok_or(GpuRasterError::InvalidExtent)?;
        let readback = r.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("selection coverage readback"),
            size: packed.size(),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_buffer_to_buffer(packed, 0, &readback, 0, packed.size());
        r.uploads.finish(&encoder);
        encoder.submit(&r.queue);
        r.selection_clip.reset();
        #[cfg(not(target_arch = "wasm32"))]
        let (tx, rx) = mpsc::channel();
        #[cfg(target_arch = "wasm32")]
        let (tx, rx) = futures_channel::oneshot::channel();
        readback.slice(..).map_async(wgpu::MapMode::Read, {let callback=move |result:Result<(),wgpu::BufferAsyncError>| {
            let _ = tx.send(result.map_err(|e| e.to_string()));
        }; self.renderer.device.callback(callback)});
        #[cfg(not(target_arch = "wasm32"))]
        crate::raster::wait_mapping(&self.renderer.device, &rx).map_err(GpuRasterError::MapFailed)?;
        #[cfg(target_arch = "wasm32")]
        rx.await
            .map_err(|e| GpuRasterError::MapFailed(e.to_string()))?
            .map_err(GpuRasterError::MapFailed)?;
        let words: Vec<u32> = readback
            .slice(..)
            .get_mapped_range()
            .map_err(|e| GpuRasterError::MapFailed(e.to_string()))?
            .as_chunks::<4>().0.iter()
            .map(|b| u32::from_ne_bytes(*b))
            .collect();
        readback.unmap();
        self.check_cancelled()?;
        SelectionCoverage::new(words).ok_or(GpuRasterError::InvalidExtent)
    }
}

/// Packed selection coverage read back from the GPU, sampled exactly as
/// `brush_selection_at` samples it.
pub struct SelectionCoverage {
    rect: [u32; 4],
    inverted: bool,
    bytes: bool,
    offset: [f32; 2],
    stride: usize,
    words: Vec<u32>,
}
impl SelectionCoverage {
    fn new(mut words: Vec<u32>) -> Option<Self> {
        let header: [u32; 8] = words.get(..8)?.try_into().ok()?;
        let bytes = header[5] == 2;
        let count = if bytes { 4 } else { 8 };
        let stride = header[2].div_ceil(count) as usize;
        words.drain(..8);
        words.truncate(stride * header[3] as usize);
        (words.len() == stride * header[3] as usize).then_some(Self {
            rect: header[..4].try_into().ok()?,
            inverted: header[4] != 0,
            bytes,
            offset: [f32::from_bits(header[6]), f32::from_bits(header[7])],
            stride,
            words,
        })
    }
    /// Coverage of the document pixel whose top-left corner is `[x, y]`.
    pub fn at(&self, x: u32, y: u32) -> f32 {
        let [left, top, width, height] = self.rect.map(i64::from);
        let px = (x as f32 + 0.5 - self.offset[0]).floor() as i64 - left;
        let py = (y as f32 + 0.5 - self.offset[1]).floor() as i64 - top;
        let mut coverage = 0.;
        if (0..width).contains(&px) && (0..height).contains(&py) {
            let (shift, bits, mask, scale) = if self.bytes { (2, 8, 255, 1. / 255.) } else { (3, 4, 15, 0.25) };
            let word = self.words[py as usize * self.stride + (px >> shift) as usize];
            coverage = ((word >> ((px as u32 & ((1 << shift) - 1)) * bits)) & mask) as f32 * scale;
        }
        if self.inverted { 1. - coverage } else { coverage }
    }
    /// Multiply premultiplied pixels of document row `y`, starting at column `x`.
    pub fn apply(&self, x: u32, y: u32, row: &mut [[f32; 4]]) {
        for (i, pixel) in row.iter_mut().enumerate() {
            let coverage = self.at(x + i as u32, y);
            for channel in pixel {
                *channel *= coverage;
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod clip;
#[cfg(target_arch = "wasm32")]
impl SnapshotRenderer {
    pub fn write_clip(&mut self, _crop: [u32; 4], _coverage: Option<&Arc<layer_core::Selection>>, _source: bool, _limit: usize)
        -> Result<(Option<layer_core::color::source::SourceImage>, Vec<u8>), String> {
        Err("Copying pixels in the browser needs its clipboard worker".into())
    }
}
#[cfg(not(target_arch = "wasm32"))]
mod flatten;
mod output;
pub use output::{Band, OutputPixels, OutputSource, scoped_source};
mod tone;
mod package_preview;
pub(crate) mod vector_fallback;
pub use vector_fallback::VectorFallbackCapture;
mod analysis;
#[cfg(not(target_arch = "wasm32"))]
mod preview;
/// Linear premultiplied viewing pixels. Hosts apply their view-only checkerboard
/// and encode/tag the presentation texture in this explicitly declared space.
pub struct SnapshotPreview {
    pub extent: [u32; 2],
    pub space: layer_core::color::RgbSpace,
    pub pixels: Vec<[f32; 4]>,
}

#[cfg(test)]
mod tests;

mod color_candidate;
pub use color_candidate::ColorCanvas;

impl SnapshotPreview {
    /// Bounded UI transport only; premultiplied extended working values never
    /// pass through this 8-bit presentation conversion during editing or export.
    pub fn srgb_bytes(&self) -> Result<Vec<u8>, String> {
        self.encoded_bytes(layer_core::color::RgbSpace::Srgb)
    }
    /// Straight-alpha UI bytes; the host must tag the image with `space`.
    pub fn encoded_bytes(&self, space: layer_core::color::RgbSpace) -> Result<Vec<u8>, String> {
        let target = SourceInterpretation {
            channels: SourceChannels::Rgba,
            depth: layer_core::color::SampleDepth::U8,
            profile: layer_core::color::ColorProfile::Builtin(space),
            profile_assumed: false,
        };
        let encoder = layer_color::WorkingEncoder::new(self.space, &target, Default::default())?;
        let mut bytes = vec![0; self.pixels.len() * 4];
        encoder.encode_premultiplied(&self.pixels, &mut bytes, None, [0, 0])?;
        Ok(bytes)
    }
}

mod bounds;
pub(crate) mod sample;
pub(crate) mod statistics;
pub(crate) mod levels;
mod transform_pixels;
mod image_capture;
mod resample_image;
mod jobs;
#[cfg(test)]
#[path="query_capture_tests.rs"]
mod query_capture_tests;
pub use jobs::{Job, SnapshotJob};
