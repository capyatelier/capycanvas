use std::collections::{HashMap, VecDeque};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU8, Ordering},
};

use etagere::{AtlasAllocator, size2};
use ctk_scene::{
    CornerCurve, CustomDraw, CustomNodeId, CustomParams, DamageTracker, DrawCmd, FillStyle,
    PixelRect, Radii, Rect, SceneTransaction, ShapeKind, StrokeAlign, f32_key,
};

use crate::custom::{
    CustomDrawSpec, CustomRenderInfo, CustomRenderNode, CustomStorageBuffer,
    PrewarmQueue, custom_cache_format,
};
use crate::icons::{IconAtlas, IconSet};
use crate::layer_cache::{LayerCache, LayerHandle, bucket_size};
use crate::pipeline_host::PipelineHost;
use crate::shaders::{
    CapsuleInstance, ConcaveInstance, FillInstance, GlobalsUniform, GlyphInstance,
    ImageInstance, LazyKind, PipelineKind, QuadInstance, ShadowInstance, StrokeInstance,
    SurfaceColorSpace, UiPipelines, slice_as_bytes,
};
use crate::text::GlyphAtlas;

mod retained_layers;
use retained_layers::{LayerBlit, RetainedLayerState, blit_covers};

const INITIAL_INSTANCE_BYTES: u64 = 16 * 1024;
const SHADOW_ATLAS_SIZE: u32 = 512;
const MAX_CUSTOM_CACHE_ENTRIES: usize = 8;
const CUSTOM_CACHE_IDLE_FRAMES: u64 = 4;
const TIMESTAMP_SLOTS: usize = 8;
const SLOT_IDLE: u8 = 0;
const SLOT_MAPPING: u8 = 1;
const SLOT_READY: u8 = 2;

#[cfg(not(target_arch = "wasm32"))]
struct Clock(std::time::Instant);

#[cfg(not(target_arch = "wasm32"))]
impl Clock {
    fn start() -> Self {
        Self(std::time::Instant::now())
    }

    fn elapsed_ns(&self) -> u64 {
        self.0.elapsed().as_nanos().min(u64::MAX as u128) as u64
    }

    fn elapsed_ms(&self) -> f64 {
        self.0.elapsed().as_secs_f64() * 1000.0
    }
}

#[cfg(target_arch = "wasm32")]
struct Clock;

#[cfg(target_arch = "wasm32")]
impl Clock {
    fn start() -> Self {
        Self
    }

    fn elapsed_ns(&self) -> u64 {
        0
    }

    fn elapsed_ms(&self) -> f64 {
        0.0
    }
}

#[derive(Clone, Copy)]
pub struct PassTarget<'a> {
    pub view: &'a wgpu::TextureView,
    pub redraw_rects: &'a [PixelRect],
    pub is_full: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EmitPass { Main, Retained }

#[derive(Clone, Debug, Default)]
pub struct FrameProfile {
    pub cpu_prepare_ns: u64,
    pub cpu_encode_ns: u64,
    pub cpu_submit_ns: u64,
    pub gpu_pass_ns: Option<u64>,
    pub alloc_count: u64,
    pub damage_px: u64,
    pub full_redraw: bool,
    pub draw_calls: u32,
    pub present_damage: Vec<PixelRect>,
}

struct InstanceBatch<T: Copy> {
    pool: CustomStorageBuffer,
    raw: Vec<T>,
    sorted: Vec<T>,
}

impl<T: Copy> InstanceBatch<T> {
    fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        label: &'static str,
        initial_bytes: u64,
        cap: usize,
    ) -> Self {
        Self {
            pool: CustomStorageBuffer::new(device, layout, label, initial_bytes),
            raw: Vec::with_capacity(cap),
            sorted: Vec::with_capacity(cap),
        }
    }

    fn clear(&mut self) { self.raw.clear(); }
    fn clear_sorted(&mut self) { self.sorted.clear(); }
    fn len(&self) -> usize { self.raw.len() }
    fn push(&mut self, item: T) { self.raw.push(item); }
    fn push_one(&mut self, item: T) -> u32 {
        let start = self.raw.len() as u32;
        self.raw.push(item);
        start
    }

    fn compact(&mut self, slices: &[BatchSlice]) -> (u32, u32) {
        let start = self.sorted.len() as u32;
        for s in slices {
            let a = s.start as usize;
            self.sorted.extend_from_slice(&self.raw[a..a + s.count as usize]);
        }
        (start, self.sorted.len() as u32 - start)
    }

    fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        allocs: &mut u64,
    ) {
        self.pool.upload_slice(device, queue, layout, &self.sorted, allocs);
    }

    fn bind_group(&self) -> &wgpu::BindGroup { self.pool.bind_group() }
    fn capacity(&self) -> u64 { self.pool.capacity() }
}

#[derive(Clone, Copy)]
struct DrawBatch {
    pipeline: PipelineKind,
    texture_id: u64,
    start: u32,
    count: u32,
    bounds: PixelRect,
}

#[derive(Clone, Copy)]
struct BatchSlice {
    start: u32,
    count: u32,
    bounds: PixelRect,
}

struct MergedBatch {
    pipeline: PipelineKind,
    texture_id: u64,
    bounds: PixelRect,
    slices: Vec<BatchSlice>,
}

struct TimestampSlot {
    query_set: wgpu::QuerySet,
    resolve_buffer: wgpu::Buffer,
    readback_buffer: wgpu::Buffer,
    state: Arc<AtomicU8>,
    result_ns: Arc<Mutex<Option<u64>>>,
}

enum TimestampMode {
    None,
    PassOnly,
    Encoder,
}

struct TimestampRing {
    mode: TimestampMode,
    period_ns: f64,
    slots: Vec<TimestampSlot>,
    completed: VecDeque<u64>,
}

impl TimestampRing {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let features = device.features();
        let mode = if features.contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS)
            && features.contains(wgpu::Features::TIMESTAMP_QUERY)
        {
            TimestampMode::Encoder
        } else if features.contains(wgpu::Features::TIMESTAMP_QUERY) {
            TimestampMode::PassOnly
        } else {
            TimestampMode::None
        };

        let period_ns = if matches!(mode, TimestampMode::None) {
            0.0
        } else {
            f64::from(queue.get_timestamp_period())
        };

        let slots = if period_ns > 0.0 {
            (0..TIMESTAMP_SLOTS)
                .map(|_| TimestampSlot {
                    query_set: device.create_query_set(&wgpu::QuerySetDescriptor {
                        label: Some("ui gpu timestamps"),
                        ty: wgpu::QueryType::Timestamp,
                        count: 2,
                    }),
                    resolve_buffer: device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("ui timestamp resolve"),
                        size: 256,
                        usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                        mapped_at_creation: false,
                    }),
                    readback_buffer: device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("ui timestamp readback"),
                        size: 16,
                        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    }),
                    state: Arc::new(AtomicU8::new(SLOT_IDLE)),
                    result_ns: Arc::new(Mutex::new(None)),
                })
                .collect()
        } else {
            Vec::new()
        };

        Self {
            mode,
            period_ns,
            slots,
            completed: VecDeque::with_capacity(64),
        }
    }

    fn harvest(&mut self, device: &wgpu::Device) -> Option<u64> {
        if self.slots.is_empty() {
            return None;
        }
        let _ = device.poll(wgpu::PollType::Poll);
        let mut latest = None;
        for slot in &self.slots {
            if slot.state.load(Ordering::Acquire) == SLOT_READY {
                if let Some(ns) = slot.result_ns.lock().unwrap().take() {
                    self.completed.push_back(ns);
                    latest = Some(ns);
                }
                slot.state.store(SLOT_IDLE, Ordering::Release);
            }
        }
        latest
    }

    fn acquire_slot(&self) -> Option<usize> {
        self.slots
            .iter()
            .position(|s| s.state.load(Ordering::Acquire) == SLOT_IDLE)
    }

    fn begin_encoder(&self, slot_idx: usize, encoder: &mut wgpu::CommandEncoder) {
        if matches!(self.mode, TimestampMode::Encoder) {
            encoder.write_timestamp(&self.slots[slot_idx].query_set, 0);
        }
    }

    fn pass_writes(&self, slot_idx: usize) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        if matches!(self.mode, TimestampMode::PassOnly) {
            Some(wgpu::RenderPassTimestampWrites {
                query_set: &self.slots[slot_idx].query_set,
                beginning_of_pass_write_index: Some(0),
                end_of_pass_write_index: Some(1),
            })
        } else {
            None
        }
    }

    fn end_and_resolve(&self, slot_idx: usize, encoder: &mut wgpu::CommandEncoder) {
        let slot = &self.slots[slot_idx];
        if matches!(self.mode, TimestampMode::Encoder) {
            encoder.write_timestamp(&slot.query_set, 1);
        }
        encoder.resolve_query_set(&slot.query_set, 0..2, &slot.resolve_buffer, 0);
        encoder.copy_buffer_to_buffer(&slot.resolve_buffer, 0, &slot.readback_buffer, 0, 16);
    }

    fn start_async_read(&self, slot_idx: usize) {
        let slot = &self.slots[slot_idx];
        slot.state.store(SLOT_MAPPING, Ordering::Release);
        let state = slot.state.clone();
        let result_ns = slot.result_ns.clone();
        let period = self.period_ns;
        let readback = slot.readback_buffer.clone();
        slot.readback_buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |res| {
                if res.is_ok()
                    && let Ok(mapped) = readback.slice(..).get_mapped_range()
                {
                    let start = u64::from_le_bytes(mapped[0..8].try_into().unwrap());
                    let end = u64::from_le_bytes(mapped[8..16].try_into().unwrap());
                    drop(mapped);
                    readback.unmap();
                    if end > start {
                        let ns = ((end - start) as f64 * period).round() as u64;
                        *result_ns.lock().unwrap() = Some(ns);
                    }
                } else if res.is_ok() {
                    readback.unmap();
                }
                state.store(SLOT_READY, Ordering::Release);
            });
    }

    fn drain_completed(&mut self) -> Vec<u64> {
        self.completed.drain(..).collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct CustomCacheKey {
    working_space: crate::ChromeWorkingSpace,
    node: CustomNodeId,
    group: u32,
    width_bits: u32,
    height_bits: u32,
    scale_bits: u32,
    content_key: u64,
}

struct CachedCustomEntry {
    handle: LayerHandle,
    last_used_frame: u64,
    params: CustomParams,
    extra: Option<Arc<[u8]>>,
}

struct PendingCustomBake {
    node: CustomNodeId,
    handle: LayerHandle,
    bake_index: u32,
}

pub const fn shape_param(shape: ShapeKind) -> f32 {
    match shape {
        ShapeKind::Squircle => 0.0,
        ShapeKind::Circle => 1.0,
        ShapeKind::Superellipse => 2.0,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ShadowPatchKey {
    patch_w_q: u32,
    patch_h_q: u32,
    radii_q: [u32; 4],
    off_x_q: i32,
    off_y_q: i32,
    blur_q: u32,
    spread_px: u32,
    shape: ShapeKind,
}

#[derive(Clone, Copy)]
struct ShadowPatchEntry {
    atlas_x: f32,
    atlas_y: f32,
    patch_w: f32,
    patch_h: f32,
    pad_l: f32,
    pad_r: f32,
    pad_t: f32,
    pad_b: f32,
    cap_l: f32,
    cap_r: f32,
    cap_t: f32,
    cap_b: f32,
    slice_x: bool,
    slice_y: bool,
    last_used_frame: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ShaderClip {
    pub(crate) rect: [f32; 4],
    pub(crate) radii: [f32; 4],
    pub(crate) shape: ShapeKind,
}

impl ShaderClip {
    pub(crate) const UNCLIPPED: Self = Self {
        rect: [0.0, 0.0, -1.0, -1.0],
        radii: [0.0; 4],
        shape: ShapeKind::Squircle,
    };

    pub(crate) const fn shape_code(self) -> u32 {
        shape_param(self.shape) as u32
    }

    pub(crate) const fn shape_vec(self) -> [u32; 4] {
        [self.shape_code(), 0, 0, 0]
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct CachedClip {
    pub(crate) rect: Rect,
    pub(crate) radii: [f32; 4],
    pub(crate) shape: ShapeKind,
    pub(crate) is_int: bool,
    pub(crate) safe_inner: Option<[f32; 4]>,
}

fn step_area_spans(plot: Rect, heights: &[f32], visible: PixelRect, mut emit: impl FnMut(Rect, f32)) {
    if visible.is_empty() || plot.is_empty() || heights.is_empty() { return; }
    let count = heights.len();
    let bin_width = plot.width / count as f32;
    let bottom = plot.max_y().min(visible.max_y() as f32);
    let mut changes = Vec::new();
    for x in visible.x..visible.max_x() {
        let left = (x as f32).max(plot.x);
        let right = (x as f32 + 1.).min(plot.max_x());
        let first = (((left - plot.x) / bin_width).floor() as usize).min(count);
        let end = (((right - plot.x) / bin_width).ceil() as usize).min(count);
        changes.clear();
        for (i, &height) in heights[first..end].iter().enumerate() {
            if !height.is_finite() || height <= 0. { continue; }
            let a = plot.x + (first + i) as f32 * bin_width;
            let b = plot.x + (first + i + 1) as f32 * bin_width;
            let width = right.min(b) - left.max(a);
            let top = (plot.max_y() - height.clamp(0., 1.) * plot.height).max(visible.y as f32);
            if width <= 0. || top >= bottom { continue; }
            for (edge, delta) in [(top, width), (bottom, -width)] {
                let y = edge.floor() as u32;
                changes.push((y, delta * (1. - edge.fract())));
                if edge.fract() > 0. { changes.push((y + 1, delta * edge.fract())); }
            }
        }
        changes.sort_unstable_by_key(|&(y, _)| y);
        let (mut y, mut coverage) = (0, 0.0_f32);
        for &(next, change) in &changes {
            if next > y && coverage > f32::EPSILON {
                emit(Rect::new(x as f32, y as f32, 1., (next - y) as f32), coverage.min(1.));
            }
            coverage += change;
            y = next;
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum ResolvedClip {
    Culled,
    Unclipped,
    Aabb([f32; 4]),
    Rounded([f32; 4], [f32; 4], ShapeKind, Option<[f32; 4]>),
}

impl ResolvedClip {
    pub(crate) fn to_shader_clip(self) -> Option<ShaderClip> {
        match self {
            Self::Culled => None,
            Self::Unclipped => Some(ShaderClip::UNCLIPPED),
            Self::Aabb(aabb) => Some(ShaderClip {
                rect: [aabb[0], aabb[1], aabb[2] - aabb[0], aabb[3] - aabb[1]],
                radii: [0.0; 4],
                shape: ShapeKind::Squircle,
            }),
            Self::Rounded(rect, radii, shape, _) => Some(ShaderClip {
                rect,
                radii,
                shape,
            }),
        }
    }

    fn atlas(self, rotation: ctk_scene::Rotation, rect: &mut Rect, uv: &mut [f32; 4]) -> Option<ShaderClip> {
        if rotation == ctk_scene::Rotation::IDENTITY && let Self::Aabb(aabb) = self {
            let (bounds, clipped_uv) = clip_uv_rect(rect.to_array(), *uv, aabb)?;
            *rect = Rect::from_array(bounds);
            *uv = clipped_uv;
            return Self::Unclipped.to_shader_clip();
        }
        self.to_shader_clip()
    }

    fn clip_inner_box(self, b: [f32; 4]) -> Option<[f32; 4]> {
        match self {
            Self::Unclipped => Some(b),
            Self::Aabb(aabb) => Some(intersect_box(b, aabb)),
            Self::Rounded(_, _, _, Some(safe)) => Some(intersect_box(b, safe)),
            Self::Rounded(_, _, _, None) | Self::Culled => None,
        }
    }
}

#[derive(Clone, Copy)]
enum QuadBlend {
    Normal,
    Punch { tint: f32 },
}

impl QuadBlend {
    fn punches(self) -> bool { matches!(self, Self::Punch { .. }) }
    fn border(self, color: [f32; 4]) -> [f32; 4] {
        match self { Self::Normal => color, Self::Punch { tint } => [0.0, 0.0, 0.0, tint] }
    }
}

pub(crate) fn resolve_scene_clips(
    tx: &SceneTransaction,
    scale: f32,
    curve: Option<CornerCurve>,
    out: &mut Vec<Option<CachedClip>>,
) {
    out.clear();
    out.reserve(tx.clips.len());
    for cid in tx.clips.ids() {
        let entry = tx
            .clips
            .resolved_shaped(cid, &tx.transforms)
            .map(|(rect, radii, shape)| {
                let cr = match tx.clips.get(cid) {
                    Some(node) => device_pixels(&tx.transforms, node.transform, rect.scale(scale), scale),
                    None => snap_to_pixel_grid(rect.scale(scale)),
                };
                let r = radii.scale(scale).clamped(cr.width, cr.height).0;
                let is_int = is_int_rect(cr);
                let safe_inner = curve.and_then(|c| hollow_interior_rect(cr, r, 0.0, shape, c, 1.0, 1.0));
                CachedClip { rect: cr, radii: r, shape, is_int, safe_inner }
            });
        out.push(entry);
    }
}

type SpacePipelines = (crate::ChromeWorkingSpace, UiPipelines);

pub struct UiRenderer {
    working_space: crate::ChromeWorkingSpace,
    parked_pipelines: Vec<SpacePipelines>,
    compiling_pipelines: Option<Arc<Mutex<Option<SpacePipelines>>>>,
    pipelines: UiPipelines,
    compile_ms: f64,
    globals_buffer: wgpu::Buffer,
    globals_bind_group: wgpu::BindGroup,
    bake_globals_buffer: wgpu::Buffer,
    bake_globals_bind_group: wgpu::BindGroup,
    linear_sampler: wgpu::Sampler,
    icon_bind_group: wgpu::BindGroup,
    glyph_bind_group: wgpu::BindGroup,
    shadow_atlas_handle: LayerHandle,
    shadow_atlas_bind_group: wgpu::BindGroup,
    shadow_allocator: AtlasAllocator,
    shadow_patches: HashMap<ShadowPatchKey, ShadowPatchEntry>,
    shadow_atlas_needs_clear: bool,
    shadow_atlas_full: bool,
    pending_shadow_bakes: Vec<ShadowInstance>,
    bake_shadow_pool: CustomStorageBuffer,
    custom_nodes: HashMap<CustomNodeId, Box<dyn CustomRenderNode>>,
    custom_cache: HashMap<CustomCacheKey, CachedCustomEntry>,
    layer_bind_groups: HashMap<u64, wgpu::BindGroup>,
    pending_custom_bakes: Vec<PendingCustomBake>,
    custom_bake_nodes: Vec<CustomNodeId>,
    custom_direct_nodes: Vec<CustomNodeId>,
    custom_slice_scratch: Vec<(u32, u32)>,
    external_textures: HashMap<u64, wgpu::BindGroup>,
    quads: InstanceBatch<QuadInstance>,
    shadows: InstanceBatch<ShadowInstance>,
    path_masks: crate::path_mask::PathMasks,
    glass_classification: crate::GlassClassification,
    fills: InstanceBatch<FillInstance>,
    strokes: InstanceBatch<StrokeInstance>,
    concaves: InstanceBatch<ConcaveInstance>,
    capsules: InstanceBatch<CapsuleInstance>,
    glyphs: InstanceBatch<GlyphInstance>,
    images: InstanceBatch<ImageInstance>,
    occluders: Vec<(usize, [f32; 4])>,
    resolved_clips: Vec<Option<CachedClip>>,
    merged_batches: Vec<MergedBatch>,
    merged_batch_count: usize,
    batches: Vec<DrawBatch>,
    pub(crate) glyph_atlas: GlyphAtlas,
    icon_atlas: IconAtlas,
    pub(crate) layer_cache: LayerCache,
    retained_layers: HashMap<u64, RetainedLayerState>,
    layer_blits: Vec<LayerBlit>,
    drawn_rasters: Vec<PixelRect>,
    frame_begun: bool,
    glass_classified: bool,
    texture_generation: u64,
    window_clip_px: [f32; 3],
    clips_window: bool,
    total_allocs: u64,
}

impl UiRenderer {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        color_space: SurfaceColorSpace,
        saved_pipelines: Option<&wgpu::PipelineCache>,
    ) -> Self {
        Self::with_pipeline_host(device, queue, format, color_space, saved_pipelines, PipelineHost::default())
    }

    pub fn with_pipeline_host(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        color_space: SurfaceColorSpace,
        saved_pipelines: Option<&wgpu::PipelineCache>,
        host: PipelineHost,
    ) -> Self {
        let timer = Clock::start();
        let pipelines = UiPipelines::compile(device, format, color_space, saved_pipelines, host);
        let compile_ms = timer.elapsed_ms();

        let make_globals = |buf_label: &str, bg_label: &str| {
            let buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(buf_label),
                size: std::mem::size_of::<GlobalsUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(bg_label),
                layout: &pipelines.globals_layout,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() }],
            });
            (buf, bg)
        };
        let (globals_buffer, globals_bind_group) = make_globals("ui globals uniform", "ui globals bind group");
        let (bake_globals_buffer, bake_globals_bind_group) =
            make_globals("ui bake globals uniform", "ui bake globals bind group");

        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ui linear sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });

        let one_texel = |label: &str, rgba: [u8; 4]| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                &rgba,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: Some(1) },
                wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            );
            texture.create_view(&wgpu::TextureViewDescriptor::default())
        };
        let make_tex_bg = |label: &str, view: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &pipelines.tex_sampler_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&linear_sampler) },
                ],
            })
        };
        let make_atlas_bg = |label: &str, alpha: &wgpu::TextureView, color: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &pipelines.glyph_atlas_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(alpha) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(color) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&linear_sampler) },
                ],
            })
        };

        let glyph_atlas = GlyphAtlas::new(device);
        let icon_atlas = IconAtlas::new(device);
        let mut layer_cache = LayerCache::default();
        let shadow_atlas_handle = layer_cache.acquire(device, SHADOW_ATLAS_SIZE, SHADOW_ATLAS_SIZE, wgpu::TextureFormat::R8Unorm);

        let icon_bind_group = make_tex_bg("ui icon atlas group", icon_atlas.view());
        let white_bind_group = make_tex_bg("ui white texture group", &one_texel("ui white texture", [255; 4]));
        let glyph_bind_group = make_atlas_bg("ui glyph atlas group", glyph_atlas.alpha_view(), glyph_atlas.color_view());
        let shadow_atlas_bind_group = make_atlas_bg(
            "ui shadow atlas group",
            layer_cache.view(shadow_atlas_handle.id).unwrap(),
            glyph_atlas.color_view(),
        );

        let sl = &pipelines.storage_layout;
        let quads = InstanceBatch::new(device, sl, "ui quad instances", INITIAL_INSTANCE_BYTES * 2, 512);
        let shadows = InstanceBatch::new(device, sl, "ui shadow instances", INITIAL_INSTANCE_BYTES, 64);
        let fills = InstanceBatch::new(device, &pipelines.vertex_frag_storage_layout, "ui fill instances", 256, 32);
        let strokes = InstanceBatch::new(device, sl, "ui stroke instances", 256, 64);
        let concaves = InstanceBatch::new(device, sl, "ui concave instances", 256, 32);
        let capsules = InstanceBatch::new(device, sl, "ui polyline instances", 256, 128);
        let glyphs = InstanceBatch::new(device, sl, "ui glyph instances", INITIAL_INSTANCE_BYTES * 4, 1024);
        let images = InstanceBatch::new(device, sl, "ui image instances", INITIAL_INSTANCE_BYTES, 256);
        let bake_shadow_pool = CustomStorageBuffer::new(device, sl, "ui bake shadow instances", 4096);

        Self {
            pipelines,
            parked_pipelines: Vec::new(),
            compiling_pipelines: None,
            working_space: crate::ChromeWorkingSpace::Srgb,
            compile_ms,
            globals_buffer,
            globals_bind_group,
            bake_globals_buffer,
            bake_globals_bind_group,
            linear_sampler,
            icon_bind_group,
            glyph_bind_group,
            shadow_atlas_handle,
            shadow_atlas_bind_group,
            shadow_allocator: AtlasAllocator::new(size2(SHADOW_ATLAS_SIZE as i32, SHADOW_ATLAS_SIZE as i32)),
            shadow_patches: HashMap::new(),
            shadow_atlas_needs_clear: true,
            shadow_atlas_full: false,
            pending_shadow_bakes: Vec::with_capacity(16),
            bake_shadow_pool,
            custom_nodes: HashMap::new(),
            custom_cache: HashMap::new(),
            layer_bind_groups: HashMap::new(),
            pending_custom_bakes: Vec::with_capacity(4),
            custom_bake_nodes: Vec::with_capacity(4),
            custom_direct_nodes: Vec::with_capacity(4),
            custom_slice_scratch: Vec::with_capacity(16),
            external_textures: HashMap::from([(ctk_scene::WHITE_TEXTURE, white_bind_group)]),
            quads,
            shadows,
            path_masks: Default::default(),
            glass_classification: crate::GlassClassification::default(),
            fills,
            strokes,
            concaves,
            capsules,
            glyphs,
            images,
            occluders: Vec::with_capacity(64),
            resolved_clips: Vec::with_capacity(32),
            merged_batches: Vec::with_capacity(32),
            merged_batch_count: 0,
            batches: Vec::with_capacity(128),
            glyph_atlas,
            icon_atlas,
            layer_cache,
            retained_layers: HashMap::new(),
            layer_blits: Vec::new(),
            drawn_rasters: Vec::new(),
            frame_begun: false,
            glass_classified: false,
            texture_generation: 0,
            window_clip_px: [0.0; 3],
            clips_window: true,
            total_allocs: 0,
        }
    }

    pub fn compile_ms(&self) -> f64 {
        self.compile_ms
    }

    pub fn set_font_context(&mut self, font_cx: parley::FontContext) {
        self.glyph_atlas.set_font_context(font_cx);
        self.texture_generation = self.texture_generation.wrapping_add(1);
    }

    pub fn set_text_locale(&mut self, locale: Option<parley::Language>) {
        self.glyph_atlas.set_text_locale(locale);
        self.texture_generation = self.texture_generation.wrapping_add(1);
    }

    pub fn set_letter_finder(&mut self, find_letters: crate::LetterFinder) {
        self.glyph_atlas.set_letter_finder(find_letters);
        self.texture_generation = self.texture_generation.wrapping_add(1);
    }

    pub fn set_clips_window(&mut self, clips: bool) {
        self.clips_window = clips;
    }

    pub fn estimated_gpu_bytes(&self) -> u64 {
        let custom_bytes: u64 = self.custom_nodes.values().map(|n| n.estimated_gpu_bytes()).sum();
        self.glyph_atlas.estimated_bytes()
            + self.icon_atlas.estimated_bytes()
            + self.layer_cache.total_bytes()
            + self.quads.capacity()
            + self.shadows.capacity()
            + self.fills.capacity()
            + self.strokes.capacity()
            + self.concaves.capacity()
            + self.capsules.capacity()
            + self.glyphs.capacity()
            + self.images.capacity()
            + self.bake_shadow_pool.capacity()
            + custom_bytes
            + std::mem::size_of::<GlobalsUniform>() as u64 * 2
    }

    pub fn register_custom_node(&mut self, id: CustomNodeId, node: Box<dyn CustomRenderNode>) {
        self.custom_nodes.insert(id, node);
        self.texture_generation = self.texture_generation.wrapping_add(1);
    }

    pub(crate) fn pipeline_format(&self) -> wgpu::TextureFormat {
        self.pipelines.format
    }

    pub(crate) fn select_working_space(&mut self, device: &wgpu::Device, space: crate::ChromeWorkingSpace) {
        if self.working_space == space { return; }
        let next = match self.parked_pipelines.iter().position(|(parked, _)| *parked == space) {
            Some(parked) => self.parked_pipelines.swap_remove(parked).1,
            None => self.compile_for(device.clone(), space)(),
        };
        let previous = std::mem::replace(&mut self.pipelines, next);
        self.parked_pipelines.push((std::mem::replace(&mut self.working_space, space), previous));
    }

    fn compile_for(&self, device: wgpu::Device, space: crate::ChromeWorkingSpace) -> impl FnOnce() -> UiPipelines + use<> {
        let (cache, host) = (self.pipelines.saved_cache.clone(), self.pipelines.host.sibling());
        move || UiPipelines::compile(&device, wgpu::TextureFormat::Rgba16Float, space.surface_color(), cache.as_ref(), host)
    }

    pub fn prepare_working_space(&mut self, device: &wgpu::Device, space: crate::ChromeWorkingSpace, lane: Option<&ctk_loop::JobLane>) -> bool {
        if self.working_space == space { return true; }
        let mut queue = PrewarmQueue::new();
        if self.parked_pipelines.iter().all(|(parked, _)| *parked != space) && self.compiling_pipelines.is_none() {
            let compiled = Arc::default();
            self.compiling_pipelines = Some(Arc::clone(&compiled));
            let compile = self.compile_for(device.clone(), space);
            queue.push(move || *compiled.lock().unwrap() = Some((space, compile())));
        }
        if let Some(compiled) = self.compiling_pipelines.as_ref().and_then(|compiled| compiled.lock().unwrap().take()) {
            self.compiling_pipelines = None;
            self.parked_pipelines.push(compiled);
        }
        let mut ready = false;
        if let Some((_, pipelines)) = self.parked_pipelines.iter_mut().find(|(parked, _)| *parked == space) {
            let info = custom_render_info(pipelines);
            for node in self.custom_nodes.values_mut() {
                node.prewarm(device, &info, &mut queue);
            }
            ready = pipelines.ready() && self.custom_nodes.values().all(|node| node.pipelines_ready());
            pipelines.enqueue_lazy_prewarms(device, &mut queue);
        }
        if !queue.is_empty() {
            let host = self.pipelines.host.clone();
            queue.push(move || host.wake());
        }
        match lane {
            Some(lane) => queue.submit(lane),
            None => queue.run(),
        }
        ready
    }

    pub fn register_icons(&mut self, icons: Arc<dyn IconSet>) {
        self.icon_atlas.register(icons);
        self.sync_large_icons(None);
        self.texture_generation = self.texture_generation.wrapping_add(1);
    }

    fn sync_large_icons(&mut self, device: Option<&wgpu::Device>) {
        for id in self.icon_atlas.take_released() {
            self.external_textures.remove(&id);
        }
        let Some(device) = device else { return };
        for (id, view) in self.icon_atlas.take_created() {
            self.insert_texture(device, id, &view);
        }
    }

    pub fn prewarm_pipelines(&mut self, device: &wgpu::Device) -> PrewarmQueue {
        let mut queue = PrewarmQueue::new();
        {
            let info = custom_render_info(&self.pipelines);
            for node in self.custom_nodes.values_mut() {
                node.prewarm(device, &info, &mut queue);
            }
        }
        self.pipelines.enqueue_lazy_prewarms(device, &mut queue);
        queue
    }

    pub fn pipelines_ready(&self) -> bool {
        self.pipelines.ready()
            && self.custom_nodes.values().all(|n| n.pipelines_ready())
    }

    pub fn pipelines_pending(&self) -> bool {
        self.pipelines.host.pending()
    }

    pub(crate) fn pipeline_host(&self) -> &PipelineHost {
        &self.pipelines.host
    }

    pub fn custom_cache_len(&self) -> usize {
        self.custom_cache.len()
    }

    #[cfg(test)]
    pub(crate) fn prepared_quads(&self) -> &[QuadInstance] {
        &self.quads.raw
    }

    #[cfg(test)]
    pub(crate) fn prepared_glyphs(&self) -> &[GlyphInstance] {
        &self.glyphs.raw
    }

    #[cfg(test)]
    pub(crate) fn prepared_images(&self) -> &[ImageInstance] {
        &self.images.raw
    }

    #[cfg(test)]
    pub(crate) fn icon_raster_count(&self) -> u64 {
        self.icon_atlas.raster_count()
    }

    fn insert_texture(&mut self, device: &wgpu::Device, id: u64, view: &wgpu::TextureView) {
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ui registered texture"),
            layout: &self.pipelines.tex_sampler_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.linear_sampler),
                },
            ],
        });
        self.external_textures.insert(id, group);
    }

    pub fn register_texture(&mut self, device: &wgpu::Device, id: u64, view: &wgpu::TextureView) {
        self.insert_texture(device, id, view);
        self.texture_generation = self.texture_generation.wrapping_add(1);
    }

    pub fn unregister_texture(&mut self, id: u64) -> bool {
        if self.external_textures.remove(&id).is_some() {
            self.texture_generation = self.texture_generation.wrapping_add(1);
            true
        } else {
            false
        }
    }

    fn push_batch(
        &mut self,
        pipeline: PipelineKind,
        texture_id: u64,
        start: u32,
        count: u32,
        bounds: PixelRect,
    ) {
        if count == 0 || bounds.is_empty() {
            return;
        }
        let slice = BatchSlice {
            start,
            count,
            bounds,
        };
        let mut target_idx = None;
        for idx in (0..self.merged_batch_count).rev() {
            let batch = &self.merged_batches[idx];
            if batch.pipeline == pipeline && batch.texture_id == texture_id {
                target_idx = Some(idx);
                break;
            }
            if !batch.bounds.intersect(bounds).is_empty()
                && batch
                    .slices
                    .iter()
                    .any(|s| !s.bounds.intersect(bounds).is_empty())
            {
                break;
            }
        }
        if let Some(idx) = target_idx {
            let batch = &mut self.merged_batches[idx];
            batch.slices.push(slice);
            batch.bounds = batch.bounds.union(bounds);
            return;
        }
        if self.merged_batch_count < self.merged_batches.len() {
            let batch = &mut self.merged_batches[self.merged_batch_count];
            batch.pipeline = pipeline;
            batch.texture_id = texture_id;
            batch.bounds = bounds;
            batch.slices.clear();
            batch.slices.push(slice);
        } else {
            let mut slices = Vec::with_capacity(16);
            slices.push(slice);
            self.merged_batches.push(MergedBatch {
                pipeline,
                texture_id,
                bounds,
                slices,
            });
        }
        self.merged_batch_count += 1;
    }

    fn punch_overlap(&self, cmd_idx: usize) -> Option<Rect> {
        self.glass_classification.punches.binary_search_by_key(&cmd_idx, |p| p.cmd_idx).ok()
            .map(|pos| self.glass_classification.punches[pos].overlap)
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_path_quad_spans(
        &mut self, device: &wgpu::Device, path: &Arc<ctk_scene::display::PathMask>, crop_px: PixelRect, origin: [f32; 2],
        factors: [f32; 2], rgb: [f32; 3], alpha: f32, clip: ShaderClip, blend: QuadBlend,
    ) {
        if crop_px.is_empty() { return; }
        let crop = Rect::new(crop_px.x as f32, crop_px.y as f32, crop_px.width as f32, crop_px.height as f32);
        let spans = self.path_masks.spans(path, crop, origin, factors);
        if spans.is_empty() { return; }
        if blend.punches() { let _ = self.pipelines.ensure_lazy(device, LazyKind::QuadSdfReplace); }
        let start = self.quads.len() as u32;
        for &(bounds, cov) in spans.iter() {
            self.quads.push(QuadInstance {
                bounds: bounds.translate(crop.x, crop.y).to_array(), fill: [rgb[0], rgb[1], rgb[2], alpha * cov],
                border_color: blend.border([0.0; 4]), clip_rect: clip.rect, clip_radii: clip.radii, clip_shape: clip.shape_vec(),
                ..Default::default()
            });
        }
        let pipe = if blend.punches() { PipelineKind::QuadSdfReplace } else { PipelineKind::QuadSdf };
        self.push_batch(pipe, 0, start, spans.len() as u32, crop_px);
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_signed_concave(
        &mut self, device: &wgpu::Device, cmd_idx: usize, clip: Option<ctk_scene::ClipId>, px_bounds: Rect,
        outer_rect: Rect, r_px: [f32; 4], bw: f32, shape: ShapeKind, fill: [f32; 4], border_color: [f32; 4],
        target_extent: [u32; 2], damage_cull: Option<PixelRect>, blend: QuadBlend,
    ) {
        let Some((sc, px_rect)) = self.prepare_item_clip(cmd_idx, clip, px_bounds, outer_rect, target_extent, damage_cull) else { return };
        let (lazy, pipe) = if blend.punches() { (LazyKind::ConcaveReplace, PipelineKind::ConcaveReplace) } else { (LazyKind::Concave, PipelineKind::Concave) };
        let _ = self.pipelines.ensure_lazy(device, lazy);
        let start = self.concaves.push_one(ConcaveInstance {
            bounds: px_bounds.to_array(), radii: r_px, fill, border_color: blend.border(border_color),
            clip_rect: sc.rect, clip_radii: sc.radii, clip_shape: sc.shape_vec(), params: [bw, shape_param(shape), 1.0, 0.0],
        });
        self.push_batch(pipe, 0, start, 1, px_rect);
    }

    fn prepare_item_clip(
        &self,
        cmd_idx: usize,
        clip: Option<ctk_scene::ClipId>,
        clip_bounds: Rect,
        outer_rect: Rect,
        target_extent: [u32; 2],
        damage_cull: Option<PixelRect>,
    ) -> Option<(ShaderClip, PixelRect)> {
        let sc = resolve_cached_clip(&self.resolved_clips, clip, clip_bounds).to_shader_clip()?;
        let px_rect = outer_rect.to_pixel_rect(1.0, target_extent);
        if px_rect.is_empty()
            || damage_cull.is_some_and(|cull| px_rect.intersect(cull).is_empty())
            || is_fully_occluded([px_rect.x as f32, px_rect.y as f32, px_rect.max_x() as f32, px_rect.max_y() as f32], cmd_idx, &self.occluders)
        {
            return None;
        }
        Some((sc, px_rect))
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_quad_solid_pieces(
        &mut self,
        cmd_idx: usize,
        mut inner: [f32; 4],
        fill_rgba: [f32; 4],
        target_extent: [u32; 2],
        damage_cull: Option<PixelRect>,
        blend: QuadBlend,
        overlap: Option<[f32; 4]>,
    ) {
        if let Some(clip) = overlap {
            inner = intersect_box(inner, clip);
            if inner[2] <= inner[0] || inner[3] <= inner[1] {
                return;
            }
        }
        let fill = if blend.punches() { [0.0; 4] } else { fill_rgba };
        if !blend.punches() && fill[3] <= 0.0 {
            return;
        }
        let (pieces, count) = subtract_occluders(inner, cmd_idx, &self.occluders);
        let pipe = if blend.punches() || fill[3] >= 0.999 {
            PipelineKind::QuadSolidOpaque
        } else {
            PipelineKind::QuadSolid
        };
        for piece in pieces.iter().take(count) {
            let px = Rect::new(
                piece[0],
                piece[1],
                piece[2] - piece[0],
                piece[3] - piece[1],
            )
            .to_pixel_rect(1.0, target_extent);
            if px.is_empty() {
                continue;
            }
            if let Some(cull) = damage_cull
                && px.intersect(cull).is_empty()
            {
                continue;
            }
            let start = self.quads.len() as u32;
            self.quads.push(QuadInstance {
                fill,
                draw_rect: *piece,
                ..Default::default()
            });
            self.push_batch(pipe, 0, start, 1, px);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_quad_cmd(
        &mut self,
        cmd_idx: usize,
        px_bounds: Rect,
        r_px: [f32; 4],
        bw_px: f32,
        shape: ShapeKind,
        fill_rgba: [f32; 4],
        border_rgba: [f32; 4],
        resolved_clip: ResolvedClip,
        target_extent: [u32; 2],
        damage_cull: Option<PixelRect>,
        blend: QuadBlend,
        overlap: Option<[f32; 4]>,
    ) {
        let shape_code = shape_param(shape);
        let clamped_r = Radii(r_px).clamped(px_bounds.width, px_bounds.height).0;
        let max_r = clamped_r[0]
            .max(clamped_r[1])
            .max(clamped_r[2])
            .max(clamped_r[3]);
        let has_border = bw_px > 0.0 && border_rgba[3] > 0.0;

        let (sc, mut aabb_clip) = match resolved_clip {
            ResolvedClip::Culled => return,
            ResolvedClip::Unclipped => (ShaderClip::UNCLIPPED, [0.0; 4]),
            ResolvedClip::Aabb(aabb) => (ShaderClip::UNCLIPPED, aabb),
            ResolvedClip::Rounded(rect, radii, shape, _) => (ShaderClip { rect, radii, shape }, [0.0; 4]),
        };
        if let Some(clip) = overlap {
            aabb_clip = if aabb_clip[2] > aabb_clip[0] {
                intersect_box(aabb_clip, clip)
            } else {
                clip
            };
            if aabb_clip[2] <= aabb_clip[0] || aabb_clip[3] <= aabb_clip[1] {
                return;
            }
        }

        let replace = blend.punches();
        let border_rgba = blend.border(border_rgba);
        if shape != ShapeKind::Superellipse
            && !has_border
            && max_r <= 0.0
            && is_int_rect(px_bounds)
            && !matches!(resolved_clip, ResolvedClip::Rounded(..))
            && (!replace || fill_rgba[3] >= 0.999)
        {
            let mut solid = [
                px_bounds.x.round(),
                px_bounds.y.round(),
                px_bounds.max_x().round(),
                px_bounds.max_y().round(),
            ];
            if let ResolvedClip::Aabb(aabb) = resolved_clip {
                solid = intersect_box(solid, aabb);
            }
            if solid[2] > solid[0] && solid[3] > solid[1] {
                self.emit_quad_solid_pieces(cmd_idx, solid, fill_rgba, target_extent, damage_cull, blend, overlap);
            }
            return;
        }

        let mut outer_rect = px_bounds.expand(1.5);
        if aabb_clip[2] > aabb_clip[0] {
            outer_rect = outer_rect.intersect(Rect::from_min_max(aabb_clip[0], aabb_clip[1], aabb_clip[2], aabb_clip[3]));
            if outer_rect.is_empty() {
                return;
            }
        }
        let px_rect = outer_rect.to_pixel_rect(1.0, target_extent);
        if px_rect.is_empty() {
            return;
        }
        if let Some(cull) = damage_cull
            && px_rect.intersect(cull).is_empty()
        {
            return;
        }
        if is_fully_occluded(
            [
                px_rect.x as f32,
                px_rect.y as f32,
                px_rect.max_x() as f32,
                px_rect.max_y() as f32,
            ],
            cmd_idx,
            &self.occluders,
        ) {
            return;
        }

        let hollow = (!replace || fill_rgba[3] >= 0.999)
            .then(|| {
                hollow_interior_rect(
                    px_bounds,
                    clamped_r,
                    if has_border { bw_px } else { 0.0 },
                    shape,
                    self.pipelines.host.corner_curve(),
                    12.0,
                    512.0,
                )
            })
            .flatten()
            .and_then(|inner| resolved_clip.clip_inner_box(inner))
        .filter(|inner| {
            let iw = inner[2] - inner[0];
            let ih = inner[3] - inner[1];
            iw >= 12.0 && ih >= 12.0 && iw * ih >= 512.0
        });

        if let Some(inner) = hollow {
            let start = self.quads.len() as u32;
            self.quads.push(QuadInstance {
                bounds: px_bounds.to_array(),
                radii: clamped_r,
                fill: fill_rgba,
                border_color: border_rgba,
                clip_rect: sc.rect,
                clip_radii: sc.radii,
                clip_shape: sc.shape_vec(),
                params: [
                    bw_px,
                    shape_code,
                    1.0,
                    0.0,
                ],
                draw_rect: inner,
                aabb_clip,
            });
            let pipe = if replace { PipelineKind::QuadHollowReplace } else { PipelineKind::QuadHollow };
            self.push_batch(pipe, 0, start, 1, px_rect);
            self.emit_quad_solid_pieces(cmd_idx, inner, fill_rgba, target_extent, damage_cull, blend, overlap);
        } else {
            let start = self.quads.len() as u32;
            self.quads.push(QuadInstance {
                bounds: px_bounds.to_array(),
                radii: clamped_r,
                fill: fill_rgba,
                border_color: border_rgba,
                clip_rect: sc.rect,
                clip_radii: sc.radii,
                clip_shape: sc.shape_vec(),
                params: [
                    bw_px,
                    shape_code,
                    0.0,
                    0.0,
                ],
                draw_rect: [0.0; 4],
                aabb_clip,
            });
            let pipe = if replace { PipelineKind::QuadSdfReplace } else { PipelineKind::QuadSdf };
            self.push_batch(pipe, 0, start, 1, px_rect);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn try_emit_cached_shadow(
        &mut self,
        px_bounds: Rect,
        r_px: [f32; 4],
        off_px: [f32; 2],
        blur_px: f32,
        spread: f32,
        shape: ShapeKind,
        color_rgba: [f32; 4],
        resolved_clip: ResolvedClip,
        target_extent: [u32; 2],
        damage_cull: Option<PixelRect>,
    ) -> bool {
        if self.pipelines.format == wgpu::TextureFormat::Rgba16Float
            || blur_px <= 0.001
            || spread > 64.0
            || off_px[0].abs() >= spread
            || off_px[1].abs() >= spread
        {
            return false;
        }
        let w = px_bounds.width;
        let h = px_bounds.height;
        let non_slice = shape != ShapeKind::Squircle;
        if non_slice && (w > 128.0 || h > 128.0) {
            return false;
        }
        let r = Radii(r_px).clamped(w, h).0;
        let cap_l = (r[0].max(r[3]) + off_px[0].max(0.0) + 1.0).ceil();
        let cap_r = (r[1].max(r[2]) + (-off_px[0]).max(0.0) + 1.0).ceil();
        let cap_t = (r[0].max(r[1]) + off_px[1].max(0.0) + 1.0).ceil();
        let cap_b = (r[2].max(r[3]) + (-off_px[1]).max(0.0) + 1.0).ceil();
        let slice_x = !non_slice && (w - cap_l - cap_r) >= 2.0;
        let slice_y = !non_slice && (h - cap_t - cap_b) >= 2.0;
        let patch_w = if slice_x { cap_l + 2.0 + cap_r } else { w };
        let patch_h = if slice_y { cap_t + 2.0 + cap_b } else { h };
        let pad_l = (spread - off_px[0]).max(0.0).ceil();
        let pad_r = (spread + off_px[0]).max(0.0).ceil();
        let pad_t = (spread - off_px[1]).max(0.0).ceil();
        let pad_b = (spread + off_px[1]).max(0.0).ceil();
        let tex_w = (pad_l + patch_w + pad_r).ceil() as u32;
        let tex_h = (pad_t + patch_h + pad_b).ceil() as u32;
        if tex_w + 2 > 256 || tex_h + 2 > 256 {
            return false;
        }

        let key = ShadowPatchKey {
            patch_w_q: (patch_w * 16.0).round() as u32,
            patch_h_q: (patch_h * 16.0).round() as u32,
            radii_q: [
                (r[0] * 16.0).round() as u32,
                (r[1] * 16.0).round() as u32,
                (r[2] * 16.0).round() as u32,
                (r[3] * 16.0).round() as u32,
            ],
            off_x_q: (off_px[0] * 16.0).round() as i32,
            off_y_q: (off_px[1] * 16.0).round() as i32,
            blur_q: (blur_px * 16.0).round() as u32,
            spread_px: spread.ceil() as u32,
            shape,
        };

        let frame = self.layer_cache.frame();
        let entry = if let Some(cached) = self.shadow_patches.get_mut(&key) {
            cached.last_used_frame = frame;
            *cached
        } else {
            let Some(alloc) = self
                .shadow_allocator
                .allocate(size2((tex_w + 2) as i32, (tex_h + 2) as i32))
            else {
                self.shadow_atlas_full = true;
                return false;
            };
            let px0 = alloc.rectangle.min.x as f32 + 1.0;
            let py0 = alloc.rectangle.min.y as f32 + 1.0;
            let entry = ShadowPatchEntry {
                atlas_x: px0,
                atlas_y: py0,
                patch_w,
                patch_h,
                pad_l,
                pad_r,
                pad_t,
                pad_b,
                cap_l,
                cap_r,
                cap_t,
                cap_b,
                slice_x,
                slice_y,
                last_used_frame: frame,
            };
            self.pending_shadow_bakes.push(ShadowInstance {
                bounds: [px0 + pad_l, py0 + pad_t, patch_w, patch_h],
                radii: r,
                color: [1.0, 1.0, 1.0, 1.0],
                clip_rect: [0.0, 0.0, -1.0, -1.0],
                clip_radii: [0.0; 4],
                clip_shape: [0; 4],
                params: [
                    off_px[0],
                    off_px[1],
                    blur_px,
                    shape_param(shape),
                ],
                hole_rect: [0.0; 4],
                outer_rect: [px0, py0, px0 + tex_w as f32, py0 + tex_h as f32],
                cutout_rect: [0.0, 0.0, -1.0, -1.0],
                cutout_radii: [0.0; 4],
                extra: [0.0; 4],
            });
            self.shadow_patches.insert(key, entry);
            entry
        };

        let (sc, aabb_clip) = match resolved_clip {
            ResolvedClip::Culled => return true,
            ResolvedClip::Unclipped => (ShaderClip::UNCLIPPED, None),
            ResolvedClip::Aabb(aabb) => (ShaderClip::UNCLIPPED, Some(aabb)),
            ResolvedClip::Rounded(rect, radii, shape, _) => (ShaderClip { rect, radii, shape }, None),
        };

        let inv = 1.0 / SHADOW_ATLAS_SIZE as f32;
        let bx = px_bounds.x;
        let by = px_bounds.y;
        let sx0 = bx - entry.pad_l;
        let sx3 = bx + w + entry.pad_r;
        let sy0 = by - entry.pad_t;
        let sy3 = by + h + entry.pad_b;

        let ax0 = entry.atlas_x;
        let ay0 = entry.atlas_y;
        let ax3 = ax0 + entry.pad_l + entry.patch_w + entry.pad_r;
        let ay3 = ay0 + entry.pad_t + entry.patch_h + entry.pad_b;

        let start = self.glyphs.len() as u32;
        let mut group_bounds = Rect::ZERO;
        let mut push_slice = |s: [f32; 4], a: [f32; 4]| {
            if s[2] <= s[0] || s[3] <= s[1] {
                return;
            }
            let (mut x0, mut y0, mut x1, mut y1) = (s[0], s[1], s[2], s[3]);
            let (mut u0, mut v0, mut u1, mut v1) = (a[0], a[1], a[2], a[3]);
            if let Some(aabb) = aabb_clip {
                let cx0 = x0.max(aabb[0]);
                let cy0 = y0.max(aabb[1]);
                let cx1 = x1.min(aabb[2]);
                let cy1 = y1.min(aabb[3]);
                if cx1 <= cx0 || cy1 <= cy0 {
                    return;
                }
                let sw = x1 - x0;
                let sh = y1 - y0;
                let nu0 = u0 + (u1 - u0) * ((cx0 - x0) / sw);
                let nu1 = u0 + (u1 - u0) * ((cx1 - x0) / sw);
                let nv0 = v0 + (v1 - v0) * ((cy0 - y0) / sh);
                let nv1 = v0 + (v1 - v0) * ((cy1 - y0) / sh);
                x0 = cx0;
                y0 = cy0;
                x1 = cx1;
                y1 = cy1;
                u0 = nu0;
                u1 = nu1;
                v0 = nv0;
                v1 = nv1;
            }
            let r_slice = Rect::new(x0, y0, x1 - x0, y1 - y0);
            if let Some(cull) = damage_cull
                && r_slice.to_pixel_rect(1.0, target_extent).intersect(cull).is_empty()
            {
                return;
            }
            self.glyphs.push(GlyphInstance {
                bounds: [x0, y0, x1 - x0, y1 - y0],
                uv: [u0 * inv, v0 * inv, u1 * inv, v1 * inv],
                color: color_rgba,
                clip_rect: sc.rect,
                clip_radii: sc.radii,
                clip_shape: sc.shape_vec(),
                params: [0.0; 4],
            });
            group_bounds = group_bounds.union(r_slice);
        };

        match (entry.slice_x, entry.slice_y) {
            (true, true) => {
                let sx1 = bx + entry.cap_l;
                let sx2 = bx + w - entry.cap_r;
                let sy1 = by + entry.cap_t;
                let sy2 = by + h - entry.cap_b;
                let ax1 = ax0 + entry.pad_l + entry.cap_l;
                let ax_mid = ax1 + 1.0;
                let ax2 = ax1 + 2.0;
                let ay1 = ay0 + entry.pad_t + entry.cap_t;
                let ay_mid = ay1 + 1.0;
                let ay2 = ay1 + 2.0;

                push_slice([sx0, sy0, sx1, sy1], [ax0, ay0, ax1, ay1]);
                push_slice([sx2, sy0, sx3, sy1], [ax2, ay0, ax3, ay1]);
                push_slice([sx0, sy2, sx1, sy3], [ax0, ay2, ax1, ay3]);
                push_slice([sx2, sy2, sx3, sy3], [ax2, ay2, ax3, ay3]);

                push_slice(
                    [sx1, sy0, sx2, by + 1.0],
                    [ax_mid, ay0, ax_mid, ay0 + entry.pad_t + 1.0],
                );
                push_slice(
                    [sx1, by + h - 1.0, sx2, sy3],
                    [ax_mid, ay0 + entry.pad_t + entry.patch_h - 1.0, ax_mid, ay3],
                );
                push_slice(
                    [sx0, sy1, bx + 1.0, sy2],
                    [ax0, ay_mid, ax0 + entry.pad_l + 1.0, ay_mid],
                );
                push_slice(
                    [bx + w - 1.0, sy1, sx3, sy2],
                    [ax0 + entry.pad_l + entry.patch_w - 1.0, ay_mid, ax3, ay_mid],
                );
            }
            (false, true) => {
                let sy1 = by + entry.cap_t;
                let sy2 = by + h - entry.cap_b;
                let ay1 = ay0 + entry.pad_t + entry.cap_t;
                let ay_mid = ay1 + 1.0;
                let ay2 = ay1 + 2.0;

                push_slice([sx0, sy0, sx3, sy1], [ax0, ay0, ax3, ay1]);
                push_slice([sx0, sy2, sx3, sy3], [ax0, ay2, ax3, ay3]);
                if w >= 2.0 {
                    push_slice(
                        [sx0, sy1, bx + 1.0, sy2],
                        [ax0, ay_mid, ax0 + entry.pad_l + 1.0, ay_mid],
                    );
                    push_slice(
                        [bx + w - 1.0, sy1, sx3, sy2],
                        [ax0 + entry.pad_l + entry.patch_w - 1.0, ay_mid, ax3, ay_mid],
                    );
                } else {
                    push_slice([sx0, sy1, sx3, sy2], [ax0, ay_mid, ax3, ay_mid]);
                }
            }
            (true, false) => {
                let sx1 = bx + entry.cap_l;
                let sx2 = bx + w - entry.cap_r;
                let ax1 = ax0 + entry.pad_l + entry.cap_l;
                let ax_mid = ax1 + 1.0;
                let ax2 = ax1 + 2.0;

                push_slice([sx0, sy0, sx1, sy3], [ax0, ay0, ax1, ay3]);
                push_slice([sx2, sy0, sx3, sy3], [ax2, ay0, ax3, ay3]);
                if h >= 2.0 {
                    push_slice(
                        [sx1, sy0, sx2, by + 1.0],
                        [ax_mid, ay0, ax_mid, ay0 + entry.pad_t + 1.0],
                    );
                    push_slice(
                        [sx1, by + h - 1.0, sx2, sy3],
                        [ax_mid, ay0 + entry.pad_t + entry.patch_h - 1.0, ax_mid, ay3],
                    );
                } else {
                    push_slice([sx1, sy0, sx2, sy3], [ax_mid, ay0, ax_mid, ay3]);
                }
            }
            (false, false) => {
                if let Some(hole) = hollow_interior_rect(px_bounds, r, 0.0, shape, self.pipelines.host.corner_curve(), 8.0, 128.0) {
                    let hx0 = hole[0].clamp(sx0, sx3);
                    let hy0 = hole[1].clamp(sy0, sy3);
                    let hx1 = hole[2].clamp(sx0, sx3);
                    let hy1 = hole[3].clamp(sy0, sy3);
                    let ahx0 = ax0 + (hx0 - sx0);
                    let ahy0 = ay0 + (hy0 - sy0);
                    let ahx1 = ax0 + (hx1 - sx0);
                    let ahy1 = ay0 + (hy1 - sy0);
                    push_slice([sx0, sy0, sx3, hy0], [ax0, ay0, ax3, ahy0]);
                    push_slice([sx0, hy1, sx3, sy3], [ax0, ahy1, ax3, ay3]);
                    push_slice([sx0, hy0, hx0, hy1], [ax0, ahy0, ahx0, ahy1]);
                    push_slice([hx1, hy0, sx3, hy1], [ahx1, ahy0, ax3, ahy1]);
                } else {
                    push_slice([sx0, sy0, sx3, sy3], [ax0, ay0, ax3, ay3]);
                }
            }
        }

        let count = self.glyphs.len() as u32 - start;
        if count > 0 {
            let px_rect = group_bounds.to_pixel_rect(1.0, target_extent);
            self.push_batch(PipelineKind::ShadowBlit, 0, start, count, px_rect);
        }
        true
    }

    fn touch_cached_custom(
        &mut self,
        key: CustomCacheKey,
        params: CustomParams,
        extra: &Option<Arc<[u8]>>,
    ) {
        let frame = self.layer_cache.frame();
        if let Some(entry) = self.custom_cache.get_mut(&key)
            && entry.params == params
            && entry.extra == *extra
        {
            entry.last_used_frame = frame;
            self.layer_cache.touch(entry.handle.id);
        }
    }

    fn release_stale_custom_cache(&mut self) {
        let frame = self.layer_cache.frame();
        let layer_cache = &mut self.layer_cache;
        self.custom_cache.retain(|_, entry| {
            if entry.last_used_frame < frame {
                layer_cache.release(entry.handle.id);
                false
            } else {
                true
            }
        });
        self.layer_cache.evict_over_budget();
        self.layer_cache.evict_idle(CUSTOM_CACHE_IDLE_FRAMES);
        self.layer_bind_groups
            .retain(|id, _| self.layer_cache.contains(*id));
    }

    #[allow(clippy::too_many_arguments)]
    fn acquire_cached_custom(
        &mut self,
        device: &wgpu::Device,
        key: CustomCacheKey,
        cw: u32,
        ch: u32,
        px_bounds: Rect,
        scale: f32,
        cmd: &CustomDraw,
        frame_allocs: &mut u64,
    ) -> Option<LayerHandle> {
        let frame = self.layer_cache.frame();
        if let Some(entry) = self.custom_cache.get_mut(&key) {
            if entry.params == cmd.params && entry.extra == cmd.extra {
                entry.last_used_frame = frame;
                let handle = entry.handle;
                self.layer_cache.touch(handle.id);
                return Some(handle);
            }
            if entry.last_used_frame == frame {
                return None;
            }
            if let Some(prev) = self.custom_cache.remove(&key) {
                self.layer_cache.release(prev.handle.id);
            }
        }

        let cache_format = custom_cache_format(self.pipelines.format);
        let target_bw = bucket_size(cw);
        let target_bh = bucket_size(ch);
        while self.custom_cache.len() >= MAX_CUSTOM_CACHE_ENTRIES
            || !self
                .layer_cache
                .can_acquire_within_budget(cw, ch, cache_format)
        {
            let victim_key = self
                .custom_cache
                .iter()
                .filter(|(_, e)| {
                    e.last_used_frame < frame
                        && e.handle.bucket_width == target_bw
                        && e.handle.bucket_height == target_bh
                        && e.handle.format == cache_format
                })
                .min_by_key(|(_, e)| e.last_used_frame)
                .map(|(k, _)| *k)
                .or_else(|| {
                    self.custom_cache
                        .iter()
                        .filter(|(_, e)| e.last_used_frame < frame)
                        .min_by_key(|(_, e)| e.last_used_frame)
                        .map(|(k, _)| *k)
                });
            let vk = victim_key?;
            if let Some(removed) = self.custom_cache.remove(&vk) {
                self.layer_cache.release(removed.handle.id);
            }
        }

        let info = custom_render_info(&self.pipelines);
        let bake_spec = CustomDrawSpec {
            px_bounds: Rect::new(1.0, 1.0, px_bounds.width, px_bounds.height),
            scale,
            opacity: 1.0,
            clip_rect: [0.0, 0.0, -1.0, -1.0],
            clip_radii: [0.0; 4],
            clip_shape: ShapeKind::Squircle,
            cmd,
        };
        let bake_index = self
            .custom_nodes
            .get_mut(&cmd.node)?
            .prepare_bake(device, &info, &bake_spec);

        let allocs_before = self.layer_cache.alloc_count();
        let handle = self
            .layer_cache
            .acquire(device, cw, ch, cache_format);
        let alloc_delta = self.layer_cache.alloc_count().saturating_sub(allocs_before);
        *frame_allocs = frame_allocs.saturating_add(alloc_delta);

        self.ensure_layer_bind_group(device, handle.id);

        if !self.custom_bake_nodes.contains(&cmd.node) {
            self.custom_bake_nodes.push(cmd.node);
        }
        self.pending_custom_bakes.push(PendingCustomBake {
            node: cmd.node,
            handle,
            bake_index,
        });
        if let Some(prev) = self.custom_cache.insert(
            key,
            CachedCustomEntry {
                handle,
                last_used_frame: frame,
                params: cmd.params,
                extra: cmd.extra.clone(),
            },
        ) {
            self.layer_cache.release(prev.handle.id);
        }
        Some(handle)
    }

    fn ensure_layer_bind_group(&mut self, device: &wgpu::Device, id: u64) {
        self.layer_bind_groups
            .retain(|id, _| self.layer_cache.contains(*id));
        if self.layer_bind_groups.contains_key(&id) {
            return;
        }
        let Some(view) = self.layer_cache.view(id) else { return };
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ui cached layer group"),
            layout: &self.pipelines.tex_sampler_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.linear_sampler),
                },
            ],
        });
        self.layer_bind_groups.insert(id, group);
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_cached_layer_blit(
        &mut self,
        handle: LayerHandle,
        dest: Rect,
        [cw, ch]: [u32; 2],
        opacity: f32,
        clip: ShaderClip,
        px_rect: PixelRect,
    ) {
        let start = self.images.len() as u32;
        self.images.push(ImageInstance {
            rotation: [0.0; 4],
            bounds: dest.to_array(),
            uv: [
                0.0,
                0.0,
                cw as f32 / handle.bucket_width as f32,
                ch as f32 / handle.bucket_height as f32,
            ],
            tint: [1.0, 1.0, 1.0, opacity],
            radii: [-1.0, 0.0, 0.0, 0.0],
            clip_rect: clip.rect,
            clip_radii: clip.radii,
            clip_shape: clip.shape_vec(),
        });
        self.push_batch(PipelineKind::CachedLayer, handle.id, start, 1, px_rect);
    }

    fn flush_pending_bakes(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame_allocs: &mut u64,
    ) {
        if !self.pending_shadow_bakes.is_empty() && let Some(eager) = self.pipelines.eager() {
            let bake_globals = GlobalsUniform {
                viewport_and_blur: [
                    1.0 / SHADOW_ATLAS_SIZE as f32,
                    1.0 / SHADOW_ATLAS_SIZE as f32,
                    0.0,
                    0.0,
                ],
                reproj_linear: [1.0, 0.0, 0.0, 1.0],
                reproj_offset: [0.0; 4],
                window_clip: [0.0; 4],
            };
            queue.write_buffer(&self.bake_globals_buffer, 0, slice_as_bytes(&[bake_globals]));
            self.bake_shadow_pool.upload_slice(
                device,
                queue,
                &self.pipelines.storage_layout,
                &self.pending_shadow_bakes,
                frame_allocs,
            );
            let count = self.pending_shadow_bakes.len() as u32;
            let load = if self.shadow_atlas_needs_clear {
                self.shadow_atlas_needs_clear = false;
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
            } else {
                wgpu::LoadOp::Load
            };
            let view = self.layer_cache.view(self.shadow_atlas_handle.id).unwrap();
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ui shadow atlas bake"),
            });
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("ui shadow mask bake pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&eager.shadow_mask);
                pass.set_bind_group(0, &self.bake_globals_bind_group, &[]);
                pass.set_bind_group(1, self.bake_shadow_pool.bind_group(), &[]);
                pass.draw(0..6, 0..count);
            }
            queue.submit(Some(encoder.finish()));
            self.pending_shadow_bakes.clear();
        }

        if !self.pending_custom_bakes.is_empty() {
            let info = custom_render_info(&self.pipelines);
            for &node_id in &self.custom_bake_nodes {
                if let Some(node) = self.custom_nodes.get_mut(&node_id) {
                    node.upload_bakes(device, queue, &info, frame_allocs);
                }
            }
            for bake in self.pending_custom_bakes.drain(..) {
                let Some(node) = self.custom_nodes.get(&bake.node) else {
                    continue;
                };
                let bake_globals = GlobalsUniform {
                    viewport_and_blur: [
                        1.0 / bake.handle.bucket_width.max(1) as f32,
                        1.0 / bake.handle.bucket_height.max(1) as f32,
                        0.0,
                        0.0,
                    ],
                    reproj_linear: [1.0, 0.0, 0.0, 1.0],
                    reproj_offset: [0.0; 4],
                    window_clip: [0.0; 4],
                };
                queue.write_buffer(&self.bake_globals_buffer, 0, slice_as_bytes(&[bake_globals]));
                let view = self.layer_cache.view(bake.handle.id).unwrap();
                let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("ui custom cache bake"),
                });
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("ui custom cache bake pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    pass.set_bind_group(0, &self.bake_globals_bind_group, &[]);
                    node.draw_bake(&mut pass, bake.bake_index);
                }
                queue.submit(Some(encoder.finish()));
            }
            self.custom_bake_nodes.clear();
        }
    }

    pub(super) fn ensure_frame_begun(&mut self) {
        if self.frame_begun {
            return;
        }
        self.frame_begun = true;
        self.layer_cache.begin_frame();
        self.icon_atlas.begin_frame();
        self.glyph_atlas.begin_frame();
        if self.shadow_atlas_full {
            self.shadow_atlas_full = false;
            let cur = self.layer_cache.frame();
            if self
                .shadow_patches
                .values()
                .any(|e| e.last_used_frame + 1 < cur)
            {
                self.shadow_allocator.clear();
                self.shadow_patches.clear();
                self.shadow_atlas_needs_clear = true;
            }
        }
    }

    fn classify_frame_glass(&mut self, tx: &SceneTransaction, target_extent: [u32; 2]) {
        crate::classify_glass_into(tx, target_extent, &mut self.glass_classification);
        self.glass_classified = true;
    }

    fn finish_skipped_frame(&mut self) {
        self.frame_begun = false;
        self.glass_classified = false;
    }

    fn begin_layered_frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tx: &SceneTransaction,
        target_extent: [u32; 2],
        frame_allocs: &mut u64,
    ) {
        self.ensure_frame_begun();
        if !self.glass_classified {
            self.classify_frame_glass(tx, target_extent);
        }
        self.plan_retained_layers(device, queue, tx, frame_allocs);
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_range(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tx: &SceneTransaction,
        target_extent: [u32; 2],
        cmd_range: std::ops::Range<usize>,
        damage_cull: Option<PixelRect>,
        frame_allocs: &mut u64,
    ) {
        let blits = std::mem::take(&mut self.layer_blits);
        self.emit_scene_range(
            device,
            queue,
            tx,
            target_extent,
            target_extent,
            cmd_range,
            damage_cull,
            &blits,
            EmitPass::Main,
            frame_allocs,
        );
        self.layer_blits = blits;
        self.upload_scene(device, queue, frame_allocs);
    }

    fn finish_layered_frame(&mut self, frame_allocs: u64) {
        self.glass_classified = false;
        self.frame_begun = false;
        self.release_stale_custom_cache();
        self.total_allocs = self.total_allocs.saturating_add(frame_allocs);
    }

    pub fn prepare_scene(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tx: &SceneTransaction,
        target_extent: [u32; 2],
        damage_cull: Option<PixelRect>,
    ) -> u64 {
        let mut frame_allocs = 0u64;
        self.begin_layered_frame(device, queue, tx, target_extent, &mut frame_allocs);
        self.prepare_range(
            device,
            queue,
            tx,
            target_extent,
            0..tx.display_list.commands.len(),
            damage_cull,
            &mut frame_allocs,
        );
        self.finish_layered_frame(frame_allocs);
        frame_allocs
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_scene(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tx: &SceneTransaction,
        target_extent: [u32; 2],
        damage_cull: Option<PixelRect>,
        blits: &[LayerBlit],
        frame_allocs: &mut u64,
    ) {
        self.emit_scene_range(
            device,
            queue,
            tx,
            target_extent,
            target_extent,
            0..tx.display_list.commands.len(),
            damage_cull,
            blits,
            EmitPass::Retained,
            frame_allocs,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_scene_range(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tx: &SceneTransaction,
        target_extent: [u32; 2],
        coord_extent: [u32; 2],
        cmd_range: std::ops::Range<usize>,
        damage_cull: Option<PixelRect>,
        blits: &[LayerBlit],
        pass: EmitPass,
        frame_allocs: &mut u64,
    ) {
        let main_pass = pass == EmitPass::Main;
        self.quads.clear();
        self.shadows.clear();
        self.fills.clear();
        self.strokes.clear();
        self.concaves.clear();
        self.capsules.clear();
        self.glyphs.clear();
        self.images.clear();
        self.custom_bake_nodes.clear();
        self.custom_direct_nodes.clear();
        for node in self.custom_nodes.values_mut() {
            node.begin_frame();
        }
        self.occluders.clear();
        self.resolved_clips.clear();
        self.merged_batch_count = 0;
        self.batches.clear();
        self.drawn_rasters.clear();

        let scale = tx.display_list.scale.max(0.1);
        let curve = self.pipelines.host.corner_curve();
        resolve_scene_clips(tx, scale, Some(curve), &mut self.resolved_clips);

        let win_w = tx.display_list.viewport.width * scale;
        let win_h = tx.display_list.viewport.height * scale;
        let win_r = if main_pass && self.clips_window { tx.display_list.corner_radius.max(0.0) * scale } else { 0.0 };
        self.window_clip_px = [win_w, win_h, win_r];

        let globals = GlobalsUniform {
            viewport_and_blur: [
                1.0 / coord_extent[0].max(1) as f32,
                1.0 / coord_extent[1].max(1) as f32,
                0.0,
                0.0,
            ],
            reproj_linear: [1.0, 0.0, 0.0, 1.0],
            reproj_offset: [0.0; 4],
            window_clip: [win_w, win_h, win_r, 0.0],
        };
        queue.write_buffer(&self.globals_buffer, 0, slice_as_bytes(&[globals]));

        let slice_end = cmd_range.end.min(tx.display_list.commands.len());
        let slice_start = cmd_range.start.min(slice_end);
        for (offset_idx, cmd) in tx.display_list.commands[slice_start..slice_end].iter().enumerate() {
            let cmd_idx = slice_start + offset_idx;
            if blit_covers(blits, cmd_idx) {
                continue;
            }
            let DrawCmd::QuadSdf { rect, radii, shape, fill, border_width, transform, clip, effect, .. } = cmd else {
                continue;
            };
            let opacity = tx.effects.effective_opacity(*effect);
            if fill[3] * opacity < 0.999 {
                continue;
            }
            let px_bounds = surface_pixels(&tx.transforms, *transform, *rect, scale);
            let r_scale = avg_world_scale(&tx.transforms, *transform, scale);
            let r_px = radii.scale(r_scale).clamped(px_bounds.width, px_bounds.height).0;
            let bw_px = scaled_thickness(&tx.transforms, *transform, *border_width, scale);
            let max_r = r_px[0].max(r_px[1]).max(r_px[2]).max(r_px[3]);
            let base = if *shape != ShapeKind::Superellipse && max_r <= 0.0 && bw_px <= 0.0 && is_int_rect(px_bounds) {
                Some([
                    px_bounds.x.round(),
                    px_bounds.y.round(),
                    px_bounds.max_x().round(),
                    px_bounds.max_y().round(),
                ])
            } else {
                hollow_interior_rect(
                    px_bounds,
                    r_px,
                    bw_px,
                    *shape,
                    curve,
                    16.0,
                    512.0,
                )
            };
            let Some(occ) = base.and_then(|b| {
                resolve_cached_clip(&self.resolved_clips, *clip, px_bounds).clip_inner_box(b)
            }) else {
                continue;
            };
            if occ[2] - occ[0] >= 16.0 && occ[3] - occ[1] >= 16.0 {
                self.occluders.push((cmd_idx, occ));
            }
        }

        let cutoff = shadow_cutoff(self.pipelines.format);

        let mut pending_blits = blits.iter().filter(|b| b.start >= slice_start && b.end <= slice_end).peekable();
        for (offset_idx, cmd) in tx.display_list.commands[slice_start..slice_end].iter().enumerate() {
            let cmd_idx = slice_start + offset_idx;
            while let Some(blit) = pending_blits.next_if(|blit| blit.end <= cmd_idx) {
                self.emit_layer_blit(blit, tx, target_extent, damage_cull);
            }
            if blit_covers(blits, cmd_idx) {
                continue;
            }
            match cmd {
                DrawCmd::QuadSdf {
                    rect,
                    radii,
                    shape,
                    fill,
                    border_color,
                    border_width,
                    transform,
                    clip,
                    effect,
                } => {
                    let opacity = tx.effects.effective_opacity(*effect);
                    if opacity <= 0.0 {
                        continue;
                    }
                    let px_bounds = surface_pixels(&tx.transforms, *transform, *rect, scale);
                    let resolved_clip = resolve_cached_clip(&self.resolved_clips, *clip, px_bounds);
                    if matches!(resolved_clip, ResolvedClip::Culled) {
                        continue;
                    }
                    let r_scale = avg_world_scale(&tx.transforms, *transform, scale);
                    let r_px = radii.scale(r_scale).0;
                    let bw_px = scaled_thickness(&tx.transforms, *transform, *border_width, scale);
                    let fill_rgba = [fill[0], fill[1], fill[2], fill[3] * opacity];
                    let border_rgba = [
                        border_color[0],
                        border_color[1],
                        border_color[2],
                        border_color[3] * opacity,
                    ];
                    if fill_rgba[3] <= 0.0 && (bw_px <= 0.0 || border_rgba[3] <= 0.0) {
                        continue;
                    }
                    self.emit_quad_cmd(
                        cmd_idx,
                        px_bounds,
                        r_px,
                        bw_px,
                        *shape,
                        fill_rgba,
                        border_rgba,
                        resolved_clip,
                        target_extent,
                        damage_cull,
                        QuadBlend::Normal,
                        None,
                    );
                }

                DrawCmd::Popover { outline, background_clip, fill, border_color, border_width, glass, contrast, transform, clip, effect } => {
                    let opacity = tx.effects.effective_opacity(*effect);
                    if opacity <= 0. { continue; }
                    let pixels = |rect| device_rect(&tx.transforms, *transform, rect, scale).scale(scale);
                    let body = pixels(outline.rect);
                    let bounds = pixels(outline.bounds());
                    let Some((sc, px)) = self.prepare_item_clip(cmd_idx, *clip, bounds, bounds.expand(1.), target_extent, damage_cull) else { continue; };
                    let shape_tail = outline.pointer.map_or([0.; 4], |pointer| {
                        let tail = pixels(pointer.bounds());
                        let cx = tail.x + tail.width/2. - body.x - body.width/2.;
                        let cy = tail.y + tail.height/2. - body.y - body.height/2.;
                        if pointer.tip[1] < pointer.base[1] { [cx, tail.width/2., tail.height, 1.] }
                        else if pointer.tip[0] > pointer.base[0] { [cy, tail.height/2., tail.width, 2.] }
                        else if pointer.tip[1] > pointer.base[1] { [cx, tail.width/2., tail.height, 3.] }
                        else { [cy, tail.height/2., tail.width, 4.] }
                    });
                    let padding_box = *background_clip == ctk_scene::BackgroundClip::PaddingBox;
                    let metric = avg_world_scale(&tx.transforms, *transform, scale);
                    let is_contrast = glass.is_some() && contrast.is_some();
                    let (punch_strength, quad_fill) = if is_contrast { (opacity * fill[3], [0.0; 4]) } else { (opacity, *fill) };
                    if glass.is_some() && main_pass && punch_strength > 0.0 && self.punch_overlap(cmd_idx).is_some() {
                        let _ = self.pipelines.ensure_lazy(device, LazyKind::QuadSdfReplace);
                        let start = self.quads.len() as u32;
                        self.quads.push(QuadInstance {
                            bounds: body.to_array(), radii: [outline.radius * metric; 4], fill: [0., 0., 0., punch_strength],
                            border_color: [0., 0., 0., quad_fill[3]],
                            clip_rect: sc.rect, clip_radii: sc.radii, clip_shape: sc.shape_vec(), params: [0., shape_param(outline.shape), 0., 1.],
                            draw_rect: shape_tail, ..Default::default()
                        });
                        self.push_batch(PipelineKind::QuadSdfReplace, 0, start, 1, px);
                    }
                    let fill_rgba = [quad_fill[0], quad_fill[1], quad_fill[2], quad_fill[3] * opacity];
                    let border_rgba = [border_color[0], border_color[1], border_color[2], border_color[3] * opacity];
                    let bw_px = border_width * metric;
                    if fill_rgba[3] > 0.0 || (bw_px > 0.0 && border_rgba[3] > 0.0) {
                        let start = self.quads.len() as u32;
                        self.quads.push(QuadInstance {
                            bounds: body.to_array(), radii: [outline.radius * metric; 4], fill: fill_rgba,
                            border_color: border_rgba,
                            clip_rect: sc.rect, clip_radii: sc.radii, clip_shape: sc.shape_vec(), params: [bw_px, shape_param(outline.shape), 0., 1.+f32::from(padding_box)],
                            draw_rect: shape_tail, ..Default::default()
                        });
                        self.push_batch(PipelineKind::QuadSdf, 0, start, 1, px);
                    }
                }
                DrawCmd::StepArea { rect, heights, color, transform, clip, effect } => {
                    let bounds = device_rect(&tx.transforms, *transform, *rect, scale).scale(scale);
                    let clip = resolve_cached_clip(&self.resolved_clips, *clip, bounds);
                    let alpha = color[3] * tx.effects.effective_opacity(*effect);
                    if alpha <= 0. { continue; }
                    let Some(sc) = clip.to_shader_clip() else { continue };
                    let clipped = if sc.rect[2] < 0. { bounds } else { bounds.intersect(Rect::from_array(sc.rect).expand(1.)) };
                    let pixels = clipped.to_pixel_rect(1., target_extent);
                    let visible = damage_cull.map_or(pixels, |damage| pixels.intersect(damage));
                    if visible.is_empty() || is_fully_occluded(
                        [visible.x as f32, visible.y as f32, visible.max_x() as f32, visible.max_y() as f32],
                        cmd_idx, &self.occluders,
                    ) { continue; }
                    step_area_spans(bounds, heights, visible, |span, coverage| {
                        let fill = [color[0], color[1], color[2], alpha * coverage];
                        self.emit_quad_cmd(cmd_idx, span, [0.; 4], 0., ShapeKind::Squircle, fill,
                            [0.; 4], clip, target_extent, damage_cull, QuadBlend::Normal, None);
                    });
                }

                DrawCmd::ShadowSdf {
                    rect,
                    radii,
                    shape,
                    color,
                    offset,
                    blur_radius,
                    spread,
                    cutout,
                    transform,
                    clip,
                    effect,
                } => {
                    let opacity = tx.effects.effective_opacity(*effect);
                    let eff_alpha = color[3] * opacity;
                    if eff_alpha <= 0.0 {
                        continue;
                    }
                    let wscale = tx.transforms.world_scale(*transform);
                    let r_scale = avg_world_scale(&tx.transforms, *transform, scale);
                    let px_bounds = surface_pixels(&tx.transforms, *transform, *rect, scale);
                    let blur_px = blur_radius.max(0.0) * r_scale;
                    let blur_reach = shadow_spread_px(blur_px, eff_alpha, cutoff);
                    if blur_reach <= 0.0 {
                        continue;
                    }
                    let spread_px = *spread * r_scale;
                    let expand_px = blur_reach + spread_px.max(0.0);
                    let off_px = [offset[0] * scale * wscale[0], offset[1] * scale * wscale[1]];
                    let mut shadow_rect_f = Rect::new(
                        px_bounds.x + off_px[0] - expand_px,
                        px_bounds.y + off_px[1] - expand_px,
                        px_bounds.width + expand_px * 2.0,
                        px_bounds.height + expand_px * 2.0,
                    );
                    let resolved_clip =
                        resolve_cached_clip(&self.resolved_clips, *clip, shadow_rect_f);
                    if matches!(resolved_clip, ResolvedClip::Culled) {
                        continue;
                    }
                    if let ResolvedClip::Aabb(aabb) = resolved_clip {
                        shadow_rect_f = shadow_rect_f
                            .intersect(Rect::from_min_max(aabb[0], aabb[1], aabb[2], aabb[3]));
                        if shadow_rect_f.is_empty() {
                            continue;
                        }
                    }
                    let px_rect = shadow_rect_f.to_pixel_rect(1.0, target_extent);
                    if px_rect.is_empty() {
                        continue;
                    }
                    if let Some(cull) = damage_cull
                        && px_rect.intersect(cull).is_empty()
                    {
                        continue;
                    }
                    if is_fully_occluded(
                        [
                            px_rect.x as f32,
                            px_rect.y as f32,
                            px_rect.max_x() as f32,
                            px_rect.max_y() as f32,
                        ],
                        cmd_idx,
                        &self.occluders,
                    ) {
                        continue;
                    }
                    let r_px = radii.scale(r_scale).0;
                    let color_rgba = [color[0], color[1], color[2], eff_alpha];
                    if wscale == [1.0, 1.0]
                        && spread_px == 0.0
                        && cutout.is_none()
                        && self.try_emit_cached_shadow(
                            px_bounds,
                            r_px,
                            off_px,
                            blur_px,
                            blur_reach,
                            *shape,
                            color_rgba,
                            resolved_clip,
                            target_extent,
                            damage_cull,
                        )
                    {
                        continue;
                    }
                    let _ = self.pipelines.ensure_lazy(device, LazyKind::ShadowSdf);
                    let sc = match resolved_clip {
                        ResolvedClip::Rounded(rect, radii, shape, _) => ShaderClip { rect, radii, shape },
                        _ => ShaderClip::UNCLIPPED,
                    };
                    let (cutout_rect, cutout_radii, cutout_shape) = match cutout {
                        Some(c) => {
                            let cw = surface_pixels(&tx.transforms, *transform, c.rect, scale);
                            let cr = c.radii.scale(r_scale).0;
                            (cw.to_array(), cr, c.shape)
                        }
                        None => ([0.0, 0.0, -1.0, -1.0], [0.0; 4], ShapeKind::Squircle),
                    };
                    let hole_rect =
                        hollow_interior_rect(px_bounds, r_px, 0.0, *shape, curve, 4.0, 64.0)
                            .unwrap_or([0.0; 4]);
                    let start = self.shadows.len() as u32;
                    self.shadows.push(ShadowInstance {
                        bounds: px_bounds.to_array(),
                        radii: r_px,
                        color: color_rgba,
                        clip_rect: sc.rect,
                        clip_radii: sc.radii,
                        clip_shape: sc.shape_vec(),
                        params: [
                            off_px[0],
                            off_px[1],
                            blur_px,
                            shape_param(*shape),
                        ],
                        hole_rect,
                        outer_rect: [
                            shadow_rect_f.x,
                            shadow_rect_f.y,
                            shadow_rect_f.max_x(),
                            shadow_rect_f.max_y(),
                        ],
                        cutout_rect,
                        cutout_radii,
                        extra: [
                            spread_px,
                            shape_param(cutout_shape),
                            0.0,
                            0.0,
                        ],
                    });
                    self.push_batch(PipelineKind::ShadowSdf, 0, start, 1, px_rect);
                }

                DrawCmd::GlassPath { rect, origin, path, tint, contrast, transform, clip, effect, .. } => {
                    let opacity = tx.effects.effective_opacity(*effect);
                    let punch_overlap = main_pass.then(|| self.punch_overlap(cmd_idx)).flatten();
                    let (punch_strength, tint) = if contrast.is_some() { (opacity * tint[3], [0.0; 4]) } else { (opacity, *tint) };
                    if opacity <= 0.0 || (tint[3] <= 0.0 && (punch_overlap.is_none() || punch_strength <= 0.0)) { continue; }
                    let world = device_rect(&tx.transforms, *transform, *rect, scale).scale(scale);
                    let Some((sc, visible)) = self.prepare_item_clip(
                        cmd_idx, *clip, world, world.expand(1.), target_extent, damage_cull) else { continue };
                    let origin = device_rect(&tx.transforms, *transform, Rect::new(origin[0], origin[1], 0., 0.), scale).scale(scale);
                    let factors = tx.transforms.world_scale(*transform).map(|v| v * scale);
                    if let Some(overlap) = punch_overlap.filter(|_| punch_strength > 0.0) {
                        let punch_vis = visible.intersect(overlap.expand(1.5).to_pixel_rect(1.0, target_extent));
                        self.emit_path_quad_spans(device, path, punch_vis, [origin.x, origin.y], factors, [0.0; 3], punch_strength, sc, QuadBlend::Punch { tint: tint[3] });
                        if tint[3] <= 0.0 { continue; }
                    }
                    self.emit_path_quad_spans(device, path, visible, [origin.x, origin.y], factors, [tint[0], tint[1], tint[2]], tint[3] * opacity, sc, QuadBlend::Normal);
                }
                DrawCmd::GlassPanel { rect, radii, shape, tint, border_color, border_width, contrast, transform, clip, effect, .. } => {
                    let opacity = tx.effects.effective_opacity(*effect);
                    if opacity <= 0.0 { continue; }
                    let px_bounds = surface_pixels(&tx.transforms, *transform, *rect, scale);
                    let resolved_clip = resolve_cached_clip(&self.resolved_clips, *clip, px_bounds);
                    if matches!(resolved_clip, ResolvedClip::Culled) { continue; }
                    let r_px = radii.scale(avg_world_scale(&tx.transforms, *transform, scale)).0;
                    let bw_px = scaled_thickness(&tx.transforms, *transform, *border_width, scale);
                    let has_neg = radii.has_negative();
                    let punch_overlap = main_pass.then(|| self.punch_overlap(cmd_idx)).flatten();
                    let (punch_strength, tint) = if contrast.is_some() { (opacity * tint[3], [0.0; 4]) } else { (opacity, *tint) };
                    if let Some(overlap) = punch_overlap.filter(|_| punch_strength > 0.0 && !px_bounds.is_empty()) {
                        if has_neg {
                            self.emit_signed_concave(device, cmd_idx, *clip, px_bounds, px_bounds.expand(1.5),
                                r_px, 0.0, *shape, [0.0, 0.0, 0.0, punch_strength], [0.0; 4], target_extent, damage_cull, QuadBlend::Punch { tint: tint[3] });
                        } else {
                            let ov = overlap.expand(1.5);
                            let _ = self.pipelines.ensure_lazy(device, LazyKind::QuadSdfReplace);
                            let ov_box = [ov.x.floor(), ov.y.floor(), ov.max_x().ceil(), ov.max_y().ceil()];
                            self.emit_quad_cmd(cmd_idx, px_bounds, r_px, 0.0, *shape, [0.0, 0.0, 0.0, punch_strength],
                                [0.0; 4], resolved_clip, target_extent, damage_cull, QuadBlend::Punch { tint: tint[3] }, Some(ov_box));
                        }
                    }
                    let fill_rgba = scale_alpha(tint, opacity);
                    let border_rgba = scale_alpha(*border_color, opacity);
                    let has_fill = fill_rgba[3] > 0.0;
                    let has_border = bw_px > 0.0 && border_rgba[3] > 0.0;
                    if !has_fill && !has_border { continue; }
                    if has_neg {
                        if !px_bounds.is_empty() {
                            self.emit_signed_concave(device, cmd_idx, *clip, px_bounds, px_bounds.expand(1.5),
                                r_px, bw_px.max(0.0), *shape, fill_rgba, border_rgba, target_extent, damage_cull, QuadBlend::Normal);
                        }
                    } else {
                        self.emit_quad_cmd(cmd_idx, px_bounds, r_px, bw_px, *shape, fill_rgba, border_rgba,
                            resolved_clip, target_extent, damage_cull, QuadBlend::Normal, None);
                    }
                }

                DrawCmd::FillQuad(fill) => {
                    let opacity = tx.effects.effective_opacity(fill.effect);
                    let px_bounds = surface_pixels(&tx.transforms, fill.transform, fill.rect, scale);
                    if opacity <= 0.0 || px_bounds.is_empty() { continue; }
                    let Some((sc, px_rect)) =
                        self.prepare_item_clip(cmd_idx, fill.clip, px_bounds, px_bounds.expand(1.5), target_extent, damage_cull)
                    else { continue };
                    let r_scale = avg_world_scale(&tx.transforms, fill.transform, scale);
                    let (kind, stop_count, fill_params, stop_offsets_0, stop_offsets_1, stop_colors) = match fill.fill {
                        FillStyle::Linear { start, end, stops } => {
                            let (o0, o1, cols) = pack_gradient_stops(stops.as_slice(), opacity);
                            let fp = [
                                px_bounds.x + start[0] * px_bounds.width,
                                px_bounds.y + start[1] * px_bounds.height,
                                px_bounds.x + end[0] * px_bounds.width,
                                px_bounds.y + end[1] * px_bounds.height,
                            ];
                            (0.0, stops.len() as f32, fp, o0, o1, cols)
                        }
                        FillStyle::Radial { center, radius, stops } => {
                            let (o0, o1, cols) = pack_gradient_stops(stops.as_slice(), opacity);
                            let fp = [
                                px_bounds.x + center[0] * px_bounds.width,
                                px_bounds.y + center[1] * px_bounds.height,
                                radius.max(0.0) * px_bounds.width.min(px_bounds.height),
                                0.0,
                            ];
                            (1.0, stops.len() as f32, fp, o0, o1, cols)
                        }
                        FillStyle::Checker { tile_size, color_a, color_b } => {
                            let mut cols = [[0.0; 4]; 8];
                            cols[0] = scale_alpha(color_a, opacity);
                            cols[1] = scale_alpha(color_b, opacity);
                            (2.0, 2.0, [(tile_size.max(1.0) * r_scale).max(1.0), 0.0, 0.0, 0.0], [0.0; 4], [0.0; 4], cols)
                        }
                    };
                    let _ = self.pipelines.ensure_lazy(device, LazyKind::Fill);
                    let start = self.fills.push_one(FillInstance {
                        bounds: px_bounds.to_array(),
                        radii: fill.radii.scale(r_scale).0,
                        clip_rect: sc.rect,
                        clip_radii: sc.radii,
                        clip_shape: sc.shape_vec(),
                        border_color: scale_alpha(fill.border_color, opacity),
                        fill_params,
                        params: [kind, stop_count, scaled_thickness(&tx.transforms, fill.transform, fill.border_width, scale), shape_param(fill.shape)],
                        stop_offsets_0,
                        stop_offsets_1,
                        stop_colors,
                    });
                    self.push_batch(PipelineKind::Fill, 0, start, 1, px_rect);
                }

                DrawCmd::StrokeQuad { rect, radii, shape, color, width, offset, align, transform, clip, effect } => {
                    let color_rgba = scale_alpha(*color, tx.effects.effective_opacity(*effect));
                    let px_bounds = surface_pixels(&tx.transforms, *transform, *rect, scale);
                    if color_rgba[3] <= 0.0 || *width <= 0.0 || px_bounds.is_empty() { continue; }
                    let r_scale = avg_world_scale(&tx.transforms, *transform, scale);
                    let (w_px, off_px) = (scaled_thickness(&tx.transforms, *transform, *width, scale), *offset * r_scale);
                    let (d_lo, d_hi) = match align {
                        StrokeAlign::Inside => (off_px - w_px, off_px),
                        StrokeAlign::Center => (off_px - w_px * 0.5, off_px + w_px * 0.5),
                        StrokeAlign::Outside => (off_px, off_px + w_px),
                    };
                    let outer_rect = px_bounds.expand(d_hi.max(0.0) + 1.5);
                    let Some((sc, px_rect)) =
                        self.prepare_item_clip(cmd_idx, *clip, outer_rect, outer_rect, target_extent, damage_cull)
                    else { continue };
                    let _ = self.pipelines.ensure_lazy(device, LazyKind::Stroke);
                    let start = self.strokes.push_one(StrokeInstance {
                        bounds: px_bounds.to_array(),
                        radii: radii.scale(r_scale).0,
                        color: color_rgba,
                        clip_rect: sc.rect,
                        clip_radii: sc.radii,
                        clip_shape: sc.shape_vec(),
                        params: [d_lo, d_hi, shape_param(*shape), 0.0],
                    });
                    self.push_batch(PipelineKind::Stroke, 0, start, 1, px_rect);
                }

                DrawCmd::RingArc {
                    center,
                    radius,
                    thickness,
                    start_angle,
                    sweep_angle,
                    round_caps,
                    align,
                    color,
                    transform,
                    clip,
                    effect,
                }
                | DrawCmd::GlassArc {
                    center,
                    radius,
                    thickness,
                    start_angle,
                    sweep_angle,
                    round_caps,
                    align,
                    tint: color,
                    transform,
                    clip,
                    effect,
                    ..
                } => {
                    let is_glass_arc = matches!(cmd, DrawCmd::GlassArc { .. });
                    let opacity = tx.effects.effective_opacity(*effect);
                    let (punch_strength, color_rgba) = match cmd {
                        DrawCmd::GlassArc { contrast: Some(_), .. } => (opacity * color[3], [0.0; 4]),
                        _ => (opacity, scale_alpha(*color, opacity)),
                    };
                    let punch_overlap = (main_pass && is_glass_arc && punch_strength > 0.0)
                        .then(|| self.punch_overlap(cmd_idx)).flatten();
                    if opacity <= 0.0
                        || (color_rgba[3] <= 0.0 && punch_overlap.is_none())
                        || *thickness <= 0.0
                        || sweep_angle.abs() <= 1e-6
                    {
                        continue;
                    }
                    let (off, wscale) = (
                        device_offset(&tx.transforms, *transform, scale),
                        tx.transforms.world_scale(*transform),
                    );
                    let (cx, cy) = (
                        (center[0] * wscale[0] + off[0]) * scale,
                        (center[1] * wscale[1] + off[1]) * scale,
                    );
                    let r_scale = avg_world_scale(&tx.transforms, *transform, scale);
                    let (r_px, t_px) = (radius.max(0.0) * r_scale, thickness.max(0.0) * r_scale);
                    let (r_inner, r_outer) = match align {
                        StrokeAlign::Inside => ((r_px - t_px).max(0.0), r_px),
                        StrokeAlign::Center => ((r_px - t_px * 0.5).max(0.0), r_px + t_px * 0.5),
                        StrokeAlign::Outside => (r_px, r_px + t_px),
                    };
                    if r_outer <= r_inner {
                        continue;
                    }
                    let span = r_outer + 1.5;
                    let outer_rect = Rect::new(cx - span, cy - span, span * 2.0, span * 2.0);
                    let Some((sc, px_rect)) = self.prepare_item_clip(
                        cmd_idx,
                        *clip,
                        outer_rect,
                        outer_rect,
                        target_extent,
                        damage_cull,
                    ) else {
                        continue;
                    };
                    let mid_angle = *start_angle + *sweep_angle * 0.5;
                    let half_sweep = (sweep_angle.abs() * 0.5).min(std::f32::consts::PI);
                    let arc_bounds = [cx, cy, (r_inner + r_outer) * 0.5, (r_outer - r_inner) * 0.5];
                    let arc_radii = [mid_angle.cos(), mid_angle.sin(), half_sweep.cos(), half_sweep.sin()];
                    let full_circle = f32::from(sweep_angle.abs() >= std::f32::consts::TAU - 1e-4);
                    if punch_overlap.is_some() {
                        let _ = self.pipelines.ensure_lazy(device, LazyKind::StrokeReplace);
                        let start = self.strokes.push_one(StrokeInstance {
                            bounds: arc_bounds,
                            radii: arc_radii,
                            color: [0.0, 0.0, 0.0, punch_strength],
                            clip_rect: sc.rect,
                            clip_radii: sc.radii,
                            clip_shape: sc.shape_vec(),
                            params: [full_circle, f32::from(*round_caps), 0.0, 1.0],
                        });
                        self.push_batch(PipelineKind::StrokeReplace, 0, start, 1, px_rect);
                        if color_rgba[3] <= 0.0 { continue; }
                    }
                    let _ = self.pipelines.ensure_lazy(device, LazyKind::Stroke);
                    let start = self.strokes.push_one(StrokeInstance {
                        bounds: arc_bounds,
                        radii: arc_radii,
                        color: color_rgba,
                        clip_rect: sc.rect,
                        clip_radii: sc.radii,
                        clip_shape: sc.shape_vec(),
                        params: [full_circle, f32::from(*round_caps), 0.0, 1.0],
                    });
                    self.push_batch(PipelineKind::Stroke, 0, start, 1, px_rect);
                }

                DrawCmd::GlassRail { .. } => {}

                DrawCmd::ConcaveFillet { rect, radii, shape, fill, border_color, border_width, transform, clip, effect } => {
                    let opacity = tx.effects.effective_opacity(*effect);
                    let (fill_rgba, border_rgba) = (scale_alpha(*fill, opacity), scale_alpha(*border_color, opacity));
                    let r_scale = avg_world_scale(&tx.transforms, *transform, scale);
                    let bw_px = scaled_thickness(&tx.transforms, *transform, *border_width, scale);
                    let px_bounds = surface_pixels(&tx.transforms, *transform, *rect, scale);
                    if opacity <= 0.0 || (fill_rgba[3] <= 0.0 && (bw_px <= 0.0 || border_rgba[3] <= 0.0)) || px_bounds.is_empty() {
                        continue;
                    }
                    let Some((sc, px_rect)) =
                        self.prepare_item_clip(cmd_idx, *clip, px_bounds, px_bounds.expand(1.5), target_extent, damage_cull)
                    else { continue };
                    let _ = self.pipelines.ensure_lazy(device, LazyKind::Concave);
                    let start = self.concaves.push_one(ConcaveInstance {
                        bounds: px_bounds.to_array(),
                        radii: radii.scale(r_scale).0,
                        fill: fill_rgba,
                        border_color: border_rgba,
                        clip_rect: sc.rect,
                        clip_radii: sc.radii,
                        clip_shape: sc.shape_vec(),
                        params: [bw_px, shape_param(*shape), 0.0, 0.0],
                    });
                    self.push_batch(PipelineKind::Concave, 0, start, 1, px_rect);
                }

                DrawCmd::Polyline { vertices, closed, transform, clip, effect } => {
                    let opacity = tx.effects.effective_opacity(*effect);
                    if opacity <= 0.0 || vertices.is_empty() { continue; }
                    let (off, wscale) = (device_offset(&tx.transforms, *transform, scale), tx.transforms.world_scale(*transform));
                    let r_scale = avg_world_scale(&tx.transforms, *transform, scale);
                    let map_v = |v: ctk_scene::PolylineVertex| {
                        let p = [(v.pos[0] * wscale[0] + off[0]) * scale, (v.pos[1] * wscale[1] + off[1]) * scale];
                        (p, v.width.max(0.0) * 0.5 * r_scale, scale_alpha(v.color, opacity),
                            v.cubic_cap_depth.map_or(-1.0, |depth| depth * r_scale))
                    };
                    let group_bounds = vertices.iter().fold(Rect::ZERO, |b, &v| {
                        let (p, _, _, _) = map_v(v);
                        let pad = v.bounds_radius() * r_scale + 1.5;
                        b.union(Rect::new(p[0] - pad, p[1] - pad, pad * 2.0, pad * 2.0))
                    });
                    let Some((sc, px_rect)) =
                        self.prepare_item_clip(cmd_idx, *clip, group_bounds, group_bounds, target_extent, damage_cull)
                    else { continue };
                    let _ = self.pipelines.ensure_lazy(device, LazyKind::Polyline);
                    let start = self.capsules.len() as u32;
                    let mut push_seg = |i0: usize, i1: usize| {
                        let ((pa, ra, ca, da), (pb, rb, cb, db)) = (map_v(vertices[i0]), map_v(vertices[i1]));
                        if (ra <= 0.0 && rb <= 0.0) || (ca[3] <= 0.0 && cb[3] <= 0.0) { return; }
                        self.capsules.push(CapsuleInstance {
                            endpoints: [pa[0], pa[1], pb[0], pb[1]],
                            radii: [ra, rb, da, db],
                            color_a: ca,
                            color_b: cb,
                            clip_rect: sc.rect,
                            clip_radii: sc.radii,
                            clip_shape: sc.shape_vec(),
                        });
                    };
                    if vertices.len() == 1 {
                        push_seg(0, 0);
                    } else {
                        for i in 0..vertices.len() - 1 { push_seg(i, i + 1); }
                        if *closed && vertices.len() >= 3 { push_seg(vertices.len() - 1, 0); }
                    }
                    let count = self.capsules.len() as u32 - start;
                    if count > 0 { self.push_batch(PipelineKind::Polyline, 0, start, count, px_rect); }
                }

                DrawCmd::TextRun(run) => {
                    let opacity = tx.effects.effective_opacity(run.effect);
                    let wscale = tx.transforms.world_scale(run.transform);
                    if opacity <= 0.0 || run.text.is_empty() || wscale[0] <= 0.0 || wscale[1] <= 0.0 {
                        continue;
                    }
                    let scaled = wscale != [1.0, 1.0];
                    let world = device_rect(&tx.transforms, run.transform, run.rect, scale);
                    let layout_px = world.scale(scale);
                    let run_px = run.rotation.bounds(layout_px);
                    let run_clip = resolve_cached_clip(&self.resolved_clips, run.clip, run_px);
                    if matches!(run_clip, ResolvedClip::Culled) {
                        continue;
                    }
                    if let Some(cull) = damage_cull {
                        let approx = run_px
                            .expand(run.font_size.max(8.0) * scale * wscale[0].max(wscale[1]))
                            .to_pixel_rect(1.0, target_extent);
                        if approx.intersect(cull).is_empty() {
                            continue;
                        }
                    }
                    let shaped = self.glyph_atlas.shape_text_run(run, scale);
                    let rest_h_px = run.rect.height * scale;
                    let rest_baseline_shift = match run.baseline {
                        ctk_scene::TextBaseline::Natural => 0.,
                        ctk_scene::TextBaseline::ControlCenter if rest_h_px > 0.0 && rest_h_px.is_finite() => {
                            shaped.control_shift_px + (rest_h_px - shaped.block_px) * 0.5
                        }
                        ctk_scene::TextBaseline::ControlCenter => shaped.control_shift_px,
                        ctk_scene::TextBaseline::FromTop(offset) => offset * scale - shaped.baseline_px,
                    };
                    let origin_px = [layout_px.x, layout_px.y + rest_baseline_shift * wscale[1]];
                    let glyphs = shaped.glyphs.clone();
                    let pivot = [layout_px.x + layout_px.width * 0.5, layout_px.y + layout_px.height * 0.5];
                    let run_unclipped = matches!(run_clip, ResolvedClip::Unclipped);
                    let start = self.glyphs.len() as u32;
                    let mut group_bounds = Rect::ZERO;
                    for sg in glyphs {
                        let pen = run.rotation.about([origin_px[0] + sg.x_px * wscale[0], origin_px[1] + sg.y_px * wscale[1]], pivot);
                        let Some((mut rect, cached, rotation)) = (if scaled {
                            self.glyph_atlas.scaled_glyph(queue, sg.font_id, sg.glyph_id, sg.size_px, pen, wscale, run.rotation)
                        } else {
                            self.glyph_atlas.placed_glyph(queue, sg.font_id, sg.glyph_id, sg.size_px, pen, run.rotation)
                        }) else { continue };
                        let mut uv = cached.uv;
                        let ink = rotation.bounds(rect);
                        let clip = if run_unclipped { ResolvedClip::Unclipped } else {
                            resolve_cached_clip(&self.resolved_clips, run.clip, ink)
                        };
                        let Some(sc) = clip.atlas(rotation, &mut rect, &mut uv) else { continue };
                        let [cos_delta, sin] = rotation.shader_basis();
                        self.glyphs.push(GlyphInstance {
                            bounds: rect.to_array(),
                            uv,
                            color: [
                                run.color[0],
                                run.color[1],
                                run.color[2],
                                run.color[3] * opacity,
                            ],
                            clip_rect: sc.rect,
                            clip_radii: sc.radii,
                            clip_shape: sc.shape_vec(),
                            params: [if cached.is_color { 1.0 } else { 0.0 }, cos_delta, sin, 0.0],
                        });
                        group_bounds = group_bounds.union(if rotation == ctk_scene::Rotation::IDENTITY { rect } else { ink });
                    }
                    let count = self.glyphs.len() as u32 - start;
                    if count > 0 {
                        let px_rect = group_bounds.to_pixel_rect(1.0, target_extent);
                        self.push_batch(PipelineKind::Glyph, 0, start, count, px_rect);
                    }
                }

                DrawCmd::GlyphRun {
                    glyphs,
                    color,
                    transform,
                    clip,
                    effect,
                } => {
                    let opacity = tx.effects.effective_opacity(*effect);
                    if opacity <= 0.0 || glyphs.is_empty() {
                        continue;
                    }
                    let offset = device_offset(&tx.transforms, *transform, scale);
                    let wscale = tx.transforms.world_scale(*transform);
                    if wscale[0] <= 0.0 || wscale[1] <= 0.0 {
                        continue;
                    }
                    let scaled = wscale != [1.0, 1.0];
                    let Some(sc) = resolve_cached_clip(
                        &self.resolved_clips,
                        *clip,
                        Rect::new(0.0, 0.0, f32::MAX, f32::MAX),
                    )
                    .to_shader_clip() else {
                        continue;
                    };
                    let start = self.glyphs.len() as u32;
                    let mut group_bounds = Rect::ZERO;
                    for g in glyphs {
                        let abs_x = (g.x * wscale[0] + offset[0]) * scale;
                        let abs_y = (g.y * wscale[1] + offset[1]) * scale;
                        let Some((glyph, cached, _)) = (if scaled {
                            self.glyph_atlas.scaled_glyph(queue, g.font_index, g.glyph_id, g.size_px * scale,
                                [abs_x, abs_y], wscale, ctk_scene::Rotation::IDENTITY)
                        } else {
                            self.glyph_atlas.placed_glyph(queue, g.font_index, g.glyph_id, g.size_px * scale,
                                [abs_x, abs_y], ctk_scene::Rotation::IDENTITY)
                        }) else { continue };
                        self.glyphs.push(GlyphInstance {
                            bounds: glyph.to_array(),
                            uv: cached.uv,
                            color: [color[0], color[1], color[2], color[3] * opacity],
                            clip_rect: sc.rect,
                            clip_radii: sc.radii,
                            clip_shape: sc.shape_vec(),
                            params: [
                                if cached.is_color || g.is_color {
                                    1.0
                                } else {
                                    0.0
                                },
                                0.0,
                                0.0,
                                0.0,
                            ],
                        });
                        group_bounds = group_bounds.union(glyph);
                    }
                    let count = self.glyphs.len() as u32 - start;
                    if count > 0 {
                        let px_rect = group_bounds.to_pixel_rect(1.0, target_extent);
                        self.push_batch(PipelineKind::Glyph, 0, start, count, px_rect);
                    }
                }

                DrawCmd::Icon {
                    rect,
                    rotation,
                    icon,
                    tint,
                    transform,
                    clip,
                    effect,
                } => {
                    let opacity = tx.effects.effective_opacity(*effect);
                    if opacity <= 0.0 {
                        continue;
                    }
                    let world = device_rect(&tx.transforms, *transform, *rect, scale);
                    let mut px_bounds = world.scale(scale);
                    let ink = rotation.bounds(px_bounds);
                    let resolved_clip = resolve_cached_clip(&self.resolved_clips, *clip, ink);
                    if matches!(resolved_clip, ResolvedClip::Culled) {
                        continue;
                    }
                    let px_rect = ink.to_pixel_rect(1.0, target_extent);
                    if let Some(cull) = damage_cull
                        && px_rect.intersect(cull).is_empty()
                    {
                        continue;
                    }
                    let wscale = tx.transforms.world_scale(*transform);
                    let icon_px = if wscale != [1.0, 1.0] {
                        (rect.width.max(rect.height) * scale).round().max(1.0) as u32
                    } else {
                        px_bounds.width.max(px_bounds.height).round().max(1.0) as u32
                    };
                    let Some((entry, inked)) = self.icon_atlas.get_or_rasterize(device, queue, *icon, icon_px, *tint) else {
                        continue;
                    };
                    if entry.texture_id != 0 {
                        self.sync_large_icons(Some(device));
                    }
                    let tint = if inked { &[1.0, 1.0, 1.0, tint[3]] } else { tint };
                    let mut uv = entry.uv;
                    let Some(sc) = resolved_clip.atlas(*rotation, &mut px_bounds, &mut uv) else { continue };
                    let [cos_delta, sin] = rotation.shader_basis();
                    let start = self.images.len() as u32;
                    self.images.push(ImageInstance {
                        rotation: [cos_delta, sin, 0., 0.],
                        bounds: px_bounds.to_array(),
                        uv,
                        tint: [tint[0], tint[1], tint[2], tint[3] * opacity],
                        radii: [0.0; 4],
                        clip_rect: sc.rect,
                        clip_radii: sc.radii,
                        clip_shape: sc.shape_vec(),
                    });
                    self.push_batch(PipelineKind::Image, entry.texture_id, start, 1, px_rect);
                }

                DrawCmd::Image {
                    rect,
                    rotation,
                    uv,
                    texture_id,
                    tint,
                    radii,
                    cutout,
                    transform,
                    clip,
                    effect,
                } => {
                    let opacity = tx.effects.effective_opacity(*effect);
                    if opacity <= 0.0 {
                        continue;
                    }
                    let world = device_rect(&tx.transforms, *transform, *rect, scale);
                    let px_bounds = world.scale(scale);
                    let ink = if *rotation == ctk_scene::Rotation::IDENTITY { px_bounds } else { rotation.bounds(px_bounds.expand(1.0)) };
                    let resolved_clip = resolve_cached_clip(&self.resolved_clips, *clip, ink);
                    if matches!(resolved_clip, ResolvedClip::Culled) {
                        continue;
                    }
                    let px_rect = ink.to_pixel_rect(1.0, target_extent);
                    if let Some(cull) = damage_cull
                        && px_rect.intersect(cull).is_empty()
                    {
                        continue;
                    }
                    let r_scale = avg_world_scale(&tx.transforms, *transform, scale);
                    let Some(sc) = resolved_clip.to_shader_clip() else {
                        continue;
                    };
                    let [cos_delta, sin] = rotation.shader_basis();
                    let start = self.images.len() as u32;
                    self.images.push(ImageInstance {
                        rotation: [cos_delta, sin, if *cutout { 1. } else { 0. }, 0.],
                        bounds: px_bounds.to_array(),
                        uv: *uv,
                        tint: [tint[0], tint[1], tint[2], tint[3] * opacity],
                        radii: radii.scale(r_scale).0,
                        clip_rect: sc.rect,
                        clip_radii: sc.radii,
                        clip_shape: sc.shape_vec(),
                    });
                    self.push_batch(PipelineKind::Image, *texture_id, start, 1, px_rect);
                }

                DrawCmd::Custom(draw) => {
                    let opacity = tx.effects.effective_opacity(draw.effect);
                    if opacity <= 0.0 || !self.custom_nodes.contains_key(&draw.node) {
                        continue;
                    }
                    let world = device_rect(&tx.transforms, draw.transform, draw.rect, scale);
                    let px_bounds = world.scale(scale);
                    let resolved_clip =
                        resolve_cached_clip(&self.resolved_clips, draw.clip, px_bounds);
                    if matches!(resolved_clip, ResolvedClip::Culled) {
                        continue;
                    }
                    let px_rect = world.expand(1.5).to_pixel_rect(scale, target_extent);
                    if px_rect.is_empty() {
                        continue;
                    }
                    let wscale = tx.transforms.world_scale(draw.transform);
                    let r_scale = avg_world_scale(&tx.transforms, draw.transform, scale);
                    let rest_px = draw.rect.scale(scale);
                    let cw = rest_px.width.ceil().max(1.0) as u32 + 2;
                    let ch = rest_px.height.ceil().max(1.0) as u32 + 2;
                    let cache_key = draw
                        .cache_key
                        .filter(|_| cw <= 1024 && ch <= 1024)
                        .map(|content_key| CustomCacheKey {
                            working_space: self.working_space,
                            node: draw.node,
                            group: draw.cache_group,
                            width_bits: f32_key(rest_px.width),
                            height_bits: f32_key(rest_px.height),
                            scale_bits: f32_key(scale),
                            content_key,
                        });
                    if let Some(cull) = damage_cull
                        && px_rect.intersect(cull).is_empty()
                    {
                        if let Some(key) = cache_key {
                            self.touch_cached_custom(key, draw.params, &draw.extra);
                        }
                        continue;
                    }
                    if is_fully_occluded(
                        [
                            px_rect.x as f32,
                            px_rect.y as f32,
                            px_rect.max_x() as f32,
                            px_rect.max_y() as f32,
                        ],
                        cmd_idx,
                        &self.occluders,
                    ) {
                        continue;
                    }
                    let Some(sc) = resolved_clip.to_shader_clip() else {
                        continue;
                    };
                    if let Some(key) = cache_key
                        && let Some(handle) = self.acquire_cached_custom(
                            device,
                            key,
                            cw,
                            ch,
                            rest_px,
                            scale,
                            draw,
                            frame_allocs,
                        )
                    {
                        self.emit_cached_layer_blit(
                            handle,
                            Rect::new(px_bounds.x - wscale[0], px_bounds.y - wscale[1], cw as f32 * wscale[0], ch as f32 * wscale[1]),
                            [cw, ch],
                            opacity,
                            sc,
                            px_rect,
                        );
                        continue;
                    }

                    let info = custom_render_info(&self.pipelines);
                    let spec = CustomDrawSpec {
                        px_bounds,
                        scale: r_scale,
                        opacity,
                        clip_rect: sc.rect,
                        clip_radii: sc.radii,
                        clip_shape: sc.shape,
                        cmd: draw,
                    };
                    if let Some(node) = self.custom_nodes.get_mut(&draw.node) {
                        let start = node.prepare_direct(device, &info, &spec);
                        if !self.custom_direct_nodes.contains(&draw.node) {
                            self.custom_direct_nodes.push(draw.node);
                        }
                        self.push_batch(
                            PipelineKind::CustomDirect(draw.node),
                            0,
                            start,
                            1,
                            px_rect,
                        );
                    }
                }
            }
        }

        for blit in pending_blits {
            self.emit_layer_blit(blit, tx, target_extent, damage_cull);
        }
    }

    fn upload_scene(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, frame_allocs: &mut u64) {
        self.flush_pending_bakes(device, queue, frame_allocs);

        self.quads.clear_sorted();
        self.shadows.clear_sorted();
        self.fills.clear_sorted();
        self.strokes.clear_sorted();
        self.concaves.clear_sorted();
        self.capsules.clear_sorted();
        self.glyphs.clear_sorted();
        self.images.clear_sorted();

        for idx in 0..self.merged_batch_count {
            let batch = &self.merged_batches[idx];
            let (start, count) = match batch.pipeline {
                PipelineKind::QuadSdf
                | PipelineKind::QuadSdfReplace
                | PipelineKind::QuadHollow
                | PipelineKind::QuadHollowReplace
                | PipelineKind::QuadSolid
                | PipelineKind::QuadSolidOpaque => {
                    self.quads.compact(&batch.slices)
                }
                PipelineKind::ShadowSdf => self.shadows.compact(&batch.slices),
                PipelineKind::Fill => self.fills.compact(&batch.slices),
                PipelineKind::Stroke | PipelineKind::StrokeReplace => self.strokes.compact(&batch.slices),
                PipelineKind::Concave | PipelineKind::ConcaveReplace => self.concaves.compact(&batch.slices),
                PipelineKind::Polyline => self.capsules.compact(&batch.slices),
                PipelineKind::Glyph | PipelineKind::ShadowBlit => self.glyphs.compact(&batch.slices),
                PipelineKind::Image | PipelineKind::CachedLayer => self.images.compact(&batch.slices),
                PipelineKind::CustomDirect(node_id) => {
                    self.custom_slice_scratch.clear();
                    self.custom_slice_scratch.extend(batch.slices.iter().map(|s| (s.start, s.count)));
                    self.custom_nodes.get_mut(&node_id).map_or((0, 0), |n| n.compact_direct(&self.custom_slice_scratch))
                }
            };
            if count > 0 {
                self.batches.push(DrawBatch { pipeline: batch.pipeline, texture_id: batch.texture_id, start, count, bounds: batch.bounds });
            }
        }

        let sl = &self.pipelines.storage_layout;
        self.quads.upload(device, queue, sl, frame_allocs);
        self.shadows.upload(device, queue, sl, frame_allocs);
        self.fills.upload(device, queue, &self.pipelines.vertex_frag_storage_layout, frame_allocs);
        self.strokes.upload(device, queue, sl, frame_allocs);
        self.concaves.upload(device, queue, sl, frame_allocs);
        self.capsules.upload(device, queue, sl, frame_allocs);
        self.glyphs.upload(device, queue, sl, frame_allocs);
        self.images.upload(device, queue, sl, frame_allocs);
        if !self.custom_direct_nodes.is_empty() {
            let info = custom_render_info(&self.pipelines);
            for &node_id in &self.custom_direct_nodes {
                if let Some(node) = self.custom_nodes.get_mut(&node_id) {
                    node.upload_direct(device, queue, &info, frame_allocs);
                }
            }
            self.custom_direct_nodes.clear();
        }
    }

    pub(crate) fn encode_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: PassTarget<'_>,
        timestamps: Option<wgpu::RenderPassTimestampWrites<'_>>,
    ) -> u32 {
        let Some(eager) = self.pipelines.eager() else { return 0 };
        let PassTarget {
            view: target_view,
            redraw_rects,
            is_full,
        } = target;

        let mut damage_union = PixelRect::EMPTY;
        if !is_full {
            for rect in redraw_rects {
                damage_union = damage_union.union(*rect);
            }
        }
        #[allow(unused_mut)]
        let mut narrow_clear = false;
        #[cfg(any(target_os = "android", target_os = "linux"))]
        if !is_full && !damage_union.is_empty() {
            unsafe {
                if let Some(hal_view) = target_view.as_hal::<wgpu::hal::api::Vulkan>() {
                    hal_view.set_damage_render_area(Some([
                        damage_union.x,
                        damage_union.y,
                        damage_union.width,
                        damage_union.height,
                    ]));
                    narrow_clear = redraw_rects.len() == 1;
                }
            }
        }

        let load = if is_full || narrow_clear {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ui render pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: timestamps,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        let mut draw_calls = 0u32;

        for rect in redraw_rects {
            if rect.is_empty() {
                continue;
            }
            pass.set_scissor_rect(rect.x, rect.y, rect.width, rect.height);
            if !is_full && !narrow_clear {
                pass.set_pipeline(&eager.scissor_clear);
                pass.draw(0..3, 0..1);
                draw_calls += 1;
            }

            let mut active_pipeline: Option<u8> = None;
            let mut active_globals: u64 = u64::MAX;
            let mut active_texture: Option<(u8, u64)> = None;

            for batch in &self.batches {
                if !is_full && batch.bounds.intersect(*rect).is_empty() {
                    continue;
                }
                if let PipelineKind::CustomDirect(node_id) = batch.pipeline {
                    if let Some(node) = self.custom_nodes.get(&node_id) {
                        if active_globals != 0 {
                            pass.set_bind_group(0, &self.globals_bind_group, &[]);
                        }
                        node.draw_direct(&mut pass, batch.start, batch.count);
                        active_pipeline = None;
                        active_texture = None;
                        active_globals = u64::MAX;
                        draw_calls += 1;
                    }
                    continue;
                }
                let pipe_id = match batch.pipeline {
                    PipelineKind::QuadSdf | PipelineKind::QuadHollow => 0,
                    PipelineKind::QuadSolid => 1,
                    PipelineKind::QuadSolidOpaque => 2,
                    PipelineKind::ShadowSdf => 3,
                    PipelineKind::ShadowBlit => 4,
                    PipelineKind::Glyph => 7,
                    PipelineKind::Image | PipelineKind::CachedLayer => 8,
                    PipelineKind::Fill => 10,
                    PipelineKind::Stroke => 11,
                    PipelineKind::Concave => 12,
                    PipelineKind::Polyline => 13,
                    PipelineKind::QuadSdfReplace | PipelineKind::QuadHollowReplace => 15,
                    PipelineKind::ConcaveReplace => 16,
                    PipelineKind::StrokeReplace => 17,
                    PipelineKind::CustomDirect(_) => unreachable!(),
                };
                if active_pipeline != Some(pipe_id) {
                    let Some((pipeline, inst_bg, extra_bg)) = (match pipe_id {
                        0 => Some((&eager.quad_sdf, self.quads.bind_group(), None)),
                        1 => Some((&eager.quad_solid, self.quads.bind_group(), None)),
                        2 => Some((&eager.quad_solid_opaque, self.quads.bind_group(), None)),
                        3 => self.pipelines.lazy(LazyKind::ShadowSdf).map(|p| (p, self.shadows.bind_group(), None)),
                        4 => Some((&eager.glyph, self.glyphs.bind_group(), Some(&self.shadow_atlas_bind_group))),
                        7 => Some((&eager.glyph, self.glyphs.bind_group(), Some(&self.glyph_bind_group))),
                        8 => Some((&eager.image, self.images.bind_group(), None)),
                        10 => self.pipelines.lazy(LazyKind::Fill).map(|p| (p, self.fills.bind_group(), None)),
                        11 => self.pipelines.lazy(LazyKind::Stroke).map(|p| (p, self.strokes.bind_group(), None)),
                        12 => self.pipelines.lazy(LazyKind::Concave).map(|p| (p, self.concaves.bind_group(), None)),
                        13 => self.pipelines.lazy(LazyKind::Polyline).map(|p| (p, self.capsules.bind_group(), None)),
                        15 => self.pipelines.lazy(LazyKind::QuadSdfReplace).map(|p| (p, self.quads.bind_group(), None)),
                        16 => self.pipelines.lazy(LazyKind::ConcaveReplace).map(|p| (p, self.concaves.bind_group(), None)),
                        _ => self.pipelines.lazy(LazyKind::StrokeReplace).map(|p| (p, self.strokes.bind_group(), None)),
                    }) else {
                        continue;
                    };
                    active_pipeline = Some(pipe_id);
                    active_texture = None;
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(1, inst_bg, &[]);
                    if let Some(bg2) = extra_bg {
                        pass.set_bind_group(2, bg2, &[]);
                    }
                }
                if active_globals != 0 {
                    pass.set_bind_group(0, &self.globals_bind_group, &[]);
                    active_globals = 0;
                }

                if matches!(batch.pipeline, PipelineKind::Image | PipelineKind::CachedLayer) {
                    let is_cached = batch.pipeline == PipelineKind::CachedLayer;
                    let tex_key = (u8::from(is_cached), batch.texture_id);
                    if active_texture != Some(tex_key) {
                        let group = if is_cached {
                            self.layer_bind_groups
                                .get(&batch.texture_id)
                                .unwrap_or(&self.icon_bind_group)
                        } else if batch.texture_id == 0 {
                            &self.icon_bind_group
                        } else if let Some(ext) = self.external_textures.get(&batch.texture_id) {
                            ext
                        } else {
                            continue;
                        };
                        pass.set_bind_group(2, group, &[]);
                        active_texture = Some(tex_key);
                    }
                }

                let verts = match batch.pipeline {
                    PipelineKind::ShadowSdf
                    | PipelineKind::QuadHollow
                    | PipelineKind::QuadHollowReplace => 0..24,
                    _ => 0..6,
                };
                pass.draw(verts, batch.start..batch.start + batch.count);
                draw_calls += 1;
            }
            if self.window_clip_px[2] > 0.0
                && (is_full || window_corners_intersect(self.window_clip_px, *rect))
            {
                pass.set_pipeline(&eager.window_corner_mask);
                pass.set_bind_group(0, &self.globals_bind_group, &[]);
                pass.draw(0..24, 0..1);
                draw_calls += 1;
            }
        }

        draw_calls
    }
}

fn scale_alpha(c: [f32; 4], opacity: f32) -> [f32; 4] {
    [c[0], c[1], c[2], c[3] * opacity]
}

const LINE_MAX_PX: f32 = 4.0;

fn motion_shift(transforms: &ctk_scene::TransformTree, id: ctk_scene::TransformId, scale: f32) -> Option<[f32; 2]> {
    if transforms.world_scale(id) != [1.0, 1.0] {
        return None;
    }
    if !transforms.is_moving(id) {
        return Some([0.0; 2]);
    }
    let mut root = id;
    for _ in 0..transforms.len() {
        match transforms.get(root).and_then(|node| node.parent).filter(|&parent| parent != root && transforms.is_moving(parent)) {
            Some(parent) => root = parent,
            None => break,
        }
    }
    (transforms.world_scale(root) == [1.0, 1.0]).then(|| transforms.world_offset(root).map(|v| (v * scale).round() - v * scale))
}

pub(crate) fn device_offset(transforms: &ctk_scene::TransformTree, id: ctk_scene::TransformId, scale: f32) -> [f32; 2] {
    let [dx, dy] = motion_shift(transforms, id, scale).unwrap_or_default();
    let [x, y] = transforms.world_offset(id);
    [x + dx / scale, y + dy / scale]
}

pub(crate) fn device_rect(transforms: &ctk_scene::TransformTree, id: ctk_scene::TransformId, rect: Rect, scale: f32) -> Rect {
    let [dx, dy] = motion_shift(transforms, id, scale).unwrap_or_default();
    transforms.transform_rect(id, rect).translate(dx / scale, dy / scale)
}

fn device_pixels(transforms: &ctk_scene::TransformTree, id: ctk_scene::TransformId, pixels: Rect, scale: f32) -> Rect {
    match motion_shift(transforms, id, scale) {
        Some([dx, dy]) => snap_to_pixel_grid(pixels.translate(dx, dy)),
        None => pixels,
    }
}

pub(crate) fn surface_pixels(transforms: &ctk_scene::TransformTree, id: ctk_scene::TransformId, rect: Rect, scale: f32) -> Rect {
    device_pixels(transforms, id, transforms.transform_rect(id, rect).scale(scale), scale)
}

fn snap_to_pixel_grid(r: Rect) -> Rect {
    let snap = |start: f32, extent: f32| match extent {
        e if e < 1.0 => (start, extent),
        e if e < LINE_MAX_PX => (start.round(), e.round()),
        _ => (start.round(), (start + extent).round() - start.round()),
    };
    let ((x, width), (y, height)) = (snap(r.x, r.width), snap(r.y, r.height));
    Rect::new(x, y, width, height)
}

fn snap_thickness(px: f32) -> f32 { if px < 1.0 { px } else { px.round() } }

pub(crate) fn scaled_thickness(transforms: &ctk_scene::TransformTree, id: ctk_scene::TransformId, width: f32, scale: f32) -> f32 {
    let px = width.max(0.0) * scale * transforms.effective_scale(id);
    if transforms.world_scale(id) == [1.0, 1.0] { snap_thickness(px) } else { px }
}

pub(crate) fn avg_world_scale(transforms: &ctk_scene::TransformTree, id: ctk_scene::TransformId, scale: f32) -> f32 {
    scale * transforms.effective_scale(id)
}

fn pack_gradient_stops(stops: &[ctk_scene::GradientStop], opacity: f32) -> ([f32; 4], [f32; 4], [[f32; 4]; 8]) {
    let (mut o0, mut o1, mut cols) = ([0.0; 4], [0.0; 4], [[0.0; 4]; 8]);
    for (i, stop) in stops.iter().take(8).enumerate() {
        if i < 4 { o0[i] = stop.offset; } else { o1[i - 4] = stop.offset; }
        cols[i] = scale_alpha(stop.color, opacity);
    }
    (o0, o1, cols)
}

fn window_corners_intersect(window_clip_px: [f32; 3], rect: PixelRect) -> bool {
    let [w, h, r] = window_clip_px;
    if r <= 0.0 || w <= 0.0 || h <= 0.0 || rect.is_empty() {
        return false;
    }
    let r_clamped = r.min(0.5 * w.min(h));
    let span_x = (r_clamped.ceil() + 1.0).min(w * 0.5);
    let span_y = (r_clamped.ceil() + 1.0).min(h * 0.5);
    let rx0 = rect.x as f32;
    let ry0 = rect.y as f32;
    let rx1 = rect.max_x() as f32;
    let ry1 = rect.max_y() as f32;
    let in_x = rx0 < span_x || rx1 > w - span_x;
    let in_y = ry0 < span_y || ry1 > h - span_y;
    in_x && in_y
}

fn custom_render_info(pipelines: &UiPipelines) -> CustomRenderInfo<'_> {
    CustomRenderInfo {
        space: pipelines.space,
        format: pipelines.format,
        cache_format: custom_cache_format(pipelines.format),
        globals_layout: &pipelines.globals_layout,
        storage_layout: &pipelines.storage_layout,
        frag_storage_layout: &pipelines.frag_storage_layout,
        shader_prelude: &pipelines.shader_prelude,
        pipeline_cache: pipelines.saved_cache.as_ref(),
        host: &pipelines.host,
    }
}

fn is_int_coord(v: f32) -> bool {
    (v - v.round()).abs() <= 1e-3
}

fn is_int_rect(r: Rect) -> bool {
    is_int_coord(r.x) && is_int_coord(r.y) && is_int_coord(r.max_x()) && is_int_coord(r.max_y())
}

fn intersect_box(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let x0 = a[0].max(b[0]);
    let y0 = a[1].max(b[1]);
    let x1 = a[2].min(b[2]);
    let y1 = a[3].min(b[3]);
    if x1 <= x0 || y1 <= y0 {
        [0.0; 4]
    } else {
        [x0, y0, x1, y1]
    }
}

fn shadow_cutoff(format: wgpu::TextureFormat) -> f32 {
    match format {
        wgpu::TextureFormat::Rgba16Float => 0.5 / 1024.0,
        _ => 0.5 / 255.0,
    }
}

fn shadow_spread_px(blur_px: f32, alpha: f32, cutoff: f32) -> f32 {
    if alpha <= cutoff {
        return 0.0;
    }
    if blur_px <= 0.001 {
        return 1.0;
    }
    let k = (0.5 * (alpha / cutoff).ln()).sqrt();
    (blur_px * k + 0.5).ceil()
}

fn clip_uv_rect(bounds: [f32; 4], uv: [f32; 4], aabb: [f32; 4]) -> Option<([f32; 4], [f32; 4])> {
    let x0 = bounds[0];
    let y0 = bounds[1];
    let x1 = x0 + bounds[2];
    let y1 = y0 + bounds[3];
    let cx0 = x0.max(aabb[0]);
    let cy0 = y0.max(aabb[1]);
    let cx1 = x1.min(aabb[2]);
    let cy1 = y1.min(aabb[3]);
    if cx1 <= cx0 || cy1 <= cy0 {
        return None;
    }
    let sw = bounds[2];
    let sh = bounds[3];
    let cu0 = uv[0] + (uv[2] - uv[0]) * ((cx0 - x0) / sw);
    let cu1 = uv[0] + (uv[2] - uv[0]) * ((cx1 - x0) / sw);
    let cv0 = uv[1] + (uv[3] - uv[1]) * ((cy0 - y0) / sh);
    let cv1 = uv[1] + (uv[3] - uv[1]) * ((cy1 - y0) / sh);
    Some(([cx0, cy0, cx1 - cx0, cy1 - cy0], [cu0, cv0, cu1, cv1]))
}

pub(crate) fn resolve_cached_clip(
    clips: &[Option<CachedClip>],
    clip: Option<ctk_scene::ClipId>,
    item_px: Rect,
) -> ResolvedClip {
    let Some(cached) = clip.and_then(|id| clips.get(id.index()).copied().flatten()) else {
        return ResolvedClip::Unclipped;
    };
    let cr = cached.rect;
    if cr.is_empty() {
        return ResolvedClip::Culled;
    }
    let expanded = item_px.expand(1.5);
    let vis = expanded.intersect(cr);
    if vis.is_empty() {
        return ResolvedClip::Culled;
    }
    if cached.shape == ShapeKind::Superellipse {
        return ResolvedClip::Rounded(cr.to_array(), [0.0; 4], ShapeKind::Superellipse, None);
    }
    let r = cached.radii;
    let touches_corner = (r[0] > 0.0 && vis.x < cr.x + r[0] + 1.0 && vis.y < cr.y + r[0] + 1.0)
        || (r[1] > 0.0 && vis.max_x() > cr.max_x() - r[1] - 1.0 && vis.y < cr.y + r[1] + 1.0)
        || (r[2] > 0.0
            && vis.max_x() > cr.max_x() - r[2] - 1.0
            && vis.max_y() > cr.max_y() - r[2] - 1.0)
        || (r[3] > 0.0 && vis.x < cr.x + r[3] + 1.0 && vis.max_y() > cr.max_y() - r[3] - 1.0);
    if touches_corner {
        return ResolvedClip::Rounded(cr.to_array(), r, cached.shape, cached.safe_inner);
    }
    if cached.is_int {
        if item_px.x >= cr.x - 1e-3
            && item_px.y >= cr.y - 1e-3
            && item_px.max_x() <= cr.max_x() + 1e-3
            && item_px.max_y() <= cr.max_y() + 1e-3
        {
            ResolvedClip::Unclipped
        } else {
            ResolvedClip::Aabb([
                cr.x.round(),
                cr.y.round(),
                cr.max_x().round(),
                cr.max_y().round(),
            ])
        }
    } else if expanded.x >= cr.x + 1.5
        && expanded.y >= cr.y + 1.5
        && expanded.max_x() <= cr.max_x() - 1.5
        && expanded.max_y() <= cr.max_y() - 1.5
    {
        ResolvedClip::Unclipped
    } else {
        ResolvedClip::Rounded(cr.to_array(), r, cached.shape, cached.safe_inner)
    }
}

fn hollow_interior_rect(
    px_bounds: Rect,
    radii: [f32; 4],
    border_px: f32,
    shape: ShapeKind,
    curve: CornerCurve,
    min_dim: f32,
    min_area: f32,
) -> Option<[f32; 4]> {
    if shape == ShapeKind::Superellipse {
        return None;
    }
    let is_circle = shape == ShapeKind::Circle;
    let r = Radii(radii).clamped(px_bounds.width, px_bounds.height).0;
    let max_r = r[0].max(r[1]).max(r[2]).max(r[3]);
    let edge_pad = if border_px > 0.0 {
        border_px + 1.5
    } else {
        1.0
    };
    let mut best: Option<([f32; 4], f32)> = None;
    let mut consider = |x0: f32, y0: f32, x1: f32, y1: f32| {
        let iw = x1 - x0;
        let ih = y1 - y0;
        let area = iw * ih;
        if iw >= min_dim && ih >= min_dim && area >= min_area && best.is_none_or(|(_, ba)| area > ba)
        {
            best = Some(([x0, y0, x1, y1], area));
        }
    };

    let active = if is_circle { CornerCurve::CIRCLE } else { curve };
    let inset = active.safe_interior_inset();
    let corner_inset = (inset * max_r + (1.0 - inset) * edge_pad).max(edge_pad);
    consider(
        (px_bounds.x + corner_inset).ceil(),
        (px_bounds.y + corner_inset).ceil(),
        (px_bounds.max_x() - corner_inset).floor(),
        (px_bounds.max_y() - corner_inset).floor(),
    );

    if !is_circle && max_r > 0.0 {
        let rx_l = r[0].max(r[3]);
        let rx_r = r[1].max(r[2]);
        let pad_l = if rx_l > 0.0 {
            rx_l.max(edge_pad) + 0.5
        } else {
            edge_pad
        };
        let pad_r = if rx_r > 0.0 {
            rx_r.max(edge_pad) + 0.5
        } else {
            edge_pad
        };
        consider(
            (px_bounds.x + pad_l).ceil(),
            (px_bounds.y + edge_pad).ceil(),
            (px_bounds.max_x() - pad_r).floor(),
            (px_bounds.max_y() - edge_pad).floor(),
        );

        let ry_t = r[0].max(r[1]);
        let ry_b = r[2].max(r[3]);
        let pad_t = if ry_t > 0.0 {
            ry_t.max(edge_pad) + 0.5
        } else {
            edge_pad
        };
        let pad_b = if ry_b > 0.0 {
            ry_b.max(edge_pad) + 0.5
        } else {
            edge_pad
        };
        consider(
            (px_bounds.x + edge_pad).ceil(),
            (px_bounds.y + pad_t).ceil(),
            (px_bounds.max_x() - edge_pad).floor(),
            (px_bounds.max_y() - pad_b).floor(),
        );
    }

    best.map(|(rect, _)| rect)
}

fn is_fully_occluded(rect: [f32; 4], cmd_idx: usize, occluders: &[(usize, [f32; 4])]) -> bool {
    for &(occ_idx, occ) in occluders {
        if occ_idx > cmd_idx
            && occ[0] <= rect[0]
            && occ[1] <= rect[1]
            && occ[2] >= rect[2]
            && occ[3] >= rect[3]
        {
            return true;
        }
    }
    false
}

fn subtract_occluders(
    rect: [f32; 4],
    cmd_idx: usize,
    occluders: &[(usize, [f32; 4])],
) -> ([[f32; 4]; 8], usize) {
    let mut out = [[0.0_f32; 4]; 8];
    out[0] = rect;
    let mut count = 1usize;

    for &(occ_idx, occ) in occluders {
        if occ_idx <= cmd_idx || count == 0 {
            continue;
        }
        let mut any_hit = false;
        for p in out.iter().take(count) {
            if p[0] < occ[2] && p[2] > occ[0] && p[1] < occ[3] && p[3] > occ[1] {
                any_hit = true;
                break;
            }
        }
        if !any_hit {
            continue;
        }
        let mut next = [[0.0_f32; 4]; 8];
        let mut next_count = 0usize;
        let mut overflow = false;
        for p in out.iter().take(count) {
            let ix0 = p[0].max(occ[0]);
            let iy0 = p[1].max(occ[1]);
            let ix1 = p[2].min(occ[2]);
            let iy1 = p[3].min(occ[3]);
            if ix1 <= ix0 || iy1 <= iy0 {
                if next_count >= 8 {
                    overflow = true;
                    break;
                }
                next[next_count] = *p;
                next_count += 1;
                continue;
            }
            let strips = [
                [p[0], p[1], p[2], iy0],
                [p[0], iy1, p[2], p[3]],
                [p[0], iy0, ix0, iy1],
                [ix1, iy0, p[2], iy1],
            ];
            for s in strips {
                if s[2] > s[0] && s[3] > s[1] {
                    if next_count >= 8 {
                        overflow = true;
                        break;
                    }
                    next[next_count] = s;
                    next_count += 1;
                }
            }
            if overflow {
                break;
            }
        }
        if !overflow {
            out = next;
            count = next_count;
        }
    }

    (out, count)
}

pub struct LayerRenderOutput {
    pub profile: FrameProfile,
    pub base_damage: Vec<PixelRect>,
    pub elevated_damage: Vec<Vec<PixelRect>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct LayerCmdPlacement {
    offset: [u32; 2],
    scale: [u32; 2],
    opacity: u32,
    clip: Option<([u32; 4], [u32; 4], ShapeKind)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct LayerSnapshotHeader {
    extent: [u32; 2],
    scale: u32,
    working_space: crate::ChromeWorkingSpace,
    texture_generation: u64,
    corner_radius: u32,
    clips_window: bool,
}

struct LayerSnapshot {
    header: LayerSnapshotHeader,
    display_list: Arc<ctk_scene::DisplayList>,
    punches: Vec<([u32; 4], u32, PixelRect)>,
    commands: Vec<(usize, LayerCmdPlacement, PixelRect)>,
    rasters: Vec<PixelRect>,
}

fn cmd_placement(tx: &SceneTransaction, cmd: &DrawCmd, scale: f32) -> Option<LayerCmdPlacement> {
    let opacity = tx.effects.effective_opacity(cmd.effect());
    (opacity > 0.0).then(|| {
        let transform = cmd.transform();
        LayerCmdPlacement {
            offset: device_offset(&tx.transforms, transform, scale).map(f32_key),
            scale: tx.transforms.world_scale(transform).map(f32_key),
            opacity: f32_key(opacity),
            clip: cmd.clip().and_then(|id| tx.clips.resolved_shaped(id, &tx.transforms))
                .map(|(r, rad, shape)| (r.to_array().map(f32_key), rad.0.map(f32_key), shape)),
        }
    })
}

fn layer_commands(
    tx: &SceneTransaction,
    range: std::ops::Range<usize>,
    scale: f32,
) -> impl Iterator<Item = (usize, &DrawCmd, LayerCmdPlacement)> {
    let end = range.end.min(tx.display_list.commands.len());
    let start = range.start.min(end);
    tx.display_list.commands[start..end].iter().enumerate()
        .filter_map(move |(offset, cmd)| cmd_placement(tx, cmd, scale).map(|placement| (start + offset, cmd, placement)))
}

fn strip_tree_ids(cmd: &DrawCmd) -> DrawCmd {
    let mut copy = cmd.clone();
    let (tx, clip, eff) = copy.properties_mut();
    *tx = ctk_scene::TransformId::ROOT;
    *clip = None;
    *eff = ctk_scene::EffectId::ROOT;
    copy
}

fn cmds_match(a: &DrawCmd, b: &DrawCmd) -> bool {
    std::ptr::eq(a, b)
        || (std::mem::discriminant(a) == std::mem::discriminant(b)
            && if (a.transform(), a.clip(), a.effect()) == (b.transform(), b.clip(), b.effect()) {
                a == b
            } else {
                strip_tree_ids(a) == strip_tree_ids(b)
            })
}

fn layer_punches(punches: &[crate::GlassPunch], range: std::ops::Range<usize>, extent: [u32; 2]) -> impl Iterator<Item = ([u32; 4], u32, PixelRect)> + '_ {
    punches.iter().filter(move |p| range.contains(&p.cmd_idx))
        .map(move |p| (p.overlap.to_array().map(f32_key), f32_key(p.strength), p.painted.expand(1.5).to_pixel_rect(1.0, extent)))
}

fn narrow_damage(supplied: &[PixelRect], changes: Option<&[PixelRect]>, extent: [u32; 2]) -> Vec<PixelRect> {
    let Some(changes) = changes.filter(|c| !c.is_empty()) else {
        return supplied.to_vec();
    };
    let mut out: Vec<PixelRect> = Vec::new();
    for hit in supplied.iter().flat_map(|r| changes.iter().map(|c| r.intersect(*c).align_16(extent))) {
        if !hit.is_empty() && !out.iter().any(|e| e.intersect(hit) == hit) {
            out.retain(|e| hit.intersect(*e) != *e);
            out.push(hit);
        }
    }
    out
}

impl LayerSnapshot {
    fn header(renderer: &UiRenderer, tx: &SceneTransaction, extent: [u32; 2]) -> LayerSnapshotHeader {
        LayerSnapshotHeader {
            extent,
            scale: f32_key(tx.display_list.scale.max(0.1)),
            working_space: renderer.working_space,
            texture_generation: renderer.texture_generation,
            corner_radius: f32_key(tx.display_list.corner_radius.max(0.0)),
            clips_window: renderer.clips_window,
        }
    }

    fn capture(renderer: &UiRenderer, tx: &SceneTransaction, range: std::ops::Range<usize>, extent: [u32; 2]) -> Self {
        let scale = tx.display_list.scale.max(0.1);
        Self {
            header: Self::header(renderer, tx, extent),
            display_list: Arc::clone(&tx.display_list),
            punches: layer_punches(&renderer.glass_classification.punches, range.clone(), extent).collect(),
            commands: layer_commands(tx, range, scale).map(|(idx, cmd, placement)| {
                let bounds = match cmd {
                    DrawCmd::QuadSdf { rect, transform, .. } => surface_pixels(&tx.transforms, *transform, *rect, scale).expand(1.5).to_pixel_rect(1.0, extent),
                    DrawCmd::FillQuad(fill) => surface_pixels(&tx.transforms, fill.transform, fill.rect, scale).expand(1.5).to_pixel_rect(1.0, extent),
                    _ => cmd.paint_world_bounds(&tx.transforms).expand(crate::composed::SHADOW_REACH).to_pixel_rect(scale, extent),
                };
                (idx, placement, bounds)
            }).collect(),
            rasters: Vec::new(),
        }
    }

    fn entry_matches(&self, a: (usize, LayerCmdPlacement, PixelRect), earlier: &Self, b: (usize, LayerCmdPlacement, PixelRect)) -> bool {
        a.1 == b.1 && a.2 == b.2 && cmds_match(&self.display_list.commands[a.0], &earlier.display_list.commands[b.0])
    }

    fn changes_since(&self, earlier: &Self) -> Option<Vec<PixelRect>> {
        if self.header != earlier.header {
            return None;
        }
        let (old, new) = (&earlier.commands[..], &self.commands[..]);
        let head = old.iter().zip(new).take_while(|&(&a, &b)| self.entry_matches(b, earlier, a)).count();
        let (old, new) = (&old[head..], &new[head..]);
        let tail = old.iter().rev().zip(new.iter().rev()).take_while(|&(&a, &b)| self.entry_matches(b, earlier, a)).count();
        let (old, new) = (&old[..old.len() - tail], &new[..new.len() - tail]);
        let aligned = old.len() == new.len();
        let mut out: Vec<PixelRect> = old.iter().zip(new).filter(|&(&a, &b)| aligned && !self.entry_matches(b, earlier, a)).flat_map(|(a, b)| [a.2, b.2])
            .chain(old.iter().chain(new).filter(|_| !aligned).map(|c| c.2))
            .collect();
        if self.punches != earlier.punches {
            let mut prev = earlier.punches.clone();
            for &p in &self.punches {
                if let Some(i) = prev.iter().position(|e| *e == p) { prev.swap_remove(i); } else { out.push(p.2); }
            }
            out.extend(prev.into_iter().map(|p| p.2));
        }
        out.extend_from_slice(&earlier.rasters);
        Some(out)
    }

    fn matches(&self, renderer: &UiRenderer, tx: &SceneTransaction, range: std::ops::Range<usize>, extent: [u32; 2]) -> bool {
        if !self.rasters.is_empty() || self.header != Self::header(renderer, tx, extent) {
            return false;
        }
        if !self.punches.iter().copied().eq(layer_punches(&renderer.glass_classification.punches, range.clone(), extent)) {
            return false;
        }
        let scale = tx.display_list.scale.max(0.1);
        let mut stored = self.commands.iter();
        layer_commands(tx, range, scale).all(|(_, cmd, placement)| {
            stored.next().is_some_and(|&(idx, p, _)| p == placement && cmds_match(&self.display_list.commands[idx], cmd))
        }) && stored.next().is_none()
    }
}

fn union_rects(rects: &[PixelRect]) -> PixelRect {
    rects.iter().fold(PixelRect::EMPTY, |acc, &r| acc.union(r))
}

pub struct CompositorDriver {
    pub renderer: UiRenderer,
    pub damage: DamageTracker,
    pub composition: crate::SurfaceComposition,
    still: Option<(std::sync::Arc<ctk_scene::GlassStill>, u64, wgpu::Texture)>,
    timestamps: TimestampRing,
    prev_punches: Vec<(usize, DrawCmd, LayerCmdPlacement, PixelRect, u32)>,
    prev_elevated_count: usize,
    last_layer_extent: [u32; 2],
    prev_layer_snapshots: Vec<Option<LayerSnapshot>>,
    layer_versions: Vec<u64>,
    slot_layer_versions: [Vec<u64>; 2],
    slot_elevated_bounds: [Vec<PixelRect>; 2],
    prev_elevated_bounds: Vec<PixelRect>,
}

impl CompositorDriver {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, renderer: UiRenderer) -> Self {
        let timestamps = TimestampRing::new(device, queue);
        Self {
            composition: crate::SurfaceComposition::new(renderer.pipelines.format),
            renderer,
            damage: DamageTracker::new(),
            still: None,
            timestamps,
            prev_punches: Vec::new(),
            prev_elevated_count: 0,
            last_layer_extent: [0; 2],
            prev_layer_snapshots: Vec::new(),
            layer_versions: Vec::new(),
            slot_layer_versions: [Vec::new(), Vec::new()],
            slot_elevated_bounds: [Vec::new(), Vec::new()],
            prev_elevated_bounds: Vec::new(),
        }
    }

    fn clear_layer_state(&mut self) {
        self.prev_elevated_count = 0;
        self.last_layer_extent = [0; 2];
        self.prev_layer_snapshots.clear();
        self.layer_versions.clear();
        self.slot_layer_versions = [Vec::new(), Vec::new()];
        self.slot_elevated_bounds = [Vec::new(), Vec::new()];
        self.prev_elevated_bounds.clear();
    }

    fn commit_layer_snapshot(&mut self, index: usize, mut snap: LayerSnapshot) {
        snap.rasters = std::mem::take(&mut self.renderer.drawn_rasters);
        if self.prev_layer_snapshots.len() <= index {
            self.prev_layer_snapshots.resize_with(index + 1, || None);
        }
        self.prev_layer_snapshots[index] = Some(snap);
    }

    pub fn take_gpu_timings(&mut self, device: &wgpu::Device) -> Vec<u64> {
        self.timestamps.harvest(device);
        self.timestamps.drain_completed()
    }

    pub fn capture_outgoing(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &SceneTransaction,
        target_extent: [u32; 2],
    ) {
        self.composition.select(&mut self.renderer, device);
        let view = self.composition.outgoing_target(device, self.renderer.pipeline_host(), target_extent);
        self.draw_aside(device, queue, scene, target_extent, &view);
    }

    pub fn glass_still(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, still: Option<&std::sync::Arc<ctk_scene::GlassStill>>, extent: [u32; 2]) -> Option<(wgpu::Texture, [f32; 4])> {
        let Some(still) = still else {
            self.still = None;
            return None;
        };
        self.composition.select(&mut self.renderer, device);
        let textures = self.renderer.texture_generation;
        let drawn = self.still.take().filter(|(drawn, _, texture)| {
            std::sync::Arc::ptr_eq(drawn, still) && [texture.width(), texture.height()] == extent && texture.format() == self.renderer.pipeline_format()
        });
        let texture = match drawn {
            Some((_, at, texture)) if at == textures => texture,
            _ => {
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("ui glass still"),
                    size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: self.renderer.pipeline_format(),
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                });
                self.draw_aside(device, queue, &still.scene, extent, &texture.create_view(&Default::default()));
                texture
            }
        };
        self.still = Some((std::sync::Arc::clone(still), textures, texture.clone()));
        Some((texture, still.paper.scale(still.scene.display_list.scale).to_array()))
    }

    fn draw_aside(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, scene: &SceneTransaction, extent: [u32; 2], view: &wgpu::TextureView) {
        self.renderer.classify_frame_glass(scene, extent);
        self.renderer.prepare_scene(device, queue, scene, extent, None);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("ui still encoder") });
        let full = [PixelRect::full(extent)];
        self.renderer.encode_pass(&mut encoder, PassTarget { view, redraw_rects: &full, is_full: true }, None);
        queue.submit(Some(encoder.finish()));
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target_view: &wgpu::TextureView,
        target_extent: [u32; 2],
        buffer_age: u32,
        tx: Option<&SceneTransaction>,
    ) -> FrameProfile {
        self.render_layers(device, queue, 0, target_view, &[], 0, target_extent, buffer_age, tx).profile
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_layers(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        slot_idx: usize,
        target_view: &wgpu::TextureView,
        elevated_views: &[wgpu::TextureView],
        elevated_fresh: u8,
        target_extent: [u32; 2],
        buffer_age: u32,
        tx: Option<&SceneTransaction>,
    ) -> LayerRenderOutput {
        self.composition.select(&mut self.renderer, device);
        let gpu_pass_ns = self.timestamps.harvest(device);
        let prep_clock = Clock::start();

        let mut alloc_count = 0u64;
        let extent_changed = self.last_layer_extent != [0; 2] && self.last_layer_extent != target_extent;
        if extent_changed {
            self.clear_layer_state();
            self.damage.clear();
        }
        if self.damage.history_len() == 0 {
            self.prev_layer_snapshots.clear();
        }
        let (scene, mut explicit_full, mut present_damage, supplied_empty) = match tx {
            Some(scene) => {
                let scale = scene.display_list.scale.max(0.1);
                let mut present = Vec::with_capacity(scene.dirty_rects.len());
                for r in &scene.dirty_rects {
                    let px = r.to_pixel_rect(scale, target_extent).align_16(target_extent);
                    if !px.is_empty() {
                        present.push(px);
                    }
                }
                let supplied_empty = present.is_empty();
                let full = scene.full_redraw || extent_changed || self.composition.needs_full_redraw(target_extent);
                if full {
                    self.damage.sync_clips(&scene.clips, &scene.transforms);
                } else {
                    self.damage.diff_clips(&scene.clips, &scene.transforms, scale, target_extent, &mut present);
                }
                (Some(scene), full, present, supplied_empty)
            }
            None => (None, false, Vec::new(), true),
        };

        if let Some(active_scene) = scene {
            self.last_layer_extent = target_extent;
            self.renderer.classify_frame_glass(active_scene, target_extent);
            let scale = active_scene.display_list.scale.max(0.1);
            let splits = &self.renderer.glass_classification.elevated;
            let active_splits = &splits[..elevated_views.len().min(splits.len())];
            let next_punches: Vec<_> = self.renderer.glass_classification.punches.iter()
                .filter_map(|p| {
                    let px = p.painted.expand(1.5).to_pixel_rect(1.0, target_extent).align_16(target_extent);
                    let cmd = active_scene.display_list.commands.get(p.cmd_idx)?;
                    let placement = cmd_placement(active_scene, cmd, scale)?;
                    let layer = active_splits.partition_point(|e| e.split_idx <= p.cmd_idx);
                    (!px.is_empty()).then(|| (layer, strip_tree_ids(cmd), placement, px, f32_key(p.strength)))
                })
                .collect();
            if !explicit_full {
                let mut prev = std::mem::take(&mut self.prev_punches);
                for entry in &next_punches {
                    if let Some(pos) = prev.iter().position(|e| e == entry) {
                        prev.swap_remove(pos);
                    } else {
                        present_damage.push(entry.3);
                    }
                }
                present_damage.extend(prev.into_iter().map(|(_, _, _, r, _)| r));
            }
            self.prev_punches = next_punches;
        }

        if let Some(active_scene) = scene.filter(|_| !elevated_views.is_empty()) {
            let splits: Vec<usize> = self.renderer.glass_classification.elevated.iter()
                .take(elevated_views.len())
                .map(|e| e.split_idx)
                .collect();
            if !splits.is_empty() {
                let elev_count = splits.len();
                let transition = !extent_changed && self.prev_elevated_count != elev_count;
                let slot = slot_idx % 2;
                let total_cmds = active_scene.display_list.commands.len();
                let mut ranges = Vec::with_capacity(elev_count + 1);
                let mut start = 0;
                for &s in &splits {
                    ranges.push(start..s);
                    start = s;
                }
                ranges.push(start..total_cmds);
                let num_layers = ranges.len();
                let old_elev_count = self.prev_elevated_count;
                let cur_elev_bounds: Vec<PixelRect> = ranges[1..].iter()
                    .map(|r| union_rects(&crate::chrome_coverage_range(active_scene, r.clone(), target_extent))).collect();
                let mut elevated_damage = vec![Vec::new(); elev_count.max(old_elev_count)];
                let mut transition_elev_damage = Vec::new();
                if transition {
                    for (k, dmg) in elevated_damage.iter_mut().enumerate() {
                        let old_b = self.prev_elevated_bounds.get(k).copied().unwrap_or(PixelRect::EMPTY);
                        let new_b = cur_elev_bounds.get(k).copied().unwrap_or(PixelRect::EMPTY);
                        if k >= elev_count && !old_b.is_empty() { dmg.push(old_b); }
                        transition_elev_damage.extend([old_b, new_b].into_iter().filter(|r| !r.is_empty()));
                    }
                }
                if buffer_age == 0 {
                    self.slot_layer_versions[slot].clear();
                    self.slot_elevated_bounds[slot].clear();
                }
                if elev_count < old_elev_count {
                    for v in &mut self.slot_layer_versions { v.truncate(num_layers); }
                    for b in &mut self.slot_elevated_bounds { b.truncate(elev_count); }
                }
                self.prev_elevated_count = elev_count;
                self.prev_layer_snapshots.resize_with(num_layers, || None);
                self.layer_versions.resize(num_layers, 0);
                self.slot_layer_versions[slot].resize(num_layers, 0);
                self.slot_elevated_bounds[slot].resize(elev_count, PixelRect::EMPTY);
                self.prev_elevated_bounds.resize(elev_count, PixelRect::EMPTY);

                self.renderer.begin_layered_frame(device, queue, active_scene, target_extent, &mut alloc_count);
                let mut base_damage = Vec::new();
                let mut draw_calls = 0u32;
                let mut damage_px = 0u64;
                let mut base_full = false;
                let mut cpu_encode_ns = 0u64;
                let mut cpu_submit_ns = 0u64;
                let full_rect = PixelRect::full(target_extent);
                let fading = self.composition.needs_full_redraw(target_extent);

                for (i, range) in ranges.into_iter().enumerate() {
                    let matches = self.prev_layer_snapshots[i].as_ref()
                        .is_some_and(|snap| snap.matches(&self.renderer, active_scene, range.clone(), target_extent));
                    let changed = !matches || (i == 0 && (extent_changed || fading || explicit_full));
                    let mut base_changes = None;
                    let mut next_snapshot = None;
                    if changed {
                        let next = LayerSnapshot::capture(&self.renderer, active_scene, range.clone(), target_extent);
                        if i == 0 {
                            base_changes = self.prev_layer_snapshots[0].as_ref().and_then(|earlier| next.changes_since(earlier));
                        }
                        next_snapshot = Some(next);
                        if i > 0 { self.layer_versions[i] += 1; }
                    }
                    let (view, redraw_rects, is_full, damage_cull) = if i == 0 {
                        if transition {
                            if !matches && supplied_empty { explicit_full = true; }
                            base_damage = if explicit_full || fading {
                                vec![full_rect]
                            } else {
                                present_damage.iter().chain(&transition_elev_damage).copied().collect()
                            };
                        } else if changed {
                            if !(explicit_full || fading) {
                                base_damage = narrow_damage(&present_damage, base_changes.as_deref(), target_extent);
                            }
                            if base_damage.is_empty() { base_damage.push(full_rect); }
                        }
                        let base_active = changed || transition;
                        let mut base_bumped = false;
                        if base_active && (!base_damage.is_empty() || explicit_full || fading || buffer_age == 0) {
                            self.layer_versions[0] += 1;
                            base_bumped = true;
                        }
                        let version = self.layer_versions[0];
                        let slot_stale = self.slot_layer_versions[slot][0] != version;
                        if !(base_active || slot_stale || buffer_age == 0) {
                            self.damage.push_frame(&base_damage, 1, target_extent);
                            continue;
                        }
                        let (mut rects, mut is_full) = if explicit_full || fading || buffer_age == 0 {
                            (vec![full_rect], true)
                        } else {
                            self.damage.redraw_damage(&base_damage, buffer_age, target_extent)
                        };
                        if rects.is_empty() {
                            if transition {
                                self.damage.push_frame(&base_damage, buffer_age, target_extent);
                                self.slot_layer_versions[slot][0] = version;
                                if let Some(snap) = next_snapshot { self.prev_layer_snapshots[0] = Some(snap); }
                                continue;
                            }
                            rects.push(full_rect);
                            is_full = true;
                        }
                        if transition && is_full {
                            base_damage = vec![full_rect];
                            if !base_bumped { self.layer_versions[0] += 1; }
                        }
                        self.damage.push_frame(&base_damage, if transition { buffer_age } else { 1 }, target_extent);
                        self.slot_layer_versions[slot][0] = self.layer_versions[0];
                        base_full = is_full;
                        let cull = if is_full {
                            None
                        } else {
                            let u = union_rects(&rects);
                            (!u.is_empty()).then_some(u)
                        };
                        (target_view, rects, is_full, cull)
                    } else {
                        let k = i - 1;
                        let version = self.layer_versions[i];
                        let slot_stale = self.slot_layer_versions[slot][i] != version;
                        let cur_bounds = cur_elev_bounds[k];
                        if changed {
                            let union = self.prev_elevated_bounds[k].union(cur_bounds);
                            self.prev_elevated_bounds[k] = cur_bounds;
                            if !union.is_empty() {
                                elevated_damage[k].push(union);
                            }
                        }
                        let fresh_slot = (k < 8 && (elevated_fresh & (1u8 << k)) != 0) || self.slot_layer_versions[slot][i] == 0;
                        if !(changed || slot_stale || fresh_slot) { continue; }
                        let prev_slot_bounds = self.slot_elevated_bounds[slot][k];
                        self.slot_elevated_bounds[slot][k] = cur_bounds;
                        self.slot_layer_versions[slot][i] = version;
                        if fresh_slot {
                            (&elevated_views[k], vec![full_rect], true, None)
                        } else {
                            let area = prev_slot_bounds.union(cur_bounds);
                            if area.is_empty() {
                                if let Some(snap) = next_snapshot { self.prev_layer_snapshots[i] = Some(snap); }
                                continue;
                            }
                            (&elevated_views[k], vec![area], false, Some(area))
                        }
                    };
                    self.renderer.prepare_range(device, queue, active_scene, target_extent, range, damage_cull, &mut alloc_count);
                    if let Some(snap) = next_snapshot { self.commit_layer_snapshot(i, snap); }
                    let enc_clock = Clock::start();
                    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("ui layer encoder") });
                    draw_calls += self.composition.encode_layer(
                        &self.renderer, device, &mut encoder,
                        PassTarget { view, redraw_rects: &redraw_rects, is_full }, None, i == 0,
                    );
                    let cmd = encoder.finish();
                    cpu_encode_ns += enc_clock.elapsed_ns();
                    let sub_clock = Clock::start();
                    queue.submit(Some(cmd));
                    cpu_submit_ns += sub_clock.elapsed_ns();
                    damage_px += redraw_rects.iter().map(|r| r.area()).sum::<u64>();
                }
                self.renderer.finish_layered_frame(alloc_count);
                let cpu_prepare_ns = prep_clock.elapsed_ns().saturating_sub(cpu_encode_ns + cpu_submit_ns);
                return LayerRenderOutput {
                    profile: FrameProfile {
                        cpu_prepare_ns,
                        cpu_encode_ns,
                        cpu_submit_ns,
                        gpu_pass_ns,
                        alloc_count,
                        damage_px,
                        full_redraw: base_full,
                        draw_calls,
                        present_damage: base_damage.clone(),
                    },
                    base_damage,
                    elevated_damage,
                };
            }
        }

        let mut retired_elevated_damage = Vec::new();
        let was_layered = self.prev_elevated_count > 0;
        if was_layered {
            if let Some(active_scene) = scene {
                let base_matches = self.prev_layer_snapshots.first().and_then(|s| s.as_ref())
                    .is_some_and(|snap| snap.matches(&self.renderer, active_scene, 0..active_scene.display_list.commands.len(), target_extent));
                if !base_matches && supplied_empty { explicit_full = true; }
            }
            for old_b in self.prev_elevated_bounds.drain(..) {
                if !old_b.is_empty() { present_damage.push(old_b); }
                retired_elevated_damage.push((!old_b.is_empty()).then_some(old_b).into_iter().collect());
            }
            self.clear_layer_state();
            self.last_layer_extent = target_extent;
        }

        let mut next_snapshot = None;
        if let Some(active_scene) = scene
            && !explicit_full
            && !present_damage.is_empty()
        {
            let next = LayerSnapshot::capture(&self.renderer, active_scene, 0..active_scene.display_list.commands.len(), target_extent);
            let changes = self.prev_layer_snapshots.first().and_then(Option::as_ref)
                .and_then(|earlier| next.changes_since(earlier));
            present_damage = narrow_damage(&present_damage, changes.as_deref(), target_extent);
            next_snapshot = Some(next);
        }

        let (redraw_rects, is_full) = if explicit_full {
            (vec![PixelRect::full(target_extent)], true)
        } else {
            self.damage
                .redraw_damage(&present_damage, buffer_age, target_extent)
        };

        let damage_cull = if is_full {
            None
        } else {
            let mut u = PixelRect::EMPTY;
            for r in &redraw_rects {
                u = u.union(*r);
            }
            (!u.is_empty()).then_some(u)
        };

        if let Some(active_scene) = scene {
            if !redraw_rects.is_empty() {
                alloc_count = alloc_count.saturating_add(self.renderer.prepare_scene(
                    device,
                    queue,
                    active_scene,
                    target_extent,
                    damage_cull,
                ));
            } else {
                self.renderer.finish_skipped_frame();
            }
        }
        let cpu_prepare_ns = prep_clock.elapsed_ns();

        let encode_clock = Clock::start();
        let mut draw_calls = 0u32;
        let mut command_buffer = None;
        let mut used_ts_slot = None;

        if scene.is_some() && !redraw_rects.is_empty() {
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ui compositor encoder"),
            });
            let ts_slot = self.timestamps.acquire_slot();
            if let Some(slot_idx) = ts_slot {
                self.timestamps.begin_encoder(slot_idx, &mut encoder);
            }
            let pass_ts = ts_slot.and_then(|s| self.timestamps.pass_writes(s));
            draw_calls = self.composition.encode(
                &self.renderer, device,
                &mut encoder,
                PassTarget {
                    view: target_view,
                    redraw_rects: &redraw_rects,
                    is_full,
                },
                pass_ts,
            );
            if let Some(slot_idx) = ts_slot {
                self.timestamps.end_and_resolve(slot_idx, &mut encoder);
                used_ts_slot = Some(slot_idx);
            }
            command_buffer = Some(encoder.finish());
        }
        let cpu_encode_ns = encode_clock.elapsed_ns();

        let submit_clock = Clock::start();
        if let Some(cmd) = command_buffer {
            queue.submit(Some(cmd));
            if let Some(slot_idx) = used_ts_slot {
                self.timestamps.start_async_read(slot_idx);
            }
        }
        let cpu_submit_ns = submit_clock.elapsed_ns();

        let recorded_present = if explicit_full || (was_layered && is_full) {
            vec![PixelRect::full(target_extent)]
        } else {
            present_damage
        };
        self.damage.push_frame(&recorded_present, buffer_age, target_extent);
        if let Some(active_scene) = scene
            && !redraw_rects.is_empty()
            && (is_full || !recorded_present.is_empty())
        {
            let snap = next_snapshot.unwrap_or_else(|| {
                LayerSnapshot::capture(&self.renderer, active_scene, 0..active_scene.display_list.commands.len(), target_extent)
            });
            self.commit_layer_snapshot(0, snap);
        }

        let damage_px: u64 = redraw_rects.iter().map(|r| r.area()).sum();
        let base_damage = if is_full { vec![PixelRect::full(target_extent)] } else { recorded_present.clone() };
        LayerRenderOutput {
            profile: FrameProfile {
                cpu_prepare_ns,
                cpu_encode_ns,
                cpu_submit_ns,
                gpu_pass_ns,
                alloc_count,
                damage_px,
                full_redraw: is_full,
                draw_calls,
                present_damage: recorded_present,
            },
            base_damage,
            elevated_damage: retired_elevated_damage,
        }
    }
}

#[cfg(test)]
mod step_area_tests {
    use super::*;

    #[test]
    fn fractional_histogram_bins_cover_the_interior_once_and_preserve_a_subpixel_peak() {
        for scale in [1., 1.25, 2.] {
            let plot = Rect::new(3.25, 4.5, 231., 160.).scale(scale);
            let size = [500, 350];
            for heights in [vec![1.; 256], (0..256).map(|i| if i == 17 { 1. } else { 0. }).collect()] {
                let mut pixels = vec![0.; size[0] as usize * size[1] as usize];
                step_area_spans(plot, &heights, plot.to_pixel_rect(1., size), |span, coverage| {
                    assert_eq!(span.x.fract(), 0.);
                    assert_eq!(span.y.fract(), 0.);
                    assert_eq!(span.height.fract(), 0.);
                    for y in span.y as usize..span.max_y() as usize {
                        let pixel = &mut pixels[y * size[0] as usize + span.x as usize];
                        assert_eq!(*pixel, 0., "separate alpha blends cover the same device pixel");
                        *pixel = coverage;
                    }
                });
                if heights[0] == 1. {
                    for y in plot.y.ceil() as usize..plot.max_y().floor() as usize {
                        for x in plot.x.ceil() as usize..plot.max_x().floor() as usize {
                            assert!((pixels[y * size[0] as usize + x] - 1.).abs() < 0.0001);
                        }
                    }
                }
                let actual = pixels.iter().map(|&a| f64::from(a)).sum::<f64>();
                let expected = f64::from(plot.width * plot.height * heights.iter().sum::<f32>() / 256.);
                assert!((actual - expected).abs() < 0.05, "{actual} vs {expected}, {scale}x");
            }
        }
    }
}

#[cfg(test)]
mod corner_mask_tests {
    use super::*;

    #[test]
    fn window_corners_intersect_checks_only_corner_boxes_and_zero_radius() {
        let clip = [1600.0, 1000.0, 12.0];
        assert!(!window_corners_intersect([1600.0, 1000.0, 0.0], PixelRect::new(0, 0, 1600, 1000)));
        assert!(window_corners_intersect(clip, PixelRect::new(0, 0, 8, 8)));
        assert!(window_corners_intersect(clip, PixelRect::new(1590, 0, 10, 10)));
        assert!(window_corners_intersect(clip, PixelRect::new(0, 990, 10, 10)));
        assert!(window_corners_intersect(clip, PixelRect::new(1590, 990, 10, 10)));
        assert!(!window_corners_intersect(clip, PixelRect::new(200, 200, 400, 300)));
        assert!(!window_corners_intersect(clip, PixelRect::new(200, 0, 400, 40)));
        assert!(!window_corners_intersect(clip, PixelRect::new(0, 200, 40, 400)));
    }
}

#[cfg(test)]
mod motion_snap_tests {
    use super::*;

    #[test]
    fn l16_a_dragged_tab_and_body_keep_whole_device_pixels_with_no_uncovered_row_between_them() {
        let (tab_rect, body_rect) = (Rect::new(0.0, 0.0, 96.0, 30.4), Rect::new(0.0, 0.0, 320.0, 200.0));
        for scale in [1.0, 1.5, 1.7, 2.0] {
            let place = |offset: [f32; 2], moving: bool| {
                let mut transforms = ctk_scene::TransformTree::new();
                let panel = transforms.push(None, offset, [1.0, 1.0]);
                transforms.set_moving(panel, moving);
                let tab = transforms.push(Some(panel), [12.25, 0.0], [1.0, 1.0]);
                let body = transforms.push(Some(panel), [0.0, 30.4], [1.0, 1.0]);
                transforms.resolve();
                (surface_pixels(&transforms, tab, tab_rect, scale), surface_pixels(&transforms, body, body_rect, scale))
            };
            let (resting_tab, resting_body) = place([40.0, 60.0], false);
            for offset in [[40.0, 60.0], [40.13, 60.37], [41.5, 59.5], [43.77, 64.81], [97.31, 10.49]] {
                let (tab, body) = place(offset, true);
                for edge in [tab.x, tab.y, tab.max_y(), body.y, body.max_y()] {
                    assert_eq!(edge.fract(), 0.0, "a moving edge lands on a device row at {scale}x, offset {offset:?}: {tab:?} {body:?}");
                }
                assert_eq!(tab.max_y(), body.y, "no row between tab and body at {scale}x, offset {offset:?}");
                assert_eq!((tab.width, tab.height, body.height), (resting_tab.width, resting_tab.height, resting_body.height),
                    "a dragged surface keeps its resting device size at {scale}x, offset {offset:?}");
                assert_eq!(tab.x - body.x, resting_tab.x - resting_body.x, "contents move by one device offset at {scale}x");
            }
        }
    }
}
