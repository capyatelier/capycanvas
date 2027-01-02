//! Cold-start dependency ordering shared by native and browser compilers. The compiler owns only cloned GPU
//! handles and recipes, never the session, swapchain, input queue or live pixels.
use super::*;
use layer_core::{BrushSnapshot, Document, StrokeTool};
use std::sync::Arc;
#[cfg(test)]
use std::sync::Mutex;

pub(super) use crate::compile::{Class, Needs};
pub(super) use Class::{Required as DOCUMENT, Required as BRUSH, StartupBrush as STARTUP_BRUSH, Validation as VALIDATION, Ordered as ORDERED, Visible as OTHER, Anticipated as ANTICIPATED, Background as BACKGROUND};
pub use crate::compile::Activity as ShaderActivity;
#[cfg(not(target_arch = "wasm32"))]
pub use crate::compile::{finish_shader_compiler_shutdown, stop_shader_compilers};

#[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
pub fn enqueue_compiler_failure(renderer: &WgpuRasterizer, cause: &'static str) -> mpsc::Receiver<()> {
    let startup = renderer.startup.as_ref().expect("staged renderer");
    assert!(startup.finished, "startup must complete before the late failure");
    let (recorded, result) = mpsc::channel();
    startup.compiler.enqueue(BRUSH, move || Err(cause.into()));
    startup.compiler.enqueue(BRUSH, move || { let _ = recorded.send(()); Ok(()) });
    result
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StartupProgress {
    pub canvas_ready: bool,
    pub brush_ready: bool,
    pub live_colors_ready: bool,
    pub brush_unavailable: bool,
    pub complete: bool,
    pub shaders: f32,
    pub brush_done: u16,
    pub brush_total: u16,
}
impl StartupProgress {
    pub const COMPLETE: Self = Self {
        canvas_ready: true,
        brush_ready: true,
        live_colors_ready: true,
        brush_unavailable: false,
        complete: true,
        shaders: 1.0,
        brush_done: 0,
        brush_total: 0,
    };
}
/// Only changes that can require different pipelines invalidate readiness.
/// Ordinary raster/parameter edits reuse their prepared dependencies. The
/// revision memo avoids scanning layers on unchanged display callbacks.
#[derive(Debug)]
pub struct ShaderDocument {
    id: layer_core::authored::PortableId,
    revision: std::sync::atomic::AtomicU64,
    key: DocumentKey,
}
#[derive(Debug, PartialEq)]
struct DocumentKey {
    extent: [u32; 2],
    color: layer_core::color::DocumentColor,
    selection: bool,
    mask: bool,
    composition: [bool; 2],
    locked: bool,
    sources: SourceKinds,
    objects: bool,
    integer_preview: bool,
    vectors: bool,
    operations: bool,
    transform: bool,
    mesh: bool,
    watercolor: bool,
    blend_space: layer_core::BlendSpace,
    chains: Vec<(Vec<Arc<layer_core::EffectProgram>>, effects::Execution, bool, bool)>,
}
impl DocumentKey {
    fn new(document: &Document) -> Self {
        let scene = document.scene();
        let target = document.drawing_target().or(document.working.target);
        let mask = target.is_some_and(SourceTarget::is_coverage);
        let operations = || scene.targets().filter_map(|t| scene.operations(t)).flatten();
        let objects=scene.order().iter().any(|&h|scene.object_layer(h).is_some());
        Self {
            extent: document.composition().size, color: document.composition().color,
            selection: document.working.selection.is_some(), mask,
            composition: scene::composition_pipelines(scene),
            locked: !mask && target.and_then(|t| document.target_owner(t)).and_then(|h| scene.occurrence(h)).is_some_and(|o| o.alpha_locked),
            sources: SourceKinds::for_scene(scene),
            objects,
            integer_preview: integer_object_preview(scene),
            vectors: has_vectors(scene),
            operations: scene.order().iter().any(|&h| scene.mask(h).is_some()) || operations().next().is_some(),
            transform: operations().any(|op| matches!(op.kind, layer_core::RasterOperationKind::Transform(_))),
            mesh: operations().any(|op| matches!(&op.kind, layer_core::RasterOperationKind::Transform(t) if t.placement.mesh.is_some())),
            watercolor: has_watercolor(scene),
            blend_space: document.composition().blend,
            chains: scene::effect_chains(scene,scene::EffectPreparation::Display).into_iter().map(|(handles, execution)| {
                let identity=effects::identity_chain(scene,&handles);
                let normal=effects::normal_chain(scene,&handles);
                (handles.into_iter().filter_map(|h| {
                    let application = scene.effect_application(h)?;
                    Some(application.program.clone())
                }).collect(), execution, identity, normal)
            }).collect(),
        }
    }
}
fn integer_object_preview(scene: SceneView<'_>) -> bool {
    scene.order().iter().filter_map(|&handle| scene.object_layer(handle)).any(|object|
        object.interpolation == layer_core::authored::ImageInterpolation::Nearest
            && object_image_mips::MovingImages::source_format(object.image.storage()) == wgpu::TextureFormat::Rg32Uint)
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SourceKinds { float: bool, integer: bool }
impl SourceKinds {
    pub(crate) fn for_depth(depth: layer_core::color::SampleDepth) -> Self {
        let float = depth == layer_core::color::SampleDepth::U8;
        Self { float, integer: !float }
    }
    pub(crate) fn for_descriptor(descriptor: layer_core::color::PixelDescriptor) -> Self {
        if descriptor.channels == 1 { Self { float: false, integer: true } } else { Self::for_depth(descriptor.depth()) }
    }
    pub(crate) fn for_source(source: &layer_core::color::source::SourceImage) -> Self {
        if matches!(source.interpretation.profile, layer_core::color::ColorProfile::Builtin(_))
            && source.interpretation.channels != layer_core::color::source::SourceChannels::Cmyk {
            Self::for_depth(source.interpretation.depth)
        } else { Self::default() }
    }
    pub(crate) fn include(&mut self, other: Self) { self.float |= other.float; self.integer |= other.integer; }
    pub(crate) fn for_scene(scene: SceneView<'_>) -> Self {
        let mut kinds = Self::default();
        for target in scene.targets() {
            if let Some(source) = scene.original(target) { kinds.include(Self::for_source(source)); }
            if let Some(raster) = scene.raster(target) {
                let data = raster.try_data();
                if matches!(data, Some(Err(_))) { continue; }
                let plane=if target.is_coverage() {layer_core::raster::RasterPlane::Mask} else {layer_core::raster::RasterPlane::Color};
                kinds.include(Self::for_descriptor(plane.descriptor(scene.composition().color)));
                if let Some(Ok(data)) = data {
                    for plane in [layer_core::raster::RasterPlane::Color,layer_core::raster::RasterPlane::Mask,layer_core::raster::RasterPlane::WatercolorWetness] {
                        let low=layer_core::raster::TileKey {plane,coordinate:[0;2]};
                        let high=layer_core::raster::TileKey {plane,coordinate:[u32::MAX;2]};
                        if let Some((_,tile))=data.tiles.range(low..=high).next() { kinds.include(Self::for_descriptor(tile.descriptor())); }
                    }
                }
            }
        }
        for source in scene.order().iter().filter_map(|&handle| scene.object_layer(handle)) {
            kinds.include(Self::for_source(source.image.storage()));
        }
        for vector in scene.order().iter().filter_map(|&handle| scene.vector_layer(handle)) {
            for slot in vector.slots().iter() {
                if let layer_core::authored::vector::Slot::Image(img) = slot {
                    kinds.include(Self::for_source(img.storage()));
                }
            }
        }
        kinds
    }
    pub(crate) fn pipelines(self, source: &scene::sources::Pipelines) -> impl Iterator<Item = &Deferred<wgpu::RenderPipeline>> {
        [(self.float, &source.pipeline), (self.integer, &source.integer)].into_iter().filter_map(|(used, pipeline)| used.then_some(pipeline))
    }
}
fn has_vectors(scene: SceneView<'_>) -> bool { scene.order().iter().any(|&h| scene.vector_layer(h).is_some()) }
pub(super) fn has_watercolor(scene: SceneView<'_>) -> bool {
    scene.targets().any(|target| scene.raster(target).and_then(|raster| raster.try_data())
        .is_some_and(|data| data.is_ok_and(|data| data.watercolor.is_some())))
}
impl ShaderDocument {
    pub fn new(document: &Document) -> Self {
        Self { id: document.artwork.id, revision: std::sync::atomic::AtomicU64::new(document.revision), key: DocumentKey::new(document) }
    }
    pub fn matches(&self, document: &Document) -> bool {
        if self.id != document.artwork.id { return false; }
        if self.revision.load(std::sync::atomic::Ordering::Relaxed) == document.revision { return true; }
        let mut key = DocumentKey::new(document);
        if key.composition.iter().zip(self.key.composition).any(|(required, prepared)| *required && !prepared)
            || key.watercolor && !self.key.watercolor { return false; }
        key.composition = self.key.composition;
        key.watercolor = self.key.watercolor;
        if self.key != key { return false; }
        self.revision.store(document.revision, std::sync::atomic::Ordering::Relaxed);
        true
    }
}
impl layer_render::PreparationKey for ShaderDocument {
    fn matches(&self, document: &Document) -> bool { ShaderDocument::matches(self, document) }
    fn equivalent(&self, other: &dyn layer_render::PreparationKey) -> bool {
        (other as &dyn std::any::Any).downcast_ref::<Self>()
            .is_some_and(|other| self.id == other.id && self.key == other.key)
    }
}

impl Needs {
    pub(super) fn brush(&mut self, r: &WgpuRasterizer, document: &Document, brush: &BrushSnapshot, selection: Option<Arc<layer_core::Selection>>) {
        let mask = document.drawing_target().or(document.working.target).is_some_and(SourceTarget::is_coverage);
        let selection = selection.or_else(|| document.working.selection.clone().map(Arc::new));
        let reach = dry_material::Reach::of(brush);
        for tool in [StrokeTool::Brush, StrokeTool::Eraser] {
            let style = layer_render::DabStyle {selection: selection.clone(), ..brush_style(document, brush, tool)};
            self.style(r, &style, reach, mask, true);
            if let Some(large) = large_style(document, brush, &style, mask) { self.style(r, &large, reach, mask, true); }
        }
    }
    pub(super) fn sizes(&mut self, r: &WgpuRasterizer, document: &Document, brush: &BrushSnapshot, selection: Option<Arc<layer_core::Selection>>) {
        let mask = document.drawing_target().or(document.working.target).is_some_and(SourceTarget::is_coverage);
        let selection = selection.or_else(|| document.working.selection.clone().map(Arc::new));
        let reach = dry_material::Reach::of(brush);
        let pooled_backend = r.native_edit.is_some() && r.document_color == document.composition().color;
        let include_half = crate::stamp::draws_half_pages(r.document_color.depth, false);
        for tool in [StrokeTool::Brush, StrokeTool::Eraser] {
            let style = layer_render::DabStyle {selection: selection.clone(), ..brush_style(document, brush, tool)};
            let plan = BrushPassPlan::for_target(&style, mask);
            if pointwise(&style) && !style.uses_stamp_storage() {
                for extra in reach.any_size().batch_variants(&style).filter(|&extra| !reach.required_variants(&style).any(|required| required == extra)) {
                    for coverage in [Some(plan.coverage), plan.coverage.then_some(false)].into_iter().flatten() {
                        self.compute.push(r.pipelines.dry_material.selected_kernel(&style, plan.material, coverage, extra));
                    }
                }
            }
            if pooled_backend && !mask && style.supports_pooled_contact(r.document_color, brush) {
                let hard = style.hard_contact();
                let primary_copies = style.symmetry.is_some();
                self.compute.extend(r.pipelines.stamp.contact_pipelines(primary_copies, hard, include_half).cloned());
                self.compute.push(r.pipelines.stamp.contact_accum_pipeline(!primary_copies, hard).clone());
                if style.mode == DabMode::Paint {
                    self.compute.extend(r.pipelines.stamp.contact_mixed_pipelines(primary_copies, hard, include_half).cloned());
                    self.compute.push(r.pipelines.stamp.contact_accum_mixed_pipeline(!primary_copies, hard).clone());
                }
            }
        }
    }
    pub(super) fn transform(&mut self, r: &WgpuRasterizer) {
        let transforms = r.transforms.as_ref().unwrap();
        self.render.extend(transforms.pipelines());
        self.compute.extend(transforms.display_pipelines());
        self.compute.extend(transforms.linear_affine_placement_pipelines());
        self.render.extend([4, 5].map(|i| r.scene_pipelines.resample.mesh(wgpu::TextureFormat::Rgba32Float)[i].clone()));
        self.compute.extend(r.selection_clip.pipelines().into_iter().cloned());
    }
    pub(super) fn selection_paint(&mut self, r: &WgpuRasterizer) {
        self.compute.extend(r.recipes.selection_paint.pipelines.iter().chain(r.selection_clip.pipelines()).cloned());
    }
    pub(super) fn fill(&mut self, r: &WgpuRasterizer, scene: Option<SceneView<'_>>) {
        if let Some(scene) = scene {
            let required = Self::capture_scene(r, scene, has_watercolor(scene));
            self.render.extend(required.render);
            self.compute.extend(required.compute);
        }
        self.render.extend(r.scene_pipelines.fill_pipelines(&r.device).into_iter().cloned());
        self.render.push(r.layer_masks.initialize.clone());
        self.compute.extend(r.selection_clip.pipelines().into_iter().cloned());
        self.compute.push(r.selection_clip.resample.clone());
    }
    pub(super) fn regions(&mut self, r: &mut WgpuRasterizer, refinement: layer_render::RegionRefinement, enclosed: bool, contiguous: bool, prepare_ends: bool) {
        if r.regions.is_none() { r.regions = Some(region_requests::RegionRequests::new(r)); }
        let regions = r.regions.as_ref().unwrap();
        self.compute.extend(regions.raw.pipelines().chain(regions.flood.request_pipelines(refinement, enclosed, contiguous, prepare_ends)).cloned());
    }
    fn vectors(&mut self, r: &WgpuRasterizer, rich: bool) {
        let vector = &r.scene_pipelines.vector;
        self.compute.extend(vector.pipelines().into_iter().chain(rich.then(|| vector.pipeline_for(true))).cloned());
    }
    pub(super) fn operation(&mut self, r: &WgpuRasterizer, operation: layer_render::OperationUse) {
        self.render.push(r.scene_pipelines.pipeline[scene::operation_index(operation)].clone());
    }
    fn uses(&mut self, r: &WgpuRasterizer, document: &Document, uses: layer_render::PreparationUses) {
        if uses.transform { self.transform(r); }
        if uses.selection_paint { self.selection_paint(r); }
        if uses.fill { self.fill(r, Some(document.scene())); }
        if let Some(operation) = uses.operation { self.operation(r, operation); }
    }
    fn saved_picture(r: &WgpuRasterizer, view: SceneView<'_>) -> Self {
        let mut needs = Self::capture_scene(r, view, has_watercolor(view));
        needs.render.extend([r.layer_masks.initialize.clone(), r.recipes.paper_export(&r.device).pipeline.clone()]);
        needs.compute.extend(r.selection_clip.pipelines().into_iter().cloned());
        needs
    }
    fn filter_apply(r: &WgpuRasterizer, filter: &layer_render::FilterPreparation) -> Result<Self, GpuRasterError> {
        let Some((scene, handle)) = &filter.scene else { return Ok(Self::default()); };
        let view = scene.view();
        let composition = view.composition();
        let mut effects = r.scene_pipelines.effects(r);
        for (chain, execution) in scene::effect_chains(view, scene::EffectPreparation::Capture) {
            effects.prepare(r, view, &chain, execution, 0., 0, composition.blend)?;
        }
        if filter.program.kind == layer_core::EffectKind::Generator {
            effects.prepare(r, view, &[*handle], effects::Execution::Preview, 0., 0,
                scene::preview_space(view.effect(*handle).unwrap(), composition.blend))?;
        }
        let mut needs = Self::capture_scene(r, view, false);
        let prepared = effects.needs();
        needs.render.extend(prepared.render);
        needs.compute.extend(prepared.compute);
        match filter.program.analysis() {
            Some(layer_core::EffectAnalysisKind::LocalIllumination) => needs.compute.extend(crate::local_tone::pipelines(&r.device).pipelines.iter().cloned()),
            Some(layer_core::EffectAnalysisKind::Dehaze) => needs.compute.extend(crate::dehaze::pipelines(&r.device).pipelines.iter().cloned()),
            None => {}
        }
        Ok(needs)
    }
    pub(super) fn capture_scene(r:&WgpuRasterizer,view:SceneView<'_>,watercolor:bool)->Self {
        let mut required = Self::default();
        required.render.extend(r.scene_pipelines.for_scene(r,view,&[]).cloned());
        required.compute.extend([r.scene_pipelines.constant.2.clone(),r.scene_pipelines.fold.pipeline.clone()]);
        required.compute.extend([r.recipes.display.reduce.clone(),r.recipes.display.fused_reduce.clone()]);
        required.compute.extend(r.scene_pipelines.capture_scale_pipelines().cloned());
        required.compute.extend(r.transforms.as_ref().unwrap().placement_pipelines());
        if r.device.portable_blend() { required.compute.extend(r.portable_blend.pipelines.iter().cloned()); }
        if watercolor {
            required.compute.push(r.pipelines.watercolor_compute.1.clone());
            required.render.push(r.pipelines.watercolor_composite.clone());
        }
        if view.order().iter().any(|&h| view.object_layer(h).is_some()) {
            required.compute.extend(r.scene_pipelines.objects.pipelines().into_iter().cloned());
            let mut sources=SourceKinds::default();
            for object in view.order().iter().filter_map(|&owner|view.object_layer(owner)) {
                sources.include(SourceKinds::for_source(object.image.storage()));
            }
            required.render.extend(sources.pipelines(&r.scene_pipelines.source).cloned());
            if integer_object_preview(view) { required.compute.push(r.scene_pipelines.objects.preview_integer.clone()); }
        }
        if has_vectors(view) {
            required.vectors(r, false);
            let mut sources = SourceKinds::default();
            for vector in view.order().iter().filter_map(|&owner| view.vector_layer(owner)) {
                for slot in vector.slots().iter() {
                    if let layer_core::authored::vector::Slot::Image(img) = slot {
                        sources.include(SourceKinds::for_source(img.storage()));
                    }
                }
            }
            required.render.extend(sources.pipelines(&r.scene_pipelines.source).cloned());
        }
        required
    }
    pub(super) fn stroke(
        &mut self, r: &WgpuRasterizer, style: &layer_render::DabStyle,
        reach: dry_material::Reach, mask: bool, preview: bool,
    ) {
        if style.is_stamp() {
            let variants = r.dispatched_accum_variants(style, mask);
            let include_half = crate::stamp::draws_half_pages(r.document_color.depth, mask);
            let mode = crate::stamp::binning::style_storage(style, mask, r.document_color.space, r.document_color.depth);
            let paper = style.grain_eligibility().paper_tooth;
            if crate::stamp::wet_edge(style, mask) {
                self.compute.extend(r.pipelines.stamp.edge_depth_pipelines().cloned());
            }
            if style.stamp_wet_mix() && !mask {
                let wet_f32 = mode == crate::stamp::pool::StorageMode::ColorF32;
                self.compute.extend(r.pipelines.stamp.mode_pipelines_for(mode, variants, include_half, false, paper).cloned());
                self.compute.extend(r.pipelines.stamp.wet_pipelines(crate::stamp::wet_variant(wet_f32, style), crate::stamp::load_spread(style), paper).cloned());
                self.compute.push(r.pipelines.stamp.copy_slots.clone());
                if let Some(second) = crate::stamp::second_field(style, false) {
                    let st = crate::stamp::second_accum_style(style, second);
                    let route = crate::stamp::style_resolve_route(style, false);
                    let sec_variants = 1 << crate::stamp::accum_variant(&st, false);
                    self.compute.extend(r.pipelines.stamp.second_pipelines(
                        mode, sec_variants, include_half, route, st.grain_eligibility().paper_tooth, crate::stamp::second_may_need_finish(&st),
                    ).cloned());
                }
                return;
            }
            let varies = !mask && style.mode == DabMode::Paint && reach.varies_color();
            let live_varies = !mask && style.mode == DabMode::Paint && reach.live_color();
            let varied = if !varies {
                None
            } else if reach.hdr_color() {
                (mode.rank() < crate::stamp::pool::StorageMode::ColorHdr16.rank())
                    .then_some(crate::stamp::pool::StorageMode::ColorHdr16)
            } else {
                (mode == crate::stamp::pool::StorageMode::Scalar)
                    .then_some(crate::stamp::pool::StorageMode::ColorSdr)
            };
            for mode in [Some(mode), varied].into_iter().flatten() {
                self.compute.extend(r.pipelines.stamp.mode_pipelines_for(mode, variants, include_half, mask, paper).cloned());
            }
            if let Some(second) = crate::stamp::second_field(style, mask) {
                let st = crate::stamp::second_accum_style(style, second);
                let route = crate::stamp::style_resolve_route(style, mask);
                let sec_variants = 1 << crate::stamp::accum_variant(&st, false);
                let extra_scalar = (live_varies && mode != crate::stamp::pool::StorageMode::Scalar)
                    .then_some(crate::stamp::pool::StorageMode::Scalar);
                for smode in [Some(mode), varied, extra_scalar].into_iter().flatten() {
                    self.compute.extend(r.pipelines.stamp.second_pipelines(
                        smode, sec_variants, include_half, route, st.grain_eligibility().paper_tooth, crate::stamp::second_may_need_finish(&st),
                    ).cloned());
                }
            }
            if varied.is_some() || (live_varies && mode == crate::stamp::pool::StorageMode::ColorSdr) {
                self.compute.push(r.pipelines.stamp.promote.clone());
            }
            if let Some(rmode) = crate::stamp::qualify::static_reduced_mode_for_style(style, mask) {
                self.compute.extend(r.pipelines.stamp.mode_pipelines(rmode, variants, include_half, mask).cloned());
                self.compute.push(r.pipelines.stamp.promote_reduced.clone());
            }
            if preview || live_varies {
                self.compute.push(r.pipelines.stamp.copy_slots.clone());
            }
            return;
        }
        if style.pooled_contact {
            let include_half = crate::stamp::draws_half_pages(r.document_color.depth, false);
            let pipelines = &r.pipelines.stamp;
            for copies in [Some(false), style.symmetry.is_some().then_some(true)].into_iter().flatten() {
                self.compute.extend(pipelines.contact_pipelines(copies, style.hard_contact(), include_half).cloned());
                if style.mode == DabMode::Paint && reach.varies_color() {
                    self.compute.extend(pipelines.contact_mixed_pipelines(copies, style.hard_contact(), include_half).cloned());
                }
            }
            return;
        }
        if style.simulates_watercolor() {
            self.compute.extend(watercolor::pipelines(r).required_kernels().iter().cloned());
            self.compute.extend(crate::frame_timing::MarkerPipeline::of(&r.device).map(|marker| marker.pipeline.clone()));
            return;
        }
        if style.execution == BrushExecution::Liquify {
            let pipelines = r.recipes.liquify.get_or_init(|| Arc::new(liquify::Pipelines::new(r)));
            self.compute.push(pipelines.update(style).clone());
            return;
        }
        let plan = BrushPassPlan::for_target(style, mask);
        if pointwise(style) {
            let pipelines = &r.pipelines.dry_material;
            for extra in reach.required_variants(style) {
                self.compute.push(pipelines.selected_kernel(style, plan.material, plan.coverage, extra));
                if preview && plan.coverage {
                    self.compute.push(pipelines.selected_kernel(style, plan.material, false, extra));
                }
            }
        }
        if destination_material::transported(style) {
            self.compute.extend(destination_material::selected(style, plan, preview)
                .map(|entry| r.pipelines.destination_material.kernel(style, entry).clone()));
        }
    }
    pub(super) fn live_hdr(&mut self, r: &WgpuRasterizer, document: &Document, brush: &BrushSnapshot) {
        let mask = document.drawing_target().or(document.working.target).is_some_and(SourceTarget::is_coverage);
        if mask || !brush.follows_live_color() || !brush.is_stamp() {
            return;
        }
        let painting = layer_render::DabStyle {
            selection: document.working.selection.clone().map(Arc::new),
            ..brush_style(document, brush, StrokeTool::Brush)
        };
        let reach = dry_material::Reach::of(brush).with_hdr_color();
        self.stroke(r, &painting, reach, false, true);
        if painting.symmetry.is_some() {
            self.stroke(r, &layer_render::DabStyle { symmetry: None, ..painting }, reach, false, true);
        }
    }
    pub(super) fn style(
        &mut self, r: &WgpuRasterizer, style: &layer_render::DabStyle,
        reach: dry_material::Reach, mask: bool, preview: bool,
    ) {
        self.stroke(r, style, reach, mask, preview);
        self.style_helpers(r, style, mask, preview);
    }
    fn style_helpers(&mut self, r: &WgpuRasterizer, style: &layer_render::DabStyle, mask: bool, preview: bool) {
        self.styles.push(style.clone());
        if style.selection.is_some() {
            self.compute.extend(r.selection_clip.pipelines().map(Clone::clone));
        }
        if style.uses_stamp_storage() || mask || style.simulates_watercolor() { return; }
        if style.execution == BrushExecution::Liquify {
            let pipelines = r.recipes.liquify.get().unwrap();
            let reconstruct = style.liquify.as_ref().map_or(&pipelines.reconstruct[..], |context| std::slice::from_ref(pipelines.reconstruct_for(context.current.domain)));
            self.compute.extend(reconstruct.iter().cloned().chain([pipelines.mips.reduce.clone(), pipelines.mips.fused_reduce.clone()]));
            return;
        }
        let plan = BrushPassPlan::for_style(style);
        if pointwise(style) {
            let pipelines = &r.pipelines.dry_material;
            if preview && pipelines.in_place() {
                self.compute.push(pipelines.copy_kernel(false).clone());
                if plan.coverage { self.compute.push(pipelines.copy_kernel(true).clone()); }
            } else if plan.material == MaterialOperation::Deposit && dry_material::dry_flow(style)
                && (preview || (!pipelines.in_place() && !plan.coverage)) {
                self.compute.push(pipelines.copy_kernel(false).clone());
            }
            if preview && dry_material::reduced_preview_eligible(style) {
                self.compute.push(pipelines.gather_kernel().clone());
            }
        }
    }
}
type EffectsJob = (mpsc::Receiver<Result<effects::Effects, String>>, u64);
pub(super) struct Startup {
    pub compiler: crate::compile::Scope,
    pub(super) masks: builtin_masks::Masks,
    pub(super) document_key: Option<Arc<ShaderDocument>>,
    brush: Option<ShaderBrushKey>,
    brush_generation: u64,
    transform: bool,
    pub(super) document: Needs,
    pub(super) current: Needs,
    pub(super) strokes: Needs,
    pub(super) live: Needs,
    pub(crate) papers: Vec<(layer_core::paper::PaperBinding, AssetId)>,
    effects: Option<EffectsJob>,
    effects_ready: bool,
    pub(super) host_catalog_pending: bool,
    pub(super) finished: bool,
    pub(super) brush_ready: bool,
    pub(super) live_colors_ready: bool,
    pub(super) brush_unavailable: bool,
    pub(super) brush_done: u16,
    pub(super) brush_total: u16,
    shader_peak: usize,
    shaders: f32,
}
#[derive(PartialEq, Eq)]
pub struct ShaderBrushKey {
    textures: TextureSetKey,
    mask_tip: bool,
    execution: BrushExecution,
    liquify: Option<LiquifyMode>,
    paint: BrushPassPlan,
    erase: BrushPassPlan,
    blend: BrushBlendMode,
    dry_material: u32,
    blender: Option<destination_material::Blender>,
    reach: dry_material::Reach,
    copies: bool,
    second: (u8, [bool; 2], Vec<layer_core::AssetId>),
    wet: Option<(u8, u8)>,
    stamp: [(u8, u32); 2],
    pooled_contact: [Option<[bool; 2]>; 2],
    paper_tooth: Option<layer_core::AssetId>,
}
fn brush_style(document: &Document, brush: &BrushSnapshot, tool: StrokeTool) -> layer_render::DabStyle {
    let target = document.drawing_target().or(document.working.target);
    let mask = target.is_some_and(SourceTarget::is_coverage);
    let normalized = mask.then(|| brush.normalized_for_mask());
    let mut style = layer_render::DabStyle::for_brush(normalized.as_ref().unwrap_or(brush), tool);
    style.alpha_locked = !mask && target.and_then(|t| document.target_owner(t)).and_then(|h| document.scene().occurrence(h)).is_some_and(|o| o.alpha_locked);
    style.blend_space = if mask { layer_core::BlendSpace::Linear } else { document.composition().blend };
    style.paper = target.filter(|_| style.needs_document_paper()).map(|target| document.paper_binding(target));
    style.symmetry = document.symmetry().filter(|_| style.execution.mirrors()).map(|guide| layer_render::DabSymmetry { guide, placed: false });
    style
}
fn large_style(document: &Document, brush: &BrushSnapshot, style: &layer_render::DabStyle, mask: bool) -> Option<layer_render::DabStyle> {
    (!mask && style.diameter > layer_render::POOLED_ABOVE_PX && style.supports_pooled_contact(document.composition().color, brush))
        .then(|| layer_render::DabStyle { pooled_contact: true, ..style.clone() })
}
impl ShaderBrushKey {
    pub fn new(document: &Document, brush: &BrushSnapshot) -> Self {
        let mask = document.drawing_target().or(document.working.target).is_some_and(SourceTarget::is_coverage);
        let color = document.composition().color;
        let stamp_of = |s: &layer_render::DabStyle| if s.is_stamp() {
            (crate::stamp::binning::style_storage(s, mask, color.space, color.depth) as u8, crate::stamp::accum_variants(s, mask))
        } else {
            (0, 0)
        };
        let mut style = brush_style(document, brush, StrokeTool::Brush);
        let paint = BrushPassPlan::for_target(&style, mask);
        let paint_stamp = stamp_of(&style);
        let pooled_of = |s: &layer_render::DabStyle| (!mask && s.supports_pooled_contact(color, brush)).then(|| [s.hard_contact(), s.diameter > layer_render::POOLED_ABOVE_PX]);
        let paint_pooled = pooled_of(&style);
        let wet_f32 = crate::stamp::binning::style_storage(&style, mask, color.space, color.depth) == crate::stamp::pool::StorageMode::ColorF32;
        let wet = (style.stamp_wet_mix() && !mask)
            .then(|| (crate::stamp::wet_variant(wet_f32, &style) as u8, crate::stamp::load_spread(&style)));
        let paper_tooth = WgpuRasterizer::tooth_paper_binding(&style).as_ref().and_then(paper::PaperTile::id_for);
        style.mode = DabMode::Erase;
        let erase = BrushPassPlan::for_target(&style, mask);
        let erase_stamp = stamp_of(&style);
        let erase_pooled = pooled_of(&style);
        Self {
            textures: WgpuRasterizer::texture_set_key(&style),
            mask_tip: style.tip.is_mask(),
            execution: style.execution,
            liquify: (style.execution == BrushExecution::Liquify).then_some(style.deform.mode),
            paint,
            erase,
            blend: style.rendering.blend_mode,
            dry_material: dry_material::style_flags(&style)
                | if dry_material::dry_flow(&style) { dry_material::COMPLETION } else { 0 },
            blender: destination_material::transported(&style).then(|| destination_material::blender(&style)),
            reach: dry_material::Reach::of(brush),
            copies: style.symmetry.is_some(),
            second: (
                style.second_brush.as_deref().map_or(0, |second| second.join as u8)
                    | if style.second_color_tip.is_some() { 128 } else { 0 },
                crate::stamp::second_field(&style, mask).map_or([false; 2], |second| {
                    let second = crate::stamp::second_accum_style(&style, second);
                    [second.grain_eligibility().paper_tooth, crate::stamp::second_may_need_finish(&second)]
                }),
                crate::stamp::second_tip_assets(&style),
            ),
            wet,
            stamp: [paint_stamp, erase_stamp],
            pooled_contact: [paint_pooled, erase_pooled],
            paper_tooth,
        }
    }
}
impl Startup {
    pub fn new(compiler: crate::compile::Scope) -> Result<Self, GpuRasterError> {
        Ok(Self {
            compiler,
            masks: builtin_masks::Masks::default(),
            document_key: None,
            brush: None,
            brush_generation: 0,
            transform: false,
            document: Needs::default(),
            current: Needs::default(),
            strokes: Needs::default(),
            live: Needs::default(),
            papers: Vec::new(),
            effects: None,
            effects_ready: false,
            host_catalog_pending: false,
            finished: false,
            brush_ready: false,
            live_colors_ready: false,
            brush_unavailable: false,
            brush_done: 0,
            brush_total: 0,
            shader_peak: 0,
            shaders: 0.0,
        })
    }
    /// Pipelines a selected tool draws with, compiled before pen-down.
    pub fn require_brush(&mut self, render: &[Deferred<wgpu::RenderPipeline>], compute: &[Deferred<wgpu::ComputePipeline>]) {
        self.compiler.require(render, BRUSH);
        self.compiler.require(compute, BRUSH);
        self.current.render.extend(render.iter().cloned());
        self.current.compute.extend(compute.iter().cloned());
    }
    pub(crate) fn brush_remaining(&self, papers: &paper::Papers) -> u16 {
        let mut seen = Vec::new();
        let mut add = |id: usize, ready: bool| {
            if !ready && !seen.contains(&id) {
                seen.push(id);
            }
        };
        for needs in [&self.current, &self.strokes] {
            for r in &needs.render { add(r.identity(), r.ready()); }
            for c in &needs.compute { add(c.identity(), c.ready()); }
        }
        let masks = self.masks.remaining();
        let papers = self.papers.iter().filter(|(_, id)| papers.view(id).is_none()).count();
        (seen.len() + masks + papers).min(u16::MAX as usize) as u16
    }
}
impl WgpuRasterizer {
    pub(crate) fn startup_outstanding(&self) -> Option<frame_demand::Outstanding> {
        let startup_bakes = self.papers.startup_outstanding(self.held_paper_texture().as_ref(), self.image_decode_waiting());
        let Some(startup) = self.startup.as_ref().filter(|s| s.brush.is_some() && !s.finished) else {
            return startup_bakes;
        };
        let finishable = startup.brush_ready && startup.compiler.pending() == 0;
        if finishable && startup.host_catalog_pending { return startup_bakes; }
        if finishable { return Some(frame_demand::Outstanding::Runnable); }
        let mut state = startup_bakes;
        for (_, id) in &startup.papers {
            state = frame_demand::Outstanding::either(state, self.papers.outstanding_for(id, self.image_decode_waiting()));
        }
        Some(state.unwrap_or(frame_demand::Outstanding::Blocked(frame_demand::Input::Compile)))
    }
    fn scene_scale_pipelines(&self,scene:SceneView<'_>)->impl Iterator<Item=&Deferred<wgpu::ComputePipeline>> {
        self.scene_pipelines.scale_pipelines(self.display_precision(scene).format())
    }
    pub(super) fn scene_scale_recipes(&self,scene:SceneView<'_>)->impl Iterator<Item=&Deferred<wgpu::ComputePipeline>> {
        self.scene_scale_pipelines(scene).chain([&self.scene_pipelines.constant.2,&self.recipes.display.reduce,&self.recipes.display.fused_reduce])
    }
    pub(super) fn scene_scale_ready(&self,scene:SceneView<'_>) -> bool {
        self.compilation.require(self.scene_scale_recipes(scene), DOCUMENT)
    }

    pub fn shader_input(&self) {
        self.memory.idle.store(false, std::sync::atomic::Ordering::Release);
        self.compilation.input();
    }
    pub fn shader_idle(&self, idle: bool, speculative_idle: bool) {
        self.memory.idle.store(idle, std::sync::atomic::Ordering::Release);
        self.compilation.idle(idle, speculative_idle);
    }
    pub fn compiling_shaders(&self) -> bool {
        self.compilation.outstanding()
    }
    pub fn shader_wait_ms(&self) -> f64 {
        self.compilation.delay().as_secs_f64() * 1000.
    }
    pub fn drive_shader_compilation(&self) {
        self.compilation.drive();
    }
    #[cfg(target_arch = "wasm32")]
    pub fn enable_compile_frame_pacing(
        &self,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> crate::compile::CompileFrameDriver {
        self.compilation.enable_frame_pacing(wake)
    }
    pub fn set_compilation_hidden(&self, hidden: bool) {
        #[cfg(target_arch = "wasm32")]
        self.compilation.set_hidden(hidden);
        #[cfg(not(target_arch = "wasm32"))]
        let _ = hidden;
    }
    pub fn shader_activity(&self) -> Option<ShaderActivity> {
        Some(self.compilation.activity())
    }
    #[cfg(target_arch = "wasm32")]
    pub fn compile_startup_step(
        &self,
        allow_optional: bool,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), GpuRasterError>>>> {
        self.compilation.step(allow_optional)
    }
    #[cfg(target_arch = "wasm32")]
    pub fn shader_work_pending(&self, allow_optional: bool) -> bool {
        self.compilation.has_work(allow_optional)
    }

    /// Complete the host's initial filter-catalog admission.
    pub fn finish_startup_catalog(&mut self) {
        if let Some(startup) = &mut self.startup {
            startup.host_catalog_pending = false;
        }
    }
    pub fn startup_needs_update(
        &self,
        document: &Document,
        brush: &BrushSnapshot,
        transform: bool,
    ) -> bool {
        self.startup.as_ref().is_some_and(|s| {
            s.document_key.as_ref().is_none_or(|key| !key.matches(document))
                || s.brush.as_ref() != Some(&ShaderBrushKey::new(document, brush))
                || s.transform != transform
        })
    }
    pub fn prepare_startup(
        &mut self,
        document: &Document,
        brush: &BrushSnapshot,
        transform: bool,
    ) -> Result<(), GpuRasterError> {
        self.prepare_startup_with_presenter(document, brush, transform, |_| {})
    }

    pub fn prepare_startup_with_presenter(
        &mut self,
        document: &Document,
        brush: &BrushSnapshot,
        transform: bool,
        mut presenter: impl FnMut(&Self),
    ) -> Result<(), GpuRasterError> {
        self.activate_presentation(document.scene());
        let Some(mut startup) = self.startup.take() else {
            return Ok(());
        };
        let _batch = startup.compiler.batch();
        let generation = startup.compiler.advance();
        startup.finished = false;
        startup.brush_ready = false;
        startup.live_colors_ready = false;
        startup.brush_generation = generation;
        let display = self.prepare_startup_display(&mut startup, document);
        self.startup = Some(startup);
        display?;
        self.update_paper_lighting(document.scene())?;
        presenter(self);
        let Some(mut startup) = self.startup.take() else {
            return Ok(());
        };
        let paint = self.prepare_startup_paint(&mut startup, document, brush, transform, generation);
        self.startup = Some(startup);
        paint?;
        self.declare_context(document, brush);
        Ok(())
    }
    pub fn prepare_context(&mut self, document: &Document, brush: &BrushSnapshot, context: layer_render::PreparationContext) {
        self.preparation = context;
        self.declare_context(document, brush);
    }
    fn declare_context(&mut self, document: &Document, brush: &BrushSnapshot) {
        if self.startup.is_none() { return; }
        let generation = self.context_compilation.advance();
        let context = self.preparation.clone();
        let selection = if context.next.selection_strokes && document.working.selection.is_none() && !DocumentKey::new(document).mask {
            let [width, height] = document.composition().size.map(|n| n as f32);
            layer_core::Selection::polygon(vec![layer_core::Point {x:0.,y:0.}, layer_core::Point {x:width,y:0.}, layer_core::Point {x:width,y:height}, layer_core::Point {x:0.,y:height}]).ok().map(Arc::new)
        } else { None };
        let mut next = Needs::default();
        if let Some(selection) = &selection { next.brush(self, document, brush, Some(selection.clone())); }
        next.uses(self, document, context.next);
        let mut idle: [Needs; 7] = std::array::from_fn(|_| Needs::default());
        idle[0].sizes(self, document, brush, selection.clone());
        idle[0].live_hdr(self, document, brush);
        for shown in &context.brushes { idle[1].brush(self, document, shown, selection.clone()); }
        idle[2].transform(self);
        idle[3].selection_paint(self);
        idle[4].fill(self, Some(document.scene()));
        idle[5].regions(self, context.regions, false, true, true);
        idle[6].vectors(self, has_vectors(document.scene()));
        Needs::saved_picture(self, document.scene()).warm(&self.context_compilation, ORDERED, generation);
        next.warm(&self.context_compilation, ANTICIPATED, generation);
        for filter in context.filters {
            if let Ok(needs) = Needs::filter_apply(self, &filter) {
                needs.warm(&self.context_compilation, ANTICIPATED, generation);
            }
        }
        for family in idle { family.warm(&self.context_compilation, BACKGROUND, generation); }
    }
    fn prepare_startup_display(
        &mut self,
        startup: &mut Startup,
        document: &Document,
    ) -> Result<(), GpuRasterError> {
        if startup.document_key.as_ref().is_none_or(|key| !key.matches(document)) {
            let shader = ShaderDocument::new(document);
            let mut required = Needs::default();
            required
                .render
                .extend(self.scene_pipelines.for_scene(self, document.scene(), &[]).cloned());
            if self.device.portable_blend() { required.compute.extend(self.portable_blend.pipelines.iter().cloned()); }
            required.compute.extend([self.scene_pipelines.constant.2.clone(), self.scene_pipelines.fold.pipeline.clone()]);
            if shader.key.watercolor { required.compute.push(self.pipelines.watercolor_compute.1.clone()); }
            required.compute.extend(self.transforms.as_ref().unwrap().placement_pipelines());
            if self.native_edit.is_some() {
                let mip = self.display_pipelines.get_or_insert_with(|| self.recipes.display.clone());
                required.compute.extend([mip.reduce.clone(), mip.fused_reduce.clone()]);
                required.compute.extend(self.scene_scale_pipelines(document.scene()).cloned());
            }
            let mut sources = shader.key.sources;
            if self.native_edit.is_some() { sources.include(SourceKinds::for_depth(document.composition().color.depth)); }
            required.render.extend(sources.pipelines(&self.scene_pipelines.source).cloned());
            if shader.key.objects {
                required.compute.extend(self.scene_pipelines.objects.pipelines().map(Clone::clone));
                if shader.key.integer_preview { required.compute.push(self.scene_pipelines.objects.preview_integer.clone()); }
                required.compute.extend(self.moving_images.pipelines(&self.device).into_iter().cloned());
            }
            if shader.key.vectors { required.vectors(self, false); }
            if shader.key.operations {
                required.render.push(self.layer_masks.initialize.clone());
                required.compute.extend(self.selection_clip.pipelines().map(Clone::clone));
            }
            if shader.key.mesh {
                required.render.extend(self.transforms.as_ref().unwrap().mesh_pipelines());
            }
            if shader.key.transform {
                required.render.extend(self.transforms.as_ref().unwrap().pipelines());
            }
            required.require(&startup.compiler, DOCUMENT);
            startup.document = required;
            startup.document_key = Some(Arc::new(shader));
            let (chains, captured) = scene::shown_and_captured_chains(document.scene());
            let cached = self.scene.as_ref().map(|s| &s.effects).or(self.validated_effects.as_ref());
            let blend_space = document.composition().blend;
            startup.effects_ready = chains.iter().all(|(layers, execution)| cached.is_some_and(|cache| cache.chain_ready(document.scene(), layers, *execution, blend_space)));
            startup.effects = (!startup.effects_ready).then(|| self.prepare_effects(&startup.compiler, DOCUMENT, document, chains));
            let shared = self.recipes.effects.get();
            if !captured.iter().all(|(layers, execution)| shared.is_some_and(|recipes| recipes.shares_chain(document.scene(), layers, *execution, blend_space))) {
                self.prepare_effects(&self.context_compilation, ANTICIPATED, document, captured);
            }
        }
        Ok(())
    }

    fn prepare_effects(&self, compiler: &compile::Scope, class: Class, document: &Document, chains: Vec<scene::EffectChain>) -> EffectsJob {
        let mut candidate = self
            .scene
            .as_ref()
            .map(|s| s.effects.fork())
            .or_else(|| self.validated_effects.as_ref().map(effects::Effects::fork))
            .unwrap_or_else(|| self.scene_pipelines.effects(self));
        let gpu = effects::Context { device: self.device.for_compilation() };
        let (tx, rx) = mpsc::channel();
        let (snapshot, blend_space) = (document.snapshot(), document.composition().blend);
        let work = move || {
            let result = (|| {
                for (layers, execution) in chains {
                    candidate.prepare(
                        &gpu,
                        snapshot.view(),
                        &layers,
                        execution,
                        0.,
                        0,
                        blend_space,
                    )?;
                }
                Ok::<_, GpuRasterError>(())
            })()
            .map_err(|e| e.to_string());
            #[cfg(not(target_arch = "wasm32"))]
            {
                candidate.compile();
                let _ = tx.send(result.map(|()| candidate.fork()));
                Ok(())
            }
            #[cfg(target_arch = "wasm32")]
            {
                let compilation = candidate.compile_async();
                Box::pin(async move {
                    let compiled = compilation.await;
                    let _ = tx.send(result.and(compiled).map(|()| candidate.fork()));
                    Ok(())
                })
                    as std::pin::Pin<
                        Box<dyn std::future::Future<Output = Result<(), String>>>,
                    >
            }
        };
        #[cfg(not(target_arch = "wasm32"))]
        let job = compiler.enqueue(class, work);
        #[cfg(target_arch = "wasm32")]
        let job = compiler.enqueue_async(class, work);
        (rx, job)
    }

    fn prepare_startup_paint(
        &mut self,
        startup: &mut Startup,
        document: &Document,
        brush: &BrushSnapshot,
        transform: bool,
        generation: u64,
    ) -> Result<(), GpuRasterError> {
        let mut current = Needs::default();
        if transform {
            current.transform(self);
        }
        if let Some(retouch) = self.retouch.as_ref().filter(|r| r.prepared()) {
            let (render, compute) = retouch.pipelines();
            current.render.extend(render);
            current.compute.extend(compute);
        }
        current.require(&startup.compiler, DOCUMENT);

        let mask = document.drawing_target().or(document.working.target).is_some_and(SourceTarget::is_coverage);
        let styles = [StrokeTool::Brush, StrokeTool::Eraser].map(|tool| layer_render::DabStyle {
            selection: document.working.selection.clone().map(Arc::new),
            ..brush_style(document, brush, tool)
        });
        let reach = dry_material::Reach::of(brush);
        let [painting, erasing] = &styles;
        let mut strokes = Needs::default();
        strokes.stroke(self, painting, reach, mask, true);
        if painting.symmetry.is_some() {
            strokes.stroke(self, &layer_render::DabStyle { symmetry: None, ..painting.clone() }, reach, mask, true);
        }
        if let Some(large) = large_style(document, brush, painting, mask) { strokes.stroke(self, &large, reach, mask, true); }
        strokes.require_generation(&startup.compiler, STARTUP_BRUSH, generation);
        if let Some(native) = &self.native_edit {
            let saving: Vec<_> = native.required_pipelines(document.composition().color.depth).cloned().collect();
            startup.compiler.require(&saving, VALIDATION);
            current.compute.extend(saving);
        }
        let mut live = Needs::default();
        if !mask && brush.follows_live_color() {
            let live_reach = reach.any_size().with_varying_color();
            live.stroke(self, painting, live_reach, false, true);
            if painting.symmetry.is_some() {
                live.stroke(self, &layer_render::DabStyle { symmetry: None, ..painting.clone() }, live_reach, false, true);
            }
            if let Some(large) = large_style(document, brush, painting, mask) { live.stroke(self, &large, live_reach, false, true); }
        }
        let mut eraser = Needs::default();
        eraser.stroke(self, erasing, reach, mask, true);
        if let Some(large) = large_style(document, brush, erasing, mask) { eraser.stroke(self, &large, reach, mask, true); }
        for (needs, style) in [(&mut strokes, painting), (&mut eraser, erasing)] {
            needs.style_helpers(self, style, mask, true);
        }
        strokes.require_generation(&startup.compiler, STARTUP_BRUSH, generation);
        if !mask && painting.simulates_watercolor() {
            for deferred in watercolor::pipelines(self).deferred_kernels() {
                startup.compiler.warm(deferred, ORDERED, generation);
            }
        }
        eraser.warm(&startup.compiler, OTHER, generation);
        live.warm(&startup.compiler, OTHER, generation);
        startup.masks.reset_requests();
        startup.papers.clear();
        for style in &styles {
            startup.masks.style(&startup.compiler, style, STARTUP_BRUSH, Some(generation));
            let doc_paper = (style.execution == BrushExecution::Watercolor).then(|| style.paper.clone()).flatten();
            for binding in doc_paper.into_iter().chain(Self::style_paper_bindings(style)) {
                let id = self.papers.require_with_generation(&self.device, Some(&startup.compiler), &binding, STARTUP_BRUSH, Some(generation))?;
                if !startup.papers.iter().any(|(_, existing)| *existing == id) {
                    startup.papers.push((binding, id));
                }
            }
        }
        self.papers.retire_startup_bakes(generation);
        let brush_key = ShaderBrushKey::new(document, brush);
        let reset_progress = startup.brush.as_ref() != Some(&brush_key) || startup.transform != transform || startup.brush_total == 0;
        startup.current = current;
        startup.strokes = strokes;
        startup.live = live;
        startup.brush = Some(brush_key);
        startup.transform = transform;
        if reset_progress {
            startup.brush_total = startup.brush_remaining(&self.papers);
            startup.brush_done = 0;
        }
        Ok(())
    }
    pub fn poll_startup(&mut self) -> Result<StartupProgress, GpuRasterError> {
        if let Some(startup) = &mut self.startup
            && startup.finished
            && !startup.host_catalog_pending
            && startup.effects.is_none()
            && startup.papers.is_empty()
            && self.paper_overlay.is_none()
            && self.paper_lighting.is_none()
            && !self.papers.has_pending()
            && self.scene.is_some()
            && startup.masks.idle()
            && startup.compiler.pending() == 0
            && !self.moving_decode.as_ref().is_some_and(|(_, queue)| queue.ready())
            && !self.source_results.iter().any(|(_, prepared, _)| matches!(prepared, object_image_mips::PreparedImageWork::Paper { .. }))
        {
            startup.compiler.check()?;
            let live_colors_ready = startup.live.ready();
            startup.live_colors_ready = live_colors_ready;
            return Ok(StartupProgress { live_colors_ready, ..StartupProgress::COMPLETE });
        }
        if let Some(startup) = &mut self.startup {
            let brush_generation = startup.brush_generation;
            for (binding, id) in &mut startup.papers {
                *id = self.papers.require_with_generation(&self.device, Some(&startup.compiler), binding, STARTUP_BRUSH, Some(brush_generation))?;
            }
            let masks = startup.masks.take_ready(&startup.compiler)?;
            for (id, mask) in masks {
                self.upload_prepared_mask(&id, mask)?;
            }
            let held = self.held_paper_texture();
            self.advance_papers(false, held)?;
        }
        if self.startup.is_some() {
            let shaded: Vec<_> = self.paper_overlay.iter().map(|o| (o.paper.clone(), VALIDATION))
                .chain(self.paper_lighting.iter().map(|lit| (lit.binding.clone(), DOCUMENT))).collect();
            for (binding, priority) in shaded {
                self.require_paper_slope(&binding, priority)?;
            }
        }
        let Some(startup) = &mut self.startup else {
            return Ok(StartupProgress::COMPLETE);
        };
        startup.compiler.check()?;
        if let Some((rx, job)) = &startup.effects && startup.compiler.job_ready(*job) {
            match rx.try_recv() {
                Ok(result) => {
                    let effects = result.map_err(GpuRasterError::Effect)?;
                    if let Some(scene) = &mut self.scene {
                        scene.effects.merge_validated(effects.fork());
                    }
                    if let Some(cache) = &mut self.validated_effects {
                        cache.merge_validated(effects);
                    } else {
                        self.validated_effects = Some(effects);
                    }
                    startup.effects = None;
                    startup.effects_ready = true;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Err(GpuRasterError::Effect(
                        "Document shader compiler stopped".into(),
                    ));
                }
            }
        }
        if let Some(error) = startup.document.error() {
            return Err(GpuRasterError::Effect(error));
        }
        if startup.transform && let Some(error) = startup.current.error() {
            return Err(GpuRasterError::Effect(error));
        }
        if let Some(lit) = &self.paper_lighting
            && let Some(id) = paper::PaperTile::id_for(&lit.binding)
            && let Some(error) = self.papers.error(&id)
        {
            return Err(GpuRasterError::Effect(error));
        }
        let canvas_ready = startup.document.ready() && startup.document_key.is_some() && startup.effects_ready
            && (!startup.transform || startup.current.ready());
        let brush_ready = canvas_ready && startup.current.ready() && startup.strokes.ready() && startup.masks.ready()
            && startup.papers.iter().all(|(_,id)| self.papers.view(id).is_some());
        let live_colors_ready = brush_ready && startup.live.ready();
        startup.brush_ready = brush_ready;
        startup.live_colors_ready = live_colors_ready;
        startup.brush_unavailable = !brush_ready && (
            startup.current.failed()
                || startup.strokes.failed()
                || startup.papers.iter().any(|(_, id)| self.papers.error(id).is_some())
        );
        startup.finished = brush_ready
            && !startup.host_catalog_pending
            && startup.compiler.pending() == 0;
        let pending = startup.compiler.pending();
        let display_pending = startup.compiler.pending_class(Class::Required);
        startup.shader_peak = startup.shader_peak.max(display_pending);
        if startup.shader_peak > 0 {
            startup.shaders = startup.shaders.max(1.0 - display_pending as f32 / startup.shader_peak as f32);
        }
        if brush_ready {
            startup.brush_done = startup.brush_total;
        } else {
            let brush_remaining = startup.brush_remaining(&self.papers);
            startup.brush_total = startup.brush_total.max(brush_remaining);
            let done = startup.brush_total.saturating_sub(brush_remaining);
            startup.brush_done = startup.brush_done.max(done).min(startup.brush_total.saturating_sub(1));
        }
        let progress = StartupProgress {
            canvas_ready,
            brush_ready,
            live_colors_ready,
            brush_unavailable: startup.brush_unavailable,
            complete: startup.finished,
            shaders: if (canvas_ready && display_pending == 0) || startup.finished || startup.brush_unavailable && pending == 0 { 1.0 } else { startup.shaders },
            brush_done: startup.brush_done,
            brush_total: startup.brush_total,
        };
        if canvas_ready && let Some(log) = layer_core::run_log::running() { log.follow_shaders(); }
        if canvas_ready && self.scene.is_none() {
            self.scene = Some(scene::Scene::new(self)?);
        }
        Ok(progress)
    }
    pub fn live_colors_ready(&mut self) -> bool {
        let Some(startup) = &mut self.startup else { return true; };
        let ready = startup.brush_ready && startup.live.ready();
        startup.live_colors_ready = ready;
        if !ready && !startup.live.failed() {
            startup.live.require_generation(&startup.compiler, BRUSH, startup.brush_generation);
        }
        ready
    }
}

#[cfg(test)]
fn object_document(icc:bool)->Document {
    use layer_core::authored::*;
    let mut source=(*layer_core::color::source::rgba8_source([8;2],|_,_|[255,0,0,255])).clone();
    if icc {source.interpretation.profile=layer_core::color::ColorProfile::Icc(
        layer_color::profile_bytes(&layer_core::color::ColorProfile::default()).unwrap().into());}
    let mut artwork=Artwork::new([16;2]).unwrap();
    let object=artwork.objects.insert(PortableId::random(),ImageObject::new(layer_core::authored::Image::new(Arc::new(source)))).unwrap();
    let occurrence=artwork.occurrences.insert(PortableId::random(),Occurrence::new(OccurrenceContent::Objects(object),"Images")).unwrap();
    let stack=artwork.compositions.get(artwork.root).unwrap().result;
    artwork.stacks.get_mut(stack).unwrap().entries.push(occurrence);
    Document::from_artwork(artwork).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_normalizer_kinds_follow_depth_and_native_scalar_layout() {
        use layer_core::color::{DocumentColor,SampleDepth,RgbSpace};
        for depth in [SampleDepth::U8,SampleDepth::U16,SampleDepth::F16,SampleDepth::F32] {
            let source=crate::test_support::depth_source([8;2],depth,RgbSpace::Srgb,2<<20,|_,_|[0.25,0.5,0.75,1.]);
            let expected=SourceKinds {float:depth==SampleDepth::U8,integer:depth!=SampleDepth::U8};
            assert_eq!(SourceKinds::for_source(&source),expected);
            assert_eq!(SourceKinds::for_descriptor(DocumentColor {depth,..Default::default()}.paint_descriptor()),expected);
            let mut document=object_document(false);
            let object=document.artwork.objects.iter().next().unwrap().0;
            document.artwork.objects.get_mut(object).unwrap().image=layer_core::authored::Image::new(source);
            assert_eq!(SourceKinds::for_scene(document.scene()),expected);
            let mut pending=Document::new(layer_core::authored::PortableId::random(),8,8,
                layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
            pending.artwork.compositions.get_mut(pending.artwork.root).unwrap().color.depth=depth;
            let SourceTarget::Paint(paint)=pending.working.target.unwrap() else {unreachable!()};
            pending.artwork.paint.get_mut(paint).unwrap().raster=layer_core::raster::RasterRevision::pending();
            assert_eq!(SourceKinds::for_scene(pending.scene()),expected);
        }
        assert_eq!(SourceKinds::for_scene(object_document(true).scene()),SourceKinds::default());
        assert_eq!(SourceKinds::for_descriptor(layer_core::raster::RasterPlane::Mask.descriptor(DocumentColor::default())),
            SourceKinds {float:false,integer:true});
    }
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn ordinary_layer_and_selection_changes_keep_startup_prepared() {
        use layer_core::authored::*;
        let reference = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut renderer = crate::test_support::staged_renderer(&reference, Default::default());
        renderer.shader_idle(false, false);
        let mut document = Document::new(PortableId::random(), 64, 64,
            layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() }).without_paper().unwrap();
        let first = document.working.occurrence.unwrap();
        let paint = document.artwork.paint.iter().next().unwrap().2.clone();
        let source = document.artwork.paint.insert(PortableId::random(), paint).unwrap();
        let second = document.artwork.occurrences.insert(PortableId::random(),
            Occurrence::new(OccurrenceContent::Paint(source), "Second")).unwrap();
        let stack = document.composition().result;
        document.artwork.stacks.get_mut(stack).unwrap().entries.push(second);
        crate::artwork_sample_tests::refresh(&mut document);
        document.working.selection = Some(layer_core::Selection::polygon(vec![
            layer_core::Point { x: 0., y: 0. }, layer_core::Point { x: 32., y: 0. },
            layer_core::Point { x: 0., y: 32. }]).unwrap());
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
        renderer.prepare_startup(&document, &brush, false).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        crate::test_support::wait_startup(&mut renderer, deadline, |progress| progress.brush_ready, format_args!("coarse startup key"));
        let generation = renderer.startup.as_ref().unwrap().compiler.generation();
        let mut preparations = 0;
        for change in 0..3 {
            match change {
                0 => { document.working.occurrence = Some(second); document.working.target = Some(SourceTarget::Paint(source)); }
                1 => document.artwork.occurrences.get_mut(first).unwrap().visible = false,
                _ => document.working.selection = Some(layer_core::Selection {
                    shape: layer_core::SelectionShape::Pixels(Arc::new(layer_core::SelectionPixels::new([8, 1], [0, 0, 8, 1], vec![0x44444444]).unwrap())),
                    affine: layer_core::Affine::IDENTITY, inverted: false }),
            }
            document.revision += 1;
            if renderer.startup_needs_update(&document, &brush, false) {
                preparations += 1;
                renderer.prepare_startup(&document, &brush, false).unwrap();
            }
            assert_eq!(preparations, 0);
            assert_eq!(renderer.startup.as_ref().unwrap().compiler.generation(), generation);
        }
    }
    #[test]
    fn shader_document_invalidates_when_source_depth_changes_the_normalizer() {
        use layer_core::color::{RgbSpace,SampleDepth};
        let mut document=object_document(false);
        let key=ShaderDocument::new(&document);
        let object=document.artwork.objects.iter().next().unwrap().0;
        document.artwork.objects.get_mut(object).unwrap().image=layer_core::authored::Image::new(
            crate::test_support::depth_source([8;2],SampleDepth::U16,RgbSpace::Srgb,2<<20,|_,_|[0.25,0.5,0.75,1.]));
        document.revision+=1;
        assert!(!key.matches(&document));
        let key=ShaderDocument::new(&document);
        document.artwork.objects.get_mut(object).unwrap().interpolation=layer_core::authored::ImageInterpolation::Nearest;
        document.revision+=1;
        assert!(!key.matches(&document));
        let key=ShaderDocument::new(&document);
        document.artwork.objects.get_mut(object).unwrap().interpolation=layer_core::authored::ImageInterpolation::Linear;
        document.revision+=1;
        assert!(!key.matches(&document));
        let key=ShaderDocument::new(&document);
        document.artwork.objects.get_mut(object).unwrap().image=layer_core::authored::Image::new(
            crate::test_support::depth_source([8;2],SampleDepth::F16,RgbSpace::Srgb,2<<20,|_,_|[0.25,0.5,0.75,1.]));
        document.revision+=1;
        assert!(key.matches(&document));
    }
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_cold_navigator_prepares_inherited_window_recipes() {
        use layer_render::CanvasRenderer;
        for depth in [layer_core::color::SampleDepth::U8,layer_core::color::SampleDepth::F32] {
            let mut document=crate::scene::scale::tests::document_at([1024,512]);
            let root=document.artwork.root;
            document.artwork.compositions.get_mut(root).unwrap().color.depth=depth;
            let frame=crate::test_support::packet(document.scene(),[1024,512]);
            let mut reference=WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
            crate::test_support::submit_settled(&mut reference,frame);
            let mut renderer=crate::test_support::staged_renderer(&reference,document.composition().color);
            assert!(!renderer.scene_pipelines.scale.half.reduce.ready());
            assert!(!renderer.scene_pipelines.scale.full.reduce.ready());
            renderer.adopt_committed_pages(&mut reference);
            renderer.navigator=Default::default();
            crate::test_support::submit_settled(&mut renderer,FramePacket {composite_all:false,..frame});
            let expected=crate::display_precision::DisplayPrecision::for_scene(document.scene(), false).format();
            let navigator=renderer.navigator.view().expect("the cold Navigator commits");
            assert!(renderer.navigator.scale()>1.);
            assert_eq!(navigator.texture().format(),expected);
            assert!(renderer.scene_pipelines.scale.output(expected).reduce.ready());
            assert!(crate::test_support::float_pixels(&renderer,navigator.texture()).iter().all(|pixel|pixel[3]==1.));
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn backdrop_submission_defers_display_recipes_to_the_compiler() {
        use layer_render::CanvasRenderer;
        let reference = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut renderer = crate::test_support::staged_renderer(&reference, Default::default());
        renderer.resize_surface(64, 64).unwrap();
        let document = Document::new(layer_core::PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let snapshot = document.snapshot().as_ref().clone().with_scope(layer_core::authored::SceneScope::Members(document.scene().constant_backdrop().to_vec().into()));
        let (entered, entry) = mpsc::channel();
        let (release, held) = mpsc::channel();
        let compiler = &renderer.startup.as_ref().unwrap().compiler;
        compiler.enqueue(DOCUMENT, move || { let _ = entered.send(()); let _ = held.recv(); Ok(()) });
        entry.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(renderer.scene_scale_pipelines(document.scene()).all(|pipeline| !pipeline.ready()));
        let packet = FramePacket { reset_layers: true, ..crate::test_support::packet(snapshot.view(), [64; 2]) };
        let submitted = renderer.submitted_updates();
        assert!(!renderer.raster_dependencies_ready(packet, None), "the first backdrop waits for its display recipes before submission");
        assert_eq!(renderer.submitted_updates(), submitted);
        renderer.submit(packet).unwrap();
        assert_eq!(renderer.submitted_updates(), submitted + 1);
        assert!(crate::scene::scale::tests::publication_pending(&renderer));
        assert!(renderer.presentation_views().is_none());
        assert!(renderer.scene_scale_pipelines(document.scene()).all(|pipeline| !pipeline.ready()));
        release.send(()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while renderer.scene_scale_pipelines(document.scene()).any(|pipeline| !pipeline.ready()) {
            renderer.startup.as_ref().unwrap().compiler.check().unwrap();
            assert!(std::time::Instant::now() < deadline, "Backdrop display recipes did not prepare");
            std::thread::sleep(Duration::from_millis(1));
        }
        crate::test_support::submit_published(&mut renderer, packet);
        assert!(!crate::scene::scale::tests::publication_pending(&renderer));
        assert!(renderer.presentation_views().is_some());
        let pixels = crate::test_support::float_pixels(&renderer, crate::test_support::document_texture(&renderer));
        assert_eq!(pixels.len(), 64 * 64);
        assert!(pixels.iter().all(|pixel| *pixel == [1.; 4]));
    }
    #[test]
    fn shader_document_tracks_typed_source_dependencies_without_tracking_geometry() {
        let mut document=object_document(false);
        let key=ShaderDocument::new(&document);
        assert!(key.key.sources.float && key.key.objects);
        assert!(document.scene().targets().next().is_none());
        let handle=document.artwork.objects.iter().next().unwrap().0;
        let object=document.artwork.objects.get_mut(handle).unwrap();
        object.affine.0[4]=8.;
        let owner=document.scene().object_owner(handle).unwrap();
        document.artwork.occurrences.get_mut(owner).unwrap().visible=false;
        document.revision+=1;
        assert!(key.matches(&document));
        document.artwork.objects.get_mut(handle).unwrap().image=object_document(true).artwork.objects.iter().next().unwrap().2.image.clone();
        document.revision+=1;
        assert!(!key.matches(&document));
        let key=ShaderDocument::new(&document);
        let stack=document.composition().result;
        let original=document.artwork.stacks.get(stack).unwrap().clone();
        let mut removed=original.clone();removed.entries.clear();
        document.apply(layer_core::Edit::Stack(layer_core::RecordChange::replace(&document.artwork.stacks,stack,Some(removed)).unwrap())).unwrap();
        assert!(!key.matches(&document));
        let key=ShaderDocument::new(&document);
        assert_eq!(key.key.sources,SourceKinds::default());
        assert!(!key.key.objects);
        document.apply(layer_core::Edit::Stack(layer_core::RecordChange::replace(&document.artwork.stacks,stack,Some(original)).unwrap())).unwrap();
        assert!(!key.matches(&document));
    }
    #[test]
    fn brush_shader_key_ignores_color_and_size_but_tracks_pipeline_changes() {
        let document = Document::new(layer_core::authored::PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        let key = ShaderBrushKey::new(&document, &brush);
        brush.color_rgba_linear = [8., 0.25, 0.5, 1.];
        brush.diameter *= 2.;
        brush.stabilization.input_scale *= 0.5;
        assert!(key == ShaderBrushKey::new(&document, &brush));
        brush.rendering.accumulation = if brush.rendering.accumulation == BrushAccumulation::Uniform {
            BrushAccumulation::Flow
        } else {
            BrushAccumulation::Uniform
        };
        assert!(key != ShaderBrushKey::new(&document, &brush));
    }

    #[test]
    fn brush_shader_key_tracks_the_second_tips_mode_and_images() {
        let document = Document::new(layer_core::authored::PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
        brush.wet_mix.pull = 0.5;
        let leaf = layer_core::BrushTip::Mask(layer_core::AssetId::from("test:leaf"));
        let off = ShaderBrushKey::new(&document, &brush);
        brush.second_color = Some(layer_core::TipSecondColor { tip: leaf.clone(), strength: 1.0 });
        let two = ShaderBrushKey::new(&document, &brush);
        assert!(off != two, "turning a wet two-colour load on prepares its pipelines and image");
        brush.second_color.as_mut().unwrap().tip = layer_core::BrushTip::Mask(layer_core::AssetId::from("test:splatter"));
        let splatter = ShaderBrushKey::new(&document, &brush);
        assert!(two != splatter, "a new second image is prepared");
        brush.wet_mix.blur = 0.5;
        assert!(splatter != ShaderBrushKey::new(&document, &brush), "wet blur prepares its passes");
        let mut plain = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
        plain.wet_mix = layer_core::BrushWetMix::default();
        let dry = ShaderBrushKey::new(&document, &plain);
        plain.wet_mix.dilution = 0.5;
        assert!(dry != ShaderBrushKey::new(&document, &plain), "wet paint prepares its passes");
    }

    #[test]
    fn brush_shader_key_tracks_how_the_second_tip_uses_its_own_texture() {
        let document = Document::new(layer_core::authored::PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
        let mut second = layer_core::BrushSecond { join: layer_core::SecondBrushJoin::Multiply, strength: 1.0, ..Default::default() };
        second.brush.grain = Some(layer_core::BrushGrain { texture: Some(layer_core::AssetId::from("test:weave")), ..Default::default() });
        brush.second_brush = Some(second);
        let mut keys = vec![ShaderBrushKey::new(&document, &brush)];
        for change in [
            |grain: &mut layer_core::BrushGrain| grain.placement = layer_core::GrainPlacement::PerStroke,
            |grain: &mut layer_core::BrushGrain| (grain.placement, grain.mode, grain.paper_tooth) = (layer_core::GrainPlacement::CanvasFixed, layer_core::GrainBlendMode::Contact, 0.5),
        ] {
            change(brush.second_brush.as_mut().unwrap().brush.grain.as_mut().unwrap());
            keys.push(ShaderBrushKey::new(&document, &brush));
        }
        assert!(keys[0] != keys[1], "the pass that lays a texture once per stroke is prepared");
        assert!(keys[0] != keys[2], "the passes with the paper's tooth are prepared");
    }

    #[test]
    fn dither_cell_sizes_prepare_one_shared_coarse_family() {
        let document = Document::new(layer_core::authored::PortableId::random(), 64, 64,
            layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::DitherBlender);
        brush.blender.cell_size = 1.;
        let pixel = ShaderBrushKey::new(&document, &brush);
        brush.blender.cell_size = 2.;
        let cells = ShaderBrushKey::new(&document, &brush);
        assert!(pixel != cells);
        for size in 3..=layer_core::BLENDER_CELL_SIZE_LIMIT {
            brush.blender.cell_size = size as f32;
            assert!(cells == ShaderBrushKey::new(&document, &brush));
        }
    }
    #[test]
    fn dither_cells_prepare_prediction_and_commit_before_pen_down() {
        let color=layer_core::color::DocumentColor::default();
        let reference=WgpuRasterizer::new_native_headless(color).unwrap();
        let mut renderer=crate::test_support::staged_renderer(&reference,color);
        let document=Document::new(layer_core::authored::PortableId::random(),128,128,
            layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
        let mut brush=layer_core::default_brush(layer_core::DefaultBrushPreset::DitherBlender);
        brush.blender.cell_size=2.;
        renderer.prepare_startup(&document,&brush,false).unwrap();
        let deadline=std::time::Instant::now()+Duration::from_secs(60);
        crate::test_support::wait_startup(&mut renderer,deadline,|progress|progress.brush_ready,
            format_args!("coarse Dither prediction and commit"));
        for size in [2.,50.] {
            brush.blender.cell_size=size;
            assert!(!renderer.startup_needs_update(&document,&brush,false),"all coarse sizes share prepared kernels");
            let style=brush_style(&document,&brush,StrokeTool::Brush);
            let kernels=&renderer.pipelines.destination_material;
            assert!(kernels.kernel(&style,destination_material::Entry::Color).ready(),"N{size} prediction Color kernel is ready");
            assert!(kernels.kernel(&style,destination_material::Entry::Coverage).ready(),"N{size} commit Coverage kernel is ready");
            renderer.prepare_startup(&document,&brush,false).unwrap();
            assert!(renderer.poll_startup().unwrap().brush_ready,"N{size} reuses both coarse kernels immediately");
        }
    }

    #[test]
    fn scatter_cell_sizes_reuse_prepared_prediction_and_commit_kernels() {
        let color=layer_core::color::DocumentColor::default();
        let reference=WgpuRasterizer::new_native_headless(color).unwrap();
        let mut renderer=crate::test_support::staged_renderer(&reference,color);
        let document=Document::new(layer_core::authored::PortableId::random(),128,128,
            layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
        let mut brush=layer_core::default_brush(layer_core::DefaultBrushPreset::ScatterBlender);
        brush.blender.cell_size=1.;
        let key=ShaderBrushKey::new(&document,&brush);
        renderer.prepare_startup(&document,&brush,false).unwrap();
        let deadline=std::time::Instant::now()+Duration::from_secs(60);
        crate::test_support::wait_startup(&mut renderer,deadline,|progress|progress.brush_ready,format_args!("Scatter cells"));
        for size in [1.,4.,50.] {
            brush.blender.cell_size=size;
            assert!(key==ShaderBrushKey::new(&document,&brush));
            assert!(!renderer.startup_needs_update(&document,&brush,false));
            let style=brush_style(&document,&brush,StrokeTool::Brush);
            let kernels=&renderer.pipelines.destination_material;
            assert!(kernels.kernel(&style,destination_material::Entry::Color).ready());
            assert!(kernels.kernel(&style,destination_material::Entry::Coverage).ready());
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn fill_request_requires_stored_dependencies_before_the_mask_is_ready() {
        use layer_render::{CanvasRenderer,RegionRequest,RegionSource,RegionTask};
        let mut reference=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut document=Document::new(layer_core::PortableId::random(),64,64,layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
        let target=document.drawing_content().unwrap();
        let stroke=crate::test_support::dab_batch(target,crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen),layer_core::Rect::from_extent([64;2]));
        *document.target_raster_mut(target).unwrap()=layer_core::raster::RasterRevision::pending();
        crate::test_support::submit_settled(&mut reference,FramePacket {dabs:&[crate::layer_tests::dab([0.1,0.1,0.1,1.])],dab_batches:&[stroke],
            ..crate::test_support::packet(document.scene(),[64;2])});
        document.target_raster(target).unwrap().wait_data().unwrap();
        crate::test_support::submit_ready(&mut reference,crate::test_support::packet(document.scene(),[64;2])).unwrap();
        let mut renderer=crate::test_support::staged_renderer(&reference,Default::default());
        renderer.artwork_frame=reference.artwork_frame.clone();renderer.document_extent=[64;2];
        assert!(std::ptr::eq(renderer.scene_pipelines.fill_pipelines(&renderer.device)[0],&renderer.scene_pipelines.pipeline[10]));
        let (entered,entry)=mpsc::channel();let (release,held)=mpsc::channel();
        let compiler=&renderer.startup.as_ref().unwrap().compiler;
        compiler.enqueue(DOCUMENT,move||{let _=entered.send(());let _=held.recv();Ok(())});
        entry.recv_timeout(Duration::from_secs(5)).unwrap();
        let request=RegionRequest {trail:None,fill_areas:None,colour_mode:Default::default(),fill:Some(Default::default()),reference_count:None,paper:None,
            enclosure:None,contiguous:true,selection:None,request_id:1,source:RegionSource::Composite,position:[0;2],tolerance:0.,refinement:Default::default(),limit:None};
        let accepted=renderer.request_region(RegionTask::Fill {request,target,position:layer_core::Point{x:0.,y:0.}});
        let [opaque,fill,scalar]=renderer.scene_pipelines.fill_pipelines(&renderer.device);
        let pipelines=[opaque,fill,scalar,&renderer.layer_masks.initialize];
        let render_required=pipelines.into_iter().all(|pipeline|!pipeline.ready() && compile::tests::requested(&renderer.compilation,pipeline,DOCUMENT));
        let compute_required=renderer.selection_clip.pipelines().into_iter().chain([&renderer.selection_clip.resample])
            .all(|pipeline|!pipeline.ready() && compile::tests::requested(&renderer.compilation,pipeline,DOCUMENT));
        let watercolor=compile::tests::requested(&renderer.compilation,&renderer.pipelines.watercolor_composite,BACKGROUND)
            || compile::tests::requested(&renderer.compilation,&renderer.pipelines.watercolor_compute.1,BACKGROUND);
        let regions=renderer.regions.as_ref().unwrap();
        let refinement=layer_render::RegionRefinement {close_gaps:true,..Default::default()};
        let request_required=regions.raw.pipelines().chain(regions.flood.request_pipelines(refinement,false,true,true))
            .all(|pipeline|!pipeline.ready() && compile::tests::requested(&renderer.compilation,pipeline,DOCUMENT));
        let mask=renderer.take_region();
        release.send(()).unwrap();
        assert!(accepted.unwrap());assert!(mask.is_none());assert!(render_required && compute_required && request_required);
        assert!(!watercolor,"a fill on dry ink compiles the watercolor composition");
        *document.target_raster_mut(target).unwrap()=layer_core::raster::RasterRevision::backed(layer_core::raster::RasterData {
            watercolor:Some(layer_core::raster::RasterWatercolor {wet_edge:0.9,burnt_edge:0.6,edge_width:16.}),..Default::default()});
        let mut wet=Needs::default();wet.fill(&renderer,Some(document.scene()));
        assert!(wet.compute.iter().any(|pipeline|pipeline.identity()==renderer.pipelines.watercolor_compute.1.identity()));
        drop(renderer);
        drop(reference);
        finish_shader_compiler_shutdown();
    }
    #[test]
    fn zero_dab_fill_does_not_prepare_an_unrelated_brush_style() {
        let reference=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut renderer=crate::test_support::staged_renderer(&reference,Default::default());
        let mut document=Document::new(layer_core::PortableId::random(),64,64,layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
        pollster::block_on(renderer.compilation.prepare_all([&renderer.scene_pipelines.pipeline[3],&renderer.layer_masks.initialize])).unwrap();
        pollster::block_on(renderer.compilation.prepare_all(renderer.selection_clip.pipelines())).unwrap();
        let target=document.drawing_target().unwrap();
        let style=brush_style(&document,&layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil),StrokeTool::Brush);
        let mut required=Needs::default();required.style(&renderer,&style,dry_material::Reach::of_dabs(&[]),false,false);
        assert!(!required.ready());
        crate::layer_tests::placement::paint_mut(&mut document).operations=Arc::new(vec![layer_core::RasterOperation {placement:layer_core::Affine::IDENTITY,
            coverage:crate::layer_tests::placement::reveal_all([64;2],[0;2]),kind:layer_core::RasterOperationKind::Fill {edges:None,underfill:None,color:[0.,0.,1.,1.],alpha_locked:false,texture:Default::default()}}]);
        let batches=[DabBatch {kind:DabBatchKind::RasterOperation(0),dab_count:0,..crate::test_support::dab_batch(target,style,layer_core::Rect::from_extent([64;2]))}];
        assert!(renderer.brush_batches_wait(FramePacket {dab_batches:&batches,..crate::test_support::packet(document.scene(),[64;2])}).is_none());
        assert!(!required.ready());
    }
    #[test]
    fn readiness_waits_for_every_batch_texture_and_pipeline() {
        let color = layer_core::color::DocumentColor::default();
        let reference = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut renderer = crate::test_support::staged_renderer(&reference, color);
        let mut document = Document::new(layer_core::authored::PortableId::random(), 128, 128, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        renderer.prepare_startup(&document, &layer_core::default_brush(layer_core::DefaultBrushPreset::GPen), false).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        crate::test_support::wait_startup(&mut renderer, deadline, |progress| progress.brush_ready, format_args!("G-Pen"));
        document.set_paper_texture(layer_core::paper::built_in_paper("rough").unwrap().texture.clone());
        let style = brush_style(&document, &layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil), StrokeTool::Brush);
        let damage = layer_core::Rect { min: layer_core::Point { x: 1., y: 1. }, max: layer_core::Point { x: 12., y: 12. } };
        let batches = [crate::test_support::dab_batch(document.drawing_target().unwrap(), style, damage)];
        let packet = layer_render::FramePacket { dab_batches: &batches, ..crate::test_support::packet(document.scene(), [128; 2]) };
        let prepare = |renderer: &mut WgpuRasterizer, packet: layer_render::FramePacket<'_>, what: &str| {
            assert!(!renderer.raster_dependencies_ready(packet, None), "a frame went ahead before {what} was prepared");
            while !renderer.raster_dependencies_ready(packet, None) {
                renderer.poll_startup().unwrap();
                assert!(std::time::Instant::now() < deadline, "{what} must prepare before submission");
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        };
        prepare(&mut renderer, packet, "the new paper and Pencil pipelines");
        renderer.validate_and_prepare_brush_resources(&batches).unwrap();
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
        brush.grain = Some(layer_core::BrushGrain {
            texture: Some(layer_core::AssetId::from(layer_core::paper::paper_asset_id("cold_press").as_str())),
            placement: layer_core::GrainPlacement::Moving, mode: layer_core::GrainBlendMode::Multiply,
            scale: 4.05, invert: true, offset_jitter: true, ..brush.grain.unwrap()
        });
        let style = brush_style(&document, &brush, StrokeTool::Brush);
        assert!(style.is_stamp());
        let batches = [DabBatch { kind: DabBatchKind::Preview, ..crate::test_support::dab_batch(document.drawing_target().unwrap(), style, damage) }];
        prepare(&mut renderer, layer_render::FramePacket { dab_batches: &batches, ..crate::test_support::packet(document.scene(), [128; 2]) },
            "a stamp preview's own grain paper");
        renderer.validate_and_prepare_brush_resources(&batches).unwrap();
        document.set_paper_texture(layer_core::paper::built_in_paper("bristol").unwrap().texture.clone());
        let target = document.drawing_target().unwrap();
        let operation = layer_core::RasterOperation { placement: layer_core::Affine::IDENTITY,
            coverage: crate::layer_tests::placement::reveal_all([128; 2], [0; 2]),
            kind: layer_core::RasterOperationKind::Fill { edges: None, underfill: None, color: [0.2, 0.4, 0.8, 1.], alpha_locked: false,
                texture: layer_core::FillTexture { strength: 1., paper: document.nearest_paper_binding(Some(target)) } } };
        crate::layer_tests::placement::paint_mut(&mut document).operations = Arc::new(vec![operation]);
        let batches = [DabBatch { kind: DabBatchKind::RasterOperation(0), dab_count: 0,
            ..crate::test_support::dab_batch(target, brush_style(&document, &layer_core::default_brush(layer_core::DefaultBrushPreset::GPen), StrokeTool::Brush), damage) }];
        let packet = layer_render::FramePacket { dab_batches: &batches, ..crate::test_support::packet(document.scene(), [128; 2]) };
        prepare(&mut renderer, packet, "fill paper");
    }
    #[test]
    fn a_style_change_the_brush_key_ignores_needs_no_new_preparation() {
        let color = layer_core::color::DocumentColor::default();
        let reference = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut renderer = crate::test_support::staged_renderer(&reference, color);
        let document = Document::new(layer_core::authored::PortableId::random(), 128, 128, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
        renderer.prepare_startup(&document, &brush, false).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        crate::test_support::wait_startup(&mut renderer, deadline, |progress| progress.brush_ready, format_args!("Pencil"));
        brush.opacity *= 0.5;
        assert!(!renderer.startup_needs_update(&document, &brush, false));
        let style = brush_style(&document, &brush, StrokeTool::Brush);
        assert!(!renderer.startup.as_ref().unwrap().strokes.covers(&style));
        let damage = layer_core::Rect { min: layer_core::Point { x: 1., y: 1. }, max: layer_core::Point { x: 12., y: 12. } };
        let batches = [crate::test_support::dab_batch(document.drawing_target().unwrap(), style, damage)];
        let packet = layer_render::FramePacket { dab_batches: &batches, ..crate::test_support::packet(document.scene(), [128; 2]) };
        assert!(renderer.raster_dependencies_ready(packet, None), "the prepared brush pipelines and paper serve the changed opacity");
        let mut renderer = crate::test_support::staged_renderer(&reference, color);
        renderer.shader_idle(false, false);
        let mut blended = layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
        blended.rendering.blend_mode = layer_core::BrushBlendMode::Multiply;
        renderer.prepare_startup(&document, &blended, false).unwrap();
        crate::test_support::wait_startup(&mut renderer, deadline, |progress| progress.brush_ready, format_args!("Pencil Multiply"));
        let fine = layer_render::Dab { center: layer_core::Point { x: 6., y: 6. }, radii: [3.; 2], previous: [3., 3., 1., 0.], ..crate::layer_tests::dab([0.2, 0.3, 0.4, 1.]) };
        let batches = [crate::test_support::dab_batch(document.drawing_target().unwrap(), brush_style(&document, &blended, StrokeTool::Brush), damage)];
        let packet = layer_render::FramePacket { dabs: &[fine], dab_batches: &batches, ..crate::test_support::packet(document.scene(), [128; 2]) };
        assert!(renderer.raster_dependencies_ready(packet, None), "the first fine stroke is ready after preparation");
    }
    #[test]
    fn a_failed_paper_preparation_keeps_the_staged_startup() {
        use layer_core::color::source::{SourceBuilder, SourceChannels, SourceInterpretation};
        let color = layer_core::color::DocumentColor::default();
        let reference = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut renderer = crate::test_support::staged_renderer(&reference, color);
        let mut document = Document::new(layer_core::authored::PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let interpretation = SourceInterpretation { channels: SourceChannels::Gray, depth: layer_core::color::SampleDepth::U8,
            profile: Default::default(), profile_assumed: false };
        let mut builder = SourceBuilder::new([4, 4], interpretation, 1 << 20).unwrap();
        for _ in 0..4 { builder.push_row(&[128; 4]).unwrap(); }
        document.set_paper_texture(Some(layer_core::TextureSource::Image(layer_core::Image::new(Arc::new(builder.finish().unwrap())))));
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
        assert!(renderer.prepare_startup(&document, &brush, false).is_err());
        assert!(renderer.startup.is_some());
        assert!(!renderer.poll_startup().unwrap().complete);
    }
    #[test]
    fn failed_fill_paper_admission_reaches_fallible_submission() {
        use layer_core::color::source::{SourceBuilder, SourceChannels, SourceInterpretation};
        let color = layer_core::color::DocumentColor::default();
        let reference = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut renderer = crate::test_support::staged_renderer(&reference, color);
        let mut document = Document::new(layer_core::authored::PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() }).without_paper().unwrap();
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        renderer.shader_idle(false, false);
        renderer.prepare_startup(&document, &brush, false).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        crate::test_support::wait_startup(&mut renderer, deadline, |progress| progress.brush_ready, format_args!("G-Pen"));
        assert!(renderer.scene_pipelines.pipeline.iter().enumerate().all(|(i,pipeline)| i < 3 || i == 6 || !pipeline.ready()));
        let mut image = SourceBuilder::new([4; 2], SourceInterpretation { channels: SourceChannels::Gray,
            depth: layer_core::color::SampleDepth::U8, profile: Default::default(), profile_assumed: false }, 1 << 20).unwrap();
        for _ in 0..4 { image.push_row(&[128; 4]).unwrap(); }
        let binding = layer_core::paper::PaperBinding { target_offset: [0; 2], surface: Arc::new(layer_core::paper::PaperSurface {
            texture: layer_core::TextureSource::Image(Arc::new(image.finish().unwrap()).into()), mapping: layer_core::Affine64([1., 0., 0., 1., 0., 0.]) }) };
        let target = document.drawing_target().unwrap();
        let before = document.target_raster(target).unwrap().identity();
        let operation = layer_core::RasterOperation { placement: layer_core::Affine::IDENTITY,
            coverage: crate::layer_tests::placement::reveal_all([64; 2], [0; 2]),
            kind: layer_core::RasterOperationKind::Fill { edges: None, underfill: None, color: [0.2, 0.4, 0.8, 1.], alpha_locked: false,
                texture: layer_core::FillTexture { strength: 1., paper: Some(binding) } } };
        let damage = operation.bounds([64; 2]);
        crate::layer_tests::placement::paint_mut(&mut document).operations = Arc::new(vec![operation]);
        let batches = [DabBatch { kind: DabBatchKind::RasterOperation(0), dab_count: 0,
            ..crate::test_support::dab_batch(target, brush_style(&document, &brush, StrokeTool::Brush), damage) }];
        let packet = layer_render::FramePacket { dab_batches: &batches, ..crate::test_support::packet(document.scene(), [64; 2]) };
        while !renderer.raster_dependencies_ready(packet, None) {
            renderer.poll_startup().unwrap();
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(renderer.submit(packet).unwrap_err().to_string().contains("physical size"));
        assert_eq!(document.target_raster(target).unwrap().identity(), before);
    }
    #[test]
    fn fill_selection_prepares_the_resolved_paint_target() {
        use layer_core::authored::*;
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
        for program in ["paper", "solid_color", "gradient_fill"] {
            let mut document = Document::new(PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
            let ink = document.scene().children(None)[0];
            let selected = if program == "paper" { document.bottom_paper().unwrap() } else {
                crate::artwork_sample_tests::insert_effect(&mut document, layer_core::EffectInstance::new(crate::tests::fixture(program).program()), 1)
            };
            document.apply(document.select_occurrence_edit(selected).unwrap()).unwrap();
            assert!(document.working.target.is_none());
            let target = document.drawing_target().unwrap();
            let style = brush_style(&document, &brush, StrokeTool::Brush);
            assert_eq!(style.paper, Some(document.paper_binding(target)), "{program}");
            let key = ShaderBrushKey::new(&document, &brush);
            document.set_paper_texture(layer_core::paper::built_in_paper("rough").unwrap().texture.clone());
            assert!(key != ShaderBrushKey::new(&document, &brush), "{program} tracks the paper used by its drawing target");
            document.artwork.occurrences.get_mut(ink).unwrap().alpha_locked = true;
            assert!(DocumentKey::new(&document).locked);
            assert!(brush_style(&document, &brush, StrokeTool::Brush).alpha_locked);
            let coverage = document.artwork.coverage.next_handle();
            let mask = layer_core::CoverageSnapshot::reveal_all(coverage, [64; 2], [0; 2]);
            document.artwork.coverage.insert(PortableId::random(), mask.source).unwrap();
            document.artwork.occurrences.get_mut(selected).unwrap().mask = Some(mask.use_);
            crate::artwork_sample_tests::refresh(&mut document);
            assert_eq!(document.drawing_target(), Some(SourceTarget::Coverage(coverage)));
            assert!(DocumentKey::new(&document).mask);
            assert!(!DocumentKey::new(&document).locked);
            let style = brush_style(&document, &brush, StrokeTool::Brush);
            assert!(!style.alpha_locked);
            assert_eq!(style.blend_space, layer_core::BlendSpace::Linear);
        }
    }
    #[test]
    fn shader_document_reuses_raster_and_parameter_edits_but_tracks_new_dependencies() {
        let mut doc = Document::new(layer_core::authored::PortableId::random(), 128, 128, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        let key = ShaderDocument::new(&doc);
        let paint = doc.scene().children(None)[0];
        doc.artwork.occurrences.get_mut(paint).unwrap().opacity = 0.5;
        doc.revision += 1;
        assert!(key.matches(&doc));
        doc.working.selection = Some(layer_core::Selection::polygon(vec![
            layer_core::Point { x: 0., y: 0. }, layer_core::Point { x: 64., y: 0. },
            layer_core::Point { x: 0., y: 64. },
        ]).unwrap());
        doc.revision += 1;
        assert!(!key.matches(&doc));
        let key = ShaderDocument::new(&doc);
        doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().size[0] *= 2;
        doc.revision += 1;
        assert!(!key.matches(&doc));
        use layer_core::authored::*;
        let program = layer_core::bundled_effect_catalog().get("curves").unwrap().program();
        let values = layer_core::EffectInstance::new(program.clone()).values;
        let size=doc.composition().size;
        let effect = doc.artwork.effects.insert(PortableId::random(), EffectApplication::new(program,values,size)).unwrap();
        let occurrence = doc.artwork.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Effect(effect), "curves")).unwrap();
        let stack=doc.composition().result;
        doc.artwork.stacks.get_mut(stack).unwrap().entries.insert(0, occurrence);
        crate::artwork_sample_tests::refresh(&mut doc);
        doc.revision += 1;
        let key = ShaderDocument::new(&doc);
        doc.artwork.effects.get_mut(effect).unwrap().values[0] = layer_core::EffectValue::Curve(vec![[0., 0.], [0.5, 0.6], [1., 1.]]);
        doc.revision += 1;
        assert!(key.matches(&doc), "a parameter edit uses the same pipeline");
        doc.artwork.occurrences.get_mut(occurrence).unwrap().visible = false;
        doc.revision += 1;
        assert!(!key.matches(&doc), "visibility changes the fused chains");
        let coverage = doc.artwork.coverage.next_handle();
        let mask = layer_core::CoverageSnapshot::reveal_all(coverage, doc.composition().size, [0; 2]);
        doc.artwork.coverage.insert(PortableId::random(), mask.source).unwrap();
        doc.artwork.occurrences.get_mut(paint).unwrap().mask = Some(mask.use_);
        crate::artwork_sample_tests::refresh(&mut doc);
        doc.revision += 1;
        let key = ShaderDocument::new(&doc);
        doc.working.target = Some(SourceTarget::Coverage(coverage));
        doc.revision += 1;
        assert!(!key.matches(&doc));
    }
    #[test]
    fn shader_document_tracks_reference_axes() {
        let mut doc=Document::new(layer_core::authored::PortableId::random(),128,128,layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
        crate::artwork_sample_tests::insert_effect(&mut doc,layer_core::EffectInstance::new(crate::tests::fixture("gaussian_blur").program()),0);
        let handle=doc.scene().children(None)[0];let effect=doc.scene().effect_handle(handle).unwrap();
        let key=ShaderDocument::new(&doc);
        doc.artwork.effects.get_mut(effect).unwrap().spatial.as_mut().unwrap().mapping.0[4]+=0.25;doc.revision+=1;
        assert!(key.matches(&doc));
        doc.artwork.effects.get_mut(effect).unwrap().spatial.as_mut().unwrap().mapping.0[0]=2.;doc.revision+=1;
        assert!(!key.matches(&doc));let key=ShaderDocument::new(&doc);
        doc.artwork.occurrences.get_mut(handle).unwrap().blend=layer_core::LayerBlend::Multiply;doc.revision+=1;
        assert!(!key.matches(&doc));
    }
    #[test]
    fn dependencies_precede_speculation_and_promotions_compile_once() {
        let compiler = compile::tests::scope(2);
        let batch = compiler.batch();
        let order = Arc::new(Mutex::new(Vec::new()));
        let pipeline = |id| {
            let order = order.clone();
            Deferred::new(move || {
                order.lock().unwrap().push(id);
                id
            })
        };
        let other = pipeline(4);
        let brush = pipeline(3);
        let document = pipeline(2);
        compiler.require([&other], OTHER);
        compiler.require([&brush], OTHER);
        compiler.require([&brush], BRUSH);
        compiler.require([&document], DOCUMENT);
        assert!(order.lock().unwrap().is_empty());
        drop(batch);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while order.lock().unwrap().len() != 3 {
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        compiler.check().unwrap();
        let mut order = order.lock().unwrap().clone();
        assert_eq!(order.pop(), Some(4), "speculation follows every dependency");
        order.sort();
        assert_eq!(order, [2, 3], "each dependency compiles once");
    }
}

#[cfg(test)]
mod gpu_tests {
    use super::*;

    #[test]
    fn context_received_before_startup_is_declared_when_startup_begins() {
        let reference = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut r = crate::test_support::staged_renderer(&reference, Default::default());
        r.startup = None;
        let _batch = r.compilation.batch();
        let document = Document::new(layer_core::PortableId::random(), 64, 64,
            layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
        let context = layer_render::PreparationContext {next:layer_render::PreparationUses {selection_strokes:true,..Default::default()},..Default::default()};
        let mut next = Needs::default();
        let mut selected = layer_core::Selection::empty();
        selected.inverted = true;
        next.brush(&r, &document, &brush, Some(Arc::new(selected)));
        let saved = Needs::saved_picture(&r, document.scene());
        let expected: std::collections::HashSet<_> = [&next, &saved].into_iter().flat_map(|needs| needs.render.iter().map(Deferred::identity)
            .chain(needs.compute.iter().map(Deferred::identity))).collect();
        assert!(!next.compute.is_empty());
        r.shader_idle(true, false);
        r.prepare_context(&document, &brush, context);
        r.startup = Some(Startup::new(r.compilation.clone()).unwrap());
        r.prepare_startup(&document, &brush, false).unwrap();
        assert_eq!(compile::tests::demands(&r.context_compilation, ANTICIPATED), expected);
    }

    #[test]
    fn a_failed_context_recipe_never_fails_startup_even_when_required() {
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        r.startup = Some(Startup::new(r.compilation.clone()).unwrap());
        let recipe = Deferred::new(|| -> () { panic!("optional context recipe failed") });
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            r.context_compilation.blocking(|| { recipe.compile(); });
        }));
        assert!(failed.is_err());
        assert!(recipe.error().is_some());
        r.context_compilation.warm(&recipe, BACKGROUND, r.context_compilation.generation());
        assert!(r.poll_startup().is_ok());
        assert!(!r.compilation.require([&recipe], BRUSH));
        assert!(r.poll_startup().is_ok());
    }
    #[test]
    fn a_failed_brush_kernel_leaves_the_brush_unready_and_the_renderer_working() {
        use crate::frame_demand::{Input, Outstanding};
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let (wake, woken) = mpsc::channel();
        r.set_preparation_wake(Arc::new(move || { let _ = wake.send(()); }));
        let document = Document::new(layer_core::PortableId::random(), 64, 64,
            layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let mut startup = Startup::new(r.compilation.clone()).unwrap();
        startup.brush = Some(ShaderBrushKey::new(&document, &layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil)));
        let batch = r.compilation.batch();
        let rejected = Deferred::pipeline(|_| -> crate::Compilation<wgpu::ComputePipeline> { panic!("brush kernel rejected") });
        startup.require_brush(&[], std::slice::from_ref(&rejected));
        r.startup = Some(startup);
        assert_eq!(r.outstanding_terms(), [("startup", Outstanding::Blocked(Input::Compile))]);
        assert_eq!(r.frame_demand(), layer_render::FrameDemand::Wait);
        while woken.try_recv().is_ok() {}
        drop(batch);
        crate::test_support::wait_until("the brush kernel fails", || rejected.error().map(str::to_owned).ok_or(()));
        woken.recv_timeout(Duration::from_secs(5)).expect("the failure wakes its owner");
        assert!(r.compilation.check().is_ok(), "a failed kernel must not fail the renderer");
        let progress = r.poll_startup().unwrap();
        assert!(!progress.brush_ready && progress.brush_unavailable, "{progress:?}");
        assert_eq!(progress.shaders, 1.0, "a failed kernel counts as done for the launch bar");
        assert_eq!(r.frame_demand(), layer_render::FrameDemand::Wait, "the failed brush waits without spinning");
        let healthy = Deferred::new(|| 3u32);
        assert!(!r.compilation.require([&healthy], BRUSH));
        crate::test_support::wait_until("another kernel compiles", || healthy.ready().then_some(()).ok_or(()));
    }

    #[test]
    fn failed_required_display_recipe_fails_poll_startup() {
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let document = Document::new(layer_core::PortableId::random(), 64, 64,
            layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let mut startup = Startup::new(r.compilation.clone()).unwrap();
        startup.document_key = Some(Arc::new(ShaderDocument::new(&document)));
        let broken = Deferred::pipeline(|_| -> crate::Compilation<wgpu::ComputePipeline> { panic!("display recipe failed") });
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            r.compilation.blocking(|| { broken.compile(); });
        }));
        startup.document.compute.push(broken);
        r.startup = Some(startup);
        let err = r.poll_startup().unwrap_err();
        assert!(err.to_string().contains("display recipe failed"), "{err}");
    }
    #[test]
    fn restore_readiness_admits_the_integer_normalizer_without_the_float_recipe() {
        use layer_core::color::{DocumentColor,SampleDepth,RgbSpace};
        let reference=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut renderer=crate::test_support::staged_renderer(&reference,Default::default());
        let descriptor=DocumentColor {depth:SampleDepth::U16,..Default::default()}.paint_descriptor();
        let blob=Arc::new(layer_core::raster::TileBlob::encode(descriptor,
            &[16384u16,32768,49152,65535].into_iter().flat_map(u16::to_le_bytes).collect::<Vec<_>>().repeat((PAGE_SIZE*PAGE_SIZE) as usize)).unwrap());
        let (entered,entry)=mpsc::channel();let (release,held)=mpsc::channel();
        let compiler=&renderer.startup.as_ref().unwrap().compiler;
        compiler.enqueue(DOCUMENT,move||{let _=entered.send(());let _=held.recv();Ok(())});
        entry.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(renderer.prepare_raster_uploads(&[(blob,RgbSpace::Srgb,RgbSpace::Srgb)]),Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_))));
        assert!(!renderer.scene_pipelines.source.integer.ready());
        assert!(compile::tests::requested(&renderer.compilation,&renderer.scene_pipelines.source.integer,VALIDATION));
        release.send(()).unwrap();
        let compiler=&renderer.startup.as_ref().unwrap().compiler;
        let deadline=std::time::Instant::now()+Duration::from_secs(30);
        while compiler.pending()!=0 {
            renderer.startup.as_ref().unwrap().compiler.check().unwrap();
            assert!(std::time::Instant::now()<deadline);
            std::thread::yield_now();
        }
        compiler.check().unwrap();
        assert!(renderer.scene_pipelines.source.integer.ready());
        assert!(!renderer.scene_pipelines.source.pipeline.ready());
    }
    #[test]
    fn object_only_startup_prepares_sampling_and_source_recipes_before_canvas_readiness() {
        let reference=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        for icc in [false,true] {
            let document=object_document(icc);
            let mut renderer=crate::test_support::staged_renderer(&reference,document.composition().color);
            assert!(!renderer.scene_pipelines.source.pipeline.ready());
            assert!(renderer.scene_pipelines.objects.pipelines().into_iter().all(|p|!p.ready()));
            assert!(renderer.moving_images.pipelines(&renderer.device).into_iter().all(|p|!p.ready()));
            renderer.prepare_startup(&document,&layer_core::default_brush(layer_core::DefaultBrushPreset::GPen),false).unwrap();
            let deadline=std::time::Instant::now()+Duration::from_secs(30);
            crate::test_support::wait_startup(&mut renderer,deadline,|progress|progress.canvas_ready,
                format_args!("object-only startup timed out, ICC={icc}"));
            assert!(renderer.scene_pipelines.source.pipeline.ready());
            assert!(renderer.scene_pipelines.objects.pipelines().into_iter().all(|p| p.ready()));
            assert!(renderer.moving_images.pipelines(&renderer.device).into_iter().all(|p| p.ready()));
            let mut encoder=crate::submission::CommandEncoder::new(&renderer.device,&Default::default());
            let source=document.artwork.objects.iter().next().unwrap().2.image.clone();
            let request=crate::object_image_mips::MovingRequest {id:source.id(),source:source.storage().clone(),level:1,nearest:false,bounds:crate::PixelRect::full(source.extent),format:crate::object_image_mips::MovingImages::format(crate::display_precision::DisplayPrecision::for_scene(document.scene(), false)),rank:0};
            let mut images=std::mem::take(&mut renderer.moving_images);
            let plan=images.plan(&renderer,std::slice::from_ref(&request),u64::MAX,&mut encoder);
            assert!(plan.is_ok());
            assert!(images.pipelines(&renderer.device).into_iter().all(|p| p.ready()),
                "first source context keeps the startup-prepared reduction recipes");
            renderer.moving_images=images;
            encoder.submit(&renderer.queue);
        }
        drop(reference);
        finish_shader_compiler_shutdown();
    }
    #[test]
    fn native_publication_pipelines_follow_canvas_and_gate_brush() {
        let color = layer_core::color::DocumentColor::default();
        let reference = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut renderer = crate::test_support::staged_renderer(&reference, color);
        assert!(renderer.scene_pipelines.pipeline.iter().all(|p| !p.ready()));
        assert!(
            renderer
                .native_edit
                .as_ref()
                .unwrap()
                .pipelines()
                .all(|p| !p.ready())
        );
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        let style = layer_render::DabStyle::for_brush(&brush, StrokeTool::Brush);
        let plan = BrushPassPlan::for_style(&style);
        assert!(!renderer.pipelines.dry_material.selected_kernel(&style, plan.material, plan.coverage, 0).ready());
        let mut document = Document::new(layer_core::authored::PortableId::random(), 128, 128, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        renderer.shader_idle(false, false);
        renderer.prepare_startup(&document, &brush, false).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        crate::test_support::wait_startup(&mut renderer, deadline, |progress| progress.brush_ready, format_args!("Native brush compilation timed out"));
        assert!(renderer.scene_pipelines.source.pipeline.ready(), "native paint restore and Undo require decoded tiles before painting is ready");
        let display = renderer.display_pipelines.as_ref().expect("native canvas display pipelines must exist before input");
        assert!(display.reduce.ready() && display.fused_reduce.ready(),
            "native display hierarchy must not compile mip pipelines on a ready canvas frame");
        let mut recolored = brush.clone();
        recolored.color_rgba_linear = [8., 0.25, 0.5, 1.];
        assert!(!renderer.startup_needs_update(&document, &recolored, false));
        assert!(renderer.poll_startup().unwrap().brush_ready);
        assert!(renderer.scene_pipelines.for_scene(&renderer,document.scene(),&[]).all(|p| p.ready()));
        assert!(renderer.scene_pipelines.pipeline.iter().enumerate().all(|(i,pipeline)| i < 3 || i == 6 || !pipeline.ready()));
        let target = document.drawing_target().unwrap();
        let paper = document.nearest_paper_binding(Some(target)).unwrap();
        for texture in [layer_core::FillTexture { strength: 0., paper: Some(paper) },
            layer_core::FillTexture { strength: 1., paper: None }] {
            let operation = layer_core::RasterOperation { placement: layer_core::Affine::IDENTITY,
                coverage: crate::layer_tests::placement::reveal_all([128; 2], [0; 2]),
                kind: layer_core::RasterOperationKind::Fill { edges: None, underfill: None, color: [0.2, 0.4, 0.8, 1.], alpha_locked: false, texture } };
            let damage = operation.bounds([128; 2]);
            crate::layer_tests::placement::paint_mut(&mut document).operations = Arc::new(vec![operation]);
            document.revision += 1;
            renderer.prepare_startup(&document, &brush, false).unwrap();
            let batches = [DabBatch { kind: DabBatchKind::RasterOperation(0), dab_count: 0,
                ..crate::test_support::dab_batch(target, brush_style(&document, &brush, StrokeTool::Brush), damage) }];
            let packet = layer_render::FramePacket { dab_batches: &batches, ..crate::test_support::packet(document.scene(), [128; 2]) };
            while !renderer.raster_dependencies_ready(packet, None) {
                renderer.poll_startup().unwrap();
                assert!(std::time::Instant::now() < deadline, "flat fill dependencies must prepare without optional compilation");
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(renderer.scene_pipelines.for_scene(&renderer,document.scene(),&[]).all(|pipeline| pipeline.ready()));
            assert!(renderer.scene_pipelines.pipeline[3].ready(), "flat fills must prepare their operation family before submission");
            assert!(renderer.scene_pipelines.pipeline.iter().enumerate().all(|(i,pipeline)| i < 4 || i == 6 || !pipeline.ready()), "flat fills must not prepare other operation families");
        }
        crate::layer_tests::placement::paint_mut(&mut document).operations = Arc::default();
        document.revision += 1;
        assert!(
            renderer
                .native_edit
                .as_ref()
                .unwrap()
                .required_pipelines(document.composition().color.depth)
                .all(|p| p.ready())
        );
        for coverage in [false, true] {
            assert!(renderer.pipelines.dry_material
                .selected_kernel(&layer_render::DabStyle::for_brush(&brush, StrokeTool::Brush), MaterialOperation::Coverage, coverage,0).ready(),
                "G-Pen commit and prediction kernels must be ready before input is enabled");
        }
        let unselected = [layer_core::DefaultBrushPreset::WetRound,
            layer_core::DefaultBrushPreset::CloneStamp, layer_core::DefaultBrushPreset::LiquifyPush]
            .map(|preset| {
                let brush = layer_core::default_brush(preset);
                let tools = [StrokeTool::Brush, StrokeTool::Eraser].map(|tool| {
                    let style = layer_render::DabStyle { blend_space: document.composition().blend,
                        ..layer_render::DabStyle::for_brush(&brush, tool) };
                    let mut required = Needs::default();
                    required.style(&renderer, &style, dry_material::Reach::of(&brush), false, true);
                    required
                });
                assert!(tools.iter().all(|required| !required.ready()), "unselected {preset:?} must begin cold");
                (preset, tools)
            });
        renderer.shader_idle(true, false);
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        crate::test_support::wait_startup(&mut renderer, deadline, |progress| progress.complete, format_args!("Startup compilation timed out"));
        assert!(renderer.scene_pipelines.pipeline.iter().enumerate().all(|(i,pipeline)| i < 4 || i == 6 || !pipeline.ready()), "unused operation families must remain cold after idle startup");
        for (preset, tools) in &unselected {
            assert!(tools.iter().all(|required| !required.ready()), "unselected {preset:?} must remain cold after idle startup");
        }
        let transforms = renderer.transforms.as_ref().unwrap();
        assert!(transforms.pipelines().into_iter().chain(transforms.mesh_pipelines()).all(|p| !p.ready())
            && transforms.display_pipelines().into_iter().all(|p| !p.ready()),
            "unselected transforms and warps must remain cold after idle startup");
        renderer.shader_idle(false, false);
        for (preset, [painting, erasing]) in &unselected {
            renderer.prepare_startup(&document, &layer_core::default_brush(*preset), false).unwrap();
            crate::test_support::wait_startup(&mut renderer, deadline, |progress| progress.brush_ready,
                format_args!("{preset:?} demand compilation timed out"));
            assert!(painting.ready(), "{preset:?} painting must be ready before input");
            let compiler = &renderer.compilation;
            assert!(erasing.render.iter().all(|r| r.ready() || crate::compile::tests::requested(compiler, r, OTHER))
                && erasing.compute.iter().all(|r| r.ready() || crate::compile::tests::requested(compiler, r, OTHER)),
                "{preset:?} physical eraser compiles after the selected brush");
        }
        for (preset, _) in &unselected {
            renderer.prepare_startup(&document, &layer_core::default_brush(*preset), false).unwrap();
            assert!(renderer.poll_startup().unwrap().brush_ready, "revisiting {preset:?} must reuse its prepared dependencies");
        }
        let target = document.scene().targets().find(|target| matches!(target, SourceTarget::Paint(_))).unwrap();
        renderer.prepare_retouch_sources(Some(&layer_render::RetouchPreparation {execution:layer_core::BrushExecution::Clone,
            target, retouch: Default::default(), points: Vec::new(),
        }));
        crate::test_support::wait_startup(&mut renderer, deadline, |progress| progress.brush_ready,
            format_args!("Retouch source demand compilation timed out"));
        let retouch = renderer.retouch_sources();
        let pipelines = renderer.retouch_pipelines();
        assert!(Arc::ptr_eq(&pipelines, &renderer.retouch_pipelines()));
        let (render, compute) = retouch.pipelines();
        assert!(render.iter().all(|p| p.ready()) && compute.iter().all(|p| p.ready()));
        drop(retouch);
        let (render, compute) = renderer.retouch_sources().pipelines();
        assert!(render.iter().all(|p| p.ready()) && compute.iter().all(|p| p.ready()), "releasing retouch pixels retains its shaders");
        renderer.prepare_startup(&document, &brush, false).unwrap();
        assert!(renderer.regions.as_ref().is_none_or(|regions| regions.flood.pipelines().all(|p| !p.ready())),
            "unused region recipes must remain uncompiled");
        assert!(renderer.startup_needs_update(&document, &brush, true),
            "demand readiness continues after initial completion");
        renderer.prepare_startup(&document, &brush, true).unwrap();
        crate::test_support::wait_startup(&mut renderer, deadline, |progress| progress.brush_ready,
            format_args!("Transform demand compilation timed out"));
        let transforms = renderer.transforms.as_ref().unwrap();
        assert!(transforms.pipelines().into_iter().all(|p| p.ready())
            && transforms.display_pipelines().into_iter().all(|p| p.ready()),
            "a demanded transform must be ready before drawing");
        assert!(transforms.mesh_pipelines().into_iter().all(|p| !p.ready()),
            "ordinary transforms must not prepare unused warp meshes");
        let meshes = transforms.mesh_pipelines();
        let target = document.scene().targets().find(|target| matches!(target, SourceTarget::Paint(_))).unwrap();
        let mesh = layer_core::MeshMap::identity(layer_core::Rect::from_extent([128; 2]), [3, 3]).unwrap()
            .move_node(1, layer_core::Point { x: 0., y: 40. }).unwrap();
        let warp = layer_render::TransformPreview::single(1, false, target, None,
            layer_core::ImageTransform { placement: layer_core::LayerPlacement { mesh: Some(Arc::new(mesh)),
                ..Default::default() }, ..Default::default() });
        let packet = || crate::test_support::packet(document.scene(), [128; 2]);
        assert!(!renderer.raster_dependencies_ready(packet(), Some(&warp)), "first warp use must wait for its cold dependencies");
        crate::test_support::wait_startup(&mut renderer, deadline, |_| meshes.iter().all(|p| p.ready()),
            format_args!("Warp mesh demand compilation timed out"));
        while !renderer.raster_dependencies_ready(packet(), Some(&warp)) {
            renderer.poll_startup().unwrap();
            assert!(std::time::Instant::now() < deadline, "Warp preview preparation timed out");
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(meshes.iter().all(|p| p.ready()), "prepared warp dependencies must be reused");
        assert!(renderer.scene_pipelines.resample.mesh(wgpu::TextureFormat::Rgba32Float)[..4].iter().all(|p| !p.ready())
            && renderer.scene_pipelines.fine_resample.mesh(wgpu::TextureFormat::Rgba32Float).iter().all(|p| !p.ready()),
            "a native warp must not prepare unused display resampling");
        renderer.prepare_startup(&document, &brush, false).unwrap();
        assert!(renderer.poll_startup().unwrap().brush_ready, "cached dependencies resume immediately");
        renderer.prepare_startup(&document, &brush, true).unwrap();
        assert!(renderer.poll_startup().unwrap().brush_ready, "revisiting the transform must reuse its prepared dependencies");
    }

    #[test]
    fn transform_display_frames_prepare_only_the_resample_entries_they_draw() {
        let extent = [512; 2];
        let reference = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut renderer = crate::test_support::staged_renderer(&reference, Default::default());
        let mut document = crate::layer_tests::placement::paint_document(extent, "Display transform");
        crate::layer_tests::placement::set_source(&mut document,
            layer_core::color::source::rgba8_source(extent, |_, _| [127, 63, 191, 255]));
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        renderer.prepare_startup(&document, &brush, true).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        crate::test_support::wait_startup(&mut renderer, deadline, |progress| progress.brush_ready,
            format_args!("Transform startup timed out"));
        let cold = |renderer: &WgpuRasterizer| {
            assert!(renderer.scene_pipelines.resample.mesh(wgpu::TextureFormat::Rgba32Float)[..4].iter().all(|p| !p.ready()));
            assert!(renderer.scene_pipelines.fine_resample.mesh(wgpu::TextureFormat::Rgba32Float).iter().all(|p| !p.ready()));
        };
        cold(&renderer);
        assert!(renderer.scene_pipelines.resample.mesh(wgpu::TextureFormat::Rgba32Float)[4..].iter().all(|p| p.ready()));
        let mut packet = crate::test_support::packet(document.scene(), extent);
        packet.view = layer_render::ViewState { width_px: 128, height_px: 128,
            document_to_surface: [0.25, 0., 0., 0.25, 0., 0.] };
        let mut preview = layer_render::TransformPreview::single(1, true,
            crate::layer_tests::placement::target(&document), None,
            layer_core::ImageTransform::affine(layer_core::Affine::translation(layer_core::Point { x: 1.25, y: 0.5 })));
        renderer.set_transform_preview(Some(&preview)).unwrap();
        let request = scene::scale::request(&renderer, packet).unwrap();
        assert!(request.plan.level > 0);
        assert!(matches!(request.evaluation, scene::scale::Evaluation::Display));
        while !renderer.raster_dependencies_ready(packet, Some(&preview)) {
            renderer.poll_startup().unwrap();
            assert!(std::time::Instant::now() < deadline, "Display transform preparation timed out");
            std::thread::sleep(Duration::from_millis(1));
        }
        crate::test_support::submit_published(&mut renderer, packet);
        cold(&renderer);
        assert!(matches!(renderer.scale_display.as_ref().unwrap().evaluation, scene::scale::Evaluation::Display));
        let previous = preview.targets[0].drawn(preview.moving).into_owned();
        let mesh = layer_core::MeshMap::identity(layer_core::Rect::from_extent(extent), [3, 3]).unwrap()
            .move_node(1, layer_core::Point { x: 0., y: 40. }).unwrap();
        preview.targets[0].transform.placement = layer_core::LayerPlacement { mesh: Some(Arc::new(mesh)), ..Default::default() };
        renderer.set_transform_preview(Some(&preview)).unwrap();
        let mut required = Needs::default();
        let transforms = renderer.transforms.as_ref().unwrap();
        transforms.require_frame(&renderer, packet, Some(&preview), &mut required);
        let pass = transforms.placement_pass(false);
        let identity = pass.render_pipeline(&Default::default(), pixel_transform::PREVIEW_TAPS);
        let drawn = preview.targets[0].drawn(preview.moving);
        let mut expected: Vec<_> = [
            pass.render_pipeline(&previous, pixel_transform::exact_taps(&previous).min(pixel_transform::PREVIEW_TAPS)),
            identity.clone(),
            pass.render_pipeline(&drawn, pixel_transform::exact_taps(&drawn).min(pixel_transform::PREVIEW_TAPS)),
            identity,
        ].into_iter().chain(transforms.mesh_pipelines()).map(|pipeline| pipeline.identity()).collect();
        let mut actual: Vec<_> = required.render.iter().map(Deferred::identity).collect();
        expected.sort_unstable(); actual.sort_unstable();
        assert_eq!(actual, expected);
        assert!(!renderer.prepare_transform_preview(packet, Some(&preview)), "cold warp resampling must defer preparation");
        while !renderer.raster_dependencies_ready(packet, Some(&preview)) {
            renderer.poll_startup().unwrap();
            assert!(std::time::Instant::now() < deadline, "Warp display preparation timed out");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(renderer.scene_pipelines.resample.mesh(wgpu::TextureFormat::Rgba32Float).iter().all(|p| p.ready()));
        assert!(renderer.scene_pipelines.fine_resample.mesh(wgpu::TextureFormat::Rgba32Float).iter().all(|p| !p.ready()));
        crate::test_support::submit_published(&mut renderer, packet);
        assert!(renderer.scene_pipelines.fine_resample.mesh(wgpu::TextureFormat::Rgba32Float).iter().all(|p| !p.ready()));
    }

    #[test]
    fn a_display_warp_held_on_its_resample_entries_sleeps_on_their_compile_and_draws_once_woken() {
        use crate::frame_demand::{Input, Outstanding};
        use layer_render::{CanvasRenderer, FrameDemand, SubmissionTurn};
        let extent = [512; 2];
        let reference = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut renderer = crate::test_support::staged_renderer(&reference, Default::default());
        let (signal, woken) = std::sync::mpsc::channel();
        renderer.set_preparation_wake(Arc::new(move || { let _ = signal.send(()); }));
        let mut document = crate::layer_tests::placement::paint_document(extent, "Held warp");
        crate::layer_tests::placement::set_source(&mut document,
            layer_core::color::source::rgba8_source(extent, |_, _| [127, 63, 191, 255]));
        renderer.prepare_startup(&document, &layer_core::default_brush(layer_core::DefaultBrushPreset::GPen), true).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        crate::test_support::wait_startup(&mut renderer, deadline, |progress| progress.brush_ready,
            format_args!("Transform startup timed out"));
        let mut packet = crate::test_support::packet(document.scene(), extent);
        packet.view = layer_render::ViewState { width_px: 128, height_px: 128,
            document_to_surface: [0.25, 0., 0., 0.25, 0., 0.] };
        let mut preview = layer_render::TransformPreview::single(1, true,
            crate::layer_tests::placement::target(&document), None,
            layer_core::ImageTransform::affine(layer_core::Affine::translation(layer_core::Point { x: 1.25, y: 0.5 })));
        renderer.set_transform_preview(Some(&preview)).unwrap();
        while !renderer.raster_dependencies_ready(packet, Some(&preview)) {
            renderer.poll_startup().unwrap();
            assert!(std::time::Instant::now() < deadline, "Display transform preparation timed out");
            std::thread::sleep(Duration::from_millis(1));
        }
        crate::test_support::submit_published(&mut renderer, packet);
        let mesh = layer_core::MeshMap::identity(layer_core::Rect::from_extent(extent), [3, 3]).unwrap()
            .move_node(1, layer_core::Point { x: 0., y: 40. }).unwrap();
        preview.targets[0].transform.placement = layer_core::LayerPlacement { mesh: Some(Arc::new(mesh)), ..Default::default() };
        renderer.set_transform_preview(Some(&preview)).unwrap();
        let mut placement = Needs::default();
        renderer.transforms.as_ref().unwrap().require_frame(&renderer, packet, Some(&preview), &mut placement);
        pollster::block_on(placement.prepare(&renderer.compilation)).unwrap();
        renderer.wait_idle().unwrap();
        let warp = |renderer: &WgpuRasterizer| renderer.scene_pipelines.resample.mesh(wgpu::TextureFormat::Rgba32Float)[..4].iter().all(Deferred::ready);
        assert!(!warp(&renderer), "the warp's resample entries start cold");
        let paused = renderer.compilation.batch();
        assert!(matches!(renderer.submission_turn(packet, Some(&preview)), SubmissionTurn::Held), "a warp whose resample entries are cold holds its frame");
        assert!(renderer.outstanding_terms().contains(&("held frame", Outstanding::Blocked(Input::Compile))),
            "the held warp sleeps on the compile of its resample entries: {:?}", renderer.outstanding_terms());
        assert_ne!(renderer.frame_demand(), FrameDemand::Work, "a warp waiting on its compile asks for no frame");
        drop(paused);
        let submissions = renderer.metrics.submissions;
        loop {
            while renderer.frame_demand() != FrameDemand::Work {
                assert!(woken.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())).is_ok(),
                    "the compile that held the warp never asked for its frame: {:?}", renderer.outstanding_terms());
            }
            renderer.poll_pending(packet.view).unwrap();
            if let std::task::Poll::Ready(result) = renderer.submit_when_ready(packet, Some(&preview)) { break result.unwrap(); }
        }
        assert!(warp(&renderer) && renderer.metrics.submissions > submissions, "the woken warp draws its frame");
    }

    #[test]
    fn cold_preview_prepares_the_drawn_filter_without_unused_planes() {
        let reference = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut renderer = crate::test_support::staged_renderer(&reference, Default::default());
        renderer.shader_idle(false, false);
        let document = Document::new(layer_core::authored::PortableId::random(), 128, 128, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        renderer.prepare_startup(&document, &brush, false).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        crate::test_support::wait_startup(&mut renderer, deadline, |progress| progress.brush_ready, format_args!("Transform preparation timed out"));
        let target = document.scene().targets().find(|target| matches!(target, SourceTarget::Paint(_))).unwrap();
        let mut preview = layer_render::TransformPreview::single(1, true, target, None,
            layer_core::ImageTransform { placement: layer_core::LayerPlacement { interpolation: layer_core::Interpolation::Bicubic,
                ..layer_core::LayerPlacement::from_affine(layer_core::Affine::translation(layer_core::Point { x: 0.25, y: 0.5 })) }, ..Default::default() });
        preview.moving = false;
        let mut required = Needs::default();
        renderer.transforms.as_ref().unwrap().require_frame(&renderer, crate::test_support::packet(document.scene(), [128; 2]), Some(&preview), &mut required);
        assert_eq!(required.render.len(), 2);
        let exact = required.render[0].clone();
        let identity = renderer.transforms.as_ref().unwrap().placement_pass(false).render_pipeline(&Default::default(), pixel_transform::PREVIEW_TAPS);
        assert_eq!(required.render[1].identity(), identity.identity());
        assert_ne!(exact.identity(), identity.identity());
        assert!(!exact.ready());
        for moving in [true, false] {
            preview.moving = moving;
            assert!(!renderer.raster_dependencies_ready(crate::test_support::packet(document.scene(), [128; 2]), Some(&preview)));
            while !renderer.raster_dependencies_ready(crate::test_support::packet(document.scene(), [128; 2]), Some(&preview)) {
                renderer.poll_startup().unwrap();
                assert!(std::time::Instant::now() < deadline, "Preview preparation timed out");
                std::thread::sleep(Duration::from_millis(2));
            }
            assert_eq!(exact.ready(), !moving);
            let mut required = Needs::default();
            renderer.transforms.as_ref().unwrap().require_frame(&renderer, crate::test_support::packet(document.scene(), [128; 2]), Some(&preview), &mut required);
            assert_eq!(required.render.len(), 2);
            assert_eq!(required.render[1].identity(), identity.identity());
        }
        preview.targets[0].transform.placement.outer.0[2] += 12.;
        assert!(renderer.raster_dependencies_ready(crate::test_support::packet(document.scene(), [128; 2]), Some(&preview)), "numeric edits reuse the prepared variant");
    }

    #[test]
    fn edged_brushes_in_perceptual_documents_compile_their_deposit_before_pen_down() {
        let color = layer_core::color::DocumentColor::default();
        let reference = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut renderer = crate::test_support::staged_renderer(&reference, color);
        let mut document = Document::new(layer_core::authored::PortableId::random(), 128, 128, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        document.artwork.compositions.get_mut(document.artwork.root).unwrap().blend=layer_core::BlendSpace::Perceptual;
        let mirror=layer_core::RulerGeometry::Symmetry {center:layer_core::Point {x:64.,y:64.},end:layer_core::Point {x:64.,y:0.},mode:layer_core::SymmetryMode::Mirror,sections:2};
        for preset in [layer_core::DefaultBrushPreset::TransparentGlaze,layer_core::DefaultBrushPreset::Pencil,
            layer_core::DefaultBrushPreset::Charcoal,layer_core::DefaultBrushPreset::PastelBlock] {
            let mut brush=layer_core::default_brush(preset);
            if preset==layer_core::DefaultBrushPreset::TransparentGlaze {
                brush.rendering.accumulation=BrushAccumulation::Flow;
                brush.rendering.wet_edge=0.5;
            }
            renderer.prepare_startup(&document,&brush,false).unwrap();
            let deadline=std::time::Instant::now()+Duration::from_secs(30);
            crate::test_support::wait_startup(&mut renderer,deadline,|progress|progress.brush_ready,format_args!("{preset:?} compilation timed out"));
            let style=layer_render::DabStyle {blend_space:document.composition().blend,..layer_render::DabStyle::for_brush(&brush,StrokeTool::Brush)};
            let plan=BrushPassPlan::for_style(&style);
            assert_eq!(plan.material, MaterialOperation::Deposit);
            let p=&renderer.pipelines.dry_material;
            for extra in dry_material::Reach::of(&brush).required_variants(&style) {
                assert!(p.selected_kernel(&style,plan.material,plan.coverage,extra).ready(),"{preset:?} commit variant {extra:#x} is ready");
                assert!(p.selected_kernel(&style,plan.material,false,extra).ready(),"{preset:?} prediction variant {extra:#x} is ready");
            }
            assert!(p.gather_kernel().ready(),"{preset:?} display input gather is ready");
            if brush.contact.is_some_and(|c|c.dry.is_some()) {
                assert!(p.copy_kernel(false).ready());
            }
            if preset==layer_core::DefaultBrushPreset::Charcoal {
                let mirrored=layer_render::DabStyle {symmetry:Some(layer_render::DabSymmetry {guide:mirror.symmetry().unwrap(),placed:true}),..style.clone()};
                let ready=|r:&WgpuRasterizer,style:&layer_render::DabStyle| dry_material::Reach::of(&brush).required_variants(style)
                    .all(|extra|r.pipelines.dry_material.selected_kernel(style,plan.material,plan.coverage,extra).ready());
                assert!(!ready(&renderer,&mirrored),"painting without a guide leaves the mirrored recipes alone");
                let plain=document.clone();
                document.apply(document.ruler_edit(vec![layer_core::Ruler::new(layer_core::authored::PortableId::random(),mirror)]).unwrap()).unwrap();
                assert!(renderer.startup_needs_update(&document,&brush,false),"a new guide readies the brush again");
                let mut guided=crate::test_support::staged_renderer(&reference,color);
                guided.prepare_startup(&document,&brush,false).unwrap();
                crate::test_support::wait_startup(&mut guided,deadline,|progress|progress.brush_ready,format_args!("mirrored {preset:?} compilation timed out"));
                assert!(ready(&guided,&mirrored) && ready(&guided,&style),"a guide readies the brush for both settings of Snap before pen down");
                document=plain;
            }
        }
    }

    #[test]
    fn dry_preview_completions_use_the_ready_committed_kernel() {
        use dry_material::{AGGREGATE, COMPLETION, FINE_TIP};
        let color = Default::default();
        let reference = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut r = crate::test_support::staged_renderer(&reference, color);
        let doc = Document::new(
            layer_core::PortableId::random(),
            128,
            128,
            layer_core::DocumentNames {
                paint: "Ink".into(),
                paper: "Paper".into(),
            },
        );
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
        let style = brush_style(&doc, &brush, StrokeTool::Brush);
        let completion = r
            .pipelines
            .dry_material
            .selected_kernel(
                &style,
                MaterialOperation::Deposit,
                false,
                AGGREGATE | FINE_TIP | COMPLETION,
            )
            .clone();
        r.shader_idle(false, false);
        r.prepare_startup(&doc, &brush, false).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        crate::test_support::wait_startup(
            &mut r,
            deadline,
            |p| p.brush_ready,
            format_args!("Pencil dependencies"),
        );
        assert!(completion.ready());
        let body = Dab {
            radii: [3.; 2],
            previous: [3., 3., 1., 0.],
            motion: [4., 0.],
            contact: [0.7, 0., 0., 0.],
            previous_contact: [0.7, 0., 0., 0.],
            ..crate::layer_tests::dab([0.1, 0.1, 0.1, 1.])
        };
        let end = body.completion([-1., 0.], [0.; 2], 1.);
        let mut batch = crate::test_support::dab_batch(
            doc.working.target.unwrap(),
            style,
            layer_core::Rect::from_extent([128; 2]),
        );
        batch.kind = DabBatchKind::Preview;
        batch.dab_count = 2;
        let dabs = [body, end];
        r.submit(FramePacket {
            dabs: &dabs,
            dab_batches: &[batch],
            ..crate::test_support::packet(doc.scene(), [128; 2])
        })
        .unwrap();
        assert_eq!(
            r.artwork_frame.as_ref().unwrap().packet([128; 2]).dabs,
            dabs
        );
    }

    #[test]
    fn dry_brushes_require_one_kernel_per_tip_class() {
        use dry_material::{AGGREGATE,COMPLETION,FINE_TIP,Reach};
        use layer_core::DefaultBrushPreset::{Pencil,PointyPencil,Charcoal,Chalk,PastelBlock};
        let r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        for preset in [Pencil,PointyPencil,Charcoal,Chalk,PastelBlock] {
            for diameter in [9.,36.,300.] {
                let mut brush=layer_core::default_brush(preset);
                brush.diameter=diameter;
                let style=layer_render::DabStyle::for_brush(&brush,StrokeTool::Brush);
                let corner=brush.contact.unwrap().dry.unwrap().corner;
                let tip=if corner==0. {FINE_TIP} else {0};
                let coarse=corner>0. || brush.conservative_minor_radius()>=dry_material::FINE_TIP_RADIUS;
                let base=AGGREGATE|COMPLETION;
                let classes=[(tip!=0).then_some(base|FINE_TIP),(tip==0 || coarse).then_some(base)].into_iter().flatten().collect::<Vec<_>>();
                let reach=Reach::of(&brush);
                assert_eq!(reach.required_variants(&style).collect::<Vec<_>>(),classes,"{preset:?} {diameter}");
                let mut required=Needs::default();
                required.style(&r,&style,reach,false,true);
                let plan=BrushPassPlan::for_style(&style);
                let copies=if r.pipelines.dry_material.in_place() {1+usize::from(plan.coverage)} else {usize::from(plan.material==MaterialOperation::Deposit)};
                let auxiliary=usize::from(dry_material::reduced_preview_eligible(&style))+copies;
                assert_eq!(required.compute.len(),auxiliary+classes.len()*(1+usize::from(plan.coverage)),"{preset:?} {diameter}: one kernel per tip class and entry");
                let dabs=[crate::layer_tests::dab([0.1,0.2,0.3,1.]),crate::layer_tests::dab([0.4,0.5,0.6,1.])];
                let coarse_dabs=[AGGREGATE,0].into_iter().flat_map(|pigment|[(tip!=0).then_some(pigment|FINE_TIP|COMPLETION),Some(pigment|COMPLETION)]).flatten().collect::<Vec<_>>();
                assert_eq!(Reach::of_dabs(&dabs).required_variants(&style).collect::<Vec<_>>(),coarse_dabs,"{preset:?}: one kernel per pigment and tip class");
            }
        }
    }

    #[test]
    fn the_selected_brush_is_ready_before_the_physical_eraser_compiles() {
        let color=Default::default();let reference=WgpuRasterizer::new_native_headless(color).unwrap();
        let mut r=crate::test_support::staged_renderer(&reference,color);
        let document=Document::new(layer_core::PortableId::random(),64,64,
            layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
        let brush=layer_core::default_brush(layer_core::DefaultBrushPreset::WatercolorWash);
        let [painting,erasing]=[StrokeTool::Brush,StrokeTool::Eraser].map(|tool| {
            let mut needs=Needs::default();
            needs.style(&r,&brush_style(&document,&brush,tool),dry_material::Reach::of(&brush),false,true);
            needs
        });
        let ids=|needs:&Needs| needs.render.iter().map(Deferred::identity).chain(needs.compute.iter().map(Deferred::identity)).collect::<Vec<_>>();
        let painted=ids(&painting);
        let eraser_only:Vec<_>=erasing.compute.iter().filter(|recipe| !painted.contains(&recipe.identity())).collect();
        assert!(!eraser_only.is_empty(),"the Watercolor eraser stamps with kernels of its own");
        r.shader_idle(false,false);r.prepare_startup(&document,&brush,false).unwrap();
        let deadline=std::time::Instant::now()+Duration::from_secs(60);
        crate::test_support::wait_startup(&mut r,deadline,|p|p.brush_ready,format_args!("Watercolor readiness"));
        let queued_after=eraser_only.iter().all(|recipe| !recipe.ready()
            && crate::compile::tests::requested(&r.compilation,*recipe,OTHER)
            && !crate::compile::tests::requested(&r.compilation,*recipe,BRUSH));
        r.shader_idle(true,true);
        while !eraser_only.iter().all(|recipe| recipe.ready()) {
            r.poll_startup().unwrap();
            assert!(std::time::Instant::now()<deadline,"the physical eraser compiles once the host is idle");
            std::thread::sleep(Duration::from_millis(1));
        }
        drop(r);drop(reference);finish_shader_compiler_shutdown();
        assert!(queued_after,"input waits only for the selected brush; the physical eraser compiles after it");
    }

    #[test]
    fn choosing_a_selection_tool_warms_pencil_without_changing_readiness() {
        let color=Default::default();let reference=WgpuRasterizer::new_native_headless(color).unwrap();
        let mut r=crate::test_support::staged_renderer(&reference,color);
        let mut document=Document::new(layer_core::PortableId::random(),64,64,
            layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
        let brush=layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
        let selection=Arc::new(layer_core::Selection::polygon(vec![layer_core::Point{x:0.,y:0.},
            layer_core::Point{x:64.,y:0.},layer_core::Point{x:0.,y:64.}]).unwrap());
        let mut required=Needs::default();
        for tool in [StrokeTool::Brush,StrokeTool::Eraser] {
            let style=layer_render::DabStyle {selection:Some(selection.clone()),..brush_style(&document,&brush,tool)};
            required.style(&r,&style,dry_material::Reach::of(&brush),false,true);
        }
        r.shader_idle(true,false);r.prepare_startup(&document,&brush,false).unwrap();
        let deadline=std::time::Instant::now()+Duration::from_secs(60);
        crate::test_support::wait_startup(&mut r,deadline,|p|p.complete,format_args!("initial Pencil readiness"));
        assert!(!required.ready(),"Pencil starts without its selection kernels");
        let generation=r.compilation.generation();
        layer_render::CanvasRenderer::prepare_context(&mut r,&document,&brush,layer_render::PreparationContext {next:layer_render::PreparationUses {selection_strokes:true,..Default::default()},..Default::default()});
        assert!(!r.startup_needs_update(&document,&brush,false));
        assert!(r.startup.as_ref().unwrap().brush_ready && r.startup.as_ref().unwrap().finished);
        assert_eq!(r.compilation.generation(),generation);
        assert_eq!(r.startup.as_ref().unwrap().compiler.pending(),0);
        let (drained,done)=mpsc::channel();
        r.compilation.enqueue(BACKGROUND,move||{drained.send(()).unwrap();Ok(())});
        r.shader_idle(true,true);
        crate::test_support::wait_startup(&mut r,deadline,|p|p.brush_ready && done.try_recv().is_ok(),format_args!("selection brush background work"));
        assert!(required.ready(),"choosing a selection tool prepares both Pencil strokes before selection commit");
        document.working.selection=Some((*selection).clone());document.revision+=1;
        r.shader_idle(false,false);r.prepare_startup(&document,&brush,false).unwrap();
        assert!(r.poll_startup().unwrap().brush_ready,"committing the selection needs no new brush compilation");
        assert_eq!(r.startup.as_ref().unwrap().compiler.pending(),0);
        drop(r);drop(reference);finish_shader_compiler_shutdown();
    }

    #[test]
    fn brush_with_own_paper_has_no_held_frame_on_first_stroke() {
        let color = Default::default();
        let reference = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut r = crate::test_support::staged_renderer(&reference, color);
        let doc = Document::new(layer_core::authored::PortableId::random(), 128, 128, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
        brush.grain = Some(layer_core::BrushGrain {
            texture: Some(AssetId::from(layer_core::paper::paper_asset_id("rough").as_str())),
            depth: 0.4, scale: 1.0,
            ..layer_core::BrushGrain::default()
        });
        let paint_style = brush_style(&doc, &brush, StrokeTool::Brush);
        let erase_style = brush_style(&doc, &brush, StrokeTool::Eraser);
        let grain_id = paper::PaperTile::id_for(&WgpuRasterizer::grain_paper_binding(&paint_style).expect("brush owns a grain paper")).unwrap();
        assert_eq!(paper::PaperTile::id_for(&WgpuRasterizer::grain_paper_binding(&erase_style).unwrap()).unwrap(), grain_id);
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        r.prepare_startup(&doc, &brush, false).unwrap();
        assert!(r.startup.as_ref().unwrap().papers.iter().any(|(_, id)| *id == grain_id), "brush grain paper enters startup.papers");
        crate::test_support::wait_startup(&mut r, deadline, |p| p.brush_ready, format_args!("brush with own paper startup"));
        assert!(r.papers.view(&grain_id).is_some(), "brush grain paper is baked before pen-down");
        let (mut producer, consumer) = layer_engine::input_queue(16);
        let mut engine = layer_engine::CanvasEngine::new(r, doc, consumer, crate::test_support::view([128, 128]), layer_engine::ViewTransform::IDENTITY).unwrap();
        engine.set_brush(brush);
        for (i, (x, ts, phase)) in [(24., 1_000_000, layer_engine::PenPhase::Down), (88., 9_000_000, layer_engine::PenPhase::Move), (96., 17_000_000, layer_engine::PenPhase::Up)].into_iter().enumerate() {
            producer.push(layer_engine::PenEvent {
                device_id: 1, sequence: i as u64 + 1, timestamp_ns: ts, view_revision: 0,
                phase, tool: layer_engine::ToolKind::Pen, surface_position: layer_core::Point { x, y: 64. },
                pressure: 0.8, tilt_radians: [0.; 2], twist_radians: 0., distance: 0.,
                flags: layer_engine::SampleFlags::PRIMARY,
            }).unwrap();
        }
        let before = engine.backend().metrics().submissions;
        engine.render_frame_at(17_000_000).unwrap();
        assert!(engine.backend().held_frame.is_none(), "first stroke with brush paper must not hold a frame");
        assert!(engine.backend().metrics().submissions > before, "first stroke submits immediately");
        assert!(engine.backend_mut().missing_brush_texture(&erase_style).is_none(), "eraser style shares the prepared grain paper");
        drop(engine); drop(reference); finish_shader_compiler_shutdown();
    }

    #[test]
    fn evicted_startup_paper_is_requested_until_brush_ready() {
        let color=Default::default();
        let reference=WgpuRasterizer::new_native_headless(color).unwrap();
        let mut r=crate::test_support::staged_renderer(&reference,color);
        let doc=crate::layer_tests::paper_shade::rough_gray_paper();
        let brush=layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
        let style=brush_style(&doc,&brush,StrokeTool::Brush);
        let binding=style.grain.as_ref().and(style.paper.clone()).expect("Pencil samples the paper");
        let deadline=std::time::Instant::now()+Duration::from_secs(60);
        r.prepare_startup(&doc,&brush,false).unwrap();
        crate::test_support::wait_startup(&mut r,deadline,|p|p.brush_ready,format_args!("Pencil on paper"));
        let papers:Vec<_>=r.startup.as_ref().unwrap().papers.iter().map(|(_,id)|id.clone()).collect();
        assert!(!papers.is_empty());
        for step in 1..=7 {
            let mut surface=(*binding.surface).clone();
            let scale=1.+0.5*f64::from(step);
            surface.mapping.0[0]*=scale;surface.mapping.0[3]*=scale;
            let other=layer_core::paper::PaperBinding {surface:Arc::new(surface),target_offset:[0;2]};
            r.papers.require(&r.device,Some(&r.compilation),&other,OTHER).unwrap();
            r.advance_papers(true,None).unwrap();
        }
        let evicted=papers.iter().filter(|id|r.papers.view(id).is_none()).count();
        let settle=std::time::Instant::now()+Duration::from_secs(3);
        while std::time::Instant::now()<settle { r.poll_startup().unwrap(); std::thread::sleep(Duration::from_millis(5)); }
        let progress=r.poll_startup().unwrap();
        assert!(evicted>0,"the fixture must evict the startup paper");
        assert!(!r.startup_needs_update(&doc,&brush,false));
        assert!(progress.brush_ready,"an evicted startup paper bake must not hold the brush gate");
        drop(r);drop(reference);finish_shader_compiler_shutdown();
    }

    #[test]
    fn an_idle_host_finishes_a_paper_brush_startup_from_wakes() {
        let color=Default::default();
        let reference=WgpuRasterizer::new_native_headless(color).unwrap();
        let mut r=crate::test_support::staged_renderer(&reference,color);
        let (wake,woken)=mpsc::channel();
        r.set_preparation_wake(Arc::new(move||{let _=wake.send(());}));
        let mut doc=Document::new(layer_core::authored::PortableId::random(),64,64,layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
        let brush=layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
        let deadline=std::time::Instant::now()+Duration::from_secs(60);
        for paper in [None,Some("rough")] {
            if let Some(paper)=paper {doc.set_paper_texture(layer_core::paper::built_in_paper(paper).unwrap().texture.clone());}
            assert!(r.startup_needs_update(&doc,&brush,false),"{paper:?} bakes another paper tile");
            r.prepare_startup(&doc,&brush,false).unwrap();
            assert!(!r.startup.as_ref().unwrap().papers.is_empty(),"Pencil bakes its paper before pen-down");
            loop {
                let progress=r.poll_startup().unwrap();
                if progress.complete {break;}
                if r.frame_demand()!=layer_render::FrameDemand::Wait {std::thread::sleep(Duration::from_millis(1));continue;}
                loop {
                    woken.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())).unwrap_or_else(|_| panic!(
                        "unfinished startup on {paper:?} waited without a wake: {progress:?}, terms: {:?}, pending jobs: {}",
                        r.outstanding_terms(),r.startup.as_ref().unwrap().compiler.pending()));
                    if r.frame_preparation_pending() {break;}
                }
            }
        }
        r.prepare_startup(&doc,&brush,false).unwrap();
        let (release,held)=mpsc::channel::<()>();
        let job=r.startup.as_ref().unwrap().compiler.enqueue(BRUSH,move||held.recv().map_err(|e|e.to_string()));
        let progress=r.poll_startup().unwrap();
        assert!(progress.brush_ready && !progress.complete,"only the held job keeps the prepared Pencil startup unfinished: {progress:?}");
        assert_eq!(r.frame_demand(),layer_render::FrameDemand::Wait,"the host sleeps on the held job: {:?}",r.outstanding_terms());
        release.send(()).unwrap();
        while !r.startup.as_ref().unwrap().compiler.job_ready(job) {
            woken.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())).expect("the finished startup job wakes the host");
        }
        assert!(r.frame_preparation_pending() && r.frame_demand()==layer_render::FrameDemand::Work,
            "a startup job finishing after brush readiness leaves the woken host a frame that completes startup: {:?}",r.outstanding_terms());
        assert!(r.poll_startup().unwrap().complete);
        drop(r);drop(reference);finish_shader_compiler_shutdown();
    }

    #[test]
    fn startup_runnable_wakes_worker_without_demanding_host_canvas_frames() {
        let color = Default::default();
        let reference = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut r = crate::test_support::staged_renderer(&reference, color);
        let (wake, woken) = mpsc::channel();
        r.set_preparation_wake(Arc::new(move || { let _ = wake.send(()); }));
        let doc = Document::new(
            layer_core::authored::PortableId::random(),
            64,
            64,
            layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
        );
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
        let assert_worker_only = |r: &WgpuRasterizer| {
            let stamp = r.stamp();
            let outlook = r.outlook(stamp);
            assert_eq!(WgpuRasterizer::host_demand(outlook, stamp), layer_render::FrameDemand::Wait);
            assert_eq!(r.host_frame_demand(), layer_render::FrameDemand::Wait);
            assert_eq!(
                crate::frame_demand::classify(&crate::frame_demand::DemandState::worker(stamp.ns, outlook, Default::default())),
                crate::frame_demand::Demand::Runnable,
            );
            assert_eq!(r.frame_demand(), layer_render::FrameDemand::Work);
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        r.prepare_startup(&doc, &brush, false).unwrap();
        let mut saw_startup_bake_runnable = false;
        loop {
            if r.startup_outstanding() == Some(crate::frame_demand::Outstanding::Runnable) {
                saw_startup_bake_runnable = true;
                assert!(r.paper_work_outstanding().is_none());
                assert_worker_only(&r);
            }
            let progress = r.poll_startup().unwrap();
            if r.startup_outstanding() == Some(crate::frame_demand::Outstanding::Runnable) {
                saw_startup_bake_runnable = true;
                assert!(r.paper_work_outstanding().is_none());
                assert_worker_only(&r);
            }
            if progress.brush_ready { break; }
            assert!(std::time::Instant::now() < deadline, "Pencil startup timed out");
            let _ = woken.recv_timeout(Duration::from_millis(5));
        }
        assert!(saw_startup_bake_runnable);
        r.prepare_startup(&doc, &brush, false).unwrap();
        let (release, held) = mpsc::channel::<()>();
        let job = r.startup.as_ref().unwrap().compiler.enqueue(BRUSH, move || held.recv().map_err(|e| e.to_string()));
        let progress = r.poll_startup().unwrap();
        assert!(progress.brush_ready && !progress.complete);
        release.send(()).unwrap();
        while !r.startup.as_ref().unwrap().compiler.job_ready(job) {
            woken.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())).expect("startup job wake");
        }
        assert_eq!(r.startup_outstanding(), Some(crate::frame_demand::Outstanding::Runnable));
        assert_worker_only(&r);
        assert!(r.poll_startup().unwrap().complete);
        drop(r);
        drop(reference);
        finish_shader_compiler_shutdown();
    }

    #[test]
    fn selected_dry_variants_warm_after_brush_readiness() {
        use dry_material::{AGGREGATE,COMPLETION,FINE_TIP,Reach};
        let color=Default::default();
        let reference=WgpuRasterizer::new_native_headless(color).unwrap();
        let mut r=crate::test_support::staged_renderer(&reference,color);
        let mut doc=crate::layer_tests::paper_shade::rough_gray_paper();
        crate::layer_tests::paper_shade::set_paper(&mut doc,&[(layer_core::paper::RELIEF,layer_core::EffectValue::Number(150.))]);
        let mut brush=layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);brush.diameter=9.;
        let style=brush_style(&doc,&brush,StrokeTool::Brush);
        let deadline=std::time::Instant::now()+Duration::from_secs(60);
        r.shader_idle(true,false);
        r.prepare_startup(&doc,&brush,false).unwrap();
        crate::test_support::wait_startup(&mut r,deadline,|p|p.brush_ready,format_args!("Pencil superset"));
        assert!(r.pipelines.dry_material.selected_kernel(&style,MaterialOperation::Deposit,false,AGGREGATE|FINE_TIP|COMPLETION).ready());
        let exact=Reach::of(&brush).any_size().batch_variants(&style)
            .filter(|extra| !Reach::of(&brush).required_variants(&style).any(|required| required == *extra)).map(|extra|
            r.pipelines.dry_material.selected_kernel(&style,MaterialOperation::Deposit,false,extra)).collect::<Vec<_>>();
        assert!(!exact.is_empty());
        crate::test_support::submit_published(&mut r,crate::test_support::packet(doc.scene(),[128;2]));
        let mut presenter=crate::ViewportPresenter::for_surface(&r,wgpu::TextureFormat::Rgba8UnormSrgb,crate::SdrSurfaceColor::Srgb).unwrap();
        while !presenter.prepare_paper_lighting(&r) {
            r.poll_startup().unwrap();
            assert!(std::time::Instant::now() < deadline,"visible paper lighting prepares without speculative idle");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(r.paper_shade().is_some());
        assert!(exact.iter().all(|p| !p.ready()),"paper lighting precedes speculative exact-variant warming");
        r.shader_idle(true,true);
        crate::test_support::wait_startup(&mut r,deadline,|p|p.brush_ready && exact.iter().all(|p|p.ready()),format_args!("selected exact variants warm during speculative idle"));
        brush.diameter=36.;
        assert!(r.startup_needs_update(&doc,&brush,false));
        r.prepare_startup(&doc,&brush,false).unwrap();
        assert!(r.poll_startup().unwrap().brush_ready,"warmed tip classes cover the resized brush");
        let eraser=brush_style(&doc,&brush,StrokeTool::Eraser);
        assert!(Reach::of(&brush).any_size().batch_variants(&eraser).all(|extra| extra & AGGREGATE != 0),"eraser route excludes the mixed pigment variant");
        doc.working.selection=Some(layer_core::Selection::polygon(vec![
            layer_core::Point{x:0.,y:0.},layer_core::Point{x:64.,y:0.},layer_core::Point{x:0.,y:64.},
        ]).unwrap());
        doc.revision+=1;
        let selected=brush_style(&doc,&brush,StrokeTool::Brush);
        let mixed=r.pipelines.dry_material.selected_kernel(&selected,MaterialOperation::Deposit,false,FINE_TIP|COMPLETION);
        assert!(mixed.ready(),"paint mixed route warms during speculative idle");
        r.prepare_startup(&doc,&brush,false).unwrap();
        assert!(r.raster_dependencies_ready(crate::test_support::packet(doc.scene(),[128;2]),None),"an empty frame does not wait for the selected brush");
        crate::test_support::wait_startup(&mut r,deadline,|p|p.brush_ready,format_args!("selected Pencil superset"));
        assert!(mixed.ready());
        drop(r);
        drop(reference);
        finish_shader_compiler_shutdown();
    }

    #[test]
    fn dry_frame_admission_and_dispatch_use_the_ready_tip_class() {
        use dry_material::{AGGREGATE,COMPLETION,FINE_TIP,Reach};
        let color=Default::default();
        let reference=WgpuRasterizer::new_native_headless(color).unwrap();
        let mut r=crate::test_support::staged_renderer(&reference,color);
        let doc=Document::new(layer_core::PortableId::random(),128,128,layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
        let deadline=std::time::Instant::now()+Duration::from_secs(60);
        r.prepare_startup(&doc,&layer_core::default_brush(layer_core::DefaultBrushPreset::GPen),false).unwrap();
        crate::test_support::wait_startup(&mut r,deadline,|p|p.brush_ready,format_args!("document dependencies"));
        let brush=layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
        let style=crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::Pencil);
        let mut required=Needs::default();
        required.style(&r,&style,Reach::of(&brush).any_size(),false,true);
        pollster::block_on(required.prepare(&r.compilation)).unwrap();
        for (radius,extra,class) in [(3.,AGGREGATE|FINE_TIP,AGGREGATE|FINE_TIP|COMPLETION),(12.,AGGREGATE,AGGREGATE|COMPLETION)] {
            let class=r.pipelines.dry_material.selected_kernel(&style,MaterialOperation::Deposit,false,class);
            let preferred=r.pipelines.dry_material.selected_kernel(&style,MaterialOperation::Deposit,false,extra);
            assert!(!preferred.ready(),"exact {extra:#x} starts cold");
            let selected=r.pipelines.dry_material.dispatch_kernel(&style,MaterialOperation::Deposit,false,extra);
            assert!(std::ptr::eq(selected.compile(),class.compile()),"cold exact {extra:#x} uses its own tip class");
            let dab=Dab {center:layer_core::Point{x:64.,y:64.},radii:[radius;2],previous:[radius,radius,1.,0.],motion:[4.,0.],contact:[0.7,0.,0.,0.],previous_contact:[0.7,0.,0.,0.],..crate::layer_tests::dab([0.1,0.1,0.1,1.])};
            let mut batch=crate::test_support::dab_batch(doc.working.target.unwrap(),style.clone(),layer_core::Rect::from_extent([128;2]));
            batch.dab_count=1;
            batch.stroke_end=false;
            let packet=FramePacket {dabs:&[dab],dab_batches:&[batch],..crate::test_support::packet(doc.scene(),[128;2])};
            assert!(r.raster_dependencies_ready(packet,None));
            assert!(!preferred.ready(),"frame admission requires no exact {extra:#x}");
            r.submit(packet).unwrap();
            assert!(!preferred.ready(),"dispatch does not compile exact {extra:#x}");
            r.compilation.blocking(||preferred.compile());
            let selected=r.pipelines.dry_material.dispatch_kernel(&style,MaterialOperation::Deposit,false,extra);
            assert!(std::ptr::eq(selected.compile(),preferred.compile()),"a ready exact recipe wins");
        }
        drop(r);
        drop(reference);
        finish_shader_compiler_shutdown();
    }

    #[test]
    fn retouching_kernels_compile_before_pen_down() {
        let color = layer_core::color::DocumentColor::default();
        let reference = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut renderer = crate::test_support::staged_renderer(&reference, color);
        let document = Document::new(layer_core::authored::PortableId::random(), 128, 128, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        for preset in [layer_core::DefaultBrushPreset::CloneStamp, layer_core::DefaultBrushPreset::HealingBrush] {
            let brush = layer_core::default_brush(preset);
            renderer.prepare_startup(&document, &brush, false).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(30);
            crate::test_support::wait_startup(&mut renderer, deadline, |progress| progress.brush_ready, format_args!("{preset:?} compilation timed out"));
            let style = layer_render::DabStyle::for_brush(&brush, StrokeTool::Brush);
            let pipelines = &renderer.pipelines;
            let prediction = pipelines.dry_material.selected_kernel(&style, MaterialOperation::Clone, false,0);
            let commit = pipelines.dry_material.selected_kernel(&style, MaterialOperation::Clone, true,0);
            assert!(prediction.ready() && commit.ready(), "{preset:?} commit and prediction kernels are ready before input");
        }
    }

    #[test]
    fn a_dry_second_tip_brush_prepares_its_second_tip_passes_before_painting() {
        let reference = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut renderer = crate::test_support::staged_renderer(&reference, Default::default());
        let document = Document::new(layer_core::authored::PortableId::random(), 128, 128,
            layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        let leaf = layer_core::BrushTip::Mask(layer_core::AssetId::from(layer_core::LEAF_TIP_ASSET));
        let mut second = layer_core::BrushSecond { join: layer_core::SecondBrushJoin::Multiply, strength: 1., ..Default::default() };
        second.brush.tip = leaf;
        let brush = layer_core::BrushSnapshot {
            second_brush: Some(second),
            ..Default::default()
        };
        renderer.prepare_startup(&document, &brush, false).unwrap();
        crate::test_support::wait_startup(&mut renderer, std::time::Instant::now() + Duration::from_secs(30),
            |progress| progress.brush_ready, format_args!("brush preparation timed out"));
        let style = layer_render::DabStyle::for_brush(&brush, StrokeTool::Brush);
        let sec = crate::stamp::second_field(&style, false).unwrap();
        let st = crate::stamp::second_accum_style(&style, sec);
        let variants = 1 << crate::stamp::accum_variant(&st, false);
        assert!(renderer.pipelines.stamp.second_ready(
            crate::stamp::pool::StorageMode::Scalar,
            variants,
            true,
            crate::stamp::style_resolve_route(&style, false),
            st.grain_eligibility().paper_tooth,
            crate::stamp::second_may_need_finish(&st),
        ), "the second tip's passes are ready before the first preview");
    }

    #[test]
    fn paper_tooth_second_tip_brushes_need_no_extra_kernels_at_pen_down() {
        let reference = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let document = Document::new(layer_core::authored::PortableId::random(), 128, 128,
            layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        let target = document.drawing_target().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        for preset in [layer_core::DefaultBrushPreset::GouacheFlat, layer_core::DefaultBrushPreset::SoftLayeredGouache] {
            let brush = layer_core::default_brush(preset);
            let mut renderer = crate::test_support::staged_renderer(&reference, Default::default());
            renderer.prepare_startup(&document, &brush, false).unwrap();
            crate::test_support::wait_startup(&mut renderer, deadline, |progress| progress.brush_ready,
                format_args!("{preset:?} startup timed out"));
            let style = brush_style(&document, &brush, StrokeTool::Brush);
            let sec = crate::stamp::second_field(&style, false).expect("second tip");
            let st = crate::stamp::second_accum_style(&style, sec);
            assert!(st.grain_eligibility().paper_tooth, "{preset:?} second tip uses paper tooth");
            assert!(!renderer.pipelines.stamp.accum_pipeline(crate::stamp::pool::StorageMode::Scalar, 0).ready(),
                "{preset:?} does not prepare unused plain Scalar accumulate");
            let mut init = crate::test_support::packet(document.scene(), [128; 2]);
            init.reset_layers = true;
            crate::test_support::submit_ready(&mut renderer, init).unwrap();
            let primary = crate::tests::test_dab([64., 64.], [0.8, 0.2, 0.1, 1.], 0.8);
            let mut second = primary;
            second.texture_sign[0] = 4.0;
            let dabs = [primary, second];
            let batch = DabBatch {
                dab_count: dabs.len() as u32,
                stroke_start: true,
                stroke_end: false,
                ..crate::test_support::dab_batch(target, style, layer_core::Rect::from_extent([128; 2]))
            };
            let packet = FramePacket {
                dabs: &dabs,
                dab_batches: std::slice::from_ref(&batch),
                ..crate::test_support::packet(document.scene(), [128; 2])
            };
            assert!(renderer.brush_batches_wait(packet).is_none(),
                "{preset:?} must not wait for extra kernels at pen down");
            crate::test_support::submit_ready(&mut renderer, packet).unwrap();
        }
        drop(reference);
        finish_shader_compiler_shutdown();
    }

    #[test]
    fn a_mask_brush_has_nothing_left_to_prepare_at_its_first_stroke() {
        use layer_core::DefaultBrushPreset::*;
        let reference = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut document = Document::new(layer_core::authored::PortableId::random(), 128, 128,
            layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        let layer = document.scene().children(None)[0];
        let coverage = document.artwork.coverage.next_handle();
        let mask = layer_core::CoverageSnapshot::reveal_all(coverage, [128; 2], [0; 2]);
        document.artwork.coverage.insert(layer_core::authored::PortableId::random(), mask.source).unwrap();
        document.artwork.occurrences.get_mut(layer).unwrap().mask = Some(mask.use_);
        crate::artwork_sample_tests::refresh(&mut document);
        let paint = document.clone();
        document.working.target = Some(SourceTarget::Coverage(coverage));
        let dab = crate::tests::test_dab([64.; 2], [1.; 4], 1.);
        for preset in [WatercolorWash, GPen, Pencil] {
            let brush = BrushSnapshot { diameter: 60., ..layer_core::default_brush(preset) };
            let mut renderer = crate::test_support::staged_renderer(&reference, Default::default());
            renderer.prepare_startup(&paint, &brush, false).unwrap();
            assert!(renderer.startup_needs_update(&document, &brush, false), "{preset:?}: choosing the mask prepares its shaders");
            renderer.prepare_startup(&document, &brush, false).unwrap();
            crate::test_support::wait_startup(&mut renderer, std::time::Instant::now() + Duration::from_secs(30),
                |progress| progress.brush_ready, format_args!("{preset:?} preparation timed out"));
            for (tool, kind) in [StrokeTool::Brush, StrokeTool::Eraser].into_iter().flat_map(|tool| [DabBatchKind::Persistent, DabBatchKind::Preview].map(|kind| (tool, kind))) {
                let batch = DabBatch { kind, ..crate::test_support::dab_batch(SourceTarget::Coverage(coverage),
                    brush_style(&document, &brush, tool), layer_core::Rect::from_extent([128; 2])) };
                let packet = FramePacket { dabs: &[dab], dab_batches: std::slice::from_ref(&batch),
                    ..crate::test_support::packet(document.scene(), [128; 2]) };
                assert!(renderer.brush_batches_wait(packet).is_none(), "{preset:?} {tool:?} {kind:?} waits for shaders at pen down");
            }
        }
    }

    #[test]
    fn a_pen_made_large_has_nothing_left_to_prepare_whatever_layer_was_selected() {
        let reference = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let document = Document::new(layer_core::authored::PortableId::random(), 128, 128,
            layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        let mut nothing_selected = document.clone();
        nothing_selected.working.occurrence = None;
        nothing_selected.working.target = None;
        let mut mirrored = document.clone();
        mirrored.apply(mirrored.ruler_edit(vec![layer_core::Ruler::new(layer_core::authored::PortableId::random(), layer_core::RulerGeometry::Symmetry {
            center: layer_core::Point { x: 64., y: 64. }, end: layer_core::Point { x: 64., y: 0. }, mode: layer_core::SymmetryMode::Mirror, sections: 2,
        })]).unwrap()).unwrap();
        let small = BrushSnapshot { diameter: 60., ..layer_core::default_brush(layer_core::DefaultBrushPreset::GPen) };
        let large = BrushSnapshot { diameter: 10000., ..small.clone() };
        let dab = crate::tests::test_dab([64.; 2], [1.; 4], 1.);
        for (shown, drawn) in [(&document, &document), (&nothing_selected, &document), (&mirrored, &mirrored)] {
            let mut renderer = crate::test_support::staged_renderer(&reference, Default::default());
            renderer.prepare_startup(shown, &small, false).unwrap();
            assert!(renderer.startup_needs_update(shown, &large, false), "a size over the limit prepares the large path");
            renderer.prepare_startup(shown, &large, false).unwrap();
            crate::test_support::wait_startup(&mut renderer, std::time::Instant::now() + Duration::from_secs(60),
                |progress| progress.brush_ready, format_args!("large pen preparation timed out"));
            for (tool, kind) in [StrokeTool::Brush, StrokeTool::Eraser].into_iter().flat_map(|tool| [DabBatchKind::Persistent, DabBatchKind::Preview].map(|kind| (tool, kind))) {
                for placed in [false, drawn.symmetry().is_some()] {
                    let mut style = layer_render::DabStyle { pooled_contact: true, ..brush_style(drawn, &large, tool) };
                    if let Some(symmetry) = &mut style.symmetry { symmetry.placed = placed; }
                    let dabs = vec![dab; style.copies()];
                    let batch = DabBatch { kind, dab_count: dabs.len() as u32, ..crate::test_support::dab_batch(drawn.drawing_target().unwrap(), style, layer_core::Rect::from_extent([128; 2])) };
                    let packet = FramePacket { dabs: &dabs, dab_batches: std::slice::from_ref(&batch),
                        ..crate::test_support::packet(drawn.scene(), [128; 2]) };
                    assert!(renderer.brush_batches_wait(packet).is_none(), "{tool:?} {kind:?} waits for shaders at pen down, copies placed: {placed}");
                }
            }
            renderer.shader_idle(false, false);
            renderer.live_colors_ready();
            crate::test_support::wait_startup(&mut renderer, std::time::Instant::now() + Duration::from_secs(60),
                |progress| progress.live_colors_ready, format_args!("large pen color change timed out"));
            let style = layer_render::DabStyle { pooled_contact: true, ..brush_style(drawn, &large, StrokeTool::Brush) };
            let dabs: Vec<_> = [[1.; 4], [0.1, 0.2, 0.9, 1.]].into_iter().flat_map(|color| vec![crate::tests::test_dab([64.; 2], color, 1.); style.copies()]).collect();
            for kind in [DabBatchKind::Persistent, DabBatchKind::Preview] {
                let batch = DabBatch { kind, dab_count: dabs.len() as u32, ..crate::test_support::dab_batch(drawn.drawing_target().unwrap(), style.clone(), layer_core::Rect::from_extent([128; 2])) };
                let packet = FramePacket { dabs: &dabs, dab_batches: std::slice::from_ref(&batch), ..crate::test_support::packet(drawn.scene(), [128; 2]) };
                assert!(renderer.brush_batches_wait(packet).is_none(), "{kind:?} waits for shaders when the color changes in a large stroke");
            }
        }
    }

    #[test]
    fn a_brush_with_varied_stamp_colors_has_nothing_left_to_prepare_when_the_color_first_changes() {
        let reference = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let document = Document::new(layer_core::authored::PortableId::random(), 128, 128,
            layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        let varied = layer_core::default_brush(layer_core::DefaultBrushPreset::ScatteredGouache);
        assert!(varied.dab_color_varies());
        let mut renderer = crate::test_support::staged_renderer(&reference, Default::default());
        renderer.prepare_startup(&document, &varied, false).unwrap();
        crate::test_support::wait_startup(&mut renderer, std::time::Instant::now() + Duration::from_secs(60),
            |progress| progress.brush_ready, format_args!("varied brush preparation timed out"));
        assert!(renderer.pipelines.stamp.promote.ready(), "paint laid in one color can take a second one");
        let dabs = [[40., 0.2], [80., 0.3]].map(|[x, red]| crate::tests::test_dab([x, 64.], [red, 0.4, 0.6, 1.], 1.));
        let mut batch = DabBatch { dab_count: 2, ..crate::test_support::dab_batch(document.drawing_target().unwrap(),
            brush_style(&document, &varied, StrokeTool::Brush), layer_core::Rect::from_extent([128; 2])) };
        for kind in [DabBatchKind::Persistent, DabBatchKind::Preview] {
            batch.kind = kind;
            let packet = FramePacket { dabs: &dabs, dab_batches: std::slice::from_ref(&batch),
                ..crate::test_support::packet(document.scene(), [128; 2]) };
            assert!(renderer.brush_batches_wait(packet).is_none(), "{kind:?} waits for shaders in the middle of the stroke");
        }

        let steady = layer_core::BrushSnapshot { color_dynamics: Default::default(), ..varied.clone() };
        assert!(!steady.dab_color_varies());
        assert!(ShaderBrushKey::new(&document, &steady) != ShaderBrushKey::new(&document, &varied));
        let mut needs = Needs::default();
        needs.brush(&renderer, &document, &steady, None);
        assert!(needs.compute.iter().all(|pipeline| pipeline.identity() != renderer.pipelines.stamp.promote.identity()),
            "a brush of one color prepares nothing for a second one");
    }

    #[test]
    fn changing_the_blend_mode_prepares_its_kernel_before_painting() {
        let reference = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut renderer = crate::test_support::staged_renderer(&reference, Default::default());
        let document = Document::new(layer_core::authored::PortableId::random(), 128, 128,
            layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        let target = document.scene().targets().find(|target| matches!(target, SourceTarget::Paint(_))).unwrap();
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        for (step, mode) in [BrushBlendMode::Normal, BrushBlendMode::Multiply, BrushBlendMode::Screen, BrushBlendMode::Normal].into_iter().enumerate() {
            brush.rendering.blend_mode = mode;
            assert!(renderer.startup_needs_update(&document, &brush, false), "route change must invalidate readiness");
            renderer.prepare_startup(&document, &brush, false).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(30);
            crate::test_support::wait_startup(&mut renderer, deadline, |progress| progress.brush_ready,
                format_args!("{mode:?} brush preparation timed out"));
            let style = layer_render::DabStyle { blend_space: document.composition().blend,
                ..layer_render::DabStyle::for_brush(&brush, StrokeTool::Brush) };
            let plan = BrushPassPlan::for_style(&style);
            assert!(renderer.pipelines.dry_material.selected_kernel(&style, plan.material, true, 0).ready(),
                "{mode:?} destination kernel must be compiled before painting");
            let mut frame = crate::test_support::packet(document.scene(), [128; 2]);
            frame.blend_space = document.composition().blend;
            frame.reset_layers = step == 0;
            renderer.submit(frame).unwrap();
            let before = renderer.readback_srgb_rgba8().unwrap();
            let x = 24 + step as u32 * 26;
            let mut dab = crate::tests::test_dab([x as f32, 64.], [0.2, 0.4, 0.8, 1.], 1.);
            dab.radii = [8.; 2];
            dab.previous = [8., 8., 1., 0.];
            dab.contact = [1., 0., 0., 0.];
            dab.previous_contact = dab.contact;
            let batch = DabBatch { stroke_id: layer_core::StrokeId(step as u64 + 1),
                ..crate::test_support::dab_batch(target, style, layer_core::Rect::from_extent([128; 2])) };
            renderer.submit(FramePacket { dabs: &[dab], dab_batches: std::slice::from_ref(&batch),
                blend_space: document.composition().blend, ..crate::test_support::packet(document.scene(), [128; 2]) }).unwrap();
            let after = renderer.readback_srgb_rgba8().unwrap();
            let index = (64 * 128 + x as usize) * 4;
            assert!((0..3).any(|channel| before[index + channel] != after[index + channel]),
                "{mode:?}: ready brush must change actual pixels");
            assert_eq!(after[index + 3], 255, "{mode:?}: opaque paper remains visible");
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn brush_source_deltas_publish_only_changed_tips_and_share_outlines() {
        use layer_render::{BrushSourceDelta, CanvasRenderer, HostImage, PixelFormat};

        let reference = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut renderer = crate::test_support::staged_renderer(&reference, Default::default());
        assert!(renderer.take_brush_sources_baseline().is_empty());
        assert!(renderer.take_brush_source_deltas().is_empty());

        let mut pixels = vec![0u8; 16 * 16];
        for y in 4..12 {
            for x in 4..12 {
                pixels[y * 16 + x] = 255;
            }
        }
        let image = HostImage {
            width: 16,
            height: 16,
            stride: 16,
            format: PixelFormat::R8Unorm,
            bytes: &pixels,
        };
        let tip_a = AssetId::from("tip://00000000000000000000000000000001");
        let tip_b = AssetId::from("tip://00000000000000000000000000000002");
        let paper_tex = AssetId::from("paper://00000000000000000000000000000003");

        renderer.prepare_asset(&tip_a, image).unwrap();
        let deltas_a = renderer.take_brush_source_deltas();
        assert_eq!(deltas_a.len(), 1);
        let BrushSourceDelta::Upsert(id_a, source_a) = &deltas_a[0] else {
            panic!("expected upsert for tip_a");
        };
        assert_eq!(id_a, &tip_a);
        assert!(!source_a.outline.is_empty());
        assert!(renderer.take_brush_source_deltas().is_empty());

        renderer.prepare_asset(&paper_tex, image).unwrap();
        assert!(renderer.take_brush_source_deltas().is_empty());
        let paper_mask = renderer.masks.iter().find(|m| m.id == paper_tex).unwrap();
        assert!(paper_mask.outline.get().is_none());

        renderer.prepare_asset(&tip_b, image).unwrap();
        let deltas_b = renderer.take_brush_source_deltas();
        assert_eq!(deltas_b.len(), 1);
        assert!(matches!(&deltas_b[0], BrushSourceDelta::Upsert(id, _) if id == &tip_b));
        assert!(renderer.take_brush_source_deltas().is_empty());

        let baseline = renderer.brush_sources();
        assert_eq!(baseline.len(), 2);
        assert!(Arc::ptr_eq(&baseline[&tip_a].outline, &source_a.outline));
        assert!(!baseline.contains_key(&paper_tex));

        renderer.release_asset(&tip_a);
        let removed = renderer.take_brush_source_deltas();
        assert_eq!(removed.len(), 1);
        assert!(matches!(&removed[0], BrushSourceDelta::Remove(id) if id == &tip_a));
        assert!(renderer.take_brush_source_deltas().is_empty());
    }

    #[test]
    fn brush_readiness_does_not_wait_for_live_color_kernels() {
        use layer_core::DefaultBrushPreset::*;
        let reference = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut doc = Document::new(layer_core::PortableId::random(), 128, 128,
            layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        {
            let pb = layer_core::default_brush(Paintbrush);
            let mut r = crate::test_support::staged_renderer(&reference, Default::default());
            r.shader_idle(false, false);
            r.prepare_startup(&doc, &pb, false).unwrap();
            crate::test_support::wait_startup(&mut r, deadline, |p| p.brush_ready, format_args!("Paintbrush ready"));
            let progress = r.poll_startup().unwrap();
            assert!(progress.brush_ready && !progress.live_colors_ready, "brush readiness must not wait for live list: {progress:?}");
            assert!(!r.pipelines.stamp.promote.ready(), "promote must stay cold while idle is off");
            assert!(!r.live_colors_ready());
            crate::test_support::wait_startup(&mut r, deadline, |p| p.live_colors_ready, format_args!("Paintbrush live colors"));
            assert!(r.pipelines.stamp.promote.ready());
            assert!(r.live_colors_ready());
        }

        for excluded in [Smudge, LiquifyPush, CloneStamp, WatercolorWash, TexturedSmear] {
            let brush = layer_core::default_brush(excluded);
            assert!(!brush.follows_live_color(), "{excluded:?} does not follow color live");
            let mut r = crate::test_support::staged_renderer(&reference, Default::default());
            r.shader_idle(false, false);
            r.prepare_startup(&doc, &brush, false).unwrap();
            crate::test_support::wait_startup(&mut r, deadline, |p| p.brush_ready, format_args!("{excluded:?} ready"));
            assert!(r.poll_startup().unwrap().live_colors_ready, "{excluded:?} adds no live-color work");
        }
        let mut normal_second = layer_core::default_brush(Paintbrush);
        normal_second.second_brush = Some(layer_core::BrushSecond { join: layer_core::SecondBrushJoin::Normal, strength: 1., ..Default::default() });
        assert!(!normal_second.follows_live_color());
        let cutoff = layer_core::default_brush(DryScumble);
        assert!(cutoff.has_strength_scaled_cutoff() && cutoff.follows_live_color());

        let layer = doc.scene().children(None)[0];
        let coverage = doc.artwork.coverage.next_handle();
        let mask = layer_core::CoverageSnapshot::reveal_all(coverage, [128; 2], [0; 2]);
        doc.artwork.coverage.insert(layer_core::PortableId::random(), mask.source).unwrap();
        doc.artwork.occurrences.get_mut(layer).unwrap().mask = Some(mask.use_);
        crate::artwork_sample_tests::refresh(&mut doc);
        doc.working.target = Some(SourceTarget::Coverage(coverage));
        let pb = layer_core::default_brush(Paintbrush);
        let mut r = crate::test_support::staged_renderer(&reference, Default::default());
        r.shader_idle(false, false);
        r.prepare_startup(&doc, &pb, false).unwrap();
        crate::test_support::wait_startup(&mut r, deadline, |p| p.brush_ready, format_args!("mask ready"));
        assert!(r.poll_startup().unwrap().live_colors_ready, "mask target adds no live-color work");
        drop(r);
        drop(reference);
        finish_shader_compiler_shutdown();
    }

    #[test]
    fn required_set_eraser_order_and_attached_live_colors_forwarding() {
        use layer_core::DefaultBrushPreset::*;
        use std::collections::HashSet;
        let reference = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let doc = Document::new(layer_core::PortableId::random(), 128, 128,
            layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let mut mul_second = layer_core::BrushSecond { join: layer_core::SecondBrushJoin::Multiply, strength: 1., ..Default::default() };
        mul_second.brush.tip = layer_core::BrushTip::Mask(layer_core::AssetId::from(layer_core::LEAF_TIP_ASSET));

        let mut mg_jitter = layer_core::default_brush(MultiplyGlaze);
        mg_jitter.color_dynamics.stamp_hue_jitter = 0.1;
        let sg = layer_core::default_brush(ScatteredGouache);

        let main_required_ids = |r: &WgpuRasterizer, brush: &BrushSnapshot| -> HashSet<usize> {
            let style = brush_style(&doc, brush, StrokeTool::Brush);
            let variants = r.dispatched_accum_variants(&style, false);
            let include_half = crate::stamp::draws_half_pages(r.document_color.depth, false);
            let mode = crate::stamp::binning::style_storage(&style, false, r.document_color.space, r.document_color.depth);
            let paper = style.grain_eligibility().paper_tooth;
            let varied = (brush.dab_color_varies() && mode == crate::stamp::pool::StorageMode::Scalar)
                .then_some(crate::stamp::pool::StorageMode::ColorSdr);
            let mut ids = HashSet::new();
            for m in [Some(mode), varied].into_iter().flatten() {
                ids.extend(r.pipelines.stamp.mode_pipelines_for(m, variants, include_half, false, paper).map(Deferred::identity));
            }
            if let Some(second) = crate::stamp::second_field(&style, false) {
                let st = crate::stamp::second_accum_style(&style, second);
                let route = crate::stamp::style_resolve_route(&style, false);
                let sec_variants = 1 << crate::stamp::accum_variant(&st, false);
                for m in [Some(mode), varied].into_iter().flatten() {
                    ids.extend(r.pipelines.stamp.second_pipelines(
                        m, sec_variants, include_half, route, st.grain_eligibility().paper_tooth, crate::stamp::second_may_need_finish(&st),
                    ).map(Deferred::identity));
                }
            }
            if varied.is_some() {
                ids.insert(r.pipelines.stamp.promote.identity());
            }
            if let Some(rmode) = crate::stamp::qualify::static_reduced_mode_for_style(&style, false) {
                ids.extend(r.pipelines.stamp.mode_pipelines(rmode, variants, include_half, false).map(Deferred::identity));
                ids.insert(r.pipelines.stamp.promote_reduced.identity());
            }
            ids.insert(r.pipelines.stamp.copy_slots.identity());
            ids
        };

        for (label, base, expect_promote_cold) in [
            ("MultiplyGlaze+jitter", mg_jitter, true),
            ("ScatteredGouache", sg, false),
        ] {
            for with_second in [false, true] {
                let mut brush = base.clone();
                if with_second { brush.second_brush = Some(mul_second.clone()); }
                let mut r = crate::test_support::staged_renderer(&reference, Default::default());
                r.shader_idle(false, false);
                r.prepare_startup(&doc, &brush, false).unwrap();
                let actual: HashSet<usize> = r.startup.as_ref().unwrap().strokes.compute.iter().map(Deferred::identity).collect();
                let expected = main_required_ids(&r, &brush);
                assert_eq!(actual, expected, "{label} second={with_second}: required set must match main");
                crate::test_support::wait_startup(&mut r, deadline, |p| p.brush_ready, format_args!("{label} second={with_second} ready"));
                if expect_promote_cold {
                    assert!(!r.pipelines.stamp.promote.ready(), "{label} second={with_second}: held promote must not block brush_ready");
                    assert!(!r.poll_startup().unwrap().live_colors_ready);
                }
            }
        }

        {
            let mg = layer_core::default_brush(MultiplyGlaze);
            let mut r = crate::test_support::staged_renderer(&reference, Default::default());
            r.shader_idle(false, false);
            r.prepare_startup(&doc, &mg, false).unwrap();
            crate::test_support::wait_startup(&mut r, deadline, |p| p.brush_ready, format_args!("MultiplyGlaze ready"));
            let order = compile::tests::ordered_demands(&r.startup.as_ref().unwrap().compiler, OTHER);
            let erasing = brush_style(&doc, &mg, StrokeTool::Eraser);
            let mut eraser_needs = Needs::default();
            eraser_needs.stroke(&r, &erasing, dry_material::Reach::of(&mg), false, true);
            let eraser_positions: Vec<usize> = eraser_needs.compute.iter()
                .filter(|p| !p.ready())
                .filter_map(|p| order.iter().position(|&id| id == p.identity()))
                .collect();
            let promote_pos = order.iter().position(|&id| id == r.pipelines.stamp.promote.identity())
                .expect("live promote must be queued in OTHER");
            assert!(!eraser_positions.is_empty(), "eraser Scalar kernels must be queued in OTHER");
            assert!(eraser_positions.iter().all(|&pos| pos < promote_pos),
                "eraser shaders must precede live shaders in OTHER: eraser={eraser_positions:?} promote={promote_pos}");
        }

        {
            use layer_render::CanvasRenderer;
            assert!(crate::AttachedRenderer(None).live_colors_ready());
            let pb = layer_core::default_brush(Paintbrush);
            let mut r = crate::test_support::staged_renderer(&reference, Default::default());
            r.shader_idle(false, false);
            r.prepare_startup(&doc, &pb, false).unwrap();
            crate::test_support::wait_startup(&mut r, deadline, |p| p.brush_ready, format_args!("Attached Paintbrush ready"));
            assert!(!r.poll_startup().unwrap().live_colors_ready);
            let mut attached = crate::AttachedRenderer(Some(Box::new(r)));
            assert!(!attached.live_colors_ready(), "AttachedRenderer must forward false and request live colors");
            crate::test_support::wait_startup(attached.0.as_deref_mut().unwrap(), deadline, |p| p.live_colors_ready, format_args!("Attached Paintbrush live colors"));
            assert!(attached.0.as_ref().unwrap().pipelines.stamp.promote.ready());
            assert!(attached.live_colors_ready());
        }

        drop(reference);
        finish_shader_compiler_shutdown();
    }

    #[test]
    fn prepared_live_color_strokes_never_wait_for_a_kernel() {
        use layer_core::color::{DocumentColor, RgbSpace, SampleDepth};
        let make_dabs = |style: &layer_render::DabStyle, x: f32, y: f32, radius: f32, color: [f32; 4], flow: f32, size_scale: f32, live_base: Option<[f32; 4]>| -> Vec<Dab> {
            let mut d = crate::tests::test_dab([x, y], color, flow);
            d.radii = [radius; 2];
            d.previous = [radius, radius, 1., 0.];
            d.motion = [6., 0.];
            d.contact = [0.7, 0., 0., 0.];
            d.previous_contact = [0.7, 0., 0., 0.];
            d.live.size_scale = size_scale;
            if let Some(c) = live_base { d.live = d.live.with_base_colors(Some([c, c])); }
            let copies = style.copies().max(1);
            let mut out = vec![d; copies];
            if style.second_brush.is_some() {
                let mut sec = d;
                sec.texture_sign[0] = 4.0;
                out.extend(std::iter::repeat_n(sec, copies));
            }
            out
        };
        let verify = |label: &str, reference: &WgpuRasterizer, color: DocumentColor, doc: &Document, brush: &BrushSnapshot, mirror_off: bool| {
            let mut r = crate::test_support::staged_renderer(reference, color);
            let target = doc.drawing_target().unwrap();
            let extent = doc.composition().size;
            let deadline = std::time::Instant::now() + Duration::from_secs(60);
            r.shader_idle(true, false);
            r.prepare_startup(doc, brush, false).unwrap();
            crate::test_support::wait_startup(&mut r, deadline, |p| p.brush_ready && p.live_colors_ready, format_args!("{label} live colors"));
            let mut init = crate::test_support::packet(doc.scene(), extent);
            init.reset_layers = true;
            crate::test_support::submit_ready(&mut r, init).unwrap();
            let baseline = doc.scene().raster(target).unwrap().clone();
            let mut style = brush_style(doc, brush, StrokeTool::Brush);
            if mirror_off { style.symmetry = None; }
            let red = [0.85, 0.1, 0.1, 1.0];
            let blue = [0.1, 0.15, 0.85, 1.0];
            let view = crate::test_support::view(extent);
            let d_down = make_dabs(&style, 24., 64., 6., red, 0.8, 1.0, None);
            let d_col = make_dabs(&style, 52., 64., 6., blue, 0.8, 1.0, Some(blue));
            let d_wide = make_dabs(&style, 84., 64., 22., blue, 0.45, 2.5, Some(blue));
            let mut d_prev = make_dabs(&style, 40., 64., 6., red, 0.8, 1.0, None);
            d_prev.extend(make_dabs(&style, 72., 64., 16., blue, 0.6, 1.8, Some(blue)));

            let b_down = DabBatch { stroke_id: layer_core::StrokeId(1), stroke_start: true, stroke_end: false, dab_count: d_down.len() as u32,
                ..crate::test_support::dab_batch(target, style.clone(), layer_core::Rect::from_extent(extent)) };
            let p_down = FramePacket { dabs: &d_down, dab_batches: std::slice::from_ref(&b_down), ..crate::test_support::packet(doc.scene(), extent) };
            assert!(r.brush_batches_wait(p_down).is_none(), "{label}: down waited for kernel");
            crate::test_support::submit_ready(&mut r, p_down).unwrap();

            let b_col = DabBatch { stroke_id: layer_core::StrokeId(1), stroke_start: false, stroke_end: false, dab_count: d_col.len() as u32,
                ..crate::test_support::dab_batch(target, style.clone(), layer_core::Rect::from_extent(extent)) };
            let p_col = FramePacket { dabs: &d_col, dab_batches: std::slice::from_ref(&b_col), ..crate::test_support::packet(doc.scene(), extent) };
            assert!(r.brush_batches_wait(p_col).is_none(), "{label}: second color waited for kernel");
            crate::test_support::submit_ready(&mut r, p_col).unwrap();

            let b_wide = DabBatch { stroke_id: layer_core::StrokeId(1), stroke_start: false, stroke_end: false, dab_count: d_wide.len() as u32,
                ..crate::test_support::dab_batch(target, style.clone(), layer_core::Rect::from_extent(extent)) };
            let p_wide = FramePacket { dabs: &d_wide, dab_batches: std::slice::from_ref(&b_wide), ..crate::test_support::packet(doc.scene(), extent) };
            assert!(r.brush_batches_wait(p_wide).is_none(), "{label}: wider frame waited for kernel");
            crate::test_support::submit_ready(&mut r, p_wide).unwrap();

            let b_prev = DabBatch { kind: DabBatchKind::Preview, stroke_id: layer_core::StrokeId(1), stroke_start: false, stroke_end: false, dab_count: d_prev.len() as u32,
                ..crate::test_support::dab_batch(target, style.clone(), layer_core::Rect::from_extent(extent)) };
            let p_prev = FramePacket { dabs: &d_prev, dab_batches: std::slice::from_ref(&b_prev), ..crate::test_support::packet(doc.scene(), extent) };
            assert!(r.brush_batches_wait(p_prev).is_none(), "{label}: preview waited for kernel");
            if style.is_stamp() {
                assert_ne!(r.preflight_stamp_preview(&b_prev, &d_prev, view), crate::stamp::StampPreviewPreflight::Deferred,
                    "{label}: continued preview deferred for kernel");
            }
            crate::test_support::submit_ready(&mut r, p_prev).unwrap();

            let b_up = DabBatch { stroke_id: layer_core::StrokeId(1), stroke_start: false, stroke_end: true, dab_count: 0,
                ..crate::test_support::dab_batch(target, style.clone(), layer_core::Rect::from_extent(extent)) };
            let p_up = FramePacket { dabs: &[], dab_batches: std::slice::from_ref(&b_up), ..crate::test_support::packet(doc.scene(), extent) };
            assert!(r.brush_batches_wait(p_up).is_none(), "{label}: lift waited for kernel");
            crate::test_support::submit_ready(&mut r, p_up).unwrap();

            let restore = [(target, baseline)];
            let p_undo = FramePacket { restore_rasters: &restore, ..crate::test_support::packet(doc.scene(), extent) };
            assert!(r.brush_batches_wait(p_undo).is_none(), "{label}: undo waited for kernel");
            crate::test_support::submit_committed(&mut r, p_undo).unwrap();
            r.wait_idle().unwrap();
            r.poll_pending(view).unwrap();

            if style.is_stamp() {
                let b_prev_start = DabBatch { kind: DabBatchKind::Preview, stroke_id: layer_core::StrokeId(2), stroke_start: true, stroke_end: false, dab_count: d_prev.len() as u32,
                    ..crate::test_support::dab_batch(target, style, layer_core::Rect::from_extent(extent)) };
                assert_ne!(r.preflight_stamp_preview(&b_prev_start, &d_prev, view), crate::stamp::StampPreviewPreflight::Deferred,
                    "{label}: two-color start preview deferred (pace={}, pending={})",
                    r.frame_pace.allow_stamp_preview(), r.compilation.pending());
            }
        };

        let make_doc = |color: DocumentColor| {
            let mut doc = Document::new(layer_core::PortableId::random(), 128, 128,
                layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
            doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().color = color;
            doc.revision += 1;
            doc
        };

        let color_u8 = DocumentColor::default();
        let ref_u8 = WgpuRasterizer::new_native_headless(color_u8).unwrap();
        let doc_u8 = make_doc(color_u8);
        let mut seen = Vec::new();
        for preset in layer_core::DefaultBrushPreset::ALL {
            let brush = layer_core::default_brush(preset);
            if !brush.follows_live_color() { continue; }
            let key = ShaderBrushKey::new(&doc_u8, &brush);
            if seen.contains(&key) { continue; }
            seen.push(key);
            verify(&format!("{preset:?}"), &ref_u8, color_u8, &doc_u8, &brush, false);
        }

        let mirror = layer_core::RulerGeometry::Symmetry {
            center: layer_core::Point { x: 64., y: 64. },
            end: layer_core::Point { x: 64., y: 0. },
            mode: layer_core::SymmetryMode::Mirror,
            sections: 2,
        };
        let mut mirror_doc = doc_u8.clone();
        mirror_doc.apply(mirror_doc.ruler_edit(vec![layer_core::Ruler::new(layer_core::authored::PortableId::random(), mirror)]).unwrap()).unwrap();
        let pb = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
        let pencil = layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
        verify("Paintbrush mirror on", &ref_u8, color_u8, &mirror_doc, &pb, false);
        verify("Paintbrush mirror off", &ref_u8, color_u8, &mirror_doc, &pb, true);
        verify("Pencil mirror off", &ref_u8, color_u8, &mirror_doc, &pencil, true);

        let mut flow_mul = layer_core::default_brush(layer_core::DefaultBrushPreset::MultiplyGlaze);
        flow_mul.rendering.accumulation = BrushAccumulation::Flow;
        flow_mul.rendering.blend_mode = BrushBlendMode::Multiply;
        verify("FlowMultiply", &ref_u8, color_u8, &doc_u8, &flow_mul, false);

        let mut mul_sec = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
        let mut sec = layer_core::BrushSecond { join: layer_core::SecondBrushJoin::Multiply, strength: 1., ..Default::default() };
        sec.brush.tip = layer_core::BrushTip::Mask(layer_core::AssetId::from(layer_core::LEAF_TIP_ASSET));
        mul_sec.second_brush = Some(sec.clone());
        verify("MultiplySecond", &ref_u8, color_u8, &doc_u8, &mul_sec, false);

        let mut flow_mul_sec = flow_mul;
        flow_mul_sec.second_brush = Some(sec);
        verify("FlowMultiplySecond", &ref_u8, color_u8, &doc_u8, &flow_mul_sec, false);
        drop(ref_u8);

        for (tag, color) in [
            ("U16-P3", DocumentColor { space: RgbSpace::DisplayP3, depth: SampleDepth::U16 }),
            ("F16", DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F16 }),
        ] {
            let reference = WgpuRasterizer::new_native_headless(color).unwrap();
            let doc = make_doc(color);
            for preset in [layer_core::DefaultBrushPreset::Paintbrush, layer_core::DefaultBrushPreset::Pencil] {
                let brush = layer_core::default_brush(preset);
                verify(&format!("{tag}:{preset:?}"), &reference, color, &doc, &brush, false);
            }
            if color.depth.is_float() {
                let mut r = crate::test_support::staged_renderer(&reference, color);
                let deadline = std::time::Instant::now() + Duration::from_secs(60);
                r.shader_idle(true, true);
                r.prepare_startup(&doc, &pb, false).unwrap();
                crate::test_support::wait_startup(&mut r, deadline, |p| p.live_colors_ready, format_args!("{tag} HDR startup"));
                while compile::tests::queued_recipes(&r.context_compilation) != 0 {
                    r.poll_startup().unwrap();
                    assert!(std::time::Instant::now() < deadline, "{tag} HDR background warming timed out");
                    std::thread::sleep(Duration::from_millis(1));
                }
                let style = brush_style(&doc, &pb, StrokeTool::Brush);
                let target = doc.drawing_target().unwrap();
                let hdr_dabs = [
                    make_dabs(&style, 32., 64., 12., [0.8, 0.1, 0.1, 1.0], 0.8, 1.0, None)[0],
                    make_dabs(&style, 64., 64., 12., [2.4, 0.2, 0.1, 1.0], 0.8, 1.0, Some([2.4, 0.2, 0.1, 1.0]))[0],
                ];
                let batch = DabBatch { stroke_id: layer_core::StrokeId(9), stroke_start: true, stroke_end: false, dab_count: 2,
                    ..crate::test_support::dab_batch(target, style, layer_core::Rect::from_extent([128; 2])) };
                let packet = FramePacket { dabs: &hdr_dabs, dab_batches: std::slice::from_ref(&batch), ..crate::test_support::packet(doc.scene(), [128; 2]) };
                assert!(r.brush_batches_wait(packet).is_none(), "{tag}: ColorHdr16 warmed in BACKGROUND must not wait");
            }
            drop(reference);
        }
        finish_shader_compiler_shutdown();
    }
}

#[cfg(test)]
mod mc_transform_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod mc_context_tests;

#[cfg(test)]
mod visible_filter_tests;
