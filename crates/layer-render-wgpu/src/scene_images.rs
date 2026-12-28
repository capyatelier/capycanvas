//! Cached document-coordinate windows for neighborhood and time-aware WGSL.
//! Tiled captures feed the same filter and composition operations at any origin.
use super::metadata::{Metadata, mask_metadata};
use super::*;
use crate::effects::Gpu;
use layer_core::{SceneView,SourceTarget};

#[cfg(test)]
#[path = "scene/image_grid_tests.rs"]
mod grid_tests;

struct CachedStage {
    id: OccurrenceHandle,
    input: Option<Image>,
    input_owned: bool,
    output: Option<Image>,
    mask: Option<Image>,
    mask_offset: Option<[i64; 2]>,
    time: f32,
    input_valid: bool,
    output_valid: bool,
    dependencies: Vec<OccurrenceHandle>,
    input_gather: Option<InputGather>,
    grids: [Option<display_mips::Plan>; 2],
    charges: [crate::residency::Charge; 2],
}
impl CachedStage {
    fn new(id: OccurrenceHandle, tiers: &[Arc<crate::residency::Tier>; 2]) -> Self {
        Self { id, input: None, input_owned: true, output: None, mask: None, mask_offset: None, time: f32::NAN, input_valid: false, output_valid: false,
            dependencies: Vec::new(), input_gather: None, grids: [None; 2], charges: tiers.clone().map(|tier| tier.charge(0)) }
    }
    fn emptied(self, tiers: &[Arc<crate::residency::Tier>; 2]) -> Self {
        let Self { id, input, input_owned, output, mask, mut charges, .. } = self;
        charges[1].resize(0);
        Self { input: input.filter(|_| input_owned), output, mask, charges, ..Self::new(id, tiers) }
    }
    fn bytes(&self) -> u64 {
        [self.input.as_ref().filter(|_| self.input_owned), self.output.as_ref(), self.mask.as_ref()].into_iter().flatten().map(Image::bytes).sum()
    }
}
struct InputGather {
    revision: u64,
    time: Option<u32>,
    blend_space: layer_core::BlendSpace,
    moving: Option<OccurrenceHandle>,
    preview: Vec<SourceTarget>,
    inputs: Vec<(OccurrenceHandle,Metadata,[Option<u64>;2])>,
    transform: Option<layer_render::TransformPreview>,
    transform_damage: Vec<(SourceTarget,PixelRect)>,
    pages: std::collections::BTreeSet<[u32; 2]>,
    sources:Option<sources::AcceptedInputs>,
    lease: crate::watercolor::Lease,
}
impl Image {
    fn refit(image: &mut Option<Self>, r: &WgpuRasterizer, encoder: &mut crate::submission::CommandEncoder, grid: display_mips::Plan, playing: bool, label: &'static str) {
        let Some(held) = image.take() else { return };
        let size = if playing { std::array::from_fn(|axis| held.plan.size[axis].max(grid.size[axis])) } else { grid.size };
        let [x, y] = [grid.bounds.min_x(), grid.bounds.min_y()];
        let plan = display_mips::Plan::window(grid.extent, 0, PixelRect::new(x, y, x + size[0], y + size[1]));
        *image = if held.plan.size == size {
            if size != grid.size { drop(encoder.color_pass(label, &held.view, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT))); }
            Some(Self { plan, ..held })
        } else { playing.then(|| Self::new(r, plan, label)) };
    }
}
pub(crate) struct Drawn { pub content: layer_core::raster::ContentVersion, pub exact: bool }
impl Drawn {
    fn covers(&self, wanted: &Self) -> bool { (self.exact || !wanted.exact) && self.content.matches(&wanted.content) == Some(true) }
}
#[derive(Default)]
pub(super) struct ImageStages {
    tiers: [Arc<crate::residency::Tier>; 2],
    scratch_charge: Option<crate::residency::Charge>,
    extent: [u32; 2],
    pub(super) doc_bounds: DocRect,
    stages: Vec<CachedStage>,
    scratch: Vec<Image>,
    metadata: std::collections::HashMap<OccurrenceHandle, Metadata>,
    preview_layers: Vec<SourceTarget>,
    object_moving: Option<OccurrenceHandle>,
    blend_space: layer_core::BlendSpace,
    incomplete: bool,
    prepared: bool,
    pub(super) content: Option<Drawn>,
    pub input_updates: u64,
    pub pass_updates: u64,
    pub pass_pixels: u64,
}
impl ImageStages {
    pub fn output(&self, id: OccurrenceHandle) -> Option<Image> {
        self.stages
            .iter()
            .find(|s| s.id == id && s.output_valid)
            .and_then(|s| s.output.clone())
    }
    fn pictures(&self) -> Vec<Image> {
        self.stages.iter().flat_map(|stage| [&stage.input, &stage.output, &stage.mask]).flatten().chain(&self.scratch).cloned().collect()
    }
    pub(super) fn charged(gpu: &Arc<crate::residency::Tier>, ram: &Arc<crate::residency::Tier>) -> Self {
        Self { tiers: [gpu.clone(), ram.clone()], ..Default::default() }
    }
    pub(super) fn hold(&self, drawn: Option<&Drawn>) -> bool { self.content.as_ref().zip(drawn).is_some_and(|(held, drawn)| held.covers(drawn)) }
    fn emptied(&mut self, content: Option<Drawn>) -> Self {
        let tiers = std::mem::take(&mut self.tiers);
        let stages = std::mem::take(&mut self.stages).into_iter().map(|stage| stage.emptied(&tiers)).collect();
        Self { tiers, content, stages, scratch: std::mem::take(&mut self.scratch), scratch_charge: self.scratch_charge.take(),
            input_updates: self.input_updates, pass_updates: self.pass_updates, pass_pixels: self.pass_pixels, ..Default::default() }
    }
    fn renewed(&self, content: Option<Drawn>, tiers: &Tiers) -> Self {
        Self { content, input_updates: self.input_updates, pass_updates: self.pass_updates, pass_pixels: self.pass_pixels, ..Self::charged(&tiers.gpu, &tiers.ram) }
    }
    fn push(&mut self, mut stage: CachedStage) {
        stage.charges[0].resize(stage.bytes());
        stage.charges[1].resize(stage.input_gather.as_ref().and_then(|gather| gather.sources.as_ref()).map_or(0, |sources| sources.cpu_bytes()));
        self.stages.push(stage);
    }
    fn account_scratch(&mut self) {
        self.scratch_charge = Some(self.tiers[0].charge(self.scratch.iter().map(Image::bytes).sum()));
    }
    #[cfg(test)]
    pub(super) fn textures(&self) -> Vec<wgpu::Texture> { self.pictures().into_iter().map(|image| image.texture).collect() }
    #[cfg(test)]
    pub(super) fn metadata_bytes(&self)->u64 {self.stages.iter().filter_map(|stage|stage.input_gather.as_ref()).map(|gather|gather.sources.as_ref().map_or(0,|sources|sources.cpu_bytes())).sum()}
    pub fn storage_bytes(&self) -> u64 {
        self.stages.iter().map(CachedStage::bytes).sum::<u64>() + self.scratch.iter().map(Image::bytes).sum::<u64>()
    }
}

pub(super) fn visible(scene:SceneView<'_>,handle:OccurrenceHandle)->bool{scene.visible(handle)}
pub(super) fn capture_window(scene: SceneView<'_>, region: PixelRect, _extent: [u32; 2]) -> DocRect {
    capture_window_cached(scene,region,None)
}
pub(super) fn capture_window_cached(scene:SceneView<'_>,region:PixelRect,objects:Option<&object_spatial::SpatialIndex>)->DocRect {
    if matches!(scene.scope(), Some(layer_core::SceneScope::Raw(_) | layer_core::SceneScope::RawObjects(_))) { return region.into(); }
    dependency_window(scene, region.into(), 0,objects)
}

fn content_support(scene: SceneView<'_>, handle: OccurrenceHandle, level:u32, objects:&mut object_spatial::SpatialIndex) -> DocRect {
    if !scene.visible(handle) { return DocRect::default(); }
    if scene.vector_layer(handle).is_some() { return vectors::Vectors::bounds(scene, handle); }
    scene.source_target(handle).map_or_else(|| objects.content(scene,handle).map_or_else(DocRect::default,|content|content.bounds_at(level)), |target|
        DocRect::from(PixelRect::full(scene.target_extent(target))).translated(scene.target_offset(target)))
}

fn support_map(scene: SceneView<'_>, level: u32, objects:&mut object_spatial::SpatialIndex) -> std::collections::HashMap<OccurrenceHandle, DocRect> {
    let mut supports = std::collections::HashMap::<OccurrenceHandle, DocRect>::new();
    for &handle in scene.order().iter().rev() {
        let dependencies = layer_core::composite_input_layers(scene, handle);
        let input = dependencies.iter().fold(content_support(scene, handle,level,objects), |support, dependency| support.union(supports.get(dependency).copied().unwrap_or_default()));
        let output = if !scene.visible(handle) { DocRect::default() } else if let Some(effect) = scene.effect(handle) {
            if effect.program.kind == layer_core::EffectKind::Generator {
                effects::composition_frame(scene)
            } else {
                let input = effects::input_support(effect, input, effects::composition_frame(scene), level);
                effects::pass_input_support(effect, effect.program.passes.len(), input, level).unwrap_or(input)
            }
        } else { input };
        supports.insert(handle, output);
    }
    supports
}

pub(super) fn stage_regions(scene: SceneView<'_>, output: DocRect, level: u32, objects:Option<&object_spatial::SpatialIndex>) -> std::collections::HashMap<OccurrenceHandle, Vec<DocRect>> {
    let mut objects=objects.cloned().unwrap_or_default();
    let supports = support_map(scene, level,&mut objects);
    let mut required = std::collections::HashMap::<OccurrenceHandle, DocRect>::new();
    let mut stages = std::collections::HashMap::new();
    for &handle in scene.order() {
        if !scene.visible(handle) { continue; }
        let region = required.get(&handle).copied().unwrap_or(output);
        let dependencies = layer_core::composite_input_layers(scene, handle);
        let input = dependencies.iter().fold(content_support(scene, handle,level,&mut objects), |support, dependency| support.union(supports.get(dependency).copied().unwrap_or_default()));
        let regions = if let Some(effect) = scene.effect(handle).filter(|effect| effect.program.image_boundary()) {
            effects::document_pass_regions(effect, region, effects::input_support(effect, input, effects::composition_frame(scene), level), level)
        } else { vec![region; 2] };
        for dependency in dependencies {
            required.entry(dependency).and_modify(|required| *required = required.union(regions[0])).or_insert(regions[0]);
        }
        stages.insert(handle, regions);
    }
    stages
}

pub(super) fn dependency_window(scene: SceneView<'_>, output: DocRect, level: u32, objects:Option<&object_spatial::SpatialIndex>) -> DocRect {
    if stack::support(scene, level) == Some(0) { return output; }
    stage_regions(scene,output,level,objects).values().flatten().fold(output, |window,region|window.union(*region))
}

pub(super) fn has_images(scene:SceneView<'_>)->bool {
    !matches!(scene.scope(),Some(layer_core::SceneScope::Raw(_) | layer_core::SceneScope::RawObjects(_)))
        && scene.order().iter().any(|handle|scene.visible(*handle)&&scene.effect(*handle).is_some_and(|effect|effect.program.image_boundary()))
}

pub(super) fn image_sizes_fit(scene:SceneView<'_>,output:DocRect,maximum:u32,objects:Option<&object_spatial::SpatialIndex>)->bool {
    if !has_images(scene) {return true;}
    stage_regions(scene,output,0,objects).iter().filter(|(handle,_)|scene.effect(**handle).is_some_and(|effect|effect.program.image_boundary()))
        .flat_map(|(_,regions)|regions).all(|region|region.size().is_ok_and(|size|size.into_iter().all(|side|side.max(1)<=maximum)))
}

pub(super) fn scratch_shapes(stages:&std::collections::HashMap<OccurrenceHandle,Vec<DocRect>>) -> [[u32;2];2] {
    let mut shapes=[[0;2];2];
    for regions in stages.values() {
        for (pass,region) in regions.iter().skip(1).take(regions.len().saturating_sub(2)).enumerate() {
            let size=region.size().unwrap_or([u32::MAX;2]).map(|side|side.max(1));
            for axis in 0..2 {shapes[pass%2][axis]=shapes[pass%2][axis].max(size[axis]);}
        }
    }
    shapes
}

impl Scene {
    // A write-only tile suffix can draw straight into the image cache. Adjacent
    // tiles then share one render pass, without a temporary tile or GPU copy.
    // Read/modify/write suffixes keep the existing tiled compositor unchanged.
    fn capture_tile(
        &mut self,
        r: &WgpuRasterizer,
        output: usize,
        destination: &Image,
        tile: [u32; 2],
        convert: Convert,
    ) -> Result<(), GpuRasterError> {
        let output = self.converted(r, output, convert)?;
        let bounds = destination.plan.bounds;
        let extent = [bounds.width(), bounds.height()];
        let view = &self.pool[output].view;
        let start = self
            .jobs
            .iter()
            .rposition(|j| matches!(j, Job::Clear(v, _) if v == view));
        if let Some(start) = start
            && self.jobs[start + 1..]
                .iter()
                .all(|j| matches!(j, Job::Draw{target,..} if target==view))
        {
            let Job::Clear(_, color) = self.jobs[start] else {
                unreachable!()
            };
            let region = page_rect(tile).window_local(bounds);
            let mut fill = [0.; 32];
            fill[..6].copy_from_slice(&[
                region.min_x() as f32,
                region.min_y() as f32,
                region.width() as f32,
                region.height() as f32,
                extent[0] as f32,
                extent[1] as f32,
            ]);
            fill[12..16].copy_from_slice(&[
                color.r as f32,
                color.g as f32,
                color.b as f32,
                color.a as f32,
            ]);
            self.jobs[start] = Job::Draw { paper: [0.; 4],
                target: destination.view.clone(),
                sources: [r.empty_view.clone(), r.empty_view.clone(), r.empty_view.clone(), r.empty_paper_view.clone()],
                data: fill,
                over: false,
                clip: Some(region),source_target:None,edges:None,pipeline:None,
            };
            for job in &mut self.jobs[start + 1..] {
                let Job::Draw {
                    target, data, clip, ..
                } = job
                else {
                    unreachable!()
                };
                *target = destination.view.clone();
                data[0] += (tile[0] * PAGE_SIZE) as f32 - bounds.min_x() as f32;
                data[1] += (tile[1] * PAGE_SIZE) as f32 - bounds.min_y() as f32;
                data[4] = extent[0] as f32;
                data[5] = extent[1] as f32;
                *clip = Some(region);
            }
            self.free(output);
        } else {
            self.copy_window_tile(output, destination, tile);
        }
        Ok(())
    }
    pub(super) fn image_tile(
        &mut self,
        r: &WgpuRasterizer,
        view: wgpu::TextureView,
        bounds: DocRect,
        tile: [u32; 2],
    ) -> Result<usize, GpuRasterError> {
        let page = DocRect::from(page_rect(tile)).translated(self.image_evaluation_origin);
        let out = if bounds.union(page) == bounds { self.reserve(r)? } else { self.alloc(r, wgpu::Color::TRANSPARENT)? };
        self.draw(
            r,
            out,
            view,
            None,
            [
                (bounds.min[0] - self.image_evaluation_origin[0]) as f32 - (tile[0] * PAGE_SIZE) as f32,
                (bounds.min[1] - self.image_evaluation_origin[1]) as f32 - (tile[1] * PAGE_SIZE) as f32,
                (bounds.max[0] - bounds.min[0]) as f32,
                (bounds.max[1] - bounds.min[1]) as f32,
            ],
            [1., 1., 0., 0.],
            false,
            Convert::None,
        );
        Ok(out)
    }
    pub(super) fn copy_window_tile(
        &mut self,
        output: usize,
        destination: &Image,
        tile: [u32; 2],
    ) {
        let bounds = destination.plan.bounds;
        let region = page_rect(tile).intersect(bounds);
        if !region.is_empty() {
            let extent = [destination.texture.width(), destination.texture.height()];
            let view = &self.pool[output].view;
            let texture = &destination.texture;
            if texture.format() == wgpu::TextureFormat::Rgba32Float && texture.usage().contains(wgpu::TextureUsages::STORAGE_BINDING)
                && texture.mip_level_count() == 1 && texture.depth_or_array_layers() == 1
                && let Some(Job::Fold(fold)) = self.jobs.last_mut()
                && fold.retarget(view, &destination.view, [i64::from(tile[0] * PAGE_SIZE) - i64::from(bounds.min_x()),
                    i64::from(tile[1] * PAGE_SIZE) - i64::from(bounds.min_y())], region.window_local(bounds))
            {
                self.free(output);
                return;
            }
            let direct = match self.jobs.last_mut() {
                Some(Job::Draw { target, sources, data, over: false, clip, .. })
                    if clip.is_none_or(|clip| clip == PixelRect::full([PAGE_SIZE; 2])) => Some((target, sources, data, Some(clip))),
                Some(Job::Effect { target, sources, data, prepared, .. }) if prepared.pointwise => Some((target, sources, data, None)),
                _ => None,
            };
            if destination.texture.usage().contains(wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::STORAGE_BINDING)
                && let Some((target, sources, data, clip)) = direct
                && target == view && !sources.contains(view) && !sources.contains(&destination.view)
                && data[..4] == [0., 0., PAGE_SIZE as f32, PAGE_SIZE as f32]
            {
                *target = destination.view.clone();
                data[0] = (tile[0] * PAGE_SIZE) as f32 - bounds.min_x() as f32;
                data[1] = (tile[1] * PAGE_SIZE) as f32 - bounds.min_y() as f32;
                data[4] = extent[0] as f32;
                data[5] = extent[1] as f32;
                if let Some(clip) = clip { *clip = Some(region.window_local(bounds)); }
                let n = self.jobs.len();
                if n >= 2 && matches!(&self.jobs[n - 2], Job::Clear(target, _) if target == view) {
                    self.jobs.remove(n - 2);
                }
                self.free(output);
                return;
            }
            let n = self.jobs.len();
            let page = [destination.texture.width(), destination.texture.height()] == [PAGE_SIZE; 2]
                && [bounds.min_x(), bounds.min_y()] == [tile[0] * PAGE_SIZE, tile[1] * PAGE_SIZE]
                && destination.texture.usage().contains(wgpu::TextureUsages::STORAGE_BINDING);
            let drawn = match &self.jobs[n.saturating_sub(2)..] {
                [Job::Clear(cleared, _), Job::Vector(job)] => cleared == view && job.output == *view,
                [.., Job::Clear(cleared, _)] => cleared == view,
                _ => false,
            };
            if page && drawn {
                for job in &mut self.jobs[n.saturating_sub(2)..] {
                    match job {
                        Job::Clear(target, _) if target == view => *target = destination.view.clone(),
                        Job::Vector(job) => job.output = destination.view.clone(),
                        _ => {}
                    }
                }
                self.free(output);
                return;
            }
            self.jobs.push(Job::Copy {
                source: self.pool[output].texture.clone(),
                source_origin: [
                    region.min_x() - tile[0] * PAGE_SIZE,
                    region.min_y() - tile[1] * PAGE_SIZE,
                ],
                destination: destination.texture.clone(),
                origin: [
                    region.min_x() - bounds.min_x(),
                    region.min_y() - bounds.min_y(),
                ],
                width: region.width(),
                height: region.height(),
            });
        }
        self.free(output);
    }
    pub(super) fn retire_images<T>(&mut self, change: impl FnOnce(&mut Self) -> T) -> T {
        let held = self.images.pictures();
        let result = change(self);
        if !held.is_empty() {
            let kept: Vec<_> = self.images.pictures().into_iter().map(|image| image.view).collect();
            let (textures, views): (Vec<_>, Vec<_>) = held.into_iter().filter(|image| !kept.contains(&image.view)).map(|image| (image.texture, image.view)).unzip();
            self.forget_bindings(&views);
            self.retired_images.extend(textures);
        }
        result
    }
    pub(crate) fn release_images(&mut self, encoder: &crate::submission::CommandEncoder) {
        if self.jobs.is_empty() { encoder.release(self.retired_images.drain(..)); }
    }
    pub(crate) fn reset_images(&mut self, content: Option<Drawn>) {
        self.retire_images(|scene| scene.images = scene.images.renewed(content, &scene.tiers));
    }
    pub(super) fn move_images(&mut self, content: Option<Drawn>) { self.images = self.images.emptied(content); }
    pub(super) fn begin_windows(&mut self) {
        let prepared = std::mem::take(&mut self.images.prepared);
        if self.images.content.is_some() { return; }
        if prepared { self.move_images(None); } else { self.reset_images(None); }
    }
    pub(crate) fn prepared_windows(&self) -> bool { self.images.prepared }
    pub(crate) fn holds_drawn_images(&self) -> bool { self.images.content.is_some() }
    pub(super) fn gathers_whole_input(&self, scene: SceneView<'_>) -> bool {
        self.images.stages.iter().any(|stage| !stage.input_valid && scene.effect(stage.id).is_some_and(|effect| effect.damage_radius().is_none()))
    }
    pub(crate) fn retire_incomplete_images(&mut self) {
        if self.images.incomplete { self.reset_images(None); }
    }
    fn record_inputs(&mut self, r: &WgpuRasterizer, packet: FramePacket<'_>, metadata: std::collections::HashMap<OccurrenceHandle, Metadata>, object_moving: Option<OccurrenceHandle>) {
        self.images.metadata = metadata;
        self.images.blend_space = packet.blend_space;
        self.images.preview_layers = r.preview_layers.keys().copied().collect();
        self.images.object_moving = object_moving;
    }
    fn suspend_stage(&mut self, r: &WgpuRasterizer, packet: FramePacket<'_>, suspended: CachedStage, metadata: std::collections::HashMap<OccurrenceHandle, Metadata>, object_moving: Option<OccurrenceHandle>) {
        let position = packet.scene.position(suspended.id);
        for stage in &mut self.images.stages {
            if packet.scene.position(stage.id) < position { (stage.input_valid, stage.output_valid) = (false, false); }
        }
        self.images.push(suspended);
        self.record_inputs(r, packet, metadata, object_moving);
    }
    pub(super) fn update_images(
        &mut self,
        r: &mut WgpuRasterizer,
        packet: FramePacket<'_>,
        dirty: PixelRect,
        encoder: &mut crate::submission::CommandEncoder,
    ) -> Result<PixelRect, GpuRasterError> {
        #[cfg(test)]
        crate::scene::sources::assert_reading("image stage update");
        if !has_images(packet.scene) {
            if self.images.content.is_none() { self.reset_images(None); }
            return Ok(dirty);
        }
        let output = self.image_output.unwrap_or(PixelRect::full(packet.document_extent));
        let doc_bounds = self.image_window.unwrap_or_else(|| capture_window_cached(packet.scene, output, Some(&self.object_spatial)));
        let size = doc_bounds.size()?;
        if !image_sizes_fit(packet.scene,output.into(),r.device.limits().max_texture_dimension_2d,Some(&self.object_spatial)) { return Err(GpuRasterError::ExtentUnsupported); }
        let rebased = FramePacket { scene: packet.scene.with_offset64(doc_bounds.min.map(|value| -(value as f64))), document_extent: size, ..packet };
        let local_dirty = doc_bounds.local(dirty);
        let previous_output = self.image_output.replace(doc_bounds.local(output));
        let previous = std::mem::replace(&mut self.image_evaluation_origin, doc_bounds.min);
        let damage = self.image_damage.take();
        self.image_damage = damage.as_ref().map(|damage| damage.map(|region| doc_bounds.local(region)));
        let outer = std::mem::replace(&mut self.complete, true);
        let result = self.retire_images(|scene| scene.update_image_stages(r, rebased, local_dirty, encoder));
        self.images.incomplete |= !self.complete;
        self.complete = outer && !self.images.incomplete;
        self.image_evaluation_origin = previous;
        self.image_output = previous_output;
        self.image_damage = damage;
        result.map(|local| {
            let document = DocRect { min: [doc_bounds.min[0] + i64::from(local.min_x()), doc_bounds.min[1] + i64::from(local.min_y())], max: [doc_bounds.min[0] + i64::from(local.max_x()), doc_bounds.min[1] + i64::from(local.max_y())] };
            document.in_frame(packet.document_extent)
        })
    }
    fn update_image_stages(
        &mut self,
        r: &mut WgpuRasterizer,
        packet: FramePacket<'_>,
        dirty: PixelRect,
        encoder: &mut crate::submission::CommandEncoder,
    ) -> Result<PixelRect, GpuRasterError> {
        let extent = packet.document_extent;
        let bounds = PixelRect::full(extent);
        let doc_bounds = self.image_window.unwrap_or(DocRect { min: self.image_evaluation_origin, max: [self.image_evaluation_origin[0] + i64::from(extent[0]), self.image_evaluation_origin[1] + i64::from(extent[1])] });
        let output = self.image_output.unwrap_or(bounds);
        let stages = stage_regions(packet.scene, output.into(), 0, Some(&self.object_spatial));
        let scratch = scratch_shapes(&stages);
        let grid_for = |region:DocRect| { let bounds=region.in_frame(extent); display_mips::Plan::window(extent, 0, if bounds.is_empty(){PixelRect::new(0,0,1,1)}else{bounds}) };
        if self.images.extent != extent || self.images.doc_bounds != doc_bounds {
            let content = self.images.content.take();
            self.images = ImageStages { extent, doc_bounds, ..self.images.emptied(content) };
        }
        self.images.prepared = true;
        let dirty = dirty.intersect(bounds);
        let scene=packet.scene;let order=scene.order();
        let playing=crate::animates(scene);
        if self.images.stages.is_empty() && !order.iter().any(|h|visible(scene,*h)&&scene.effect(*h).is_some_and(|e|e.program.image_boundary())){return Ok(dirty);}
        self.images.stages.retain(|s|visible(scene,s.id)&&scene.effect(s.id).is_some_and(|e|e.program.image_boundary()));
        let metadata: std::collections::HashMap<_,_> = order.iter().map(|&h|(h,Metadata::new_cached(scene,h,&mut self.object_spatial))).collect();
        let object_moving = self.object_live.then_some(r.moving_layer).flatten().filter(|owner| scene.object_layer(*owner).is_some());
        let quality_changed = |owner| self.images.object_moving != object_moving && (self.images.object_moving == Some(owner) || object_moving == Some(owner));
        let changed: std::collections::HashSet<_> = order.iter().copied().filter(|h|quality_changed(*h)||self.images.metadata.get(h).is_none_or(|old|old != &metadata[h])).collect();
        let content_changed: std::collections::HashSet<_> = order.iter().copied().filter(|h|quality_changed(*h)||self.images.metadata.get(h).is_none_or(|old|!old.same_content(&metadata[h]))).collect();
        let reset = packet.reset_layers && self.images.content.is_none() || self.images.blend_space != packet.blend_space;
        let painting = !packet.dab_batches.is_empty()
            || !packet.dabs.is_empty()
            || !r.transform_damage.is_empty()
            || (!packet.composite_all && !dirty.is_empty());
        let unidentified_paint = painting
            && packet.dab_batches.is_empty()
            && r.transform_damage.is_empty()
            && self.images.preview_layers.is_empty()
            && r.preview_layers.is_empty()
            && !r.stamp.has_any_overlay();
        let sparse = self.image_damage.clone().unwrap_or_else(||dirty.into()).intersect(bounds);
        let mut changes: std::collections::HashMap<_,scale::Damage> = order.iter().copied().map(|h|{
            let target=scene.source_target(h);let mask=scene.mask(h).map(|(m,_)|SourceTarget::Coverage(m.source));
            let changed_target=|t:SourceTarget|Some(t)==target||Some(t)==mask;
            let damage = if reset||changed.contains(&h){bounds.into()}else if painting&&(unidentified_paint
                ||self.images.preview_layers.iter().copied().any(changed_target)||r.preview_layers.keys().copied().any(changed_target)
                ||r.stamp.overlay_targets().any(changed_target)
                ||r.transform_damage.iter().any(|(t,_)|changed_target(*t))||packet.dab_batches.iter().any(|b|changed_target(b.target))) {
                sparse.clone()
            }else{scale::Damage::default()};
            (h,damage)
        }).collect();
        let supports = support_map(scene, 0,&mut self.object_spatial);
        let mut content_changes = changes.clone();
        for &h in order {
            if changed.contains(&h) && !content_changed.contains(&h) { content_changes.insert(h,scale::Damage::default()); }
        }
        let mut damage = sparse;
        for &handle in order.iter().rev() {
            let dependencies = layer_core::composite_input_layers(scene,handle);
            let owner = scene.effect_owner(handle);
            let source_damage = scale::Damage::from_regions(dependencies.iter().flat_map(|h|{
                if owner == Some(*h) { content_changes[h].regions.iter().copied() } else { changes[h].regions.iter().copied() }
            }));
            let Some(effect)=scene.effect(handle).filter(|e|e.program.image_boundary()&&visible(scene,handle))else{changes.get_mut(&handle).unwrap().extend(&source_damage);content_changes.get_mut(&handle).unwrap().extend(&source_damage);continue;};
            let regions = &stages[&handle];
            let input_grid = grid_for(regions[0]);
            let output_grid = grid_for(*regions.last().unwrap());
            let input_bounds = input_grid.bounds;
            let output_bounds = output_grid.bounds;
            let prepared = (0..effect.program.passes.len().max(1)).map(|pass|
                self.effects.prepare(r, scene, &[handle], effects::Execution::Image(pass), packet.time_seconds,
                    output_grid.level.max(0) as u32, packet.blend_space)).collect::<Result<Vec<_>,_>>()?;
            if !self.effects.enqueue(&r.compilation,startup::DOCUMENT) { self.pending_pipelines=self.effects.needs(); return Err(GpuRasterError::NotReady); }
            let input=Convert::filter_input(packet,effect.program.space);
            let previous = if let Some(owner) = scene.effect_owner(handle) {
                scene.attached_effects(owner).iter().copied().take_while(|h|*h!=handle).filter(|h|scene.visible(*h)).last()
            } else {
                order[scene.position(handle).unwrap()+1..].iter().copied().find(|h|scene.includes(*h)&&scene.evaluation_parent(*h)==scene.evaluation_parent(handle)&&scene.effect_owner(*h).is_none())
            };
            let alias = previous.filter(|h| input==Convert::None&&scene.visible(*h)
                &&effect.program.kind==layer_core::EffectKind::Adjustment&&scene.effect(*h).is_some_and(|e|e.program.kind==layer_core::EffectKind::Adjustment))
                .and_then(|h|self.images.output(h)).filter(|image|image.plan.bounds.intersect(input_bounds)==input_bounds);
            let mut cached =
                if let Some(i) = self.images.stages.iter().position(|s| s.id == handle) {
                    self.images.stages.swap_remove(i)
                } else {
                    CachedStage::new(handle, &self.images.tiers)
                };
            if cached.grids[1].replace(output_grid) != Some(output_grid) {
                Image::refit(&mut cached.output, r, encoder, output_grid, playing, "effect result cache");
                Image::refit(&mut cached.mask, r, encoder, output_grid, playing, "effect mask cache");
                cached.mask_offset=None; cached.output_valid=false;
            }
            if cached.input_owned && cached.grids[0].replace(input_grid) != Some(input_grid) {
                Image::refit(&mut cached.input, r, encoder, input_grid, playing, "effect source cache");
                cached.input_valid=false; cached.input_gather=None;
            }
            if let Some(input) = alias {
                cached.input = Some(input);
                cached.input_owned = false;
                cached.grids[0] = None;
            } else if !cached.input_owned {
                cached.input = None;
                cached.input_owned = true;
                cached.input_valid = false;
                cached.input_gather = None;
            }
            let time=r.effect_time(scene,handle,packet.time_seconds);
            let input_scope_changed = cached.dependencies != dependencies
                || self.images.metadata.get(&handle).is_none_or(|old|old.effect_contract.map(|v|(v.0,v.1)) != Some((effect.program.kind,effect.program.space)));
            let input_dirty = if !cached.input_valid || reset || input_scope_changed { input_bounds.into() } else { source_damage.intersect(input_bounds) };
            let output_dirty = if !cached.output_valid || !cached.input_valid || changed.contains(&handle) || cached.time != time || reset { output_bounds.into() }
                else {
                    let mut result = changes[&handle].clone();
                    let filtered = effect.damage_radius().map_or_else(||if input_dirty.is_empty(){scale::Damage::default()}else{bounds.into()},|radius|input_dirty.expand(radius,extent));
                    result.extend(&filtered);
                    result.intersect(output_bounds)
                };
            if cached.input_owned && !input_dirty.is_empty() {
                self.discard_unencoded_jobs();
                self.stop_before = Some(handle);
                if effect.program.kind == layer_core::EffectKind::Generator {
                    let input = cached.input.get_or_insert_with(|| Image::new(r, input_grid, "effect source cache"));
                    self.jobs.push(Job::Clear(input.view.clone(), wgpu::Color::TRANSPARENT));
                } else {
                    let time = order.iter().any(|h| scene.visible(*h) && scene.effect(*h).is_some_and(|effect| effect.animated())).then_some(packet.time_seconds.to_bits());
                    let targets=|handle|[scene.source_target(handle),scene.mask(handle).map(|(mask,_)|SourceTarget::Coverage(mask.source))];
                    let raster_roots=|handle|targets(handle).map(|target|target.and_then(|target|scene.raster(target)).map(layer_core::raster::RasterRevision::identity));
                    let reads:Vec<_>=dependencies.iter().flat_map(|&handle|targets(handle)).flatten().collect();
                    let read_damage:Vec<_>=r.transform_damage.iter().filter(|(target,_)|reads.contains(target)).copied().collect();
                    let preview_targets: Vec<_> = r.preview_layers.keys().copied().collect();
                    if reset || input_scope_changed || cached.input_gather.as_ref().is_none_or(|gather| gather.revision != scene.revision() || gather.time != time
                        || gather.blend_space != packet.blend_space || gather.moving != r.moving_layer || gather.preview != preview_targets
                        || gather.transform!=r.transform_preview || gather.transform_damage!=read_damage || gather.lease.cancelled()
                        || gather.inputs.len()!=dependencies.len() || gather.inputs.iter().zip(&dependencies).any(|((old,value,roots),next)|old!=next||value!=&metadata[next]||*roots!=raster_roots(*next)))
                        || !packet.dabs.is_empty() || !packet.dab_batches.is_empty() || !packet.restore_rasters.is_empty() {
                        cached.input_gather = Some(InputGather { revision: scene.revision(), time, blend_space: packet.blend_space,
                            moving: r.moving_layer, preview: preview_targets,
                            inputs:dependencies.iter().map(|handle|(*handle,metadata[handle].clone(),raster_roots(*handle))).collect(),
                            transform:r.transform_preview.clone(),transform_damage:read_damage,
                            sources:None,pages: input_dirty.pages().into_iter().collect(),lease:r.wet.lease(reads) });
                    }
                    (cached.input_valid, cached.output_valid) = (false, false);
                    let mut next = cached.input_gather.as_ref().unwrap().pages.first().copied();
                    let mut waiting = false;
                    let mut declaration = None;
                    while let Some(tile) = next {
                        let unit=sources::InputUnit::tile(tile);
                        let mut accepted=sources::AcceptedInputs::take_for(&mut cached.input_gather.as_mut().unwrap().sources,unit);
                        let result = (|| {
                            let input_scope=layer_core::composite_input_scope(scene, handle);
                            if accepted.is_none() {
                                let declaration=match &declaration {Some(declaration)=>declaration,None=>declaration.insert(self.capture_declaration(r,packet)?)};
                                accepted=Some(self.accept_capture(r,packet,Some(scene::Output::EffectInput(handle)),declaration,|this,r,accepted|this.group(r,packet,input_scope,tile,accepted).map(drop))?.for_unit(unit)?);
                            }
                            let accepted=accepted.as_mut().unwrap();accepted.check_unit(unit)?;
                            #[cfg(test)]
                            let _record=sources::record_reads(accepted);
                            accepted.clone().track(encoder);
                            let pixels = self.group(r, packet, input_scope, tile, accepted)?;
                            if cached.input.is_none() && !self.ordered && !self.prepare_jobs(r, encoder, 0, Class::Visible)? { self.discard_unencoded_jobs(); return Err(GpuRasterError::NotReady); }
                            let source = cached.input.get_or_insert_with(|| Image::new(r, input_grid, "effect source cache"));
                            self.capture_tile(r, pixels, source, tile, input)?;
                            self.encode_jobs(r, encoder)
                        })();
                        if result.is_ok() {accepted.unwrap().track(encoder);}else {cached.input_gather.as_mut().unwrap().sources=accepted;}
                        let pages = &mut cached.input_gather.as_mut().unwrap().pages;
                        next = pages.range((std::ops::Bound::Excluded(tile), std::ops::Bound::Unbounded)).next().copied();
                        let failure = match result {
                            Ok(()) => { pages.remove(&tile); None }
                            Err(error) if error.is_preparation_pending() && next.is_some() && r.decode_queue_has_room() => {
                                self.discard_unencoded_jobs();
                                cached.input_gather.as_mut().unwrap().sources=None;
                                self.object_results.reset_used(); self.exact_object_results.reset_used();
                                waiting = true;
                                None
                            }
                            Err(error) => Some(error),
                        }.or_else(|| (waiting && next.is_none()).then_some(GpuRasterError::NotReady));
                        if let Some(error) = failure {
                            self.stop_before = None;
                            self.object_results.reset_used(); self.exact_object_results.reset_used();
                            if error.is_preparation_pending() { cached.dependencies = dependencies; self.suspend_stage(r, packet, cached, metadata, object_moving); }
                            return Err(error);
                        }
                        self.object_results.flush_retired(encoder); self.exact_object_results.flush_retired(encoder);
                        self.clear_material_pages(); self.used.iter_mut().for_each(scratch::Usage::reset);
                    }
                    cached.input_gather = None;
                }
                self.stop_before = None;
                self.encode_jobs(r, encoder)?;
                self.images.input_updates += 1;
            }
            cached.input_valid = true;
            let drawn = if output_dirty.is_empty() { Ok(()) } else { (|| -> Result<(), GpuRasterError> {
                self.jobs.clear();
                self.used.iter_mut().for_each(scratch::Usage::reset);
                if let Some((mask,coverage)) = scene.mask(handle).filter(|(m,_)| m.enabled) {
                    let mask_offset = world_offset(scene, handle, true);
                    let mask_reset = !cached.output_valid
                        || cached.mask.is_none()
                        || cached.mask_offset != Some(mask_offset)
                        || reset
                        || self
                            .images
                            .metadata
                            .get(&handle)
                            .is_none_or(|old| old.mask != mask_metadata(scene,handle));
                    let mask_dirty = if mask_reset {
                        scale::Damage::from(bounds)
                    } else if unidentified_paint
                        || self.images.preview_layers.contains(&SourceTarget::Coverage(mask.source))
                        || r.has_preview_layer(SourceTarget::Coverage(mask.source))
                        || r.has_stamp_overlay(SourceTarget::Coverage(mask.source))
                        || r.transform_damage.iter().any(|(id, _)| *id == SourceTarget::Coverage(mask.source))
                        || packet.dab_batches.iter().any(|b| b.target == SourceTarget::Coverage(mask.source))
                    {
                        self.image_damage.clone().unwrap_or_else(||dirty.into()).intersect(bounds)
                    } else {
                        scale::Damage::default()
                    }.intersect(output_bounds);
                    if !mask_dirty.is_empty() {
                        let declaration=self.capture_declaration(r,packet)?;
                        for tile in mask_dirty.pages() {
                            let mut accepted=self.accept_capture(r,packet,None,&declaration,|this,r,accepted|this.mask_tile(r,mask,coverage,mask_offset,tile,accepted).map(drop))?;
                            #[cfg(test)]
                            let _record=sources::record_reads(&accepted);
                            accepted.clone().track(encoder);
                            let m = self.mask_tile(r, mask,coverage, mask_offset, tile, &mut accepted)?;
                            let image = cached.mask.get_or_insert_with(|| Image::new(r, output_grid, "effect mask cache"));
                            self.copy_window_tile(m, image, tile);
                            self.encode_jobs(r,encoder)?;accepted.track(encoder);
                        }
                        self.encode_jobs(r, encoder)?;
                    }
                    cached.mask_offset = Some(mask_offset);
                } else {
                    cached.mask = None;
                }
                self.jobs.clear();
                let count = effect.program.passes.len().max(1);
                let content = dependencies.iter().fold(DocRect::default(), |support, dependency| support.union(supports.get(dependency).copied().unwrap_or_default()));
                let input_support = effects::input_support(effect, content, effects::composition_frame(scene), 0);
                let regions: Vec<Vec<_>> = output_dirty.regions.iter().map(|&region| effects::document_pass_regions(effect, region.into(), input_support, 0)
                    .into_iter().map(|region| region.in_frame(extent)).collect()).collect();
                for (index,size) in scratch.iter().copied().enumerate().take(count.saturating_sub(1).min(2)) {
                    let size=self.images.scratch.get(index).filter(|_|playing).map_or(size,|held|std::array::from_fn(|axis|held.plan.size[axis].max(size[axis])));
                    let plan=display_mips::Plan::at(size,0);
                    if index == self.images.scratch.len() { self.images.scratch.push(Image::new(r,plan,"reusable effect intermediate")); }
                    else if self.images.scratch[index].plan != plan { self.images.scratch[index]=Image::new(r,plan,"reusable effect intermediate"); }
                }
                self.images.account_scratch();
                for regions in regions {
                let source = cached.input.get_or_insert_with(|| Image::new(r, input_grid, "effect source cache")).clone();
                let mut previous = source.clone();
                for pass in 0..count {
                    let last = pass + 1 == count;
                    let region = regions[pass + 1];
                    let target = if last { cached.output.get_or_insert_with(|| Image::new(r, output_grid, "effect result cache")).clone() } else {
                        let mut image = self.images.scratch[pass % 2].clone();
                        let size=image.plan.size;
                        image.plan=display_mips::Plan::window(extent,0,PixelRect::new(region.min_x(),region.min_y(),region.min_x()+size[0],region.min_y()+size[1]));
                        image
                    };
                    let local = region.window_local(target.plan.bounds);
                    let mut front = previous.plan;
                    front.support = effects::pass_input_support(effect, pass, input_support, 0).unwrap_or(input_support);
                    let mut original = source.plan;
                    original.support = input_support;
                    let mut data = effects::image_grid(target.plan, front, original);
                    data[..4].copy_from_slice(&[
                        local.min_x() as f32,
                        local.min_y() as f32,
                        local.width() as f32,
                        local.height() as f32,
                    ]);

                    let mut masks = Box::new(std::array::from_fn(|_| r.empty_view.clone()));
                    if last && let Some(mask) = &cached.mask {
                        masks[0] = mask.view.clone();
                        data[11] = 1.;
                    }
                    self.jobs.push(Job::Effect {
                        target: target.view.clone(),
                        sources: [previous.view.clone(), source.view.clone(), r.empty_view.clone(), r.empty_paper_view.clone()],
                        data,
                        prepared: prepared[pass].clone(),
                        masks,source_target:None,changed_cells:None,
                    });
                    previous = target;
                    self.images.pass_updates += 1;
                    self.images.pass_pixels += region.area();
                }
                }
                self.encode_jobs(r, encoder)?;
                cached.time = time;
                cached.output_valid = true;
                damage.extend(&output_dirty);
                Ok(())
            })() };
            cached.dependencies = dependencies;
            if let Err(error) = drawn {
                if error.is_preparation_pending() { cached.output_valid = false; self.suspend_stage(r, packet, cached, metadata, object_moving); }
                return Err(error);
            }
            changes.insert(handle,output_dirty);
            self.images.push(cached);
        }
        if self.images.stages.is_empty() {
            self.images.scratch.clear();
            self.images.scratch_charge = None;
        }
        self.record_inputs(r, packet, metadata, object_moving);
        Ok(damage.bounds())
    }
}
