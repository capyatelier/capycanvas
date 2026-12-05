use crate::bucket::BucketedExtent;
use crate::pacing::next_latch_slot;
use crate::platform::{BackdropSource, CompositorPlatform, GpuBackendFactory, LoopWaker, PopupAck};
use crate::state::{
    CompMsg, PendingFrameMeta, PendingPopupFeedback, PopupFrameSample, PopupSlot, SharedState,
    SharedTelemetry, TextureKey, TexturePoolSpec, UiMsg,
};
use crate::ui::{CtkApp, ResizeFallback};
use ctk::CompositorMotionState;
use ctk_render::{BackdropBinding, CompositorDriver, PassTarget, SurfaceColorSpace, UiRenderer};
use ctk_scene::{DamageTracker, PixelRect, Rect, SceneTransaction, TransformId};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;

const LATCH_WAKE_EPSILON_NS: u64 = 200_000;
const LATCH_PACED_SLACK_NS: u64 = 500_000;
const FAILED_ACQUIRE_BACKOFF_NS: u64 = 8_333_333;

#[derive(Default)]
struct PendingSceneDamage {
    full_redraw: bool,
    dirty_rects: Vec<Rect>,
}

impl PendingSceneDamage {
    fn mark_full(&mut self) {
        self.full_redraw = true;
        self.dirty_rects.clear();
    }

    fn add_rect(&mut self, rect: Rect) {
        if !self.full_redraw && !rect.is_empty() {
            self.dirty_rects.push(rect);
        }
    }

    fn merge_scene(&mut self, scene: &SceneTransaction) {
        if scene.full_redraw {
            self.mark_full();
        } else if !self.full_redraw {
            self.dirty_rects.extend_from_slice(&scene.dirty_rects);
        }
    }

    fn is_empty(&self) -> bool {
        !self.full_redraw && self.dirty_rects.is_empty()
    }

    fn apply_to(&self, working: &mut SceneTransaction) {
        if self.full_redraw || working.full_redraw {
            working.full_redraw = true;
            working.dirty_rects.clear();
        } else if !self.dirty_rects.is_empty() {
            working.dirty_rects.extend_from_slice(&self.dirty_rects);
        }
    }

    fn clear(&mut self) {
        self.full_redraw = false;
        self.dirty_rects.clear();
    }
}

#[derive(Default)]
struct LocalTransformOrder {
    last_seq: HashMap<TransformId, u64>,
}

impl LocalTransformOrder {
    fn accept(&mut self, id: TransformId, input_seq: u64) -> bool {
        if input_seq == 0 {
            return true;
        }
        let entry = self.last_seq.entry(id).or_insert(0);
        if input_seq < *entry {
            return false;
        }
        *entry = input_seq;
        true
    }

    fn clear(&mut self, id: TransformId) {
        self.last_seq.remove(&id);
    }

    fn clear_all(&mut self) {
        self.last_seq.clear();
    }
}

fn failed_acquire_backoff(
    submitted_slot_ns: u64,
    last_submitted_present_ns: &mut u64,
    now_ns: u64,
) -> Option<u64> {
    if submitted_slot_ns != 0 {
        *last_submitted_present_ns = submitted_slot_ns;
        None
    } else {
        Some(now_ns.saturating_add(FAILED_ACQUIRE_BACKOFF_NS))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SurfaceRole {
    MainWindow,
    Popup,
}

fn pick_present_mode(
    role: SurfaceRole,
    caps: &wgpu::SurfaceCapabilities,
) -> wgpu::PresentMode {
    let preferred = match role {
        SurfaceRole::MainWindow => [
            wgpu::PresentMode::Mailbox,
            wgpu::PresentMode::Fifo,
            wgpu::PresentMode::Immediate,
        ],
        SurfaceRole::Popup => [
            wgpu::PresentMode::Mailbox,
            wgpu::PresentMode::Fifo,
            wgpu::PresentMode::Immediate,
        ],
    };
    preferred
        .into_iter()
        .find(|mode| caps.present_modes.contains(mode))
        .unwrap_or(caps.present_modes[0])
}

enum CompositorTarget {
    Surface(wgpu::Surface<'static>),
    Offscreen {
        format: wgpu::TextureFormat,
        texture: Option<wgpu::Texture>,
    },
}

enum AcquiredCompositorFrame {
    Surface(wgpu::SurfaceTexture),
    Offscreen(wgpu::Texture),
}

impl AcquiredCompositorFrame {
    fn texture(&self) -> &wgpu::Texture {
        match self {
            Self::Surface(frame) => &frame.texture,
            Self::Offscreen(texture) => texture,
        }
    }

    fn buffer_age(&self) -> u32 {
        match self {
            Self::Surface(frame) => frame.buffer_age(),
            Self::Offscreen(_) => 1,
        }
    }

    fn present(
        self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        platform: &dyn CompositorPlatform,
        slot: Option<PopupSlot>,
        physical_extent: [u32; 2],
        damage: &[wgpu::SurfaceDamageRect],
    ) {
        match self {
            Self::Surface(frame) => queue.present_with_damage(frame, damage),
            Self::Offscreen(texture) => {
                platform.on_offscreen_present(device, queue, slot, &texture, physical_extent, damage);
            }
        }
    }
}

impl CompositorTarget {
    fn configure(&mut self, device: &wgpu::Device, config: &wgpu::SurfaceConfiguration) {
        match self {
            Self::Surface(surface) => surface.configure(device, config),
            Self::Offscreen { format, texture } => {
                *texture = Some(device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("ui offscreen target"),
                    size: wgpu::Extent3d {
                        width: config.width.max(1),
                        height: config.height.max(1),
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: *format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                    view_formats: &[],
                }));
            }
        }
    }

    fn acquire(
        &mut self,
        device: &wgpu::Device,
        make_config: impl Fn() -> wgpu::SurfaceConfiguration,
        on_reconfigure: impl FnOnce(),
    ) -> Option<AcquiredCompositorFrame> {
        match self {
            Self::Surface(surface) => match surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(frame)
                | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                    Some(AcquiredCompositorFrame::Surface(frame))
                }
                wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Outdated => {
                    surface.configure(device, &make_config());
                    on_reconfigure();
                    match surface.get_current_texture() {
                        wgpu::CurrentSurfaceTexture::Success(frame)
                        | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                            Some(AcquiredCompositorFrame::Surface(frame))
                        }
                        _ => None,
                    }
                }
                _ => None,
            },
            Self::Offscreen { texture, .. } => {
                texture.clone().map(AcquiredCompositorFrame::Offscreen)
            }
        }
    }
}

pub struct PendingPopupConfigure {
    pub serial: u32,
    pub ack: Box<dyn PopupAck>,
    pub logical_size: [u32; 2],
    pub scale: f64,
    pub opened_input_ns: u64,
}

pub struct PreparedPopupRender {
    pub generation: u64,
    pub scene: Arc<SceneTransaction>,
    pub configure: Option<PendingPopupConfigure>,
    pub(crate) extent: BucketedExtent,
    pub needs_reconfig: bool,
    pub opened_input_ns: u64,
}

impl PreparedPopupRender {
    pub fn logical_size(&self) -> [u32; 2] {
        self.extent.logical
    }

    pub fn physical_size(&self) -> [u32; 2] {
        self.extent.physical
    }
}

pub struct PopupSlotTracker {
    current_extent: Option<BucketedExtent>,
    configured_gen: u64,
    pending_configure: Option<PendingPopupConfigure>,
    active_logical: [u32; 2],
    active_scale: f64,
    scene_gen: u64,
    scene: Option<Arc<SceneTransaction>>,
    opened_input_ns: u64,
    closed_gen: u64,
    dirty: bool,
}

impl Default for PopupSlotTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl PopupSlotTracker {
    pub fn new() -> Self {
        Self {
            current_extent: None,
            configured_gen: 0,
            pending_configure: None,
            active_logical: [196, 120],
            active_scale: 1.0,
            scene_gen: 0,
            scene: None,
            opened_input_ns: 0,
            closed_gen: 0,
            dirty: false,
        }
    }

    pub fn on_scene(&mut self, generation: u64, scene: Arc<SceneTransaction>, opened_input_ns: u64) {
        if generation > self.closed_gen && generation >= self.scene_gen {
            self.scene_gen = generation;
            self.scene = Some(scene);
            self.opened_input_ns = self.opened_input_ns.max(opened_input_ns);
            self.dirty = true;
        }
    }

    pub fn on_configure(&mut self, generation: u64, configure: PendingPopupConfigure) {
        if generation > self.closed_gen && generation >= self.configured_gen {
            self.configured_gen = generation;
            self.pending_configure = Some(configure);
            self.dirty = true;
        }
    }

    pub fn on_close(&mut self, generation: u64) {
        self.closed_gen = self.closed_gen.max(generation);
        let clear_configure = self.configured_gen <= self.closed_gen;
        if clear_configure {
            self.pending_configure = None;
            self.current_extent = None;
        }
        let clear_scene = self.scene_gen <= self.closed_gen;
        if clear_scene {
            self.scene = None;
        }
        if clear_configure || clear_scene {
            self.dirty = false;
        }
    }

    pub fn ready_to_render(&self) -> bool {
        self.dirty
            && self.configured_gen > self.closed_gen
            && self.configured_gen == self.scene_gen
            && self.scene.is_some()
    }

    pub fn prepare_render(&mut self) -> Option<PreparedPopupRender> {
        if !self.ready_to_render() {
            return None;
        }
        let scene = Arc::clone(self.scene.as_ref()?);
        let configure = self.pending_configure.take();
        if let Some(cfg) = &configure {
            self.active_logical = cfg.logical_size;
            self.active_scale = cfg.scale;
            self.opened_input_ns = self.opened_input_ns.max(cfg.opened_input_ns);
        }
        let extent = BucketedExtent::from_logical_sticky(
            self.active_logical,
            self.active_scale,
            self.current_extent,
            false,
        );
        let needs_reconfig = extent.needs_reconfigure(self.current_extent);
        Some(PreparedPopupRender {
            generation: self.configured_gen,
            scene,
            configure,
            extent,
            needs_reconfig,
            opened_input_ns: self.opened_input_ns,
        })
    }

    pub fn finish_render(&mut self, prepared: &PreparedPopupRender) {
        self.current_extent = Some(prepared.extent);
        self.dirty = false;
    }

    pub fn scene_gen(&self) -> u64 {
        self.scene_gen
    }

    pub fn configured_gen(&self) -> u64 {
        self.configured_gen
    }

    pub fn closed_gen(&self) -> u64 {
        self.closed_gen
    }

    pub fn has_scene(&self) -> bool {
        self.scene.is_some()
    }

    pub fn has_pending_configure(&self) -> bool {
        self.pending_configure.is_some()
    }

    pub fn has_extent(&self) -> bool {
        self.current_extent.is_some()
    }
}

struct PooledPopupState {
    slot: PopupSlot,
    target: CompositorTarget,
    format: wgpu::TextureFormat,
    alpha_mode: wgpu::CompositeAlphaMode,
    present_mode: wgpu::PresentMode,
    tracker: PopupSlotTracker,
}

impl PooledPopupState {
    fn new(
        instance: &wgpu::Instance,
        adapter: &wgpu::Adapter,
        platform: &dyn CompositorPlatform,
        slot: PopupSlot,
    ) -> Result<Self, String> {
        let (target, format, alpha_mode, present_mode) =
            if let Some(format) = platform.offscreen_format() {
                (
                    CompositorTarget::Offscreen {
                        format,
                        texture: None,
                    },
                    format,
                    wgpu::CompositeAlphaMode::PreMultiplied,
                    wgpu::PresentMode::Mailbox,
                )
            } else {
                let wgpu_surface = platform.create_popup_surface(instance, slot)?;
                configure_hal_ui_surface(&wgpu_surface);
                let caps = wgpu_surface.get_capabilities(adapter);
                let format = pick_surface_format(&caps);
                let alpha_mode = pick_alpha_mode(&caps);
                let present_mode = pick_present_mode(SurfaceRole::Popup, &caps);
                (
                    CompositorTarget::Surface(wgpu_surface),
                    format,
                    alpha_mode,
                    present_mode,
                )
            };
        Ok(Self {
            slot,
            target,
            format,
            alpha_mode,
            present_mode,
            tracker: PopupSlotTracker::new(),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn render_if_ready<S: Send + Sync + 'static>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &mut UiRenderer,
        platform: &dyn CompositorPlatform,
        shared: &SharedState<S>,
    ) {
        let Some(prepared) = self.tracker.prepare_render() else {
            return;
        };
        let extent = prepared.extent;
        let make_config = || wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: self.format,
            color_space: wgpu::SurfaceColorSpace::Srgb,
            width: extent.swapchain[0],
            height: extent.swapchain[1],
            present_mode: self.present_mode,
            desired_maximum_frame_latency: 2,
            alpha_mode: self.alpha_mode,
            view_formats: vec![self.format],
        };
        if prepared.needs_reconfig {
            self.target.configure(device, &make_config());
        }
        let Some(frame) = self.target.acquire(device, make_config, || {}) else {
            return;
        };
        let target_view = frame
            .texture()
            .create_view(&wgpu::TextureViewDescriptor::default());
        let redraw = [PixelRect::full(extent.swapchain)];
        let _ = renderer.prepare_scene(device, queue, &prepared.scene, extent.swapchain, None, None);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ui popup encoder"),
        });
        let _ = renderer.encode_pass(
            device,
            &mut encoder,
            PassTarget {
                view: &target_view,
                redraw_rects: &redraw,
                is_full: true,
            },
            None,
            None,
        );
        queue.submit(std::iter::once(encoder.finish()));

        platform.set_popup_viewport(
            self.slot,
            extent.viewport_source(),
            extent.viewport_destination(),
        );
        if let Some(cfg) = &prepared.configure {
            cfg.ack.ack(cfg.serial, cfg.logical_size);
        }
        let now_ns = shared.now_ns();
        register_popup_presentation_feedback(
            &shared.telemetry,
            platform,
            PendingPopupFeedback {
                slot: self.slot,
                generation: prepared.generation,
                opened_input_ns: prepared.opened_input_ns,
                presented_fallback_ns: now_ns,
            },
        );
        let damage = [wgpu::SurfaceDamageRect {
            x: 0,
            y: 0,
            width: extent.physical[0],
            height: extent.physical[1],
        }];
        platform.flush();
        drop(target_view);
        frame.present(
            device,
            queue,
            platform,
            Some(self.slot),
            extent.physical,
            &damage,
        );
        platform.flush();

        self.tracker.finish_render(&prepared);
        match self.slot {
            PopupSlot::Menu => shared
                .telemetry
                .menu_popup_mapped
                .store(true, Ordering::Release),
            PopupSlot::Tooltip => shared
                .telemetry
                .tooltip_popup_mapped
                .store(true, Ordering::Release),
        }
    }
}

struct LruTextureSlot {
    key: (u32, u64, u64),
    _texture: wgpu::Texture,
    last_used: u64,
}

struct LruTexturePool {
    slots: Vec<Option<LruTextureSlot>>,
    key_to_slot: HashMap<(u32, u64, u64), usize>,
    use_seq: u64,
}

impl LruTexturePool {
    fn new(capacity: usize) -> Self {
        Self {
            slots: (0..capacity.max(1)).map(|_| None).collect(),
            key_to_slot: HashMap::new(),
            use_seq: 0,
        }
    }

    fn insert(
        &mut self,
        key: (u32, u64, u64),
        base_texture_id: u64,
        texture: wgpu::Texture,
    ) -> u64 {
        self.use_seq = self.use_seq.wrapping_add(1);
        let slot = if let Some(&existing) = self.key_to_slot.get(&key) {
            existing
        } else if let Some(free) = self.slots.iter().position(Option::is_none) {
            free
        } else {
            let lru = self
                .slots
                .iter()
                .enumerate()
                .min_by_key(|(_, entry)| entry.as_ref().map_or(0, |s| s.last_used))
                .map(|(idx, _)| idx)
                .unwrap_or(0);
            if let Some(evicted) = &self.slots[lru] {
                self.key_to_slot.remove(&evicted.key);
            }
            lru
        };
        self.slots[slot] = Some(LruTextureSlot {
            key,
            _texture: texture,
            last_used: self.use_seq,
        });
        self.key_to_slot.insert(key, slot);
        base_texture_id + slot as u64
    }
}

fn upload_requires_direct_redraw(pool: TexturePoolSpec, already_registered: bool) -> bool {
    matches!(pool, TexturePoolSpec::Direct { .. }) && already_registered
}

#[derive(Default)]
struct TexturePoolManager {
    direct: HashMap<u64, wgpu::Texture>,
    lru_pools: HashMap<u32, LruTexturePool>,
}

impl TexturePoolManager {
    #[allow(clippy::too_many_arguments)]
    fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &mut UiRenderer,
        key: TextureKey,
        pool: TexturePoolSpec,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Option<(u64, bool)> {
        if width == 0 || height == 0 || rgba.len() < (width * height * 4) as usize {
            return None;
        }
        let tex = upload_rgba_texture(device, queue, "ctk uploaded texture", width, height, rgba);
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        let (texture_id, redraw_direct) = match pool {
            TexturePoolSpec::Direct { texture_id } => {
                renderer.register_texture(device, texture_id, &view);
                let existed = self.direct.insert(texture_id, tex).is_some();
                (texture_id, upload_requires_direct_redraw(pool, existed))
            }
            TexturePoolSpec::LruPool {
                pool_id,
                base_texture_id,
                capacity,
            } => {
                let lru = self
                    .lru_pools
                    .entry(pool_id)
                    .or_insert_with(|| LruTexturePool::new(capacity));
                let tid = lru.insert((key.namespace, key.id, key.sub_id), base_texture_id, tex);
                renderer.register_texture(device, tid, &view);
                (tid, upload_requires_direct_redraw(pool, true))
            }
        };
        Some((texture_id, redraw_direct))
    }
}

pub fn upload_rgba_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> wgpu::Texture {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &rgba[..(width * height * 4) as usize],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    tex
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_compositor_thread<App: CtkApp>(
    platform: Box<dyn CompositorPlatform>,
    gpu_factory: Arc<dyn GpuBackendFactory>,
    thread_cpu_ms: Arc<dyn Fn() -> f64 + Send + Sync>,
    waker: Arc<dyn LoopWaker>,
    shared: Arc<SharedState<App::Snapshot>>,
    ui_tx: mpsc::Sender<UiMsg<App::Snapshot, App::Query>>,
    rx: mpsc::Receiver<CompMsg>,
    resize_fallback: ResizeFallback<App::Snapshot>,
) -> JoinHandle<()> {
    std::thread::Builder::new()
        .name("ctk-comp".into())
        .spawn(move || {
            if let Err(err) = run_compositor::<App>(
                platform,
                gpu_factory,
                thread_cpu_ms,
                waker,
                shared,
                ui_tx,
                rx,
                resize_fallback,
            ) {
                eprintln!("ctk-comp error: {err}");
            }
        })
        .expect("spawn ctk-comp thread")
}

fn configure_hal_ui_surface(surface: &wgpu::Surface<'_>) {
    unsafe {
        if let Some(hal_surface) = surface.as_hal::<wgpu::hal::api::Vulkan>() {
            hal_surface.set_retain_contents(true);
            hal_surface.set_use_present_queue(true);
        }
    }
}

fn pick_surface_format(caps: &wgpu::SurfaceCapabilities) -> wgpu::TextureFormat {
    for candidate in [
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        wgpu::TextureFormat::Rgba8UnormSrgb,
    ] {
        if caps.formats.contains(&candidate) {
            return candidate;
        }
    }
    caps.formats[0]
}

fn pick_alpha_mode(caps: &wgpu::SurfaceCapabilities) -> wgpu::CompositeAlphaMode {
    if caps
        .alpha_modes
        .contains(&wgpu::CompositeAlphaMode::PreMultiplied)
    {
        wgpu::CompositeAlphaMode::PreMultiplied
    } else {
        caps.alpha_modes[0]
    }
}

#[allow(clippy::too_many_arguments)]
fn run_compositor<App: CtkApp>(
    platform: Box<dyn CompositorPlatform>,
    gpu_factory: Arc<dyn GpuBackendFactory>,
    thread_cpu_ms: Arc<dyn Fn() -> f64 + Send + Sync>,
    waker: Arc<dyn LoopWaker>,
    shared: Arc<SharedState<App::Snapshot>>,
    ui_tx: mpsc::Sender<UiMsg<App::Snapshot, App::Query>>,
    rx: mpsc::Receiver<CompMsg>,
    mut resize_fallback: ResizeFallback<App::Snapshot>,
) -> Result<(), String> {
    let instance = gpu_factory.create_instance();
    let (gpu, mut main_target, format, alpha_mode, present_mode) =
        if let Some(offscreen_format) = platform.offscreen_format() {
            let gpu = gpu_factory.create_headless(&instance)?;
            (
                gpu,
                CompositorTarget::Offscreen {
                    format: offscreen_format,
                    texture: None,
                },
                offscreen_format,
                wgpu::CompositeAlphaMode::PreMultiplied,
                wgpu::PresentMode::Mailbox,
            )
        } else {
            let wgpu_surface = platform.create_main_surface(&instance)?;
            configure_hal_ui_surface(&wgpu_surface);
            let gpu = gpu_factory.create_for_surface(&instance, &wgpu_surface)?;
            let caps = wgpu_surface.get_capabilities(&gpu.adapter);
            let format = pick_surface_format(&caps);
            let alpha_mode = pick_alpha_mode(&caps);
            let present_mode = pick_present_mode(SurfaceRole::MainWindow, &caps);
            (
                gpu,
                CompositorTarget::Surface(wgpu_surface),
                format,
                alpha_mode,
                present_mode,
            )
        };
    let device = gpu.device;
    let queue = gpu.queue;
    let adapter = gpu.adapter;

    let mut ui_renderer = UiRenderer::new(&device, &queue, format, SurfaceColorSpace::Srgb, None);
    let mut font_epoch = 0u64;
    let resident_fonts = ctk::style::text_measure::shared_resident_fonts();
    if resident_fonts.is_ready() {
        let (font_cx, ep, _) = resident_fonts.snapshot_font_context();
        ui_renderer.set_font_context(font_cx);
        font_epoch = ep;
    }
    let app_textures = App::register_render_nodes(&device, &queue, &mut ui_renderer, &ui_tx);
    ui_renderer.prewarm_pipelines(&device);
    let mut driver = CompositorDriver::new(&device, &queue, ui_renderer);

    let mut menu_popup =
        PooledPopupState::new(&instance, &adapter, platform.as_ref(), PopupSlot::Menu)?;
    let mut tooltip_popup =
        PooledPopupState::new(&instance, &adapter, platform.as_ref(), PopupSlot::Tooltip)?;

    let mut current_extent: Option<BucketedExtent> = None;
    let mut latest_scene: Option<Arc<SceneTransaction>> = None;
    let mut latest_hit_regions: Option<Arc<ctk_scene::HitTestRegions>> = None;
    let mut frame_scene: Option<SceneTransaction> = None;
    let mut current_scene_seq = 0u64;
    let mut last_presented_scene_seq = 0u64;
    let mut fallback_scene_active = false;
    let mut motion = CompositorMotionState::new();
    let mut transform_order = LocalTransformOrder::default();
    let mut was_animating = false;
    let mut animating = false;
    let mut pending_configure: Option<(u32, [u32; 2], f64, bool, u64)> = None;
    let mut dirty = false;
    let mut scene_replaced = false;
    let mut latest_scene_presented = true;
    let mut pending_damage = PendingSceneDamage::default();
    let mut dirty_input_ns = 0u64;
    let mut latest_ui_build_ns = 0u64;
    let mut frame_callback_inflight = false;
    let mut has_presented_once = false;
    let mut backdrop_source: Option<Arc<dyn BackdropSource>> = None;
    let mut texture_pools = TexturePoolManager::default();
    let mut last_submitted_present_ns = 0u64;

    loop {
        let mut shutdown = false;
        let mut disconnected = false;
        let mut parent_commit_only = false;

        let mut process = |msg: CompMsg| match msg {
            CompMsg::Configure {
                serial,
                logical_size,
                scale,
                resizing,
                input_ns,
            } => {
                pending_configure = Some((serial, logical_size, scale, resizing, input_ns));
                dirty = true;
                dirty_input_ns = dirty_input_ns.max(input_ns);
            }
            CompMsg::Scene {
                scene_seq,
                scene,
                hit_regions,
                motion: next_motion,
                animating: next_animating,
                input_ns,
                ui_build_ns,
            } => {
                if !latest_scene_presented
                    && let Some(prev) = latest_scene.as_deref()
                {
                    pending_damage.merge_scene(prev);
                }
                latest_scene = Some(scene);
                latest_hit_regions = Some(hit_regions);
                latest_scene_presented = false;
                current_scene_seq = scene_seq;
                fallback_scene_active = false;
                motion.clear_all_local_offsets();
                transform_order.clear_all();
                motion.last_bounds.clear();
                motion.sync_from(&next_motion);
                animating = next_animating;
                dirty = true;
                scene_replaced = true;
                dirty_input_ns = dirty_input_ns.max(input_ns);
                latest_ui_build_ns = latest_ui_build_ns.saturating_add(ui_build_ns);
            }
            CompMsg::LocalTransform {
                scene_seq,
                id,
                offset,
                input_ns,
                input_seq,
            } => {
                if !fallback_scene_active
                    && (scene_seq == 0 || scene_seq == current_scene_seq)
                    && transform_order.accept(id, input_seq)
                {
                    motion.set_local_offset(id, offset);
                    dirty = true;
                    dirty_input_ns = dirty_input_ns.max(input_ns);
                }
            }
            CompMsg::ClearLocalTransform { scene_seq, id } => {
                if !fallback_scene_active && (scene_seq == 0 || scene_seq == current_scene_seq) {
                    motion.clear_local_offset(id);
                    transform_order.clear(id);
                    if let Some(prev_bounds) = motion.last_bounds.remove(&id) {
                        pending_damage.add_rect(prev_bounds);
                    }
                    dirty = true;
                    scene_replaced = true;
                }
            }
            CompMsg::UploadTexture {
                key,
                pool,
                width,
                height,
                rgba,
            } => {
                if let Some((texture_id, redraw_direct)) = texture_pools.upload(
                    &device,
                    &queue,
                    &mut driver.renderer,
                    key,
                    pool,
                    width,
                    height,
                    &rgba,
                ) {
                    let _ = ui_tx.send(UiMsg::TextureReady { key, texture_id });
                    if redraw_direct {
                        pending_damage.mark_full();
                        dirty = true;
                    }
                }
            }
            CompMsg::StartScrollFling(fling) => {
                motion.start_scroll_fling(fling);
                dirty = true;
            }
            CompMsg::CancelScrollFling(key) => {
                motion.cancel_scroll_fling(key);
                dirty = true;
            }
            CompMsg::FrameCallbackDone => {
                frame_callback_inflight = false;
                if motion.is_active() {
                    dirty = true;
                }
                if animating {
                    let _ = ui_tx.send(UiMsg::AnimationTick);
                }
            }
            CompMsg::ParentCommitOnly => {
                parent_commit_only = true;
            }
            CompMsg::SetBackdropSource(source) => {
                backdrop_source = Some(source);
            }
            CompMsg::PopupScene {
                slot,
                generation,
                scene,
                opened_input_ns,
            } => {
                let target = match slot {
                    PopupSlot::Menu => &mut menu_popup,
                    PopupSlot::Tooltip => &mut tooltip_popup,
                };
                target.tracker.on_scene(generation, scene, opened_input_ns);
            }
            CompMsg::PopupConfigure {
                slot,
                generation,
                serial,
                ack,
                logical_size,
                scale,
                opened_input_ns,
            } => {
                let target = match slot {
                    PopupSlot::Menu => &mut menu_popup,
                    PopupSlot::Tooltip => &mut tooltip_popup,
                };
                target.tracker.on_configure(
                    generation,
                    PendingPopupConfigure {
                        serial,
                        ack,
                        logical_size,
                        scale,
                        opened_input_ns,
                    },
                );
            }
            CompMsg::PopupClose { slot, generation } => {
                let target = match slot {
                    PopupSlot::Menu => &mut menu_popup,
                    PopupSlot::Tooltip => &mut tooltip_popup,
                };
                target.tracker.on_close(generation);
            }
            CompMsg::Shutdown => {
                shutdown = true;
            }
        };

        loop {
            match rx.try_recv() {
                Ok(msg) => process(msg),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if shutdown || disconnected {
            break;
        }

        let cur_font_epoch = resident_fonts.epoch();
        if cur_font_epoch != font_epoch && resident_fonts.is_ready() {
            let (font_cx, ep, _) = resident_fonts.snapshot_font_context();
            driver.renderer.set_font_context(font_cx);
            font_epoch = ep;
            pending_damage.mark_full();
            dirty = true;
        }
        menu_popup.render_if_ready(
            &device,
            &queue,
            &mut driver.renderer,
            platform.as_ref(),
            &shared,
        );
        tooltip_popup.render_if_ready(
            &device,
            &queue,
            &mut driver.renderer,
            platform.as_ref(),
            &shared,
        );

        let now_ns = shared.now_ns();
        let mut submitted_slot_ns = 0u64;
        let mut target_present_ns = 0u64;
        let mut wait_deadline_ns: Option<u64> = None;

        let can_present_now = if !has_presented_once {
            pending_configure.is_some()
        } else if pending_configure.is_some() {
            true
        } else if dirty || motion.is_active() {
            if let Some(period_ns) = shared.compositor.ui_clock.refresh() {
                let lead_ns = shared.compositor.ui_latch.lock().unwrap().effective_lead(period_ns);
                if let Some((slot_present, latch_at)) = next_latch_slot(
                    shared.compositor.ui_clock.as_ref(),
                    now_ns,
                    last_submitted_present_ns,
                    lead_ns,
                ) {
                    if now_ns.saturating_add(LATCH_WAKE_EPSILON_NS) >= latch_at {
                        submitted_slot_ns = slot_present;
                        if now_ns <= latch_at.saturating_add(LATCH_PACED_SLACK_NS) {
                            target_present_ns = slot_present;
                        }
                        true
                    } else {
                        wait_deadline_ns = Some(latch_at);
                        false
                    }
                } else {
                    dirty && !frame_callback_inflight
                }
            } else {
                dirty && !frame_callback_inflight
            }
        } else {
            false
        };

        if !can_present_now {
            if parent_commit_only && has_presented_once {
                platform.commit_main_only();
            }
            waker.wait_until(wait_deadline_ns);
            continue;
        }

        let frame_start_ns = shared.now_ns();
        let cpu_before = thread_cpu_ms();

        let (logical_size, scale, configure_serial, force_full, is_resizing) =
            if let Some((serial, sz, sc, resizing, cfg_input)) = pending_configure.take() {
                dirty_input_ns = dirty_input_ns.max(cfg_input);
                let size_changed = current_extent.is_none_or(|prev| {
                    prev.logical != sz
                        || prev.physical != BucketedExtent::from_logical(sz, sc).physical
                });
                (sz, sc, Some(serial), size_changed, resizing)
            } else if let Some(ext) = current_extent {
                let layout = shared.shell.layout.load();
                (ext.logical, layout.scale, None, false, false)
            } else {
                continue;
            };

        let extent = BucketedExtent::from_logical_sticky(
            logical_size,
            scale,
            current_extent,
            !is_resizing && configure_serial == Some(0),
        );
        let needs_reconfig = extent.needs_reconfigure(current_extent);
        let make_config = || wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: wgpu::SurfaceColorSpace::Srgb,
            width: extent.swapchain[0],
            height: extent.swapchain[1],
            present_mode,
            desired_maximum_frame_latency: 2,
            alpha_mode,
            view_formats: vec![format],
        };
        if needs_reconfig {
            main_target.configure(&device, &make_config());
            driver.damage.clear();
            pending_damage.mark_full();
            shared
                .telemetry
                .swapchain_reconfigures
                .fetch_add(1, Ordering::AcqRel);
        }
        if force_full {
            pending_damage.mark_full();
        }

        let scene_matches = latest_scene.as_ref().is_some_and(|s| {
            (s.display_list.viewport.width - extent.logical[0] as f32).abs() < 0.5
                && (s.display_list.viewport.height - extent.logical[1] as f32).abs() < 0.5
                && (s.display_list.scale - scale as f32).abs() < 0.01
        });
        if !scene_matches {
            let snap_guard = shared.model.snapshot.load_full();
            let fallback_start = std::time::Instant::now();
            let chrome = shared.shell.layout.load().window_chrome();
            let mut scene = resize_fallback(
                extent.logical,
                scale,
                chrome,
                (*snap_guard).clone(),
                frame_start_ns,
            );
            latest_ui_build_ns = latest_ui_build_ns.saturating_add(
                fallback_start.elapsed().as_nanos().min(u64::MAX as u128) as u64,
            );
            scene.full_redraw = true;
            pending_damage.mark_full();
            let fb_hits = Arc::new(std::mem::take(&mut scene.hit_regions));
            latest_scene = Some(Arc::new(scene));
            latest_hit_regions = Some(fb_hits);
            latest_scene_presented = false;
            fallback_scene_active = true;
            motion.clear_all_local_offsets();
            transform_order.clear_all();
            motion.last_bounds.clear();
            scene_replaced = true;
        }

        let Some(base_scene) = latest_scene.as_deref() else {
            continue;
        };

        let animations_active_before = motion.is_active();
        let motion_active_before = animations_active_before || !motion.local_offsets.is_empty();
        let active_scene: &SceneTransaction = if motion_active_before || !pending_damage.is_empty() {
            let working = match frame_scene.as_mut() {
                Some(existing) => {
                    existing.copy_from(base_scene);
                    existing
                }
                None => frame_scene.insert(base_scene.clone()),
            };
            pending_damage.apply_to(working);
            if motion_active_before {
                let step = motion.apply_and_step(frame_start_ns, working);
                if !working.full_redraw && !scene_replaced && !step.dirty_rects.is_empty() {
                    working.dirty_rects = step.dirty_rects;
                    working.full_redraw = false;
                } else if !working.full_redraw && !step.dirty_rects.is_empty() {
                    working.dirty_rects.extend_from_slice(&step.dirty_rects);
                }
                for (key, offset_y) in step.scroll_updates {
                    let _ = ui_tx.send(UiMsg::ScrollSync { key, offset_y });
                }
                if (was_animating || animations_active_before) && !step.any_active {
                    let _ = ui_tx.send(UiMsg::CompositorSettled {
                        scene_seq: current_scene_seq,
                    });
                }
                was_animating = step.any_active;
            } else if was_animating {
                was_animating = false;
                let _ = ui_tx.send(UiMsg::CompositorSettled {
                    scene_seq: current_scene_seq,
                });
            }
            working
        } else {
            if was_animating {
                was_animating = false;
                let _ = ui_tx.send(UiMsg::CompositorSettled {
                    scene_seq: current_scene_seq,
                });
            }
            base_scene
        };

        if !scene_needs_present(
            has_presented_once,
            needs_reconfig,
            force_full,
            configure_serial.is_some(),
            motion_active_before,
            animating,
            active_scene,
            &driver.damage,
        ) {
            if parent_commit_only {
                platform.commit_main_only();
            }
            dirty = false;
            scene_replaced = false;
            latest_scene_presented = true;
            let presented_seq = if fallback_scene_active { 0 } else { current_scene_seq };
            if (fallback_scene_active || presented_seq != last_presented_scene_seq)
                && let Some(regions) = latest_hit_regions.as_ref()
            {
                shared
                    .ui
                    .publish_presented_hits_arc(presented_seq, Arc::clone(regions));
                last_presented_scene_seq = presented_seq;
            }
            pending_damage.clear();
            dirty_input_ns = 0;
            latest_ui_build_ns = 0;
            continue;
        }

        let Some(frame) = main_target.acquire(&device, make_config, || {
            driver.damage.clear();
            pending_damage.mark_full();
            shared
                .telemetry
                .swapchain_reconfigures
                .fetch_add(1, Ordering::AcqRel);
        }) else {
            if let Some(backoff) = failed_acquire_backoff(
                submitted_slot_ns,
                &mut last_submitted_present_ns,
                shared.now_ns(),
            ) {
                waker.wait_until(Some(backoff));
            }
            continue;
        };

        let buffer_age = if needs_reconfig || pending_damage.full_redraw {
            0
        } else {
            frame.buffer_age()
        };
        let target_view = frame
            .texture()
            .create_view(&wgpu::TextureViewDescriptor::default());

        let backdrop_opt = backdrop_source.as_ref().and_then(|src| src.latest());
        let backdrop_view = backdrop_opt.as_ref().map(|b| {
            b.texture
                .create_view(&wgpu::TextureViewDescriptor::default())
        });
        let backdrop_binding = backdrop_opt
            .as_ref()
            .zip(backdrop_view.as_ref())
            .map(|(b, v)| BackdropBinding::new(v, b.extent, b.reprojection));

        let profile = driver.render(
            &device,
            &queue,
            &target_view,
            extent.swapchain,
            buffer_age,
            backdrop_binding,
            Some(active_scene),
        );

        let present_damage: Vec<wgpu::SurfaceDamageRect> = if profile.full_redraw {
            vec![wgpu::SurfaceDamageRect {
                x: 0,
                y: 0,
                width: extent.physical[0],
                height: extent.physical[1],
            }]
        } else {
            profile
                .present_damage
                .iter()
                .filter_map(|r| {
                    let x0 = r.x.min(extent.physical[0]);
                    let y0 = r.y.min(extent.physical[1]);
                    let x1 = (r.x.saturating_add(r.width)).min(extent.physical[0]);
                    let y1 = (r.y.saturating_add(r.height)).min(extent.physical[1]);
                    if x1 > x0 && y1 > y0 {
                        Some(wgpu::SurfaceDamageRect {
                            x: x0 as i32,
                            y: y0 as i32,
                            width: x1 - x0,
                            height: y1 - y0,
                        })
                    } else {
                        None
                    }
                })
                .collect()
        };

        platform.set_main_viewport(extent.viewport_source(), extent.viewport_destination());
        if let Some(serial) = configure_serial {
            platform.ack_main_configure(serial, extent.logical);
        }

        platform.request_main_frame_callback();
        frame_callback_inflight = true;

        let frame_end_ns = shared.now_ns();
        let cpu_after = thread_cpu_ms();
        shared
            .compositor
            .ui_latch
            .lock()
            .unwrap()
            .observe_render_duration(frame_end_ns.saturating_sub(frame_start_ns));
        let meta = PendingFrameMeta {
            frame_start_ns,
            frame_end_ns,
            newest_input_ns: dirty_input_ns,
            ui_build_ns: latest_ui_build_ns,
            target_present_ns,
            logical_size: extent.logical,
            cpu_prepare_ns: profile.cpu_prepare_ns,
            cpu_encode_ns: profile.cpu_encode_ns,
            cpu_submit_ns: profile.cpu_submit_ns,
            gpu_pass_ns: profile.gpu_pass_ns,
            alloc_count: profile.alloc_count,
            swapchain_reconfigured: needs_reconfig,
            thread_cpu_ms: (cpu_after - cpu_before).max(0.0),
        };
        register_main_presentation_feedback(&shared.telemetry, platform.as_ref(), meta);

        platform.flush();

        drop(target_view);
        frame.present(
            &device,
            &queue,
            platform.as_ref(),
            None,
            extent.physical,
            &present_damage,
        );
        platform.flush();

        if submitted_slot_ns != 0 {
            last_submitted_present_ns = submitted_slot_ns;
        }
        current_extent = Some(extent);
        has_presented_once = true;
        dirty = false;
        scene_replaced = false;
        latest_scene_presented = true;
        let presented_seq = if fallback_scene_active { 0 } else { current_scene_seq };
        if (fallback_scene_active || presented_seq != last_presented_scene_seq)
            && let Some(regions) = latest_hit_regions.as_ref()
        {
            shared
                .ui
                .publish_presented_hits_arc(presented_seq, Arc::clone(regions));
            last_presented_scene_seq = presented_seq;
        }
        pending_damage.clear();
        dirty_input_ns = 0;
        latest_ui_build_ns = 0;
        shared.telemetry.ui_presents.fetch_add(1, Ordering::AcqRel);
    }

    drop(texture_pools);
    drop(app_textures);
    drop(menu_popup);
    drop(tooltip_popup);
    drop(driver);
    drop(main_target);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn scene_needs_present(
    has_presented_once: bool,
    needs_reconfig: bool,
    force_full: bool,
    has_configure_serial: bool,
    motion_active_before: bool,
    animating: bool,
    scene: &SceneTransaction,
    damage: &DamageTracker,
) -> bool {
    !has_presented_once
        || needs_reconfig
        || force_full
        || has_configure_serial
        || motion_active_before
        || animating
        || scene.full_redraw
        || scene.dirty_rects.iter().any(|r| !r.is_empty())
        || damage.clips_changed(&scene.clips, &scene.transforms)
}

fn register_main_presentation_feedback(
    telemetry: &SharedTelemetry,
    platform: &dyn CompositorPlatform,
    meta: PendingFrameMeta,
) {
    let feedback_seq = telemetry.next_feedback_seq.fetch_add(1, Ordering::AcqRel);
    telemetry
        .pending_feedback
        .lock()
        .unwrap()
        .insert(feedback_seq, meta);
    if !platform.request_main_presentation_feedback(feedback_seq)
        && let Some(meta) = telemetry
            .pending_feedback
            .lock()
            .unwrap()
            .remove(&feedback_seq)
    {
        let frame_end_ns = meta.frame_end_ns;
        telemetry
            .window_frames
            .lock()
            .unwrap()
            .push(meta.into_sample(frame_end_ns));
    }
}

fn register_popup_presentation_feedback(
    telemetry: &SharedTelemetry,
    platform: &dyn CompositorPlatform,
    pending: PendingPopupFeedback,
) {
    let seq = telemetry.next_feedback_seq.fetch_add(1, Ordering::AcqRel);
    let slot = pending.slot;
    telemetry
        .pending_popup_feedback
        .lock()
        .unwrap()
        .insert(seq, pending);
    if !platform.request_popup_presentation_feedback(slot, seq)
        && let Some(pending) = telemetry
            .pending_popup_feedback
            .lock()
            .unwrap()
            .remove(&seq)
    {
        telemetry
            .popup_frames
            .lock()
            .unwrap()
            .push(PopupFrameSample {
                is_menu: pending.slot == PopupSlot::Menu,
                generation: pending.generation,
                opened_input_ns: pending.opened_input_ns,
                presented_ns: pending.presented_fallback_ns,
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pacing::{INITIAL_LATCH_LEAD_NS, PresentationClock, TestPresentationClock, UiLatchPacer};

    #[test]
    fn late_latch_targets_about_two_ms_before_next_presentation_and_skips_submitted_slot() {
        let clock = TestPresentationClock::default();
        let period = 8_333_333;
        let p0 = 100_000_000_000u64;
        clock.observe(p0, period);

        let pacer = UiLatchPacer::default();
        let lead = pacer.effective_lead(period);
        assert_eq!(lead, INITIAL_LATCH_LEAD_NS);

        let (target1, latch1) = next_latch_slot(&clock, p0 + 1_000_000, p0, lead).unwrap();
        assert_eq!(target1, p0 + period);
        assert_eq!(latch1, p0 + period - INITIAL_LATCH_LEAD_NS);

        let (target2, latch2) =
            next_latch_slot(&clock, latch1 + 300_000, target1, lead).unwrap();
        assert_eq!(target2, p0 + 2 * period);
        assert_eq!(latch2, p0 + 2 * period - INITIAL_LATCH_LEAD_NS);
    }

    #[test]
    fn local_transform_order_rejects_stale_ui_override_after_newer_shell_update() {
        let mut order = LocalTransformOrder::default();
        let mut t = ctk_scene::TransformTree::new();
        let tx = t.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        assert!(order.accept(tx, 10));
        assert!(!order.accept(tx, 8));
        assert!(order.accept(tx, 10));
        assert!(order.accept(tx, 11));
        order.clear(tx);
        assert!(order.accept(tx, 1));
    }

    #[test]
    fn failed_acquire_backoff_advances_to_next_latch_slot_or_future_deadline() {
        let clock = TestPresentationClock::default();
        let period = 8_333_333u64;
        let p0 = 100_000_000_000u64;
        clock.observe(p0, period);

        let mut last_submitted = p0;
        let (slot1, latch1) =
            next_latch_slot(&clock, p0 + 6_500_000, last_submitted, INITIAL_LATCH_LEAD_NS)
                .unwrap();
        assert!(p0 + 6_500_000 >= latch1);
        assert!(failed_acquire_backoff(slot1, &mut last_submitted, p0 + 6_500_000).is_none());
        assert_eq!(last_submitted, slot1);
        let (slot2, latch2) =
            next_latch_slot(&clock, p0 + 6_500_000, last_submitted, INITIAL_LATCH_LEAD_NS)
                .unwrap();
        assert_eq!(slot2, slot1 + period);
        assert!(latch2 > p0 + 6_500_000);

        let mut no_slot = 0u64;
        let wait = failed_acquire_backoff(0, &mut no_slot, p0).unwrap();
        assert!(wait > p0);
    }

    #[test]
    fn latch_pacer_widens_lead_after_missed_vblanks_and_respects_render_duration() {
        let period = 8_333_333;
        let mut pacer = UiLatchPacer::default();
        assert_eq!(pacer.effective_lead(period), INITIAL_LATCH_LEAD_NS);

        pacer.observe_render_duration(2_500_000);
        assert_eq!(pacer.effective_lead(period), 3_500_000);

        let mut pacer2 = UiLatchPacer::default();
        let p0 = 50_000_000_000u64;
        pacer2.observe_presentation(p0, p0 + period, period);
        pacer2.observe_presentation(p0 + period, p0 + 2 * period, period);
        assert!(pacer2.effective_lead(period) > INITIAL_LATCH_LEAD_NS);
    }

    #[test]
    fn present_mode_is_selected_per_surface_capabilities() {
        let mailbox_caps = wgpu::SurfaceCapabilities {
            present_modes: vec![wgpu::PresentMode::Fifo, wgpu::PresentMode::Mailbox],
            ..Default::default()
        };
        let fifo_only_caps = wgpu::SurfaceCapabilities {
            present_modes: vec![wgpu::PresentMode::Fifo],
            ..Default::default()
        };
        assert_eq!(
            pick_present_mode(SurfaceRole::MainWindow, &mailbox_caps),
            wgpu::PresentMode::Mailbox
        );
        assert_eq!(
            pick_present_mode(SurfaceRole::Popup, &fifo_only_caps),
            wgpu::PresentMode::Fifo
        );
    }

    struct ScriptedFeedbackPlatform {
        telemetry: Arc<SharedTelemetry>,
        register: bool,
        deliver_immediately_at: Option<u64>,
    }

    impl CompositorPlatform for ScriptedFeedbackPlatform {
        fn create_main_surface(&self, _: &wgpu::Instance) -> Result<wgpu::Surface<'static>, String> {
            unreachable!()
        }
        fn create_popup_surface(
            &self,
            _: &wgpu::Instance,
            _: PopupSlot,
        ) -> Result<wgpu::Surface<'static>, String> {
            unreachable!()
        }
        fn set_main_viewport(&self, _: (f64, f64, f64, f64), _: (i32, i32)) {}
        fn ack_main_configure(&self, _: u32, _: [u32; 2]) {}
        fn request_main_frame_callback(&self) {}
        fn request_main_presentation_feedback(&self, seq: u64) -> bool {
            if self.register
                && let Some(presented_ns) = self.deliver_immediately_at
                && let Some(meta) = self.telemetry.pending_feedback.lock().unwrap().remove(&seq)
            {
                self.telemetry
                    .window_frames
                    .lock()
                    .unwrap()
                    .push(meta.into_sample(presented_ns));
            }
            self.register
        }
        fn set_popup_viewport(&self, _: PopupSlot, _: (f64, f64, f64, f64), _: (i32, i32)) {}
        fn request_popup_presentation_feedback(&self, _: PopupSlot, seq: u64) -> bool {
            if self.register
                && let Some(presented_ns) = self.deliver_immediately_at
                && let Some(pending) = self
                    .telemetry
                    .pending_popup_feedback
                    .lock()
                    .unwrap()
                    .remove(&seq)
            {
                self.telemetry
                    .popup_frames
                    .lock()
                    .unwrap()
                    .push(PopupFrameSample {
                        is_menu: pending.slot == PopupSlot::Menu,
                        generation: pending.generation,
                        opened_input_ns: pending.opened_input_ns,
                        presented_ns,
                    });
            }
            self.register
        }
        fn commit_main_only(&self) {}
        fn flush(&self) {}
    }

    fn sample_meta(newest_input_ns: u64, frame_end_ns: u64) -> PendingFrameMeta {
        PendingFrameMeta {
            frame_start_ns: frame_end_ns - 1_000_000,
            frame_end_ns,
            newest_input_ns,
            ui_build_ns: 200_000,
            target_present_ns: frame_end_ns + 4_000_000,
            logical_size: [1600, 1000],
            cpu_prepare_ns: 100_000,
            cpu_encode_ns: 150_000,
            cpu_submit_ns: 50_000,
            gpu_pass_ns: None,
            alloc_count: 0,
            swapchain_reconfigured: false,
            thread_cpu_ms: 0.3,
        }
    }

    #[test]
    fn presentation_feedback_arriving_before_registration_returns_is_not_dropped() {
        let telemetry = Arc::new(SharedTelemetry::default());
        let immediate = ScriptedFeedbackPlatform {
            telemetry: telemetry.clone(),
            register: true,
            deliver_immediately_at: Some(50_000_000),
        };
        register_main_presentation_feedback(&telemetry, &immediate, sample_meta(41_000_000, 42_000_000));
        register_popup_presentation_feedback(
            &telemetry,
            &immediate,
            PendingPopupFeedback {
                slot: PopupSlot::Menu,
                generation: 3,
                opened_input_ns: 41_000_000,
                presented_fallback_ns: 42_000_000,
            },
        );
        assert!(telemetry.pending_feedback.lock().unwrap().is_empty());
        assert!(telemetry.pending_popup_feedback.lock().unwrap().is_empty());
        let main_frames = telemetry.window_frames.lock().unwrap().clone();
        assert_eq!(main_frames.len(), 1);
        assert_eq!(main_frames[0].presented_ns, 50_000_000);
        assert_eq!(main_frames[0].newest_input_ns, 41_000_000);
        let popup_frames = telemetry.popup_frames.lock().unwrap().clone();
        assert_eq!(popup_frames.len(), 1);
        assert_eq!(popup_frames[0].presented_ns, 50_000_000);
        assert_eq!(popup_frames[0].generation, 3);

        let fallback = ScriptedFeedbackPlatform {
            telemetry: telemetry.clone(),
            register: false,
            deliver_immediately_at: None,
        };
        register_main_presentation_feedback(&telemetry, &fallback, sample_meta(60_000_000, 61_000_000));
        register_popup_presentation_feedback(
            &telemetry,
            &fallback,
            PendingPopupFeedback {
                slot: PopupSlot::Tooltip,
                generation: 4,
                opened_input_ns: 60_000_000,
                presented_fallback_ns: 61_000_000,
            },
        );
        assert!(telemetry.pending_feedback.lock().unwrap().is_empty());
        assert!(telemetry.pending_popup_feedback.lock().unwrap().is_empty());
        let main_frames = telemetry.window_frames.lock().unwrap();
        assert_eq!(main_frames.len(), 2);
        assert_eq!(main_frames[1].presented_ns, 61_000_000);
        let popup_frames = telemetry.popup_frames.lock().unwrap();
        assert_eq!(popup_frames.len(), 2);
        assert_eq!(popup_frames[1].presented_ns, 61_000_000);
        assert!(!popup_frames[1].is_menu);
    }

    #[test]
    fn pending_scene_damage_preserves_full_redraw_and_unions_partial_rects_across_coalesced_scenes() {
        let vp = ctk_scene::Size::new(1600.0, 1000.0);
        let mut full_scene = SceneTransaction::empty(vp, 1.0);
        full_scene.full_redraw = true;
        full_scene.dirty_rects = vec![Rect::new(0.0, 0.0, 1600.0, 1000.0)];

        let mut empty_follow_up = SceneTransaction::empty(vp, 1.0);
        empty_follow_up.full_redraw = false;

        let mut pending = PendingSceneDamage::default();
        assert!(pending.is_empty());
        pending.merge_scene(&full_scene);
        assert!(!pending.is_empty());
        pending.apply_to(&mut empty_follow_up);
        assert!(empty_follow_up.full_redraw);
        assert!(empty_follow_up.dirty_rects.is_empty());

        let header = Rect::new(0.0, 0.0, 1600.0, 48.0);
        let mut header_only = SceneTransaction::empty(vp, 1.0);
        header_only.full_redraw = false;
        header_only.dirty_rects = vec![header];
        pending.apply_to(&mut header_only);
        assert!(header_only.full_redraw);

        pending.clear();
        assert!(pending.is_empty());

        let panel_a = Rect::new(0.0, 48.0, 280.0, 400.0);
        let panel_b = Rect::new(1310.0, 560.0, 290.0, 440.0);
        let mut partial_a = SceneTransaction::empty(vp, 1.0);
        partial_a.full_redraw = false;
        partial_a.dirty_rects = vec![panel_a];
        let mut partial_b = SceneTransaction::empty(vp, 1.0);
        partial_b.full_redraw = false;
        partial_b.dirty_rects = vec![panel_b];

        pending.merge_scene(&partial_a);
        pending.apply_to(&mut partial_b);
        assert!(!partial_b.full_redraw);
        assert_eq!(partial_b.dirty_rects, vec![panel_b, panel_a]);
    }

    #[test]
    fn texture_upload_redraw_triggers_only_on_direct_slot_replacement() {
        let direct = TexturePoolSpec::Direct { texture_id: 42 };
        let lru = TexturePoolSpec::LruPool {
            pool_id: 2,
            base_texture_id: 100,
            capacity: 16,
        };
        assert!(!upload_requires_direct_redraw(direct, false));
        assert!(upload_requires_direct_redraw(direct, true));
        assert!(!upload_requires_direct_redraw(lru, false));
        assert!(!upload_requires_direct_redraw(lru, true));
    }

    #[test]
    fn scene_needs_present_skips_zero_damage_follow_up_scenes() {
        let vp = ctk_scene::Size::new(1440.0, 912.0);
        let mut scene = SceneTransaction::empty(vp, 2.0);
        scene.full_redraw = false;

        let mut damage = DamageTracker::new();
        damage.sync_clips(&scene.clips, &scene.transforms);

        assert!(scene_needs_present(false, false, false, false, false, false, &scene, &damage));
        assert!(!scene_needs_present(true, false, false, false, false, false, &scene, &damage));

        assert!(scene_needs_present(true, true, false, false, false, false, &scene, &damage));
        assert!(scene_needs_present(true, false, true, false, false, false, &scene, &damage));
        assert!(scene_needs_present(true, false, false, true, false, false, &scene, &damage));
        assert!(scene_needs_present(true, false, false, false, true, false, &scene, &damage));
        assert!(scene_needs_present(true, false, false, false, false, true, &scene, &damage));

        let mut full = scene.clone();
        full.full_redraw = true;
        assert!(scene_needs_present(true, false, false, false, false, false, &full, &damage));

        let mut partial = scene.clone();
        partial.dirty_rects.push(Rect::new(10.0, 10.0, 40.0, 40.0));
        assert!(scene_needs_present(true, false, false, false, false, false, &partial, &damage));

        let mut clip_moved = scene.clone();
        clip_moved.clips.push(ctk_scene::ClipNode {
            rect: Rect::new(0.0, 0.0, 100.0, 100.0),
            radii: ctk_scene::Radii::ZERO,
            transform: TransformId::ROOT,
            parent: None,
        });
        assert!(scene_needs_present(true, false, false, false, false, false, &clip_moved, &damage));
    }

    #[test]
    fn late_popup_close_after_replacement_scene_and_configure_preserves_newer_generation() {
        struct NoopAck;
        impl PopupAck for NoopAck {
            fn ack(&self, _: u32, _: [u32; 2]) {}
        }

        let make_scene = |w: f32, h: f32, scale: f32| {
            Arc::new(SceneTransaction::empty(ctk_scene::Size::new(w, h), scale))
        };
        let make_cfg = |serial: u32, size: [u32; 2], scale: f64, ts: u64| PendingPopupConfigure {
            serial,
            ack: Box::new(NoopAck),
            logical_size: size,
            scale,
            opened_input_ns: ts,
        };

        let mut tracker = PopupSlotTracker::new();
        tracker.on_scene(1, make_scene(180.0, 120.0, 1.0), 10);
        tracker.on_configure(1, make_cfg(1, [180, 120], 1.0, 10));
        let frame_a = tracker.prepare_render().expect("gen 1 ready");
        assert_eq!(frame_a.generation, 1);
        tracker.finish_render(&frame_a);

        tracker.on_scene(2, make_scene(220.0, 160.0, 2.0), 20);
        tracker.on_configure(2, make_cfg(2, [220, 160], 2.0, 20));
        tracker.on_close(1);

        assert_eq!(tracker.closed_gen(), 1);
        assert_eq!(tracker.scene_gen(), 2);
        assert_eq!(tracker.configured_gen(), 2);
        assert!(tracker.has_scene());
        assert!(tracker.has_pending_configure());
        assert!(tracker.ready_to_render());
        let frame_b = tracker.prepare_render().expect("gen 2 survives late Close(1)");
        assert_eq!(frame_b.generation, 2);
        assert_eq!(frame_b.logical_size(), [220, 160]);
        assert_eq!(frame_b.physical_size(), [440, 320]);
        tracker.finish_render(&frame_b);

        tracker.on_close(1);
        assert!(tracker.has_extent(), "late Close(1) must not clear gen 2 extent");
        assert!(tracker.has_scene(), "late Close(1) must not clear gen 2 scene");
        tracker.on_scene(2, make_scene(220.0, 160.0, 2.0), 25);
        assert!(tracker.prepare_render().is_some(), "gen 2 follow-up redraw must still render");

        let mut scene_first = PopupSlotTracker::new();
        scene_first.on_scene(1, make_scene(180.0, 120.0, 1.0), 10);
        scene_first.on_configure(1, make_cfg(1, [180, 120], 1.0, 10));
        let f1 = scene_first.prepare_render().unwrap();
        scene_first.finish_render(&f1);

        scene_first.on_scene(2, make_scene(240.0, 180.0, 1.0), 30);
        scene_first.on_close(1);
        assert!(scene_first.has_scene(), "late Close(1) must keep already-received Scene(2)");
        assert!(!scene_first.has_extent(), "late Close(1) clears stale gen 1 extent");
        assert!(!scene_first.ready_to_render());
        scene_first.on_configure(2, make_cfg(3, [240, 180], 1.0, 30));
        let f2 = scene_first.prepare_render().expect("Configure(2) pairs with preserved Scene(2)");
        assert_eq!(f2.generation, 2);
        assert_eq!(f2.logical_size(), [240, 180]);
        scene_first.finish_render(&f2);

        scene_first.on_close(2);
        assert!(!scene_first.has_scene());
        assert!(!scene_first.has_pending_configure());
        assert!(!scene_first.has_extent());
        scene_first.on_scene(2, make_scene(240.0, 180.0, 1.0), 40);
        scene_first.on_configure(2, make_cfg(4, [240, 180], 1.0, 40));
        assert!(!scene_first.ready_to_render(), "retired gen 2 must reject stale Scene(2) and Configure(2)");
    }
}
