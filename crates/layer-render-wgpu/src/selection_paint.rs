use super::*;
use layer_core::{
    SELECTION_PAGE_SIZE, SELECTION_PAGE_WORDS, Selection, SelectionPageBase, SelectionPages,
    SelectionPixels, SelectionShape, paged_selection_bytes,
};
use layer_render::{SelectionPaint, SelectionPaintMode, SelectionPaintResult};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use wgpu::util::DeviceExt;

const PAGE_NOMINAL_MS: f64 = 0.25;
const MAX_FINISH_PAGES_PER_PIECE: usize = 32;
const MAX_PREVIEW_AREA_CELLS: u32 = 192;

struct FinishPlan {
    enclosed: wgpu::Buffer,
    reservation: Option<Arc<layer_core::MemoryReservation>>,
    paint_style: wgpu::Buffer,
    paint_contacts: wgpu::Buffer,
    gradient: wgpu::Buffer,
    textures: wgpu::BindGroup,
    params: [u32; 20],
    paint_idx: usize,
    preview_coords: Vec<[u32; 2]>,
    footprint_pages: VecDeque<[u32; 2]>,
    batch_pages: VecDeque<[u32; 2]>,
    capture_coords: Vec<[u32; 2]>,
    capture_gpu: Option<wgpu::Buffer>,
    capture_size: u64,
    resolved_bytes: u64,
    fill_word: u32,
    capture_meta: Option<selection_readback::PaintedPageCapture>,
    bounds_next: usize,
    in_flight: object_network::steps::InFlightCounter,
    damage: PixelRect,
}
impl FinishPlan {
    fn in_flight(&self) -> bool { self.in_flight.active() }
    fn owned_bytes(&self) -> u64 { self.capture_gpu.as_ref().map_or(0, wgpu::Buffer::size) }
}

fn submit_paint_encoder(r: &mut WgpuRasterizer, encoder: crate::submission::CommandEncoder) {
    if !encoder.has_work() { return; }
    r.uploads.finish(&encoder);
    r.metrics.command_passes += encoder.pass_count();
    r.last_submission = encoder.submit(&r.queue);
}

fn submit_finish_piece(r: &mut WgpuRasterizer, encoder: crate::submission::CommandEncoder, active: &mut Painting, plan: FinishPlan) {
    if let Some(res) = &plan.reservation { encoder.hold(res.clone()); }
    encoder.hold(plan.in_flight.acquire());
    submit_paint_encoder(r, encoder);
    active.finish_plan = Some(plan);
}

pub(super) enum PendingCapture {
    Mapping(Vec<wgpu::Buffer>, u64, crate::frame_demand::Delivery<selection_readback::MappedCapture>),
    WaitingRam(wgpu::Buffer, u64, selection_readback::RamWait),
}

pub(super) struct SelectionPainter {
    recipes: Arc<Pipelines>,
    pub active: Option<Painting>,
    pub(super) compiling: Option<compile::Needs>,
    pub(super) paper: Option<AssetId>,
    pub(super) pending: Option<PendingCapture>,
    tier: Arc<crate::residency::Tier>,
    charge: crate::residency::Charge,
    retiring: Vec<(u64, std::sync::Weak<crate::residency::Charge>)>,
}
pub(super) struct Pipelines {
    layout: crate::bindings::Layout,
    pub(super) pipelines: [Deferred<wgpu::ComputePipeline>; 4],
    dummy: wgpu::Buffer,
}
impl std::ops::Deref for SelectionPainter {
    type Target = Pipelines;
    fn deref(&self) -> &Self::Target { &self.recipes }
}
pub(super) struct Painting {
    pub(super) id: u64,
    extent: [u32; 2],
    pub(super) before_selection: Arc<Selection>,
    pub(super) before_buffer: wgpu::Buffer,
    before_buffer_owned: bool,
    pub(super) before_resolved: bool,
    before_invert: bool,
    output: wgpu::Buffer,
    pages_grid: [u32; 2],
    slots: BTreeMap<[u32; 2], u32>,
    slot_capacity: u32,
    preview_map: wgpu::Texture,
    pub(super) preview_map_view: wgpu::TextureView,
    preview_map_size: [u32; 2],
    preview_area: Option<(Arc<layer_render::PaintArea>, [u32; 3])>,
    preview_pages: wgpu::Texture,
    pub(super) preview_pages_view: wgpu::TextureView,
    preview_cols: u32,
    preview_rows: u32,
    pub(super) pages: BTreeMap<[u32; 2], wgpu::Buffer>,
    settle: Option<object_network::AreaSettle>,
    finish_plan: Option<FinishPlan>,
}
impl Painting {
    fn preview_pages_bytes(&self) -> u64 {
        u64::from(self.preview_cols) * 64 * u64::from(self.preview_rows) * 256 * 4
    }
    fn preview_map_bytes(&self) -> u64 {
        u64::from(self.preview_map_size[0]) * u64::from(self.preview_map_size[1]) * 4
    }
    fn owned_bytes(&self) -> u64 {
        self.output.size()
            + self.preview_map_bytes()
            + self.preview_pages_bytes()
            + if self.before_buffer_owned { self.before_buffer.size() } else { 0 }
            + self.pages.values().map(wgpu::Buffer::size).sum::<u64>()
            + self.finish_plan.as_ref().map_or(0, FinishPlan::owned_bytes)
    }
}
#[cfg(test)]
impl Painting {
    pub(crate) fn settle_reserved_bytes(&self) -> Option<u64> {
        self.settle.as_ref().map(object_network::AreaSettle::reserved_bytes)
    }
    pub(crate) fn settle_on_last_chunk(&self) -> bool {
        self.settle.as_ref().is_some_and(object_network::AreaSettle::on_last_final_chunk)
    }
    pub(crate) fn before_pages_bytes(&self) -> u64 {
        if self.before_buffer_owned { self.before_buffer.size() } else { 0 }
    }
    pub(crate) fn output_bytes(&self) -> u64 {
        self.output.size()
    }
}
impl SelectionPainter {
    fn owned_bytes(&self) -> u64 {
        let pending = match &self.pending {
            Some(PendingCapture::Mapping(buffers, ..)) => buffers.iter().map(wgpu::Buffer::size).sum(),
            Some(PendingCapture::WaitingRam(readback, ..)) => readback.size(),
            None => 0,
        };
        pending + self.active.as_ref().map_or(0, Painting::owned_bytes)
    }
    #[cfg(test)]
    fn retiring_bytes(&self) -> u64 {
        self.retiring.iter().filter(|(_, w)| w.strong_count() > 0).map(|(b, _)| *b).sum()
    }
    #[cfg(test)]
    pub(super) fn storage_bytes(&self) -> u64 {
        self.owned_bytes() + self.retiring_bytes()
    }
    #[cfg(test)]
    pub(crate) fn pending_readback_bytes(&self) -> u64 {
        match &self.pending {
            Some(PendingCapture::Mapping(buffers, ..)) => buffers.first().map_or(0, wgpu::Buffer::size),
            Some(PendingCapture::WaitingRam(readback, ..)) => readback.size(),
            None => 0,
        }
    }
    #[cfg(test)]
    pub(crate) fn pending_capture_work_bytes(&self) -> u64 {
        match &self.pending {
            Some(PendingCapture::Mapping(buffers, ..)) => buffers.iter().skip(1).map(wgpu::Buffer::size).sum(),
            _ => 0,
        }
    }
    #[cfg(test)]
    pub(crate) fn in_flight_temporary_bytes(&self) -> u64 {
        self.pending_capture_work_bytes() + self.retiring_bytes()
    }
    fn retire_in_flight(&mut self, encoder: &crate::submission::CommandEncoder, bytes: u64) {
        if bytes == 0 { return; }
        let charge = Arc::new(self.tier.charge(bytes));
        self.retiring.push((bytes, Arc::downgrade(&charge)));
        encoder.hold(charge);
    }
    fn account(&mut self) {
        self.retiring.retain(|(_, w)| w.strong_count() > 0);
        let bytes = self.owned_bytes();
        self.charge.resize(bytes);
    }
    pub fn from_pipelines(recipes: Arc<Pipelines>, tier: &Arc<crate::residency::Tier>) -> Self {
        Self {
            recipes,
            active: None,
            compiling: None,
            paper: None,
            pending: None,
            tier: tier.clone(),
            charge: tier.charge(0),
            retiring: Vec::new(),
        }
    }
}
pub(crate) fn source(working: &str) -> Cow<'static, str> {
    let coverage = |name: &str, binding: u32| {
        selection_clip::binding_wgsl()
            .replace("@group(1) @binding(1)", &format!("@group(0) @binding({binding})"))
            .replace("BrushSelection", &format!("{name}Coverage"))
            .replace("brush_selection", name)
    };
    compose_wgsl(&[
        include_str!("brush_types.wgsl"),
        &include_str!("brush_textures.wgsl").replace("@group(3)", "@group(1)"),
        &crate::dry_material::coverage_source(u32::MAX),
        selection_clip::addressing_wgsl(),
        &coverage("before", 6),
        &coverage("enclosed", 7),
        working,
        include_str!("float_number.wgsl"),
        crate::gradient::SOURCE,
        include_str!("selection_paint.wgsl"),
    ])
}

impl Pipelines {
    pub fn new(device: &PipelineDevice, textures: &wgpu::BindGroupLayout) -> Self {
        let entries: Vec<_> = [0, 1, 2, 3, 6, 7, 8, 9]
            .map(|binding| crate::bindings::buffer(
                binding, wgpu::ShaderStages::COMPUTE,
                if binding <= 1 || binding >= 8 { wgpu::BufferBindingType::Uniform } else { wgpu::BufferBindingType::Storage { read_only: !matches!(binding, 2 | 3) } },
                false, None,
            ))
            .into();
        let layout = crate::bindings::layout(device, "selection paint", &entries);
        let shader = Deferred::wgsl(device, "incremental selection coverage", source(&working_color::shader(device)));
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("selection paint"), bind_group_layouts: &[Some(&layout), Some(textures)], immediate_size: 0,
        });
        let pipelines = [("paint", false), ("bounds", false), ("resolve_base", false), ("paint", true)].map(|(entry, hard)|
            Deferred::specialized(device, entry, &pipeline_layout, &shader, entry, if hard { vec![("CONTACT_HARD", 1.)] } else { Vec::new() }));
        let dummy = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("selection paint scratch"), size: 4, usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false,
        });
        Self { layout, pipelines, dummy }
    }

    #[expect(clippy::too_many_arguments, reason = "Selection paint bindings retain the separate shader buffers and uniform layout")]
    fn binding(
        &self, r: &WgpuRasterizer, params: &[u32; 20], contacts: &wgpu::Buffer, page: &wgpu::Buffer,
        output: &wgpu::Buffer, before: &wgpu::Buffer, enclosed: &wgpu::Buffer, style: &wgpu::Buffer, gradient: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        let params = r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("selection paint parameters"),
            contents: &params.iter().flat_map(|v| v.to_ne_bytes()).collect::<Vec<_>>(),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let entries: Vec<_> = [(0, &params), (1, contacts), (2, page), (3, output), (6, before), (7, enclosed), (8, style), (9, gradient)]
            .map(|(binding, buffer)| wgpu::BindGroupEntry { binding, resource: buffer.as_entire_binding() }).into();
        r.device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("selection paint"), layout: &self.layout, entries: &entries })
    }
}

fn copy_buffer_to_preview_map(
    encoder: &mut crate::submission::CommandEncoder,
    buffer: &wgpu::Buffer,
    bytes_per_row: u32,
    texture: &wgpu::Texture,
    origin: [u32; 2],
    size: [u32; 2],
) {
    encoder.copy_buffer_to_texture(
        wgpu::TexelCopyBufferInfo {
            buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_row),
                rows_per_image: Some(size[1]),
            },
        },
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d { x: origin[0], y: origin[1], z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
    );
}

fn upload_preview_map_rows(
    device: &PipelineDevice,
    encoder: &mut crate::submission::CommandEncoder,
    label: &str,
    texture: &wgpu::Texture,
    origin: [u32; 2],
    size: [u32; 2],
    fill: impl FnOnce(&mut [u32], usize),
) {
    let row_words = (size[0] * 4).next_multiple_of(256) as usize / 4;
    let mut words = vec![0u32; row_words * size[1] as usize];
    fill(&mut words, row_words);
    let upload = words_buffer(device, label, &words, wgpu::BufferUsages::COPY_SRC);
    copy_buffer_to_preview_map(encoder, &upload, (row_words * 4) as u32, texture, origin, size);
}

fn create_preview_map(
    device: &PipelineDevice,
    encoder: &mut crate::submission::CommandEncoder,
    size: [u32; 2],
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("selection paint preview map"),
        size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R32Uint,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let bytes_per_row = (size[0] * 4).next_multiple_of(256);
    let zeros = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("selection paint preview map zero"),
        size: u64::from(bytes_per_row) * u64::from(size[1]),
        usage: wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    copy_buffer_to_preview_map(encoder, &zeros, bytes_per_row, &texture, [0, 0], size);
    let view = texture.create_view(&Default::default());
    (texture, view)
}

fn create_preview_pages(device: &PipelineDevice, cols: u32, rows: u32) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("selection paint preview pages"),
        size: wgpu::Extent3d { width: cols * 64, height: rows * 256, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R32Uint,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    (texture, view)
}

fn words_buffer(device: &PipelineDevice, label: &str, words: &[u32], usage: wgpu::BufferUsages) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: crate::stamp::binning::as_bytes(words),
        usage,
    })
}

fn create_paged_output(
    device: &PipelineDevice,
    encoder: &mut crate::submission::CommandEncoder,
    extent: [u32; 2],
    grid: [u32; 2],
    capacity: u32,
) -> Result<wgpu::Buffer, GpuRasterError> {
    let size = paged_selection_bytes(grid, capacity);
    if size > device.limits().max_storage_buffer_binding_size.min(device.limits().max_buffer_size) {
        return Err(GpuRasterError::StrokeMemory);
    }
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("selection paint delta"), size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
    });
    let header = words_buffer(device, "selection coverage header", &[0, 0, extent[0], extent[1], 0, 3, 0, 0], wgpu::BufferUsages::COPY_SRC);
    encoder.copy_buffer_to_buffer(&header, 0, &output, 0, 32);
    encoder.clear_buffer(&output, 32, Some(u64::from(grid[0]) * u64::from(grid[1]) * 4));
    Ok(output)
}

fn clip_memory_error(error: GpuRasterError) -> GpuRasterError {
    if matches!(error, GpuRasterError::SizeOverflow) { GpuRasterError::StrokeMemory } else { error }
}

fn direct_before(
    before: &Arc<Selection>,
    extent: [u32; 2],
) -> Option<(SelectionPageBase, SelectionPages, Arc<SelectionPixels>, bool)> {
    if matches!(&before.shape, SelectionShape::Contours(paths) if paths.is_empty()) {
        let base = SelectionPageBase::Uniform(if before.inverted { 255 } else { 0 });
        let unchanged = Arc::new(SelectionPixels::from_pages(extent, base.clone(), BTreeMap::new()).unwrap());
        return Some((base, BTreeMap::new(), unchanged, false));
    }
    if let SelectionShape::Pixels(pixels) = &before.shape
        && before.affine == layer_core::Affine::IDENTITY
        && pixels.extent() == extent
        && pixels.coverage_format() == 2
    {
        if let Some((base, pages)) = pixels.paged_parts() {
            if !before.inverted {
                return Some((base.clone(), pages.clone(), pixels.clone(), false));
            }
            if let SelectionPageBase::Uniform(fill @ (0 | 255)) = base {
                return Some((SelectionPageBase::Uniform(255 - *fill), pages.clone(), pixels.clone(), true));
            }
        } else if !before.inverted {
            return Some((SelectionPageBase::Flat(pixels.clone()), BTreeMap::new(), pixels.clone(), false));
        }
    }
    None
}

fn cell_box_to_pixels(region: [u32; 4], grid: [u32; 2], [x0, y0, x1, y1]: [u32; 4], extent: [u32; 2]) -> PixelRect {
    let ([rx, ry, rw, rh], [vw, vh]) = (region, grid);
    let px0 = rx + ((u64::from(x0.saturating_sub(1)) * u64::from(rw)) / u64::from(vw)) as u32;
    let py0 = ry + ((u64::from(y0.saturating_sub(1)) * u64::from(rh)) / u64::from(vh)) as u32;
    let px1 = rx + (u64::from((x1 + 2).min(vw)) * u64::from(rw)).div_ceil(u64::from(vw)) as u32;
    let py1 = ry + (u64::from((y1 + 2).min(vh)) * u64::from(rh)).div_ceil(u64::from(vh)) as u32;
    PixelRect::new(px0, py0, px1, py1).intersect(PixelRect::full(extent))
}

fn area_cells_bounds(area: &layer_render::PaintArea, mut include: impl FnMut(usize) -> bool, extent: [u32; 2]) -> PixelRect {
    let [vw, vh] = area.grid();
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    for cy in 0..vh {
        for cx in 0..vw {
            if include((cy * vw + cx) as usize) {
                x0 = x0.min(cx);
                y0 = y0.min(cy);
                x1 = x1.max(cx);
                y1 = y1.max(cy);
            }
        }
    }
    if x0 > x1 { PixelRect::EMPTY } else { cell_box_to_pixels(area.region, [vw, vh], [x0, y0, x1, y1], extent) }
}

fn area_inside_rect(area: &layer_render::PaintArea, extent: [u32; 2]) -> PixelRect {
    area_cells_bounds(area, |i| area.cells[i] > -8., extent)
}

fn area_change_damage(
    old: Option<(&layer_render::PaintArea, [u32; 3])>,
    (new, new_key): (&layer_render::PaintArea, [u32; 3]),
    extent: [u32; 2],
) -> PixelRect {
    if let Some((old_area, old_key)) = old
        && old_key == new_key
        && old_area.region == new.region
        && old_area.grid() == new.grid()
    {
        return area_cells_bounds(new, |i| old_area.cells[i].to_bits() != new.cells[i].to_bits(), extent);
    }
    let old_rect = old.map_or(PixelRect::EMPTY, |(a, _)| area_inside_rect(a, extent));
    old_rect.union(area_inside_rect(new, extent))
}

fn copy_pages_to_preview(
    encoder: &mut crate::submission::CommandEncoder,
    active: &Painting,
    coords: impl IntoIterator<Item = [u32; 2]>,
) {
    let table_bytes = u64::from(active.pages_grid[0]) * u64::from(active.pages_grid[1]) * 4;
    let page_bytes = SELECTION_PAGE_WORDS as u64 * 4;
    for coord in coords {
        let slot = active.slots[&coord];
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer: &active.output,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 32 + table_bytes + u64::from(slot) * page_bytes,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(256),
                },
            },
            wgpu::TexelCopyTextureInfo {
                texture: &active.preview_pages,
                mip_level: 0,
                origin: wgpu::Origin3d { x: (slot % active.preview_cols) * 64, y: (slot / active.preview_cols) * 256, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d { width: 64, height: 256, depth_or_array_layers: 1 },
        );
    }
}

fn preview_page_limit(limits: &wgpu::Limits) -> (u32, u64) {
    let max_cols = (limits.max_texture_dimension_2d / 64).max(1);
    let max_rows = (limits.max_texture_dimension_2d / 256).max(1);
    (max_cols, u64::from(max_cols) * u64::from(max_rows))
}

fn upload_preview_table(
    device: &PipelineDevice,
    encoder: &mut crate::submission::CommandEncoder,
    active: &Painting,
) {
    let grid = active.pages_grid;
    upload_preview_map_rows(device, encoder, "selection preview table upload", &active.preview_map, [0, 0], grid, |tex_words, row_words| {
        for (&coord, &slot) in &active.slots {
            tex_words[coord[1] as usize * row_words + coord[0] as usize] = slot + 1;
        }
    });
}

impl SelectionPainter {
    fn grow_preview_pages(
        device: &PipelineDevice,
        encoder: &mut crate::submission::CommandEncoder,
        active: &mut Painting,
    ) -> u64 {
        let needed = active.slots.len() as u32;
        if needed <= active.preview_cols * active.preview_rows { return 0; }
        let (max_cols, max_tex_slots) = preview_page_limit(&device.limits());
        let cap = active.slot_capacity.max(needed).min(max_tex_slots as u32);
        let (new_cols, new_rows) = if cap <= max_cols { (cap.max(1), 1) } else { (max_cols, cap.div_ceil(max_cols)) };
        let (next_tex, next_view) = create_preview_pages(device, new_cols, new_rows);
        encoder.copy_texture_to_texture(
            active.preview_pages.as_image_copy(),
            next_tex.as_image_copy(),
            wgpu::Extent3d { width: active.preview_cols * 64, height: active.preview_rows * 256, depth_or_array_layers: 1 },
        );
        let retired = active.preview_pages_bytes();
        active.preview_pages = next_tex;
        active.preview_pages_view = next_view;
        active.preview_cols = new_cols;
        active.preview_rows = new_rows;
        retired
    }

    fn ensure_output_slots(
        &mut self,
        device: &PipelineDevice,
        encoder: &mut crate::submission::CommandEncoder,
        coords: &[[u32; 2]],
        check_preview: bool,
        publish_preview: bool,
    ) -> Result<(), GpuRasterError> {
        let active = self.active.as_mut().unwrap();
        let new_coords: Vec<[u32; 2]> = coords.iter().copied().filter(|c| !active.slots.contains_key(c)).collect();
        if new_coords.is_empty() { return Ok(()); }
        let needed = active.slots.len() as u32 + new_coords.len() as u32;
        let grid = active.pages_grid;
        let table_words = u64::from(grid[0]) * u64::from(grid[1]);
        let limits = device.limits();
        let max_buf = limits.max_storage_buffer_binding_size.min(limits.max_buffer_size);
        let (_, max_tex_slots) = preview_page_limit(&limits);
        let page_bytes = SELECTION_PAGE_WORDS as u64 * 4;
        let buf_slots = max_buf.saturating_sub(32 + table_words * 4) / page_bytes;
        let max_slots = if check_preview { buf_slots.min(max_tex_slots) } else { buf_slots };
        if u64::from(needed) > max_slots {
            return Err(GpuRasterError::StrokeMemory);
        }
        let mut retired_bytes = 0u64;
        if needed > active.slot_capacity {
            let next_capacity = active.slot_capacity.saturating_mul(2).max(needed).max(1).min(max_slots as u32);
            let next_output = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("selection paint delta"),
                size: paged_selection_bytes(grid, next_capacity),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let used_bytes = 32 + table_words * 4 + u64::from(active.slots.len() as u32) * page_bytes;
            encoder.copy_buffer_to_buffer(&active.output, 0, &next_output, 0, used_bytes);
            retired_bytes += active.output.size();
            active.output = next_output;
            active.slot_capacity = next_capacity;
        }
        for coord in new_coords {
            let slot = active.slots.len() as u32;
            active.slots.insert(coord, slot);
        }
        let mut table = vec![0u32; table_words as usize];
        for (&coord, &slot) in &active.slots {
            table[(coord[1] * grid[0] + coord[0]) as usize] = slot + 1;
        }
        let table_buf = words_buffer(device, "selection page table", &table, wgpu::BufferUsages::COPY_SRC);
        encoder.copy_buffer_to_buffer(&table_buf, 0, &active.output, 32, table_words * 4);
        if publish_preview {
            retired_bytes += Self::grow_preview_pages(device, encoder, active);
            upload_preview_table(device, encoder, active);
        }
        if retired_bytes > 0 { self.retire_in_flight(encoder, retired_bytes); }
        Ok(())
    }

    fn sync_preview_map_area(
        &mut self,
        device: &PipelineDevice,
        encoder: &mut crate::submission::CommandEncoder,
        area: Option<&Arc<layer_render::PaintArea>>,
        style_key: [u32; 3],
        extent: [u32; 2],
    ) -> Result<PixelRect, GpuRasterError> {
        let active = self.active.as_mut().unwrap();
        let grid = active.pages_grid;
        let Some(new) = area else {
            let Some((old, _)) = active.preview_area.take() else { return Ok(PixelRect::EMPTY); };
            upload_preview_map_rows(device, encoder, "selection preview area clear", &active.preview_map, [0, grid[1]], [9, 1], |_, _| {});
            return Ok(area_inside_rect(&old, extent));
        };
        if let Some((old, old_key)) = &active.preview_area
            && *old_key == style_key
            && (Arc::ptr_eq(old, new) || (old.region == new.region && old.side == new.side && old.cells == new.cells))
        {
            return Ok(PixelRect::EMPTY);
        }
        let damage = area_change_damage(active.preview_area.as_ref().map(|(a, k)| (a.as_ref(), *k)), (new.as_ref(), style_key), extent);
        let [vw, vh] = new.grid();
        let upload_w = vw.max(9);
        let need = [grid[0].max(upload_w), grid[1] + 1 + vh];
        let max_tex = device.limits().max_texture_dimension_2d;
        if need[0] > max_tex || need[1] > max_tex { return Err(GpuRasterError::StrokeMemory); }
        let mut retired = 0u64;
        if need[0] > active.preview_map_size[0] || need[1] > active.preview_map_size[1] {
            let next_size = [
                need[0].max(MAX_PREVIEW_AREA_CELLS).min(max_tex).max(active.preview_map_size[0]),
                need[1].max(grid[1] + 1 + MAX_PREVIEW_AREA_CELLS).min(max_tex).max(active.preview_map_size[1]),
            ];
            let (next_tex, next_view) = create_preview_map(device, encoder, next_size);
            encoder.copy_texture_to_texture(
                active.preview_map.as_image_copy(),
                next_tex.as_image_copy(),
                wgpu::Extent3d { width: grid[0], height: grid[1], depth_or_array_layers: 1 },
            );
            retired = active.preview_map_bytes();
            active.preview_map = next_tex;
            active.preview_map_view = next_view;
            active.preview_map_size = next_size;
        }
        let [rx, ry, rw, rh] = new.region;
        upload_preview_map_rows(device, encoder, "selection preview area upload", &active.preview_map, [0, grid[1]], [upload_w, 1 + vh], |words, row_words| {
            words[..9].copy_from_slice(&[rx, ry, rw, rh, vw, vh, style_key[0], style_key[1], style_key[2]]);
            for cy in 0..vh as usize {
                let dst = &mut words[(cy + 1) * row_words..(cy + 1) * row_words + vw as usize];
                for (d, &c) in dst.iter_mut().zip(&new.cells[cy * vw as usize..(cy + 1) * vw as usize]) {
                    *d = c.to_bits();
                }
            }
        });
        active.preview_area = Some((new.clone(), style_key));
        if retired > 0 { self.retire_in_flight(encoder, retired); }
        Ok(damage)
    }

    fn step_finish_plan(
        &mut self,
        r: &mut WgpuRasterizer,
        mut encoder: crate::submission::CommandEncoder,
        first_damage: PixelRect,
    ) -> Result<(bool, PixelRect), GpuRasterError> {
        let active = self.active.as_mut().unwrap();
        let mut plan = active.finish_plan.take().unwrap();
        if plan.in_flight.saturated() {
            active.finish_plan = Some(plan);
            return Ok((false, PixelRect::EMPTY));
        }
        let slowness = r.device.object_network_pipelines.get().map_or(1.0, |p| p.slowness());
        let budget_ms = object_network::steps::SUBMISSION_MS / slowness;
        let page_budget = (((budget_ms - object_network::steps::PASS_NOMINAL_MS).max(0.0) / PAGE_NOMINAL_MS).floor() as usize)
            .clamp(1, MAX_FINISH_PAGES_PER_PIECE);
        let grid = active.pages_grid;
        let table_words = u64::from(grid[0]) * u64::from(grid[1]);
        if !plan.footprint_pages.is_empty() || !plan.batch_pages.is_empty() {
            let mut rem = page_budget;
            let mut written = 0usize;
            while rem > 0 && let Some(coord) = plan.footprint_pages.pop_front() {
                let slot = active.slots[&coord];
                let page = active.pages[&coord].clone();
                let mut p = plan.params;
                (p[2], p[3], p[4], p[6], p[11]) = (
                    coord[0] * SELECTION_PAGE_SIZE, coord[1] * SELECTION_PAGE_SIZE, 0, 0,
                    table_words as u32 + slot * SELECTION_PAGE_WORDS as u32,
                );
                let binding = self.recipes.binding(r, &p, &plan.paint_contacts, &page, &active.output, &active.before_buffer, &plan.enclosed, &plan.paint_style, &plan.gradient);
                dispatch(&mut encoder, &self.recipes.pipelines[plan.paint_idx], &binding, &plan.textures, [1, 256, 1]);
                written += 1;
                rem -= 1;
            }
            if rem > 0 && !plan.batch_pages.is_empty() {
                let take = plan.batch_pages.len().min(rem);
                let mut list_words = Vec::with_capacity(take * 3);
                for _ in 0..take {
                    let coord = plan.batch_pages.pop_front().unwrap();
                    list_words.extend_from_slice(&[coord[0], coord[1], active.slots[&coord]]);
                    written += 1;
                }
                let list_buf = words_buffer(&r.device, "selection paint page list", &list_words, wgpu::BufferUsages::STORAGE);
                let mut p = plan.params;
                (p[4], p[6], p[11]) = (0, 2, table_words as u32);
                let binding = self.recipes.binding(r, &p, &plan.paint_contacts, &list_buf, &active.output, &active.before_buffer, &plan.enclosed, &plan.paint_style, &plan.gradient);
                dispatch(&mut encoder, &self.recipes.pipelines[plan.paint_idx], &binding, &plan.textures, [1, 256, take as u32]);
            }
            if !plan.footprint_pages.is_empty() || !plan.batch_pages.is_empty() || written + plan.capture_coords.len() > page_budget {
                submit_finish_piece(r, encoder, active, plan);
                return Ok((false, first_damage));
            }
        }
        let page_count = plan.capture_coords.len();
        if plan.capture_gpu.is_none() {
            let mut init_words = Vec::with_capacity(8 + page_count * 8);
            init_words.extend_from_slice(&[page_count as u32, table_words as u32, plan.fill_word, 0, 0, 0, 0, 0]);
            for &coord in &plan.capture_coords {
                init_words.extend_from_slice(&[active.extent[0], active.extent[1], 0, 0, 0, coord[0], coord[1], active.slots[&coord]]);
            }
            let init_buf = words_buffer(&r.device, "selection capture header", &init_words, wgpu::BufferUsages::COPY_SRC);
            let capture_gpu = r.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("selection capture work"), size: plan.capture_size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
            });
            encoder.copy_buffer_to_buffer(&init_buf, 0, &capture_gpu, 0, (init_words.len() * 4) as u64);
            plan.capture_gpu = Some(capture_gpu);
        }
        let start = plan.bounds_next;
        let take = (page_count - start).min(page_budget);
        if take > 0 {
            let mut p = plan.params;
            (p[2], p[4]) = (start as u32, 0);
            let capture_gpu = plan.capture_gpu.as_ref().unwrap();
            let binding = self.recipes.binding(r, &p, &plan.paint_contacts, &self.recipes.dummy, capture_gpu, &active.before_buffer, &active.output, &plan.paint_style, &plan.gradient);
            dispatch(&mut encoder, &self.recipes.pipelines[1], &binding, &plan.textures, [take as u32, 256, 1]);
            plan.bounds_next += take;
        }
        if plan.bounds_next < page_count {
            submit_finish_piece(r, encoder, active, plan);
            return Ok((false, first_damage));
        }
        let mut retired_preview = 0u64;
        if !plan.preview_coords.is_empty() {
            retired_preview = Self::grow_preview_pages(&r.device, &mut encoder, active);
            copy_pages_to_preview(&mut encoder, active, plan.preview_coords.iter().copied());
            upload_preview_table(&r.device, &mut encoder, active);
        }
        let capture_gpu = plan.capture_gpu.unwrap();
        let readback_size = plan.capture_size + plan.resolved_bytes;
        let readback = r.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("painted selection history"), size: readback_size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
        });
        encoder.copy_buffer_to_buffer(&capture_gpu, 0, &readback, 0, plan.capture_size);
        if plan.resolved_bytes > 0 {
            encoder.copy_buffer_to_buffer(&active.before_buffer, 32, &readback, plan.capture_size, plan.resolved_bytes);
        }
        if let Some(res) = plan.reservation { encoder.hold(res); }
        if retired_preview > 0 { self.retire_in_flight(&encoder, retired_preview); }
        submit_paint_encoder(r, encoder);
        let (tx, delivery) = crate::frame_demand::Delivery::channel(r.device.loss());
        selection_readback::capture_painted_pages(&r.device, r.factory.memory_budget().clone(), &readback, readback_size, plan.capture_meta.unwrap(), tx);
        self.pending = Some(PendingCapture::Mapping(vec![readback, capture_gpu], readback_size, delivery));
        Ok((true, plan.damage))
    }

    fn update(&mut self, r: &mut WgpuRasterizer, update: &SelectionPaint) -> Result<(bool, PixelRect), GpuRasterError> {
        if self.pending.is_some() { return Ok((false, PixelRect::EMPTY)); }
        if !update.is_valid() { return Err(GpuRasterError::InvalidImage); }
        let extent = r.document_extent;
        if let Some(area) = &update.area
            && (area.region[0].saturating_add(area.region[2]) > extent[0] || area.region[1].saturating_add(area.region[3]) > extent[1])
        { return Err(GpuRasterError::InvalidExtent); }
        r.compilation.check()?;
        let paint = if update.style.hard_contact() { 3 } else { 0 };
        let mut required = compile::Needs::default();
        required.compute.extend([paint, 1, 2].iter().map(|entry| &self.pipelines[*entry]).chain(r.selection_clip.pipelines()).cloned());
        if update.area.as_ref().is_some_and(|a| a.settle.is_some()) {
            required.compute.extend(object_network::edge_pipelines(&r.device));
        }
        let ready = required.admit(&r.compilation, startup::BRUSH);
        self.compiling = matches!(ready, Ok(false)).then_some(required);
        if !ready? { return Ok((false, PixelRect::EMPTY)); }
        if extent.contains(&0) { return Err(GpuRasterError::SizeOverflow); }
        let pages_grid = [extent[0].div_ceil(SELECTION_PAGE_SIZE), extent[1].div_ceil(SELECTION_PAGE_SIZE)];
        let table_words = u64::from(pages_grid[0]) * u64::from(pages_grid[1]);
        let limits = r.device.limits();
        let max_buf = limits.max_storage_buffer_binding_size.min(limits.max_buffer_size);
        if paged_selection_bytes(pages_grid, 1).max(256 * 256 * 4) > max_buf {
            return Err(GpuRasterError::StrokeMemory);
        }
        let continuing = self.active.as_ref().is_some_and(|a| a.id == update.id && a.extent == extent && (a.settle.is_some() || a.finish_plan.is_some()));
        if continuing && self.active.as_ref().unwrap().finish_plan.is_some() {
            let encoder = crate::submission::CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: Some("selection paint finish") });
            return self.step_finish_plan(r, encoder, PixelRect::EMPTY);
        }
        let fresh = !continuing && (update.restart || self.active.as_ref().is_none_or(|a| a.id != update.id || a.extent != extent));
        let retired_damage = if fresh {
            self.active.as_ref().map_or(PixelRect::EMPTY, |old| {
                let mut dmg = old.preview_area.as_ref().map_or(PixelRect::EMPTY, |(a, _)| area_inside_rect(a, extent));
                for &coord in old.slots.keys() {
                    dmg = dmg.union(page_rect(coord).intersect(PixelRect::full(extent)));
                }
                dmg
            })
        } else {
            PixelRect::EMPTY
        };
        self.paper = r.missing_paper(&update.style, startup::BRUSH)?;
        if self.paper.is_some() { return Ok((false, PixelRect::EMPTY)); }
        let key = r.bind_texture_set(&update.style)?;
        let textures = r.texture_sets.iter().find(|t| t.key == key).unwrap().bind_group.clone();
        let records = update.gradient.as_ref().map(|g| g.gradient.parameters()).transpose().map_err(GpuRasterError::Effect)?.unwrap_or([[0.; 4]; 65]);
        let gradient = r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("selection gradient stops"),
            contents: &records.into_iter().flatten().flat_map(f32::to_le_bytes).collect::<Vec<_>>(),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let mut encoder = crate::submission::CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: Some("selection paint") });
        if fresh {
            r.selection_clip.prune_pixels();
            let (before_buffer, before_buffer_owned, before_resolved, before_invert) =
                if matches!(&update.before.shape, SelectionShape::Contours(paths) if paths.is_empty()) {
                    let words = [0, 0, 0, 0, u32::from(update.before.inverted), 2, 0, 0, 0, 0, 0, 0];
                    (words_buffer(&r.device, "selection paint uniform before", &words, wgpu::BufferUsages::STORAGE), true, false, false)
                } else if direct_before(&update.before, extent).is_some() {
                    let SelectionShape::Pixels(pixels) = &update.before.shape else { unreachable!() };
                    if pixels.gpu_buffer_bytes() > max_buf { return Err(GpuRasterError::StrokeMemory); }
                    (r.selection_clip.pixel_buffer(&r.device, pixels), false, false, update.before.inverted)
                } else {
                    let resolved_buf_size = (32 + u64::from(extent[0].div_ceil(4)) * u64::from(extent[1]) * 4).max(36).next_multiple_of(16);
                    let columns = limits.max_compute_workgroups_per_dimension;
                    if resolved_buf_size > max_buf || extent[1] > columns || extent[0].div_ceil(4).div_ceil(64) > columns {
                        return Err(GpuRasterError::StrokeMemory);
                    }
                    let (source_buf, source_temp, inv, resampled) = match &update.before.shape {
                        SelectionShape::Pixels(pixels) => {
                            if pixels.gpu_buffer_bytes() > max_buf { return Err(GpuRasterError::StrokeMemory); }
                            let inv = update.before.affine.inverse().ok_or(GpuRasterError::InvalidTransform("Invalid selection transform"))?.0;
                            (r.selection_clip.pixel_buffer(&r.device, pixels), 0u64, inv, update.before.affine.0[..4] != [1., 0., 0., 1.])
                        }
                        SelectionShape::Contours(_) | SelectionShape::Repeated(_, _) => {
                            r.selection_clip.prepare(&r.device, &mut encoder, extent, &update.before).map_err(clip_memory_error)?;
                            let buf = r.selection_clip.take_buffer().unwrap();
                            let bytes = buf.size();
                            (buf, bytes, layer_core::Affine::IDENTITY.0, false)
                        }
                    };
                    let resolved_gpu = r.device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("selection paint resolved base"), size: resolved_buf_size,
                        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
                    });
                    let header_buf = words_buffer(&r.device, "selection resolved base header", &[0, 0, extent[0], extent[1], 0, 2, 0, 0], wgpu::BufferUsages::COPY_SRC);
                    encoder.copy_buffer_to_buffer(&header_buf, 0, &resolved_gpu, 0, 32);
                    let resolve_params = [
                        extent[0], extent[1], 0, 0, 0, u32::from(resampled), u32::from(update.before.inverted), 0, 0, 0, 0, 0,
                        inv[0].to_bits(), inv[1].to_bits(), inv[2].to_bits(), inv[3].to_bits(), inv[4].to_bits(), inv[5].to_bits(), 0, 0,
                    ];
                    let zero_uniform = |label, size| r.device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some(label), size, usage: wgpu::BufferUsages::UNIFORM, mapped_at_creation: false,
                    });
                    let zero_contacts = zero_uniform("selection resolve contacts", (64 * mem::size_of::<DabGpu>()) as u64);
                    let resolve_style = zero_uniform("selection resolve style", mem::size_of::<StyleGpu>() as u64);
                    let resolve_binding = self.recipes.binding(
                        r, &resolve_params, &zero_contacts, &self.recipes.dummy, &resolved_gpu, &source_buf, &r.unclipped, &resolve_style, &gradient,
                    );
                    dispatch(&mut encoder, &self.recipes.pipelines[2], &resolve_binding, &textures, [extent[0].div_ceil(4).div_ceil(64), extent[1], 1]);
                    self.retire_in_flight(&encoder, source_temp);
                    (resolved_gpu, true, true, false)
                };
            let output = create_paged_output(&r.device, &mut encoder, extent, pages_grid, 1)?;
            let max_tex = limits.max_texture_dimension_2d;
            let preview_map_size = if update.area.is_some() {
                [pages_grid[0].max(MAX_PREVIEW_AREA_CELLS).min(max_tex), (pages_grid[1] + 1 + MAX_PREVIEW_AREA_CELLS).min(max_tex)]
            } else {
                [pages_grid[0].max(9), pages_grid[1] + 1]
            };
            let (preview_map, preview_map_view) = create_preview_map(&r.device, &mut encoder, preview_map_size);
            let (preview_pages, preview_pages_view) = create_preview_pages(&r.device, 1, 1);
            self.active = Some(Painting {
                id: update.id, extent, before_selection: update.before.clone(),
                before_buffer, before_buffer_owned, before_resolved, before_invert, output, pages_grid,
                slots: BTreeMap::new(), slot_capacity: 1, preview_map, preview_map_view, preview_map_size,
                preview_area: None, preview_pages, preview_pages_view, preview_cols: 1, preview_rows: 1,
                pages: BTreeMap::new(), settle: None, finish_plan: None,
            });
        }
        let mode_u32 = match update.mode { SelectionPaintMode::Add => 0, SelectionPaintMode::Subtract => 1, SelectionPaintMode::Gray => 2 };
        let style_key = [mode_u32, (update.opacity * update.style.opacity).to_bits(), update.gray.to_bits()];
        let area_damage = self.sync_preview_map_area(&r.device, &mut encoder, update.area.as_ref(), style_key, extent)?;
        let mut step_damage = if fresh && (!update.finish || !area_damage.is_empty()) { PixelRect::full(extent) } else { area_damage.union(retired_damage) };
        let mut settled_buf = None;
        if let Some(area) = &update.area && let Some(settle_cfg) = &area.settle {
            submit_paint_encoder(r, encoder);
            if self.active.as_ref().unwrap().settle.is_none() {
                r.cancel_active_look();
                if r.look_retiring() { return Ok((false, step_damage)); }
            }
            let active = self.active.as_mut().unwrap();
            let mut job = match active.settle.take() {
                Some(job) => job,
                None => match object_network::AreaSettle::new(r, update.id, area, settle_cfg) {
                    Ok(job) => job,
                    Err(err) => { self.active = None; return Err(err); }
                },
            };
            match job.step(r) {
                Ok(Some(settled)) => settled_buf = Some(settled),
                Ok(None) => { active.settle = Some(job); return Ok((false, step_damage)); }
                Err(err) => { self.active = None; return Err(err); }
            }
            encoder = crate::submission::CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: Some("selection paint") });
        }
        let enclosed_damage = update.enclosed.as_ref().map_or(PixelRect::EMPTY, |area| {
            if area.inverted { PixelRect::full(extent) } else { pixel_rect(area.bounds(), extent) }
        });
        let (enclosed_mode, enclosed, settle_reservation, settle_rect) = if let Some((settled, reservation)) = settled_buf {
            let hard = update.area.as_ref().and_then(|a| a.settle.as_ref()).is_some_and(|s| !s.antialias);
            let rect = update.area.as_ref().map_or(PixelRect::EMPTY, |a| PixelRect::new(a.region[0], a.region[1], a.region[0] + a.region[2], a.region[1] + a.region[3]));
            (if hard { 4u32 } else { 3u32 }, settled, Some(reservation), rect)
        } else if let Some(area) = &update.enclosed {
            r.selection_clip.prepare(&r.device, &mut encoder, extent, area).map_err(clip_memory_error)?;
            r.selection_clip.share_buffer();
            (1u32, r.selection_clip.buffer.as_ref().unwrap().clone(), None, PixelRect::EMPTY)
        } else {
            (0u32, r.unclipped.clone(), None, PixelRect::EMPTY)
        };
        let mut total_damage = area_damage.union(enclosed_damage).union(settle_rect);
        let grad = &update.gradient;
        let mut params = [
            extent[0], extent[1], 0, 0, 0, mode_u32,
            0, u32::from(update.style.rendering.accumulation == BrushAccumulation::Uniform),
            style_key[1], style_key[2], if update.finish { 0 } else { enclosed_mode }, 0,
            grad.as_ref().map_or(0, |g| g.start.x.to_bits()), grad.as_ref().map_or(0, |g| g.start.y.to_bits()),
            grad.as_ref().map_or(0, |g| g.end.x.to_bits()), grad.as_ref().map_or(0, |g| g.end.y.to_bits()),
            grad.as_ref().map_or(0., |g| 1. + g.shape as u8 as f32).to_bits(),
            grad.as_ref().map_or(0., |g| f32::from(g.reverse)).to_bits(),
            f32::from(self.active.as_ref().unwrap().before_invert).to_bits(), 0,
        ];
        let copies = update.style.copies();
        let block = 64 / copies * copies;
        let chunks: Vec<&[Dab]> = if update.dabs.is_empty() { vec![&[]] } else { update.dabs.chunks(block).collect() };
        let mut last_style_contacts = None;
        let mut written_coords = BTreeSet::new();
        for (chunk_idx, chunk) in chunks.iter().enumerate() {
            let last = chunk_idx + 1 == chunks.len();
            let style = r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("selection brush style"),
                contents: style_bytes(&StyleGpu::for_brush(extent, &update.style, 0, chunk.len() as u32, &r.device, r.paper_style(&update.style))),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let mut data: Vec<DabGpu> = chunk.iter().copied().map(DabGpu::from).collect();
            dry_material::prepare_geometry(&update.style, &mut data);
            dry_material::mark_copies(&update.style, &mut data);
            let mut bytes = dab_bytes(&data).to_vec();
            bytes.resize(64 * mem::size_of::<DabGpu>(), 0);
            let contacts = r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("selection contacts"), contents: &bytes, usage: wgpu::BufferUsages::UNIFORM,
            });
            let dab_rects: Vec<PixelRect> = chunk.iter().map(|d| pixel_rect(d.bounds(), extent)).filter(|r| !r.is_empty()).collect();
            let mut coords = BTreeSet::new();
            for &rect in &dab_rects {
                total_damage = total_damage.union(rect);
                step_damage = step_damage.union(rect);
                coords.extend(page_coordinates(rect));
            }
            if last && !update.finish && enclosed_mode == 1 {
                coords.extend(page_coordinates(enclosed_damage));
            }
            let coord_list: Vec<[u32; 2]> = coords.into_iter().collect();
            self.ensure_output_slots(&r.device, &mut encoder, &coord_list, true, true)?;
            for coordinate in coord_list {
                let page_box = page_rect(coordinate).intersect(PixelRect::full(extent));
                let active = self.active.as_mut().unwrap();
                let slot = active.slots[&coordinate];
                written_coords.insert(coordinate);
                let has_dabs = dab_rects.iter().any(|rect| !rect.intersect(page_box).is_empty());
                let fresh_page = !active.pages.contains_key(&coordinate);
                let page = active.pages.entry(coordinate).or_insert_with(|| r.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("sparse selection float footprint"), size: 256 * 256 * 4, usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false,
                })).clone();
                (params[2], params[3], params[4], params[6]) = (coordinate[0] * SELECTION_PAGE_SIZE, coordinate[1] * SELECTION_PAGE_SIZE, if has_dabs { chunk.len() as u32 } else { 0 }, u32::from(fresh_page));
                params[10] = if !last || update.finish { 0 } else { enclosed_mode };
                params[11] = table_words as u32 + slot * SELECTION_PAGE_WORDS as u32;
                let binding = self.recipes.binding(r, &params, &contacts, &page, &active.output, &active.before_buffer, &enclosed, &style, &gradient);
                dispatch(&mut encoder, &self.recipes.pipelines[paint], &binding, &textures, [1, 256, 1]);
            }
            if last { last_style_contacts = Some((contacts, style)); }
        }
        if !written_coords.is_empty() {
            copy_pages_to_preview(&mut encoder, self.active.as_ref().unwrap(), written_coords);
        }
        if update.finish {
            let mut finish_coords = BTreeSet::new();
            if enclosed_mode == 1 { finish_coords.extend(page_coordinates(enclosed_damage)); }
            if enclosed_mode == 3 || enclosed_mode == 4 { finish_coords.extend(page_coordinates(settle_rect)); }
            if enclosed_mode == 4 { finish_coords.extend(self.active.as_ref().unwrap().pages.keys().copied()); }
            let finish_list: Vec<[u32; 2]> = finish_coords.into_iter().collect();
            let for_preview = self.active.as_ref().unwrap().preview_area.is_none();
            self.ensure_output_slots(&r.device, &mut encoder, &finish_list, for_preview, false)?;
            let active = self.active.as_mut().unwrap();
            let capture_coords: Vec<[u32; 2]> = active.slots.keys().copied().collect();
            if capture_coords.is_empty() {
                let clear_dmg = self.sync_preview_map_area(&r.device, &mut encoder, None, [0; 3], extent)?;
                submit_paint_encoder(r, encoder);
                let active = self.active.as_ref().unwrap();
                let unchanged = direct_before(&active.before_selection, extent).map(|(_, _, u, _)| u)
                    .unwrap_or_else(|| Arc::new(SelectionPixels::from_pages(extent, SelectionPageBase::Uniform(0), BTreeMap::new()).unwrap()));
                let (tx, delivery) = crate::frame_demand::Delivery::channel(r.device.loss());
                let _ = tx.send(Ok(selection_readback::MappedCapture::Ready(SelectionPaintResult { request_id: update.id, pixels: unchanged, changed: false })));
                self.pending = Some(PendingCapture::Mapping(Vec::new(), 0, delivery));
                return Ok((true, if fresh { PixelRect::full(extent) } else { total_damage.union(clear_dmg) }));
            }
            let resolved_base = active.before_resolved;
            let (base, before_pages, unchanged, invert_before_pages) = if resolved_base {
                let placeholder = SelectionPageBase::Uniform(0);
                let u = Arc::new(SelectionPixels::from_pages(extent, placeholder.clone(), BTreeMap::new()).unwrap());
                (placeholder, BTreeMap::new(), u, false)
            } else {
                direct_before(&active.before_selection, extent).unwrap()
            };
            if !resolved_base
                && layer_core::paged_layout_for(extent, &base, before_pages.keys().copied().chain(capture_coords.iter().copied())).byte_size > max_buf
            {
                return Err(GpuRasterError::StrokeMemory);
            }
            let page_bytes = SELECTION_PAGE_WORDS as u64 * 4;
            let page_count = capture_coords.len();
            let capture_size = 32 + page_count as u64 * (32 + page_bytes);
            let resolved_bytes = if resolved_base { u64::from(extent[0].div_ceil(4)) * u64::from(extent[1]) * 4 } else { 0 };
            if capture_size > max_buf || capture_size + resolved_bytes > limits.max_buffer_size {
                return Err(GpuRasterError::StrokeMemory);
            }
            let preview_coords = if for_preview { finish_list.clone() } else { Vec::new() };
            let mut footprint_pages = VecDeque::new();
            let mut batch_pages = VecDeque::new();
            for coord in finish_list {
                if active.pages.contains_key(&coord) { footprint_pages.push_back(coord); } else { batch_pages.push_back(coord); }
            }
            let (paint_contacts, paint_style) = last_style_contacts.unwrap();
            params[10] = enclosed_mode;
            let fill_word = if base.gpu_format() == 4 { u32::MAX } else { 0 };
            active.finish_plan = Some(FinishPlan {
                enclosed,
                reservation: settle_reservation,
                paint_style,
                paint_contacts,
                gradient,
                textures,
                params,
                paint_idx: paint,
                preview_coords,
                footprint_pages,
                batch_pages,
                capture_coords,
                capture_gpu: None,
                capture_size,
                resolved_bytes,
                fill_word,
                capture_meta: Some(selection_readback::PaintedPageCapture {
                    page_count, capture_size, extent, base, before_pages, unchanged,
                    invert_before_pages, resolved_base, max_storage_binding: max_buf, request_id: update.id,
                }),
                bounds_next: 0,
                in_flight: Default::default(),
                damage: if fresh || enclosed_mode == 4 { PixelRect::full(extent) } else { total_damage },
            });
            return self.step_finish_plan(r, encoder, step_damage);
        }
        submit_paint_encoder(r, encoder);
        Ok((true, if fresh { PixelRect::full(extent) } else { total_damage }))
    }
}

fn build_result_buffer(r: &mut WgpuRasterizer, active: &Painting, pixels: &Arc<SelectionPixels>) -> wgpu::Buffer {
    let extent = pixels.extent();
    let layout = pixels.paged_layout().unwrap();
    let table_bytes = u64::from(layout.grid[0]) * u64::from(layout.grid[1]) * 4;
    let page_bytes = SELECTION_PAGE_WORDS as u64 * 4;
    let result = r.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("paged selection pixels"), size: layout.byte_size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
    });
    let mut encoder = crate::submission::CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: Some("paged selection result") });
    let header_buf = words_buffer(&r.device, "paged selection header", &selection_clip::paged_header_table(extent, &layout), wgpu::BufferUsages::COPY_SRC);
    encoder.copy_buffer_to_buffer(&header_buf, 0, &result, 0, header_buf.size());
    let before_slots: BTreeMap<[u32; 2], u32> = if !active.before_resolved && !active.before_invert
        && let SelectionShape::Pixels(bp) = &active.before_selection.shape
        && let Some(bl) = bp.paged_layout().filter(|bl| bl.grid == layout.grid)
    {
        bl.pages.iter().enumerate().map(|(i, &c)| (c, i as u32)).collect()
    } else { BTreeMap::new() };
    let (base, pages) = pixels.paged_parts().unwrap();
    let (mut run, mut cpu_staging, mut cpu_copies) = (None, Vec::new(), Vec::new());
    let flush = |encoder: &mut crate::submission::CommandEncoder, run: Option<(bool, u32, u32, u32)>| {
        if let Some((from_out, src, dst, len)) = run {
            let buf = if from_out { &active.output } else { &active.before_buffer };
            encoder.copy_buffer_to_buffer(buf, 32 + table_bytes + u64::from(src) * page_bytes, &result, 32 + table_bytes + u64::from(dst) * page_bytes, u64::from(len) * page_bytes);
        }
    };
    for (idx, &coord) in layout.pages.iter().enumerate() {
        let dst = idx as u32;
        if let Some((from_out, src)) = active.slots.get(&coord).map(|&s| (true, s)).or_else(|| before_slots.get(&coord).map(|&s| (false, s))) {
            match &mut run {
                Some((ro, rs, rd, rl)) if *ro == from_out && *rs + *rl == src && *rd + *rl == dst => *rl += 1,
                _ => { flush(&mut encoder, run); run = Some((from_out, src, dst, 1)); }
            }
        } else {
            flush(&mut encoder, run.take());
            cpu_copies.push((cpu_staging.len() as u64, dst));
            cpu_staging.extend_from_slice(crate::stamp::binning::as_bytes(&selection_clip::page_words_for(extent, base, pages, coord)));
        }
    }
    flush(&mut encoder, run);
    if !cpu_staging.is_empty() {
        let staging = r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("paged selection fallback pages"), contents: &cpu_staging, usage: wgpu::BufferUsages::COPY_SRC,
        });
        for (off, dst) in &cpu_copies {
            encoder.copy_buffer_to_buffer(&staging, *off, &result, 32 + table_bytes + u64::from(*dst) * page_bytes, page_bytes);
        }
    }
    r.last_submission = encoder.submit(&r.queue);
    #[cfg(test)] crate::test_support::PassCounts {
        buffer_writes: 1 + u64::from(!cpu_copies.is_empty()), selection_gpu_alloc: layout.byte_size,
        selection_gpu_write: header_buf.size() + cpu_staging.len() as u64,
        selection_cpu_alloc: header_buf.size() + cpu_staging.len() as u64, selection_cpu_pages: cpu_copies.len() as u64, ..Default::default()
    }.record();
    result
}

fn dispatch(encoder: &mut crate::submission::CommandEncoder, pipeline: &wgpu::ComputePipeline, binding: &wgpu::BindGroup, textures: &wgpu::BindGroup, groups: [u32; 3]) {
    #[cfg(test)] crate::test_support::PassCounts { selection_paint_dispatches: 1, ..Default::default() }.record();
    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("selection coverage"), timestamp_writes: None });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, binding, &[]);
    pass.set_bind_group(1, textures, &[]);
    pass.dispatch_workgroups(groups[0], groups[1], groups[2]);
}

impl WgpuRasterizer {
    pub fn selection_paint_pending(&self) -> bool {
        self.selection_painter.as_ref().is_some_and(|p| {
            p.pending.is_some()
                || p.active.as_ref().is_some_and(|a| {
                    a.settle.as_ref().is_some_and(object_network::AreaSettle::in_flight)
                        || a.finish_plan.as_ref().is_some_and(FinishPlan::in_flight)
                })
        })
    }
    pub(super) fn selection_paint_ready(&self) -> bool {
        self.selection_painter.as_ref().is_some_and(|p| match &p.pending {
            Some(PendingCapture::Mapping(_, _, delivery)) => delivery.arrived(),
            Some(PendingCapture::WaitingRam(_, _, wait)) => !self.factory.memory_budget().wait_ram_update(wait.seen, None),
            None => false,
        })
    }
    pub fn selection_paint_step_runnable(&self) -> bool {
        match self.selection_paint_outstanding() {
            Some(frame_demand::Outstanding::Runnable) => true,
            Some(frame_demand::Outstanding::Blocked(_)) => false,
            None => self.selection_painter.as_ref().is_none_or(|p| p.pending.is_none()),
        }
    }
    pub(super) fn selection_paint_outstanding(&self) -> Option<frame_demand::Outstanding> {
        let painter = self.selection_painter.as_ref()?;
        if let Some(needs) = &painter.compiling {
            return Some(if needs.ready() || needs.failed() || self.compilation.check().is_err() { frame_demand::Outstanding::Runnable } else { frame_demand::Outstanding::Blocked(frame_demand::Input::Compile) });
        }
        if let Some(id) = &painter.paper {
            return Some(if self.papers.view(id).is_some() || self.compilation.check().is_err() { frame_demand::Outstanding::Runnable } else {
                self.papers.outstanding_for(id, self.image_decode_waiting()).unwrap_or(frame_demand::Outstanding::Runnable)
            });
        }
        if let Some(PendingCapture::WaitingRam(_, _, wait)) = &painter.pending {
            return Some(if self.factory.memory_budget().wait_ram_update(wait.seen, self.preparation_wake.as_ref()) {
                frame_demand::Outstanding::Blocked(frame_demand::Input::Residency)
            } else { frame_demand::Outstanding::Runnable });
        }
        let active = painter.active.as_ref()?;
        if let Some(settle) = &active.settle { return Some(settle.demand(self)); }
        if let Some(plan) = &active.finish_plan {
            return Some(self.gpu_wait_demand(|| plan.in_flight.saturated()));
        }
        self.look_retiring().then(|| self.gpu_wait_demand(|| self.look_retiring()))
    }
    pub(super) fn update_selection_paint(&mut self, update: &SelectionPaint) -> Result<bool, GpuRasterError> {
        let mut painter = self.selection_painter.take()
            .unwrap_or_else(|| SelectionPainter::from_pipelines(self.recipes.selection_paint.clone(), &self.raster_tiers.paint));
        let had_active = painter.active.is_some();
        let result = painter.update(self, update);
        if result.is_err() { painter.active = None; painter.paper = None; }
        painter.account();
        let applied = match result {
            Ok((done, damage)) => {
                if done {
                    self.collected_display_previous = None;
                    if update.finish { self.end_snap_stroke_eval(update.id); }
                }
                if done || !damage.is_empty() {
                    self.selection_paint_revision = self.selection_paint_revision.wrapping_add(1);
                    self.selection_paint_damage = damage;
                }
                Ok(done)
            }
            Err(err) => {
                if had_active {
                    self.selection_paint_revision = self.selection_paint_revision.wrapping_add(1);
                    self.selection_paint_damage = PixelRect::full(self.document_extent);
                }
                self.end_snap_stroke_eval(update.id);
                if update.area.as_ref().is_some_and(|a| a.settle.is_some()) { let _ = self.refuse_failed_object_network(); }
                Err(err)
            }
        };
        self.selection_painter = Some(painter);
        applied
    }
    pub(super) fn poll_selection_paint(&mut self) -> Option<Result<SelectionPaintResult, GpuRasterError>> {
        let pending = self.selection_painter.as_mut()?.pending.take()?;
        let outcome = match pending {
            PendingCapture::Mapping(mut buffers, size, delivery) => match delivery.take() {
                None => { self.selection_painter.as_mut().unwrap().pending = Some(PendingCapture::Mapping(buffers, size, delivery)); return None; }
                Some(Ok(selection_readback::MappedCapture::NeedMemory(capture, needed))) => self.poll_need_memory(buffers.swap_remove(0), size, capture, needed)?,
                Some(Ok(selection_readback::MappedCapture::WaitRam(wait))) => self.poll_ram_wait(buffers.swap_remove(0), size, wait)?,
                Some(Ok(selection_readback::MappedCapture::Ready(res))) => Ok(res),
                Some(Err(err)) => Err(err),
            },
            PendingCapture::WaitingRam(readback, size, wait) => self.poll_ram_wait(readback, size, wait)?,
        };
        let mut painter = self.selection_painter.take().unwrap();
        let active = painter.active.take();
        if let Ok(reply) = &outcome && reply.changed && let Some(active) = active.as_ref() {
            let buf = build_result_buffer(self, active, &reply.pixels);
            self.selection_clip.remember_pixels(&reply.pixels, buf.clone());
            self.collected_display_previous = Some(self.display_selection.replace((Selection::pixels(reply.pixels.clone()), buf)));
        }
        let had_active = active.is_some();
        drop(active);
        painter.account();
        self.selection_painter = Some(painter);
        if had_active {
            self.selection_paint_revision = self.selection_paint_revision.wrapping_add(1);
            self.selection_paint_damage = PixelRect::full(self.document_extent);
        }
        Some(outcome)
    }
    fn poll_need_memory(&mut self, readback: wgpu::Buffer, size: u64, capture: Box<selection_readback::PaintedPageCapture>, needed: u64) -> Option<Result<SelectionPaintResult, GpuRasterError>> {
        let admitted = self.retry_evicting_look(None, |r| r.factory.memory_budget().admit_import(needed));
        if admitted.is_none() {
            let budget = self.factory.memory_budget();
            let Some(seen) = budget.release_required_brake(None) else {
                readback.unmap();
                return Some(Err(GpuRasterError::StrokeMemory));
            };
            if budget.admit_import(needed).is_none() {
                return self.poll_ram_wait(readback, size, selection_readback::RamWait { capture, seen, until: seen.saturating_add(3) });
            }
        }
        drop(admitted);
        match selection_readback::read_mapped_pages(&readback, size, *capture, self.factory.memory_budget(), None, false) {
            Ok(selection_readback::MappedCapture::WaitRam(wait)) => self.poll_ram_wait(readback, size, wait),
            Ok(selection_readback::MappedCapture::Ready(res)) => Some(Ok(res)),
            Ok(selection_readback::MappedCapture::NeedMemory(..)) => unreachable!(),
            Err(err) => Some(Err(err)),
        }
    }
    fn poll_ram_wait(&mut self, readback: wgpu::Buffer, size: u64, wait: selection_readback::RamWait) -> Option<Result<SelectionPaintResult, GpuRasterError>> {
        let result = if self.factory.memory_budget().wait_ram_update(wait.seen, self.preparation_wake.as_ref()) {
            Ok(selection_readback::MappedCapture::WaitRam(wait))
        } else {
            selection_readback::read_mapped_pages(&readback, size, *wait.capture, self.factory.memory_budget(), Some(wait.until), false)
        };
        match result {
            Ok(selection_readback::MappedCapture::WaitRam(wait)) => {
                let _ = self.factory.memory_budget().wait_ram_update(wait.seen, self.preparation_wake.as_ref());
                let painter = self.selection_painter.as_mut().unwrap();
                painter.pending = Some(PendingCapture::WaitingRam(readback, size, wait));
                painter.account();
                None
            }
            Ok(selection_readback::MappedCapture::Ready(res)) => Some(Ok(res)),
            Ok(selection_readback::MappedCapture::NeedMemory(..)) => unreachable!(),
            Err(err) => Some(Err(err)),
        }
    }
}
