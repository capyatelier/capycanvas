//! GPU-only viewport presentation shared by toolkit surfaces and WebGPU.

use crate::{BackdropBlurStyle, BackdropRegion, GpuRasterError, SdrSurfaceColor, Uploads, WgpuRasterizer};
use layer_render::{CanvasRenderer, CursorSegment, ViewState};

pub(super) const CAMERA_SIZE: u64 = 672;
const CAMERA_FLOATS: usize = 168;
const SOURCE_CAMERA: u32 = 768;
const CAPTURE_CAMERA: u32 = 1536;
const SHARP_CAMERA: u32 = 2304;
const SHARP_RAIL_IDLE_FRAMES: u64 = 8;

/// The viewport shader for `format` and `color`. `paper` keeps the paper
/// lighting code; `plain` leaves out selections, crop, proof, screen marks,
/// clipping stripes, fill reveal and the moving split.
pub(super) fn viewport_shader(device: &crate::PipelineDevice, format: wgpu::TextureFormat, color: SdrSurfaceColor, paper: bool, plain: bool) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(match (paper, plain) {
            (false, false) => "viewport shader",
            (true, false) => "viewport shader with paper lighting",
            (false, true) => "plain viewport shader",
            (true, true) => "plain viewport shader with paper lighting",
        }),
        source: wgpu::ShaderSource::Wgsl(
            format!(
                "const PAPER:bool={};\nconst PLAIN:bool={};\nconst VIEW_8BIT:bool={};\nconst VIEW_SRGB_ATTACHMENT:bool={};\nconst VIEW_FLOAT16:bool={};\nconst VIEW_WHITE_SCALE:f32={};\nconst VIEW_PQ:bool={};\nconst VIEW_EXTENDED_SRGB:bool={};\nconst SCREEN_SAMPLE_STRIDE:u32={}u;\nconst CANVAS_SPACE:u32={}u;\nconst VIEW_SRGB:bool={};\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
                paper,
                plain,
                matches!(format,wgpu::TextureFormat::Rgba8Unorm|wgpu::TextureFormat::Bgra8Unorm|wgpu::TextureFormat::Rgba8UnormSrgb|wgpu::TextureFormat::Bgra8UnormSrgb),
                format.is_srgb(),
                format == wgpu::TextureFormat::Rgba16Float,
                if color == SdrSurfaceColor::WindowsScrgb { 2.5375 } else { 1. },
                color == SdrSurfaceColor::Bt2100Pq,
                color == SdrSurfaceColor::ExtendedSrgb,
                crate::present_screen::SAMPLE_STRIDE,
                crate::working_color::space_id(device.working_space()),
                color.primaries() == layer_core::color::RgbSpace::Srgb,
                crate::view_color::matrix_shader("view_bt2020", layer_core::color::hdr::srgb_to_bt2020()),
                crate::view_color::shader(device.working_space(), color.primaries()),
                concat!(include_str!("sdr_color.wgsl"), "\n", include_str!("dither.wgsl")),
                crate::view_color::hdr_shader(device.working_space(), color.primaries()),
                concat!(include_str!("float_number.wgsl"), "\n", include_str!("guide_luminance.wgsl"), "\n", include_str!("hdr_view.wgsl")),
                concat!(include_str!("tetrahedron.wgsl"), "\n", include_str!("proof_view.wgsl")),
                [device.float_sampling_wgsl(), include_str!("area_sample.wgsl"), include_str!("mapped_sample.wgsl"), include_str!("paper_shade.wgsl"), crate::selection_clip::addressing_wgsl(), include_str!("present.wgsl")].join("\n").replace("resample.", "camera.mapped."),
                crate::view_color::checker_shader(),
                include_str!("present_screen.wgsl")
            )
            .into(),
        ),
    })
}

/// A native UI's document overview, sampled from the existing GPU image.
/// Bounds and work-area corners use physical target-surface pixels. Hosts can
/// place it in their main viewport or a retained native Navigator surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverviewPlacement {
    pub bounds: [f32; 4],
    /// Visible part of the image after native scrolling/overflow clipping.
    /// None uses the complete image bounds without changing its UV mapping.
    pub clip: Option<[f32; 4]>,
    pub work_area: [[f32; 2]; 4],
    pub outline_linear: [f32; 3],
    pub scale: f32,
    pub opacity: f32,
}

impl OverviewPlacement {
    fn packed(self) -> Option<[f32; 21]> {
        let [x, y, w, h] = self.bounds;
        let [[ax, ay], [bx, by], [cx, cy], [dx, dy]] = self.work_area;
        let [r, g, b] = self.outline_linear;
        let opacity = self.opacity.clamp(0., 1.);
        let [clip_x, clip_y, clip_w, clip_h] = self.clip.unwrap_or(self.bounds);
        let data = [
            x, y, w, h, ax, ay, bx, by, cx, cy, dx, dy, r, g, b, opacity, self.scale,
            clip_x, clip_y, clip_w, clip_h,
        ];
        (w > 0.
            && h > 0.
            && self.scale > 0.
            && self.opacity > 0.
            && clip_w > 0.
            && clip_h > 0.
            && data.iter().all(|v| v.is_finite()))
        .then_some(data)
    }
}

#[cfg(any(target_os = "android", target_os = "linux", target_os = "windows"))]
pub fn surface_supports_identity_transform(
    surface: &wgpu::Surface<'_>,
    adapter: &wgpu::Adapter,
) -> Result<bool, String> {
    match unsafe { (surface.as_hal::<wgpu::hal::api::Vulkan>(), adapter.as_hal::<wgpu::hal::api::Vulkan>()) } {
        (Some(surface), Some(adapter)) => surface
            .supports_identity_transform(&adapter)
            .map_err(|error| error.to_string()),
        _ => Ok(true),
    }
}

#[cfg(not(any(target_os = "android", target_os = "linux", target_os = "windows")))]
pub fn surface_supports_identity_transform(
    _surface: &wgpu::Surface<'_>,
    _adapter: &wgpu::Adapter,
) -> Result<bool, String> {
    Ok(true)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TargetRetention {
    #[default]
    Discarded,
    Kept,
    Copied,
}

impl TargetRetention {
    pub fn for_surface(config: &wgpu::SurfaceConfiguration) -> Self {
        if config.present_mode == wgpu::PresentMode::SharedDemandRefresh {
            Self::Kept
        } else if config.usage.contains(wgpu::TextureUsages::COPY_DST) {
            Self::Copied
        } else {
            Self::Discarded
        }
    }
}

struct RetainedImage {
    texture: wgpu::Texture,
    current: bool,
}

#[derive(Clone, Debug)]
pub struct PresentedCanvasFrame {
    pub document: layer_core::PortableId,
    pub texture: wgpu::Texture,
    pub view: ViewState,
    pub document_extent: [u32; 2],
    pub quarter_turns: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaperCopyRegion {
    pub origin: [u32; 2],
    pub extent: [u32; 2],
    pub placement: [f32; 4],
    pub matches_document: bool,
}

#[derive(Clone, Debug)]
pub struct PresentedPaperCopy {
    pub texture: wgpu::Texture,
    pub placement: [f32; 4],
    pub matches_document: bool,
}

pub fn presented_paper_copy_region(
    texture_extent: [u32; 2],
    view: ViewState,
    document_extent: [u32; 2],
    quarter_turns: u32,
) -> Option<PaperCopyRegion> {
    let [tex_w, tex_h] = texture_extent;
    let [doc_w, doc_h] = document_extent;
    if quarter_turns != 0 || tex_w == 0 || tex_h == 0 || doc_w == 0 || doc_h == 0 {
        return None;
    }
    let [a, b, c, d, tx, ty] = view.document_to_surface;
    if ![a, b, c, d, tx, ty].into_iter().all(f32::is_finite) {
        return None;
    }
    let det = a * d - b * c;
    if !det.is_finite() || det.abs() < 1.0e-8 {
        return None;
    }
    let upright_unflipped = a > 1.0e-4 && d > 1.0e-4 && b.abs() <= 1.0e-3 && c.abs() <= 1.0e-3;
    if upright_unflipped {
        let paper_x0 = tx;
        let paper_y0 = ty;
        let paper_x1 = tx + a * doc_w as f32;
        let paper_y1 = ty + d * doc_h as f32;
        let paper_w = paper_x1 - paper_x0;
        let paper_h = paper_y1 - paper_y0;
        if paper_w < 1.0 || paper_h < 1.0 {
            return None;
        }
        let vis_x0 = (paper_x0.ceil() as i64).clamp(0, tex_w as i64) as u32;
        let vis_y0 = (paper_y0.ceil() as i64).clamp(0, tex_h as i64) as u32;
        let vis_x1 = (paper_x1.floor() as i64).clamp(0, tex_w as i64) as u32;
        let vis_y1 = (paper_y1.floor() as i64).clamp(0, tex_h as i64) as u32;
        if vis_x1 <= vis_x0 || vis_y1 <= vis_y0 {
            return None;
        }
        let fully_visible = paper_x0 >= -0.5
            && paper_y0 >= -0.5
            && paper_x1 <= tex_w as f32 + 0.5
            && paper_y1 <= tex_h as f32 + 0.5;
        let placement = if fully_visible {
            [0.0, 0.0, 1.0, 1.0]
        } else {
            let u0 = ((vis_x0 as f32 - paper_x0) / paper_w).clamp(0.0, 1.0);
            let v0 = ((vis_y0 as f32 - paper_y0) / paper_h).clamp(0.0, 1.0);
            let u1 = ((vis_x1 as f32 - paper_x0) / paper_w).clamp(0.0, 1.0);
            let v1 = ((vis_y1 as f32 - paper_y0) / paper_h).clamp(0.0, 1.0);
            if u1 <= u0 || v1 <= v0 {
                return None;
            }
            [u0, v0, u1, v1]
        };
        return Some(PaperCopyRegion {
            origin: [vis_x0, vis_y0],
            extent: [vis_x1 - vis_x0, vis_y1 - vis_y0],
            placement,
            matches_document: fully_visible,
        });
    }

    let w = doc_w as f32;
    let h = doc_h as f32;
    let corners = [
        [tx, ty],
        [tx + a * w, ty + b * w],
        [tx + c * h, ty + d * h],
        [tx + a * w + c * h, ty + b * w + d * h],
    ];
    let min_x = corners.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min);
    let min_y = corners.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min);
    let max_x = corners.iter().map(|p| p[0]).fold(f32::NEG_INFINITY, f32::max);
    let max_y = corners.iter().map(|p| p[1]).fold(f32::NEG_INFINITY, f32::max);
    if max_x - min_x < 1.0 || max_y - min_y < 1.0 {
        return None;
    }
    let vis_x0 = (min_x.floor() as i64).clamp(0, tex_w as i64) as u32;
    let vis_y0 = (min_y.floor() as i64).clamp(0, tex_h as i64) as u32;
    let vis_x1 = (max_x.ceil() as i64).clamp(0, tex_w as i64) as u32;
    let vis_y1 = (max_y.ceil() as i64).clamp(0, tex_h as i64) as u32;
    if vis_x1 <= vis_x0 || vis_y1 <= vis_y0 {
        return None;
    }
    Some(PaperCopyRegion {
        origin: [vis_x0, vis_y0],
        extent: [vis_x1 - vis_x0, vis_y1 - vis_y0],
        placement: [0.0, 0.0, 1.0, 1.0],
        matches_document: false,
    })
}

pub fn copy_presented_paper(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    frame: &PresentedCanvasFrame,
) -> Option<PresentedPaperCopy> {
    let size = frame.texture.size();
    let region = presented_paper_copy_region(
        [size.width, size.height],
        frame.view,
        frame.document_extent,
        frame.quarter_turns,
    )?;
    let copy = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("presented paper hero copy"),
        size: wgpu::Extent3d {
            width: region.extent[0],
            height: region.extent[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: frame.texture.format(),
        usage: wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("presented paper hero copy"),
    });
    encoder.copy_texture_to_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &frame.texture,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: region.origin[0],
                y: region.origin[1],
                z: 0,
            },
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyTextureInfo {
            texture: &copy,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::Extent3d {
            width: region.extent[0],
            height: region.extent[1],
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);
    Some(PresentedPaperCopy {
        texture: copy,
        placement: region.placement,
        matches_document: region.matches_document,
    })
}

pub(super) struct Recipes {
    pipeline: crate::Deferred<wgpu::RenderPipeline>,
    surround: crate::Deferred<wgpu::RenderPipeline>,
    transition: crate::present_transition::TransitionRecipes,
    cursor: crate::Deferred<wgpu::RenderPipeline>,
    layout: crate::bindings::Layout,
    shader: wgpu::ShaderModule,
    pipeline_layout: wgpu::PipelineLayout,
    cursor_icons: wgpu::BindGroup,
    picker: std::sync::OnceLock<crate::Deferred<wgpu::RenderPipeline>>,
    screen: std::sync::OnceLock<crate::present_screen::Recipes>,
    backdrop: std::sync::OnceLock<crate::backdrop_blur::Recipes>,
    paper: std::sync::OnceLock<crate::Deferred<wgpu::RenderPipeline>>,
    plain: [std::sync::OnceLock<crate::Deferred<wgpu::RenderPipeline>>; 2],
    overviews: [std::sync::OnceLock<crate::Deferred<wgpu::RenderPipeline>>; 2],
}

const SURFACE_IMAGES: u64 = 3;
const ELEVATED_IDLE_FRAMES: u32 = 8;

struct ElevatedBackdropSlot {
    blur: crate::backdrop_blur::BackdropBlur,
    idle_frames: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum GlassSource {
    #[default]
    None,
    Still,
    Artwork,
    Held(u64),
}

struct ChromeLayerOverlay {
    pipeline: wgpu::RenderPipeline,
    group: wgpu::BindGroup,
    texture: wgpu::Texture,
    coverage: Vec<crate::pixel_rect::PixelRect>,
    blur_group: Option<wgpu::BindGroup>,
}

impl ChromeLayerOverlay {
    fn ensure_blur_group(&mut self, device: &wgpu::Device, layout: &crate::bindings::Layout) -> &wgpu::BindGroup {
        self.blur_group.get_or_insert_with(|| chrome_group(device, layout, &self.texture))
    }
}

fn chrome_group(device: &wgpu::Device, layout: &crate::bindings::Layout, texture: &wgpu::Texture) -> wgpu::BindGroup {
    crate::bindings::group(device, "backdrop chrome", layout, [wgpu::BindingResource::TextureView(&texture.create_view(&Default::default()))])
}

struct BackdropStill {
    texture: wgpu::Texture,
    group: wgpu::BindGroup,
    paper: [f32; 4],
    blurred: bool,
}

struct SharpRailArtworkSource<'a> {
    pipeline: &'a wgpu::RenderPipeline,
    surround_pipeline: &'a wgpu::RenderPipeline,
    artwork: crate::pixel_rect::PixelRect,
    presentation: crate::DrawingPresentation,
    camera: [f32; CAMERA_FLOATS],
    stand_in: bool,
    lit: bool,
    bindings_changed: bool,
}

struct PendingPresentCommit {
    view: (ViewState, [f32; 4], u32, f32),
    last_artwork_pipeline: Option<wgpu::RenderPipeline>,
    bind_group: Option<wgpu::BindGroup>,
    camera_data: [f32; CAMERA_FLOATS],
    document_extent: [u32; 2],
    shade_data: Option<[f32; 24]>,
    overviews: Vec<[f32; 21]>,
    held_navigator_visible: bool,
    fade: layer_render::CanvasFade,
    overview_buffer: Option<wgpu::Buffer>,
    drawing: crate::DrawingPresentation,
    scene_preview: bool,
    selection_overlay: Option<layer_render::SelectionOverlay>,
    variant: (bool, bool),
    fill_reveal: Option<layer_render::FillReveal>,
    overview_only: bool,
    started_ns: Option<u64>,
    drop_held: bool,
    drop_canvas: bool,
    drop_navigator: bool,
    capture_before: bool,
    retained_current: bool,
}

struct GlassChanges<'a> {
    content: Option<&'a [crate::pixel_rect::PixelRect]>,
    moved: bool,
    base: &'a [crate::pixel_rect::PixelRect],
    elevated: &'a [Vec<crate::pixel_rect::PixelRect>],
}

pub struct ViewportPresenter {
    surface_memory: Option<(layer_core::MemoryOwner, u64)>,
    recipes: std::sync::Arc<Recipes>,
    timing: Option<crate::frame_timing::GpuFrameTimer>,
    pipeline: crate::Deferred<wgpu::RenderPipeline>,
    presented_variant: Option<(bool, bool)>,
    fill_reveal: Option<layer_render::FillReveal>,
    fill_before: Option<(u64,wgpu::TextureView)>,
    surround_pipeline: crate::Deferred<wgpu::RenderPipeline>,
    layout: crate::bindings::Layout,
    uniform: wgpu::Buffer,
    proof_buffer: wgpu::Buffer,
    proof_uniform: wgpu::Buffer,
    hdr_uniform: wgpu::Buffer,
    hdr_options: [f32; 8],
    screen_uniform: wgpu::Buffer,
    screen_options: [f32; 16],
    screen_counter: Option<crate::present_screen::ScreenCounter>,
    local_buffer: wgpu::Buffer,
    disabled_local_buffer: wgpu::Buffer,
    gpu_local_guide: Option<std::sync::Arc<crate::local_tone::GpuToneGuide>>,
    proof_options: [u32; 4],
    proof_lut: Option<std::sync::Arc<layer_color::ProofLut>>,
    proof_revision: u64,
    bind_group: Option<wgpu::BindGroup>,
    selection_buffer: Option<wgpu::Buffer>,
    saved_selection_buffer: Option<wgpu::TextureView>,
    paint_active_id: Option<u64>,
    paint_map_view: Option<wgpu::TextureView>,
    paint_pages_view: Option<wgpu::TextureView>,
    empty_saved_selection:wgpu::TextureView,
    empty_level: wgpu::TextureView,
    composite_view: Option<wgpu::TextureView>,
    coarse_view: Option<wgpu::TextureView>,
    next_view: Option<wgpu::TextureView>,
    display_geometry: Option<wgpu::Buffer>,
    full_document_bound: bool,
    document_extent: [u32; 2],
    encode_srgb: bool,
    corner_radius: f32,
    picker: crate::present_picker::Picker,
    cursor_pipeline: crate::Deferred<wgpu::RenderPipeline>,
    shade: PaperShade,
    cursor_icons: wgpu::BindGroup,
    cursor_buffer: wgpu::Buffer,
    cursor_vertices: Vec<CursorSegment>,
    uploads: Uploads,
    camera_data: Option<[f32; CAMERA_FLOATS]>,
    quarter_turns: u32,
    retention: TargetRetention,
    target_displayed: bool,
    overlay: Option<ChromeLayerOverlay>,
    overlay_damage: Vec<crate::pixel_rect::PixelRect>,
    elevated_overlays: Vec<ChromeLayerOverlay>,
    elevated_damage: Vec<Vec<crate::pixel_rect::PixelRect>>,
    retired_elevated_damage: Vec<crate::pixel_rect::PixelRect>,
    retained_image: Option<RetainedImage>,
    history: crate::present_damage::Retained,
    presented_view: Option<(ViewState, [f32; 4], u32, f32)>,
    presented_drawing: Option<crate::DrawingPresentation>,
    presented_scene_preview: bool,
    last_artwork_pipeline: Option<wgpu::RenderPipeline>,
    committed_bind_group: Option<wgpu::BindGroup>,
    committed_camera_data: Option<[f32; CAMERA_FLOATS]>,
    committed_document_extent: [u32; 2],
    committed_shade_data: Option<[f32; 24]>,
    committed_overviews: Vec<[f32; 21]>,
    committed_held_navigator: bool,
    transition_device: crate::PipelineDevice,
    held: Option<crate::HeldCanvas>,
    held_draw: Option<crate::present_transition::TransitionDraw>,
    held_generation: u64,
    committed_generation: u64,
    min_held_generation: u64,
    held_alpha: layer_render::CanvasFade,
    held_fade_started_ns: Option<u64>,
    reduced_motion: bool,
    pending_commit: Option<PendingPresentCommit>,
    presented_overview_buffer: Option<wgpu::Buffer>,
    presented_selection_overlay: Option<layer_render::SelectionOverlay>,
    presented_motion: Option<([f32; 24], crate::pixel_rect::DocRect, u64)>,
    glass_motion: Option<([f32; 24], crate::pixel_rect::DocRect, u64)>,
    motion_views: Option<[wgpu::TextureView; 2]>,
    overlays_changed: bool,
    uses_glass: bool,
    pub(crate) backdrop: Option<crate::backdrop_blur::BackdropBlur>,
    elevated_backdrops: Vec<ElevatedBackdropSlot>,
    glass_source: GlassSource,
    still: Option<BackdropStill>,
    source_camera: Option<[f32; CAMERA_FLOATS]>,
    sharp_camera: Option<[f32; CAMERA_FLOATS]>,
    sharp_camera_valid: std::sync::Arc<std::sync::atomic::AtomicBool>,
    sharp_rail: Option<SharpRailCache>,
    sharp_rail_frames: [u64; 2],
    presented_area: u64,
    shaded_area: u64,
    shader: wgpu::ShaderModule,
    pipeline_layout: wgpu::PipelineLayout,
    format: wgpu::TextureFormat,
    color: SdrSurfaceColor,
    overview_pipeline: Option<crate::Deferred<wgpu::RenderPipeline>>,
    navigator_view: Option<wgpu::TextureView>,
    overview_buffer: Option<wgpu::Buffer>,
    overviews: Vec<[f32; 21]>,
    overviews_changed: bool,
    standalone_overview: bool,
    corner_mask: Option<CornerMask>,
}

#[derive(Clone, PartialEq)]
struct SharpRailCanvasSig {
    camera: [f32; CAMERA_FLOATS],
    hdr: [f32; 8],
    proof: [u32; 4],
    screen: [f32; 16],
    held_alpha: layer_render::CanvasFade,
    has_held: bool,
    held_generation: u64,
    has_artwork: bool,
    fill_reveal: Option<layer_render::FillReveal>,
    presented_drawing: Option<crate::DrawingPresentation>,
    variant: (bool, bool),
    has_still: bool,
    extent: [u32; 2],
    quarter_turns: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SharpRailTracker {
    pub(crate) valid_strip_rect: crate::pixel_rect::PixelRect,
    pub(crate) last_need_strip: crate::pixel_rect::PixelRect,
    pub(crate) pending_damage: Vec<crate::pixel_rect::PixelRect>,
    pub(crate) bucket: [u32; 2],
    pub(crate) idle_frames: u64,
    pub(crate) has_cache: bool,
}

impl SharpRailTracker {
    pub(crate) fn on_hidden(
        &mut self,
        sig_matches: bool,
        content_damage: Option<&[crate::pixel_rect::PixelRect]>,
    ) -> bool {
        if !self.has_cache {
            return false;
        }
        self.idle_frames = self.idle_frames.saturating_add(1);
        if self.idle_frames >= SHARP_RAIL_IDLE_FRAMES {
            *self = Self::default();
            return true;
        }
        if !sig_matches || content_damage.is_none() {
            self.valid_strip_rect = crate::pixel_rect::PixelRect::EMPTY;
            self.pending_damage.clear();
        } else if let Some(damage) = content_damage && !self.valid_strip_rect.is_empty() {
            for hit in damage.iter().map(|d| d.intersect(self.valid_strip_rect)).filter(|r| !r.is_empty()) {
                crate::present_damage::add_region(&mut self.pending_damage, hit);
            }
        }
        false
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn plan_visible(
        &mut self,
        sig_matches: bool,
        content_damage: Option<&[crate::pixel_rect::PixelRect]>,
        need_strip: crate::pixel_rect::PixelRect,
        px_per_dp: f32,
        extent: [u32; 2],
        turns: u32,
    ) -> (SharpRailPlan, bool) {
        let pending = std::mem::take(&mut self.pending_damage);
        let merged_damage: Vec<crate::pixel_rect::PixelRect>;
        let effective_damage = match content_damage {
            Some(damage) if !pending.is_empty() => {
                let mut all = pending;
                for &d in damage {
                    crate::present_damage::add_region(&mut all, d);
                }
                merged_damage = all;
                Some(merged_damage.as_slice())
            }
            other => other,
        };
        let cached_strip = (self.has_cache && !self.valid_strip_rect.is_empty()).then_some(self.valid_strip_rect);
        let last_need = if self.has_cache { self.last_need_strip } else { crate::pixel_rect::PixelRect::EMPTY };
        let plan = plan_sharp_rail_capture(
            cached_strip,
            last_need,
            sig_matches && self.has_cache,
            effective_damage,
            need_strip,
            px_per_dp,
            extent,
            turns,
        );
        let mut realloc = false;
        match &plan {
            SharpRailPlan::Reuse | SharpRailPlan::Partial { .. } => {
                self.idle_frames = 0;
                self.last_need_strip = need_strip;
            }
            SharpRailPlan::Full { strip, bucket } => {
                realloc = !self.has_cache || sharp_rail_needs_realloc(self.bucket, *bucket);
                if realloc {
                    self.bucket = *bucket;
                }
                self.valid_strip_rect = *strip;
                self.last_need_strip = need_strip;
                self.idle_frames = 0;
                self.has_cache = true;
            }
        }
        (plan, realloc)
    }
}

pub(crate) fn sharp_rail_needs_realloc(current: [u32; 2], bucket: [u32; 2]) -> bool {
    current[0] < bucket[0]
        || current[1] < bucket[1]
        || current[0] > bucket[0].saturating_add(64)
        || current[1] > bucket[1].saturating_add(64)
}

struct SharpRailCache {
    texture: wgpu::Texture,
    render_view: wgpu::TextureView,
    sample_view: wgpu::TextureView,
    tracker: SharpRailTracker,
    sig: SharpRailCanvasSig,
    valid: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SharpRailPlan {
    Reuse,
    Partial {
        strip: crate::pixel_rect::PixelRect,
        hits: Vec<crate::pixel_rect::PixelRect>,
    },
    Full {
        strip: crate::pixel_rect::PixelRect,
        bucket: [u32; 2],
    },
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_sharp_rail_capture(
    cached_strip: Option<crate::pixel_rect::PixelRect>,
    last_need: crate::pixel_rect::PixelRect,
    sig_matches: bool,
    content_damage: Option<&[crate::pixel_rect::PixelRect]>,
    need_strip: crate::pixel_rect::PixelRect,
    px_per_dp: f32,
    extent: [u32; 2],
    turns: u32,
) -> SharpRailPlan {
    if sig_matches
        && let Some(damage) = content_damage
        && let Some(valid) = cached_strip
        && valid.intersect(need_strip) == need_strip
    {
        let hits: Vec<crate::pixel_rect::PixelRect> = damage
            .iter()
            .map(|d| d.intersect(valid))
            .filter(|r| !r.is_empty())
            .collect();
        return if hits.is_empty() {
            SharpRailPlan::Reuse
        } else {
            SharpRailPlan::Partial { strip: valid, hits }
        };
    }
    let capture = if sig_matches && content_damage.is_some() && cached_strip.is_some() && !last_need.is_empty() {
        let pad = (36.0 * px_per_dp.max(0.1)).ceil() as u32;
        let (a_lo, a_hi, b_lo, b_hi) = if turns.is_multiple_of(2) {
            (need_strip.min_x(), need_strip.max_x(), last_need.min_x(), last_need.max_x())
        } else {
            (need_strip.min_y(), need_strip.max_y(), last_need.min_y(), last_need.max_y())
        };
        if a_lo.abs_diff(b_lo) <= pad && a_hi.abs_diff(b_hi) <= pad && !need_strip.intersect(last_need).is_empty() {
            let expanded = if turns.is_multiple_of(2) {
                crate::pixel_rect::PixelRect::new(need_strip.min_x().saturating_sub(pad), need_strip.min_y(), (need_strip.max_x() + pad).min(extent[0]), need_strip.max_y())
            } else {
                crate::pixel_rect::PixelRect::new(need_strip.min_x(), need_strip.min_y().saturating_sub(pad), need_strip.max_x(), (need_strip.max_y() + pad).min(extent[1]))
            };
            expanded.union(last_need).intersect(crate::pixel_rect::PixelRect::full(extent))
        } else {
            need_strip
        }
    } else {
        need_strip
    };
    let bucket = [
        capture.width().next_multiple_of(64).max(64),
        capture.height().next_multiple_of(64).max(64),
    ];
    SharpRailPlan::Full { strip: capture, bucket }
}

const CORNER_MASK_SHADER: &str = r#"
@group(0) @binding(0) var<uniform> window: vec4<f32>;
@vertex fn vs(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    var quad = array<vec2<f32>, 6>(vec2(0., 0.), vec2(1., 0.), vec2(0., 1.), vec2(0., 1.), vec2(1., 0.), vec2(1., 1.));
    let corner = vec2(f32(index / 6u % 2u), f32(index / 12u));
    let size = min(window.z + 2., min(window.x, window.y));
    let pixel = corner * (window.xy - size) + quad[index % 6u] * size;
    return vec4(pixel / window.xy * vec2(2., -2.) + vec2(-1., 1.), 0., 1.);
}
@fragment fn fs(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let q = abs(position.xy - window.xy * .5) - window.xy * .5 + window.z;
    let distance = length(max(q, vec2(0.))) + min(max(q.x, q.y), 0.) - window.z;
    return vec4(0., 0., 0., clamp(.5 - distance, 0., 1.));
}
"#;

struct CornerMask {
    pipeline: wgpu::RenderPipeline,
    group: wgpu::BindGroup,
    uniform: wgpu::Buffer,
    shape: Option<[f32; 4]>,
}

impl CornerMask {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("window corners"), source: wgpu::ShaderSource::Wgsl(CORNER_MASK_SHADER.into()) });
        let keep_covered = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::SrcAlpha, operation: wgpu::BlendOperation::Add };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("window corners"), layout: None,
            vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
            fragment: Some(wgpu::FragmentState { module: &shader, entry_point: Some("fs"), compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState { color: keep_covered, alpha: keep_covered }), write_mask: wgpu::ColorWrites::ALL })] }),
            primitive: Default::default(), depth_stencil: None, multisample: Default::default(), multiview_mask: None, cache: None,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor { label: Some("window corners"), size: 16, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("window corners"), layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }] });
        Self { pipeline, group, uniform, shape: None }
    }

    fn touches(&self, [width, height]: [u32; 2], radius: f32, rect: crate::pixel_rect::PixelRect) -> bool {
        let side = (radius.ceil() as u32 + 2).min(width).min(height);
        let near = |min: u32, max: u32, extent: u32| min < side || max > extent - side;
        near(rect.min_x(), rect.max_x(), width) && near(rect.min_y(), rect.max_y(), height)
    }

    fn draw(&mut self, queue: &wgpu::Queue, pass: &mut wgpu::RenderPass<'_>, [width, height]: [u32; 2], radius: f32) {
        let shape = [width as f32, height as f32, radius, 0.];
        if self.shape != Some(shape) {
            queue.write_buffer(&self.uniform, 0, &shape.map(f32::to_ne_bytes).concat());
            self.shape = Some(shape);
        }
        pass.set_viewport(0., 0., shape[0], shape[1], 0., 1.);
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.draw(0..24, 0..1);
    }
}

const PAPER_SHADE_SIZE: u64 = 96;

struct PaperShade {
    uniform: wgpu::Buffer,
    sampler: wgpu::Sampler,
    flat: wgpu::TextureView,
    view: Option<wgpu::TextureView>,
    drawn: Option<[f32; 24]>,
}
impl PaperShade {
    fn new(device: &crate::PipelineDevice) -> Self {
        let flat = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("flat paper slope"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: crate::paper::SLOPE_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        }).create_view(&Default::default());
        Self {
            uniform: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("paper shade"), size: PAPER_SHADE_SIZE, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
            }),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("paper slope"),
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            }),
            flat,
            view: None,
            drawn: None,
        }
    }
    fn changed(&self, renderer: &WgpuRasterizer) -> bool {
        renderer.paper_shade().map(|(_, data, _)| data) != self.drawn
    }
}

impl Recipes {
    pub fn new(device: &crate::PipelineDevice, queue: &wgpu::Queue, format: wgpu::TextureFormat, color: SdrSurfaceColor) -> Self {
        let layout = crate::bindings::layout(device, "viewport bindings", &[
            crate::bindings::buffer(
                10,
                wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE,
                wgpu::BufferBindingType::Storage { read_only: true },
                false,
                std::num::NonZeroU64::new(32),
            ),
            crate::bindings::texture_of(
                11,
                wgpu::ShaderStages::FRAGMENT,
                wgpu::TextureSampleType::Uint,
                wgpu::TextureViewDimension::D2,
            ),
            crate::bindings::buffer(
                0,
                wgpu::ShaderStages::VERTEX_FRAGMENT | wgpu::ShaderStages::COMPUTE,
                wgpu::BufferBindingType::Uniform,
                true,
                wgpu::BufferSize::new(CAMERA_SIZE),
            ),
            crate::bindings::float_texture(1, wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE, device),
            crate::bindings::sampler(
                2,
                wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE,
                wgpu::SamplerBindingType::Filtering,
            ),
            crate::bindings::buffer(
                3,
                wgpu::ShaderStages::FRAGMENT,
                wgpu::BufferBindingType::Storage { read_only: true },
                false,
                None,
            ),
            crate::bindings::float_texture(4, wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE, device),
            crate::bindings::buffer(
                5,
                wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE,
                wgpu::BufferBindingType::Storage { read_only: true },
                false,
                std::num::NonZeroU64::new(48),
            ),
            crate::bindings::float_texture(6, wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE, device),
            crate::bindings::float_texture(13, wgpu::ShaderStages::FRAGMENT, device),
            crate::bindings::buffer(
                7,
                wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE,
                wgpu::BufferBindingType::Storage { read_only: true },
                false,
                std::num::NonZeroU64::new(20),
            ),
            crate::bindings::buffer(
                9,
                wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE,
                wgpu::BufferBindingType::Uniform,
                false,
                std::num::NonZeroU64::new(32),
            ),
            crate::bindings::buffer(
                8,
                wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE,
                wgpu::BufferBindingType::Uniform,
                false,
                std::num::NonZeroU64::new(16),
            ),
            crate::bindings::buffer(
                12,
                wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE,
                wgpu::BufferBindingType::Uniform,
                false,
                std::num::NonZeroU64::new(crate::present_screen::UNIFORM_SIZE),
            ),
            crate::bindings::buffer(14, wgpu::ShaderStages::FRAGMENT, wgpu::BufferBindingType::Uniform, false, wgpu::BufferSize::new(PAPER_SHADE_SIZE)),
            crate::bindings::texture(15, wgpu::ShaderStages::FRAGMENT, true),
            crate::bindings::sampler(16, wgpu::ShaderStages::FRAGMENT, wgpu::SamplerBindingType::Filtering),
            crate::bindings::float_texture(17, wgpu::ShaderStages::FRAGMENT, device),
            crate::bindings::float_texture(18, wgpu::ShaderStages::FRAGMENT, device),
            crate::bindings::texture(19, wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE, true),
            crate::bindings::texture(20, wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE, true),
            crate::bindings::texture(21,wgpu::ShaderStages::FRAGMENT,false),
            crate::bindings::texture(22, wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE, true),
            crate::bindings::texture_of(23, wgpu::ShaderStages::FRAGMENT, wgpu::TextureSampleType::Uint, wgpu::TextureViewDimension::D2),
            crate::bindings::texture_of(24, wgpu::ShaderStages::FRAGMENT, wgpu::TextureSampleType::Uint, wgpu::TextureViewDimension::D2),
        ]);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("viewport layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = viewport_shader(device, format, color, false, false);
        let pipeline = surface_pipeline(device, "viewport presentation", &pipeline_layout, &shader, ["vs_main", "fs_main"], None, format, None);
        let surround_pipeline = surface_pipeline(device, "viewport surround", &pipeline_layout, &shader, ["vs_main", "fs_surround"], None, format, None);
        let cursor_icon_layout = crate::bindings::layout(device, "tool cursor icons", &[
            crate::bindings::texture_of(0, wgpu::ShaderStages::FRAGMENT,
                wgpu::TextureSampleType::Float { filterable: false }, wgpu::TextureViewDimension::D2Array),
        ]);
        let atlas = include_bytes!("tool-cursors.bin");
        let extent = wgpu::Extent3d { width: 64, height: 64, depth_or_array_layers: layer_render::TOOL_CURSOR_ICONS.len() as u32 };
        let cursor_icon_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tool cursor signed distances"), size: extent,
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, view_formats: &[],
        });
        queue.write_texture(cursor_icon_texture.as_image_copy(), atlas,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(64), rows_per_image: Some(64) }, extent);
        let cursor_icon_view = cursor_icon_texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default()
        });
        let cursor_icons = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tool cursor icons"), layout: &cursor_icon_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&cursor_icon_view) }],
        });
        let cursor_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cursor layout"), bind_group_layouts: &[Some(&layout), Some(&cursor_icon_layout)], immediate_size: 0,
        });
        let cursor_pipeline = surface_pipeline(device, "display-only cursor", &cursor_layout, &shader, ["cursor_vertex", "cursor_fragment"],
            Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<CursorSegment>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32, 3 => Float32, 4 => Float32],
            }),
            format, Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING));
        Self { transition: crate::present_transition::TransitionRecipes::new(device,format), pipeline, surround: surround_pipeline, cursor: cursor_pipeline, layout, shader, pipeline_layout, cursor_icons,
            paper: Default::default(), plain: Default::default(), overviews: Default::default(), backdrop: Default::default(), picker: Default::default(), screen: Default::default() }
    }
}

fn whole_pixel_line(from: [f32; 2], to: [f32; 2], thickness: f32, scale: f32) -> [[f32; 2]; 2] {
    let [mut from, mut to] = [from, to].map(|p| p.map(|v| v * scale));
    let half = 0.5 * thickness * scale;
    for (from, to) in from.iter_mut().zip(&mut to).filter(|(from, to)| (**from - **to).abs() < 0.01) {
        *from = (*from - half).round() + half;
        *to = *from;
    }
    [from, to]
}

fn scale_cursor_segment(s: &CursorSegment, scale: f32) -> CursorSegment {
    let guide = s.marker < 0.;
    let [from, to] = if guide && s.marker >= -CursorSegment::BAND {
        whole_pixel_line(s.from, s.to, -s.marker, scale)
    } else {
        [s.from, s.to].map(|p| p.map(|v| v * scale))
    };
    CursorSegment {
        from,
        to,
        distance: if guide { s.distance } else { s.distance * scale },
        marker: s.marker,
        scale: s.scale * scale,
    }
}

impl ViewportPresenter {
    /// Bind an immutable guide built on this device without staging any image
    /// pixels through the host. The previous buffer remains valid until here.
    pub fn set_gpu_local_tone_guide(
        &mut self,
        renderer: &WgpuRasterizer,
        guide: Option<std::sync::Arc<crate::local_tone::GpuToneGuide>>,
    ) -> Result<(), GpuRasterError> {
        if let Some(g) = &guide
            && (*g.device != *renderer.device || g.space != renderer.document_color.space) {
                return Err(GpuRasterError::Color("Local tone guide belongs to a different device or color space".into()));
            }
        if match (&self.gpu_local_guide, &guide) {
            (None, None) => true,
            (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
            _ => false,
        } {
            return Ok(());
        }
        self.local_buffer = guide.as_ref().map_or_else(|| self.disabled_local_buffer.clone(), |g| g.buffer.clone());
        self.gpu_local_guide = guide;
        self.bind_group = None;
        Ok(())
    }
    pub fn set_hdr_view(
        &mut self,
        renderer: &WgpuRasterizer,
        rendition: Option<layer_core::color::hdr::SdrRendition>,
        headroom: f32,
    ) -> Result<(), GpuRasterError> {
        self.set_hdr_options(renderer, rendition, headroom, false)
    }

    /// Submit HDR to the host's tone mapper without the display-headroom shoulder.
    /// PQ is absolute and bounded to BT.2020 / 10,000 cd/m²; WebGPU extended sRGB
    /// is SDR-relative. Explicit print/gamut proof still takes precedence.
    pub fn set_compositor_hdr_view(
        &mut self,
        renderer: &WgpuRasterizer,
        rendition: layer_core::color::hdr::SdrRendition,
    ) -> Result<(), GpuRasterError> {
        if !matches!(self.color, SdrSurfaceColor::Bt2100Pq | SdrSurfaceColor::ExtendedSrgb) {
            return Err(GpuRasterError::Color("Compositor HDR requires a PQ or extended sRGB surface".into()));
        }
        self.set_hdr_options(renderer, Some(rendition), 1., true)
    }

    fn set_hdr_options(
        &mut self,
        renderer: &WgpuRasterizer,
        rendition: Option<layer_core::color::hdr::SdrRendition>,
        headroom: f32,
        compositor: bool,
    ) -> Result<(), GpuRasterError> {
        if !headroom.is_finite() || !(1. ..=100.).contains(&headroom) {
            return Err(GpuRasterError::Color("Invalid display HDR headroom".into()));
        }
        if let Some(r) = rendition {
            r.validate().map_err(|e| GpuRasterError::Color(e.into()))?;
        }
        let options = rendition.map_or([0.; 8], |r| {
            let p = r.parameters();
            [
                p[0], p[1], p[2], p[3], headroom, p[4], p[5], u32::from(compositor) as f32,
            ]
        });
        if options != self.hdr_options {
            self.hdr_uniform = immutable_uniform(
                renderer.device(),
                "HDR viewing options",
                options.map(f32::to_ne_bytes).as_flattened(),
            );
            self.hdr_options = options;
            self.bind_group = None;
        }
        Ok(())
    }

    /// Opt-in, bounded and nonblocking pass timings for benchmarks using
    /// `present` / `present_overviews`. Leave disabled when submitting `encode`
    /// directly: those callers cannot notify this timer of their submission.
    pub fn gpu_timings(
        &mut self,
        renderer: &WgpuRasterizer,
        enabled: bool,
    ) -> Vec<crate::frame_timing::GpuFrameSample> {
        if !enabled {
            self.timing = None;
            return Vec::new();
        }
        let timer = self.timing.get_or_insert_with(|| {
            crate::frame_timing::GpuFrameTimer::with_device(&renderer.device, renderer.queue())
        });
        timer.poll(renderer.device(), renderer.queue());
        let mut samples = vec![crate::frame_timing::GpuFrameSample::default(); 256];
        let count = timer.take_into(&mut samples);
        samples.truncate(count);
        samples
    }

    pub fn proof_storage_bytes(&self) -> u64 {
        self.fill_before.as_ref().map_or(0,|(_,view)|crate::texture_bytes(view.texture()))
            + (if self.gpu_local_guide.is_some() { self.local_buffer.size() } else { 0 })
            + if self.proof_lut.is_some() {
                self.proof_buffer.size()
            } else {
                0
            }
    }

    /// Explicit viewport captures share immutable samples and the same viewing
    /// options; they do not allocate another LUT. Export never calls this path.
    pub fn inherit_proof(&mut self, _renderer: &WgpuRasterizer, source: &Self) {
        if self.local_buffer != source.local_buffer {
            self.local_buffer = source.local_buffer.clone();
            self.gpu_local_guide = source.gpu_local_guide.clone();
            self.bind_group = None;
        }
        if self.hdr_uniform != source.hdr_uniform || self.hdr_options != source.hdr_options {
            self.hdr_uniform = source.hdr_uniform.clone();
            self.hdr_options = source.hdr_options;
            self.bind_group = None;
        }
        if self.proof_buffer == source.proof_buffer && self.proof_uniform == source.proof_uniform {
            self.proof_options = source.proof_options;
            return;
        }
        self.proof_buffer = source.proof_buffer.clone();
        self.proof_uniform = source.proof_uniform.clone();
        self.proof_options = source.proof_options;
        self.proof_lut = source.proof_lut.clone();
        self.proof_revision += 1;
        self.bind_group = None;
    }

    /// Publish a complete viewing derivative without changing artwork caches or
    /// recompiling shaders. Hosts prepare the LUT on a separate CPU worker.
    pub fn set_proof(
        &mut self,
        renderer: &WgpuRasterizer,
        lut: Option<std::sync::Arc<layer_color::ProofLut>>,
        enabled: bool,
        gamut: bool,
    ) -> Result<(), GpuRasterError> {
        if lut
            .as_ref()
            .is_some_and(|l| l.space() != renderer.device.working_space())
        {
            return Err(GpuRasterError::Color(
                "Proof preview working space is stale".into(),
            ));
        }
        let same = match (&self.proof_lut, &lut) {
            (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            let size = lut.as_ref().map_or(20, |l| l.byte_len()) as u64;
            if size > renderer.device.limits().max_storage_buffer_binding_size {
                return Err(GpuRasterError::Color(
                    "Proof preview exceeds the GPU buffer limit".into(),
                ));
            }
            let buffer = renderer.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("proof viewing samples"),
                size,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: true,
            });
            if let Some(lut) = &lut {
                // Nested f32 arrays have no padding or uninitialized bytes.
                let bytes = unsafe {
                    std::slice::from_raw_parts(lut.samples().as_ptr().cast::<u8>(), lut.byte_len())
                };
                buffer
                    .slice(..)
                    .get_mapped_range_mut()
                    .map_err(|e| GpuRasterError::Color(e.to_string()))?
                    .copy_from_slice(bytes);
            }
            buffer.unmap();
            self.proof_buffer = buffer;
            self.proof_lut = lut;
            self.proof_revision += 1;
            self.bind_group = None;
        }
        let options = self.proof_lut.as_ref().map_or([0; 4], |lut| {
            [
                lut.edge(),
                layer_core::color::RgbSpace::ALL
                    .iter()
                    .position(|s| *s == lut.space())
                    .unwrap() as u32
                    | (u32::from(lut.dark_grid()) << 8),
                u32::from(enabled),
                u32::from(gamut),
            ]
        });
        if self.proof_options != options {
            self.proof_uniform = immutable_uniform(
                renderer.device(),
                "proof viewing options",
                options.map(u32::to_ne_bytes).as_flattened(),
            );
            self.proof_options = options;
            self.bind_group = None;
        }
        Ok(())
    }

    pub fn set_screen_check(&mut self, renderer: &WgpuRasterizer, check: Option<crate::present_screen::ScreenCheck>) {
        let options = crate::present_screen::ScreenCheck::uniform(check);
        if options != self.screen_options {
            renderer.queue.write_buffer(&self.screen_uniform, 0, options.map(f32::to_ne_bytes).as_flattened());
            self.screen_options = options;
        }
    }

    pub fn screen_check_busy(&self) -> bool {
        self.screen_counter.as_ref().is_some_and(|c| c.busy())
    }

    pub fn check_screen(&mut self, renderer: &WgpuRasterizer) -> bool {
        let (Some(group), Some(camera)) = (&self.bind_group, self.camera_data) else { return false };
        if self.standalone_overview || !crate::present_screen::ScreenCheck::counts(&self.screen_options) {
            return false;
        }
        let signature: Vec<u32> = self.proof_key().into_iter()
            .chain(camera[..32].iter().chain(&self.hdr_options).chain(&self.screen_options).map(|v| v.to_bits()))
            .chain([renderer.composite_revision as u32, (renderer.composite_revision >> 32) as u32])
            .collect();
        let counter = self.screen_counter.get_or_insert_with(|| {
            crate::present_screen::ScreenCounter::from_recipes(&renderer.device, self.recipes.screen.get_or_init(|| crate::present_screen::Recipes::new(&renderer.device, &self.layout, &self.shader)))
        });
        if counter.busy() || counter.current(&signature) || !renderer.background_pipeline_ready(&counter.pipeline) {
            return false;
        }
        let viewport = [camera[8] as u32, camera[9] as u32];
        counter.start(&renderer.device, &renderer.queue, group, viewport, signature);
        true
    }

    pub fn screen_check_result(&mut self) -> Option<Result<bool, GpuRasterError>> {
        let proof = self.proof_key();
        self.screen_counter.as_mut()?.finish(|signature| signature.starts_with(&proof))
    }

    fn proof_key(&self) -> [u32; 6] {
        let [a, b, c, d] = self.proof_options;
        [a, b, c, d, self.proof_revision as u32, (self.proof_revision >> 32) as u32]
    }

    /// Shares the renderer's optional startup cache with presentation shaders.
    pub fn for_renderer(renderer: &WgpuRasterizer, format: wgpu::TextureFormat) -> Self {
        let recipes = renderer.recipes.presentation(&renderer.device, &renderer.queue, format, SdrSurfaceColor::Srgb);
        Self::with_device(renderer, recipes, format, SdrSurfaceColor::Srgb, false)
    }

    pub async fn prepare(&mut self, renderer: &WgpuRasterizer) -> Result<(), GpuRasterError> {
        self.prepare_paper_lighting(renderer);
        renderer.compilation.prepare_all([&self.pipeline].into_iter().chain(self.recipes.paper.get()).chain([&self.surround_pipeline, &self.cursor_pipeline, &self.recipes.transition.pipeline]).chain(self.overview_pipeline.iter()).chain(self.recipes.overviews[1].get()).chain([&self.picker.pipeline]).chain(self.backdrop.iter().flat_map(|b|b.pipelines().chain(b.quarter_pipelines()))).chain(self.elevated_backdrops.iter().flat_map(|e|e.blur.pipelines().chain(e.blur.quarter_pipelines()))))
            .await.map_err(GpuRasterError::Effect)?;
        renderer.compilation.prepare_all(renderer.scene_pipelines.scale_pipelines(wgpu::TextureFormat::Rgba32Float))
            .await.map_err(GpuRasterError::Effect)?;
        self.pipelines_ready(renderer);
        Ok(())
    }

    pub async fn readback_rgba8(
        &mut self, renderer: &WgpuRasterizer, view: ViewState, surround: [f32;4],
    ) -> Result<layer_render::ReadbackImage, GpuRasterError> {
        self.prepare(renderer).await?;
        self.submit_readback_rgba8(renderer, view, surround)?.await
    }

    pub fn readback_ready(&mut self, renderer: &WgpuRasterizer) -> bool {
        self.prepare_paper_lighting(renderer);
        let presenter = self.pipelines_ready(renderer);
        let extra = renderer.compilation.require([&self.picker.pipeline].into_iter().chain(self.recipes.overviews[1].get())
            .chain(self.overview_pipeline.iter().filter(|_| !self.overviews.is_empty())), crate::startup::DOCUMENT);
        let scale = renderer.compilation.require(renderer.scene_pipelines.scale_pipelines(wgpu::TextureFormat::Rgba32Float), crate::startup::DOCUMENT);
        presenter & extra & scale
    }

    pub fn submit_readback_rgba8(
        &mut self, renderer: &WgpuRasterizer, view: ViewState, surround: [f32;4],
    ) -> Result<impl std::future::Future<Output = Result<layer_render::ReadbackImage, GpuRasterError>> + 'static, GpuRasterError> {
        if !matches!(self.format,wgpu::TextureFormat::Rgba8Unorm|wgpu::TextureFormat::Rgba8UnormSrgb) {
            return Err(GpuRasterError::InvalidImage);
        }
        let (texture,target)=crate::create_target(&renderer.device,[view.width_px,view.height_px],
            self.format,"explicit viewport capture");
        let mut encoder=renderer.device.create_command_encoder(&Default::default());
        self.encode(renderer,&mut encoder,&target,view,surround)?;
        let stride=(view.width_px*4).div_ceil(256)*256;
        let buffer=renderer.device.create_buffer(&wgpu::BufferDescriptor {
            label:Some("explicit capture readback"),
            size:u64::from(stride)*u64::from(view.height_px),
            usage:wgpu::BufferUsages::COPY_DST|wgpu::BufferUsages::MAP_READ,
            mapped_at_creation:false,
        });
        encoder.copy_texture_to_buffer(texture.as_image_copy(),wgpu::TexelCopyBufferInfo {
            buffer:&buffer,
            layout:wgpu::TexelCopyBufferLayout {offset:0,bytes_per_row:Some(stride),rows_per_image:None},
        },texture.size());
        renderer.submit_commands([encoder.finish()]);
        self.commit_present(true);
        let device=renderer.device.clone();
        Ok(async move {
            let bytes=crate::raster::read_mapped(&device,&buffer).await.map_err(GpuRasterError::MapFailed)?;
            Ok(layer_render::ReadbackImage {request_id:0,width:view.width_px,height:view.height_px,stride,bytes})
        })
    }

    pub fn prepare_paper_lighting(&mut self, renderer: &WgpuRasterizer) -> bool {
        let (lit, pipeline) = self.viewport_pipeline(renderer);
        lit && pipeline.is_some_and(|pipeline| renderer.compilation.require([pipeline], crate::startup::DOCUMENT)) && renderer.paper_shade().is_some()
    }

    fn paper_pipeline(&self, renderer: &WgpuRasterizer) -> &crate::Deferred<wgpu::RenderPipeline> {
        let (device, format, color) = (&renderer.device, self.format, self.color);
        let layout = &self.pipeline_layout;
        self.recipes.paper.get_or_init(|| {
            let shader = viewport_shader(device, format, color, true, false);
            surface_pipeline(device, "viewport presentation with paper lighting", layout, &shader, ["vs_main", "fs_main"], None, format, None)
        })
    }

    fn plain_pipeline(&self, renderer: &WgpuRasterizer, lit: bool) -> &crate::Deferred<wgpu::RenderPipeline> {
        let (device, format, color) = (&renderer.device, self.format, self.color);
        self.recipes.plain[usize::from(lit)].get_or_init(|| {
            let label = if lit { "plain viewport presentation with paper lighting" } else { "plain viewport presentation" };
            let recipe = device.for_recipe();
            let shader = crate::Deferred::new(move || viewport_shader(&recipe, format, color, lit, true));
            surface_pipeline(device, label, &self.pipeline_layout, shader, ["vs_main", "fs_main"], None, format, None)
        })
    }

    fn frame_pipeline(&self, renderer: &WgpuRasterizer, lit: bool, camera: &[f32; CAMERA_FLOATS]) -> Option<crate::Deferred<wgpu::RenderPipeline>> {
        let showing = renderer.presentation.showing && !self.standalone_overview;
        if !showing || !plain_frame(camera, self.proof_options, &self.screen_options) { return None; }
        let plain = self.plain_pipeline(renderer, lit);
        if plain.ready() { return Some(plain.clone()); }
        renderer.compilation.warm(plain, crate::startup::ANTICIPATED, renderer.compilation.generation());
        None
    }

    fn viewport_pipeline(&self, renderer: &WgpuRasterizer) -> (bool, Option<&crate::Deferred<wgpu::RenderPipeline>>) {
        let showing = renderer.presentation.showing && !self.standalone_overview;
        let lit = showing && lit_paper(renderer);
        (lit, showing.then(|| self.shown_pipeline(renderer, lit)))
    }

    pub(crate) fn shown_pipeline(&self, renderer: &WgpuRasterizer, lit: bool) -> &crate::Deferred<wgpu::RenderPipeline> {
        if lit { self.paper_pipeline(renderer) } else { &self.pipeline }
    }

    #[cfg(test)]
    pub(crate) fn bound_viewport(&self, renderer: &WgpuRasterizer, view: ViewState) -> (bool, bool, &crate::Deferred<wgpu::RenderPipeline>) {
        let page = renderer.presentation_page(Some(view));
        self.bound_viewport_for_page(renderer, page.as_ref())
    }

    fn bound_viewport_for_page(&self, renderer: &WgpuRasterizer, page: Option<&crate::scene::scale::PresentedPage<'_>>) -> (bool, bool, &crate::Deferred<wgpu::RenderPipeline>) {
        let (lit, pipeline) = self.viewport_pipeline(renderer);
        let stand_in = page.is_some_and(|page| page.stand_in_scale() != 0.);
        (stand_in, lit, pipeline.unwrap_or(&self.surround_pipeline))
    }

    pub fn prepare_color_picker(&self, renderer: &WgpuRasterizer) -> bool {
        self.picker.prepare(&renderer.compilation)
    }

    fn required_pipelines<'a>(&'a self, renderer: &'a WgpuRasterizer) -> (bool, Vec<&'a crate::Deferred<wgpu::RenderPipeline>>, Vec<&'a crate::Deferred<wgpu::RenderPipeline>>) {
        let wants_viewport = !self.standalone_overview && renderer.presentation.document.is_some();
        let (lit, pipeline) = if wants_viewport {
            let lit = lit_paper(renderer);
            (lit, Some(self.shown_pipeline(renderer, lit)))
        } else {
            self.viewport_pipeline(renderer)
        };
        let elevated = self.elevated_backdrops.iter().find(|e| !e.blur.regions().is_empty());
        let fixed = pipeline.into_iter()
            .chain([&self.surround_pipeline, &self.cursor_pipeline, &self.recipes.transition.pipeline])
            .chain(self.overview_pipeline.iter().filter(|_| self.standalone_overview))
            .chain(self.backdrop.iter().flat_map(|backdrop| backdrop.pipelines()))
            .chain(elevated.into_iter().flat_map(|e| e.blur.pipelines().chain(e.blur.quarter_pipelines())))
            .collect();
        let themed = self.backdrop.iter()
            .filter(|_| self.uses_glass)
            .flat_map(|backdrop| backdrop.quarter_pipelines())
            .collect();
        (lit, fixed, themed)
    }

    pub fn pipelines_ready(&self, renderer: &WgpuRasterizer) -> bool {
        let wants_viewport = !self.standalone_overview && renderer.presentation.document.is_some();
        let (lit, fixed, themed) = self.required_pipelines(renderer);
        let generation = renderer.compilation.generation();
        if wants_viewport && lit {
            renderer.compilation.warm(&self.pipeline, crate::startup::ANTICIPATED, generation);
        }
        let overview = self.standalone_overview || !self.overviews.is_empty();
        if !self.standalone_overview && !self.overviews.is_empty() {
            renderer
                .compilation
                .require(self.overview_pipeline.iter(), crate::startup::OTHER);
        }
        let ready = renderer.compilation.require(fixed, crate::startup::DOCUMENT)
            & renderer.compilation.require_generation(themed, crate::startup::DOCUMENT, generation);
        for pipeline in self.overview_pipeline.iter().filter(|_| !overview)
            .chain(self.recipes.overviews[1].get().filter(|_| !self.standalone_overview)) {
            renderer.compilation.warm(pipeline, crate::startup::OTHER, generation);
        }
        if !self.uses_glass && self.elevated_backdrops.iter().all(|e| e.blur.regions().is_empty())
            && let Some(backdrop) = &self.backdrop
        {
            for pipeline in backdrop.quarter_pipelines() {
                renderer.compilation.warm(pipeline, crate::startup::ORDERED, generation);
            }
        }
        self.picker.prepare(&renderer.compilation);
        ready && (!lit || renderer.paper_shade().is_some())
    }

    pub fn required_error(&self, renderer: &WgpuRasterizer) -> Option<String> {
        let (_, fixed, themed) = self.required_pipelines(renderer);
        fixed.into_iter().chain(themed).find_map(|recipe| recipe.error().map(str::to_owned))
    }

    /// The host configures its surface with the matching, advertised color space.
    /// UI overlays are sRGB; artwork is in the renderer's document coordinates.
    pub fn for_surface(
        renderer: &WgpuRasterizer,
        format: wgpu::TextureFormat,
        color: SdrSurfaceColor,
    ) -> Result<Self, GpuRasterError> {
        Self::for_output(renderer, format, color, false)
    }

    fn for_output(renderer: &WgpuRasterizer, format: wgpu::TextureFormat, color: SdrSurfaceColor, standalone_overview: bool) -> Result<Self, GpuRasterError> {
        color.shader_encoding(format)?;
        let recipes = renderer.recipes.presentation(&renderer.device, &renderer.queue, format, color);
        Self::for_output_with_recipes(renderer, recipes, format, color, standalone_overview)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn for_surface_cold(
        renderer: &WgpuRasterizer,
        format: wgpu::TextureFormat,
        color: SdrSurfaceColor,
    ) -> Result<Self, GpuRasterError> {
        color.shader_encoding(format)?;
        let recipes = std::sync::Arc::new(Recipes::new(&renderer.device, &renderer.queue, format, color));
        Self::for_output_with_recipes(renderer, recipes, format, color, false)
    }

    fn for_output_with_recipes(renderer: &WgpuRasterizer, recipes: std::sync::Arc<Recipes>, format: wgpu::TextureFormat, color: SdrSurfaceColor, standalone_overview: bool) -> Result<Self, GpuRasterError> {
        let mut presenter = Self::with_device(renderer, recipes, format, color, standalone_overview);
        presenter.surface_memory = Some((renderer.factory.memory_owner_in(layer_core::MemoryOwnerKind::Other, layer_core::MemoryClass::Pinned), 0));
        presenter.set_hdr_view(
            renderer,
            renderer
                .document_color()
                .depth
                .is_float()
                .then_some(Default::default()),
            1.,
        )?;
        Ok(presenter)
    }

    /// Standalone Navigator with the same explicit encoding as its main canvas.
    pub fn for_overview_surface(
        renderer: &WgpuRasterizer,
        format: wgpu::TextureFormat,
        color: SdrSurfaceColor,
    ) -> Result<Self, GpuRasterError> {
        Self::for_output(renderer, format, color, true)
    }

    fn with_device(renderer: &WgpuRasterizer, recipes: std::sync::Arc<Recipes>, format: wgpu::TextureFormat, color: SdrSurfaceColor, standalone_overview: bool) -> Self {
        let device = &renderer.device;
        let pipeline = recipes.pipeline.clone();
        let surround_pipeline = recipes.surround.clone();
        let cursor_pipeline = recipes.cursor.clone();
        let layout = recipes.layout.clone();
        let shader = recipes.shader.clone();
        let pipeline_layout = recipes.pipeline_layout.clone();
        let cursor_icons = recipes.cursor_icons.clone();
        let shade = PaperShade::new(device);
        let cursor_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cursor segments"),
            size: 256 * std::mem::size_of::<CursorSegment>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("viewport camera"),
            size: SHARP_CAMERA as u64 + CAMERA_SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let disabled_local_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("disabled local tone guide"),
            size: 48,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let picker = crate::present_picker::Picker::new(device, &shader, &pipeline_layout, format, &recipes.picker);
        let mut presenter = Self {
            surface_memory: None,
            recipes,
            pipeline,
            presented_variant: None,
            fill_reveal: None,
            fill_before: None,
            surround_pipeline,
            layout,
            uniform,
            proof_buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("disabled proof samples"),
                size: 20,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            }),
            proof_uniform: immutable_uniform(device, "proof viewing options", &[0u8; 16]),
            hdr_uniform: immutable_uniform(device, "HDR viewing options", &[0u8; 32]),
            hdr_options: [0.; 8],
            screen_uniform: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("screen gamut check"),
                size: crate::present_screen::UNIFORM_SIZE,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            screen_options: [0.; 16],
            screen_counter: None,
            local_buffer: disabled_local_buffer.clone(),
            disabled_local_buffer,
            gpu_local_guide: None,
            proof_options: [0; 4],
            timing: None,
            proof_lut: None,
            proof_revision: 0,
            bind_group: None,
            selection_buffer: None,
            saved_selection_buffer: None,
            paint_active_id: None,
            paint_map_view: None,
            paint_pages_view: None,
            empty_level: device.create_texture(&wgpu::TextureDescriptor { label: Some("empty half-float level"), size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba16Float, usage: wgpu::TextureUsages::TEXTURE_BINDING, view_formats: &[] }).create_view(&Default::default()),
            empty_saved_selection: device.create_texture(&wgpu::TextureDescriptor {label:Some("empty saved overlay"),size:wgpu::Extent3d {width:1,height:1,depth_or_array_layers:1},mip_level_count:1,sample_count:1,dimension:wgpu::TextureDimension::D2,format:wgpu::TextureFormat::R32Uint,usage:wgpu::TextureUsages::TEXTURE_BINDING,view_formats:&[]}).create_view(&Default::default()),
            composite_view: None,
            coarse_view: None,
            next_view: None,
            display_geometry: None,
            full_document_bound: false,

            document_extent: [0; 2],
            encode_srgb: color
                .shader_encoding(format)
                .expect("view encoding was validated"),
            corner_radius: 0.0,
            picker,
            cursor_pipeline,
            shade,
            cursor_icons,
            cursor_buffer,
            cursor_vertices: Vec::with_capacity(256),
            uploads: Uploads::new(device, 16 * 1024),
            camera_data: None,
            quarter_turns: 0,
            retention: TargetRetention::Discarded,
            target_displayed: false,
            overlay: None,
            overlay_damage: Vec::new(),
            elevated_overlays: Vec::new(),
            elevated_damage: Vec::new(),
            retired_elevated_damage: Vec::new(),
            retained_image: None,
            history: Default::default(),
            presented_drawing: None,
            presented_scene_preview: false,
            last_artwork_pipeline: None,
            committed_bind_group: None,
            committed_camera_data: None,
            committed_document_extent: [0; 2],
            committed_shade_data: None,
            committed_overviews: Vec::new(),
            committed_held_navigator: false,
            transition_device: device.for_resource(),
            held: None,
            held_draw: None,
            held_generation: 0,
            committed_generation: 0,
            min_held_generation: 0,
            held_alpha: Default::default(),
            held_fade_started_ns: None,
            reduced_motion: false,
            pending_commit: None,
            presented_overview_buffer: None,
            presented_view: None,
            presented_selection_overlay: None,
            presented_motion: None,
            glass_motion: None,
            motion_views: None,
            overlays_changed: false,
            uses_glass: true,
            backdrop: None,
            elevated_backdrops: Vec::new(),
            glass_source: GlassSource::None,
            still: None,
            source_camera: None,
            sharp_camera: None,
            sharp_camera_valid: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            sharp_rail: None,
            sharp_rail_frames: [0; 2],
            presented_area: 0,
            shaded_area: 0,
            shader,
            pipeline_layout,
            format,
            color,
            overview_pipeline: None,
            navigator_view: None,
            overview_buffer: standalone_overview.then(|| Self::overview_buffer(device, std::mem::size_of::<[f32; 21]>() as u64)),
            overviews: Vec::new(),
            overviews_changed: false,
            standalone_overview,
            corner_mask: None,
        };
        presenter.prepare_overviews(renderer);
        presenter.pipelines_ready(renderer);
        presenter
    }

    pub fn prepare_overviews(&mut self, renderer: &WgpuRasterizer) {
        if self.overview_pipeline.is_some() {
            return;
        }
        let device = &renderer.device;
        let instance = wgpu::VertexBufferLayout {
            array_stride: 84,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32, 5 => Float32x4],
        };
        for standalone in [false,true] {
            let blend = wgpu::BlendState {
                color: wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING.color,
                alpha: if standalone { wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING.alpha }
                    else { wgpu::BlendComponent { src_factor:wgpu::BlendFactor::Zero, dst_factor:wgpu::BlendFactor::One, operation:wgpu::BlendOperation::Add } },
            };
            let pipeline=self.recipes.overviews[usize::from(standalone)].get_or_init(||
                surface_pipeline(device, "in-surface document overviews", &self.pipeline_layout, &self.shader,
                    ["overview_vertex", "overview_fragment"], Some(instance.clone()), self.format, Some(blend)));
            if standalone==self.standalone_overview {self.overview_pipeline=Some(pipeline.clone());}
        }
    }

    fn overview_buffer(device: &wgpu::Device, size: u64) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("overview placements"),
            size: size.next_power_of_two(),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// Reuses the composition, bindings and current presentation pass. An
    /// unchanged placement uploads nothing; painting never exports preview pixels.
    pub fn set_overviews(&mut self, renderer: &WgpuRasterizer, placements: &[OverviewPlacement]) {
        let data = placements.iter().filter_map(|p| p.packed());
        if self.overviews.iter().copied().eq(data.clone()) {
            return;
        }
        self.overviews.clear();
        self.overviews.extend(data);
        self.overviews_changed = true;
        if !self.overviews.is_empty() {
            self.prepare_overviews(renderer);
        }
        let device = &renderer.device;
        let size = std::mem::size_of_val(self.overviews.as_slice()) as u64;
        if size > 0
            && self
                .overview_buffer
                .as_ref()
                .is_none_or(|b| b.size() < size)
        {
            self.overview_buffer = Some(Self::overview_buffer(device, size));
        }
        self.pipelines_ready(renderer);
    }

    /// Native child surfaces do not inherit the parent window's rounded clip.
    /// Zero (the default on web) keeps an opaque rectangular viewport.
    pub fn set_corner_radius(&mut self, physical_pixels: f32) {
        self.corner_radius = physical_pixels.max(0.0);
    }

    pub fn retains_target(&self) -> bool { self.retention == TargetRetention::Kept }

    pub fn set_backdrop(&mut self, renderer: &WgpuRasterizer, regions: &[BackdropRegion], style: BackdropBlurStyle, hold: bool) {
        if regions.is_empty() && self.backdrop.is_none() {
            return;
        }
        let backdrop = self.backdrop_blur(renderer);
        let changed = backdrop.regions() != regions || backdrop.style() != style;
        backdrop.set_style(style);
        backdrop.set_regions(regions);
        backdrop.set_hold(hold);
        self.overlays_changed |= changed;
        self.pipelines_ready(renderer);
    }

    fn backdrop_blur(&mut self, renderer: &WgpuRasterizer) -> &mut crate::backdrop_blur::BackdropBlur {
        let (device, format, color, recipes) = (&renderer.device, self.format, self.color, &self.recipes);
        self.backdrop.get_or_insert_with(|| crate::backdrop_blur::BackdropBlur::from_recipes(device, format,
            recipes.backdrop.get_or_init(|| crate::backdrop_blur::Recipes::new(device, format, color))))
    }

    fn backdrop_margin(&self) -> Option<u32> {
        self.backdrop.as_ref().map(|b| b.margin())
            .or_else(|| self.elevated_backdrops.first().map(|e| e.blur.margin()))
    }

    pub fn set_elevated_backdrop(
        &mut self,
        renderer: &WgpuRasterizer,
        layers: &[Vec<BackdropRegion>],
        style: BackdropBlurStyle,
        hold: bool,
    ) {
        if layers.is_empty() && self.elevated_backdrops.is_empty() {
            return;
        }
        let (device, format, color, recipes) = (&renderer.device, self.format, self.color, &self.recipes);
        if !layers.is_empty() {
            let backdrop_recipes = recipes.backdrop.get_or_init(|| crate::backdrop_blur::Recipes::new(device, format, color));
            while self.elevated_backdrops.len() < layers.len() {
                self.elevated_backdrops.push(ElevatedBackdropSlot {
                    blur: crate::backdrop_blur::BackdropBlur::from_recipes(device, format, backdrop_recipes),
                    idle_frames: 0,
                });
            }
        }
        for (k, regions) in layers.iter().enumerate() {
            let slot = &mut self.elevated_backdrops[k];
            slot.idle_frames = 0;
            let changed = slot.blur.regions() != regions.as_slice() || slot.blur.style() != style;
            slot.blur.set_style(style);
            slot.blur.set_regions(regions);
            slot.blur.set_hold(hold);
            self.overlays_changed |= changed;
        }
        for slot in self.elevated_backdrops.iter_mut().skip(layers.len()) {
            if !slot.blur.regions().is_empty() {
                slot.blur.set_regions(&[]);
                self.overlays_changed = true;
            }
            slot.blur.set_hold(hold);
        }
        if layers.iter().any(|l| !l.is_empty()) {
            let _ = self.elevated_glass_ready(renderer);
        }
    }

    pub fn set_still(&mut self, renderer: &WgpuRasterizer, still: Option<(&wgpu::Texture, [f32; 4])>) {
        if self.still.as_ref().map(|still| (&still.texture, still.paper)) == still {
            return;
        }
        self.presented_variant = None;
        let (device, format, color) = (&renderer.device, self.format, self.color);
        let recipes = self.recipes.backdrop.get_or_init(|| crate::backdrop_blur::Recipes::new(device, format, color));
        self.still = still.map(|(texture, paper)| BackdropStill {
            texture: texture.clone(),
            group: chrome_group(device, &recipes.chrome_layout, texture),
            paper,
            blurred: false,
        });
    }

    pub fn glass_ready(&self) -> bool {
        self.backdrop.as_ref().is_some_and(|backdrop| backdrop.pipelines().chain(backdrop.quarter_pipelines()).all(crate::Deferred::ready))
    }

    pub fn transition_ready(&self, renderer: &WgpuRasterizer) -> bool {
        renderer.compilation.require([&self.recipes.transition.pipeline], crate::startup::DOCUMENT)
    }

    pub fn base_glass_ready(&mut self, renderer: &WgpuRasterizer) -> bool {
        let blur = self.backdrop_blur(renderer);
        renderer.compilation.require(blur.pipelines(), crate::startup::DOCUMENT)
    }

    pub fn glass_fallbacks_ready(&mut self, renderer: &WgpuRasterizer) -> bool {
        let fallback = self.backdrop_blur(renderer).fallback().clone();
        renderer.compilation.require([&fallback], crate::startup::DOCUMENT)
    }

    pub fn elevated_glass_ready(&mut self, renderer: &WgpuRasterizer) -> bool {
        let blur = self.backdrop_blur(renderer);
        renderer.compilation.require(blur.pipelines().chain(blur.quarter_pipelines()), crate::startup::DOCUMENT)
    }

    pub fn ui_pipelines_ready(
        &mut self,
        renderer: &WgpuRasterizer,
        has_still: bool,
        has_base_backdrops: bool,
        has_elevated_backdrops: bool,
        has_fallbacks: bool,
        draw_held_base: bool,
    ) -> bool {
        let mut ready = true;
        if draw_held_base {
            ready &= self.transition_ready(renderer);
            if has_base_backdrops {
                ready &= self.base_glass_ready(renderer);
            }
        } else if !has_still && has_fallbacks {
            ready &= self.glass_fallbacks_ready(renderer);
        }
        if has_still || has_elevated_backdrops {
            ready &= self.elevated_glass_ready(renderer);
        }
        ready
    }

    pub fn canvas_glass_ready(&mut self, renderer: &WgpuRasterizer, has_still: bool, has_elevated_backdrops: bool) -> bool {
        if has_still || has_elevated_backdrops {
            self.elevated_glass_ready(renderer)
        } else {
            true
        }
    }

    pub fn committed_generation(&self) -> u64 {
        self.committed_generation
    }

    pub fn set_committed_generation(&mut self, generation: u64) {
        self.committed_generation = generation;
    }

    pub fn set_min_held_generation(&mut self, generation: u64) {
        self.min_held_generation = generation;
    }

    fn eligible_held(&self, renderer: &WgpuRasterizer, physical: [u32; 2], quarter_turns: u32, min_generation: u64) -> Option<&crate::HeldCanvas> {
        let size = display_geometry::physical_to_buffer_extent(physical, quarter_turns);
        let presented = self.presented_drawing.is_some_and(|drawing| {
            drawing.showing && drawing.document == renderer.presentation.document
        });
        self.held.as_ref().filter(|held| {
            held.canvas.is_some()
                && held.compatible(&renderer.device, size, self.format, self.color, quarter_turns, min_generation)
                && held.covers(renderer.presentation.document, presented)
        })
    }

    pub fn has_compatible_held(&self, renderer: &WgpuRasterizer, physical: [u32; 2], quarter_turns: u32, min_generation: u64) -> bool {
        self.eligible_held(renderer, physical.map(|n| n.max(1)), quarter_turns, min_generation).is_some()
    }

    pub fn set_reduced_motion(&mut self, reduced: bool) -> bool {
        let changed = self.reduced_motion != reduced;
        self.reduced_motion = reduced;
        changed
    }

    pub fn tab_switch_fade_started(&self) -> bool {
        self.held_fade_started_ns.is_some()
    }

    pub fn tab_switch_fade_end_ns(&self) -> Option<u64> {
        if self.reduced_motion {
            return None;
        }
        let held = self.held.as_ref().filter(|h| h.crossfade_distinct && h.canvas.is_some())?;
        let _ = held;
        self.held_fade_started_ns.map(|started| started.saturating_add(layer_render::CANVAS_FADE_NS))
    }

    pub fn tab_switch_fading(&self) -> bool {
        self.tab_switch_fade_end_ns().is_some()
    }

    fn invalidate_unsubmitted_uploads(&mut self, clear_fill: bool) {
        self.history.invalidate();
        self.camera_data = None;
        self.source_camera = None;
        self.shade.drawn = None;
        self.overviews_changed = !self.overviews.is_empty();
        self.picker.invalidate();
        if let Some(retained) = &mut self.retained_image {
            retained.current = false;
        }
        if let Some(draw) = &mut self.held_draw {
            draw.invalidate();
        }
        self.sharp_rail = None;
        if let Some(backdrop) = &mut self.backdrop {
            backdrop.clear_sharp_rail();
            backdrop.invalidate();
        }
        for slot in &mut self.elevated_backdrops {
            slot.blur.invalidate();
        }
        if let Some(still) = &mut self.still {
            still.blurred = false;
        }
        if clear_fill {
            self.fill_before = None;
            self.bind_group = None;
        }
    }

    pub fn commit_present(&mut self, presented: bool) {
        let Some(commit) = self.pending_commit.take() else {
            if !presented {
                self.invalidate_unsubmitted_uploads(false);
            }
            return;
        };
        if !presented {
            self.invalidate_unsubmitted_uploads(commit.capture_before);
            return;
        }
        self.target_displayed = true;
        if let Some(retained) = &mut self.retained_image {
            retained.current = commit.retained_current;
        }
        self.presented_view = Some(commit.view);
        if let Some(pipeline) = commit.last_artwork_pipeline {
            self.last_artwork_pipeline = Some(pipeline);
        }
        self.committed_bind_group = commit.bind_group;
        self.committed_camera_data = Some(commit.camera_data);
        self.committed_document_extent = commit.document_extent;
        self.committed_shade_data = commit.shade_data;
        self.committed_overviews = commit.overviews;
        self.committed_held_navigator = commit.held_navigator_visible;
        self.held_alpha = commit.fade;
        self.held_fade_started_ns = commit.started_ns;
        self.presented_overview_buffer = commit.overview_buffer;
        self.presented_drawing = Some(commit.drawing);
        self.presented_scene_preview = commit.scene_preview;
        self.presented_selection_overlay = commit.selection_overlay;
        self.presented_variant = Some(commit.variant);
        if !commit.overview_only {
            self.fill_reveal = commit.fill_reveal;
        }
        if commit.capture_before {
            self.bind_group = None;
        }
        self.overlays_changed = false;
        if commit.drop_held {
            self.held = None;
            self.held_draw = None;
            self.held_fade_started_ns = None;
        } else if let Some(held) = &mut self.held {
            if commit.drop_canvas {
                held.canvas = None;
                self.held_fade_started_ns = None;
            }
            if commit.drop_navigator {
                held.navigator = None;
            }
            if commit.drop_canvas || commit.drop_navigator {
                self.held_draw = None;
            }
            if held.canvas.is_none() && held.navigator.is_none() {
                self.held = None;
                self.held_fade_started_ns = None;
            }
        }
    }

    pub fn clear_held(&mut self, clear_presented: bool) {
        self.pending_commit = None;
        if self.held.is_some() || self.held_draw.is_some() || self.held_fade_started_ns.is_some() {
            self.held = None;
            self.held_draw = None;
            self.held_alpha = Default::default();
            self.held_fade_started_ns = None;
            self.history.invalidate();
        }
        if clear_presented {
            self.presented_drawing = None;
            self.presented_view = None;
            self.last_artwork_pipeline = None;
            self.committed_bind_group = None;
            self.committed_camera_data = None;
            self.committed_document_extent = [0; 2];
            self.committed_shade_data = None;
            self.committed_overviews.clear();
            self.committed_held_navigator = false;
            self.committed_generation = 0;
            self.history.invalidate();
        }
    }

    pub fn set_backdrop_hold(&mut self, hold: bool) {
        if let Some(backdrop) = self.backdrop.as_mut() {
            backdrop.set_hold(hold);
        }
        for slot in &mut self.elevated_backdrops {
            slot.blur.set_hold(hold);
        }
    }

    pub fn inherit_backdrop(&mut self, renderer: &WgpuRasterizer, other: &Self) {
        if let Some(backdrop) = &other.backdrop {
            self.set_backdrop(renderer, backdrop.regions(), backdrop.style(), false);
        }
        if !other.elevated_backdrops.is_empty() {
            let style = other.elevated_backdrops[0].blur.style();
            let layers: Vec<Vec<BackdropRegion>> = other.elevated_backdrops.iter()
                .filter(|s| !s.blur.regions().is_empty())
                .map(|s| s.blur.regions().to_vec())
                .collect();
            self.set_elevated_backdrop(renderer, &layers, style, false);
        }
    }

    pub fn set_uses_glass(&mut self, renderer: &WgpuRasterizer, uses_glass: bool) {
        if self.uses_glass == uses_glass {
            return;
        }
        self.uses_glass = uses_glass;
        if uses_glass {
            self.backdrop_blur(renderer);
        }
        self.pipelines_ready(renderer);
    }

    pub fn uses_glass(&self) -> bool {
        self.uses_glass
    }

    pub fn prepare_chrome(&mut self, renderer: &WgpuRasterizer) -> bool {
        self.prepare_overviews(renderer);
        self.backdrop_blur(renderer);
        if !self.pipelines_ready(renderer) { return false; }
        if self.uses_glass { self.glass_ready() } else { self.chrome_ready() }
    }

    pub fn chrome_ready(&self) -> bool {
        self.backdrop.as_ref().is_some_and(|backdrop| backdrop.pipelines().into_iter().all(crate::Deferred::ready))
    }

    pub fn backdrop_frames(&self) -> [u64; 2] {
        self.backdrop.as_ref().map_or([0; 2], |b| b.frames())
    }

    pub fn sharp_rail_bytes(&self) -> u64 {
        self.sharp_rail.as_ref().map_or(0, |s| crate::texture_bytes(&s.texture))
    }

    pub fn sharp_rail_frames(&self) -> [u64; 2] {
        self.sharp_rail_frames
    }

    #[cfg(test)]
    pub(crate) fn backdrop_cache_texture(&self) -> Option<wgpu::Texture> {
        self.backdrop.as_ref().and_then(|b| b.cache_texture())
    }

    pub fn elevated_backdrop_frames(&self) -> [u64; 2] {
        self.elevated_backdrops.iter().fold([0; 2], |[a, b], slot| {
            let [c, d] = slot.blur.frames();
            [a + c, b + d]
        })
    }

    pub fn elevated_backdrop_bytes(&self) -> u64 {
        self.elevated_backdrops.iter().map(|slot| slot.blur.texture_bytes()).sum()
    }

    pub fn has_idle_elevated_backdrops(&self) -> bool {
        self.elevated_backdrops.last().is_some_and(|slot| slot.blur.regions().is_empty())
    }

    pub fn evict_idle_elevated_backdrops(&mut self) {
        while self.elevated_backdrops.last().is_some_and(|slot| slot.blur.regions().is_empty()) {
            self.elevated_backdrops.pop();
        }
    }

    pub fn backdrop_settling(&self) -> bool {
        self.backdrop.as_ref().is_some_and(crate::backdrop_blur::BackdropBlur::settling)
            || self.elevated_backdrops.iter().any(|s| s.blur.settling())
    }

    pub fn surface_color(&self) -> SdrSurfaceColor { self.color }

    pub fn damage_area_pixels(&self) -> u64 { self.presented_area }
    pub fn content_revision(&self, renderer: &WgpuRasterizer) -> Option<(u64,u64)> {
        if self.canvas_revision()!=Some(renderer.canvas_preview_revision()) {return None;}
        renderer.selected_display_cache()?.content_revision()
    }
    pub fn canvas_revision(&self) -> Option<u64> {
        self.presented_drawing.filter(|drawing| drawing.showing).and_then(|_| self.history.valid().then_some(self.history.artwork_revision))
    }
    /// Whether the last presentation drew the paper lighting; its pipelines
    /// compile when lighting is first shown.
    pub fn paper_lighting_drawn(&self) -> bool { self.presented_variant.is_some_and(|(_, lit)| lit) }
    #[cfg(test)]
    pub(crate) fn stand_in_drawn(&self) -> bool {
        self.presented_drawing.is_some_and(|drawing| drawing.showing) && self.presented_variant.is_some_and(|(stand_in, _)| stand_in)
    }
    /// Pixels of the last presentation that ran the artwork shader.
    pub fn shaded_area_pixels(&self) -> u64 { self.shaded_area }

    pub fn overlay(&mut self, overlay: Option<(wgpu::RenderPipeline, wgpu::BindGroup, wgpu::Texture, Vec<[u32; 4]>)>, damage: impl IntoIterator<Item = [u32; 4]>) {
        let rect = |[x, y, width, height]: [u32; 4]| crate::pixel_rect::PixelRect::new(x, y, x + width, y + height);
        let prev = self.overlay.take();
        self.overlay = overlay.map(|(pipeline, group, texture, coverage)| {
            let blur_group = prev.filter(|old| old.texture == texture).and_then(|old| old.blur_group);
            ChromeLayerOverlay { pipeline, group, texture, coverage: coverage.into_iter().map(rect).collect(), blur_group }
        });
        if self.overlay.is_none() && let Some(backdrop) = self.backdrop.as_mut() {
            backdrop.clear_chrome();
        }
        self.overlay_damage.extend(damage.into_iter().map(rect));
    }

    pub fn elevated_overlays(
        &mut self,
        overlays: Vec<(wgpu::RenderPipeline, wgpu::BindGroup, wgpu::Texture, Vec<[u32; 4]>)>,
        damage: Vec<Vec<[u32; 4]>>,
    ) {
        let rect = |[x, y, width, height]: [u32; 4]| crate::pixel_rect::PixelRect::new(x, y, x + width, y + height);
        let mut prev = std::mem::take(&mut self.elevated_overlays);
        if prev.len() > overlays.len() {
            for retired in prev.iter().skip(overlays.len()) {
                self.retired_elevated_damage.extend_from_slice(&retired.coverage);
            }
            self.overlays_changed = true;
        } else if prev.len() < overlays.len() {
            self.overlays_changed = true;
        }
        self.elevated_overlays = overlays.into_iter().map(|(pipeline, group, texture, coverage)| {
            let blur_group = prev.iter().position(|old| old.texture == texture)
                .and_then(|idx| prev.swap_remove(idx).blur_group);
            ChromeLayerOverlay {
                pipeline,
                group,
                texture,
                coverage: coverage.into_iter().map(rect).collect(),
                blur_group,
            }
        }).collect();
        if self.elevated_damage.len() < damage.len() {
            self.elevated_damage.resize_with(damage.len(), Vec::new);
        }
        for (dst, src) in self.elevated_damage.iter_mut().zip(damage) {
            dst.extend(src.into_iter().map(rect));
        }
    }

    /// Reset destination history on every swapchain reconfiguration.
    pub fn set_target_retention(&mut self, retention: TargetRetention) {
        self.retention = retention;
        self.target_displayed = false;
        self.history = Default::default();
        self.retained_image = self.retained_image.take().filter(|_| retention != TargetRetention::Discarded);
    }

    pub fn inherit_target(&mut self, previous: &Self) {
        self.set_target_retention(previous.retention);
        self.target_displayed = previous.target_displayed;
    }

    fn retained_image(&mut self, device: &wgpu::Device, size: wgpu::Extent3d) -> (wgpu::Texture, bool) {
        if self.retained_image.as_ref().is_none_or(|image| image.texture.size() != size) {
            self.retained_image = Some(RetainedImage {
                texture: device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("retained viewport"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: self.format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::COPY_SRC
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                }),
                current: false,
            });
        }
        let image = self.retained_image.as_ref().unwrap();
        (image.texture.clone(), image.current)
    }

    pub fn set_color_picker(&mut self, overlay: Option<layer_render::ColorPickerOverlay>) {
        self.picker.set(overlay);
    }

    pub fn set_cursor(&mut self, device: &wgpu::Device, segments: &[CursorSegment], output_scale: crate::OutputScale) {
        let scale = output_scale.factor();
        let vertices = segments.iter().map(|s| scale_cursor_segment(s, scale));
        if self.cursor_vertices.iter().copied().eq(vertices.clone()) { return; }
        self.overlays_changed = true;
        self.cursor_vertices.clear();
        self.cursor_vertices.extend(vertices);
        let size = std::mem::size_of_val(self.cursor_vertices.as_slice()) as u64;
        if self.cursor_buffer.size() < size {
            self.cursor_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("cursor segments"),
                size: size.next_power_of_two(),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
    }

    fn presentation_for_main(&self, renderer: &WgpuRasterizer, page: Option<&crate::scene::scale::PresentedPage<'_>>) -> crate::DrawingPresentation {
        let mut presentation = renderer.presentation;
        presentation.whole = renderer.presentation.showing && page.is_some_and(|p| p.is_whole());
        if self.overviews.is_empty() { presentation.navigator = false; }
        presentation
    }

    pub fn committed_main_document(&self) -> Option<(u64, layer_core::PortableId)> {
        (!self.standalone_overview).then_some(self.presented_drawing?).filter(|d| d.showing).and_then(|d| d.document)
    }

    pub fn committed_main_whole(&self) -> bool {
        !self.standalone_overview && self.presented_drawing.is_some_and(|d| d.showing && d.whole)
    }

    fn committed_artwork_current(&self, renderer: &WgpuRasterizer, page: Option<&crate::scene::scale::PresentedPage<'_>>) -> bool {
        let [composite, coarse, next] = page.map_or([&renderer.empty_view; 3], |p| p.views(&renderer.empty_view));
        let geometry = page.map_or(&self.disabled_local_buffer, |p| p.geometry());
        let previous = &self.history;
        previous.valid()
            && self.presented_selection_overlay == renderer.selection_overlay
            && self.presented_motion == renderer.display_motion().map(|(_, values, moved, revision)| (values, moved, revision))
            && (previous.revision == renderer.composite_revision || previous.revision == renderer.presentable_revision)
            && previous.selection_revision == renderer.selection_paint_revision
            && previous.outline_revision == renderer.display_selection_revision
            && self.fill_reveal == renderer.fill_reveal
            && self.document_extent == renderer.document_extent
            && self.composite_view.as_ref() == Some(composite) && self.coarse_view.as_ref() == Some(coarse)
            && self.next_view.as_ref() == Some(next) && self.display_geometry.as_ref() == Some(geometry)
    }

    pub fn committed_matches_output(&self, renderer: &WgpuRasterizer, view: ViewState) -> bool {
        let (doc, page) = (self.committed_main_document(), renderer.presentation_page(Some(view)));
        doc.is_some() && doc == renderer.active_document()
            && self.committed_main_whole() == (renderer.presentation.showing && page.as_ref().is_some_and(|p| p.is_whole()))
            && self.presented_view.is_some_and(|(presented, ..)| presented == view)
            && self.committed_document_extent == renderer.document_extent
            && self.committed_artwork_current(renderer, page.as_ref())
    }

    pub fn needs_present(&self, renderer: &WgpuRasterizer, view: ViewState, surround_linear: [f32; 4]) -> bool {
        let page=renderer.presentation_page(Some(view));
        let previous = &self.history;
        !self.committed_artwork_current(renderer, page.as_ref())
            || (self.held_alpha != self.transition_alpha(renderer, view))
            || self.presented_drawing != Some(self.presentation_for_main(renderer, page.as_ref()))
            || self.presented_view != Some((view, surround_linear, self.quarter_turns, self.corner_radius))
            || (renderer.presentation.showing && { let (stand_in, lit, _) = self.bound_viewport_for_page(renderer, page.as_ref()); self.presented_variant != Some((stand_in, lit)) })
            || previous.hdr != self.hdr_options
            || previous.proof != self.proof_options
            || previous.screen != self.screen_options
            || self.overlays_changed
            || (renderer.presentation.showing && self.shade.changed(renderer))
            || self.picker.changed()
            || self.camera_data.is_none_or(|old| old[62..64] != renderer.clipping_preview.map(f32::from))
            || (!self.overviews.is_empty() && previous.navigator_revision != renderer.navigator.revision)
            || previous.overviews != self.drawn_overviews()
            || self.backdrop.as_ref().is_some_and(|b| b.needs_refresh())
            || self.elevated_backdrops.iter().any(|e| e.blur.needs_refresh())
            || self.elevated_damage.iter().any(|d| !d.is_empty())
            || !self.retired_elevated_damage.is_empty()
            || self.bind_group.is_none()
            || self.selection_buffer.as_ref() != Some(renderer.presented_selection().map_or(&renderer.unclipped, |(_, _, b)| b))
            || self.saved_selection_buffer.as_ref() != Some(renderer.selection_previews.texture.as_ref().unwrap_or(&self.empty_saved_selection))
            || self.paint_map_view.as_ref() != Some(renderer.selection_painter.as_ref().and_then(|p| p.active.as_ref()).map_or(&self.empty_saved_selection, |a| &a.preview_map_view))
            || self.paint_pages_view.as_ref() != Some(renderer.selection_painter.as_ref().and_then(|p| p.active.as_ref()).map_or(&self.empty_saved_selection, |a| &a.preview_pages_view))
    }

    /// The target is a toolkit-owned framebuffer or acquired surface texture.
    /// No pixel readback, GPU completion wait, or document re-rasterization.
    pub fn present(
        &mut self,
        renderer: &WgpuRasterizer,
        target: &wgpu::TextureView,
        view: ViewState,
        surround_linear: [f32; 4],
    ) -> Result<wgpu::SubmissionIndex, GpuRasterError> {
        let mut encoder = renderer
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("viewport presentation"),
            });
        self.encode(renderer, &mut encoder, target, view, surround_linear)?;
        let Some(submitted) = renderer.device.submit(&renderer.queue,[encoder.finish()]) else {
            self.commit_present(false);
            return Err(GpuRasterError::WaitFailed("GPU device service retired".into()));
        };
        self.commit_present(true);
        if let Some(timer) = &mut self.timing {
            timer.submitted(renderer.queue());
        }
        Ok(submitted)
    }

    /// Rotate the logical viewport into a display's native buffer orientation.
    /// Cursor, selection and Navigator coordinates remain in logical pixels.
    pub fn set_surface_rotation(&mut self, clockwise_quarter_turns: u32) {
        let turns = clockwise_quarter_turns % 4;
        if self.quarter_turns == turns {
            return;
        }
        self.quarter_turns = turns;
        self.set_target_retention(self.retention);
        self.invalidate_unsubmitted_uploads(true);
    }

    pub fn quarter_turns(&self) -> u32 { self.quarter_turns }

    /// Encode into the host's submission, allowing native GPU interop barriers
    /// and completion signals to surround the same viewport pass.
    pub fn encode(
        &mut self,
        renderer: &WgpuRasterizer,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        view: ViewState,
        surround_linear: [f32; 4],
    ) -> Result<(), GpuRasterError> {
        self.encode_content(renderer, encoder, target, view, surround_linear, false)
    }

    fn overview_rect(placement: &[f32; 21], view: ViewState, rotation: u32) -> crate::pixel_rect::PixelRect {
        crate::present_damage::surface_bounds([placement[0],placement[1],placement[2],placement[3]],view,rotation)
            .intersect(crate::present_damage::surface_bounds([placement[17],placement[18],placement[19],placement[20]],view,rotation))
    }
    fn capture_into(&mut self, encoder:&mut wgpu::CommandEncoder)->Option<crate::HeldCanvas> {
        let Some(drawing) = self.presented_drawing.filter(|drawing| drawing.showing) else {
            return self.held.take();
        };
        let Some((view,_,rotation,_)) = self.presented_view else {
            return self.held.take();
        };
        let old_held = self.held.take();
        self.held_fade_started_ns = None;
        let old_canvas_alpha = self.held_alpha.drawing.filter(|&a| a > 0. && old_held.as_ref().is_some_and(|h| h.canvas.is_some()));
        let old_nav_alpha = self.held_alpha.navigator.filter(|&a| a > 0. && old_held.as_ref().is_some_and(|h| h.navigator.is_some()));
        let size=Self::buffer_extent(view,rotation);
        let bounds=crate::pixel_rect::PixelRect::full(size);
        let rect=self.committed_overviews.iter().map(|p|Self::overview_rect(p,view,rotation)).fold(crate::pixel_rect::PixelRect::EMPTY,|a,b|a.union(b)).intersect(bounds);
        let committed_group = self.committed_bind_group.as_ref();
        let committed_camera = self.committed_camera_data;
        let navigator_bindings=(drawing.navigator && !rect.is_empty()).then(|| {
            self.overview_pipeline.as_ref().and_then(|_|self.recipes.overviews[1].get()).filter(|pipeline|pipeline.ready())
                .zip(self.presented_overview_buffer.as_ref()).zip(committed_group).zip(committed_camera)
        }).flatten();
        let canvas_bindings=(!self.standalone_overview)
            .then(||self.last_artwork_pipeline.as_ref().zip(committed_group).zip(committed_camera))
            .flatten();
        if canvas_bindings.is_none() && navigator_bindings.is_none() {
            self.held_draw = None;
            return old_held;
        }
        if let Some(camera) = committed_camera {
            let bytes = unsafe {
                std::slice::from_raw_parts(camera.as_ptr().cast::<u8>(), std::mem::size_of_val(&camera))
            };
            let _ = self.uploads.write_at(encoder, &self.uniform, CAPTURE_CAMERA.into(), bytes);
        }
        if self.shade.drawn != self.committed_shade_data {
            let bytes: Vec<u8> = self.committed_shade_data.unwrap_or([0.; 24]).iter().flat_map(|v| v.to_ne_bytes()).collect();
            let _ = self.uploads.write(encoder, &self.shade.uniform, &bytes);
            self.shade.drawn = self.committed_shade_data;
        }
        if let Some((((_, buffer), _), _)) = navigator_bindings && !self.committed_overviews.is_empty() {
            let bytes = unsafe {
                std::slice::from_raw_parts(
                    self.committed_overviews.as_ptr().cast::<u8>(),
                    std::mem::size_of_val(self.committed_overviews.as_slice()),
                )
            };
            let _ = self.uploads.write(encoder, buffer, bytes);
            self.overviews_changed = true;
        }
        let blend_draw = if (old_canvas_alpha.is_some() || (navigator_bindings.is_some() && old_nav_alpha.is_some()))
            && self.recipes.transition.pipeline.ready()
            && let Some(old) = old_held.as_ref()
        {
            let draw = self.held_draw.get_or_insert_with(|| {
                crate::present_transition::TransitionDraw::new(&self.transition_device, &self.recipes.transition, old)
            });
            draw.invalidate();
            let _ = draw.update(&mut self.uploads, encoder, self.held_alpha, 0.);
            old.retain_until_complete(&self.transition_device, encoder);
            self.held_draw.take()
        } else {
            self.held_draw = None;
            None
        };
        self.uploads.finish_raw(encoder);
        let scratch=crate::HeldCanvas::texture(&self.transition_device,size,self.format);
        let navigator=if let Some((((pipeline,buffer),group),_))=navigator_bindings {
            crate::HeldCanvas::capture(encoder,&scratch,|pass| {
                pass.set_pipeline(pipeline);pass.set_bind_group(0,group,&[CAPTURE_CAMERA]);
                pass.set_vertex_buffer(0,buffer.slice(..));
                pass.set_scissor_rect(rect.min_x(),rect.min_y(),rect.width(),rect.height());
                pass.draw(0..6,0..self.committed_overviews.len() as u32);
                if old_nav_alpha.is_some()
                    && let (Some(draw), Some((_, old_rect))) = (&blend_draw, old_held.as_ref().and_then(|h| h.navigator.as_ref()))
                {
                    for placement in &self.committed_overviews {
                        let clip = crate::present_damage::surface_bounds([placement[17], placement[18], placement[19], placement[20]], view, rotation);
                        let area = old_rect.intersect(clip).intersect(rect);
                        if !area.is_empty() {
                            pass.set_scissor_rect(area.min_x(), area.min_y(), area.width(), area.height());
                            draw.draw(&self.recipes.transition, pass, 2);
                        }
                    }
                }
            });
            if self.standalone_overview {Some((scratch.clone(),bounds))}
            else {
                let image=crate::HeldCanvas::texture(&self.transition_device,[rect.width(),rect.height()],self.format);
                encoder.copy_texture_to_texture(wgpu::TexelCopyTextureInfo {texture:scratch.texture(),mip_level:0,
                    origin:wgpu::Origin3d {x:rect.min_x(),y:rect.min_y(),z:0},aspect:wgpu::TextureAspect::All},
                    wgpu::TexelCopyTextureInfo {texture:image.texture(),mip_level:0,origin:wgpu::Origin3d::ZERO,aspect:wgpu::TextureAspect::All},
                    wgpu::Extent3d {width:rect.width(),height:rect.height(),depth_or_array_layers:1});
                Some((image,rect))
            }
        } else if old_nav_alpha.is_some() && self.committed_held_navigator {
            old_held.as_ref().and_then(|h| h.navigator.clone())
        } else {None};
        let canvas=if let Some(((pipeline,group),_))=canvas_bindings {
            crate::HeldCanvas::capture(encoder,&scratch,|pass| {
                pass.set_pipeline(pipeline);pass.set_bind_group(0,group,&[CAPTURE_CAMERA]);pass.draw(0..3,0..1);
                if old_canvas_alpha.is_some() && let Some(draw) = &blend_draw {
                    draw.draw(&self.recipes.transition, pass, 0);
                }
            });
            Some(scratch)
        } else {None};
        let (paper_layers, paper_count) = crate::HeldCanvas::combine_papers(
            view.document_to_surface,
            self.committed_document_extent,
            old_held.as_ref(),
            old_canvas_alpha,
        );
        let paper_turns = if old_canvas_alpha == Some(1.0) && let Some(old) = old_held.as_ref() {
            old.quarter_turns
        } else {
            rotation
        };
        let captured_doc = if old_canvas_alpha == Some(1.0) {
            old_held.as_ref().and_then(|old| old.document)
        } else if old_canvas_alpha.is_some() {
            None
        } else {
            drawing.document.map(|(_,id)|id)
        };
        let captured_gen = if old_canvas_alpha == Some(1.0) && let Some(old) = old_held.as_ref() {
            old.generation
        } else if old_canvas_alpha.is_some() && let Some(old) = old_held.as_ref() {
            self.committed_generation.min(old.generation)
        } else {
            self.committed_generation
        };
        let held=crate::HeldCanvas::new(&self.transition_device,size,self.format,self.color,captured_doc,canvas,navigator)
            .with_blended_papers(paper_layers, paper_count, paper_turns, captured_gen);
        held.retain_until_complete(&self.transition_device,encoder);
        Some(held)
    }
    pub fn capture_held(&mut self, device:&wgpu::Device, queue:&wgpu::Queue)->Option<crate::HeldCanvas> {
        if *self.transition_device!=*device {return None;}
        let mut encoder=device.create_command_encoder(&Default::default());
        let held=self.capture_into(&mut encoder);
        self.transition_device.submit(queue,[encoder.finish()]);held
    }

    pub fn document_capture_extent(document: [u32; 2], max_side: u32) -> Option<[u32; 2]> {
        let [width, height] = document;
        if width == 0 || height == 0 || max_side == 0 {
            return None;
        }
        let long = width.max(height);
        if long <= max_side {
            return Some([width, height]);
        }
        let scale = max_side as f64 / long as f64;
        Some([
            ((width as f64 * scale).round() as u32).clamp(1, max_side),
            ((height as f64 * scale).round() as u32).clamp(1, max_side),
        ])
    }

    pub fn presented_canvas_frame(&self) -> Option<PresentedCanvasFrame> {
        if self.presented_scene_preview
            || !matches!(
            self.format,
            wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Bgra8Unorm
        ) || !self.presented_drawing.is_some_and(|d| d.showing)
        {
            return None;
        }
        let retained = self.retained_image.as_ref().filter(|image| image.current)?;
        let (view, _, quarter_turns, _) = self.presented_view?;
        let (_, document) = self.presented_drawing?.document?;
        Some(PresentedCanvasFrame {
            document,
            texture: retained.texture.clone(),
            view,
            document_extent: self.document_extent,
            quarter_turns,
        })
    }

    pub fn warm_document_capture(&mut self, renderer: &WgpuRasterizer) {
        self.prepare_paper_lighting(renderer);
        self.prepare_overviews(renderer);
        let shown = self.shown_pipeline(renderer, lit_paper(renderer));
        let generation = renderer.compilation.generation();
        for pipeline in [shown].into_iter().chain([
            &self.surround_pipeline,
            &self.cursor_pipeline,
            &self.recipes.transition.pipeline,
        ]).chain(self.recipes.overviews[1].get()) {
            renderer
                .compilation
                .warm(pipeline, crate::startup::OTHER, generation);
        }
    }

    fn capture_document_into(
        &self,
        renderer: &WgpuRasterizer,
        encoder: &mut wgpu::CommandEncoder,
        max_side: u32,
    ) -> Option<wgpu::Texture> {
        if renderer.artwork_frame.as_ref().is_some_and(|frame| frame.scene_preview)
            || !matches!(
            self.format,
            wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Bgra8Unorm
        ) || !self.full_document_bound
            || !self.presented_drawing.is_some_and(|d| {
                d.showing && d.document == renderer.presentation.document
            })
            || self.document_extent != renderer.document_extent
            || self.history.artwork_revision != renderer.artwork_revision
        {
            return None;
        }
        let pipeline = self.last_artwork_pipeline.as_ref()?;
        let bind_group = self.bind_group.as_ref()?;
        let mut data = self.camera_data?;
        let [doc_w, doc_h] = self.document_extent;
        let [cap_w, cap_h] = Self::document_capture_extent(self.document_extent, max_side)?;
        data[0] = doc_w as f32 / cap_w as f32;
        data[1] = 0.0;
        data[2] = 0.0;
        data[3] = doc_h as f32 / cap_h as f32;
        data[4] = 0.0;
        data[5] = 0.0;
        data[6] = doc_w as f32;
        data[7] = doc_h as f32;
        data[8] = cap_w as f32;
        data[9] = cap_h as f32;
        data[11] = 0.0;
        data[12..16].copy_from_slice(&[0.0; 4]);
        data[18] = 0.0;
        data[24] = 0.0;
        data[25] = 0.0;
        data[26] = 0.0;
        data[27] = 1.0;
        data[39] = 0.0;
        data[62] = 0.0;
        data[63] = 0.0;
        data[159] = 0.0;
        data[163..168].fill(0.0);
        let bytes = unsafe {
            std::slice::from_raw_parts(data.as_ptr().cast::<u8>(), std::mem::size_of_val(&data))
        };
        renderer
            .queue
            .write_buffer(&self.uniform, CAPTURE_CAMERA as u64, bytes);
        let texture = renderer.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("document hero capture"),
            size: wgpu::Extent3d {
                width: cap_w,
                height: cap_h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("document hero capture"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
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
        pass.set_viewport(0.0, 0.0, cap_w as f32, cap_h as f32, 0.0, 1.0);
        pass.set_scissor_rect(0, 0, cap_w, cap_h);
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, bind_group, &[CAPTURE_CAMERA]);
        pass.draw(0..3, 0..1);
        drop(pass);
        Some(texture)
    }

    pub fn capture_document_immediate(
        &self,
        renderer: &WgpuRasterizer,
        max_side: u32,
    ) -> Option<wgpu::Texture> {
        let mut encoder = renderer
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("document hero capture"),
            });
        let texture = self.capture_document_into(renderer, &mut encoder, max_side)?;
        renderer.submit_commands([encoder.finish()]);
        Some(texture)
    }

    fn clear_transient_bindings(&mut self) {
        self.bind_group = None;
        self.committed_bind_group = None;
        self.composite_view = None;
        self.coarse_view = None;
        self.next_view = None;
        self.display_geometry = None;
        self.full_document_bound = false;
    }

    fn present_with_page(
        &mut self,
        renderer: &WgpuRasterizer,
        target: &wgpu::TextureView,
        view: ViewState,
        surround_linear: [f32; 4],
        override_page: Option<crate::scene::scale::PresentedPage<'_>>,
    ) -> Result<wgpu::SubmissionIndex, GpuRasterError> {
        let mut encoder = renderer
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("viewport presentation"),
            });
        self.encode_content_with_page(renderer, &mut encoder, target, view, surround_linear, false, override_page)?;
        let Some(submitted) = renderer
            .device
            .submit(&renderer.queue, [encoder.finish()])
        else {
            self.commit_present(false);
            return Err(GpuRasterError::WaitFailed("GPU device service retired".into()));
        };
        self.commit_present(true);
        if let Some(timer) = &mut self.timing {
            timer.submitted(renderer.queue());
        }
        Ok(submitted)
    }

    pub async fn capture_document_async(
        &mut self,
        renderer: &mut WgpuRasterizer,
        max_side: u32,
    ) -> Result<Option<wgpu::Texture>, GpuRasterError> {
        if !renderer.has_presentable_frame()
            || !renderer.presentation.showing
            || renderer.artwork_frame.as_ref().is_some_and(|frame| frame.scene_preview)
        {
            return Ok(None);
        }
        let Some(extent) = Self::document_capture_extent(renderer.document_extent, max_side) else {
            return Ok(None);
        };
        self.prepare_paper_lighting(renderer);
        let (_, pipeline) = self.viewport_pipeline(renderer);
        renderer
            .compilation
            .prepare_all(
                pipeline
                    .into_iter()
                    .chain([
                        &self.surround_pipeline,
                        &self.cursor_pipeline,
                        &self.recipes.transition.pipeline,
                    ]),
            )
            .await
            .map_err(GpuRasterError::Effect)?;
        if !self.pipelines_ready(renderer) {
            return Ok(None);
        }
        let view = ViewState {
            width_px: extent[0],
            height_px: extent[1],
            document_to_surface: [
                extent[0] as f32 / renderer.document_extent[0] as f32,
                0.0,
                0.0,
                extent[1] as f32 / renderer.document_extent[1] as f32,
                0.0,
                0.0,
            ],
        };
        let live_covers = renderer
            .presentation_page(Some(view))
            .is_some_and(|page| page.covers_document(renderer.document_extent));
        let floor_ready = !live_covers && renderer.current_whole_floor_page(extent).is_some();
        let rendered_cache = if live_covers || floor_ready {
            None
        } else {
            renderer.render_whole_document_capture(view).await?
        };
        let has_whole = live_covers
            || floor_ready
            || rendered_cache.as_ref().and_then(|cache| cache.presentation()).is_some()
            || renderer.fallback_whole_floor_page().is_some();
        if !has_whole {
            return Ok(None);
        }
        let texture = renderer.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("document hero capture"),
            size: wgpu::Extent3d {
                width: extent[0],
                height: extent[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let target = texture.create_view(&Default::default());
        self.set_target_retention(TargetRetention::Discarded);
        if live_covers {
            self.present(renderer, &target, view, [0.0; 4])?;
        } else if let Some(cache) = &rendered_cache {
            let page = cache.presentation();
            self.present_with_page(renderer, &target, view, [0.0; 4], page)?;
            self.clear_transient_bindings();
        } else if let Some(page) = renderer
            .current_whole_floor_page(extent)
            .or_else(|| renderer.fallback_whole_floor_page())
        {
            self.present_with_page(renderer, &target, view, [0.0; 4], Some(page))?;
            self.clear_transient_bindings();
        } else {
            return Ok(None);
        }
        Ok(Some(texture))
    }
    pub fn buffer_extent(view: ViewState, quarter_turns: u32) -> [u32; 2] {
        display_geometry::physical_to_buffer_extent([view.width_px, view.height_px], quarter_turns)
    }
    #[allow(clippy::too_many_arguments)]
    fn encode_glass(&mut self, renderer: &WgpuRasterizer, encoder: &mut wgpu::CommandEncoder, view: ViewState, artwork: Option<&wgpu::RenderPipeline>,
        held_alpha: Option<f32>, changes: GlassChanges<'_>, timestamps: Option<&wgpu::RenderPassTimestampWrites<'_>>, repaint: &mut Vec<crate::pixel_rect::PixelRect>) -> Result<bool, GpuRasterError> {
        let Self { backdrop, elevated_backdrops, glass_source, overlay, elevated_overlays, still, uploads, recipes, held, held_draw, held_generation, bind_group, quarter_turns, document_extent, .. } = self;
        let held_alpha = held_alpha.filter(|&a| a > 0.0 && held_draw.is_some());
        let has_held = held_alpha.is_some();
        let (camera, extent, moved, content, held_paper) = match still {
            Some(still) => {
                let [x, y, width, height] = still.paper;
                (layer_core::Affine([width, 0., 0., height, x, y]), [1, 1], false, std::mem::replace(&mut still.blurred, true).then_some(&[][..]), None)
            }
            None if has_held && held_alpha.is_some_and(|a| a >= 1.0) && held.as_ref().is_none_or(|h| h.paper_layers().len() == 1) => {
                let (camera, extent) = held.as_ref().map_or(
                    (layer_core::Affine(view.document_to_surface), *document_extent),
                    |h| {
                        let first = h.paper_layers()[0];
                        (layer_core::Affine(first.document_to_surface), first.document_extent)
                    },
                );
                (camera, extent, false, changes.content, None)
            }
            None if has_held && let (Some(alpha), Some(h)) = (held_alpha, held.as_ref()) => {
                let blend_paper = crate::backdrop_blur::HeldPaper::scaled(h.paper_layers(), alpha);
                (layer_core::Affine(view.document_to_surface), *document_extent, false, changes.content, blend_paper)
            }
            None => (layer_core::Affine(view.document_to_surface), *document_extent, changes.moved, changes.content, None),
        };
        let size = [view.width_px, view.height_px];
        let timestamps = |began: bool| timestamps.filter(|_| !began).map(|t| wgpu::RenderPassTimestampWrites { end_of_pass_write_index: None, ..t.clone() });
        let picture = |blur: &crate::backdrop_blur::BackdropBlur, pass: &mut wgpu::RenderPass| {
            if let Some(still) = &still {
                blur.draw_chrome_quarter(pass, &still.group);
            } else if let (Some(artwork), Some(group)) = (artwork, &bind_group) {
                pass.set_pipeline(artwork);
                pass.set_bind_group(0, group, &[SOURCE_CAMERA]);
                pass.draw(0..3, 0..1);
                if has_held && let Some(draw) = &held_draw { draw.draw(&recipes.transition, pass, 1); }
            } else if has_held && let Some(draw) = &held_draw {
                draw.draw(&recipes.transition, pass, 1);
            }
        };
        let has_base_picture = still.is_some() || artwork.is_some() || has_held;
        let source = if still.is_some() {
            GlassSource::Still
        } else if artwork.is_some() {
            GlassSource::Artwork
        } else if has_held {
            GlassSource::Held(*held_generation)
        } else {
            GlassSource::None
        };
        let source_changed = *glass_source != source;
        *glass_source = source;
        let base_content = (!source_changed).then_some(content).flatten();
        let mut began = false;
        if has_base_picture && let Some(backdrop) = backdrop.as_mut() {
            backdrop.set_held_paper(held_paper);
            began = backdrop.encode(renderer, encoder, uploads, size, *quarter_turns, camera, extent, moved, base_content,
                |blur, pass, _| picture(blur, pass), timestamps(false), repaint)?;
            crate::performance_trace::counter(c"Capy viewport glass pixels", repaint.iter().map(|r| r.area()).sum());
            if let Some(overlay) = &overlay {
                backdrop.bind_chrome(renderer.device(), &overlay.texture);
            }
        }
        let active = elevated_backdrops.iter().rposition(|s| !s.blur.regions().is_empty()).map_or(0, |i| i + 1);
        if active > 0 && let Some(recipes) = recipes.backdrop.get() {
            for lower in overlay.iter_mut().chain(elevated_overlays.iter_mut().take(active - 1)) {
                lower.ensure_blur_group(renderer.device(), &recipes.chrome_layout);
            }
        }
        let mut stacked = base_content.map(|content| [content, repaint, changes.base].concat());
        for k in 0..active {
            let (earlier, rest) = elevated_backdrops.split_at_mut(k);
            let slot = &mut rest[0];
            slot.idle_frames = 0;
            let mut glass = Vec::new();
            slot.blur.set_held_paper(held_paper);
            began |= slot.blur.encode(renderer, encoder, uploads, size, *quarter_turns, camera, extent, false, stacked.as_deref(),
                |blur, pass, area| {
                    picture(blur, pass);
                    let glass = std::iter::once(backdrop.as_ref().filter(|_| has_base_picture)).chain(earlier.iter().map(|slot| Some(&slot.blur)));
                    let chrome = std::iter::once(overlay.as_ref()).chain(elevated_overlays.iter().map(Some)).chain(std::iter::repeat(None));
                    for (glass, chrome) in glass.zip(chrome) {
                        if let Some(glass) = glass { glass.draw_regions_quarter(pass, area); }
                        if let Some(group) = chrome.and_then(|chrome| chrome.blur_group.as_ref()) { blur.draw_chrome_quarter(pass, group); }
                    }
                }, timestamps(began), &mut glass)?;
            if let Some(stacked) = &mut stacked {
                stacked.extend_from_slice(&glass);
                stacked.extend(changes.elevated.get(k).into_iter().flatten());
            }
            repaint.extend(glass);
        }
        for slot in elevated_backdrops.iter_mut().skip(active) {
            repaint.extend(slot.blur.invalidate());
            slot.idle_frames = slot.idle_frames.saturating_add(1);
        }
        while elevated_backdrops.last().is_some_and(|s| s.blur.regions().is_empty() && s.idle_frames >= ELEVATED_IDLE_FRAMES) {
            elevated_backdrops.pop();
        }
        Ok(began)
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_sharp_rails(
        &mut self,
        renderer: &WgpuRasterizer,
        encoder: &mut wgpu::CommandEncoder,
        artwork_source: Option<&SharpRailArtworkSource<'_>>,
        extent: [u32; 2],
        fade: layer_render::CanvasFade,
        content_damage: Option<&[crate::pixel_rect::PixelRect]>,
        began: &mut bool,
        timestamps: Option<&wgpu::RenderPassTimestampWrites<'_>>,
    ) -> Result<(), GpuRasterError> {
        let bindings_changed = artwork_source.is_some_and(|s| s.bindings_changed);
        let draw_held = fade.drawing.is_some_and(|a| a > 0.) && self.held_draw.is_some();
        let sig = SharpRailCanvasSig {
            camera: artwork_source.map_or([0.0; CAMERA_FLOATS], |s| s.camera),
            hdr: self.hdr_options,
            proof: self.proof_options,
            screen: self.screen_options,
            held_alpha: fade,
            has_held: draw_held,
            held_generation: self.held_generation,
            has_artwork: artwork_source.is_some(),
            fill_reveal: artwork_source.and(renderer.fill_reveal),
            presented_drawing: artwork_source.map(|s| s.presentation),
            variant: artwork_source.map_or((false, false), |s| (s.stand_in, s.lit)),
            has_still: self.still.is_some(),
            extent,
            quarter_turns: self.quarter_turns,
        };
        let strip_info = self
            .backdrop
            .as_ref()
            .filter(|_| self.still.is_none())
            .and_then(|b| b.rail_strip_rect());
        let Some((raw_strip, px_per_dp)) = strip_info else {
            if let Some(cache) = &mut self.sharp_rail {
                let sig_matches = !bindings_changed && cache.sig == sig;
                if cache.tracker.on_hidden(sig_matches, content_damage) {
                    self.sharp_rail = None;
                    if let Some(backdrop) = &mut self.backdrop {
                        backdrop.clear_sharp_rail();
                    }
                }
            }
            return Ok(());
        };
        let need_strip = raw_strip.expand(2, extent);
        let (mut tracker, sig_matches) = match &self.sharp_rail {
            Some(cache) => {
                let valid = cache.valid.load(std::sync::atomic::Ordering::Acquire);
                let mut tracker = cache.tracker.clone();
                if !valid {
                    tracker.valid_strip_rect = crate::pixel_rect::PixelRect::EMPTY;
                    tracker.pending_damage.clear();
                }
                (tracker, valid && !bindings_changed && cache.sig == sig)
            }
            None => (SharpRailTracker::default(), false),
        };
        let (plan, _) = tracker.plan_visible(
            sig_matches,
            content_damage,
            need_strip,
            px_per_dp,
            extent,
            self.quarter_turns,
        );
        let camera_data = artwork_source.map(|s| s.camera);
        let upload_sharp_camera = |uploads: &mut Uploads,
                                   uniform: &wgpu::Buffer,
                                   sharp_camera: &mut Option<[f32; CAMERA_FLOATS]>,
                                   sharp_camera_valid: &std::sync::Arc<std::sync::atomic::AtomicBool>,
                                   held_draw: &mut Option<crate::present_transition::TransitionDraw>,
                                   encoder: &mut wgpu::CommandEncoder,
                                   strip: crate::pixel_rect::PixelRect|
         -> Result<(), GpuRasterError> {
            if let Some(mut sharp) = camera_data {
                sharp[11] = 0.0;
                sharp[27] = 1.0;
                sharp[164] = strip.min_x() as f32;
                sharp[165] = strip.min_y() as f32;
                sharp[166] = 0.0;
                sharp[167] = 0.0;
                if !sharp_camera_valid.load(std::sync::atomic::Ordering::Acquire) || *sharp_camera != Some(sharp) {
                    let bytes = unsafe {
                        std::slice::from_raw_parts(sharp.as_ptr().cast::<u8>(), std::mem::size_of_val(&sharp))
                    };
                    let write = crate::submission::CacheWrite::shared(sharp_camera_valid.clone());
                    uploads.write_at(encoder, uniform, SHARP_CAMERA.into(), bytes)?;
                    *sharp_camera = Some(sharp);
                    sharp_camera_valid.store(true, std::sync::atomic::Ordering::Release);
                    write.track_raw(&uploads.device, encoder);
                }
            }
            if draw_held && let Some(draw) = held_draw.as_mut() {
                draw.update_sharp(uploads, encoder, fade, [strip.min_x() as f32, strip.min_y() as f32])?;
            }
            Ok(())
        };
        let draw_strip_areas = |pass: &mut wgpu::RenderPass<'_>,
                                bind_group: Option<&wgpu::BindGroup>,
                                held_draw: Option<&crate::present_transition::TransitionDraw>,
                                transition_recipes: &crate::present_transition::TransitionRecipes,
                                strip: crate::pixel_rect::PixelRect,
                                areas: &[crate::pixel_rect::PixelRect]| {
            pass.set_viewport(0., 0., strip.width() as f32, strip.height() as f32, 0., 1.);
            let artwork_draw = artwork_source.map(|s| (s.pipeline, s.surround_pipeline, s.artwork)).zip(bind_group);
            if let Some((_, group)) = artwork_draw {
                pass.set_bind_group(0, group, &[SHARP_CAMERA]);
            }
            let (ox, oy) = (strip.min_x(), strip.min_y());
            for area in areas {
                if let Some(((pipeline, surround_pipeline, artwork), _)) = artwork_draw {
                    let shaded = area.intersect(artwork);
                    for (part, pipe) in std::iter::once((shaded, pipeline))
                        .chain(area.subtract(artwork).map(|part| (part, surround_pipeline)))
                        .filter(|(part, _)| !part.is_empty())
                    {
                        pass.set_pipeline(pipe);
                        pass.set_scissor_rect(part.min_x() - ox, part.min_y() - oy, part.width(), part.height());
                        pass.draw(0..3, 0..1);
                    }
                }
                if let Some(draw) = held_draw {
                    pass.set_scissor_rect(area.min_x() - ox, area.min_y() - oy, area.width(), area.height());
                    draw.draw(transition_recipes, pass, 3);
                    if let Some((_, group)) = artwork_draw {
                        pass.set_bind_group(0, group, &[SHARP_CAMERA]);
                    }
                }
            }
        };
        let pass_ts = timestamps
            .filter(|_| !*began)
            .map(|t| wgpu::RenderPassTimestampWrites { end_of_pass_write_index: None, ..t.clone() });
        match plan {
            SharpRailPlan::Reuse => {
                if let Some(cache) = &mut self.sharp_rail {
                    cache.tracker = tracker;
                }
                self.sharp_rail_frames[1] += 1;
            }
            SharpRailPlan::Partial { strip, hits } => {
                upload_sharp_camera(
                    &mut self.uploads,
                    &self.uniform,
                    &mut self.sharp_camera,
                    &self.sharp_camera_valid,
                    &mut self.held_draw,
                    encoder,
                    strip,
                )?;
                let cache = self.sharp_rail.as_mut().unwrap();
                let write = crate::submission::CacheWrite::shared(cache.valid.clone());
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("sharp rail strip partial"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &cache.render_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: pass_ts,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                if timestamps.is_some() && !*began {
                    *began = true;
                }
                draw_strip_areas(
                    &mut pass,
                    self.bind_group.as_ref(),
                    draw_held.then_some(self.held_draw.as_ref()).flatten(),
                    &self.recipes.transition,
                    strip,
                    &hits,
                );
                drop(pass);
                cache.tracker = tracker;
                cache.valid.store(true, std::sync::atomic::Ordering::Release);
                write.track_raw(&renderer.device, encoder);
                self.sharp_rail_frames[0] += 1;
            }
            SharpRailPlan::Full { strip, bucket } => {
                let raw_srgb = self.format.is_srgb() && self.color == SdrSurfaceColor::Srgb;
                let alt = self.format.remove_srgb_suffix();
                let view_formats: &[wgpu::TextureFormat] = if raw_srgb { &[alt] } else { &[] };
                let need_alloc = self.sharp_rail.as_ref().is_none_or(|cache| {
                    let sz = cache.texture.size();
                    sharp_rail_needs_realloc([sz.width, sz.height], bucket) || cache.texture.format() != self.format
                });
                if need_alloc {
                    let texture = renderer.device.create_texture(&wgpu::TextureDescriptor {
                        label: Some("sharp rail strip"),
                        size: wgpu::Extent3d { width: bucket[0], height: bucket[1], depth_or_array_layers: 1 },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: self.format,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats,
                    });
                    let render_view = texture.create_view(&Default::default());
                    let sample_view = if raw_srgb {
                        texture.create_view(&wgpu::TextureViewDescriptor { format: Some(alt), ..Default::default() })
                    } else {
                        texture.create_view(&Default::default())
                    };
                    self.sharp_rail = Some(SharpRailCache {
                        texture,
                        render_view,
                        sample_view,
                        tracker: tracker.clone(),
                        sig: sig.clone(),
                        valid: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
                    });
                }
                upload_sharp_camera(
                    &mut self.uploads,
                    &self.uniform,
                    &mut self.sharp_camera,
                    &self.sharp_camera_valid,
                    &mut self.held_draw,
                    encoder,
                    strip,
                )?;
                let cache = self.sharp_rail.as_mut().unwrap();
                let write = crate::submission::CacheWrite::shared(cache.valid.clone());
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("sharp rail strip"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &cache.render_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: pass_ts,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                if timestamps.is_some() && !*began {
                    *began = true;
                }
                draw_strip_areas(
                    &mut pass,
                    self.bind_group.as_ref(),
                    draw_held.then_some(self.held_draw.as_ref()).flatten(),
                    &self.recipes.transition,
                    strip,
                    &[strip],
                );
                drop(pass);
                cache.tracker = tracker;
                cache.sig = sig;
                cache.valid.store(true, std::sync::atomic::Ordering::Release);
                write.track_raw(&renderer.device, encoder);
                self.sharp_rail_frames[0] += 1;
            }
        }
        if let (Some(backdrop), Some(cache)) = (self.backdrop.as_mut(), self.sharp_rail.as_ref()) {
            backdrop.prepare_rails(
                renderer.device(),
                &mut self.uploads,
                encoder,
                &cache.texture,
                &cache.sample_view,
                cache.tracker.valid_strip_rect,
            )?;
        }
        Ok(())
    }

    fn draw_elevated(&self, pass: &mut wgpu::RenderPass, repaint: crate::pixel_rect::PixelRect) {
        for k in 0..self.elevated_backdrops.len().max(self.elevated_overlays.len()) {
            if let Some(slot) = self.elevated_backdrops.get(k) && !slot.blur.regions().is_empty() {
                slot.blur.draw_regions(pass, repaint, slot.blur.interiors_in(repaint));
            }
            if let Some(layer) = self.elevated_overlays.get(k) {
                pass.set_pipeline(&layer.pipeline);
                pass.set_bind_group(0, &layer.group, &[]);
                for area in layer.coverage.iter().map(|c| c.intersect(repaint)).filter(|a| !a.is_empty()) {
                    pass.set_scissor_rect(area.min_x(), area.min_y(), area.width(), area.height());
                    pass.draw(0..3, 0..1);
                }
            }
        }
    }

    pub fn encode_ui(&mut self, renderer:&WgpuRasterizer, encoder:&mut wgpu::CommandEncoder, target:&wgpu::TextureView, view:ViewState,
        canvas:bool, glass_fallbacks:&[(BackdropRegion,[f32;4])])->Result<(),GpuRasterError> {
        self.presented_variant = None;
        let held=if canvas {self.prepare_held(renderer,encoder,view)?} else {None};
        let draw_base_glass = self.still.is_some() || held.is_some();
        let (base, elevated) = (std::mem::take(&mut self.overlay_damage), std::mem::take(&mut self.elevated_damage));
        self.retired_elevated_damage.clear();
        if draw_base_glass || !self.elevated_backdrops.is_empty() {
            let content = self.still.is_none().then_some(&[][..]);
            self.encode_glass(renderer, encoder, view, None, held.is_some().then_some(1.0), GlassChanges { content, moved: false, base: &base, elevated: &elevated }, None, &mut Vec::new())?;
        } else {
            self.glass_source = GlassSource::None;
        }
        let extent = Self::buffer_extent(view, self.quarter_turns);
        if held.is_some() && self.still.is_none() {
            let mut began = false;
            self.encode_sharp_rails(
                renderer,
                encoder,
                None,
                extent,
                layer_render::CanvasFade { drawing: Some(1.), navigator: None },
                Some(&[]),
                &mut began,
                None,
            )?;
        }
        self.uploads.finish_raw(encoder);
        let mut pass=encoder.begin_render_pass(&wgpu::RenderPassDescriptor {label:Some("UI over the held canvas"),color_attachments:&[Some(wgpu::RenderPassColorAttachment {
            view:target,depth_slice:None,resolve_target:None,ops:wgpu::Operations {load:wgpu::LoadOp::Clear(wgpu::Color::BLACK),store:wgpu::StoreOp::Store}})],
            depth_stencil_attachment:None,timestamp_writes:None,occlusion_query_set:None,multiview_mask:None});
        let size = target.texture().size();
        let window = [extent[0].min(size.width), extent[1].min(size.height)];
        let bounds = crate::pixel_rect::PixelRect::full(window);
        pass.set_viewport(0., 0., extent[0] as f32, extent[1] as f32, 0., 1.);
        pass.set_scissor_rect(0, 0, window[0], window[1]);
        if let (Some(_),Some(draw))=(held,&self.held_draw) {
            draw.draw(&self.recipes.transition,&mut pass,0);
        }
        if let Some(backdrop)=&self.backdrop {
            if draw_base_glass {
                if backdrop.has_rails() {
                    backdrop.draw_rail_shadows(&mut pass, bounds);
                }
                backdrop.draw_ordered(&mut pass, bounds, backdrop.interiors_in(bounds));
            } else if !glass_fallbacks.is_empty() {
                backdrop.draw_fallbacks(renderer.device(),&mut pass,glass_fallbacks,self.quarter_turns,extent);
            }
        }
        if let (Some(Some(rect)),Some(draw))=(held,&self.held_draw) {
            let area = rect.intersect(bounds);
            if !area.is_empty() {
                pass.set_scissor_rect(area.min_x(),area.min_y(),area.width(),area.height());
                draw.draw(&self.recipes.transition,&mut pass,2);
                pass.set_scissor_rect(0,0,window[0],window[1]);
            }
        }
        if let Some(overlay)=&self.overlay {
            pass.set_pipeline(&overlay.pipeline);
            pass.set_bind_group(0,&overlay.group,&[]);
            pass.set_scissor_rect(0,0,window[0],window[1]);
            pass.draw(0..3,0..1);
        }
        self.draw_elevated(&mut pass, bounds);
        if self.corner_radius>0. {
            pass.set_scissor_rect(0, 0, window[0], window[1]);
            let (format,radius)=(self.format,self.corner_radius);
            self.corner_mask.get_or_insert_with(||CornerMask::new(renderer.device(),format)).draw(renderer.queue(),&mut pass,window,radius);
        }
        Ok(())
    }
    fn prepare_held(&mut self, renderer:&WgpuRasterizer, encoder:&mut wgpu::CommandEncoder, view:ViewState)->Result<Option<Option<crate::pixel_rect::PixelRect>>,GpuRasterError> {
        if self.held_fade_started_ns.is_some() || !self.recipes.transition.pipeline.ready() {
            return Ok(None);
        }
        let margin = self.backdrop_margin().unwrap_or(0) as f32;
        let Some(held) = self.eligible_held(renderer, [view.width_px, view.height_px], self.quarter_turns, self.min_held_generation) else {
            return Ok(None);
        };
        let navigator = held.navigator.as_ref().map(|(_, rect)| *rect);
        let new_draw = self.held_draw.is_none().then(|| crate::present_transition::TransitionDraw::new(&renderer.device, &self.recipes.transition, held));
        let draw = match new_draw {
            Some(new) => self.held_draw.insert(new),
            None => self.held_draw.as_mut().unwrap(),
        };
        let uploaded = draw.update(&mut self.uploads, encoder, layer_render::CanvasFade { drawing: Some(1.), navigator: navigator.map(|_| 1.) }, margin);
        self.uploads.finish_raw(encoder);
        uploaded?;
        self.held.as_ref().unwrap().retain_until_complete(&renderer.device, encoder);
        Ok(Some(navigator))
    }
    pub fn adopt_held(&mut self, held:Option<crate::HeldCanvas>) {
        self.held=held.filter(|held|held.device==*self.transition_device && held.format==self.format && held.encoding==self.color);
        self.held_draw=None;
        self.held_fade_started_ns=None;
        self.pending_commit=None;
        self.held_generation=self.held_generation.wrapping_add(1).max(1);
        self.history.invalidate();
    }

    fn overview_view(extent: [u32;2]) -> ViewState {
        ViewState {width_px:extent[0],height_px:extent[1],document_to_surface:[1.,0.,0.,1.,0.,0.]}
    }

    fn sample_transition(&self, renderer: &WgpuRasterizer, view: ViewState) -> (layer_render::CanvasFade, Option<u64>, bool, bool, bool) {
        let now_ns = renderer.now_ns();
        let size = Self::buffer_extent(view, self.quarter_turns);
        let Some(held) = self.held.as_ref() else {
            return (layer_render::CanvasFade::default(), None, false, false, false);
        };
        if !held.compatible(&renderer.device, size, self.format, self.color, self.quarter_turns, self.min_held_generation)
            || !held.covers(renderer.presentation.document, renderer.presentation.showing)
        {
            return (layer_render::CanvasFade::default(), None, true, true, true);
        }
        let showing = renderer.presentation.showing;
        let (drawing, next_started_ns, drop_canvas) = if held.canvas.is_none() {
            (None, None, false)
        } else if held.crossfade_distinct {
            if !showing {
                (Some(1.0), self.held_fade_started_ns, false)
            } else {
                let same_doc = held.document.is_some()
                    && renderer.presentation.document.is_some_and(|(_, current)| Some(current) == held.document);
                if self.reduced_motion || same_doc {
                    (None, None, true)
                } else {
                    let started = self.held_fade_started_ns.unwrap_or(now_ns);
                    match layer_render::canvas_fade_alpha(started, now_ns) {
                        Some(alpha) => (Some(alpha), Some(started), false),
                        None => (None, None, true),
                    }
                }
            }
        } else if showing {
            match renderer.canvas_transition.drawing {
                Some(alpha) => (Some(alpha), None, false),
                None => (None, None, true),
            }
        } else {
            (Some(1.0), None, false)
        };
        let (navigator, drop_navigator) = if held.navigator.is_none() {
            (None, false)
        } else if self.overviews.is_empty() {
            (None, true)
        } else if renderer.presentation.navigator {
            match renderer.canvas_transition.navigator {
                Some(alpha) => (Some(alpha), false),
                None => (None, true),
            }
        } else {
            (Some(1.0), false)
        };
        (layer_render::CanvasFade { drawing, navigator }, next_started_ns, false, drop_canvas, drop_navigator)
    }

    fn transition_alpha(&self, renderer: &WgpuRasterizer, view: ViewState) -> layer_render::CanvasFade {
        self.sample_transition(renderer, view).0
    }

    fn drawn_overviews(&self) -> &[[f32; 21]] {
        if self
            .overview_pipeline
            .as_ref()
            .is_some_and(crate::Deferred::ready)
        {
            &self.overviews
        } else {
            &[]
        }
    }

    pub fn needs_overview_present(&self, renderer: &WgpuRasterizer, extent: [u32;2]) -> bool {
        assert!(self.standalone_overview);
        let previous=&self.history;
        if previous.valid() && renderer.follows_contact() { return false; }
        let navigator=renderer.navigator.view().unwrap_or(&renderer.empty_view);
        !previous.valid()
            || self.presented_drawing!=Some(renderer.presentation)
            || self.held_alpha!=self.transition_alpha(renderer, Self::overview_view(extent))
            || self.presented_view!=Some((Self::overview_view(extent),[0.;4],self.quarter_turns,self.corner_radius))
            || previous.navigator_revision!=renderer.navigator.revision
            || previous.hdr!=self.hdr_options || previous.proof!=self.proof_options || previous.screen!=self.screen_options
            || self.overviews_changed || self.bind_group.is_none() || self.navigator_view.as_ref()!=Some(navigator)
    }

    /// Render a retained native Navigator surface from the current GPU image.
    /// Native placement and clipping can then move it without another GPU pass.
    pub fn present_overviews(
        &mut self,
        renderer: &WgpuRasterizer,
        target: &wgpu::TextureView,
        extent: [u32; 2],
    ) -> Result<(), GpuRasterError> {
        assert!(
            self.standalone_overview,
            "use ViewportPresenter::for_overview_surface"
        );
        let mut encoder = renderer.device.create_command_encoder(&Default::default());
        self.encode_content(
            renderer,
            &mut encoder,
            target,
            Self::overview_view(extent),
            [0.; 4],
            true,
        )?;
        if renderer.device.submit(&renderer.queue,[encoder.finish()]).is_none() {
            self.commit_present(false);
            return Err(GpuRasterError::WaitFailed("GPU device service retired".into()));
        }
        self.commit_present(true);
        if let Some(timer) = &mut self.timing {
            timer.submitted(renderer.queue());
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_content(
        &mut self,
        renderer: &WgpuRasterizer,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        view: ViewState,
        surround_linear: [f32; 4],
        overview_only: bool,
    ) -> Result<(), GpuRasterError> {
        self.encode_content_with_page(renderer, encoder, target, view, surround_linear, overview_only, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_content_with_page(
        &mut self,
        renderer: &WgpuRasterizer,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        view: ViewState,
        surround_linear: [f32; 4],
        overview_only: bool,
        override_page: Option<crate::scene::scale::PresentedPage<'_>>,
    ) -> Result<(), GpuRasterError> {
        let result=self.encode_content_frame(renderer,encoder,target,view,surround_linear,overview_only,override_page);
        self.uploads.finish_raw(encoder);
        if result.is_err() {self.history.invalidate();}
        let images = target.texture();
        self.charge_surface([images.width(), images.height()], images.format());
        result
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn charged_surface_bytes(&self) -> u64 { self.surface_memory.as_ref().map_or(0, |(_, bytes)| *bytes) }

    pub fn charge_surface(&mut self, [width, height]: [u32; 2], format: wgpu::TextureFormat) {
        let Some((memory, charged)) = &mut self.surface_memory else { return };
        let bytes = u64::from(width) * u64::from(height) * u64::from(format.block_copy_size(None).unwrap_or(8)) * SURFACE_IMAGES
            + self.retained_image.as_ref().map_or(0, |image| crate::texture_bytes(&image.texture));
        if bytes != *charged {
            memory.report(layer_core::MemoryReport { gpu_bytes: bytes, pinned_gpu_bytes: bytes, ..Default::default() });
            *charged = bytes;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_content_frame(
        &mut self,
        renderer: &WgpuRasterizer,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        view: ViewState,
        surround_linear: [f32; 4],
        overview_only: bool,
        override_page: Option<crate::scene::scale::PresentedPage<'_>>,
    ) -> Result<(), GpuRasterError> {
        if !self.pipelines_ready(renderer) { return Ok(()); }
        if let Some(commit) = self.pending_commit.take() {
            self.invalidate_unsubmitted_uploads(commit.capture_before);
        }
        let page = override_page.or_else(|| renderer.presentation_page(Some(view)));
        let main_presentation = self.presentation_for_main(renderer, page.as_ref());
        let (stand_in, lit, pipeline) = self.bound_viewport_for_page(renderer, page.as_ref());
        let pipeline = pipeline.clone();
        let surround_pipeline = (*self.surround_pipeline).clone();
        if self.presented_drawing.is_some_and(|old|old.showing && old.document!=renderer.presentation.document) {
            let held=self.capture_into(encoder);
            self.adopt_held(held);
        }
        let (fade, next_started_ns, drop_held, drop_canvas, drop_navigator) = self.sample_transition(renderer, view);
        let draw_held_canvas = fade.drawing.is_some_and(|a| a > 0.) && self.held.as_ref().is_some_and(|h| h.canvas.is_some());
        let draw_held_navigator = fade.navigator.is_some_and(|a| a > 0.) && self.held.as_ref().is_some_and(|h| h.navigator.is_some());
        if (draw_held_canvas || draw_held_navigator) && let Some(held) = &self.held {
            let margin = self.backdrop_margin().unwrap_or(0) as f32;
            let draw=self.held_draw.get_or_insert_with(||crate::present_transition::TransitionDraw::new(&renderer.device,&self.recipes.transition,held));
            draw.update(&mut self.uploads,encoder,fade,margin)?;
            held.retain_until_complete(&renderer.device,encoder);
        }
        if self.fill_before.as_ref().is_some_and(|(id,image)|renderer.fill_reveal.is_none_or(|reveal|reveal.transaction!=*id)
            || [image.texture().width(),image.texture().height()]!=Self::buffer_extent(view,self.quarter_turns)) {
            self.fill_before=None;self.bind_group=None;
        }
        let showing = renderer.presentation.showing;
        let [composite,coarse,next] = match &page {
            Some(page) => page.views(&renderer.empty_view),
            None => [&renderer.empty_view; 3],
        };
        let navigator = renderer.navigator.view().unwrap_or(&renderer.empty_view);
        let motion = renderer.display_motion();
        let motion_views = motion.map_or([&renderer.empty_view; 2], |(views, ..)| views);
        let geometry = page.as_ref().map_or(&self.disabled_local_buffer,|page|page.geometry());
        let levels = [composite, next, coarse].map(|view| if view.texture().format() == wgpu::TextureFormat::Rgba16Float { view } else { &self.empty_level });
        let device = &renderer.device;
        let selection = renderer.presented_selection();
        let paint_active = renderer.selection_painter.as_ref().and_then(|p| p.active.as_ref());
        let coverage = selection.map_or(&renderer.unclipped, |(_, _, buffer)| buffer);
        let saved = renderer.selection_previews.texture.as_ref().unwrap_or(&self.empty_saved_selection);
        let paint_map = paint_active.map_or(&self.empty_saved_selection, |a| &a.preview_map_view);
        let paint_pages = paint_active.map_or(&self.empty_saved_selection, |a| &a.preview_pages_view);
        let paint_id = paint_active.map(|a| a.id);
        let selection_changed = self.selection_buffer.as_ref() != Some(coverage)
            || self.paint_active_id != paint_id;
        let paint_views_changed = self.paint_map_view.as_ref() != Some(paint_map)
            || self.paint_pages_view.as_ref() != Some(paint_pages);
        let shade = renderer.paper_shade();
        let slope = shade.map_or(&self.shade.flat, |(view, _, _)| view);
        let motion_rebound = self.motion_views.as_ref().map(|views| views.each_ref()) != Some(motion_views);
        let bindings_changed = self.shade.view.as_ref() != Some(slope)
            || self.bind_group.is_none()
            || self.navigator_view.as_ref() != Some(navigator)
            || self.saved_selection_buffer.as_ref() != Some(saved)
            || self.document_extent != renderer.document_extent
            || self.composite_view.as_ref() != Some(composite)
            || self.coarse_view.as_ref() != Some(coarse)
            || self.next_view.as_ref() != Some(next)
            || self.display_geometry.as_ref() != Some(geometry);
        if bindings_changed || motion_rebound || selection_changed || paint_views_changed {
            self.bind_group = Some(crate::bindings::group(device, "viewport composite", &self.layout, [
                wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &self.uniform,
                    offset: 0,
                    size: wgpu::BufferSize::new(CAMERA_SIZE),
                }),
                wgpu::BindingResource::TextureView(composite),
                wgpu::BindingResource::Sampler(&renderer.sampler),
                coverage.as_entire_binding(),
                wgpu::BindingResource::TextureView(coarse),
                geometry.as_entire_binding(),
                wgpu::BindingResource::TextureView(next),
                self.proof_buffer.as_entire_binding(),
                self.proof_uniform.as_entire_binding(),
                self.hdr_uniform.as_entire_binding(),
                self.local_buffer.as_entire_binding(),
                wgpu::BindingResource::TextureView(saved),
                self.screen_uniform.as_entire_binding(),
                wgpu::BindingResource::TextureView(navigator),
                self.shade.uniform.as_entire_binding(),
                wgpu::BindingResource::TextureView(slope),
                wgpu::BindingResource::Sampler(&self.shade.sampler),
                wgpu::BindingResource::TextureView(motion_views[0]),
                wgpu::BindingResource::TextureView(motion_views[1]),
                wgpu::BindingResource::TextureView(levels[0]),
                wgpu::BindingResource::TextureView(levels[1]),
                wgpu::BindingResource::TextureView(self.fill_before.as_ref().map_or(&renderer.empty_view,|(_,view)|view)),
                wgpu::BindingResource::TextureView(levels[2]),
                wgpu::BindingResource::TextureView(paint_map),
                wgpu::BindingResource::TextureView(paint_pages),
            ]));
            self.shade.view = Some(slope.clone());
            self.navigator_view = Some(navigator.clone());
            self.motion_views = Some(motion_views.map(Clone::clone));
            self.document_extent = renderer.document_extent;
            self.selection_buffer = Some(coverage.clone());
            self.saved_selection_buffer = Some(saved.clone());
            self.paint_active_id = paint_id;
            self.paint_map_view = Some(paint_map.clone());
            self.paint_pages_view = Some(paint_pages.clone());
            self.composite_view = Some(composite.clone());
            self.coarse_view = Some(coarse.clone());
            self.next_view = Some(next.clone());
            self.display_geometry = Some(geometry.clone());
        }
        self.full_document_bound = !overview_only
            && showing
            && page
                .as_ref()
                .is_some_and(|page| page.covers_document(renderer.document_extent));
        let [a, b, c, d, tx, ty] = view.document_to_surface;
        let det = a * d - b * c;
        if !det.is_finite() || det.abs() < 1.0e-12 {
            return Ok(());
        }
        let shade_data = shade.map(|(_, data, _)| data);
        if shade_data != self.shade.drawn {
            self.history.invalidate();
            let bytes: Vec<u8> = shade_data.unwrap_or([0.; 24]).iter().flat_map(|v| v.to_ne_bytes()).collect();
            self.uploads.write(encoder, &self.shade.uniform, &bytes)?;
            self.shade.drawn = shade_data;
        }
        let inverse = selection
            .map_or(layer_core::Affine::IDENTITY, |(affine, _, _)| affine.inverse().expect("selection placement validated"))
            .0;
        let overlay = renderer.selection_overlay;
        let overlay_color = overlay.map_or([0.;4],|o| o.color);
        let crop = renderer.crop_overlay.filter(|c| showing && c.to_crop.inverse().is_some());
        let [ca, cb, cc, cd, cx, cy] = crop.map_or([0.; 6], |c| c.to_crop.0);
        let mut data = [0.; CAMERA_FLOATS];
        data[..40].copy_from_slice(&[
            d / det,
            -b / det,
            -c / det,
            a / det,
            (c * ty - d * tx) / det,
            (b * tx - a * ty) / det,
            self.document_extent[0] as f32,
            self.document_extent[1] as f32,
            view.width_px as f32,
            view.height_px as f32,
            f32::from(self.encode_srgb),
            0.,
            surround_linear[0],
            surround_linear[1],
            surround_linear[2],
            surround_linear[3],
            inverse[4],
            inverse[5],
            f32::from(selection.is_some() || paint_active.is_some()),
            selection.map_or(0., |(_, inverted, _)| f32::from(inverted)),
            inverse[0],
            inverse[1],
            inverse[2],
            inverse[3],
            self.quarter_turns as f32, overlay.filter(|o|o.active).map_or(0.,|o| if o.protected { 2. } else { 1. }), f32::from(renderer.selection_previews.texture.is_some()), 1.,
            overlay_color[0], overlay_color[1], overlay_color[2], overlay_color[3],
            ca, cb, cc, cd,
            cx, cy, crop.map_or(0., |c| c.dim.clamp(0., 1.)), f32::from(crop.is_some()),
        ]);
        data[60] = f32::from(renderer.blend_space == layer_core::BlendSpace::Perceptual);
        data[61] = renderer.navigator.scale();
        data[62..64].copy_from_slice(&renderer.clipping_preview.map(f32::from));
        data[128..152].copy_from_slice(&motion.map_or([0.; 24], |(_, values, ..)| values));
        data[152] = f32::from(composite.texture().format() == wgpu::TextureFormat::Rgba16Float);
        data[153] = page.as_ref().map_or(0.,|page|page.stand_in_scale());
        data[154] = f32::from(page.as_ref().is_some_and(|page|page.stand_in_perceptual()));
        data[155] = page.as_ref().map_or(0.,|page|page.next_scale());
        if let Some(reveal)=renderer.fill_reveal.filter(|reveal|reveal.radius>=0. && self.fill_before.as_ref().is_some_and(|(id,_)|*id==reveal.transaction)) {
            data[156..160].copy_from_slice(&[reveal.center[0],reveal.center[1],reveal.radius,1.]);
        }
        let stand_in_origin = page.as_ref().map_or([0.; 2], |page| page.stand_in_origin());
        data[160..162].copy_from_slice(&stand_in_origin);
        data[162] = f32::from(page.as_ref().is_some_and(|page| page.views(&renderer.empty_view)[1].texture().format() == wgpu::TextureFormat::Rgba16Float));
        data[163] = crate::display_mips::view_scale(view.document_to_surface).map_or(1., |zoom| crate::display_mips::pixel_edge(zoom as f32));
        let pipeline = self.frame_pipeline(renderer, lit, &data).unwrap_or(pipeline);
        // A fixed f32 array has no padding or uninitialized bytes.
        let bytes = unsafe {
            std::slice::from_raw_parts(data.as_ptr().cast::<u8>(), std::mem::size_of_val(&data))
        };
        let placement = 16..24;
        let camera_changed = self.camera_data.is_none_or(|old| {
            old[..placement.start] != data[..placement.start] || old[placement.end..40] != data[placement.end..40]
        });
        let surround = 12..16;
        let restyled = self.camera_data.is_some_and(|old| old[surround.clone()] != data[surround]);
        let selection_changed = selection_changed
            || self.camera_data.is_some_and(|old| old[placement.clone()] != data[placement]);
        let artwork_changed = self.camera_data.is_none_or(|old| old[40..] != data[40..]);
        if camera_changed || selection_changed || artwork_changed {
            self.uploads
                .write(encoder, &self.uniform, bytes)?;
            self.camera_data = Some(data);
        }
        let source_camera = self.backdrop_margin().filter(|_| !overview_only).map(|margin| {
            let mut source = data;
            source[11] = margin as f32;
            source[27] = 4.;
            source
        });
        if let Some(source) = source_camera.filter(|s| self.source_camera != Some(*s)) {
            let bytes = unsafe {
                std::slice::from_raw_parts(source.as_ptr().cast::<u8>(), std::mem::size_of_val(&source))
            };
            self.uploads
                .write_at(encoder, &self.uniform, SOURCE_CAMERA.into(), bytes)?;
            self.source_camera = Some(source);
        }
        self.picker.upload(&mut self.uploads, encoder)?;
        if !self.cursor_vertices.is_empty() {
            // repr(C) contains only initialized f32s, without padding.
            let bytes = unsafe {
                std::slice::from_raw_parts(
                    self.cursor_vertices.as_ptr().cast::<u8>(),
                    std::mem::size_of_val(self.cursor_vertices.as_slice()),
                )
            };
            self.uploads
                .write(encoder, &self.cursor_buffer, bytes)?;
        }
        if self.overviews_changed && !self.overviews.is_empty() {
            // Fixed initialized f32 arrays, with no struct padding.
            let bytes = unsafe {
                std::slice::from_raw_parts(
                    self.overviews.as_ptr().cast::<u8>(),
                    std::mem::size_of_val(self.overviews.as_slice()),
                )
            };
            self.uploads.write(
                encoder,
                self.overview_buffer.as_ref().unwrap(),
                bytes,
            )?;
        }
        self.overviews_changed = false;
        let extent = Self::buffer_extent(view, self.quarter_turns);
        let reveal_damage=crate::present_damage::fill_reveal(self.fill_reveal,renderer.fill_reveal,view,self.quarter_turns);
        let target_displayed = !overview_only && self.retention == TargetRetention::Kept && self.target_displayed;
        let (mut regions, full, content_damage, moved, base_chrome_damage, elevated_chrome_damage) = if !overview_only {
            let previous = &self.history;
            // A displayed selection replaced once since the last present
            // repaints where either one has coverage or an outline.
            let outline = (previous.outline_revision != renderer.display_selection_revision)
                .then_some(renderer.display_selection_damage)
                .filter(|_| previous.outline_revision.wrapping_add(1) == renderer.display_selection_revision);
            let artwork = renderer.composite_damage_since(previous.revision);
            let content = !previous.valid() || artwork.is_none()
                || self.held_alpha != fade
                || self.held_alpha != layer_render::CanvasFade::default() && self.held.is_none()
                || self.presented_drawing != Some(main_presentation)
                || previous.hdr != self.hdr_options
                || previous.proof != self.proof_options
                || previous.screen != self.screen_options
                || (previous.selection_revision != renderer.selection_paint_revision
                    && previous.selection_revision.wrapping_add(1) != renderer.selection_paint_revision);
            let full = content || (self.fill_reveal!=renderer.fill_reveal && reveal_damage.is_none()) || bindings_changed || camera_changed || (selection_changed && outline.is_none()) || self.presented_variant != Some((stand_in, lit));
            let cursor = if full {
                [crate::pixel_rect::PixelRect::EMPTY; 2]
            } else {
                crate::present_damage::cursor_damage(&previous.cursor, &self.cursor_vertices, view, self.quarter_turns)
            };
            let repaint = if full {
                crate::pixel_rect::PixelRect::full(extent)
            } else {
                crate::present_damage::damage(artwork.unwrap_or(crate::pixel_rect::PixelRect::EMPTY), view, self.quarter_turns)
            };
            if crate::performance_trace::enabled() {
                crate::performance_trace::counter(c"Capy viewport full redraw", u64::from(full));
                crate::performance_trace::counter(c"Capy viewport bindings changed", u64::from(bindings_changed));
                crate::performance_trace::counter(c"Capy viewport artwork pixels", repaint.area());
                crate::performance_trace::counter(c"Capy viewport cursor pixels", cursor[0].area() + cursor[1].area());
            }
            let mut regions = Vec::with_capacity(5 + 2 * self.overviews.len());
            for bounds in previous.picker.into_iter().chain(self.picker.bounds()) {
                crate::present_damage::add_region(&mut regions, crate::present_damage::surface_bounds(bounds, view, self.quarter_turns));
            }
            if !full {for area in reveal_damage.into_iter().flatten(){crate::present_damage::add_region(&mut regions,area);}}
            crate::present_damage::add_region(&mut regions, repaint);
            let motion_now = motion.map(|(_, values, moved, revision)| (values, moved, revision));
            let turns = self.quarter_turns;
            let motion_damage = |shown: &mut Option<_>| {
                let before = std::mem::replace(shown, motion_now);
                (!full && (before != motion_now || motion_rebound)).then_some([before, motion_now]).into_iter().flatten().flatten()
                    .map(move |(_, moved, _)| crate::present_damage::damage(moved.in_frame(renderer.document_extent), view, turns))
            };
            for area in motion_damage(&mut self.presented_motion) {
                crate::present_damage::add_region(&mut regions, area);
            }
            let glass_held = !full && self.backdrop.iter().chain(self.elevated_backdrops.iter().map(|slot| &slot.blur)).any(|blur| blur.holds());
            let glass_motion_damage = (!glass_held).then(|| motion_damage(&mut self.glass_motion)).into_iter().flatten();
            if !full && previous.selection_revision != renderer.selection_paint_revision {
                crate::present_damage::add_region(&mut regions,
                    crate::present_damage::damage(renderer.selection_paint_damage, view, self.quarter_turns));
            }
            let outline = outline.filter(|_| !full).map(|area| crate::present_damage::damage(area, view, self.quarter_turns));
            crate::performance_trace::counter(c"Capy viewport outline pixels", outline.map_or(0, |r| r.area()));
            if let Some(area) = outline {
                crate::present_damage::add_region(&mut regions, area);
            }
            for area in cursor {
                crate::present_damage::add_region(&mut regions, area);
            }
            let content_damage = (!full).then(|| {
                let selection = (previous.selection_revision != renderer.selection_paint_revision)
                    .then(|| crate::present_damage::damage(renderer.selection_paint_damage, view, self.quarter_turns));
                [repaint].into_iter().chain(reveal_damage.into_iter().flatten()).chain(glass_motion_damage).chain(selection).chain(outline).filter(|r| !r.is_empty()).collect::<Vec<_>>()
            });
            // A distant Navigator must not turn a short stroke into a nearly
            // full-screen render area. Only merge intersecting damage regions.
            if previous.overviews != self.drawn_overviews() {
                for o in previous.overviews.iter().chain(self.drawn_overviews()) {
                    let pad = o[16] * 3. + 2.;
                    crate::present_damage::add_region(
                        &mut regions,
                        crate::present_damage::surface_bounds(
                            [o[0] - pad, o[1] - pad, o[2] + 2. * pad, o[3] + 2. * pad],
                            view,
                            self.quarter_turns,
                        ),
                    );
                }
            } else if previous.navigator_revision != renderer.navigator.revision {
                for o in &self.overviews {
                    crate::present_damage::add_region(&mut regions,
                        crate::present_damage::surface_bounds([o[0], o[1], o[2], o[3]], view, self.quarter_turns)
                            .intersect(crate::present_damage::surface_bounds([o[17], o[18], o[19], o[20]], view, self.quarter_turns)));
                }
            }
            let overview_ready = !self.drawn_overviews().is_empty();
            let previous = &mut self.history;
            previous.drawn(&renderer.device, encoder);
            previous.revision = renderer.composite_revision;
            previous.artwork_revision = renderer.artwork_revision;
            previous.navigator_revision = renderer.navigator.revision;
            previous.selection_revision = renderer.selection_paint_revision;
            previous.outline_revision = renderer.display_selection_revision;
            previous.hdr = self.hdr_options;
            previous.proof = self.proof_options;
            previous.screen = self.screen_options;
            previous.cursor.clear();
            previous.cursor.extend_from_slice(&self.cursor_vertices);
            previous.picker = self.picker.bounds();
            previous.overviews.clear();
            if overview_ready {
                previous.overviews.extend_from_slice(&self.overviews);
            }
            let base_chrome_damage = std::mem::take(&mut self.overlay_damage);
            let elevated_chrome_damage = std::mem::take(&mut self.elevated_damage);
            let retired_elevated = std::mem::take(&mut self.retired_elevated_damage);
            if !full {
                for area in base_chrome_damage.iter().chain(elevated_chrome_damage.iter().flatten()).chain(&retired_elevated) {
                    crate::present_damage::add_region(&mut regions, *area);
                }
            }
            (regions, full, content_damage, camera_changed && !restyled && !bindings_changed && !content, base_chrome_damage, elevated_chrome_damage)
        } else {
            (vec![crate::pixel_rect::PixelRect::full(extent)], true, None, false, Vec::new(), Vec::new())
        };
        let image = (target_displayed || !full && self.retention == TargetRetention::Copied).then(|| self.retained_image(&renderer.device, target.texture().size()));
        let retained_regions = overview_only || match self.retention {
            TargetRetention::Kept => true,
            TargetRetention::Copied => image.as_ref().is_some_and(|(_, current)| *current),
            TargetRetention::Discarded => false,
        };
        let timing = if regions.is_empty() && retained_regions {
            None
        } else {
            self.timing.as_mut().and_then(|timer| {
                timer.poll(renderer.device(), renderer.queue());
                timer.begin_render_pass(timer.stats().requested)
            }).map(|t| (t.query_set.clone(), t.beginning_of_pass_write_index, t.end_of_pass_write_index))
        };
        let timestamp_writes = timing.as_ref().map(|(query_set, beginning_of_pass_write_index, end_of_pass_write_index)| wgpu::RenderPassTimestampWrites {
            query_set, beginning_of_pass_write_index: *beginning_of_pass_write_index, end_of_pass_write_index: *end_of_pass_write_index,
        });
        let mut began = false;
        let pipeline = &pipeline;
        let capture_before=renderer.fill_reveal.filter(|reveal|!overview_only && reveal.radius<0. && self.fill_before.as_ref().is_none_or(|(id,_)|*id!=reveal.transaction));
        if let Some(reveal)=capture_before {
            let texture=renderer.device.create_texture(&wgpu::TextureDescriptor {label:Some("fill reveal before"),
                size:wgpu::Extent3d {width:extent[0],height:extent[1],depth_or_array_layers:1},mip_level_count:1,sample_count:1,
                dimension:wgpu::TextureDimension::D2,format:self.format,usage:wgpu::TextureUsages::RENDER_ATTACHMENT|wgpu::TextureUsages::TEXTURE_BINDING,view_formats:&[]});
            let target=texture.create_view(&Default::default());
            let mut pass=encoder.begin_render_pass(&wgpu::RenderPassDescriptor {label:Some("fill reveal before"),
                color_attachments:&[Some(wgpu::RenderPassColorAttachment {view:&target,depth_slice:None,resolve_target:None,
                    ops:wgpu::Operations {load:wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),store:wgpu::StoreOp::Store}})],
                depth_stencil_attachment:None,timestamp_writes:None,occlusion_query_set:None,multiview_mask:None});
            pass.set_pipeline(pipeline);pass.set_bind_group(0,self.bind_group.as_ref().unwrap(),&[0]);pass.draw(0..3,0..1);drop(pass);
            self.fill_before=Some((reveal.transaction,target));
        }
        let artwork = crate::present_damage::damage(crate::pixel_rect::PixelRect::full(self.document_extent), view, self.quarter_turns);
        if !overview_only {
            let mut glass_repaint = Vec::new();
            let changes = GlassChanges { content: content_damage.as_deref(), moved, base: &base_chrome_damage, elevated: &elevated_chrome_damage };
            began = self.encode_glass(renderer, encoder, view, Some(pipeline), draw_held_canvas.then_some(fade.drawing).flatten(), changes, timestamp_writes.as_ref(), &mut glass_repaint)?;
            self.encode_sharp_rails(
                renderer,
                encoder,
                Some(&SharpRailArtworkSource {
                    pipeline,
                    surround_pipeline: &surround_pipeline,
                    artwork,
                    presentation: main_presentation,
                    camera: data,
                    stand_in,
                    lit,
                    bindings_changed,
                }),
                extent,
                fade,
                content_damage.as_deref(),
                &mut began,
                timestamp_writes.as_ref(),
            )?;
            if !full {
                for area in glass_repaint {
                    crate::present_damage::add_region(&mut regions, area);
                }
            }
        }
        let (regions, full) = if retained_regions {
            (regions, full)
        } else {
            (vec![crate::pixel_rect::PixelRect::full(extent)], true)
        };
        let image_view = image.as_ref().map(|(texture, _)| texture.create_view(&Default::default()));
        let destination = image_view.as_ref().unwrap_or(target);
        let size = target.texture().size();
        let bounds = crate::pixel_rect::PixelRect::full([size.width, size.height]);
        let regions: Vec<_> = regions.into_iter().map(|r| r.intersect(bounds)).filter(|r| !r.is_empty()).collect();
        self.presented_area = regions.iter().map(|r| r.area()).sum();
        self.shaded_area = 0;
        crate::performance_trace::counter(c"Capy viewport regions", regions.len() as u64);
        let window = [extent[0].min(size.width), extent[1].min(size.height)];
        let (format, radius) = (self.format, self.corner_radius);
        for (index, repaint) in regions.iter().enumerate() {
            // Each pass needs its own view: wgpu can defer encoding until
            // finish(), so mutating one view would reuse the last area.
            let region_view = (!full).then(|| destination.texture().create_view(&Default::default()));
            let pass_target = region_view.as_ref().unwrap_or(destination);
            // Scissoring alone does not limit attachment loads/stores on a
            // tile renderer. Narrow the native render area as well.
            #[cfg(any(target_os = "android", target_os = "linux"))]
            if !full
                && let Some(target) = unsafe { pass_target.as_hal::<wgpu::hal::api::Vulkan>() } {
                    unsafe {
                        target.set_retained_render_area([
                            repaint.min_x(),
                            repaint.min_y(),
                            repaint.width(),
                            repaint.height(),
                        ]);
                    }
                }
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("viewport"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: pass_target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: if image.is_some() {
                            wgpu::LoadOp::Load
                        } else {
                            wgpu::LoadOp::Clear(if overview_only { wgpu::Color::TRANSPARENT } else { self.color.clear_color(self.format,surround_linear)? })
                        },
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: timestamp_writes.as_ref()
                    .filter(|_| (index == 0 && !began) || index + 1 == regions.len()).map(|t| {
                    wgpu::RenderPassTimestampWrites {
                        query_set: t.query_set,
                        beginning_of_pass_write_index: if index == 0 && !began {
                            t.beginning_of_pass_write_index
                        } else {
                            None
                        },
                        end_of_pass_write_index: if index + 1 == regions.len() {
                            t.end_of_pass_write_index
                        } else {
                            None
                        },
                    }
                }),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_viewport(0., 0., extent[0] as f32, extent[1] as f32, 0., 1.);
            pass.set_scissor_rect(
                repaint.min_x(),
                repaint.min_y(),
                repaint.width(),
                repaint.height(),
            );
            pass.set_bind_group(0, self.bind_group.as_ref().unwrap(), &[0]);
            let mut fused_interiors = Vec::new();
            if !overview_only {
                let mut visible = vec![*repaint];
                for hole in self.backdrop.iter().flat_map(|b| b.solid()) {
                    visible = visible.into_iter().flat_map(|r| r.subtract(*hole)).filter(|r| !r.is_empty()).collect();
                }
                for area in visible {
                    let shaded = area.intersect(artwork);
                    self.shaded_area += shaded.area();
                    for (part, pipeline) in std::iter::once((shaded, pipeline)).chain(area.subtract(artwork).map(|part| (part, &self.surround_pipeline))).filter(|(part, _)| !part.is_empty()) {
                        pass.set_pipeline(pipeline);
                        pass.set_scissor_rect(part.min_x(), part.min_y(), part.width(), part.height());
                        pass.draw(0..3, 0..1);
                    }
                }
                pass.set_scissor_rect(repaint.min_x(), repaint.min_y(), repaint.width(), repaint.height());
                if draw_held_canvas && let Some(draw)=&self.held_draw {
                    draw.draw(&self.recipes.transition,&mut pass,0);
                    pass.set_bind_group(0,self.bind_group.as_ref().unwrap(),&[0]);
                }
                if shade.is_some_and(|(_, _, flash)| flash) {
                    renderer.paper_overlay_drawn.set(true);
                }
                if let Some(backdrop) = &self.backdrop && backdrop.has_rails() {
                    backdrop.draw_rail_shadows(&mut pass, *repaint);
                    pass.set_bind_group(0, self.bind_group.as_ref().unwrap(), &[0]);
                }
                self.picker.draw(&mut pass);
                if !self.cursor_vertices.is_empty() {
                    pass.set_pipeline(&self.cursor_pipeline);
                    pass.set_bind_group(1, &self.cursor_icons, &[]);
                    pass.set_vertex_buffer(0, self.cursor_buffer.slice(..));
                    pass.draw(0..6, 0..self.cursor_vertices.len() as u32);
                }
                if let Some(backdrop) = &self.backdrop {
                    let coverage = self.overlay.as_ref()
                        .filter(|_| backdrop.chrome_ready())
                        .map_or(&[][..], |overlay| overlay.coverage.as_slice());
                    let cutouts: Vec<_> = self.overviews.iter().map(|o| {
                        let pad = o[16] * 3. + 2.;
                        crate::present_damage::surface_bounds([o[0] - pad, o[1] - pad, o[2] + 2. * pad, o[3] + 2. * pad], view, self.quarter_turns)
                    }).collect();
                    let [ordinary, fused] = backdrop.partition_interiors(*repaint, coverage, &cutouts);
                    fused_interiors = fused;
                    backdrop.draw_ordered(&mut pass, *repaint, ordinary);
                    pass.set_bind_group(0, self.bind_group.as_ref().unwrap(), &[0]);
                }
            }
            if renderer.presentation.navigator && !self.overviews.is_empty() && self.overview_pipeline.as_ref().is_some_and(crate::Deferred::ready) {
                pass.set_pipeline(self.overview_pipeline.as_ref().unwrap());
                pass.set_vertex_buffer(0, self.overview_buffer.as_ref().unwrap().slice(..));
                pass.draw(0..6, 0..self.overviews.len() as u32);
            }
            if draw_held_navigator && let (Some(draw),Some((_,rect)))=(&self.held_draw,self.held.as_ref().and_then(|held|held.navigator.as_ref())) {
                for placement in &self.overviews {
                    let clip=crate::present_damage::surface_bounds([placement[17],placement[18],placement[19],placement[20]],view,self.quarter_turns);
                    let area=rect.intersect(clip).intersect(*repaint);
                    if !area.is_empty() {
                        pass.set_scissor_rect(area.min_x(),area.min_y(),area.width(),area.height());
                        draw.draw(&self.recipes.transition,&mut pass,2);
                    }
                }
            }
            if let Some(overlay) = self.overlay.as_ref().filter(|_| !overview_only) {
                let mut overlay_areas: Vec<_> = overlay.coverage.iter().map(|covered| covered.intersect(*repaint)).filter(|area| !area.is_empty()).collect();
                for (hole, _) in &fused_interiors {
                    overlay_areas = overlay_areas.into_iter().flat_map(|area| area.subtract(*hole)).filter(|area| !area.is_empty()).collect();
                }
                if !overlay_areas.is_empty() {
                    pass.set_pipeline(&overlay.pipeline);
                    pass.set_bind_group(0, &overlay.group, &[]);
                    for area in overlay_areas {
                        pass.set_scissor_rect(area.min_x(), area.min_y(), area.width(), area.height());
                        pass.draw(0..3, 0..1);
                    }
                }
                if !fused_interiors.is_empty() && let Some(backdrop) = &self.backdrop {
                    backdrop.draw_chrome_interiors(&mut pass, std::mem::take(&mut fused_interiors));
                }
            }
            if !overview_only {
                self.draw_elevated(&mut pass, *repaint);
            }
            if radius > 0. && let mask = self.corner_mask.get_or_insert_with(|| CornerMask::new(renderer.device(), format)) && mask.touches(window, radius, *repaint) {
                pass.set_scissor_rect(repaint.min_x(), repaint.min_y(), repaint.width(), repaint.height());
                mask.draw(renderer.queue(), &mut pass, window, self.corner_radius);
            }
        }
        if let Some((texture, _)) = &image {
            let copied = if target_displayed { regions.as_slice() } else { &[bounds] };
            for area in copied {
                let at = |texture| wgpu::TexelCopyTextureInfo {
                    origin: wgpu::Origin3d { x: area.min_x(), y: area.min_y(), z: 0 },
                    ..wgpu::Texture::as_image_copy(texture)
                };
                encoder.copy_texture_to_texture(at(texture), at(target.texture()),
                    wgpu::Extent3d { width: area.width(), height: area.height(), depth_or_array_layers: 1 });
            }
        }
        self.pending_commit = Some(PendingPresentCommit {
            view: (view, surround_linear, self.quarter_turns, self.corner_radius),
            last_artwork_pipeline: showing.then(|| (**pipeline).clone()),
            bind_group: self.bind_group.clone(),
            camera_data: data,
            document_extent: self.document_extent,
            shade_data,
            overviews: self.drawn_overviews().to_vec(),
            held_navigator_visible: draw_held_navigator && !self.overviews.is_empty(),
            fade,
            overview_buffer: self.overview_buffer.clone(),
            drawing: if overview_only { renderer.presentation } else { main_presentation },
            scene_preview: renderer.artwork_frame.as_ref().is_some_and(|frame| frame.scene_preview),
            selection_overlay: renderer.selection_overlay,
            variant: (stand_in, lit),
            fill_reveal: renderer.fill_reveal,
            overview_only,
            started_ns: next_started_ns,
            drop_held,
            drop_canvas,
            drop_navigator,
            capture_before: capture_before.is_some(),
            retained_current: image.is_some() && !target_displayed,
        });
        if overview_only {
            self.history.overviews = self.drawn_overviews().to_vec();
            self.history.drawn(&renderer.device,encoder);
            self.history.navigator_revision=renderer.navigator.revision;
            self.history.hdr=self.hdr_options;
            self.history.proof=self.proof_options;
            self.history.screen=self.screen_options;
        }
        Ok(())
    }
}

fn immutable_uniform(device: &wgpu::Device, label: &'static str, bytes: &[u8]) -> wgpu::Buffer {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: bytes.len() as u64,
        usage: wgpu::BufferUsages::UNIFORM,
        mapped_at_creation: true,
    });
    buffer.slice(..).get_mapped_range_mut().expect("mapped immutable uniform").copy_from_slice(bytes);
    buffer.unmap();
    buffer
}

fn lit_paper(renderer: &WgpuRasterizer) -> bool {
    renderer.paper_lighting.is_some() || renderer.paper_overlay.is_some()
}

fn plain_frame(camera: &[f32; CAMERA_FLOATS], proof: [u32; 4], screen: &[f32; 16]) -> bool {
    let [selection, saved_selection, crop] = [camera[18], camera[26], camera[39]];
    let [shadows, highlights, split, fill_reveal] = [camera[62], camera[63], camera[139], camera[159]];
    let proofing = proof[0] >= 2 && (proof[2] != 0 || proof[3] != 0);
    let screen_marks = screen[14];
    selection <= 0.5 && saved_selection <= 0.5 && crop <= 0.5 && screen_marks < 0.5
        && [shadows, highlights, split, fill_reveal] == [0.; 4] && !proofing
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn surface_pipeline(
    device: &crate::PipelineDevice,
    label: &'static str,
    layout: &wgpu::PipelineLayout,
    shader: impl Into<crate::Deferred<wgpu::ShaderModule>>,
    entries: [&'static str; 2],
    instance: Option<wgpu::VertexBufferLayout<'_>>,
    format: wgpu::TextureFormat,
    blend: Option<wgpu::BlendState>,
) -> crate::Deferred<wgpu::RenderPipeline> {
    let (device, layout, shader) = (device.for_recipe(), layout.clone(), shader.into());
    let instance = instance.map(|v| (v.array_stride, v.step_mode, v.attributes.to_vec()));
    crate::Deferred::pipeline(move |mode| {
        let instance = instance.as_ref().map(|(array_stride, step_mode, attributes)| wgpu::VertexBufferLayout {
            array_stride: *array_stride, step_mode: *step_mode, attributes,
        });
        mode.render(&device, &wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        vertex: wgpu::VertexState { module: &shader, entry_point: Some(entries[0]), compilation_options: Default::default(), buffers: &[instance] },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some(entries[1]),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    }) })
}

#[cfg(test)]
#[path = "present_fill_tests.rs"]
mod fill_tests;

#[cfg(test)]
mod readiness_tests;

#[cfg(test)]
mod variant_tests;

#[cfg(test)]
pub(crate) mod plain_tests;

#[cfg(test)]
mod tests {
    use super::*;
    impl ViewportPresenter {
        pub(crate) fn presented_camera(&self)->Option<ViewState> {self.presented_view.map(|(view,..)|view)}
        pub(crate) fn retained_texture(&self)->Option<&wgpu::Texture> {self.retained_image.as_ref().map(|image|&image.texture)}
    }
    #[test]
    fn waiting_drawing_shows_surround_until_full_composition_and_keeps_transparency_after_edits() {
        use crate::layer_tests::placement::{paint_document, set_source, occurrence_id};
        use layer_core::authored::RecordChange;
        let extent = [96; 2];
        let mut document = paint_document(extent, "Transparent photo");
        set_source(&mut document, layer_core::color::source::rgba8_source(extent, |x, _|
            if x < 32 { [0, 255, 0, 255] } else { [0; 4] }));
        let mut renderer = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
        let mut presenter = ViewportPresenter::for_renderer(&renderer, wgpu::TextureFormat::Rgba8UnormSrgb);
        presenter.set_target_retention(TargetRetention::Kept);
        let (texture, surface) = crate::create_target(renderer.device(), extent, wgpu::TextureFormat::Rgba8UnormSrgb, "waiting drawing");
        let surround = [0.04, 0.12, 0.22, 1.];
        let view = crate::test_support::view(extent);
        let pixels = |renderer: &WgpuRasterizer, presenter: &mut ViewportPresenter| {
            pollster::block_on(presenter.prepare(renderer)).unwrap();
            presenter.present(renderer, &surface, view, surround).unwrap();
            assert!(!presenter.needs_present(renderer, view, surround));
            crate::layer_tests::page_bytes(renderer, &texture)
        };
        assert!(presenter.needs_present(&renderer,view,surround));
        let waiting = pixels(&renderer, &mut presenter);
        assert!(waiting.as_chunks::<4>().0.iter().all(|pixel| *pixel == waiting[..4]));
        assert_eq!(waiting[3], 255);
        renderer.prepare_startup(&document, &layer_core::default_brush(layer_core::DefaultBrushPreset::GPen), false).unwrap();
        assert_eq!(pixels(&renderer, &mut presenter), waiting);
        let all = layer_core::SceneScope::All;
        crate::test_support::submit_settled(&mut renderer,
            layer_render::FramePacket {scene:document.scene().with_scope(&all),..crate::test_support::packet(document.scene(),extent)});
        assert!(presenter.needs_present(&renderer,view,surround));
        let shown = pixels(&renderer, &mut presenter);
        assert_eq!(&shown[(48 * 96 + 16) * 4..][..4], &[0, 255, 0, 255]);
        renderer.analysis_changed();
        let other_surround = [1., 0., 0., 1.];
        assert!(!presenter.needs_present(&renderer, view, surround));
        assert!(presenter.needs_present(&renderer, view, other_surround));
        pollster::block_on(presenter.prepare(&renderer)).unwrap();
        presenter.present(&renderer, &surface, view, other_surround).unwrap();
        assert_eq!(crate::layer_tests::page_bytes(&renderer, &texture), shown);
        let checker = |bytes: &[u8]| (48..80).flat_map(|y| (48..80).map(move |x| <[u8; 4]>::try_from(&bytes[(y * 96 + x) * 4..][..4]).unwrap())).collect::<Vec<_>>();
        let transparent = checker(&shown);
        assert!(transparent.iter().any(|pixel| *pixel != transparent[0]));
        let handle = occurrence_id(&document);
        let mut hidden = document.scene().occurrence(handle).unwrap().clone();
        hidden.visible = false;
        document.apply(layer_core::Edit::Occurrence(RecordChange::replace(&document.artwork.occurrences, handle, Some(hidden)).unwrap())).unwrap();
        crate::test_support::submit_settled(&mut renderer,crate::test_support::packet(document.scene(),extent));
        assert!(presenter.needs_present(&renderer,view,surround));
        let hidden = pixels(&renderer, &mut presenter);
        assert_eq!(checker(&hidden), transparent);
        let replacement = layer_core::Document::from_artwork(document.artwork.clone()).unwrap();
        renderer.prepare_startup(&replacement, &layer_core::default_brush(layer_core::DefaultBrushPreset::GPen), false).unwrap();
        assert_eq!(pixels(&renderer, &mut presenter), hidden);
        let backdrop = layer_core::SceneScope::Members(replacement.scene().constant_backdrop().into());
        crate::test_support::submit_settled(&mut renderer,
            layer_render::FramePacket {scene:replacement.scene().with_scope(&backdrop),..crate::test_support::packet(replacement.scene(),extent)});
        assert_eq!(pixels(&renderer, &mut presenter), hidden);
    }
    #[test]
    fn an_explicit_capture_waits_for_held_pipelines_without_blocking_and_maps_on_its_own() {
        let extent=[64;2];
        let document=layer_core::Document::new(layer_core::PortableId::random(),extent[0],extent[1],
            layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
        let mut renderer=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let (signal,woken)=std::sync::mpsc::channel();
        renderer.set_preparation_wake(std::sync::Arc::new(move || { let _=signal.send(()); }));
        crate::test_support::submit_settled(&mut renderer,crate::test_support::packet(document.scene(),extent));
        renderer.shader_idle(false,false);
        let mut capture=ViewportPresenter::for_surface(&renderer,wgpu::TextureFormat::Rgba8UnormSrgb,SdrSurfaceColor::Srgb).unwrap();
        let held=renderer.compilation.batch();
        assert!(!capture.readback_ready(&renderer),"a capture whose pipelines are compiling is not ready, and asking returns at once");
        drop(held);
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(30);
        while !capture.readback_ready(&renderer) {
            assert!(woken.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())).is_ok(),"the compile never woke the waiting capture");
        }
        let mapped=capture.submit_readback_rgba8(&renderer,crate::test_support::view(extent),[0.;4]).unwrap();
        drop(capture);
        let image=pollster::block_on(mapped).unwrap();
        assert_eq!((image.width,image.height),(extent[0],extent[1]),"the map owns what it reads once the presenter is gone");
    }

    #[test]
    fn first_explicit_readback_prepares_the_surface_format_and_visible_overview() {
        let extent=[64;2];
        let document=layer_core::Document::new(layer_core::PortableId::random(),extent[0],extent[1],
            layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
        let mut renderer=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let overview=crate::OverviewPlacement {bounds:[2.,2.,20.,20.],clip:None,work_area:[[0.;2];4],
            outline_linear:[0.;3],scale:1.,opacity:1.};
        let mut live=ViewportPresenter::for_surface(&renderer,wgpu::TextureFormat::Rgba8Unorm,SdrSurfaceColor::Srgb).unwrap();
        live.set_overviews(&renderer,std::slice::from_ref(&overview));
        crate::test_support::submit_settled(&mut renderer,crate::test_support::packet(document.scene(),extent));
        pollster::block_on(live.prepare(&renderer)).unwrap();
        assert!(live.pipelines_ready(&renderer));
        renderer.shader_idle(false,false);
        let mut capture=ViewportPresenter::for_surface(&renderer,wgpu::TextureFormat::Rgba8UnormSrgb,SdrSurfaceColor::Srgb).unwrap();
        capture.inherit_proof(&renderer,&live);
        capture.set_overviews(&renderer,std::slice::from_ref(&overview));
        assert!(!capture.pipeline.ready());
        assert!(!capture.overview_pipeline.as_ref().unwrap().ready());
        let image=pollster::block_on(capture.readback_rgba8(&renderer,crate::test_support::view(extent),[0.;4])).unwrap();
        let paper=image.bytes.as_chunks::<4>().0.iter().filter(|pixel|pixel.iter().all(|channel|*channel>240)).count();
        assert!(paper>3000,"the first ready capture contains the paper, not an unencoded target: {paper}");
        assert!(capture.pipelines_ready(&renderer));
        assert!(!renderer.compilation.is_idle(),"capture preparation does not release input admission");
    }

    #[test]
    fn an_encode_that_is_never_submitted_leaves_its_damage_owed_to_the_retained_target() {
        use crate::layer_tests::placement::{paint_document,set_source,occurrence_id};
        let extent=[64;2];
        let mut document=paint_document(extent,"Abandoned presentation");
        set_source(&mut document,layer_core::color::source::rgba8_source(extent,|_,_|[255,0,0,255]));
        let mut renderer=WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
        crate::test_support::submit_settled(&mut renderer,crate::test_support::packet(document.scene(),extent));
        let (view,surround,format)=(crate::test_support::view(extent),[0.;4],wgpu::TextureFormat::Rgba8Unorm);
        let (shown,surface)=crate::create_target(renderer.device(),extent,format,"retained destination");
        let mut presenter=ViewportPresenter::for_renderer(&renderer,format);
        presenter.set_target_retention(TargetRetention::Kept);
        pollster::block_on(presenter.prepare(&renderer)).unwrap();
        presenter.present(&renderer,&surface,view,surround).unwrap();
        let before=crate::layer_tests::page_bytes(&renderer,&shown);
        let handle=occurrence_id(&document);
        let mut hidden=document.scene().occurrence(handle).unwrap().clone();
        hidden.visible=false;
        document.apply(layer_core::Edit::Occurrence(layer_core::authored::RecordChange::replace(&document.artwork.occurrences,handle,Some(hidden)).unwrap())).unwrap();
        crate::test_support::submit_settled(&mut renderer,crate::test_support::packet(document.scene(),extent));
        let mut abandoned=renderer.device.create_command_encoder(&Default::default());
        presenter.encode(&renderer,&mut abandoned,&surface,view,surround).unwrap();
        drop(abandoned);
        assert!(presenter.needs_present(&renderer,view,surround),"an encode that was never submitted claimed the edit was shown");
        presenter.present(&renderer,&surface,view,surround).unwrap();
        let (fresh,fresh_surface)=crate::create_target(renderer.device(),extent,format,"fresh destination");
        let mut reference=ViewportPresenter::for_renderer(&renderer,format);
        pollster::block_on(reference.prepare(&renderer)).unwrap();
        reference.present(&renderer,&fresh_surface,view,surround).unwrap();
        let expected=crate::layer_tests::page_bytes(&renderer,&fresh);
        assert_ne!(expected,before,"the fixture's edit must change the picture");
        assert_eq!(crate::layer_tests::page_bytes(&renderer,&shown),expected,"the retained target kept the picture before the edit");
    }

    #[test]
    fn rounded_window_corners_clip_the_canvas_and_the_ui_over_it_once() {
        let (extent, radius) = ([64u32, 48u32], 12f32);
        let document = crate::layer_tests::placement::paint_document([8; 2], "Window corners");
        let mut renderer = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
        crate::test_support::submit_settled(&mut renderer, crate::test_support::packet(document.scene(), [8; 2]));
        let format = wgpu::TextureFormat::Rgba32Float;
        let mut presenter = ViewportPresenter::for_surface(&renderer, format, SdrSurfaceColor::ExtendedLinearSrgb).unwrap();
        presenter.set_corner_radius(radius);
        presenter.set_target_retention(TargetRetention::Kept);
        pollster::block_on(presenter.prepare(&renderer)).unwrap();
        let (texture, target) = crate::create_target(renderer.device(), extent, format, "rounded window");
        let view = ViewState { document_to_surface: [1., 0., 0., 1., 1000., 1000.], ..crate::test_support::view(extent) };
        let device = renderer.device();
        let ui = [0.8f32, 0.4, 0.2, 1.];
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("opaque UI"), source: wgpu::ShaderSource::Wgsl(r#"
            @group(0) @binding(0) var<uniform> ui: vec4<f32>;
            @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> { return vec4(vec2(f32(i & 1u), f32(i >> 1u)) * 4. - 1., 0., 1.); }
            @fragment fn fs() -> @location(0) vec4<f32> { return ui; }
        "#.into()) });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("opaque UI"), layout: None,
            vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
            fragment: Some(wgpu::FragmentState { module: &shader, entry_point: Some("fs"), compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })] }),
            primitive: Default::default(), depth_stencil: None, multisample: Default::default(), multiview_mask: None, cache: None,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor { label: Some("opaque UI"), size: 16, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        renderer.queue().write_buffer(&uniform, 0, &ui.map(f32::to_ne_bytes).concat());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("opaque UI"), layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }] });
        let size = extent.map(|v| v as f32);
        let coverage = |x: u32, y: u32| {
            let p = [x as f32 + 0.5, y as f32 + 0.5];
            let q = [0, 1].map(|i| (p[i] - size[i] * 0.5).abs() - size[i] * 0.5 + radius);
            let distance = q[0].max(0.).hypot(q[1].max(0.)) + q[0].max(q[1]).min(0.) - radius;
            (0.5 - distance).clamp(0., 1.)
        };
        let check = |frame: &str, color: Option<[f32; 4]>| {
            let pixels: Vec<f32> = crate::layer_tests::page_bytes(&renderer, &texture)
                .as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
            let mut partial = 0;
            for y in 0..extent[1] {
                for x in 0..extent[0] {
                    let expected = coverage(x, y);
                    let i = ((y * extent[0] + x) * 4) as usize;
                    let pixel = &pixels[i..i + 4];
                    partial += usize::from(expected > 0. && expected < 1.);
                    assert!((pixel[3] - expected).abs() < 1e-5, "{frame}: pixel {x},{y} has coverage {} instead of {expected}", pixel[3]);
                    if let Some(color) = color {
                        let want = color.map(|c| c * expected);
                        assert!(pixel.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-5), "{frame}: pixel {x},{y} is {pixel:?} instead of the UI clipped once, {want:?}");
                    }
                }
            }
            assert!(partial > 4 * radius as usize, "{frame}: each corner has an antialiased arc");
        };
        presenter.present(&renderer, &target, view, [0.2, 0.4, 0.6, 1.]).unwrap();
        check("canvas", None);
        let chrome = crate::create_target(device, [1, 1], format, "UI").0;
        for (frame, damage) in [("UI over the canvas", [0, 0, extent[0], extent[1]]), ("UI repainted at a corner", [0, 0, 16, 16]), ("UI repainted between corners", [24, 16, 8, 8])] {
            presenter.overlay(Some((pipeline.clone(), group.clone(), chrome.clone(), vec![[0, 0, extent[0], extent[1]]])), [damage]);
            presenter.present(&renderer, &target, view, [0.2, 0.4, 0.6, 1.]).unwrap();
            assert_eq!(presenter.damage_area_pixels(), u64::from(damage[2] * damage[3]), "{frame}");
            check(frame, Some(ui));
        }
        let mut encoder = device.create_command_encoder(&Default::default());
        presenter.encode_ui(&renderer, &mut encoder, &target, view, false, &[]).unwrap();
        renderer.submit_commands([encoder.finish()]);
        check("UI alone", Some(ui));
    }

    #[test]
    fn copied_retention_draws_full_frames_straight_into_the_target() {
        use crate::layer_tests::{page_bytes,placement::{paint_document,set_source}};
        let extent=[64;2];
        let mut document=paint_document(extent,"Copied presentation");
        set_source(&mut document,layer_core::color::source::rgba8_source(extent,|x,_|if x<32 {[255,0,0,255]} else {[0,0,255,255]}));
        let mut renderer=WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
        crate::test_support::submit_settled(&mut renderer,crate::test_support::packet(document.scene(),extent));
        let format=wgpu::TextureFormat::Rgba8Unorm;
        let surround=[0.,1.,0.,1.];
        let view=crate::test_support::view(extent);
        let moved=ViewState {document_to_surface:[1.,0.,0.,1.,8.,0.],..view};
        let cursor=|x:f32| [CursorSegment {from:[x,16.],to:[x,48.],distance:0.,marker:2.,scale:1.}];
        let present=|presenter:&mut ViewportPresenter,view:ViewState,cursor:&[CursorSegment]| {
            presenter.set_cursor(renderer.device(),cursor,crate::OutputScale::ONE);
            pollster::block_on(presenter.prepare(&renderer)).unwrap();
            let (texture,target)=crate::create_target(renderer.device(),extent,format,"copied swapchain image");
            presenter.present(&renderer,&target,view,surround).unwrap();
            page_bytes(&renderer,&texture)
        };
        let surface=||ViewportPresenter::for_surface(&renderer,format,SdrSurfaceColor::Srgb).unwrap();
        let reference=|view:ViewState,cursor:&[CursorSegment]| present(&mut surface(),view,cursor);
        let mut presenter=surface();
        presenter.set_target_retention(TargetRetention::Copied);
        present(&mut presenter,view,&[]);
        assert!(presenter.retained_texture().is_none(),"the first frame is full and needs no retained image");
        let image_bytes=64*64*4;
        assert_eq!(presenter.surface_memory.as_ref().map(|(_,bytes)|*bytes),Some(SURFACE_IMAGES*image_bytes));
        present(&mut presenter,view,&cursor(16.));
        assert_eq!(presenter.surface_memory.as_ref().map(|(_,bytes)|*bytes),Some((SURFACE_IMAGES+1)*image_bytes),"the retained image is charged with the surface");
        let shown=present(&mut presenter,view,&cursor(20.));
        assert!(presenter.damage_area_pixels()<64*64);
        assert_eq!(shown,reference(view,&cursor(20.)));
        let image=presenter.retained_texture().unwrap().clone();
        assert_eq!(page_bytes(&renderer,&image),shown);
        let direct=renderer.device().create_texture(&wgpu::TextureDescriptor {label:Some("target without copies"),
            size:wgpu::Extent3d {width:extent[0],height:extent[1],depth_or_array_layers:1},mip_level_count:1,sample_count:1,
            dimension:wgpu::TextureDimension::D2,format,usage:wgpu::TextureUsages::RENDER_ATTACHMENT|wgpu::TextureUsages::COPY_SRC,view_formats:&[]});
        let scope=renderer.device.push_error_scope(wgpu::ErrorFilter::Validation);
        presenter.present(&renderer,&direct.create_view(&Default::default()),moved,surround).unwrap();
        assert!(pollster::block_on(scope.pop()).is_none(),"a full frame copies nothing into its target");
        assert_eq!(presenter.damage_area_pixels(),64*64);
        assert_eq!(page_bytes(&renderer,&direct),reference(moved,&cursor(20.)));
        assert_eq!(page_bytes(&renderer,&image),shown,"a full frame leaves the retained image unchanged");
        assert_eq!(present(&mut presenter,moved,&cursor(24.)),reference(moved,&cursor(24.)));
        assert_eq!(presenter.damage_area_pixels(),64*64,"the next partial frame repaints the stale retained image");
        assert_eq!(present(&mut presenter,moved,&cursor(28.)),reference(moved,&cursor(28.)));
        assert!(presenter.damage_area_pixels()<64*64);
    }

    #[test]
    fn unchanged_overlay_segments_add_no_partial_frame_damage() {
        use crate::layer_tests::{page_bytes, placement::{paint_document, set_source}};
        use layer_engine::{CanvasEngine, PenEvent, PenPhase, SampleFlags, ToolKind, ViewTransform, input_queue};

        let extent = [512u32, 256];
        let full_area = u64::from(extent[0]) * u64::from(extent[1]);
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let surround = [0.2, 0.2, 0.2, 1.];
        let view = crate::test_support::view(extent);
        let box_cursor = |x: f32, y: f32| {
            let r = 6.;
            [
                CursorSegment { from: [x - r, y - r], to: [x + r, y - r], distance: 0., marker: 0., scale: 1. },
                CursorSegment { from: [x + r, y - r], to: [x + r, y + r], distance: 12., marker: 0., scale: 1. },
                CursorSegment { from: [x + r, y + r], to: [x - r, y + r], distance: 24., marker: 0., scale: 1. },
                CursorSegment { from: [x - r, y + r], to: [x - r, y - r], distance: 36., marker: 0., scale: 1. },
            ]
        };

        for (retention, turns, scale) in [
            (TargetRetention::Kept, 0u32, 1.0f64),
            (TargetRetention::Copied, 0, 1.0),
            (TargetRetention::Kept, 1, 1.0),
            (TargetRetention::Copied, 0, 2.0),
        ] {
            let s = scale as f32;
            let target_extent = if turns.is_multiple_of(2) { extent } else { [extent[1], extent[0]] };
            let diag = CursorSegment::guide([8. / s, 8. / s], [504. / s, 248. / s], [28, 113, 216], 1., 1.);
            let short = |y: f32, color: [u8; 3], thickness: f32| {
                CursorSegment::guide([20. / s, y / s], [96. / s, y / s], color, 1., thickness)
            };
            let cursor_at = |x: f32, y: f32| box_cursor(x / s, y / s);
            let output_scale = crate::OutputScale::new(scale);
            let tag = format!("{retention:?} turns={turns} scale={scale}");

            let mut document = paint_document(extent, "Overlay damage");
            set_source(&mut document, layer_core::color::source::rgba8_source(extent, |x, y| {
                if (x + y) % 16 < 8 { [235, 235, 240, 255] } else { [210, 215, 225, 255] }
            }));
            let renderer = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
            let (mut input, rx) = input_queue(8);
            let mut engine = CanvasEngine::new(renderer, document, rx, view, ViewTransform::IDENTITY).unwrap();
            engine.set_active_layer(crate::layer_tests::placement::occurrence_id(engine.document())).unwrap();
            let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
            brush.diameter = 14.;
            brush.color_rgba_linear = [0.9, 0.1, 0.1, 1.];
            engine.set_brush(brush).unwrap();
            let settle = |engine: &mut CanvasEngine<WgpuRasterizer>, ts: &mut u64| {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
                loop {
                    *ts += 16_000_000;
                    engine.render_frame_at(*ts).unwrap();
                    if !engine.has_pending_document_edits() && !engine.raster_backing_pending()
                        && !engine.has_pending_input() && engine.backend().next_frame() != layer_render::FrameDemand::Work
                    {
                        break;
                    }
                    assert!(std::time::Instant::now() < deadline, "{tag}: engine did not settle");
                    std::thread::yield_now();
                }
            };
            let pen_ev = |seq, phase, x, y, ts| PenEvent {
                device_id: 1, sequence: seq, timestamp_ns: ts, view_revision: 0,
                surface_position: layer_core::Point { x, y }, pressure: 1., tilt_radians: [0.; 2],
                twist_radians: 0., distance: 0., phase, tool: ToolKind::Pen, flags: SampleFlags::PRIMARY,
            };
            let mut ts = 0u64;
            settle(&mut engine, &mut ts);
            ts += 16_000_000;
            input.push(pen_ev(1, PenPhase::Down, 20., 230., ts)).unwrap();
            ts += 8_000_000;
            input.push(pen_ev(2, PenPhase::Up, 20., 230., ts)).unwrap();
            settle(&mut engine, &mut ts);

            let mut presenter = ViewportPresenter::for_surface(engine.backend(), format, SdrSurfaceColor::Srgb).unwrap();
            presenter.set_target_retention(retention);
            presenter.set_surface_rotation(turns);
            let (kept_tex, kept_view) = crate::create_target(engine.backend().device(), target_extent, format, "kept overlay target");

            let check = |presenter: &mut ViewportPresenter, engine: &CanvasEngine<WgpuRasterizer>, segs: &[CursorSegment], what: &str| {
                presenter.set_cursor(engine.backend().device(), segs, output_scale);
                pollster::block_on(presenter.prepare(engine.backend())).unwrap();
                let actual = if retention == TargetRetention::Kept {
                    presenter.present(engine.backend(), &kept_view, view, surround).unwrap();
                    page_bytes(engine.backend(), &kept_tex)
                } else {
                    let (tex, tv) = crate::create_target(engine.backend().device(), target_extent, format, "copied overlay target");
                    presenter.present(engine.backend(), &tv, view, surround).unwrap();
                    page_bytes(engine.backend(), &tex)
                };
                let mut fresh = ViewportPresenter::for_surface(engine.backend(), format, SdrSurfaceColor::Srgb).unwrap();
                fresh.set_surface_rotation(turns);
                fresh.set_cursor(engine.backend().device(), segs, output_scale);
                pollster::block_on(fresh.prepare(engine.backend())).unwrap();
                let (tex, tv) = crate::create_target(engine.backend().device(), target_extent, format, "fresh overlay target");
                fresh.present(engine.backend(), &tv, view, surround).unwrap();
                assert_eq!(actual, page_bytes(engine.backend(), &tex), "{tag}: {what}");
                actual
            };

            let mut frame0 = Vec::from(cursor_at(40., 200.));
            frame0.push(diag);
            check(&mut presenter, &engine, &frame0, "initial full frame");
            if retention == TargetRetention::Copied {
                let mut warm = Vec::from(cursor_at(44., 200.));
                warm.push(diag);
                check(&mut presenter, &engine, &warm, "copied warm-up");
            }

            let mut moved = Vec::from(cursor_at(60., 200.));
            moved.push(diag);
            check(&mut presenter, &engine, &moved, "cursor over still diagonal");
            assert!(presenter.damage_area_pixels() < full_area / 16, "{tag}: cursor damaged {}", presenter.damage_area_pixels());

            let still_only = vec![diag];
            let before_ink = check(&mut presenter, &engine, &still_only, "still line alone");
            check(&mut presenter, &engine, &still_only, "unchanged still line");
            assert_eq!(presenter.damage_area_pixels(), 0, "{tag}: unchanged overlay adds no damage");

            let rev_before = engine.backend().composite_revision;
            ts += 16_000_000;
            input.push(pen_ev(3, PenPhase::Down, 128., 66., ts)).unwrap();
            ts += 8_000_000;
            input.push(pen_ev(4, PenPhase::Move, 136., 70., ts)).unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while engine.backend().composite_revision == rev_before || engine.has_pending_input() {
                assert!(std::time::Instant::now() < deadline, "{tag}: dab did not composite");
                ts += 8_000_000;
                engine.render_frame_at(ts).unwrap();
                std::thread::yield_now();
            }
            assert_ne!(check(&mut presenter, &engine, &still_only, "ink under still line"), before_ink);
            assert!(presenter.damage_area_pixels() > 0 && presenter.damage_area_pixels() < full_area * 3 / 4);
            ts += 8_000_000;
            input.push(pen_ev(5, PenPhase::Up, 136., 70., ts)).unwrap();
            settle(&mut engine, &mut ts);
            check(&mut presenter, &engine, &still_only, "settled ink");

            for (what, segs) in [
                ("line added", vec![diag, short(120., [28, 113, 216], 1.)]),
                ("line moved", vec![diag, short(132., [28, 113, 216], 1.)]),
                ("line recolored", vec![diag, short(132., [224, 27, 36], 6.)]),
                ("thick guide moved", vec![diag, short(156., [224, 27, 36], 6.)]),
                ("line removed", still_only),
            ] {
                check(&mut presenter, &engine, &segs, what);
                assert!(presenter.damage_area_pixels() < full_area / 8, "{tag}: {what} damaged {}", presenter.damage_area_pixels());
            }
        }
    }

    #[test]
    fn cold_viewport_defers_before_consuming_presentation_history() {
        let document=crate::layer_tests::placement::paint_document([8;2],"Viewport admission");
        let mut renderer=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        crate::test_support::submit_settled(&mut renderer,crate::test_support::packet(document.scene(),[8;2]));
        let batch=renderer.compilation.batch();
        let mut presenter=ViewportPresenter::for_renderer(&renderer,wgpu::TextureFormat::Rgba8Unorm);
        let (_,target)=crate::create_target(renderer.device(),[8;2],wgpu::TextureFormat::Rgba8Unorm,"viewport admission");
        let mut encoder=renderer.device.create_command_encoder(&Default::default());
        presenter.encode(&renderer,&mut encoder,&target,crate::test_support::view([8;2]),[1.;4]).unwrap();
        assert!(!presenter.history.valid());
        assert!(!presenter.pipeline.ready());
        assert!(renderer.compilation.pending()>0);
        pollster::block_on(presenter.prepare(&renderer)).unwrap();
        presenter.encode(&renderer,&mut encoder,&target,crate::test_support::view([8;2]),[1.;4]).unwrap();
        assert!(presenter.history.valid());
        drop(batch);
    }
    #[test]
    fn a_presenter_that_outlives_its_renderer_holds_none_of_its_decoded_images() {
        let renderer=crate::WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let presenter=ViewportPresenter::for_renderer(&renderer,wgpu::TextureFormat::Rgba8UnormSrgb);
        let samples=std::sync::Arc::downgrade(&renderer.source_sample_cache());
        drop(renderer);
        assert_eq!(samples.strong_count(),0);
        drop(presenter);
    }

    #[test]
    fn persistent_presenter_holds_the_previous_artwork_then_fades_below_chrome() {
        use crate::layer_tests::placement::{paint_document,set_source};
        let extent=[64;2];
        let mut a=paint_document(extent,"red");
        set_source(&mut a,layer_core::color::source::rgba8_source(extent,|_,_|[255,0,0,255]));
        let mut renderer=WgpuRasterizer::new_native_headless(a.composition().color).unwrap();
        crate::test_support::submit_settled(&mut renderer,crate::test_support::packet(a.scene(),extent));
        let mut presenter=ViewportPresenter::for_renderer(&renderer,wgpu::TextureFormat::Rgba8Unorm);
        pollster::block_on(presenter.prepare(&renderer)).unwrap();
        presenter.set_target_retention(TargetRetention::Kept);
        let (texture,target)=crate::create_target(renderer.device(),extent,wgpu::TextureFormat::Rgba8Unorm,"transition target");
        let view=crate::test_support::view(extent);
        pollster::block_on(presenter.prepare(&renderer)).unwrap();
        presenter.present(&renderer,&target,view,[0.,1.,0.,1.]).unwrap();
        let red=crate::layer_tests::page_bytes(&renderer,&texture);
        renderer.set_canvas_transition(layer_render::CanvasFade::WAITING);
        let mut b=paint_document(extent,"blue");
        b.artwork.id=a.artwork.id;
        set_source(&mut b,layer_core::color::source::rgba8_source(extent,|_,_|[0,0,255,255]));
        renderer.prepare_startup(&b,&layer_core::default_brush(layer_core::DefaultBrushPreset::GPen),false).unwrap();
        pollster::block_on(presenter.prepare(&renderer)).unwrap();
        presenter.present(&renderer,&target,view,[0.,1.,0.,1.]).unwrap();
        assert_eq!(crate::layer_tests::page_bytes(&renderer,&texture),red);
        presenter.set_cursor(renderer.device(),&[CursorSegment {from:[16.,16.],to:[48.,48.],distance:0.,marker:2.,scale:1.}],crate::OutputScale::ONE);
        pollster::block_on(presenter.prepare(&renderer)).unwrap();
        presenter.present(&renderer,&target,view,[0.,1.,0.,1.]).unwrap();
        assert!(crate::layer_tests::page_bytes(&renderer,&texture)!=red,"The live cursor is drawn above the held artwork");
        presenter.set_cursor(renderer.device(),&[],crate::OutputScale::ONE);
        let c=layer_core::Document::from_artwork(b.artwork.clone()).unwrap();
        renderer.prepare_startup(&c,&layer_core::default_brush(layer_core::DefaultBrushPreset::GPen),false).unwrap();
        pollster::block_on(presenter.prepare(&renderer)).unwrap();
        presenter.present(&renderer,&target,view,[0.,1.,0.,1.]).unwrap();
        assert_eq!(crate::layer_tests::page_bytes(&renderer,&texture),red);
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(30);
        while !renderer.showing_drawing() {
            crate::test_support::submit_ready(&mut renderer,crate::test_support::packet(c.scene(),extent)).unwrap();
            renderer.wait_idle().unwrap();
            assert!(std::time::Instant::now()<deadline,"The incoming drawing publishes meaningful pixels");
        }
        for (alpha,expected) in [(Some(1.),[255,0,0,255]),(Some(0.125),[32,0,223,255]),(None,[0,0,255,255])] {
            renderer.set_canvas_transition(layer_render::CanvasFade {drawing:alpha,navigator:None});
            pollster::block_on(presenter.prepare(&renderer)).unwrap();
            presenter.present(&renderer,&target,view,[0.,1.,0.,1.]).unwrap();
            let bytes=crate::layer_tests::page_bytes(&renderer,&texture);
            for (actual,expected) in bytes[..4].iter().zip(expected) {assert!(actual.abs_diff(expected)<=1);}
        }
        assert!(presenter.held.is_none());
        renderer.device.wait_queue().unwrap();
        assert_eq!(renderer.device.transient_display.used(),0);
    }
    #[test]
    fn held_transition_uploads_finish_when_showing_has_no_views() {
        use crate::layer_tests::placement::{paint_document,set_source};
        let extent=[64;2];
        let mut document=paint_document(extent,"red");
        set_source(&mut document,layer_core::color::source::rgba8_source(extent,|_,_|[255,0,0,255]));
        let mut renderer=WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
        crate::test_support::submit_settled(&mut renderer,crate::test_support::packet(document.scene(),extent));
        let mut presenter=ViewportPresenter::for_renderer(&renderer,wgpu::TextureFormat::Rgba8Unorm);
        pollster::block_on(presenter.prepare(&renderer)).unwrap();
        presenter.set_target_retention(TargetRetention::Kept);
        let (texture,target)=crate::create_target(renderer.device(),extent,wgpu::TextureFormat::Rgba8Unorm,"missing presentation views");
        let view=crate::test_support::view(extent);
        pollster::block_on(presenter.prepare(&renderer)).unwrap();
        presenter.present(&renderer,&target,view,[0.,1.,0.,1.]).unwrap();
        assert_eq!(&crate::layer_tests::page_bytes(&renderer,&texture)[..4],&[255,0,0,255]);
        let held=presenter.capture_held(renderer.device(),renderer.queue()).unwrap();
        presenter.adopt_held(Some(held));
        renderer.set_canvas_transition(layer_render::CanvasFade::WAITING);
        let (cache,floor)=(renderer.scale_display.take(),renderer.floor.take());
        assert!(renderer.presentation.showing && renderer.presentation_views().is_none());
        let presented=presenter.presented_drawing;
        let scope=renderer.device.push_error_scope(wgpu::ErrorFilter::Validation);
        pollster::block_on(presenter.prepare(&renderer)).unwrap();
        presenter.present(&renderer,&target,view,[0.,1.,0.,1.]).unwrap();
        renderer.wait_idle().unwrap();
        assert!(pollster::block_on(scope.pop()).is_none());
        assert!(presenter.held_draw.is_some());
        assert_eq!(presenter.committed_main_document(), presented.and_then(|d| d.document));
        assert!(!presenter.committed_main_whole());
        renderer.scale_display=cache;renderer.floor=floor;
        renderer.set_canvas_transition(Default::default());
        set_source(&mut document,layer_core::color::source::rgba8_source(extent,|_,_|[0,0,255,255]));
        crate::test_support::submit_settled(&mut renderer,crate::test_support::packet(document.scene(),extent));
        pollster::block_on(presenter.prepare(&renderer)).unwrap();
        presenter.present(&renderer,&target,view,[0.,1.,0.,1.]).unwrap();
        assert!(crate::layer_tests::page_bytes(&renderer,&texture).as_chunks::<4>().0.iter().all(|pixel|*pixel==[0,0,255,255]));
        assert!(presenter.held.is_none());
    }
    #[test]
    fn navigator_transition_holds_fades_and_clips_in_surface_and_standalone() {
        use crate::layer_tests::placement::{paint_document,set_source};
        for standalone in [false,true] {
            let extent=[64;2];
            let mut a=paint_document(extent,"red Navigator");
            set_source(&mut a,layer_core::color::source::rgba8_source(extent,|_,_|[255,0,0,255]));
            let mut b=paint_document(extent,"blue Navigator");
            b.artwork.id=a.artwork.id;
            set_source(&mut b,layer_core::color::source::rgba8_source(extent,|_,_|[0,0,255,255]));
            let mut r=WgpuRasterizer::new_native_headless(a.composition().color).unwrap();
            crate::test_support::submit_settled(&mut r,crate::test_support::packet(a.scene(),extent));
            assert!(r.showing_navigator());
            let format=wgpu::TextureFormat::Rgba8Unorm;
            let mut presenter=if standalone {ViewportPresenter::for_overview_surface(&r,format,SdrSurfaceColor::Srgb).unwrap()}
                else {ViewportPresenter::for_renderer(&r,format)};
            let placement=OverviewPlacement {bounds:[16.,16.,32.,32.],clip:None,
                work_area:[[0.,0.],[64.,0.],[64.,64.],[0.,64.]],outline_linear:[1.;3],scale:1.,opacity:1.};
            presenter.set_overviews(&r,&[placement]);
            pollster::block_on(presenter.prepare(&r)).unwrap();
            let (texture,target)=crate::create_target(r.device(),extent,format,"Navigator transition");
            let present=|presenter:&mut ViewportPresenter,r:&WgpuRasterizer| {
                if standalone {presenter.present_overviews(r,&target,extent).unwrap();}
                else {presenter.present(r,&target,crate::test_support::view(extent),[0.,1.,0.,1.]).unwrap();}
                crate::layer_tests::page_bytes(r,&texture)
            };
            let pixel=|bytes:&[u8],x:usize| <[u8;4]>::try_from(&bytes[(32*64+x)*4..][..4]).unwrap();
            let red=present(&mut presenter,&r);
            assert_eq!(pixel(&red,40),[255,0,0,255]);
            if !standalone {
                let pipeline=presenter.overview_pipeline.take();
                let held=presenter.capture_held(r.device(),r.queue()).unwrap();
                assert!(held.canvas.is_some() && held.navigator.is_none());
                drop(held);presenter.overview_pipeline=pipeline;
            }
            r.set_canvas_transition(layer_render::CanvasFade::WAITING);
            r.prepare_startup(&b,&layer_core::default_brush(layer_core::DefaultBrushPreset::GPen),false).unwrap();
            let waiting=present(&mut presenter,&r);
            assert_eq!(pixel(&waiting,40),[255,0,0,255]);
            assert!(presenter.held.as_ref().unwrap().navigator.is_some());
            r.set_canvas_transition(Default::default());
            crate::test_support::submit_settled(&mut r,crate::test_support::packet(b.scene(),extent));
            r.presentation.navigator=false;
            r.set_canvas_transition(layer_render::CanvasFade {drawing:None,navigator:Some(1.)});
            assert_eq!(pixel(&present(&mut presenter,&r),40),[255,0,0,255]);
            assert!(presenter.held.as_ref().unwrap().canvas.is_none());
            r.presentation.navigator=true;
            for (alpha,expected) in [(Some(1.),[255,0,0,255]),(Some(0.125),[32,0,223,255])] {
                r.set_canvas_transition(layer_render::CanvasFade {drawing:None,navigator:alpha});
                let bytes=present(&mut presenter,&r);
                for (actual,expected) in pixel(&bytes,40).iter().zip(expected) {assert!(actual.abs_diff(expected)<=1,"{standalone}: {:?}",pixel(&bytes,40));}
            }
            presenter.set_overviews(&r,&[OverviewPlacement {clip:Some([32.,16.,16.,32.]),..placement}]);
            let clipped=present(&mut presenter,&r);
            assert_eq!(pixel(&clipped,24),if standalone {[0;4]}else{[0,0,255,255]});
            r.set_canvas_transition(Default::default());
            assert_eq!(pixel(&present(&mut presenter,&r),40),[0,0,255,255]);
            assert!(presenter.held.is_none());
            r.device.wait_queue().unwrap();
            assert_eq!(r.device.transient_display.used(),0);
            let held=presenter.capture_held(r.device(),r.queue());
            presenter.adopt_held(held);
            presenter.set_overviews(&r,&[]);
            present(&mut presenter,&r);
            r.device.wait_queue().unwrap();
            assert!(presenter.held.is_none());
            assert_eq!(r.device.transient_display.used(),0);
        }
    }

    #[test]
    fn backdrop_scope_defers_native_paint_restore_until_the_full_document_is_prepared() {
        use crate::layer_tests::placement::{paint, target, reveal_all};
        use layer_engine::{CanvasEngine, ViewTransform, input_queue};
        use std::time::{Duration, Instant};
        let extent = [96; 2];
        let document = layer_core::Document::new(layer_core::PortableId::random(), extent[0], extent[1],
            layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let reference = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
        let mut engine = CanvasEngine::new(reference, document, input_queue(8).1,
            crate::test_support::view(extent), ViewTransform::IDENTITY).unwrap();
        engine.append_raster_operation(target(engine.document()), layer_core::RasterOperation {
            placement: layer_core::Affine::IDENTITY, coverage: reveal_all(extent, [0, 0]),
            kind: layer_core::RasterOperationKind::Fill { edges: None, underfill: None, texture: Default::default(), color: [0., 0., 1., 1.], alpha_locked: false },
        }).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            engine.render_frame().unwrap();
            if !engine.has_pending_document_edits() && engine.backend().next_frame()!=layer_render::FrameDemand::Work { break; }
            assert!(Instant::now() < deadline, "native fill must finish");
            std::thread::yield_now();
        }
        assert!(!paint(engine.document()).raster.wait_data().unwrap().tiles.is_empty());
        let expected = engine.backend_mut().readback_srgb_rgba8().unwrap();
        for pending_bake in [false, true] {
            let mut document = engine.document().clone();
            let batch = if pending_bake {
                let owner = crate::layer_tests::placement::occurrence_id(&document);
                let operation = layer_core::RasterOperation {
                    placement: layer_core::Affine::IDENTITY, coverage: reveal_all(extent, [0, 0]),
                    kind: layer_core::RasterOperationKind::Bake { scene: document.snapshot(),
                        scope: layer_core::SceneScope::Members([owner].into()), offset: layer_core::Point::default() },
                };
                let damage = operation.bounds(extent);
                document.apply(document.delete_layers_edit(&[owner]).unwrap()).unwrap();
                let (_, target) = crate::layer_tests::placement::append_paint(&mut document, "Retained copy", layer_core::PaintSource {
                    domain: extent, raster: layer_core::raster::RasterRevision::pending(), base: None,
                    operations: std::sync::Arc::new(vec![operation]),
                });
                assert_eq!(crate::source_access::pending_bakes(document.scene()).count(), 1);
                Some(layer_render::DabBatch { kind: layer_render::DabBatchKind::RasterOperation(0), dab_count: 0,
                    ..crate::test_support::dab_batch(target, crate::tests::test_style(layer_core::BrushExecution::Dry), damage) })
            } else { None };
            let mut renderer = crate::test_support::staged_renderer(engine.backend(), document.composition().color);
            let mut presenter = ViewportPresenter::for_renderer(&renderer, wgpu::TextureFormat::Rgba8UnormSrgb);
            pollster::block_on(presenter.prepare(&renderer)).unwrap();
            assert!(!renderer.scene_pipelines.source.pipeline.ready());
            let backdrop = layer_core::SceneScope::Members(document.scene().constant_backdrop().into());
            assert_eq!(crate::source_access::pending_bakes(document.scene().with_scope(&backdrop)).count(), 0);
            let packet = crate::test_support::packet(document.scene(), extent);
            renderer.submit(layer_render::FramePacket { scene: document.scene().with_scope(&backdrop), reset_layers: true, ..packet }).unwrap();
            let restored = (renderer.scene_pipelines.source.pipeline.ready(), renderer.metrics.native_restore_submissions,
                renderer.paint_layers.iter().map(|layer| layer.pages.len()).sum::<usize>());
            let (texture, surface) = crate::create_target(renderer.device(), extent, wgpu::TextureFormat::Rgba8UnormSrgb, "restored backdrop");
            pollster::block_on(presenter.prepare(&renderer)).unwrap();
            presenter.present(&renderer, &surface, packet.view, [0., 0., 0., 1.]).unwrap();
            assert!(crate::layer_tests::page_bytes(&renderer, &texture).as_chunks::<4>().0.iter().all(|pixel| *pixel == [0, 0, 0, 255]));
            assert_eq!(restored, (false, 0, 0), "backdrop-only frame must leave excluded native paint undecoded");
            renderer.prepare_startup(&document, &layer_core::default_brush(layer_core::DefaultBrushPreset::GPen), false).unwrap();
            crate::test_support::wait_startup(&mut renderer, Instant::now() + Duration::from_secs(30),
                |progress| progress.canvas_ready, format_args!("native restoration dependencies"));
            let packet = layer_render::FramePacket { dab_batches: batch.as_slice(), ..packet };
            let deadline = Instant::now() + Duration::from_secs(30);
            while !renderer.raster_dependencies_ready(packet, None) {
                assert!(Instant::now() < deadline, "demanded bake dependencies must finish");
                std::thread::yield_now();
            }
            crate::test_support::submit_settled(&mut renderer, packet);
            if let Some(batch) = &batch {
                assert!(!document.target_raster(batch.target).unwrap().wait_data().unwrap().tiles.is_empty());
            }
            assert_eq!(renderer.readback_srgb_rgba8().unwrap(), expected, "the full document restores exact native paint");
            pollster::block_on(presenter.prepare(&renderer)).unwrap();
            presenter.present(&renderer, &surface, packet.view, [0., 0., 0., 1.]).unwrap();
            assert!(crate::layer_tests::page_bytes(&renderer, &texture).as_chunks::<4>().0.iter().all(|pixel| *pixel == [0, 0, 255, 255]));
        }
    }
    #[test]
    fn deferred_objects_replace_empty_backdrop_and_survive_native_readback() {
        use layer_core::{authored::OccurrenceContent, package::{ImmutableBacking, codec::{open, OpenOutcome}}};
        use std::{sync::{Arc, atomic::AtomicBool}, time::{Duration, Instant}};
        let bytes=include_bytes!("../../layer-core/tests/fixtures/shared-image-f64-nearest.capy");
        let backing=ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes.as_slice()))).unwrap();
        let OpenOutcome::Candidate {artwork,..}=open(backing,Default::default(),&AtomicBool::new(false)).unwrap() else {panic!("Editable object fixture")};
        let mut document=layer_core::Document::from_artwork(artwork).unwrap();
        let helpers=document.scene().order().iter().copied().filter(|h|
            !matches!(document.scene().occurrence(*h).unwrap().content,OccurrenceContent::Objects(_) | OccurrenceContent::Stack(_))).collect::<Vec<_>>();
        document.apply(document.delete_layers_edit(&helpers).unwrap()).unwrap();
        let view=ViewState {width_px:1200,height_px:900,document_to_surface:[1.1192982,0.,0.,1.1192982,327.9,348.17017]};
        let mut renderer=WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
        let frame=layer_render::FramePacket {view,..crate::test_support::packet(document.scene(),document.composition().size)};
        let backdrop=layer_core::SceneScope::Members(Arc::from(document.scene().constant_backdrop()));
        let empty=layer_render::FramePacket {scene:document.scene().with_scope(&backdrop),reset_layers:true,composite_all:true,..frame};
        let settle=|renderer:&mut WgpuRasterizer, packet:layer_render::FramePacket<'_>| {
            renderer.submit(packet).unwrap();
            let deadline=Instant::now()+Duration::from_secs(30);
            loop {
                renderer.wait_idle().unwrap();
                if renderer.next_frame()!=layer_render::FrameDemand::Work {break;}
                assert!(Instant::now()<deadline,"Object-only display settles");
                std::thread::sleep(Duration::from_millis(1));
                renderer.submit(layer_render::FramePacket {composite_all:false,reset_layers:false,..packet}).unwrap();
            }
        };
        settle(&mut renderer,empty);
        settle(&mut renderer,frame);
        let capture=|renderer:&WgpuRasterizer| {
            let (texture,target)=crate::create_target(renderer.device(),[1200,900],wgpu::TextureFormat::Rgba8UnormSrgb,"object-only viewport capture");
            let mut presenter=ViewportPresenter::for_surface(renderer,wgpu::TextureFormat::Rgba8UnormSrgb,SdrSurfaceColor::Srgb).unwrap();
            pollster::block_on(presenter.prepare(renderer)).unwrap();
            presenter.present(renderer,&target,view,[1.;4]).unwrap();
            crate::layer_tests::page_bytes(renderer,&texture)
        };
        let before=capture(&renderer);
        let native=renderer.readback_srgb_rgba8().unwrap();
        let after=capture(&renderer);
        let native_at=(128*513+200)*4;
        let surface_at=(492*1200+551)*4;
        assert_eq!(&native[native_at..native_at+4],&[0,159,121,89]);
        assert_eq!(before,after,"Exact readback preserves the accepted displayed frame");
        assert!(before[surface_at+1].abs_diff(before[surface_at])>10,"Visible green objects replace the neutral checkerboard");
        let replacement=layer_core::Document::from_artwork(document.artwork.clone()).unwrap();
        let frame=layer_render::FramePacket {scene:replacement.scene(),..frame};
        let empty=layer_render::FramePacket {scene:replacement.scene().with_scope(&backdrop),..empty};
        settle(&mut renderer,empty);
        let hidden=capture(&renderer);
        assert_eq!(&hidden[surface_at..surface_at+4],&[255;4],"A fresh presenter without a held canvas shows the surround");
        settle(&mut renderer,frame);
        assert_eq!(capture(&renderer),before,"Objects return after the backdrop is replaced again");
    }
    #[test]
    fn selection_overlay_changes_present_without_artwork_or_coverage_changes() {
        use layer_render::SelectionOverlay;
        let mut document = crate::layer_tests::placement::paint_document([128; 2], "white artwork");
        crate::layer_tests::placement::paint_mut(&mut document).base = Some(layer_core::authored::PaintBase::new((layer_core::color::source::rgba8_source([128; 2], |_, _| [255; 4])).into()));
        let mut renderer = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let packet = crate::test_support::packet(document.scene(), [128; 2]);
        crate::test_support::submit_settled(&mut renderer, packet);
        let overlay = SelectionOverlay { active: true, editing: None, color: [1., 0., 0., 0.5], protected: false, saved_protected: false };
        renderer.set_selection_overlay(Some(overlay));
        renderer.set_selection_outline(Some(&std::sync::Arc::new(layer_core::Selection::full()))).unwrap();
        crate::test_support::submit_settled(&mut renderer, layer_render::FramePacket {reset_layers:false, composite_all:false, ..packet});
        let (texture, target) = crate::create_target(renderer.device(), [128; 2], wgpu::TextureFormat::Rgba8UnormSrgb, "selection overlay presentation");
        let mut presenter = ViewportPresenter::for_surface(&renderer, wgpu::TextureFormat::Rgba8UnormSrgb, SdrSurfaceColor::Srgb).unwrap();
        presenter.set_target_retention(TargetRetention::Kept);
        let revisions = (renderer.artwork_revision, renderer.composite_revision, renderer.display_selection_revision, renderer.selection_paint_revision);
        for overlay in [
            overlay,
            SelectionOverlay { color: [0., 1., 0., 0.5], ..overlay },
            SelectionOverlay { color: [0., 1., 0., 0.37], ..overlay },
            SelectionOverlay { active: false, ..overlay },
            SelectionOverlay { protected: true, ..overlay },
        ] {
            renderer.set_selection_overlay(Some(overlay));
            assert!(presenter.needs_present(&renderer, packet.view, [1.; 4]), "{overlay:?}");
            pollster::block_on(presenter.prepare(&renderer)).unwrap();
            presenter.present(&renderer, &target, packet.view, [1.; 4]).unwrap();
            assert!(!presenter.needs_present(&renderer, packet.view, [1.; 4]));
            let pixels = crate::layer_tests::page_bytes(&renderer, &texture);
            let actual = &pixels[(64 * 128 + 64) * 4..][..4];
            let alpha = if overlay.active && !overlay.protected { overlay.color[3] } else { 0. };
            for (channel,&sample) in actual[..3].iter().enumerate() {
                let expected = (layer_core::color::RgbSpace::Srgb.encode(f64::from(1. - alpha + overlay.color[channel] * alpha)) * 255.).round() as u8;
                assert!(sample.abs_diff(expected) <= 1, "{overlay:?} channel {channel}: {} vs {expected}", sample);
            }
            assert_eq!(actual[3], 255);
            assert_eq!((renderer.artwork_revision, renderer.composite_revision, renderer.display_selection_revision, renderer.selection_paint_revision), revisions);
        }
    }
    #[test]
    fn vector_selection_overlay_uses_submitted_extent_after_creation_and_resize() {
        let mut renderer = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        renderer.set_selection_overlay(Some(layer_render::SelectionOverlay {
            active: true, editing: None, color: [0., 1., 0., 0.37], protected: false, saved_protected: false,
        }));
        let selection = std::sync::Arc::new(layer_core::Selection::polygon(vec![
            layer_core::Point { x: 16., y: 16. }, layer_core::Point { x: 112., y: 16. },
            layer_core::Point { x: 112., y: 88. }, layer_core::Point { x: 16., y: 88. },
        ]).unwrap());
        for extent in [[48, 48], [128, 96]] {
            let mut document = crate::layer_tests::placement::paint_document(extent, "white artwork");
            crate::layer_tests::placement::paint_mut(&mut document).base = Some(layer_core::authored::PaintBase::new((layer_core::color::source::rgba8_source(extent, |_, _| [255; 4])).into()));
            renderer.set_selection_outline(Some(&selection)).unwrap();
            let packet = crate::test_support::packet(document.scene(), extent);
            crate::test_support::submit_settled(&mut renderer, packet);
            let (texture, target) = crate::create_target(renderer.device(), extent, wgpu::TextureFormat::Rgba8UnormSrgb, "resized selection overlay");
            let mut presenter = ViewportPresenter::for_surface(&renderer, wgpu::TextureFormat::Rgba8UnormSrgb, SdrSurfaceColor::Srgb).unwrap();
            pollster::block_on(presenter.prepare(&renderer)).unwrap();
            presenter.present(&renderer, &target, packet.view, [1.; 4]).unwrap();
            let pixels = crate::layer_tests::page_bytes(&renderer, &texture);
            for (position, expected) in [([8, 8], [255; 4]), ([extent[0] - 24, extent[1] - 24], [208, 255, 208, 255])] {
                let offset = ((position[1] * extent[0] + position[0]) * 4) as usize;
                let actual = &pixels[offset..][..4];
                assert!(actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 1), "{extent:?} {position:?}: {actual:?} vs {expected:?}");
            }
        }
    }
    #[test]
    fn overview_records_reject_invalid_geometry() {
        let p = OverviewPlacement {
            bounds: [0., 0., 100., 75.],
            clip: None,
            work_area: [[0.; 2]; 4],
            outline_linear: [0.; 3],
            scale: 1.,
            opacity: 1.,
        };
        assert!(p.packed().is_some());
        assert!(
            OverviewPlacement {
                bounds: [0., 0., 0., 75.],
                ..p
            }
            .packed()
            .is_none()
        );
        assert!(
            OverviewPlacement {
                scale: f32::NAN,
                ..p
            }
            .packed()
            .is_none()
        );
        assert!(
            OverviewPlacement {
                work_area: [[f32::INFINITY, 0.]; 4],
                ..p
            }
            .packed()
            .is_none()
        );
    }

    #[test]
    fn document_capture_fills_paper_aspect_without_viewport_surround() {
        assert_eq!(ViewportPresenter::document_capture_extent([412, 549], 1024), Some([412, 549]));
        assert_eq!(ViewportPresenter::document_capture_extent([4096, 3072], 1024), Some([1024, 768]));
        assert_eq!(ViewportPresenter::document_capture_extent([2000, 4000], 1024), Some([512, 1024]));
        assert_eq!(ViewportPresenter::document_capture_extent([0, 100], 1024), None);

        let extent = [120, 80];
        let document = layer_core::Document::new(
            layer_core::PortableId::random(),
            extent[0],
            extent[1],
            layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
        );
        let mut renderer = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        crate::test_support::submit_settled(&mut renderer, crate::test_support::packet(document.scene(), extent));

        let mut live = ViewportPresenter::for_surface(&renderer, wgpu::TextureFormat::Rgba8Unorm, SdrSurfaceColor::Srgb).unwrap();
        live.set_target_retention(TargetRetention::Copied);
        pollster::block_on(live.prepare(&renderer)).unwrap();
        let (_viewport_tex, viewport_view) = crate::create_target(renderer.device(), [320, 240], wgpu::TextureFormat::Rgba8Unorm, "viewport");
        let zoomed_out = ViewState {
            width_px: 320,
            height_px: 240,
            document_to_surface: [1.0, 0.0, 0.0, 1.0, 100.0, 80.0],
        };
        live.present(&renderer, &viewport_view, zoomed_out, [0.1, 0.1, 0.1, 1.0]).unwrap();
        live.present(&renderer, &viewport_view, zoomed_out, [0.1, 0.1, 0.1, 1.0]).unwrap();

        let presented = live
            .presented_canvas_frame()
            .expect("retained frame available after partial present");
        assert_eq!(presented.document, document.scene().artwork().id);
        let copied = copy_presented_paper(renderer.device(), renderer.queue(), &presented)
            .expect("presented paper copy");
        assert!(copied.matches_document);
        assert_eq!([copied.texture.width(), copied.texture.height()], [120, 80]);
        assert_eq!(copied.placement, [0.0, 0.0, 1.0, 1.0]);
        let copied_pixels = crate::layer_tests::page_bytes(&renderer, &copied.texture);
        for [x, y] in [[0, 0], [119, 0], [0, 79], [119, 79], [60, 40]] {
            let offset = ((y * 120 + x) * 4) as usize;
            let px = &copied_pixels[offset..offset + 4];
            assert!(
                px[0] > 240 && px[1] > 240 && px[2] > 240 && px[3] == 255,
                "copied paper corner/center pixel ({x},{y}) must be paper, not surround: {px:?}"
            );
        }

        let immediate = live
            .capture_document_immediate(&renderer, 90)
            .expect("immediate document capture texture");
        assert_eq!([immediate.width(), immediate.height()], [90, 60]);
        let immediate_pixels = crate::layer_tests::page_bytes(&renderer, &immediate);
        for [x, y] in [[0, 0], [89, 0], [0, 59], [89, 59], [45, 30]] {
            let offset = ((y * 90 + x) * 4) as usize;
            let px = &immediate_pixels[offset..offset + 4];
            assert!(
                px[0] > 240 && px[1] > 240 && px[2] > 240 && px[3] == 255,
                "immediate capture corner/center pixel ({x},{y}) must be paper, not surround: {px:?}"
            );
        }

        let mut capture = ViewportPresenter::for_surface(&renderer, wgpu::TextureFormat::Rgba8Unorm, SdrSurfaceColor::Srgb).unwrap();
        capture.inherit_proof(&renderer, &live);
        capture.warm_document_capture(&renderer);
        assert!(
            crate::compile::tests::requested(&renderer.compilation, &capture.surround_pipeline, crate::startup::OTHER)
                || capture.surround_pipeline.ready(),
            "document capture warming must queue pipelines at OTHER priority"
        );
        let texture = pollster::block_on(capture.capture_document_async(&mut renderer, 90))
            .unwrap()
            .expect("document capture texture");
        assert_eq!([texture.width(), texture.height()], [90, 60]);

        let pixels = crate::layer_tests::page_bytes(&renderer, &texture);
        for [x, y] in [[0, 0], [89, 0], [0, 59], [89, 59], [45, 30]] {
            let offset = ((y * 90 + x) * 4) as usize;
            let px = &pixels[offset..offset + 4];
            assert!(
                px[0] > 240 && px[1] > 240 && px[2] > 240 && px[3] == 255,
                "corner/center pixel ({x},{y}) must be paper, not surround: {px:?}"
            );
        }
    }

    #[test]
    fn presented_paper_copy_region_clips_partly_off_screen_paper() {
        let centered = presented_paper_copy_region(
            [1440, 900],
            ViewState {
                width_px: 1440,
                height_px: 900,
                document_to_surface: [0.5, 0.0, 0.0, 0.5, 320.0, 150.0],
            },
            [1600, 1200],
            0,
        )
        .expect("centered paper");
        assert_eq!(centered.origin, [320, 150]);
        assert_eq!(centered.extent, [800, 600]);
        assert_eq!(centered.placement, [0.0, 0.0, 1.0, 1.0]);
        assert!(centered.matches_document);

        let panned = presented_paper_copy_region(
            [1000, 800],
            ViewState {
                width_px: 1000,
                height_px: 800,
                document_to_surface: [1.0, 0.0, 0.0, 1.0, -250.0, 100.0],
            },
            [1000, 800],
            0,
        )
        .expect("partly off-screen paper");
        assert_eq!(panned.origin, [0, 100]);
        assert_eq!(panned.extent, [750, 700]);
        assert!(!panned.matches_document);
        assert!((panned.placement[0] - 0.25).abs() < 1e-4);
        assert!((panned.placement[1] - 0.0).abs() < 1e-4);
        assert!((panned.placement[2] - 1.0).abs() < 1e-4);
        assert!((panned.placement[3] - 0.875).abs() < 1e-4);

        let rotated = presented_paper_copy_region(
            [1000, 800],
            ViewState {
                width_px: 1000,
                height_px: 800,
                document_to_surface: [0.0, 1.0, -1.0, 0.0, 500.0, 100.0],
            },
            [400, 300],
            0,
        )
        .expect("rotated paper copy");
        assert_eq!(rotated.origin, [200, 100]);
        assert_eq!(rotated.extent, [300, 400]);
        assert_eq!(rotated.placement, [0.0, 0.0, 1.0, 1.0]);
        assert!(!rotated.matches_document);

        let flipped = presented_paper_copy_region(
            [1000, 800],
            ViewState {
                width_px: 1000,
                height_px: 800,
                document_to_surface: [-1.0, 0.0, 0.0, 1.0, 700.0, 100.0],
            },
            [400, 300],
            0,
        )
        .expect("flipped paper copy");
        assert_eq!(flipped.origin, [300, 100]);
        assert_eq!(flipped.extent, [400, 300]);
        assert_eq!(flipped.placement, [0.0, 0.0, 1.0, 1.0]);
        assert!(!flipped.matches_document);
    }

    #[test]
    fn zoomed_in_document_capture_renders_whole_document_without_crop() {
        use crate::layer_tests::placement::set_source;
        let extent = [2048, 1536];
        let mut document = layer_core::Document::new(
            layer_core::PortableId::random(),
            extent[0],
            extent[1],
            layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
        );
        set_source(
            &mut document,
            layer_core::color::source::rgba8_source(extent, |x, y| {
                if x < 256 && y < 256 {
                    [240, 20, 20, 255]
                } else if x >= 1792 && y >= 1280 {
                    [20, 40, 240, 255]
                } else if (972..1076).contains(&x) && (716..820).contains(&y) {
                    [20, 220, 40, 255]
                } else {
                    [0, 0, 0, 0]
                }
            }),
        );
        let mut renderer = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let zoomed_view = ViewState {
            width_px: 320,
            height_px: 240,
            document_to_surface: [4.0, 0.0, 0.0, 4.0, 160.0 - 4.0 * 1024.0, 120.0 - 4.0 * 768.0],
        };
        let mut packet = crate::test_support::packet(document.scene(), extent);
        packet.view = zoomed_view;
        crate::test_support::submit_settled(&mut renderer, packet);

        let mut live = ViewportPresenter::for_surface(
            &renderer,
            wgpu::TextureFormat::Rgba8Unorm,
            SdrSurfaceColor::Srgb,
        )
        .unwrap();
        live.set_target_retention(TargetRetention::Copied);
        pollster::block_on(live.prepare(&renderer)).unwrap();
        let (_viewport_tex, viewport_view) = crate::create_target(
            renderer.device(),
            [320, 240],
            wgpu::TextureFormat::Rgba8Unorm,
            "zoomed viewport",
        );
        live.present(&renderer, &viewport_view, zoomed_view, [0.1, 0.1, 0.1, 1.0]).unwrap();
        live.present(&renderer, &viewport_view, zoomed_view, [0.1, 0.1, 0.1, 1.0]).unwrap();

        let presented = live.presented_canvas_frame().expect("retained zoomed frame");
        let copy = copy_presented_paper(renderer.device(), renderer.queue(), &presented)
            .expect("presented zoomed copy");
        assert!(!copy.matches_document);
        assert_eq!([copy.texture.width(), copy.texture.height()], [320, 240]);
        assert!((copy.placement[0] - 984.0 / 2048.0).abs() < 2e-3);
        assert!((copy.placement[1] - 738.0 / 1536.0).abs() < 2e-3);
        assert!((copy.placement[2] - 1064.0 / 2048.0).abs() < 2e-3);
        assert!((copy.placement[3] - 798.0 / 1536.0).abs() < 2e-3);

        assert!(
            live.capture_document_immediate(&renderer, 512).is_none(),
            "zoomed partial display cache must not produce an immediate whole-document capture"
        );

        let mut capture = ViewportPresenter::for_surface(
            &renderer,
            wgpu::TextureFormat::Rgba8Unorm,
            SdrSurfaceColor::Srgb,
        )
        .unwrap();
        let texture = pollster::block_on(capture.capture_document_async(&mut renderer, 512))
            .unwrap()
            .expect("whole-document async capture");
        assert_eq!([texture.width(), texture.height()], [512, 384]);

        let pixels = crate::layer_tests::page_bytes(&renderer, &texture);
        let sample = |x: u32, y: u32| -> [u8; 4] {
            let offset = ((y * 512 + x) * 4) as usize;
            [pixels[offset], pixels[offset + 1], pixels[offset + 2], pixels[offset + 3]]
        };
        let top_left = sample(32, 32);
        let center = sample(256, 192);
        let bottom_right = sample(480, 352);
        let top_right = sample(480, 32);
        assert!(top_left[0] > 200 && top_left[1] < 50 && top_left[2] < 50 && top_left[3] == 255, "off-screen top-left must be red: {top_left:?}");
        assert!(center[1] > 180 && center[0] < 50 && center[2] < 60 && center[3] == 255, "center must be green: {center:?}");
        assert!(bottom_right[2] > 200 && bottom_right[0] < 50 && bottom_right[1] < 70 && bottom_right[3] == 255, "off-screen bottom-right must be blue: {bottom_right:?}");
        assert!(top_right[0] > 240 && top_right[1] > 240 && top_right[2] > 240 && top_right[3] == 255, "off-screen top-right must be paper: {top_right:?}");
    }

    #[test]
    fn document_switch_holds_previous_artwork_only_until_the_next_document_shows() {
        use crate::layer_tests::placement::{paint_document, set_source};
        let extent = [64; 2];
        let mut doc_a = paint_document(extent, "red document");
        set_source(&mut doc_a, layer_core::color::source::rgba8_source(extent, |_, _| [255, 0, 0, 255]));
        let mut doc_b = paint_document(extent, "blue document");
        set_source(&mut doc_b, layer_core::color::source::rgba8_source(extent, |_, _| [0, 0, 255, 255]));
        assert_ne!(doc_a.scene().artwork().id, doc_b.scene().artwork().id);

        let mut r = WgpuRasterizer::new_native_headless(doc_a.composition().color).unwrap();
        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc_a.scene(), extent));
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let view = crate::test_support::view(extent);
        let surround = [0.0, 1.0, 0.0, 1.0];

        let mut same_presenter = ViewportPresenter::for_renderer(&r, format);
        same_presenter.set_target_retention(TargetRetention::Copied);
        pollster::block_on(same_presenter.prepare(&r)).unwrap();
        let (tex, target) = crate::create_target(r.device(), extent, format, "same presenter switch");
        same_presenter.present(&r, &target, view, surround).unwrap();
        same_presenter.present(&r, &target, view, surround).unwrap();
        assert_eq!(&crate::layer_tests::page_bytes(&r, &tex)[..4], &[255, 0, 0, 255]);
        assert_eq!(same_presenter.presented_canvas_frame().unwrap().document, doc_a.scene().artwork().id);

        let held_a = same_presenter.capture_held(r.device(), r.queue()).unwrap();
        assert_eq!(held_a.document, Some(doc_a.scene().artwork().id));

        r.set_canvas_transition(layer_render::CanvasFade::WAITING);
        r.prepare_startup(&doc_b, &layer_core::default_brush(layer_core::DefaultBrushPreset::GPen), false).unwrap();
        same_presenter.present(&r, &target, view, surround).unwrap();
        assert_eq!(&crate::layer_tests::page_bytes(&r, &tex)[..4], &[255, 0, 0, 255]);
        assert!(same_presenter.held.is_some());
        assert!(same_presenter.presented_canvas_frame().is_none());

        let mut switched_presenter = ViewportPresenter::for_renderer(&r, format);
        switched_presenter.set_target_retention(TargetRetention::Copied);
        switched_presenter.adopt_held(Some(held_a));
        pollster::block_on(switched_presenter.prepare(&r)).unwrap();
        let (tex2, target2) = crate::create_target(r.device(), extent, format, "adopted switch");
        switched_presenter.present(&r, &target2, view, surround).unwrap();
        assert_eq!(&crate::layer_tests::page_bytes(&r, &tex2)[..4], &[255, 0, 0, 255]);
        assert!(switched_presenter.held.is_some());

        r.set_canvas_transition(Default::default());
        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc_b.scene(), extent));
        r.set_canvas_transition(layer_render::CanvasFade::WAITING);
        same_presenter.present(&r, &target, view, surround).unwrap();
        same_presenter.present(&r, &target, view, surround).unwrap();
        assert_eq!(&crate::layer_tests::page_bytes(&r, &tex)[..4], &[0, 0, 255, 255]);
        assert!(same_presenter.held.is_none());
        assert_eq!(same_presenter.presented_canvas_frame().unwrap().document, doc_b.scene().artwork().id);

        switched_presenter.present(&r, &target2, view, surround).unwrap();
        switched_presenter.present(&r, &target2, view, surround).unwrap();
        assert_eq!(&crate::layer_tests::page_bytes(&r, &tex2)[..4], &[0, 0, 255, 255]);
        assert!(switched_presenter.held.is_none());
        assert_eq!(switched_presenter.presented_canvas_frame().unwrap().document, doc_b.scene().artwork().id);
    }

    #[test]
    fn tab_switch_crossfade_commits_on_success_retargets_mid_fade_carries_navigator_crop_and_honors_reduced_motion() {
        use crate::layer_tests::placement::{paint_document, set_source};
        use std::sync::atomic::{AtomicU64, Ordering};
        let extent = [64; 2];
        let mut doc_a = paint_document(extent, "red tab");
        set_source(&mut doc_a, layer_core::color::source::rgba8_source(extent, |_, _| [255, 0, 0, 255]));
        let mut doc_b = paint_document(extent, "blue tab");
        set_source(&mut doc_b, layer_core::color::source::rgba8_source(extent, |_, _| [0, 0, 255, 255]));
        let mut doc_c = paint_document(extent, "green tab");
        set_source(&mut doc_c, layer_core::color::source::rgba8_source(extent, |_, _| [0, 255, 0, 255]));

        let now = std::sync::Arc::new(AtomicU64::new(1_000_000_000));
        let clock = now.clone();
        let mut r = WgpuRasterizer::new_native_headless(doc_a.composition().color).unwrap();
        r.set_runtime_clock(std::sync::Arc::new(move || clock.load(Ordering::Acquire)));
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let view = crate::test_support::view(extent);
        let surround = [0.0, 0.0, 0.0, 1.0];
        let placement = OverviewPlacement {
            bounds: [16., 16., 32., 32.],
            clip: None,
            work_area: [[0., 0.], [64., 0.], [64., 64.], [0., 64.]],
            outline_linear: [1.; 3],
            scale: 1.,
            opacity: 1.,
        };

        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc_a.scene(), extent));
        let mut p_a = ViewportPresenter::for_renderer(&r, format);
        p_a.set_overviews(&r, &[placement]);
        pollster::block_on(p_a.prepare(&r)).unwrap();
        let (tex_a, target_a) = crate::create_target(r.device(), extent, format, "tab a");
        p_a.present(&r, &target_a, view, surround).unwrap();
        let held_a = p_a.capture_held(r.device(), r.queue()).unwrap();
        assert!(held_a.canvas.is_some() && held_a.navigator.is_some());
        drop(tex_a);

        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc_b.scene(), extent));
        r.set_canvas_transition(layer_render::CanvasFade::WAITING_NAVIGATOR);

        let mut p_b = ViewportPresenter::for_renderer(&r, format);
        p_b.set_target_retention(TargetRetention::Copied);
        p_b.adopt_held(Some(held_a.clone().with_crossfade_distinct(true)));
        pollster::block_on(p_b.prepare(&r)).unwrap();
        let (tex_b, target_b) = crate::create_target(r.device(), extent, format, "tab b");

        let mut failed_enc = r.device().create_command_encoder(&Default::default());
        p_b.encode(&r, &mut failed_enc, &target_b, view, surround).unwrap();
        drop(failed_enc);
        p_b.commit_present(false);
        assert!(!p_b.tab_switch_fade_started(), "failed first present must not start fade clock");
        assert!(p_b.presented_drawing.is_none(), "failed first present must not commit presented_drawing");
        assert!(p_b.held.is_some(), "failed first present must keep held A");
        let forwarded_after_fail = p_b.capture_held(r.device(), r.queue()).unwrap();
        assert_eq!(forwarded_after_fail.document, Some(doc_a.scene().artwork().id), "capture after failed B must forward pure A");
        p_b.adopt_held(Some(forwarded_after_fail.with_crossfade_distinct(true)));

        now.store(1_050_000_000, Ordering::Release);
        p_b.present(&r, &target_b, view, surround).unwrap();
        assert!(p_b.tab_switch_fade_started());
        assert_eq!(p_b.tab_switch_fade_end_ns(), Some(1_200_000_000));
        assert_eq!(&crate::layer_tests::page_bytes(&r, &tex_b)[..4], &[255, 0, 0, 255]);

        now.store(1_125_000_000, Ordering::Release);
        p_b.present(&r, &target_b, view, surround).unwrap();
        let mid_bytes = crate::layer_tests::page_bytes(&r, &tex_b);
        for (actual, expected) in mid_bytes[..4].iter().zip([32u8, 0, 223, 255]) {
            assert!(actual.abs_diff(expected) <= 2, "mid-fade pixel {:?} vs {expected}", &mid_bytes[..4]);
        }
        let mut ui_enc = r.device().create_command_encoder(&Default::default());
        assert!(
            p_b.prepare_held(&r, &mut ui_enc, view).unwrap().is_none(),
            "prepare_held must not reset alpha to 1.0 once fade has started"
        );
        drop(ui_enc);

        now.store(1_200_000_000, Ordering::Release);
        let mut failed_final = r.device().create_command_encoder(&Default::default());
        p_b.encode(&r, &mut failed_final, &target_b, view, surround).unwrap();
        drop(failed_final);
        p_b.commit_present(false);
        assert!(p_b.held.is_some(), "failed final present must not retire held");
        p_b.present(&r, &target_b, view, surround).unwrap();
        assert_eq!(&crate::layer_tests::page_bytes(&r, &tex_b)[..4], &[0, 0, 255, 255]);
        assert!(p_b.held.is_none() && !p_b.tab_switch_fading());

        now.store(2_000_000_000, Ordering::Release);
        let mut p_mid = ViewportPresenter::for_renderer(&r, format);
        p_mid.adopt_held(Some(held_a.clone().with_crossfade_distinct(true)));
        pollster::block_on(p_mid.prepare(&r)).unwrap();
        p_mid.present(&r, &target_b, view, surround).unwrap();
        now.store(2_050_000_000, Ordering::Release);
        p_mid.present(&r, &target_b, view, surround).unwrap();
        let committed_blend = <[u8; 4]>::try_from(&crate::layer_tests::page_bytes(&r, &tex_b)[..4]).unwrap();
        assert!(committed_blend[0] > 60 && committed_blend[2] > 160, "expected committed A/B blend: {committed_blend:?}");
        let held_blend = p_mid.capture_held(r.device(), r.queue()).unwrap();
        assert!(held_blend.document.is_none(), "blended capture must not claim pure document identity");

        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc_c.scene(), extent));
        let mut p_c = ViewportPresenter::for_renderer(&r, format);
        p_c.adopt_held(Some(held_blend.clone().with_crossfade_distinct(true)));
        pollster::block_on(p_c.prepare(&r)).unwrap();
        let (tex_c, target_c) = crate::create_target(r.device(), extent, format, "tab c");
        p_c.present(&r, &target_c, view, surround).unwrap();
        let c_start = <[u8; 4]>::try_from(&crate::layer_tests::page_bytes(&r, &tex_c)[..4]).unwrap();
        for (a, b) in c_start.iter().zip(committed_blend) {
            assert!(a.abs_diff(b) <= 2, "A->B->C must start from committed blend: got {c_start:?} want {committed_blend:?}");
        }
        now.store(2_200_000_000, Ordering::Release);
        p_c.present(&r, &target_c, view, surround).unwrap();
        assert_eq!(&crate::layer_tests::page_bytes(&r, &tex_c)[..4], &[0, 255, 0, 255]);
        assert!(p_c.held.is_none());

        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc_a.scene(), extent));
        now.store(3_000_000_000, Ordering::Release);
        let mut p_back = ViewportPresenter::for_renderer(&r, format);
        p_back.adopt_held(Some(held_blend.with_crossfade_distinct(true)));
        pollster::block_on(p_back.prepare(&r)).unwrap();
        let (tex_back, target_back) = crate::create_target(r.device(), extent, format, "tab a back");
        p_back.present(&r, &target_back, view, surround).unwrap();
        let back_start = <[u8; 4]>::try_from(&crate::layer_tests::page_bytes(&r, &tex_back)[..4]).unwrap();
        for (a, b) in back_start.iter().zip(committed_blend) {
            assert!(a.abs_diff(b) <= 2, "A->B->A must start from committed blend: got {back_start:?} want {committed_blend:?}");
        }
        now.store(3_075_000_000, Ordering::Release);
        p_back.present(&r, &target_back, view, surround).unwrap();
        let back_mid = <[u8; 4]>::try_from(&crate::layer_tests::page_bytes(&r, &tex_back)[..4]).unwrap();
        assert!(back_mid[0] > back_start[0] + 100 && back_mid[2] > 10 && back_mid[2] < back_start[2], "A->B->A mid-fade must blend smoothly back to A: {back_mid:?}");
        now.store(3_150_000_000, Ordering::Release);
        p_back.present(&r, &target_back, view, surround).unwrap();
        assert_eq!(&crate::layer_tests::page_bytes(&r, &tex_back)[..4], &[255, 0, 0, 255]);
        assert!(p_back.held.is_none());

        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc_b.scene(), extent));
        r.presentation.navigator = false;
        r.set_canvas_transition(layer_render::CanvasFade::WAITING_NAVIGATOR);
        now.store(4_000_000_000, Ordering::Release);
        let mut p_nav = ViewportPresenter::for_renderer(&r, format);
        p_nav.set_overviews(&r, &[placement]);
        p_nav.adopt_held(Some(held_a.clone().with_crossfade_distinct(true)));
        pollster::block_on(p_nav.prepare(&r)).unwrap();
        p_nav.present(&r, &target_b, view, surround).unwrap();
        let carried = p_nav.capture_held(r.device(), r.queue()).unwrap();
        assert!(
            carried.navigator.is_some(),
            "capture_into must carry A's embedded Navigator crop even when B has no navigator_bindings"
        );
        drop(carried);

        r.presentation.navigator = true;
        now.store(5_000_000_000, Ordering::Release);
        let mut p_rm = ViewportPresenter::for_renderer(&r, format);
        p_rm.set_reduced_motion(true);
        p_rm.adopt_held(Some(held_a.clone().with_crossfade_distinct(true)));
        pollster::block_on(p_rm.prepare(&r)).unwrap();
        r.presentation.showing = false;
        p_rm.present(&r, &target_b, view, surround).unwrap();
        assert_eq!(&crate::layer_tests::page_bytes(&r, &tex_b)[..4], &[255, 0, 0, 255], "reduced motion holds A while B is not showing");
        r.presentation.showing = true;
        p_rm.present(&r, &target_b, view, surround).unwrap();
        assert_eq!(&crate::layer_tests::page_bytes(&r, &tex_b)[..4], &[0, 0, 255, 255], "reduced motion cuts immediately once B shows");
        assert!(p_rm.held.is_none());

        now.store(6_000_000_000, Ordering::Release);
        let mut p_toggle = ViewportPresenter::for_renderer(&r, format);
        p_toggle.adopt_held(Some(held_a.with_crossfade_distinct(true)));
        pollster::block_on(p_toggle.prepare(&r)).unwrap();
        p_toggle.present(&r, &target_b, view, surround).unwrap();
        now.store(6_050_000_000, Ordering::Release);
        p_toggle.present(&r, &target_b, view, surround).unwrap();
        assert!(p_toggle.tab_switch_fading());
        assert!(p_toggle.set_reduced_motion(true));
        assert!(p_toggle.needs_present(&r, view, surround), "enabling reduced motion mid-fade must request final frame");
        p_toggle.present(&r, &target_b, view, surround).unwrap();
        assert_eq!(&crate::layer_tests::page_bytes(&r, &tex_b)[..4], &[0, 0, 255, 255]);
        assert!(p_toggle.held.is_none() && !p_toggle.tab_switch_fading());
        r.device.wait_queue().unwrap();
        assert_eq!(r.device.transient_display.used(), 0);
    }

    #[test]
    fn rejected_pan_and_resize_preserve_committed_capture_and_held_canvas() {
        use crate::layer_tests::placement::{paint_document, set_source};
        use std::sync::atomic::{AtomicU64, Ordering};

        let extent = [128u32, 64];
        let resized = [160u32, 64];
        let view = ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
        let panned = ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1., 0., 0., 1., -64., 0.] };
        let resized_view = ViewState { width_px: resized[0], height_px: resized[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
        let surround = [0., 0., 0., 1.];
        let format = wgpu::TextureFormat::Rgba8Unorm;

        let mut doc_a = paint_document(extent, "retarget-a");
        set_source(&mut doc_a, layer_core::color::source::rgba8_source(extent, |_, _| [255, 0, 0, 255]));
        let mut doc_b = paint_document(extent, "retarget-b-split");
        set_source(
            &mut doc_b,
            layer_core::color::source::rgba8_source(extent, |x, _| {
                if x < extent[0] / 2 { [0, 0, 255, 255] } else { [0, 255, 0, 255] }
            }),
        );
        let mut doc_c = paint_document(extent, "retarget-c");
        set_source(&mut doc_c, layer_core::color::source::rgba8_source(extent, |_, _| [255, 255, 0, 255]));

        let now = std::sync::Arc::new(AtomicU64::new(1_000_000_000));
        let clock = now.clone();
        let mut r = WgpuRasterizer::new_native_headless(doc_a.composition().color).unwrap();
        r.set_runtime_clock(std::sync::Arc::new(move || clock.load(Ordering::Acquire)));

        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc_a.scene(), extent));
        let mut p_a = ViewportPresenter::for_renderer(&r, format);
        pollster::block_on(p_a.prepare(&r)).unwrap();
        let (_tex_a, target_a) = crate::create_target(r.device(), extent, format, "retarget a");
        p_a.present(&r, &target_a, view, surround).unwrap();
        let held_a = p_a.capture_held(r.device(), r.queue()).unwrap();

        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc_b.scene(), extent));
        let pixel_at = |bytes: &[u8], width: u32, x: u32, y: u32| -> [u8; 4] {
            let idx = ((y * width + x) * 4) as usize;
            [bytes[idx], bytes[idx + 1], bytes[idx + 2], bytes[idx + 3]]
        };

        let mut p_pan = ViewportPresenter::for_renderer(&r, format);
        p_pan.adopt_held(Some(held_a.clone().with_crossfade_distinct(true)));
        pollster::block_on(p_pan.prepare(&r)).unwrap();
        let (tex_b, target_b) = crate::create_target(r.device(), extent, format, "retarget b");
        p_pan.present(&r, &target_b, view, surround).unwrap();
        now.store(1_050_000_000, Ordering::Release);
        p_pan.present(&r, &target_b, view, surround).unwrap();
        let committed_left = pixel_at(&crate::layer_tests::page_bytes(&r, &tex_b), extent[0], 16, 32);
        assert!(committed_left[2] > 160 && committed_left[1] < 5, "committed pan_0 left half must blend blue+red: {committed_left:?}");

        now.store(1_075_000_000, Ordering::Release);
        let mut rej_enc = r.device().create_command_encoder(&Default::default());
        p_pan.encode(&r, &mut rej_enc, &target_b, panned, surround).unwrap();
        r.submit_commands([rej_enc.finish()]);
        p_pan.commit_present(false);

        let captured_after_pan = p_pan.capture_held(r.device(), r.queue()).unwrap();
        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc_c.scene(), extent));
        let mut p_c = ViewportPresenter::for_renderer(&r, format);
        p_c.adopt_held(Some(captured_after_pan.with_crossfade_distinct(true)));
        pollster::block_on(p_c.prepare(&r)).unwrap();
        let (tex_c, target_c) = crate::create_target(r.device(), extent, format, "retarget c");
        p_c.present(&r, &target_c, view, surround).unwrap();
        let handoff_left = pixel_at(&crate::layer_tests::page_bytes(&r, &tex_c), extent[0], 16, 32);
        for (got, want) in handoff_left.iter().zip(committed_left) {
            assert!(
                got.abs_diff(want) <= 2,
                "capture after rejected submitted pan must match committed view (not unpresented green pan): got={handoff_left:?} want={committed_left:?}"
            );
        }

        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc_b.scene(), extent));
        now.store(2_000_000_000, Ordering::Release);
        let mut p_resize = ViewportPresenter::for_renderer(&r, format);
        p_resize.adopt_held(Some(held_a.with_crossfade_distinct(true)));
        pollster::block_on(p_resize.prepare(&r)).unwrap();
        p_resize.present(&r, &target_b, view, surround).unwrap();
        now.store(2_050_000_000, Ordering::Release);
        p_resize.present(&r, &target_b, view, surround).unwrap();

        let (_tex_big, target_big) = crate::create_target(r.device(), resized, format, "retarget resized");
        now.store(2_075_000_000, Ordering::Release);
        let mut resize_enc = r.device().create_command_encoder(&Default::default());
        p_resize.encode(&r, &mut resize_enc, &target_big, resized_view, surround).unwrap();
        r.submit_commands([resize_enc.finish()]);
        p_resize.commit_present(false);
        assert!(p_resize.held.is_some() && p_resize.tab_switch_fading(), "rejected resize must not retire held A");
        let captured_after_resize = p_resize.capture_held(r.device(), r.queue()).unwrap();
        assert!(captured_after_resize.document.is_none(), "capture after rejected resize must preserve committed A/B blend");
        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc_c.scene(), extent));
        let mut p_c2 = ViewportPresenter::for_renderer(&r, format);
        p_c2.adopt_held(Some(captured_after_resize.with_crossfade_distinct(true)));
        pollster::block_on(p_c2.prepare(&r)).unwrap();
        p_c2.present(&r, &target_c, view, surround).unwrap();
        let resize_handoff_left = pixel_at(&crate::layer_tests::page_bytes(&r, &tex_c), extent[0], 16, 32);
        for (got, want) in resize_handoff_left.iter().zip(committed_left) {
            assert!(
                got.abs_diff(want) <= 2,
                "capture after rejected resize must match committed blend: got={resize_handoff_left:?} want={committed_left:?}"
            );
        }
    }

    #[test]
    fn returning_to_a_after_b_first_frame_preserves_a_identity_and_shows_fresh_ink_immediately() {
        use crate::layer_tests::placement::{paint_document, set_source};
        use std::sync::atomic::{AtomicU64, Ordering};

        let extent = [64u32, 64];
        let view = ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
        let surround = [0., 0., 0., 1.];
        let format = wgpu::TextureFormat::Rgba8Unorm;

        let mut doc_a = paint_document(extent, "return-a");
        let doc_a_id = doc_a.scene().artwork().id;
        set_source(&mut doc_a, layer_core::color::source::rgba8_source(extent, |_, _| [255, 0, 0, 255]));
        let mut doc_b = paint_document(extent, "return-b");
        set_source(&mut doc_b, layer_core::color::source::rgba8_source(extent, |_, _| [0, 0, 255, 255]));

        let now = std::sync::Arc::new(AtomicU64::new(1_000_000_000));
        let clock = now.clone();
        let mut r = WgpuRasterizer::new_native_headless(doc_a.composition().color).unwrap();
        r.set_runtime_clock(std::sync::Arc::new(move || clock.load(Ordering::Acquire)));

        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc_a.scene(), extent));
        let mut p_a = ViewportPresenter::for_renderer(&r, format);
        p_a.set_surface_rotation(1);
        pollster::block_on(p_a.prepare(&r)).unwrap();
        let (_tex_a, target_a) = crate::create_target(r.device(), extent, format, "return a");
        p_a.present(&r, &target_a, view, surround).unwrap();
        let held_a = p_a.capture_held(r.device(), r.queue()).unwrap();
        assert_eq!(held_a.document, Some(doc_a_id));
        assert_eq!(held_a.quarter_turns, 1);

        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc_b.scene(), extent));
        let mut p_b = ViewportPresenter::for_renderer(&r, format);
        p_b.set_surface_rotation(1);
        p_b.adopt_held(Some(held_a.with_crossfade_distinct(true)));
        pollster::block_on(p_b.prepare(&r)).unwrap();
        let (tex_b, target_b) = crate::create_target(r.device(), extent, format, "return b");
        p_b.present(&r, &target_b, view, surround).unwrap();
        assert!(p_b.tab_switch_fading());
        assert_eq!(&crate::layer_tests::page_bytes(&r, &tex_b)[..4], &[255, 0, 0, 255]);

        let held_back = p_b.capture_held(r.device(), r.queue()).unwrap();
        assert_eq!(
            held_back.document,
            Some(doc_a_id),
            "capture at B first frame (weight 1.0 A) must preserve A document identity"
        );
        assert_eq!(held_back.quarter_turns, 1, "capture at weight 1.0 must preserve old rotation");

        set_source(&mut doc_a, layer_core::color::source::rgba8_source(extent, |_, _| [0, 255, 0, 255]));
        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc_a.scene(), extent));
        let mut p_a2 = ViewportPresenter::for_renderer(&r, format);
        p_a2.set_surface_rotation(1);
        p_a2.adopt_held(Some(held_back.with_crossfade_distinct(true)));
        pollster::block_on(p_a2.prepare(&r)).unwrap();
        let (tex_a2, target_a2) = crate::create_target(r.device(), extent, format, "return a2");
        p_a2.present(&r, &target_a2, view, surround).unwrap();
        assert_eq!(
            &crate::layer_tests::page_bytes(&r, &tex_a2)[..4],
            &[0, 255, 0, 255],
            "returning to A after B first frame must show fresh ink immediately instead of fading old A over it"
        );
        assert!(!p_a2.tab_switch_fading(), "returning to A at weight 1.0 must not arm a redundant fade");
        assert!(p_a2.held.is_none());
    }

    #[test]
    fn rejected_proof_and_hdr_toggles_preserve_committed_capture_blend() {
        use crate::layer_tests::placement::{paint_document, set_source};
        use layer_core::color::{
            ColorProfile, DocumentColor, ProofRecipe, RgbSpace, SampleDepth, hdr::SdrRendition,
            source::{SourceBuilder, SourceChannels, SourceInterpretation},
        };
        use std::sync::atomic::{AtomicU64, Ordering};

        let extent = [64u32, 64];
        let view = ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
        let surround = [0., 0., 0., 1.];
        let format = wgpu::TextureFormat::Rgba8Unorm;

        let p3_color = DocumentColor { space: RgbSpace::DisplayP3, depth: SampleDepth::F32 };
        let make_p3_doc = |label: &str, rgba: [u8; 4]| {
            let mut doc = paint_document(extent, label);
            let root = doc.artwork.root;
            doc.artwork.compositions.get_mut(root).unwrap().color = p3_color;
            let mut builder = SourceBuilder::new(
                extent,
                SourceInterpretation {
                    channels: SourceChannels::Rgba,
                    depth: SampleDepth::U8,
                    profile: ColorProfile::Builtin(RgbSpace::DisplayP3),
                    profile_assumed: false,
                },
                layer_core::ProjectLimits::default().asset_bytes as usize,
            )
            .unwrap();
            let row: Vec<u8> = (0..extent[0]).flat_map(|_| rgba).collect();
            for _ in 0..extent[1] {
                builder.push_row(&row).unwrap();
            }
            set_source(&mut doc, std::sync::Arc::new(builder.finish().unwrap()));
            doc
        };
        let doc_a = make_p3_doc("proof-a", [220, 0, 0, 255]);
        let doc_b = make_p3_doc("proof-b", [0, 255, 0, 255]);
        let doc_c = make_p3_doc("proof-c", [0, 0, 220, 255]);

        let now = std::sync::Arc::new(AtomicU64::new(1_000_000_000));
        let clock = now.clone();
        let mut r = WgpuRasterizer::new_native_headless(p3_color).unwrap();
        r.set_runtime_clock(std::sync::Arc::new(move || clock.load(Ordering::Acquire)));

        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc_a.scene(), extent));
        let mut p_a = ViewportPresenter::for_renderer(&r, format);
        pollster::block_on(p_a.prepare(&r)).unwrap();
        let (_tex_a, target_a) = crate::create_target(r.device(), extent, format, "proof a");
        p_a.present(&r, &target_a, view, surround).unwrap();
        let held_a = p_a.capture_held(r.device(), r.queue()).unwrap();

        let lut = std::sync::Arc::new(
            layer_color::ProofLut::build(
                RgbSpace::DisplayP3,
                &ProofRecipe::new("sRGB gamut".into(), ColorProfile::Builtin(RgbSpace::Srgb)),
                || false,
            )
            .unwrap(),
        );
        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc_b.scene(), extent));
        let mut p_ref_off = ViewportPresenter::for_renderer(&r, format);
        p_ref_off.adopt_held(Some(held_a.clone().with_crossfade_distinct(true)));
        pollster::block_on(p_ref_off.prepare(&r)).unwrap();
        let (tex_ref, target_ref) = crate::create_target(r.device(), extent, format, "proof ref");
        p_ref_off.present(&r, &target_ref, view, surround).unwrap();
        now.store(1_050_000_000, Ordering::Release);
        p_ref_off.present(&r, &target_ref, view, surround).unwrap();
        let unproofed_mid = <[u8; 4]>::try_from(&crate::layer_tests::page_bytes(&r, &tex_ref)[..4]).unwrap();

        now.store(2_000_000_000, Ordering::Release);
        let mut p_proof = ViewportPresenter::for_renderer(&r, format);
        p_proof.set_proof(&r, Some(lut.clone()), true, true).unwrap();
        p_proof.adopt_held(Some(held_a.clone().with_crossfade_distinct(true)));
        pollster::block_on(p_proof.prepare(&r)).unwrap();
        let (tex_b, target_b) = crate::create_target(r.device(), extent, format, "proof b");
        p_proof.present(&r, &target_b, view, surround).unwrap();
        now.store(2_050_000_000, Ordering::Release);
        p_proof.present(&r, &target_b, view, surround).unwrap();
        let proofed_mid = <[u8; 4]>::try_from(&crate::layer_tests::page_bytes(&r, &tex_b)[..4]).unwrap();
        assert!(
            proofed_mid.iter().zip(unproofed_mid).map(|(a, b)| a.abs_diff(b)).max().unwrap() >= 20,
            "proof+gamut must visibly change mid-fade B pixels: proofed={proofed_mid:?} unproofed={unproofed_mid:?}"
        );

        p_proof.set_proof(&r, Some(lut), false, false).unwrap();
        now.store(2_075_000_000, Ordering::Release);
        let mut rej_enc = r.device().create_command_encoder(&Default::default());
        p_proof.encode(&r, &mut rej_enc, &target_b, view, surround).unwrap();
        r.submit_commands([rej_enc.finish()]);
        p_proof.commit_present(false);

        let held_after_proof_reject = p_proof.capture_held(r.device(), r.queue()).unwrap();
        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc_c.scene(), extent));
        let mut p_c = ViewportPresenter::for_renderer(&r, format);
        p_c.adopt_held(Some(held_after_proof_reject.with_crossfade_distinct(true)));
        pollster::block_on(p_c.prepare(&r)).unwrap();
        let (tex_c, target_c) = crate::create_target(r.device(), extent, format, "proof c");
        p_c.present(&r, &target_c, view, surround).unwrap();
        let c_proof_start = <[u8; 4]>::try_from(&crate::layer_tests::page_bytes(&r, &tex_c)[..4]).unwrap();
        for (got, want) in c_proof_start.iter().zip(proofed_mid) {
            assert!(
                got.abs_diff(want) <= 2,
                "rejected proof toggle must not overwrite committed capture uniform: got={c_proof_start:?} want={proofed_mid:?} unproofed={unproofed_mid:?}"
            );
        }

        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc_b.scene(), extent));
        now.store(3_000_000_000, Ordering::Release);
        let mut p_hdr = ViewportPresenter::for_renderer(&r, format);
        p_hdr.set_hdr_view(&r, Some(SdrRendition { exposure: -3.0, ..Default::default() }), 1.0).unwrap();
        p_hdr.adopt_held(Some(held_a.with_crossfade_distinct(true)));
        pollster::block_on(p_hdr.prepare(&r)).unwrap();
        p_hdr.present(&r, &target_b, view, surround).unwrap();
        now.store(3_050_000_000, Ordering::Release);
        p_hdr.present(&r, &target_b, view, surround).unwrap();
        let hdr_mid = <[u8; 4]>::try_from(&crate::layer_tests::page_bytes(&r, &tex_b)[..4]).unwrap();
        assert!(
            hdr_mid.iter().zip(unproofed_mid).map(|(a, b)| a.abs_diff(b)).max().unwrap() >= 20,
            "HDR rendition must visibly darken mid-fade B: hdr={hdr_mid:?} default={unproofed_mid:?}"
        );

        p_hdr.set_hdr_view(&r, Some(SdrRendition { exposure: 2.0, ..Default::default() }), 1.0).unwrap();
        now.store(3_075_000_000, Ordering::Release);
        let mut rej_hdr = r.device().create_command_encoder(&Default::default());
        p_hdr.encode(&r, &mut rej_hdr, &target_b, view, surround).unwrap();
        r.submit_commands([rej_hdr.finish()]);
        p_hdr.commit_present(false);

        let held_after_hdr_reject = p_hdr.capture_held(r.device(), r.queue()).unwrap();
        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc_c.scene(), extent));
        let mut p_c2 = ViewportPresenter::for_renderer(&r, format);
        p_c2.adopt_held(Some(held_after_hdr_reject.with_crossfade_distinct(true)));
        pollster::block_on(p_c2.prepare(&r)).unwrap();
        p_c2.present(&r, &target_c, view, surround).unwrap();
        let c_hdr_start = <[u8; 4]>::try_from(&crate::layer_tests::page_bytes(&r, &tex_c)[..4]).unwrap();
        for (got, want) in c_hdr_start.iter().zip(hdr_mid) {
            assert!(
                got.abs_diff(want) <= 2,
                "rejected HDR toggle must not overwrite committed capture uniform: got={c_hdr_start:?} want={hdr_mid:?}"
            );
        }
    }

    #[test]
    fn rejected_overview_clear_preserves_committed_held_navigator_crop() {
        use crate::layer_tests::placement::{paint_document, set_source};
        use std::sync::atomic::{AtomicU64, Ordering};

        let extent = [64u32, 64];
        let view = ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
        let surround = [0., 0., 0., 1.];
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let placement = OverviewPlacement {
            bounds: [8., 8., 24., 24.],
            clip: None,
            work_area: [[0., 0.], [64., 0.], [64., 64.], [0., 64.]],
            outline_linear: [1.; 3],
            scale: 1.,
            opacity: 1.,
        };

        let mut doc_a = paint_document(extent, "nav-a");
        set_source(&mut doc_a, layer_core::color::source::rgba8_source(extent, |_, _| [255, 0, 0, 255]));
        let mut doc_b = paint_document(extent, "nav-b");
        set_source(&mut doc_b, layer_core::color::source::rgba8_source(extent, |_, _| [0, 0, 255, 255]));

        let now = std::sync::Arc::new(AtomicU64::new(1_000_000_000));
        let clock = now.clone();
        let mut r = WgpuRasterizer::new_native_headless(doc_a.composition().color).unwrap();
        r.set_runtime_clock(std::sync::Arc::new(move || clock.load(Ordering::Acquire)));

        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc_a.scene(), extent));
        let mut p_a = ViewportPresenter::for_renderer(&r, format);
        p_a.set_overviews(&r, &[placement]);
        pollster::block_on(p_a.prepare(&r)).unwrap();
        let (_tex_a, target_a) = crate::create_target(r.device(), extent, format, "nav a");
        p_a.present(&r, &target_a, view, surround).unwrap();
        let held_a = p_a.capture_held(r.device(), r.queue()).unwrap();
        assert!(held_a.navigator.is_some());

        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc_b.scene(), extent));
        r.presentation.navigator = false;
        r.set_canvas_transition(layer_render::CanvasFade::WAITING_NAVIGATOR);
        let mut p_b = ViewportPresenter::for_renderer(&r, format);
        p_b.set_overviews(&r, &[placement]);
        p_b.adopt_held(Some(held_a.with_crossfade_distinct(true)));
        pollster::block_on(p_b.prepare(&r)).unwrap();
        let (_tex_b, target_b) = crate::create_target(r.device(), extent, format, "nav b");
        p_b.present(&r, &target_b, view, surround).unwrap();

        p_b.set_overviews(&r, &[]);
        now.store(1_050_000_000, Ordering::Release);
        let mut rej_enc = r.device().create_command_encoder(&Default::default());
        p_b.encode(&r, &mut rej_enc, &target_b, view, surround).unwrap();
        r.submit_commands([rej_enc.finish()]);
        p_b.commit_present(false);

        let carried = p_b.capture_held(r.device(), r.queue()).unwrap();
        assert!(
            carried.navigator.is_some(),
            "rejected frame with cleared placements must preserve committed A navigator crop"
        );
        p_b.adopt_held(Some(carried.with_crossfade_distinct(true)));
        p_b.present(&r, &target_b, view, surround).unwrap();
        let after_commit_clear = p_b.capture_held(r.device(), r.queue()).unwrap();
        assert!(
            after_commit_clear.navigator.is_none(),
            "committed frame with cleared placements must drop navigator crop"
        );
    }

    #[test]
    fn set_surface_rotation_invalidates_retained_caches_and_rejects_mismatched_held() {
        use crate::layer_tests::placement::{paint_document, set_source};
        let extent = [64u32, 32];
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let surround = [0.1, 0.1, 0.1, 1.0];
        let view = ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
        let mut doc = paint_document(extent, "rot-cache");
        set_source(&mut doc, layer_core::color::source::rgba8_source(extent, |_, _| [200, 40, 40, 255]));
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc.scene(), extent));
        let mut presenter = ViewportPresenter::for_renderer(&r, format);
        pollster::block_on(presenter.prepare(&r)).unwrap();
        let (_tex, target) = crate::create_target(r.device(), extent, format, "rot target");
        presenter.present(&r, &target, view, surround).unwrap();
        presenter.set_committed_generation(1);
        assert!(presenter.history.valid());
        assert!(presenter.camera_data.is_some());
        presenter.set_surface_rotation(0);
        assert!(presenter.history.valid(), "unchanged surface rotation must not invalidate history");

        let held0 = presenter.capture_held(r.device(), r.queue()).unwrap();
        assert_eq!(held0.generation, 1);
        presenter.adopt_held(Some(held0.clone()));
        assert!(presenter.has_compatible_held(&r, extent, 0, 0));
        assert!(presenter.has_compatible_held(&r, extent, 0, 1));
        assert!(!presenter.has_compatible_held(&r, extent, 0, 2), "held frame at gen 1 must not satisfy bound 2 after 180 turn with q=0");
        assert!(!presenter.has_compatible_held(&r, [extent[1], extent[0]], 1, 0), "held frame at q=0 must not match mismatched q=1");
        assert!(!presenter.has_compatible_held(&r, extent, 2, 0), "held frame at q=0 must not match mismatched q=2");

        let mut doc_b = paint_document(extent, "rot-tab-b");
        set_source(&mut doc_b, layer_core::color::source::rgba8_source(extent, |_, _| [20, 60, 220, 255]));
        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc_b.scene(), extent));
        let mut p_b = ViewportPresenter::for_renderer(&r, format);
        pollster::block_on(p_b.prepare(&r)).unwrap();
        p_b.adopt_held(Some(held0.with_crossfade_distinct(true)));
        p_b.set_min_held_generation(2);
        let (tex_b, target_b) = crate::create_target(r.device(), extent, format, "rot tab b");
        p_b.present(&r, &target_b, view, surround).unwrap();
        p_b.set_committed_generation(2);
        let px = &crate::layer_tests::page_bytes(&r, &tex_b)[..4];
        assert!(px[2] > 180 && px[0] < 60, "tab switch after 180 turn at q=0 must not fade pre-turn red paper over blue doc: {px:?}");
        assert!(p_b.held.is_none(), "stale pre-turn held picture must be dropped on commit");

        presenter.set_surface_rotation(1);
        assert_eq!(presenter.quarter_turns(), 1);
        assert!(!presenter.history.valid(), "changing surface rotation must invalidate retained history");
        assert!(presenter.camera_data.is_none());
        assert!(presenter.fill_before.is_none());
        assert!(presenter.sharp_rail.is_none());
    }

    #[test]
    fn cursor_segment_scaling_preserves_segment_thickness() {
        let thin = CursorSegment { from: [10., 20.], to: [30., 20.], distance: 4., marker: 1., scale: 1. };
        let thick = CursorSegment { scale: 2.5, ..thin };
        assert_eq!(scale_cursor_segment(&thin, 1.).scale, 1.);
        assert_eq!(scale_cursor_segment(&thick, 1.).scale, 2.5);
        assert_eq!(scale_cursor_segment(&thin, 2.).scale, 2.);
        assert_eq!(scale_cursor_segment(&thick, 2.).scale, 5.);
    }
}
