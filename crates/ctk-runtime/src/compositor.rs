use crate::bucket::BucketedExtent;
use crate::pacing::LatchSlot;
use crate::platform::{
    BackdropSource, CompositorPlatform, GpuBackendFactory, GpuContext, Handled, JobLane, LoopBody, LoopSlot, MaybeSend, MaybeSync, PipelineCompiler,
    PopupAck, ShellJoin,
};
use ctk_loop::RUN_AGAIN;
use crate::state::{
    CanvasPair, CompMsg, PendingFrameMeta, PendingPopupFeedback, PopupFrameSample, PopupSlot, SharedState,
    SharedTelemetry, SurfaceConfigure, SurfaceSize, TextureKey, TexturePoolSpec, UiMsg, UiSender,
};
use crate::ui::CtkApp;
use ctk::CompositorMotionState;
use ctk_render::{BackdropBinding, CompositorDriver, PassTarget, PipelineHost, SurfaceColorSpace, SurfaceComposition, UiRenderer};
use ctk_scene::{DamageTracker, PixelRect, Rect, SceneTransaction};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc};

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

    fn merge_scene(&mut self, scene: &SceneTransaction) {
        if scene.full_redraw {
            self.mark_full();
        } else if !self.full_redraw {
            self.dirty_rects.extend_from_slice(&scene.dirty_rects);
        }
    }

    fn merge_rects(&mut self, rects: Vec<Rect>) {
        if !self.full_redraw {
            self.dirty_rects.extend(rects);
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
struct ScrollInputOrder {
    last_seq: HashMap<ctk_scene::ScrollId, u64>,
}

impl ScrollInputOrder {
    fn accept(&mut self, id: ctk_scene::ScrollId, input_seq: u64) -> bool {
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

    fn clear_all(&mut self) {
        self.last_seq.clear();
    }
}

#[derive(Default)]
struct MainConfigureTracker {
    pending: Option<SurfaceConfigure>,
    presented: Option<SurfaceConfigure>,
}

impl MainConfigureTracker {
    fn receive(&mut self, mut next: SurfaceConfigure) -> bool {
        if self.pending.or(self.presented).is_some_and(|c| c.generation >= next.generation) { return false; }
        if next.serial == 0 {
            next.serial = self.pending.map_or(0, |c| c.serial);
        }
        self.pending = Some(next);
        true
    }

    fn ready(&self, generation: u64, scene: Option<&SceneTransaction>) -> Option<SurfaceConfigure> {
        let cfg = self.pending.or(self.presented)?;
        let list = &scene?.display_list;
        let logical = cfg.logical_size();
        (cfg.generation == generation
            && (list.viewport.width - logical[0].max(1) as f32).abs() < 0.5
            && (list.viewport.height - logical[1].max(1) as f32).abs() < 0.5
            && (list.scale - cfg.scale.max(0.5) as f32).abs() < 0.01).then_some(cfg)
    }

    fn presented(&mut self, cfg: SurfaceConfigure) {
        if self.pending.is_some_and(|c| c.generation == cfg.generation) { self.pending = None; }
        else if let Some(pending) = &mut self.pending && pending.serial == cfg.serial { pending.serial = 0; }
        self.presented = Some(cfg);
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
    Composed {
        chrome: Arc<ctk_render::ComposedChrome>,
    },
}

enum AcquiredCompositorFrame {
    Surface(wgpu::SurfaceTexture),
    Offscreen(wgpu::Texture),
    Composed(wgpu::Texture, u32, Arc<ctk_render::ComposedChrome>),
}

impl AcquiredCompositorFrame {
    fn texture(&self) -> &wgpu::Texture {
        match self {
            Self::Surface(frame) => &frame.texture,
            Self::Offscreen(texture) | Self::Composed(texture, ..) => texture,
        }
    }

    fn buffer_age(&self) -> u32 {
        match self {
            Self::Surface(frame) => frame.buffer_age(),
            Self::Offscreen(_) => 1,
            Self::Composed(_, age, _) => *age,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn present(
        self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        platform: &dyn CompositorPlatform,
        slot: Option<PopupSlot>,
        physical_extent: [u32; 2],
        damage: &[wgpu::SurfaceDamageRect],
        publish: ChromePublish<'_>,
    ) -> bool {
        match self {
            Self::Composed(texture, _, chrome) => {
                chrome.publish(
                    &texture,
                    publish.geometry,
                    physical_extent,
                    publish.scale,
                    publish.corner_radius,
                    publish.configure,
                    publish.ui_damage,
                    publish.coverage,
                    publish.fallbacks,
                    publish.backdrop,
                    publish.backdrop_demand,
                    publish.sampled_document,
                );
                true
            }
            Self::Surface(frame) => {
                let mut frame = Some(frame);
                platform.present_attached(&mut || {
                    if let Some(frame) = frame.take() {
                        queue.present_with_damage(frame, damage);
                    }
                })
            }
            Self::Offscreen(texture) => {
                platform.on_offscreen_present(device, queue, slot, &texture, physical_extent, damage);
                true
            }
        }
    }
}

struct ChromePublish<'a> {
    geometry: u64,
    scale: f64,
    corner_radius: f32,
    configure: Option<ctk_render::ChromeConfigure>,
    ui_damage: &'a [PixelRect],
    coverage: Vec<PixelRect>,
    fallbacks: Vec<ctk_render::GlassFallback>,
    backdrop: Option<Arc<ctk_render::ChromeBackdrop>>,
    backdrop_demand: Vec<PixelRect>,
    sampled_document: [u8; 16],
}

impl CompositorTarget {
    fn quarter_turns(&self, shell_turns: u32) -> u32 {
        if matches!(self, Self::Composed { .. }) { 0 } else { shell_turns }
    }

    fn clips_window(&self) -> bool {
        !matches!(self, Self::Composed { .. })
    }

    fn pre_rotate(&self, clockwise_quarter_turns: u32) {
        if let Self::Surface(surface) = self {
            pre_rotate_hal_ui_surface(surface, clockwise_quarter_turns);
        }
    }

    fn time_next_present(&self, seq: u64) -> bool {
        match self {
            Self::Surface(surface) => time_hal_ui_present(surface, seq),
            Self::Composed { chrome } => chrome.time_next_publish(seq),
            Self::Offscreen { .. } => false,
        }
    }

    fn past_presentations(&self) -> Vec<crate::pacing::PresentedFrame> {
        match self {
            Self::Surface(surface) => past_hal_ui_presentations(surface),
            Self::Offscreen { .. } | Self::Composed { .. } => Vec::new(),
        }
    }

    fn configure(&mut self, device: &wgpu::Device, config: &wgpu::SurfaceConfiguration) {
        match self {
            Self::Surface(surface) => surface.configure(device, config),
            Self::Offscreen { format, texture } => {
                *texture = Some(retained_target(device, config, "ui offscreen target", *format,
                    wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC));
            }
            Self::Composed { chrome } => {
                chrome.set_textures([(); 2].map(|_| retained_target(device, config, "ui composed into canvas", ctk_render::CHROME_FORMAT, ctk_render::CHROME_USAGE)));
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
            Self::Composed { chrome } => {
                chrome.acquire().map(|(texture, age)| AcquiredCompositorFrame::Composed(texture, age, Arc::clone(chrome)))
            }
        }
    }
}

fn retained_target(device: &wgpu::Device, config: &wgpu::SurfaceConfiguration, label: &str, format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: config.width.max(1), height: config.height.max(1), depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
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
    shown_gen: Option<u64>,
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
            shown_gen: None,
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

    pub fn on_detach(&mut self) {
        self.pending_configure = None;
        self.current_extent = None;
        self.shown_gen = None;
        self.dirty = false;
    }

    pub fn on_close(&mut self, generation: u64) {
        self.closed_gen = self.closed_gen.max(generation);
        self.shown_gen = self.shown_gen.filter(|shown| *shown > self.closed_gen);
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

    pub fn prepare_render(&mut self, crops_swapchain: bool) -> Option<PreparedPopupRender> {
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
        let extent = BucketedExtent::from_size(SurfaceSize::Logical(self.active_logical), self.active_scale)
            .fitted(crops_swapchain, self.current_extent, false);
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
        self.shown_gen = Some(prepared.generation);
        self.dirty = false;
        if let Some(configure) = &prepared.configure { configure.ack.presented(); }
    }

    pub fn retry(&mut self, prepared: PreparedPopupRender) {
        self.current_extent = None;
        if self.pending_configure.is_none() { self.pending_configure = prepared.configure; }
    }

    pub fn shows(&self) -> bool {
        self.shown_gen.is_some()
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

#[derive(Default)]
struct SurfaceOutput {
    srgb: Option<crate::platform::DescribeSurface>,
    preferred: Option<crate::platform::PreferredOutput>,
    applied: Option<Option<u64>>,
}

impl SurfaceOutput {
    fn new(caps: &wgpu::SurfaceCapabilities, format: wgpu::TextureFormat,
        platform: &dyn CompositorPlatform, slot: Option<PopupSlot>,
    ) -> Self {
        let srgb = caps.color_spaces(format).contains(wgpu::SurfaceColorSpaces::PASS_THROUGH)
            .then(|| platform.srgb_description(slot)).flatten();
        Self { srgb, ..Default::default() }
    }

    fn swapchain_space(&self) -> wgpu::SurfaceColorSpace {
        if self.srgb.is_some() { wgpu::SurfaceColorSpace::PassThrough } else { wgpu::SurfaceColorSpace::Srgb }
    }

    fn update(&mut self, composition: &mut ctk_render::SurfaceComposition, space: ctk_render::ChromeWorkingSpace,
        preferred: Option<crate::platform::PreferredOutput>,
    ) -> bool {
        let preferred = preferred.filter(|p| self.srgb.is_some() && space.encodes(p.encoding));
        let description_changed = self.preferred.as_ref().map(|p| p.identity) != preferred.as_ref().map(|p| p.identity);
        let encoding = preferred.as_ref().map(|p| p.encoding).unwrap_or_default();
        self.preferred = preferred;
        composition.set_color_policy(space, encoding) || description_changed
    }

    fn describe(&mut self) {
        let Some(srgb) = &self.srgb else { return };
        let id = self.preferred.as_ref().map(|p| p.identity);
        if self.applied == Some(id) { return; }
        self.preferred.as_ref().map(|p| &p.describe).unwrap_or(srgb)();
        self.applied = Some(id);
    }
}

struct PooledPopupState {
    composition: ctk_render::SurfaceComposition,
    slot: PopupSlot,
    output: SurfaceOutput,
    target: CompositorTarget,
    format: wgpu::TextureFormat,
    alpha_mode: wgpu::CompositeAlphaMode,
    present_mode: wgpu::PresentMode,
    tracker: PopupSlotTracker,
}

fn composition_awaits_pipelines(renderer: &mut UiRenderer, composition: &mut SurfaceComposition, device: &wgpu::Device, prewarm: Option<&JobLane>) -> bool {
    composition.select(renderer, device);
    let pending = renderer.pipelines_pending();
    if pending && let Some(lane) = prewarm {
        renderer.prewarm_pipelines(device).submit(lane);
    }
    pending
}

impl PooledPopupState {
    fn awaits_pipelines(&mut self, renderer: &mut UiRenderer, device: &wgpu::Device, prewarm: Option<&JobLane>) -> bool {
        self.tracker.ready_to_render() && composition_awaits_pipelines(renderer, &mut self.composition, device, prewarm)
    }

    fn new(
        instance: &wgpu::Instance,
        adapter: &wgpu::Adapter,
        platform: &dyn CompositorPlatform,
        slot: PopupSlot,
    ) -> Result<Self, String> {
        let (target, format, alpha_mode, present_mode, output) =
            if let Some(format) = platform.offscreen_format() {
                (
                    CompositorTarget::Offscreen {
                        format,
                        texture: None,
                    },
                    format,
                    wgpu::CompositeAlphaMode::PreMultiplied,
                    wgpu::PresentMode::Mailbox,
                    SurfaceOutput::default(),
                )
            } else {
                let wgpu_surface = platform.create_popup_surface(instance, slot)?;
                configure_hal_ui_surface(&wgpu_surface);
                let caps = wgpu_surface.get_capabilities(adapter);
                let format = pick_surface_format(&caps, platform.prefers_first_surface_format());
                let alpha_mode = pick_alpha_mode(&caps);
                let present_mode = pick_present_mode(SurfaceRole::Popup, &caps);
                (
                    CompositorTarget::Surface(wgpu_surface),
                    format,
                    alpha_mode,
                    present_mode,
                    SurfaceOutput::new(&caps, format, platform, Some(slot)),
                )
            };
        Ok(Self {
            slot,
            output,
            target,
            format,
            alpha_mode,
            present_mode,
            tracker: PopupSlotTracker::new(),
            composition: ctk_render::SurfaceComposition::new(format),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn render_if_ready<S: MaybeSend + MaybeSync + 'static>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &mut UiRenderer,
        platform: &dyn CompositorPlatform,
        shared: &SharedState<S>,
    ) {
        let Some(prepared) = self.tracker.prepare_render(platform.crops_swapchain()) else {
            return;
        };
        let extent = prepared.extent;
        let color_space = self.output.swapchain_space();
        let make_config = || wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: self.format,
            color_space,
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
            self.tracker.retry(prepared);
            return;
        };
        let target_view = frame
            .texture()
            .create_view(&wgpu::TextureViewDescriptor::default());
        let redraw = [PixelRect::full(extent.swapchain)];
        self.composition.select(renderer, device);
        let _ = renderer.prepare_scene(device, queue, &prepared.scene, extent.swapchain, None, None);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ui popup encoder"),
        });
        let _ = self.composition.encode(
            renderer, device,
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
        self.output.describe();
        platform.flush();
        drop(target_view);
        let presented = frame.present(
            device,
            queue,
            platform,
            Some(self.slot),
            extent.physical,
            &damage,
            ChromePublish {
                geometry: 0,
                scale: 1.0,
                corner_radius: 0.0,
                configure: None,
                ui_damage: &[],
                coverage: Vec::new(),
                fallbacks: Vec::new(),
                backdrop: None,
                backdrop_demand: Vec::new(),
                sampled_document: [0; 16],
            },
        );
        platform.flush();

        if presented {
            self.tracker.finish_render(&prepared);
        } else {
            self.tracker.retry(prepared);
        }
        self.publish_shown(&shared.telemetry);
    }

    fn close(&mut self, generation: u64, telemetry: &SharedTelemetry) {
        self.tracker.on_close(generation);
        self.publish_shown(telemetry);
    }

    fn publish_shown(&self, telemetry: &SharedTelemetry) {
        let mapped = match self.slot {
            PopupSlot::Menu => &telemetry.menu_popup_mapped,
            PopupSlot::Tooltip => &telemetry.tooltip_popup_mapped,
        };
        mapped.store(self.tracker.shows(), Ordering::Release);
    }
}

struct LruTextureSlot {
    key: (u32, u64, u64),
    _texture: wgpu::Texture,
    last_used: u64,
}

#[derive(Default)]
struct LruTexturePool {
    slots: Vec<Option<LruTextureSlot>>,
    key_to_slot: HashMap<(u32, u64, u64), usize>,
    use_seq: u64,
}

impl LruTexturePool {
    fn grow(&mut self, capacity: usize) {
        self.slots.resize_with(self.slots.len().max(capacity).max(1), || None);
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
                let lru = self.lru_pools.entry(pool_id).or_default();
                lru.grow(capacity);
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

#[cfg(any(target_os = "linux", target_os = "android", target_os = "windows"))]
fn configure_hal_ui_surface(surface: &wgpu::Surface<'_>) {
    unsafe {
        if let Some(hal_surface) = surface.as_hal::<wgpu::hal::api::Vulkan>() {
            hal_surface.set_retain_contents(true);
            hal_surface.set_use_present_queue(true);
        }
    }
}

#[cfg(any(target_vendor = "apple", target_arch = "wasm32"))]
fn configure_hal_ui_surface(_surface: &wgpu::Surface<'_>) {}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "windows"))]
fn pre_rotate_hal_ui_surface(surface: &wgpu::Surface<'_>, clockwise_quarter_turns: u32) {
    if let Some(hal_surface) = unsafe { surface.as_hal::<wgpu::hal::api::Vulkan>() } {
        hal_surface.set_pre_rotation(clockwise_quarter_turns);
    }
}

#[cfg(any(target_vendor = "apple", target_arch = "wasm32"))]
fn pre_rotate_hal_ui_surface(_surface: &wgpu::Surface<'_>, _clockwise_quarter_turns: u32) {}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "windows"))]
fn time_hal_ui_present(surface: &wgpu::Surface<'_>, seq: u64) -> bool {
    u32::try_from(seq).is_ok_and(|id| unsafe { surface.as_hal::<wgpu::hal::api::Vulkan>() }.is_some_and(|hal| hal.time_next_present(id)))
}

#[cfg(any(target_vendor = "apple", target_arch = "wasm32"))]
fn time_hal_ui_present(_surface: &wgpu::Surface<'_>, _seq: u64) -> bool {
    false
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "windows"))]
fn past_hal_ui_presentations(surface: &wgpu::Surface<'_>) -> Vec<crate::pacing::PresentedFrame> {
    unsafe { surface.as_hal::<wgpu::hal::api::Vulkan>() }.map_or_else(Vec::new, |hal| {
        hal.past_presentation_timings().into_iter()
            .map(|timing| crate::pacing::PresentedFrame { seq: u64::from(timing.present_id), presented_ns: timing.actual_present_time })
            .collect()
    })
}

#[cfg(any(target_vendor = "apple", target_arch = "wasm32"))]
fn past_hal_ui_presentations(_surface: &wgpu::Surface<'_>) -> Vec<crate::pacing::PresentedFrame> {
    Vec::new()
}

fn pick_surface_format(caps: &wgpu::SurfaceCapabilities, prefer_first: bool) -> wgpu::TextureFormat {
    const CANDIDATES: [wgpu::TextureFormat; 4] = [
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        wgpu::TextureFormat::Rgba8UnormSrgb,
    ];
    let preferred = caps.formats.first().filter(|format| prefer_first && CANDIDATES.contains(format));
    preferred
        .or_else(|| CANDIDATES.iter().find(|candidate| caps.formats.contains(candidate)))
        .copied()
        .unwrap_or(caps.formats[0])
}

fn pick_alpha_mode(caps: &wgpu::SurfaceCapabilities) -> wgpu::CompositeAlphaMode {
    [wgpu::CompositeAlphaMode::PreMultiplied, wgpu::CompositeAlphaMode::PostMultiplied, wgpu::CompositeAlphaMode::Inherit]
        .into_iter()
        .find(|mode| caps.alpha_modes.contains(mode))
        .unwrap_or(caps.alpha_modes[0])
}

struct CompositorLoop<App: CtkApp> {
    texture_pools: TexturePoolManager,
    _app_textures: Vec<wgpu::Texture>,
    menu_popup: PooledPopupState,
    tooltip_popup: PooledPopupState,
    driver: CompositorDriver,
    prewarm: Option<JobLane>,
    awaiting_pipelines: bool,
    content_yield: ContentYield,
    main_target: CompositorTarget,
    output: SurfaceOutput,
    frame_scene: Option<SceneTransaction>,
    presented_working_scene: bool,
    outgoing_scene: Option<SceneTransaction>,
    latest_frame: Option<Arc<crate::state::Frame>>,
    backdrop_source: Option<Arc<dyn BackdropSource>>,
    backdrop_source_gen: u64,
    backdrop_revision: u64,
    seen_backdrop: (u64, u64),
    last_backdrop_doc: [u8; 16],
    last_backdrop_compatible: bool,
    last_presented_chrome_backdrop: Option<u64>,
    uncovered_glass: Vec<ctk_scene::Rect>,
    last_backdrop_texture: Option<wgpu::Texture>,
    host_texture_revisions: HashMap<u64, (u64, wgpu::Texture)>,
    motion: CompositorMotionState,
    scroll_order: ScrollInputOrder,
    configure: MainConfigureTracker,
    pending_damage: PendingSceneDamage,
    current_extent: Option<BucketedExtent>,
    format: wgpu::TextureFormat,
    alpha_mode: wgpu::CompositeAlphaMode,
    present_mode: wgpu::PresentMode,
    font_epoch: u64,
    resident_fonts: &'static Arc<ctk::style::text_measure::ResidentFontStore>,
    current_scene_seq: u64,
    last_presented_scene_seq: u64,
    was_animating: bool,
    animating: bool,
    dirty: bool,
    scene_replaced: bool,
    latest_scene_presented: bool,
    dirty_input_ns: u64,
    latest_ui_build_ns: u64,
    frame_callback_inflight: bool,
    has_presented_once: bool,
    last_submitted_present_ns: u64,
    presents: bool,
    parent_commit_only: bool,
    resumed: bool,
    shared: Arc<SharedState<App::Snapshot>>,
    ui_tx: UiSender<App::Snapshot, App::Query>,
    backlog: VecDeque<CompMsg>,
    rx: mpsc::Receiver<CompMsg>,
    thread_cpu_ms: Arc<dyn Fn() -> f64 + Send + Sync>,
    queue: wgpu::Queue,
    device: wgpu::Device,
    _adapter: wgpu::Adapter,
    _instance: wgpu::Instance,
    platform: Box<dyn CompositorPlatform>,
}

struct CompositorStart<App: CtkApp> {
    prewarm: Option<JobLane>,
    pipelines: PipelineHost,
    platform: Box<dyn CompositorPlatform>,
    gpu_factory: Arc<dyn GpuBackendFactory>,
    thread_cpu_ms: Arc<dyn Fn() -> f64 + Send + Sync>,
    shared: Arc<SharedState<App::Snapshot>>,
    ui_tx: UiSender<App::Snapshot, App::Query>,
    rx: mpsc::Receiver<CompMsg>,
}

fn fail_startup<S: MaybeSend + MaybeSync + 'static>(shared: &SharedState<S>, err: String) {
    ctk_loop::report_error(format_args!("ctk-comp error: {err}"));
    shared.telemetry.ui_presents.fail_startup(err);
}

struct AwaitingCanvasGpu<App: CtkApp> {
    start: Option<CompositorStart<App>>,
    backlog: VecDeque<CompMsg>,
    wake: Arc<dyn ctk_render::PresentChrome>,
    body: Option<CompositorLoop<App>>,
}

impl<App: CtkApp> LoopBody for AwaitingCanvasGpu<App> {
    fn handle(&mut self) -> Handled {
        if let Some(body) = &mut self.body {
            return body.handle();
        }
        let Some(start) = self.start.as_mut() else { return Handled::Stop };
        loop {
            match start.rx.try_recv() {
                Ok(CompMsg::Shutdown) | Err(mpsc::TryRecvError::Disconnected) => return Handled::Stop,
                Ok(msg) => self.backlog.push_back(msg),
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        let gpu = match start.shared.composed_chrome.canvas_gpu(&self.wake) {
            Ok(Some(gpu)) => gpu,
            Ok(None) => return Handled::Idle,
            Err(err) => {
                fail_startup(&start.shared, err);
                return Handled::Stop;
            }
        };
        let start = self.start.take().expect("the compositor start is held until the canvas GPU opens");
        let shared = Arc::clone(&start.shared);
        shared.composed_chrome.compose(self.wake.clone());
        let canvas_gpu = GpuContext { adapter: gpu.adapter, device: gpu.device, queue: gpu.queue };
        match CompositorLoop::new(start, Some(canvas_gpu), std::mem::take(&mut self.backlog)) {
            Ok(mut body) => {
                let handled = body.handle();
                self.body = Some(body);
                if handled == Handled::Idle { Handled::Changed } else { handled }
            }
            Err(err) => {
                fail_startup(&shared, err);
                Handled::Stop
            }
        }
    }

    fn render(&mut self) -> Option<u64> {
        self.body.as_mut().and_then(LoopBody::render)
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn start_compositor_loop<App: CtkApp>(
    slot: LoopSlot,
    prewarm: Option<JobLane>,
    pipeline_compiler: Arc<dyn PipelineCompiler>,
    platform: Box<dyn CompositorPlatform>,
    gpu_factory: Arc<dyn GpuBackendFactory>,
    thread_cpu_ms: Arc<dyn Fn() -> f64 + Send + Sync>,
    shared: Arc<SharedState<App::Snapshot>>,
    ui_tx: UiSender<App::Snapshot, App::Query>,
    rx: mpsc::Receiver<CompMsg>,
) -> Result<Box<dyn ShellJoin>, String> {
    let pipelines = PipelineHost::new(pipeline_compiler, prewarm.clone(), Some(slot.waker.clone()));
    let waker = slot.waker.clone();
    slot.start(Box::new(move || {
        let start = CompositorStart { prewarm, pipelines, platform, gpu_factory, thread_cpu_ms, shared, ui_tx, rx };
        if start.platform.composes_chrome() {
            return Some(Box::new(AwaitingCanvasGpu { start: Some(start), backlog: VecDeque::new(), wake: Arc::new(move || waker.wake()), body: None }) as Box<dyn LoopBody>);
        }
        let shared = Arc::clone(&start.shared);
        match CompositorLoop::<App>::new(start, None, VecDeque::new()) {
            Ok(body) => Some(Box::new(body) as Box<dyn LoopBody>),
            Err(err) => {
                fail_startup(&shared, err);
                None
            }
        }
    }))
}

impl<App: CtkApp> CompositorLoop<App> {
    fn new(
        CompositorStart { prewarm, pipelines, platform, gpu_factory, thread_cpu_ms, shared, ui_tx, rx }: CompositorStart<App>,
        canvas_gpu: Option<GpuContext>,
        backlog: VecDeque<CompMsg>,
    ) -> Result<Self, String> {
        let instance = gpu_factory.create_instance();
        let (gpu, main_target, format, alpha_mode, present_mode, output) =
            if platform.composes_chrome() {
                if let Some(committer) = platform.composed_configure_committer() {
                    shared.composed_chrome.set_configure_committer(committer);
                }
                if let Some(request) = platform.composed_presentation_feedback() {
                    shared.composed_chrome.set_feedback_requester(request_until_presented(&shared.telemetry, request));
                }
                (
                    canvas_gpu.ok_or("The canvas GPU is not open")?,
                    CompositorTarget::Composed { chrome: Arc::clone(&shared.composed_chrome) },
                    ctk_render::CHROME_FORMAT,
                    wgpu::CompositeAlphaMode::PreMultiplied,
                    wgpu::PresentMode::Mailbox,
                    SurfaceOutput::default(),
                )
            } else if let Some(offscreen_format) = platform.offscreen_format() {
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
                    SurfaceOutput::default(),
                )
            } else {
                let wgpu_surface = platform.create_main_surface(&instance)?;
                configure_hal_ui_surface(&wgpu_surface);
                let gpu = gpu_factory.create_for_surface(&instance, &wgpu_surface)?;
                let caps = wgpu_surface.get_capabilities(&gpu.adapter);
                let format = pick_surface_format(&caps, platform.prefers_first_surface_format());
                let alpha_mode = pick_alpha_mode(&caps);
                let present_mode = pick_present_mode(SurfaceRole::MainWindow, &caps);
                (
                    gpu,
                    CompositorTarget::Surface(wgpu_surface),
                    format,
                    alpha_mode,
                    present_mode,
                    SurfaceOutput::new(&caps, format, platform.as_ref(), None),
                )
            };
        let device = gpu.device;
        let queue = gpu.queue;
        let adapter = gpu.adapter;

        let mut ui_renderer = UiRenderer::with_pipeline_host(&device, &queue, format, SurfaceColorSpace::Srgb, None, pipelines);
        ui_renderer.set_clips_window(main_target.clips_window());
        let mut font_epoch = 0u64;
        let resident_fonts = ctk::style::text_measure::shared_resident_fonts();
        if resident_fonts.is_ready() {
            let (font_cx, ep, _) = resident_fonts.snapshot_font_context();
            ui_renderer.set_font_context(font_cx);
            ui_renderer.set_text_locale(resident_fonts.locale());
            font_epoch = ep;
        }
        let app_textures = App::register_render_nodes(&device, &queue, &mut ui_renderer, &ui_tx);
        let pipelines = ui_renderer.prewarm_pipelines(&device);
        if let Some(lane) = &prewarm {
            pipelines.submit(lane);
        }
        let driver = CompositorDriver::new(&device, &queue, ui_renderer);

        let menu_popup =
            PooledPopupState::new(&instance, &adapter, platform.as_ref(), PopupSlot::Menu)?;
        let tooltip_popup =
            PooledPopupState::new(&instance, &adapter, platform.as_ref(), PopupSlot::Tooltip)?;

        let presents = shared.shell.lifecycle().presents();
        shared.telemetry.ui_parked.store(!presents, Ordering::Release);
        Ok(Self {
            texture_pools: TexturePoolManager::default(),
            _app_textures: app_textures,
            menu_popup,
            tooltip_popup,
            driver,
            prewarm,
            awaiting_pipelines: false,
            content_yield: ContentYield::default(),
            main_target,
            output,
            frame_scene: None,
            presented_working_scene: false,
            outgoing_scene: None,
            latest_frame: None,
            backdrop_source: None,
            backdrop_source_gen: 0,
            backdrop_revision: 1,
            seen_backdrop: (0, 0),
            last_backdrop_doc: [0; 16],
            last_backdrop_compatible: false,
            last_presented_chrome_backdrop: None,
            uncovered_glass: Vec::new(),
            last_backdrop_texture: None,
            host_texture_revisions: HashMap::new(),
            motion: CompositorMotionState::new(),
            scroll_order: ScrollInputOrder::default(),
            configure: MainConfigureTracker::default(),
            pending_damage: PendingSceneDamage::default(),
            current_extent: None,
            format,
            alpha_mode,
            present_mode,
            font_epoch,
            resident_fonts,
            current_scene_seq: 0,
            last_presented_scene_seq: 0,
            was_animating: false,
            animating: false,
            dirty: false,
            scene_replaced: false,
            latest_scene_presented: true,
            dirty_input_ns: 0,
            latest_ui_build_ns: 0,
            frame_callback_inflight: false,
            has_presented_once: false,
            last_submitted_present_ns: 0,
            presents,
            parent_commit_only: false,
            resumed: false,
            shared,
            ui_tx,
            backlog,
            rx,
            thread_cpu_ms,
            queue,
            device,
            _adapter: adapter,
            _instance: instance,
            platform,
        })
    }

    fn sync_host_textures(&mut self) {
        let Some(source) = self.shared.telemetry.host_textures.lock().unwrap().clone() else { return };
        let (mut changed, mut synced) = (Vec::new(), Vec::new());
        let mut present = std::collections::HashSet::new();
        for texture in source.latest() {
            present.insert(texture.id);
            synced.push((texture.id, texture.revision));
            let current = (texture.revision, texture.texture.clone());
            if self.host_texture_revisions.insert(texture.id, current.clone()) == Some(current) { continue; }
            let view = texture.texture.create_view(&wgpu::TextureViewDescriptor::default());
            self.driver.renderer.register_texture(&self.device, texture.id, &view);
            changed.push(texture.id);
        }
        let stale: Vec<u64> = self
            .host_texture_revisions
            .keys()
            .copied()
            .filter(|id| !present.contains(id))
            .collect();
        for id in stale {
            self.host_texture_revisions.remove(&id);
            if self.driver.renderer.unregister_texture(id) {
                changed.push(id);
            }
        }
        if !changed.is_empty() { self.shared.telemetry.settled_scene_seq.store(0, Ordering::Release); }
        self.shared.telemetry.synced_host_textures.lock().unwrap().extend(synced);
        let Some(scene) = self.latest_frame.as_ref().map(|frame| &frame.scene).filter(|_| !changed.is_empty()) else { return };
        let window = ctk_scene::Rect::new(0.0, 0.0, scene.display_list.viewport.width, scene.display_list.viewport.height);
        let damage = scene.display_list.commands.iter()
            .filter(|cmd| matches!(cmd, ctk_scene::DrawCmd::Image { texture_id, .. } if changed.contains(texture_id)))
            .map(|cmd| cmd.world_bounds(&scene.transforms).expand(1.0).intersect(window))
            .filter(|rect| !rect.is_empty());
        self.pending_damage.dirty_rects.extend(damage);
        self.dirty = true;
    }

    fn process(&mut self, msg: CompMsg) {
        match msg {
            CompMsg::Configure(cfg) => {
                if self.configure.receive(cfg) {
                    self.dirty = true;
                    self.dirty_input_ns = self.dirty_input_ns.max(cfg.input_ns);
                }
            }
            CompMsg::SurfaceWorkingSpace { surface, space, output: preferred } => match surface {
                None => {
                    if self.output.update(&mut self.driver.composition, space, preferred) {
                        self.driver.damage.clear();
                        self.pending_damage.mark_full();
                        self.dirty = true;
                    }
                }
                Some(slot) => {
                    let popup = match slot { PopupSlot::Menu => &mut self.menu_popup, PopupSlot::Tooltip => &mut self.tooltip_popup };
                    if popup.output.update(&mut popup.composition, space, preferred) { popup.tracker.dirty = true; }
                }
            },
            CompMsg::Scene {
                frame,
                motion: next_motion,
                animating: next_animating,
                input_ns,
                ui_build_ns,
            } => {
                self.current_scene_seq = frame.scene_seq;
                let previous = self.latest_frame.replace(frame);
                if !self.latest_scene_presented && let Some(prev) = previous.as_ref() {
                    self.pending_damage.merge_scene(&prev.scene);
                }
                if self.motion.sync_from(&next_motion) && self.outgoing_scene.is_none() {
                    let presented = if self.latest_scene_presented && self.presented_working_scene { self.frame_scene.take() } else { None };
                    self.outgoing_scene = presented.or_else(|| previous.map(|prev| prev.scene.clone()));
                }
                self.latest_scene_presented = false;
                self.motion.clear_scroll_offsets();
                self.scroll_order.clear_all();
                self.motion.last_bounds.clear();
                self.animating = next_animating;
                self.dirty = true;
                self.scene_replaced = true;
                self.dirty_input_ns = self.dirty_input_ns.max(input_ns);
                self.latest_ui_build_ns = self.latest_ui_build_ns.saturating_add(ui_build_ns);
            }
            CompMsg::ScrollTo { scene_seq, id, offset_y, input_ns, input_seq } => {
                if scene_seq == self.current_scene_seq && self.scroll_order.accept(id, input_seq) {
                    self.motion.set_scroll_offset(id, offset_y);
                    self.dirty = true;
                    self.dirty_input_ns = self.dirty_input_ns.max(input_ns);
                }
            }
            CompMsg::ReleaseTexture { texture_id } => {
                if self.texture_pools.direct.remove(&texture_id).is_some() {
                    self.driver.renderer.unregister_texture(texture_id);
                    let _ = self.ui_tx.send(UiMsg::TextureReleased { texture_id });
                }
            }
            CompMsg::UploadTexture {
                key,
                pool,
                width,
                height,
                rgba,
            } => {
                if let Some((texture_id, redraw_direct)) = self.texture_pools.upload(
                    &self.device,
                    &self.queue,
                    &mut self.driver.renderer,
                    key,
                    pool,
                    width,
                    height,
                    &rgba,
                ) {
                    let _ = self.ui_tx.send(UiMsg::TextureReady { key, texture_id });
                    if redraw_direct {
                        self.pending_damage.mark_full();
                        self.dirty = true;
                    }
                }
            }
            CompMsg::StartScrollFling(fling) => {
                self.motion.start_scroll_fling(fling);
                self.dirty = true;
            }
            CompMsg::CancelScrollFling(key) => {
                self.motion.cancel_scroll_fling(key);
                self.dirty = true;
            }
            CompMsg::FrameCallbackDone => {
                self.frame_callback_inflight = false;
                if self.motion.is_active() {
                    self.dirty = true;
                }
                if self.animating {
                    let _ = self.ui_tx.send(UiMsg::AnimationTick);
                }
            }
            CompMsg::SetBackdropSource(source) => {
                self.backdrop_source = Some(source);
                self.backdrop_source_gen += 1;
                self.last_backdrop_texture = None;
                self.backdrop_revision += 1;
            }
            CompMsg::SetHostTextures(source) => {
                *self.shared.telemetry.host_textures.lock().unwrap() = Some(source);
                self.sync_host_textures();
            }
            CompMsg::HostTexturesChanged => self.sync_host_textures(),
            CompMsg::PopupScene {
                slot,
                generation,
                scene,
                opened_input_ns,
            } => {
                let target = match slot {
                    PopupSlot::Menu => &mut self.menu_popup,
                    PopupSlot::Tooltip => &mut self.tooltip_popup,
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
                    PopupSlot::Menu => &mut self.menu_popup,
                    PopupSlot::Tooltip => &mut self.tooltip_popup,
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
                    PopupSlot::Menu => &mut self.menu_popup,
                    PopupSlot::Tooltip => &mut self.tooltip_popup,
                };
                target.close(generation, &self.shared.telemetry);
                self.platform.popup_closed(slot, generation);
            }
            CompMsg::PopupDetach { slot, generation } => {
                let target = match slot {
                    PopupSlot::Menu => &mut self.menu_popup,
                    PopupSlot::Tooltip => &mut self.tooltip_popup,
                };
                target.tracker.on_detach();
                target.publish_shown(&self.shared.telemetry);
                self.platform.popup_closed(slot, generation);
            }
            CompMsg::Barrier(reply) => { let _ = reply.send(()); }
            CompMsg::Lifecycle(_) | CompMsg::Shutdown => {}
        }
    }
}

impl<App: CtkApp> LoopBody for CompositorLoop<App> {
    fn handle(&mut self) -> Handled {
        let mut handled = Handled::Idle;
        if self.awaiting_pipelines && !self.driver.renderer.pipelines_pending() {
            self.awaiting_pipelines = false;
            handled = Handled::Changed;
        }
        if self.backdrop_source.as_ref().is_some_and(|src| (self.backdrop_source_gen, src.revision()) != self.seen_backdrop) {
            handled = Handled::Changed;
        }
        if let Some(parent_commit) = self.shared.canvas_geometry.take_signals() {
            self.parent_commit_only |= parent_commit;
            handled = Handled::Changed;
        }
        loop {
            match self.backlog.pop_front().map_or_else(|| self.rx.try_recv(), Ok) {
                Ok(CompMsg::Lifecycle(state)) => {
                    self.resumed |= state.presents() && !self.presents;
                    self.presents = state.presents();
                    self.shared.telemetry.ui_parked.store(!self.presents, Ordering::Release);
                }
                Ok(CompMsg::Shutdown) => {
                    handled = Handled::Stop;
                    continue;
                }
                Ok(msg) => self.process(msg),
                Err(mpsc::TryRecvError::Empty) => return handled,
                Err(mpsc::TryRecvError::Disconnected) => return Handled::Stop,
            }
            if handled == Handled::Idle {
                handled = Handled::Changed;
            }
        }
    }

    fn render(&mut self) -> Option<u64> {
        let next = self.render_frame();
        let settled = self.latest_scene_presented && !self.dirty && !self.animating && !self.motion.is_active();
        self.shared.telemetry.settled_scene_seq.store(if settled { self.current_scene_seq } else { 0 }, Ordering::Release);
        next
    }
}

const FALLBACK_UI_PERIOD_NS: u64 = 16_666_667;

#[derive(Default)]
struct ContentYield {
    since_ns: Option<u64>,
}

impl ContentYield {
    fn until(&mut self, content_due: bool, content_hidden: bool, now_ns: u64, period_ns: u64) -> Option<u64> {
        if !content_due || content_hidden {
            self.since_ns = None;
            return None;
        }
        let until_ns = self.since_ns.get_or_insert(now_ns).saturating_add(period_ns);
        (now_ns < until_ns).then_some(until_ns)
    }
}

impl<App: CtkApp> CompositorLoop<App> {
    fn render_frame(&mut self) -> Option<u64> {
        if self.presents && composition_awaits_pipelines(&mut self.driver.renderer, &mut self.driver.composition, &self.device, self.prewarm.as_ref()) {
            self.awaiting_pipelines = true;
            return None;
        }
        let parent_commit_only = std::mem::take(&mut self.parent_commit_only);
        let resumed = std::mem::take(&mut self.resumed);
        if !self.presents {
            return None;
        }
        if resumed {
            self.frame_callback_inflight = false;
            self.driver.damage.clear();
            self.pending_damage.mark_full();
            self.dirty = true;
        }

        let backdrop_opt = self.backdrop_source.as_ref().and_then(|src| src.latest());
        let current_backdrop = (self.backdrop_source_gen, backdrop_opt.as_ref().map_or(0, |b| b.revision));
        let (source_replaced, backdrop_rev_changed) = (current_backdrop.0 != self.seen_backdrop.0, current_backdrop != self.seen_backdrop);
        self.seen_backdrop = current_backdrop;
        let backdrop_texture = backdrop_opt.as_ref().map(|b| &b.texture);
        if source_replaced || self.last_backdrop_texture.as_ref() != backdrop_texture || backdrop_opt.as_ref().is_some_and(|b| !b.damage.is_empty()) || backdrop_rev_changed {
            self.backdrop_revision += 1;
            self.last_backdrop_texture = backdrop_texture.cloned();
        }
        if let Some(frame) = self.latest_frame.as_ref() {
            let mut glass = backdrop_opt.as_ref().map_or_else(Vec::new, |b| ctk_render::glass_damage(&frame.scene, &b.damage));
            let scale = frame.scene.display_list.scale.max(f32::EPSILON);
            let frame_doc = frame.chrome_backdrop.as_ref().map_or([0; 16], |c| c.document);
            if source_replaced || frame_doc != self.last_backdrop_doc {
                self.last_backdrop_doc = frame_doc;
                let inv = 1.0 / scale;
                let vp = frame.scene.display_list.viewport;
                let extent = [(vp.width * scale).round().max(1.0) as u32, (vp.height * scale).round().max(1.0) as u32];
                glass.extend(ctk_render::glass_sample_rects(&frame.scene, extent).into_iter().map(|px| {
                    ctk_scene::Rect::new(px.x as f32 * inv, px.y as f32 * inv, px.width as f32 * inv, px.height as f32 * inv).expand(1.0)
                }));
            } else if backdrop_rev_changed && let Some(backdrop) = backdrop_opt.as_ref() {
                glass.extend(self.uncovered_glass.iter().filter(|r| backdrop.covers(r.to_pixel_rect(scale, backdrop.logical_extent))).map(|r| r.expand(1.0)));
            }
            if !glass.is_empty() { self.pending_damage.merge_rects(glass); self.dirty = true; }
        }

        let cur_font_epoch = self.resident_fonts.epoch();
        if cur_font_epoch != self.font_epoch && self.resident_fonts.is_ready() {
            let (font_cx, ep, _) = self.resident_fonts.snapshot_font_context();
            self.driver.renderer.set_font_context(font_cx);
            self.driver.renderer.set_text_locale(self.resident_fonts.locale());
            self.font_epoch = ep;
            self.pending_damage.mark_full();
            self.dirty = true;
        }
        for popup in [&mut self.menu_popup, &mut self.tooltip_popup] {
            if popup.awaits_pipelines(&mut self.driver.renderer, &self.device, self.prewarm.as_ref()) {
                self.awaiting_pipelines = true;
            } else {
                popup.render_if_ready(&self.device, &self.queue, &mut self.driver.renderer, self.platform.as_ref(), &self.shared);
            }
        }

        let now_ns = self.shared.now_ns();
        let mut submitted_slot_ns = 0u64;
        let mut target_present_ns = 0u64;
        let mut wait_deadline_ns: Option<u64> = None;

        let live_geometry = self.shared.shell.layout.load().geometry_epoch;
        let composed = matches!(self.main_target, CompositorTarget::Composed { .. });
        let paired = if composed { None } else { self.shared.canvas_geometry.pending_pair() };
        let render_frame = paired.as_ref().map(|p| &p.frame).or(self.latest_frame.as_ref());
        let rendering_earlier_pair = paired.as_ref().is_some_and(|p| self.latest_frame.as_ref().is_none_or(|latest| latest.scene_seq != p.frame.scene_seq));
        let ready_configure = paired.as_ref().map(|pair| pair.configure).or_else(|| {
            let frame = render_frame?;
            self.configure.ready(frame.configure_generation, Some(&frame.scene)).filter(|cfg| {
                cfg.generation == live_geometry && frame.canvas_epoch.geometry == cfg.generation
            })
        });
        let canvas_requires_commit = !composed && render_frame.is_some_and(|frame| self.shared.canvas_geometry.requires_commit(frame.canvas_epoch));
        let slot_open = if ready_configure.is_none() {
            false
        } else if !self.has_presented_once {
            self.configure.pending.is_some()
        } else if self.configure.pending.is_some() {
            true
        } else if self.dirty || self.motion.is_active() || canvas_requires_commit {
            let slot = self.shared.compositor.ui_latch.lock().unwrap()
                .slot(self.shared.compositor.ui_clock.as_ref(), now_ns, self.last_submitted_present_ns);
            match slot {
                Some(LatchSlot::Open { present_ns, paced }) => {
                    submitted_slot_ns = present_ns;
                    if paced { target_present_ns = present_ns; }
                    true
                }
                Some(LatchSlot::Wait(latch_ns)) => {
                    wait_deadline_ns = Some(latch_ns);
                    false
                }
                None => (self.dirty || canvas_requires_commit) && !self.frame_callback_inflight,
            }
        } else {
            false
        };

        let yields_to_content = slot_open && paired.is_none() && !canvas_requires_commit && self.configure.pending.is_none();
        let content_due = yields_to_content && self.shared.canvas_geometry.content_frame_due();
        let period_ns = self.shared.compositor.ui_clock.refresh().unwrap_or(FALLBACK_UI_PERIOD_NS);
        let content_hidden = render_frame.is_some_and(|frame| frame.hides_content);
        if let Some(until_ns) = self.content_yield.until(content_due, content_hidden, now_ns, period_ns) {
            return Some(until_ns);
        }

        if slot_open && !composed && paired.is_none() && let (Some(frame), Some(cfg)) = (render_frame, ready_configure) {
            self.shared.canvas_geometry.offer_frame(CanvasPair {
                frame: Arc::clone(frame), configure: cfg,
                input_ns: self.dirty_input_ns, ui_build_ns: self.latest_ui_build_ns,
            });
        }
        let ready = ready_configure.filter(|_| slot_open && render_frame.is_some_and(|frame| {
            composed || self.shared.canvas_geometry.can_commit(frame.canvas_epoch)
        }));
        let Some(cfg) = ready else {
            if parent_commit_only && self.has_presented_once && self.configure.pending.is_none() {
                self.shared.canvas_geometry.commit_parent_only(|| self.platform.commit_main_only());
            }
            return wait_deadline_ns;
        };

        let frame_start_ns = self.shared.now_ns();
        let cpu_before = (self.thread_cpu_ms)();
        let scale = cfg.scale;
        let configuring = self.configure.presented.is_none_or(|prev| prev.generation != cfg.generation);
        let configure_serial = configuring.then_some(if self.configure.presented.is_some_and(|prev| prev.serial == cfg.serial) { 0 } else { cfg.serial });
        let force_full = configuring && self.configure.presented.is_none_or(|prev| {
            prev.size != cfg.size || prev.scale.to_bits() != scale.to_bits()
        });
        let is_resizing = cfg.resizing;
        if self.configure.pending.is_some() { self.dirty_input_ns = self.dirty_input_ns.max(cfg.input_ns); }

        let extent = BucketedExtent::from_size(cfg.size, scale)
            .fitted(self.platform.crops_swapchain(), self.current_extent, !is_resizing && configure_serial == Some(0));
        let shell_layout = self.shared.shell.layout.load();
        let quarter_turns = self.main_target.quarter_turns(shell_layout.buffer_transform.quarter_turns());
        let corner_radius = shell_layout.outer_corner_radius();
        let rotated = self.driver.composition.set_rotation(quarter_turns);
        if rotated {
            self.main_target.pre_rotate(quarter_turns);
        }
        let needs_reconfig = rotated || extent.needs_reconfigure(self.current_extent);
        let buffer_extent = if quarter_turns % 2 == 1 { [extent.swapchain[1], extent.swapchain[0]] } else { extent.swapchain };
        let make_config = || wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: self.format,
            color_space: self.output.swapchain_space(),
            width: buffer_extent[0],
            height: buffer_extent[1],
            present_mode: self.present_mode,
            desired_maximum_frame_latency: 2,
            alpha_mode: self.alpha_mode,
            view_formats: vec![self.format],
        };
        if needs_reconfig {
            self.main_target.configure(&self.device, &make_config());
            self.current_extent = Some(extent);
            self.driver.damage.clear();
            self.pending_damage.mark_full();
            self.shared
                .telemetry
                .swapchain_reconfigures
                .fetch_add(1, Ordering::AcqRel);
        }
        if force_full {
            self.pending_damage.mark_full();
        }

        let Some(base_scene) = render_frame.map(|frame| &frame.scene) else {
            return RUN_AGAIN;
        };

        let animations_active_before = self.motion.is_active();
        let scroll_motion_before = self.motion.has_scroll_motion();
        let motion_active_before = animations_active_before || self.motion.has_scroll_offsets();
        self.presented_working_scene = rendering_earlier_pair || motion_active_before || !self.pending_damage.is_empty();
        let active_scene: &SceneTransaction = if rendering_earlier_pair {
            let working = match self.frame_scene.as_mut() {
                Some(existing) => { existing.copy_from(base_scene); existing }
                None => self.frame_scene.insert(base_scene.clone()),
            };
            working.full_redraw = true;
            working.dirty_rects.clear();
            working
        } else if motion_active_before || !self.pending_damage.is_empty() {
            let working = match self.frame_scene.as_mut() {
                Some(existing) => {
                    existing.copy_from(base_scene);
                    existing
                }
                None => self.frame_scene.insert(base_scene.clone()),
            };
            self.pending_damage.apply_to(working);
            if motion_active_before {
                let step = self.motion.apply_and_step(frame_start_ns, working);
                if !working.full_redraw && !self.scene_replaced && !step.dirty_rects.is_empty() {
                    working.dirty_rects = step.dirty_rects;
                    working.full_redraw = false;
                } else if !working.full_redraw && !step.dirty_rects.is_empty() {
                    working.dirty_rects.extend_from_slice(&step.dirty_rects);
                }
                for (key, offset_y) in step.scroll_updates {
                    let _ = self.ui_tx.send(UiMsg::ScrollSync { key, offset_y });
                }
                if (self.was_animating || animations_active_before) && !step.any_active {
                    let _ = self.ui_tx.send(UiMsg::CompositorSettled {
                        scene_seq: self.current_scene_seq,
                    });
                }
                self.was_animating = step.any_active;
            } else if self.was_animating {
                self.was_animating = false;
                let _ = self.ui_tx.send(UiMsg::CompositorSettled {
                    scene_seq: self.current_scene_seq,
                });
            }
            working
        } else {
            if self.was_animating {
                self.was_animating = false;
                let _ = self.ui_tx.send(UiMsg::CompositorSettled {
                    scene_seq: self.current_scene_seq,
                });
            }
            base_scene
        };

        let canvas_epoch = render_frame.expect("ready frame").canvas_epoch;
        let chrome_backdrop_rev = render_frame.and_then(|f| f.chrome_backdrop.as_ref()).map(|c| c.revision);
        let chrome_backdrop_changed = composed && chrome_backdrop_rev != self.last_presented_chrome_backdrop;
        if !canvas_requires_commit && !chrome_backdrop_changed && !scene_needs_present(
            self.has_presented_once,
            needs_reconfig,
            force_full,
            configure_serial.is_some(),
            motion_active_before,
            self.animating,
            active_scene,
            &self.driver.damage,
        ) {
            if parent_commit_only {
                self.shared.canvas_geometry.commit_parent_only(|| self.platform.commit_main_only());
            }
            self.dirty = false;
            self.scene_replaced = false;
            self.latest_scene_presented = true;
            if let Some(frame) = render_frame && frame.scene_seq != self.last_presented_scene_seq {
                self.shared.ui.present_frame_sampled(frame, &active_scene.scrolls);
                self.last_presented_scene_seq = frame.scene_seq;
                let _ = self.ui_tx.send(UiMsg::ScenePresented { scene_seq: frame.scene_seq });
            }
            self.pending_damage.clear();
            self.dirty_input_ns = 0;
            self.latest_ui_build_ns = 0;
            return RUN_AGAIN;
        }

        if paired.is_none() && cfg.generation != self.shared.shell.layout.load().geometry_epoch { return RUN_AGAIN; }
        let gate = &self.shared.canvas_geometry;
        let acquire = || {
            self.main_target.acquire(&self.device, make_config, || {
                self.driver.damage.clear();
                self.pending_damage.mark_full();
                self.shared.telemetry.swapchain_reconfigures.fetch_add(1, Ordering::AcqRel);
            })
        };
        let acquired = if composed { Some(gate.acquire_unpaired(acquire)) } else { gate.acquire_frame_for_pair(canvas_epoch, paired.as_ref(), acquire) };
        let Some((commit, frame)) = acquired else { return RUN_AGAIN };
        let Some(frame) = frame else {
            if composed { return None; }
            return failed_acquire_backoff(
                submitted_slot_ns,
                &mut self.last_submitted_present_ns,
                self.shared.now_ns(),
            )
            .or(RUN_AGAIN);
        };

        let buffer_age = if needs_reconfig || self.pending_damage.full_redraw {
            0
        } else {
            frame.buffer_age()
        };
        let target_view = frame
            .texture()
            .create_view(&wgpu::TextureViewDescriptor::default());

        let expected_doc = render_frame.and_then(|f| f.chrome_backdrop.as_ref()).map_or([0; 16], |c| c.document);
        let compatible_backdrop = backdrop_opt.as_ref().filter(|b| b.compatible(
            expected_doc, extent.physical, cfg.generation, active_scene.display_list.blur_levels, active_scene.display_list.blur_offset));
        if self.last_backdrop_compatible != compatible_backdrop.is_some() {
            self.last_backdrop_compatible = compatible_backdrop.is_some();
            self.backdrop_revision += 1;
        }
        let backdrop_view = compatible_backdrop.map(|b| b.texture.create_view(&wgpu::TextureViewDescriptor::default()));
        let backdrop_binding = compatible_backdrop.zip(backdrop_view.as_ref()).map(|(b, v)| {
            BackdropBinding::new(v, b.extent, b.reprojection, ctk_render::BackdropSampleSpace::for_view(b.color_space, b.texture.format()))
                .with_revision(self.backdrop_revision).with_valid(&b.valid, b.cache_extent)
        });
        let sample_rects = ctk_render::glass_sample_rects(active_scene, extent.physical);
        let inv_scale = 1.0 / active_scene.display_list.scale.max(f32::EPSILON);
        self.uncovered_glass = sample_rects.iter().filter(|&&px| backdrop_binding.is_none_or(|b| !b.covers(px)))
            .map(|px| ctk_scene::Rect::new(px.x as f32 * inv_scale, px.y as f32 * inv_scale, px.width as f32 * inv_scale, px.height as f32 * inv_scale)).collect();
        let sampled_document = compatible_backdrop.filter(|_| !sample_rects.is_empty()).map_or([0; 16], |b| b.document);
        let backdrop_demand = if composed { sample_rects } else { Vec::new() };
        if let Some(outgoing) = self.outgoing_scene.take()
            && outgoing.display_list.viewport == base_scene.display_list.viewport
            && outgoing.display_list.scale == base_scene.display_list.scale
        {
            self.driver.capture_outgoing(&self.device, &self.queue, &outgoing, extent.swapchain, backdrop_binding);
            self.motion.begin_cross_fade(frame_start_ns);
        }
        self.driver.composition.fade_outgoing(self.motion.cross_fade_opacity(frame_start_ns));
        let profile = self.driver.render(
            &self.device,
            &self.queue,
            &target_view,
            extent.swapchain,
            buffer_age,
            backdrop_binding,
            Some(active_scene),
        );

        let physical = if quarter_turns % 2 == 1 { [extent.physical[1], extent.physical[0]] } else { extent.physical };
        let present_damage: Vec<wgpu::SurfaceDamageRect> = if profile.full_redraw {
            vec![wgpu::SurfaceDamageRect {
                x: 0,
                y: 0,
                width: physical[0],
                height: physical[1],
            }]
        } else {
            profile
                .present_damage
                .iter()
                .map(|r| ctk_render::rotate_to_buffer(*r, extent.swapchain, quarter_turns))
                .filter_map(|r| {
                    let x0 = r.x.min(physical[0]);
                    let y0 = r.y.min(physical[1]);
                    let x1 = (r.x.saturating_add(r.width)).min(physical[0]);
                    let y1 = (r.y.saturating_add(r.height)).min(physical[1]);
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

        let coverage = match composed {
            false => Vec::new(),
            true if self.motion.cross_fade_opacity(frame_start_ns).is_some() => vec![PixelRect::full(extent.swapchain)],
            true => ctk_render::chrome_coverage(active_scene, extent.swapchain),
        };
        let fallbacks = if composed { ctk_render::glass_fallbacks(active_scene) } else { Vec::new() };
        let ui_damage = if profile.full_redraw { vec![PixelRect::full(extent.swapchain)] } else { profile.present_damage.clone() };
        let composed_configure = composed.then_some(()).and(configure_serial).map(|serial| ctk_render::ChromeConfigure {
            generation: cfg.generation,
            serial,
            logical: extent.logical,
            physical: extent.physical,
        });
        let mut attached = true;
        commit.present(|| {
            if !composed {
                self.platform.set_main_viewport(extent.viewport_source(), extent.viewport_destination());
                if let Some(serial) = configure_serial {
                    self.platform.ack_main_configure(serial, extent.logical);
                }
            }

            self.platform.request_main_frame_callback();
            self.frame_callback_inflight = true;

            let frame_end_ns = self.shared.now_ns();
            let cpu_after = (self.thread_cpu_ms)();
            self.shared
                .compositor
                .ui_latch
                .lock()
                .unwrap()
                .observe_render_duration(frame_end_ns.saturating_sub(frame_start_ns));
            let meta = PendingFrameMeta {
                frame_start_ns,
                frame_end_ns,
                newest_input_ns: paired.as_ref().filter(|_| rendering_earlier_pair).map_or(self.dirty_input_ns, |p| p.input_ns),
                ui_build_ns: paired.as_ref().filter(|_| rendering_earlier_pair).map_or(self.latest_ui_build_ns, |p| p.ui_build_ns),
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
            register_main_presentation_feedback(&self.shared.telemetry, self.platform.as_ref(), meta, |seq| self.main_target.time_next_present(seq));

            self.output.describe();
            self.platform.flush_before_main_present();

            drop(target_view);
            attached = frame.present(
                &self.device,
                &self.queue,
                self.platform.as_ref(),
                None,
                extent.physical,
                &present_damage,
                ChromePublish {
                    geometry: cfg.generation,
                    scale,
                    corner_radius,
                    configure: composed_configure,
                    ui_damage: &ui_damage,
                    coverage,
                    fallbacks,
                    backdrop: render_frame.and_then(|f| f.chrome_backdrop.clone()),
                    backdrop_demand,
                    sampled_document,
                },
            );
            self.platform.finish_main_viewport(extent.viewport_source(), extent.viewport_destination());
            self.platform.flush_main_commit();
        });

        let presented = self.main_target.past_presentations();
        if !presented.is_empty() {
            self.shared.record_presented(self.shared.compositor.ui_clock.refresh().unwrap_or(FALLBACK_UI_PERIOD_NS), presented, []);
        }
        if submitted_slot_ns != 0 {
            self.last_submitted_present_ns = submitted_slot_ns;
        }
        self.current_extent = attached.then_some(extent);
        self.has_presented_once = true;
        self.last_presented_chrome_backdrop = chrome_backdrop_rev;
        self.configure.presented(cfg);
        if let Some(frame) = render_frame
            && (frame.scene_seq != self.last_presented_scene_seq || scroll_motion_before)
            && self.shared.ui.present_frame_sampled(frame, &active_scene.scrolls)
        {
            self.last_presented_scene_seq = frame.scene_seq;
            let _ = self.ui_tx.send(UiMsg::ScenePresented { scene_seq: frame.scene_seq });
        }
        self.dirty = rendering_earlier_pair;
        self.scene_replaced = rendering_earlier_pair;
        self.latest_scene_presented = !rendering_earlier_pair;
        if rendering_earlier_pair {
            self.pending_damage.mark_full();
        } else {
            self.pending_damage.clear();
            self.dirty_input_ns = 0;
            self.latest_ui_build_ns = 0;
        }
        if self.driver.renderer.pipelines_pending() {
            self.awaiting_pipelines = true;
            self.dirty = true;
            self.pending_damage.mark_full();
        }
        self.shared.telemetry.ui_presents.record();
        RUN_AGAIN
    }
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
    time_present: impl FnOnce(u64) -> bool,
) {
    let feedback_seq = telemetry.next_feedback_seq.fetch_add(1, Ordering::AcqRel);
    telemetry
        .pending_feedback
        .lock()
        .unwrap()
        .insert(feedback_seq, meta);
    if !platform.request_main_presentation_feedback(feedback_seq)
        && !time_present(feedback_seq)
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

fn request_until_presented(telemetry: &Arc<SharedTelemetry>, request: Arc<dyn ctk_render::RequestFeedback>) -> Arc<dyn ctk_render::RequestFeedback> {
    let telemetry = Arc::clone(telemetry);
    Arc::new(move |seq| {
        if telemetry.pending_feedback.lock().unwrap().contains_key(&seq) {
            request(seq);
        }
    })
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

    #[test]
    fn chrome_stays_translucent_where_the_backend_only_offers_post_multiplied_alpha() {
        use wgpu::CompositeAlphaMode::{Inherit, Opaque, PostMultiplied, PreMultiplied};
        let caps = |modes: &[wgpu::CompositeAlphaMode]| wgpu::SurfaceCapabilities { alpha_modes: modes.to_vec(), ..Default::default() };
        assert_eq!(super::pick_alpha_mode(&caps(&[Opaque, PreMultiplied, PostMultiplied])), PreMultiplied);
        assert_eq!(super::pick_alpha_mode(&caps(&[Opaque, PostMultiplied])), PostMultiplied);
        assert_eq!(super::pick_alpha_mode(&caps(&[Opaque, Inherit])), Inherit);
    }

    #[test]
    fn selected_buffer_description_follows_present_through_same_transfer_and_fallback() {
        use crate::platform::{ChromeOutput, OutputTransfer, PreferredOutput};
        use ctk_render::ChromeWorkingSpace::{Rec2100Pq, Srgb};
        let trace = Arc::new(std::sync::Mutex::new(Vec::new()));
        let record = |id| -> crate::platform::DescribeSurface {
            let trace = trace.clone();
            Arc::new(move || trace.lock().unwrap().push(id))
        };
        let preferred = |id| PreferredOutput {
            identity: id, encoding: ChromeOutput { transfer: OutputTransfer::Gamma22, ..Default::default() }, describe: record(id),
        };
        let mut color = SurfaceOutput { srgb: Some(record(0)), ..Default::default() };
        let mut surface = ctk_render::SurfaceComposition::new(wgpu::TextureFormat::Bgra8Unorm);
        assert_eq!(color.swapchain_space(), wgpu::SurfaceColorSpace::PassThrough);
        color.describe();
        assert!(color.update(&mut surface, Rec2100Pq, Some(preferred(1))));
        assert!(color.update(&mut surface, Rec2100Pq, Some(preferred(2))));
        color.describe();
        assert!(!color.update(&mut surface, Rec2100Pq, Some(preferred(2))));
        color.describe();
        assert!(color.update(&mut surface, Srgb, Some(preferred(3))));
        color.describe();
        assert!(!color.update(&mut surface, Srgb, None));
        let mut fallback = SurfaceOutput::default();
        assert_eq!(fallback.swapchain_space(), wgpu::SurfaceColorSpace::Srgb);
        fallback.update(&mut surface, Rec2100Pq, Some(preferred(3)));
        fallback.describe();
        assert_eq!(*trace.lock().unwrap(), [0, 2, 0]);
    }

    #[test]
    fn main_surface_uses_the_reported_allocation_for_crop_and_canvas_publication() {
        use crate::state::{CanvasEpoch, CanvasGeometryGate, ShellLayout};
        for (factor, native_logical, logical_physical) in [
            (1.0, [1025, 769], [683, 513]),
            (1.5, [683, 513], [1025, 770]),
            (2.0, [513, 385], [1366, 1026]),
        ] {

            let sizes = [
                (SurfaceSize::Physical([1025, 769]), native_logical, [1025, 769]),
                (SurfaceSize::Logical([683, 513]), [683, 513], logical_physical),
            ];
            for (size, logical, physical) in sizes {
                let shell = ShellLayout { size, scale: factor, geometry_epoch: 1, ..Default::default() };

                let cfg = SurfaceConfigure::from_layout(&shell, 1, false, 0);
                let scene = SceneTransaction::empty(ctk_scene::Size::new(logical[0] as f32, logical[1] as f32), factor as f32);
                let mut tracker = MainConfigureTracker::default();
                assert!(tracker.receive(cfg));
                let live = tracker.ready(1, Some(&scene)).unwrap();

                let extent = BucketedExtent::from_size(live.size, live.scale);

                assert_eq!(extent.physical, physical, "native pixel extent at {factor}x");
                assert_eq!(extent.viewport_source(), (0., 0., f64::from(physical[0]), f64::from(physical[1])));
                assert_eq!(extent.viewport_destination(), (logical[0] as i32, logical[1] as i32));
                let gate = CanvasGeometryGate::default();
                gate.register_owner(10);
                gate.request_geometry(1, cfg.physical_extent());
                gate.request_chrome(1);
                let epoch = CanvasEpoch { geometry: 1, chrome: 1 };
                crate::state::offer_test_pair(&gate, epoch, cfg, 1);
                let rounded = ctk::OutputScale::new(factor).physical_extent(logical);
                if rounded != physical {
                    assert!(!gate.publish_canvas_epoch(10, epoch, rounded, || panic!("wrong client extent")).unwrap());
                }
                assert_eq!(shell.physical_extent(), physical);
                assert!(gate.publish_canvas_epoch(10, epoch, shell.physical_extent(), || Ok(true)).unwrap());
                assert!(gate.can_commit(epoch));
            }
        }
    }

    #[test]
    fn main_configure_requires_latest_live_geometry_and_keeps_serial_until_present() {
        let mut tracker = MainConfigureTracker::default();
        let cfg = |generation, serial, logical_size, scale| SurfaceConfigure {
            generation, serial, size: SurfaceSize::Logical(logical_size), scale, resizing: true, input_ns: generation,
            chrome: ctk::WindowChromeState::default(),
        };
        let scene = |w, h, scale| SceneTransaction::empty(ctk_scene::Size::new(w, h), scale);
        let first = cfg(1, 100, [640, 480], 1.0);
        assert!(tracker.receive(first));
        assert!(tracker.ready(0, Some(&scene(640.0, 480.0, 1.0))).is_none());
        assert!(tracker.ready(1, Some(&scene(400.0, 300.0, 1.0))).is_none());
        assert_eq!(tracker.ready(1, Some(&scene(640.0, 480.0, 1.0))), Some(first));
        let second = cfg(2, 101, [640, 480], 1.0);
        assert!(tracker.receive(second));
        assert!(!tracker.receive(first));
        assert!(tracker.ready(1, Some(&scene(640.0, 480.0, 1.0))).is_none());
        assert!(tracker.receive(cfg(3, 0, [640, 480], 2.0)));
        assert!(tracker.ready(3, Some(&scene(640.0, 480.0, 1.0))).is_none());
        let wanted = cfg(3, 101, [640, 480], 2.0);
        let live = scene(640.0, 480.0, 2.0);
        assert_eq!(tracker.ready(3, Some(&live)), Some(wanted));
        assert_eq!(tracker.pending, Some(wanted), "acquire failure must not consume configure");
        assert_eq!(tracker.ready(3, Some(&live)), Some(wanted));
        tracker.presented(wanted);
        assert!(tracker.pending.is_none());
        assert_eq!(tracker.ready(3, Some(&live)), Some(wanted));
        assert!(tracker.receive(cfg(4, 0, [640, 480], 1.0)));
        assert_eq!(tracker.pending.unwrap().serial, 0, "never ack an already presented serial twice");
    }

    #[test]
    fn native_configure_and_chrome_advance_only_after_canvas_submission() {
        use crate::state::{CanvasEpoch, CanvasGeometryGate};
        let gate = CanvasGeometryGate::default();
        let mut tracker = MainConfigureTracker::default();
        let old = CanvasEpoch { geometry: 1, chrome: 1 };
        let next = CanvasEpoch { geometry: 2, chrome: 2 };
        gate.register_owner(10);
        gate.request_geometry(1, [640, 480]);
        gate.request_chrome(1);
        assert!(gate.publish_canvas_epoch(10, old, [640, 480], || Ok(true)).unwrap());
        assert!(gate.commit_frame(old, || {}));
        gate.set_active(10, true);
        let cfg = SurfaceConfigure {
            generation: 2, serial: 101, size: SurfaceSize::Logical([640, 480]), scale: 2.0,
            resizing: true, input_ns: 1, chrome: ctk::WindowChromeState::default(),
        };
        tracker.receive(cfg);
        gate.request_geometry(2, cfg.physical_extent());
        gate.request_chrome(2);
        let scene = SceneTransaction::empty(ctk_scene::Size::new(640.0, 480.0), 2.0);
        assert_eq!(tracker.ready(2, Some(&scene)), Some(cfg));
        assert!(!gate.can_commit(next));
        assert_eq!(tracker.pending, Some(cfg));
        let frame = crate::state::offer_test_pair(&gate, next, cfg, 2);
        assert!(!gate.publish_canvas_epoch(10, CanvasEpoch { geometry: 2, chrome: 1 }, cfg.physical_extent(), || panic!("old theme")).unwrap());
        assert!(!gate.publish_canvas_epoch(10, next, cfg.physical_extent(), || Ok(false)).unwrap());
        assert!(!gate.can_commit(next));
        assert!(gate.publish_canvas_epoch(10, next, cfg.physical_extent(), || Err("native child publication failed".into())).is_err());
        assert!(!gate.can_commit(next));
        assert!(gate.publish_canvas_epoch(10, next, cfg.physical_extent(), || Ok(true)).unwrap());
        assert!(gate.can_commit(next));
        let pair = gate.pending_pair().unwrap();
        assert!(Arc::ptr_eq(&pair.frame, &frame));
        assert!(gate.commit_frame_for_pair(next, Some(&pair), || tracker.presented(cfg)));
        assert!(tracker.pending.is_none());
    }

    use super::*;
    use crate::pacing::{INITIAL_LATCH_LEAD_NS, PresentationClock, TestPresentationClock, UiLatchPacer, next_latch_slot};

    #[test]
    fn a_ui_frame_yields_to_a_due_canvas_frame_for_at_most_one_refresh() {
        let period = 8_333_333;
        let mut content = ContentYield::default();
        assert_eq!(content.until(false, false, 1_000, period), None, "nothing due: the UI frame goes now");
        assert_eq!(content.until(true, false, 2_000, period), Some(2_000 + period), "a queued stroke frame goes to the GPU first");
        assert_eq!(content.until(true, false, 2_000 + period / 2, period), Some(2_000 + period), "the yield keeps its first deadline");
        assert_eq!(content.until(true, false, 2_000 + period, period), None, "a canvas frame that never submits holds the UI one refresh at most");
        assert_eq!(content.until(true, false, 2_000 + 3 * period, period), None);
        assert_eq!(content.until(false, false, 2_000 + 3 * period, period), None);
        assert_eq!(content.until(true, false, 2_000 + 4 * period, period), Some(2_000 + 5 * period), "the next stroke frame starts a new yield");
    }

    #[test]
    fn a_ui_frame_that_hides_the_canvas_never_waits_for_its_frames() {
        let period = 8_333_333;
        let mut content = ContentYield::default();
        assert_eq!(content.until(true, true, 2_000, period), None, "a flight over a hidden canvas goes now");
        assert_eq!(content.until(true, false, 3_000, period), Some(3_000 + period), "the shown canvas gets its yield back");
        assert_eq!(content.until(true, true, 4_000, period), None);
        assert_eq!(content.until(true, false, 5_000, period), Some(5_000 + period), "hiding the canvas ends the yield");
    }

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
    fn scroll_order_rejects_stale_ui_scroll_after_newer_shell_input() {
        let mut order = ScrollInputOrder::default();
        let tx = crate::state::push_test_scroll(&mut ctk_scene::ScrollTree::new(), ctk_scene::TransformId::ROOT);
        assert!(order.accept(tx, 10));
        assert!(!order.accept(tx, 8));
        assert!(order.accept(tx, 10));
        assert!(order.accept(tx, 11));
        order.clear_all();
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
    fn a_composed_ui_leaves_rotation_and_window_corners_to_the_canvas() {
        let composed = CompositorTarget::Composed { chrome: Arc::default() };
        let offscreen = CompositorTarget::Offscreen { format: wgpu::TextureFormat::Rgba8Unorm, texture: None };
        assert!(!composed.clips_window() && offscreen.clips_window(), "the canvas clips the composed frame once, after the UI is drawn over it");
        for turns in 0..4 {
            assert_eq!(composed.quarter_turns(turns), 0);
            assert_eq!(offscreen.quarter_turns(turns), turns);
        }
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

    struct ParentCommitFlushPlatform(Arc<crate::state::CanvasGeometryGate>);

    impl CompositorPlatform for ParentCommitFlushPlatform {
        fn create_main_surface(&self, _: &wgpu::Instance) -> Result<wgpu::Surface<'static>, String> {
            unreachable!()
        }
        fn create_popup_surface(&self, _: &wgpu::Instance, _: PopupSlot) -> Result<wgpu::Surface<'static>, String> {
            unreachable!()
        }
        fn ack_main_configure(&self, _: u32, _: [u32; 2]) {}
        fn request_main_frame_callback(&self) {}
        fn request_main_presentation_feedback(&self, _: u64) -> bool {
            false
        }
        fn set_popup_viewport(&self, _: PopupSlot, _: (f64, f64, f64, f64), _: (i32, i32)) {}
        fn request_popup_presentation_feedback(&self, _: PopupSlot, _: u64) -> bool {
            false
        }
        fn commit_main_only(&self) {}
        fn flush(&self) {
            self.0.commit_parent_only(|| {});
        }
    }

    #[test]
    fn default_present_hooks_never_reenter_the_parent_commit_held_by_the_present() {
        let gate = Arc::new(crate::state::CanvasGeometryGate::default());
        let platform = ParentCommitFlushPlatform(gate.clone());
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let presented = gate.commit_frame(crate::state::CanvasEpoch::default(), || {
                platform.flush_before_main_present();
                platform.flush_main_commit();
            });
            let _ = done.send(presented);
        });
        assert_eq!(finished.recv_timeout(std::time::Duration::from_secs(5)), Ok(true));
    }

    struct ComposingPlatform;

    impl CompositorPlatform for ComposingPlatform {
        fn composes_chrome(&self) -> bool {
            true
        }
        fn create_main_surface(&self, _: &wgpu::Instance) -> Result<wgpu::Surface<'static>, String> {
            unreachable!()
        }
        fn create_popup_surface(&self, _: &wgpu::Instance, _: PopupSlot) -> Result<wgpu::Surface<'static>, String> {
            unreachable!()
        }
        fn ack_main_configure(&self, _: u32, _: [u32; 2]) {}
        fn request_main_frame_callback(&self) {}
        fn request_main_presentation_feedback(&self, _: u64) -> bool {
            false
        }
        fn set_popup_viewport(&self, _: PopupSlot, _: (f64, f64, f64, f64), _: (i32, i32)) {}
        fn request_popup_presentation_feedback(&self, _: PopupSlot, _: u64) -> bool {
            false
        }
        fn commit_main_only(&self) {}
        fn flush(&self) {}
    }

    struct NoGpuFactory;

    impl GpuBackendFactory for NoGpuFactory {
        fn create_instance(&self) -> wgpu::Instance {
            unreachable!("a composing compositor opens nothing before the canvas GPU exists")
        }
        fn create_headless(&self, _: &wgpu::Instance) -> Result<crate::platform::GpuContext, String> {
            unreachable!("a composing compositor requests no adapter of its own")
        }
        fn create_for_surface(&self, _: &wgpu::Instance, _: &wgpu::Surface<'static>) -> Result<crate::platform::GpuContext, String> {
            unreachable!("a composing compositor requests no adapter of its own")
        }
    }

    struct WaitingForCanvasGpu {
        compositor: AwaitingCanvasGpu<crate::ui::tests::ToyApp>,
        shared: Arc<SharedState<u32>>,
        messages: mpsc::Sender<CompMsg>,
        wakes: Arc<std::sync::atomic::AtomicUsize>,
    }

    fn waiting_for_canvas_gpu() -> WaitingForCanvasGpu {
        let shared = Arc::new(SharedState::default());
        let (_slot, ui_tx, _ui_rx) = crate::ui::tests::test_ui_channel();
        let (messages, rx) = mpsc::channel();
        let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let wake = { let wakes = wakes.clone(); Arc::new(move || { wakes.fetch_add(1, Ordering::AcqRel); }) };
        let start = CompositorStart {
            prewarm: None,
            pipelines: PipelineHost::default(),
            platform: Box::new(ComposingPlatform),
            gpu_factory: Arc::new(NoGpuFactory),
            thread_cpu_ms: Arc::new(|| 0.0),
            shared: shared.clone(),
            ui_tx,
            rx,
        };
        let compositor = AwaitingCanvasGpu { start: Some(start), backlog: VecDeque::new(), wake, body: None };
        WaitingForCanvasGpu { compositor, shared, messages, wakes }
    }

    #[test]
    fn a_composing_compositor_idles_until_the_canvas_reports_its_gpu_and_never_requests_one() {
        let mut waiting = waiting_for_canvas_gpu();
        assert_eq!(waiting.compositor.handle(), Handled::Idle);
        waiting.messages.send(CompMsg::Lifecycle(crate::lifecycle::Lifecycle::Active)).unwrap();
        assert_eq!(waiting.compositor.handle(), Handled::Idle);
        assert_eq!(waiting.compositor.backlog.len(), 1, "messages that arrive before the GPU wait for the loop");
        assert_eq!(waiting.wakes.load(Ordering::Acquire), 0);
        waiting.shared.composed_chrome.open_canvas_gpu(Err("The window surface could not be created".into()));
        assert_eq!(waiting.wakes.load(Ordering::Acquire), 1, "the canvas's report wakes the compositor's loop");
        assert_eq!(waiting.compositor.handle(), Handled::Stop);
        assert_eq!(waiting.shared.telemetry.ui_presents.startup_failure().as_deref(), Some("The window surface could not be created"));
    }

    #[test]
    fn a_composing_compositor_stops_on_shutdown_while_it_waits_for_the_canvas_gpu() {
        let mut waiting = waiting_for_canvas_gpu();
        assert_eq!(waiting.compositor.handle(), Handled::Idle);
        waiting.messages.send(CompMsg::Shutdown).unwrap();
        assert_eq!(waiting.compositor.handle(), Handled::Stop);
        assert_eq!(waiting.shared.telemetry.ui_presents.startup_failure(), None);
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
        register_main_presentation_feedback(&telemetry, &immediate, sample_meta(41_000_000, 42_000_000), |_| false);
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
        register_main_presentation_feedback(&telemetry, &fallback, sample_meta(60_000_000, 61_000_000), |_| false);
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
    fn a_timed_present_waits_for_the_swapchain_to_report_when_it_was_shown() {
        let shared = crate::state::RuntimeCore::default();
        let untracked = ScriptedFeedbackPlatform {
            telemetry: shared.telemetry.clone(),
            register: false,
            deliver_immediately_at: None,
        };
        let mut timed = None;
        register_main_presentation_feedback(&shared.telemetry, &untracked, sample_meta(70_000_000, 71_000_000), |seq| {
            timed = Some(seq);
            true
        });
        assert_eq!(shared.telemetry.pending_feedback.lock().unwrap().len(), 1);
        let presented = crate::pacing::PresentedFrame { seq: timed.unwrap(), presented_ns: 90_000_000 };
        shared.record_presented(11_111_111, [presented], []);
        assert!(shared.telemetry.pending_feedback.lock().unwrap().is_empty());
        assert_eq!(shared.telemetry.window_frames.lock().unwrap().last().map(|frame| frame.presented_ns), Some(90_000_000));
    }

    #[test]
    fn a_composed_ui_frame_is_timed_by_the_first_commit_that_presents_it() {
        let shared = crate::state::RuntimeCore::default();
        let requested = Arc::new(std::sync::Mutex::new(Vec::new()));
        shared.composed_chrome.set_feedback_requester(request_until_presented(&shared.telemetry, {
            let requested = Arc::clone(&requested);
            Arc::new(move |seq| requested.lock().unwrap().push(seq))
        }));
        let untracked = ScriptedFeedbackPlatform {
            telemetry: shared.telemetry.clone(),
            register: false,
            deliver_immediately_at: None,
        };
        let register = |input_ns: u64| {
            let mut timed = 0;
            register_main_presentation_feedback(&shared.telemetry, &untracked, sample_meta(input_ns, input_ns + 1_000_000), |seq| {
                timed = seq;
                shared.composed_chrome.time_next_publish(seq)
            });
            timed
        };

        let samples = || shared.telemetry.window_frames.lock().unwrap().iter().map(|frame| (frame.newest_input_ns, frame.presented_ns)).collect::<Vec<_>>();
        let first = register(10_000_000);
        assert!(requested.lock().unwrap().is_empty(), "rendering a UI frame requests no feedback before a commit shows it");
        shared.composed_chrome.request_feedback(first);
        shared.composed_chrome.request_feedback(first);
        let second = register(20_000_000);
        shared.composed_chrome.request_feedback(second);
        shared.composed_chrome.request_feedback(second);
        shared.main_frame_presented(first, 30_000_000, 8_333_333, true);
        shared.composed_chrome.request_feedback(first);
        shared.main_frame_presented(second, 40_000_000, 8_333_333, true);
        assert_eq!(*requested.lock().unwrap(), [first, first, second, second], "every commit asks until one presents the frame");
        assert_eq!(samples(), [(10_000_000, 30_000_000), (20_000_000, 40_000_000)], "a replaced commit loses neither frame");

        let superseded = register(50_000_000);
        let shown = register(0);
        shared.composed_chrome.request_feedback(shown);
        shared.main_frame_presented(shown, 60_000_000, 8_333_333, true);
        assert!(!requested.lock().unwrap().contains(&superseded));
        assert!(shared.telemetry.pending_feedback.lock().unwrap().is_empty(), "a presented frame retires every older one");
        assert_eq!(samples().last(), Some(&(50_000_000, 60_000_000)), "the shown frame carries the input of the frame it replaced");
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
            transform: ctk_scene::TransformId::ROOT,
            parent: None,
        });
        assert!(scene_needs_present(true, false, false, false, false, false, &clip_moved, &damage));
    }

    #[test]
    fn a_popup_shows_from_its_first_frame_until_the_compositor_handles_its_close() {
        struct NoopAck;
        impl PopupAck for NoopAck {
            fn ack(&self, _: u32, _: [u32; 2]) {}
        }
        let open = |tracker: &mut PopupSlotTracker, generation: u64| {
            tracker.on_scene(generation, Arc::new(SceneTransaction::empty(ctk_scene::Size::new(180.0, 120.0), 1.0)), 10);
            tracker.on_configure(generation, PendingPopupConfigure {
                serial: generation as u32, ack: Box::new(NoopAck), logical_size: [180, 120], scale: 1.0, opened_input_ns: 10,
            });
            let frame = tracker.prepare_render(true).expect("ready");
            tracker.finish_render(&frame);
        };
        let mut tracker = PopupSlotTracker::new();
        assert!(!tracker.shows());
        open(&mut tracker, 1);
        assert!(tracker.shows());
        tracker.on_close(1);
        assert!(!tracker.shows(), "the closed popup is no longer shown");
        open(&mut tracker, 2);
        tracker.on_close(1);
        assert!(tracker.shows(), "a late close of the previous popup leaves the shown one");
    }

    #[test]
    fn a_popup_frame_that_fails_to_present_keeps_its_placement_until_a_frame_presents_at_it() {
        struct Layers(std::sync::Mutex<Vec<Rect>>);
        impl crate::shell::PopupLayers for Layers {
            fn place(&self, _: PopupSlot, rect_logical: Rect, _: f64) { self.0.lock().unwrap().push(rect_logical); }
        }
        let layers = Arc::new(Layers(std::sync::Mutex::default()));
        let (raw, comp_rx) = std::sync::mpsc::channel();
        let comp_tx = crate::state::CompSender::new(raw, Arc::new(ctk_loop::CondvarWaker::new(Arc::new(crate::platform::StdMonotonicClock))));
        let spec = crate::state::PopupOpenSpec {
            input_region: None, slot: PopupSlot::Menu, generation: 4, anchor_rect: Rect::new(0., 0., 1., 1.),
            placed_origin: Some([40., 30.]), logical_size: [180, 120], grab: true, opened_input_ns: 0,
        };
        let popups = crate::shell::InWindowPopups::new(layers.clone());
        let configure = |tracker: &mut PopupSlotTracker| {
            let Ok(CompMsg::PopupConfigure { generation, serial, ack, logical_size, scale, opened_input_ns, .. }) = comp_rx.try_recv() else {
                panic!("opening the popup configures it");
            };
            tracker.on_scene(generation, Arc::new(SceneTransaction::empty(ctk_scene::Size::new(180.0, 120.0), 1.0)), 0);
            tracker.on_configure(generation, PendingPopupConfigure { serial, ack, logical_size, scale, opened_input_ns });
        };
        let placed = popups.open(&spec, [800, 600], 1.0, &comp_tx);
        let mut tracker = PopupSlotTracker::new();
        configure(&mut tracker);
        for presents in [false, false, true] {
            let frame = tracker.prepare_render(false).expect("the popup stays ready until a frame presents");
            assert!(frame.configure.is_some(), "a frame that failed to present leaves its configure for the next one");
            assert!(layers.0.lock().unwrap().is_empty(), "the layer stays where it was until a frame presents at the new placement");
            if presents { tracker.finish_render(&frame) } else { tracker.retry(frame) }
        }
        assert_eq!(*layers.0.lock().unwrap(), [placed]);
        assert!(tracker.prepare_render(false).is_none(), "a presented popup waits for its next change");
        popups.open(&crate::state::PopupOpenSpec { generation: 5, placed_origin: Some([90., 30.]), ..spec }, [800, 600], 1.0, &comp_tx);
        configure(&mut tracker);
        let late = tracker.prepare_render(false).expect("the next popup is ready");
        popups.close(PopupSlot::Menu);
        tracker.finish_render(&late);
        assert_eq!(*layers.0.lock().unwrap(), [placed], "a frame that presents after its popup closed leaves the layer hidden");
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
        let frame_a = tracker.prepare_render(true).expect("gen 1 ready");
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
        let frame_b = tracker.prepare_render(true).expect("gen 2 survives late Close(1)");
        assert_eq!(frame_b.generation, 2);
        assert_eq!(frame_b.logical_size(), [220, 160]);
        assert_eq!(frame_b.physical_size(), [440, 320]);
        tracker.finish_render(&frame_b);

        tracker.on_close(1);
        assert!(tracker.has_extent(), "late Close(1) must not clear gen 2 extent");
        assert!(tracker.has_scene(), "late Close(1) must not clear gen 2 scene");
        tracker.on_scene(2, make_scene(220.0, 160.0, 2.0), 25);
        assert!(tracker.prepare_render(true).is_some(), "gen 2 follow-up redraw must still render");

        let mut scene_first = PopupSlotTracker::new();
        scene_first.on_scene(1, make_scene(180.0, 120.0, 1.0), 10);
        scene_first.on_configure(1, make_cfg(1, [180, 120], 1.0, 10));
        let f1 = scene_first.prepare_render(true).unwrap();
        scene_first.finish_render(&f1);

        scene_first.on_scene(2, make_scene(240.0, 180.0, 1.0), 30);
        scene_first.on_close(1);
        assert!(scene_first.has_scene(), "late Close(1) must keep already-received Scene(2)");
        assert!(!scene_first.has_extent(), "late Close(1) clears stale gen 1 extent");
        assert!(!scene_first.ready_to_render());
        scene_first.on_configure(2, make_cfg(3, [240, 180], 1.0, 30));
        let f2 = scene_first.prepare_render(true).expect("Configure(2) pairs with preserved Scene(2)");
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
