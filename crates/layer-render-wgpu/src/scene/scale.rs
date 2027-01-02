//! Demand-driven presentation composition with bounded region and scale grids.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use wgpu::util::DeviceExt;

pub(super) const APPROXIMATE_PAGES: usize = 4;
fn exact_strip(extent: [u32; 2]) -> [u32; 2] {
    let columns = extent[0].div_ceil(PAGE_SIZE).next_power_of_two().min((SOURCE_SLOTS as u32).isqrt().next_power_of_two());
    [PAGE_SIZE * columns, PAGE_SIZE * (SOURCE_SLOTS as u32 / columns).min(extent[1].div_ceil(PAGE_SIZE))]
}

mod sources;
mod graph;
mod signatures;
pub(crate) use signatures::{Capture,Declared,Input,Prepared as SignatureFrame,PreviewDeclaration,PreviewVersion,PreviewStage,PreviewPass,PreviewQuality,PreviewSeed,PreviewStamps};
mod effects;
mod cell_plan;
mod refinement;
pub(crate) use refinement::refines_at;
mod pages;
mod contact;
pub(crate) use pages::PresentedPage;
pub(crate) use sources::SOURCE_WORKING_BYTES;
mod navigator;
pub(crate) use navigator::Navigator;
mod floor;
pub(crate) use floor::Floor;
pub(crate) use sources::Sources;
#[cfg(test)]
pub(crate) use pages::{composite_pages_at,layer_pages};
pub(super) use pages::Pages;
pub(super) fn pages_within(display:&Arc<crate::residency::Tier>)->Pages {Pages::new(pages::Store::within(display))}
pub(super) fn trim_pages_by(pages:&Pages,deficit:u64,class:Class)->Option<crate::residency::Batch> {let mut store=pages.lock().unwrap();let bytes=store.bytes();store.search(|store|store.trim(bytes.saturating_sub(deficit),class))}
pub(super) fn release_pages_by(pages:&Pages,deficit:u64)->Option<crate::residency::Batch> {let mut store=pages.lock().unwrap();let bytes=store.bytes();store.search(|store|store.release_undemanded(bytes.saturating_sub(deficit)))}
pub(super) fn surrender_pages(pages:&Pages)->(bool,Option<crate::residency::Batch>) {let mut store=pages.lock().unwrap();let (before,had)=(store.bytes(),!store.inputs_empty());let batch=store.search(|store|store.park(|_|false));(had || store.bytes()<before,batch)}

#[derive(Clone, Default)]
pub(crate) struct Damage {
    pub regions: Vec<PixelRect>,
}
impl From<PixelRect> for Damage {
    fn from(region: PixelRect) -> Self { Self::from_regions([region]) }
}
impl Damage {
    pub const EMPTY: Self = Self { regions: Vec::new() };
    pub fn from_regions(regions: impl IntoIterator<Item = PixelRect>) -> Self {
        let mut raw: Vec<PixelRect> = regions.into_iter().filter(|r| !r.is_empty()).collect();
        if raw.len() <= 1 { return Self { regions: raw }; }
        raw.sort_unstable_by_key(|r| (r.min_y(), r.max_y(), r.min_x(), r.max_x()));
        let mut damage = Self::EMPTY;
        let mut current = raw[0];
        for region in raw.into_iter().skip(1) {
            if region.min_y() == current.min_y() && region.max_y() == current.max_y() && region.min_x() <= current.max_x() {
                current = current.union(region);
            } else {
                damage.push(current);
                current = region;
            }
        }
        damage.push(current);
        damage
    }
    pub fn tile_region(tile: &brush_tiles::BrushTile) -> PixelRect {
        let [x, y] = tile.coordinate.map(|c| c * PAGE_SIZE);
        PixelRect::new(x + tile.local.min_x(), y + tile.local.min_y(), x + tile.local.max_x(), y + tile.local.max_y())
    }
    pub fn is_empty(&self) -> bool { self.regions.is_empty() }
    pub fn bounds(&self) -> PixelRect { self.regions.iter().fold(PixelRect::EMPTY, |r, n| r.union(*n)) }
    pub fn intersects(&self, region: PixelRect) -> bool { self.regions.iter().any(|r| !r.intersect(region).is_empty()) }
    pub fn extend(&mut self, other: &Self) {
        if !other.is_empty() {
            *self = Self::from_regions(self.regions.drain(..).chain(other.regions.iter().copied()));
        }
    }
    fn push(&mut self, mut region: PixelRect) {
        if region.is_empty() { return; }
        let mut index = 0;
        while index < self.regions.len() {
            let previous = self.regions[index];
            let combined = previous.union(region);
            if combined.area() == previous.area() + region.area() - previous.intersect(region).area() {
                region = combined;
                self.regions.swap_remove(index);
                index = 0;
            } else { index += 1; }
        }
        self.regions.push(region);
    }
    pub fn intersect(&self, bounds: PixelRect) -> Self { self.map(|r| r.intersect(bounds)) }
    pub fn expand(&self, radius: u32, extent: [u32; 2]) -> Self { self.map(|r| r.expand(radius, extent)) }
    pub fn map(&self, f: impl FnMut(PixelRect) -> PixelRect) -> Self { Self::from_regions(self.regions.iter().copied().map(f)) }
    pub fn pages(&self) -> BTreeSet<[u32; 2]> { self.regions.iter().flat_map(|r| page_coordinates(*r)).collect() }
}

/// Device recipes survive level changes; display cache retirement drops pixels only.
#[derive(Clone)]
pub(crate) struct Pipelines {
    records: crate::bindings::Layout,
    pub full: OutputPipelines,
    pub half: OutputPipelines,
}
#[derive(Clone)]
pub(crate) struct OutputPipelines {
    inputs: crate::bindings::Layout,
    pub reduce: Deferred<wgpu::ComputePipeline>,
    pub reduce_phased: Deferred<wgpu::ComputePipeline>,
    pub reduce_pair: Deferred<wgpu::ComputePipeline>,
    pub compose: Deferred<wgpu::ComputePipeline>,
    pub project: Deferred<wgpu::ComputePipeline>,
}
pub(super) fn half_output(source:std::borrow::Cow<'static,str>,format:wgpu::TextureFormat)->String {
    if format!=wgpu::TextureFormat::Rgba16Float {return source.into_owned();}
    source.replace("texture_storage_2d<rgba32float","texture_storage_2d<rgba16float")
        .replace("fn display_value(value: vec4<f32>) -> vec4<f32> { return value; }","fn display_value(value: vec4<f32>) -> vec4<f32> { return half_nearest(value); }")
}
fn shader_source(space:layer_core::color::RgbSpace,sampling:&str)->std::borrow::Cow<'static,str> {
    compose_wgsl(&[&working_color::source(space),sampling,include_str!("../blend_codes.wgsl"),
        include_str!("../blend_modes.wgsl"),include_str!("../display_mips/half.wgsl"),include_str!("scale.wgsl"),include_str!("scale/compose.wgsl")])
}
impl Pipelines {
    pub fn new(device:&PipelineDevice)->Self {
        let records=crate::bindings::layout(device,"display composition records",&[
            crate::bindings::buffer(0,wgpu::ShaderStages::COMPUTE,wgpu::BufferBindingType::Uniform,true,NonZeroU64::new(96)),
            crate::bindings::sampler(1,wgpu::ShaderStages::COMPUTE,wgpu::SamplerBindingType::Filtering),
        ]);
        let output=|format| {
            let inputs=crate::bindings::layout(device,"display composition inputs",&[
                crate::bindings::float_texture(0,wgpu::ShaderStages::COMPUTE,device),
                crate::bindings::float_texture(1,wgpu::ShaderStages::COMPUTE,device),
                crate::bindings::storage_texture(2,wgpu::ShaderStages::COMPUTE,format,wgpu::StorageTextureAccess::WriteOnly),
                crate::bindings::float_texture(3,wgpu::ShaderStages::COMPUTE,device),
                crate::bindings::float_texture(4,wgpu::ShaderStages::COMPUTE,device),
            ]);
            let layout=device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label:Some("display resolution composition"),bind_group_layouts:&[Some(&records),Some(&inputs)],immediate_size:0,
            });
            let source=shader_source(device.working_space(),device.float_sampling_wgsl());
            let source=half_output(source,format);
            let shader=Deferred::wgsl(device,"display resolution composition",source);
            let kernel=|entry|Deferred::compute(device,"display resolution composition",&layout,&shader,entry);
            let source=half_output(compose_wgsl(&[&working_color::source(device.working_space()),include_str!("../display_mips/half.wgsl"),include_str!("scale/project.wgsl")]),format);
            let projection=Deferred::wgsl(device,"retained page projection",source);
            let project=Deferred::compute(device,"retained page projection",&layout,&projection,"project");
            OutputPipelines {inputs,reduce:kernel("reduce"),reduce_phased:kernel("reduce_phased"),reduce_pair:kernel("reduce_pair"),compose:kernel("compose"),project}
        };
        let full=output(wgpu::TextureFormat::Rgba32Float);
        let half=output(wgpu::TextureFormat::Rgba16Float);
        Self {records,full,half}
    }
    pub fn output(&self,format:wgpu::TextureFormat)->&OutputPipelines {
        match format {wgpu::TextureFormat::Rgba16Float=>&self.half,wgpu::TextureFormat::Rgba32Float=>&self.full,_=>unreachable!()}
    }
    pub fn display(&self,format:wgpu::TextureFormat)->impl Iterator<Item=&Deferred<wgpu::ComputePipeline>> {
        let (working,window)=(&self.full,self.output(format));
        [&working.reduce,&working.reduce_phased,&window.reduce_pair,&working.compose].into_iter()
            .chain((format!=wgpu::TextureFormat::Rgba32Float).then_some([&window.reduce,&window.compose,&window.project]).into_iter().flatten())
    }
    pub fn capture(&self)->[&Deferred<wgpu::ComputePipeline>;3] {[&self.full.reduce,&self.full.reduce_phased,&self.full.compose]}
}

pub(super) struct Encoding<'a> {
    pub encoder: &'a mut crate::submission::CommandEncoder,
    pub commands: &'a mut RegionRecords,
    pub retained: u64,
    pub budget: &'a mut WorkBudget,
}
#[derive(Clone)]
struct SourceRequest {
    plan: display_mips::Plan,
    required: Damage,
    covered: PixelRect,
}

pub(crate) struct RegionRecords {
    records: wgpu::Buffer,
    record_binding: wgpu::BindGroup,
    stride: u32,
    cursor: u32,
    charge: crate::residency::Charge,
}
impl RegionRecords {
    #[cfg(test)]
    pub fn new(r: &WgpuRasterizer) -> Self {
        Self::with_capacity(r, 256, &Default::default())
    }
    pub(crate) fn charged(r: &WgpuRasterizer, tier: &Arc<crate::residency::Tier>) -> Self {
        Self::with_capacity(r, 256, tier)
    }
    fn with_capacity(r: &WgpuRasterizer, bytes: u64, tier: &Arc<crate::residency::Tier>) -> Self {
        let stride = r
            .device
            .limits()
            .min_uniform_buffer_offset_alignment
            .max(256);
        let records = r.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("display composition regions"),
            size: bytes.max(u64::from(stride)),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let record_binding = Self::record_binding(r, &records);
        Self { charge: tier.charge(records.size()), records, record_binding, stride, cursor: 0 }
    }
    pub(super) fn record_binding(r: &WgpuRasterizer, records: &wgpu::Buffer) -> wgpu::BindGroup {
        crate::bindings::group(&r.device, "display composition regions", &r.scene_pipelines.scale.records,
            [wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: records, offset: 0, size: NonZeroU64::new(96) }),
                wgpu::BindingResource::Sampler(&r.scene_pipelines.resample.sampler)])
    }
    pub fn begin(&mut self) { self.cursor = 0; }
    #[cfg(test)]
    pub fn storage_bytes(&self) -> u64 { self.records.size() }
    pub(super) fn binding(
        r: &WgpuRasterizer,
        source: &wgpu::TextureView,
        base: &wgpu::TextureView,
        output: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        Self::inputs(r, [source, base, &r.empty_view, &r.empty_view], output)
    }
    pub(super) fn inputs(r: &WgpuRasterizer, sources: [&wgpu::TextureView; 4], output: &wgpu::TextureView) -> wgpu::BindGroup {
        crate::bindings::group(
            &r.device,
            "display composition images",
            &r.scene_pipelines.scale.output(output.texture().format()).inputs,
            [
                wgpu::BindingResource::TextureView(sources[0]),
                wgpu::BindingResource::TextureView(sources[1]),
                wgpu::BindingResource::TextureView(output),
                wgpu::BindingResource::TextureView(sources[2]),
                wgpu::BindingResource::TextureView(sources[3]),
            ],
        )
    }
    pub(super) fn write_batch(&mut self, r: &mut WgpuRasterizer, encoder: &mut crate::submission::CommandEncoder, count: usize, fill: impl FnOnce(&mut wgpu::BufferViewMut, usize)) -> Result<(wgpu::BindGroup, u32), GpuRasterError> {
        if count == 0 { return Ok((self.record_binding.clone(), 0)); }
        let (stride, max) = (u64::from(self.stride), r.device.limits().max_buffer_size);
        let total = (count as u64).checked_mul(stride).ok_or(GpuRasterError::ExtentUnsupported)?;
        let needed = u64::from(self.cursor).checked_mul(stride).and_then(|o| o.checked_add(total)).ok_or(GpuRasterError::ExtentUnsupported)?;
        let offset = if needed > self.records.size() || needed > max || needed - stride > u64::from(u32::MAX) {
            let size = needed.checked_next_power_of_two().map_or(max, |n| n.min(max));
            if total > size || total - stride > u64::from(u32::MAX) { return Err(GpuRasterError::ExtentUnsupported); }
            *self = Self::with_capacity(r, size, self.charge.tier());
            0
        } else { u64::from(self.cursor) * stride };
        r.uploads.write_mapped(encoder, &self.records, offset, total, |mapped| fill(mapped, self.stride as usize))?;
        self.cursor = (offset / stride + count as u64) as u32;
        Ok((self.record_binding.clone(), offset as u32))
    }
    pub(super) fn write_words(dst: &mut [u8], values: &[u32]) {
        for (slot, value) in dst.as_chunks_mut::<4>().0.iter_mut().zip(values) { *slot = value.to_le_bytes(); }
    }
    pub(super) fn reduction_record(float_depth: bool, mut values: [u32; 24]) -> [u32; 24] {
        if float_depth && values[7] & 128 != 0 { values[7] |= 16; }
        values
    }
    fn write_reduction(&mut self, r: &mut WgpuRasterizer, encoder: &mut crate::submission::CommandEncoder, values: [u32; 24]) -> Result<(wgpu::BindGroup, u32), GpuRasterError> {
        let mut bytes = [0; 96];
        Self::write_words(&mut bytes, &Self::reduction_record(r.document_color().depth.is_float(), values));
        self.write_batch(r, encoder, 1, |mapped, _| mapped.slice(..96).copy_from_slice(&bytes))
    }
    fn reduce(&mut self, r: &mut WgpuRasterizer, encoder: &mut crate::submission::CommandEncoder,
        values: [u32; 24], binding: &wgpu::BindGroup, label: &str, format:wgpu::TextureFormat,
    ) -> Result<(), GpuRasterError> {
        let (records, offset) = self.write_reduction(r, encoder, values)?;
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some(label), timestamp_writes: None,
        });
        pass.set_pipeline(&r.scene_pipelines.scale.output(format).reduce);
        pass.set_bind_group(0, &records, &[offset]);
        pass.set_bind_group(1, binding, &[]);
        pass.dispatch_workgroups(values[2].div_ceil(8), values[3].div_ceil(8), 1);
        Ok(())
    }

}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Evaluation { Display, Tiled(usize), Native }
impl Evaluation {pub fn fine_capacity(self)->Option<usize> {match self {Self::Tiled(capacity)=>Some(capacity),_=>None}}}
fn fine_source(evaluation:Evaluation,preview:Option<&layer_render::TransformPreview>,id:SourceTarget)->bool {
    evaluation.fine_capacity().is_some() && preview.is_some_and(|preview|preview.contains(id))
}

#[derive(Clone, Copy)]
pub(crate) struct Request {
    pub plan: display_mips::Plan,
    pub evaluation: Evaluation,
}

enum Destination<'a> { View, Overview(&'a Cache, PixelRect), Navigator, Preview }

pub(crate) struct Cache {
    pub(super) submission_valid: Option<Arc<std::sync::atomic::AtomicBool>>,
    pub evaluation: Evaluation,
    pub plan: display_mips::Plan,
    precision: crate::display_precision::DisplayPrecision,
    color: layer_core::color::DocumentColor,
    output: Vec<Image>,
    output_charge: crate::residency::Charge,
    used: Vec<scratch::Usage>,
    pub(crate) pixels: pages::Pixels,
    cells: std::sync::Mutex<pages::Cells>,
    above: pages::Pixels,
    above_revision: Option<(graph::Node,u64)>,
    pages: Pages,
    window: pages::WindowId,
    pub geometry: wgpu::Buffer,
    _geometry_charge: crate::residency::Charge,
    layer_count: usize,
    overview: Option<Box<Cache>>,
    preparing: Vec<crate::frame_demand::UnitWait>,
    declaring: bool,
    distant: bool,
    exact_tile: Option<Image>,
    graph: graph::Graph,
    transform: Option<layer_render::TransformPreview>,
    retired: Option<Box<Cache>>,
    previous: Option<Box<Cache>>,
    neighbour: Option<Box<Cache>>,
    standing: Option<Arc<crate::residency::Lease>>,
    parked_scene: Option<SceneSnapshot>,
    complete: bool,
    outshone: Option<u64>,
    samples_next: bool,
    contact: bool,
    previewed: bool,
    gesture: Option<contact::Contact>,
    stroked: Option<Arc<SignatureFrame>>,
    follows_stroke: bool,
    presented: pages::Accuracy,
    asked: Option<pages::Asked>,
    streaming: refinement::Streaming,
    pivot_waiting: Option<crate::frame_demand::UnitWait>,
    pivot_refusal: Option<crate::frame_demand::UnitWait>,
    reduction_wait: Option<crate::frame_demand::UnitWait>,
    pivot_pending: bool,
    pivot_edit: Option<(OccurrenceHandle,layer_core::raster::ContentStamp,bool)>,
    pointer: Option<[f32;2]>,
    underived: pages::Backlog,
    unabsorbed: pages::Backlog,
    cohort: crate::scene::sources::Cohort,
    paired: Vec<pages::Paired>,
    pairing: pages::Pairing,
    staged: Vec<pages::Held>,
}

fn requires_native_effects(scene:SceneView<'_>,level:i32)->bool {
    level<=0 && scene.order().iter().any(|handle|scene.visible(*handle)
        && scene.effect(*handle).is_some_and(|effect|
            (effect.program.resolution==layer_core::EffectResolution::Native && !native_pointwise_alpha(effect.program)) || effect.program.image_boundary()))
}

fn fine_request_capacity(r:&WgpuRasterizer,packet:FramePacket<'_>,plan:display_mips::Plan)->Option<usize> {
    #[cfg(test)]
    if r.test.exact_display || r.test.reference {return None;}
    let preview=r.transform_preview.as_ref()?;
    let [entry] = preview.targets.as_slice() else {return None;};
    if plan.level<=0 || plan.bounds!=PixelRect::full(plan.extent) || packet.scene.target_extent(entry.target)!=plan.extent
        || !matches!(entry.target,SourceTarget::Paint(_))
        || r.layer_masks.definitions.contains_key(&entry.target)
        || !r.transforms.as_ref()?.fine_compatible(preview.transaction,entry) {return None;}
    let owner=packet.scene.source_owner(entry.target)?;
    if !packet.scene.visible(owner) || packet.scene.effect(owner).is_some() {return None;}
    let extent=packet.scene.target_extent(entry.target);
    let coarse_plans:Vec<_>=paint_transform::display_plans(packet.scene,entry.target,1,r.transforms.as_ref()?.input_requirements(preview.transaction,entry,1,packet.scene).1).collect();
    if coarse_plans.iter().any(|plan|plan.size.into_iter().any(|n|n>r.device.limits().max_texture_dimension_2d)) {return None;}
    if let Some(capacity)=r.transforms.as_ref()?.fine_capacity(preview.transaction,entry) {return (capacity<=48).then_some(capacity);}
    let kept=paint_transform::keeps_pixels(entry.selection.as_ref(),PixelRect::full(extent));
    let coarse_bytes=coarse_plans.into_iter().try_fold(0u64,|bytes,plan|bytes.checked_add(plan.pixel_bytes_through(display_mips::MAX_LEVEL)))?;
    let available=r.memory.retention_grant().min(r.memory.display_limit())
        .saturating_sub(r.composition_storage_bytes()+r.navigator.storage_bytes()+r.retired_display_bytes.used()+r.memory.working_limit()+coarse_bytes);
    (1..=page_coordinates(PixelRect::full(extent)).count().clamp(1,48)).rev()
        .find(|capacity|paint_transform::fine_bytes(*capacity,kept)<=available)
}


pub(crate) fn request(r: &WgpuRasterizer, packet: FramePacket<'_>) -> Result<Request, GpuRasterError> {
    display_mips::Plan::new(packet.document_extent)?;
    display_mips::view_bounds(packet.view, packet.document_extent, 0)?;
    #[cfg(test)]
    if r.test.reference {
        return Ok(Request { plan: display_mips::Plan::at(packet.document_extent, 0), evaluation: Evaluation::Native });
    }
    let level = display_mips::view_level(packet.view.document_to_surface, display_mips::MAX_VIEW_LEVEL).ok_or(GpuRasterError::InvalidExtent)? as i32;
    let coarsest = display_mips::Plan::new(packet.document_extent)?.level;
    let limit = r.memory.display_limit();
    let mut sharpest = Err(GpuRasterError::ExtentUnsupported);
    for level in level..=coarsest.max(level) {
        let request = request_at(r, packet, level);
        if request.as_ref().is_ok_and(|request| window_bytes(r, packet, request.plan) <= limit) { return request; }
        if matches!(sharpest, Err(GpuRasterError::ExtentUnsupported)) { sharpest = request; }
    }
    sharpest
}

fn window_bytes(r: &WgpuRasterizer, packet: FramePacket<'_>, plan: display_mips::Plan) -> u64 {
    let next = display_mips::Plan::window(plan.extent, plan.level + 1, plan.bounds);
    let overview = needs_overview(plan).then(|| overview_plan(plan, r.memory.display_limit()).size);
    let texel = u64::from(r.display_precision(packet.scene).format().block_copy_size(None).unwrap());
    [plan.size, next.size].into_iter().chain(overview).map(|size| size.map(u64::from).into_iter().product::<u64>() * texel).sum()
}

/// The display request at `level`, or ExtentUnsupported when its native
/// window would exceed the display budget or a texture.
fn request_at(r: &WgpuRasterizer, packet: FramePacket<'_>, level: i32) -> Result<Request, GpuRasterError> {
    let plan = view_plan(packet, level).ok_or(GpuRasterError::InvalidExtent)?;
    let input = input_plan(plan, packet.scene,r.scene.as_ref().map(|s|&s.object_spatial));
    let mut transform_bytes=0u64;
    let mut transform_fits=true;
    for source in transform_plans(r, plan, packet.scene) {
        if source.size.iter().any(|size| *size > r.device.limits().max_texture_dimension_2d) {
            transform_fits = false;
        }
        transform_bytes = transform_bytes.saturating_add(source.pixel_bytes_through(display_mips::MAX_LEVEL));
    }
    let transform_room = r.memory.retention_grant().min(r.memory.display_limit())
        .saturating_sub(r.composition_storage_bytes() + r.navigator.storage_bytes() + r.retired_display_bytes.used() + r.memory.working_limit());
    let fits = transform_fits && (transform_bytes == 0 || transform_bytes <= transform_room) && targets(r, packet, r.scale_display.as_ref().and_then(Cache::contact_target)).all(|(_, id)| {
        let source = source_plan(input, source_frame(r.scene.as_ref().map(|s| &s.scale_sources), packet.scene, id), packet.scene.target_extent(id), r.moving_layer == packet.scene.source_owner(id), 0);
        (plan.level == 0 && source.level == 0) || source.size.iter().all(|size| *size <= r.device.limits().max_texture_dimension_2d)
    });
    let native_effects=requires_native_effects(packet.scene,level);
    let native = input.size.iter().any(|n| *n > r.device.limits().max_texture_dimension_2d) || !fits || native_effects;
    #[cfg(test)]
    let native = native || r.test.exact_display;
    let evaluation = if native && !native_effects {fine_request_capacity(r,packet,plan).map_or(Evaluation::Native,Evaluation::Tiled)}
        else if native_effects {Evaluation::Native}
        else {Evaluation::Display};
    let plan = view_plan(packet, level).ok_or(GpuRasterError::InvalidExtent)?;
    if plan.size.iter().any(|n| *n > r.device.limits().max_texture_dimension_2d) {
        return Err(GpuRasterError::ExtentUnsupported);
    }
    Ok(Request { plan, evaluation })
}

/// Where a source's reduced levels lie in the document: its pixels moved
/// right and down by `phase`, then by `shift`. The levels share the
/// document's texels while `shift` is a whole number of pages; otherwise the
/// source is moving and its levels are resampled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct SourceFrame {
    pub phase: [u32; 2],
    pub shift: [i64; 2],
}
impl SourceFrame {
    pub(super) fn at(origin: [i64; 2], phase: [u32; 2]) -> Self {
        Self { phase, shift: [origin[0] - i64::from(phase[0]), origin[1] - i64::from(phase[1])] }
    }
    pub(super) fn origin(self) -> [i64; 2] { [self.shift[0] + i64::from(self.phase[0]), self.shift[1] + i64::from(self.phase[1])] }
    pub(super) fn aligned(self) -> bool { self.shift.iter().all(|v| v.rem_euclid(i64::from(PAGE_SIZE)) == 0) }
    pub(super) fn extent(self, extent: [u32; 2]) -> [u32; 2] { [extent[0] + self.phase[0], extent[1] + self.phase[1]] }
    /// The pixels of the levels, `extent` pixels of source large, that `region` covers.
    pub(super) fn local(self, region: DocRect, extent: [u32; 2]) -> PixelRect {
        region.translated(self.shift.map(|v| -v)).in_frame(self.extent(extent))
    }
    pub(super) fn document(self, region: PixelRect) -> DocRect { DocRect::from(region).translated(self.shift) }
    /// `plan` of the levels, placed in the document.
    pub(super) fn placed(self, mut plan: display_mips::Plan) -> display_mips::Plan {
        plan.doc_bounds = self.document(plan.bounds);
        plan
    }
}
pub(super) fn source_frame(sources: Option<&Sources>, scene: SceneView<'_>, id: SourceTarget) -> SourceFrame {
    let origin = scene.target_offset(id);
    SourceFrame::at(origin, sources.and_then(|sources| sources.entries.get(&id)).map_or_else(|| crate::scene::page_phase(origin), |source| source.phase))
}

pub(super) fn source_level(level: i32, frame: SourceFrame, moving: bool, preview: u32) -> u32 {
    (level.clamp(0, 4) as u32).saturating_sub(u32::from(!frame.aligned())).saturating_sub(u32::from(moving && frame.aligned())).max(preview)
}

fn native_pointwise_alpha(program: &layer_core::EffectProgram) -> bool {
    program.resolution == layer_core::EffectResolution::Native
        && program.kind == layer_core::EffectKind::Adjustment && program.alpha == layer_core::EffectAlpha::Filter
        && !program.image_boundary() && program.auxiliary.is_none()
}

/// The pixels of the levels that `required` document pixels need, and the
/// part of them a finer cache still covers.
fn local_damage(required: &[DocRect], covered: PixelRect, frame: SourceFrame, extent: [u32; 2], level: u32, moving: bool) -> (Damage, PixelRect) {
    let local = |region: DocRect| frame.local(region, extent);
    if frame.aligned() && !moving { return (Damage::from_regions(required.iter().copied().map(local)), local(covered.into())); }
    (Damage::from_regions(required.iter().map(|region| local(*region).expand(1 << level, frame.extent(extent)))), PixelRect::EMPTY)
}

fn source_plan(output: display_mips::Plan, frame: SourceFrame, extent: [u32; 2], moving: bool, preview: u32) -> display_mips::Plan {
    let level = source_level(output.level, frame, moving, preview);
    let bounds = frame.local(output.doc_bounds, extent);
    let extent = frame.extent(extent);
    let bounds = if frame.aligned() && !moving { bounds } else { bounds.expand(1 << level, extent) };
    let coarse = source_coarse_level(display_mips::Plan::at(extent, level as i32));
    let bounds = if bounds.is_empty() { PixelRect::EMPTY } else {
        paint_transform::aligned(bounds.expand(2 << coarse, extent), PAGE_SIZE.max(1 << coarse), extent)
    };
    display_mips::Plan::window(extent, level as i32, bounds)
}

fn view_plan(packet: FramePacket<'_>, level: i32) -> Option<display_mips::Plan> {
    let extent = packet.document_extent;
    let visible = display_mips::view_bounds(packet.view, extent, 2 << level).ok()?;
    if visible.is_empty() { return display_mips::Plan::new(extent).ok(); }
    let span = display_mips::cell_span(level);
    let bounds = paint_transform::aligned(visible.expand(span, extent), span, extent);
    Some(display_mips::Plan::window(extent, level, bounds))
}

pub(super) fn waiting_on(scene: &Scene, r: &WgpuRasterizer, declarations: u64, error: &GpuRasterError) -> Option<crate::frame_demand::UnitWait> {
    use crate::frame_demand::{Allowance, Producer, UnitWait};
    match error {
        GpuRasterError::Waiting(waiting) => Some(UnitWait::parked(waiting.need().clone(), Allowance::Fresh)),
        GpuRasterError::NotPublished => Some(UnitWait::input(Producer::Declaration(declarations))),
        _ if scene.compiling() => Some(UnitWait::input(Producer::Compile(Arc::new(scene.pending_pipelines.clone())))),
        _ => r.image_decode_waiting().then(|| UnitWait::input(Producer::decode(r))),
    }
}

fn outgrown(r: &WgpuRasterizer, class: Class) -> crate::residency::Blocked { r.scene_tiers.display.wanting(class, 0) }

pub(crate) fn is_bounded(scene: SceneView<'_>) -> bool {
    !scene.order().iter().any(|handle| scene.visible(*handle) && scene.effect(*handle).is_some_and(|effect| effect.program.image_boundary()))
}
pub(super) fn bounded(scene: SceneView<'_>) -> bool {
    #[cfg(test)]
    crate::test_support::PassCounts { footprint_builds: 1, ..Default::default() }.record();
    is_bounded(scene)
}
fn effect_radius(scene: SceneView<'_>, level: i32) -> Option<u32> {
    stack::support(scene, level as u32)
}
fn input_plan(plan: display_mips::Plan, scene: SceneView<'_>, objects:Option<&object_spatial::SpatialIndex>) -> display_mips::Plan {
    if effect_radius(scene, plan.level) == Some(0) { return plan; }
    let level = plan.level as u32;
    let bounds = images::dependency_window(scene, plan.doc_bounds, level, objects).aligned(PAGE_SIZE.max(1 << level));
    let size = bounds.size().unwrap_or([1 << 24; 2]);
    let mut result = display_mips::Plan::window(plan.extent, plan.level, PixelRect::full(size));
    result.doc_bounds = bounds;
    result
}

fn unit_plan(input: display_mips::Plan, scene: SceneView<'_>, region: PixelRect, tiled: bool, objects: Option<&object_spatial::SpatialIndex>) -> display_mips::Plan {
    if tiled || bounded(scene) { return input; }
    let cells = DocRect::from(region).aligned(display_mips::cell_span(input.level));
    let window = images::dependency_window(scene, cells, input.level as u32, objects).aligned(display_mips::doc_align(input.level));
    let margin: [i64; 2] = std::array::from_fn(|axis| (cells.min[axis] - window.min[axis]).max(window.max[axis] - cells.max[axis]));
    let bounds = DocRect { min: std::array::from_fn(|axis| cells.min[axis] - margin[axis]), max: std::array::from_fn(|axis| cells.max[axis] + margin[axis]) };
    let Ok(size) = bounds.size() else { return input; };
    if size.into_iter().zip(input.size).any(|(a, b)| a > b) { return input; }
    let mut result = display_mips::Plan::window(input.extent, input.level, PixelRect::full(size));
    result.doc_bounds = bounds;
    result
}

fn needs_overview(plan: display_mips::Plan) -> bool { plan.bounds != PixelRect::full(plan.extent) }

fn overview_plan(plan: display_mips::Plan, display_limit: u64) -> display_mips::Plan {
    let coarsest = display_mips::Plan::new(plan.extent).unwrap().level;
    let texel = u64::from(crate::display_precision::DisplayPrecision::Full.format().block_copy_size(None).unwrap());
    let texels = display_mips::MAX_OVERVIEW_TEXELS.min(display_limit / display_mips::OVERVIEW_SHARE_OF_DISPLAY / texel);
    let level = (display_mips::MAX_VIEW_LEVEL as i32..coarsest).find(|level| {
        let size = display_mips::texel_size(plan.extent, *level);
        size.iter().all(|side| *side <= display_mips::MAX_OVERVIEW_SIDE) && size.map(u64::from).into_iter().product::<u64>() <= texels
    }).unwrap_or(coarsest);
    display_mips::Plan::at(plan.extent, level.max(plan.level + 1))
}

pub(super) fn paint_has_input(
    r: &WgpuRasterizer,
    packet: FramePacket<'_>,
    handle: OccurrenceHandle,
    target: SourceTarget,
    contact: Option<SourceTarget>,
) -> bool {
    let scene = packet.scene;
    contact == Some(target)
        || stack::has_content(r, scene, handle)
        || scene.paint_source(handle).is_some_and(|paint| !paint.raster.is_empty() || !paint.operations.is_empty())
        || packet.dab_batches.iter().any(|batch| batch.target == target)
        || r.transform_preview.as_ref().is_some_and(|preview| preview.targets.iter().any(|entry| entry.target == target))
}

fn target_eligible(
    r: &WgpuRasterizer,
    packet: FramePacket<'_>,
    handle: OccurrenceHandle,
    target: SourceTarget,
    contact: Option<SourceTarget>,
) -> bool {
    #[cfg(test)]
    crate::test_support::PassCounts { source_target_visits: 1, ..Default::default() }.record();
    let scene = packet.scene;
    let Some(occurrence) = scene.occurrence(handle) else { return false; };
    let visible = scene.visible(handle);
    match target {
        SourceTarget::Paint(_) => visible && occurrence.is_artwork() && occurrence.kind() == LayerKind::Paint
            && paint_has_input(r, packet, handle, target, contact),
        SourceTarget::Coverage(_) => scene.mask(handle).is_some_and(|(mask, _)| mask.enabled && (packet.inspect_mask == Some(handle) || visible)),
        SourceTarget::Selection(_) => false,
    }
}

fn targets<'r, 'p: 'r>(
    r: &'r WgpuRasterizer,
    packet: FramePacket<'p>,
    contact: Option<SourceTarget>,
) -> impl Iterator<Item = (OccurrenceHandle, SourceTarget)> + 'r {
    packet.scene.order().iter().copied().flat_map(move |handle| {
        let scene = packet.scene;
        let paint = scene.source_target(handle).filter(|&target| target_eligible(r, packet, handle, target, contact));
        let mask = scene.mask(handle).map(|(mask, _)| SourceTarget::Coverage(mask.source))
            .filter(|&target| target_eligible(r, packet, handle, target, contact));
        paint.into_iter().chain(mask).map(move |target| (handle, target))
    })
}

fn use_tiles(_r:&WgpuRasterizer,_plan:display_mips::Plan,packet:FramePacket<'_>,_scene:Option<&Scene>)->bool {
    bounded(packet.scene)
}

fn transform_plans<'a>(r: &'a WgpuRasterizer, plan: display_mips::Plan, scene: SceneView<'a>)
    -> impl Iterator<Item = display_mips::Plan> + 'a {
    let active = r.transform_preview.iter().filter(move |_| plan.level > 0)
        .flat_map(|preview| preview.targets.iter().map(move |entry| (preview.transaction, entry)))
        .filter(|(_, entry)| !entry.target.is_coverage())
        .map(move |(transaction, entry)| {
            let level = paint_transform::input_level(plan.level as u32, entry, scene.target_extent(entry.target));
            let (level, windows) = r.transforms.as_ref().map_or_else(
                || (level, paint_transform::scene_windows(scene, entry.target, entry.selection.as_ref())),
                |transforms| transforms.input_requirements(transaction, entry, level, scene));
            (entry.target, level, windows)
        });
    let standby = r.moving_pixels.iter().filter(move |_| r.transform_preview.is_none() && plan.level > 0)
        .filter(move |(target, _)| matches!(target, SourceTarget::Paint(_)) && scene.raster(*target).is_some())
        .map(move |(target, selection)| {
            let level = paint_transform::sampling::selection_level(plan.level as u32, Some(selection), scene.target_extent(*target));
            let (level, windows) = r.transforms.as_ref().unwrap().standby_requirements(scene, *target, selection, level);
            (*target, level, windows)
        });
    active.chain(standby).flat_map(move |(target, level, windows)| paint_transform::display_plans(scene, target, level, windows))
}

#[cfg(test)]
pub(crate) mod tests;

pub(super) fn centre_distance(view:layer_render::ViewState,region:PixelRect)->u64 {
    let [a,b,c,d,x,y]=view.document_to_surface.map(f64::from);
    let center=[f64::from(region.min_x()+region.max_x())*0.5,f64::from(region.min_y()+region.max_y())*0.5];
    let offset=[a*center[0]+c*center[1]+x-f64::from(view.width_px)*0.5,b*center[0]+d*center[1]+y-f64::from(view.height_px)*0.5];
    (offset[0]*offset[0]+offset[1]*offset[1]) as u64
}
fn dab_centre(packet:FramePacket<'_>)->Option<[f32;2]> {
    let (batch,damage)=packet.dab_batches.iter().rev().filter(|batch|batch.dab_count!=0).find_map(|batch| {
        let dabs=packet.dabs.get(batch.first_dab as usize..).and_then(|dabs|dabs.get(..batch.dab_count as usize)).unwrap_or_default();
        if !dabs.iter().any(|dab|dab.is_second_tip()) || batch.style.second_brush_paints_outside_main() {return Some((batch,batch.damage));}
        dabs.iter().filter(|dab|!dab.is_second_tip()).map(|dab|dab.bounds()).reduce(layer_core::Rect::union).map(|rect|(batch,rect))
    })?;
    let offset=layer_core::offsets::point(packet.scene.target_offset(batch.target));
    Some([(damage.min.x+damage.max.x)*0.5+offset.x,(damage.min.y+damage.max.y)*0.5+offset.y])
}
fn centred(mut view:layer_render::ViewState,center:[f32;2])->layer_render::ViewState {
    let [a,b,c,d,_,_]=view.document_to_surface;
    view.document_to_surface[4]=view.width_px as f32*0.5-a*center[0]-c*center[1];
    view.document_to_surface[5]=view.height_px as f32*0.5-b*center[0]-d*center[1];
    view
}
fn work_view(packet:FramePacket<'_>,level:i32)->layer_render::ViewState {
    let mut view=dab_centre(packet).map_or(packet.view,|center|centred(packet.view,center));
    let scale = display_mips::doc_per_texel(level);
    for value in &mut view.document_to_surface[..4] {*value*=scale;}
    view
}

fn nearest_pages(bounds:PixelRect,view:layer_render::ViewState,limit:usize,held:impl IntoIterator<Item=[u32;2]>,needed:impl Fn(&[u32;2])->bool)->Vec<[u32;2]> {
    if limit==0 || bounds.is_empty() {return Vec::new();}
    let [a,b,c,d,tx,ty]=view.document_to_surface.map(f64::from);
    let det=a*d-b*c;
    let surface=[f64::from(view.width_px)*0.5-tx,f64::from(view.height_px)*0.5-ty];
    let center=[(d*surface[0]-c*surface[1])/det,(a*surface[1]-b*surface[0])/det];
    let held=held.into_iter().collect::<BTreeSet<_>>();
    let distance=|coordinate:[u32;2]| {
        let rect=page_rect(coordinate);
        let dx=f64::from(rect.min_x()+rect.max_x())*0.5-center[0];
        let dy=f64::from(rect.min_y()+rect.max_y())*0.5-center[1];
        ((dx*dx+dy*dy).to_bits(),!held.contains(&coordinate),coordinate)
    };
    let mut result=Vec::new();
    let first=bounds.min_x()/PAGE_SIZE;let end=bounds.max_x().div_ceil(PAGE_SIZE);
    let column=((center[0]/f64::from(PAGE_SIZE)).ceil() as u32).saturating_sub(1).clamp(first,end-1);
    let mut nearest=std::collections::BinaryHeap::new();
    for row in bounds.min_y()/PAGE_SIZE..bounds.max_y().div_ceil(PAGE_SIZE) {nearest.push(std::cmp::Reverse(distance([column,row])));}
    while let Some(std::cmp::Reverse((_,_,coordinate)))=nearest.pop() {
        if needed(&coordinate) {result.push(coordinate);if result.len()==limit {break;}}
        let [x,y]=coordinate;
        if x<=column && x>first {nearest.push(std::cmp::Reverse(distance([x-1,y])));}
        if x>=column && x+1<end {nearest.push(std::cmp::Reverse(distance([x+1,y])));}
    }
    result
}

fn source_coarse_level(plan: display_mips::Plan) -> u32 {
    display_mips::Plan::new(plan.extent).map_or(8, |p| p.level as u32).max(plan.level as u32 + 2)
}

fn dab_reach(r: &WgpuRasterizer, packet: FramePacket<'_>) -> Vec<DocRect> {
    let mut out = Vec::new();
    let mut stamp_targets = BTreeSet::new();
    for batch in packet.dab_batches {
        if uses_stamp_storage_batch(batch) && batch.kind != DabBatchKind::Preview {
            if stamp_targets.insert(batch.target) {
                let offset = packet.scene.target_offset(batch.target);
                for rect in r.stamp_frame_damage_regions(batch.target) {
                    let translated = DocRect::from(rect).translated(offset);
                    if !translated.is_empty() {
                        out.push(translated);
                    }
                }
            }
            continue;
        }
        let offset = packet.scene.target_offset(batch.target).map(|value| value as f64);
        let at = |value: f32, axis: usize, round: fn(f64) -> f64| round(f64::from(value) + offset[axis]) as i64;
        let reach = DocRect {
            min: [at(batch.damage.min.x, 0, f64::floor), at(batch.damage.min.y, 1, f64::floor)],
            max: [at(batch.damage.max.x, 0, f64::ceil), at(batch.damage.max.y, 1, f64::ceil)],
        };
        if !reach.is_empty() {
            out.push(reach);
        }
    }
    out
}

fn samples_next(view:layer_render::ViewState,level:i32)->bool {
    let [a,b,c,d,_,_]=view.document_to_surface.map(f64::from);
    let reach=[a.hypot(b),c.hypot(d),a.hypot(c),b.hypot(d)].into_iter().fold(0.,f64::max)/(a*d-b*c).abs();
    reach>f64::from(display_mips::doc_per_texel(level))*0.8f64.exp2()
}

fn coarse_level(plan: display_mips::Plan) -> i32 {
    plan.level + i32::from(plan.size.iter().any(|size| *size > display_mips::MAX_SIDE))
}


impl Cache {
    pub(crate) fn pointer(&self)->Option<[f32;2]> {self.pointer}
    pub fn select(
        previous: Option<Self>,
        r: &WgpuRasterizer,
        packet: FramePacket<'_>,
        request: Request,
    ) -> (Self, bool) {
        let Request {plan,evaluation}=request;
        let required=display_mips::view_bounds(packet.view,plan.extent,2<<plan.level).expect("admitted display view");
        let Some(mut old)=previous else {
            let mut cache=Self::new(r,request,packet.scene.order().len());
            cache.update_samples_next(packet.view);
            return (cache,true);
        };
        if old.plan.extent==plan.extent && old.plan.level==plan.level && old.plan.bounds.intersect(required)==required
            && old.layer_count==packet.scene.order().len() {
            old.evaluation=evaluation;old.transform=r.transform_preview.clone();old.release_previous(r,packet);
            old.update_samples_next(packet.view);
            return (old,false);
        }
        old.clear_paired();
        let neighbour=old.neighbour.take();
        if old.plan!=plan && old.overview.as_ref().is_some_and(|overview|overview.plan==plan) {
            let (mut next,replaced)=Self::select(old.overview.take().map(|overview|*overview),r,packet,request);
            old.exit_contact();
            let owed=next.owes_absorption();
            next.retired=next.keep_shown(Box::new(old),owed).filter(|old|owed || old.has_direct_cells());
            next.update_samples_next(packet.view);
            return (next,replaced);
        }
        let returning=match neighbour.filter(|cache|cache.returns_to(r,&old,packet,plan,required)) {
            Some(cache)=>Some(cache),
            None if old.previous.as_deref().is_some_and(|cache|cache.returns_to(r,&old,packet,plan,required))=>old.previous.take(),
            None=>None,
        };
        if let Some(mut next)=returning.map(|cache|*cache) {
            old.exit_contact();
            next.standing=None;next.parked_scene=None;next.evaluation=evaluation;next.transform=r.transform_preview.clone();next.pivot_edit=old.pivot_edit;next.pointer=old.pointer;
            if old.complete && old.parks_beside(r,&next) {next.park(r,Box::new(old));}
            else if old.has_direct_cells() {next.retired=Some(Box::new(old));}
            next.update_samples_next(packet.view);
            return (next,true);
        }
        let mut next=Self::new(r,request,packet.scene.order().len());
        next.pages=old.pages.clone();next.window=old.window;next.graph=old.graph.without_pixels();next.pivot_edit=old.pivot_edit;next.pointer=old.pointer;
        let mut old=Some(Box::new(old));
        if let Some(overview)=&mut next.overview {
            overview.pages=next.pages.clone();overview.window=next.window;
            let previous=if old.as_ref().is_some_and(|old|old.plan==overview.plan) {old.take()}
                else {old.as_mut().filter(|old|old.overview.as_ref().is_some_and(|cache|cache.plan==overview.plan)).and_then(|old|old.overview.take())};
            if let Some(mut previous)=previous {
                previous.exit_contact();
                previous.pages=next.pages.clone();previous.window=next.window;previous.evaluation=Evaluation::Display;
                next.overview=Some(previous);
            }
        }
        if let Some(old)=&old {old.exit_contact();}
        let view=old.as_ref().is_some_and(|old|old.plan.extent==plan.extent && old.layer_count==next.layer_count);
        let covers_required = |old: &Cache| old.plan.level > plan.level
            && old.pixels.committed_root().is_some_and(|root| root.covers(required));
        match old {
            Some(old) if view && (old.picture().is_some() || covers_required(&old))=>next.stand_in_for(old),
            Some(mut old)=>{
                next.previous=old.previous.take().filter(|_|view);
                let owed=next.overview.as_deref().is_some_and(Cache::owes_absorption);
                if let Some(old)=next.keep_shown(old,owed) {
                    match next.overview.as_deref_mut().filter(|_|owed) {
                        Some(overview)=>overview.retired=Some(old),
                        None=>next.retired=Some(old).filter(|old|old.has_direct_cells()),
                    }
                }
            },
            None=>{},
        }
        next.release_previous(r,packet);
        next.update_samples_next(packet.view);
        (next,true)
    }

    fn update_samples_next(&mut self, view: layer_render::ViewState) {
        self.samples_next = samples_next(view, self.plan.level);
        if let Some(overview) = &mut self.overview {
            overview.samples_next = samples_next(view, overview.plan.level);
        }
    }

    fn stand_in_for(&mut self,mut old:Box<Self>) {
        old.unlink();
        drop(old.trim_scratch(true));
        self.previous=Some(old);
    }
    pub(crate) fn release_stand_in(&mut self)->bool {self.previous.take().is_some()}
    fn surrender_links(&mut self,drawn:bool,visible:PixelRect,sources:&crate::scene::sources::DecodedTiles,device:&crate::PipelineDevice,queue:&wgpu::Queue)->bool {
        let mut released=self.release_contact_holds(true,sources,device,queue);
        let covered=drawn && self.outshone.is_none();
        let keep_over=!covered && self.outshone.is_none() && self.overview.as_deref().is_some_and(|o|o.presentable().is_some());
        let keep_prev=!covered && !(keep_over && self.overview.as_deref().is_some_and(|o|o.picture().is_some() && o.whole_picture_in_view().is_some())) && self.previous.as_deref().is_some_and(|p|p.presentable().is_some());
        for (link,keep) in [(&mut self.retired,false),(&mut self.neighbour,false),(&mut self.previous,keep_prev),(&mut self.overview,keep_over)] {
            if let Some(level)=link.as_deref_mut() {
                let drawn=level.pixels.committed_root().is_some_and(|root|root.covers(visible));
                released|=level.surrender_links(drawn,visible,sources,device,queue);
                if !keep && !level.has_unsubmitted_contact() {*link=None;released=true;}
            }
        }
        if self.previous.is_none() {self.outshone=None;}
        released|=!self.staged.is_empty() || !self.paired.is_empty() || !self.cohort.is_empty();
        (self.staged,self.paired,self.cohort,self.streaming,self.pivot_waiting,self.pivot_refusal,self.reduction_wait)=Default::default();
        self.requeue_pending_cells();
        released
    }
    pub(crate) fn surrender(&mut self,sources:&crate::scene::sources::DecodedTiles,device:&crate::PipelineDevice,queue:&wgpu::Queue)->(bool,Option<crate::residency::Batch>) {
        let visible=self.asked.and_then(|asked|display_mips::view_bounds(asked.view,self.plan.extent,0).ok()).unwrap_or(self.plan.bounds);
        let drawn=self.pixels.committed_root().is_some_and(|root|root.draws(visible));
        let (links,(pages,batch))=(self.surrender_links(drawn,visible,sources,device,queue),surrender_pages(&self.pages));
        (links || pages,batch)
    }
    fn clear_paired(&mut self) {
        self.paired.clear();
        if let Some(overview)=self.overview.as_deref_mut() {overview.paired.clear();}
    }
    fn unlink(&mut self) {self.previous=None;self.neighbour=None;self.parked_scene=None;}
    fn park(&mut self,r:&WgpuRasterizer,mut level:Box<Self>) {
        level.unlink();
        drop(level.trim_scratch(true));
        level.parked_scene=self.expected_frame().map(|frame|frame.scene_snapshot());
        let lease=r.scene_tiers.display.heap().lease(&Arc::default());
        lease.offer(level.window_bytes(),0);lease.stamp(Class::Prefetch);
        level.standing=Some(lease);
        self.neighbour=Some(level);
    }

    fn keep_shown(&mut self,mut old:Box<Self>,owed:bool)->Option<Box<Self>> {
        if self.pixels.committed_root().is_some() || self.previous.as_deref().is_some_and(|previous|previous.picture().is_some())
            || old.plan.extent!=self.plan.extent || old.layer_count!=self.layer_count {return Some(old);}
        if old.outshone.is_some() || old.pixels.committed_root().is_none() {
            if self.presentable().is_none() && let Some(geometry)=old.presentable().map(|cache|cache.geometry.clone())
                && let Some(shown)=old.take_presented_link(&geometry) {self.stand_in_for(shown);}
            return Some(old);
        }
        if owed {return Some(old);}
        self.stand_in_for(old);
        None
    }
    fn take_presented_link(&mut self,geometry:&wgpu::Buffer)->Option<Box<Self>> {
        for link in [&mut self.previous,&mut self.overview] {
            if link.as_deref().is_some_and(|cache|cache.geometry==*geometry) {return link.take();}
            if let Some(shown)=link.as_deref_mut().and_then(|cache|cache.take_presented_link(geometry)) {return Some(shown);}
        }
        None
    }

    pub fn new(r: &WgpuRasterizer, request: Request, layers: usize) -> Self {
        let Request { plan, evaluation } = request;
        let pages=r.scene.as_ref().map(|scene|scene.scale_pages.clone()).unwrap_or_default();
        let overview_plan=overview_plan(plan,r.memory.display_limit());
        let mut overview = needs_overview(plan)
            .then(|| Box::new(Self::new(r, Request { plan: overview_plan, evaluation:Evaluation::Display }, layers)));
        let window=pages::WindowId::new();
        if let Some(overview)=&mut overview {overview.pages=pages.clone();overview.window=window;}
        let geometry = Self::geometry(r, plan);
        Self {
            submission_valid: None,
            evaluation, plan, precision:crate::display_precision::DisplayPrecision::Full,color:r.document_color(),
            output: Vec::new(), output_charge:r.scene_tiers.gpu.charge(0),
            used: Vec::new(),
            pixels: Default::default(), cells:Default::default(), above:Default::default(),above_revision:None,pages,window,
            _geometry_charge:r.scene_tiers.windows.charge(geometry.size()),
            geometry,
            layer_count: layers,
            overview, preparing: Vec::new(), declaring: false, distant: false, exact_tile: None,
            graph: Default::default(), transform: r.transform_preview.clone(), retired: None, previous: None, neighbour: None, standing: None, parked_scene: None, complete: false, outshone: None, samples_next: true, contact: false, previewed: false, gesture: None, stroked: None, follows_stroke: false, presented: pages::Accuracy::Display, asked: None,
            streaming: Default::default(), pivot_waiting: None, pivot_refusal: None, reduction_wait: None, pivot_pending: false, pivot_edit: None, pointer: None, underived: Default::default(), unabsorbed: Default::default(), cohort: Default::default(),
            paired: Vec::new(), pairing: Default::default(), staged: Vec::new(),
        }
    }
    fn geometry(r: &WgpuRasterizer, plan: display_mips::Plan) -> wgpu::Buffer {
        let level = plan.level;
        let pages=pages::coordinates(plan.bounds,plan.level).count();
        let mut geometry = vec![0u32;8+pages.div_ceil(32).next_multiple_of(4).max(4)];
        geometry[0] = display_mips::doc_per_texel(level).to_bits();
        geometry[4..8].copy_from_slice(&[
            display_mips::doc_to_texel_floor(plan.bounds.min_x(), level),
            display_mips::doc_to_texel_floor(plan.bounds.min_y(), level),
            display_mips::doc_to_texel_ceil(plan.bounds.max_x(), level),
            display_mips::doc_to_texel_ceil(plan.bounds.max_y(), level),
        ]);
        r
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("display composition geometry"),
                contents: &geometry
                    .into_iter()
                    .flat_map(u32::to_le_bytes)
                    .collect::<Vec<_>>(),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            })
    }
    pub fn native_preview_input(&self,packet:FramePacket<'_>,id:SourceTarget)->bool {
        self.domains(packet,self.detail_or(cell_plan::Detail::Gesture))[1].contains(&id)
    }
    pub fn preview_level(&self, r: &WgpuRasterizer, packet: FramePacket<'_>, id: SourceTarget, contribution:bool) -> u32 {
        if self.evaluation == Evaluation::Native || self.plan.level <= 0 || r.watercolor_style(id).is_some() { return 0; }
        if !contribution && self.native_preview_input(packet,id) { return 0; }
        let frame = source_frame(r.scene.as_ref().map(|scene| &scene.scale_sources), packet.scene, id);
        if contribution && frame.phase != [0; 2] { return 0; }
        source_level(self.plan.level, frame, false, 0).min(crate::preview_block(packet.view.document_to_surface).ilog2())
    }
    fn fine_output_budget(&self,r:&WgpuRasterizer,scene:&Scene,retained:u64)->u64 {
        r.memory.retention_grant().min(r.memory.display_limit()).saturating_sub(self.frame_memory(r,retained)[0]
            +scene.working_bytes())
    }

    pub fn prepare_graph(&mut self, r: &WgpuRasterizer, packet: FramePacket<'_>, scene: &Scene) -> Result<(), GpuRasterError> {
        if !self.pages.same(&scene.scale_pages) {
            self.clear_paired();
            self.pages=scene.scale_pages.clone();
            if let Some(overview)=&mut self.overview {overview.pages=self.pages.clone();}
        }
        let sources=&scene.scale_sources;
        let held=self.contact_holds(r,packet);
        if let Some(overview)=&mut self.overview {overview.prepare_root(r,packet,sources,held)?;}
        self.prepare_root(r,packet,sources,held)?;
        self.note_pivot_edit();
        Ok(())
    }

    pub(super) fn retain_shared_work(&self,r:&WgpuRasterizer,packet:FramePacket<'_>,scene:&Scene,navigator:&Navigator) {
        let mut windows=Vec::new();
        self.append_wanted_work(r,packet,scene,true,&mut windows);
        navigator.append_wanted_work(self,r,packet,scene,&mut windows);
        self.pages.lock().unwrap().retain_work(&windows);
    }

    fn refinement_interest(&self,level:i32,region:PixelRect)->pages::Interest {
        let span=display_mips::cell_span(level);
        let key=pages::Key {level,coordinate:[region.min_x()/span,region.min_y()/span],format:wgpu::TextureFormat::Rgba32Float,
            ..self.page_key(self.graph.root.clone().unwrap(),region)};
        Self::exact_interest(key,region)
    }
    fn exact_interest(key:pages::Key,region:PixelRect)->pages::Interest {pages::Interest::new(key,Evaluation::Native,region,0)}
    fn parent_interest(&self,region:PixelRect)->pages::Interest {
        pages::Interest::new(self.page_key(self.graph.root.clone().unwrap(),region),self.evaluation,region,self.required_input_level())
    }

    fn append_wanted_work(&self,r:&WgpuRasterizer,packet:FramePacket<'_>,scene:&Scene,view:bool,windows:&mut Vec<pages::Interest>) {
        let sources=&scene.scale_sources;
        self.append_demanded_parents(r,packet,view,windows);
        if let Some(overview)=self.overview.as_deref().filter(|overview|!overview.held(r)) {
            overview.append_demanded_parents(r,packet,false,windows);
        }
        windows.extend(self.streamed_interests(packet.view));
        for cache in std::iter::once(self).chain(self.overview.as_deref()) {
            let [reduced,_]=cache.domains(packet,cache.detail(r,packet));
            let input=cache.input_plan(packet.scene);
            for (_,id) in targets(r,packet,cache.contact_target()).filter(|(_,id)|reduced.contains(id) && sources.entries.contains_key(id)
                && !fine_source(cache.evaluation,r.transform_preview.as_ref(),*id) && !r.transforms.as_ref().is_some_and(|t|t.display_source(*id))) {
                let plan=source_plan(input,source_frame(Some(sources),packet.scene,id),packet.scene.target_extent(id),r.moving_layer==packet.scene.source_owner(id),0);
                if !plan.bounds.is_empty() {windows.push(sources.entries[&id].interest(r,id,plan,plan.bounds,cache.evaluation));}
            }
        }
    }

    fn append_demanded_parents(&self,r:&WgpuRasterizer,packet:FramePacket<'_>,view:bool,windows:&mut Vec<pages::Interest>) {
        let mut added=BTreeSet::new();
        let whole=self.plan.level==0 && packet.dab_batches.is_empty() && refinement::refining(r) && stack::support(packet.scene,0).is_none();
        if !whole && let Some((_store,cells,_))=self.cells() {
            let preview=view && r.moving_layer.is_none() && self.overview.is_none() && self.gesture.is_none()
                && packet.dab_batches.is_empty() && !cells.all_written();
            let detail=self.detail_or(if packet.dab_batches.is_empty() && refinement::refining(r) {cell_plan::Detail::Rest} else {cell_plan::Detail::Gesture});
            let approximate=self.graph.root.as_ref().is_some_and(|root|cell_plan::Footprint::approximate(root,packet.scene,self.plan.level,detail));
            let exact=refinement::presented_accuracy(r,packet.scene,self.plan.level,preview,approximate)==pages::Accuracy::Exact;
            let served=if view && !preview {display_mips::view_bounds(packet.view,self.plan.extent,0).unwrap_or(PixelRect::EMPTY)} else {self.plan.bounds};
            let refusals_hold=self.refusals_hold(r);
            for (index,coordinate) in pages::coordinates(self.plan.bounds,self.plan.level).enumerate() {
                let region=pages::bounds(coordinate,self.plan.level,self.plan.extent);
                if region.intersect(served).is_empty() {continue;}
                if cells.is_demanded(index,r,exact,refusals_hold) && added.insert(coordinate) {
                    windows.push(self.parent_interest(region));
                }
            }
        }
        if !view {return;}
        let span=display_mips::cell_span(self.plan.level);
        if !packet.dab_batches.is_empty() {
            for region in self.lane_cells(r,packet) {
                if added.insert([region.min_x()/span,region.min_y()/span]) {
                    windows.push(self.parent_interest(region));
                }
            }
        }
        if let Some(above)=self.graph.motion.as_ref().map(|[above,_]|above).filter(|above|!graph::Expression::is_clear(above))
            && let Some(region)=r.vector_motion_region(packet.document_extent)
                .map(|region|paint_transform::aligned(region,display_mips::doc_align(self.plan.level),self.plan.extent).intersect(self.plan.bounds))
                .filter(|region|!region.is_empty())
        {
            for coordinate in pages::coordinates(region,self.plan.level) {
                let bounds=pages::bounds(coordinate,self.plan.level,self.plan.extent);
                if !self.branch_ready(above,bounds,Class::Visible) && added.insert(coordinate) {
                    windows.push(self.parent_interest(bounds));
                }
            }
        }
    }

    fn input_plan(&self, scene: SceneView<'_>) -> display_mips::Plan {
        if self.distant { self.plan } else { input_plan(self.plan, scene, Some(self.graph.objects())) }
    }
    fn prepare_root(&mut self, r: &WgpuRasterizer, packet: FramePacket<'_>, sources: &Sources, held: bool) -> Result<(), GpuRasterError> {
        let reach = input_plan(self.plan, packet.scene, Some(self.graph.objects())).size;
        self.distant = reach.into_iter().any(|side| side > r.device.limits().max_texture_dimension_2d);
        self.color=r.document_color();
        self.precision=r.display_precision(packet.scene);
        let plan = if self.evaluation == Evaluation::Native { display_mips::Plan::window(self.plan.extent, 0, self.plan.bounds) }
            else { self.input_plan(packet.scene) };
        let shown=self.graph.content.iter().cloned().chain(self.pivot_halves()).collect::<Vec<_>>();
        self.graph.prepare(r, packet, sources, plan, held)?;
        for expression in shown.iter().filter(|expression|!self.shows(expression)) {self.pages.lock().unwrap().set_optional_content(expression);}
        Ok(())
    }

    pub(super) fn held(&self,r:&WgpuRasterizer)->bool {r.vector_motion_split.is_some() && self.pixels.committed_root().is_some()}
    pub(crate) fn presentable(&self) -> Option<&Self> {
        if let Some(shown)=self.previous.as_deref().filter(|_|self.outshone.is_some()) {return Some(shown);}
        if self.pixels.committed_root().is_some() {return Some(self);}
        self.overview.as_deref().filter(|overview|overview.picture().is_some())
            .or_else(||self.previous.as_deref().and_then(Self::presentable))
            .or_else(||self.overview.as_deref().and_then(Self::presentable))
    }
    pub(crate) fn content_revision(&self)->Option<(u64,u64)> {
        if !self.complete {return None;}
        let (frame,authored)=self.current_authored()?;
        if !self.presentation()?.images().all(|image|image.authored()==Some(authored)) {return None;}
        Some((frame.scene().owner(),frame.scene().revision()))
    }
    pub(crate) fn expected_frame(&self)->Option<Arc<SignatureFrame>> {self.pages.lock().unwrap().expected().cloned()}
    pub(crate) fn current_authored_stamp(&self) -> Option<layer_core::raster::ContentStamp> {
        self.current_authored().map(|(_, authored)| authored)
    }
    fn current_authored(&self)->Option<(Arc<SignatureFrame>,layer_core::raster::ContentStamp)> {
        let frame=self.expected_frame()?;
        let expression=self.graph.content.as_ref().or(self.graph.root.as_ref())?;
        let authored=frame.authored_revision(expression).ok()?;
        Some((frame,authored))
    }
    pub fn presentation(&self)->Option<PresentedPage<'_>> {self.presentation_over(self.plan.bounds,true)}
    pub(crate) fn presented_page(&self,visible:PixelRect)->Option<PresentedPage<'_>> {self.presentable().and_then(|s|s.presentation_over(visible,std::ptr::eq(s,self)))}
    fn presentation_over(&self,visible:PixelRect,current:bool)->Option<PresentedPage<'_>> {
        let root=self.pixels.committed_root()?;
        let next=self.pixels.committed_next().unwrap_or(root);
        let holes=!root.draws(visible);
        Some(PresentedPage {holes,whole:current && !holes,detail:Some([root,next]),stand_in:self.stand_in(visible).filter(|_|holes),geometry:&self.geometry})
    }
    #[cfg(test)]
    pub fn view(&self) -> &wgpu::TextureView {&self.pixels.root().expect("composition target").view}
    #[cfg(test)]
    pub fn texture(&self) -> &wgpu::Texture {&self.pixels.root().expect("composition target").texture}
    fn picture(&self)->Option<&pages::CommittedImage> {
        if let Some(overview)=&self.overview {return overview.picture();}
        if self.plan.bounds!=PixelRect::full(self.plan.extent) {return None;}
        self.pixels.committed_next().filter(|next|coarse_level(self.plan)>self.plan.level && next.whole().is_some())
            .or_else(||self.pixels.committed_root().filter(|root|root.whole().is_some()))
    }
    fn cover(&self,visible:PixelRect)->Option<&pages::CommittedImage> {
        self.pixels.committed_root()
            .filter(|root|root.covers(visible))
            .or_else(||self.picture())
    }
    fn whole_picture_in_view(&self)->Option<&pages::CommittedImage> {
        self.pixels.committed_next().filter(|_|self.samples_next).into_iter().chain(self.pixels.committed_root()).find(|image|image.whole().is_some())
    }
    fn stand_in(&self,visible:PixelRect)->Option<&pages::CommittedImage> {
        self.overview.as_deref().and_then(Self::whole_picture_in_view).into_iter()
            .chain(self.previous.as_deref().and_then(|previous|previous.cover(visible)))
            .min_by_key(|image|image.image().plan.level)
    }
    fn current_picture(&self)->Option<&pages::CommittedImage> {
        if let Some(overview)=&self.overview {return overview.current_picture();}
        let image=self.picture()?;
        let (_,authored)=self.current_authored()?;
        (image.authored()==Some(authored)).then_some(image)
    }
    fn floor_source(&self,blend:layer_core::BlendSpace)->Option<&pages::CommittedImage> {
        self.current_picture().into_iter().chain(self.previous.as_deref().and_then(Self::current_picture))
            .filter(|image|image.whole()==Some(blend)).min_by_key(|image|image.image().plan.level)
    }
    fn outshines(&self,next:&Self,visible:PixelRect)->bool {
        next.gesture.is_none() && self.cover(visible).is_none() && self.covers_any(next.hole_area(visible))
    }
    fn release_previous(&mut self,r:&WgpuRasterizer,packet:FramePacket<'_>) {
        let revision=Some(packet.scene.revision());
        let unedited=r.transform_preview.is_none() && (self.pixels.committed_root().is_none() || self.outshone==revision);
        self.outshone=None;
        match self.neighbour.as_deref().filter(|neighbour|neighbour.retained(r) && neighbour.stays_parked_beside(r,self)).and_then(|neighbour|neighbour.standing.as_ref()) {
            Some(lease)=>lease.stamp(Class::Prefetch),
            None=>self.neighbour=None,
        }
        let Some(previous)=self.previous.as_deref() else {return;};
        let visible=display_mips::view_bounds(packet.view,self.plan.extent,0).unwrap_or(PixelRect::EMPTY);
        let finer_cover = previous.plan.level > self.plan.level
            && self.overview.as_deref().is_none_or(|overview| previous.plan.level < overview.plan.level)
            && previous.pixels.committed_root().is_some_and(|root| root.complete() && root.whole().is_some() && !root.image().plan.bounds.intersect(self.plan.bounds).is_empty());
        let pictured=self.overview.as_deref().is_some_and(|overview|overview.picture().is_some());
        let outshone=unedited && !self.complete && !pictured && r.document_floor().is_none() && previous.outshines(self,visible);
        if self.complete && previous.retained(r) && previous.parks_beside(r,self) {
            let level=self.previous.take().expect("a standing previous level");
            self.park(r,level);
        } else if self.complete || !finer_cover && !outshone && (pictured || previous.cover(visible).is_none() && self.pixels.committed_root().is_some()) {
            self.previous=None;
        } else if outshone {self.outshone=revision;}
    }
    fn retained(&self,r:&WgpuRasterizer)->bool {
        self.standing.as_ref().is_none_or(|lease|!lease.evicted())
            && r.memory.retention_grant()>=r.scene_tiers.display.floor().saturating_add(self.window_bytes())
    }
    fn returns_to(&self,r:&WgpuRasterizer,active:&Self,packet:FramePacket<'_>,plan:display_mips::Plan,required:PixelRect)->bool {
        self.plan.extent==plan.extent && self.plan.level==plan.level && self.plan.bounds.intersect(required)==required
            && self.layer_count==packet.scene.order().len() && self.color==r.document_color() && self.precision==r.display_precision(packet.scene)
            && self.graph.blend_space()==packet.blend_space && self.retained(r) && active.quiet() && self.parks_beside(r,active)
    }
    fn quiet(&self)->bool {self.gesture.is_none() && self.retired.is_none()}
    fn matches_beside(&self,r:&WgpuRasterizer,active:&Self)->bool {
        r.vector_motion_split.is_none() && self.plan.level!=active.plan.level && self.plan.extent==active.plan.extent && self.plan.bounds==PixelRect::full(self.plan.extent)
            && self.overview.is_none() && self.layer_count==active.layer_count && self.pages.same(&active.pages) && self.quiet()
            && self.color==active.color && self.precision==active.precision && self.graph.blend_space()==active.graph.blend_space()
            && self.pixels.committed_root().is_some_and(|root|root.complete() && root.whole().is_some())
    }
    fn same_graph(&self,active:&Self)->bool {self.graph.root==active.graph.root && self.graph.content==active.graph.content}
    fn parks_beside(&self,r:&WgpuRasterizer,active:&Self)->bool {
        self.matches_beside(r,active) && self.same_graph(active) && self.published()
    }
    fn stays_parked_beside(&self,r:&WgpuRasterizer,active:&Self)->bool {
        self.matches_beside(r,active) && (self.same_graph(active) && self.published()
            || self.parked_scene.as_ref().zip(active.expected_frame()).is_some_and(|(scene,frame)|frame.same_committed_scene(scene)))
    }
    pub(crate) fn releasable_window_charges(&self)->u64 {
        [&self.neighbour,&self.previous].into_iter().flatten().map(|level|level._geometry_charge.bytes()+level.pixels.charged_bytes()+level.above.charged_bytes()).sum()
    }
    pub(crate) fn release_evicted(&mut self)->bool {
        let mut released=false;
        for window in [&mut self.overview,&mut self.retired,&mut self.previous,&mut self.neighbour] {
            if window.as_deref().is_some_and(|level|level.standing.as_ref().is_some_and(|lease|lease.evicted())) {
                *window=None;
                released=true;
            } else if let Some(level)=window {
                released|=level.release_evicted();
            }
        }
        released
    }
    pub(crate) fn pinned_page_bytes(&self) -> u64 { self.pages.lock().unwrap().pinned_bytes() }
    pub(crate) fn keep_warm(&mut self,view:layer_render::ViewState,mut room:u64)->Vec<[u32;2]> {
        self.clear_paired();
        self.streaming=Default::default();
        self.neighbour=None;
        if self.complete {self.overview=None;self.previous=None;}
        if !(self.complete && samples_next(view,self.plan.level)) {self.pixels.release_next();}
        let halves=if self.graph.root.is_some() {self.half_keys(&self.wanted_cells(self.plan.bounds,view))} else {Vec::new()};
        let halves=halves.into_iter().take_while(|key|{let fits=key.bytes()<=room;room=room.saturating_sub(key.bytes());fits}).collect::<Vec<_>>();
        let mut cells=halves.iter().map(|key|key.coordinate).collect::<Vec<_>>();
        cells.dedup();
        let active=self.graph.parts.as_ref().and_then(|parts|match *parts.nodes[1] {graph::Expression::Source {id,..}=>Some(id),_=>None});
        self.pages.lock().unwrap().park(|key|halves.contains(key)
            || key.source.is_some() && key.source==active && key.level==self.plan.level && cells.contains(&key.coordinate));
        cells
    }
    pub(crate) fn release_warm_cell(&self,coordinate:[u32;2]) {
        self.pages.lock().unwrap().release_except(|key|key.level!=self.plan.level || key.coordinate!=coordinate);
    }
    pub(crate) fn charged_scratch_bytes(&self)->u64 {self.output_charge.bytes()+self.overview.iter().chain(&self.previous).chain(&self.neighbour).map(|cache|cache.charged_scratch_bytes()).sum::<u64>()}
    fn window_memory(&self)->u64 { self.window_bytes().saturating_sub(self.charged_scratch_bytes()) }
    fn owed_window_bytes(&self)->u64 {
        if !self.samples_next || self.pixels.root().is_none() || self.pixels.next().is_some() {return 0;}
        let plan=display_mips::Plan::window(self.plan.extent,self.plan.level+1,self.plan.bounds);
        plan.size.map(u64::from).into_iter().product::<u64>()*u64::from(self.precision.format().block_copy_size(None).unwrap())
    }
    fn claim_page(&self,scene:&Scene,r:&WgpuRasterizer,key:pages::Key,class:Class)->Result<Result<pages::Held,crate::residency::Blocked>,GpuRasterError> {
        if let Some(image)=self.pages.lock().unwrap().allocated(&key,class) {return Ok(Ok(image));}
        let tier=self.pages.lock().unwrap().tier();
        let mut reservation=match r.admit_tier(Some(scene),&tier,class,key.bytes(),crate::frame_demand::Allowance::Fresh) {Ok(reservation)=>reservation,Err(blocked)=>return Ok(Err(blocked))};
        let image=self.pages.lock().unwrap().claim_reserved(r,key.clone(),self.window,class,&mut reservation)?;
        if self.optional(&key) {self.pages.lock().unwrap().set_optional(&key);}
        Ok(Ok(image))
    }
    fn optional(&self,key:&pages::Key)->bool {
        key.source.is_none() && (key.level!=self.plan.level || key.plan().bounds.intersect(self.plan.bounds).is_empty() || !self.shows(&key.expression))
    }
    fn reserve_window(&self,r:&WgpuRasterizer,scene:&Scene,bytes:u64,allowance:crate::frame_demand::Allowance)->Result<crate::residency::Reservation,crate::residency::Blocked> {
        r.admit_tier(Some(scene),&r.scene_tiers.windows,Class::Visible,bytes,allowance)
    }
    pub(super) fn declarations(&self)->u64 {self.pages.lock().unwrap().expected().map_or(0,|frame|frame.declarations())}
    pub(crate) fn frame_memory(&self,r:&WgpuRasterizer,retained:u64)->[u64;2] {
        let other=r.scale_display.as_ref().map_or(0,Cache::window_memory);
        let pages=self.pages.lock().unwrap();
        [self.window_memory()+retained+other+pages.bytes(),r.scene_tiers.windows.used()+pages.pinned_bytes()]
    }
    /// The layers above moving paths over `region`, which the presenter draws
    /// over the moving image and the composite without those paths; no view
    /// when nothing lies above them.
    pub(crate) fn motion_above(&self, region: PixelRect) -> Option<(Option<&wgpu::TextureView>, display_mips::Plan)> {
        let [above, _] = self.graph.motion.as_ref()?;
        if graph::Expression::is_clear(above) { return Some((None, self.plan)); }
        if !self.branch_ready(above,region,Class::Visible) {return None;}
        let image=self.above.committed_root()?.image();
        Some((Some(&image.view),image.plan))
    }
    fn branch_ready(&self,node:&graph::Node,region:PixelRect,class:Class)->bool {
        let region=region.intersect(self.plan.bounds);let required_input_level=self.required_input_level();
        !region.is_empty() && pages::coordinates(region,self.plan.level).all(|coordinate| {
            let key=self.page_key(node.clone(),pages::bounds(coordinate,self.plan.level,self.plan.extent));
            let area=region.intersect(key.plan().bounds);
            let mut store=self.pages.lock().unwrap();
            store.get(&key,area,pages::Accuracy::Display,required_input_level,class).or_else(||store.get(&key,area,pages::Accuracy::Exact,0,class)).is_some()
        })
    }
    fn prepared_regions(&mut self, scene: &Scene, packet: FramePacket<'_>, destination: &Destination<'_>, budget: &WorkBudget) -> (Vec<PixelRect>, bool) {
        let (Destination::View|Destination::Overview(..), Some(halves), Some((_, _, bounds))) = (destination, &self.graph.prepared, &scene.scale_sources.prepared) else { return (Vec::new(), false) };
        let region = bounds.turning_reach().expand(2).in_frame(packet.document_extent).intersect(self.plan.bounds);
        let [bx,by,bw,bh]=display_mips::texel_rect(region,self.plan.level);
        let bounds=PixelRect::new(bx,by,bx+bw,by+bh);
        let view=work_view(packet,self.plan.level);
        let missing=|coordinate:&[u32;2]|halves.iter().any(|half|self.graph.caches(half)
            && !self.branch_ready(half,pages::bounds(*coordinate,self.plan.level,self.plan.extent),Class::Prefetch));
        let limit=((budget.remaining()/object_cache::PASS_TAPS).max(1) as usize).min(APPROXIMATE_PAGES);
        let pages=nearest_pages(bounds,view,limit+1,std::iter::empty(),missing);
        let more=pages.len()>limit;
        (pages.into_iter().take(limit).map(|coordinate|pages::bounds(coordinate,self.plan.level,self.plan.extent)).collect(),more)
    }
    fn ensure_motion_above(&mut self, scene: &mut Scene, r: &mut WgpuRasterizer, packet: FramePacket<'_>,
        encoder: &mut submission::CommandEncoder, retained: u64, budget: &mut WorkBudget,
    ) -> Result<(), GpuRasterError> {
        let Some(above) = self.graph.motion.as_ref().map(|[above, _]| above.clone()).filter(|above| !graph::Expression::is_clear(above)) else { return Ok(()); };
        let Some(region) = r.vector_motion_region(packet.document_extent)
            .map(|region| paint_transform::aligned(region, display_mips::doc_align(self.plan.level), self.plan.extent).intersect(self.plan.bounds))
            .filter(|region| !region.is_empty()) else { return Ok(()); };
        let missing: Vec<_> = pages::coordinates(region, self.plan.level)
            .map(|coordinate| pages::bounds(coordinate, self.plan.level, self.plan.extent))
            .filter(|bounds| !self.branch_ready(&above, *bounds, Class::Visible))
            .collect();
        if missing.is_empty() { return Ok(()); }
        let mut ready = ReadyUnits::default();
        let built = self.half_units(scene, r, packet, encoder, retained, budget, missing, std::slice::from_ref(&above), Class::Visible, Some(crate::frame_demand::Allowance::Fresh), &mut ready)?;
        self.encode_ready_units(scene, r, encoder, &mut ready)?;
        for ReadyUnit { handle, .. } in ready.units { self.pages.lock().unwrap().publish_inputs(&handle); }
        self.preparing.extend(built.deferred.then(crate::frame_demand::UnitWait::default));
        self.preparing.extend(built.blocks.into_iter().map(|(_, wait)| wait.unwrap_or_default()));
        self.preparing.extend(built.refusals.into_iter().map(|(_, refusal, allowance)| crate::frame_demand::UnitWait::parked(refusal, allowance)));
        Ok(())
    }

    pub fn storage_bytes(&self) -> u64 { self.window_bytes()+self.pages.lock().unwrap().bytes() }
    fn window_bytes(&self) -> u64 {
        #[cfg(test)]
        crate::test_support::PassCounts {display_walks:1,..Default::default()}.record();
        self.output
            .iter()
            .map(|i| texture_bytes(&i.texture))
            .sum::<u64>()
            + self.geometry.size()
            + self.pixels.storage_bytes() + self.above.storage_bytes()
            + self.overview.iter().chain(&self.previous).chain(&self.neighbour).map(|cache| cache.window_bytes()).sum::<u64>()
            + self.graph.storage_bytes()
            + self.exact_tile.as_ref().map_or(0, |image| texture_bytes(&image.texture))
    }
    pub(crate) fn scratch_images(&self) -> usize { self.graph.root.as_ref().map_or(0, |root| root.cost().1 as usize + 1) }
    pub(crate) fn trim_scratch(&mut self, parked: bool) -> Vec<Image> {
        let keep = if parked { 0 } else { self.scratch_images() };
        let mut retired = Vec::new();
        if self.graph.motion.as_ref().is_none_or(|[above,_]|graph::Expression::is_clear(above)) {
            retired.extend(self.above.take());self.above_revision=None;
        }
        while self.output.len() > keep && self.used.last().is_some_and(|usage| !usage.occupied()) {
            let image=self.output.pop().unwrap();
            self.output_charge.resize(self.output_charge.bytes()-image.bytes());
            retired.push(image);self.used.pop();
        }
        for cache in self.overview.iter_mut() {
            retired.extend(cache.trim_scratch(parked));
        }
        retired
    }
    fn allocate(&mut self, r: &WgpuRasterizer, plan: display_mips::Plan) -> Result<scratch::Lease, GpuRasterError> {
        self.allocate_output(r,plan,None)
    }
    fn allocate_reserved(&mut self,r:&WgpuRasterizer,plan:display_mips::Plan,reservation:&mut crate::residency::Reservation)->Result<scratch::Lease,GpuRasterError> {
        self.allocate_output(r,plan,Some(reservation))
    }
    fn allocate_output(&mut self,r:&WgpuRasterizer,plan:display_mips::Plan,reservation:Option<&mut crate::residency::Reservation>)->Result<scratch::Lease,GpuRasterError> {
        let slot = self.used.iter().enumerate().position(|(index, used)| !used.occupied() && self.output[index].plan.size == plan.size).unwrap_or(self.output.len());
        if slot == self.output.len() {
            let bytes=plan.size.map(u64::from).into_iter().product::<u64>()*u64::from(r.device.working_format().block_copy_size(None).unwrap());
            let mut charge=match reservation {Some(reservation)=>reservation.split(bytes).ok_or(GpuRasterError::Invariant("display scratch exceeds its accepted reservation"))?.charge(),
                None if self.declaring=>self.output_charge.tier().charge(bytes),
                None=>r.admit_tier(None,self.output_charge.tier(),Class::Visible,bytes,crate::frame_demand::Allowance::Fresh).map_err(crate::frame_demand::Waiting::error)?.charge()};
            let image=if self.declaring { Image { texture: r.declared_scratch[0].texture.clone(), view: r.declared_scratch[0].view.clone(), plan } }
                else { Image::new(r, plan, "display composition level") };
            charge.resize(image.bytes());
            self.output_charge.merge(charge);
            self.output.push(image);
            self.used.push(Default::default());
        }
        self.output[slot].plan = plan;
        self.used[slot].reserve();
        Ok(self.used[slot].lease(slot))
    }
    pub(super) fn render_preview(&mut self, scene: &mut Scene, r: &mut WgpuRasterizer, packet: FramePacket<'_>, encoding: &mut Encoding<'_>) -> Result<bool, GpuRasterError> {
        if self.overview.is_some() || self.gesture.is_some() || !packet.dab_batches.is_empty() || self.draws_whole(r,packet) {return Ok(false);}
        self.render_coarse_preview(scene,r,packet,encoding)
    }
    fn render_coarse_preview(&mut self, scene: &mut Scene, r: &mut WgpuRasterizer, packet: FramePacket<'_>, encoding: &mut Encoding<'_>) -> Result<bool, GpuRasterError> {
        if self.coverage_complete() { return Ok(false); }
        let result = self.render_graph(scene, r, packet, encoding, Destination::Preview);
        self.release_previous(r,packet);
        match result {
            Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_)|GpuRasterError::NotPublished) if !scene.pending_pipelines.ready()=>Err(GpuRasterError::NotReady),
            Ok(_) | Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_)|GpuRasterError::NotPublished)=>Ok(self.coverage_complete()),
            Err(error)=>Err(error),
        }
    }
    pub(super) fn render(&mut self, scene: &mut Scene, r: &mut WgpuRasterizer, packet: FramePacket<'_>, encoding: &mut Encoding<'_>) -> Result<PixelRect, GpuRasterError> {
        let mut overview=self.overview.take();
        let visible=display_mips::view_bounds(packet.view,self.plan.extent,0).unwrap_or(PixelRect::EMPTY);
        let first=overview.is_some() && self.holes(visible);
        let retained=encoding.retained;
        let result=self.render_caches(overview.as_deref_mut(),first,scene,r,packet,encoding);
        encoding.retained=retained;
        self.overview=overview;
        if let Some(neighbour)=self.neighbour.as_deref_mut()
            && (packet.stamp_publication.is_some()
                || packet.dab_batches.iter().any(|batch|batch.stroke_end || matches!(batch.kind,DabBatchKind::RasterOperation(_)))) {
            neighbour.parked_scene=None;
        }
        self.release_previous(r,packet);
        result
    }
    fn render_caches(
        &mut self, mut overview: Option<&mut Cache>, first: bool, scene: &mut Scene, r: &mut WgpuRasterizer, packet: FramePacket<'_>, encoding: &mut Encoding<'_>,
    ) -> Result<PixelRect, GpuRasterError> {
        let retained=encoding.retained;
        let with=|memory:u64|retained+memory;
        let rendered=|scene:&mut Scene,result|match result {Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_)|GpuRasterError::NotPublished)=>{scene.clear_unencoded_jobs();Ok(PixelRect::EMPTY)},result=>result};
        let refining=refinement::refines_at(r,packet.view);
        if let Some(overview)=overview.as_deref_mut() {overview.retain_paired(refining,Some(self));}
        let mut stand_in=PixelRect::EMPTY;
        if first && let Some(overview)=overview.as_deref_mut() {
            encoding.retained=with(self.window_memory());
            let result=overview.render_graph(scene,r,packet,encoding,Destination::Overview(self,self.underived.region()));
            if result.is_ok() {self.derived_overview(encoding.encoder);}
            stand_in=rendered(scene,result)?;
        }
        encoding.retained=with(overview.as_deref().map_or(0,Cache::window_memory));
        self.pairing=overview.as_deref().filter(|_|self.plan.level==0).map_or_else(Default::default,Cache::pairing);
        let result=self.render_graph(scene,r,packet,encoding,Destination::View);
        let view=rendered(scene,result)?;
        if !first && let Some(overview)=overview.filter(|overview|!overview.held(r)) {
            overview.retain_paired(refining,Some(self));
            encoding.retained=with(self.window_memory());
            let result=overview.render_graph(scene,r,packet,encoding,Destination::Overview(self,self.underived.region()));
            if result.is_ok() {self.derived_overview(encoding.encoder);}
            stand_in=stand_in.union(rendered(scene,result)?);
        }
        Ok(self.presented(view,stand_in))
    }
    fn derived_overview(&mut self,encoder:&mut submission::CommandEncoder) {self.underived.take(encoder.submission());}
    pub(super) fn wrote_window(&mut self,region:PixelRect)->PixelRect {
        if region.is_empty() {return PixelRect::EMPTY;}
        let output_bounds=self.output_plan().bounds;
        let [x,y,width,height]=display_mips::texel_rect(region.window_local(output_bounds),self.plan.level);
        let texels=PixelRect::new(x,y,x+width,y+height);
        self.pixels.wrote(texels);
        self.underived.add(display_mips::texel_to_doc(texels,[output_bounds.min_x(),output_bounds.min_y()],self.plan.level,self.plan.bounds));
        texels
    }

    fn presented(&self,view:PixelRect,stand_in:PixelRect)->PixelRect {if self.complete && self.pixels.committed_root().is_some() {view} else {view.union(stand_in)}}

    fn render_graph(&mut self, scene: &mut Scene, r: &mut WgpuRasterizer, packet: FramePacket<'_>, encoding: &mut Encoding<'_>, destination: Destination<'_>) -> Result<PixelRect, GpuRasterError> {
        let declarations=self.declarations();
        let Encoding { encoder, commands, retained, budget } = encoding;
        scene.placement_display=true;
        let finer=match destination {Destination::Overview(finer,changed)=>Some((finer,changed)),_=>None};
        let view=matches!(destination,Destination::View);
        self.samples_next = !matches!(destination, Destination::Navigator) && samples_next(packet.view, self.plan.level);
        self.ask(pages::Asked {view:packet.view,moving:view && budget.motion});
        let absorbed=match self.retired.take() {
            Some(mut previous)=>{let absorbed=self.absorb(scene,r,encoder,commands,&previous)?;previous.write_back(r,scene,encoder)?;absorbed},
            None=>PixelRect::EMPTY,
        };
        self.derive_cells(finer);
        if let Some(previous)=self.previous.as_deref_mut() {previous.hand_over(scene,r,encoder,commands)?;previous.write_back(r,scene,encoder)?;}
        let stroking=!packet.dab_batches.is_empty();
        let from=self.pointer;
        if view && let Some(centre)=dab_centre(packet) {self.pointer=Some(centre);}
        let holding=self.gesture.is_some();
        let reached=if holding {self.contact_continues(scene,r,packet,encoder)}else {None};
        if holding && reached.is_none() {
            self.end_held_frame(r,packet)?;self.end_contact(encoder);self.commit_window(r,encoder)?;
        }
        self.contact=packet.dab_batches.iter().any(|batch|!crate::preview_batch(batch));
        self.previewed=stroking && !self.contact;
        if self.pixels.root().is_some_and(|image|image.texture.format()!=self.precision.format()) {self.end_held_frame(r,packet)?;}
        if let Err(refusal)=self.ensure_window(r,scene,encoder) {
            if refusal.waiting().is_none_or(crate::residency::Batch::settled) {self.release_stand_in();}
            return Err(GpuRasterError::NotReady);
        }
        let live=self.gesture.is_some();
        if let Some(reached)=reached.filter(|_|live) && !self.grow_contact(scene,r,packet,encoder,*retained,budget,&reached,from)? {
            self.end_held_frame(r,packet)?;self.end_contact(encoder);self.commit_window(r,encoder)?;
        }
        if view && !holding && stroking {self.begin_contact(scene,r,packet,encoder,*retained,budget)?;}
        let live=self.gesture.is_some();
        let lane=if view && stroking && !live {self.lane_cells(r,packet)}else {Vec::new()};
        if !lane.is_empty() {
            let exact=self.build_halves(scene,r,packet,encoder,budget,*retained,lane,Class::Authored,true,Some(crate::frame_demand::Allowance::Fresh))?;
            for (key,wait) in exact.blocks {self.block(key.plan().bounds,wait);}
            for (region,refusal,allowance) in exact.refusals {self.refuse(region,&refusal,allowance);}
        }
        let visible=if matches!(destination,Destination::View) {display_mips::view_bounds(packet.view,self.plan.extent,0).unwrap_or(PixelRect::EMPTY)}else {PixelRect::EMPTY};
        let deferred=match destination {Destination::View=>Class::Prefetch,Destination::Navigator=>Class::Navigator,Destination::Overview(..)|Destination::Preview=>Class::Fallback};
        let served=if matches!(destination,Destination::View) {visible}else {self.plan.bounds};
        let presented=refinement::presented_accuracy(r,packet.scene,self.plan.level,matches!(destination,Destination::Preview),self.approximates(r,packet));
        if std::mem::replace(&mut self.presented,presented)==pages::Accuracy::Display && presented==pages::Accuracy::Exact {self.owe_exact();}
        let selected=|region:PixelRect|if region.intersect(visible).is_empty() {deferred}else {Class::Visible};
        let selection=if live {pages::Selection {copies:Vec::new(),composes:self.contact_composes(),transition:false,held:None}}
            else {self.select_cells(r,served,presented,presented==pages::Accuracy::Exact,&selected)?};
        let transition=selection.transition;
        if !transition {self.staged.clear();}
        let direct=if view {self.stroke_only(r,packet)}else {stroking};
        self.follows_stroke=direct || !transition && self.follows_stroke;
        let pages::Selection {mut copies,mut composes,held:selection_held,..}=selection;
        let halves=if view && !live {self.edit_cells(packet,budget)}else {Vec::new()};
        let pivot=if halves.is_empty() {None}else {self.pivot_allowance(r)};
        let own=if view && stroking && !packet.dab_batches.iter().any(|batch|batch.target.is_coverage()) {self.dab_cells(r,packet)}else {Vec::new()};
        let whole=!live && self.draws_whole(r,packet);
        let mut target=if whole || transition && !direct {Root::Store}else {Root::Window};
        let mut blocks=Vec::new();let mut refusals=Vec::new();
        let class=|region:PixelRect|if region.intersect(visible).is_empty() {deferred}else if transition || own.contains(&region) {Class::Authored}else {Class::Visible};
        let output_bounds=self.output_plan().bounds;
        let level=self.plan.level;
        let texels=|region:PixelRect| if region.is_empty() {PixelRect::EMPTY} else {let [x,y,width,height]=display_mips::texel_rect(region.window_local(output_bounds),level);PixelRect::new(x,y,x+width,y+height)};
        let mut written=PixelRect::EMPTY;
        let mut shown=PixelRect::EMPTY;
        let mut composed=Vec::new();
        let compose_phase = match destination {
            Destination::View | Destination::Preview => Some(9),
            Destination::Overview(..) => Some(10),
            Destination::Navigator => None,
        };
        if matches!(destination, Destination::View | Destination::Overview(..)) { self.preparing.clear(); }
        if live {
            let (done,blocked)=self.compose_contact(scene,r,packet,encoder,std::mem::take(&mut composes),*retained,compose_phase)?;
            #[cfg(test)] crate::test_support::PassCounts {destination_units:(done.len()+blocked.len()) as u64,..Default::default()}.record();
            for (region,_) in &done {written=written.union(texels(*region));}
            shown=done.iter().filter(|(_,changed)|!changed.is_empty()).fold(PixelRect::EMPTY,|shown,(_,changed)|shown.union(texels(*changed)));
            self.publish_window(r,encoder,written)?;
            for region in blocked {self.block(region,waiting_on(scene,r,declarations,&GpuRasterError::NotReady));}
            composed=done.into_iter().map(|(region,_)|region).collect();
        } else if !composes.is_empty() || !copies.is_empty() || !halves.is_empty() || self.graph.prepared.is_some() || transition {
            let root = self.graph.root.clone().expect("prepared composition graph");
            let input = self.input_plan(packet.scene);
            let tiled = use_tiles(r, self.plan, packet, Some(scene)) && !(self.plan.level > 0 && self.graph.fused_transform(r, &root));
            let view=work_view(packet,0);
            composes.sort_by_cached_key(|region|(!budget.required(class(*region)),!self.streaming(*region).is_ok_and(|streaming|streaming),centre_distance(view,*region)));
            let sources=match pivot {Some(allowance) if !stroking && !budget.yielding()=>self.prepare_edit_sources(scene,r,packet,encoder,budget,allowance)?,_=>Default::default()};
            let exact=self.build_halves(scene,r,packet,encoder,budget,*retained,halves,Class::Refinement,false,pivot)?;
            let prepared=sources.or(exact.pivot);
            if let Some(allowance)=pivot && (!budget.yielding() || prepared.refusal.is_some() || prepared.waiting.is_some()) {self.settle_pivot(prepared,allowance);}
            blocks.extend(exact.blocks.into_iter().map(|(key,input)|(key.plan().bounds,input)));
            refusals.extend(exact.refusals);
            if whole {composes.retain(|region|!self.exact_yields(budget,*region,class(*region),false));}
            if whole && let Some(&first)=composes.first() {
                let cells:Vec<_>=std::mem::take(&mut composes).into_iter().map(|region|self.refinement_interest(level,region).key).collect();
                let need=if scene.holds_drawn_images() {0}else {Scene::capture_bound(packet.scene,first,false)
                    +cells.iter().filter(|cell|class(cell.plan().bounds).demanded()).map(pages::Key::bytes).sum::<u64>()};
                let allowance=self.cell_allowance(r,first);
                if let Err(refusal)=r.admit_display(Some(scene),class(first),need,allowance) {
                    refusals.extend(cells.iter().map(|cell|(cell.plan().bounds,refusal.clone(),allowance)));
                } else {
                    let exact=self.exact_units(scene,r,packet,encoder,budget,&[self.graph.content.clone().unwrap_or_else(||root.clone())],cells,&class,false,None)?;
                    blocks.extend(exact.blocks.into_iter().map(|(key,input)|(key.plan().bounds,input)));
                    refusals.extend(exact.refusals);
                }
            }
            let (prepared,more) = self.prepared_regions(scene, packet, &destination, budget);
            let halves:Vec<_>=self.graph.prepared.clone().into_iter().flatten().filter(|half|self.graph.caches(half)).collect();
            let preview=matches!(destination,Destination::Preview);
            let settles=refinement::exact_at_view_level(packet.scene,self.plan.level);
            let content=self.graph.content.clone().unwrap_or_else(||root.clone());
            let detail=self.detail(r,packet);
            let captures=cell_plan::Footprint::captures(&root,packet.scene,self.plan.level,detail)
                || (!Arc::ptr_eq(&content,&root) && cell_plan::Footprint::captures(&content,packet.scene,self.plan.level,detail));
            let required_total=composes.iter().filter(|region|!region.intersect(served).is_empty()).count();
            let mut direct_try=transition && !direct && !preview && selection_held.is_none()
                && self.evaluation==Evaluation::Display && r.transform_preview.is_none()
                && (self.graph.parts.is_some() || !settles) && (self.staged.is_empty() || copies.is_empty())
                && required_total!=0 && self.copies_ready(r,commands,&copies) && !captures;
            let mut planned=Vec::new();
            if direct_try {
                planned.resize_with(composes.len(),||None);
                for (index,&region) in composes.iter().enumerate() {
                    if region.intersect(served).is_empty() {continue;}
                    if self.defers_cell(region,visible,&own) || self.streaming(region)? {direct_try=false;break;}
                    let requests=self.region_sources(scene,r,packet,region,tiled);
                    if !self.sources_ready(scene,r,&requests) {direct_try=false;break;}
                    planned[index]=Some(requests);
                }
            }
            if direct_try {target=Root::Window;}
            let mut timed_sources = matches!(destination, Destination::View | Destination::Preview) && !composes.is_empty();
            let (mut completed,sleeping,paired)=loop {
                let atomic=direct_try && target==Root::Window;
                let ctx=ComposeContext {
                    target, atomic, visible, deferred, transition, own:&own, tiled, settles, captures, detail, input,
                    retained:*retained, preview, declarations, root:&root, content:&content, finer:finer.map(|(finer,_)|finer), presented,
                };
                let mut attempt=ComposeAttempt::new(budget);
                let time_now=std::mem::take(&mut timed_sources);
                if time_now { r.telemetry.phase_begin(8, &r.device, &r.queue, encoder); }
                let streamed=(|| -> Result<(), GpuRasterError> {
                    for (index,&region) in composes.iter().enumerate() {
                        let required=atomic && !region.intersect(served).is_empty();
                        let outcome=self.accept_cell(scene,r,packet,encoder,budget,region,planned.get_mut(index).and_then(Option::take),&ctx,&mut attempt)?;
                        match attempt.record(region,required,outcome) {
                            Some(cell) if cell.captured=>{
                                let outcome=self.evaluate_cell(scene,r,packet,encoder,budget,cell,&ctx,&mut attempt)?;
                                if let Some(ready)=attempt.record(region,required,outcome) {attempt.completed.push(ready);}
                            },
                            cell=>attempt.accepted.extend(cell),
                        }
                        if attempt.aborted || attempt.exhausted {break;}
                    }
                    Ok(())
                })();
                if time_now { r.telemetry.phase_end(8, encoder); }
                streamed?;
                if attempt.aborted {attempt.abandon(self,scene,budget);target=Root::Store;continue;}
                attempt.exhausted=false;
                let mut accepted=std::mem::take(&mut attempt.accepted).into_iter();
                for cell in accepted.by_ref() {
                    let region=cell.region;
                    let outcome=self.evaluate_cell(scene,r,packet,encoder,budget,cell,&ctx,&mut attempt)?;
                    if let Some(ready)=attempt.record(region,atomic && !region.intersect(served).is_empty(),outcome) {attempt.completed.push(ready);}
                    if attempt.aborted || attempt.exhausted {break;}
                }
                attempt.accepted=accepted.collect();
                if atomic && attempt.completed.units.iter().filter(|ready|!ready.handle.region().intersect(served).is_empty()).count()<required_total {attempt.aborted=true;}
                if attempt.aborted {attempt.abandon(self,scene,budget);target=Root::Store;continue;}
                for cell in attempt.accepted.drain(..) {
                    if ctx.class(cell.region).demanded() {self.pages.lock().unwrap().hold_inputs(&cell.handle,cell.sources)?;}else {self.pages.lock().unwrap().finish_inputs(&cell.handle);}
                }
                blocks.extend(attempt.blocks);refusals.extend(attempt.refusals);
                if atomic {self.staged.clear();}
                break (attempt.completed,attempt.sleeping,attempt.paired);
            };
            let lags=completed.units.iter().filter(|ready|ready.publish).map(|ready|ready.lag).collect::<Vec<_>>();
            if let Some(phase) = compose_phase { r.telemetry.phase_begin(phase, &r.device, &r.queue, encoder); }
            let encoded = (|| -> Result<(bool, Option<_>, PixelRect), GpuRasterError> {
                self.encode_ready_units(scene, r, encoder, &mut completed)?;
                for ReadyUnit {handle,publish,..} in completed.units {
                    self.pages.lock().unwrap().publish_inputs(&handle);
                    if publish {composed.push(handle.region());}
                }
                if target==Root::Window {
                    for region in &composed {written=written.union(texels(*region));}
                    shown=composed.iter().zip(lags).fold(shown,|shown,(region,lag)|shown.union(texels(lag.map_or(*region,|lag|region.intersect(lag)))));
                }
                let mut held_regions=None;
                let held=target==Root::Store && {
                    let selection=self.select_cells(r,served,presented,presented==pages::Accuracy::Exact,&selected)?;
                    let complete=!transition || selection.complete(served);
                    if !complete {
                        let regions=selection.copies.iter().map(|(_,copy,_)|copy.region).collect::<Vec<_>>();
                        held_regions=Some((selection.held,regions));
                    }
                    self.staged=if complete {Vec::new()}else {selection.pins()};
                    copies=if complete {selection.copies}else {Vec::new()};
                    !complete
                };
                let copied=self.copy_cells(r,encoder,commands,copies)?;
                Ok((held, held_regions, copied))
            })();
            if let Some(phase) = compose_phase { r.telemetry.phase_end(phase, encoder); }
            let (held, held_regions, copied) = encoded?;
            if !copied.is_empty() {
                let texels=texels(copied);
                written=written.union(texels);
                shown=shown.union(texels);
            }
            if !held {self.publish_window(r,encoder,written)?;}
            if !prepared.is_empty() && !halves.is_empty() {
                let mut prepared_units=ReadyUnits::default();
                let built=self.half_units(scene,r,packet,encoder,*retained,budget,prepared,&halves,Class::Prefetch,Some(crate::frame_demand::Allowance::Fresh),&mut prepared_units)?;
                self.preparing.extend((built.deferred || more && !prepared_units.is_empty()).then(crate::frame_demand::UnitWait::default));
                self.preparing.extend(built.blocks.into_iter().map(|(_,wait)|wait.unwrap_or_default()));
                self.preparing.extend(built.refusals.into_iter().map(|(_,refusal,allowance)|crate::frame_demand::UnitWait::parked(refusal,allowance)));
                if !prepared_units.is_empty() {
                    self.encode_ready_units(scene,r,encoder,&mut prepared_units)?;
                    for ReadyUnit {handle,..} in prepared_units.units {self.pages.lock().unwrap().publish_inputs(&handle);}
                }
            }
            if presented==pages::Accuracy::Exact {blocks.extend(composed.iter().map(|region|(*region,waiting_on(scene,r,declarations,&GpuRasterError::NotReady))));}
            let wait=blocks.iter().find_map(|(_,wait)|wait.clone());
            for (region,wait) in blocks {self.block(region,wait);}
            if let Some((finer,_))=finer {self.follow_pairs(finer,&paired);}
            if !matches!(destination,Destination::Navigator) {for (region,waits) in sleeping {self.sleep(region,waits);}}
            if !refusals.is_empty() {self.cohort=Default::default();}
            for (region,refusal,allowance) in refusals {self.refuse(region,&refusal,allowance);}
            if let Some((held,regions))=held_regions && !self.follow_held(r,served,held,&regions) {
                for region in regions {self.block(region,wait.clone());}
            }
        }
        if !self.cohort.is_empty() && self.coverage_complete() {self.cohort=Default::default();}
        if view && !live && !stroking {self.pivot_pending=self.pivot_inputs_pending(scene,r,packet);}
        if view && live && self.ends_contact(packet) {self.end_contact(encoder);}
        else if view && holding && !live && stroking {self.begin_contact(scene,r,packet,encoder,*retained,budget)?;}
        if view {
            if !live { self.ensure_motion_above(scene, r, packet, encoder, *retained, budget)?; }
            self.project_above(scene, r, packet, encoder, commands)?;
        }
        for region in &composed {
            let [_, _, width, height] = display_mips::texel_rect(region.window_local(output_bounds), level);
            r.metrics.composited_pixels += u64::from(width) * u64::from(height);
            r.metrics.frame_composited_pages.extend(page_coordinates(*region).map(|coordinate| (self.plan.level, coordinate)));
        }
        if scene.object_results.needs_retirement() { scene.object_results.flush_retired(encoder); }
        let bounds = self.plan.bounds;
        let document = |written: PixelRect| display_mips::texel_to_doc(written, [output_bounds.min_x(), output_bounds.min_y()], level, bounds);
        if matches!(destination, Destination::View) {
            crate::performance_trace::counter(c"Capy main mip box pixels", written.area());
            crate::performance_trace::counter(c"Capy main mip regions", composed.len() as u64);
        }
        if !matches!(destination, Destination::Navigator) {
            let mip_phase = if matches!(destination, Destination::Overview(..)) { 12 } else { 11 };
            r.telemetry.phase_begin(mip_phase, &r.device, &r.queue, encoder);
            let reduced = (|| -> Result<(), GpuRasterError> {
                if let Some((finer,changed))=finer {
                    let derived=self.derive(scene,r,encoder,commands,finer,changed)?;
                    if !derived.is_empty() || self.derived_records_ready() {self.commit_window(r,encoder)?;}
                    shown=shown.union(texels(derived));
                }
                self.reduce_output(scene,r,encoder,commands)
            })();
            r.telemetry.phase_end(mip_phase, encoder);
            reduced?;
        }
        Ok(document(shown.union(texels(absorbed))))
    }
    fn publish_window(&mut self,r:&mut WgpuRasterizer,encoder:&mut submission::CommandEncoder,written:PixelRect)->Result<(),GpuRasterError> {
        if let Some(stamped)=self.pixels.committed_root().map(pages::CommittedImage::authored).filter(|_|written.is_empty()) {
            let current=self.current_authored();
            if stamped==current.as_ref().map(|(_,authored)|*authored) || current.is_some_and(|(frame,authored)|self.pixels.restamp(&frame,authored)) {return Ok(());}
        }
        self.commit_window(r,encoder)
    }
    fn drawn(&self, r: &WgpuRasterizer, packet: FramePacket<'_>, node: &graph::Node, window: DocRect, exact: bool) -> Result<Option<images::Drawn>, GpuRasterError> {
        if !self.at_rest(r, packet) || !r.preview_layers.is_empty() || r.stamp.has_any_overlay() || r.transform_preview.is_some() { return Ok(None); }
        let frame = self.expected_frame().ok_or(GpuRasterError::Invariant("signature frame is missing or inconsistent"))?;
        Ok(Some(images::Drawn { content: frame.expected(node, window, 0, 0)?, exact }))
    }
    fn at_rest(&self, r: &WgpuRasterizer, packet: FramePacket<'_>) -> bool {
        self.gesture.is_none() && packet.dab_batches.is_empty() && refinement::refining(r)
    }
    fn draws_whole(&self, r: &WgpuRasterizer, packet: FramePacket<'_>) -> bool {
        self.plan.level == 0 && self.at_rest(r, packet) && stack::support(packet.scene, 0).is_none()
    }
    fn defers_cell(&self,region:PixelRect,visible:PixelRect,own:&[PixelRect])->bool {
        (!own.is_empty() && if own.contains(&region) {self.pivot_missing(region)}else {self.keyless_unrefused(region)})
            || (region.intersect(visible).is_empty() && !own.contains(&region) && self.awaits_pair(region))
    }
    #[expect(clippy::too_many_arguments, reason = "A window shares the pass's scene, encoder and context with the units drawn before it")]
    fn prepare_native_cell<T>(&mut self,scene:&mut Scene,r:&mut WgpuRasterizer,packet:FramePacket<'_>,encoder:&mut submission::CommandEncoder,region:PixelRect,ctx:&ComposeContext<'_>,completed:&mut ReadyUnits)->Result<Option<CellOutcome<T>>,GpuRasterError> {
        match self.prepare_native(scene,r,packet,encoder,region,ctx.input,completed) {
            Ok(())=>Ok(None),
            Err(error@(GpuRasterError::NotReady|GpuRasterError::Waiting(_)|GpuRasterError::NotPublished))=>Ok(Some(CellOutcome::Blocked(waiting_on(scene,r,ctx.declarations,&error)))),
            Err(GpuRasterError::SourceWorkingSetExceeded)=>Ok(Some(CellOutcome::Refused(outgrown(r,ctx.class(region)),self.cell_allowance(r,region)))),
            Err(error)=>Err(error),
        }
    }
    #[expect(clippy::too_many_arguments, reason = "Per-cell acceptance shares the pass's scene, encoder, budget, context and attempt state")]
    fn accept_cell(
        &mut self, scene: &mut Scene, r: &mut WgpuRasterizer, packet: FramePacket<'_>, encoder: &mut submission::CommandEncoder,
        budget: &mut WorkBudget, region: PixelRect, planned: Option<Vec<(SourceTarget, SourceRequest)>>, ctx: &ComposeContext<'_>, attempt: &mut ComposeAttempt,
    ) -> Result<CellOutcome<AcceptedCell>, GpuRasterError> {
        let streaming = if planned.is_some() { false } else {
            if self.defers_cell(region, ctx.visible, ctx.own) { return Ok(CellOutcome::Later(false)); }
            self.streaming(region)?
        };
        let cell_class = ctx.class(region);
        let optional = !ctx.atomic && cell_class != Class::Authored && self.displays(region);
        if optional && budget.yielding() { return Ok(CellOutcome::Later(!budget.required(cell_class))); }
        if !budget.fits(cell_class, !attempt.accepted.is_empty() || !attempt.completed.is_empty(), object_cache::PASS_TAPS) { return Ok(CellOutcome::Later(true)); }
        let requests = match planned {
            Some(requests) => requests,
            None => {
                let requests = self.region_sources(scene, r, packet, region, ctx.tiled);
                if ctx.atomic {
                    if streaming || !self.sources_ready(scene, r, &requests) { return Ok(CellOutcome::Later(false)); }
                } else if !streaming && !self.sources_ready(scene, r, &requests) {
                    if let Some(wait) = &attempt.producing { return Ok(CellOutcome::Blocked(wait.clone())); }
                    if budget.source_pages_for(cell_class, optional) == 0 {
                        return Ok(if budget.yields(cell_class, optional) { CellOutcome::Later(!budget.required(cell_class)) } else { CellOutcome::Blocked(None) });
                    }
                }
                requests
            }
        };
        let node = if ctx.settles && self.pivot_missing(region) { ctx.content.clone() } else { ctx.root.clone() };
        let captured = !ctx.atomic && ctx.captures && cell_plan::Footprint::captures(&node, packet.scene, self.plan.level, ctx.detail);
        if captured && !streaming
            && let Some(outcome) = self.prepare_native_cell(scene, r, packet, encoder, region, ctx, &mut attempt.completed)? { return Ok(outcome); }
        let allowance = self.cell_allowance(r, region);
        let handle = match self.accept_parent(scene, r, packet, region, &requests, ctx.retained, ctx.tiled, std::slice::from_ref(&node), ctx.target, ctx.preview, cell_class, if budget.required(cell_class) { cell_class } else { Class::Prefetch }, allowance, attempt.closed.as_ref(), encoder) {
            Ok(Ok(handle)) => handle,
            Ok(Err(Some(refusal))) => { if !ctx.atomic { attempt.closed = Some(refusal.clone()); } return Ok(CellOutcome::Refused(refusal, allowance)); }
            Ok(Err(None)) => return Ok(CellOutcome::Blocked(waiting_on(scene, r, ctx.declarations, &GpuRasterError::NotReady))),
            Err(error @ GpuRasterError::NotPublished) => return Ok(CellOutcome::Blocked(waiting_on(scene, r, ctx.declarations, &error))),
            Err(error) => return Err(error),
        };
        if ctx.atomic {
            if self.streaming(region)? { self.pages.lock().unwrap().finish_inputs(&handle); return Ok(CellOutcome::Later(false)); }
        } else {
            match self.stream_sources(scene, r, packet, encoder, &handle, &requests, cell_class, optional, budget, ctx.finer, None)? {
                sources::Streamed::Complete => {}
                sources::Streamed::Waiting(wait) => {
                    #[cfg(test)] crate::test_support::PassCounts { destination_units: 1, ..Default::default() }.record();
                    if wait.is_none() && budget.yields(cell_class, optional) {
                        if !cell_class.demanded() { self.pages.lock().unwrap().finish_inputs(&handle); }
                        return Ok(CellOutcome::Later(!budget.required(cell_class)));
                    }
                    if cell_class.demanded() { attempt.producing = Some(wait.clone()); } else { self.pages.lock().unwrap().finish_inputs(&handle); }
                    return Ok(CellOutcome::Blocked(wait));
                }
                sources::Streamed::Paired => {
                    if !cell_class.demanded() { self.pages.lock().unwrap().finish_inputs(&handle); }
                    return Ok(CellOutcome::Paired);
                }
                sources::Streamed::Refused(refusal) => { attempt.closed = Some(refusal.clone()); return Ok(CellOutcome::Refused(refusal, allowance)); }
            }
        }
        r.image_decode_queue(r.device.working_space())?.prioritize(packet.view, region);
        budget.spend(object_cache::PASS_TAPS);
        let sources = self.pages.lock().unwrap().take_inputs(&handle)?;
        if let Some(refusal) = sources.objects_refusal().cloned() {
            if self.displays(region) {
                if !ctx.atomic && cell_class.demanded() { self.pages.lock().unwrap().hold_inputs(&handle, sources)?; } else { self.pages.lock().unwrap().finish_inputs(&handle); }
                return Ok(CellOutcome::Refused(refusal, crate::frame_demand::Allowance::Fresh));
            }
            attempt.refusals.push((region, refusal, crate::frame_demand::Allowance::Fresh));
        }
        let evaluated = if sources.objects_fall_back() { Class::Fallback } else { cell_class };
        #[cfg(test)] crate::test_support::PassCounts { destination_units: 1, ..Default::default() }.record();
        Ok(CellOutcome::Ready(AcceptedCell { region, handle, sources, class: evaluated, node, captured, prepared: !streaming }))
    }
    #[expect(clippy::too_many_arguments, reason = "Per-cell evaluation shares the pass's scene, encoder, budget, context and attempt state")]
    fn evaluate_cell(
        &mut self, scene: &mut Scene, r: &mut WgpuRasterizer, packet: FramePacket<'_>, encoder: &mut submission::CommandEncoder,
        budget: &mut WorkBudget, cell: AcceptedCell, ctx: &ComposeContext<'_>, attempt: &mut ComposeAttempt,
    ) -> Result<CellOutcome<ReadyUnit>, GpuRasterError> {
        let AcceptedCell { region, handle, mut sources, class: evaluated, node, captured, prepared } = cell;
        let cell_class = ctx.class(region);
        if captured && !prepared {
            match self.prepare_native_cell(scene, r, packet, encoder, region, ctx, &mut attempt.completed) {
                Ok(Some(outcome)) => {
                    if matches!(outcome, CellOutcome::Blocked(_)) && cell_class.demanded() { self.pages.lock().unwrap().hold_inputs(&handle, sources)?; }
                    else { self.pages.lock().unwrap().finish_inputs(&handle); }
                    return Ok(outcome);
                }
                Ok(None) => {}
                Err(error) => return Err(error),
            }
        }
        let start = scene.jobs.len();
        let mut unit = Unit::default();
        let input = unit_plan(ctx.input, packet.scene, region, ctx.tiled, Some(self.graph.objects()));
        let result = (|| -> Result<(), GpuRasterError> {
            #[cfg(test)] let _record = crate::scene::sources::record_reads(&sources);
            let mut compositor = Evaluator {
                cache: &mut *self, scene: &mut *scene, packet, r: &mut *r, encoder,
                region: region.into(), declared: region.into(), input, tiled: ctx.tiled, unit: &mut unit, accepted: &mut sources,
                previous_motion: attempt.completed.units.iter().rev().find_map(|ready| ready.unit.motion.as_ref()), retained: ctx.retained,
                approximate: false, preview: ctx.preview, class: evaluated,
            };
            compositor.evaluate_root(&node, ctx.target)?;
            if !compositor.unit.ready(compositor.scene, compositor.r, compositor.encoder, start, cell_class)? { return Err(GpuRasterError::NotReady); }
            Ok(())
        })();
        unit.sources.extend(sources)?;unit.sources.check_unit(handle.input_unit())?;
        match result {
            Ok(()) => {
                if ctx.atomic && ctx.presented == pages::Accuracy::Exact && !unit.window.iter().all(|write| write.accuracy == pages::Accuracy::Exact) {
                    self.pages.lock().unwrap().finish_inputs(&handle);scene.discard_jobs_from(start);return Ok(CellOutcome::Later(false));
                }
                let work = scene.planned_work(start);
                if !budget.fits(cell_class, !attempt.completed.is_empty(), work) {
                    if ctx.atomic { self.pages.lock().unwrap().finish_inputs(&handle); } else { self.pages.lock().unwrap().hold_inputs(&handle, std::mem::take(&mut unit.sources))?; }
                    scene.discard_jobs_from(start);return Ok(CellOutcome::Later(true));
                }
                budget.spend(work);unit.work = work;
                attempt.sleeping.push((region, std::mem::take(&mut unit.waits)));
                let lag = self.shown_writes(&[region])[0].1;
                Ok(CellOutcome::Ready(ReadyUnit { unit, handle, publish: true, lag }))
            }
            Err(GpuRasterError::Waiting(waiting)) => { self.pages.lock().unwrap().finish_inputs(&handle);scene.discard_jobs_from(start);Ok(CellOutcome::Refused(waiting.need().clone(), self.cell_allowance(r, region))) }
            Err(error @ (GpuRasterError::NotReady | GpuRasterError::NotPublished)) => {
                let err = if unit.sources.failure(r).is_some() { GpuRasterError::NotPublished } else { error };
                scene.discard_jobs_from(start);
                if ctx.atomic { self.pages.lock().unwrap().finish_inputs(&handle); }
                else { attempt.sleeping.push((region, std::mem::take(&mut unit.waits)));self.pages.lock().unwrap().hold_inputs(&handle, std::mem::take(&mut unit.sources))?; }
                Ok(CellOutcome::Blocked(waiting_on(scene, r, ctx.declarations, &err)))
            }
            Err(GpuRasterError::SourceWorkingSetExceeded) => { self.pages.lock().unwrap().finish_inputs(&handle);scene.discard_jobs_from(start);Ok(CellOutcome::Refused(outgrown(r, cell_class), self.cell_allowance(r, region))) }
            Err(error) => { scene.discard_unencoded_jobs();Err(error) }
        }
    }
    #[expect(clippy::too_many_arguments, reason = "A window shares the pass's scene and encoder with the units drawn before it")]
    fn prepare_native(&mut self, scene: &mut Scene, r: &mut WgpuRasterizer, packet: FramePacket<'_>, encoder: &mut submission::CommandEncoder, region: PixelRect, input: display_mips::Plan, completed: &mut ReadyUnits)
        -> Result<(), GpuRasterError> {
        self.encode_ready_units(scene, r, encoder, completed)?;
        let output = DocRect::from(region).aligned(PAGE_SIZE.max(display_mips::doc_align(self.plan.level))).intersect(input.doc_bounds).in_frame(packet.document_extent);
        let window = scene.cached_capture_window(packet.scene, output);
        let drawn = self.drawn(r, packet, self.graph.root.as_ref().unwrap(), window, false)?;
        let result = scene.prepare_drawn_region(r, packet, (output, window), drawn, encoder);
        scene.discard_unencoded_jobs();
        scene.placement_display = true;
        result
    }
    #[expect(clippy::too_many_arguments, reason = "Half units share the frame's scene, encoding and budget with the pass that wants them")]
    fn half_units(&mut self, scene: &mut Scene, r: &mut WgpuRasterizer, packet: FramePacket<'_>, encoder: &mut submission::CommandEncoder, retained: u64,
        budget: &mut WorkBudget, regions: Vec<PixelRect>, halves: &[graph::Node], class: Class, pivot: Option<crate::frame_demand::Allowance>, completed: &mut ReadyUnits,
    ) -> Result<HalfUnits, GpuRasterError> {
        let mut built=HalfUnits::default();
        let Some(root)=self.graph.root.clone() else {return Ok(built);};
        let declarations=self.declarations();
        let input=self.input_plan(packet.scene);
        let tiled=use_tiles(r,self.plan,packet,Some(scene)) && !(self.plan.level>0 && self.graph.fused_transform(r,&root));
        let detail=self.detail(r,packet);
        let mut regions=regions;
        regions.sort_by_cached_key(|region|!self.streaming(*region).is_ok_and(|streaming|streaming));
        let (mut producing,mut closed,mut touched)=(None,None::<crate::residency::Blocked>,false);
        for region in regions {
            if !budget.fits(class,!completed.is_empty(),object_cache::PASS_TAPS) {built.deferred=true;break;}
            let missing=halves.iter().filter(|half|!self.branch_ready(half,region,class)).cloned().collect::<Vec<_>>();
            if missing.is_empty() {continue;}
            let streaming=self.streaming(region)?;
            if !streaming && pivot.is_none() {continue;}
            let allowance=if pivot==Some(crate::frame_demand::Allowance::Fresh) {self.cell_allowance(r,region)}else {crate::frame_demand::Allowance::Spent};
            let requests=self.region_sources(scene,r,packet,region,tiled);
            if !streaming && !self.sources_ready(scene,r,&requests) {
                if let Some(wait)=&producing {built.blocks.push((region,Option::clone(wait)));continue;}
                if budget.source_pages(class)==0 {built.deferred=true;break;}
            }
            if !touched {
                let cache=&*self;
                let siblings:Vec<_>=pages::coordinates(cache.plan.bounds,cache.plan.level).flat_map(|coordinate| {
                    let area=pages::bounds(coordinate,cache.plan.level,cache.plan.extent).intersect(cache.plan.bounds);
                    halves.iter().map(move|half|(cache.page_key(half.clone(),area),area))
                }).collect();
                self.pages.lock().unwrap().touch_siblings(&siblings,self.required_input_level(),class,halves.iter().all(|half|self.shows(half)));
                touched=true;
            }
            if !streaming && missing.iter().any(|half|cell_plan::Footprint::captures(half,packet.scene,self.plan.level,detail)) {
                match self.prepare_native(scene,r,packet,encoder,region,input,completed) {
                    Err(error@(GpuRasterError::NotReady|GpuRasterError::Waiting(_)|GpuRasterError::NotPublished))=>{built.blocks.push((region,waiting_on(scene,r,declarations,&error)));continue;},
                    Err(GpuRasterError::SourceWorkingSetExceeded)=>{built.refusals.push((region,outgrown(r,class),allowance));continue;},
                    result=>result?,
                }
            }
            let handle=match self.accept_parent(scene,r,packet,region,&requests,retained,tiled,&missing,Root::Store,false,class,if budget.required(class) {class} else {Class::Prefetch},allowance,closed.as_ref(),encoder) {
                Ok(Ok(handle))=>handle,
                Ok(Err(Some(refusal)))=>{closed=Some(refusal.clone());built.refusals.push((region,refusal,allowance));continue;},
                Ok(Err(None))=>{built.blocks.push((region,waiting_on(scene,r,declarations,&GpuRasterError::NotReady)));continue;},
                Err(error@GpuRasterError::NotPublished)=>{built.blocks.push((region,waiting_on(scene,r,declarations,&error)));continue;},
                Err(error)=>return Err(error),
            };
            match self.stream_sources(scene,r,packet,encoder,&handle,&requests,class,false,budget,None,Some(completed))? {
                sources::Streamed::Complete=>{},
                sources::Streamed::Waiting(wait)=>{
                    if wait.is_none() && budget.yields(class,false) {
                        if !class.demanded() {self.pages.lock().unwrap().finish_inputs(&handle);}
                        built.deferred=true;break;
                    }
                    if class.demanded() {producing=Some(wait.clone());}else {self.pages.lock().unwrap().finish_inputs(&handle);}
                    built.blocks.push((region,wait));continue;
                },
                sources::Streamed::Paired=>{
                    if !class.demanded() {self.pages.lock().unwrap().finish_inputs(&handle);}
                    continue;
                },
                sources::Streamed::Refused(refusal)=>{closed=Some(refusal.clone());built.refusals.push((region,refusal,allowance));continue;},
            }
            #[cfg(test)] crate::test_support::PassCounts {destination_units:1,..Default::default()}.record();
            budget.spend(object_cache::PASS_TAPS);
            let start = scene.jobs.len();
            let mut unit = Unit::default();
            let mut sources=self.pages.lock().unwrap().take_inputs(&handle)?;
            let input = unit_plan(input, packet.scene, region, tiled, Some(self.graph.objects()));
            let result = (|| {
                #[cfg(test)]
                let _record=crate::scene::sources::record_reads(&sources);
                let mut compositor = Evaluator { cache: self, scene, packet, r, encoder, region: region.into(), declared: region.into(), input, tiled,
                    unit: &mut unit, accepted:&mut sources,
                    previous_motion: completed.units.iter().rev().find_map(|ready| ready.unit.motion.as_ref()),retained,
                    approximate: false, preview: false, class };
                for half in &missing { compositor.evaluate_root(half,Root::Store)?; }
                compositor.unit.ready(compositor.scene, compositor.r, compositor.encoder, start, class)
            })();
            unit.sources.extend(sources)?;unit.sources.check_unit(handle.input_unit())?;
            match result {
                Ok(true) => {
                    let work=scene.planned_work(start);
                    if !budget.fits(class,!completed.is_empty(),work) {self.pages.lock().unwrap().finish_inputs(&handle);scene.discard_jobs_from(start);built.deferred=true;break;}
                    budget.spend(work);unit.work=work;
                    completed.push(ReadyUnit {unit,handle,publish:false,lag:None});
                },
                Err(GpuRasterError::SourceWorkingSetExceeded) => {
                    self.pages.lock().unwrap().finish_inputs(&handle);scene.discard_jobs_from(start);
                    built.refusals.push((region,outgrown(r,class),allowance));
                },
                Ok(false) => {
                    let err = if unit.sources.failure(r).is_some() { GpuRasterError::NotPublished } else { GpuRasterError::NotReady };
                    self.pages.lock().unwrap().finish_inputs(&handle);scene.discard_jobs_from(start);
                    built.blocks.push((region,waiting_on(scene,r,declarations,&err)));
                },
                Err(GpuRasterError::Waiting(waiting)) => {
                    self.pages.lock().unwrap().finish_inputs(&handle);scene.discard_jobs_from(start);
                    let refusal=waiting.need().clone();
                    closed=Some(refusal.clone());
                    built.refusals.push((region,refusal,allowance));
                },
                Err(error@(GpuRasterError::NotReady|GpuRasterError::NotPublished)) => {
                    self.pages.lock().unwrap().finish_inputs(&handle);scene.discard_jobs_from(start);
                    built.blocks.push((region,waiting_on(scene,r,declarations,&error)));
                },
                Err(error) => {scene.discard_unencoded_jobs();return Err(error);}
            }
        }
        Ok(built)
    }
    fn encode_ready_units(&mut self, scene: &mut Scene, r: &mut WgpuRasterizer, encoder: &mut submission::CommandEncoder,
        ready: &mut ReadyUnits,
    ) -> Result<(), GpuRasterError> {
        let start = ready.committed;
        self.encode_units(scene, r, encoder, ready.units[start..].iter_mut().map(|ready| std::mem::take(&mut ready.unit)))?;
        ready.committed = ready.units.len();
        Ok(())
    }
    fn encode_units(&mut self, scene: &mut Scene, r: &mut WgpuRasterizer, encoder: &mut submission::CommandEncoder,
        units: impl IntoIterator<Item = Unit>,
    ) -> Result<(), GpuRasterError> {
        let mut wrote_root = false;
        let result = {
            let watch = self.pixels.inherited().and(self.pixels.root()).map(|image| (&image.texture, &mut wrote_root));
            scene.encode_jobs_watching(r, encoder, None, &[], watch)
        };
        if wrote_root { self.pixels.clear_inherited(); }
        if let Err(error) = result {
            scene.discard_unencoded_jobs();return Err(error);
        }
        for mut unit in units {
            std::mem::take(&mut unit.sources).track(encoder);
            unit.commit(self, scene, encoder);
        }
        Ok(())
    }

    fn copy_level(&mut self,scene:&Scene,r:&mut WgpuRasterizer,encoder:&mut submission::CommandEncoder,commands:&mut RegionRecords)->Result<PixelRect,GpuRasterError> {
        self.ensure_window(r,scene,encoder).map_err(|_|GpuRasterError::NotReady)?;
        let selection=self.select_cells(r,self.plan.bounds,pages::Accuracy::Display,refinement::refining(r),&|_|Class::Visible)?;
        if selection.transition && !selection.complete(self.plan.bounds) {return Ok(PixelRect::EMPTY);}
        let copied=self.copy_cells(r,encoder,commands,selection.copies)?;
        if !copied.is_empty() {self.commit_window(r,encoder)?;}
        self.reduce_output(scene,r,encoder,commands)?;
        Ok(copied)
    }

    fn derive(&mut self,scene:&Scene,r:&mut WgpuRasterizer,encoder:&mut submission::CommandEncoder,commands:&mut RegionRecords,
        finer:&Cache,changed:PixelRect,
    )->Result<PixelRect,GpuRasterError> {
        self.unabsorbed.add(changed);
        let region=self.derivation(finer,changed);
        let Some(input)=finer.reduction_input(region) else {return Ok(PixelRect::EMPTY);};
        let Some(written)=self.reduce_from(scene,r,encoder,commands,input,region)? else {return Ok(PixelRect::EMPTY);};
        self.cells.lock().unwrap().reduced(self.plan,region,changed,encoder.submission(),finer.pixels.committed_root());
        self.pixels.derived(written,encoder.submission());
        Ok(region)
    }
    fn derivation(&self,finer:&Cache,changed:PixelRect)->PixelRect {self.cells.lock().unwrap().derivations(self.plan,changed).intersect(finer.plan.bounds)}
    fn owes_derivation(&self,finer:&Cache)->bool {finer.pixels.committed_root().is_some() && !self.derivation(finer,finer.underived.region()).is_empty()}
    fn owes_absorption(&self)->bool {!self.unabsorbed.region().is_empty()}
    fn absorb(&mut self,scene:&Scene,r:&mut WgpuRasterizer,encoder:&mut submission::CommandEncoder,commands:&mut RegionRecords,
        finer:&Cache,
    )->Result<PixelRect,GpuRasterError> {
        if !self.owes_absorption() || finer.pixels.committed_root().is_none() {return Ok(PixelRect::EMPTY);}
        let mut absorbed=PixelRect::EMPTY;
        for part in self.absorptions(finer,self.unabsorbed.region()) {
            let Some(written)=self.reduce_from(scene,r,encoder,commands,finer.reduction_input(part).unwrap(),part)? else {continue;};
            #[cfg(test)] crate::test_support::PassCounts {absorbed_texels:written.area(),..Default::default()}.record();
            self.pixels.derived(written,encoder.submission());
            absorbed=absorbed.union(part);
        }
        self.unabsorbed.take(encoder.submission());
        if !absorbed.is_empty() {self.commit_window(r,encoder)?;}
        Ok(absorbed)
    }
    fn hand_over(&mut self,scene:&Scene,r:&mut WgpuRasterizer,encoder:&mut submission::CommandEncoder,commands:&mut RegionRecords)->Result<(),GpuRasterError> {
        let Some(mut overview)=self.overview.take() else {return Ok(());};
        let absorbed=overview.absorb(scene,r,encoder,commands,self);
        self.overview=Some(overview);
        absorbed.map(|_|())
    }
    fn reduction_input(&self,region:PixelRect)->Option<&Image> {
        let root=self.pixels.committed_root()?.image();
        let [x,y,width,height]=display_mips::texel_rect(region.window_local(root.plan.bounds),root.plan.level);
        let reduced=PixelRect::new(x,y,x+width,y+height).intersect(self.pixels.unreduced()).is_empty();
        Some(self.pixels.committed_next().filter(|_|reduced).map_or(root,pages::CommittedImage::image))
    }
    fn reduce_from(&mut self,scene:&Scene,r:&mut WgpuRasterizer,encoder:&mut submission::CommandEncoder,commands:&mut RegionRecords,
        input:&Image,region:PixelRect,
    )->Result<Option<PixelRect>,GpuRasterError> {
        if region.is_empty() || self.plan.level < input.plan.level {return Ok(None);}
        let format=self.precision.format();
        if self.ensure_window(r,scene,encoder).is_err() {return Ok(None);}
        let output=self.pixels.root().unwrap();
        let [x,y,width,height]=display_mips::texel_rect(region.window_local(output.plan.bounds),self.plan.level);
        #[cfg(test)] crate::test_support::PassCounts {window_reduced_texels:u64::from(width)*u64::from(height),..Default::default()}.record();
        let level=input.plan.level as u32;
        let mut values=[0;24];
        values[..8].copy_from_slice(&[x,y,width,height,input.plan.bounds.width(),input.plan.bounds.height(),1<<(self.plan.level - input.plan.level) as u32,(level<<8)|8]);
        values[14]=((input.plan.bounds.min_x()>>level) as f32).to_bits();
        values[15]=((input.plan.bounds.min_y()>>level) as f32).to_bits();
        let binding=RegionRecords::binding(r,&input.view,&r.empty_view,&output.view);
        commands.reduce(r,encoder,values,&binding,"reduce a finer window",format)?;
        Ok(Some(PixelRect::new(x,y,x+width,y+height)))
    }
    fn reduce_output(&mut self,scene:&Scene, r: &mut WgpuRasterizer, encoder: &mut crate::submission::CommandEncoder, commands: &mut RegionRecords) -> Result<(), GpuRasterError> {
        if !self.samples_next {
            if !self.pixels.unreduced().is_empty() {
                self.pixels.release_next();
            }
            return Ok(());
        }
        let region=self.pixels.unreduced();
        if region.is_empty() || self.pixels.committed_root().is_none() { return Ok(()); }
        if !self.coverage_complete() {return Ok(());}
        if self.pixels.next().is_none() {
            let bytes=self.owed_window_bytes();
            let Some(allowance)=self.reduction_wait.as_ref().map_or(Some(crate::frame_demand::Allowance::Fresh),|wait|wait.eligible(r)) else {return Ok(());};
            let reservation=match self.reserve_window(r,scene,bytes,allowance) {
                Ok(reservation)=>reservation,
                Err(refusal)=>{self.reduction_wait=Some(crate::frame_demand::UnitWait::parked(refusal,allowance));return Ok(());},
            };
            self.reduction_wait=None;
            self.pixels.ensure(r,self.plan,self.precision.format(),reservation.charge());
        }
        let (input, output) = (self.pixels.root().unwrap().clone(), self.pixels.next().unwrap().clone());
        let next_origin = [region.min_x() / 2, region.min_y() / 2];
        let next_end = [region.max_x().div_ceil(2), region.max_y().div_ceil(2)];
        let next_size = [0, 1].map(|i| next_end[i] - next_origin[i]);
        let binding = RegionRecords::binding(r, &input.view, &r.empty_view, &output.view);
        let mut values = [0; 24];
        values[..8].copy_from_slice(&[
            next_origin[0], next_origin[1], next_size[0], next_size[1],
            input.plan.bounds.width(), input.plan.bounds.height(), 2, ((input.plan.level as u32) << 8) | 8,
        ]);
        let (records, offset) = commands.write_reduction(r, encoder, values)?;
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("reduce composed display levels"), timestamp_writes: None,
        });
        pass.set_pipeline(&r.scene_pipelines.scale.output(output.texture.format()).reduce_pair);
        pass.set_bind_group(0, &records, &[offset]);
        pass.set_bind_group(1, &binding, &[]);
        pass.dispatch_workgroups(next_size[0].div_ceil(8), next_size[1].div_ceil(8), 1);
        drop(pass);
        self.pixels.commit_next(encoder.submission(), PixelRect::new(next_origin[0], next_origin[1], next_end[0], next_end[1]));
        Ok(())
    }
}

#[derive(Clone)]
struct Placed {
    view: wgpu::TextureView,
    slot: Option<Slot>,
    transform: layer_core::ImageTransform,
    shift: [i64; 2],
    plan: display_mips::Plan,
    outside: f32,
    opacity: f32,
    backdrop: [f32; 4],
    encode: bool,
}

impl Placed {
    fn record(&self, output: display_mips::Plan, texels: [u32; 4]) -> Result<[u8; scene::resample::UNIFORM_BYTES as usize], GpuRasterError> {
        let scale = display_mips::doc_per_texel(output.level);
        let mut target = output;
        target.doc_bounds = output.doc_bounds.translated(self.shift.map(|v| -v));
        scene::resample::Resample::values(scene::resample::Request {
            moved: &self.transform, kept: &self.transform,
            clip: layer_core::Affine([scale, 0., 0., scale, -(target.doc_bounds.min[0] as f32), -(target.doc_bounds.min[1] as f32)]), extent: [output.bounds.width(), output.bounds.height()], texels,
            display: pixel_transform::DisplayLevel { side: display_mips::doc_align(output.level), opacity: self.opacity, extent: output.extent, backdrop: self.backdrop, encode: self.encode, tone: 0 },
            target, source: self.plan, origins: [[0; 2]; 2], max_lod: 0, outside: self.outside, keep_source: false, identity: false, mesh_offset: [0.; 2],
        })
    }
}

struct TransformSource { id: SourceTarget, placement: layer_core::Affine, opacity: f32, backdrop: [f32; 4], encode: bool, tone: u32 }

#[derive(Clone)]
enum Slot { Root, Cache(scratch::Lease), Scene(scratch::Lease), Scenes([scratch::Lease; 2]), Decoded(super::sources::Lease) }

#[derive(Clone)]
struct Target {
    view: wgpu::TextureView,
    slot: Option<Slot>,
    plan: display_mips::Plan,
}
impl Target {
    fn value(self) -> Value { Value::Image { view: self.view, slot: self.slot, opacity: 1., plan: self.plan, preview: None, encode: false } }
}

enum Value {
    Color([f32; 4]),
    Image { view: wgpu::TextureView, slot: Option<Slot>, opacity: f32, plan: display_mips::Plan, preview: Option<wgpu::TextureView>, encode: bool },
    Placed(Placed),
    Transform(TransformSource),
}
impl Value {
    fn needs_encode(&self) -> bool { matches!(self, Self::Image { encode: true, .. }) }
    fn with_encoding(mut self, value: bool) -> Self {
        if let Self::Image { encode, .. } = &mut self { *encode = value; }
        self
    }
    fn slot(&self) -> Option<Slot> { match self {Self::Image {slot,..}=>slot.clone(),Self::Placed(placed)=>placed.slot.clone(),_=>None} }
    fn view(&self) -> Option<&wgpu::TextureView> { if let Self::Image { view, .. } = self { Some(view) } else { None } }
    fn preview(&self) -> Option<&wgpu::TextureView> { if let Self::Image { preview, .. } = self { preview.as_ref() } else { None } }
    fn color(&self) -> [f32; 4] { if let Self::Color(color) = self { *color } else { [0.; 4] } }
    fn opacity(&self) -> f32 { if let Self::Image { opacity, .. } = self { *opacity } else { 1. } }
    fn with_opacity(mut self, amount: f32) -> Self {
        match &mut self {
            Self::Color(c) => *c = c.map(|v| v * amount),
            Self::Image { opacity, .. } => *opacity *= amount,
            Self::Placed(p) => { p.opacity *= amount; p.backdrop = p.backdrop.map(|v| v * amount); }
            Self::Transform(p) => { p.opacity *= amount; p.backdrop = p.backdrop.map(|v| v * amount); }
        }
        self
    }
}
#[derive(Default)]
pub(super) struct HalfUnits {pub(super) blocks:Vec<(PixelRect,Option<crate::frame_demand::UnitWait>)>,pub(super) refusals:Vec<(PixelRect,crate::residency::Blocked,crate::frame_demand::Allowance)>,pub(super) deferred:bool}
struct ReadyUnit {
    unit: Unit,
    handle: pages::Accepted,
    publish: bool,
    lag: Option<PixelRect>,
}
#[derive(Default)]
struct ReadyUnits {
    units: Vec<ReadyUnit>,
    committed: usize,
}
impl ReadyUnits {
    fn push(&mut self, ready: ReadyUnit) { self.units.push(ready); }
    fn is_empty(&self) -> bool { self.units.is_empty() }
    #[cfg(test)]
    fn len(&self) -> usize { self.units.len() }
    fn has_uncommitted(&self) -> bool { self.committed < self.units.len() }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Root {Window, Store}

enum CellOutcome<T> { Ready(T), Blocked(Option<crate::frame_demand::UnitWait>), Paired, Refused(crate::residency::Blocked, crate::frame_demand::Allowance), Later(bool) }
struct AcceptedCell { region: PixelRect, handle: pages::Accepted, sources: crate::scene::sources::AcceptedInputs, class: Class, node: graph::Node, captured: bool, prepared: bool }
struct ComposeContext<'a> {
    target: Root, atomic: bool, visible: PixelRect, deferred: Class, transition: bool, own: &'a [PixelRect],
    tiled: bool, settles: bool, captures: bool, detail: cell_plan::Detail, input: display_mips::Plan,
    retained: u64, preview: bool, declarations: u64, root: &'a graph::Node, content: &'a graph::Node,
    finer: Option<&'a Cache>, presented: pages::Accuracy,
}
impl ComposeContext<'_> {
    fn class(&self, region: PixelRect) -> Class {
        if region.intersect(self.visible).is_empty() { self.deferred } else if self.transition || self.own.contains(&region) { Class::Authored } else { Class::Visible }
    }
}
#[derive(Default)]
struct ComposeAttempt {
    accepted: Vec<AcceptedCell>, completed: ReadyUnits,
    blocks: Vec<(PixelRect, Option<crate::frame_demand::UnitWait>)>,
    refusals: Vec<(PixelRect, crate::residency::Blocked, crate::frame_demand::Allowance)>,
    sleeping: Vec<(PixelRect, Vec<super::object_cache::ObjectWait>)>,
    paired: Vec<PixelRect>,
    producing: Option<Option<crate::frame_demand::UnitWait>>,
    closed: Option<crate::residency::Blocked>,
    budget_mark: (u64, Option<Class>),
    aborted: bool, exhausted: bool,
}
impl ComposeAttempt {
    fn new(budget: &WorkBudget) -> Self { Self { budget_mark: budget.mark(), ..Default::default() } }
    fn record<T>(&mut self, region: PixelRect, required: bool, outcome: CellOutcome<T>) -> Option<T> {
        match outcome {
            CellOutcome::Ready(value) => Some(value),
            _ if required => { self.aborted = true; None }
            CellOutcome::Blocked(wait) => { self.blocks.push((region, wait)); None }
            CellOutcome::Paired => { self.paired.push(region); None }
            CellOutcome::Refused(refusal, allowance) => { self.refusals.push((region, refusal, allowance)); None }
            CellOutcome::Later(stop) => { self.exhausted |= stop; None }
        }
    }
    fn abandon(mut self, cache: &Cache, scene: &mut Scene, budget: &mut WorkBudget) {
        scene.discard_unencoded_jobs();
        let mut pages = cache.pages.lock().unwrap();
        for cell in self.accepted.drain(..) { pages.finish_inputs(&cell.handle); }
        for ready in self.completed.units.drain(..) { pages.finish_inputs(&ready.handle); }
        budget.restore(self.budget_mark);
    }
}

#[derive(Default)]
struct Unit {
    window: Vec<pages::Write>,
    waiting: bool,
    updates: Vec<(SourceTarget, usize)>,
    motion: Option<super::vectors::MotionImage>,
    sources: crate::scene::sources::AcceptedInputs,
    pages: Vec<pages::Write>,
    reads: Vec<pages::Held>,
    work: u64,
    waits: Vec<super::object_cache::ObjectWait>,
}
impl Unit {
    fn ready(&mut self, scene: &mut Scene, r: &mut WgpuRasterizer, encoder: &mut submission::CommandEncoder, start: usize, class: Class) -> Result<bool, GpuRasterError> {
        let ready=scene.prepare_jobs(r,encoder,start,class)?;
        Ok(!(self.waiting || !ready))
    }
    fn commit(self, cache: &mut Cache, scene: &mut Scene, encoder:&mut submission::CommandEncoder) {
        for image in self.reads {image.track(encoder);}
        for write in self.pages {cache.pages.lock().unwrap().commit(write,self.work,encoder);}
        for write in self.window {
            let region = write.region;
            if cache.show(write, encoder.submission()) {
                cache.wrote_window(region);
            }
        }
        for (id, pages) in self.updates { scene.scale_sources.entries.get_mut(&id).unwrap().updates += pages as u64; }
        if let Some(motion) = self.motion { scene.vectors.replace_motion(motion); }
    }
}
struct Evaluator<'a> {
    cache: &'a mut Cache,
    scene: &'a mut Scene,
    packet: FramePacket<'a>,
    r: &'a mut WgpuRasterizer,
    encoder: &'a mut crate::submission::CommandEncoder,
    region: DocRect,
    declared: DocRect,
    input: display_mips::Plan,
    tiled: bool,
    unit: &'a mut Unit,
    accepted:&'a mut crate::scene::sources::AcceptedInputs,
    previous_motion: Option<&'a super::vectors::MotionImage>,
    retained:u64,
    approximate: bool,
    preview: bool,
    class: Class,
}
fn mapped_material(r: &WgpuRasterizer, packet: FramePacket<'_>, id: SourceTarget) -> bool {
    r.watercolor_style(id).is_some() && r.moving_layer == packet.scene.source_owner(id)
}

impl Evaluator<'_> {
    fn working_plan(&self) -> display_mips::Plan {
        if self.tiled && self.region.min.iter().all(|n| *n >= 0) {
            let span = display_mips::cell_span(self.cache.plan.level);
            let [x, y] = [self.region.min[0] as u32 / span * span, self.region.min[1] as u32 / span * span];
            display_mips::Plan::window(self.cache.plan.extent, self.cache.plan.level, PixelRect::new(x, y, x + span, y + span))
        } else { self.input }
    }
    fn target(&mut self) -> Result<Target, GpuRasterError> {
        let plan = self.working_plan();
        if self.tiled {
            let slot = self.scene.reserve(self.r)?;
            Ok(Target { view: self.scene.pool[slot].view.clone(), slot: Some(Slot::Scene(self.scene.used[slot].lease(slot))), plan })
        } else {
            let slot = self.cache.allocate(self.r, plan)?;
            Ok(Target { view: self.cache.output[slot.index].view.clone(), slot: Some(Slot::Cache(slot)), plan })
        }
    }
    fn release(&mut self, slot: Option<Slot>) {
        match slot {
            Some(Slot::Cache(lease) | Slot::Scene(lease)) => drop(lease),
            Some(Slot::Scenes(leases)) => drop(leases),
            slot => drop(slot),
        }
    }
    fn texels(&self, plan: display_mips::Plan) -> [u32; 4] {
        display_mips::texel_rect(plan.doc_bounds.local(self.region), plan.level)
    }
    fn source(&mut self, id: SourceTarget, frame: SourceFrame, extent: [u32; 2], outside: f32) -> Result<Value, GpuRasterError> {
        if self.scene.scale_sources.is_known_empty_paint(self.r, id, self.cache.contact_target())
            || self.cache.pages.lock().unwrap().expected().is_some_and(|expected| expected.source_region_empty(
                self.r, self.packet, self.cache.contact_target(), id, frame, extent, self.declared, self.input.level, &[self.region]))
        {
            return Ok(Value::Color([0.; 4]));
        }
        let value = self.source_pixels(id, frame, extent, outside)?;
        if self.cache.plan.level <= 0 || !mapped_material(self.r, self.packet, id)
            || self.r.transforms.as_ref().is_some_and(|t| t.display_source(id)) { return Ok(value); }
        let placement=self.accepted.placement(id)?;
        let origin = placement.offset;
        let (bounds, radius) = self.scene.material_coverage(self.r, id, origin);
        if bounds.is_empty() { return Ok(value); }
        let material = bounds.expand(radius + 2 * (1 << self.cache.plan.level as u32)).aligned(PAGE_SIZE);
        let region = self.region.aligned(PAGE_SIZE).intersect(material).intersect(self.input.doc_bounds);
        if region.is_empty() { return Ok(value); }
        let value = self.materialize(value, None)?;
        let handle = self.packet.scene.source_owner(id).unwrap();
        let size = region.size()?;
        let local = PixelRect::full(size);
        let pages: Vec<_> = page_coordinates(local).collect();
        let mut plan = display_mips::Plan::window(self.packet.document_extent, self.cache.plan.level, local);
        plan.doc_bounds = region;
        let slot = self.cache.allocate(self.r, plan)?;
        let view = self.cache.output[slot.index].view.clone();
        let packet = FramePacket { scene: self.packet.scene.with_offset64(region.min.map(|n| -(n as f64))), document_extent: size, ..self.packet };
        let placement=placement.material_view(region.min);
        let local_plan = display_mips::Plan::window(size, self.cache.plan.level, local);
        self.scene.reduce_color_pages(self.r, packet,
            handle, local_plan, &view, &pages, Some(&placement), [0; 2], &BTreeMap::new(), None, self.accepted)?;
        self.unit.updates.push((id, pages.len()));
        let material = Target { view, slot: Some(Slot::Cache(slot)), plan }.value();
        self.draw(material, value, layer_core::LayerBlend::Normal, 128, 0, None)
    }
    fn vector(&mut self, owner: OccurrenceHandle, items: &super::vectors::VectorItems, output: Option<Target>, append: bool) -> Result<Value, GpuRasterError> {
        let mut target = self.target()?;
        let align = display_mips::doc_align(target.plan.level);
        let bounds = self.region.intersect(target.plan.doc_bounds).aligned(align);
        let size = bounds.size().map_err(|_| GpuRasterError::ExtentUnsupported)?;
        target.plan.doc_bounds = bounds; target.plan.size = display_mips::texel_size(size, target.plan.level); target.plan.bounds = PixelRect::full(size);
        let plan = target.plan;
        let palette = Scene::vector_palette(self.r, self.packet);
        let origin = |input: display_mips::Plan| display_mips::texel_rect(input.doc_bounds.local(bounds), plan.level);
        let base = output.as_ref().filter(|output| append && output.plan.level == plan.level).map(|output| (output.view.clone(), output.plan));
        if self.accepted.declaring() {
            Scene::declare_vector_images(self.r, self.packet.scene, owner, bounds.min, plan.level, plan.size, self.accepted)?;
            return Ok(Value::Image { view: target.view, slot: target.slot, opacity: 1., plan, preview: None, encode: false });
        }
        let (scene, extent) = (self.packet.scene, self.packet.document_extent);
        let patched = base.as_ref().and_then(|_| self.scene.vectors.repaint_batch(scene, owner, items, false, bounds.min, plan.level, plan.size, extent, palette)).map(|batch| (batch, base.clone()));
        let (batch, kept) = match patched {
            Some(patched) => patched,
            None => {
                if !self.scene.vectors.window_ready(scene,owner,items,bounds.min,plan.level,plan.size,extent,palette) {
                    self.unit.waiting=true;
                    return self.materialize(Value::Color([0.;4]),output);
                }
                let unmoved=matches!(items,super::vectors::VectorItems::Without(_)|super::vectors::VectorItems::Below(_)).then(|| {
                    let node=Arc::new(graph::Expression::Vector {owner,offset:scene.occurrence_offset64(owner).map(f64::to_bits),items:super::vectors::VectorItems::All});
                    let key=self.cache.page_key(node,bounds.in_frame(extent));
                    if key.level!=plan.level {return None;}
                    let image=self.cache.pages.lock().unwrap().get(&key,bounds.in_frame(extent),pages::Accuracy::Display,self.cache.required_input_level(),self.class)?;
                    let source=(image.view.clone(),image.plan);self.unit.reads.push(image);
                    Some(source)
                }).flatten();
                match unmoved.as_ref().and_then(|_| self.scene.vectors.repaint_batch(scene, owner, items, true, bounds.min, plan.level, plan.size, extent, palette)) {
                    Some(batch) => (batch, unmoved),
                    None => (self.scene.vectors.batch(scene, owner, items, bounds.min, plan.level, plan.size, extent, palette), None),
                }
            },
        };
        match kept {
            Some((source, input)) if source.texture().format() == target.view.texture().format() => {
                let [x, y, ..] = origin(input);
                self.scene.jobs.push(Job::Copy { source: source.texture().clone(), source_origin: [x, y],
                    destination: target.view.texture().clone(), origin: [0;2], width: plan.size[0], height: plan.size[1] });
            },
            Some((view, plan)) => { self.materialize(Value::Image { view, slot: None, opacity: 1., plan, preview: None, encode: false }, Some(target.clone()))?; },
            None => self.scene.jobs.push(Job::Clear(target.view.clone(), wgpu::Color::TRANSPARENT)),
        }
        if self.scene.vectors.last_incomplete() {
            self.approximate = true;
        }
        self.scene.push_vector_job(self.r, self.packet.scene, batch, target.view.clone(), self.accepted)?;
        self.materialize(Value::Image { view: target.view, slot: target.slot, opacity: 1., plan, preview: None, encode: false }, output)
    }
    fn vector_motion(&mut self, owner: OccurrenceHandle, output: Option<Target>) -> Result<Value, GpuRasterError> {
        let Some((motion, moving)) = self.scene.scale_sources.vector_motion.clone().filter(|(m, _)| m.owner == owner) else { return self.materialize(Value::Color([0.; 4]), output) };
        let working = self.working_plan();
        let level = working.level;
        let side = display_mips::doc_per_texel(level);
        let align = display_mips::doc_align(level);
        let edit = self.r.vector_motion_edit_drawn.clone();
        let needs_rebuild = self.r.vector_motion_rebuilt.is_some();
        let Some(inverse) = (if needs_rebuild { Some(layer_core::authored::Affine64::default()) } else { super::vectors::level_transform(&motion, level).inverse() }) else {
            return self.materialize(Value::Color([0.; 4]), output);
        };
        let moving = moving.aligned(align);
        let window = self.region.intersect(working.doc_bounds).aligned(align);
        let needed = super::moved_bounds(inverse, window).expand(align).intersect(moving).in_frame(self.packet.document_extent);
        if needed.is_empty() { return self.materialize(Value::Color([0.; 4]), output); }
        let needed = DocRect::from(needed).aligned(align);
        if self.accepted.declaring() {
            let budget_pad = (512. * f64::from(side)).ceil() as i64;
            let budget = DocRect { min: needed.min.map(|v| v - budget_pad), max: needed.max.map(|v| v + budget_pad) };
            let area = moving.intersect(budget).in_frame(self.packet.document_extent);
            let motion_plan = display_mips::Plan::window(self.packet.document_extent, level, area);
            Scene::declare_vector_images(self.r, self.packet.scene, owner, motion_plan.doc_bounds.min, level, motion_plan.size, self.accepted)?;
            let mut target = self.target()?;
            let size = window.size().map_err(|_| GpuRasterError::ExtentUnsupported)?;
            target.plan.doc_bounds = window;
            target.plan.size = display_mips::texel_size(size, level);
            target.plan.bounds = PixelRect::full(size);
            let plan = target.plan;
            return Ok(Value::Image { view: target.view, slot: target.slot, opacity: 1., plan, preview: None, encode: false });
        }
        let Some(layer) = self.packet.scene.vector_layer(owner).cloned() else { return self.materialize(Value::Color([0.; 4]), output); };
        let rebuilt = needs_rebuild.then(|| motion.transform.0.map(f64::to_bits));
        let key = super::vectors::MotionImageKey {
            owner, items: super::vectors::Moving(motion.items.clone()), layer, level,
            offset: self.packet.scene.occurrence_offset64(owner).map(|v| v as i64), edit: edit.clone(), rebuilt,
        };
        let source = self.unit.motion.iter().chain(self.previous_motion).chain(self.scene.vectors.motion.iter())
            .find(|image| image.key == key && image.window.intersect(needed) == needed)
            .map(|image| (image.image.view.clone(), image.window.min));
        let (source, origin) = if let Some(source) = source { source } else {
            let budget_pad = (512. * f64::from(side)).ceil() as i64;
            let budget = DocRect { min: needed.min.map(|v| v - budget_pad), max: needed.max.map(|v| v + budget_pad) };
            let area = moving.intersect(budget).in_frame(self.packet.document_extent);
            let plan = display_mips::Plan::window(self.packet.document_extent, level, area);
            let image = self.scene.vectors.motion_image(self.r, plan);
            let palette = Scene::vector_palette(self.r, self.packet);
            let batch = match (&self.r.vector_motion_rebuilt, &edit) {
                (Some(rebuilt), edit) => self.scene.vectors.rebuilt_motion_batch(rebuilt, super::vectors::edited_paths(edit.as_ref()), self.packet.scene, owner, plan.doc_bounds.min, level, plan.size, self.packet.document_extent, palette),
                (None, Some(edit)) => self.scene.vectors.replacement_batch(edit.paths(), self.packet.scene, owner, plan.doc_bounds.min, level, plan.size, self.packet.document_extent, palette),
                (None, None) => self.scene.vectors.motion_batch(self.packet.scene, owner, &motion.items, plan.doc_bounds.min, level, plan.size, self.packet.document_extent, palette),
            };
            self.scene.jobs.push(Job::Clear(image.view.clone(), wgpu::Color::TRANSPARENT));
            if self.scene.vectors.last_incomplete() {
                self.approximate = true;
            }
            self.scene.push_vector_job(self.r, self.packet.scene, batch, image.view.clone(), self.accepted)?;
            let source = (image.view.clone(), plan.doc_bounds.min);
            self.unit.motion = Some(super::vectors::MotionImage { key, window: plan.doc_bounds, image, revision: 0 });
            source
        };
        let mut target = self.target()?;
        let size = window.size().map_err(|_| GpuRasterError::ExtentUnsupported)?;
        target.plan.doc_bounds = window; target.plan.size = display_mips::texel_size(size, level); target.plan.bounds = PixelRect::full(size);
        self.scene.jobs.push(Job::Clear(target.view.clone(), wgpu::Color::TRANSPARENT));
        self.scene.jobs.push(Job::VectorResample { source, origin,
            target: target.view.clone(), target_origin: window.min, side, size: target.plan.size, inverse });
        let plan = target.plan;
        self.materialize(Value::Image { view: target.view, slot: target.slot, opacity: 1., plan, preview: None, encode: false }, output)
    }
    fn vector_preview(&mut self, owner: OccurrenceHandle, output: Option<Target>) -> Result<Value, GpuRasterError> {
        let Some((_, paths, bounds)) = self.scene.scale_sources.vector_preview.clone().filter(|(o, ..)| *o == owner) else { return self.materialize(Value::Color([0.; 4]), output) };
        if bounds.intersect(self.region).is_empty() { return self.materialize(Value::Color([0.; 4]), output); }
        let mut target = self.target()?;
        let align = display_mips::doc_align(target.plan.level);
        let window = self.region.intersect(target.plan.doc_bounds).aligned(align);
        let size = window.size().map_err(|_| GpuRasterError::ExtentUnsupported)?;
        target.plan.doc_bounds = window; target.plan.size = display_mips::texel_size(size, target.plan.level); target.plan.bounds = PixelRect::full(size);
        let plan = target.plan;
        let offset = self.packet.scene.occurrence_offset64(owner);
        let transform = self.packet.scene.vector_layer(owner).map_or_else(layer_core::authored::Affine64::default, layer_core::authored::vector::VectorObject::transform);
        let batch = self.scene.vectors.preview_batch(&paths, offset, transform, window.min, plan.level, plan.size, self.packet.document_extent, Scene::vector_palette(self.r, self.packet));
        self.scene.jobs.push(Job::Clear(target.view.clone(), wgpu::Color::TRANSPARENT));
        self.scene.push_vector_job(self.r, self.packet.scene, batch, target.view.clone(), self.accepted)?;
        self.materialize(Value::Image { view: target.view, slot: target.slot, opacity: 1., plan, preview: None, encode: false }, output)
    }
    fn objects(&mut self,content:&object_spatial::Content,moving:bool,output:Option<Target>)->Result<Value,GpuRasterError> {
        let mut target=self.target()?;
        let align=display_mips::doc_align(target.plan.level);
        let bounds=self.region.intersect(target.plan.doc_bounds).aligned(align);
        let size=bounds.size().map_err(|_|GpuRasterError::ExtentUnsupported)?;
        target.plan.doc_bounds=bounds;target.plan.size=display_mips::texel_size(size,target.plan.level);target.plan.bounds=PixelRect::full(size);
        let plan=target.plan;
        let window=objects::ObjectWindow {origin:bounds.min.map(|v|v as f64),side:f64::from(display_mips::doc_per_texel(plan.level)),size:plan.size};
        let mut request=self.scene.collection_job(self.r,self.packet,content.owner(),content.clone(),window);
        request.live=true;request.display=true;
        if request.keys.is_empty() {self.release(target.slot);return self.materialize(Value::Color([0.;4]),output);}
        let moving = moving || self.r.moving_layer.is_some() || self.preview;
        let fallback = self.accepted.objects_fall_back();
        let preview = if moving || fallback {self.scene.collection_preview(self.r,&request)?} else {None};
        let canonical=if preview.is_none() && !fallback {
            let (pieces,waits)=self.scene.canonical_cover(self.r,self.packet,content,&request,self.accepted,self.class)?;
            self.unit.waits.extend(waits);pieces
        } else {None};
        if let Some(pieces)=canonical {
            let window=request.bounds();
            self.scene.jobs.push(Job::Clear(target.view.clone(), wgpu::Color::TRANSPARENT));
            for (view,piece) in pieces {
                let shared=piece.intersect(window);
                let texels=|rect:DocRect,origin:[i64;2]|std::array::from_fn::<u32,2,_>(|i|display_mips::doc_to_texel_i64(rect.min[i]-origin[i],plan.level) as u32);
                let [width,height]=display_mips::texel_size(shared.size()?,plan.level);
                let [x,y]=texels(shared,piece.min);
                let [dx,dy]=texels(shared,window.min);
                self.scene.jobs.push(Job::Copy { source: view.texture().clone(), source_origin: [x,y],
                    destination: target.view.texture().clone(), origin: [dx,dy], width, height });
            }
            return self.materialize(Value::Image {view:target.view,slot:target.slot,opacity:1.,plan,preview:None,encode:false},output);
        }
        let preview=match preview {None if !moving && !fallback=>self.scene.collection_preview(self.r,&request)?,preview=>preview};
        let Some((sources,objects))=preview else {self.release(target.slot);return Err(GpuRasterError::NotReady);};
        self.approximate = true;
        let scratch=(crate::object_sampling::CollectionPreview::passes(&objects)>1).then(||self.target()).transpose()?;
        self.scene.jobs.push(Job::Collection(Box::new(crate::object_sampling::CollectionPreview {sources,objects,size:plan.size,output:target.view.clone(),
            scratch:scratch.as_ref().map(|scratch|scratch.view.clone()),encode:self.packet.blend_space==layer_core::BlendSpace::Perceptual})));
        if let Some(scratch)=scratch {self.release(scratch.slot);}
        self.materialize(Value::Image {view:target.view,slot:target.slot,opacity:1.,plan,preview:None,encode:false},output)
    }
    fn source_pixels(&mut self, id: SourceTarget, frame: SourceFrame, extent: [u32; 2], outside: f32) -> Result<Value, GpuRasterError> {
        let encode = self.packet.blend_space == layer_core::BlendSpace::Perceptual
            && matches!(id, SourceTarget::Paint(_));
        let tone = crate::color_tone(self.packet.scene, id);
        let placement=self.accepted.placement(id)?;
        debug_assert_eq!(frame,placement.frame,"accepted source frame differs from its expression");
        if frame!=placement.frame {return Err(GpuRasterError::Invariant("accepted source frame differs from its expression"));}
        let frame=placement.frame;
        let origin = placement.offset;
        if self.r.transforms.as_ref().is_some_and(|t| t.display_source(id)) {
            return Ok(Value::Transform(TransformSource { id, placement: layer_core::Affine::translation(layer_core::offsets::point(origin)), opacity: 1., backdrop: [0.; 4], encode, tone }));
        }
        let moving = self.r.moving_layer == self.packet.scene.source_owner(id);
        let level=self.cache.pages.lock().unwrap().expected().map_or_else(||source_level(self.input.level,frame,moving,0),
            |expected|expected.source_level(id,frame,extent,self.declared,self.input.level,moving));
        let plan=display_mips::Plan::at(frame.extent(extent),level as i32);
        if self.tiled && self.cache.plan.level == 0 && plan.level == 0 {
            let tile = [self.region.in_frame(self.packet.document_extent).min_x() / PAGE_SIZE, self.region.in_frame(self.packet.document_extent).min_y() / PAGE_SIZE];
            let value = self.tile_pixels(id, &placement, tile, encode)?;
            if tone == 0 || matches!(value, Value::Color(_)) { return Ok(value); }
            return self.draw(value, Value::Color([0.; 4]), layer_core::LayerBlend::Normal, 0, tone, None);
        }
        let encode = encode && self.scene.scale_sources.entries[&id].blend_space == layer_core::BlendSpace::Linear;
        let plan_level = plan.level as u32;
        let needed=frame.local(self.region,extent);
        let needed=if frame.aligned() && !moving {needed}else {needed.expand(1<<plan_level,plan.extent)};
        let source=&self.scene.scale_sources.entries[&id];
        let needed=needed.intersect(PixelRect::full(source.valid_extent(plan_level)));
        if needed.is_empty() {return Ok(Value::Color([outside;4]));}
        let (mut inputs,mut unwritten)=(Vec::new(),false);
        for coordinate in pages::coordinates(needed,plan.level) {
            let key=source.key(self.r,id,plan_level,coordinate);
            let region=key.plan().bounds.intersect(needed);
            let image=match &self.cache.gesture {
                Some(contact)=>contact.pages.get(&key).map(|held|{if contact.approximate_pages.contains(&key) {self.approximate=true;}self.cache.pages.lock().unwrap().restamped(&key,held)}),
                None=>self.cache.pages.lock().unwrap().get(&key,region,pages::Accuracy::Display,plan_level,self.class),
            };
            match image {
                Some(image)=>inputs.push((key,image,region)),None if self.accepted.declaring()=>unwritten=true,
                None if self.cache.gesture.is_some()=>return Err(GpuRasterError::NotReady),
                None=>return Err(GpuRasterError::Invariant("a cell reads a source page its declaration does not cover")),
            }
        }
        let side=1<<plan_level;
        let whole_texels=|bounds|display_mips::Plan::window(plan.extent,plan.level,paint_transform::aligned(bounds,side,plan.extent));
        let (view,plan,slot)=if inputs.len()==1 && !unwritten {
            let (_,image,_)=inputs.pop().unwrap();
            self.unit.reads.push(image.clone());
            (image.view.clone(),whole_texels(image.plan.bounds),Some(Slot::Root))
        } else {
            let plan=whole_texels(needed);
            let slot=self.cache.allocate(self.r,plan)?;
            let view=self.cache.output[slot.index].view.clone();
            for (_,input,region) in inputs {
                let [sx,sy,width,height]=paint_transform::texel_rect(region.window_local(input.plan.bounds),side);
                let [x,y,_,_]=paint_transform::texel_rect(region.window_local(plan.bounds),side);
                self.scene.jobs.push(Job::Copy {source:input.texture.clone(),source_origin:[sx,sy],destination:view.texture().clone(),origin:[x,y],width,height});
                self.unit.reads.push(input);
            }
            (view,plan,Some(Slot::Cache(slot)))
        };
        if frame.aligned() && !moving && plan.level == self.cache.plan.level
            && (outside == 0. || self.region.intersect(frame.document(plan.bounds)) == self.region) {
            return Ok(Value::Image {view,slot,opacity:1.,plan:frame.placed(plan),preview:None,encode});
        }
        let source_side = display_mips::doc_per_texel(plan.level);
        let from_texels = layer_core::Projective::from_affine(layer_core::Affine([source_side,0.,0.,source_side,
            plan.bounds.min_x() as f32,plan.bounds.min_y() as f32]));
        let side = display_mips::doc_per_texel(self.cache.plan.level);
        let mut transform = layer_core::ImageTransform::default();
        transform.placement = transform.placement.post(layer_core::Projective([1./side,0.,0.,0.,1./side,0.,0.,0.,1.]))
            .ok_or(GpuRasterError::InvalidTransform("Invalid source placement"))?;
        transform.source_from_owner = Some(from_texels.inverse().ok_or(GpuRasterError::InvalidTransform("Invalid source plan"))?);
        Ok(Value::Placed(Placed { view,slot,transform, shift: frame.shift, plan, outside, opacity: 1., backdrop: [0.; 4], encode }))
    }
    fn tile_pixels(&mut self, id: SourceTarget, placement: &scene::placement::Placement, tile: [u32; 2], encode: bool) -> Result<Value, GpuRasterError> {
        let slot = if let SourceTarget::Paint(_) = id {
            let handle = self.packet.scene.source_owner(id).unwrap();
            if placement.offset == [0; 2] && self.r.watercolor_style(id).is_none() {
                let inputs = self.scene.color_inputs(self.r,self.packet.scene,id,tile,self.accepted)?;
                if self.r.stamp_overlay_touches(id, tile) {
                    let page = self.scene.reserve(self.r)?;
                    let page = self.scene.own(page);
                    if self.scene.resolve_stamp_into(self.r, id, tile, inputs[0].as_ref().map(|b| &b.view), page.index, 0)? {
                        let view = self.scene.pool[page.index].view.clone();
                        let preview = inputs[1].as_ref().map(|preview| preview.view.clone());
                        return Ok(Value::Image { view, slot: Some(Slot::Scene(page)), opacity: 1., plan: self.working_plan(), preview, encode });
                    }
                }
                let (base, preview) = match inputs {
                    [Some(base), preview] => (base, preview.map(|preview| preview.view)),
                    [None, Some(preview)] => (preview, None),
                    [None, None] => return Ok(Value::Color([0.; 4])),
                };
                return Ok(Value::Image { view: base.view, slot: base.lease.map(Slot::Decoded), opacity: 1., plan: self.working_plan(), preview, encode });
            }
            if self.r.watercolor_style(id).is_none() {
                let (color, flow) = self.scene.placed_color(self.r, self.packet.scene, id, placement, tile, self.accepted)?;
                let color = self.scene.own(color);
                let flow = flow.map(|flow| self.scene.own(flow));
                let view = self.scene.pool[color.index].view.clone();
                let preview = flow.as_ref().map(|flow| self.scene.pool[flow.index].view.clone());
                let slot = match flow {Some(flow) => Slot::Scenes([color, flow]),None => Slot::Scene(color)};
                return Ok(Value::Image { view, slot: Some(slot), opacity: 1., plan: self.working_plan(), preview, encode });
            }
            self.scene.paint_tile(self.r, self.packet, handle, placement, tile, self.accepted)?
        } else {
            let handle = self.packet.scene.source_owner(id).unwrap();
            let (mask, source) = self.packet.scene.mask(handle).unwrap();
            self.scene.mask_at(self.r, mask, source, placement.offset, tile, self.accepted)?
        };
        let slot = self.scene.own(slot);
        Ok(Target { view: self.scene.pool[slot.index].view.clone(), slot: Some(Slot::Scene(slot)), plan: self.working_plan() }.value().with_encoding(encode))
    }
    fn transform(&mut self, source: TransformSource, output: Option<Target>) -> Result<Value, GpuRasterError> {
        let Target { view, slot, plan } = match output { Some(target) => target, None => self.target()? };
        let side = display_mips::doc_align(self.cache.plan.level);
        let region = self.region;
        let display = pixel_transform::DisplayLevel { side, extent: self.cache.plan.extent, opacity: source.opacity, backdrop: source.backdrop, encode: source.encode, tone: source.tone };
        if self.accepted.declaring() { return Ok(Value::Image { view, slot, opacity: 1., plan, preview: None, encode: false }); }
        let fine_budget=self.cache.fine_output_budget(self.r,self.scene,self.retained);
        let mut transforms = self.r.transforms.take().unwrap();
        let result = transforms.prepare_region(self.r, self.encoder, source.id, source.placement, &view, display, plan, region,fine_budget);
        self.r.transforms = Some(transforms);
        self.scene.jobs.push(Job::Transform(Box::new(result?)));
        Ok(Value::Image { view, slot, opacity: 1., plan, preview: None, encode: false })
    }
    fn resample(&mut self, value: Value, output: Option<Target>) -> Result<Value, GpuRasterError> {
        if let Value::Transform(source) = value { return self.transform(source, output); }
        let Value::Placed(placed) = value else { return Ok(value); };
        let Target { view, slot, plan } = match output { Some(target) => target, None => self.target()? };
        let texels = self.texels(plan);
        let values = placed.record(plan, texels)?;
        if texels[2] != 0 && texels[3] != 0 { self.scene.jobs.push(Job::Resample {
            values, views: [placed.view, view.clone()], size: [texels[2], texels[3]],
        }); }
        Ok(Value::Image { view, slot, opacity: 1., plan, preview: None, encode: false })
    }
    fn materialize(&mut self, value: Value, output: Option<Target>) -> Result<Value, GpuRasterError> {
        if matches!(value,Value::Transform(_) | Value::Placed(_)) { return self.resample(value,output); }
        if !value.needs_encode() && value.preview().is_none() && value.opacity() == 1. && output.as_ref().map_or_else(|| value.slot().is_some(), |target| value.view() == Some(&target.view)) { return Ok(value); }
        let (front, back) = if matches!(value, Value::Color(_)) { (Value::Color([0.; 4]), value) } else { (value, Value::Color([0.; 4])) };
        self.draw(front, back, layer_core::LayerBlend::Normal, 0, 0, output)
    }
    fn draw(&mut self, front: Value, back: Value, blend: layer_core::LayerBlend, flags: u32, tone: u32, output: Option<Target>) -> Result<Value, GpuRasterError> {
        let (front, back) = match (front, back) {
            (Value::Transform(mut source), Value::Color(color)) if blend == layer_core::LayerBlend::Normal && flags == 0 => {
                let alpha = source.backdrop[3];
                source.backdrop = std::array::from_fn(|i| source.backdrop[i] + color[i] * (1. - alpha));
                return if output.is_some() { self.transform(source, output) } else { Ok(Value::Transform(source)) };
            }
            (Value::Placed(mut placed), Value::Color(color))
                if blend == layer_core::LayerBlend::Normal && flags == 0 => {
                let alpha = placed.backdrop[3];
                placed.backdrop = std::array::from_fn(|i| placed.backdrop[i] + color[i] * (1. - alpha));
                return if output.is_some() { self.resample(Value::Placed(placed), output) } else { Ok(Value::Placed(placed)) };
            }
            pair => pair,
        };
        let front = self.resample(front, None)?;
        let front = if matches!(front, Value::Color(c) if c != [0.; 4]) { self.materialize(front, None)? } else { front };
        let back = self.resample(back, None)?;
        let Target { view, slot, plan } = match output { Some(target) => target, None => self.target()? };
        let [x, y, width, height] = self.texels(plan);
        let mut values = [0; 24];
        values[..8].copy_from_slice(&[
            x, y, width, height, 0, 0,
            display_mips::doc_align(self.cache.plan.level), if back.view().is_some() { 2 } else { 0 } | flags,
        ]);
        values[8..12].copy_from_slice(&back.color().map(f32::to_bits));
        values[12] = if front.view().is_some() { front.opacity() } else { 0. }.to_bits();
        values[13] = (blend_code(blend, &self.r.device, self.packet.blend_space) as f32).to_bits();
        values[14] = back.opacity().to_bits();
        values[20] = tone;
        values[7] |= if front.preview().is_some() { 256 } else { 0 } | if back.preview().is_some() { 512 } else { 0 };
        values[7] |= if front.needs_encode() { 1024 } else { 0 } | if back.needs_encode() { 2048 } else { 0 }
            | if self.packet.blend_space == layer_core::BlendSpace::Perceptual { 8192 } else { 0 };
        for (offset, input) in [(16, &front), (18, &back)] {
            let Value::Image { plan: source, .. } = input else { continue; };
            let target = plan;
            values[offset] = display_mips::doc_to_texel_i64(target.doc_bounds.min[0] - source.doc_bounds.min[0], target.level) as i32 as u32;
            values[offset + 1] = display_mips::doc_to_texel_i64(target.doc_bounds.min[1] - source.doc_bounds.min[1], target.level) as i32 as u32;
        }
        let sources = [front.view(), back.view(), front.preview(), back.preview()].map(|source| source.unwrap_or(&self.r.empty_view).clone());
        let leases = [front.slot(), back.slot()].into_iter().filter_map(|slot| match slot {
            Some(Slot::Decoded(lease)) => Some(lease), _ => None,
        }).collect();
        if width != 0 && height != 0 { self.scene.jobs.push(Job::Compose { values, output: view.clone(), sources, _leases: leases, format:view.texture().format() }); }
        for slot in [front.slot(), back.slot()] { self.release(slot); }
        Ok(Value::Image { view, slot, opacity: 1., plan, preview: None, encode: false })
    }
}

impl WgpuRasterizer {
    pub(crate) fn current_whole_floor_page(
        &self,
        min_size: [u32; 2],
    ) -> Option<PresentedPage<'_>> {
        let floor = self
            .floor
            .as_ref()
            .filter(|floor| Some(floor.document()) == self.presentation.document)?;
        let authored = self.scale_display.as_ref()?.current_authored_stamp()?;
        floor.current_whole_page(self.document_extent, authored, min_size)
    }

    pub(crate) fn fallback_whole_floor_page(&self) -> Option<PresentedPage<'_>> {
        let floor = self
            .floor
            .as_ref()
            .filter(|floor| Some(floor.document()) == self.presentation.document)?;
        floor.whole_page(self.document_extent)
    }

    pub(crate) async fn render_whole_document_capture(
        &mut self,
        view: layer_render::ViewState,
    ) -> Result<Option<Cache>, GpuRasterError> {
        let Some(frame) = self.artwork_frame.clone() else {
            return Ok(None);
        };
        let extent = self.document_extent;
        if extent.contains(&0) {
            return Ok(None);
        }
        let level = display_mips::view_level(view.document_to_surface, display_mips::MAX_LEVEL)
            .unwrap_or(0) as i32;
        let plan = display_mips::Plan::at(extent, level);
        let packet = frame.display_only(extent, view);
        self.compilation
            .prepare_all(self.scene_scale_recipes(packet.scene))
            .await
            .map_err(GpuRasterError::Effect)?;
        if self.scene.is_none() {
            self.scene = Some(Scene::new(self)?);
        }
        let mut cache = Cache::new(
            self,
            Request {
                plan,
                evaluation: Evaluation::Display,
            },
            packet.scene.order().len(),
        );
        {
            let mut scene = self.scene.take().unwrap();
            let prepared = (|| {
                scene.prepare_scale_sources(self, packet, &[]);
                if scene.scale_pages.lock().unwrap().expected().is_none() {
                    scene.prepare_signatures(self, packet)?;
                }
                cache.prepare_graph(self, packet, &scene)
            })();
            self.scene = Some(scene);
            prepared?;
        }

        let mut waited_gpu = false;
        for _ in 0..64 {
            let mut encoder = submission::CommandEncoder::new(
                &self.device,
                &wgpu::CommandEncoderDescriptor {
                    label: Some("whole document capture"),
                },
            );
            self.drain_image_decodes(&mut encoder)?;
            let mut scene = self.scene.take().unwrap();
            let scene_write = scene.begin_write(self, &mut encoder)?;
            let mut commands = scene
                .scale_commands
                .take()
                .unwrap_or_else(|| RegionRecords::charged(self, &scene.tiers.gpu));
            commands.begin();
            scene.object_live = true;
            scene.object_display = true;
            scene.placement_display = true;
            let result = (|| {
                cache.prepare_graph(self, packet, &scene)?;
                let mut budget = Scene::begin_paced(false, u64::MAX);
                cache.render_graph(
                    &mut scene,
                    self,
                    packet,
                    &mut Encoding {
                        encoder: &mut encoder,
                        commands: &mut commands,
                        retained: 0,
                        budget: &mut budget,
                    },
                    Destination::Navigator,
                )
            })();
            let advanced = if result.is_ok()
                || matches!(&result, Err(error) if error.is_preparation_pending())
            {
                let mut objects = std::mem::replace(
                    &mut scene.object_results,
                    object_cache::ObjectCache::new(&scene.tiers, Default::default(), false),
                );
                let out = objects.advance_with_memory(
                    self,
                    &mut scene,
                    &mut encoder,
                    |_| crate::frame_pace::IDLE_TAPS,
                );
                scene.object_results = objects;
                out
            } else {
                Ok(0)
            };
            scene.object_live = false;
            scene.object_display = false;
            scene.scale_commands = Some(commands);
            if matches!(&result, Err(error) if error.is_preparation_pending()) {
                scene.clear_unencoded_jobs();
            }
            scene.object_results.flush_retired(&encoder);
            let pending_pipelines = std::mem::take(&mut scene.pending_pipelines);
            let effects = scene.effects.needs();
            let objects_pending = scene.object_results.pending();
            self.scene = Some(scene);
            let render_ok = match result {
                Ok(_) => true,
                Err(
                    GpuRasterError::NotReady
                    | GpuRasterError::Waiting(_)
                    | GpuRasterError::NotPublished
                    | GpuRasterError::SourceWorkingSetExceeded,
                ) => false,
                Err(error) => return Err(error),
            };
            let _ = advanced?;
            scene_write.track(&encoder);
            self.uploads.finish(&encoder);
            let had_work = encoder.has_work();
            if had_work {
                encoder.submit(&self.queue);
            }
            if render_ok && cache.pixels.committed_root().is_some_and(|root| root.complete()) {
                return Ok(Some(cache));
            }
            let materialization = self
                .transforms
                .as_ref()
                .map(|t| t.materialization_needs())
                .unwrap_or_default();
            let compiled = !materialization.ready()
                || !pending_pipelines.ready()
                || !effects.ready()
                || objects_pending;
            materialization
                .prepare(&self.compilation)
                .await
                .map_err(GpuRasterError::Effect)?;
            pending_pipelines
                .prepare(&self.compilation)
                .await
                .map_err(GpuRasterError::Effect)?;
            effects
                .prepare(&self.compilation)
                .await
                .map_err(GpuRasterError::Effect)?;
            if objects_pending {
                let sampler = self.scene_pipelines.objects.clone();
                self.compilation
                    .prepare_all(
                        sampler
                            .pipelines()
                            .into_iter()
                            .chain([&self.scene_pipelines.constant.2]),
                    )
                    .await
                    .map_err(GpuRasterError::Effect)?;
            }
            let waited_decode = if self.image_decode_waiting() {
                self.await_image_decode().await?;
                true
            } else {
                false
            };
            if had_work || compiled || waited_decode {
                waited_gpu = false;
                continue;
            }
            if waited_gpu {
                break;
            }
            crate::local_tone::wait_async(&self.device, &self.queue)
                .await
                .map_err(GpuRasterError::Color)?;
            #[cfg(not(target_arch = "wasm32"))]
            self.device
                .retirement_handle()
                .flush()
                .map_err(GpuRasterError::WaitFailed)?;
            waited_gpu = true;
        }
        Ok(cache
            .pixels
            .committed_root()
            .is_some_and(|root| root.complete())
            .then_some(cache))
    }
}

#[cfg(test)]
mod signed_region_tests;

#[cfg(test)]
pub(crate) use pages::query_tests::{assert_regional_object_overview,regional_object_overview_footprint};

#[cfg(test)]
pub(crate) use pages::query_tests::assert_display_grant_decrease_reconciles_retention;

