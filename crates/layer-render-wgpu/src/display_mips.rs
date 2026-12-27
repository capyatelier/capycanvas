//! Derived display pixels. A reusable 256-pixel mip chain reduces completed
//! working tiles into a bounded coarse image; no editing consumer reads it.
use super::*;
use std::collections::BTreeMap;
use wgpu::util::DeviceExt;
mod window;
pub(crate) use window::{Window, WindowPipelines};

pub(super) const MAX_LEVEL: u32 = PAGE_SIZE.ilog2();
pub(super) const MAX_FINE_LEVEL: i32 = 7;
const MIP_COUNT: u32 = MAX_LEVEL + 1;
pub(super) const MAX_SIDE: u32 = 512;
pub(super) const MAX_VIEW_LEVEL: i32 = 4;
pub(super) const MAX_OVERVIEW_SIDE: u32 = 4096;
pub(super) const MAX_OVERVIEW_TEXELS: u64 = 1 << 22;
pub(super) const OVERVIEW_SHARE_OF_DISPLAY: u64 = 4;

pub(crate) fn doc_per_texel(level: i32) -> f32 { 2f32.powi(level) }
pub(crate) fn texels_per_doc(level: i32) -> f64 { 2f64.powi(-level) }
pub(crate) fn doc_align(level: i32) -> u32 { if level >= 0 { 1u32 << level } else { 1 } }
pub(crate) fn cell_span(level: i32) -> u32 { if level >= 0 { PAGE_SIZE << level } else { PAGE_SIZE >> (-level) } }
pub(crate) fn doc_to_texel_floor(value: u32, level: i32) -> u32 { if level >= 0 { value >> level } else { value << (-level) } }
pub(crate) fn doc_to_texel_ceil(value: u32, level: i32) -> u32 { if level >= 0 { value.div_ceil(1u32 << level) } else { value << (-level) } }
pub(crate) fn doc_to_texel_i64(value: i64, level: i32) -> i64 { if level >= 0 { value.div_euclid(1i64 << level) } else { value << (-level) } }
pub(crate) fn texel_size(size: [u32; 2], level: i32) -> [u32; 2] { size.map(|v| doc_to_texel_ceil(v, level)) }
pub(crate) fn texel_rect(local: PixelRect, level: i32) -> [u32; 4] {
    if local.is_empty() { return [0; 4]; }
    let x0 = doc_to_texel_floor(local.min_x(), level);
    let y0 = doc_to_texel_floor(local.min_y(), level);
    let x1 = doc_to_texel_ceil(local.max_x(), level);
    let y1 = doc_to_texel_ceil(local.max_y(), level);
    [x0, y0, x1 - x0, y1 - y0]
}
pub(crate) fn texel_to_doc(rect: PixelRect, origin: [u32; 2], level: i32, clip: PixelRect) -> PixelRect {
    if rect.is_empty() { return PixelRect::EMPTY; }
    let lo = |v: u32, o: u32| if level >= 0 { o + (v << level) } else { o + (v >> (-level)) };
    let hi = |v: u32, o: u32| if level >= 0 { o + (v << level) } else { o + v.div_ceil(1u32 << (-level)) };
    PixelRect::new(lo(rect.min_x(), origin[0]), lo(rect.min_y(), origin[1]), hi(rect.max_x(), origin[0]), hi(rect.max_y(), origin[1])).intersect(clip)
}

pub(crate) fn pixel_edge(magnification: f32) -> f32 {
    let t = ((magnification - 4.) / 4.).clamp(0., 1.);
    1. + (magnification - 1.) * t * t * (3. - 2. * t)
}

pub(super) fn view_scale(transform: [f32; 6]) -> Option<f64> {
    let [a, b, c, d, tx, ty] = transform.map(f64::from);
    if ![a, b, c, d, tx, ty].into_iter().all(f64::is_finite)
        || (a * d - b * c).abs() < 1e-12 { return None; }
    Some(((a + d).hypot(b - c) + (a - d).hypot(b + c)) * 0.5)
}

/// Choose a texel footprint no wider than a surface pixel in any direction.
/// The singular value also handles rotated, reflected and nonuniform views.
pub(super) fn view_level(transform: [f32; 6], max: u32) -> Option<u32> {
    view_level_signed(transform, 0, max as i32).map(|level| level as u32)
}

pub(super) fn view_level_signed(transform: [f32; 6], min: i32, max: i32) -> Option<i32> {
    let scale = view_scale(transform)?;
    let unit = 1. + 4. * f64::from(f32::EPSILON);
    Some((min..=max).rev().find(|&level| scale * f64::from(doc_per_texel(level)) <= unit).unwrap_or(min))
}

pub(super) fn view_bounds(view: layer_render::ViewState, extent: [u32; 2], padding: u32) -> Result<PixelRect, GpuRasterError> {
    let [a, b, c, d, tx, ty] = view.document_to_surface.map(f64::from);
    let determinant = a * d - b * c;
    if ![a, b, c, d, tx, ty].into_iter().all(f64::is_finite)
        || determinant.abs() < 1e-12 || view.width_px == 0 || view.height_px == 0 {
        return Err(GpuRasterError::InvalidExtent);
    }
    let mut low = [f64::INFINITY; 2];
    let mut high = [f64::NEG_INFINITY; 2];
    for [x, y] in [[0., 0.], [f64::from(view.width_px), 0.],
        [0., f64::from(view.height_px)], [f64::from(view.width_px), f64::from(view.height_px)]] {
        let p = [(d * (x - tx) - c * (y - ty)) / determinant,
            (-b * (x - tx) + a * (y - ty)) / determinant];
        for i in 0..2 { low[i] = low[i].min(p[i]); high[i] = high[i].max(p[i]); }
    }
    if (0..2).any(|i| high[i] <= 0. || low[i] >= f64::from(extent[i])) { return Ok(PixelRect::EMPTY); }
    let low = [0, 1].map(|i| (low[i] - f64::from(padding)).clamp(0., f64::from(extent[i])).floor() as u32);
    let high = [0, 1].map(|i| (high[i] + f64::from(padding)).clamp(0., f64::from(extent[i])).ceil() as u32);
    Ok(PixelRect::new(low[0], low[1], high[0], high[1]))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Plan {
    pub extent: [u32; 2],
    pub bounds: PixelRect,
    pub doc_bounds: DocRect,
    pub support: DocRect,
    pub size: [u32; 2],
    pub level: i32,
}
impl Plan {
    pub fn new(extent: [u32; 2]) -> Result<Self, GpuRasterError> {
        if extent.contains(&0) {
            return Err(GpuRasterError::InvalidExtent);
        }
        let level = (0..MIP_COUNT)
            .find(|level| {
                extent
                    .into_iter()
                    .all(|v| v.div_ceil(1 << level) <= MAX_SIDE)
            })
            .ok_or(GpuRasterError::ExtentUnsupported)?;
        Ok(Self::at(extent, level as i32))
    }
    pub fn at(extent: [u32; 2], level: i32) -> Self {
        Self::window(extent, level, PixelRect::full(extent))
    }
    pub fn window(extent: [u32; 2], level: i32, bounds: PixelRect) -> Self {
        let size = texel_size([bounds.width(), bounds.height()], level);
        Self { extent, bounds, doc_bounds: bounds.into(), support: PixelRect::full(extent).into(), size, level }
    }
    pub fn pixel_bytes_through(self, last: u32) -> u64 {
        let level = self.level as u32;
        let scratch = (0..=level)
            .map(|level| u64::from(PAGE_SIZE >> level).pow(2) * 16)
            .sum::<u64>();
        let size = self.pyramid_size(last);
        scratch + (0..=last - level).map(|level| size.map(|n| u64::from((n >> level).max(1))).into_iter().product::<u64>() * 16).sum::<u64>()
    }
    fn pyramid_size(self, last: u32) -> [u32; 2] {
        let alignment = 1 << (last - self.level as u32);
        self.size.map(|n| (n.div_ceil(alignment) * alignment).min(n.next_power_of_two()))
    }
}

#[derive(Clone)]
pub(super) struct Pipelines {
    layout: crate::bindings::Layout,
    fused_layout: crate::bindings::Layout,
    pub reduce: Deferred<wgpu::ComputePipeline>,
    pub fused_reduce: Deferred<wgpu::ComputePipeline>,
}
impl Pipelines {
    pub fn new(device: &PipelineDevice) -> Self {
        let layout = crate::bindings::layout(device, "display mip reduction", &[
            crate::bindings::texture(0, wgpu::ShaderStages::COMPUTE, false),
            crate::bindings::buffer(
                1,
                wgpu::ShaderStages::COMPUTE,
                wgpu::BufferBindingType::Uniform,
                true,
                std::num::NonZeroU64::new(16),
            ),
            crate::bindings::storage_texture(
                2,
                wgpu::ShaderStages::COMPUTE,
                wgpu::TextureFormat::Rgba32Float,
                wgpu::StorageTextureAccess::WriteOnly,
            ),
        ]);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("display mip reduction"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = Deferred::wgsl(device, "display mip reduction", include_str!("display_mips.wgsl"));
        let fused_layout = crate::bindings::layout(device, "four display mip levels", &[
            crate::bindings::texture(0, wgpu::ShaderStages::COMPUTE, false),
            native_tiles::buffer_entry(1, wgpu::BufferBindingType::Uniform, true, 16),
            mip_output_entry(2), mip_output_entry(3), mip_output_entry(4), mip_output_entry(5),
        ]);
        let fused_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("four display mip levels"), bind_group_layouts: &[Some(&fused_layout)], immediate_size: 0,
        });
        let fused_shader = Deferred::wgsl(device, "four display mip levels", include_str!("display_mips_fused.wgsl"));
        let fused_reduce = Deferred::compute(device, "four display mip levels", &fused_pipeline_layout, &fused_shader, "reduce_four");
        let reduce = Deferred::compute(device, "display mip reduction", &pipeline_layout, &shader, "reduce");
        Self {
            layout,
            fused_layout,
            reduce,
            fused_reduce,
        }
    }
}

fn mip_output_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    crate::bindings::storage_texture(
        binding,
        wgpu::ShaderStages::COMPUTE,
        wgpu::TextureFormat::Rgba32Float,
        wgpu::StorageTextureAccess::WriteOnly,
    )
}

struct Record {
    uniform: wgpu::Buffer,
    binding: wgpu::BindGroup,
}

/// Update an already admitted complete pyramid in place. Immutable coordinates
/// avoid per-frame uniform allocations and remain valid across submissions.
/// Each dispatch writes one tile region; each level reads the completed finer
/// level. The same reduction kernel also serves the bounded scratch path.
pub(super) struct CompleteUpdates {
    bindings: Vec<wgpu::BindGroup>,
    fused_bindings: Vec<wgpu::BindGroup>,
    pipeline: Deferred<wgpu::ComputePipeline>,
    fused_pipeline: Deferred<wgpu::ComputePipeline>,
    columns: u32,
    slots: u32,
    stride: u32,
    first: u32,
    pending: Vec<[u32; 2]>,
}
impl CompleteUpdates {
    pub(super) const BATCH: usize = 128;
    pub(crate) fn from_level(device: &PipelineDevice, pipelines: &Pipelines, plan: Plan, first: u32,
        views: &[&wgpu::TextureView]) -> Self {
        let plan_level = plan.level as u32;
        assert_eq!(views.len(), (plan_level - first) as usize + 1);
        let stride = device.limits().min_uniform_buffer_offset_alignment.max(16);
        let columns = plan.extent[0].div_ceil(PAGE_SIZE);
        let count = plan_level - first;
        let fused = count / 4;
        let slots = count - 3 * fused;
        let mut bytes = vec![0; (u64::from(columns) * u64::from(plan.extent[1].div_ceil(PAGE_SIZE)) * u64::from(slots) * u64::from(stride)) as usize];
        for y in 0..plan.extent[1].div_ceil(PAGE_SIZE) {
            for x in 0..columns {
                for index in (0..count).filter(|index| index % 4 == 0 || *index >= 4 * fused) {
                    let level = first + 1 + index;
                    let offset = ((y * columns + x) * slots + record_slot(index, fused)) * stride;
                    for (i, value) in [plan.extent[0], plan.extent[1], 1 << (level - 1), x | (y << 16)]
                        .into_iter().enumerate() {
                        bytes[offset as usize + i * 4..offset as usize + i * 4 + 4]
                            .copy_from_slice(&value.to_le_bytes());
                    }
                }
            }
        }
        let records = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("retained display tile coordinates"), contents: &bytes,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bindings = views.windows(2).map(|pair| crate::bindings::group(device, "retained display reduction", &pipelines.layout, [
            wgpu::BindingResource::TextureView(pair[0]),
            wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &records, offset: 0, size: NonZeroU64::new(16), }),
            wgpu::BindingResource::TextureView(pair[1]),
        ])).collect();
        let fused_bindings = (0..count as usize / 4).map(|chunk| {
            let first = chunk * 4;
            let mut entries = vec![
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(views[first]) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &records, offset: 0, size: NonZeroU64::new(16),
                }) },
            ];
            entries.extend((0..4).map(|i| wgpu::BindGroupEntry {
                binding: i as u32 + 2, resource: wgpu::BindingResource::TextureView(views[first + i + 1]),
            }));
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("four retained display mip levels"), layout: &pipelines.fused_layout, entries: &entries,
            })
        }).collect();
        Self { bindings, fused_bindings, pipeline: pipelines.reduce.clone(),
            fused_pipeline: pipelines.fused_reduce.clone(), columns, slots, stride,
            first, pending: Vec::with_capacity(Self::BATCH) }
    }

    pub fn tile(&mut self, encoder: &mut crate::submission::CommandEncoder, coordinate: [u32; 2]) {
        self.pending.push(coordinate);
        if self.pending.len() == Self::BATCH { self.flush(encoder); }
    }

    pub fn flush(&mut self, encoder: &mut crate::submission::CommandEncoder) {
        Self::flush_all(std::slice::from_mut(self), encoder);
    }

    pub fn flush_all(updates: &mut [Self], encoder: &mut crate::submission::CommandEncoder) {
        if updates.iter().all(|u| u.pending.is_empty()) { return; }
        let _trace = crate::performance_trace::Span::new(c"capy.mip_encode");
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("reduce retained display tiles"), timestamp_writes: None,
        });
        for update in updates { update.encode(&mut pass); }
    }

    fn encode(&mut self, pass: &mut wgpu::ComputePass<'_>) {
        self.pending.sort_unstable_by_key(|&[x, y]| (y, x));
        self.pending.dedup();
        let mut level = 0;
        while level < self.bindings.len() {
            let fused = level % 4 == 0 && level / 4 < self.fused_bindings.len();
            let binding = if fused { &self.fused_bindings[level / 4] } else { &self.bindings[level] };
            pass.set_pipeline(if fused { &self.fused_pipeline } else { &self.pipeline });
            let side = PAGE_SIZE >> (self.first as usize + level + 1);
            let mut first = 0;
            while first < self.pending.len() {
                let [x, y] = self.pending[first];
                let mut end = first + 1;
                while end < self.pending.len()
                    && self.pending[end] == [x + (end - first) as u32, y] {
                    end += 1;
                }
                let offset = ((y * self.columns + x) * self.slots + record_slot(level as u32, self.fused_bindings.len() as u32)) * self.stride;
                pass.set_bind_group(0, binding, &[offset]);
                pass.dispatch_workgroups(side.div_ceil(8), side.div_ceil(8), (end - first) as u32);
                first = end;
            }
            level += if fused { 4 } else { 1 };
        }
        self.pending.clear();
    }
}

fn record_slot(index: u32, fused: u32) -> u32 { index - 3 * (index / 4).min(fused) }

pub(super) struct Image {
    pub plan: Plan,
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    scratch: wgpu::Texture,
    views: Vec<wgpu::TextureView>,
    reduced: Vec<wgpu::TextureView>,
    // An image has only four combinations of full/partial tile dimensions.
    // Immutable records preserve command order when the scratch tile is reused.
    records: BTreeMap<[u32; 2], Vec<Record>>,
}
impl Image {

    /// Allocate a sampled pyramid; generate_mips derives its coarser levels.
    pub fn with_mips(r: &WgpuRasterizer, plan: Plan, last: u32) -> Self { Self::with_device(&r.device, plan, last) }
    pub(crate) fn with_device(device: &PipelineDevice, plan: Plan, last: u32) -> Self {
        let plan_level = plan.level as u32;
        assert!(plan.level >= 0 && last >= plan_level && last < MIP_COUNT);
        let last = last.min(plan_level + plan.size.into_iter().max().unwrap().next_power_of_two().ilog2());
        let size = plan.pyramid_size(last);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("derived image pyramid"), size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
            mip_level_count: last - plan_level + 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let single = |level| texture.create_view(&wgpu::TextureViewDescriptor {
            base_mip_level: level, mip_level_count: Some(1), ..Default::default()
        });
        let view = single(0);
        let scratch = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("reusable display mip tile"),
            size: wgpu::Extent3d {
                width: PAGE_SIZE,
                height: PAGE_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: plan_level + 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let views = (0..=plan_level)
            .map(|level| {
                scratch.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("single display mip"),
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let reduced = (1..=last - plan_level).map(single).collect();
        Self {
            plan,
            texture,
            view,
            scratch,
            views,
            reduced,
            records: BTreeMap::new(),
        }
    }
    pub fn storage_bytes(&self) -> u64 {
        texture_bytes(&self.texture) + texture_bytes(&self.scratch)
            + self
                .records
                .values()
                .flatten()
                .map(|r| r.uniform.size())
                .sum::<u64>()
    }
    pub fn cpu_bytes(&self) -> u64 {
        (self.views.capacity() + self.reduced.capacity()) as u64 * std::mem::size_of::<wgpu::TextureView>() as u64
            + self.records.values().map(|records| records.capacity() as u64 * std::mem::size_of::<Record>() as u64).sum::<u64>()
            + self.records.len() as u64 * std::mem::size_of::<([u32; 2], Vec<Record>)>() as u64
    }
    pub fn last_level(&self) -> u32 { self.plan.level as u32 + self.texture.mip_level_count() - 1 }
    pub fn origin(&self) -> [u32; 2] { [doc_to_texel_floor(self.plan.bounds.min_x(), self.plan.level), doc_to_texel_floor(self.plan.bounds.min_y(), self.plan.level)] }
    pub fn sampling_view(&self) -> wgpu::TextureView { self.texture.create_view(&Default::default()) }
    pub fn generate_mips(&self, device: &PipelineDevice, pipelines: &Pipelines, encoder: &mut crate::submission::CommandEncoder) {
        if self.reduced.is_empty() { return; }
        let views: Vec<_> = std::iter::once(&self.view).chain(&self.reduced).collect();
        let plan = Plan::at([self.plan.bounds.width(), self.plan.bounds.height()], self.last_level() as i32);
        let mut updates = CompleteUpdates::from_level(device, pipelines, plan, self.plan.level as u32, &views);
        for coordinate in page_coordinates(PixelRect::full(plan.extent)) { updates.tile(encoder, coordinate); }
        updates.flush(encoder);
    }


    fn tile_extent(&self, coordinate: [u32; 2]) -> Result<[u32; 2], GpuRasterError> {
        let tile = page_rect(coordinate).intersect(self.plan.bounds);
        if tile.is_empty() {
            return Err(GpuRasterError::InvalidExtent);
        }
        Ok([tile.width(), tile.height()])
    }
    pub fn clear_scratch(&self, encoder: &mut crate::submission::CommandEncoder) {
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("clear display mip tile"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.views[0], resolve_target: None, depth_slice: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
            })],
            ..Default::default()
        });
    }
    /// Copy `region` of `source` into the tile that `reduce_scratch` reduces,
    /// with its corner at `destination`.
    pub fn copy_to_scratch(
        &self,
        encoder: &mut crate::submission::CommandEncoder,
        source: impl Into<crate::source_access::TileTexture>,
        region: PixelRect,
        destination: [u32; 2],
    ) -> Result<(), GpuRasterError> {
        let source = &source.into();
        if source.format() != wgpu::TextureFormat::Rgba32Float
            || region.max_x() > source.width() || region.max_y() > source.height()
            || destination[0] + region.width() > PAGE_SIZE || destination[1] + region.height() > PAGE_SIZE
        {
            return Err(GpuRasterError::InvalidExtent);
        }
        encoder.copy_texture_to_texture(
            source.copy_at([region.min_x(), region.min_y()]),
            wgpu::TexelCopyTextureInfo {
                origin: wgpu::Origin3d { x: destination[0], y: destination[1], z: 0 },
                ..self.scratch.as_image_copy()
            },
            wgpu::Extent3d { width: region.width(), height: region.height(), depth_or_array_layers: 1 },
        );
        Ok(())
    }
    /// Reduce the scratch tile into tile `coordinate` of the image.
    pub fn reduce_scratch(
        &mut self,
        device: &PipelineDevice,
        pipelines: &Pipelines,
        encoder: &mut crate::submission::CommandEncoder,
        coordinate: [u32; 2],
    ) -> Result<(), GpuRasterError> {
        let valid = self.tile_extent(coordinate)?;
        let origin = [coordinate[0] * PAGE_SIZE - self.plan.bounds.min_x(), coordinate[1] * PAGE_SIZE - self.plan.bounds.min_y()];
        let plan_level = self.plan.level as u32;
        Self::reduce_to_level(device, pipelines, encoder, &self.views, &mut self.records, valid, plan_level);
        let scale = 1 << plan_level;
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                mip_level: plan_level,
                ..self.scratch.as_image_copy()
            },
            wgpu::TexelCopyTextureInfo {
                origin: wgpu::Origin3d {
                    x: origin[0] / scale,
                    y: origin[1] / scale,
                    z: 0,
                },
                ..self.texture.as_image_copy()
            },
            wgpu::Extent3d {
                width: valid[0].div_ceil(scale),
                height: valid[1].div_ceil(scale),
                depth_or_array_layers: 1,
            },
        );
        Ok(())
    }
    fn reduce_to_level(device: &PipelineDevice, pipelines: &Pipelines,
        encoder: &mut crate::submission::CommandEncoder, views: &[wgpu::TextureView],
        records: &mut BTreeMap<[u32; 2], Vec<Record>>, valid: [u32; 2], level: u32,
    ) {
        let records = records.entry(valid).or_insert_with(|| {
            (1..views.len() as u32)
                .map(|level| {
                    let data = [valid[0], valid[1], 1 << (level - 1), 0]
                        .into_iter()
                        .flat_map(u32::to_le_bytes)
                        .collect::<Vec<_>>();
                    let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("display mip footprint"),
                        contents: &data,
                        usage: wgpu::BufferUsages::UNIFORM,
                    });
                    let binding = crate::bindings::group(device, "display mip source", &pipelines.layout, [
                        wgpu::BindingResource::TextureView( &views[level as usize - 1], ),
                        uniform.as_entire_binding(),
                        wgpu::BindingResource::TextureView(&views[level as usize]),
                    ]);
                    Record { uniform, binding }
                })
                .collect()
        });
        if level != 0 {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("reduce display tile"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipelines.reduce);
            for (index, record) in records.iter().take(level as usize).enumerate() {
                pass.set_bind_group(0, &record.binding, &[0]);
                let side = PAGE_SIZE >> (index + 1);
                pass.dispatch_workgroups(side.div_ceil(8), side.div_ceil(8), 1);
            }
        }
    }

}

#[cfg(test)]
mod tests;
