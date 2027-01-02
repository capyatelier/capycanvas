//! GPU-resident implementation of Layer's GPU canvas contract.
//!
//! All paint-layer and composite pixels remain in GPU textures. Explicit export
//! and bounded asynchronous UI thumbnails and explicit color samples are the only
//! readbacks.
#![cfg_attr(target_arch = "wasm32", allow(clippy::arc_with_non_send_sync))]
#![cfg_attr(test, allow(unused_must_use))]

pub use display_geometry::{DrawableTarget, OutputScale};

pub mod native_tiles;
pub mod snapshot;
pub mod local_tone;
mod analysis_compute;
mod dehaze;
pub mod object_network;
pub mod effect_analysis;
mod attached;
pub use attached::AttachedRenderer;
mod portable_blend;
mod target_geometry;
mod pixel_rect;
mod submission;
#[cfg(not(target_arch="wasm32"))]
mod device_poll;
mod resident;
mod residency;
use layer_core::raster::RasterPlane;
use submission::ColorPass;
use pixel_rect::{DocRect, PixelRect, fill_pages, page_coordinates, page_rect, pixel_rect};
use raster::staging::Output as RasterOutput;

use layer_core::{
    AssetId, BrushAccumulation, BrushBlendMode, BrushExecution,
    BrushTip,
    LiquifyMode,
    StrokeId,
};
use layer_core::authored::{OccurrenceHandle, OccurrenceContent, SourceTarget, EvaluationContext};
use layer_core::{SceneView, SceneSnapshot, SceneScope};
use layer_render::{
    CanvasRenderer, Dab, DabBatch, DabBatchKind, DabMode, FramePacket, HostImage, PixelFormat,
    ReadbackImage,
};
use std::{borrow::Cow, fmt, mem, num::NonZeroU64, sync::{Arc, mpsc}, time::Duration};
pub(crate) type IdMap<K, V> = std::collections::HashMap<K, V, layer_core::authored::vector::IdBuild>;
pub(crate) type IdSet<K> = std::collections::HashSet<K, layer_core::authored::vector::IdBuild>;

mod builtin_masks;
mod paper;
#[cfg(test)]
mod kernel_spirv;
#[cfg(test)]
mod wgsl_source_tests;
#[cfg(test)]
mod rail_glass_tests;
mod color_sample;
mod source_access;
pub use source_access::pending_rasters;
mod material_sources;
mod brush_tiles;
mod dry_material;
mod destination_material;
mod liquify;
mod watercolor;
mod liquify_sources;
mod brush_stamp;
mod changed_cells;
mod material_tiles;
mod page_list;
mod bindings;
use brush_tiles::BrushTile;
#[cfg(not(target_arch = "wasm32"))]
mod export_readback;
mod view_color;
mod working_color;
#[cfg(test)]
mod flat_areas_tests;
#[cfg(test)]
mod tile_preparation_tests;
#[cfg(test)]
mod gigapixel_tests;
pub use view_color::SdrSurfaceColor;
mod raster;
mod deferred;
mod compile;
#[cfg(any(target_arch = "wasm32", test, feature = "test-support"))]
pub use compile::CompileFrameWake;
pub use telemetry::{GPU_PHASES, gpu_phase_name};
#[cfg(target_arch = "wasm32")]
pub use compile::CompileFrameDriver;
#[cfg(any(test, feature = "test-support"))]
pub use compile::web_pacer;
mod paint_transform;
mod upload_capacity;
#[cfg(all(test,not(target_arch="wasm32")))]
mod upload_capacity_tests;
mod pixel_transform;
mod object_sampling;
mod vector;
pub mod browser_decode;
mod object_image_mips;
mod moving_projection;
use moving_projection::MovingProjection;
pub use scene::sources::PreparedSourcePixels as PreparedImagePixels;
pub use object_image_mips::{prepare_image_tile, prepare_raster_tile,prepare_image_tile_from_bytes,prepare_raster_tile_from_bytes};
pub use object_sampling::prepare_nearest_coordinates;
#[cfg(target_arch = "wasm32")]
pub type BrowserImageDecoder = std::rc::Rc<dyn Fn(Arc<layer_core::color::source::SourceImage>, [u32; 2], layer_core::color::RgbSpace)
    -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<PreparedImagePixels, String>>>>>;
#[cfg(target_arch="wasm32")]
pub type BrowserRasterDecoder = std::rc::Rc<dyn Fn(Arc<layer_core::raster::TileBlob>, layer_core::color::RgbSpace, layer_core::color::RgbSpace, bool)
    -> std::pin::Pin<Box<dyn std::future::Future<Output=Result<PreparedImagePixels,String>>>>>;
#[cfg(target_arch="wasm32")]
pub type BrowserNearestCoordinateDecoder = std::rc::Rc<dyn Fn([f64;6],[u32;2],u32,u32)
    -> std::pin::Pin<Box<dyn std::future::Future<Output=Result<Arc<Vec<u8>>,String>>>>>;
use deferred::{Compilation, CompileMode, Deferred};
mod pipeline_device;
#[cfg(not(target_arch = "wasm32"))]
mod saved_pipelines;
#[cfg(not(target_arch = "wasm32"))]
mod shader_trail;
#[cfg(not(target_arch = "wasm32"))]
pub use saved_pipelines::SavedPipelines;
mod renderer_factory;
mod memory;
mod warm;
pub use memory::new_drawing_working_bytes as new_drawing_memory_requirement;
pub use renderer_factory::RendererFactory;
use pipeline_device::PipelineDevice;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod startup_pixels_tests;
mod startup;
pub use startup::{StartupProgress, ShaderDocument, ShaderBrushKey};
#[cfg(not(target_arch = "wasm32"))]
pub use startup::{finish_shader_compiler_shutdown, stop_shader_compilers};
pub use startup::ShaderActivity;
#[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
pub use startup::enqueue_compiler_failure;
mod effect_validation;
mod effects;
mod shader_limits;
mod gradient;
mod flood;
mod frame_timing;
mod frame_pace;
pub mod performance_trace;
mod layer_masks;
#[cfg(test)]
mod layer_tests;
#[cfg(test)]
mod taper_tests;
#[cfg(test)]
mod symmetry_tests;
#[cfg(test)]
mod hard_ink_tests;
#[cfg(test)]
mod stamp_lead_tests;
#[cfg(test)]
mod delivered_pixel_tests;
#[cfg(test)]
mod stroke_start_tests;
#[cfg(test)]
mod cold_camera_storm;
mod frame_demand;
pub use frame_demand::{classify, Consumer, Deadline, Demand, DemandState, DISPLAY_POLL, Head, HeadHold, Input, Outlook, Stamp, WorkerFacts};
mod schedule;
#[cfg(test)]
mod test_support;
mod present;
mod present_transition;
pub use present_transition::HeldCanvas;
mod backdrop_blur;
pub use backdrop_blur::{BackdropBlurStyle, BackdropRegion};
mod present_picker;
mod artwork;
mod display_precision;
mod display_mips;
#[cfg(any(target_os = "linux", target_os = "android", target_os = "windows", target_vendor = "apple"))]
mod display_memory;
#[cfg(not(target_arch = "wasm32"))]
mod memory_sample;
mod present_damage;
mod present_screen;
mod region_requests;
mod region_sources;
mod retouch_sources;
mod scene;
mod stamp;
mod selection_clip;
mod selection_refine;
mod selection_paint;
mod selection_previews;
mod selection_readback;
mod stamp_lead;
mod tonal;
mod telemetry;
pub use frame_timing::{GpuFrameSample, GpuFrameTimer, GpuFrameTimingStats};
mod thumbnails;
pub use thumbnails::ThumbnailBatch;
mod source_thumbnails;
pub use present::{
    HdrViewMode, OverviewPlacement, TargetRetention, ViewportPresenter,
    surface_supports_identity_transform,
};
pub use present_screen::ScreenCheck;

// RGB stores encode(linear RGB * alpha); sampling/blending uses Float32 linear
// premultiplied values. Alpha is ordinary, unencoded UNORM8 coverage.
const EXPORT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const WARM_COVERAGE_PAGES: usize = 16;
const PUBLISHED_REVISIONS: usize = 16;
const WARM_SPARE_PAGES: usize = 8;
const INITIAL_DAB_BYTES: u64 = 4 * 1024 * 1024;
const INITIAL_STYLE_RECORDS: usize = 128;
const INITIAL_TARGET_RECORDS: usize = 257;
const READBACK_TIMEOUT: Duration = layer_core::raster::CAPTURE_TIMEOUT;
const WHITE_MASK_ASSET: &str = "builtin:brush-tip/solid-white-v1";
const PAGE_SIZE: u32 = 256;
// Queries consume each group before its source slots can be reused. This also
// fits the portable sixteen sampled-texture bindings per shader stage.
const SOURCE_SLOTS: usize = 16;
const SCALAR_PAGE_BYTES: u64 = PAGE_SIZE as u64 * PAGE_SIZE as u64;

pub(crate) fn initialized_buffer(device: &wgpu::Device, descriptor: &wgpu::util::BufferInitDescriptor<'_>) -> Result<wgpu::Buffer, GpuRasterError> {
    let size = descriptor.contents.len() as u64;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: descriptor.label, size: size.next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT), usage: descriptor.usage,
        mapped_at_creation: size != 0,
    });
    if size != 0 {
        buffer.get_mapped_range_mut(..).map_err(|e| GpuRasterError::MapFailed(e.to_string()))?
            .slice(..descriptor.contents.len()).copy_from_slice(descriptor.contents);
        buffer.unmap();
    }
    Ok(buffer)
}

/// Uploads are encoded at their point of use on every host. Queue::write_buffer
/// runs before submitted commands, so it cannot replace ordered copies when
/// source decoding, brush neighborhoods and publication reuse uniform offsets.
struct Uploads {
    belt: wgpu::util::StagingBelt,
    device: PipelineDevice,
    chunk_size: u64,
    retained: residency::Charge,
    chunks: std::collections::HashSet<wgpu::Buffer>,
    written: u64,
    outstanding: Arc<residency::Tier>,
}
impl Uploads {
    fn memory_bytes(&self) -> [u64; 2] {
        let inflight = self.outstanding.used().saturating_add(self.written);
        [self.retained.bytes(), inflight]
    }
    fn trim_unused(&mut self, limit: u64) -> u64 {
        let [retained, inflight] = self.memory_bytes();
        if retained <= limit || inflight != 0 { return 0; }
        self.belt = wgpu::util::StagingBelt::new((*self.device).clone(), self.chunk_size);
        self.chunks.clear();
        self.retained.resize(0);
        retained
    }
    fn new(device: &PipelineDevice, chunk_size: u64) -> Self { Self::within(device, chunk_size, &Default::default()) }
    fn within(device: &PipelineDevice, chunk_size: u64, retaining: &Arc<residency::Tier>) -> Self {
        let chunk_size = if cfg!(target_arch = "wasm32") { 0 } else { chunk_size };
        Self {
            belt: wgpu::util::StagingBelt::new((**device).clone(), chunk_size),
            device: device.for_resource(), chunk_size, retained: retaining.charge(0), chunks: Default::default(), written: 0,
            outstanding: Default::default(),
        }
    }
    fn allocate(&mut self, size: wgpu::BufferSize, alignment: u64) -> wgpu::BufferSlice<'_> {
        #[cfg(target_arch = "wasm32")]
        self.belt.finish();
        let slice = self.belt.allocate(size, wgpu::BufferSize::new(alignment).unwrap());
        if slice.offset() == 0 {
            let bytes = slice.buffer().size();
            self.written = self.written.saturating_add(bytes);
            if !self.chunks.contains(slice.buffer()) {
                self.chunks.insert(slice.buffer().clone());
                self.retained.resize(self.retained.bytes().saturating_add(bytes));
            }
        }
        slice
    }
    fn write(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Buffer,
        bytes: &[u8],
    ) -> Result<(), GpuRasterError> {
        self.write_at(encoder, target, 0, bytes)
    }
    fn write_at(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Buffer,
        offset: u64,
        bytes: &[u8],
    ) -> Result<(), GpuRasterError> {
        self.write_mapped(encoder, target, offset, bytes.len() as u64,
            |mapped| mapped.copy_from_slice(bytes))
    }
    fn write_mapped(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Buffer,
        offset: u64,
        size: u64,
        fill: impl FnOnce(&mut wgpu::BufferViewMut),
    ) -> Result<(), GpuRasterError> {
        let size = wgpu::BufferSize::new(size).ok_or(GpuRasterError::SizeOverflow)?;
        // StagingBelt::write_buffer unwraps mapping failures. Allocate the
        // same reusable slice and let device-loss errors reach the host.
        let slice = self.allocate(size, wgpu::COPY_BUFFER_ALIGNMENT);
        {
            let mut mapped = slice.get_mapped_range_mut()
                .map_err(|error| GpuRasterError::MapFailed(format!("upload buffer staging: {error}")))?;
            fill(&mut mapped);
        }
        encoder.copy_buffer_to_buffer(
            slice.buffer(),
            slice.offset(),
            target,
            offset,
            size.get(),
        );
        #[cfg(test)]
        test_support::PassCounts { buffer_writes: 1, ..Default::default() }.record();
        Ok(())
    }
    /// Write directly into reusable mapped staging storage. The copy stays at
    /// its point of use, before a decoder can reuse the same input texture.
    fn write_texture(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
        bytes_per_row: u32,
        fill: impl FnOnce(&mut wgpu::BufferViewMut),
    ) -> Result<(), GpuRasterError> {
        self.write_texture_region(encoder, texture, Default::default(), texture.size(), bytes_per_row, fill)
    }
    fn write_tile(&mut self, encoder: &mut wgpu::CommandEncoder, tile: &source_access::TileTexture, bytes_per_row: u32,
        fill: impl FnOnce(&mut wgpu::BufferViewMut)) -> Result<(), GpuRasterError> {
        self.write_texture_region(encoder, tile.raw(), tile.as_image_copy().origin, tile.size(), bytes_per_row, fill)
    }
    fn write_texture_region(&mut self, encoder:&mut wgpu::CommandEncoder, texture:&wgpu::Texture,
        origin:wgpu::Origin3d, extent:wgpu::Extent3d, bytes_per_row:u32, fill:impl FnOnce(&mut wgpu::BufferViewMut),
    )->Result<(),GpuRasterError> {
        let size = wgpu::BufferSize::new(u64::from(bytes_per_row) * u64::from(extent.height))
            .ok_or(GpuRasterError::SizeOverflow)?;
        let slice = self.allocate(size, u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT));
        {
            let mut mapped = slice.get_mapped_range_mut()
                .map_err(|error| GpuRasterError::MapFailed(format!("upload texture staging: {error}")))?;
            fill(&mut mapped);
        }
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer: slice.buffer(),
                layout: wgpu::TexelCopyBufferLayout {
                    offset: slice.offset(), bytes_per_row: Some(bytes_per_row),
                    rows_per_image: Some(extent.height),
                },
            },
            wgpu::TexelCopyTextureInfo {origin,..texture.as_image_copy()}, extent,
        );
        Ok(())
    }
    fn finish(&mut self, encoder: &submission::CommandEncoder) {
        if let Some(flight) = self.close(encoder) { encoder.hold(flight); }
    }
    fn finish_raw(&mut self, encoder: &wgpu::CommandEncoder) {
        if let Some(flight) = self.close(encoder) { self.device.on_encoder_done(encoder,move || drop(flight)); }
    }
    fn close(&mut self, encoder: &wgpu::CommandEncoder) -> Option<residency::Charge> {
        self.belt.finish_and_recall_on_submit(encoder);
        let bytes = std::mem::take(&mut self.written);
        (bytes != 0).then(|| self.outstanding.charge(bytes))
    }
}

impl WgpuRasterizer {
    async fn submit_capture(&mut self,encoder:submission::CommandEncoder,idle:bool)->Result<(),GpuRasterError> {
        if cfg!(target_arch="wasm32") && !idle && self.uploads.memory_bytes()[1]<=16*1024*1024 {encoder.submit(&self.queue);return Ok(());}
        #[cfg(test)]
        if idle {test_support::PassCounts {gpu_waits:1,..Default::default()}.record();}
        encoder.submit_and_wait(&self.device,&self.queue).await.map_err(GpuRasterError::Color)
    }
}

struct DisplayRetirement {
    _charge:residency::Charge,
    #[cfg(not(target_arch="wasm32"))]
    _scratch:(Vec<PageSurface>,Vec<scene::Image>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkCounters {
    pub dabs: u64,
    pub passes: u64,
    pub composited_pixels: u64,
    pub tile_misses: u64,
    pub paint_pages: u64,
    pub preview_pages: u64,
    pub resident_pages: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GpuRasterMetrics {
    pub submissions: u64,
    pub command_passes: u64,
    pub dabs: u64,
    pub raster_candidate_pixels: u64,
    pub composited_pixels: u64,
    /// Texels that display level reductions read: four for each filtered
    /// sample and one for each load.
    pub display_reduction_reads: u64,
    pub frame_composited_pages: Vec<(i32, [u32; 2])>,
    /// 16-pixel tiles the vector coverage kernel drew.
    pub vector_tiles: u64,
    /// Layer pages reduced into thumbnail levels.
    pub thumbnail_pages: u64,
    pub paint_pages: u64,
    pub preview_pages: u64,
    pub coverage_pages: u64,
    pub material_pages: u64,
    pub raster_backing_reserved_bytes: u64,
    /// Peak native source upload charge. Packed imports include CPU/GPU packing
    /// tiles; tiled sources charge in-flight staging here and their fixed GPU
    /// cache in scene storage. Excludes retained source bytes and driver overhead.
    pub source_upload_peak_bytes: u64,
    pub source_upload_submissions: u64,
    pub source_tile_hits: u64,
    pub source_tile_misses: u64,
    pub source_tile_evictions: u64,
    /// Transform previews kept at their last pose because a pixel would read
    /// more source than one pass binds.
    pub transform_reach_refusals: u64,
    pub moving_image_evictions: u64,
    pub material_sample_storage_bytes: u64,
    /// Latest submitted frame's elapsed CPU phases when telemetry is enabled:
    /// preparation, committed paint, native capture encoding, prediction,
    /// composition, and submission/publication. These include waits.
    pub frame_cpu_ms: [f64; 6],
    /// Material binding elapsed CPU phases for the latest telemetry frame:
    /// source bounds, source preparation, gather bindings, gather encoding,
    /// and the final/nearby material binding. These include waits.
    pub material_cpu_ms: [f64; 5],
    /// Completed intermediate display batches; the final batch stays in the
    /// ordinary frame submission so presentation does not wait on the CPU.
    pub display_composition_submissions: u64,
    /// Successful final submissions of native color/scalar restore batches.
    /// Upload-ceiling drains are counted separately in source_upload_submissions.
    pub native_restore_submissions: u64,
    /// Native physical-filter window execution, separate from source uploads.
    /// Pixel caches include clipping uniforms here, but exclude tile scratch,
    /// paint, the full composite and driver allocations.
    pub image_window_submissions: u64,
    pub image_window_peak_bytes: u64,
    /// Awaited exact object sampling submissions of snapshot captures.
    pub object_drain_submissions: u64,
    pub native_effect_reuse_candidate_cells:u64,
    pub native_effect_forced_cells:u64,
}

pub fn rendering_features(adapter: &wgpu::Adapter) -> wgpu::Features {
    adapter.features()
        & (wgpu::Features::FLOAT32_FILTERABLE
            | wgpu::Features::FLOAT32_BLENDABLE
            | wgpu::Features::PIPELINE_CACHE
            | wgpu::Features::SHADER_F16)
        | native_tiles::native_in_place_features(adapter)
}

pub fn rendering_limits(supported: wgpu::Limits) -> wgpu::Limits {
    let full = supported.max_compute_workgroup_storage_size >= 16384;
    let mut limits = wgpu::Limits::downlevel_defaults().using_resolution(supported);
    if full { limits.max_compute_workgroup_storage_size = limits.max_compute_workgroup_storage_size.max(16384); }
    limits
}

const SMALL_CARD_BYTES: u64 = 4 << 30;

pub fn memory_hints(adapter: &wgpu::Adapter) -> wgpu::MemoryHints {
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "windows"))]
    let card = display_memory::card_bytes(adapter);
    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "windows")))]
    let card = { let _ = adapter; None };
    block_hints(card)
}

fn block_hints(card_bytes: Option<u64>) -> wgpu::MemoryHints {
    let block = if card_bytes.is_some_and(|bytes| bytes <= SMALL_CARD_BYTES) { 4 << 20 } else { 16 << 20 };
    wgpu::MemoryHints::Manual { suballocated_device_memory_block_size: block..block }
}

pub fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload.downcast_ref::<String>().cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|message| (*message).to_owned()))
        .unwrap_or_else(|| "Panicked without a message".into())
}

/// Unit tests and `software-adapter-tests` builds admit a CPU adapter while
/// `LAYER_TEST_SOFTWARE_GPU` is set. Production hosts always require hardware.
pub fn software_adapter_tests() -> bool {
    cfg!(any(test, feature = "software-adapter-tests"))
        && std::env::var_os("LAYER_TEST_SOFTWARE_GPU").is_some()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GpuRasterError {
    Color(String),
    CaptureBudget { required: u64, limit: u64 },
    WholeDrawingFilter { required: u64, limit: u64 },
    SourceWorkingSetExceeded,
    StrokeMemory,
    NotReady,
    Waiting(frame_demand::Waiting),
    NotPublished,
    Invariant(&'static str),
    StaleExpression,
    AdapterUnavailable,
    HardwareAdapterRequired,
    DeviceRequest(String),
    InvalidExtent,
    ThumbnailUnavailable(layer_render::ThumbnailTarget),
    ExtentUnsupported,
    InvalidImage,
    MissingBrushMask(AssetId),
    MissingPaintLayer(SourceTarget),
    UnsupportedBrushFeature(&'static str),
    InvalidDabRange,
    InvalidTransform(&'static str),
    TransformReach,
    MultiplePreviewLayers,
    SizeOverflow,
    UploadLimit {required:u64,limit:u64},
    UploadAllocationFailed,
    MapFailed(String),
    WaitFailed(String),
    FilterPreviewCancelled,
    Effect(String),
}

impl fmt::Display for GpuRasterError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Color(message) => write!(formatter, "color: {message}"),
            Self::NotReady | Self::Waiting(_) => formatter.write_str("Canvas inputs are not ready"),
            Self::NotPublished => formatter.write_str("Canvas pixels are not published yet"),
            Self::Invariant(message) => write!(formatter, "Renderer invariant failed: {message}"),
            Self::StaleExpression => formatter.write_str("Composite expression no longer exists"),
            Self::SourceWorkingSetExceeded => formatter.write_str("Source working set exceeds the decoded tile budget"),
            Self::StrokeMemory => formatter.write_str("Not enough memory to finish this edit"),
            Self::CaptureBudget { required, limit } => write!(formatter,
                "Snapshot dependency plan requires {required} bytes; limit is {limit}"),
            Self::WholeDrawingFilter { required, limit } => write!(formatter,
                "Document-wide filters require up to {required} bytes of image pixels; the live filter limit is {limit} bytes"),
            Self::Effect(message) => write!(formatter, "effect shader: {message}"),
            Self::FilterPreviewCancelled => formatter.write_str("Filter preview source changed"),
            Self::AdapterUnavailable => {
                formatter.write_str("no compatible wgpu adapter is available")
            }
            Self::HardwareAdapterRequired => {
                formatter.write_str("canvas painting requires a hardware GPU adapter")
            }
            Self::DeviceRequest(message) => {
                write!(formatter, "could not create wgpu device: {message}")
            }
            Self::InvalidExtent => formatter.write_str("canvas extent must be non-zero"),
            Self::ThumbnailUnavailable(target) => write!(formatter, "Thumbnail target is no longer available: {target:?}"),
            Self::ExtentUnsupported => {
                formatter.write_str("canvas extent exceeds the adapter limit")
            }
            Self::InvalidImage => formatter.write_str("invalid image data"),
            Self::MissingBrushMask(id) => write!(formatter, "brush mask is not prepared: {}", id.0),
            Self::MissingPaintLayer(id) => {
                write!(formatter, "paint source is not available: {:?}", id)
            }
            Self::UnsupportedBrushFeature(feature) => {
                write!(
                    formatter,
                    "brush feature is not implemented by the GPU renderer: {feature}"
                )
            }
            Self::InvalidDabRange => formatter.write_str("dab batch references an invalid range"),
            Self::InvalidTransform(message) => formatter.write_str(message),
            Self::TransformReach => formatter.write_str("A transformed pixel reads more of its source than one pass binds"),
            Self::MultiplePreviewLayers => {
                formatter.write_str("one frame cannot preview strokes on multiple layers")
            }
            Self::UploadLimit {required,limit}=>write!(formatter,"Canvas upload requires {required} bytes; device limit is {limit}"),
            Self::UploadAllocationFailed=>formatter.write_str("Could not allocate canvas upload memory"),
            Self::SizeOverflow => formatter.write_str("GPU buffer size overflow"),
            Self::MapFailed(message) => write!(formatter, "GPU readback mapping failed: {message}"),
            Self::WaitFailed(message) => write!(formatter, "GPU completion wait failed: {message}"),
        }
    }
}

impl GpuRasterError {
    pub(crate) fn is_preparation_pending(&self)->bool {matches!(self,Self::NotReady|Self::Waiting(_)|Self::NotPublished|Self::SourceWorkingSetExceeded)}
}
impl std::error::Error for GpuRasterError {}

struct PaintLayer {
    id: SourceTarget,
    pages: page_list::PageList<LayerPage>,
    coverage_pages: page_list::PageList<StrokeCoveragePage>,
    watercolor_wetness_pages: page_list::PageList<WatercolorWetnessPage>,
    watercolor: Option<WatercolorLayerStyle>,
}
impl PaintLayer {
    fn take_spare(&mut self, index: usize) -> Option<resident::Resident<PageSurface>> {
        let page = &mut self.pages[index];
        let mut spare = page.secondary.take()?;
        if page.active_secondary {
            std::mem::swap(&mut page.primary, &mut spare);
            page.primary_needs_clear = false;
        }
        page.active_secondary = false;
        Some(spare)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct WatercolorLayerStyle {
    wet_edge: f32,
    burnt_edge: f32,
    edge_width: f32,
}

impl WatercolorLayerStyle {
    fn radius(self) -> u32 {
        (self.edge_width.clamp(1.0, 16.0) * 2.0).ceil() as u32
    }
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MaterialOperation {
    Deposit = 0,
    Coverage = 1,
    Liquify = 2,
    Smudge = 3,
    Clone = 6,
    Mask = 7,
}

/// Brushes whose output pixels read only the same pixel of their destination
/// and of per-page inputs, so tiles, dab ranges and damage stay per page.
fn pointwise(style: &layer_render::DabStyle) -> bool {
    style.execution == BrushExecution::Dry || style.execution.retouches()
}

fn lies_over_stroke_start(style: &layer_render::DabStyle) -> bool {
    pointwise(style)
        && (style.opacity < 1.
            || style.mode == DabMode::Paint
                && style.rendering.accumulation == BrushAccumulation::Uniform
                && style.rendering.blend_mode != BrushBlendMode::Normal)
}

fn ordered_dither(style: &layer_render::DabStyle) -> bool {
    style.execution == BrushExecution::Smudge && style.blender.kind == layer_core::BlenderKind::Dither
}

fn stable_blender(style: &layer_render::DabStyle) -> bool {
    style.execution == BrushExecution::Smudge
        && matches!(style.blender.kind, layer_core::BlenderKind::Dither | layer_core::BlenderKind::Scatter)
}

fn writes_coverage(style: &layer_render::DabStyle, from_persistent: bool) -> bool {
    BrushPassPlan::for_style(style).coverage && (!from_persistent || destination_material::display_sized(style))
}

fn stroke_coverage_slabs(style: &layer_render::DabStyle) -> u32 {
    1 + u32::from(ordered_dither(style))
}

pub(crate) fn reduced_preview_level_cap(batch: &DabBatch, dabs: &[Dab]) -> u32 {
    let start = batch.first_dab as usize;
    let end = start.saturating_add(batch.dab_count as usize);
    let min_diameter = dabs.get(start..end).unwrap_or(&[]).iter()
        .filter(|d| d.flow > 0. && d.color_rgba_linear[3] > 0.)
        .fold(f32::INFINITY, |min, d| {
            let mut r = d.radii[0].min(d.radii[1]);
            if d.previous[0] > 0. {
                r = r.min(d.previous[0]).min(d.previous[1]);
            }
            min.min(2. * r)
        });
    if !min_diameter.is_finite() {
        return u32::MAX;
    }
    (min_diameter.floor().max(1.) as u32).ilog2()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BrushEncodingTarget {
    Persistent,
    Preview { from_persistent: bool },
}

impl BrushEncodingTarget {
    fn is_preview(self) -> bool {
        matches!(self, Self::Preview { .. })
    }
}

fn has_brush_work(batch: &DabBatch) -> bool {
    batch.dab_count > 0 || batch.style.liquify.as_ref().is_some_and(|c| c.amount.is_some()
        || batch.kind == DabBatchKind::Preview && !batch.stroke_start)
}

fn prepared_raster_output<T>(output: Option<T>) -> Result<T, GpuRasterError> {
    #[cfg(test)]
    if output.is_none() { test_support::PassCounts { raster_output_misses: 1, ..Default::default() }.record(); }
    debug_assert!(output.is_some(), "accepted raster output is not prepared");
    output.ok_or(GpuRasterError::Invariant("accepted raster output is not prepared"))
}

fn prepared_brush_error(error:GpuRasterError)->GpuRasterError {
    if error.is_preparation_pending() {GpuRasterError::Invariant("prepared brush input expectation is missing")}else {error}
}

#[derive(Clone, Copy)]
struct BrushEncodingContext<'a> {
    source:SceneView<'a>,
    batches: &'a [DabBatch],
    dabs: &'a [Dab],
    tiles: &'a [BrushTile],
    target_extent: [u32; 2],
    target: BrushEncodingTarget,
}

pub(crate) fn is_stamp_batch(batch: &DabBatch) -> bool {
    !matches!(batch.kind, DabBatchKind::RasterOperation(_)) && batch.style.is_stamp()
}

pub(crate) fn is_pooled_contact_batch(batch: &DabBatch) -> bool {
    !matches!(batch.kind, DabBatchKind::RasterOperation(_))
        && !batch.style.is_stamp()
        && batch.style.pooled_contact
}

pub(crate) fn uses_stamp_storage_batch(batch: &DabBatch) -> bool {
    !matches!(batch.kind, DabBatchKind::RasterOperation(_)) && batch.style.uses_stamp_storage()
}

pub(crate) fn preview_batch(batch: &DabBatch) -> bool {
    batch.kind == DabBatchKind::Preview && !watercolor::simulated(batch)
}

/// Renderer-private compilation of a brush style into the passes and sparse
/// state it needs. Keeping this decision in one place prevents allocation,
/// preview, and encoding paths from drifting apart as brush features grow.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct BrushPassPlan {
    material: MaterialOperation,
    coverage: bool,
}

impl BrushPassPlan {
    fn for_target(style: &layer_render::DabStyle, mask: bool) -> Self {
        if mask { Self { material: MaterialOperation::Mask, coverage: false } } else { Self::for_style(style) }
    }
    fn for_style(style: &layer_render::DabStyle) -> Self {
        let grouped = pointwise(style) && style.opacity < 1.;
        let coverage = (style.rendering.accumulation == BrushAccumulation::Uniform
            && (!grouped || matches!(style.execution, BrushExecution::Clone | BrushExecution::Heal | BrushExecution::SpotHeal)))
            || (style.opacity < 1. && !grouped)
            || stable_blender(style);
        let material = match style.execution {
            BrushExecution::Liquify => MaterialOperation::Liquify,
            BrushExecution::Smudge => MaterialOperation::Smudge,
            BrushExecution::Clone | BrushExecution::Heal | BrushExecution::SpotHeal => MaterialOperation::Clone,
            BrushExecution::Dry | BrushExecution::Watercolor if coverage => MaterialOperation::Coverage,
            BrushExecution::Dry | BrushExecution::Watercolor => MaterialOperation::Deposit,
        };
        Self {
            material,
            coverage,
        }
    }
}

struct StrokeCoveragePage {
    coordinate: [u32; 2],
    primary: resident::Resident<PageSurface>,
    secondary: resident::Resident<PageSurface>,
    active_secondary: bool,
    // Persistent coverage restarts from zero when a stroke claims it: the
    // claiming batch reads the shared zero scalar. Prediction forks committed
    // coverage. Each batch writes the whole inactive surface.
    owner: Option<StrokeId>,
    state:Option<MaterialState>,
}

impl page_list::Placed for LayerPage { fn coordinate(&self) -> [u32; 2] { self.coordinate } fn place(&mut self, at: [u32; 2]) { self.coordinate = at; } }
impl page_list::Placed for StrokeCoveragePage { fn coordinate(&self) -> [u32; 2] { self.coordinate } fn place(&mut self, at: [u32; 2]) { self.coordinate = at; } }
impl page_list::Placed for WatercolorWetnessPage { fn coordinate(&self) -> [u32; 2] { self.coordinate } fn place(&mut self, at: [u32; 2]) { self.coordinate = at; } }

impl StrokeCoveragePage {
    fn shape(&self) -> (u32, bool) {
        (self.primary.size().height / self.primary.size().width, self.primary.format() == wgpu::TextureFormat::Rgba32Float)
    }
    fn fits(&self, style: &layer_render::DabStyle) -> bool { self.shape() == (stroke_coverage_slabs(style), stable_blender(style)) }

    fn release_bindings(&self) {
        for surface in [&self.primary, &self.secondary] {
            surface.clear_bindings();
        }
    }

    fn views(&self) -> Vec<wgpu::TextureView> {
        [&self.primary, &self.secondary].map(|surface| surface.value_view().clone()).into()
    }

    fn active(&self) -> &resident::Resident<PageSurface> {
        if self.active_secondary {
            &self.secondary
        } else {
            &self.primary
        }
    }
}

/// Persistent watercolor wetness on one sparse layer page.
struct WatercolorWetnessPage {
    coordinate: [u32; 2],
    surface: resident::Resident<PageSurface>,
    needs_clear: bool,
}

#[derive(Clone)]
struct MaterialState {
    stroke:StrokeId,
    input:raster::contents::Intent,
    version:layer_core::raster::ContentVersion,
}
impl MaterialState {
    fn matches(&self,stroke:StrokeId,input:&raster::contents::Intent)->bool {self.stroke==stroke && self.input.same_selection(input)}
}
enum MaterialOutputKind {Color,Coverage}
struct MaterialPublication {
    kind:MaterialOutputKind,
    coordinate:[u32;2],
    preview:Option<scene::PreviewVersion>,
    input:raster::contents::Intent,
    encoding:resident::Encoding,
}

struct MaterialWritten {
    kind:MaterialOutputKind,
    coordinate:[u32;2],
    preview:Option<scene::PreviewVersion>,
    input:raster::contents::Intent,
    written:resident::Written,
}

impl MaterialPublication {
    fn encoded(self,receipt:&submission::Submission)->MaterialWritten {
        MaterialWritten {kind:self.kind,coordinate:self.coordinate,preview:self.preview,input:self.input,written:self.encoding.publish(receipt)}
    }
}

struct MaterialJob {
    coordinate: [u32; 2],
    local: PixelRect,
    destination_secondary: bool,
    coverage_destination_secondary: Option<bool>,
    dabs: std::ops::Range<u32>,
    page_index: usize,
    coverage_index: Option<usize>,
}

struct StrokeStart {state:MaterialState,preview:Option<scene::PreviewVersion>,surface:resident::Resident<PageSurface>}
impl StrokeStart {
    fn matches(&self,stroke:StrokeId,input:&raster::contents::Intent,declaration:Option<&Arc<scene::PreviewDeclaration>>)->bool {
        self.state.matches(stroke,input) && self.preview.as_ref().is_none_or(|preview|declaration.is_some_and(|declaration|preview.same_declaration(declaration)))
    }
    fn storage_bytes(&self)->u64 {self.surface.charged_bytes()}
}
struct LayerPage {
    derived:Option<scene::PreviewVersion>,
    coordinate: [u32; 2],
    primary: resident::Resident<PageSurface>,
    // Inactive color is overwritten by a full-page copy or dry draw before use.
    // Only a new primary needs a separate clear.
    secondary: Option<resident::Resident<PageSurface>>,
    active_secondary: bool,
    primary_needs_clear: bool,
    stroke_start: Option<StrokeStart>,
}

struct PageSurface {
    preview: std::cell::Cell<Option<(SourceTarget,[u32;2])>>,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    material: Arc<bindings::MaterialBindings>,
    scene_output: std::cell::OnceCell<wgpu::BindGroup>,
    charge: Arc<residency::Charge>,
}

#[derive(Default)]
struct RetainedTextures(Vec<wgpu::Texture>);
impl RetainedTextures {
    fn insert(&mut self,texture:wgpu::Texture)->bool {
        match self.0.binary_search(&texture) {Ok(_)=>false,Err(index)=>{self.0.insert(index,texture);true}}
    }
}

fn animates(scene: layer_core::SceneView<'_>) -> bool {
    scene.order().iter().any(|&handle| scene.visible(handle) && scene.effect(handle).is_some_and(|effect| effect.animated()))
}

fn texture_bytes_for(
    size: wgpu::Extent3d,
    mip_level_count: u32,
    dimension: wgpu::TextureDimension,
    format: wgpu::TextureFormat,
) -> u64 {
    let (block_width, block_height) = format.block_dimensions();
    let block_bytes = u64::from(format.block_copy_size(None).unwrap());
    (0..mip_level_count).map(|level| {
        let size = size.mip_level_size(level, dimension).physical_size(format);
        u64::from(size.width / block_width)
            * u64::from(size.height / block_height)
            * u64::from(size.depth_or_array_layers)
            * block_bytes
    }).sum()
}
fn texture_bytes(texture: &wgpu::Texture) -> u64 {
    texture_bytes_for(texture.size(), texture.mip_level_count(), texture.dimension(), texture.format())
}
impl resident::Storage for PageSurface {fn storage_bytes(&self)->u64 {self.storage_bytes()}}
impl resident::TextureStorage for PageSurface {
    fn texture(&self)->&wgpu::Texture {&self.texture}
    fn view(&self)->&wgpu::TextureView {&self.view}
}
impl PageSurface {
    fn sharing(&self) -> Self {
        Self {
            texture:self.texture.clone(),view:self.view.clone(),
            preview:Default::default(),
            material:Default::default(),scene_output:Default::default(),
            charge:self.charge.clone(),
        }
    }
    fn discharge(&mut self) { self.charge = Arc::new(self.charge.tier().charge(0)); }
    fn scene_output(&self, r: &WgpuRasterizer, layout: &bindings::Layout) -> &wgpu::BindGroup {
        self.scene_output.get_or_init(|| bindings::group(&r.device, "scene page output", layout,
            [wgpu::BindingResource::TextureView(&self.view)]))
    }
    fn storage_bytes(&self) -> u64 {
        texture_bytes(&self.texture)
    }

    fn copy_from(&self, source: impl Into<source_access::TileTexture>, extent: wgpu::Extent3d, encoder: &mut crate::submission::CommandEncoder) {
        let source = &source.into();
        self.preview.set(None);
        encoder.copy_texture_to_texture(source.as_image_copy(), self.texture.as_image_copy(), extent);
    }

    fn clear(&self, zeros: &[wgpu::Texture; 2], encoder: &mut crate::submission::CommandEncoder) {
        let source = zeros.iter().find(|source| source.format() == self.texture.format())
            .expect("page format has an immutable zero source");
        self.preview.set(None);
        for y in (0..self.texture.height()).step_by(source.height() as usize) {
            encoder.copy_texture_to_texture(source.as_image_copy(), wgpu::TexelCopyTextureInfo {
                origin: wgpu::Origin3d { x: 0, y, z: 0 }, ..self.texture.as_image_copy()
            }, wgpu::Extent3d { width: self.texture.width(), height: source.height().min(self.texture.height() - y), depth_or_array_layers: 1 });
        }
    }
}

impl LayerPage {
    fn discharge(&mut self) {
        std::iter::once(&mut self.primary).chain(self.secondary.as_mut()).chain(self.stroke_start.as_mut().map(|start|&mut start.surface))
            .for_each(resident::Resident::discharge);
    }
    fn take_stroke_start(&mut self) -> Option<StrokeStart> {
        let start = self.stroke_start.take()?;
        let view = start.surface.value_view();
        for surface in self.surfaces() { surface.forget_bindings(std::slice::from_ref(view), &[]); }
        Some(start)
    }
    fn clear_stroke_start(&mut self) -> Option<wgpu::TextureView> {
        self.take_stroke_start().map(|start| start.surface.value_view().clone())
    }
    fn surfaces(&self) -> impl Iterator<Item = &resident::Resident<PageSurface>> {
        std::iter::once(&self.primary).chain(self.secondary.as_ref())
    }
    fn release_bindings(&self) {
        for surface in self.surfaces() { surface.clear_bindings(); }
    }
    fn surface(&self, secondary: bool) -> &resident::Resident<PageSurface> {
        if secondary {
            self.secondary
                .as_ref()
                .expect("destination page has a secondary surface")
        } else {
            &self.primary
        }
    }

    fn surface_mut(&mut self,secondary:bool)->&mut resident::Resident<PageSurface> {
        if secondary {self.secondary.as_mut().expect("destination page has a secondary surface")}else {&mut self.primary}
    }
    fn active_mut(&mut self)->&mut resident::Resident<PageSurface> {self.surface_mut(self.active_secondary)}
    fn write<'a>(&'a mut self,secondary:bool,intent:&raster::contents::Intent,receipt:&'a submission::Submission)
        ->Option<resident::RasterWrite<'a,PageSurface>> {
        if secondary==self.active_secondary {return self.surface_mut(secondary).write(intent,receipt);}
        let input=self.active().read(intent.version(),Some(receipt))?.input();
        self.surface_mut(secondary).overwrite_from(intent,&input,receipt)
    }

    fn active(&self) -> &resident::Resident<PageSurface> {
        self.surface(self.active_secondary)
    }


}

struct MaskAsset {
    id: AssetId,
    identity: u64,
    format: PixelFormat,
    source: std::sync::Arc<[u8]>,
    extent: [u32; 3],
    l_tip_euc: f32,
    rim_max: f32,
    coverage: f32,
    mean_pigment: [f32; 3],
    bounds: layer_render::TipBounds,
    outline: std::sync::OnceLock<std::sync::Arc<layer_render::TipOutline>>,
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    array_view: wgpu::TextureView,
}

impl MaskAsset {
    fn picture_kind(&self) -> layer_core::tip_masks::PictureKind {
        self.format.picture_kind()
    }

    fn outline(&self) -> &std::sync::Arc<layer_render::TipOutline> {
        self.outline.get_or_init(|| {
            let [width, height, stride] = self.extent;
            let kind = self.picture_kind();
            let alpha = layer_core::tip_masks::alpha_plane(kind, width, height, &self.source);
            let alpha_stride = if kind == layer_core::tip_masks::PictureKind::Gray { stride } else { width };
            std::sync::Arc::new(layer_render::mask_outline(width, height, alpha_stride, &alpha))
        })
    }

    fn brush_source(&self) -> layer_render::BrushSource {
        layer_render::BrushSource {
            image: layer_core::ProjectAsset {
                extent: [self.extent[0], self.extent[1]],
                format: self.format,
                bytes: self.source.clone(),
            },
            outline: std::sync::Arc::clone(self.outline()),
            bounds: self.bounds,
        }
    }
}

fn publishes_brush_outline(id: &AssetId) -> bool {
    id.0.as_ref() != WHITE_MASK_ASSET
        && layer_core::paper::paper_id_from_asset(&id.0).is_none()
        && !layer_core::tip_masks::is_builtin_stroke_texture(&id.0)
}

const TIP_ARRAY_CACHE_BYTES: u64 = 64 * 1024 * 1024;

fn wgpu_tip_format(kind: layer_core::tip_masks::PictureKind) -> wgpu::TextureFormat {
    match kind {
        layer_core::tip_masks::PictureKind::Gray => wgpu::TextureFormat::R8Unorm,
        layer_core::tip_masks::PictureKind::GrayAlpha => wgpu::TextureFormat::Rg8Unorm,
        layer_core::tip_masks::PictureKind::Rgba => wgpu::TextureFormat::Rgba8Unorm,
    }
}

struct TipArrayAsset {
    key: Vec<(AssetId, u64)>,
    format: layer_core::tip_masks::PictureKind,
    side: u32,
    identity: u64,
    bytes: u64,
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct TextureSetKey {
    primary: AssetId,
    grain: AssetId,
}

struct TextureSet {
    key: TextureSetKey,
    bind_group: wgpu::BindGroup,
    relief: f32,
}

#[derive(Clone)]
struct Pipelines {
    dry_material: dry_material::Pipelines,
    destination_material: destination_material::Pipelines,
    stamp: stamp::pipelines::StampPipelines,
    watercolor_composite: Deferred<wgpu::RenderPipeline>,
    watercolor_compute: (bindings::Layout, Deferred<wgpu::ComputePipeline>),
    export: Deferred<wgpu::RenderPipeline>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Initialization {
    #[cfg(not(target_arch="wasm32"))]
    Headless,
    Interactive,
    /// A worker compiles only the dependencies of its immutable capture.
    Snapshot,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct DrawingPresentation {
    document: Option<(u64, layer_core::PortableId)>,
    published: bool,
    showing: bool,
    whole: bool,
    navigator: bool,
}

#[derive(Default)]
pub(crate) struct PreviewLayer {
    pub(crate) declaration: Option<Arc<scene::PreviewDeclaration>>,
    pub(crate) pages: page_list::PageList<LayerPage>,
    pub(crate) footprint: std::collections::BTreeSet<[u32; 2]>,
    pub(crate) damage: PixelRect,
}

/// Headless-capable wgpu brush renderer. A platform presenter can sample the
/// same composite texture rather than requesting readback.
pub struct WgpuRasterizer {
    #[cfg(not(target_arch = "wasm32"))]
    memory_samples: Arc<memory_sample::MemorySampler>,
    snapshot_worker: bool,
    snapshot_cancelled: Option<Arc<std::sync::atomic::AtomicBool>>,
    startup: Option<startup::Startup>,
    adapter: wgpu::Adapter,
    device: PipelineDevice,
    queue: wgpu::Queue,
    document_extent: [u32; 2],
    target_geometry: target_geometry::TargetGeometry,
    paint_layers: Vec<PaintLayer>,
    changed_cells: Option<changed_cells::ChangedCells>,
    raster: Option<raster::RasterRuntime>,
    empty_root: layer_core::raster::RasterRevision,
    document_color: layer_core::color::DocumentColor,
    native_edit: Option<raster::native_edit::NativeEdit>,
    restore_preflight:Option<raster::staging::RestorePreflight>,
    source_receipt:Option<std::sync::Weak<scene::sources::PendingTile>>,
    source_results:std::collections::VecDeque<(layer_core::color::RgbSpace,object_image_mips::PreparedImageWork,residency::Charge)>,
    installation:frame_demand::UnitWait,
    bake_preflight:Option<scene::bake_preflight::BakePreflight>,
    fill_edges_preflight:Option<scene::fill_edges::FillEdgesPreflight>,
    raster_buffers: std::sync::Arc<raster::BufferPool>,
    raster_tiers: memory::RasterTiers,
    layer_masks: layer_masks::MaskRenderer,
    stamp: Box<stamp::StampEngine>,
    live_edit_frame: Option<layer_render::LiveEditFrame>,
    scene_preview_active: bool,
    live_preserved_target: Option<SourceTarget>,
    live_edit_outcomes: std::collections::VecDeque<layer_render::LiveEditOutcome>,
    selection_clip: selection_clip::SelectionClip,
    display_selection: Option<(layer_core::Selection, wgpu::Buffer)>,
    collected_display_previous: Option<Option<(layer_core::Selection, wgpu::Buffer)>>,
    pending_display_selection: Option<(layer_core::Selection,frame_demand::UnitWait)>,
    held_frame: Option<frame_demand::UnitWait>,
    /// Counts replacements of the displayed selection; the latest one
    /// repaints `display_selection_damage`, in document pixels.
    display_selection_revision: u64,
    display_selection_damage: PixelRect,
    selection_painter: Option<selection_paint::SelectionPainter>,
    selection_overlay: Option<layer_render::SelectionOverlay>,
    crop_overlay: Option<layer_render::CropOverlay>,
    paper_overlay: Option<layer_render::PaperOverlay>,
    paper_overlay_drawn: std::cell::Cell<bool>,
    paper_lighting: Option<paper::PaperLighting>,
    paper_export: Option<Arc<paper::ExportShade>>,
    vector_preview: Option<layer_render::VectorPreview>,
    vector_preview_shown: Option<(OccurrenceHandle, u64, DocRect)>,
    vector_preview_drawn: Option<layer_render::VectorPreview>,
    vector_motion: Option<layer_render::VectorMotion>,
    vector_motion_drawn: Option<(layer_render::VectorMotion, DocRect)>,
    vector_motion_paths: Option<Arc<[layer_core::authored::vector::PathItem]>>,
    edited_layer: Option<layer_render::EditedLayer>,
    vector_motion_edit_drawn: Option<scene::MotionEdit>,
    vector_motion_split: Option<scene::MotionSplit>,
    vector_motion_layer: Option<(layer_core::authored::vector::VectorObject, [i64; 2])>,
    vector_motion_rebuilt: Option<scene::RebuiltMotion>,
    vector_selection: Option<layer_core::authored::VectorItemSelection>,
    pivot: Option<layer_core::OccurrenceHandle>,
    vector_selection_changed: bool,
    vector_prepared: Option<(scene::Prepared, layer_core::authored::vector::VectorObject, [f64; 2])>,
    clipping_preview: [bool; 2],
    selection_previews: selection_previews::SelectionPreviews,
    selection_paint_revision: u64,
    selection_paint_damage: PixelRect,
    regions: Option<Box<region_requests::RegionRequests>>,
    unclipped: wgpu::Buffer,
    scene: Option<Box<scene::Scene>>,
    source_tiles: std::cell::RefCell<scene::sources::DecodedTiles>,
    moving_images: object_image_mips::MovingImages,
    moving_projection: Option<MovingProjection>,
    moving_images_waiting: bool,
    moving_decode: Option<(layer_core::color::RgbSpace, object_image_mips::MipDecodeQueue)>,
    preparation_progress: u64,
    preparation_wake: Option<Arc<dyn Fn() + Send + Sync>>,
    observed_completions: std::sync::atomic::AtomicU64,
    failed_image_tiles: Vec<moving_projection::FailedImageTile>,
    failed_raster_tiles: Vec<(std::sync::Weak<layer_core::raster::TileBlob>,layer_core::color::RgbSpace,layer_core::color::RgbSpace,String)>,
    #[cfg(target_arch = "wasm32")]
    browser_image_decoder: Option<BrowserImageDecoder>,
    #[cfg(target_arch="wasm32")]
    browser_raster_decoder: Option<BrowserRasterDecoder>,
    #[cfg(target_arch = "wasm32")]
    browser_nearest_coordinate_decoder: Option<BrowserNearestCoordinateDecoder>,
    snapshot_decode_wake: Option<Arc<std::sync::Mutex<Option<std::task::Waker>>>>,
    transforms: Option<Box<paint_transform::PaintTransforms>>,
    compilation: compile::Scope,
    context_compilation: compile::Scope,
    preparation: layer_render::PreparationContext,
    transform_preview: Option<layer_render::TransformPreview>,
    fill_preview: Option<layer_render::FillPreview>,
    fill_lease: Option<watercolor::Lease>,
    fill_preview_shown: Option<((u64,u64,SourceTarget),submission::Submission)>,
    fill_reveal: Option<layer_render::FillReveal>,
    refused_transform: Option<layer_render::TransformPreview>,
    transform_sources: Option<frame_demand::UnitWait>,
    transform_damage: Vec<(SourceTarget, PixelRect)>,
    /// Document regions to recompose whose layers' own pixels are unchanged.
    document_damage: Vec<PixelRect>,
    background_ready: Arc<std::sync::atomic::AtomicBool>,
    background_refinement: bool,
    wash_work: Option<watercolor::WashWork>,
    wash_flights: watercolor::WashFlights,
    wash_budget: watercolor::WashBudget,
    moving_pixels: Vec<(SourceTarget, layer_core::Selection)>,
    moving_layer: Option<OccurrenceHandle>,
    #[cfg(test)]
    test: TestHooks,
    thumbnails: thumbnails::Thumbnails,
    brush_stamps: Option<brush_stamp::BrushStamps>,
    ui_preview_space: layer_core::color::RgbSpace,
    ui_rendition: Option<layer_core::color::hdr::SdrRendition>,
    ui_preview_pipeline: Option<Deferred<wgpu::RenderPipeline>>,
    display_pipelines: Option<display_mips::Pipelines>,
    scale_display: Option<scene::scale::Cache>,
    yield_cutoff: Option<Arc<std::sync::atomic::AtomicU64>>,
    yield_draw: u64,
    retired_display_bytes: Arc<residency::Tier>,
    scene_tiers: scene::Tiers,
    navigator: scene::scale::Navigator,
    floor: Option<scene::scale::Floor>,
    color_sampler: color_sample::ColorSampler,
    composite_revision: u64,
    presentable_revision: u64,
    presentation_released: Option<web_time::Instant>,
    runtime: Arc<dyn Fn() -> u64 + Send + Sync>,
    background_frame: bool,
    presentation: DrawingPresentation,
    canvas_transition: layer_render::CanvasFade,
    tab_switch_fading: bool,
    warm: Option<warm::Warm>,
    artwork_revision: u64,
    composite_damage: [PixelRect; PUBLISHED_REVISIONS],
    /// The composite's blend space, from the latest frame.
    blend_space: layer_core::BlendSpace,
    filter_previews: Option<Box<scene::FilterPreviews>>,
    effect_validation: Option<effect_validation::Pending>,
    validated_effects: Option<effects::Effects>,
    layer_style_records: std::collections::HashMap<OccurrenceHandle, u32>,
    artwork_frame: Option<Arc<artwork::Frame>>,
    settling: Option<artwork::PendingFrame>,
    device_lost: bool,
    effect_analyses: Vec<Arc<effect_analysis::Prepared>>,
    analysis_job: Option<effect_analysis::Job>,
    analysis_candidate: Option<effect_analysis::Candidate>,
    analysis_dirty: bool,
    skipped_filters: (u64, Vec<OccurrenceHandle>),
    filter_skips: u64,
    filter_refusals: u64,
    bake_analyses: Vec<effect_analysis::BakeTask>,
    tiled_sources: std::collections::BTreeMap<SourceTarget, layer_core::authored::PaintBase>,
    preview_layers: std::collections::BTreeMap<SourceTarget, PreviewLayer>,
    preview_producer: Option<submission::Submission>,
    preview_coverage_pages: page_list::PageList<StrokeCoveragePage>,
    live_stroke: Option<StrokeId>,
    drawn: layer_render::DrawnInk,
    frame_ink: layer_render::InkFrame,
    composed_ink: layer_render::InkFrame,
    settling_final: Option<layer_core::StrokeId>,
    settled_final: Option<layer_core::StrokeId>,
    #[cfg(any(test, feature = "bench"))]
    frame_stamp: Option<(wgpu::QuerySet, u32)>,
    #[cfg(any(test, feature = "bench"))]
    frame_stamped: bool,
    refusals: std::collections::VecDeque<layer_render::Refusal>,
    wet: watercolor::Wet,
    wet_plan: watercolor::Plan,
    wet_reservation: Option<residency::Reservation>,
    wet_growth_reservation: Option<residency::Reservation>,
    stamp_reservation: Option<(layer_core::StrokeId, residency::Reservation)>,
    pooled_contact_plan: Option<stamp::contact::PooledContactPlan>,
    wet_legacy: Vec<watercolor::Legacy>,
    preview_requires_base: bool,
    preview_contribution: bool,
    preview_level: u32,
    masks: Vec<MaskAsset>,
    brush_source_changes: Vec<(AssetId, bool)>,
    tip_arrays: Vec<TipArrayAsset>,
    next_mask_identity: u64,
    papers: paper::Papers,
    texture_sets: Vec<TextureSet>,
    sampler: wgpu::Sampler,
    brush_sampler: wgpu::Sampler,
    brush_clamp_v_sampler: wgpu::Sampler,
    style_layout: bindings::Layout,
    float_texture_layout: bindings::Layout,
    advanced_texture_layout: bindings::Layout,
    target_layout: bindings::Layout,
    material_layout: bindings::Layout,
    material_records: material_sources::TileRecords,
    brush_inputs:Option<scene::sources::AcceptedInputs>,
    held_brush:Option<raster::staging::HeldBrush>,
    preview_working:Option<residency::Reservation>,
    material_holders: bindings::MaterialHolders,
    #[allow(clippy::type_complexity)]
    material_reads: Option<IdMap<(SourceTarget,[u32;2],Option<scene::PreviewStage>),Option<(source_access::RawTile,bool)>>>,
    material_jobs: Vec<MaterialJob>,
    dry_jobs: Vec<dry_material::Job>,
    dry_display_inputs: Vec<dry_material::DisplayInputs>,
    material_gather: Option<material_sources::Gather>,
    retouch: Option<Box<retouch_sources::RetouchSources>>,
    liquify: Option<Box<liquify::Liquify>>,
    liquify_sources: Option<liquify_sources::LiquifySources>,
    network_work: object_network::NetworkWork,
    watercolor_layout: bindings::Layout,
    style_buffer: wgpu::Buffer,
    style_bind_group: wgpu::BindGroup,
    style_stride: u64,
    style_capacity: usize,
    style_upload: Vec<u8>,
    style_upload_valid: Arc<std::sync::atomic::AtomicBool>,
    dab_upload: Vec<DabGpu>,
    target_buffer: wgpu::Buffer,
    target_bind_group: wgpu::BindGroup,
    target_stride: u64,
    target_capacity: usize,
    target_upload: Vec<u8>,
    uploads: Uploads,
    restore_uploads: Uploads,
    snapshot_job: Option<snapshot::SnapshotJob>,
    zero_pages: [wgpu::Texture; 2],
    _zero_charge: residency::Charge,
    empty_start: PageSurface,
    declared_scratch: [PageSurface; 2],
    empty_texture: wgpu::Texture,
    empty_view: wgpu::TextureView,
    empty_paper_view: wgpu::TextureView,
    empty_tip_array_view: wgpu::TextureView,
    empty_scalar_texture: wgpu::Texture,
    empty_scalar_view: wgpu::TextureView,
    dab_buffer: wgpu::Buffer,
    dab_capacity_bytes: u64,
    pipelines: Arc<Pipelines>,
    factory: RendererFactory,
    memory: memory::Memory,
    recipes: Arc<renderer_factory::Recipes>,
    scene_pipelines: scene::Pipelines,
    portable_blend: portable_blend::Renderer,
    last_submission: Option<wgpu::SubmissionIndex>,
    metrics: GpuRasterMetrics,
    telemetry: telemetry::Telemetry,
    frame_pace: frame_pace::FramePace,
    stamp_lead: Vec<stamp_lead::StampLead>,
    ready_since: Option<web_time::Instant>,
}

/// What tests switch and count in a renderer.
#[cfg(test)]
#[derive(Default)]
struct TestHooks {
    /// Recompose every change, as a reference for layers drawn straight into
    /// the display.
    reference: bool,
    /// Exercise the exact display fallback independently of scale eligibility.
    exact_display: bool,
    reduced_pages: std::cell::Cell<u64>,
    source_captures: std::cell::Cell<u64>,
    /// Drop the next frame's encoder unsubmitted.
    discard_frame: bool,
    frame_work: [u64; 2],
}

impl WgpuRasterizer {
    /// Borrowed device/queue for platform surface setup on the same GPU.
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }
    pub fn renderer_factory(&self) -> RendererFactory { self.factory.clone() }

    #[cfg(not(target_arch = "wasm32"))]
    fn headless_instance() -> wgpu::Instance {
        let create = || {
            let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
            descriptor.backends = wgpu::Backends::PRIMARY;
            descriptor.flags.remove(wgpu::InstanceFlags::DEBUG);
            wgpu::Instance::new(descriptor)
        };
        static RESIDENT_DRIVERS: std::sync::OnceLock<wgpu::Instance> = std::sync::OnceLock::new();
        RESIDENT_DRIVERS.get_or_init(create);
        create()
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn headless_hardware(omitted: wgpu::Features) -> Result<(wgpu::Adapter, wgpu::Device, wgpu::Queue), GpuRasterError> {
        let instance = Self::headless_instance();
        let indexed_adapter = std::env::var("LAYER_GPU_INDEX")
            .ok()
            .and_then(|value| value.parse::<usize>().ok());
        let adapter = if let Some(index) = indexed_adapter {
            instance
                .enumerate_adapters(wgpu::Backends::PRIMARY)
                .await
                .into_iter()
                .nth(index)
                .ok_or(GpuRasterError::AdapterUnavailable)?
        } else {
            match wgpu::util::initialize_adapter_from_env(&instance, None).await {
                Ok(adapter) => adapter,
                Err(_) => instance
                    .request_adapter(&wgpu::RequestAdapterOptions {
                        power_preference: wgpu::PowerPreference::HighPerformance,
                        compatible_surface: None,
                        force_fallback_adapter: false,
                        apply_limit_buckets: false,
                    })
                    .await
                    .map_err(|_| GpuRasterError::AdapterUnavailable)?,
            }
        };
        let limits = rendering_limits(adapter.limits());
        let omitted = omitted | if std::env::var_os("CAPY_GPU_NO_FLOAT32_BLEND").is_some() { wgpu::Features::FLOAT32_BLENDABLE } else { wgpu::Features::empty() };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("layer canvas device"),
                required_features: (rendering_features(&adapter)
                    | adapter.features() & (wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS)) & !omitted,
                required_limits: limits,
                memory_hints: memory_hints(&adapter),
                ..Default::default()
            })
            .await
            .map_err(|error| GpuRasterError::DeviceRequest(error.to_string()))?;
        Ok((adapter, device, queue))
    }

    #[cfg(test)]
    fn from_wgpu_inner(
        adapter: wgpu::Adapter,
        device: PipelineDevice,
        queue: wgpu::Queue,
        initialization: Initialization,
    ) -> Result<Box<Self>, GpuRasterError> {
        Self::from_factory_inner(RendererFactory::headless(adapter, &device, queue), device, initialization)
    }
    fn from_factory_inner(factory: RendererFactory, device: PipelineDevice, initialization: Initialization) -> Result<Box<Self>, GpuRasterError> {
        let (adapter, queue) = (factory.adapter().clone(), factory.queue().clone());
        let adapter_info = adapter.get_info();
        if adapter_info.device_type == wgpu::DeviceType::Cpu && !software_adapter_tests() {
            return Err(GpuRasterError::HardwareAdapterRequired);
        }
        let wet_pitch = watercolor::pitch_for_adapter(&adapter_info);
        let (mut device, recipes) = factory.resources(&device);
        let memory = memory::Memory::new(&factory, &device.source_samples);
        device.resource_limit = memory.resource_limit();
        let scene_tiers = scene::Tiers::new(memory.display_owner());
        if device.analysis_memory.is_root() { device.analysis_memory = residency::Tier::within(&scene_tiers.display); }
        let sampler = recipes.sampler.clone();
        let brush_sampler = recipes.brush_sampler.clone();
        let brush_clamp_v_sampler = recipes.brush_clamp_v_sampler.clone();
        let style_layout = recipes.style_layout.clone();
        let float_texture_layout = recipes.float_texture_layout.clone();
        let advanced_texture_layout = recipes.advanced_texture_layout.clone();
        let target_layout = recipes.target_layout.clone();
        let material_layout = recipes.material_layout.clone();
        let watercolor_layout = recipes.watercolor_layout.clone();
        let style_alignment = device.limits().min_uniform_buffer_offset_alignment as u64;
        let style_stride =
            (mem::size_of::<StyleGpu>() as u64).div_ceil(style_alignment) * style_alignment;
        let style_capacity = INITIAL_STYLE_RECORDS;
        let style_buffer = create_style_buffer(&device, style_stride, style_capacity);
        let style_bind_group = create_style_bind_group(&device, &style_layout, &style_buffer);
        let target_stride = device
            .limits()
            .min_uniform_buffer_offset_alignment
            .max(mem::size_of::<TargetGpu>() as u32) as u64;
        let target_capacity = INITIAL_TARGET_RECORDS;
        let target_buffer = create_target_buffer(&device, target_stride, target_capacity);
        // wgpu initializes new buffers to zero. Mapping merely to write zeros
        // adds no data and can panic when device removal races construction.
        let unclipped = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("unrestricted brush coverage"),
            size: 48,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let target_bind_group =
            create_target_bind_group(&device, &target_layout, &target_buffer, &unclipped);
        let (empty_texture, empty_view) =
            create_color_target(&device, [1, 1], "layer transparent missing page");
        let (empty_paper_texture, empty_paper_view) = create_target(&device, [1, 1], wgpu::TextureFormat::R8Unorm, "empty fill paper");
        let empty_tip_array_view = empty_paper_texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            base_array_layer: 0,
            array_layer_count: Some(1),
            ..Default::default()
        });
        let (empty_scalar_texture, empty_scalar_view) = create_target(
            &device,
            [1, 1],
            device.scalar_format(),
            "layer zero missing paint state",
        );
        let zero_pages = [device.working_format(), device.scalar_format()].map(|format| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("layer immutable zero page"),
                size: wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        });
        let raster_tiers = memory::RasterTiers::new(memory.raster_owner());
        let zero_charge = raster_tiers.paint.charge(zero_pages.iter().map(texture_bytes).sum());
        let empty_start = page_surface(
            (zero_pages[0].clone(), zero_pages[0].create_view(&Default::default())), raster_tiers.paint.charge(0));
        let declared_scratch = [device.working_format(), device.scalar_format()]
            .map(|format| create_page_surface(&device, [1, 1], format, "declared scratch page", &raster_tiers.paint));
        let dab_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("layer dab instances"),
            size: INITIAL_DAB_BYTES,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let pipelines = recipes.pipelines.clone();

        let [uploads, restore_uploads] = std::array::from_fn(|_| Uploads::within(&device, 64 * 1024, &memory.staged));
        let layer_masks =
            layer_masks::MaskRenderer::from_pipelines(recipes.masks.clone(), &raster_tiers.paint);
        let papers = paper::Papers::from_recipes(recipes.paper.clone());
        let telemetry = telemetry::Telemetry::new(&device, &queue);
        let selection_clip = selection_clip::SelectionClip::from_pipelines(recipes.selection.clone(), &raster_tiers.paint);
        let scene_pipelines = recipes.scene.clone();
        let changed_cells = Some(changed_cells::ChangedCells::new(&device, &scene_tiers.display));
        let portable_blend = portable_blend::Renderer::new(&device);
        let transforms = Some(Box::new(paint_transform::PaintTransforms::from_recipes(&recipes.transforms)).charged(&scene_tiers.display));
        #[cfg(not(target_arch = "wasm32"))]
        let memory_samples=factory.memory_samples();
        let compilation = device.compilation()?;
        let context_compilation = device.compilation()?;
        let mut renderer = Box::new(Self {
            #[cfg(not(target_arch = "wasm32"))]
            memory_samples,
            factory,
            memory,
            recipes: recipes.clone(),
            snapshot_worker: initialization == Initialization::Snapshot,
            snapshot_cancelled: None,
            startup: None,
            telemetry,
            frame_pace: Default::default(),
            stamp_lead: Vec::new(),
            ready_since: None,
            adapter,
            device,
            queue,
            document_extent: [0, 0],
            target_geometry: Default::default(),
            layer_masks,
            stamp: Box::new(stamp::StampEngine::new(&scene_tiers.display)),
            selection_clip,
            display_selection: None,
            collected_display_previous: None,
            pending_display_selection: None,
            held_frame: None,
            display_selection_revision: 0,
            live_edit_frame: None,
            scene_preview_active: false,
            live_preserved_target: None,
            live_edit_outcomes: std::collections::VecDeque::new(),
            display_selection_damage: PixelRect::EMPTY,
            selection_painter: None,
            selection_overlay: None,
            crop_overlay: None,
            paper_overlay: None,
            paper_overlay_drawn: std::cell::Cell::new(false),
            paper_lighting: None,
            paper_export: None,
            vector_preview: None,
            vector_preview_shown: None,
            vector_preview_drawn: None,
            vector_motion: None,
            vector_motion_drawn: None,
            vector_motion_paths: None,
            edited_layer: None,
            vector_motion_edit_drawn: None,
            vector_motion_split: None,
            vector_motion_layer: None,
            vector_motion_rebuilt: None,
            vector_selection: None,
            pivot: None,
            vector_selection_changed: false,
            vector_prepared: None,
            clipping_preview: [false; 2],
            selection_previews: Default::default(),
            selection_paint_revision: 0,
            selection_paint_damage: PixelRect::EMPTY,
            regions: None,
            unclipped,
            scene: None,
            source_tiles: std::cell::RefCell::new(scene::sources::DecodedTiles::within(&scene_tiers.display, Default::default())),
            moving_images: object_image_mips::MovingImages::within(&scene_tiers),
            moving_projection: None,
            moving_images_waiting: false,
            moving_decode: None,
            preparation_progress: 0,
            preparation_wake: None,
            observed_completions: Default::default(),
            failed_image_tiles: Vec::new(),
            failed_raster_tiles: Vec::new(),
            #[cfg(target_arch = "wasm32")]
            browser_image_decoder: None,
            #[cfg(target_arch="wasm32")]
            browser_raster_decoder: None,
            #[cfg(target_arch = "wasm32")]
            browser_nearest_coordinate_decoder: None,
            snapshot_decode_wake: None,
            transforms,
            compilation,
            context_compilation,
            preparation: Default::default(),
            transform_preview: None,
            fill_preview: None,
            fill_lease: None,
            fill_preview_shown: None,
            fill_reveal: None,
            refused_transform: None,
            transform_sources: None,
            transform_damage: Vec::with_capacity(2),
            document_damage: Vec::new(),
            background_ready: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            background_refinement: false,
            wash_work: None,
            wash_flights: Default::default(),
            wash_budget: watercolor::WashBudget::new(Arc::new(process_ns)),
            moving_pixels: Vec::new(),
            moving_layer: None,
            #[cfg(test)]
            test: Default::default(),
            filter_previews: None,
            effect_validation: None,
            validated_effects: None,
            layer_style_records: std::collections::HashMap::new(),
            artwork_frame: None,
            settling: None,
            device_lost: false,
            effect_analyses: Vec::new(),
            analysis_job: None,
            analysis_candidate: None,
            analysis_dirty: false,
            skipped_filters: (0, Vec::new()),
            filter_skips: 0,
            filter_refusals: 0,
            bake_analyses: Vec::new(),
            display_pipelines: None,
            scale_display: None,
            yield_cutoff: None,
            yield_draw: 0,
            retired_display_bytes: residency::Tier::within(&scene_tiers.display),
            scene_tiers,
            navigator: Default::default(),
            floor: None,
            color_sampler: color_sample::ColorSampler::new(&raster_tiers.paint),
            composite_revision: 0,
            presentable_revision: 0,
            presentation_released: None,
            runtime: Arc::new(process_ns),
            background_frame: false,
            presentation: DrawingPresentation::default(),
            canvas_transition: Default::default(),
            tab_switch_fading: false,
            warm: None,
            artwork_revision: 0,
            composite_damage: [PixelRect::EMPTY; PUBLISHED_REVISIONS],
            thumbnails: thumbnails::Thumbnails::new(),
            brush_stamps: None,
            ui_preview_space: layer_core::color::RgbSpace::Srgb,
            ui_rendition: None,
            ui_preview_pipeline: None,
            tiled_sources: Default::default(),
            paint_layers: Vec::with_capacity(8),
            changed_cells,
            raster: None,
            empty_root: layer_core::raster::RasterRevision::default(),
            document_color: Default::default(),
            native_edit: None,
            restore_preflight:None,source_receipt:None,source_results:Default::default(),installation:Default::default(),bake_preflight:None,fill_edges_preflight:None,
            raster_buffers: std::sync::Arc::new(raster::BufferPool::within(&raster_tiers.raster)),
            raster_tiers,
            blend_space: layer_core::BlendSpace::Linear,
            preview_layers: std::collections::BTreeMap::new(),
            preview_producer: None,
            preview_coverage_pages: Default::default(),
            live_stroke: None,
            drawn: Default::default(),
            frame_ink: Default::default(),
            composed_ink: Default::default(),
            settling_final: None,
            settled_final: None,
            #[cfg(any(test, feature = "bench"))]
            frame_stamp: None,
            #[cfg(any(test, feature = "bench"))]
            frame_stamped: false,
            refusals: Default::default(),
            wet: watercolor::Wet::new(wet_pitch),
            wet_plan: Default::default(),
            wet_reservation: None,
            wet_growth_reservation: None,
            stamp_reservation: None,
            pooled_contact_plan: None,
            wet_legacy: Vec::new(),
            preview_requires_base: false,
            preview_contribution: false,
            preview_level: 0,
            masks: Vec::with_capacity(8),
            brush_source_changes: Vec::new(),
            tip_arrays: Vec::new(),
            next_mask_identity: 1,
            papers,
            texture_sets: Vec::with_capacity(16),
            sampler,
            brush_sampler,
            brush_clamp_v_sampler,
            style_layout,
            float_texture_layout,
            advanced_texture_layout,
            target_layout,
            material_layout,
            material_records: Default::default(),
            brush_inputs:None,
            held_brush:None,
            preview_working:None,
            material_holders: Default::default(),
            material_reads: None,
            material_jobs: Vec::new(),
            dry_jobs: Vec::with_capacity(SOURCE_SLOTS),
            dry_display_inputs: Vec::new(),
            material_gather: None,
            retouch: None,
            liquify: None,
            liquify_sources: None,
            network_work: object_network::NetworkWork::default(),
            watercolor_layout,
            style_buffer,
            style_bind_group,
            style_stride,
            style_capacity,
            style_upload: Vec::with_capacity(style_stride as usize * style_capacity),
            style_upload_valid: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            dab_upload: Vec::new(),
            target_buffer,
            target_bind_group,
            target_stride,
            target_capacity,
            target_upload: Vec::with_capacity(target_stride as usize * target_capacity),
            uploads,
            restore_uploads,
            snapshot_job: None,
            zero_pages,
            _zero_charge: zero_charge,
            empty_start,
            declared_scratch,
            empty_texture,
            empty_view,
            empty_paper_view,
            empty_tip_array_view,
            empty_scalar_texture,
            empty_scalar_view,
            dab_buffer,
            dab_capacity_bytes: INITIAL_DAB_BYTES,
            pipelines,
            scene_pipelines,
            portable_blend,
            last_submission: None,
            metrics: GpuRasterMetrics::default(),
        });
        #[cfg(not(target_arch = "wasm32"))]
        if initialization == Initialization::Headless {
            renderer.compilation.clone().blocking(||renderer.install_builtin_masks())?;
        }
        if initialization == Initialization::Interactive {
            renderer.upload_mask(&AssetId::from(WHITE_MASK_ASSET), 1, 1, 1, &[255])?;
            renderer.validated_effects = Some(renderer.scene_pipelines.effects(&renderer));
            renderer.startup = Some(startup::Startup::new(renderer.compilation.clone())?);
        }
        renderer.refresh_memory_limits();
        Ok(renderer)
    }

    /// The platform host validates replacement surfaces against this same GPU.
    pub fn adapter(&self) -> &wgpu::Adapter {
        &self.adapter
    }

    /// Canvas submissions, excluding viewport-only cursor/navigation updates.
    pub fn submitted_updates(&self) -> u64 {
        self.metrics.submissions
    }
    pub fn submit_commands(&self,commands:impl IntoIterator<Item=wgpu::CommandBuffer>)->Option<wgpu::SubmissionIndex> {
        self.device.submit(&self.queue,commands)
    }
    pub fn map_read(&self,buffer:&wgpu::Buffer,callback:impl FnOnce(Result<(),wgpu::BufferAsyncError>)+Send+'static) {
        buffer.map_async(wgpu::MapMode::Read,..,self.device.callback(callback));self.device.request_poll();
    }
    pub fn on_gpu_done(&self,callback:impl FnOnce()+Send+'static) { self.device.on_queue_done(&self.queue,callback); }
    pub fn destroy_device(&self) { self.device.destroy();self.device.request_poll(); }

    pub fn take_composed_ink(&mut self) -> layer_render::InkFrame {
        self.composed_ink.take_presented()
    }
    pub fn take_settled_final(&mut self) -> Option<layer_core::StrokeId> {
        self.settled_final.take()
    }
    fn compose_ink(&mut self, changed: bool) {
        let held = self.frame_ink.final_stroke.take().max(self.settling_final.take());
        if changed {
            self.composed_ink = self.composed_ink.composed(std::mem::take(&mut self.frame_ink));
        }
        if self.settling.is_some() || self.wash_work.is_some() || self.frame_ink.canvas_update {
            self.settling_final = held;
        } else if changed {
            self.composed_ink.final_stroke = held.max(self.composed_ink.final_stroke);
        } else {
            self.settled_final = held.max(self.settled_final);
        }
    }
    #[cfg(any(test, feature = "bench"))]
    pub fn set_profile(&mut self, profile: Option<bool>) {
        self.telemetry.set_profile(profile);
    }
    pub fn times_gpu_phases(&self) -> bool {
        self.telemetry.phase_timestamps
    }
    #[cfg(any(test, feature = "bench"))]
    pub fn take_profiled_phases(&mut self) -> Vec<(u64, usize, u64)> {
        self.telemetry.take_profiled_phases()
    }
    #[cfg(any(test, feature = "bench"))]
    pub fn stamp_next_frame(&mut self, stamp: Option<(wgpu::QuerySet, u32)>) {
        (self.frame_stamp, self.frame_stamped) = (stamp, false);
    }
    #[cfg(any(test, feature = "bench"))]
    pub fn take_frame_stamped(&mut self) -> bool {
        self.frame_stamp = None;
        std::mem::take(&mut self.frame_stamped)
    }
    pub fn work_counters(&self) -> WorkCounters {
        let m = &self.metrics;
        WorkCounters {
            dabs: m.dabs,
            passes: m.command_passes,
            composited_pixels: m.composited_pixels,
            tile_misses: self.source_cache_work()[1],
            paint_pages: m.paint_pages,
            preview_pages: m.preview_pages,
            resident_pages: m.paint_pages + m.preview_pages + m.coverage_pages + m.material_pages,
        }
    }

    pub fn metrics(&self) -> GpuRasterMetrics {
        let mut metrics = self.metrics.clone();
        metrics.raster_backing_reserved_bytes = self.raster_staging_bytes();
        [metrics.source_tile_hits, metrics.source_tile_misses] = self.source_cache_work();
        metrics.source_tile_evictions = self.source_tiles.borrow().evictions;
        metrics.moving_image_evictions = self.moving_images.evictions;
        metrics
    }

    pub fn document_extent(&self) -> [u32; 2] {
        self.document_extent
    }

    /// Changes only when document composition changes, never for camera motion.
    pub fn canvas_preview_revision(&self) -> u64 {
        self.artwork_revision
    }

    pub(crate) fn selected_display_cache(&self)->Option<&scene::scale::Cache> {
        let cache=self.scale_display.as_ref()?;
        cache.presentable()
    }
    pub(crate) fn display_published(&self)->bool {self.scale_display.as_ref().is_none_or(scene::scale::Cache::published)}
    fn retire_display_resources(&mut self, encoder: &mut submission::CommandEncoder, trim: bool) {
        if !trim {return;}
        self.stamp.reclaim_idle_preview_pools();
        let (mut scene,mut cache)=(self.scene.take(),self.scale_display.take());
        self.retire_scratch(scene.as_deref_mut(),cache.as_mut(),encoder);
        self.scene=scene;self.scale_display=cache;
    }
    fn scratch_floor(&self,cache:Option<&scene::scale::Cache>)->usize {cache.filter(|_|self.warm.is_none()).map_or(0,scene::scale::Cache::scratch_images)}
    pub(crate) fn retire_scratch(&mut self,scene:Option<&mut scene::Scene>,cache:Option<&mut scene::scale::Cache>,encoder:&mut submission::CommandEncoder)->Option<residency::Batch> {
        self.retire_scratch_keeping(scene,cache,self.warm.is_some(),encoder).1
    }
    pub(crate) fn retire_scratch_keeping(&mut self,scene:Option<&mut scene::Scene>,cache:Option<&mut scene::scale::Cache>,parked:bool,encoder:&mut submission::CommandEncoder)->(u64,Option<residency::Batch>) {
        let keep=if parked {0} else {self.scratch_floor(cache.as_deref())};
        let pages=scene.map_or_else(Vec::new,|scene|scene.trim_scratch(keep));
        let images=cache.map_or_else(Vec::new,|cache|cache.trim_scratch(parked));
        self.retire_scratch_surfaces(pages,images,encoder)
    }
    pub(crate) fn retire_scratch_by(&mut self,scene:Option<&mut scene::Scene>,cache:Option<&scene::scale::Cache>,excess:u64,encoder:&mut submission::CommandEncoder)->(u64,Option<residency::Batch>) {
        let keep=self.scratch_floor(cache);
        let pages=scene.map_or_else(Vec::new,|scene|scene.trim_scratch_by(keep,excess));
        self.retire_scratch_surfaces(pages,Vec::new(),encoder)
    }
    fn retire_scratch_surfaces(&mut self,mut pages:Vec<PageSurface>,images:Vec<scene::Image>,encoder:&mut submission::CommandEncoder)->(u64,Option<residency::Batch>) {
        if !pages.is_empty() {
            let views: Vec<_> = pages.iter().map(|page| page.view.clone()).collect();
            self.stamp.forget_resolve_views(&views);
        }
        let bytes=pages.iter().map(PageSurface::storage_bytes).sum::<u64>()
            +images.iter().map(scene::Image::bytes).sum::<u64>();
        if bytes==0 {return (0,None);}
        let retirement=self.retired_display_bytes.charge(bytes);
        let retiring=self.scene_tiers.retiring.charge(bytes);
        pages.iter_mut().for_each(PageSurface::discharge);
        let charge=DisplayRetirement {_charge:retirement,
            #[cfg(not(target_arch="wasm32"))] _scratch:(pages,images)};
        #[cfg(target_arch="wasm32")] drop((pages,images));
        let search=residency::Search::open([]);
        encoder.retain_resources();
        encoder.retire((charge,retiring,search.hold()));
        (bytes,Some(search.seal()))
    }
    pub fn active_document(&self) -> Option<(u64, layer_core::PortableId)> { self.presentation.document }
    pub fn has_presentable_frame(&self) -> bool { self.presentation_page(None).is_some() }
    pub fn live_view_ready(&self, view: layer_render::ViewState, owns_surface: bool) -> bool {
        self.presentation.showing
            && self.presentation_page(Some(view)).is_some_and(|page| owns_surface || page.covers_view())
    }
    pub fn showing_whole_drawing(&self) -> bool { self.presentation.whole }
    pub fn paper_lighting_ready(&self) -> bool {
        (self.paper_lighting.is_none() && self.paper_overlay.is_none()) || self.paper_shade().is_some()
    }
    fn activate_presentation(&mut self, scene: layer_core::SceneView<'_>) {
        let document = (scene.owner(), scene.artwork().id);
        if self.presentation.document != Some(document) {
            self.presentation.document = Some(document);
            self.presentation.published = false;
            self.presentation.showing = false;
            self.presentation.whole = false;
            self.presentation.navigator = false;
            self.floor = None;
        }
    }
    fn visible_bounds(&self,view:Option<layer_render::ViewState>)->PixelRect {
        let document=PixelRect::full(self.document_extent);
        view.map_or(document,|view|display_mips::view_bounds(view,self.document_extent,0).unwrap_or(document))
    }
    pub(crate) fn document_floor(&self)->Option<&scene::scale::Floor> {
        self.floor.as_ref().filter(|floor|Some(floor.document())==self.presentation.document)
    }
    pub(crate) fn presentation_page(&self,view:Option<layer_render::ViewState>)->Option<scene::scale::PresentedPage<'_>> {
        let visible=self.visible_bounds(view);
        let page=self.scale_display.as_ref().and_then(|cache|cache.presented_page(visible));
        match self.document_floor() {
            Some(floor)=>floor.page(page),
            None=>page,
        }
    }
    #[cfg(test)]
    pub(crate) fn presentation_views(&self)->Option<[&wgpu::TextureView;3]> {
        self.presentation_page(None).map(|page|page.views(&self.empty_view))
    }
    pub(crate) fn requested_motion(&self) -> Option<(layer_render::VectorMotion, Option<scene::MotionEdit>)> {
        if let Some(layer_render::EditedLayer { owner, items, layer }) = &self.edited_layer {
            let motion = layer_render::VectorMotion { owner: *owner, items: items.clone(), transform: Default::default() };
            return Some((motion, Some(scene::MotionEdit::Layer(layer.clone()))));
        }
        Some((self.vector_motion.clone()?, self.vector_motion_paths.clone().map(scene::MotionEdit::Paths)))
    }
    fn drawn_motion(&self) -> Option<(layer_render::VectorMotion, Option<scene::MotionEdit>)> {
        self.vector_motion_drawn.as_ref().map(|(motion, _)| (motion.clone(), self.vector_motion_edit_drawn.clone()))
    }
    pub(crate) fn composed_vector_motion(&self) -> Option<&(layer_render::VectorMotion, DocRect)> {
        self.vector_motion_drawn.as_ref().filter(|_| self.vector_motion_split.is_none())
    }
    fn vector_motion_moved(&self) -> Option<(DocRect, DocRect)> {
        let (motion, bounds) = self.vector_motion_drawn.as_ref().filter(|_| self.vector_motion_split.is_some())?;
        let moved = if self.vector_motion_rebuilt.is_some() { bounds.expand(2) } else { scene::moved_bounds(motion.transform, *bounds).expand(2) };
        Some((*bounds, moved))
    }
    pub(crate) fn vector_motion_region(&self, extent: [u32; 2]) -> Option<PixelRect> {
        let (bounds, moved) = self.vector_motion_moved()?;
        Some(DocRect { min: bounds.min.map(|v| v - 2), max: bounds.max.map(|v| v + 2) }.union(moved).in_frame(extent))
    }
    pub(crate) fn display_motion(&self)->Option<([&wgpu::TextureView;2],[f32;24],DocRect,u64)> {
        let (motion, _) = self.vector_motion_drawn.as_ref().filter(|_| self.vector_motion_split.is_some())?;
        let (layer, offset) = self.vector_motion_layer.as_ref()?;
        let (_, moved) = self.vector_motion_moved()?;
        let region = self.vector_motion_region(self.document_extent)?;
        let (view, window, level, size, revision) = self.scene.as_ref()?.presented_motion(motion, layer, *offset, self.vector_motion_edit_drawn.as_ref(), self.vector_motion_rebuilt.is_some())?;
        let (above, plan) = self.scale_display.as_ref()?.motion_above(region)?;
        let [x, y] = window.min.map(|v| v as f32);
        let [w, h] = size.map(|v| v as f32);
        let [sx, sy] = plan.doc_bounds.min.map(|v| v as f32);
        let [sw, sh] = plan.size.map(|v| v as f32);
        let [a, b, c, d, tx, ty] = if self.vector_motion_rebuilt.is_some() {
            [1., 0., 0., 1., 0., 0.]
        } else {
            motion.transform.inverse()?.0.map(|v| v as f32)
        };
        let [rx0, ry0, rx1, ry1] = [region.min_x(), region.min_y(), region.max_x(), region.max_y()].map(|v| v as f32);
        Some(([view, above.unwrap_or(&self.empty_view)], [x, y, display_mips::doc_per_texel(level), 1., tx, ty, w, h, sx, sy, display_mips::doc_per_texel(plan.level), 1., sw, sh, 0., 0., rx0, ry0, rx1, ry1, a, b, c, d], moved, revision))
    }
    /// Benchmark/export synchronization only. Live drawing never calls this.
    pub fn wait_idle(&mut self) -> Result<(), GpuRasterError> {
        let Some(_submission) = self.last_submission.take() else {
            return Ok(());
        };
        #[cfg(not(target_arch="wasm32"))]
        self.device.wait_queue().map_err(GpuRasterError::WaitFailed)?;
        #[cfg(target_arch="wasm32")]
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(_submission),
                timeout: Some(READBACK_TIMEOUT),
            })
            .map_err(|error| GpuRasterError::WaitFailed(error.to_string()))?;
        Ok(())
    }

    #[cfg(not(target_arch="wasm32"))]
    fn install_builtin_masks(&mut self) -> Result<(), GpuRasterError> {
        for (id, mask) in builtin_masks::all() {
            self.upload_prepared_mask(&AssetId::from(*id), mask.clone())?;
        }
        Ok(())
    }

    fn upload_prepared_mask(
        &mut self,
        id: &AssetId,
        mask: builtin_masks::PreparedMask,
    ) -> Result<(), GpuRasterError> {
        let limit = self.device.limits().max_texture_dimension_2d;
        if mask.width > limit || mask.height > limit {
            return Err(GpuRasterError::InvalidImage);
        }
        let source = layer_core::ProjectAsset::from_packed(
            [mask.width, mask.height],
            PixelFormat::R8Unorm,
            mask.pixels,
        )
        .map_err(|_| GpuRasterError::InvalidImage)?;
        self.upload_mask_source(id, &source, mask.outline);
        self.clear_preview_stamps();
        Ok(())
    }

    fn upload_mask(
        &mut self,
        id: &AssetId,
        width: u32,
        height: u32,
        stride: u32,
        pixels: &[u8],
    ) -> Result<(), GpuRasterError> {
        self.prepare_asset(
            id,
            HostImage {
                width,
                height,
                stride,
                format: PixelFormat::R8Unorm,
                bytes: pixels,
            },
        )
    }

    fn upload_mask_source(
        &mut self,
        id: &AssetId,
        source: &layer_core::ProjectAsset,
        precomputed_outline: Option<std::sync::Arc<layer_render::TipOutline>>,
    ) {
        let [width, height] = source.extent;
        let kind = source.format.picture_kind();
        let bpp = kind.channels() as u32;
        let mips = layer_core::tip_masks::build_tip_mip_chain(
            kind, width, height, &source.bytes, kind, width, height,
        );
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("layer brush tip"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: mips.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu_tip_format(kind),
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for (mip, (cur_w, cur_h, cur)) in mips.iter().enumerate() {
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: mip as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                cur,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(cur_w * bpp),
                    rows_per_image: Some(*cur_h),
                },
                wgpu::Extent3d {
                    width: *cur_w,
                    height: *cur_h,
                    depth_or_array_layers: 1,
                },
            );
        }
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let array_view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            base_array_layer: 0,
            array_layer_count: Some(1),
            ..Default::default()
        });
        let alpha = layer_core::tip_masks::alpha_plane(kind, width, height, &source.bytes);
        let (l_tip_euc, rim_max) =
            stamp::qualify::compute_mask_gradient_and_rim(&alpha, width, height);
        let identity = self.next_mask_identity;
        self.next_mask_identity = self.next_mask_identity.wrapping_add(1).max(1);
        let outline = std::sync::OnceLock::new();
        if let Some(precomputed) = precomputed_outline {
            let _ = outline.set(precomputed);
        }
        let asset = MaskAsset {
            id: id.clone(),
            identity,
            format: source.format,
            source: source.bytes.clone(),
            extent: [width, height, width * bpp],
            l_tip_euc,
            rim_max,
            coverage: stamp::qualify::mask_coverage(&alpha),
            mean_pigment: layer_core::tip_masks::tip_alpha_weighted_mean(kind, &source.bytes),
            bounds: layer_render::TipBounds::of_bytes(&alpha, width, height),
            outline,
            _texture: texture,
            view,
            array_view,
        };
        if let Some(existing) = self.masks.iter_mut().find(|asset| asset.id == *id) {
            *existing = asset;
        } else {
            self.masks.push(asset);
        }
        self.record_brush_source_change(id, true);
        self.tip_arrays.retain(|entry| !entry.key.iter().any(|(entry_id, _)| entry_id == id));
        self.texture_sets.clear();
    }

    fn record_brush_source_change(&mut self, id: &AssetId, present: bool) {
        if !publishes_brush_outline(id) {
            return;
        }
        if let Some((_, state)) = self.brush_source_changes.iter_mut().find(|(existing, _)| existing == id) {
            *state = present;
        } else {
            self.brush_source_changes.push((id.clone(), present));
        }
    }

    fn resolve_tip_array(
        &mut self,
        assets: &[AssetId],
        dst_kind: layer_core::tip_masks::PictureKind,
        max_limit: u32,
    ) -> Result<(wgpu::TextureView, u32, u64), GpuRasterError> {
        let mut key = Vec::with_capacity(assets.len());
        let mut max_side = 1u32;
        for id in assets {
            let mask = self.mask(id)?;
            key.push((id.clone(), mask.identity));
            max_side = max_side.max(mask.extent[0].max(mask.extent[1]));
        }
        let side = max_side.clamp(1, max_limit.max(1));
        if let Some(pos) = self.tip_arrays.iter().position(|entry| entry.format == dst_kind && entry.side == side && entry.key == key) {
            let entry = self.tip_arrays.remove(pos);
            let out = (entry.view.clone(), entry.side, entry.identity);
            self.tip_arrays.push(entry);
            return Ok(out);
        }
        let levels = 32 - side.leading_zeros();
        let layers = assets.len() as u32;
        let bpp = dst_kind.channels() as u32;
        let size = wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: layers,
        };
        let format = wgpu_tip_format(dst_kind);
        let bytes = texture_bytes_for(size, levels, wgpu::TextureDimension::D2, format);
        let mut total: u64 = self.tip_arrays.iter().map(|entry| entry.bytes).sum();
        while self.tip_arrays.len() >= 8
            || (!self.tip_arrays.is_empty() && total.saturating_add(bytes) > TIP_ARRAY_CACHE_BYTES)
        {
            total = total.saturating_sub(self.tip_arrays.remove(0).bytes);
        }
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("layer brush tip array"),
            size,
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for (layer_idx, id) in assets.iter().enumerate() {
            let mask = self.mask(id)?;
            let mips = layer_core::tip_masks::build_tip_mip_chain(
                mask.picture_kind(),
                mask.extent[0],
                mask.extent[1],
                &mask.source,
                dst_kind,
                side,
                side,
            );
            for (mip, (cur_w, cur_h, cur)) in mips.iter().enumerate() {
                self.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: mip as u32,
                        origin: wgpu::Origin3d { x: 0, y: 0, z: layer_idx as u32 },
                        aspect: wgpu::TextureAspect::All,
                    },
                    cur,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(cur_w * bpp),
                        rows_per_image: Some(*cur_h),
                    },
                    wgpu::Extent3d {
                        width: *cur_w,
                        height: *cur_h,
                        depth_or_array_layers: 1,
                    },
                );
            }
        }
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            base_array_layer: 0,
            array_layer_count: Some(layers),
            ..Default::default()
        });
        let identity = self.next_mask_identity;
        self.next_mask_identity = self.next_mask_identity.wrapping_add(1).max(1);
        let out = (view.clone(), side, identity);
        self.tip_arrays.push(TipArrayAsset {
            key,
            format: dst_kind,
            side,
            identity,
            bytes,
            _texture: texture,
            view,
        });
        Ok(out)
    }

    fn mask(&self, id: &AssetId) -> Result<&MaskAsset, GpuRasterError> {
        self.masks
            .iter()
            .find(|asset| asset.id == *id)
            .ok_or_else(|| GpuRasterError::MissingBrushMask(id.clone()))
    }

    pub(crate) fn grain_paper_binding(
        style: &layer_render::DabStyle,
    ) -> Option<layer_core::paper::PaperBinding> {
        let grain = style.grain.as_ref()?;
        match &grain.texture {
            None => style.paper.clone(),
            Some(asset) => {
                let id = layer_core::paper::paper_id_from_asset(&asset.0)?;
                let texture = layer_core::paper::built_in_paper(id)?.texture.clone()?;
                let (mapping, target_offset) = match &style.paper {
                    Some(binding) => (binding.surface.mapping, binding.target_offset),
                    None => (
                        layer_core::paper::reference(
                            [1024, 1024],
                            [layer_core::paper::DEFAULT_PAPER_PPI; 2],
                        )
                        .mapping,
                        [0; 2],
                    ),
                };
                Some(layer_core::paper::PaperBinding {
                    surface: Arc::new(layer_core::paper::PaperSurface { texture, mapping }),
                    target_offset,
                })
            }
        }
    }

    pub(crate) fn tooth_paper_binding(style: &layer_render::DabStyle) -> Option<layer_core::paper::PaperBinding> {
        style.grain_eligibility().paper_tooth.then(|| style.paper.clone()).flatten()
    }

    pub(crate) fn style_paper_bindings(style: &layer_render::DabStyle) -> impl Iterator<Item = layer_core::paper::PaperBinding> {
        let second = stamp::second_field(style, false).map(|s| stamp::second_accum_style(style, s));
        let mut seen = Vec::new();
        std::iter::once(style).chain(second.as_ref())
            .flat_map(|part| Self::grain_paper_binding(part).into_iter().chain(Self::tooth_paper_binding(part)))
            .filter(|binding| paper::PaperTile::id_for(binding).is_none_or(|id| {
                let fresh = !seen.contains(&id);
                if fresh { seen.push(id); }
                fresh
            }))
            .collect::<Vec<_>>()
            .into_iter()
    }

    fn texture_set_key(style: &layer_render::DabStyle) -> TextureSetKey {
        let white = AssetId::from(WHITE_MASK_ASSET);
        let primary = style.tip.primary_asset().cloned().unwrap_or_else(|| white.clone());
        let grain = Self::grain_paper_binding(style)
            .as_ref()
            .and_then(paper::PaperTile::id_for)
            .or_else(|| style.grain.as_ref().and_then(|g| g.texture.clone()))
            .unwrap_or_else(|| white.clone());
        TextureSetKey { primary, grain }
    }

    fn prepare_paper(&mut self, style: &layer_render::DabStyle, priority: startup::Class) -> Result<(), GpuRasterError> {
        for binding in Self::style_paper_bindings(style) {
            self.prepare_paper_binding(&binding, priority)?;
        }
        Ok(())
    }

    fn prepare_paper_binding(&mut self, binding: &layer_core::paper::PaperBinding, priority: startup::Class) -> Result<(), GpuRasterError> {
        let compiler = Some(&self.compilation);
        self.papers.require(&self.device, compiler, binding, priority)?;
        if self.startup.is_none() { self.advance_papers(true, None)?; }
        Ok(())
    }

    fn missing_paper(&mut self, style: &layer_render::DabStyle, priority: startup::Class) -> Result<Option<AssetId>, GpuRasterError> {
        self.prepare_paper(style, priority)?;
        Ok(Self::style_paper_bindings(style)
            .filter_map(|binding| paper::PaperTile::id_for(&binding))
            .find(|id| self.papers.view(id).is_none()))
    }

    fn paper_ready(&mut self, style: &layer_render::DabStyle, priority: startup::Class) -> Result<bool, GpuRasterError> {
        Ok(self.missing_paper(style, priority)?.is_none())
    }

    fn paper_style(&self, style: &layer_render::DabStyle) -> (paper::Grain, f32) {
        let key = Self::texture_set_key(style);
        if let Some(binding) = Self::grain_paper_binding(style)
            && let Ok(tile) = paper::PaperTile::new(&binding.surface)
            && let Some(set) = self.texture_sets.iter().find(|set| set.key == key)
        {
            return (tile.grain(&binding), set.relief);
        }
        if let Some(asset) = style.grain.as_ref().and_then(|g| g.texture.as_ref())
            && let Ok(mask) = self.mask(asset)
        {
            return (
                paper::Grain {
                    tile: [mask.extent[0].max(1) as f32, mask.extent[1].max(1) as f32, 0., 0.],
                    axes: [1., 0., 0., 1.],
                },
                1.,
            );
        }
        (paper::Grain::FLAT, 1.)
    }

    fn paper_shade(&self) -> Option<(&wgpu::TextureView, [f32; 24], bool)> {
        let (binding, light, separated, flash) = match (&self.paper_lighting, &self.paper_overlay) {
            (Some(lit), _) => (&lit.binding, lit.light, lit.separated, false),
            (None, Some(overlay)) => (&overlay.paper, paper::flash_light(overlay.opacity), None, true),
            _ => return None,
        };
        let tile = paper::PaperTile::new(&binding.surface).ok()?;
        let exact = self.papers.slope(&tile.id(&binding.surface));
        let (view, stretch) = exact.map(|view| (view, 1.)).or_else(|| self.papers.nearest_slope(&binding.surface, &tile))?;
        let paper::Grain { tile: [pixels_x, pixels_y, offset_x, offset_y], axes } = tile.grain(binding);
        let slope = tile.slope_axes();
        let [x, y] = light.direction();
        let [r, g, b, a] = separated.unwrap_or_default();
        Some((view, [pixels_x, pixels_y, offset_x, offset_y, x, y, light.relief * stretch, light.through_paint, r, g, b, a,
            1., f32::from(u8::from(separated.is_some())), f32::from(u8::from(flash)), 0., axes[0], axes[1], axes[2], axes[3],
            slope[0], slope[1], slope[2], slope[3]], flash && exact.is_some()))
    }

    fn require_paper_slope(&mut self, binding: &layer_core::paper::PaperBinding, priority: startup::Class) -> Result<(), GpuRasterError> {
        let compiler = Some(&self.compilation);
        let id = self.papers.require(&self.device, compiler, binding, priority)?;
        self.papers.require_slope(&self.device, compiler, &id, priority);
        if self.startup.is_none() {
            self.advance_papers(true, None)?;
        }
        Ok(())
    }

    fn update_paper_lighting(&mut self, scene: layer_core::authored::SceneView<'_>) -> Result<(), GpuRasterError> {
        if scene.scope().is_some_and(|scope| !matches!(scope, layer_core::SceneScope::All)) { return Ok(()); }
        let separated = paper::separated_color(scene, self.device.working_space())?;
        let lighting = layer_core::paper::lit_paper(scene).and_then(|(paper, light)| Some(paper::PaperLighting {
            binding: layer_core::paper::PaperBinding { surface: Arc::new(layer_core::paper::surface(scene, paper)?), target_offset: [0; 2] },
            light,
            separated,
        }));
        if let Some(lighting) = &lighting {
            self.require_paper_slope(&lighting.binding, startup::DOCUMENT)?;
        }
        self.paper_lighting = lighting;
        Ok(())
    }

    fn shade_paper_export(&mut self, scene: layer_core::authored::SceneView<'_>, source: &wgpu::Texture, coverage: Option<&wgpu::Texture>,
        origin: [u32; 2], encoder: &mut wgpu::CommandEncoder) -> Result<Option<wgpu::Texture>, GpuRasterError> {
        let Some((sheet, light)) = layer_core::paper::lit_paper(scene) else { return Ok(None) };
        let Some(surface) = layer_core::paper::surface(scene, sheet) else { return Ok(None) };
        let binding = layer_core::paper::PaperBinding { surface: Arc::new(surface), target_offset: [0; 2] };
        let tile = paper::PaperTile::new(&binding.surface)?;
        let export = self.paper_export.get_or_insert_with(|| self.recipes.paper_export(&self.device));
        let slope = self.papers.slope(&tile.id(&binding.surface))
            .ok_or_else(|| GpuRasterError::Effect("Paper texture was not prepared for export".into()))?;
        let offset = scene.evaluation_offset64();
        let origin = [f64::from(origin[0]) - offset[0], f64::from(origin[1]) - offset[1]];
        export.encode(&self.device, encoder, source, coverage, slope, tile.grain(&binding), tile.slope_axes(), light, origin).map(Some)
    }

    pub(crate) async fn prepare_paper_slope_async(&mut self, id: &layer_core::AssetId, control: &snapshot::CaptureControl) -> Result<(), GpuRasterError> {
        if self.papers.slope(id).is_some() { return Ok(()); }
        let slot = control.decode_wake.clone();
        let wake: residency::Wake = Arc::new(move || { if let Some(waker) = slot.lock().unwrap().as_ref() { waker.wake_by_ref(); } });
        struct Guard<'a>(&'a mut WgpuRasterizer, Option<residency::Wake>);
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                self.0.preparation_wake = self.1.take();
                if let (Some((_, queue)), Some(wake)) = (&self.0.moving_decode, &self.0.preparation_wake) {
                    queue.set_wake(wake.clone());
                }
                self.0.clear_image_decode_waker();
            }
        }
        let previous = self.preparation_wake.replace(wake.clone());
        if let Some((_, queue)) = &self.moving_decode { queue.set_wake(wake); }
        let guard = Guard(self, previous);
        std::future::poll_fn(|cx| {
            let r = &mut *guard.0;
            r.register_image_decode_waker(cx.waker());
            if let Err(err) = control.check() { return std::task::Poll::Ready(Err(err)); }
            if let Some(loss) = r.device.loss().error() { return std::task::Poll::Ready(Err(loss.clone())); }
            if r.papers.slope(id).is_some() { return std::task::Poll::Ready(Ok(())); }
            if let Err(err) = r.advance_papers(false, None) { return std::task::Poll::Ready(Err(err)); }
            if r.papers.slope(id).is_some() { return std::task::Poll::Ready(Ok(())); }
            r.register_image_decode_waker(cx.waker());
            if let Err(err) = control.check() { return std::task::Poll::Ready(Err(err)); }
            let decoding = r.moving_decode.as_ref().is_some_and(|(_, queue)| queue.pending());
            let ready = r.moving_decode.as_ref().is_some_and(|(_, queue)| queue.ready());
            match r.papers.outstanding_for(id, decoding) {
                None => std::task::Poll::Ready(Err(GpuRasterError::Effect("Paper texture preparation stopped".into()))),
                Some(frame_demand::Outstanding::Blocked(frame_demand::Input::Compile)) => {
                    std::task::Poll::Ready(Err(GpuRasterError::Effect("Paper texture pipelines were not ready".into())))
                }
                Some(frame_demand::Outstanding::Runnable) if !decoding && !ready
                    && r.papers.wanted_images(None).is_ok_and(|wanted| !wanted.is_empty()) => {
                    std::task::Poll::Ready(Err(GpuRasterError::Effect("Paper preparation worker unavailable".into())))
                }
                Some(frame_demand::Outstanding::Runnable) => { cx.waker().wake_by_ref(); std::task::Poll::Pending }
                Some(frame_demand::Outstanding::Blocked(_)) => std::task::Poll::Pending,
            }
        }).await
    }

    fn advance_papers(&mut self, wait: bool, held: Option<layer_core::TextureSource>) -> Result<(), GpuRasterError> {
        while let Some((prepared, charge)) = self.moving_decode.as_mut().and_then(|(_, queue)| queue.poll()) {
            self.source_results.push_back((self.device.working_space(), prepared, charge));
        }
        for (space, prepared, charge) in std::mem::take(&mut self.source_results) {
            let object_image_mips::PreparedImageWork::Paper { blob, coordinate, pixels } = &prepared else {
                self.source_results.push_back((space, prepared, charge));
                continue;
            };
            self.papers.accept_image(&self.device, &self.queue, blob, *coordinate, pixels)?;
            self.decode_consumed();
        }
        for (blob, coordinate) in self.papers.wanted_images(held.as_ref())? {
            if !self.request_paper_decode(blob, coordinate)? { break; }
        }
        self.papers.advance(&self.device, &self.queue, wait, held.as_ref(), self.preparation_wake.as_ref())
    }

    pub(crate) fn held_paper_texture(&self) -> Option<layer_core::TextureSource> {
        self.paper_overlay.as_ref().filter(|overlay| overlay.moving && paper::PaperTile::new(&overlay.paper.surface)
            .is_ok_and(|tile| self.papers.nearest_slope(&overlay.paper.surface, &tile).is_some()))
            .map(|overlay| overlay.paper.surface.texture.clone())
    }

    pub(crate) fn paper_work_outstanding(&self) -> Option<frame_demand::Outstanding> {
        self.papers.any_outstanding(self.held_paper_texture().as_ref(), self.image_decode_waiting())
    }

    fn texture_view(&self, id: &AssetId) -> Result<&wgpu::TextureView, GpuRasterError> {
        self.papers.view(id).map_or_else(|| self.mask(id).map(|mask| &mask.view), Ok)
    }

    fn ensure_texture_set(&mut self, style: &layer_render::DabStyle) -> Result<TextureSetKey, GpuRasterError> {
        self.prepare_paper(style, startup::BRUSH)?;
        self.bind_texture_set(style)
    }

    fn bind_texture_set(&mut self, style: &layer_render::DabStyle) -> Result<TextureSetKey, GpuRasterError> {
        let key = Self::texture_set_key(style);
        if self.texture_sets.iter().any(|set| set.key == key) {
            return Ok(key);
        }
        let primary = self.texture_view(&key.primary)?;
        let grain = self.texture_view(&key.grain)?;
        let bind_group = create_advanced_texture_bind_group(
            &self.device,
            &self.advanced_texture_layout,
            [primary, grain],
            &self.brush_sampler,
        );
        let relief = self.papers.relief(&key.grain).unwrap_or(1.);
        self.texture_sets.push(TextureSet {
            key: key.clone(),
            bind_group,
            relief,
        });
        Ok(key)
    }

    fn missing_brush_texture(&mut self, style: &layer_render::DabStyle) -> Option<AssetId> {
        let key = Self::texture_set_key(style);
        let papers: Vec<AssetId> = Self::style_paper_bindings(style).filter_map(|b| paper::PaperTile::id_for(&b)).collect();
        let tips: Vec<AssetId> = style
            .tip
            .assets()
            .iter()
            .cloned()
            .chain(stamp::second_tip_assets(style))
            .collect();
        let missing_tip = tips.iter().any(|id| self.texture_view(id).is_err());
        let missing_paper = papers.iter().any(|id| self.papers.view(id).is_none());
        if !missing_tip && !missing_paper && self.texture_sets.iter().any(|set| set.key == key) {
            return None;
        }
        let ready = if let Some(startup) = &mut self.startup {
            startup.masks.style(&startup.compiler, style, startup::BRUSH, None);
            startup.masks.take_ready(&startup.compiler).ok().unwrap_or_default()
        } else {
            Vec::new()
        };
        for (id, mask) in ready {
            let _ = self.upload_prepared_mask(&id, mask);
        }
        if self.prepare_paper(style, startup::BRUSH).is_err() {
            return None;
        }
        tips.into_iter()
            .chain([key.primary, key.grain])
            .chain(papers)
            .find(|id| {
                self.texture_view(id).is_err()
                    && (self.papers.requested(id)
                        || self.startup.as_ref().is_some_and(|startup| startup.masks.generates(id)))
            })
    }

    pub(crate) fn texture_pending(&self, id: &AssetId) -> bool {
        self.texture_view(id).is_err() && if self.papers.requested(id) { !self.papers.work_pending(id, self.image_decode_waiting()) }
            else { self.startup.as_ref().is_some_and(|startup| startup.masks.generates(id)) }
    }

    fn require_brush<'a, T: compile::Resource>(&self, recipes: impl IntoIterator<Item = &'a Deferred<T>>, held: &mut Vec<Deferred<T>>) {
        held.extend(recipes.into_iter().filter(|recipe| !self.compilation.require([*recipe], startup::BRUSH)).cloned());
    }

    fn brush_batches_wait(&mut self, packet: FramePacket<'_>) -> Option<frame_demand::UnitWait> {
        let mut compiling = compile::Needs::default();
        let mut texture = None;
        for batch in packet.dab_batches.iter().filter(|batch| !watercolor::simulated(batch)) {
            if let DabBatchKind::RasterOperation(index) = batch.kind
                && let Some(operation) = packet.scene.operations(batch.target).and_then(|ops| ops.get(index as usize))
            {
                self.require_brush([&self.layer_masks.initialize], &mut compiling.render);
                self.require_brush(self.selection_clip.pipelines(), &mut compiling.compute);
                if !batch.target.is_coverage()
                    && let Some(pipeline) = scene::operation_pipeline(&operation.kind) {
                    self.require_brush([&self.scene_pipelines.pipeline[pipeline]], &mut compiling.render);
                }
                if matches!(operation.kind, layer_core::RasterOperationKind::ApplyMask | layer_core::RasterOperationKind::Erase { alpha_locked: false }) {
                    let settles = matches!(operation.kind, layer_core::RasterOperationKind::ApplyMask)
                        || batch_pixel_rect(batch, packet.scene.target_extent(batch.target)) == PixelRect::full(packet.scene.target_extent(batch.target));
                    if settles && self.paint_layers.iter().any(|layer| layer.id == batch.target && layer.watercolor.is_some()) {
                        self.require_brush([&self.pipelines.watercolor_compute.1], &mut compiling.compute);
                    }
                }
                if let Some(fill) = scene::fill_texture(&operation.kind)
                    && let Some(binding) = &fill.paper
                    && self.prepare_paper_binding(binding, startup::BRUSH).is_ok() {
                    texture = texture.or_else(|| paper::PaperTile::id_for(binding).filter(|id| self.papers.view(id).is_none()));
                }
                if batch.dab_count==0 {continue;}
            }
            texture = texture.or(self.missing_brush_texture(&batch.style));
            if uses_stamp_storage_batch(batch) {
                if (is_pooled_contact_batch(batch) || batch.kind != DabBatchKind::Preview)
                    && batch.style.selection.is_some()
                {
                    self.require_brush(self.selection_clip.pipelines(), &mut compiling.compute);
                }
                continue;
            }
            let dabs = packet.dabs.get(batch.first_dab as usize..(batch.first_dab + batch.dab_count) as usize).unwrap_or_default();
            if batch.style.retouch.is_some() {
                let (render, compute) = self.retouch_pipelines().required(batch.style.execution);
                self.require_brush(&render, &mut compiling.render);
                self.require_brush(&compute, &mut compiling.compute);
            }
            let reach = dry_material::Reach::of_dabs(dabs);
            if !self.startup.as_ref().is_some_and(|startup| startup.strokes.covers(&batch.style))
                || (batch.style.mode == DabMode::Paint && reach.varies_color() && dry_material::aggregate_kernel(&batch.style))
            {
                let mask = layer_masks::MaskRenderer::is_mask(packet.scene, batch.target);
                let mut required = compile::Needs::default();
                required.style(self, &batch.style, reach, mask, batch.kind == DabBatchKind::Preview);
                self.require_brush(&required.render, &mut compiling.render);
                self.require_brush(&required.compute, &mut compiling.compute);
            }
        }
        let pooled_plan = if packet.dab_batches.iter().any(is_pooled_contact_batch) {
            brush_tiles::plan_packet(packet, |target| packet.scene.target_extent(target))
                .ok()
                .and_then(|plans| self.build_pooled_contact_plan(packet, &plans))
        } else {
            None
        };
        let stamp_reqs = self.stamp.packet_requirements(
            &self.device,
            &packet,
            self.device.working_space(),
            self.document_color.depth,
            self.live_edit_frame.is_some(),
            pooled_plan.as_ref(),
            |style, mask| self.dispatched_accum_variants(style, mask),
        );
        let include_half = stamp_reqs.half;
        for mode in stamp::pool::StorageMode::STAMP_MODES {
            let i = mode.index();
            for (used, paper) in [(stamp_reqs.modes[i], false), (stamp_reqs.paper_modes[i], true)] {
                if used {
                    self.require_brush(self.pipelines.stamp.mode_pipelines_for(mode, stamp_reqs.accum_variants, include_half, false, paper), &mut compiling.compute);
                }
            }
            for edged in [false, true] {
                if stamp_reqs.resolve_mask_modes[i][usize::from(edged)] {
                    self.require_brush([self.pipelines.stamp.resolve_mask_pipeline(mode, edged)], &mut compiling.compute);
                }
            }
        }
        for (variant, used) in stamp_reqs.contact_accum.into_iter().enumerate() {
            if used {
                self.require_brush(
                    [self.pipelines.stamp.contact_accum_pipeline(variant & 1 != 0, variant & 2 != 0)],
                    &mut compiling.compute,
                );
            }
        }
        if stamp_reqs.contact_resolve {
            self.require_brush(
                self.pipelines.stamp.contact_resolve_pipelines(include_half),
                &mut compiling.compute,
            );
        }
        for (variant, used) in stamp_reqs.contact_mixed_accum.into_iter().enumerate() {
            if used {
                self.require_brush(
                    [self.pipelines.stamp.contact_accum_mixed_pipeline(variant & 1 != 0, variant & 2 != 0)],
                    &mut compiling.compute,
                );
            }
        }
        if stamp_reqs.contact_mixed_resolve {
            self.require_brush(
                self.pipelines.stamp.contact_mixed_resolve_pipelines(include_half),
                &mut compiling.compute,
            );
        }
        if stamp_reqs.contact_promote {
            self.require_brush([&self.pipelines.stamp.contact_promote], &mut compiling.compute);
        }
        for (paper, variants) in [(false, stamp_reqs.second_accum_variants[0]), (true, stamp_reqs.second_accum_variants[1])] {
            if variants != 0 {
                self.require_brush(
                    self.pipelines.stamp.second_accum_pipelines(variants, paper),
                    &mut compiling.compute,
                );
            }
        }
        if stamp_reqs.second_finish {
            self.require_brush([&self.pipelines.stamp.finish_second], &mut compiling.compute);
        }
        for (i, mode) in stamp::pipelines::SECOND_MODES.into_iter().enumerate() {
            for edged in [false, true] {
                if stamp_reqs.second_plain[i][usize::from(edged)] {
                    let route = if edged { stamp::pipelines::ResolveRoute::PlainEdged } else { stamp::pipelines::ResolveRoute::Plain };
                    self.require_brush(self.pipelines.stamp.color_resolves(mode, include_half, route, true), &mut compiling.compute);
                }
            }
            if stamp_reqs.second_ordered[i] {
                self.require_brush(
                    self.pipelines.stamp.color_resolves(mode, include_half, stamp::pipelines::ResolveRoute::OrderedSeparate, true),
                    &mut compiling.compute,
                );
            }
        }
        for (i, mode) in stamp::pipelines::WET_MODES.into_iter().enumerate() {
            for edged in [false, true] {
                if stamp_reqs.second_wet[i][usize::from(edged)] {
                    let route = if edged { stamp::pipelines::ResolveRoute::WetEdged } else { stamp::pipelines::ResolveRoute::Wet };
                    self.require_brush(self.pipelines.stamp.color_resolves(mode, include_half, route, true), &mut compiling.compute);
                }
            }
        }
        if stamp_reqs.edge_depth {
            self.require_brush(self.pipelines.stamp.edge_depth_pipelines(), &mut compiling.compute);
        }
        if stamp_reqs.promote {
            self.require_brush([&self.pipelines.stamp.promote], &mut compiling.compute);
        }
        if stamp_reqs.promote_reduced {
            self.require_brush([&self.pipelines.stamp.promote_reduced], &mut compiling.compute);
        }
        if stamp_reqs.copy_slots {
            self.require_brush([&self.pipelines.stamp.copy_slots], &mut compiling.compute);
        }
        for (paper, wet) in [(false, stamp_reqs.wet.as_slice()), (true, stamp_reqs.wet_paper.as_slice())] {
            for (variant, _) in wet.iter().enumerate().filter(|(_, used)| **used) {
                self.require_brush(
                    self.pipelines.stamp.wet_pipelines(variant, stamp_reqs.wet_spread, paper),
                    &mut compiling.compute,
                );
                self.require_brush([&self.pipelines.stamp.copy_slots], &mut compiling.compute);
            }
        }
        let one = stamp_reqs.wet_spread & stamp::LOAD_ONE != 0;
        let grid = !one || stamp_reqs.wet_spread & stamp::LOAD_GRID != 0;
        for (base, _) in stamp_reqs.wet_gather.iter().enumerate().filter(|(_, used)| **used) {
            self.require_brush(
                [
                    grid.then_some(&self.pipelines.stamp.wet_pickup_gather[base & 1]),
                    grid.then_some(&self.pipelines.stamp.wet_pickup_gathered[base >> 1]),
                    one.then_some(&self.pipelines.stamp.wet_walk_gather[base & 1]),
                    one.then_some(&self.pipelines.stamp.wet_walk_gathered[if base >= 4 { 2 } else { 0 }]),
                    (one && base < 4).then_some(&self.pipelines.stamp.wet_walk_gathered[1]),
                ]
                .into_iter()
                .flatten(),
                &mut compiling.compute,
            );
        }
        for (m_idx, mode) in stamp::pipelines::WET_MODES.into_iter().enumerate() {
            for edged in [false, true] {
                if stamp_reqs.wet_resolve[m_idx][usize::from(edged)] {
                    let route = if edged { stamp::pipelines::ResolveRoute::WetEdged } else { stamp::pipelines::ResolveRoute::Wet };
                    self.require_brush(self.pipelines.stamp.color_resolves(mode, include_half, route, false), &mut compiling.compute);
                }
            }
        }
        if !compiling.render.is_empty() || !compiling.compute.is_empty() {
            return Some(frame_demand::UnitWait::input(frame_demand::Producer::Compile(Arc::new(compiling))));
        }
        texture.map(|id| frame_demand::UnitWait::input(frame_demand::Producer::Texture(id)))
    }

    pub(crate) fn background_pipeline_ready(&self, pipeline: &deferred::Deferred<wgpu::ComputePipeline>) -> bool {
        self.compilation.require([pipeline],startup::VALIDATION)
    }

    fn validate_and_prepare_brush_resources(
        &mut self,
        batches: &[DabBatch],
    ) -> Result<(), GpuRasterError> {
        for batch in batches.iter().filter(|batch| !watercolor::simulated(batch)) {
            self.ensure_texture_set(&batch.style)?;
        }
        Ok(())
    }

    fn register_tiled_sources(&mut self, scene: SceneView<'_>) {
        self.tiled_sources.retain(|target, _| scene.paint_base(*target).is_some() && source_access::placed_targets(scene).any(|t|t==*target));
        for &handle in scene.order() {
            let Some(source) = scene.paint_source(handle).and_then(|p| p.base.as_ref()) else { continue; };
            let target = scene.source_target(handle).unwrap();
            if self.tiled_sources.get(&target).is_none_or(|current| !current.image.same_owner(&source.image) || current.offset != source.offset || current.policy != source.policy) {
                self.tiled_sources.insert(target, source.clone());
            }
        }
    }
    /// Set the document topology independently of full-composite allocation.
    /// Snapshot/window consumers prepare only their own pixel dependencies.
    fn ensure_document_metadata(&mut self, extent: [u32; 2], scene: SceneView<'_>) -> Result<bool, GpuRasterError> {
        if let Some(regions) = &mut self.regions { regions.raw.clear_bindings(); }
        if extent.contains(&0) { return Err(GpuRasterError::InvalidExtent); }
        let resized = extent != self.document_extent;
        if resized || self.artwork_frame.as_ref().is_some_and(|frame| {
            frame.scene.view().order().iter().any(|&handle| {
                scene.occurrence(handle).is_none_or(|new| {
                    let old_scene = frame.scene.view();
                    let old = old_scene.occurrence(handle).unwrap();
                    old.content != new.content || match (old_scene.paint_source(handle).and_then(|p| p.base.as_ref()), scene.paint_source(handle).and_then(|p| p.base.as_ref())) {
                        (Some(a), Some(b)) => !a.image.same_owner(&b.image) || a.offset != b.offset || a.policy != b.policy,
                        (None, None) => false,
                        _ => true,
                    }
                })
            })
        }) { self.artwork_frame = None; self.live_preserved_target = None; }
        let retained = source_access::retained_targets(scene);
        self.retain_native_backing(&retained, resized);
        if resized {
            self.selection_clip.reset();
            self.document_extent = extent;
            let vector_selection = self.display_selection.as_ref()
                .filter(|(selection, _)| !matches!(selection.shape, layer_core::SelectionShape::Pixels(_)))
                .map(|(selection, _)| selection.clone());
            if let Some(selection) = vector_selection {
                self.display_selection = None;
                self.replace_display_selection(Some(&selection))?;
            }
            self.paint_layers.clear();
            self.clear_preview_pages();
            self.scale_display = None;
            self.preview_requires_base = false;
            self.preview_contribution = false;
        }
        self.update_target_geometry(&retained.iter().map(|(target, scene)| (*target, scene.target_extent(*target))).collect(), resized)?;
        self.register_tiled_sources(scene);
        self.paint_layers.retain(|stored| retained.contains_key(&stored.id) && matches!(stored.id, SourceTarget::Paint(_)));
        for &target in retained.keys().filter(|target| matches!(target, SourceTarget::Paint(_))) {
            if self.paint_layers.iter().all(|stored| stored.id != target) {
                self.paint_layers.push(PaintLayer { id: target, pages: Default::default(), coverage_pages: Default::default(),
                    watercolor_wetness_pages: Default::default(), watercolor: None });
            }
        }
        Ok(resized)
    }

    fn create_page(&self, coordinate: [u32; 2], label: &'static str) -> LayerPage {
        let primary = resident::Resident::unwritten(self.create_page_surface(&self.raster_tiers.paint, label));
        LayerPage {
            derived:None,
            coordinate,
            primary,
            secondary: None,
            active_secondary: false,
            primary_needs_clear: true,
            stroke_start: None,
        }
    }

    fn create_page_surface(&self, tier: &Arc<residency::Tier>, label: &'static str) -> PageSurface {
        create_page_surface(
            &self.device,
            [PAGE_SIZE, PAGE_SIZE],
            self.device.working_format(),
            label,
            tier,
        )
    }

    fn create_scalar_page_surface(&self, tier: &Arc<residency::Tier>, label: &'static str) -> PageSurface {
        create_page_surface(
            &self.device,
            [PAGE_SIZE, PAGE_SIZE],
            self.device.scalar_format(),
            label,
            tier,
        )
    }

    fn create_stroke_coverage_page(&self, coordinate: [u32; 2], side: u32, slabs: u32, rgba: bool) -> StrokeCoveragePage {
        let extent = [side, side * slabs];
        let format = if rgba { wgpu::TextureFormat::Rgba32Float } else { self.device.scalar_format() };
        let [primary, secondary] = ["layer stroke coverage page A", "layer stroke coverage page B"].map(|label|
            resident::Resident::unwritten(create_page_surface(&self.device, extent, format, label, &self.raster_tiers.paint)));
        StrokeCoveragePage { coordinate, primary, secondary, active_secondary: false, owner: None,state:None }
    }

    fn stroke_finish_pages<'a>(&'a self, batch: &'a DabBatch) -> impl Iterator<Item = [u32; 2]> + 'a {
        self.paint_layers.iter()
            .filter(move |layer| batch.stroke_end && batch.style.execution.heals() && layer.id == batch.target)
            .flat_map(|layer| &layer.coverage_pages)
            .filter(move |page| page.owner == Some(batch.stroke_id))
            .map(|page| page.coordinate)
    }

    fn preview_from_persistent(&self, batches: &[DabBatch]) -> bool {
        if self.fill_preview.is_some() { return false; }
        let previews = || batches.iter().filter(|batch| !batch.target.is_coverage() && preview_batch(batch) && !uses_stamp_storage_batch(batch) && has_brush_work(batch));
        let targets = previews().map(|batch| batch.target).collect::<std::collections::BTreeSet<_>>();
        !targets.is_empty() && (targets.len() == previews().count() || previews().all(|batch| destination_material::display_sized(&batch.style)))
    }

    fn sparse_preview(batches: &[DabBatch]) -> bool {
        batches.iter().filter(|batch| !batch.target.is_coverage() && preview_batch(batch) && !uses_stamp_storage_batch(batch) && has_brush_work(batch))
            .all(|batch| pointwise(&batch.style) || batch.style.execution == BrushExecution::Liquify)
    }

    fn tracks_stroke_start(batch: &DabBatch) -> bool {
        if uses_stamp_storage_batch(batch) { return false; }
        lies_over_stroke_start(&batch.style) || stable_blender(&batch.style)
    }

    fn brush_work_planned(batch: &DabBatch, tiles: &[BrushTile], extent: [u32; 2]) -> bool {
        if batch.style.execution == BrushExecution::Liquify { !tiles.is_empty() }
        else { paints(batch, extent) }
    }

    fn preview_pages(batches: &[DabBatch], batch: &DabBatch, tiles: &[BrushTile], extent: [u32; 2]) -> std::collections::BTreeSet<[u32; 2]> {
        if !preview_batch(batch) || batch.target.is_coverage() || uses_stamp_storage_batch(batch) || tiles.is_empty() { return Default::default(); }
        if Self::sparse_preview(batches) { tiles.iter().map(|tile| tile.coordinate).collect() }
        else { page_coordinates(Self::brush_display_damage(batch, tiles, extent)).collect() }
    }

    fn brush_display_damage(batch: &DabBatch, tiles: &[BrushTile], extent: [u32; 2]) -> PixelRect {
        let bounds=batch_pixel_rect(batch,extent);
        if batch.style.is_stamp() {
            bounds
        } else if batch.style.execution==BrushExecution::Liquify {
            tiles.iter().fold(PixelRect::EMPTY,|bounds,tile|bounds.union(page_rect(tile.coordinate))).intersect(PixelRect::full(extent))
        } else if pointwise(&batch.style) {
            tiles.iter().fold(PixelRect::EMPTY,|bounds,tile|bounds.union(page_rect(tile.coordinate))).intersect(bounds)
        } else {bounds}
    }

    fn clears_stroke_starts(&self, batch: &DabBatch, tiles: &[BrushTile], extent: [u32; 2]) -> bool {
        !uses_stamp_storage_batch(batch) && batch.kind == DabBatchKind::Persistent && batch.stroke_start && batch.style.execution != BrushExecution::Liquify
            && Self::brush_work_planned(batch, tiles, extent)
    }

    fn destination_pages(
        &self,
        batches: &[DabBatch],
        tiles: &[Vec<BrushTile>],
    ) -> std::collections::BTreeSet<(SourceTarget, [u32; 2])> {
        let mut destination_pages = std::collections::BTreeSet::new();
        for (batch, tiles) in batches.iter().zip(tiles).filter(|(batch, _)| {
            batch.kind == DabBatchKind::Persistent
                && !batch.target.is_coverage()
                && !uses_stamp_storage_batch(batch)
                && batch.style.execution != BrushExecution::Liquify
                && !self.in_place_dry_material(batch)
        }) {
            destination_pages.extend(tiles.iter().map(|tile| (batch.target, tile.coordinate)));
        }
        destination_pages
    }

    fn stroke_start_at(&self,batch:&DabBatch,coordinate:[u32;2],intent:&raster::contents::Intent,reads_preview:bool,
        declaration:Option<&Arc<scene::PreviewDeclaration>>)->Option<(&StrokeStart,bool)> {
        self.paint_layers.iter().find(|layer|layer.id==batch.target).and_then(|layer|layer.pages.at(coordinate))
            .and_then(|page|page.stroke_start.as_ref()).filter(|start|start.state.matches(batch.stroke_id,intent)).map(|start|(start,false))
            .or_else(||reads_preview.then(||self.preview_page(batch.target, coordinate)).flatten().and_then(|page|page.stroke_start.as_ref())
                .filter(|start|start.matches(batch.stroke_id,intent,declaration)).map(|start|(start,true)))
    }

    fn forget_bindings(&self, target: Option<SourceTarget>, coordinate: [u32; 2], views: &[wgpu::TextureView], buffers: &[wgpu::Buffer]) {
        self.material_holders.forget(target, coordinate, views, buffers);
    }

    fn material_key(&self,views:[&wgpu::TextureView;11])->bindings::MaterialKey {
        ([self.dab_buffer.clone(),self.material_records.binding().buffer.clone()],views.map(Clone::clone))
    }

    fn material_offsets(&self, batch: &DabBatch) -> [Option<[i32; 2]>; 9] {
        let stored = batch.style.execution == BrushExecution::Liquify || self.in_place_dry_material(batch) || self.compact_preview_contribution(batch);
        let center = pointwise(&batch.style);
        std::array::from_fn(|i| (!stored && (!center || i == 4)).then_some([i as i32 % 3 - 1, i as i32 / 3 - 1]))
    }

    fn reads_own_page(&self, batch: &DabBatch, batch_index: usize, coordinate: [u32; 2], target: BrushEncodingTarget) -> bool {
        !target.is_preview() || self.preview_declaration(batch.target)
            .is_some_and(|declaration| declaration.holds(coordinate, scene::PreviewStage::BeforeBatch(batch_index)))
    }

    #[allow(clippy::too_many_arguments)]
    fn material_bind_group(
        &mut self,
        batch: &DabBatch,
        batch_index:usize,
        coordinate: [u32; 2],
        target: BrushEncodingTarget,
        intent: &raster::contents::Intent,
        retouch: Option<&[wgpu::TextureView; 8]>,
        display: Option<usize>,
        encoder: &mut crate::submission::CommandEncoder,
    ) -> Result<bindings::MaterialSources, GpuRasterError> {
        let result=(|| {
            let reads_preview = target == (BrushEncodingTarget::Preview { from_persistent: false });
            let declares_preview = target.is_preview();
            let offsets = self.material_offsets(batch);
            let mut neighborhood=self.brush_inputs.take().ok_or(GpuRasterError::Invariant("brush inputs are not prepared"))?;
            #[cfg(test)] let _record=scene::sources::record_reads(&neighborhood);
            let source_preview=declares_preview.then_some(scene::PreviewStage::BeforeBatch(batch_index));
            let receipt=encoder.submission();
            let retained = stable_blender(&batch.style);
            let mut history=Vec::new();
            let declaration=declares_preview.then(||self.preview_declaration(batch.target).cloned().ok_or(GpuRasterError::Invariant("prepared material bind group state is inconsistent"))).transpose()?;
            let accepting=declaration.as_ref().filter(|declaration|declaration.accepts(coordinate));
            let collecting=accepting.is_some();
            if Self::tracks_stroke_start(batch) && !(declares_preview && !reads_preview) {
                let committed_start = declaration.as_ref().is_some_and(|declaration|declaration.committed_seed(coordinate));
                let needed = if reads_preview { !committed_start && self.preview_pages_at(batch.target,coordinate).next()
                    .is_some_and(|page|page.stroke_start.as_ref().is_none_or(|start|!start.matches(batch.stroke_id,intent,declaration.as_ref()))) }
                    else {self.paint_layers.iter().find(|layer|layer.id==batch.target).and_then(|layer|layer.pages.at(coordinate))
                        .is_some_and(|page|page.stroke_start.as_ref().is_none_or(|start|!start.state.matches(batch.stroke_id,intent)))};
                let start = if needed {
                    self.accepted_raster_output(batch.target,RasterOutput::StrokeStart(coordinate,batch.stroke_id,reads_preview))?;
                    let start=prepared_raster_output(self.take_prepared_stroke_start(batch.target, coordinate, batch.stroke_id, reads_preview))?;
                    let shared=start.holds_texture(&self.empty_start.texture);
                    if shared && (reads_preview || !self.empty_page(batch.target,RasterPlane::Color,coordinate,intent.version())) {
                        return Err(GpuRasterError::Invariant("a shared empty stroke start was prepared for painted pixels"));
                    }
                    Some((start,shared))
                }
                    else { None };
                let preview_expected=reads_preview.then(||self.preview_expected(batch.target,RasterPlane::Color,coordinate,scene::PreviewStage::BeforeBatch(batch_index))).transpose()?;
                let start_context=reads_preview.then(||self.preview_ticket(batch.target,RasterPlane::Color,coordinate,scene::PreviewStage::BeforeBatch(batch_index),scene::PreviewPass::Color,intent)).transpose()?;
                let start_read=if needed {
                    let [Some(read),None]=neighborhood.brush_color(self,batch.target,coordinate,source_preview,&receipt)?
                        else {return Err(GpuRasterError::Invariant("stroke start input is not prepared"));};
                    let witness=neighborhood.witnesses(batch.target,RasterPlane::Color,coordinate).into_iter().next()
                        .ok_or(GpuRasterError::Invariant("stroke start input witness is not prepared"))?;
                    Some((read.sampled(),witness))
                }else {None};
                let page = if reads_preview {
                    (!committed_start).then(|| self.preview_pages_mut(batch.target).and_then(|pages| pages.at_mut(coordinate))).flatten()
                } else {
                    self.paint_layers.iter_mut().find(|l| l.id == batch.target)
                        .and_then(|l| l.pages.at_mut(coordinate))
                };
                if let (Some(page),Some((mut start,shared)))=(page,start) {
                    let expected=preview_expected.as_ref().unwrap_or_else(||intent.version());
                    let (read,witness)=start_read.ok_or(GpuRasterError::Invariant("stroke start input is not prepared"))?;
                    let mut copied=true;let read=read.take(&mut copied);
                    let write=start.initialize(&receipt).ok_or(GpuRasterError::Invariant("prepared output was already initialized"))?.completed(copied);
                    if let Some(declaration)=accepting {
                        declaration.accept_inputs(batch.target,RasterPlane::Color,coordinate,scene::PreviewStage::Seed,scene::PreviewPass::StrokeStart,vec![witness.clone()])?;
                        history.push(witness.clone());
                    }
                    if !shared {write.value().copy_from(&read.texture,read.texture.size(),encoder);}
                    let version=expected.clone();write.publish(&version);
                    page.stroke_start=Some(StrokeStart {state:MaterialState {stroke:batch.stroke_id,input:intent.clone(),version},preview:start_context,surface:start});
                }
            }
            let mut complete=true;
            let selected=self.brush_layer_neighborhood(&mut neighborhood,batch.target,coordinate,offsets,source_preview,collecting.then_some(&mut history),encoder)?
                .map(|view|view.map(|view|view.take(&mut complete)));
            if let Some(declaration) = accepting
                && Self::tracks_stroke_start(batch)
                && !reads_preview
                && self.stroke_start_at(batch, coordinate, intent, false, Some(declaration)).is_none()
                && let Some(witness) = neighborhood.witnesses(batch.target, RasterPlane::Color, coordinate).into_iter().next()
            {
                declaration.accept_inputs(batch.target, RasterPlane::Color, coordinate, scene::PreviewStage::Seed, scene::PreviewPass::StrokeStart, vec![witness])?;
            }
            let layer = self
                .paint_layers
                .iter()
                .find(|layer| layer.id == batch.target)
                .ok_or(GpuRasterError::MissingPaintLayer(batch.target))?;
            let mut selected_starts:[Option<wgpu::TextureView>;9]=std::array::from_fn(|_|None);
            let mut views:[&wgpu::TextureView;9]=std::array::from_fn(|index|selected[index].as_ref().unwrap_or(&self.empty_view));
            let current = views[4];
            if retained {
                for ((index,view),selected_start) in views.iter_mut().enumerate().zip(selected_starts.iter_mut()) {
                    let [x, y] = [coordinate[0] as i32 + index as i32 % 3 - 1,
                        coordinate[1] as i32 + index as i32 / 3 - 1];
                    if x < 0 || y < 0 { continue; }
                    let at = [x as u32, y as u32];
                    if let Some((start,predicted))=self.stroke_start_at(batch,at,intent,reads_preview,declaration.as_ref()) {
                        let (tile,witness)=neighborhood.brush_state(batch.target,at,scene::sources::BrushState::Start(batch.stroke_id),predicted,&start.state.version,&receipt)?;
                        let tile=tile.take(&mut complete);
                        if let Some(declaration)=accepting {
                            declaration.accept_inputs(batch.target,RasterPlane::Color,at,scene::PreviewStage::Seed,scene::PreviewPass::StrokeStart,vec![witness.clone()])?;
                            history.push(witness);
                        }*view=selected_start.insert(tile.view);
                    }
                }
            }
            if let Some(pages) = retouch {
                for (slot, page) in [0, 1, 2, 3, 5, 6, 7, 8].into_iter().zip(pages) {
                    views[slot] = page;
                }
            }
            let predicted_coverage = if declares_preview && self.reads_own_page(batch, batch_index, coordinate, target) {
                self.preview_coverage_pages.all_at(coordinate).find(|p| p.fits(&batch.style))
            } else {
                None
            }
            ;
            let coverage_page=predicted_coverage.or_else(|| {
                layer
                    .coverage_pages.all_at(coordinate)
                    .find(|p| p.fits(&batch.style) && p.owner == Some(batch.stroke_id))
            })
            .map(|page| {
                let state=page.state.as_ref().filter(|state|state.matches(batch.stroke_id,intent)).ok_or(GpuRasterError::Invariant("prepared material bind group state is inconsistent"))?;
                let expected=if predicted_coverage.is_some() {self.preview_pass_expected(batch.target,RasterPlane::Color,coordinate,scene::PreviewStage::BeforeBatch(batch_index),scene::PreviewPass::Coverage)?}
                    else {state.version.clone()};
                let (tile,witness)=neighborhood.brush_state(batch.target,coordinate,scene::sources::BrushState::Coverage(stroke_coverage_slabs(&batch.style),retained),predicted_coverage.is_some(),&expected,&receipt)?;
                let tile=tile.take(&mut complete);
                if collecting {history.push(witness);}Ok(tile.view)
            }).transpose()?;
            let coverage = coverage_page.as_ref().map_or(if retained { &self.empty_view } else { &self.empty_scalar_view }, |view|view);
            let mut auxiliary_state=None;
            let auxiliary = if retained {
                current
            } else if pointwise(&batch.style) {
                if lies_over_stroke_start(&batch.style) {
                    if let Some((start,predicted))=self.stroke_start_at(batch,coordinate,intent,reads_preview,declaration.as_ref()) {
                        let (tile,witness)=neighborhood.brush_state(batch.target,coordinate,scene::sources::BrushState::Start(batch.stroke_id),predicted,&start.state.version,&receipt)?;
                        let tile=tile.take(&mut complete);
                        if let Some(declaration)=accepting {
                            declaration.accept_inputs(batch.target,RasterPlane::Color,coordinate,scene::PreviewStage::Seed,scene::PreviewPass::StrokeStart,vec![witness.clone()])?;
                            history.push(witness);
                        }
                        auxiliary_state.insert(tile.view)
                    }else {views[4]}
                }else {&self.empty_view}
            } else {&self.empty_view};
            if let Some(declaration)=accepting {
                let stage=scene::PreviewStage::AfterBatch(batch_index);
                declaration.accept_inputs(batch.target,RasterPlane::Color,coordinate,stage,scene::PreviewPass::Color,history.clone())?;
                if BrushPassPlan::for_style(&batch.style).coverage {
                    declaration.accept_inputs(batch.target,RasterPlane::Color,coordinate,stage,scene::PreviewPass::Coverage,history.clone())?;
                }
            }
            let display = display.map(|slot| self.dry_display_inputs[slot].key(self, views));
            let key=self.material_key(std::array::from_fn(|i|match i {9=>coverage,10=>auxiliary,_=>views[i]}));
            let page_local=!retained && retouch.is_none() && offsets.iter().enumerate().all(|(i,offset)|i==4 || offset.is_none());
            self.brush_inputs=Some(neighborhood);Ok(bindings::MaterialSources {key,display,page_local,complete})
        })();
        result.map_err(prepared_brush_error)
    }

    fn refresh_storage_metrics(&mut self) {
        let paint_pages = self
            .paint_layers
            .iter()
            .map(|layer| layer.pages.len() as u64)
            .sum::<u64>();
        let preview_pages = self.preview_layers.values().map(|layer| layer.pages.len() as u64).sum::<u64>();
        let coverage_pages = self
            .paint_layers
            .iter()
            .map(|layer| layer.coverage_pages.len() as u64)
            .sum::<u64>();
        let material_pages = self
            .paint_layers
            .iter()
            .map(|layer| layer.watercolor_wetness_pages.len() as u64)
            .sum::<u64>();
        self.metrics.paint_pages = paint_pages;
        self.metrics.preview_pages = preview_pages;
        self.metrics.coverage_pages = coverage_pages;
        self.metrics.material_pages = material_pages;
    }

    fn ensure_upload_capacity(&mut self, dabs: usize, styles: usize) -> Result<(), GpuRasterError> {
        let capacity=upload_capacity::plan(&self.device.limits(),self.dab_capacity_bytes,self.style_capacity,self.style_stride,dabs,styles)?;
        if self.style_upload.capacity()<capacity.style_bytes {
            self.style_upload.try_reserve_exact(capacity.style_bytes.saturating_sub(self.style_upload.len()))
                .map_err(|_|GpuRasterError::UploadAllocationFailed)?;
        }
        if dabs>self.dab_upload.capacity() {
            let maximum=usize::try_from(capacity.dab_bytes/mem::size_of::<DabGpu>() as u64)
                .map_err(|_|GpuRasterError::SizeOverflow)?;
            let records=dabs.checked_next_power_of_two().unwrap_or(maximum).min(maximum);
            self.dab_upload.try_reserve_exact(records.saturating_sub(self.dab_upload.len()))
                .map_err(|_|GpuRasterError::UploadAllocationFailed)?;
        }
        if capacity.dab_bytes!=self.dab_capacity_bytes {
            self.dab_buffer=self.device.create_buffer(&wgpu::BufferDescriptor {
                label:Some("layer dab instances"),size:capacity.dab_bytes,
                usage:wgpu::BufferUsages::STORAGE|wgpu::BufferUsages::COPY_DST,
                mapped_at_creation:false,
            });
            self.dab_capacity_bytes=capacity.dab_bytes;
        }
        if capacity.style_records!=self.style_capacity {
            self.style_upload_valid.store(false,std::sync::atomic::Ordering::Release);
            self.style_buffer=create_style_buffer(&self.device,self.style_stride,capacity.style_records);
            self.style_bind_group=create_style_bind_group(&self.device,&self.style_layout,&self.style_buffer);
            self.style_capacity=capacity.style_records;
        }
        Ok(())
    }

    fn reorders_dabs(&self,batch:&DabBatch)->bool {
        batch.dab_count!=0 && !batch.style.is_stamp() && (pointwise(&batch.style)||stable_blender(&batch.style))
    }
    fn prepare_preview_cells(&mut self,old:&changed_cells::Preview<'_>,new:&changed_cells::Preview<'_>) {
        let mut cells=self.changed_cells.take().unwrap();
        cells.prepare_preview(self,old,new);
        self.changed_cells=Some(cells);
    }
    fn prepare_uploads(
        &mut self,
        packet: FramePacket<'_>,
        batch_tiles: &mut [Vec<BrushTile>],
        encoder: &mut crate::submission::CommandEncoder,
    ) -> Result<(), GpuRasterError> {
        if batch_tiles.len()!=packet.dab_batches.len() {return Err(GpuRasterError::InvalidDabRange);}
        let removed_members: Vec<_> = source_access::pending_bakes(packet.scene)
            .flat_map(|(snapshot, scope, _)| snapshot.with_scope(scope).order().iter().copied().filter(|h| packet.scene.occurrence(*h).is_none()).map(move |h| (h, snapshot)))
            .collect();
        let records=packet.dab_batches.len().checked_add(packet.scene.order().len())
            .and_then(|count|count.checked_add(removed_members.len())).ok_or(GpuRasterError::SizeOverflow)?;
        let legacy_dab_end = packet
            .dab_batches
            .iter()
            .filter(|batch| !matches!(batch.kind, DabBatchKind::RasterOperation(_)) && !is_stamp_batch(batch) && batch.dab_count > 0)
            .map(|batch| (batch.first_dab as usize).saturating_add(batch.dab_count as usize))
            .max()
            .unwrap_or(0)
            .min(packet.dabs.len());
        let mut dabs = legacy_dab_end;
        for (batch,tiles) in packet.dab_batches.iter().zip(batch_tiles.iter()) {
            let end=batch.first_dab.checked_add(batch.dab_count).ok_or(GpuRasterError::InvalidDabRange)?;
            if packet.dabs.get(batch.first_dab as usize..end as usize).is_none() {return Err(GpuRasterError::InvalidDabRange);}
            if !self.reorders_dabs(batch) {continue;}
            for tile in tiles {
                if !tile.indices.is_empty() && tile.indices.len()!=tile.dabs.len() {
                    if tile.indices.iter().any(|&index|index as usize>=packet.dabs.len()) {return Err(GpuRasterError::InvalidDabRange);}
                    dabs=dabs.checked_add(tile.indices.len()).ok_or(GpuRasterError::SizeOverflow)?;
                }
            }
        }
        u32::try_from(dabs).map_err(|_|GpuRasterError::SizeOverflow)?;
        self.ensure_upload_capacity(dabs,records)?;
        self.material_records.restart();
        self.dab_upload.clear();
        let pooled_plan = self
            .pooled_contact_plan
            .as_ref()
            .filter(|plan| plan.batch_count == packet.dab_batches.len());
        if legacy_dab_end > 0 {
            self.dab_upload.resize(legacy_dab_end, DabGpu::ZERO);
            for (index, batch) in packet.dab_batches.iter().enumerate() {
                if matches!(batch.kind, DabBatchKind::RasterOperation(_)) || is_stamp_batch(batch) || batch.dab_count == 0 {
                    continue;
                }
                let range = batch.first_dab as usize..(batch.first_dab + batch.dab_count) as usize;
                if let Some(prepared) = pooled_plan.and_then(|plan| plan.prepared_dabs_for(index, batch)) {
                    self.dab_upload[range].copy_from_slice(prepared);
                } else {
                    stamp::contact::prepare_dry_dabs(
                        &batch.style,
                        self.device.working_space(),
                        &packet.dabs[range.clone()],
                        &mut self.dab_upload[range],
                    );
                }
            }
            for (batch, tiles) in packet.dab_batches.iter().zip(batch_tiles) {
                if !self.reorders_dabs(batch) {continue;}
                for tile in tiles {
                    if tile.indices.is_empty() || tile.indices.len() == tile.dabs.len() { continue; }
                    let start = u32::try_from(self.dab_upload.len()).map_err(|_| GpuRasterError::SizeOverflow)?;
                    let copies = batch.style.copies() as u32;
                    let mut laid = None;
                    for &index in &tile.indices {
                        let mut dab=*self.dab_upload.get(index as usize).ok_or(GpuRasterError::InvalidDabRange)?;
                        let contact = Some((index - batch.first_dab) / copies);
                        if copies > 1 && laid != contact { dab.dab.flow = dab.dab.flow.abs(); }
                        laid = contact;
                        self.dab_upload.push(dab);
                    }
                    let end = u32::try_from(self.dab_upload.len()).map_err(|_| GpuRasterError::SizeOverflow)?;
                    tile.dabs = start..end;
                }
            }
            if !self.dab_upload.is_empty() {
                self.uploads.write(
                    encoder,
                    &self.dab_buffer,
                    dab_bytes(&self.dab_upload),
                )?;
            }
        }
        let used = self.style_stride as usize * records;
        let mut style_changed = self.style_upload.len() != used
            || !self.style_upload_valid.load(std::sync::atomic::Ordering::Acquire);
        self.style_upload.resize(used, 0);
        for index in 0..packet.dab_batches.len() {
            let batch = &packet.dab_batches[index];
            if matches!(batch.kind, DabBatchKind::RasterOperation(_)) || is_stamp_batch(batch) {
                continue;
            }
            let block = if is_pooled_contact_batch(batch) { 1 } else { self.dry_material_block(batch) };
            let mut record = StyleGpu::brush(self.target_extent(batch.target), batch, block, &self.device, self.paper_style(&batch.style));
            if !is_pooled_contact_batch(batch) && self.compact_preview_contribution(batch) {
                record.flags[3] = 2.;
            }
            if dry_material::single_pigment_marked(&batch.style) && batch.dab_count>0 {
                let source=&packet.dabs[batch.first_dab as usize..(batch.first_dab+batch.dab_count) as usize];
                record.material_a[3]=f32::from(batch.style.mode==DabMode::Erase
                    || source.iter().all(|d|d.color_rgba_linear[..3]==source[0].color_rgba_linear[..3]));
                record.material_b[..3].copy_from_slice(&source[0].color_rgba_linear[..3]);
            }
            let offset = index * self.style_stride as usize;
            let bytes = style_bytes(&record);
            let destination = &mut self.style_upload[offset..offset + bytes.len()];
            style_changed |= destination != bytes;
            destination.copy_from_slice(bytes);
        }
        self.layer_style_records.clear();
        let occurrences = packet.scene.order().iter().map(|&handle| (handle, packet.scene)).chain(removed_members);
        for (index, (handle, scene)) in occurrences.enumerate() {
            let record_index = packet.dab_batches.len() + index;
            self.layer_style_records.insert(handle, record_index as u32);
            let watercolor = scene.source_target(handle).and_then(|target| self.watercolor_style(target));
            let record = StyleGpu::layer(packet.document_extent, watercolor);
            let offset = record_index * self.style_stride as usize;
            let bytes = style_bytes(&record);
            let destination = &mut self.style_upload[offset..offset + bytes.len()];
            style_changed |= destination != bytes;
            destination.copy_from_slice(bytes);
        }
        if style_changed && !self.style_upload.is_empty() {
            let write = submission::CacheWrite::shared(self.style_upload_valid.clone());
            self.uploads.write(encoder, &self.style_buffer, &self.style_upload)?;
            self.style_upload_valid.store(true, std::sync::atomic::Ordering::Release);
            write.track(encoder);
        }
        Ok(())
    }

    fn watercolor_style(&self, layer_id: SourceTarget) -> Option<WatercolorLayerStyle> {
        self.paint_layers.iter().find(|layer| layer.id == layer_id).and_then(|layer| layer.watercolor)
    }

    pub(crate) fn has_preview_layer(&self, target: SourceTarget) -> bool {
        self.preview_layers.contains_key(&target)
    }
    pub(crate) fn preview_declaration(&self, target: SourceTarget) -> Option<&Arc<scene::PreviewDeclaration>> {
        self.preview_layers.get(&target).and_then(|layer| layer.declaration.as_ref())
    }
    pub(crate) fn sole_preview_declaration(&self) -> Option<&Arc<scene::PreviewDeclaration>> {
        (self.preview_layers.len() == 1).then(|| self.preview_layers.values().next().and_then(|layer| layer.declaration.as_ref())).flatten()
    }
    pub(crate) fn preview_pages_for(&self, target: SourceTarget) -> &[LayerPage] {
        self.preview_layers.get(&target).map_or(&[], |layer| &*layer.pages)
    }
    pub(crate) fn preview_pages_at(&self, target: SourceTarget, coordinate: [u32; 2]) -> impl Iterator<Item = &LayerPage> {
        self.preview_layers.get(&target).into_iter().flat_map(move |layer| layer.pages.all_at(coordinate))
    }
    pub(crate) fn preview_pages_mut(&mut self, target: SourceTarget) -> Option<&mut page_list::PageList<LayerPage>> {
        self.preview_layers.get_mut(&target).map(|layer| &mut layer.pages)
    }

    pub(crate) fn preview_version(&self,target:SourceTarget,plane:RasterPlane,coordinate:[u32;2],stage:scene::PreviewStage)
        ->Result<scene::PreviewVersion,GpuRasterError> {
        let input=self.raster_intent(target,plane,coordinate)?;
        self.preview_declaration(target).ok_or(GpuRasterError::NotReady)?.ticket(target,plane,coordinate,stage,input)
    }
    pub(crate) fn preview_pass_expected(&self,target:SourceTarget,plane:RasterPlane,coordinate:[u32;2],stage:scene::PreviewStage,pass:scene::PreviewPass)
        ->Result<layer_core::raster::ContentVersion,GpuRasterError> {
        self.preview_declaration(target).ok_or(GpuRasterError::NotReady)?.version_for(target,plane,coordinate,stage,pass)
    }

    fn preview_ticket(&self,target:SourceTarget,plane:RasterPlane,coordinate:[u32;2],stage:scene::PreviewStage,pass:scene::PreviewPass,input:&raster::contents::Intent)
        ->Result<scene::PreviewVersion,GpuRasterError> {
        let declaration=self.preview_declaration(target).ok_or(GpuRasterError::NotReady)?;
        if pass==scene::PreviewPass::Color {declaration.ticket(target,plane,coordinate,stage,input.clone())}
        else {declaration.ticket_for_accepted(target,plane,coordinate,stage,pass,input.clone())}
    }
    fn preview_material_version(&self,batch:&DabBatch,batch_index:usize,plane:RasterPlane,coordinate:[u32;2],pass:scene::PreviewPass,input:&raster::contents::Intent)
        ->Result<scene::PreviewVersion,GpuRasterError> {
        self.preview_ticket(batch.target,plane,coordinate,scene::PreviewStage::AfterBatch(batch_index),pass,input)
    }

    fn preview_seed_versions(&self,declaration:&scene::PreviewDeclaration,plane:RasterPlane,coordinate:[u32;2],pass:scene::PreviewPass,from_persistent:bool)
        ->Option<(Vec<layer_core::raster::ContentVersion>,bool)> {
        let target=declaration.target();let batch=declaration.seed_batch(plane,coordinate,pass)?;
        let input=self.raster_intent(target,RasterPlane::Color,coordinate).ok()?;
        let layer=self.paint_layers.iter().find(|layer|layer.id==target)?;
        match pass {
            scene::PreviewPass::Color=>None,
            scene::PreviewPass::Coverage=>match layer.coverage_pages.all_at(coordinate).find(|page|page.fits(&batch.style) && page.owner==Some(batch.stroke_id)) {
                Some(page)=>page.state.as_ref().filter(|state|state.matches(batch.stroke_id,&input)).map(|state|(vec![state.version.clone()],false)),
                None=>Some((Vec::new(),false)),
            },
            scene::PreviewPass::StrokeStart=> {
                if let Some(start)=layer.pages.at(coordinate).and_then(|page|page.stroke_start.as_ref())
                    .filter(|start|start.state.matches(batch.stroke_id,&input)) {Some((vec![start.state.version.clone()],true))}
                else if from_persistent {Some((vec![input.version().clone()],false))}
                else {declaration.version(target,RasterPlane::Color,coordinate,declaration.seed_stage(plane,coordinate,pass)?).ok().map(|version|(vec![version],false))}
            },
        }
    }

    fn preview_material_plans(&self,packet:FramePacket<'_>,plans:&[Vec<BrushTile>],from_persistent:bool)->Result<Vec<Vec<BrushTile>>,GpuRasterError> {
        packet.dab_batches.iter().zip(plans).map(|(batch,tiles)| {
            if preview_batch(batch) && !batch.target.is_coverage() && !uses_stamp_storage_batch(batch) {
                self.accepted_material_tiles(batch,BrushEncodingContext {source:packet.scene,batches:packet.dab_batches,dabs:packet.dabs,tiles,target_extent:self.target_extent(batch.target),
                    target:BrushEncodingTarget::Preview {from_persistent}}).map(|tiles|tiles.into_owned())
            }else {Ok(tiles.clone())}
        }).collect()
    }

    fn prepare_preview_declaration(&mut self,packet:FramePacket<'_>,quality:scene::PreviewQuality,plans:&[Vec<BrushTile>],from_persistent:bool,
        stamps:Option<(Arc<scene::PreviewStamps>,bool)>,consumer:&submission::Submission)->Result<bool,GpuRasterError> {
        let comparable=stamps.as_ref().is_none_or(|(_,same_commands)|*same_commands);
        let stamps=stamps.map(|(stamps,_)|stamps);
        let mut inputs=IdMap::default();
        for batch in packet.dab_batches.iter().filter(|batch|batch.kind==DabBatchKind::Preview && batch.style.execution.retouches()) {
            if let Some(input)=self.retouch_preview_input(batch.target,batch.stroke_id)? {inputs.insert(batch.target,input);}
        }
        for batch in packet.dab_batches.iter().filter(|batch|batch.kind==DabBatchKind::Preview && batch.style.execution==BrushExecution::Liquify) {
            if let Some(input)=self.liquify.as_ref().and_then(|liquify|liquify.captured_input(batch.target,batch.stroke_id,consumer)) {inputs.insert(batch.target,input);}
        }
        let declarations=scene::PreviewDeclaration::capture_with_plans_all(self,packet,quality,inputs,self.fill_preview.clone(),plans,stamps)?;
        let held_count=self.preview_layers.values().filter(|layer|layer.declaration.is_some()).count();
        if comparable && !declarations.is_empty() && held_count==declarations.len() {
            let mut all_match=true;
            for (&target,candidate) in &declarations {
                let Some(held)=self.preview_declaration(target) else {all_match=false;break;};
                if !held.matches_metadata(candidate)?
                    || !held.matches_history(|plane,coordinate,pass|self.preview_seed_versions(held,plane,coordinate,pass,from_persistent)
                        .map(|(versions,_)|scene::PreviewDeclaration::captured_version(pass,&versions)))
                    || !held.complete() {
                    all_match=false;break;
                }
            }
            if all_match {return Ok(true);}
        }
        for (&id,layer) in &mut self.preview_layers {
            if !declarations.contains_key(&id) {layer.declaration=None;}
        }
        for (target,declaration) in declarations {
            let seeds=declaration.required_seed_inputs().into_iter().filter(|(_,coordinate,pass)|*pass==scene::PreviewPass::StrokeStart || !declaration.accepted(*coordinate)).filter_map(|(plane,coordinate,pass)|
                self.preview_seed_versions(&declaration,plane,coordinate,pass,from_persistent).map(|(versions,committed)|scene::PreviewSeed {plane,coordinate,pass,versions,committed})).collect();
            let declaration=Arc::new(declaration.with_seed_inputs(seeds)?);
            self.preview_layers.entry(target).or_default().declaration=Some(declaration);
        }
        Ok(false)
    }

    fn withdraw_incomplete_preview(&mut self,receipt:&submission::Submission) {
        let incomplete=|derived:&Option<scene::PreviewVersion>|derived.as_ref().filter(|ticket|!ticket.complete()).map(|ticket|ticket.version().clone());
        for layer in self.preview_layers.values_mut() {
            if layer.declaration.as_ref().is_none_or(|declaration|declaration.complete()) {continue;}
            for (version,surface) in layer.pages.iter_mut().map(|page|(incomplete(&page.derived),page.active_mut())) {
                if let Some(write)=version.and_then(|version|surface.revise(&version,receipt)) {write.publish(layer_core::raster::ContentName::fresh());}
            }
        }
    }

    pub(crate) fn preview_expected(&self,target:SourceTarget,plane:RasterPlane,coordinate:[u32;2],stage:scene::PreviewStage)
        ->Result<layer_core::raster::ContentVersion,GpuRasterError> {
        self.preview_declaration(target).ok_or(GpuRasterError::NotReady)?.version(target,plane,coordinate,stage)
    }

    fn encode_clear(
        &self,
        encoder: &mut crate::submission::CommandEncoder,
        view: &wgpu::TextureView,
        label: &'static str,
    ) {
        self.encode_clear_value(encoder, view, label, 0.);
    }
    fn encode_clear_value(
        &self,
        encoder: &mut crate::submission::CommandEncoder,
        view: &wgpu::TextureView,
        label: &'static str,
        value: f32,
    ) {
        let _pass = encoder.color_pass(
            label,
            view,
            wgpu::LoadOp::Clear(wgpu::Color { r: value as f64, g: value as f64, b: value as f64, a: value as f64 }),
        );
    }

    fn prepare_target_selection(
        &mut self,
        encoder: &mut crate::submission::CommandEncoder,
        style: &layer_render::DabStyle,
        extent: [u32; 2],
    ) -> Result<(), GpuRasterError> {
        if let Some(geometry) = &style.selection {
            self.selection_clip
                .prepare(&self.device, encoder, extent, geometry)?;
            if self.selection_clip.binding.is_none() {
                self.selection_clip.binding = Some(create_target_bind_group(
                    &self.device,
                    &self.target_layout,
                    &self.target_buffer,
                    self.selection_clip.buffer.as_ref().unwrap(),
                ));
            }
        }
        Ok(())
    }

    fn paint_target_binding(&self, style: &layer_render::DabStyle) -> &wgpu::BindGroup {
        if style.selection.is_some() {
            self.selection_clip
                .binding
                .as_ref()
                .expect("selection prepared before painting")
        } else {
            &self.target_bind_group
        }
    }

    fn encode_brush_batch(
        &mut self,
        encoder: &mut crate::submission::CommandEncoder,
        batch_index: usize,
        batch: &DabBatch,
        context: BrushEncodingContext<'_>,
    ) -> Result<(), GpuRasterError> {
        if !Self::brush_work_planned(batch, context.tiles, context.target_extent) {
            return Ok(());
        }
        self.prepare_target_selection(encoder, &batch.style, self.target_extent(batch.target))?;
        if batch.style.execution == BrushExecution::Liquify {
            let mut liquify = self.liquify.take().unwrap_or_else(|| Box::new(liquify::Liquify::new(self)));
            let result = liquify.encode(self, encoder, batch_index, batch, context);
            self.liquify = Some(liquify);
            return result;
        }

        self.material_reads=(!pointwise(&batch.style)).then(IdMap::default);
        let encoded=self.encode_material_batch(encoder, batch_index, batch, context);
        self.retouch_drawn();
        self.material_reads=None;
        encoded?;
        Ok(())
    }

}

impl WgpuRasterizer {
    pub fn brush_sources(&self) -> std::collections::HashMap<AssetId, layer_render::BrushSource> {
        self.masks
            .iter()
            .filter(|mask| publishes_brush_outline(&mask.id))
            .map(|mask| (mask.id.clone(), mask.brush_source()))
            .collect()
    }

    pub fn take_brush_sources_baseline(&mut self) -> std::collections::HashMap<AssetId, layer_render::BrushSource> {
        self.brush_source_changes.clear();
        self.brush_sources()
    }

    pub fn take_brush_source_deltas(&mut self) -> Vec<layer_render::BrushSourceDelta> {
        if self.brush_source_changes.is_empty() {
            return Vec::new();
        }
        let changes = std::mem::take(&mut self.brush_source_changes);
        changes
            .into_iter()
            .filter_map(|(id, present)| {
                if present {
                    self.masks
                        .iter()
                        .find(|mask| mask.id == id)
                        .map(|mask| layer_render::BrushSourceDelta::Upsert(id, mask.brush_source()))
                } else {
                    Some(layer_render::BrushSourceDelta::Remove(id))
                }
            })
            .collect()
    }
}

impl WgpuRasterizer {
    pub(crate) fn presented_selection(&self) -> Option<(layer_core::Affine, bool, &wgpu::Buffer)> {
        if let Some(active) = self.selection_painter.as_ref().and_then(|p| p.active.as_ref()) {
            return Some((layer_core::Affine::IDENTITY, !active.before_resolved && active.before_selection.inverted, &active.before_buffer));
        }
        self.display_selection.as_ref().map(|(s, b)| {
            let affine = if matches!(s.shape, layer_core::SelectionShape::Pixels(_)) { s.affine } else { layer_core::Affine::IDENTITY };
            (affine, s.inverted, b)
        })
    }
    fn replace_display_selection(
        &mut self,
        selection: Option<&layer_core::Selection>,
    ) -> Result<(), GpuRasterError> {
        self.pending_display_selection = None;
        self.collected_display_previous = None;
        if let Some(selection) = selection
            && let layer_core::SelectionShape::Pixels(pixels) = &selection.shape
        {
            if selection.affine.inverse().is_none() {
                return Err(GpuRasterError::InvalidTransform(
                    "Invalid selection transform",
                ));
            }
            if let Some((old, _)) = self.display_selection.as_mut().filter(|(old, _)| old.shape_version().identity() == selection.shape_version().identity()) {
                old.clone_from(selection);
            } else {
                if pixels.gpu_buffer_bytes()
                    > self.device.limits().max_storage_buffer_binding_size
                {
                    return Err(GpuRasterError::SizeOverflow);
                }
                let buffer = self.selection_clip.pixel_buffer(&self.device, pixels);
                self.display_selection = Some((selection.clone(), buffer));
            }
        } else if let Some(selection) = selection.filter(|_| self.selection_overlay.is_some_and(|o|o.active)) {
            if self.display_selection.as_ref().is_none_or(|(old,_)| old.content_version().identity() != selection.content_version().identity()) {
                self.compilation.check()?;
                if !self.compilation.require(self.selection_clip.pipelines().into_iter().take(2), startup::BRUSH) {
                    let needs=compile::Needs {compute:self.selection_clip.pipelines().into_iter().take(2).cloned().collect(),..Default::default()};
                    self.pending_display_selection = Some((selection.clone(),frame_demand::UnitWait::Input(frame_demand::Producer::Compile(Arc::new(needs)),frame_demand::Allowance::Fresh)));
                    return Ok(());
                }
                let mut encoder = crate::submission::CommandEncoder::new(&self.device,
                    &wgpu::CommandEncoderDescriptor { label: Some("selection overlay") });
                self.selection_clip.prepare(&self.device, &mut encoder, self.document_extent, &Arc::new(selection.clone()))?;
                let input = self.selection_clip.buffer.as_ref().unwrap();
                let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("retained selection overlay"), size: input.size(),
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
                });
                encoder.copy_buffer_to_buffer(input,0,&buffer,0,input.size());
                encoder.submit(&self.queue);
                self.display_selection = Some((selection.clone(),buffer));
            }
        } else {
            self.display_selection = None;
        }
        Ok(())
    }
}
/// Document pixels whose display a change of selection affects: wherever
/// either selection has coverage, or the whole document when only one of them
/// is inverted. Resampled coverage reaches one cell beyond its pixels.
fn outline_damage(a: Option<&layer_core::Selection>, b: Option<&layer_core::Selection>, extent: [u32; 2]) -> PixelRect {
    if a.is_some_and(|s| s.inverted) != b.is_some_and(|s| s.inverted) {
        return PixelRect::full(extent);
    }
    a.into_iter().chain(b).fold(PixelRect::EMPTY, |damage, selection| {
        let mut bounds = selection.bounds();
        if bounds.is_empty() {
            return damage;
        }
        let cell = selection.affine.0[..4].iter().fold(0f32, |m, v| m.max(v.abs())).ceil() + 1.;
        bounds.min.x -= cell;
        bounds.min.y -= cell;
        bounds.max.x += cell;
        bounds.max.y += cell;
        damage.union(pixel_rect(bounds, extent))
    })
}
impl WgpuRasterizer {
    fn held_result_ready(&self)->bool {
        let receipt=self.source_receipt.as_ref().and_then(std::sync::Weak::upgrade);
        let installing=self.installation.eligible(self).is_some();
        self.source_results.iter().any(|(context,result,_)|*context==self.device.working_space() && self.decode_result_eligible(receipt.as_deref(),result)
            && (installing || receipt.is_some() || Self::installs_without_room(result)))
    }
    fn installs_without_room(result:&object_image_mips::PreparedImageWork)->bool {
        !matches!(result,object_image_mips::PreparedImageWork::Image(_)) && !matches!(result,object_image_mips::PreparedImageWork::Raster(tile) if !tile.scalar)
    }
    fn decode_result_admitted(&self,result:&object_image_mips::PreparedImageWork)->bool {
        !self.source_tiles.borrow().uploads_full(result.class())
    }
    fn decode_result_eligible(&self,receipt:Option<&scene::sources::PendingTile>,result:&object_image_mips::PreparedImageWork)->bool {
        self.decode_result_admitted(result) && receipt.is_none_or(|receipt|Self::receipt_matches(receipt,result))
    }
    fn receipt_matches(receipt:&scene::sources::PendingTile,prepared:&object_image_mips::PreparedImageWork)->bool {
        match prepared {
            object_image_mips::PreparedImageWork::Image(tile)=>receipt.matches_image(&tile.source,tile.coordinate),
            object_image_mips::PreparedImageWork::Raster(tile)=>receipt.matches_raster(&tile.blob,tile.space,tile.destination),
            object_image_mips::PreparedImageWork::Coordinates {..}|object_image_mips::PreparedImageWork::Paper {..}=>false,
        }
    }
    pub(crate) fn decode_queue_has_room(&self) -> bool {
        self.moving_decode.as_ref().is_none_or(|(_,queue)|queue.has_room())
    }
    pub(crate) fn decoding(&self,key:&object_image_mips::DecodeKey)->bool {
        self.moving_decode.as_ref().is_some_and(|(_,queue)|queue.decodes(key)) || self.source_results.iter().any(|(_,result,_)|result.decodes(key))
    }
    pub(crate) fn decode_outstanding(&self) -> bool {
        self.held_result_ready() || self.moving_decode.as_ref().is_some_and(|(_,queue)|queue.pending())
    }
    pub(crate) fn image_decode_waiting(&self) -> bool {
        if self.held_result_ready() {return false;}
        if self.bake_preflight.as_ref().is_some_and(|state|state.waiting()) {return true;}
        let parked=!self.source_results.is_empty() && self.installation.eligible(self).is_none();
        self.moving_decode.as_ref().is_none_or(|(_,queue)|!queue.ready()) && (parked || self.moving_decode.as_ref().is_some_and(|(_,queue)|queue.pending()))
    }
    pub(crate) fn source_decode_wait(
        &self,
        keys: Option<&[object_image_mips::DecodeKey]>,
        wake: Option<&residency::Wake>,
    ) -> Option<frame_demand::Turn> {
        use frame_demand::{Input, Turn};
        let space = self.device.working_space();
        let queue_ready = self.decode_queue_ready();
        let queue_matched = keys.is_some_and(|keys| {
            self.moving_decode.as_ref().is_some_and(|(_, q)| keys.iter().any(|k| q.decodes(k)))
        });
        let queue_pending = keys.is_none()
            && (self.moving_decode.as_ref().is_some_and(|(_, q)| q.pending())
                || self.bake_preflight.as_ref().is_some_and(|s| s.waiting()));
        let mut results = self
            .source_results
            .iter()
            .filter(|(context, result, _)| {
                keys.is_none_or(|keys| *context == space && keys.iter().any(|k| result.decodes(k)))
            })
            .peekable();
        let has_results = results.peek().is_some();
        let has_ready = if keys.is_some() { queue_matched && queue_ready } else { queue_ready };
        let wait = if queue_matched && !queue_ready {
            Some(Turn::Sleep(Input::Decode))
        } else if (has_ready || has_results)
            && self.source_tiles.borrow().uploads_full(residency::Class::Visible)
        {
            Some(Turn::Sleep(Input::Gpu))
        } else if queue_matched {
            Some(Turn::Sleep(Input::Decode))
        } else if has_ready || (keys.is_none() && self.held_result_ready()) {
            None
        } else {
            let result_wait = has_results
                .then(|| match self.installation.observe_with(self, wake) {
                    wait @ (Turn::Sleep(_) | Turn::Dormant) => Some(wait),
                    Turn::Enter(_) | Turn::Deliver => results
                        .any(|(_, result, _)| !self.decode_result_admitted(result))
                        .then_some(Turn::Sleep(Input::Gpu)),
                })
                .flatten();
            result_wait.or_else(|| queue_pending.then_some(Turn::Sleep(Input::Decode)))
        };
        if matches!(wait, Some(Turn::Sleep(Input::Gpu)))
            && let Some(wake) = wake
        {
            self.device.on_next_completion(wake);
        }
        wait
    }
    pub(crate) fn drain_image_decode(&mut self, encoder: &mut submission::CommandEncoder) -> Result<Option<object_image_mips::PreparedMipTile>, GpuRasterError> {
        let full=self.source_tiles.borrow().upload_blocked(residency::Class::Visible,scene::sources::NORMALIZED_PAGE_BYTES);
        if let Some(blocked)=full {self.wake_on_room(&blocked);return Ok(None);}
        let receipt=self.source_receipt.as_ref().and_then(std::sync::Weak::upgrade);
        let space=self.device.working_space();
        self.source_results.retain(|(context,..)|*context==space);
        if self.source_results.is_empty() {self.installation=frame_demand::UnitWait::default();}
        let allowance=self.installation.eligible(self);
        let held=self.source_results.iter().position(|(_,result,_)|self.decode_result_eligible(receipt.as_deref(),result) && (allowance.is_some() || receipt.is_some() || Self::installs_without_room(result)));
        let Some((prepared,charge))=held.and_then(|index|self.source_results.remove(index)).map(|(_,result,charge)|(result,charge))
            .or_else(||self.moving_decode.as_mut().and_then(|(_,queue)|queue.poll())) else {return Ok(None);};
        let prepared=match prepared {
            object_image_mips::PreparedImageWork::Raster(prepared) if prepared.scalar=>{
                self.decode_consumed();
                self.hold_restore_scalar(prepared);return Ok(None);
            },
            prepared=>prepared,
        };
        if self.liquify_sources.as_mut().is_some_and(|sources|sources.capture(space,&prepared)) && prepared.class()==residency::Class::Prefetch
            && !receipt.as_deref().is_some_and(|receipt|Self::receipt_matches(receipt,&prepared))
            && !matches!(&prepared,object_image_mips::PreparedImageWork::Image(tile) if self.moving_images.wants(&tile.source,tile.coordinate)) {
            self.decode_consumed();return Ok(None);
        }
        if !self.decode_result_eligible(receipt.as_deref(),&prepared) {
            self.source_results.push_back((space,prepared,charge));return Ok(None);
        }
        let result = (|| match &prepared {
            object_image_mips::PreparedImageWork::Paper {blob,coordinate,pixels} => {
                self.papers.accept_image(&self.device,&self.queue,blob,*coordinate,pixels)?;
                Ok(None)
            },
            object_image_mips::PreparedImageWork::Coordinates {destination,pixels} => {
                if let Some(destination) = destination.upgrade() { destination.lock().unwrap().write(pixels.clone()); }
                Ok(None)
            },
            object_image_mips::PreparedImageWork::Raster(prepared) => {
                let pixels = match &prepared.pixels {
                    Ok(pixels) => pixels,
                    Err(error) => {
                        let weak=Arc::downgrade(&prepared.blob);
                        self.failed_raster_tiles.retain(|(blob,space,destination,_)|blob.strong_count()>0
                            && !(blob.ptr_eq(&weak) && *space==prepared.space && *destination==prepared.destination));
                        self.failed_raster_tiles.push((weak,prepared.space,prepared.destination,error.clone()));
                        return Ok(None);
                    },
                };
                if !self.source_receipt.as_ref().and_then(std::sync::Weak::upgrade).is_some_and(|receipt|receipt.accept_raster(&prepared.blob,prepared.space,prepared.destination,pixels)) {
                    scene::Scene::decode_prepared_raster(self,encoder,&prepared.blob,prepared.space,prepared.destination,pixels.clone(),prepared.class)?;
                }
                Ok(None)
            },
            object_image_mips::PreparedImageWork::Image(prepared) => {
                if !object_image_mips::retain_image_decode(prepared,self.device.working_space(),&mut self.failed_image_tiles) {return Ok(None);}
                let pixels=prepared.pixels.as_ref().map_err(|error|GpuRasterError::Color(error.clone()))?;
                if self.source_receipt.as_ref().and_then(std::sync::Weak::upgrade).is_some_and(|receipt|receipt.accept_image(&prepared.source,prepared.coordinate,pixels)) {
                    return Ok(None);
                }
                let tile=scene::Scene::decode_prepared_for(self,encoder,&prepared.source,prepared.coordinate,pixels.clone(),prepared.use_,prepared.class)?;
                self.build_moving_tile(encoder,&prepared.source,prepared.coordinate,&tile.texture,Some(pixels))?;
                Ok(Some(prepared.clone()))
            },
        })();
        if matches!(&result,Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_)|GpuRasterError::SourceWorkingSetExceeded)) {
            if let Err(GpuRasterError::Waiting(waiting))=&result {
                self.installation=frame_demand::UnitWait::parked(waiting.need().clone(),held.and(allowance).unwrap_or(frame_demand::Allowance::Fresh));
            }
            self.source_results.push_front((space,prepared,charge));
            return Ok(None);
        }
        if receipt.is_none() && !Self::installs_without_room(&prepared) {
            self.installation=frame_demand::UnitWait::default();
        }
        self.decode_consumed();
        result
    }
    fn build_moving_tile(&mut self,encoder:&mut submission::CommandEncoder,source:&Arc<layer_core::color::source::SourceImage>,coordinate:[u32;2],
        texture:&source_access::TileTexture,pixels:Option<&scene::sources::PreparedSourcePixels>)->Result<(),GpuRasterError> {
        if !self.moving_images.wants(source,coordinate) {return Ok(());}
        let mut images=std::mem::take(&mut self.moving_images);
        let result=images.write_tile(self,encoder,source,coordinate,texture,pixels);
        self.moving_images=images;
        result.map(drop)
    }
    fn decode_consumed(&mut self) {
        self.preparation_progress=self.preparation_progress.saturating_add(1);
    }
    pub(crate) fn drain_image_decodes(&mut self, encoder: &mut submission::CommandEncoder) -> Result<(), GpuRasterError> {
        loop {
            let previous=self.preparation_progress;
            self.drain_image_decode(encoder)?;
            if self.preparation_progress==previous || !(self.held_result_ready() || self.moving_decode.as_ref().is_some_and(|(_,queue)|queue.ready())) {break;}
        }
        Ok(())
    }
    fn decode_queue_ready(&self) -> bool {
        self.moving_decode.as_ref().is_some_and(|(_, queue)| queue.ready())
    }
    pub fn has_ready_decodes(&self) -> bool {
        self.held_result_ready() || self.decode_queue_ready()
    }
    pub fn drain_ready_decodes(&mut self) -> Result<bool, GpuRasterError> {
        let queue_ready = self.decode_queue_ready();
        if self.source_results.is_empty() && !queue_ready { return Ok(false); }
        let mut progressed = false;
        if !self.source_tiles.borrow().uploads_full(residency::Class::Visible)
            && (queue_ready || self.held_result_ready())
        {
            let before = self.preparation_progress;
            let mut encoder = submission::CommandEncoder::new(
                &self.device,
                &wgpu::CommandEncoderDescriptor { label: Some("worker decode drain") },
            );
            self.drain_image_decodes(&mut encoder)?;
            progressed = self.preparation_progress != before || encoder.has_work();
            if encoder.has_work() {
                self.uploads.finish(&encoder);
                encoder.submit(&self.queue);
            }
        }
        let upload_wait = (self.decode_queue_ready() && self.source_tiles.borrow().uploads_full(residency::Class::Visible))
            || self.source_results.iter().any(|(_, result, _)| !self.decode_result_admitted(result));
        if upload_wait && let Some(wake) = &self.preparation_wake {
            self.device.on_next_completion(wake);
        }
        Ok(progressed)
    }
    pub(crate) fn register_image_decode_waker(&self,wake:&std::task::Waker) {
        if let Some((_,queue))=&self.moving_decode {queue.register_waker(wake);}
        if let Some(bake)=&self.bake_preflight {bake.register_decode_waker(wake);}
        if let Some(slot)=&self.snapshot_decode_wake {let previous=slot.lock().unwrap().replace(wake.clone());drop(previous);}
    }
    pub(crate) fn clear_image_decode_waker(&self) {
        if let Some((_,queue))=&self.moving_decode {queue.clear_waker();}
        if let Some(bake)=&self.bake_preflight {bake.clear_decode_waker();}
        if let Some(slot)=&self.snapshot_decode_wake {let waiter=slot.lock().unwrap().take();drop(waiter);}
    }
    pub(crate) async fn await_image_decode(&self) -> Result<(), GpuRasterError> {
        struct Subscription<'a>(&'a WgpuRasterizer);
        impl Drop for Subscription<'_> {fn drop(&mut self) {self.0.clear_image_decode_waker();}}
        let _subscription=Subscription(self);
        if let frame_demand::UnitWait::Input(frame_demand::Producer::Compile(needs),_)=&self.installation {needs.prepare(&self.compilation).await.map_err(GpuRasterError::Color)?;}
        std::future::poll_fn(|cx| {
            self.register_image_decode_waker(cx.waker());
            let waker=cx.waker().clone();
            let wake:residency::Wake=Arc::new(move||waker.wake_by_ref());
            self.device.on_next_completion(&wake);
            let _=self.installation.observe_with(self,Some(&wake));
            if let Some(loss)=self.device.loss().error() {return std::task::Poll::Ready(Err(loss.clone()));}
            if self.snapshot_cancelled.as_ref().is_some_and(|cancelled| cancelled.load(std::sync::atomic::Ordering::Relaxed)) {
                return std::task::Poll::Ready(Err(GpuRasterError::Color("Snapshot capture cancelled".into())));
            }
            if !self.image_decode_waiting() { return std::task::Poll::Ready(Ok(())); }
            std::task::Poll::Pending
        }).await
    }
    fn image_decode_queue(&mut self,space:layer_core::color::RgbSpace)->Result<&mut object_image_mips::MipDecodeQueue,GpuRasterError> {
        if self.moving_decode.is_none() {
            let queue=object_image_mips::MipDecodeQueue::new(&self.device,&self.scene_tiers.decodes)?;
            if let Some(wake)=&self.preparation_wake {queue.set_wake(wake.clone());}
            self.moving_decode=Some((space,queue));
        }
        Ok(&mut self.moving_decode.as_mut().unwrap().1)
    }
    pub fn set_runtime_clock(&mut self, runtime: Arc<dyn Fn() -> u64 + Send + Sync>) { self.runtime = runtime; }
    #[cfg(any(test, feature = "test-support"))]
    pub fn hold_compiles(&self) -> impl Sized + use<> { self.compilation.batch() }
    #[cfg(any(test, feature = "test-support"))]
    pub fn lane_generation(&self) -> u64 { self.memory.lane_generation() }
    pub fn set_gpu_clock(&mut self, clock: Arc<dyn Fn() -> u64 + Send + Sync>) { self.wash_budget.set_clock(clock); }
    pub(crate) fn now_ns(&self) -> u64 { (self.runtime)() }
    pub fn set_yield_cutoff(&mut self, cutoff: Arc<std::sync::atomic::AtomicU64>) { self.yield_cutoff = Some(cutoff); }
    pub fn set_yield_draw(&mut self, draw: u64) { self.yield_draw = draw; }
    pub fn set_tab_switch_fading(&mut self, fading: bool) { self.tab_switch_fading = fading; }
    pub fn set_preparation_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.compilation.set_wake(wake.clone());
        if let Some(startup) = &self.startup {startup.masks.set_wake(&wake);}
        #[cfg(not(target_arch = "wasm32"))]
        self.device.retirement_handle().on_retired(wake.clone());
        if let Some(job)=&self.analysis_job {job.set_wake(wake.clone());}
        if let Some(job)=&self.snapshot_job {job.set_wake(wake.clone());}
        for task in &self.bake_analyses {task.set_wake(wake.clone());}
        self.memory.set_wake(Some(&wake), &self.scene_tiers.display, &self.raster_tiers.raster);
        #[cfg(not(target_arch = "wasm32"))]
        self.watch_ledger();
        if let Some((_,queue))=&self.moving_decode {queue.set_wake(wake.clone());}
        self.set_raster_preparation_wake(wake.clone());
        self.preparation_wake=Some(wake);
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn watch_ledger(&self) {
        let edge=self.device.retirement_handle();
        self.memory.watch(self.factory.memory_budget(),Arc::new(move||edge.signal_release()));
    }
    pub fn preparation_progress(&self) -> u64 { self.preparation_progress }
    fn wet_reports(&self) -> bool { self.wash_work.is_none() }
    pub fn is_device_lost(&self) -> bool {
        self.device_lost || self.device.loss().error().is_some()
    }
    fn settle_device_loss(&mut self) {
        let Some(loss) = self.device.loss().error().filter(|_| !self.device_lost).cloned() else { return; };
        self.device_lost = true;
        if self.wash_work.take().is_some() { self.abandon_wet(); }
        if let Some(sources) = &mut self.liquify_sources { sources.release(); }
        self.end_lane_with(loss.clone());
        if let Some(regions) = &mut self.regions { regions.end_waiting_with(&loss); }
        if let Some(pending) = self.settling.take() { pending.stop(&loss.to_string()); }
        self.stamp.fail_pending_publications(&loss.to_string());
        self.stamp.cancel_all();
        self.stamp.force_reclaim_all();
        self.stamp_reservation = None;
        self.network_work_device_lost();
        self.device.post_completion();
    }
    fn gpu_results_pending(&self) -> bool { self.frame_results_pending() || self.thumbnails_pending() }
    fn settling_finish_kind(&self) -> Option<frame_pace::FinishKind> {
        if self.retouch.as_ref().is_some_and(|s| s.heal_pending()) { Some(frame_pace::FinishKind::Heal) }
        else if self.stamp.merge_pending() { (self.stamp.merging_remaining_pages() > 0).then_some(frame_pace::FinishKind::StampMerge) }
        else if self.native_edit.is_some() && self.settling.as_ref().is_some_and(|p| {
            p.capture.as_ref().is_some_and(|c| !c.complete())
                || p.capture.is_none() && (p.native_admission.is_some() || p.frame.stamp_publication.is_none())
        }) { Some(frame_pace::FinishKind::NativeCapture) }
        else { None }
    }
    fn settling_ready(&self) -> bool {
        let needs_worker = !self.stamp.merge_pending()
            && self.settling.as_ref().is_some_and(|p| {
                p.capture.is_some()
                    || p.frame.stamp_publication.as_ref().is_none_or(|(_, r)| r.try_data().is_none())
            });
        !self.stamp_display_owns_turn()
            && self.settling_finish_kind().is_none_or(|kind| self.frame_pace.finish_ready(kind))
            && (!needs_worker || self.raster_ready())
            && self.settling.as_ref().and_then(|pending| pending.capture.as_ref()).is_none_or(|job| self.native_window_ready(job))
            && self.stamp_merge_ready()
    }
    fn frame_results_pending(&self) -> bool {
        self.wash_work.is_some() || self.settling.is_some() || self.frame_pace.finish_in_flight()
            || !self.background_ready.load(std::sync::atomic::Ordering::Acquire)
            || self.color_sample_pending() || self.selection_paint_pending() || self.region_pending()
            || self.network_work_in_flight()
            || self.filter_previews_pending() || self.effect_validation_pending() || self.brush_stamp_pending() || self.fill_preview_in_flight()
            || self.scene.as_deref().is_some_and(scene::Scene::objects_in_flight)
    }
    pub fn raster_preparation_ready(&self, previous: u64) -> bool {
        self.preparation_progress()>previous && self.restore_preparation().is_some() && (self.restore_pages_ready()
            || !self.source_tiles.borrow().uploads_full(residency::Class::Authored)
                && (self.held_result_ready() || self.moving_decode.as_ref().is_some_and(|(_,queue)|queue.ready())))
    }
    pub(crate) fn request_image_decode(&mut self, id: layer_core::authored::PortableId, source: Arc<layer_core::color::source::SourceImage>, coordinate: [u32; 2], class: residency::Class) -> Result<bool, GpuRasterError> {
        self.request_image_decode_for(id,source,coordinate,scene::sources::SourceUse::Native,class)
    }
    pub(crate) fn request_exact_image_decode(&mut self,id:layer_core::authored::PortableId,source:Arc<layer_core::color::source::SourceImage>,coordinate:[u32;2],class:residency::Class)->Result<bool,GpuRasterError> {
        self.request_image_decode_for(id,source,coordinate,scene::sources::SourceUse::Exact,class)
    }
    fn request_image_decode_for(&mut self,id:layer_core::authored::PortableId,source:Arc<layer_core::color::source::SourceImage>,coordinate:[u32;2],use_:scene::sources::SourceUse,class:residency::Class)->Result<bool,GpuRasterError> {
        #[cfg(target_arch="wasm32")]
        if self.browser_image_decoder.is_none() { return Err(GpuRasterError::Color("Image preparation worker unavailable".into())); }
        let space = self.device.working_space();
        if let Some(error)=object_image_mips::image_decode_failure(&self.failed_image_tiles,id,&source,coordinate,space) {
            return Err(GpuRasterError::Color(error.to_owned()));
        }
        if self.moving_decode.as_ref().is_some_and(|(context,_)| *context != space) {
            self.moving_decode = None;self.source_results.clear();
        }
        for (context,result,_) in &mut self.source_results {
            if *context==space && let object_image_mips::PreparedImageWork::Image(tile)=result
                && Arc::ptr_eq(&tile.source,&source) && tile.coordinate==coordinate {
                if use_==scene::sources::SourceUse::Exact {tile.use_=use_;}
                tile.class=tile.class.min(class);
                return Ok(true);
            }
        }
        let receipt=use_==scene::sources::SourceUse::Exact || self.source_receipt.as_ref().and_then(std::sync::Weak::upgrade).is_some_and(|receipt|receipt.matches_image(&source,coordinate));
        let requested = self.image_decode_queue(space)?.request_for(id,source,coordinate,use_,class,receipt);
        #[cfg(target_arch = "wasm32")]
        self.dispatch_browser_image_decode()?;
        Ok(requested)
    }
    pub(crate) fn request_raster_decode_to(&mut self, blob: Arc<layer_core::raster::TileBlob>, source: layer_core::color::RgbSpace,destination:layer_core::color::RgbSpace,class:residency::Class) -> Result<bool, GpuRasterError> {
        self.request_raster_preparation(blob,source,destination,false,class)
    }
    pub(crate) fn request_scalar_decode(&mut self, blob: Arc<layer_core::raster::TileBlob>, space: layer_core::color::RgbSpace) -> Result<bool, GpuRasterError> {
        self.request_raster_preparation(blob,space,space,true,residency::Class::Authored)
    }
    pub(crate) fn failed_raster_tile(&self, blob: &Arc<layer_core::raster::TileBlob>, source: layer_core::color::RgbSpace, destination: layer_core::color::RgbSpace) -> Option<String> {
        let weak = Arc::downgrade(blob);
        self.failed_raster_tiles.iter().find(|(stored, from, to, _)| stored.ptr_eq(&weak) && *from == source && *to == destination).map(|(_, _, _, error)| error.clone())
    }
    fn request_raster_preparation(&mut self, blob: Arc<layer_core::raster::TileBlob>, source: layer_core::color::RgbSpace,destination:layer_core::color::RgbSpace,scalar:bool,class:residency::Class) -> Result<bool, GpuRasterError> {
        scene::sources::validate_raster(&blob, source)?;
        #[cfg(target_arch="wasm32")]
        if self.browser_raster_decoder.is_none() && !self.snapshot_worker { return Ok(false); }
        let space = self.device.working_space();
        if self.moving_decode.as_ref().is_some_and(|(context,_)|*context!=space) {
            self.moving_decode=None;self.source_results.clear();
        }
        if let Some((_,held,_))=self.source_results.iter_mut().find(|(context,result,_)|*context==space && matches!(result,object_image_mips::PreparedImageWork::Raster(tile) if Arc::ptr_eq(&tile.blob,&blob) && tile.space==source && tile.destination==destination && tile.scalar==scalar)) {
            held.raise(class);return Ok(true);
        }
        let receipt=!scalar && self.source_receipt.as_ref().and_then(std::sync::Weak::upgrade).is_some_and(|receipt|receipt.matches_raster(&blob,source,destination));
        if self.failed_raster_tile(&blob, source, destination).is_some() {
            return Ok(false);
        }
        let requested = self.image_decode_queue(space)?.request_raster(blob, source, destination, scalar, class, receipt);
        #[cfg(target_arch="wasm32")]
        self.dispatch_browser_image_decode()?;
        Ok(requested)
    }
    fn request_paper_decode(&mut self,blob:Arc<layer_core::raster::TileBlob>,coordinate:[u32;2])->Result<bool,GpuRasterError> {
        #[cfg(target_arch="wasm32")]
        if self.browser_raster_decoder.is_none() && !self.snapshot_worker { return Ok(false); }
        let requested=self.image_decode_queue(self.device.working_space())?.request_paper(blob,coordinate);
        #[cfg(target_arch="wasm32")]
        self.dispatch_browser_image_decode()?;
        Ok(requested)
    }
    pub(crate) fn request_nearest_coordinates(&mut self,inverse:[f64;6],size:[u32;2],first:u32,count:u32,destination:object_image_mips::CoordinateDestination)->Result<bool,GpuRasterError> {
        #[cfg(target_arch="wasm32")]
        if self.browser_nearest_coordinate_decoder.is_none() && (!self.snapshot_worker || self.browser_image_decoder.is_some()) {
            return Ok(false);
        }
        let space = self.device.working_space();
        if self.moving_decode.as_ref().is_some_and(|(context,_)| *context != space) {
            self.moving_decode = None;self.source_results.clear();
        }
        let requested = self.image_decode_queue(space)?
            .request_coordinates(inverse,size,first,count,destination);
        #[cfg(target_arch = "wasm32")]
        self.dispatch_browser_image_decode()?;
        Ok(requested)
    }
    #[cfg(target_arch = "wasm32")]
    fn dispatch_browser_image_decode(&mut self) -> Result<(), GpuRasterError> {
        if let Some((sequence,request)) = self.moving_decode.as_mut().and_then(|(_,queue)| queue.take_external()) {
            let Some(completion) = self.moving_decode.as_ref().map(|(_, queue)| queue.completion()) else { return Ok(()) };
            let future: std::pin::Pin<Box<dyn std::future::Future<Output=object_image_mips::PreparedImageWork>>> = match request {
                object_image_mips::MipDecodeRequest::Image(request) => {
                    let callback = self.browser_image_decoder.clone().ok_or_else(|| GpuRasterError::Color("Image preparation worker unavailable".into()))?;
                    let space = self.device.working_space();
                    Box::pin(async move {
                        let pixels = callback(request.source.clone(),request.coordinate,space).await;
                        object_image_mips::PreparedImageWork::Image(object_image_mips::PreparedMipTile {class:request.class,use_:request.use_,id:request.id,source:request.source,coordinate:request.coordinate,pixels})
                    })
                },
                object_image_mips::MipDecodeRequest::Raster(request) => {
                    let callback = self.browser_raster_decoder.clone();
                    if callback.is_none() && !self.snapshot_worker {return Err(GpuRasterError::Color("Raster preparation worker unavailable".into()));}
                    let cache=self.device.source_samples.clone();
                    let native_channels=object_image_mips::native_scalar(request.blob.descriptor);
                    Box::pin(async move {
                        let pixels = if let Some(callback)=callback {callback(request.blob.clone(), request.space, request.destination,native_channels).await}
                            else {object_image_mips::prepare_raster_tile(&request.blob,request.space,&cache)};
                        object_image_mips::PreparedImageWork::Raster(object_image_mips::PreparedRasterTile {class:request.class,blob:request.blob,space:request.space,destination:request.destination,scalar:request.scalar,pixels})
                    })
                },
                object_image_mips::MipDecodeRequest::Paper {blob,coordinate} => {
                    let callback = self.browser_raster_decoder.clone();
                    if callback.is_none() && !self.snapshot_worker {return Err(GpuRasterError::Effect("Paper preparation worker unavailable".into()));}
                    let cache=self.device.source_samples.clone();
                    Box::pin(async move {
                        let space=layer_core::color::RgbSpace::Srgb;
                        let pixels=if let Some(callback)=callback {callback(blob.clone(),space,space,true).await}
                            else {object_image_mips::prepare_raster_tile(&blob,space,&cache)};
                        let pixels=pixels.and_then(|pixels|match pixels {
                            PreparedImagePixels::NativeSamples(pixels)=>Ok(pixels),_=>Err("Invalid prepared paper samples".into()),
                        });
                        object_image_mips::PreparedImageWork::Paper {blob,coordinate,pixels}
                    })
                },
                object_image_mips::MipDecodeRequest::Coordinates(request) => {
                    let callback = self.browser_nearest_coordinate_decoder.clone();
                    if callback.is_none() && (!self.snapshot_worker || self.browser_image_decoder.is_some()) {
                        return Err(GpuRasterError::Color("Coordinate preparation worker unavailable".into()));
                    }
                    Box::pin(async move {
                        let pixels = if let Some(callback) = callback {callback(request.inverse,request.size,request.first,request.count).await}
                            else {object_sampling::prepare_nearest_coordinates(request.inverse,request.size,request.first,request.count)};
                        object_image_mips::PreparedImageWork::Coordinates {destination:request.destination,pixels}
                    })
                },
            };
            wasm_bindgen_futures::spawn_local(async move { completion.land(sequence, future.await) });
        }
        Ok(())
    }
    fn motion(&self,packet:FramePacket<'_>)->bool {
        !packet.dab_batches.is_empty() || self.holds_motion() || self.artwork_frame.as_ref().is_none_or(|old|old.view!=packet.view)
    }
    fn holds_motion(&self)->bool {self.moving_layer.is_some() || self.transform_preview.as_ref().is_some_and(|preview|preview.moving)}
    pub(crate) fn idle_frame_settles(&self)->bool {
        !self.holds_motion() && !self.stamp.has_preview() && self.artwork_frame.as_ref().is_none_or(|frame|frame.previews.is_empty() && !animates(frame.scene.view()))
    }
    fn preparation_can_wake(&self)->bool {
        #[cfg(not(target_arch="wasm32"))] {self.preparation_wake.is_some()}
        #[cfg(target_arch="wasm32")] {true}
    }
    #[cfg_attr(target_arch="wasm32",expect(unused_variables,reason="Wasm uploads have no release wake to wait on"))]
    fn upload_window_open(&self,class:residency::Class)->bool {
        #[cfg(not(target_arch="wasm32"))]
        if let Some(blocked)=self.source_tiles.borrow().upload_blocked(class,scene::sources::NORMALIZED_PAGE_BYTES) {
            self.wake_on_room(&blocked);return false;
        }
        true
    }
    fn wake_on_room(&self,blocked:&residency::Blocked) {
        if let Some(wake)=&self.preparation_wake && self.device.on_release(blocked,wake) && blocked.room()==Some(residency::Room::Free) {wake();}
    }
    fn reserve_upload(&self,class:residency::Class,bytes:u64)->Option<residency::Reservation> {
        let admitted=self.source_tiles.borrow().admit_upload(class,bytes);
        admitted.inspect_err(|blocked|self.wake_on_room(blocked)).ok()
    }
    fn charge_upload(&mut self,encoder:&submission::CommandEncoder,reservation:residency::Reservation,bytes:u64)->Result<(),GpuRasterError> {
        let in_flight=self.source_tiles.borrow().charge_upload(encoder,reservation,bytes)?;
        self.metrics.source_upload_peak_bytes=self.metrics.source_upload_peak_bytes.max(in_flight);
        Ok(())
    }
    fn objects_outstanding(&self)->bool {self.scene.as_deref().and_then(|scene|scene.objects_outstanding(self)).is_some()}
    fn moving_images_pending(&self) -> bool {
        self.moving_images_outstanding().is_some_and(|state| match state { frame_demand::Outstanding::Runnable => true, frame_demand::Outstanding::Blocked(input) => !self.wakes(input) })
    }
    fn mip_source_resident(&self,source:&Arc<layer_core::color::source::SourceImage>,coordinate:[u32;2],format:Option<wgpu::TextureFormat>)->bool {
        self.source_tiles.borrow().resident_format(source,coordinate).is_some_and(|resident|format.is_none_or(|format|resident==format))
    }
    pub(crate) fn prepare_moving_projection(&mut self, packet:FramePacket<'_>) -> Result<(),GpuRasterError> {
        let available = !self.snapshot_worker;
        #[cfg(target_arch = "wasm32")]
        let available = available && self.browser_image_decoder.is_some();
        let precision = self.display_precision(packet.scene);
        if MovingProjection::update(&mut self.moving_projection, packet.scene, packet.view,
            self.device.working_space(), available, &mut self.failed_image_tiles,self.moving_layer,precision)? {
            let bytes = object_image_mips::MovingImages::demand(&self.moving_projection.as_ref().unwrap().requests, [packet.view.width_px,packet.view.height_px])?;
            if self.memory.mip_demand(bytes,[packet.view.width_px,packet.view.height_px]) {
                self.publish_memory();
                self.factory.memory_budget().flush_reports();
                self.refresh_memory_limits();
            }
        }
        Ok(())
    }
    pub(crate) fn prepare_moving_images(&mut self, packet: FramePacket<'_>, encoder: &mut submission::CommandEncoder, work: &mut scene::WorkBudget) -> Result<bool, GpuRasterError> {
        if self.moving_projection.is_none() {self.prepare_moving_projection(packet)?;}
        self.drain_image_decodes(encoder)?;
        let mut images = std::mem::take(&mut self.moving_images);
        images.retire_evicted(encoder);
        let result:Result<(),GpuRasterError> = (|| {
            let requests=&self.moving_projection.as_ref().unwrap().requests;
            if !requests.is_empty() && !images.need(self,requests).require(&self.compilation,startup::DOCUMENT) {
                self.moving_images_waiting=true;return Ok(());
            }
            let budget_bytes = self.memory.mip_budget();
            let plan = images.plan(self, &self.moving_projection.as_ref().unwrap().requests, budget_bytes, encoder)?;
            self.moving_images_waiting = plan.waiting;
            images.allocate(self, plan, encoder);
            if self.moving_decode.as_ref().is_some_and(|(space,_)| *space != self.device.working_space()) {
                self.moving_decode = None;self.source_results.clear();
            }
            let mut built=[false;6];
            while let Some((source,coordinate,class))=images.next_build(|class|!built[class as usize] || work.remaining()>=scene::PASS_TAPS,
                |source,coordinate,format|self.mip_source_resident(source,coordinate,format)) {
                let mut requested=scene::sources::Inputs::default();
                requested.image_for(&source,coordinate,self.device.working_space(),scene::sources::SourceUse::Native);
                let accepted=requested.accept_query(self,None,crate::residency::Class::Visible,crate::frame_demand::Allowance::Fresh)?;
                let read=scene::sources::accepted_image(&accepted,&source,coordinate)?;
                if !read.encode(self,encoder,class)? {return Err(GpuRasterError::NotReady);}
                let result=images.write_tile(self,encoder,&source,coordinate,&read.sampled().uncertified().texture,None);
                accepted.track(encoder);result?;
                work.spend(scene::PASS_TAPS);built[class as usize]=true;
            }
            let mut refused:Option<residency::Class>=None;
            for (id,source,coordinate,class,format) in images.wanted() {
                if refused.is_some_and(|refused|class>=refused) {continue;}
                let needed=self.source_tiles.borrow().resident_format(&source,coordinate).is_none_or(|resident|format.is_some_and(|format|resident!=format));
                if needed && !self.request_image_decode(id,source,coordinate,class)? {refused=Some(refused.map_or(class,|refused|refused.min(class)));}
            }
            Ok(())
        })();
        let changed=images.take_published();
        self.moving_images = images;
        match result {
            Err(error) if error.is_preparation_pending() => {
                self.moving_images_waiting = true;
                Ok(changed)
            }
            result => result.map(|()|changed),
        }
    }
    pub fn watercolor_evaporation(&self) -> f32 {
        self.wet.evaporation()
    }
    fn hold_background(&mut self, refinement: bool, encoder: &submission::CommandEncoder) {
        self.background_refinement = refinement;
        self.background_ready = Arc::new(std::sync::atomic::AtomicBool::new(false));
        encoder.hold(CompletionFlag(self.background_ready.clone()));
    }
}
fn process_ns() -> u64 {
    static ORIGIN: std::sync::OnceLock<web_time::Instant> = std::sync::OnceLock::new();
    (ORIGIN.get_or_init(web_time::Instant::now).elapsed().as_nanos().min(u128::from(u64::MAX / 4)) as u64).saturating_add(u64::MAX / 4)
}

impl CanvasRenderer for WgpuRasterizer {
    fn discard_wash(&mut self, target: SourceTarget) { self.finish_wash_at(target, None); }
    fn wet_status(&mut self) -> layer_render::WetStatus {
        if self.wet_reports() { let now = self.now_ns(); self.wet.status(now) } else { self.wet.pending_status() }
    }
    fn end_wash(&mut self, target: SourceTarget, pending: layer_core::raster::RasterIdentity) { self.finish_wash_at(target, Some(pending)); }
    fn set_display_rate(&mut self, hertz: u32) {
        self.wet.set_display_rate(hertz);
        self.frame_pace.set_display_rate(hertz);
    }
    fn set_watercolor_evaporation(&mut self, evaporation: f32) { self.wet.set_evaporation(evaporation); }
    fn is_preparation_pending(error: &Self::Error) -> bool { error.is_preparation_pending() }
    fn is_memory_refusal(error: &Self::Error) -> bool { matches!(error, GpuRasterError::StrokeMemory | GpuRasterError::WholeDrawingFilter { .. }) }
    fn is_renderer_unavailable(error: &Self::Error) -> bool {
        matches!(error, GpuRasterError::AdapterUnavailable | GpuRasterError::HardwareAdapterRequired | GpuRasterError::DeviceRequest(_) | GpuRasterError::WaitFailed(_))
    }
    fn adopt_committed_pages(&mut self, previous:&mut Self) {
        #[cfg(not(target_arch="wasm32"))]
        self.adopt_raster_preparation_wake(previous);
        self.wet.set_evaporation(previous.wet.evaporation());
        let current_device:&wgpu::Device=&self.device;
        let previous_device:&wgpu::Device=&previous.device;
        if current_device!=previous_device || previous.device_lost {return;}
        self.wash_flights.adopt(&mut previous.wash_flights);
        self.wash_budget.adopt(&previous.wash_budget);
        self.frame_pace.adopt(&previous.frame_pace);
        if !previous.background_refinement && !previous.background_ready.load(std::sync::atomic::Ordering::Acquire) {
            self.background_ready = previous.background_ready.clone();
            self.background_refinement = false;
        }
        if previous.wash_work.is_some() {return;}
        self.scale_display=previous.scale_display.take();
        self.artwork_frame=previous.artwork_frame.clone();
        self.composed_ink=previous.composed_ink;
        self.settling_final=previous.settling_final;
        self.settled_final=previous.settled_final;
        self.document_extent=previous.document_extent;
        self.artwork_revision=previous.artwork_revision;
        self.composite_revision=previous.composite_revision;
        self.composite_damage=previous.composite_damage;
        self.presentable_revision=previous.presentable_revision;
        self.presentation_released=previous.presentation_released;
        self.runtime=previous.runtime.clone();
        self.presentation=previous.presentation;
        self.navigator=std::mem::take(&mut previous.navigator);
        if self.document_color==previous.document_color {
            self.floor=previous.floor.take();
            self.scene=previous.scene.take();
            std::mem::swap(&mut self.scene_tiers,&mut previous.scene_tiers);
            std::mem::swap(&mut self.device.source_samples,&mut previous.device.source_samples);
            self.memory.swap_adopted_owners(&mut previous.memory);
            self.retired_display_bytes=residency::Tier::within(&self.scene_tiers.display);
            self.stamp.rebind_preview_tier(&self.scene_tiers.display);
            self.device.analysis_memory=residency::Tier::within(&self.scene_tiers.display);
            self.transforms=self.transforms.take().map(|transforms|transforms.charged(&self.scene_tiers.display));
            previous.transforms=previous.transforms.take().map(|transforms|transforms.charged(&previous.scene_tiers.display));
            std::mem::swap(self.source_tiles.get_mut(),previous.source_tiles.get_mut());
            std::mem::swap(&mut self.moving_images,&mut previous.moving_images);
            self.moving_projection=previous.moving_projection.take();
            self.moving_decode=previous.moving_decode.take();
            self.preparation_progress=previous.preparation_progress;
            self.source_receipt=previous.source_receipt.take();
            self.source_results=std::mem::take(&mut previous.source_results);
            if let Some((_,queue))=&self.moving_decode {
                if self.preparation_wake.is_none() {self.preparation_wake=previous.preparation_wake.clone();}
                if let Some(wake)=&self.preparation_wake {queue.set_wake(wake.clone());}
            }
            self.memory.rebind_display_owner(self.preparation_wake.as_ref(),&self.scene_tiers.display,&self.raster_tiers.raster,self.warm.is_some());
            previous.memory.rebind_display_owner(previous.preparation_wake.as_ref(),&previous.scene_tiers.display,&previous.raster_tiers.raster,previous.warm.is_some());
            previous.publish_memory();self.publish_memory();
            self.factory.memory_budget().flush_reports();
            previous.sync_display_grant();self.sync_display_grant();
        }
    }
    fn shader_input(&mut self) { WgpuRasterizer::shader_input(self); }
    fn shader_idle(&self, idle: bool, speculative_idle: bool) { WgpuRasterizer::shader_idle(self, idle, speculative_idle); }
    fn preparation_key(&self, document: &layer_core::Document) -> Option<Arc<dyn layer_render::PreparationKey>> {
        Some(self.startup.as_ref().and_then(|startup| startup.document_key.as_ref())
            .filter(|key| key.matches(document)).cloned().unwrap_or_else(|| Arc::new(ShaderDocument::new(document))))
    }
    fn prepare_context(&mut self, document: &layer_core::Document, brush: &layer_core::BrushSnapshot, context: layer_render::PreparationContext) {
        WgpuRasterizer::prepare_context(self, document, brush, context);
    }
    fn shaders_need_update(&self, document: &layer_core::Document, brush: &layer_core::BrushSnapshot, transform: bool) -> bool {
        self.startup_needs_update(document, brush, transform)
    }
    fn document_color(&self) -> layer_core::color::DocumentColor { self.document_color }
    fn supports_tiled_sources(&self) -> bool {
        self.native_edit.is_some()
    }
    fn supports_raster_damage(&self) -> bool { true }
    fn region_fits(&self, extent: [u32; 2]) -> bool {
        flood::fits(extent, &self.device.limits())
    }
    fn snap_selection_available(&self, extent: [u32; 2]) -> bool {
        self.factory.snap_selection_available(extent)
    }
    fn object_weights_loaded(&self) -> bool {
        self.factory.object_weights_loaded()
    }
    fn snap_loading_progress(&self) -> Option<(u16, u16)> { self.snap_loading() }
    fn load_object_weights(&mut self, bytes: Arc<[u8]>) -> Result<(), Self::Error> {
        self.factory.load_object_weights(&bytes)?;
        if let Some(wake) = &self.preparation_wake {
            wake();
        }
        Ok(())
    }
    fn memory_headroom(&self) -> Option<u64> {
        Some(self.factory.memory_budget().import_headroom_bytes())
    }
    fn take_paint_timing(&self) -> Option<(u64, f64, bool)> {
        self.frame_pace.take_paint_timing()
    }
    fn new_drawing_working_bytes(&self, viewport:[u32;2])->Option<u64> {
        Some(memory::new_drawing_working_bytes(viewport,self.factory.unified_memory()))
    }
    fn paint_ready(&self, document: &layer_core::Document, brush: &layer_core::BrushSnapshot, transform: bool) -> bool {
        self.startup.as_ref().is_none_or(|startup| startup.brush_ready) && !self.startup_needs_update(document, brush, transform)
    }
    fn live_colors_ready(&mut self) -> bool {
        WgpuRasterizer::live_colors_ready(self)
    }
    fn brush_unavailable(&self, document: &layer_core::Document, brush: &layer_core::BrushSnapshot, transform: bool) -> bool {
        self.startup.as_ref().is_some_and(|startup| startup.brush_unavailable) && !self.startup_needs_update(document, brush, transform)
    }
    fn brush_loading_progress(&self, document: &layer_core::Document, brush: &layer_core::BrushSnapshot, transform: bool) -> Option<(u16, u16)> {
        let startup = self.startup.as_ref()?;
        (!startup.brush_ready
            && !self.startup_needs_update(document, brush, transform)
            && startup.brush_total > 0
            && startup.brush_done < startup.brush_total)
            .then_some((startup.brush_done, startup.brush_total))
    }
    fn submission_turn(&mut self, packet: FramePacket<'_>, preview: Option<&layer_render::TransformPreview>) -> layer_render::SubmissionTurn<GpuRasterError> {
        let resident = self.resident_roots(packet);
        let packet = resident.packet(packet);
        if self.wash_work.is_some() { return layer_render::SubmissionTurn::Held; }
        if !self.raster_ready()
            && (!source_access::pending_roots(packet.scene).is_empty()
                || packet.stamp_publication.is_some_and(|(_, r)| r.try_data().is_none()))
        {
            self.held_frame = Some(frame_demand::UnitWait::input(
                frame_demand::Producer::Declaration(self.raster_declarations()),
            ));
            return layer_render::SubmissionTurn::Held;
        }
        let turn = web_time::Instant::now();
        self.ready_since = None;
        self.receive_wet();
        self.wet_plan = Default::default();
        self.held_frame = None;
        self.memory.next_lane_generation();
        let packet_op = packet.operation();
        let operation = if packet_op.0 != 0 {
            packet_op
        } else {
            self.live_edit_frame.map_or(layer_core::StrokeId(0), |frame| frame.attempt)
        };
        self.report_lane_end(Some(operation));
        if self.stamp_reservation.as_ref().is_some_and(|(op, _)| *op != operation || packet.dab_batches.is_empty() || !packet.restore_rasters.is_empty()) {
            self.release_stamp_reservation();
        }
        if self.lane_waits() && !self.close_steps_past_own_reclaim(packet) { self.held_frame = self.lane_hold(); return layer_render::SubmissionTurn::Held; }
        let claimant = self.memory.claim(Some(operation));
        let ready = self.lane_exhausted() || self.raster_dependencies_ready(packet, preview);
        self.memory.claim(claimant);
        if let Some(error) = self.take_lane_failure(operation) {
            self.held_frame = None;
            return layer_render::SubmissionTurn::Refused(self.drawn.refusal(operation), error);
        }
        if !ready { self.held_frame = self.held_frame.take().or_else(|| self.lane_hold()); return layer_render::SubmissionTurn::Held; }
        self.ready_since = Some(turn);
        layer_render::SubmissionTurn::Ready(layer_render::ReadySubmission::new(self.memory.lane_generation(), packet))
    }
    fn submit_ready(&mut self, ready: layer_render::ReadySubmission, packet: FramePacket<'_>) -> Result<(), Self::Error> {
        self.submit_ready_at(ready, packet, web_time::Instant::now())
    }
    fn submit_when_ready(&mut self, packet: FramePacket<'_>, preview: Option<&layer_render::TransformPreview>)
        -> std::task::Poll<Result<(), Self::Error>> {
        match self.submission_turn(packet, preview) {
            layer_render::SubmissionTurn::Ready(ready) => std::task::Poll::Ready(self.submit_ready(ready, packet)),
            layer_render::SubmissionTurn::Held => std::task::Poll::Pending,
            layer_render::SubmissionTurn::Refused(refusal, error) => {
                if Self::is_memory_refusal(&error) { self.refusals.push_back(refusal); }
                std::task::Poll::Ready(Err(error))
            }
        }
    }
    fn take_refused_stroke(&mut self) -> Option<layer_render::Refusal> { self.refusals.pop_front() }
    fn has_pending_submission(&self) -> bool { self.settling.is_some() || self.wash_work.is_some() }
    fn set_stamp_display(&mut self, display: layer_render::StampDisplay) {
        let damaged = self.stamp.set_display(display);
        if damaged.is_empty() {
            return;
        }
        let scene_snapshot = self
            .settling
            .as_ref()
            .map(|p| p.frame.scene.clone())
            .or_else(|| self.artwork_frame.as_ref().map(|f| f.scene.clone()));
        if let Some(snapshot) = scene_snapshot {
            let scene = snapshot.view();
            for (target, rect) in damaged {
                let doc = brush_tiles::document_damage(scene, target, rect, self.document_extent);
                if !doc.is_empty() {
                    self.document_damage.push(doc);
                }
            }
        } else if !self.document_extent.contains(&0) {
            self.document_damage.push(PixelRect::full(self.document_extent));
        }
    }
    fn cancel_active_stamp(&mut self, target: SourceTarget, stroke_id: StrokeId) {
        self.stamp.cancel_active_target(target, stroke_id);
        self.stamp.clear_contact_tip_reservation();
        self.release_stamp_reservation();
    }
    fn set_live_edit_frame(&mut self, frame: Option<layer_render::LiveEditFrame>) {
        self.live_edit_frame = frame;
    }
    fn set_scene_preview_active(&mut self, active: bool) {
        self.scene_preview_active = active;
    }
    fn set_ink(&mut self, ink: layer_render::InkFrame) {
        self.frame_ink = self.frame_ink.composed(ink);
    }
    fn take_live_edit_outcome(&mut self) -> Option<layer_render::LiveEditOutcome> {
        self.live_edit_outcomes.pop_front()
    }
    fn has_live_edit_outcomes(&self) -> bool {
        !self.live_edit_outcomes.is_empty()
    }
    fn next_frame(&self) -> layer_render::FrameDemand { self.frame_demand() }
    fn waits_for_frame_slot(&self) -> bool { self.frame_slot_blocked() }
    fn skipped_filter_previews(&self) -> u64 { self.filter_skips }
    fn refused_filter_bakes(&self) -> u64 { self.filter_refusals }
    fn poll_pending(&mut self, view: layer_render::ViewState) -> Result<(), Self::Error> {
        self.settle_device_loss();
        if self.wash_work.is_some() {
            return self.advance_wash_work();
        }
        self.reconcile_stamp_frame();
        self.observed_completions.store(self.device.completions(), std::sync::atomic::Ordering::Release);
        self.refresh_memory_limits();
        if let Some((selection,wait)) = self.pending_display_selection.clone() && wait.eligible(self).is_some() { self.set_selection_outline(Some(&selection))?; }
        let operation = self.settling.as_ref().map(|pending| pending.operation);
        let claimant = self.memory.claim(operation);
        let result = self.settle_pending(view);
        self.memory.claim(claimant);
        if let Some(operation) = operation && (self.take_lane_failure(operation).is_some() || result.as_ref().is_err_and(Self::is_memory_refusal)) {
            drop(self.settling.take());
            self.stamp.cancel_merge();
            self.refusals.push_back(self.drawn.refusal(operation));
        }
        self.report_lane_end(None);
        result.and_then(|()| if self.refusals.is_empty() { Ok(()) } else { Err(GpuRasterError::StrokeMemory) })
    }
    fn can_submit(&self) -> bool {
        self.wash_work.is_none() && self.settling.is_none() && self.wash_slot_open()
            && (self.background_ready.load(std::sync::atomic::Ordering::Acquire) || self.background_refinement)
    }
    fn can_capture_raster(&self) -> bool {
        self.wash_work.is_none() && self.settling.is_none() && self.raster_ready()
    }
    fn prepare_moving_layer(&mut self, layer: Option<OccurrenceHandle>) {
        if self.moving_layer != layer {
            self.moving_layer = layer;
            self.artwork_frame = None;
        }
    }
    fn preflight_image_object_affine(&self, scene: SceneView<'_>, object: layer_core::authored::ImageObjectHandle,
        affine: layer_core::authored::Affine64, view: layer_render::ViewState,
    ) -> Result<(), Self::Error> {
        object_sampling::preflight_object_affine(scene, object, affine, view, self.device.limits().max_storage_buffer_binding_size)
    }

    fn prepare_moving_pixels(&mut self, pixels: Vec<(SourceTarget, layer_core::Selection)>) {
        if self.moving_pixels != pixels { self.transforms.as_mut().unwrap().release_standby(); }
        self.moving_pixels = pixels;
    }
    fn prepare_retouch(&mut self, retouch: Option<&layer_render::RetouchPreparation>) {
        self.prepare_retouch_sources(retouch);
    }
    fn prepare_liquify(&mut self, targets: Vec<SourceTarget>) { self.select_liquify_targets(targets); }
    fn prepare_regions(&mut self,regions:Option<&layer_render::RegionPreparation>) {self.prepare_region_cache(regions);}
    fn prepare_outline_map(&mut self, wish: Option<&layer_render::OutlineMapWish>) { self.set_outline_map_wish(wish); }
    fn take_outline_map(&mut self) -> Option<layer_render::OutlineMap> { self.take_outline_map_ready() }
    fn warm_looks(&mut self) { self.warm_look_pipelines(); }
    fn prepare_look(&mut self, request: Option<&layer_render::LookRequest>) { self.set_look_request(request); }
    fn take_look(&mut self) -> Option<layer_render::Look> { self.take_look_ready() }
    fn take_retouch_miss(&mut self) -> Option<StrokeId> {
        self.retouch.as_mut()?.take_miss()
    }
    fn retire_stroke_sources(&mut self) {
        let retired_retouch = self.retouch.as_mut().map(|retouch| retouch.retire_stroke()).unwrap_or_default();
        let (mut warm_coverage, mut warm_spares) = (WARM_COVERAGE_PAGES, WARM_SPARE_PAGES);
        let (mut retired_starts, mut retired_coverage, mut retired_spares) = (Vec::new(), Vec::new(), Vec::new());
        let mut forgotten = Vec::new();
        for layer in self.paint_layers.iter_mut().rev() {
            let id = layer.id;
            for page in &mut layer.pages {
                if let Some(start) = page.take_stroke_start() {
                    forgotten.push((id, page.coordinate, vec![start.surface.value_view().clone()]));
                    retired_starts.push(start);
                }
            }
            for page in layer.coverage_pages.take_where(|p| p.primary.size().height != PAGE_SIZE) {
                forgotten.push((id, page.coordinate, page.views()));
                retired_coverage.push(page);
            }
            let cold = layer.coverage_pages.len().saturating_sub(warm_coverage);
            for page in layer.coverage_pages.take_first(cold) {
                forgotten.push((id, page.coordinate, page.views()));
                retired_coverage.push(page);
            }
            warm_coverage -= layer.coverage_pages.len();
            for index in (0..layer.pages.len()).rev() {
                if layer.pages[index].secondary.is_none() { continue; }
                if warm_spares == 0 {
                    if let Some(spare) = layer.take_spare(index) {
                        forgotten.push((id, layer.pages[index].coordinate, vec![spare.value_view().clone()]));
                        retired_spares.push(spare);
                    }
                } else {
                    warm_spares -= 1;
                }
            }
        }
        for layer in self.preview_layers.values_mut() {
            for page in &mut layer.pages {
                if let Some(start) = page.take_stroke_start() { retired_starts.push(start); }
                page.release_bindings();
            }
        }
        retired_coverage.extend(self.preview_coverage_pages.take_where(|p| p.primary.size().height != PAGE_SIZE));
        for page in &self.preview_coverage_pages { page.release_bindings(); }
        for (target, coordinate, views) in &forgotten { self.forget_bindings(Some(*target), *coordinate, views, &[]); }
        self.material_holders.release_prediction();
        self.live_stroke = None;
        #[cfg(not(target_arch = "wasm32"))]
        if !retired_retouch.is_empty() || !retired_starts.is_empty() || !retired_coverage.is_empty() || !retired_spares.is_empty() {
            let hold = self.raster_tiers.raster.heap().retire();
            self.device.retirement_handle().run(move || {
                drop((retired_retouch, retired_starts, retired_coverage, retired_spares, forgotten));
                drop(hold);
            });
        }
        #[cfg(target_arch = "wasm32")]
        drop((retired_retouch, retired_starts, retired_coverage, retired_spares, forgotten));
    }
    fn set_transform_preview(
        &mut self,
        preview: Option<&layer_render::TransformPreview>,
    ) -> Result<(), Self::Error> {
        if preview.is_some_and(|p| !p.has_unique_targets() || p.targets.iter().any(|entry| entry.transform.validate().is_err())) {
            return Err(GpuRasterError::InvalidTransform(
                "Invalid preview transform",
            ));
        }
        if self.transform_preview.as_ref() != preview {
            self.transform_preview = preview.cloned();
            self.refused_transform = None;
        }
        Ok(())
    }
    fn set_fill_preview(&mut self,preview:Option<layer_render::FillPreview>) {
        self.fill_lease=preview.as_ref().map(|fill|self.fill_preview_lease(fill));
        self.fill_preview=preview;
    }
    fn fill_preview_ready(&self)->Option<(u64,u64)> {
        let key=self.fill_preview.as_ref()?.key();
        self.fill_preview_shown.as_ref().filter(|(shown,receipt)|*shown==key && receipt.complete() && self.display_published()).map(|_|(key.0,key.1))
    }
    fn set_fill_reveal(&mut self,reveal:Option<layer_render::FillReveal>) {self.fill_reveal=reveal;}
    fn request_region(
        &mut self,
        request: layer_render::RegionTask,
    ) -> Result<bool, Self::Error> {
        self.start_region(request)
    }
    fn take_region(&mut self) -> Option<Result<layer_render::RegionOutput, Self::Error>> {
        self.poll_region()
    }
    fn cancel_region(&mut self) {
        WgpuRasterizer::cancel_region(self);
    }
    fn set_selection_outline(
        &mut self,
        selection: Option<&layer_core::Selection>,
    ) -> Result<(), Self::Error> {
        let before = self.display_selection.as_ref().map(|(s, _)| s.clone());
        let result = self.replace_display_selection(selection);
        let after = self.display_selection.as_ref().map(|(s, _)| s);
        if before.as_ref().map(|s| s.content_version().identity())
            != after.map(|s| s.content_version().identity())
        {
            self.display_selection_damage = outline_damage(before.as_ref(), after, self.document_extent);
            self.display_selection_revision = self.display_selection_revision.wrapping_add(1);
        }
        result
    }
    fn paint_selection(&mut self, update: &layer_render::SelectionPaint) -> Result<bool,Self::Error> { self.update_selection_paint(update) }
    fn take_selection_paint(&mut self) -> Option<Result<layer_render::SelectionPaintResult,Self::Error>> { self.poll_selection_paint() }
    fn cancel_selection_paint(&mut self) {
        let active_id = self.selection_painter.as_ref().and_then(|p| p.active.as_ref().map(|a| a.id));
        let had = self.selection_painter.as_ref().is_some_and(|p| p.active.is_some() || p.pending.is_some());
        if let Some(selection_paint::PendingCapture::WaitingRam(readback, ..)) = self.selection_painter.as_ref().and_then(|p| p.pending.as_ref()) {
            readback.unmap();
        }
        self.selection_painter = None;
        if let Some(id) = active_id { self.end_snap_stroke_eval(id); }
        if let Some(previous) = self.collected_display_previous.take() {
            self.display_selection = previous;
            self.display_selection_damage = PixelRect::full(self.document_extent);
            self.display_selection_revision = self.display_selection_revision.wrapping_add(1);
        }
        if had {
            self.selection_paint_revision = self.selection_paint_revision.wrapping_add(1);
            self.selection_paint_damage = PixelRect::full(self.document_extent);
        }
    }
    fn set_quick_mask_thumbnail(&mut self, selection: Option<&layer_core::Selection>) {
        if let Some(selection) = selection { self.selection_previews.definitions.insert(SourceTarget::Selection(layer_core::authored::SelectionHandle::INVALID), selection.clone()); }
        else { self.selection_previews.definitions.remove(&SourceTarget::Selection(layer_core::authored::SelectionHandle::INVALID)); }
    }
    fn set_selection_overlay(&mut self, overlay: Option<layer_render::SelectionOverlay>) { self.selection_overlay = overlay; }
    fn set_crop_overlay(&mut self, overlay: Option<layer_render::CropOverlay>) { self.crop_overlay = overlay; }
    fn set_vector_preview(&mut self, preview: Option<layer_render::VectorPreview>) {
        self.vector_preview = preview;
    }
    fn set_vector_selection(&mut self, selection: Option<&layer_core::authored::VectorItemSelection>) {
        let changed = selection.map(|s| (s.layer, Arc::as_ptr(&s.items))) != self.vector_selection.as_ref().map(|s| (s.layer, Arc::as_ptr(&s.items)));
        self.vector_selection_changed |= changed;
        if changed { self.vector_selection = selection.cloned(); }
    }
    fn set_vector_motion(&mut self, motion: Option<layer_render::VectorMotion>) {
        self.vector_motion = motion;
    }
    fn set_working_layer(&mut self, layer: Option<layer_core::OccurrenceHandle>) {
        self.pivot = layer;
    }
    fn set_vector_motion_paths(&mut self, paths: Option<Arc<[layer_core::authored::vector::PathItem]>>) {
        self.vector_motion_paths = paths;
    }
    fn set_edited_layer(&mut self, edited: Option<layer_render::EditedLayer>) {
        self.edited_layer = edited;
    }
    fn set_paper_overlay(&mut self, overlay: Option<layer_render::PaperOverlay>) {
        if let Some(overlay) = &overlay && self.require_paper_slope(&overlay.paper, startup::VALIDATION).is_err() {
            return;
        }
        if self.paper_overlay.as_ref().map(|o| &o.paper) != overlay.as_ref().map(|o| &o.paper) {
            self.paper_overlay_drawn.set(false);
        }
        self.paper_overlay = overlay;
    }
    fn paper_overlay_ready(&self, paper: &layer_core::paper::PaperBinding) -> bool {
        self.paper_overlay_drawn.get() && self.paper_overlay.as_ref().is_some_and(|o| o.paper == *paper)
    }
    fn set_clipping_preview(&mut self, shadows: bool, highlights: bool) { self.clipping_preview = [shadows, highlights]; }
    fn set_telemetry_enabled(&mut self, enabled: bool) {
        self.telemetry.enabled = enabled;
    }
    fn resume_retained(&mut self, document: &layer_core::Document) -> bool {
        let Some(warm) = self.warm.take() else { return false; };
        self.memory.park(false);
        self.memory.invalidate_limits();
        self.publish_memory();
        self.publish_sample_demand();
        self.factory.memory_budget().flush_reports();
        warm == warm::Warm::of(document)
    }
    fn showing_drawing(&self) -> bool { self.presentation.showing }
    fn showing_navigator(&self) -> bool { self.presentation.navigator }
    fn set_navigator_visible(&mut self, visible: bool) {
        if self.navigator.set_visible(visible) && !visible {
            self.presentation.navigator = false;
        }
    }
    fn follows_contact(&self) -> bool { self.scale_display.as_ref().is_some_and(|display| display.contact_id().is_some()) }
    fn set_canvas_transition(&mut self, fade: layer_render::CanvasFade) { self.canvas_transition=fade; }
    fn telemetry(&self) -> layer_render::RendererTelemetry {
        let mut t = self.telemetry.snapshot(&self.device, &self.queue);
        #[cfg(not(target_arch = "wasm32"))]
        { t.memory = self.memory_samples.snapshot(); }
        t.memory_budget = self.factory.budget_snapshot();
        t.adapter = Some(self.factory.adapter_summary());
        let m = &self.metrics;
        t.submissions = m.submissions;
        t.dabs = m.dabs;
        t.dirty_pixels = m.composited_pixels;
        t.resident_bytes = self.resident_bytes();
        if let Some(scene) = &self.scene {
            t.effect_passes = scene.effect_passes;
        }
        t
    }
    fn request_thumbnail(&mut self, request_id: u64, target: layer_render::ThumbnailTarget) -> Result<(), Self::Error> {
        self.start_thumbnail(request_id, target)
    }
    fn take_thumbnail(&mut self) -> Option<Result<ReadbackImage, Self::Error>> {
        self.thumbnails.take()
    }
    fn request_brush_stamp(&mut self,id:u64,request:&layer_render::BrushStampRequest)->Result<bool,Self::Error> {
        self.start_brush_stamp(id,request)
    }
    fn take_brush_stamp(&mut self)->Option<Result<ReadbackImage,Self::Error>> {self.poll_brush_stamp()}
    fn cancel_brush_stamp(&mut self) {self.abort_brush_stamp();}
    fn set_brush_stamp_moving(&mut self,moving:bool) {self.stamp.swatch_moving=moving;}
    fn request_effect_analysis(&mut self, query: layer_core::ArtworkQuery) -> Result<bool, Self::Error> {
        if self.analysis_job.is_some() || self.analysis_candidate.is_some() { return Ok(false); }
        self.analysis_job = Some(effect_analysis::Job::start(self.snapshot_gpu(), query).map_err(GpuRasterError::Effect)?);
        Ok(true)
    }
    fn take_effect_analysis(&mut self) -> Option<Result<(), Self::Error>> {
        let result = self.analysis_job.as_mut()?.take()?;
        self.analysis_job = None;
        Some(result.map(|candidate| self.analysis_candidate = Some(candidate)).map_err(GpuRasterError::Effect))
    }
    fn accept_effect_analysis(&mut self) -> Result<(), Self::Error> {
        if let Some(candidate) = self.analysis_candidate.take() { self.apply_effect_analysis(candidate); }
        Ok(())
    }
    fn cancel_effect_analysis(&mut self) { self.analysis_job = None; self.analysis_candidate = None; }
    fn retain_effect_analyses(&mut self, layers: &[OccurrenceHandle]) -> Result<(), Self::Error> {
        let before = self.effect_analyses.len();
        self.effect_analyses.retain(|entry| layers.contains(&entry.layer()));
        if self.effect_analyses.len() != before { self.analysis_changed(); }
        Ok(())
    }
    fn request_snapshot(&mut self, request: layer_render::SnapshotRequest) -> Result<bool, Self::Error> {
        if self.snapshot_job.is_some() { return Ok(false); }
        self.snapshot_job = Some(self.start_snapshot(request)?);
        Ok(true)
    }
    fn take_snapshot(&mut self) -> Option<Result<layer_render::SnapshotResult, Self::Error>> {
        let result = self.snapshot_job.as_mut()?.take()?;
        self.snapshot_job = None;
        Some(result.map_err(GpuRasterError::Color))
    }
    fn cancel_snapshot(&mut self) { self.snapshot_job = None; }
    fn request_color_sample(
        &mut self,
        request: layer_render::ColorSampleRequest,
    ) -> Result<bool, Self::Error> {
        self.start_color_sample(request)
    }
    fn take_color_sample(&mut self) -> Option<Result<layer_render::ColorSample, Self::Error>> {
        self.poll_color_sample()
    }
    fn request_filter_previews(
        &mut self,
        request: layer_render::FilterPreviewRequest,
    ) -> Result<bool, Self::Error> {
        self.start_filter_previews(request)
    }
    fn request_effect_validation(
        &mut self,
        request: layer_render::EffectValidationRequest,
    ) -> Result<bool, Self::Error> {
        self.start_effect_validation(request)
    }
    fn take_effect_validation(&mut self) -> Option<layer_render::EffectValidationResult> {
        self.poll_effect_validation()
    }
    fn take_filter_previews(
        &mut self,
    ) -> Option<Result<layer_render::FilterPreviewImage, Self::Error>> {
        self.poll_filter_previews()
    }
    fn cancel_filter_previews(&mut self) {
        self.cancel_filter_preview_request();
    }
    fn tip_outline(&self, asset: &AssetId) -> Option<&layer_render::TipOutline> {
        Some(self.mask(asset).ok()?.outline().as_ref())
    }
    fn tip_bounds(&self, asset: &AssetId) -> Option<layer_render::TipBounds> {
        Some(self.mask(asset).ok()?.bounds)
    }
    type Error = GpuRasterError;

    fn resize_surface(&mut self, width: u32, height: u32) -> Result<(), Self::Error> {
        if width == 0 || height == 0 {
            return Err(GpuRasterError::InvalidExtent);
        }
        Ok(())
    }

    fn prepare_asset(&mut self, asset: &AssetId, image: HostImage<'_>) -> Result<(), Self::Error> {
        let limit = self.device.limits().max_texture_dimension_2d;
        if image.width > limit || image.height > limit {
            return Err(GpuRasterError::InvalidImage);
        }
        let source = layer_core::ProjectAsset::copy_rows(
            [image.width, image.height],
            image.format,
            image.stride as usize,
            image.bytes,
        )
        .map_err(|_| GpuRasterError::InvalidImage)?;
        self.upload_mask_source(asset, &source, None);
        self.clear_preview_stamps();
        Ok(())
    }

    fn prepare_project_asset(
        &mut self,
        asset: &AssetId,
        source: layer_core::ProjectAsset,
    ) -> Result<(), Self::Error> {
        let limit = self.device.limits().max_texture_dimension_2d;
        if source.extent[0] > limit || source.extent[1] > limit {
            return Err(GpuRasterError::InvalidImage);
        }
        let source = layer_core::ProjectAsset::from_packed(source.extent, source.format, source.bytes)
            .map_err(|_| GpuRasterError::InvalidImage)?;
        self.upload_mask_source(asset, &source, None);
        self.clear_preview_stamps();
        Ok(())
    }

    fn release_asset(&mut self, asset: &AssetId) {
        let before = self.masks.len();
        self.masks.retain(|stored| stored.id != *asset);
        if self.masks.len() != before {
            self.record_brush_source_change(asset, false);
        }
        self.tip_arrays.retain(|entry| !entry.key.iter().any(|(id, _)| id == asset));
        self.texture_sets.clear();
        self.clear_preview_stamps();
    }

    fn submit(&mut self, packet: FramePacket<'_>) -> Result<(), Self::Error> {
        self.submit_at(packet, web_time::Instant::now())
    }
}
impl WgpuRasterizer {
    fn submit_at(&mut self, packet: FramePacket<'_>, now: web_time::Instant) -> Result<(), GpuRasterError> {
        if self.wash_work.is_some() { return Err(GpuRasterError::NotReady); }
        let begun = self.ready_since.take().unwrap_or_else(web_time::Instant::now);
        self.submit_frame_at(packet, None, false, begun, now)
    }
    pub(crate) fn submit_ready_at(&mut self, ready: layer_render::ReadySubmission, packet: FramePacket<'_>, now: web_time::Instant) -> Result<(), GpuRasterError> {
        if !ready.admits(self.memory.lane_generation(), packet) { return Err(GpuRasterError::Invariant("a submission permit does not name this turn's packet")); }
        let packet_op = packet.operation();
        let operation = if packet_op.0 != 0 {
            packet_op
        } else {
            self.live_edit_frame.map_or(layer_core::StrokeId(0), |frame| frame.attempt)
        };
        let claimant = self.memory.claim(Some(operation));
        let result = self.submit_at(packet, now);
        self.memory.claim(claimant);
        debug_assert!(!result.as_ref().is_err_and(Self::is_preparation_pending), "a ready frame must not defer preparation during submission");
        let ended = self.take_lane_failure(operation).is_some();
        if let Err(error) = &result && (ended || Self::is_memory_refusal(error)) {
            self.refusals.push_back(self.drawn.refusal(operation));
        }
        result
    }
    fn step_native_capture_window(
        &mut self,
        capture: &mut raster::native_edit::NativeJob,
        encoder: &mut submission::CommandEncoder,
        allow_first_when_tight: bool,
        max_tiles: usize,
    ) -> Result<(bool, usize), GpuRasterError> {
        let mut any = false;
        let mut encoded = 0usize;
        while encoded < max_tiles
            && capture.window_open()
            && !capture.complete()
            && ((allow_first_when_tight && !any) || encoder.can_fit_passes(4))
        {
            let Some(step) = self.step_native_rasters(capture, encoder, max_tiles - encoded)? else {
                break;
            };
            any = true;
            encoded += step;
        }
        Ok((any, encoded))
    }

    pub(crate) fn stamp_display_demand(&self) -> Option<frame_demand::Outstanding> {
        use frame_demand::{
            Input,
            Outstanding::{Blocked, Runnable},
        };
        if self.wash_work.is_some() {
            return None;
        }
        let blocked_preparation = || {
            self.held_frame
                .as_ref()
                .and_then(|wait| wait.demand(self))
                .filter(|demand| matches!(demand, Blocked(_)))
                .or_else(|| self.restore_preparation().filter(|demand| matches!(demand, Blocked(_))))
        };
        if self.stamp.display_dirty() {
            return blocked_preparation().or(Some(Runnable));
        }
        let pending = self.settling.as_ref().filter(|pending| {
            pending.frame.stamp_publication.is_some() && pending.frame.previews.is_empty()
        })?;
        if self.retouch.as_ref().is_some_and(|s| s.heal_pending()) {
            return None;
        }
        if let Some(blocked) = blocked_preparation() {
            return Some(blocked);
        }
        let demand = if self.artwork_frame.as_ref().is_none_or(|frame| frame.view != pending.view) {
            Runnable
        } else {
            self.scale_display.as_ref().and_then(|cache| cache.stale_view_demand(self, pending.view))?
        };
        if demand == Runnable && !self.frame_pace.idle_budget_ready() {
            if let Some(wake) = &self.preparation_wake {
                self.device.on_next_completion(wake);
            }
            return Some(Blocked(Input::Gpu));
        }
        Some(demand)
    }

    pub(crate) fn stamp_display_turn_demand(&self) -> Option<frame_demand::Outstanding> {
        use frame_demand::{
            Input,
            Outstanding::{Blocked, Runnable},
        };
        self.settling.as_ref()?;
        self.stamp_display_demand().filter(|demand| match demand {
            Runnable | Blocked(Input::Gpu) => true,
            Blocked(Input::Decode | Input::Compile) => !self.stamp.merge_pending(),
            Blocked(_) => false,
        })
    }

    fn stamp_display_owns_turn(&self) -> bool {
        self.stamp_display_turn_demand().is_some()
    }

    fn stamp_display_runnable(&self) -> bool {
        matches!(self.stamp_display_demand(), Some(frame_demand::Outstanding::Runnable))
    }

    fn can_finish_stamp_settlement(
        &self,
        pending: &artwork::PendingFrame,
        view: Option<layer_render::ViewState>
    ) -> bool {
        !self.stamp.merge_pending()
            && pending.capture.as_ref().is_none_or(|c| c.complete() && c.outputs_empty())
            && pending.frame.previews.is_empty()
            && !self.stamp.display_dirty()
            && !self.stamp.has_hidden_display()
            && view.map_or(pending.frame.stamp_publication.is_some(), |v| {
                pending.capture.is_none()
                    && pending.frame.commit_rasters
                    && pending.owned_published()
                    && pending.frame.stamp_publication.as_ref().is_none_or(|(_, r)| r.try_data().is_some())
                    && self.artwork_frame.as_ref().is_some_and(|f| f.view == v)
                    && self.transform_damage.is_empty()
                    && self.document_damage.is_empty()
                    && !self.scale_display.as_ref().is_some_and(|cache| cache.stale_cells_demand(self).is_some())
            })
    }
    fn reject_stamp_merge(
        &mut self,
        pending: artwork::PendingFrame,
        view: layer_render::ViewState,
        turn: web_time::Instant,
        reason: String,
        retire_worker: bool,
    ) -> Result<(), GpuRasterError> {
        let frame = pending.frame.clone();
        self.fail_stamp_merge(&reason, frame.stamp_publication.as_ref().map(|(_, r)| r));
        pending.disarm();
        if retire_worker {
            self.retire_failed_raster_worker();
        }
        match self.submit_frame(frame.display_only(self.document_extent, view), None, true, turn) {
            Ok(()) => Ok(()),
            Err(error) if error.is_preparation_pending() => {
                self.stamp.mark_display_dirty();
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    fn finish_urgent_stamp_settlement(
        &mut self,
        mut pending: artwork::PendingFrame,
    ) -> Result<(), GpuRasterError> {
        if let Some(native) = pending.capture.take().map(|capture| capture.frame) {
            self.finish_native_rasters(native, true)?;
        }
        self.release_unused_retouch();
        self.refresh_storage_metrics();
        self.compose_ink(false);
        Ok(())
    }

    fn redraw_stamp_display(&mut self, view: layer_render::ViewState) -> Result<(), GpuRasterError> {
        if !self.stamp_display_runnable() {
            return Ok(());
        }
        let Some(frame) = self.settling.as_ref().map(|p| p.frame.clone()) else {
            return Ok(());
        };
        let packet = frame.display_only(self.document_extent, view);
        match self.submit_frame(packet, None, true, web_time::Instant::now()) {
            Ok(()) => Ok(()),
            Err(error) if error.is_preparation_pending() => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn redraw_dirty_stamp_display(&mut self, view: layer_render::ViewState) -> Result<(), GpuRasterError> {
        if self.stamp.display_dirty() {
            self.redraw_stamp_display(view)
        } else {
            Ok(())
        }
    }

    fn settle_pending(&mut self, view: layer_render::ViewState) -> Result<(), GpuRasterError> {
        let turn = web_time::Instant::now();
        let Some(pending) = self.settling.as_mut() else { return Ok(()); };
        let moving = std::mem::replace(&mut pending.view, view) != view;
        let defer_for_motion = moving && pending.frame.stamp_publication.is_none();
        if self.stamp_display_owns_turn() {
            return self.redraw_stamp_display(view);
        }
        if defer_for_motion || !self.settling_ready() {
            return self.redraw_dirty_stamp_display(view);
        }
        let Some(mut pending) = self.settling.take() else { return Ok(()); };
        let healing = self.retouch.as_ref().is_some_and(|s| s.heal_pending());
        let stamp_merging = self.stamp.merge_pending();
        if !healing && stamp_merging && let Some(failure) = self.stamp_merge_backing_failure() {
            let reason = failure.to_string();
            if failure.stopped() || self.device.loss().error().is_some() {
                self.fail_stamp_merge(&reason, pending.frame.stamp_publication.as_ref().map(|(_, r)| r));
                pending.disarm();
                return Err(GpuRasterError::Effect(reason));
            }
            return self.reject_stamp_merge(pending, view, turn, reason, true);
        }
        if !healing && stamp_merging && let Some(reason) = self.stamp_merge_source_failure() {
            return self.reject_stamp_merge(pending, view, turn, reason, false);
        }
        let private_pub = pending.frame.stamp_publication.clone();
        let private_ref = private_pub.as_ref().map(|(t, r)| (*t, r));
        if !healing && !stamp_merging && pending.capture.is_none() {
            pending.capture=match self.prepare_native_rasters_with_admission(pending.frame.scene.view(),private_ref,None,Some(&mut pending.native_admission)) {
                Ok(capture)=>capture,
                Err(error) if error.is_preparation_pending()=>{self.settling=Some(pending);return self.redraw_dirty_stamp_display(view);},
                Err(error)=>return Err(error),
            };
        }
        let work = healing || stamp_merging || pending.capture.as_ref().is_some_and(|capture| !capture.complete());
        if healing { self.record_restore_uploads(|r, encoder| r.drain_image_decodes(encoder))?; }
        if !healing && !stamp_merging && let Some(capture) = &mut pending.capture {
            match self.admit_native_window(capture) {
                Err(error) if error.is_preparation_pending() => { self.settling = Some(pending); return self.redraw_dirty_stamp_display(view); },
                result => result?,
            }
        }
        if work {
            let earlier = self.device.latest_completion(&self.queue);
            let reserve = if healing { Some((frame_pace::FinishKind::Heal, 1)) }
                else if stamp_merging { let n = self.stamp.merging_remaining_pages(); (n > 0).then_some((frame_pace::FinishKind::StampMerge, n)) }
                else { pending.capture.as_ref().map(raster::native_edit::NativeJob::remaining_tiles).filter(|&n| n > 0).map(|n| (frame_pace::FinishKind::NativeCapture, n)) };
            let guard = match reserve {
                Some((kind, n)) => match self.frame_pace.reserve_finish(kind, n, n) {
                    Some(guard) => Some(guard),
                    None => { self.settling = Some(pending); return self.redraw_dirty_stamp_display(view); }
                },
                None => None,
            };
            let max_units = guard.as_ref().map_or(1, frame_pace::FinishGuard::units);
            let mut encoder = submission::CommandEncoder::new(&self.device, &wgpu::CommandEncoderDescriptor { label: Some("healing settle") });
            self.telemetry.begin(&self.device, &self.queue, encoder.diagnostics(), self.metrics.submissions);
            let (stepped, actual_units) = if healing {
                let mut sources = self.retouch_sources();
                let result = sources.step_heal(self, &mut encoder);
                self.retouch = Some(sources);
                match result {
                    Err(error) if error.is_preparation_pending()=>{self.settling=Some(pending);return Ok(());},
                    result=>{ let s = result?; (s, usize::from(s)) }
                }
            } else if stamp_merging {
                match self.step_stamp_merge_pages(&mut encoder, max_units) {
                    Ok(step) => (step.stepped, step.pages),
                    Err(error) if error.is_preparation_pending() => {
                        self.settling = Some(pending);
                        return self.redraw_dirty_stamp_display(view);
                    }
                    Err(GpuRasterError::Color(reason)) if self.stamp_merge_source_failure().is_some() => {
                        return self.reject_stamp_merge(pending, view, turn, reason, false);
                    }
                    Err(error) => {
                        self.stamp.cancel_merge();
                        return Err(error);
                    }
                }
            } else if let Some(capture) = &mut pending.capture {
                self.step_native_capture_window(capture, &mut encoder, true, max_units)?
            } else { (false, 0) };
            self.telemetry.end(encoder.diagnostics());
            if !stepped {
                self.settling = Some(pending);
                return self.redraw_dirty_stamp_display(view);
            }
            self.apply_frame_grants(&mut encoder);
            self.uploads.finish(&encoder);
            self.metrics.command_passes += encoder.pass_count();
            let ready_commit = !healing
                && !self.stamp.merge_pending()
                && pending.capture.as_ref().is_none_or(|capture| capture.complete())
                && pending.frame.stamp_publication.is_some();
            if let Some(mut guard) = guard && (actual_units > 0 || encoder.has_work()) {
                guard.adjust(actual_units.max(1), actual_units > 0);
                frame_pace::FramePace::attach_finish(guard, &encoder, earlier, web_time::Instant::now());
            }
            self.last_submission = Some(encoder.submit(&self.queue).ok_or_else(|| GpuRasterError::WaitFailed("GPU device service retired".into()))?);
            self.telemetry.submitted(&self.queue);
            if !healing && !stamp_merging && let Some(capture) = &mut pending.capture {
                self.flush_native_window(capture)?;
            }
            let ready_commit = ready_commit && pending.capture.as_ref().is_none_or(|capture| capture.outputs_empty());
            self.reconcile_stamp_frame();
            if !healing && self.can_finish_stamp_settlement(&pending, Some(view)) {
                return self.finish_urgent_stamp_settlement(pending);
            }
            self.settling = Some(pending);
            if ready_commit && self.prepare_settlement(view) {
                let Some(mut pending) = self.settling.take() else { return Ok(()); };
                let frame = pending.frame.clone();
                let native = pending.capture.take().map(|capture| capture.frame);
                let held_preview = self.transform_preview.take();
                let result = self.submit_frame(frame.settlement(self.document_extent, view, native.is_none()), native, true, turn);
                self.transform_preview = held_preview;
                debug_assert!(!result.as_ref().is_err_and(GpuRasterError::is_preparation_pending), "a ready settlement must not defer preparation during submission");
                result?;
                self.release_unused_retouch();
            } else {
                self.redraw_dirty_stamp_display(view)?;
            }
        } else {
            if !healing && self.can_finish_stamp_settlement(&pending, Some(view)) {
                return self.finish_urgent_stamp_settlement(pending);
            }
            self.settling = Some(pending);
            if !self.prepare_settlement(view) { return self.redraw_dirty_stamp_display(view); }
            let Some(mut pending) = self.settling.take() else { return Ok(()); };
            let frame = pending.frame.clone();
            let native = pending.capture.take().map(|capture| capture.frame);
            let held_preview = self.transform_preview.take();
            let result = self.submit_frame(frame.settlement(self.document_extent, view, native.is_none()), native, true, turn);
            self.transform_preview = held_preview;
            debug_assert!(!result.as_ref().is_err_and(GpuRasterError::is_preparation_pending), "a ready settlement must not defer preparation during submission");
            result?;
            self.release_unused_retouch();
        }
        Ok(())
    }
    fn prepare_settlement(&mut self, view: layer_render::ViewState) -> bool {
        let Some(pending) = &self.settling else { return false; };
        let (frame, operation, composite_all, extent) = (pending.frame.clone(), pending.operation, pending.capture.is_none(), self.document_extent);
        let ready = self.ready_for(frame.settlement(extent, view, composite_all), None, true);
        if !self.lane_exhausted() { return ready; }
        if frame.previews.is_empty() || !self.lane_refuses(operation) { return false; }
        self.take_lane_failure(operation);
        let deferred = Arc::new(frame.without_previews());
        if let Some(pending) = &mut self.settling { pending.frame = deferred.clone(); }
        self.ready_for(deferred.settlement(extent, view, composite_all), None, true) && !self.lane_exhausted()
    }
    pub(crate) fn raster_dependencies_ready(&mut self, packet: FramePacket<'_>, preview: Option<&layer_render::TransformPreview>) -> bool {
        self.ready_for(packet, preview, false)
    }
    fn ready_for(&mut self, packet: FramePacket<'_>, preview: Option<&layer_render::TransformPreview>, settling: bool) -> bool {
        self.activate_presentation(packet.scene);
        source_access::fail_orphaned_roots(packet.scene);
        if self.retained_transition_frame(packet, preview) { return true; }
        if preview.is_some_and(|preview| !preview.has_unique_targets() || preview.targets.iter().any(|entry| entry.transform.validate().is_err())) { return true; }
        let installed = preview.map(|preview| self.transform_preview.replace(preview.clone()));
        self.wet_plan = self.plan_wet(packet, settling);
        self.register_tiled_sources(packet.scene);
        if let Some(display) = self.scale_display.as_mut() {
            display.release_ending_stamp_contact_inputs(packet, &self.source_tiles.borrow(), &self.device, &self.queue);
        }
        self.begin_frame_memory(packet);
        if self.bake_preflight.as_ref().is_some_and(|state|!state.matches(packet,self.document_color())) {self.bake_preflight=None;}
        if self.fill_edges_preflight.as_ref().is_some_and(|state|!state.matches(packet,self.document_color())) {self.fill_edges_preflight=None;}
        let mut required = compile::Needs::default();
        self.transforms.as_ref().unwrap().require_frame(self, packet, preview, &mut required);
        if let Some(native)=&self.native_edit {
            required.compute.extend(native.required_pipelines(self.document_color.depth).cloned());
        }
        if packet.scene.targets().any(SourceTarget::is_coverage) {
            required.render.push(self.layer_masks.initialize.clone());
            required.compute.extend(self.selection_clip.pipelines().into_iter().cloned());
        }
        if let Some(fill)=&self.fill_preview {
            required.render.extend(fill.operations.iter().map(|operation|self.scene_pipelines.pipeline[scene::operation_pipeline(&operation.kind).unwrap_or(0)].clone())
                .chain([self.layer_masks.initialize.clone()]));
            required.compute.extend(self.selection_clip.pipelines().into_iter().cloned());
        }
        if let Some(preview)=preview.filter(|_|!self.snapshot_worker) && let Ok(Some(request))=self.reduced_transform_request(packet) {
            required.render.extend(self.transform_preview_pipelines(packet,preview,request).cloned());
        }
        let compiled=required.require(&self.compilation,startup::BRUSH)
            & self.compilation.require(self.scene_pipelines.for_scene(self,packet.scene,packet.dab_batches), startup::DOCUMENT)
            & self.compilation.require(self.scene_scale_recipes(packet.scene).chain([&self.scene_pipelines.fold.pipeline]), startup::DOCUMENT);
        let prepared=compiled && self.startup.as_ref().is_none_or(|s| s.document.ready() && s.current.ready());
        let held=if !compiled {
            required.render.extend(self.scene_pipelines.for_scene(self,packet.scene,packet.dab_batches).cloned());
            required.compute.extend(self.scene_scale_recipes(packet.scene).chain([&self.scene_pipelines.fold.pipeline]).cloned());
            Some(frame_demand::UnitWait::input(frame_demand::Producer::Compile(Arc::new(required))))
        } else if prepared {self.brush_batches_wait(packet).or_else(|| self.watercolor_wait(packet))} else {None};
        let ready=prepared && held.is_none()
            && self.reserve_wet() && self.prepare_raster_restores(packet) && self.bake_analyses_ready(packet) && self.retouch_analyses_ready(packet) && self.retouch_references_ready(packet)
            && self.bake_vectors_ready(packet) && self.prepare_bakes(packet) && self.prepare_fill_edges(packet) && self.prepare_operation_masks(packet) && self.prepare_transform_cancel(packet) && self.prepare_transform_preview(packet,preview);
        let ready=ready || self.lane_exhausted();
        self.held_frame=held.filter(|_|!ready);
        if !ready {self.upload_window_open(residency::Class::Visible);}
        if let Some(installed) = installed { self.transform_preview = installed; }
        ready
    }
    fn empty_artwork_frame(&self, packet: FramePacket<'_>, preview: Option<&layer_render::TransformPreview>) -> bool {
        packet.commit_rasters && !packet.composite_all && !packet.reset_layers && packet.restore_rasters.is_empty()
            && packet.dabs.is_empty() && packet.dab_batches.is_empty() && packet.stamp_publication.is_none()
            && !self.stamp_display_runnable()
            && preview.is_none() && self.transform_preview.is_none()
            && self.fill_preview.as_ref().map(layer_render::FillPreview::key)==self.fill_preview_drawn()
            && self.transform_damage.is_empty()
            && self.moving_layer.is_none() && self.moving_pixels.is_empty()
            && self.vector_preview.as_ref().map(|p| (p.owner, p.revision)) == self.vector_preview_shown.map(|(owner, revision, _)| (owner, revision))
            && self.requested_motion() == self.drawn_motion()
            && !self.vector_selection_changed
            && self.artwork_frame.as_ref().is_some_and(|frame| frame.view == packet.view && frame.inspect_mask == packet.inspect_mask && frame.same_artwork(packet))
            && !self.wet.writing()
    }
    fn fill_preview_lease(&self,fill:&layer_render::FillPreview)->watercolor::Lease {
        self.wet.lease(std::iter::once(fill.target).chain(fill.operations.iter().flat_map(scene::fill_edges::line_reads)))
    }
    fn fill_preview_drawn(&self)->Option<(u64,u64,SourceTarget)> {
        self.fill_preview_shown.as_ref().filter(|(_,receipt)|!receipt.discarded()).map(|(key,_)|*key)
    }
    fn retained_transition_frame(&self, packet: FramePacket<'_>, preview: Option<&layer_render::TransformPreview>) -> bool {
        self.settling.is_none() && (self.canvas_transition.drawing.is_some() || self.tab_switch_fading) && self.presentation.showing && (self.presentation.navigator || !self.navigator.is_visible()) && !self.analysis_dirty
            && self.empty_artwork_frame(packet, preview)
            && self.document_damage.is_empty()
    }
    fn clear_preview_stamps(&mut self) {
        self.preview_producer = None;
        for layer in self.preview_layers.values() {
            for page in &layer.pages {page.primary.set_preview(None);if let Some(secondary)=&page.secondary {secondary.set_preview(None);}}
        }
    }
    fn submit_frame(&mut self, packet: FramePacket<'_>, native_commit: Option<raster::native_edit::NativeFrame>, settling: bool, begun: web_time::Instant)
        -> Result<(), GpuRasterError> {
        self.submit_frame_at(packet, native_commit, settling, begun, web_time::Instant::now())
    }
    fn submit_frame_at(&mut self, packet: FramePacket<'_>, native_commit: Option<raster::native_edit::NativeFrame>, settling: bool, begun: web_time::Instant, now: web_time::Instant)
        -> Result<(), GpuRasterError> {
        let resident = self.resident_roots(packet);
        let packet = resident.packet(packet);
        self.frame_pace.start(&self.device, &self.queue);
        self.activate_presentation(packet.scene);
        if let Err(error) = self.prepare_moving_projection(packet) {
            self.stamp.clear_contact_tip_reservation();
            self.release_stamp_reservation();
            self.pooled_contact_plan = None;
            return Err(error);
        }
        let revision = self.composite_revision;
        let submitted = self.metrics.submissions;
        let navigator_revision = self.navigator.revision;
        let had_settling = self.settling.is_some();
        let result = self.submit_frame_inner(packet, native_commit, false, settling, begun, now);
        self.stamp.clear_approved_preview();
        self.reconcile_stamp_frame();
        if result.is_err() || self.metrics.submissions == submitted {
            self.stamp.clear_contact_tip_reservation();
        }
        if self.wash_work.is_none() { self.abandon_wet(); }
        self.wet_plan = Default::default();
        self.wet_growth_reservation = None;
        if let Some(reservation) = self.wet_reservation.take() { self.commit_raster_working(reservation); }
        self.release_stamp_reservation();
        if (result.is_err() || self.metrics.submissions == submitted) && !had_settling && self.wash_work.is_none()
            && let Some(pending) = self.settling.take()
        {
            if !result.as_ref().is_err_and(GpuRasterError::is_preparation_pending) {
                let message = result.as_ref().err().map_or_else(
                    || "Native raster frame was abandoned".into(),
                    ToString::to_string,
                );
                pending.stop(&message);
            }
            pending.disarm();
        }
        self.release_original_room();
        self.end_frame_memory();
        self.fit_grants();
        self.brush_inputs=None;
        self.pooled_contact_plan=None;
        if let Some(scene)=&mut self.scene {scene.release_operation_scratch();}
        if let Err(error)=result {
            self.frame_ink = Default::default();
            self.clear_preview_stamps();
            return Err(error);
        }
        self.release_presentation(Self::frame_preparation_pending);
        if matches!(packet.scene.scope(), None | Some(layer_core::SceneScope::All)) {
            let scene = Some((packet.scene.owner(), packet.scene.revision()));
            let published_picture = self.composite_revision != revision && self.has_presentable_frame()
                || self.scale_display.as_ref().and_then(scene::scale::Cache::content_revision) == scene;
            let page = self.presentation_page(Some(packet.view));
            let (covers_view, page_whole) = page.as_ref().map_or((false, false), |p| (p.covers_view(), p.is_whole()));
            let settled = !self.scale_display.as_ref().is_some_and(|cache| cache.has_pending_work(self));
            if !self.presentation.showing
                && (published_picture && (covers_view || settled)
                    || self.presentation.published && settled && self.has_presentable_frame())
            {
                self.presentation.showing = true;
            }
            if published_picture {
                self.presentation.published = true;
            }
            self.presentation.whole = self.presentation.showing && page_whole;
            if self.presentation.showing && !self.presentation.navigator
                && (self.navigator.revision != navigator_revision || self.navigator.content_revision() == scene) {
                self.presentation.navigator = true;
            }
        }
        Ok(())
    }

    fn release_presentation(&mut self, preparation_pending: impl FnOnce(&Self) -> bool) {
        if self.presentable_revision == self.composite_revision { return; }
        let now = web_time::Instant::now();
        let recent = self.presentation_released.is_some_and(|released| now.saturating_duration_since(released) < frame_pace::SETTLE_PRESENTATION);
        if self.background_frame && recent && preparation_pending(self) { return; }
        self.presentable_revision = self.composite_revision;
        self.presentation_released = Some(now);
    }
    fn publish(&mut self, damage: PixelRect) {
        self.composite_revision = self.composite_revision.wrapping_add(1);
        self.composite_damage[(self.composite_revision % PUBLISHED_REVISIONS as u64) as usize] = damage;
    }
    pub(crate) fn composite_damage_since(&self, revision: u64) -> Option<PixelRect> {
        let count = self.composite_revision.wrapping_sub(revision);
        (count <= PUBLISHED_REVISIONS as u64).then(|| (0..count).fold(PixelRect::EMPTY, |damage, back|
            damage.union(self.composite_damage[(self.composite_revision.wrapping_sub(back) % PUBLISHED_REVISIONS as u64) as usize])))
    }
    pub(crate) fn presentation_due(&self) -> Option<web_time::Instant> {
        (self.presentable_revision != self.composite_revision)
            .then(|| self.presentation_released.map_or_else(web_time::Instant::now, |released| released + frame_pace::SETTLE_PRESENTATION))
    }
    fn submitted(&mut self, packet: FramePacket<'_>) {
        self.drawn.record(packet);
        self.accept_wet();
    }
    fn submit_observed(&mut self, encoder: submission::CommandEncoder, begun: web_time::Instant, timed: Option<u64>) -> Result<wgpu::SubmissionIndex, GpuRasterError> {
        let timing = match timed {
            Some(frame) => watercolor::Timing::Awaiting(frame),
            None if self.telemetry.supported => watercolor::Timing::Absent,
            None => {
                let done = Arc::new(std::sync::OnceLock::new());
                let stamp = done.clone();
                encoder.on_submitted_work_done(move || { let _ = stamp.set(web_time::Instant::now()); });
                watercolor::Timing::Completion(done)
            }
        };
        let submission = encoder.submit(&self.queue).ok_or_else(|| GpuRasterError::WaitFailed("GPU device service retired".into()))?;
        self.wet.submitted_frame(begun, timing);
        Ok(submission)
    }
    fn submit_frame_inner(&mut self, packet: FramePacket<'_>, settled_commit: Option<raster::native_edit::NativeFrame>, bypassed: bool, settling: bool, begun: web_time::Instant, frame_start: web_time::Instant) -> Result<(), GpuRasterError> {
        let ends = |batch: &DabBatch| batch.kind == DabBatchKind::Persistent && uses_stamp_storage_batch(batch) && batch.stroke_end;
        if packet.dab_batches.iter().position(ends).is_some_and(|end| packet.dab_batches[end + 1..].iter().any(|batch| batch.kind != DabBatchKind::Preview)) {
            return Err(GpuRasterError::Invariant("a packet ends at its finished stamp stroke"));
        }
        self.live_preserved_target = None;
        self.begin_wet(packet, settling);
        self.background_frame = false;
        #[cfg(test)]
        let artwork_revision_before=self.artwork_revision;
        let mut restore_failure = self.take_restore_failure();
        if let Some((_, pub_rev)) = packet.stamp_publication
            && let Some(error) = restore_failure.take_if(|e| matches!(e, GpuRasterError::Color(_)))
        {
            if pub_rev.try_data().is_none() {
                let _ = pub_rev.publish(Err(error.to_string()));
            }
            self.stamp.cancel_all();
            self.retire_restore();
            let redraw = FramePacket {
                dabs: &[],
                dab_batches: &[],
                restore_rasters: &[],
                stamp_publication: None,
                ..packet
            };
            return match self.submit_frame_inner(redraw, None, bypassed, settling, begun, frame_start) {
                Ok(()) => Ok(()),
                Err(err) if err.is_preparation_pending() => {
                    self.stamp.mark_display_dirty();
                    Ok(())
                }
                Err(err) => Err(err),
            };
        }
        if let Some(error)=self.take_bake_failure().or_else(||self.take_fill_edges_failure()).or(restore_failure).or_else(||self.wet_plan.failure.take()) {
            if matches!(error, GpuRasterError::WholeDrawingFilter { .. }) { self.filter_refusals += 1; }
            return Err(error);
        }
        let packet = FramePacket { inspect_mask: if self.clipping_preview.iter().any(|enabled| *enabled) { None } else { packet.inspect_mask }, ..packet };
        let retained_transition = self.retained_transition_frame(packet, self.transform_preview.as_ref());
        let analysis_dirty = std::mem::take(&mut self.analysis_dirty);
        let packet = FramePacket {composite_all: packet.composite_all || analysis_dirty, ..packet};
        if packet.document_extent.iter().any(|n| *n > layer_core::MAX_EXTENT) {
            return Err(GpuRasterError::ExtentUnsupported);
        }
        if settled_commit.is_none() && (retained_transition
            || !self.background_ready.load(std::sync::atomic::Ordering::Acquire) && !self.navigator.pending() && !matches!(scene::scale::Floor::demand(self), Some(frame_demand::Outstanding::Runnable))
            && !self.moving_images_pending()
            && !self.objects_outstanding()
            && !self.scale_display.as_ref().is_some_and(scene::scale::Cache::approximating)
            && self.document_damage.is_empty()
            && self.empty_artwork_frame(packet, self.transform_preview.as_ref()))
        {
            self.compose_ink(false);
            return self.prepare_selection_previews(packet);
        }
        self.update_paper_lighting(packet.scene)?;
        let display_request = scene::scale::request(self, packet)?;
        let mut trace_phase = performance_trace::Span::new(c"capy.prepare");
        if self.native_edit.is_some() {
            // Reject unsupported global dependencies before clearing/restoring
            // paint, allocating the composite, or submitting any part of a frame.
            let resident = self.scale_display.as_ref().map_or(0, |c| c.resident_bytes());
            let mut admitted = scene::Scene::window_plan(packet.scene, packet.document_extent, self.image_pixel_budget(resident), self.device.limits().max_texture_dimension_2d,self.scene.as_deref());
            if resident > 0 && admitted.is_err() {
                admitted = scene::Scene::window_plan(packet.scene, packet.document_extent, self.image_pixel_budget(0), self.device.limits().max_texture_dimension_2d,self.scene.as_deref());
            }
            if let Err(error @ GpuRasterError::WholeDrawingFilter { .. }) = admitted {
                let skipped = (packet.scene.owner(), scene::Scene::whole_drawing_filters(packet.scene));
                if skipped.1.is_empty() { return Err(error); }
                let mut bypass = packet.scene.snapshot();
                for handle in &skipped.1 { bypass.artwork.occurrences.get_mut(*handle).ok_or(GpuRasterError::Invariant("a skipped filter has no occurrence"))?.visible = false; }
                if self.skipped_filters != skipped { self.skipped_filters = skipped; self.filter_skips += 1; }
                return self.submit_frame_inner(FramePacket { scene: bypass.view(), ..packet }, settled_commit, true, settling, begun, frame_start);
            }
            admitted?;
            if !bypassed { self.skipped_filters.1.clear(); }
        }
        if source_access::placed_targets(packet.scene).any(|t| packet.scene.paint_base(t).is_some()) {
            // Source-backed photos own no paint initially. Prepare their bounded
            // capture spare pool during loading, before the first stroke needs it.
            self.prepare_source_backing()?;
        }

        let object_damage = (!analysis_dirty && !packet.reset_layers && packet.restore_rasters.is_empty()
            && packet.dabs.is_empty() && packet.dab_batches.is_empty()).then(|| {
            let old = self.artwork_frame.as_ref()?;
            if !old.same_evaluation(packet) { return None; }
            scene::Scene::object_edit_damage(old.scene.view().with_scope(&old.scope), packet.scene, packet.document_extent)
        }).flatten();
        if let Some(damage) = &object_damage { self.document_damage.extend(damage.regions.iter().copied()); }
        let shown = self.vector_preview.as_ref().map(|p| (p.owner, p.revision, scene::preview_bounds(packet.scene, p)));
        let preview_changed = shown.map(|(o, r, _)| (o, r)) != self.vector_preview_shown.map(|(o, r, _)| (o, r));
        if preview_changed {
            for bounds in scene::preview_damage(packet.scene, self.vector_preview_drawn.as_ref(), self.vector_preview.as_ref()) {
                let rect = bounds.in_frame(packet.document_extent);
                if !rect.is_empty() { self.document_damage.push(rect); }
            }
            self.vector_preview_shown = shown;
            self.vector_preview_drawn = self.vector_preview.clone();
        }
        let requested = self.requested_motion();
        let requested_layer = requested.as_ref().and_then(|(motion, _)| {
            Some((packet.scene.vector_layer(motion.owner)?, packet.scene.occurrence_offset64(motion.owner).map(|v| v as i64)))
        });
        let same_layer = requested_layer.zip(self.vector_motion_layer.as_ref())
            .is_some_and(|((layer, at), (old, old_at))| layer.same_root(old) && at == *old_at);
        let motion_changed = requested != self.drawn_motion() || (requested.is_some() && !same_layer);
        if motion_changed {
            let (motion, edit) = requested.map_or((None, None), |(motion, edit)| (Some(motion), edit));
            let same = |a: &layer_render::VectorMotion, owner: OccurrenceHandle, items: &Arc<std::collections::BTreeSet<layer_core::authored::vector::ItemId>>| a.owner == owner && Arc::ptr_eq(&a.items, items);
            let layer = requested_layer.map(|(layer, _)| layer);
            let continued = |motion: &layer_render::VectorMotion| self.vector_motion_drawn.as_ref().filter(|(old, _)| same_layer && same(old, motion.owner, &motion.items));
            let ids = |edit: &Option<scene::MotionEdit>| edit.as_ref().map(|edit| edit.paths().iter().map(|path| path.id).collect::<Vec<_>>());
            let same_paths = ids(&edit) == ids(&self.vector_motion_edit_drawn);
            let rebuilt = motion.as_ref().and_then(|motion| match continued(motion) {
                Some(_) if same_paths => self.vector_motion_rebuilt.clone(),
                _ => scene::motion_needs_rebuild(packet.scene, motion.owner, &motion.items, edit.as_ref())
                    .then(|| scene::RebuiltMotion::at_rest(packet.scene, motion)).flatten(),
            }?.following(packet.scene, motion, edit.as_ref()));
            let drawn = motion.as_ref().map(|motion| {
                let bounds = match &rebuilt {
                    Some(rebuilt) => rebuilt.bounds(packet.scene, motion.owner, edit.as_ref()),
                    None => continued(motion).map(|(_, bounds)| *bounds)
                        .or_else(|| self.vector_prepared.as_ref().filter(|((_, (owner, items), _), root, at)| {
                            same(motion, *owner, &items.0)
                                && layer.is_some_and(|layer| root.same_root(layer))
                                && *at == packet.scene.occurrence_offset64(motion.owner)
                        }).map(|((_, _, bounds), ..)| *bounds))
                        .unwrap_or_else(|| scene::motion_bounds(packet.scene, motion.owner, &motion.items))
                        .union(edit.as_ref().map_or(DocRect::default(), |edit| scene::replaced_bounds(packet.scene, motion.owner, edit.paths()))),
                };
                (motion.clone(), bounds)
            });
            let split = drawn.as_ref().and_then(|(motion, _)| scene::motion_split(packet.scene, motion.owner));
            let moved = |drawn: &Option<(layer_render::VectorMotion, DocRect)>, presented: bool, is_rebuild: bool| drawn.iter().filter(move |_| !presented)
                .map(|(motion, bounds)| (if is_rebuild { *bounds } else { scene::moved_bounds(motion.transform, *bounds) }).expand(64)).collect::<Vec<_>>();
            for bounds in moved(&self.vector_motion_drawn, self.vector_motion_split.is_some(), self.vector_motion_rebuilt.is_some())
                .into_iter()
                .chain(moved(&drawn, split.is_some(), rebuilt.is_some()))
            {
                let rect = bounds.in_frame(packet.document_extent);
                if !rect.is_empty() { self.document_damage.push(rect); }
            }
            self.vector_motion_drawn = drawn;
            self.vector_motion_edit_drawn = edit;
            self.vector_motion_split = split;
            self.vector_motion_layer = requested_layer.map(|(layer, at)| (layer.clone(), at));
            self.vector_motion_rebuilt = rebuilt;
        }
        let prepared = self.vector_selection.as_ref().filter(|_| self.vector_motion_drawn.is_none())
            .and_then(|selection| scene::prepared(packet.scene, selection, self.vector_prepared.as_ref()));
        let key = |prepared: &Option<(scene::Prepared, layer_core::authored::vector::VectorObject, [f64; 2])>| prepared.as_ref().map(|((_, moving, bounds), ..)| (moving.clone(), *bounds));
        let prepared_changed = key(&prepared) != key(&self.vector_prepared);
        self.vector_prepared = prepared;
        self.vector_selection_changed = false;
        let packet = FramePacket { composite_all: packet.composite_all && object_damage.is_none(), ..packet };
        self.metrics.frame_composited_pages.clear();
        if let Some(t) = &mut self.transforms {
            t.begin_frame();
        }
        let started = self.telemetry.enabled.then(web_time::Instant::now);
        let mut cpu_phases = [0.; 6];
        self.metrics.frame_cpu_ms = [0.; 6];
        self.metrics.material_cpu_ms = [0.; 5];
        if let Some(scene) = &mut self.scene {
            scene.effect_passes = 0;
        }
        let requested_view = packet.view;
        let motion = self.motion(packet);
        let yield_draw = if !settling && !motion && packet.dab_batches.is_empty() && packet.dabs.is_empty() { self.yield_draw } else { 0 };
        let mut work = scene::Scene::begin_paced(motion, self.frame_pace.begin(motion)).with_yield(yield_draw, self.yield_cutoff.clone());
        if let Some(scene) = &mut self.scene {
            scene.begin_frame();
            scene.begin_vector_frame();
        }
        let original_batches = packet.dab_batches;
        let inert = |b: &DabBatch| layer_masks::MaskRenderer::is_mask(packet.scene, b.target) || watercolor::simulated(b);
        let filtered: std::borrow::Cow<'_, [DabBatch]> = if original_batches.iter().any(inert)
        {
            std::borrow::Cow::Owned(
                original_batches
                    .iter()
                    .map(|b| {
                        let mut b = b.clone();
                        if inert(&b) {
                            b.dab_count = 0;
                        }
                        b
                    })
                    .collect(),
            )
        } else {
            std::borrow::Cow::Borrowed(original_batches)
        };
        let packet = FramePacket {
            dab_batches: &filtered,
            ..packet
        };
        self.validate_and_prepare_brush_resources(packet.dab_batches)?;
        let blending_changed = std::mem::replace(&mut self.blend_space, packet.blend_space) != packet.blend_space;
        let stamp_display_dirty = self.stamp.display_dirty();
        let same_artwork = !self.stamp.has_preview()
            && !stamp_display_dirty
            && self.artwork_frame.as_ref().is_some_and(|frame| frame.same_artwork(packet));
        let same_preview = !stamp_display_dirty
            && packet.commit_rasters
            && !packet.reset_layers
            && packet.restore_rasters.is_empty()
            && settled_commit.is_none()
            && self
                .artwork_frame
                .as_ref()
                .is_some_and(|frame| frame.same_preview(packet));
        let reusable_preview = same_preview
            && self.preview_producer.as_ref().is_some_and(submission::Submission::submitted)
            && packet.dab_batches.iter().all(|batch| dry_material::dry_flow(&batch.style) && pointwise(&batch.style));
        let same_frame = same_artwork || reusable_preview;
        let unchanged = !preview_changed
            && !motion_changed
            && !prepared_changed
            && same_frame
            && !(self.transform_sources.is_some() && self.transform_preview.is_some());
        let resized = self.ensure_document_metadata(packet.document_extent, packet.scene)?;
        let display_rebuilt = if packet.commit_rasters {
            let previous = self.scale_display.take();
            let (cache, rebuilt) = scene::scale::Cache::select(previous, self, packet, display_request);
            self.scale_display = Some(cache);
            rebuilt
        } else { false };
        let packet = FramePacket { composite_all: packet.composite_all || blending_changed || stamp_display_dirty, ..packet };
        self.prepare_selection_previews(packet)?;
        let mut batch_tiles=brush_tiles::plan_packet(FramePacket {dab_batches:original_batches,..packet},|target|self.target_extent(target))?;
        let reset = packet.reset_layers || resized;
        liquify::Liquify::extend_required_plans(self,FramePacket {dab_batches:original_batches,..packet},&mut batch_tiles);
        let submit_packet = FramePacket {dab_batches:original_batches,reset_layers:reset,..packet};
        if !self.prepare_raster_outputs(submit_packet,&batch_tiles) {
            return Err(GpuRasterError::NotReady);
        }
        self.pooled_contact_plan = self.build_pooled_contact_plan(submit_packet, &batch_tiles);
        let mut artwork_damage=self.transform_damage.iter().any(|(_,bounds)|!bounds.is_empty())
            || self.transform_preview.is_none() && self.transforms.as_ref().is_some_and(|transforms|transforms.has_preview());
        self.note_retouch_batches(packet.dab_batches, reset);
        self.reconcile_stamp_frame();
        if reset {
            self.stamp.cancel_all();
            if let Some(liquify) = &mut self.liquify { liquify.reset(); }
            self.layer_masks.pages.clear();
            if let Some(t) = &mut self.transforms {
                t.discard_preview();
            }
            for layer in &mut self.paint_layers {
                layer.pages.clear();
                layer.coverage_pages.clear();
                layer.watercolor_wetness_pages.clear();
                layer.watercolor = None;
            }
            self.clear_preview_pages();
            self.preview_requires_base = false;
            self.preview_contribution = false;
        }
        liquify::Liquify::extend_plans(self, packet, &mut batch_tiles);
        let mut encoder = crate::submission::CommandEncoder::new(
            &self.device,
            &wgpu::CommandEncoderDescriptor {
                label: Some("layer incremental sparse frame"),
            },
        );
        self.wash_budget.settle(self.wet.period_ns());
        self.wash_budget.limit_wash(&mut encoder);
        self.source_tiles.get_mut().flush_retired(&mut encoder);
        #[cfg(any(test, feature = "bench"))]
        if let Some((query, index)) = self.frame_stamp.take() {
            encoder.diagnostics().write_timestamp(&query, index);
            self.frame_stamped = true;
        }
        let timed = self.telemetry.begin(&self.device, &self.queue, encoder.diagnostics(), self.metrics.submissions + 1);
        let moving_images_changed = self.prepare_moving_images(packet, &mut encoder, &mut work)?;
        if self.transform_preview.is_none() && self.has_transform_commit() {self.transforms.as_mut().unwrap().discard_preview();}
        if !packet.dabs.is_empty() || !packet.dab_batches.is_empty() || !packet.restore_rasters.is_empty() || reset {
            self.transforms.as_mut().unwrap().release_standby();
            self.stamp.swatch_cache = None;
        }
        // Restore both targets before allocating or painting new pages. Cancel
        // removes disposable preview pages, which must not swallow a new stroke.
        if self.cancels_transform_preview(packet) {
            let mut transforms = self.transforms.take().unwrap();
            let result = transforms.cancel_preview(self, &mut encoder);
            self.transforms = Some(transforms);
            self.transform_damage.extend(result?);
            self.transform_preview = None;
            self.refused_transform = None;
        }
        artwork_damage|=self.transform_damage.iter().any(|(_,bounds)|!bounds.is_empty());
        let live_mask_preview = self
            .live_edit_frame
            .is_some_and(|live| live.mode == layer_render::LiveEditFrameMode::Preview && live.target.is_coverage());
        let preview_source = if live_mask_preview { original_batches } else { packet.dab_batches };
        let stamp_previews: Vec<&DabBatch> = preview_source
            .iter()
            .filter(|batch| batch.kind == DabBatchKind::Preview && batch.style.is_stamp() && batch.dab_count > 0)
            .collect();
        let nonstamp_live_previews = preview_source
            .iter()
            .any(|batch| batch.kind == DabBatchKind::Preview && !uses_stamp_storage_batch(batch) && batch.dab_count > 0);
        let nonstamp_live_preview_deferred = self
            .live_edit_frame
            .is_some_and(|live| live.mode == layer_render::LiveEditFrameMode::Preview)
            && stamp_previews.is_empty()
            && nonstamp_live_previews
            && self.stamp.merge_pending();
        let live_preview_preflight = match self.live_edit_frame {
            Some(live) if live.mode == layer_render::LiveEditFrameMode::Preview => {
                stamp_previews.first().map(|batch| {
                    (
                        live,
                        self.preflight_stamp_preview(batch, packet.dabs, requested_view),
                    )
                })
            }
            _ => None,
        };
        let skip_live_target = (matches!(
            live_preview_preflight,
            Some((_, stamp::StampPreviewPreflight::Deferred | stamp::StampPreviewPreflight::Refused))
        ) || nonstamp_live_preview_deferred
            || (self
                .live_edit_frame
                .is_some_and(|live| live.mode == layer_render::LiveEditFrameMode::Preview)
                && stamp_previews.is_empty()
                && !nonstamp_live_previews))
        .then(|| self.live_edit_frame.map(|live| live.target))
        .flatten();
        self.live_preserved_target = skip_live_target;
        for &(target, _) in packet.restore_rasters {
            if skip_live_target != Some(target) {
                self.stamp.cancel_target(target);
            }
        }
        let raster_damage = self.reconcile_rasters_skipping(
            FramePacket {
                dab_batches: original_batches,
                ..packet
            },
            reset,
            &batch_tiles,
            skip_live_target,
        )?;
        let committed_preview=if let Some(commit)=self.take_transform_commit() {
            commit.adopt(self,&encoder.submission())?
        }else {Vec::new()};
        if let Some(regions)=&mut self.regions {regions.changed(FramePacket {dab_batches:original_batches,..packet},&raster_damage);}
        self.transform_damage.extend(raster_damage);

        let fill_preview=self.fill_preview.clone();
        if self.fill_lease.as_ref().is_some_and(watercolor::Lease::cancelled) {
            self.fill_lease=fill_preview.as_ref().map(|fill|self.fill_preview_lease(fill));
            self.fill_preview_shown=None;
        }
        let previous_fill_target=self.fill_preview_drawn().map(|(_,_,target)|target);
        let fill_changed=fill_preview.as_ref().map(layer_render::FillPreview::key)!=self.fill_preview_drawn();
        let coverage_fill_target=fill_preview.as_ref().filter(|fill|fill.target.is_coverage()).map(|fill|fill.target);
        let old_preview_damage = self.preview_layers.values().fold(PixelRect::EMPTY, |bounds, layer| bounds.union(layer.damage));
        let old_preview_footprints: std::collections::BTreeMap<SourceTarget, std::collections::BTreeSet<[u32; 2]>> = if packet.commit_rasters {
            self.preview_layers.iter_mut().filter_map(|(&id, layer)| {
                let footprint = std::mem::take(&mut layer.footprint);
                (!footprint.is_empty()).then_some((id, footprint))
            }).collect()
        } else { Default::default() };
        let old_preview_ids: std::collections::BTreeSet<SourceTarget> = self.preview_layers.keys().copied().collect();
        let mut new_preview_footprints: std::collections::BTreeMap<SourceTarget, std::collections::BTreeSet<[u32; 2]>> = Default::default();
        let mut new_preview_damages: std::collections::BTreeMap<SourceTarget, PixelRect> = Default::default();
        let old_preview_level = self.preview_level;
        let old_preview_contribution = self.preview_contribution;
        let mut dirty = PixelRect::EMPTY;
        if moving_images_changed || stamp_display_dirty { dirty = PixelRect::full(packet.document_extent); }
        let mut new_preview_requires_base = false;

        for (batch, tiles) in packet.dab_batches.iter().zip(&batch_tiles) {
            let start = batch.first_dab as usize;
            let dabs = &packet.dabs[start..start + batch.dab_count as usize];
            let batch_dirty = batch_pixel_rect(batch, self.target_extent(batch.target));
            let visual_dirty = Self::brush_display_damage(batch, tiles, self.target_extent(batch.target));
            dirty = self.stroke_finish_pages(batch).fold(dirty, |damage, page| {
                damage.union(page_rect(page).intersect(PixelRect::full(packet.document_extent)))
            });
            if (!is_stamp_batch(batch) && tiles.is_empty()) || (batch.style.execution != BrushExecution::Liquify && (batch_dirty.is_empty() || dabs.is_empty())) {
                continue;
            }
            if preview_batch(batch) && !uses_stamp_storage_batch(batch) {
                new_preview_footprints.entry(batch.target).or_default()
                    .extend(Self::preview_pages(packet.dab_batches, batch, tiles, self.target_extent(batch.target)));
                let damage = new_preview_damages.entry(batch.target).or_insert(PixelRect::EMPTY);
                *damage = damage.union(visual_dirty);
                new_preview_requires_base = true;
            }
            if batch.kind != DabBatchKind::Preview {
                dirty = dirty.union(visual_dirty);
            }
            let primaries = dabs.iter().filter(|dab| !dab.is_second_tip());
            self.metrics.dabs = self.metrics.dabs.saturating_add(primaries.clone().count() as u64);
            for dab in primaries {
                self.metrics.raster_candidate_pixels = self
                    .metrics
                    .raster_candidate_pixels
                    .saturating_add(dab_candidate_pixels(*dab, self.target_extent(batch.target)));
            }
        }
        let preview_dirty = new_preview_damages.values().fold(PixelRect::EMPTY, |bounds, &damage| bounds.union(damage));
        if let Some(fill)=&fill_preview {
            let extent=packet.scene.target_extent(fill.target);
            let fill_damage=fill_pages(fill,extent).fold(PixelRect::EMPTY,|bounds,page|bounds.union(page_rect(page))).intersect(PixelRect::full(extent));
            if !fill.target.is_coverage() {
                new_preview_requires_base=true;
                new_preview_footprints.insert(fill.target,fill_pages(fill,extent).collect());
                new_preview_damages.insert(fill.target,fill_damage);
            }
            if fill_changed {dirty=dirty.union(fill_damage);}
        }
        if new_preview_footprints.len() > 1
            && (fill_preview.is_some() || new_preview_footprints.keys().any(|id| id.is_coverage()))
        {
            return Err(GpuRasterError::MultiplePreviewLayers);
        }
        let new_preview_ids: std::collections::BTreeSet<SourceTarget> = new_preview_footprints.keys().copied().collect();
        let new_preview_from_persistent = self.preview_from_persistent(packet.dab_batches);
        let native_dry_preview = packet.dab_batches.iter()
            .filter(|b|preview_batch(b) && !uses_stamp_storage_batch(b) && has_brush_work(b))
            .all(|b|dry_material::native_dry_preview_eligible(&b.style));
        let mut preview_contribution=new_preview_from_persistent && self.scale_display.as_ref().is_some_and(|cache|
                !new_preview_ids.is_empty() && new_preview_ids.iter().all(|&id|cache.native_preview_input(packet,id)))
            && packet.dab_batches.iter().filter(|b|preview_batch(b) && !uses_stamp_storage_batch(b) && has_brush_work(b))
                .all(|b|b.style.opacity==1. && dry_material::contribution_preview_eligible(&b.style) && b.style.mode==DabMode::Paint
                    && b.style.blend_space==packet.blend_space
                    && packet.scene.color_reduction(b.target).is_none());
        if preview_contribution {new_preview_requires_base=false;}
        let preview_eligible = new_preview_from_persistent
            && packet.dab_batches.iter().filter(|b| preview_batch(b) && !uses_stamp_storage_batch(b) && has_brush_work(b)).all(|b| {
                packet.scene.color_reduction(b.target).is_none() && if b.style.execution == BrushExecution::Liquify {
                    b.style.deform.mode != LiquifyMode::Crystals
                } else {
                    dry_material::contribution_preview_eligible(&b.style)
                        || (dry_material::reduced_preview_eligible(&b.style)
                            && b.style.blend_space == packet.blend_space)
                }
            });
        let preview_level_cap = packet.dab_batches.iter()
            .filter(|b| preview_batch(b) && !uses_stamp_storage_batch(b) && has_brush_work(b)
                && b.style.execution != BrushExecution::Liquify
                && !dry_material::contribution_preview_eligible(&b.style))
            .map(|b| reduced_preview_level_cap(b, packet.dabs)
                .min(destination_material::preview_level_cap(&b.style, packet.scene.target_offset(b.target))))
            .min()
            .unwrap_or(u32::MAX);
        let preview_level = self.scale_display.as_ref().filter(|_| preview_eligible)
            .map_or(0, |cache| new_preview_ids.iter().map(|&id| cache.preview_level(self, packet, id, preview_contribution)).min().unwrap_or(0))
            .min(preview_level_cap);
        preview_contribution &= preview_level>0 || native_dry_preview;
        if !preview_contribution && new_preview_from_persistent {new_preview_requires_base=true;}
        let mut reuse_preview = reusable_preview
            && !reset
            && !display_rebuilt
            && !blending_changed
            && !moving_images_changed
            && !analysis_dirty
            && fill_preview.is_none()
            && self.transform_preview.is_none()
            && self.transform_damage.is_empty()
            && self.document_damage.is_empty()
            && self.preview_layers.values().any(|layer| !layer.pages.is_empty())
            && old_preview_ids == new_preview_ids
            && old_preview_level == preview_level
            && old_preview_contribution == preview_contribution;
        let old_preview = changed_cells::Preview { level: old_preview_level, contribution: old_preview_contribution, layers: &old_preview_footprints };
        let new_preview = changed_cells::Preview { level: preview_level, contribution: preview_contribution, layers: &new_preview_footprints };
        let mut changed_cells = self.changed_cells.take().unwrap();
        changed_cells.prepare(self, FramePacket { dab_batches: original_batches, ..packet }, &batch_tiles, unchanged && !display_rebuilt, &mut encoder);
        if settled_commit.is_some() || stamp_display_dirty { changed_cells.force_all(); }
        if let Some(scene) = &mut self.scene { scene.retire_changed_cells(&changed_cells.take_retired()); }
        self.changed_cells = Some(changed_cells);
        if !reuse_preview {
            dirty = dirty.union(preview_dirty);
            if fill_preview.is_none() || fill_changed {
                dirty = dirty.union(old_preview_damage);
            }
        }
        let preview_producer = self.preview_producer.take();
        if packet.commit_rasters {
            self.preview_contribution=preview_contribution;
            if !reuse_preview && (fill_preview.is_none() || fill_changed) {self.prepare_preview_cells(&old_preview,&new_preview);}
            if self.preview_level != preview_level {
                for layer in self.preview_layers.values_mut() { layer.pages.clear(); }
                self.preview_level = preview_level;
            }
            if new_preview_ids.is_empty() {
                if let Some(target)=coverage_fill_target {
                    self.preview_layers.retain(|id,_|*id==target);
                    if let Some(layer)=self.preview_layers.get_mut(&target) {layer.pages.clear();}
                    self.preview_coverage_pages.clear();
                    self.preview_working=None;
                } else {
                    self.clear_preview_pages();
                }
            } else {
                self.preview_layers.retain(|id, _| new_preview_ids.contains(id) || coverage_fill_target==Some(*id));
                if !packet.dab_batches.iter().any(|batch| preview_batch(batch) && !uses_stamp_storage_batch(batch) && writes_coverage(&batch.style, new_preview_from_persistent)) { self.preview_coverage_pages.clear(); }
                self.prepare_preview_outputs(self.preview_level)?;
            }

        }

        let stamps=self.scale_display.as_ref().and_then(|cache|cache.contact_stamps(packet));
        if stamps.is_none() {self.held_brush=None;}
        self.brush_inputs=if packet.dab_batches.iter().any(|batch|!batch.target.is_coverage() && !uses_stamp_storage_batch(batch)) {
            Some(self.prepare_brush_inputs(&new_preview_ids,stamps.clone())?)
        }else {None};

        self.prepare_uploads(FramePacket { dab_batches: original_batches, ..packet }, &mut batch_tiles, &mut encoder)?;
        self.reconcile_mask_previews();
        self.layer_masks.prepare(&self.device, &mut encoder, (packet.scene, original_batches, fill_preview.as_ref()), packet.document_extent, false, &mut self.selection_clip)?;
        for batch in original_batches
            .iter()
            .filter(|b| layer_masks::MaskRenderer::is_mask(packet.scene, b.target))
        {
            dirty = dirty.union(batch_pixel_rect(batch, self.target_extent(batch.target)));
        }

        let receipt=encoder.submission();
        for layer in &mut self.paint_layers {
            let defaults=raster::contents::defaults(packet.scene,layer.id);
            for page in &mut layer.pages {
                if page.primary_needs_clear {
                    let write=page.primary.initialize(&receipt).ok_or(GpuRasterError::Invariant("prepared output was already initialized"))?;
                    write.value().clear(&self.zero_pages,&mut encoder);
                    let transparent=raster::contents::defaults_for(packet.scene.target_extent(layer.id),None,None);
                    write.publish(raster::contents::fallback(&transparent[0],page.coordinate));
                }
            }
            for page in layer.watercolor_wetness_pages.iter_mut().filter(|page|page.needs_clear) {
                let write=page.surface.initialize(&receipt).ok_or(GpuRasterError::Invariant("prepared output was already initialized"))?;
                write.value().clear(&self.zero_pages,&mut encoder);write.publish(raster::contents::fallback(&defaults[2],page.coordinate));
            }
        }
        if source_access::placed_targets(packet.scene).any(|t| packet.scene.paint_base(t).is_some() || self.native_backing(t).is_some()) {
            let mut scene = self.scene.take().map(Ok).unwrap_or_else(|| scene::Scene::new(self))?;
            let result = scene.initialize_source_paint(self, packet.scene, &mut encoder);
            self.scene = Some(scene);
            result?;
        }
        let first = packet.dab_batches.iter().position(|batch| batch.kind != DabBatchKind::Preview).unwrap_or(usize::MAX);
        let leading = first.saturating_add(1).min(packet.dab_batches.len());
        let (painting, washes) = (FramePacket { dab_batches: original_batches, ..packet }, self.wet.writes());
        self.run_wet(first, painting, frame_start, &mut encoder)?;
        self.keep_stroke_start_pages(FramePacket { dab_batches: &packet.dab_batches[..leading], ..packet }, &batch_tiles[..leading], &mut encoder)?;
        for layer in &mut self.paint_layers {
            for page in &mut layer.pages {
                page.primary_needs_clear = false;
            }
            for page in &mut layer.watercolor_wetness_pages {
                page.needs_clear = false;
            }
        }

        self.validate_raster_outputs()?;
        self.reconcile_stamp_frame();
        self.stamp.begin_frame(packet.dab_batches);
        let mut stamp_extra_damage: Vec<(SourceTarget, PixelRect)> = Vec::new();
        let next_pooled_tail = if live_preview_preflight.is_none()
            && self
                .pooled_contact_plan
                .as_ref()
                .is_some_and(|plan| !plan.preview_batches.is_empty())
        {
            let tip_id = self.stamp.bump_tip_id();
            let plan = self.pooled_contact_plan.as_ref().unwrap();
            stamp::contact::PooledContactTail::build(
                tip_id,
                packet,
                plan,
                &batch_tiles,
                &self.dab_upload,
            )
        } else {
            None
        };
        let keep_pooled_preview = next_pooled_tail.as_ref().is_some_and(|(target, stroke_id, tail)| {
            !packet.dab_batches.iter().any(|b| b.kind != DabBatchKind::Preview)
                && self.stamp.holds_contact_tail(*target, *stroke_id, tail)
        });
        let continuing_stamp_preview = self
            .live_edit_frame
            .is_some_and(|live| live.mode == layer_render::LiveEditFrameMode::Preview)
            && !stamp_previews.is_empty()
            && stamp_previews.iter().all(|b| !b.stroke_start);
        let keep_stamp_preview = keep_pooled_preview
            || matches!(
                live_preview_preflight,
                Some((_, stamp::StampPreviewPreflight::Deferred | stamp::StampPreviewPreflight::Refused))
            )
            || continuing_stamp_preview
            || (self.live_edit_frame.is_some_and(|live| live.mode == layer_render::LiveEditFrameMode::Preview)
                && stamp_previews.is_empty()
                && !nonstamp_live_previews);
        if settled_commit.is_none() && !keep_stamp_preview {
            if let Some((target, old_bounds)) = self.stamp.note_preview_clear_damage() {
                stamp_extra_damage.push((target, old_bounds));
                dirty = dirty.union(brush_tiles::document_damage(packet.scene, target, old_bounds, packet.document_extent));
            }
            self.stamp.clear_preview_for_frame(encoder.submission());
        }
        if let Some(live) = self.live_edit_frame
            && live.mode == layer_render::LiveEditFrameMode::IntentionalEmpty
        {
            self.live_edit_outcomes.push_back(live.outcome(layer_render::LiveEditOutcomeKind::IntentionalEmpty));
        }
        let stamp_lead = std::mem::take(&mut self.stamp_lead);
        self.encode_mask_dabs(
            &mut encoder,
            packet,
            (original_batches, &batch_tiles),
            &committed_preview,
            None,
        )?;
        if self.stamp.merge_pending() && self.settling.is_none() {
            self.settling = Some(artwork::PendingFrame::new(
                Arc::new(artwork::Frame::new(packet)),
                requested_view,
                packet.operation(),
                self.restore_preflight.as_mut().and_then(|restore| restore.native.take()),
            ));
        }

        if let Some(started) = started { cpu_phases[0] = started.elapsed().as_secs_f64() * 1000.; }
        trace_phase.next(c"capy.paint");
        self.telemetry.phase_begin(0, &self.device, &self.queue, &mut encoder);
        let (mut paint_cells, paint_is_live) = match self.live_edit_frame {
            Some(live) if live.mode == layer_render::LiveEditFrameMode::Preview => (live.step_work, true),
            Some(live) if live.mode == layer_render::LiveEditFrameMode::Settle => (live.step_work, false),
            _ => (layer_render::paint_work(packet.dab_batches, packet.dabs, |t| self.target_extent(t)), false),
        };
        self.prepare_pooled_contact_blocks(&mut encoder)?;
        for (index, batch) in packet.dab_batches.iter().enumerate() {
            if index >= leading {
                self.run_wet(index, painting, frame_start, &mut encoder)?;
                self.keep_stroke_start_pages(FramePacket { dab_batches: std::slice::from_ref(batch), ..packet }, &batch_tiles[index..=index], &mut encoder)?;
            }
            if batch.kind == DabBatchKind::Preview
                || watercolor::simulated(batch)
                || layer_masks::MaskRenderer::is_mask(packet.scene, batch.target)
            {
                continue;
            }
            if let DabBatchKind::RasterOperation(op) = batch.kind {
                let operation = &packet.scene.operations(batch.target).ok_or(GpuRasterError::MissingPaintLayer(batch.target))?[op as usize];
                if committed_preview.contains(&(batch.target, op)) {
                    // Already present in the layer pages: no recapture/resample.
                } else if matches!(operation.kind, layer_core::RasterOperationKind::Transform(_)) {
                    let mut transforms =
                        self.transforms.take().expect("retained transform renderer");
                    let result = transforms.apply(
                        self,
                        &mut encoder,
                        batch.target,
                        op,
                        operation,
                    );
                    self.transforms = Some(transforms);
                    result?;
                } else {
                    let mut scene = self.scene.take().map(Ok).unwrap_or_else(|| scene::Scene::new(self))?;
                    let damage = batch_pixel_rect(batch, self.target_extent(batch.target));
                    let result = scene.apply_operation(self, packet, batch.target, scene::PaintOperation::Stored(op as usize), damage, &mut encoder);
                    self.scene = Some(scene);
                    result?;
                }
                let bounds = operation
                    .bounds(self.target_extent(batch.target));
                let offset = layer_core::offsets::point(packet.scene.target_offset(batch.target));
                dirty = dirty.union(pixel_rect(
                    layer_core::Rect {
                        min: layer_core::Point {
                            x: bounds.min.x + offset.x,
                            y: bounds.min.y + offset.y,
                        },
                        max: layer_core::Point {
                            x: bounds.max.x + offset.x,
                            y: bounds.max.y + offset.y,
                        },
                    },
                    packet.document_extent,
                ));
                continue;
            }
            if uses_stamp_storage_batch(batch) {
                if batch.style.is_stamp() {
                    if batch.dab_count > 0 {
                        let d = self.encode_stamp_batch(&mut encoder, batch, packet.dabs, false, requested_view, false)?;
                        if !d.is_empty() {
                            stamp_extra_damage.push((batch.target, d));
                            dirty = dirty.union(brush_tiles::document_damage(packet.scene, batch.target, d, packet.document_extent));
                            if !packet.commit_rasters {
                                self.transform_damage.push((batch.target, d));
                            }
                        }
                    }
                } else if !batch_tiles[index].is_empty() {
                    let d = self.encode_pooled_contact_batch(&mut encoder, index, batch, &batch_tiles[index])?;
                    if !d.is_empty() {
                        stamp_extra_damage.push((batch.target, d));
                        dirty = dirty.union(brush_tiles::document_damage(packet.scene, batch.target, d, packet.document_extent));
                        if !packet.commit_rasters {
                            self.transform_damage.push((batch.target, d));
                        }
                    }
                }
                if batch.stroke_end {
                    let merged = self.begin_stamp_merge(
                        &mut encoder,
                        batch.target,
                        batch.stroke_id,
                        Some(packet.scene),
                        packet.stamp_publication
                    )?;
                    if !merged.is_empty() {
                        stamp_extra_damage.push((batch.target, merged));
                        dirty = dirty.union(brush_tiles::document_damage(packet.scene, batch.target, merged, packet.document_extent));
                        self.transform_damage.push((batch.target, merged));
                        if self.brush_inputs.is_some() {
                            self.held_brush = None;
                            self.brush_inputs = Some(self.prepare_brush_inputs(&new_preview_ids, stamps.clone())?);
                        }
                    }
                    if self.stamp.merge_pending() && self.settling.is_none() {
                        self.settling = Some(artwork::PendingFrame::new(
                            Arc::new(artwork::Frame::new(packet)),
                            requested_view,
                            packet.operation(),
                            self.restore_preflight.as_mut().and_then(|restore| restore.native.take()),
                        ));
                    }
                }
                continue;
            }
            self.encode_brush_batch(
                &mut encoder,
                index,
                batch,
                BrushEncodingContext {source:packet.scene,
                    batches: packet.dab_batches,
                    dabs: packet.dabs,
                    tiles: &batch_tiles[index],
                    target_extent: self.target_extent(batch.target),
                    target: BrushEncodingTarget::Persistent,
                },
            )?;
            if batch.stroke_end && batch.style.execution.heals() {
                let cooperative = !packet.reset_layers && packet.dab_batches[index + 1..].iter().all(|b| b.kind == DabBatchKind::Preview);
                self.encode_heal(batch, &mut encoder, cooperative)?;
                if cooperative && self.retouch.as_ref().is_some_and(|s| s.heal_pending()) {
                    self.settling = Some(artwork::PendingFrame::new(
                        Arc::new(artwork::Frame::new(packet)),
                        requested_view,
                        packet.operation(),
                        self.restore_preflight.as_mut().and_then(|restore| restore.native.take()),
                    ));
                }
            }
        }
        self.release_stamp_reservation();
        self.run_wet(usize::MAX, painting, frame_start, &mut encoder)?;
        self.finish_wet(painting, frame_start, &mut encoder)?;
        artwork_damage |= self.wet.writes() != washes;

        let drain_wash = encoder.needs_wash_drain() || encoder.ordinary_wash().is_some_and(|work| !self.wash_flights.admits(work));
        if !packet.commit_rasters || drain_wash {
            for (batch,tiles) in original_batches.iter().zip(&batch_tiles).filter(|(b,_)|b.kind!=DabBatchKind::Preview) {
                self.transform_damage.extend(tiles.iter().map(|tile|(batch.target,page_rect(tile.coordinate))));
                let finished:Vec<_>=self.stroke_finish_pages(batch).collect();
                self.transform_damage.extend(finished.into_iter().map(|c|(batch.target,page_rect(c))));
            }
        }
        if drain_wash {
            let publication = encoder.submission();
            if let Some(liquify) = &mut self.liquify { liquify.publish(packet.scene, packet.dab_batches, &publication); }
            if !dirty.is_empty() { self.document_damage.push(dirty); }
            if packet.commit_rasters {
                for (id, footprint) in old_preview_footprints {
                    self.preview_layers.entry(id).or_default().footprint = footprint;
                }
                if self.settling.is_none() {
                    self.settling = Some(artwork::PendingFrame::new(
                        Arc::new(artwork::Frame::new(painting)), requested_view, painting.operation(),
                        self.restore_preflight.as_mut().and_then(|restore| restore.native.take()),
                    ));
                }
            }
            self.uploads.finish(&encoder);
            self.telemetry.phase_end(0, &mut encoder);
            self.telemetry.end(encoder.diagnostics());
            self.metrics.command_passes += encoder.pass_count();
            self.wash_work = Some(watercolor::WashWork::new(encoder, begun, timed, self.drawn, painting));
            return self.advance_wash_work();
        }

        if let Some(load) = encoder.ordinary_wash() {
            self.wash_flights.issued(encoder.submission(), load);
            self.wash_budget.time(&encoder);
        }
        let stamp_merging = self.stamp.merge_pending();
        if self.settling.is_some()
            && !stamp_merging
            && !self.stamp.has_active()
            && !self.stamp.display_dirty()
            && !settling
        {
            self.clear_preview_stamps();
            self.uploads.finish(&encoder);
            self.telemetry.phase_end(0, &mut encoder);
            self.telemetry.end(encoder.diagnostics());
            self.metrics.command_passes += encoder.pass_count();
            self.hold_background(false,&encoder);
            self.frame_pace.submitted(&encoder, web_time::Instant::now(), paint_cells, paint_is_live);
            self.last_submission = Some(self.submit_observed(encoder, begun, timed)?);
            self.submitted(painting);
            self.telemetry.submitted(&self.queue);
            self.metrics.submissions = self.metrics.submissions.saturating_add(1);
            return Ok(());
        }

        if let Some((live, preflight)) = live_preview_preflight {
            use layer_render::LiveEditOutcomeKind::{Deferred, IntentionalEmpty, Refused, Rendered};
            let attempt = live.attempt;
            let kind = match preflight {
                stamp::StampPreviewPreflight::Deferred if !stamp_previews.is_empty() => Some(Deferred),
                stamp::StampPreviewPreflight::Deferred => None,
                stamp::StampPreviewPreflight::Refused => Some(Refused),
                stamp::StampPreviewPreflight::Ready => {
                    let (mut rendered_any, mut had_fed, mut deferred) = (false, false, false);
                    for batch in &stamp_previews {
                        had_fed |= stamp::batch_has_fed_dabs(batch, packet.dabs);
                        match self.encode_stamp_batch(
                            &mut encoder, batch, packet.dabs, true, requested_view, false,
                        ) {
                            Ok(d) if !d.is_empty() => {
                                rendered_any = true;
                                stamp_extra_damage.push((batch.target, d));
                                dirty = dirty.union(brush_tiles::document_damage(packet.scene, batch.target, d, packet.document_extent));
                                if !packet.commit_rasters { self.transform_damage.push((batch.target, d)); }
                            }
                            Ok(_) => {}
                            Err(GpuRasterError::NotReady) => {
                                self.stamp.clear_preview();
                                deferred = true;
                                break;
                            }
                            Err(err) => return Err(err),
                        }
                    }
                    if deferred {
                        Some(Deferred)
                    } else if !rendered_any && had_fed && !self.stamp.has_active() {
                        Some(Refused)
                    } else if !packet.commit_rasters {
                        None
                    } else {
                        self.stamp.finish_live_preview(attempt);
                        if rendered_any || (continuing_stamp_preview && self.stamp.has_preview()) {
                            Some(Rendered)
                        } else {
                            Some(IntentionalEmpty)
                        }
                    }
                }
            };
            if !matches!((preflight, kind), (stamp::StampPreviewPreflight::Ready, None | Some(Rendered | IntentionalEmpty))) {
                paint_cells = 0;
            }
            if let Some(kind) = kind {
                self.live_edit_outcomes.push_back(live.outcome(kind));
            }
        }

        if let Some(started) = started { cpu_phases[1] = started.elapsed().as_secs_f64() * 1000.; }
        trace_phase.next(c"capy.capture");
        self.telemetry.phase_end(0, &mut encoder);
        let replay_window = !packet.commit_rasters && packet.dab_batches.iter().any(|batch| matches!(batch.kind, DabBatchKind::Persistent | DabBatchKind::Preview));
        let native_commit = match settled_commit {
            Some(frame) => Some(frame),
            None if replay_window || stamp_merging || self.settling.is_some() => None,
            None => match self.encode_native_rasters(packet.scene, self.non_stamp_publication(packet), &mut encoder) {
                Ok(commit)=>commit,
                Err(error) if error.is_preparation_pending()=>{
                    self.settling = Some(artwork::PendingFrame::new(
                        Arc::new(artwork::Frame::new(packet)),
                        requested_view,
                        packet.operation(),
                        self.restore_preflight.as_mut().and_then(|restore| restore.native.take()),
                    ));
                    None
                },
                Err(error)=>return Err(error),
            },
        };
        if let Some(started) = started { cpu_phases[2] = started.elapsed().as_secs_f64() * 1000.; }
        if !packet.commit_rasters {
            if let Some(frame)=&native_commit {self.transform_damage.extend(frame.canonical_pages.iter().map(|&(id,c)|(id,page_rect(c))));}
            self.transform_damage.sort_unstable_by_key(|&(id,rect)|(id,rect.min_x(),rect.min_y(),rect.max_x(),rect.max_y()));
            self.transform_damage.dedup();
            self.uploads.finish(&encoder);
            self.telemetry.end(encoder.diagnostics());
            self.metrics.command_passes += encoder.pass_count();
            let publication=encoder.submission();
            self.hold_background(false,&encoder);
            if self.settling.is_some()
                || self.live_edit_frame.is_some_and(|l| matches!(l.mode, layer_render::LiveEditFrameMode::Preview | layer_render::LiveEditFrameMode::Settle))
            {
                self.frame_pace.submitted(&encoder, web_time::Instant::now(), paint_cells, paint_is_live);
            }
            self.last_submission = Some(self.submit_observed(encoder, begun, timed)?);
            self.submitted(painting);
            if let Some(liquify)=&mut self.liquify {liquify.publish(packet.scene,packet.dab_batches,&publication);}
            self.telemetry.submitted(&self.queue);
            if let Some(commit) = native_commit {
                self.finish_native_rasters(commit, false)?;
            }
            self.metrics.submissions = self.metrics.submissions.saturating_add(1);
            self.refresh_storage_metrics();
            if let Some(started) = started {
                cpu_phases[3] = cpu_phases[2];
                cpu_phases[4] = cpu_phases[2];
                cpu_phases[5] = started.elapsed().as_secs_f64() * 1000.;
                for i in (1..cpu_phases.len()).rev() { cpu_phases[i] -= cpu_phases[i - 1]; }
                self.metrics.frame_cpu_ms = cpu_phases;
            }
            self.stamp.keep_frame_damage_for_next_commit();
            return Ok(());
        }
        trace_phase.next(c"capy.prediction");
        self.telemetry.phase_begin(1, &self.device, &self.queue, &mut encoder);

        self.preview_layers.retain(|id, _| new_preview_ids.contains(id) || coverage_fill_target==Some(*id));
        for (&id, footprint) in &new_preview_footprints {
            let layer = self.preview_layers.entry(id).or_default();
            layer.footprint = footprint.clone();
            layer.damage = new_preview_damages.get(&id).copied().unwrap_or(PixelRect::EMPTY);
        }
        self.preview_requires_base = new_preview_requires_base;
        let preview_packet=FramePacket {dab_batches:original_batches,..packet};
        let preview_plans=self.preview_material_plans(preview_packet,&batch_tiles,new_preview_from_persistent)?;
        let declaration_matches=self.prepare_preview_declaration(preview_packet,scene::PreviewQuality {level:preview_level,contribution:preview_contribution,
            requires_base:new_preview_requires_base || original_batches.iter().any(|batch|preview_batch(batch) && batch.target.is_coverage()),seeded:!new_preview_from_persistent},&preview_plans,new_preview_from_persistent,stamps.map(|stamps|(stamps,reuse_preview)),&encoder.submission())?;
        if reuse_preview && !declaration_matches {
            reuse_preview = false;
            dirty = dirty.union(preview_dirty).union(old_preview_damage);
            self.prepare_preview_cells(&old_preview,&new_preview);
        }
        if live_preview_preflight.is_none() {
            for batch in &stamp_previews {
                let allow_display_preview = stamp_previews
                    .iter()
                    .filter(|other| other.target == batch.target && other.stroke_id == batch.stroke_id)
                    .count()
                    == 1;
                let d = self.encode_stamp_preview(&mut encoder, packet, batch, &stamp_lead, allow_display_preview)?;
                if !d.is_empty() {
                    stamp_extra_damage.push((batch.target, d));
                    dirty = dirty.union(brush_tiles::document_damage(packet.scene, batch.target, d, packet.document_extent));
                }
            }
            if !keep_pooled_preview
                && let Some((target, stroke_id, tail)) = next_pooled_tail
            {
                let d = self.install_pooled_contact_preview(&mut encoder, target, stroke_id, tail)?;
                if !d.is_empty() {
                    stamp_extra_damage.push((target, d));
                    dirty = dirty.union(brush_tiles::document_damage(packet.scene, target, d, packet.document_extent));
                }
            }
        }
        if !nonstamp_live_preview_deferred {
            self.encode_mask_dabs(&mut encoder,packet,(original_batches,&batch_tiles),&committed_preview,Some(&stamp_lead))?;
        }
        if !nonstamp_live_preview_deferred && !new_preview_ids.is_empty() && !reuse_preview && (fill_preview.is_none() || fill_changed) {
            for page in &mut self.preview_coverage_pages {
                page.active_secondary = false;
            }
            let receipt=encoder.submission();
            for (&layer_id, footprint) in &new_preview_footprints {
                let starts: Vec<_> = self.preview_pages_mut(layer_id).into_iter().flatten().filter_map(|page| {
                    page.active_secondary = false;
                    Some((page.coordinate, page.clear_stroke_start()?))
                }).collect();
                for (coordinate, start) in starts { self.forget_bindings(None, coordinate, &[start], &[]); }
                let copied = new_preview_damages.get(&layer_id).copied().unwrap_or(PixelRect::EMPTY);
                if !new_preview_from_persistent {
                    for &coordinate in footprint {
                        self.accepted_raster_output(layer_id,RasterOutput::PreviewColor(coordinate))?;
                        let intent=self.raster_intent(layer_id,RasterPlane::Color,coordinate)?;
                        let source=if new_preview_requires_base {
                            self.paint_layers.iter().find(|layer|layer.id==layer_id).ok_or(GpuRasterError::MissingPaintLayer(layer_id))?
                                .pages.at(coordinate).map(|page|page.active().read(intent.version(),Some(&receipt))
                                    .map(|read|(read.value().texture.clone(),read.input())).ok_or(GpuRasterError::Invariant("prepared submit frame inner state is inconsistent"))).transpose()?
                        }else {None};
                        let complete=source.as_ref().is_none_or(|(_,committed)|committed.complete());
                        let ticket=self.preview_version(layer_id,RasterPlane::Color,coordinate,scene::PreviewStage::Seed)?.written(complete);
                        let preview=prepared_raster_output(self.preview_layers.get_mut(&layer_id).and_then(|layer| layer.pages.at_mut(coordinate)))?;
                        let write=preview.primary.overwrite(&receipt).ok_or(GpuRasterError::Invariant("accepted destination is not writable"))?.completed(complete);
                        let copied=if let Some((texture,committed))=&source {write.value().copy_from(texture,texture.size(),&mut encoder);resident::Delta::seeded(committed,PixelRect::EMPTY)}
                        else {write.value().clear(&self.zero_pages,&mut encoder);resident::Delta::Unknown};
                        write.encoded(ticket.version().clone()).certified(copied).publish(&receipt);preview.derived=Some(ticket);
                    }
                }
                if new_preview_requires_base && !new_preview_from_persistent
                    && (packet.scene.paint_base(layer_id).is_some() || self.native_backing(layer_id).is_some()) {
                    let mut scene = self.scene.take().map(Ok).unwrap_or_else(|| scene::Scene::new(self))?;
                    let result = scene.initialize_source_preview(self, packet.scene, layer_id, copied, &mut encoder);
                    self.scene = Some(scene);
                    result?;
                }
                for output in self.accepted_previews(layer_id).into_iter().filter(|_| !new_preview_from_persistent) {
                    let RasterOutput::PreviewCoverage(coordinate,slabs,rgba)=output else {continue;};
                    let batch=prepared_raster_output(packet.dab_batches.iter().find(|batch|batch.kind==DabBatchKind::Preview && batch.target==layer_id
                        && BrushPassPlan::for_style(&batch.style).coverage && stroke_coverage_slabs(&batch.style)==slabs && stable_blender(&batch.style)==rgba
                        && !batch_pixel_rect(batch,self.target_extent(batch.target)).intersect(page_rect(coordinate)).is_empty()))?;
                    let index=prepared_raster_output(self.preview_coverage_pages.index_where(coordinate,|page|page.fits(&batch.style)))?;
                    let intent=self.raster_intent(layer_id,RasterPlane::Color,coordinate)?;
                    let committed=self.paint_layers.iter().find(|layer|layer.id==layer_id).ok_or(GpuRasterError::MissingPaintLayer(layer_id))?
                        .coverage_pages.all_at(coordinate).find(|page|page.fits(&batch.style) && page.owner==Some(batch.stroke_id));
                    let source=committed.map(|page| {
                        let state=page.state.as_ref().filter(|state|state.matches(batch.stroke_id,&intent)).ok_or(GpuRasterError::Invariant("prepared submit frame inner state is inconsistent"))?;
                        page.active().read(&state.version,Some(&receipt)).map(|read|(read.value().texture.clone(),read.input()))
                            .ok_or(GpuRasterError::Invariant("prepared submit frame inner state is inconsistent"))
                    }).transpose()?;
                    let proofs=source.as_ref().map(|(_,input)|input.clone()).into_iter().collect();
                    let ticket=self.preview_declaration(layer_id).ok_or(GpuRasterError::Invariant("prepared submit frame inner state is inconsistent"))?
                        .ticket_for(layer_id,RasterPlane::Color,coordinate,scene::PreviewStage::Seed,scene::PreviewPass::Coverage,intent.clone(),proofs)?;
                    let coverage=&mut self.preview_coverage_pages[index];
                    let write=coverage.primary.overwrite(&receipt).ok_or(GpuRasterError::Invariant("accepted destination is not writable"))?
                        .completed(source.as_ref().is_none_or(|(_,committed)|committed.complete()));
                    if let Some((texture,_))=source {write.value().copy_from(&texture,texture.size(),&mut encoder);}
                    else {write.value().clear(&self.zero_pages,&mut encoder);}
                    let written=write.publish(ticket.version());
                    coverage.state=Some(MaterialState {stroke:batch.stroke_id,input:intent,version:written.version().clone()});
                }
            }
            for (index, batch) in packet
                .dab_batches
                .iter()
                .enumerate()
                .filter(|(_, batch)| preview_batch(batch) && !uses_stamp_storage_batch(batch))
            {
                self.encode_brush_batch(
                    &mut encoder,
                    index,
                    batch,
                    BrushEncodingContext {source:packet.scene,
                        batches: packet.dab_batches,
                        dabs: packet.dabs,
                        tiles: &batch_tiles[index],
                        target_extent: self.target_extent(batch.target),
                        target: BrushEncodingTarget::Preview {
                            from_persistent: new_preview_from_persistent,
                        },
                    },
                )?;
            }
        }
        self.pooled_contact_plan = None;
        if let Some(live) = self.live_edit_frame
            && live.mode == layer_render::LiveEditFrameMode::Preview
            && stamp_previews.is_empty()
            && nonstamp_live_previews
        {
            if nonstamp_live_preview_deferred {
                self.live_edit_outcomes.push_back(live.outcome(layer_render::LiveEditOutcomeKind::Deferred));
            } else {
                let rendered_mask = original_batches.iter().any(|batch| {
                    batch.kind == DabBatchKind::Preview
                        && !uses_stamp_storage_batch(batch)
                        && batch.dab_count > 0
                        && layer_masks::MaskRenderer::is_mask(packet.scene, batch.target)
                        && !batch_pixel_rect(batch, self.target_extent(batch.target)).is_empty()
                });
                let kind = if !new_preview_ids.is_empty() || rendered_mask {
                    layer_render::LiveEditOutcomeKind::Rendered
                } else {
                    layer_render::LiveEditOutcomeKind::IntentionalEmpty
                };
                self.live_edit_outcomes.push_back(live.outcome(kind));
            }
        }
        if fill_changed
            && let Some(previous)=previous_fill_target.filter(|target|target.is_coverage())
            && !original_batches.iter().any(|batch|preview_batch(batch) && batch.target==previous)
        {
            self.layer_masks.previews.retain(|(target,_),_|*target!=previous);
        }
        if let Some(fill)=&fill_preview && fill.target.is_coverage() && let [operation]=&fill.operations[..] && operation.kind==layer_core::RasterOperationKind::Coverage {
            self.apply_coverage_fill_preview(packet,fill,operation,&mut encoder)?;
        } else if fill_changed && let Some(fill)=&fill_preview {
            let mut scene=self.scene.take().map(Ok).unwrap_or_else(||scene::Scene::new(self))?;
            let extent=packet.scene.target_extent(fill.target);
            let result=fill.operations.iter().enumerate().try_for_each(|(index,operation)|
                scene.apply_operation(self,packet,fill.target,scene::PaintOperation::Preview(fill,index),pixel_rect(operation.bounds(extent),extent),&mut encoder));
            self.scene=Some(scene);
            result?;
        }
        if fill_changed {self.fill_preview_shown=fill_preview.as_ref().map(|fill|(fill.key(),encoder.submission()));}
        self.withdraw_incomplete_preview(&encoder.submission());
        if let Some(started) = started { cpu_phases[3] = started.elapsed().as_secs_f64() * 1000.; }
        trace_phase.next(c"capy.composition");
        self.telemetry.phase_end(1, &mut encoder);
        self.telemetry.phase_begin(2, &self.device, &self.queue, &mut encoder);
        let preview_retained = !new_preview_ids.is_empty()
            && fill_preview.is_none()
            && self.preview_layers.values().all(|layer| layer.declaration.as_ref().is_none_or(|declaration| declaration.complete()))
            && packet
                .dab_batches
                .iter()
                .filter(|batch| preview_batch(batch) && !uses_stamp_storage_batch(batch))
                .all(|batch| dry_material::dry_flow(&batch.style) && pointwise(&batch.style));

        self.transform_sources = None;
        if let Some(preview) = self.transform_preview.clone().filter(|preview| self.refused_transform.as_ref() != Some(preview)) {
            let level = self.scale_display.as_ref().filter(|cache| cache.evaluation != scene::scale::Evaluation::Native).map(|cache| cache.plan.level).filter(|level| *level > 0).map(|level| level as u32);
            let mut transforms = self.transforms.take().expect("retained transform renderer");
            let result = transforms.update_preview(self, &mut encoder, &preview, packet.scene, level);
            self.transforms = Some(transforms);
            self.transform_sources = result.as_ref().err().filter(|error| error.is_preparation_pending())
                .map(|error| frame_demand::UnitWait::pending(error, frame_demand::Producer::decode(self)));
            match result {
                Err(GpuRasterError::TransformReach) => {
                    self.metrics.transform_reach_refusals += 1;
                    self.refused_transform = Some(preview);
                }
                Err(error) if error.is_preparation_pending() => {}
                result => {
                    let damage=result?;
                    artwork_damage|=damage.iter().any(|(_,bounds)|!bounds.is_empty());
                    self.transform_damage.extend(damage);
                },
            }
        }
        let mut scene=self.scene.take().map(Ok).unwrap_or_else(||scene::Scene::new(self))?;
        let signatures=(|| {
            let packet=FramePacket {dab_batches:original_batches,..packet};
            scene.prepare_scale_sources(self,packet,&batch_tiles);
            scene.prepare_signatures(self,packet)?;
            scene.prepare_scale_work(self,packet,reset||blending_changed)
        })();
        self.scene=Some(scene);signatures?;
        let local_contacts = !original_batches.is_empty()
            && original_batches.iter().all(|b| {
                matches!(b.kind, DabBatchKind::Persistent | DabBatchKind::Preview)
                    && (pointwise(&b.style) || b.style.execution == BrushExecution::Liquify)
            });
        let mut changed_cells = self.changed_cells.take().unwrap();
        for &(id, region) in &self.transform_damage { changed_cells.force(id, region); }
        self.changed_cells = Some(changed_cells);
        let canonical_pages = native_commit.as_ref().map_or(&[][..], |frame| &frame.canonical_pages[..]);
        if canonical_pages.iter().any(|(id,_)|!matches!(id,SourceTarget::Paint(_))) {self.changed_cells.as_mut().unwrap().force_all();}
        self.transform_damage.extend(canonical_pages.iter().map(|&(id,coordinate)|(id,page_rect(coordinate))));
        self.transform_damage.sort_unstable_by_key(|&(id,rect)|(id,rect.min_x(),rect.min_y(),rect.max_x(),rect.max_y()));
        self.transform_damage.dedup();
        if local_contacts && !reset && !packet.composite_all {
            dirty = PixelRect::EMPTY;
            let mut include = |id, local| dirty = dirty.union(brush_tiles::document_damage(packet.scene, id, local, packet.document_extent));
            if !reuse_preview {
                for (&id, footprint) in &old_preview_footprints {
                    for &coordinate in footprint {
                        if !self.liquify.as_ref().is_some_and(|l| l.preview_unchanged(id, coordinate)) { include(id, page_rect(coordinate)); }
                    }
                }
            }
            for (batch, planned) in original_batches.iter().zip(&batch_tiles) {
                if (reuse_preview && batch.kind == DabBatchKind::Preview) || is_pooled_contact_batch(batch) {
                    continue;
                }
                for tile in planned {
                    if batch.kind != DabBatchKind::Preview
                        || !self.liquify.as_ref().is_some_and(|l| l.preview_unchanged(batch.target, tile.coordinate))
                    { include(batch.target, scene::scale::Damage::tile_region(tile)); }
                }
            }
            for &(id, region) in &stamp_extra_damage {
                include(id, region);
            }
        }
        for &(layer, bounds) in &self.transform_damage {
            let bounds = pixel_rect(
                bounds.to_rect().translated(layer_core::offsets::point(packet.scene.target_offset(layer))),
                packet.document_extent,
            );
            dirty = dirty.union(bounds);
        }
        for &bounds in &self.document_damage {
            dirty = dirty.union(bounds);
        }
        if packet.composite_all || reset {
            dirty = PixelRect::full(packet.document_extent);
        }

        self.drain_image_decodes(&mut encoder)?;
        let mut publications = [PixelRect::EMPTY; 3];
        let animated = animates(packet.scene) && self.artwork_frame.as_ref().is_none_or(|old| !old.same_evaluation(packet));
        // Newly populated display pages change visible pixels too, even when
        // the document itself did not change (for example after navigation).
        if !dirty.is_empty() || animated || display_rebuilt || !unchanged || self.objects_outstanding()
            || self.scale_display.as_ref().is_some_and(|cache|cache.owes_frame(self,packet)) {
            let mut scene = self.scene.take().map(Ok).unwrap_or_else(|| scene::Scene::new(self))?;
            // A moved target's damage is stored in image coordinates. Round to
            // scene tiles after applying the target's document translation.
            for batch in original_batches {
                if packet.scene.source_owner(batch.target).is_some() {
                    let offset = layer_core::offsets::point(packet.scene.target_offset(batch.target));
                    let mut rect = batch.damage;
                    rect.min.x += offset.x;
                    rect.max.x += offset.x;
                    rect.min.y += offset.y;
                    rect.max.y += offset.y;
                    dirty = dirty.union(pixel_rect(rect, packet.document_extent));
                }
            }
            let result = if self.transforms.as_ref().is_some_and(|t|t.waiting_for_display_input(self.scale_display.as_ref().and_then(|cache|cache.evaluation.fine_capacity()))) {
                Err(GpuRasterError::NotReady)
            } else {scene.compose(self, packet, &mut encoder, &mut work)};
            self.scene = Some(scene);
            publications[0]=match result {
                Err(error) if error.is_preparation_pending()=>PixelRect::EMPTY,
                result=>result?,
            };
        }
        let mut navigator = std::mem::take(&mut self.navigator);
        let navigator_revision = navigator.revision;
        let result = navigator.refresh(self, packet, !dirty.is_empty() || animated || preview_changed || motion_changed || !(same_artwork || same_preview), &mut encoder, &mut work);
        self.navigator = navigator;
        result?;
        if let Some(transforms)=&mut self.transforms {transforms.finish_frame();}
        let mut refined = false;
        if publications[0].is_empty() && navigator_revision == self.navigator.revision && dirty.is_empty() && !animated && original_batches.is_empty() && packet.dabs.is_empty()
            && !work.yielding()
            && self.background_ready.load(std::sync::atomic::Ordering::Acquire)
            && self.scale_display.as_ref().is_some_and(|cache| cache.has_pending_work(self))
            && self.artwork_frame.as_ref().is_some_and(|old|
                old.view.document_to_surface == packet.view.document_to_surface
                    && old.same_artwork(packet))
        {
            let mut scene = self.scene.take().map(Ok).unwrap_or_else(|| scene::Scene::new(self))?;
            let result = scene.refine_display(self, packet, &mut encoder, &mut work);
            self.scene = Some(scene);
            let changed=match result {Err(error) if error.is_preparation_pending()=>PixelRect::EMPTY,result=>result?};
            refined = !changed.is_empty();
            publications[1] = changed;
        }
        if self.scene.as_ref().is_some_and(|scene| scene.holds_drawn_images() && !(animated && scene.prepared_windows())) && !self.scale_display.as_ref().is_some_and(|cache| cache.draws_next(self)) {
            self.scene.as_mut().unwrap().reset_images(None);
        }
        if let Some(scene) = &mut self.scene { scene.release_images(&encoder); }
        if self.transform_preview.is_none() && !reset && packet.dabs.is_empty()
            && packet.dab_batches.is_empty() && packet.restore_rasters.is_empty()
            && !self.moving_pixels.is_empty()
            && let Ok(Some(display)) = self.reduced_transform_request(packet)
        {
            let pixels = self.moving_pixels.clone();
            let mut transforms = self.transforms.take().unwrap();
            let result = transforms.prepare_standby(self, &mut encoder, packet, &pixels, display);
            self.transforms = Some(transforms);
            self.transform_sources = result?;
        }
        let mut frame = artwork::Frame::new(packet);
        frame.scene_preview = self.scene_preview_active;
        let frame = Arc::new(frame);
        let moving = !original_batches.is_empty()
            || animated
            || self.transform_preview.is_some()
            || self.artwork_frame.as_ref().is_none_or(|old| !old.same_artwork(packet));
        self.prefetch_retouch(&frame, moving, &mut encoder)?;
        self.prefetch_regions(&frame,&mut encoder,&mut work)?;
        let busy_interactive = !original_batches.is_empty() || self.transform_preview.is_some();
        let settled = !motion && !reset && !animated && !display_rebuilt && unchanged && dirty.is_empty()
            && original_batches.is_empty() && packet.dabs.is_empty() && native_commit.is_none() && !stamp_merging;
        if match scene::scale::Floor::publish(self,&mut encoder,settled) {Err(error) if error.is_preparation_pending()=>false,result=>result?} {
            let visible=display_mips::view_bounds(packet.view,self.document_extent,0).unwrap_or(PixelRect::EMPTY);
            let holes=self.selected_display_cache().map_or(visible,|cache|cache.hole_area(visible));
            publications[2] = holes;
        }
        let refining = scene::scale::refines_at(self, packet.view);
        if let Some(cache) = self.scale_display.as_mut() {
            cache.reconcile_overview_pairs(refining);
        }
        self.apply_frame_grants(&mut encoder);
        self.uploads.finish(&encoder);
        if let Some(started) = started { cpu_phases[4] = started.elapsed().as_secs_f64() * 1000.; }
        trace_phase.next(c"capy.publication");
        self.telemetry.phase_end(2, &mut encoder);
        self.telemetry.end(encoder.diagnostics());
        self.metrics.command_passes += encoder.pass_count();
        let trim=!moving && self.artwork_frame.as_ref().is_some_and(|old| old.view==packet.view);
        self.retire_display_resources(&mut encoder, trim);
        #[cfg(test)]
        if std::mem::take(&mut self.test.discard_frame) {drop(encoder);return Ok(());}
        self.background_frame = settled;
        if refined { self.hold_background(true, &encoder); }
        let publication=encoder.submission();
        let submitting = web_time::Instant::now();
        self.frame_pace.submitted(&encoder, submitting, paint_cells, paint_is_live);
        let submission = self.submit_observed(encoder, begun, timed)?;
        self.reconcile_stamp_frame();
        self.submitted(painting);
        let changed = publications.iter().any(|damage| !damage.is_empty());
        for damage in publications.into_iter().filter(|damage| !damage.is_empty()) { self.publish(damage); }
        #[cfg(test)]
        { self.test.frame_work = work.counts(); }
        if let Some(liquify)=&mut self.liquify {liquify.publish(packet.scene,packet.dab_batches,&publication);}
        self.telemetry.submitted(&self.queue);
        self.last_submission = Some(submission.clone());
        if let Some(commit) = native_commit {
            self.finish_native_rasters(commit, true)?;
        } else if self.settling.is_none()
            && !stamp_merging
            && let Some((target, pub_rev)) = packet.stamp_publication
            && pub_rev.try_data().is_none()
        {
            let data = self.raster.as_ref().and_then(|r| r.targets.get(&target))
                .map(|c| (**c.contents.data()).clone()).unwrap_or_default();
            let _ = pub_rev.publish(Ok(data));
        }
        if animated || !packet.dabs.is_empty() || artwork_damage || preview_changed || motion_changed || fill_changed
            || self.artwork_frame.as_ref().is_none_or(|old| !old.same_artwork(packet)) {
            self.artwork_revision = self.artwork_revision.wrapping_add(1);
            if let Some(regions) = &mut self.regions { regions.raw.invalidate_tonal(); }
        }
        #[cfg(test)]
        test_support::observe_submitted_artwork(FramePacket {dab_batches:original_batches,..packet}, artwork_revision_before, self.artwork_revision);
        self.artwork_frame = Some(frame);
        self.step_look()?;
        self.prefetch_outline_map(busy_interactive)?;
        self.compose_ink(changed);
        self.preview_producer = if reuse_preview {preview_producer}else {Some(publication)}.filter(|_| preview_retained);
        self.stamp.clear_display_dirty();
        self.transform_damage.clear();
        self.document_damage.clear();
        self.metrics.submissions = self.metrics.submissions.saturating_add(1);
        self.refresh_storage_metrics();
        performance_trace::counter(c"Capy renderer frames", self.metrics.submissions);
        performance_trace::counter(c"Capy command passes", self.metrics.command_passes);
        performance_trace::counter(c"Capy dabs", self.metrics.dabs);
        performance_trace::counter(c"Capy composited pixels", self.metrics.composited_pixels);
        performance_trace::counter(c"Capy display batches", self.metrics.display_composition_submissions);
        performance_trace::counter(c"Capy upload drains", self.metrics.source_upload_submissions);
        performance_trace::counter(c"Capy source upload peak bytes", self.metrics.source_upload_peak_bytes);
        performance_trace::counter(c"Capy restore batches", self.metrics.native_restore_submissions);
        performance_trace::counter(c"Capy paint pages", self.metrics.paint_pages);
        performance_trace::counter(c"Capy preview pages", self.metrics.preview_pages);
        {
            let [hits, misses] = self.source_cache_work();
            let sources = self.source_tiles.borrow();
            performance_trace::counter(c"Capy source resident bytes", sources.gpu_bytes());
            performance_trace::counter(c"Capy source upload limit bytes", sources.upload_limit());
            performance_trace::counter(c"Capy source hits", hits);
            performance_trace::counter(c"Capy source misses", misses);
        }
        if let Some(started) = started {
            cpu_phases[5] = started.elapsed().as_secs_f64() * 1000.;
            for i in (1..cpu_phases.len()).rev() { cpu_phases[i] -= cpu_phases[i - 1]; }
            self.metrics.frame_cpu_ms = cpu_phases;
            self.telemetry
                .cpu
                .push(started.elapsed().as_secs_f32() * 1000.);
        }
        Ok(())
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DabLanes {
    center: layer_core::Point,
    radii: [f32; 2],
    rotation: [f32; 2],
    motion: [f32; 2],
    color_rgba_linear: [f32; 4],
    flow: f32,
    hardness: f32,
    texture_sign: [f32; 2],
    material: [f32; 4],
    previous: [f32; 4],
    contact: [f32; 4],
    previous_contact: [f32; 4],
}

impl From<Dab> for DabLanes {
    fn from(dab: Dab) -> Self {
        let Dab { center, radii, rotation, motion, color_rgba_linear, flow, hardness, texture_sign, material, previous, contact, previous_contact, dilution: _, live: _ } = dab;
        Self { center, radii, rotation, motion, color_rgba_linear, flow, hardness, texture_sign, material, previous, contact, previous_contact }
    }
}

impl DabLanes {
    fn dab(self) -> Dab {
        let Self { center, radii, rotation, motion, color_rgba_linear, flow, hardness, texture_sign, material, previous, contact, previous_contact } = self;
        Dab { center, radii, rotation, motion, color_rgba_linear, flow, hardness, texture_sign, material, previous, contact, previous_contact, dilution: 0., live: Default::default() }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DabGpu {
    dab: DabLanes,
    // Rows of the midpoint nib metric. These depend on the contact, not pixels.
    metric: [f32; 4],
    // Family-specific contact geometry and pigment-film bounds.
    invariants: [f32; 4],
}

fn midpoint_contact(mut dab:Dab)->Dab {
    dab.radii=[(dab.previous[0]+dab.radii[0])*0.5,(dab.previous[1]+dab.radii[1])*0.5].map(|v|v.max(0.005));
    let angle=[dab.previous[2]+dab.rotation[0],dab.previous[3]+dab.rotation[1]];
    let length2=angle[0]*angle[0]+angle[1]*angle[1];
    if length2>0.00001 {dab.rotation=angle.map(|v|v/length2.sqrt().max(0.00001));}
    dab.previous=[dab.radii[0],dab.radii[1],dab.rotation[0],dab.rotation[1]];
    dab
}

impl DabGpu {
    const ZERO: Self = Self {
        dab: DabLanes {
            center: layer_core::Point { x: 0., y: 0. },
            radii: [0.; 2],
            rotation: [0.; 2],
            motion: [0.; 2],
            color_rgba_linear: [0.; 4],
            flow: 0.,
            hardness: 0.,
            texture_sign: [0.; 2],
            material: [0.; 4],
            previous: [0.; 4],
            contact: [0.; 4],
            previous_contact: [0.; 4],
        },
        metric: [0.; 4],
        invariants: [0.; 4],
    };
}

impl From<Dab> for DabGpu {
    fn from(dab: Dab) -> Self {
        let shape=midpoint_contact(dab);
        let axes=shape.radii;
        let rotation=shape.rotation;
        let travel = dab.motion[0].hypot(dab.motion[1]);
        Self { dab: dab.into(), metric: [rotation[0] / axes[0], rotation[1] / axes[0],
            -rotation[1] / axes[1], rotation[0] / axes[1]],
            invariants: [travel, dab.hardness.powi(12), 1., 0.] }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct StyleGpu {
    color: [f32; 4],
    canvas_opacity: [f32; 4],
    guide: [f32; 4],
    grain: [f32; 4],
    flags: [f32; 4],
    edges: [f32; 4],
    material_a: [f32; 4],
    material_b: [f32; 4],
    operation: [u32; 4],
    deformation: [f32; 4],
    render_mode: [f32; 4],
    transport_a: [f32; 4],
    transport_b: [f32; 4],
    contact_a: [f32; 4],
    contact_b: [f32; 4],
    contact_c: [f32; 4],
    grain_axes: [f32; 4],
    contact_d: [f32; 4],
}

impl WgpuRasterizer {
    fn shown_tone(&self, target: SourceTarget) -> u32 {
        self.artwork_frame.as_ref().map_or(0, |frame| color_tone(frame.scene.view(), target))
    }
}
fn color_tone(scene: SceneView<'_>, target: SourceTarget) -> u32 {
    use layer_core::color::{ColorReduction::*, TwoToneColors::*};
    let thousandths = |value: f32| (value.clamp(0., 1.) * 1000.).round() as u32;
    match scene.color_reduction(target) {
        None => 0,
        Some(Grayscale) => 1 << 20,
        Some(TwoTone(tone)) => {
            let kind = match tone.colors { BlackWhite => 2, Black => 3, White => 4 };
            kind << 20 | thousandths(tone.threshold) << 10 | thousandths(tone.alpha_threshold)
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TargetGpu {
    origin_extent: [f32; 4],
    document_extent: [f32; 4],
}

impl TargetGpu {
    fn new(origin: [u32; 2], extent: [u32; 2], document_extent: [u32; 2]) -> Self {
        Self {
            origin_extent: [
                origin[0] as f32,
                origin[1] as f32,
                extent[0] as f32,
                extent[1] as f32,
            ],
            document_extent: [
                document_extent[0] as f32,
                document_extent[1] as f32,
                0.0,
                0.0,
            ],
        }
    }
}

impl StyleGpu {
    fn plain(extent: [u32; 2], color: [f32; 4], opacity: f32) -> Self {
        Self {
            color,
            canvas_opacity: [extent[0] as f32, extent[1] as f32, opacity, 0.0],
            guide: [0.0; 4],
            grain: [0.0; 4],
            flags: [0.0; 4],
            edges: [0.0; 4],
            material_a: [0.0; 4],
            material_b: [0.0; 4],
            operation: [0; 4],
            deformation: [0.0; 4],
            render_mode: [0.0; 4],
            transport_a: [0.0; 4],
            transport_b: [0.0; 4],
            contact_a: [0.0; 4],
            contact_b: [0.0; 4],
            contact_c: [0.0; 4],
            grain_axes: [0.0; 4],
            contact_d: [0.0; 4],
        }
    }

    fn layer(extent: [u32; 2], watercolor: Option<WatercolorLayerStyle>) -> Self {
        let mut result = Self::plain(extent, [0.0; 4], 1.0);
        if let Some(watercolor) = watercolor {
            result.edges = [
                watercolor.wet_edge,
                watercolor.burnt_edge,
                watercolor.edge_width,
                0.0,
            ];
        }
        result
    }

    fn brush(extent: [u32; 2], batch: &DabBatch, block: u32, device: &PipelineDevice, paper: (paper::Grain, f32)) -> Self {
        let mut style = Self::for_brush(extent, &batch.style, batch.first_dab, batch.dab_count, device, paper);
        style.canvas_opacity[3] = f32::from(batch.stroke_start);
        style.operation[2] = block;
        if batch
            .style
            .contact
            .is_some_and(|contact| contact.dry.is_some())
        {
            style.operation[1] = batch
                .preview_end
                .map_or(0, |index| batch.first_dab + index + 1);
        }
        if stable_blender(&batch.style) { style.transport_b[2] = (batch.stroke_id.0 & 0xffffff) as f32; }
        style
    }

    fn for_brush(extent: [u32; 2], style: &layer_render::DabStyle, first: u32, count: u32, device: &PipelineDevice, (paper, relief): (paper::Grain, f32)) -> Self {
        let grain = style.grain.as_ref();
        let mut result = Self::plain(extent, [0.0; 4], style.opacity);
        result.grain = paper.tile;
        result.grain_axes = paper.axes;
        result.flags = [
            f32::from(matches!(style.tip, BrushTip::AnalyticEllipse)),
            f32::from(grain.is_some()),
            relief,
            0.0,
        ];
        if style.copies() > 1 { result.guide = symmetry_words(style.symmetry.map(|symmetry| symmetry.guide)); }
        result.edges[3] = style.rendering.alpha_threshold;
        result.operation = [first, count, 1, u32::from(style.mode == DabMode::Erase)];
        result.deformation = [
            liquify_mode_code(style.deform.mode),
            style.deform.strength,
            style.liquify.as_ref().and_then(|c| c.amount).unwrap_or(-1.),
            style.deform.momentum,
        ];
        result.render_mode = [
            brush_blend_code(style.rendering.blend_mode, style.blend_space, device.hdr(), false) as f32,
            f32::from(style.rendering.accumulation == BrushAccumulation::Uniform),
            f32::from(style.wet_mix.mix_space as u8),
            style.deform.distortion,
        ];
        if style.execution == BrushExecution::Smudge {
            let blender = style.blender;
            result.deformation = [blender.reach, blender.rate, blender.character, blender.scale];
            let tooth = if destination_material::blender(style).paper { grain.map_or(0., |grain| grain.depth) * relief } else { 0. };
            result.transport_a = [tooth, blender.pressure_gain, blender.engagement, blender.recess];
            result.transport_b = [blender.lift, 0., 0., 0.];
        }
        if let Some(contact) = style.contact {
            let strongest = if contact.dry.is_some() { 2. } else { 1. };
            let paper = (contact.paper * grain.map_or(1., |grain| grain.depth)).min(strongest) * relief;
            result.contact_a = [1.0, paper, f32::from(contact.dry.is_some()), contact.edge_roughness];
            let edge_scale = contact.resolved_edge_scale(style.diameter);
            result.contact_b = [
                if contact.edge_relative > 0. { -edge_scale } else { edge_scale },
                contact.fibers,
                contact.fiber_strength,
                0.,
            ];
            result.contact_c = [
                contact.pressure_gain,
                contact.depletion,
                style.diameter,
                f32::from(contact.linear_edge),
            ];
            result.contact_d[2] = f32::from(contact.rectangular);
            if let Some(dry) = contact.dry {
                let hardness = 1. - (1. - dry.loading).powi(2);
                result.material_a = [dry.corner, dry.softness.recip(), hardness, 0.];
                result.material_b[3] = 0.015625 * (dry.softness / 0.05).min(1.).powi(2);
                result.contact_c[0] = 1.;
                result.contact_c[2] = dry.relief_offset;
            }
        }
        // This lane is unused by dry and composite shaders and avoids growing
        // every style upload solely for one material-stage lifecycle bit.
        result.color[3] = f32::from(style.alpha_locked);
        if stable_blender(style) {
            result.deformation[3] = style.blender.cell_size;
            result.transport_b[1] = style.diameter;
        }
        result
    }
}

/// A blend as `blend_codes.wgsl` encodes it: the `LayerBlend` code in bits 0-7,
/// Perceptual documents in bit 8 and float documents in bit 9.
/// Normal needs no flags, so its code is always 0; a clipped Pass Through
/// group composites isolated, as Normal.
pub(crate) fn blend_code(blend: layer_core::LayerBlend, device: &PipelineDevice, space: layer_core::BlendSpace) -> u32 {
    if matches!(blend, layer_core::LayerBlend::Normal | layer_core::LayerBlend::PassThrough) {
        return 0;
    }
    blend.code() | u32::from(space == layer_core::BlendSpace::Perceptual) << 8 | u32::from(device.hdr()) << 9
}

pub(crate) fn brush_blend_code(
    mode: BrushBlendMode,
    space: layer_core::BlendSpace,
    float_doc: bool,
    ordered: bool,
) -> u32 {
    let code = match mode {
        BrushBlendMode::Shade => 29,
        BrushBlendMode::Behind => 30,
        other => layer_core::LayerBlend::from(other).code(),
    };
    code
        | u32::from(space == layer_core::BlendSpace::Perceptual) << 8
        | u32::from(float_doc && !ordered) << 9
        | u32::from(ordered) << 10
}

fn liquify_mode_code(mode: LiquifyMode) -> f32 {
    match mode {
        LiquifyMode::Push => 0.0,
        LiquifyMode::TwirlCounterclockwise => 1.0,
        LiquifyMode::TwirlClockwise => 2.0,
        LiquifyMode::Pinch => 3.0,
        LiquifyMode::Expand => 4.0,
        LiquifyMode::Crystals => 5.0,
        LiquifyMode::Edge => 6.0,
        LiquifyMode::Reconstruct => 7.0,
    }
}

fn batch_pixel_rect(batch: &DabBatch, extent: [u32; 2]) -> PixelRect {
    pixel_rect(batch.damage, extent)
}

fn paints(batch: &DabBatch, extent: [u32; 2]) -> bool {
    batch.dab_count != 0 && !batch_pixel_rect(batch, extent).is_empty()
}

fn dab_candidate_pixels(dab: Dab, extent: [u32; 2]) -> u64 {
    let [cos, sin] = dab.rotation;
    let extent_x = (dab.radii[0] * cos).hypot(dab.radii[1] * sin) + 1.0;
    let extent_y = (dab.radii[0] * sin).hypot(dab.radii[1] * cos) + 1.0;
    let rect = PixelRect::new(
        (dab.center.x - extent_x)
            .floor()
            .max(0.0)
            .min(extent[0] as f32) as u32,
        (dab.center.y - extent_y)
            .floor()
            .max(0.0)
            .min(extent[1] as f32) as u32,
        (dab.center.x + extent_x)
            .ceil()
            .max(0.0)
            .min(extent[0] as f32) as u32,
        (dab.center.y + extent_y)
            .ceil()
            .max(0.0)
            .min(extent[1] as f32) as u32,
    );
    if rect.is_empty() { 0 } else { rect.area() }
}

fn create_style_layout(device: &wgpu::Device) -> bindings::Layout {
    bindings::layout(device, "layer style layout", &[bindings::buffer(
        0,
        wgpu::ShaderStages::VERTEX_FRAGMENT | wgpu::ShaderStages::COMPUTE,
        wgpu::BufferBindingType::Uniform,
        true,
        NonZeroU64::new(mem::size_of::<StyleGpu>() as u64),
    )])
}

fn create_texture_layout(device: &wgpu::Device, filterable: bool) -> bindings::Layout {
    bindings::layout(device, "layer sampled texture layout", &[
        bindings::texture(0, wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE, filterable),
        bindings::sampler(1, wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE, wgpu::SamplerBindingType::Filtering),
    ])
}

fn create_advanced_texture_layout(device: &wgpu::Device) -> bindings::Layout {
    let stages = wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE;
    let entries = (0..2).map(|binding| bindings::texture(binding, stages, true))
        .chain([bindings::sampler(2, stages, wgpu::SamplerBindingType::Filtering)])
        .collect::<Vec<_>>();
    bindings::layout(device, "layer advanced brush texture layout", &entries)
}

fn create_target_layout(device: &wgpu::Device) -> bindings::Layout {
    bindings::layout(device, "layer render target layout", &[
        bindings::buffer(
            0,
            wgpu::ShaderStages::VERTEX_FRAGMENT | wgpu::ShaderStages::COMPUTE,
            wgpu::BufferBindingType::Uniform,
            true,
            NonZeroU64::new(mem::size_of::<TargetGpu>() as u64),
        ),
        bindings::buffer(
            1,
            wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE,
            wgpu::BufferBindingType::Storage { read_only: true },
            false,
            NonZeroU64::new(48),
        ),
    ])
}

fn create_material_layout(device: &PipelineDevice) -> bindings::Layout {
    let stages = wgpu::ShaderStages::COMPUTE;
    let storage = wgpu::BufferBindingType::Storage { read_only: true };
    let entries = (0..12).map(|binding| match binding {
        9 => bindings::buffer(9, stages, storage, false, None),
        4 | 10 | 11 => bindings::float_texture(binding, stages, device),
        _ => bindings::texture(binding, stages, false),
    })
    .chain([bindings::buffer(12, stages, wgpu::BufferBindingType::Uniform, true, NonZeroU64::new(160))])
    .collect::<Vec<_>>();
    bindings::layout(device, "layer material source neighborhood layout", &entries)
}

fn create_style_buffer(device: &wgpu::Device, stride: u64, capacity: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("layer dynamic styles"),
        size: stride * capacity as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn create_target_buffer(device: &wgpu::Device, stride: u64, capacity: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("layer dynamic render targets"),
        size: stride * capacity as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn create_style_bind_group(
    device: &wgpu::Device,
    layout: &bindings::Layout,
    buffer: &wgpu::Buffer,
) -> wgpu::BindGroup {
    bindings::group(device, "layer dynamic style binding", layout, [
        wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer, offset: 0, size: NonZeroU64::new(mem::size_of::<StyleGpu>() as u64), }),
    ])
}

fn create_target_bind_group(
    device: &wgpu::Device,
    layout: &bindings::Layout,
    buffer: &wgpu::Buffer,
    selection: &wgpu::Buffer,
) -> wgpu::BindGroup {
    bindings::group(device, "layer dynamic render target binding", layout, [
        wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer, offset: 0, size: NonZeroU64::new(mem::size_of::<TargetGpu>() as u64), }),
        selection.as_entire_binding(),
    ])
}

fn create_texture_bind_group(
    device: &wgpu::Device,
    layout: &bindings::Layout,
    view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    label: &'static str,
) -> wgpu::BindGroup {
    bindings::group(device, label, layout, [
        wgpu::BindingResource::TextureView(view),
        wgpu::BindingResource::Sampler(sampler),
    ])
}

fn create_advanced_texture_bind_group(
    device: &wgpu::Device,
    layout: &bindings::Layout,
    views: [&wgpu::TextureView; 2],
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    let resources = views.map(wgpu::BindingResource::TextureView).into_iter();
    bindings::group(device, "layer advanced brush textures", layout, resources.chain([wgpu::BindingResource::Sampler(sampler)]))
}

fn create_material_inputs(device:&PipelineDevice,layout:&bindings::Layout,size:Option<NonZeroU64>,key:&bindings::MaterialKey)->wgpu::BindGroup {
    let views:[&wgpu::TextureView;9]=std::array::from_fn(|i|&key.1[i]);
    create_material_bind_group(device,layout,&views,&key.0[0],&key.1[9],&key.1[10],
        wgpu::BindingResource::Buffer(wgpu::BufferBinding {buffer:&key.0[1],offset:0,size}))
}

fn create_material_bind_group(
    device: &PipelineDevice,
    layout: &bindings::Layout,
    views: &[&wgpu::TextureView],
    dabs: &wgpu::Buffer,
    coverage: &wgpu::TextureView,
    reservoir: &wgpu::TextureView,
    sources: wgpu::BindingResource<'_>,
) -> wgpu::BindGroup {
    #[cfg(test)] test_support::PassCounts {material_bind_groups:1,..Default::default()}.record();
    debug_assert_eq!(views.len(), 9);
    let pages = views.iter().copied().map(wgpu::BindingResource::TextureView);
    bindings::group(device, "layer material source neighborhood", layout, pages.chain([
        dabs.as_entire_binding(),
        wgpu::BindingResource::TextureView(coverage),
        wgpu::BindingResource::TextureView(reservoir),
        sources,
    ]))
}

fn views_group<'a>(
    device: &wgpu::Device,
    label: &str,
    layout: &bindings::Layout,
    views: impl IntoIterator<Item = &'a wgpu::TextureView>,
) -> wgpu::BindGroup {
    bindings::group(device, label, layout, views.into_iter().map(wgpu::BindingResource::TextureView))
}

fn create_color_target(
    device: &PipelineDevice,
    extent: [u32; 2],
    label: &'static str,
) -> (wgpu::Texture, wgpu::TextureView) {
    create_target(device, extent, device.working_format(), label)
}

fn create_target(
    device: &wgpu::Device,
    extent: [u32; 2],
    format: wgpu::TextureFormat,
    label: &'static str,
) -> (wgpu::Texture, wgpu::TextureView) {
    #[cfg(test)] crate::scene::sources::gpu_object_created();
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: extent[0],
            height: extent[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST
            | if matches!(format, wgpu::TextureFormat::Rgba32Float | wgpu::TextureFormat::R32Float | wgpu::TextureFormat::Rgba32Uint) {
                wgpu::TextureUsages::STORAGE_BINDING
            } else { wgpu::TextureUsages::empty() },
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn create_page_surface(
    device: &wgpu::Device,
    extent: [u32; 2],
    format: wgpu::TextureFormat,
    label: &'static str,
    tier: &Arc<residency::Tier>,
) -> PageSurface {
    let target = create_target(device, extent, format, label);
    let charge = tier.charge(texture_bytes(&target.0));
    page_surface(target, charge)
}

fn page_surface((texture, view): (wgpu::Texture, wgpu::TextureView), charge: residency::Charge) -> PageSurface {
    PageSurface {
        preview: Default::default(),
        texture,
        view,
        material: Default::default(),
        scene_output: Default::default(),
        charge: Arc::new(charge),
    }
}

struct PipelineLayouts<'a> {
    style: &'a wgpu::BindGroupLayout,
    float_texture: &'a wgpu::BindGroupLayout,
    advanced_texture: &'a wgpu::BindGroupLayout,
    target: &'a wgpu::BindGroupLayout,
    material: &'a wgpu::BindGroupLayout,
    watercolor: &'a wgpu::BindGroupLayout,
}

fn export_shader_source(device: &PipelineDevice, space: layer_core::color::RgbSpace) -> Cow<'static, str> {
    compose_wgsl(&[&view_color::shader(device.working_space(), space), device.float_sampling_wgsl(), include_str!("export.wgsl")])
}

fn compose_wgsl(parts: &[&str]) -> Cow<'static, str> {
    let mut source = String::with_capacity(parts.iter().map(|part| part.len() + 1).sum());
    for part in parts {
        source.push_str(part);
        source.push('\n');
    }
    Cow::Owned(source)
}

fn texture_switch(group: u32, count: usize, function: &str) -> String {
    let mut shader: String =
        (0..count).map(|i| format!("@group({group}) @binding({i}) var source{i}:texture_2d<f32>;\n")).collect();
    shader += &format!("fn {function}(i:u32,p:vec2<i32>)->vec4<f32>{{switch i {{\n");
    shader.extend((0..count).map(|i| format!("case {i}u:{{return textureLoad(source{i},p,0);}}\n")));
    shader + "default:{return vec4(0.);}}}\n"
}

fn symmetry_words(guide: Option<layer_core::Symmetry>) -> [f32; 4] {
    guide.map_or([0.0; 4], |guide| {
        let sections = f32::from(guide.sections);
        [guide.center.x, guide.center.y, guide.axis.y.atan2(guide.axis.x), if guide.mode == layer_core::SymmetryMode::Mirror { sections } else { -sections }]
    })
}

fn create_pipelines(device: &PipelineDevice, layouts: PipelineLayouts<'_>) -> Pipelines {
    let material_layouts = [layouts.target, layouts.material, layouts.advanced_texture];
    let outputs = dry_material::output_layouts(device, false);
    let dry_material = dry_material::Pipelines::new(device, material_layouts,
        device.features().contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES), &outputs);
    let destination_material = destination_material::Pipelines::new(device, material_layouts, outputs);
    let stamp = stamp::pipelines::StampPipelines::new(device, layouts.style, layouts.target, layouts.advanced_texture);
    let watercolor_shader = {
        let device = device.for_recipe();
        Deferred::new(move || {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("layer live watercolor composite shader"),
                source: wgpu::ShaderSource::Wgsl(compose_wgsl(&[&working_color::shader(&device), include_str!("watercolor_floor.wgsl"), include_str!("watercolor_composite.wgsl")])),
            })
        })
    };
    let export_shader = {
        let device = device.for_recipe();
        Deferred::new(move || {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("layer export shader"),
                source: wgpu::ShaderSource::Wgsl(export_shader_source(&device, layer_core::color::RgbSpace::Srgb)),
            })
        })
    };
    let watercolor_pipeline_layout =
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("layer live watercolor composite pipeline layout"),
            bind_group_layouts: &[
                Some(layouts.style),
                Some(layouts.target),
                Some(layouts.watercolor),
            ],
            immediate_size: 0,
        });
    let export_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("layer export pipeline layout"),
        bind_group_layouts: &[Some(layouts.float_texture)],
        immediate_size: 0,
    });
    let paint_blend = wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
    };
    let watercolor_composite = {
        let (device, layout, shader) = (
            device.for_recipe(),
            watercolor_pipeline_layout.clone(),
            watercolor_shader.clone(),
        );
        Deferred::pipeline(move |mode| {
            fullscreen_pipeline_recipe(
                mode,
                &device,
                &layout,
                &shader,
                "fragment_main",
                Some(paint_blend),
                device.working_format(),
                "layer live watercolor composition",
            )
        })
    };
    let watercolor_compute = {
        let output = bindings::layout(device, "watercolor output", &[bindings::storage_texture(
            0, wgpu::ShaderStages::COMPUTE, wgpu::TextureFormat::Rgba32Float, wgpu::StorageTextureAccess::WriteOnly,
        )]);
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("watercolor composition"),
            bind_group_layouts: &[Some(layouts.style), Some(layouts.target), Some(layouts.watercolor), Some(&output)],
            immediate_size: 0,
        });
        (output, Deferred::compute(device, "watercolor composition", &layout, &watercolor_shader, "composite"))
    };
    let export = {
        let (device, layout, shader) =
            (device.for_recipe(), export_layout.clone(), export_shader.clone());
        Deferred::pipeline(move |mode| {
            fullscreen_pipeline_recipe(
                mode,
                &device,
                &layout,
                &shader,
                "fragment_main",
                None,
                EXPORT_FORMAT,
                "layer sRGB export",
            )
        })
    };
    Pipelines {
        dry_material,
        destination_material,
        stamp,
        watercolor_composite,
        watercolor_compute,
        export,
    }
}

#[expect(clippy::too_many_arguments, reason = "Fullscreen pipeline recipes retain explicit shader entry, blend, format, and compilation mode")]
fn fullscreen_pipeline_recipe(
    mode: CompileMode,
    device: &PipelineDevice,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    fragment_entry: &'static str,
    blend: Option<wgpu::BlendState>,
    format: wgpu::TextureFormat,
    label: &'static str,
) -> Compilation<wgpu::RenderPipeline> {
    let target = wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL };
    fullscreen_pipeline_targets_with_constants_recipe(mode, device, layout, shader, fragment_entry, &[Some(target)], &[], label)
}

#[expect(clippy::too_many_arguments, reason = "Fullscreen pipeline recipes retain explicit target states and specialization constants")]
fn fullscreen_pipeline_targets_with_constants_recipe(
    mode: CompileMode,
    device: &PipelineDevice,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    fragment_entry: &'static str,
    targets: &[Option<wgpu::ColorTargetState>],
    constants: &[(&str, f64)],
    label: &'static str,
) -> Compilation<wgpu::RenderPipeline> {
    let targets: Vec<_> = targets.iter().map(|target| target.clone().map(|mut target| {
        target.blend = device.attachment_blend(target.format, target.blend); target
    })).collect();
    mode.render(
        device,
        &wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vertex_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some(fragment_entry),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants,
                    ..Default::default()
                },
                targets: &targets,
            }),
            multiview_mask: None,
            cache: None,
        },
    )
}

fn fullscreen_pipeline(
    device: &PipelineDevice,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    fragment_entry: &'static str,
    blend: Option<wgpu::BlendState>,
    format: wgpu::TextureFormat,
    label: &'static str,
) -> Deferred<wgpu::RenderPipeline> {
    let (device, layout, shader) = (device.for_recipe(), layout.clone(), shader.clone());
    Deferred::pipeline(move |mode| fullscreen_pipeline_recipe(mode, &device, &layout, &shader, fragment_entry, blend, format, label))
}

fn style_bytes(style: &StyleGpu) -> &[u8] {
    // SAFETY: StyleGpu is repr(C), contains only four-byte scalar arrays, and
    // has no padding.
    unsafe {
        std::slice::from_raw_parts(
            (style as *const StyleGpu).cast::<u8>(),
            mem::size_of::<StyleGpu>(),
        )
    }
}

fn target_bytes(target: &TargetGpu) -> &[u8] {
    // SAFETY: TargetGpu is repr(C), contains only f32 arrays, and has no padding.
    unsafe {
        std::slice::from_raw_parts(
            (target as *const TargetGpu).cast::<u8>(),
            mem::size_of::<TargetGpu>(),
        )
    }
}

fn preview_block(document_to_surface: [f32; 6]) -> u32 {
    1 << display_mips::view_level(document_to_surface, 3).unwrap_or(0).min(2)
}

pub(crate) fn dab_bytes(dabs: &[DabGpu]) -> &[u8] {
    // SAFETY: DabGpu is repr(C), has no padding, and contains only f32 fields.
    unsafe { std::slice::from_raw_parts(dabs.as_ptr().cast::<u8>(), mem::size_of_val(dabs)) }
}

#[cfg(test)]
mod canvas_transition_tests;
#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn fixtures() -> &'static [layer_core::EffectDefinition] {
        layer_core::bundled_effect_catalog().filters()
    }
    pub(super) fn fixture(id: &str) -> &'static layer_core::EffectDefinition {
        layer_core::bundled_effect_catalog().get(id).unwrap()
    }
    pub(super) fn with_time_controls(
        mut program: layer_core::EffectProgram,
    ) -> layer_core::EffectProgram {
        program.time = true;
        let mut parameters = program.parameters.to_vec();
        parameters.extend([
            layer_core::EffectParameter {
                opaque: false,
                dimension: Default::default(),
                page: None, visible_when: None, soft_bounds: None, mapping: Default::default(),
                key: "animate".into(),
                label: "Animate".into(),
                section: Some("Animation".into()),
                kind: layer_core::EffectParameterKind::Toggle,
                default: layer_core::EffectValue::Toggle(true),
            },
            layer_core::EffectParameter {
                opaque: false,
                dimension: Default::default(),
                page: None, visible_when: None, soft_bounds: None, mapping: Default::default(),
                key: "time".into(),
                label: "Frozen time".into(),
                section: Some("Animation".into()),
                kind: layer_core::EffectParameterKind::Number {
                    min: 0.,
                    max: 3600.,
                    step: 0.1,
                    decimals: 2,
                    unit: "s".into(),
                },
                default: layer_core::EffectValue::Number(0.),
            },
        ]);
        program.parameters = parameters.into();
        program
    }
    mod adjustments;
    mod blend_modes;
    mod blend_space;
    mod blenders;
    mod brush_blending;
    mod speed_ends;
    mod tip_images;
    pub(crate) mod image_windows;
    mod pass_through;
    mod live_windows;
    mod cold_paint;
    mod color_picker;
    mod curve_reference;
    mod filter_library;
    mod filter_spaces;
    pub(crate) mod native_effects;
    mod view_color;
    use crate::test_support::packet;
    use layer_core::{BrushDeform, BrushRendering, BrushWetMix, Point, Rect};
    use layer_core::authored::OccurrenceHandle;
    use layer_core::SceneView;
use layer_render::{DabBatchKind, DabStyle, FramePacket, ViewState};
    use std::sync::Arc;

    fn test_view() -> ViewState {
        ViewState {
            width_px: 128,
            height_px: 128,
            document_to_surface: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        }
    }

    pub(crate) fn test_dab(center: [f32; 2], color: [f32; 4], flow: f32) -> Dab {
        Dab {
            center: Point {
                x: center[0],
                y: center[1],
            },
            radii: [20.0, 20.0],
            rotation: [1.0, 0.0],
            dilution: 0.0, motion: [0.0, 0.0],
            color_rgba_linear: color,
            flow,
            hardness: 1.0,
            texture_sign: [1.0, 1.0],
            material: [0.0, 0.0, 1.0, 0.0],
            previous: [0.0; 4],
            contact: [0.0; 4],
            previous_contact: [0.0; 4],
            live: Default::default(),
        }
    }

    pub(crate) fn test_style(execution: BrushExecution) -> DabStyle {
        DabStyle {
            second_brush: None,
            second_color_tip: None,
            stroke_color: None,
            recursive_opacity: 1.,
            second_color: [0.; 3],
            random_turn: 0.,
            grain_seed: None,
            diameter: 48.,
            spacing: 0.12,
            opacity: 1.,
            alpha_locked: false,
            selection: None,
            tip: BrushTip::AnalyticEllipse,
            tip_colors: Default::default(),
            tip_bounds: Default::default(),
            watercolor_tip: layer_core::WatercolorTip::Round,
            follow_direction: 0.,
            mode: DabMode::Paint,
            execution,
            grain: None,
            paper: None,
            rendering: BrushRendering::default(),
            wet_mix: BrushWetMix::default(),
            transport: None,
            deform: BrushDeform::default(),
            blender: layer_core::BrushBlender::default(),
            liquify: None,
            contact: None,
            full_contacts_cover_end_pose: false,
            retouch: None,
            blend_space: layer_core::BlendSpace::Linear,
            ordered_stamp: false,
            classic_tip_lod: false,
            sharp_grain: false,
            recursive_mixing: false,
            burnt_edge_blend: layer_core::BrushBlendMode::Multiply,
            gamma_blend: false,
            native_grain: true,
            grain_ceiling_mapped: false,
            wide_on_screen: false,
            pooled_contact: false,
            symmetry: None,
        }
    }

    pub(crate) fn unfed_erase_style() -> DabStyle {
        DabStyle {
            mode: DabMode::Erase,
            contact: Some(layer_core::BrushContact::default()),
            ..test_style(BrushExecution::Dry)
        }
    }

    #[test]
    fn thumbnails_frame_nontransparent_pixels_and_show_paper_and_checkerboard() {
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).expect("physical GPU required");
        use layer_core::authored::*;
        let mut document = layer_core::Document::new(PortableId::random(), 128, 128,
            layer_core::DocumentNames { paint: "Small mark".into(), paper: "Paper".into() });
        let paper = document.scene().order()[1];
        let paint = document.scene().source_target(document.scene().order()[0]).unwrap();
        let mut dab = test_dab([40., 100.], [1., 0., 0., 1.], 1.);
        dab.radii = [3., 6.];
        let mut batch = crate::test_support::dab_batch(
            paint,
            test_style(BrushExecution::Dry),
            Rect { min: Point { x: 32., y: 92. }, max: Point { x: 48., y: 108. } },
        );
        let frame =
            |r: &mut WgpuRasterizer, document: &layer_core::Document, dabs: &[Dab], batches: &[DabBatch]| {
                crate::test_support::submit_settled(r, FramePacket {
                    view: test_view(),
                    dabs,
                    dab_batches: batches,
                    ..packet(document.scene(), [128, 128])
                });
            };
        let preview = |r: &mut WgpuRasterizer, target| crate::source_thumbnails::tests::thumbnail(r, target);
        frame(&mut r, &document, &[dab], std::slice::from_ref(&batch));
        let image = preview(&mut r, layer_render::ThumbnailTarget::Source(paint));
        let red = image
            .as_chunks::<4>().0.iter()
            .filter(|p| p[0] > 200 && p[1] < 100)
            .count();
        assert!(
            red > 150,
            "small antialiased 6x12 mark must fill the preview, got {red} pixels"
        );
        let colored_rows: Vec<_> = image
            .as_chunks::<{ 32 * 4 }>().0.iter()
            .enumerate()
            .filter(|(_, row)| row.as_chunks::<4>().0.iter().any(|p| p[0] > p[1].saturating_add(5)))
            .map(|(y, _)| y)
            .collect();
        assert!(
            colored_rows.last().unwrap() - colored_rows.first().unwrap() >= 27,
            "crop retains antialias fringe and fills height"
        );
        assert!(image.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
        assert_ne!(
            image[0],
            image[4 * 4],
            "checker squares remain visible beside cropped mark"
        );
        assert!(
            preview(&mut r, layer_render::ThumbnailTarget::Occurrence(paper))
                .as_chunks::<4>().0.iter()
                .all(|p| p[..3] == [255; 3])
        );
        native_effects::set_effect(&mut document, paper, "color", layer_core::EffectValue::Color(
            layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [1., 0., 0., 1.]).unwrap()));
        document.artwork.occurrences.get_mut(paper).unwrap().opacity = 0.25;
        frame(&mut r, &document, &[], &[]);
        assert!(preview(&mut r, layer_render::ThumbnailTarget::Occurrence(paper)).as_chunks::<4>().0.iter().all(|p| *p == [255, 0, 0, 255]), "thumbnail shows the fill content without its layer opacity");
        native_effects::solid_color(&mut document, paper);
        native_effects::set_effect(&mut document, paper, "color", layer_core::EffectValue::Color(
            layer_core::color::RgbColor { rgba: [1., 1., 1., 0.], ..layer_core::color::RgbColor::WHITE }));
        frame(&mut r, &document, &[], &[]);
        let transparent_paper = preview(&mut r, layer_render::ThumbnailTarget::Occurrence(paper));
        assert_eq!(&transparent_paper[..4], [255; 4]);
        assert_eq!(&transparent_paper[4 * 4..][..4], [204, 204, 204, 255]);
        assert_ne!(transparent_paper[0], transparent_paper[4 * 4]);
        assert!(
            transparent_paper
                .as_chunks::<4>().0.iter()
                .all(|p| p[0] == p[1] && p[1] == p[2])
        );
        // Previously allocated pages must not contribute empty bounds after erase.
        batch.style.mode = DabMode::Erase;
        dab.radii = [10., 10.];
        frame(&mut r, &document, &[dab], &[batch]);
        let empty = preview(&mut r, layer_render::ThumbnailTarget::Source(paint));
        assert_eq!(empty, transparent_paper);
    }

    #[test]
    fn zoomed_out_previews_evaluate_paint_in_blocks_no_larger_than_a_surface_pixel() {
        let scaled = |scale: f32| [scale, 0., 0., scale, 0., 0.];
        assert_eq!(preview_block(scaled(1.)), 1);
        assert_eq!(preview_block(scaled(0.6)), 1);
        assert_eq!(preview_block(scaled(0.3)), 2);
        assert_eq!(preview_block(scaled(0.2)), 4);
        assert_eq!(preview_block(scaled(0.1)), 4);
        let (sin, cos) = 0.7_f32.sin_cos();
        assert_eq!(preview_block([0.1 * cos, 0.1 * sin, -0.1 * sin, 0.1 * cos, 40., 9.]), 4);
    }

    #[test]
    fn a_renderer_held_by_value_leaves_a_debug_test_thread_room_for_its_constructor_copies() {
        assert!(mem::size_of::<WgpuRasterizer>() <= 32 << 10, "{} B renderer", mem::size_of::<WgpuRasterizer>());
    }

    #[test]
    fn gpu_records_match_shader_layouts() {
        let spans = |source: &str| {
            let module = naga::front::wgsl::parse_str(source).unwrap();
            module.types.iter().filter_map(|(_, declared)| match declared.inner {
                naga::TypeInner::Struct { span, .. } => Some((declared.name.clone()?, span as usize)),
                _ => None,
            }).collect::<std::collections::HashMap<_, _>>()
        };
        let brush = spans(include_str!("brush_types.wgsl"));
        assert_eq!(brush["Dab"], mem::size_of::<DabGpu>());
        assert_eq!(brush["Style"], mem::size_of::<StyleGpu>());
        let mask = dry_material::material_source(Default::default(), pipeline_device::float_sampling_wgsl(true),
            dry_material::Entries::Kernel(dry_material::Start::Stored, dry_material::Blend::Normal), u32::MAX, MaterialOperation::Mask);
        assert_eq!(spans(&mask)["Target"], mem::size_of::<TargetGpu>());
    }

    #[test]
    fn empty_4k_layers_allocate_no_layer_pixels() {
        let mut renderer = WgpuRasterizer::new_native_headless(Default::default()).expect("physical GPU is required");
        renderer.resize_surface(4096, 4096).unwrap();
        let mut artwork = layer_core::authored::Artwork::new([4096, 4096]).unwrap();
        for id in 1..=128 {
            crate::test_support::add_paint(&mut artwork, format!("Layer {id}"), [4096, 4096]);
        }
        let unused=layer_core::raster::RasterRevision::pending();unused.publish(Err("unused library source failed".into())).unwrap();
        artwork.paint.insert(layer_core::authored::PortableId::random(),layer_core::authored::PaintSource { domain:[4096;2],raster:unused,base: None,operations:Arc::default()}).unwrap();
        let index = Arc::new(layer_core::authored::SceneIndex::build(&artwork).unwrap());
        let idle = renderer.raster_tiers.paint.used();
        renderer
            .submit(FramePacket {
                view: ViewState { width_px: 4096, height_px: 4096, document_to_surface: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], },
                reset_layers: true,
                ..packet(SceneView::new(&artwork, &index), [4096, 4096])
            })
            .unwrap();
        renderer.wait_idle().unwrap();
        let metrics = renderer.metrics();
        assert_eq!(metrics.paint_pages, 0);
        assert_eq!(renderer.raster_tiers.paint.used(), idle);
    }

    #[test]
    fn clipped_empty_damage_never_visits_a_page() {
        for extent in [[1537, 769], [1536, 768]] {
            for rect in [
                Rect {
                    min: Point { x: 1280., y: -900. },
                    max: Point { x: 2000., y: -1. },
                },
                Rect {
                    min: Point { x: -900., y: 270. },
                    max: Point { x: -1., y: 700. },
                },
                Rect {
                    min: Point { x: 2000., y: 270. },
                    max: Point { x: 3000., y: 700. },
                },
                Rect {
                    min: Point { x: 270., y: 1000. },
                    max: Point { x: 700., y: 2000. },
                },
            ] {
                let clipped = pixel_rect(rect, extent);
                assert!(clipped.is_empty());
                assert_eq!(page_coordinates(clipped).count(), 0, "{rect:?}, {extent:?}");
                assert_eq!(clipped.area(), 0);
                assert!(clipped.page_local([5, 0]).is_empty());
            }
        }
        assert_eq!(PixelRect::EMPTY.area(), 0);
    }

    #[test]
    fn pixel_rect_subtraction_preserves_every_pixel_outside_the_overlap() {
        let outer = PixelRect::new(10, 20, 90, 100);
        let overlap = PixelRect::new(30, 40, 70, 80);
        let pieces = outer.subtract(overlap);
        assert_eq!(
            pieces.iter().map(|piece| piece.area()).sum::<u64>(),
            outer.area() - overlap.area()
        );
        assert!(
            pieces
                .iter()
                .all(|piece| piece.intersect(overlap).is_empty())
        );
    }
}

#[cfg(test)]
mod content_bounds_tests;
#[cfg(test)]
mod artwork_sample_tests;
#[cfg(test)]
mod artwork_statistics_tests;
#[cfg(test)]
mod levels_statistics_tests;
#[cfg(test)]
mod curves_calibration_tests;
#[cfg(test)]
mod lut3d_tests;
#[cfg(target_arch = "wasm32")]
impl WgpuRasterizer {
    pub fn set_browser_image_decoder(&mut self, worker: BrowserImageDecoder) { self.browser_image_decoder = Some(worker); }
    pub fn set_browser_raster_decoder(&mut self, worker: BrowserRasterDecoder) { self.browser_raster_decoder = Some(worker); }
    #[cfg(target_arch = "wasm32")]
    pub fn set_browser_nearest_coordinate_decoder(&mut self, worker: BrowserNearestCoordinateDecoder) { self.browser_nearest_coordinate_decoder = Some(worker); }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod package_render_tests;

#[cfg(feature = "bake")]
pub fn bundled_preview_webp(width: u32, height: u32, rgba: &[u8]) -> webpkit::Result<Vec<u8>> {
    let image = webpkit::ImageRef::new(webpkit::Dimensions::new(width, height)?, webpkit::PixelLayout::Rgba8, rgba)?;
    webpkit::Encoder::lossy().quality(90).effort(webpkit::Effort::Best).encode_ref(image)
}

#[cfg(test)]
mod dry_preview_tests;

struct CompletionFlag(Arc<std::sync::atomic::AtomicBool>);
impl Drop for CompletionFlag {fn drop(&mut self) {self.0.store(true,std::sync::atomic::Ordering::Release);}}

struct InFlightCompletion(Arc<std::sync::atomic::AtomicU32>);
impl Drop for InFlightCompletion {fn drop(&mut self) {self.0.fetch_sub(1,std::sync::atomic::Ordering::AcqRel);}}
