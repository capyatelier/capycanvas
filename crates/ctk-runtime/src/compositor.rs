use crate::bucket::BucketedExtent;
use crate::pacing::LatchSlot;
use crate::platform::{
    CompositorPlatform, GpuBackendFactory, Handled, JobLane, LoopBody, LoopSlot, MaybeSend, MaybeSync, PipelineCompiler,
    PopupAck, ShellJoin,
};
use ctk_loop::RUN_AGAIN;
use crate::state::{
    CompMsg, PendingFrameMeta, PendingPopupFeedback, PopupFrameSample, PopupSlot, SharedState,
    SharedTelemetry, SurfaceConfigure, SurfaceSize, TextureKey, TexturePoolSpec, UiMsg, UiSender,
};
use crate::ui::CtkApp;
use ctk::CompositorMotionState;
use ctk_render::{ChromeWorkingSpace, CompositorDriver, PassTarget, PipelineHost, SurfaceColorSpace, SurfaceComposition, UiRenderer};
use ctk_scene::{DamageTracker, PixelRect, Rect, SceneTransaction};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};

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

    fn is_empty(&self) -> bool {
        !self.full_redraw && self.dirty_rects.is_empty()
    }

    fn damage_textures(&mut self, scene: &SceneTransaction, changed: &[u64]) -> bool {
        let window = Rect::new(0.0, 0.0, scene.display_list.viewport.width, scene.display_list.viewport.height);
        let before = self.dirty_rects.len();
        self.dirty_rects.extend(scene.display_list.commands.iter()
            .filter(|cmd| matches!(cmd, ctk_scene::DrawCmd::Image { texture_id, .. } if changed.contains(texture_id)))
            .map(|cmd| cmd.world_bounds(&scene.transforms).expand(1.0).intersect(window))
            .filter(|rect| !rect.is_empty()));
        self.dirty_rects.len() > before
    }

    fn damage_upload(&mut self, scene: Option<&SceneTransaction>, pool: TexturePoolSpec, placed: PoolPlacement) -> bool {
        match pool {
            _ if !placed.refreshed => false,
            TexturePoolSpec::Direct { .. } => {
                self.mark_full();
                true
            }
            TexturePoolSpec::LruPool { .. } => scene.is_some_and(|scene| self.damage_textures(scene, &[placed.texture_id])),
        }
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

fn pick_present_mode(caps: &wgpu::SurfaceCapabilities) -> wgpu::PresentMode {
    [
        wgpu::PresentMode::Mailbox,
        wgpu::PresentMode::Fifo,
        wgpu::PresentMode::Immediate,
    ]
    .into_iter()
    .find(|mode| caps.present_modes.contains(mode))
    .unwrap_or(caps.present_modes[0])
}

enum PopupTarget {
    Surface(wgpu::Surface<'static>),
    Offscreen {
        format: wgpu::TextureFormat,
        texture: Option<wgpu::Texture>,
    },
}

enum AcquiredPopupFrame {
    Surface(wgpu::SurfaceTexture),
    Offscreen(wgpu::Texture),
}

impl AcquiredPopupFrame {
    fn texture(&self) -> &wgpu::Texture {
        match self {
            Self::Surface(frame) => &frame.texture,
            Self::Offscreen(texture) => texture,
        }
    }

    fn present(
        self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        platform: &dyn CompositorPlatform,
        slot: PopupSlot,
        physical_extent: [u32; 2],
        damage: &[wgpu::SurfaceDamageRect],
    ) -> bool {
        match self {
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

impl PopupTarget {
    fn configure(&mut self, device: &wgpu::Device, config: &wgpu::SurfaceConfiguration) {
        match self {
            Self::Surface(surface) => surface.configure(device, config),
            Self::Offscreen { format, texture } => {
                *texture = Some(retained_target(
                    device,
                    [config.width, config.height],
                    "ui offscreen target",
                    *format,
                    wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                ));
            }
        }
    }

    fn acquire(
        &mut self,
        device: &wgpu::Device,
        make_config: impl Fn() -> wgpu::SurfaceConfiguration,
    ) -> Option<AcquiredPopupFrame> {
        match self {
            Self::Surface(surface) => match surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(frame)
                | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                    Some(AcquiredPopupFrame::Surface(frame))
                }
                wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Outdated => {
                    surface.configure(device, &make_config());
                    match surface.get_current_texture() {
                        wgpu::CurrentSurfaceTexture::Success(frame)
                        | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                            Some(AcquiredPopupFrame::Surface(frame))
                        }
                        _ => None,
                    }
                }
                _ => None,
            },
            Self::Offscreen { texture, .. } => {
                texture.clone().map(AcquiredPopupFrame::Offscreen)
            }
        }
    }
}

fn retained_target(
    device: &wgpu::Device,
    extent: [u32; 2],
    label: &str,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: extent[0].max(1), height: extent[1].max(1), depth_or_array_layers: 1 },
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

    pub fn reopen(&mut self) {
        self.current_extent = None;
        self.dirty = true;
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

fn popup_surface(instance: &wgpu::Instance, platform: &dyn CompositorPlatform, slot: PopupSlot) -> Result<wgpu::Surface<'static>, String> {
    let surface = platform.create_popup_surface(instance, slot)?;
    configure_hal_ui_surface(&surface);
    Ok(surface)
}

struct PooledPopupState {
    composition: ctk_render::SurfaceComposition,
    slot: PopupSlot,
    output: SurfaceOutput,
    target: Option<PopupTarget>,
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
                    PopupTarget::Offscreen {
                        format,
                        texture: None,
                    },
                    format,
                    wgpu::CompositeAlphaMode::PreMultiplied,
                    wgpu::PresentMode::Mailbox,
                    SurfaceOutput::default(),
                )
            } else {
                let wgpu_surface = popup_surface(instance, platform, slot)?;
                let caps = wgpu_surface.get_capabilities(adapter);
                let format = pick_surface_format(&caps, platform.prefers_first_surface_format());
                let alpha_mode = pick_alpha_mode(&caps);
                let present_mode = pick_present_mode(&caps);
                (
                    PopupTarget::Surface(wgpu_surface),
                    format,
                    alpha_mode,
                    present_mode,
                    SurfaceOutput::new(&caps, format, platform, Some(slot)),
                )
            };
        Ok(Self {
            slot,
            output,
            target: Some(target),
            format,
            alpha_mode,
            present_mode,
            tracker: PopupSlotTracker::new(),
            composition: ctk_render::SurfaceComposition::new(format),
        })
    }

    fn release_gpu(&mut self) {
        self.target = None;
        self.composition.reopen();
        self.tracker.reopen();
    }

    fn open_gpu(&mut self, instance: &wgpu::Instance, platform: &dyn CompositorPlatform) -> Result<(), String> {
        self.target = Some(match platform.offscreen_format() {
            Some(format) => PopupTarget::Offscreen { format, texture: None },
            None => PopupTarget::Surface(popup_surface(instance, platform, self.slot)?),
        });
        Ok(())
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
        let Some(target) = &mut self.target else { return };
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
            target.configure(device, &make_config());
        }
        let Some(frame) = target.acquire(device, make_config) else {
            self.tracker.retry(prepared);
            return;
        };
        let target_view = frame
            .texture()
            .create_view(&wgpu::TextureViewDescriptor::default());
        let redraw = [PixelRect::full(extent.swapchain)];
        self.composition.select(renderer, device);
        let _ = renderer.prepare_scene(device, queue, &prepared.scene, extent.swapchain, None);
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
            self.slot,
            extent.physical,
            &damage,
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
        let PopupSlot::Tooltip = self.slot;
        telemetry.tooltip_popup_mapped.store(self.tracker.shows(), Ordering::Release);
    }
}

struct LruTextureSlot<T> {
    key: (u32, u64, u64),
    texture_id: u64,
    _texture: T,
    last_used: u64,
}

struct LruTexturePool<T = wgpu::Texture> {
    slots: Vec<Option<LruTextureSlot<T>>>,
    key_to_slot: HashMap<(u32, u64, u64), usize>,
    use_seq: u64,
}

impl<T> Default for LruTexturePool<T> {
    fn default() -> Self { Self { slots: Vec::new(), key_to_slot: HashMap::new(), use_seq: 0 } }
}

impl<T> LruTexturePool<T> {
    fn grow(&mut self, capacity: usize) {
        self.slots.resize_with(self.slots.len().max(capacity).max(1), || None);
    }

    fn insert(
        &mut self,
        key: (u32, u64, u64),
        base_texture_id: u64,
        texture: T,
        painted: &HashSet<u64>,
    ) -> PoolPlacement {
        self.use_seq = self.use_seq.wrapping_add(1);
        let refreshed = self.key_to_slot.get(&key).copied();
        let offscreen_lru = || self
            .slots
            .iter()
            .enumerate()
            .filter(|&(idx, _)| !painted.contains(&(base_texture_id + idx as u64)))
            .min_by_key(|(_, entry)| entry.as_ref().map_or(0, |s| s.last_used))
            .map(|(idx, _)| idx);
        let slot = if let Some(existing) = refreshed {
            existing
        } else if let Some(free) = self.slots.iter().position(Option::is_none) {
            free
        } else if let Some(lru) = offscreen_lru() {
            lru
        } else {
            self.slots.push(None);
            self.slots.len() - 1
        };
        let displaced = self.slots[slot].as_ref().filter(|old| old.key != key).map(|old| old.key);
        if let Some(old) = displaced {
            self.key_to_slot.remove(&old);
        }
        let texture_id = base_texture_id + slot as u64;
        self.slots[slot] = Some(LruTextureSlot {
            key,
            texture_id,
            _texture: texture,
            last_used: self.use_seq,
        });
        self.key_to_slot.insert(key, slot);
        PoolPlacement { texture_id, refreshed: refreshed.is_some(), displaced: displaced.is_some() }
    }

    fn bound_texture_ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.slots.iter().flatten().map(|slot| slot.texture_id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PoolPlacement {
    texture_id: u64,
    refreshed: bool,
    displaced: bool,
}

#[derive(Default)]
struct TexturePoolManager {
    direct: HashMap<u64, wgpu::Texture>,
    lru_pools: HashMap<u32, LruTexturePool>,
}

impl TexturePoolManager {
    fn bound_texture_ids(&self) -> Vec<u64> {
        self.direct.keys().copied().chain(self.lru_pools.values().flat_map(LruTexturePool::bound_texture_ids)).collect()
    }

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
        painted: &HashSet<u64>,
    ) -> Option<PoolPlacement> {
        if width == 0 || height == 0 || rgba.len() < (width * height * 4) as usize {
            return None;
        }
        let tex = upload_rgba_texture(device, queue, "ctk uploaded texture", width, height, rgba);
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        Some(match pool {
            TexturePoolSpec::Direct { texture_id } => {
                renderer.register_texture(device, texture_id, &view);
                PoolPlacement { texture_id, refreshed: self.direct.insert(texture_id, tex).is_some(), displaced: false }
            }
            TexturePoolSpec::LruPool {
                pool_id,
                base_texture_id,
                capacity,
            } => {
                let lru = self.lru_pools.entry(pool_id).or_default();
                lru.grow(capacity);
                let placed = lru.insert((key.namespace, key.id, key.sub_id), base_texture_id, tex, painted);
                renderer.register_texture(device, placed.texture_id, &view);
                placed
            }
        })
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

struct OpenGpu {
    driver: CompositorDriver,
    texture_pools: TexturePoolManager,
    _app_textures: Vec<wgpu::Texture>,
    host_texture_revisions: HashMap<u64, (u64, wgpu::Texture)>,
    last_published_backdrop: Option<Arc<ctk_render::ChromeBackdrop>>,
    current_extent: Option<BucketedExtent>,
    chrome_format: wgpu::TextureFormat,
    font_epoch: u64,
    work: GpuWorkTracker,
    _adapter: wgpu::Adapter,
    queue: wgpu::Queue,
    device: wgpu::Device,
}

impl OpenGpu {
    fn new<App: CtkApp>(
        ctk_render::CanvasGpu { adapter, device, queue }: ctk_render::CanvasGpu,
        pipelines: PipelineHost,
        prewarm: Option<&JobLane>,
        ui_tx: &UiSender<App::Snapshot, App::Query>,
    ) -> Self {
        let (renderer, app_textures, font_epoch) = open_ui_renderer::<App>(&device, &queue, pipelines, prewarm, ui_tx);
        Self {
            driver: CompositorDriver::new(&device, &queue, renderer),
            texture_pools: TexturePoolManager::default(),
            _app_textures: app_textures,
            host_texture_revisions: HashMap::new(),
            last_published_backdrop: None,
            current_extent: None,
            chrome_format: ctk_render::CHROME_FORMAT,
            font_epoch,
            work: GpuWorkTracker::default(),
            _adapter: adapter,
            queue,
            device,
        }
    }
}

struct CompositorLoop<App: CtkApp> {
    gpu: Option<OpenGpu>,
    composition: Option<SurfaceComposition>,
    tooltip_popup: PooledPopupState,
    pipelines: PipelineHost,
    prewarm: Option<JobLane>,
    awaiting_pipelines: bool,
    content_yield: ContentYield,
    frame_scene: Option<SceneTransaction>,
    presented_working_scene: bool,
    cross_fade: CrossFadeState,
    glass_classification: ctk_render::GlassClassification,
    latest_frame: Option<Arc<crate::state::Frame>>,
    active_elevated: usize,
    elevated_idle_deadline_ns: Option<u64>,
    motion: CompositorMotionState,
    scroll_order: ScrollInputOrder,
    configure: MainConfigureTracker,
    pending_damage: PendingSceneDamage,
    resident_fonts: &'static Arc<ctk::style::text_measure::ResidentFontStore>,
    current_scene_seq: u64,
    was_animating: bool,
    animating: bool,
    dirty: bool,
    scene_replaced: bool,
    latest_scene_presented: bool,
    dirty_input_ns: u64,
    latest_ui_build_ns: u64,
    tick_gate: AnimationTickGate,
    has_presented_once: bool,
    last_submitted_present_ns: u64,
    presents: bool,
    resumed: bool,
    shared: Arc<SharedState<App::Snapshot>>,
    ui_tx: UiSender<App::Snapshot, App::Query>,
    backlog: VecDeque<CompMsg>,
    rx: mpsc::Receiver<CompMsg>,
    thread_cpu_ms: Arc<dyn Fn() -> f64 + Send + Sync>,
    instance: wgpu::Instance,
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

fn hold_messages(rx: &mpsc::Receiver<CompMsg>, backlog: &mut VecDeque<CompMsg>) -> Handled {
    loop {
        match rx.try_recv() {
            Ok(CompMsg::Shutdown) | Err(mpsc::TryRecvError::Disconnected) => return Handled::Stop,
            Ok(msg) => backlog.push_back(msg),
            Err(mpsc::TryRecvError::Empty) => return Handled::Idle,
        }
    }
}

impl<App: CtkApp> LoopBody for AwaitingCanvasGpu<App> {
    fn handle(&mut self) -> Handled {
        if let Some(body) = &mut self.body {
            return body.handle();
        }
        let Some(start) = self.start.as_mut() else { return Handled::Stop };
        if hold_messages(&start.rx, &mut self.backlog) == Handled::Stop { return Handled::Stop; }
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
        match CompositorLoop::new(start, gpu, std::mem::take(&mut self.backlog)) {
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

fn open_ui_renderer<App: CtkApp>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pipelines: PipelineHost,
    prewarm: Option<&JobLane>,
    ui_tx: &UiSender<App::Snapshot, App::Query>,
) -> (UiRenderer, Vec<wgpu::Texture>, u64) {
    let mut renderer = UiRenderer::with_pipeline_host(
        device, queue, ctk_render::CHROME_FORMAT, SurfaceColorSpace::Srgb, None,
        pipelines.with_corner_curve(App::corner_curve()),
    );
    renderer.set_clips_window(false);
    let mut font_epoch = 0;
    let resident_fonts = ctk::style::text_measure::shared_resident_fonts();
    renderer.set_letter_finder(Arc::new(|layout, text, family| resident_fonts.find_letters(layout, text, family)));
    if resident_fonts.is_ready() {
        let (font_cx, epoch, _) = resident_fonts.snapshot_font_context();
        renderer.set_font_context(font_cx);
        renderer.set_text_locale(resident_fonts.locale());
        font_epoch = epoch;
    }
    let app_textures = App::register_render_nodes(device, queue, &mut renderer, ui_tx);
    let compiles = renderer.prewarm_pipelines(device);
    if let Some(lane) = prewarm {
        compiles.submit(lane);
    }
    (renderer, app_textures, font_epoch)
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
        let start = CompositorStart::<App> { prewarm, pipelines, platform, gpu_factory, thread_cpu_ms, shared, ui_tx, rx };
        Some(Box::new(AwaitingCanvasGpu {
            start: Some(start),
            backlog: VecDeque::new(),
            wake: Arc::new(move || waker.wake()),
            body: None,
        }) as Box<dyn LoopBody>)
    }))
}

fn sync_host_texture_entries<T: Clone + PartialEq>(
    latest: impl IntoIterator<Item = (u64, u64, T)>,
    host_texture_revisions: &mut HashMap<u64, (u64, T)>,
    synced_host_textures: &std::sync::Mutex<HashMap<u64, u64>>,
    settled_scene_seq: &AtomicU64,
    mut apply: impl FnMut(u64, Option<&T>) -> bool,
) -> Vec<u64> {
    let (mut changed, mut synced) = (Vec::new(), Vec::new());
    let mut present = std::collections::HashSet::new();
    for (id, revision, texture) in latest {
        present.insert(id);
        synced.push((id, revision));
        let current = (revision, texture);
        if host_texture_revisions.insert(id, current.clone()) == Some(current) {
            continue;
        }
        if apply(id, Some(&host_texture_revisions[&id].1)) {
            changed.push(id);
        }
    }
    let stale: Vec<u64> = host_texture_revisions
        .keys()
        .copied()
        .filter(|id| !present.contains(id))
        .collect();
    for id in stale {
        host_texture_revisions.remove(&id);
        if apply(id, None) {
            changed.push(id);
        }
    }
    let mut synced_map = synced_host_textures.lock().unwrap();
    if !changed.is_empty() {
        settled_scene_seq.store(0, Ordering::Release);
    }
    synced_map.clear();
    synced_map.extend(synced);
    changed
}

impl<App: CtkApp> CompositorLoop<App> {
    fn new(
        CompositorStart { prewarm, pipelines, platform, gpu_factory, thread_cpu_ms, shared, ui_tx, rx }: CompositorStart<App>,
        gpu: ctk_render::CanvasGpu,
        backlog: VecDeque<CompMsg>,
    ) -> Result<Self, String> {
        let instance = gpu_factory.create_instance();
        if let Some(committer) = platform.composed_configure_committer() {
            shared.composed_chrome.set_configure_committer(committer);
        }
        if let Some(request) = platform.composed_presentation_feedback() {
            shared.composed_chrome.set_feedback_requester(request_until_presented(&shared.telemetry, request));
        }
        let tooltip_popup =
            PooledPopupState::new(&instance, &gpu.adapter, platform.as_ref(), PopupSlot::Tooltip)?;
        let gpu = OpenGpu::new::<App>(gpu, pipelines.clone(), prewarm.as_ref(), &ui_tx);

        let presents = shared.shell.lifecycle().presents();
        shared.telemetry.ui_parked.store(!presents, Ordering::Release);
        Ok(Self {
            gpu: Some(gpu),
            composition: None,
            tooltip_popup,
            pipelines,
            prewarm,
            awaiting_pipelines: false,
            content_yield: ContentYield::default(),
            frame_scene: None,
            presented_working_scene: false,
            cross_fade: CrossFadeState::default(),
            glass_classification: ctk_render::GlassClassification::default(),
            latest_frame: None,
            active_elevated: 0,
            elevated_idle_deadline_ns: None,
            motion: CompositorMotionState::new(),
            scroll_order: ScrollInputOrder::default(),
            configure: MainConfigureTracker::default(),
            pending_damage: PendingSceneDamage::default(),
            resident_fonts: ctk::style::text_measure::shared_resident_fonts(),
            current_scene_seq: 0,
            was_animating: false,
            animating: false,
            dirty: false,
            scene_replaced: false,
            latest_scene_presented: true,
            dirty_input_ns: 0,
            latest_ui_build_ns: 0,
            tick_gate: AnimationTickGate::default(),
            has_presented_once: false,
            last_submitted_present_ns: 0,
            presents,
            resumed: false,
            shared,
            ui_tx,
            backlog,
            rx,
            thread_cpu_ms,
            instance,
            platform,
        })
    }

    fn release_gpu(&mut self) {
        let Some(gpu) = self.gpu.take() else { return };
        for texture_id in gpu.texture_pools.bound_texture_ids() {
            let _ = self.ui_tx.send(UiMsg::TextureReleased { texture_id });
        }
        let mut composition = gpu.driver.composition;
        composition.reopen();
        self.composition = Some(composition);
        self.tooltip_popup.release_gpu();
        self.awaiting_pipelines = false;
        self.active_elevated = 0;
        self.elevated_idle_deadline_ns = None;
    }

    fn open_gpu(&mut self, gpu: ctk_render::CanvasGpu) {
        let mut gpu = OpenGpu::new::<App>(gpu, self.pipelines.clone(), self.prewarm.as_ref(), &self.ui_tx);
        if let Some(composition) = self.composition.take() { gpu.driver.composition = composition; }
        self.gpu = Some(gpu);
        if let Err(error) = self.tooltip_popup.open_gpu(&self.instance, self.platform.as_ref()) {
            ctk_loop::report_error(format_args!("ctk-comp: tooltips have no surface on the new GPU: {error}"));
        }
        self.tick_gate.on_resume();
        self.pending_damage.mark_full();
        self.dirty = true;
    }

    fn sync_host_textures(&mut self) {
        let Some(source) = self.shared.telemetry.host_textures.lock().unwrap().clone() else { return };
        let Some(gpu) = &mut self.gpu else { return };
        let changed = sync_host_texture_entries(
            source.latest().into_iter().map(|t| (t.id, t.revision, t.texture)),
            &mut gpu.host_texture_revisions,
            &self.shared.telemetry.synced_host_textures,
            &self.shared.telemetry.settled_scene_seq,
            |id, texture| match texture {
                Some(texture) => {
                    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                    gpu.driver.renderer.register_texture(&gpu.device, id, &view);
                    true
                }
                None => gpu.driver.renderer.unregister_texture(id),
            },
        );
        if !changed.is_empty() { self.damage_textures(&changed); }
    }

    fn painted_textures(&self) -> HashSet<u64> {
        self.latest_frame.iter().map(|frame| &frame.scene).chain(self.cross_fade.outgoing_scene.as_ref())
            .flat_map(|scene| scene.display_list.commands.iter())
            .filter_map(|cmd| match cmd { ctk_scene::DrawCmd::Image { texture_id, .. } => Some(*texture_id), _ => None })
            .collect()
    }

    fn damage_textures(&mut self, changed: &[u64]) {
        if let Some(frame) = &self.latest_frame { self.dirty |= self.pending_damage.damage_textures(&frame.scene, changed); }
    }

    fn process(&mut self, msg: CompMsg) {
        match msg {
            CompMsg::Configure(cfg) => {
                if self.configure.receive(cfg) {
                    self.tick_gate.clear_deferred();
                    self.dirty = true;
                    self.dirty_input_ns = self.dirty_input_ns.max(cfg.input_ns);
                }
            }
            CompMsg::SurfaceWorkingSpace { surface: PopupSlot::Tooltip, space, output: preferred } => {
                if self.tooltip_popup.output.update(&mut self.tooltip_popup.composition, space, preferred) {
                    self.tooltip_popup.tracker.dirty = true;
                }
            }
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
                if self.motion.sync_from(&next_motion) && !self.cross_fade.has_outgoing_scene() {
                    let presented = if self.latest_scene_presented && self.presented_working_scene { self.frame_scene.take() } else { None };
                    let outgoing_hides = previous.as_ref().is_some_and(|prev| prev.hides_content);
                    if let Some(outgoing) = presented.or_else(|| previous.map(|prev| prev.scene.clone())) {
                        self.cross_fade.queue_outgoing(outgoing, outgoing_hides);
                    }
                }
                self.latest_scene_presented = false;
                self.motion.clear_scroll_offsets();
                self.scroll_order.clear_all();
                self.motion.last_bounds.clear();
                self.animating = next_animating;
                self.tick_gate.on_scene(next_animating);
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
                let Some(gpu) = &mut self.gpu else { return };
                if gpu.texture_pools.direct.remove(&texture_id).is_some() {
                    gpu.driver.renderer.unregister_texture(texture_id);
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
                let painted = self.painted_textures();
                let Some(gpu) = &mut self.gpu else { return };
                if let Some(placed) = gpu.texture_pools.upload(
                    &gpu.device,
                    &gpu.queue,
                    &mut gpu.driver.renderer,
                    key,
                    pool,
                    width,
                    height,
                    &rgba,
                    &painted,
                ) {
                    if placed.displaced { let _ = self.ui_tx.send(UiMsg::TextureReleased { texture_id: placed.texture_id }); }
                    let _ = self.ui_tx.send(UiMsg::TextureReady { key, texture_id: placed.texture_id });
                    self.dirty |= self.pending_damage.damage_upload(self.latest_frame.as_ref().map(|frame| &frame.scene), pool, placed);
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
                if !self.tick_gate.callback_inflight() {
                    return;
                }
                if self.motion.is_active() {
                    self.dirty = true;
                }
                if let Some(scene_seq) = self.tick_gate.on_callback_done(self.current_scene_seq, self.presents, self.animating) {
                    let _ = self.ui_tx.send(UiMsg::AnimationTick { scene_seq });
                }
            }
            CompMsg::SetHostTextures(source) => {
                *self.shared.telemetry.host_textures.lock().unwrap() = Some(source);
                self.sync_host_textures();
            }
            CompMsg::HostTexturesChanged => self.sync_host_textures(),
            CompMsg::PopupScene {
                slot: PopupSlot::Tooltip,
                generation,
                scene,
                opened_input_ns,
            } => {
                self.tooltip_popup.tracker.on_scene(generation, scene, opened_input_ns);
            }
            CompMsg::PopupConfigure {
                slot: PopupSlot::Tooltip,
                generation,
                serial,
                ack,
                logical_size,
                scale,
                opened_input_ns,
            } => {
                self.tooltip_popup.tracker.on_configure(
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
            CompMsg::PopupClose { slot: PopupSlot::Tooltip, generation } => {
                self.tooltip_popup.close(generation, &self.shared.telemetry);
                self.platform.popup_closed(PopupSlot::Tooltip, generation);
            }
            CompMsg::PopupDetach { slot: PopupSlot::Tooltip, generation } => {
                self.tooltip_popup.tracker.on_detach();
                self.tooltip_popup.publish_shown(&self.shared.telemetry);
                self.platform.popup_closed(PopupSlot::Tooltip, generation);
            }
            CompMsg::Barrier(reply) => { let _ = reply.send(()); }
            CompMsg::Lifecycle(_) | CompMsg::Shutdown => {}
        }
    }
}

impl<App: CtkApp> LoopBody for CompositorLoop<App> {
    fn handle(&mut self) -> Handled {
        let mut handled = Handled::Idle;
        let canvas_gpu = self.shared.composed_chrome.gpu();
        if canvas_gpu.as_ref().map(|gpu| &gpu.device) != self.gpu.as_ref().map(|gpu| &gpu.device) {
            self.release_gpu();
            if let Some(gpu) = canvas_gpu { self.open_gpu(gpu); }
            handled = Handled::Changed;
        }
        let Some(gpu) = &self.gpu else { return hold_messages(&self.rx, &mut self.backlog) };
        if self.awaiting_pipelines && !gpu.driver.renderer.pipelines_pending() {
            self.awaiting_pipelines = false;
            handled = Handled::Changed;
        }
        if self.shared.canvas_geometry.take_content_ready() {
            handled = Handled::Changed;
        }
        loop {
            match self.backlog.pop_front().map_or_else(|| self.rx.try_recv(), Ok) {
                Ok(CompMsg::Lifecycle(state)) => {
                    let next_presents = state.presents();
                    self.resumed |= next_presents && !self.presents;
                    if !next_presents {
                        self.tick_gate.on_hide();
                    }
                    self.presents = next_presents;
                    self.shared.telemetry.ui_parked.store(!self.presents, Ordering::Release);
                }
                Ok(CompMsg::Shutdown) => {
                    self.tick_gate.reset();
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
        const ELEVATED_IDLE_NS: u64 = 150_000_000;
        let next = self.render_frame();
        let settled = self.latest_scene_presented && !self.dirty && !self.animating && !self.motion.is_active();
        self.shared.telemetry.settled_scene_seq.store(if settled { self.current_scene_seq } else { 0 }, Ordering::Release);
        let evict = if settled && self.shared.composed_chrome.has_idle_elevated(self.active_elevated) {
            let now = self.shared.now_ns();
            let deadline = *self.elevated_idle_deadline_ns.get_or_insert(now.saturating_add(ELEVATED_IDLE_NS));
            if now >= deadline {
                self.shared.composed_chrome.evict_elevated(self.active_elevated);
                self.elevated_idle_deadline_ns = None;
                None
            } else {
                Some(deadline)
            }
        } else {
            self.elevated_idle_deadline_ns = None;
            None
        };
        match (next, evict) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
}

const FALLBACK_UI_PERIOD_NS: u64 = 16_666_667;

#[derive(Default)]
struct GpuWorkTracker { submitted: u64, completed: Arc<AtomicU64> }
impl GpuWorkTracker {
    fn caught_up(&self) -> bool { self.completed.load(Ordering::Acquire) == self.submitted }
    fn record(&mut self) -> impl FnOnce() + Send + 'static {
        self.submitted += 1;
        let (done, seq) = (Arc::clone(&self.completed), self.submitted);
        move || { done.fetch_max(seq, Ordering::Release); }
    }
}

#[derive(Default)]
struct AnimationTickGate {
    callback_inflight: bool,
    deferred_scene_seq: Option<u64>,
    allow_restart_tick: bool,
}

impl AnimationTickGate {
    fn callback_inflight(&self) -> bool { self.callback_inflight }
    fn clear_deferred(&mut self) { self.deferred_scene_seq = None; }
    fn reset(&mut self) { *self = Self::default(); }

    fn on_scene(&mut self, animating: bool) {
        self.deferred_scene_seq = None;
        if !animating { self.allow_restart_tick = false; }
    }

    fn on_hide(&mut self) {
        self.deferred_scene_seq = None;
        self.allow_restart_tick = false;
    }

    fn on_resume(&mut self) {
        self.callback_inflight = false;
        self.deferred_scene_seq = None;
        self.allow_restart_tick = true;
    }

    fn arm_callback(&mut self) -> bool {
        if self.callback_inflight { return false; }
        self.callback_inflight = true;
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn on_publish(
        &mut self, scene_seq: u64, fresh_scene: bool, animating: bool,
        armed_callback: bool, has_submitted_slot: bool, has_host_frame: bool, gpu_caught_up: bool,
    ) -> Option<u64> {
        if !animating || scene_seq == 0 {
            self.deferred_scene_seq = None;
            self.allow_restart_tick = false;
            return None;
        }
        if !fresh_scene && !std::mem::take(&mut self.allow_restart_tick) {
            return None;
        }
        if armed_callback && has_submitted_slot && !has_host_frame && gpu_caught_up {
            self.deferred_scene_seq = None;
            Some(scene_seq)
        } else {
            self.deferred_scene_seq = Some(scene_seq);
            None
        }
    }

    fn on_callback_done(&mut self, current_scene_seq: u64, visible: bool, animating: bool) -> Option<u64> {
        if !self.callback_inflight { return None; }
        self.callback_inflight = false;
        let deferred = self.deferred_scene_seq.take()?;
        (visible && animating && deferred == current_scene_seq).then_some(deferred)
    }
}

#[derive(Default)]
struct ContentYield {
    since_ns: Option<u64>,
}

impl ContentYield {
    fn until(&mut self, ui_goes: bool, content_due: bool, content_hidden: bool, now_ns: u64, period_ns: u64) -> Option<u64> {
        if !ui_goes { return None; }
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
        let gpu = self.gpu.as_mut()?;
        if self.presents && composition_awaits_pipelines(&mut gpu.driver.renderer, &mut gpu.driver.composition, &gpu.device, self.prewarm.as_ref()) {
            self.awaiting_pipelines = true;
            return None;
        }
        let resumed = std::mem::take(&mut self.resumed);
        if !self.presents {
            return None;
        }
        let space = if self.shared.composed_chrome.extended_range() { ChromeWorkingSpace::ExtendedSrgb } else { ChromeWorkingSpace::Srgb };
        if gpu.driver.composition.space() != space && gpu.driver.renderer.prepare_working_space(&gpu.device, space, self.prewarm.as_ref()) {
            self.dirty |= gpu.driver.composition.set_color_policy(space, Default::default());
        }
        if resumed {
            self.tick_gate.on_resume();
            gpu.driver.damage.clear();
            self.pending_damage.mark_full();
            self.dirty = true;
        }

        let cur_font_epoch = self.resident_fonts.epoch();
        if cur_font_epoch != gpu.font_epoch && self.resident_fonts.is_ready() {
            let (font_cx, ep, _) = self.resident_fonts.snapshot_font_context();
            gpu.driver.renderer.set_font_context(font_cx);
            gpu.driver.renderer.set_text_locale(self.resident_fonts.locale());
            gpu.font_epoch = ep;
            self.pending_damage.mark_full();
            self.dirty = true;
        }
        if self.tooltip_popup.awaits_pipelines(&mut gpu.driver.renderer, &gpu.device, self.prewarm.as_ref()) {
            self.awaiting_pipelines = true;
        } else {
            self.tooltip_popup.render_if_ready(&gpu.device, &gpu.queue, &mut gpu.driver.renderer, self.platform.as_ref(), &self.shared);
        }

        let now_ns = self.shared.now_ns();
        let mut submitted_slot_ns = 0u64;
        let mut target_present_ns = 0u64;
        let mut wait_deadline_ns: Option<u64> = None;

        let live_geometry = self.shared.shell.layout.load().geometry_epoch;
        let render_frame = self.latest_frame.as_ref();
        let ready_configure = render_frame.and_then(|frame| {
            self.configure.ready(frame.configure_generation, Some(&frame.scene)).filter(|cfg| {
                cfg.generation == live_geometry
            })
        });
        let slot_open = if ready_configure.is_none() {
            if render_frame.is_some() {
                self.tick_gate.clear_deferred();
            }
            false
        } else if !self.has_presented_once {
            self.configure.pending.is_some()
        } else if self.configure.pending.is_some() {
            true
        } else if self.dirty || self.motion.is_active() {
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
                None => self.dirty && !self.tick_gate.callback_inflight(),
            }
        } else {
            false
        };

        let yields_to_content = slot_open && self.configure.pending.is_none();
        let content_due = self.shared.canvas_geometry.content_frame_due();
        let period_ns = self.shared.compositor.ui_clock.refresh().unwrap_or(FALLBACK_UI_PERIOD_NS);
        let content_hidden = render_frame.is_some_and(|frame| frame.hides_content || frame.covers_canvas);
        if let Some(until_ns) = self.content_yield.until(yields_to_content, content_due, content_hidden, now_ns, period_ns) {
            return Some(until_ns);
        }

        let Some(cfg) = ready_configure.filter(|_| slot_open && render_frame.is_some()) else {
            return wait_deadline_ns;
        };

        let frame_start_ns = self.shared.now_ns();
        let cpu_before = (self.thread_cpu_ms)();
        let scale = cfg.scale;
        let basis_pending = self.shared.ui.presented_hits.load().geometry_generation != cfg.generation;
        let configuring = self.configure.presented.is_none_or(|prev| prev.generation != cfg.generation);
        let configure_serial = configuring.then_some(if self.configure.presented.is_some_and(|prev| prev.serial == cfg.serial) { 0 } else { cfg.serial });
        let force_full = configure_forces_full_redraw(self.configure.presented, cfg);
        let is_resizing = cfg.resizing;
        if self.configure.pending.is_some() { self.dirty_input_ns = self.dirty_input_ns.max(cfg.input_ns); }

        let extent = BucketedExtent::from_size(cfg.size, scale)
            .fitted(self.platform.crops_swapchain(), gpu.current_extent, !is_resizing && configure_serial == Some(0));
        let shell_layout = self.shared.shell.layout.load();
        let corner_radius = shell_layout.outer_corner_radius();
        let chrome_format = gpu.driver.composition.target_format();
        let needs_reconfig = extent.needs_reconfigure(gpu.current_extent) || gpu.chrome_format != chrome_format;
        if needs_reconfig {
            self.shared.composed_chrome.set_textures(&gpu.device, [(); 2].map(|_| {
                retained_target(
                    &gpu.device,
                    extent.swapchain,
                    "ui composed into canvas",
                    chrome_format,
                    ctk_render::CHROME_USAGE,
                )
            }));
            gpu.current_extent = Some(extent);
            gpu.chrome_format = chrome_format;
            gpu.driver.damage.clear();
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
        let motion_active_before = animations_active_before || self.motion.has_scroll_offsets();
        let shapes_frame = self.motion.shapes_frames();
        self.presented_working_scene = shapes_frame || !self.pending_damage.is_empty();
        let active_scene: &SceneTransaction = if self.presented_working_scene {
            let working = match self.frame_scene.as_mut() {
                Some(existing) => {
                    existing.copy_from(base_scene);
                    existing
                }
                None => self.frame_scene.insert(base_scene.clone()),
            };
            self.pending_damage.apply_to(working);
            if shapes_frame {
                let step = self.motion.apply_and_step(frame_start_ns, working);
                if !working.full_redraw && !step.dirty_rects.is_empty() {
                    merge_motion_dirty_rects(working, self.scene_replaced, &self.pending_damage.dirty_rects, &step.dirty_rects);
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

        ctk_render::classify_glass_into(active_scene, extent.physical, &mut self.glass_classification);
        let chrome_backdrop_style = render_frame.and_then(|f| f.chrome_backdrop.as_ref());
        let still = gpu.driver.glass_still(&gpu.device, &gpu.queue, render_frame.and_then(|f| f.glass_still.as_ref()), extent.swapchain);
        let backdrop_changed = match (chrome_backdrop_style, gpu.last_published_backdrop.as_deref()) {
            (None, None) => false,
            (Some(s), Some(p)) => p.revision != s.revision
                || p.regions != self.glass_classification.masks
                || p.elevated.len() != self.glass_classification.elevated.len()
                || p.elevated.iter().zip(&self.glass_classification.elevated).any(|(a, b)| a != &b.masks)
                || p.still != still
                || self.cross_fade.has_outgoing_masks(),
            _ => true,
        };
        let force_publish = should_publish_for_configure(configure_serial.is_some(), basis_pending, self.scene_replaced);
        if !backdrop_changed && !self.cross_fade.has_outgoing_scene() && !scene_needs_present(
            self.has_presented_once,
            needs_reconfig,
            force_full,
            force_publish,
            motion_active_before,
            self.animating,
            active_scene,
            &gpu.driver.damage,
        ) {
            self.dirty = false;
            self.scene_replaced = false;
            self.latest_scene_presented = true;
            self.tick_gate.clear_deferred();
            if !basis_pending {
                present_hits(&self.shared, &self.ui_tx, &self.motion, render_frame, active_scene, false);
            }
            self.pending_damage.clear();
            self.dirty_input_ns = 0;
            self.latest_ui_build_ns = 0;
            return RUN_AGAIN;
        }

        let live_layout = self.shared.shell.layout.load();
        if cfg.generation != live_layout.geometry_epoch {
            self.tick_gate.clear_deferred();
            return RUN_AGAIN;
        }
        let turned_at = live_layout.turned_at;
        let elevated_count = self.glass_classification.elevated.len();
        let (slot_idx, target_texture, elevated_textures, acquired_age, elevated_fresh) =
            self.shared.composed_chrome.acquire_layers(&gpu.device, elevated_count)?;

        let buffer_age = if needs_reconfig || self.pending_damage.full_redraw {
            0
        } else {
            acquired_age
        };
        let target_view = target_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let elevated_views: Vec<wgpu::TextureView> = elevated_textures.iter()
            .map(|tex| tex.create_view(&wgpu::TextureViewDescriptor::default()))
            .collect();

        let incoming_hides_content = render_frame.is_some_and(|frame| frame.hides_content);
        if self.configure.presented.map_or(0, |prev| prev.generation) < turned_at {
            self.cross_fade.cancel(&mut self.motion);
        }
        let cross_fade = self.cross_fade.prepare_frame(
            &mut self.motion,
            incoming_hides_content,
            base_scene,
            frame_start_ns,
            period_ns,
            |outgoing| {
                let out_cls = ctk_render::classify_glass(outgoing, extent.physical);
                gpu.driver.capture_outgoing(&gpu.device, &gpu.queue, outgoing, extent.swapchain);
                out_cls.masks.into_iter()
                    .chain(out_cls.elevated.into_iter().flat_map(|e| e.masks))
                    .map(tag_outgoing_mask)
                    .collect()
            },
        );
        gpu.driver.composition.fade_outgoing(cross_fade);
        let rendered = gpu.driver.render_layers(
            &gpu.device,
            &gpu.queue,
            slot_idx,
            &target_view,
            &elevated_views,
            elevated_fresh,
            extent.swapchain,
            buffer_age,
            Some(active_scene),
        );
        let profile = rendered.profile;
        let _ = gpu.device.poll(wgpu::PollType::Poll);
        let earlier_gpu_done = gpu.work.caught_up();
        gpu.queue.on_submitted_work_done(gpu.work.record());

        let total_cmds = active_scene.display_list.commands.len();
        let splits: Vec<usize> = self.glass_classification.elevated.iter().map(|e| e.split_idx).collect();
        let base_end = splits.first().copied().unwrap_or(total_cmds);
        let coverage = if cross_fade.is_some() {
            vec![PixelRect::full(extent.swapchain)]
        } else {
            ctk_render::chrome_coverage_range(active_scene, 0..base_end, extent.swapchain)
        };
        let elevated_layers: Vec<ctk_render::ElevatedChromeLayer> = elevated_textures.into_iter().enumerate()
            .map(|(k, texture)| {
                let start = splits[k];
                let end = splits.get(k + 1).copied().unwrap_or(total_cmds);
                let layer_cov = ctk_render::chrome_coverage_range(active_scene, start..end, extent.swapchain);
                ctk_render::ElevatedChromeLayer { texture, coverage: layer_cov }
            })
            .collect();
        let fallbacks = self.glass_classification.fallbacks.clone();
        let published_backdrop = chrome_backdrop_style.map(|style| {
            let regions = merge_cross_fade_masks(self.cross_fade.outgoing_masks(), &self.glass_classification.masks, cross_fade);
            let elevated = self.glass_classification.elevated.iter().map(|e| e.masks.clone()).collect();
            let next = ctk_render::ChromeBackdrop {
                revision: style.revision, document: style.document, surround: style.surround,
                blur_levels: style.blur_levels, blur_offset: style.blur_offset, regions, elevated, still,
                blurs_artwork: style.blurs_artwork,
            };
            match gpu.last_published_backdrop.as_ref() {
                Some(prev) if **prev == next => Arc::clone(prev),
                _ => {
                    #[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "ChromeBackdrop uses Arc across native threads while Wasm textures are single-threaded"))]
                    let next = Arc::new(next);
                    gpu.last_published_backdrop = Some(Arc::clone(&next));
                    next
                }
            }
        });
        if published_backdrop.is_none() { gpu.last_published_backdrop = None; }
        let ui_damage = rendered.base_damage;
        let elevated_damage = rendered.elevated_damage;
        let composed_configure = configure_serial.map(|serial| ctk_render::ChromeConfigure {
            generation: cfg.generation,
            serial,
            logical: extent.logical,
            physical: extent.physical,
        });

        let armed_callback = self.tick_gate.arm_callback();
        if armed_callback {
            self.platform.request_main_frame_callback();
        }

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
            newest_input_ns: self.dirty_input_ns,
            ui_build_ns: self.latest_ui_build_ns,
            target_present_ns,
            logical_size: extent.logical,
            cpu_prepare_ns: profile.cpu_prepare_ns,
            cpu_encode_ns: profile.cpu_encode_ns,
            cpu_submit_ns: profile.cpu_submit_ns,
            gpu_pass_ns: profile.gpu_pass_ns,
            alloc_count: profile.alloc_count,
            swapchain_reconfigured: needs_reconfig,
            thread_cpu_ms: (cpu_after - cpu_before).max(0.0),
            menu_visual: menu_frame_visual(active_scene),
        };
        register_main_presentation_feedback(&self.shared.telemetry, meta, |seq| {
            self.shared.composed_chrome.time_next_publish(seq)
        });

        self.platform.flush_before_main_present();

        drop(elevated_views);
        drop(target_view);
        self.active_elevated = elevated_layers.len();
        let (covers_canvas, hides_content) = self.cross_fade.published_coverage(
            render_frame.is_some_and(|frame| frame.covers_canvas),
            incoming_hides_content,
            cross_fade,
        );
        let on_commit = basis_pending
            .then(|| present_hits(&self.shared, &self.ui_tx, &self.motion, render_frame, active_scene, true))
            .flatten();
        let previous_presented = self.shared.composed_chrome.publish(
            &target_texture,
            elevated_layers,
            cfg.generation,
            turned_at,
            extent.physical,
            scale,
            corner_radius,
            composed_configure,
            &ui_damage,
            &elevated_damage,
            coverage,
            fallbacks,
            published_backdrop,
            covers_canvas,
            hides_content,
            on_commit,
        );
        self.platform.flush_main_commit();

        if submitted_slot_ns != 0 {
            self.last_submitted_present_ns = submitted_slot_ns;
        }
        gpu.current_extent = Some(extent);
        self.has_presented_once = true;
        self.configure.presented(cfg);
        if !basis_pending {
            present_hits(&self.shared, &self.ui_tx, &self.motion, render_frame, active_scene, false);
        }
        if let Some(frame) = render_frame
            && let Some(scene_seq) = self.tick_gate.on_publish(
                frame.scene_seq,
                self.scene_replaced,
                self.animating,
                armed_callback,
                submitted_slot_ns != 0,
                self.shared.host_frame().is_some(),
                earlier_gpu_done && previous_presented,
            )
        {
            let _ = self.ui_tx.send(UiMsg::AnimationTick { scene_seq });
        }
        self.dirty = false;
        self.scene_replaced = false;
        self.latest_scene_presented = true;
        self.pending_damage.clear();
        self.dirty_input_ns = 0;
        self.latest_ui_build_ns = 0;
        if gpu.driver.renderer.pipelines_pending() {
            self.awaiting_pipelines = true;
            self.dirty = true;
            self.pending_damage.mark_full();
        }
        self.shared.telemetry.ui_presents.record();
        RUN_AGAIN
    }
}

fn present_hits<S: ctk_loop::MaybeSend + ctk_loop::MaybeSync + 'static, Q: ctk_loop::MaybeSend + 'static>(
    shared: &Arc<SharedState<S>>,
    ui_tx: &UiSender<S, Q>,
    motion: &CompositorMotionState,
    frame: Option<&Arc<crate::state::Frame>>,
    active_scene: &SceneTransaction,
    defer: bool,
) -> Option<ctk_render::ChromeAcceptance> {
    let prev = (!defer).then(|| shared.ui.presented_hits.load());
    let sampled = shared.ui.sample_frame_with_motion(
        frame?.as_ref(),
        &active_scene.scrolls,
        &active_scene.transforms,
        |key| motion.is_scroll_coasting(key),
        prev.as_deref().map(|p| &**p),
    )?;
    let install = |shared: &SharedState<S>, ui_tx: &UiSender<S, Q>, sampled: crate::state::SampledPresentation| {
        let scene_seq = sampled.snapshot.scene_seq;
        if shared.ui.install_presented(sampled) {
            let _ = ui_tx.send(UiMsg::ScenePresented { scene_seq });
        }
    };
    if defer {
        let shared = Arc::downgrade(shared);
        let ui_tx = ui_tx.clone();
        Some(Box::new(move || {
            if let Some(shared) = shared.upgrade() {
                install(&shared, &ui_tx, sampled);
            }
        }))
    } else {
        install(shared, ui_tx, sampled);
        None
    }
}

fn merge_motion_dirty_rects(working: &mut SceneTransaction, scene_replaced: bool, pending: &[Rect], step: &[Rect]) {
    if !scene_replaced {
        working.dirty_rects.clear();
        working.dirty_rects.extend_from_slice(step);
        working.dirty_rects.extend_from_slice(pending);
    } else {
        working.dirty_rects.extend_from_slice(step);
    }
}

fn should_publish_for_configure(configuring: bool, basis_pending: bool, scene_replaced: bool) -> bool {
    configuring || (basis_pending && scene_replaced)
}

fn configure_forces_full_redraw(prev: Option<SurfaceConfigure>, cfg: SurfaceConfigure) -> bool {
    prev.is_none_or(|prev| {
        prev.generation != cfg.generation
            && (prev.size != cfg.size
                || prev.scale.to_bits() != cfg.scale.to_bits()
                || prev.rotation != cfg.rotation)
    })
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
    meta: PendingFrameMeta,
    time_present: impl FnOnce(u64) -> bool,
) {
    let feedback_seq = telemetry.next_feedback_seq.fetch_add(1, Ordering::AcqRel);
    telemetry
        .pending_feedback
        .lock()
        .unwrap()
        .insert(feedback_seq, meta);
    if !time_present(feedback_seq)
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
            .push(meta.into_sample(frame_end_ns, false));
    }
}

pub fn menu_frame_visual(scene: &SceneTransaction) -> Option<crate::state::MenuFrameVisual> {
    let menu_layer_id = ctk::hash_key("popup-menu-cascade");
    let layer = scene.display_list.layers.iter().find(|l| {
        l.reserved_elevated && l.id == menu_layer_id && l.start < l.end
    })?;
    let opacity = scene.effects.effective_opacity(layer.effect);
    let menu = scene.hit_regions.menu();
    Some(crate::state::MenuFrameVisual {
        generation: menu.map(|m| m.generation),
        rows_id: menu.and_then(|m| m.panes.first().map(|p| p.rows_id)),
        revision: layer.revision,
        visible: opacity > 0.001,
        exiting: menu.is_none(),
    })
}

#[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "RequestFeedback uses Arc across native threads while Wasm callbacks are single-threaded"))]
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
                generation: pending.generation,
                opened_input_ns: pending.opened_input_ns,
                presented_ns: pending.presented_fallback_ns,
            });
    }
}

#[derive(Default)]
pub(crate) struct CrossFadeState {
    outgoing_scene: Option<SceneTransaction>,
    outgoing_hides_content: bool,
    active_hides_content: bool,
    outgoing_masks: Vec<ctk_render::BackdropMask>,
}

impl CrossFadeState {
    fn has_outgoing_scene(&self) -> bool {
        self.outgoing_scene.is_some()
    }

    fn has_outgoing_masks(&self) -> bool {
        !self.outgoing_masks.is_empty()
    }

    fn outgoing_masks(&self) -> &[ctk_render::BackdropMask] {
        &self.outgoing_masks
    }

    pub(crate) fn queue_outgoing(&mut self, scene: SceneTransaction, hides_content: bool) {
        self.outgoing_hides_content = hides_content;
        self.outgoing_scene = Some(scene);
    }

    pub(crate) fn cancel(&mut self, motion: &mut CompositorMotionState) {
        self.outgoing_scene = None;
        motion.cancel_cross_fade();
        self.outgoing_masks.clear();
        self.active_hides_content = false;
    }

    pub(crate) fn prepare_frame(
        &mut self,
        motion: &mut CompositorMotionState,
        incoming_hides_content: bool,
        base_scene: &SceneTransaction,
        frame_start_ns: u64,
        period_ns: u64,
        capture: impl FnOnce(&SceneTransaction) -> Vec<ctk_render::BackdropMask>,
    ) -> Option<f32> {
        if incoming_hides_content && self.outgoing_scene.is_some() && !self.outgoing_hides_content {
            self.cancel(motion);
        }
        if let Some(outgoing) = self.outgoing_scene.take()
            && outgoing.display_list.viewport == base_scene.display_list.viewport
            && outgoing.display_list.scale == base_scene.display_list.scale
        {
            self.outgoing_masks = capture(&outgoing);
            motion.begin_cross_fade(frame_start_ns.saturating_sub(period_ns));
            self.active_hides_content = self.outgoing_hides_content;
        }
        if incoming_hides_content
            && !self.active_hides_content
            && motion.cross_fade_opacity(frame_start_ns).is_some()
        {
            self.cancel(motion);
        }
        let cross_fade = motion.cross_fade_opacity(frame_start_ns);
        if cross_fade.is_none() {
            self.outgoing_masks.clear();
            self.active_hides_content = false;
        }
        cross_fade
    }

    pub(crate) fn published_coverage(
        &self,
        incoming_covers_canvas: bool,
        incoming_hides_content: bool,
        cross_fade: Option<f32>,
    ) -> (bool, bool) {
        let covers_canvas = cross_fade.is_none() && incoming_covers_canvas;
        let hides_content = incoming_hides_content && (cross_fade.is_none() || self.active_hides_content);
        (covers_canvas, hides_content)
    }
}

pub(crate) fn tag_outgoing_mask(m: ctk_render::BackdropMask) -> ctk_render::BackdropMask {
    let tag = m.mesh_id != 0 || matches!(m.shape, ctk_render::BackdropMaskShape::Rail { .. });
    ctk_render::BackdropMask { mesh_id: if tag { m.mesh_id | (1 << 63) } else { 0 }, ..m }
}

pub(crate) fn merge_cross_fade_masks(
    outgoing: &[ctk_render::BackdropMask],
    incoming: &[ctk_render::BackdropMask],
    cross_fade: Option<f32>,
) -> Vec<ctk_render::BackdropMask> {
    match cross_fade {
        Some(a) if !outgoing.is_empty() => outgoing
            .iter()
            .map(|m| ctk_render::BackdropMask { strength: m.strength * a, ..*m })
            .chain(incoming.iter().copied())
            .collect(),
        _ => incoming.to_vec(),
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
    fn main_surface_uses_the_reported_allocation_for_crop_and_extent() {
        use crate::state::ShellLayout;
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
                assert_eq!(extent.viewport_destination(), (logical[0], logical[1]));
                assert_eq!(shell.physical_extent(), physical);
            }
        }
    }

    #[test]
    fn main_configure_requires_latest_live_geometry_and_keeps_serial_until_present() {
        let mut tracker = MainConfigureTracker::default();
        let cfg = |generation, serial, logical_size, scale| SurfaceConfigure {
            generation, serial, size: SurfaceSize::Logical(logical_size), scale, resizing: true, input_ns: generation,
            chrome: ctk::WindowChromeState::default(), rotation: Some(crate::state::DisplayRotation::R0),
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

    use super::*;
    use crate::pacing::{INITIAL_LATCH_LEAD_NS, PresentationClock, TestPresentationClock, UiLatchPacer, next_latch_slot};

    #[test]
    fn a_ui_frame_yields_to_a_due_canvas_frame_for_at_most_one_refresh() {
        let period = 8_333_333;
        let mut content = ContentYield::default();
        assert_eq!(content.until(true, false, false, 1_000, period), None, "nothing due: the UI frame goes now");
        assert_eq!(content.until(true, true, false, 2_000, period), Some(2_000 + period), "a queued stroke frame goes to the GPU first");
        assert_eq!(content.until(true, true, false, 2_000 + period / 2, period), Some(2_000 + period), "the yield keeps its first deadline");
        assert_eq!(content.until(true, true, false, 2_000 + period, period), None, "a canvas frame that never submits holds the UI one refresh at most");
        assert_eq!(content.until(true, true, false, 2_000 + 3 * period, period), None);
        assert_eq!(content.until(true, false, false, 2_000 + 3 * period, period), None);
        assert_eq!(content.until(true, true, false, 2_000 + 4 * period, period), Some(2_000 + 5 * period), "the next stroke frame starts a new yield");
    }

    #[test]
    fn ui_frames_keep_their_rate_when_each_canvas_frame_is_submitted_after_their_slot_closes() {
        let period = 16_666_667;
        let clock = TestPresentationClock::default();
        let first = 100_000_000_000u64;
        clock.observe(first, period);
        let (mut pacer, mut content) = (UiLatchPacer::default(), ContentYield::default());
        let (mut submitted, mut shown_at) = (0, Vec::new());
        for step in 0..600 {
            let now_ns = first + step * 1_000_000;
            let content_due = (now_ns - first) % period < 3_000_000 || (now_ns - first) % period > 13_000_000;
            let slot = pacer.slot(&clock, now_ns, submitted).unwrap();
            let open = matches!(slot, LatchSlot::Open { .. });
            if content.until(open, content_due, false, now_ns, period).is_none() && let LatchSlot::Open { present_ns, .. } = slot {
                submitted = present_ns;
                shown_at.push(now_ns);
            }
        }
        let longest = shown_at.windows(2).map(|pair| pair[1] - pair[0]).max().unwrap_or(u64::MAX);
        assert!(longest <= 2 * period, "the UI stood still for {} ms with {} frames shown", longest / 1_000_000, shown_at.len());
        assert!(shown_at.len() >= 30, "only {} of 36 frames shown", shown_at.len());
    }

    #[test]
    fn a_ui_frame_that_hides_the_canvas_never_waits_for_its_frames() {
        let period = 8_333_333;
        let mut content = ContentYield::default();
        assert_eq!(content.until(true, true, true, 2_000, period), None, "a flight over a hidden canvas goes now");
        assert_eq!(content.until(true, true, false, 3_000, period), Some(3_000 + period), "the shown canvas gets its yield back");
        assert_eq!(content.until(true, true, true, 4_000, period), None);
        assert_eq!(content.until(true, true, false, 5_000, period), Some(5_000 + period), "hiding the canvas ends the yield");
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
    fn animated_publish_authorizes_one_successor_build_before_callback() {
        use crate::lifecycle::Lifecycle;
        use crate::pacing::NullPresentationClock;
        use crate::platform::RuntimeClock;
        use crate::state::Delivery;
        use crate::ui::tests::{ToyQuery, spawn_toy_ui, sync_ui_barrier};
        use std::sync::atomic::AtomicU64;

        struct StepClock(AtomicU64);
        impl RuntimeClock for StepClock {
            fn now_ns(&self) -> u64 { self.0.load(Ordering::Acquire) }
        }

        let period = 11_111_111u64;
        let target0 = 110_000_000u64;
        let target1 = target0 + period;
        let runtime_clock = Arc::new(StepClock(AtomicU64::new(107_000_000)));
        let ui_clock = Arc::new(TestPresentationClock::default());
        ui_clock.observe(target0, period);
        let shared = Arc::new(SharedState::<u32>::with_clocks(runtime_clock.clone(), ui_clock.clone()));
        let crate::ui::tests::ToyUiHarness { ui_tx, comp_rx, events, handle } = spawn_toy_ui(shared.clone());

        let drain_scene = |rx: &mpsc::Receiver<CompMsg>| -> (u64, bool) {
            rx.try_iter().filter_map(|msg| match msg {
                CompMsg::Scene { frame, animating, .. } => Some((frame.scene_seq, animating)),
                _ => None,
            }).last().expect("submitted scene")
        };

        ui_tx.send(UiMsg::Snapshot(Arc::new(1))).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        let (s1, anim1) = drain_scene(&comp_rx);
        assert!(anim1);

        let mut pacer = UiLatchPacer::default();
        pacer.observe_render_duration(2_800_000);
        let mut gate = AnimationTickGate::default();
        let mut callback_requests = 0u32;
        let mut last_submitted = target0 - period;

        let slot1 = pacer.slot(ui_clock.as_ref(), 107_000_000, last_submitted).unwrap();
        let LatchSlot::Open { present_ns: p1, paced: paced1 } = slot1 else { panic!("expected open at 107ms: {slot1:?}") };
        assert_eq!(p1, target0);
        assert!(!paced1);
        let armed1 = gate.arm_callback();
        assert!(armed1);
        callback_requests += u32::from(armed1);
        last_submitted = p1;
        let early_tick = gate.on_publish(s1, true, anim1, armed1, p1 != 0, false, true);

        let callback_at = 119_400_000u64;
        let (tick_seq, scene2_ready_ns) = match early_tick {
            Some(seq) => (seq, 112_000_000u64),
            None => {
                let seq = gate.on_callback_done(s1, true, anim1).expect("fallback tick on callback");
                (seq, callback_at + 2_900_000)
            }
        };
        ui_tx.send(UiMsg::AnimationTick { scene_seq: tick_seq }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        let (s2, anim2) = drain_scene(&comp_rx);
        assert!(s2 > s1 && anim2);
        gate.on_scene(anim2);

        let slot2_at_ready = pacer.slot(ui_clock.as_ref(), scene2_ready_ns, last_submitted).unwrap();
        let (start2_ns, p2) = match slot2_at_ready {
            LatchSlot::Wait(latch_ns) => {
                let LatchSlot::Open { present_ns, .. } = pacer.slot(ui_clock.as_ref(), latch_ns, last_submitted).unwrap() else {
                    panic!("latch must open at {latch_ns}")
                };
                (latch_ns, present_ns)
            }
            LatchSlot::Open { present_ns, .. } => (scene2_ready_ns, present_ns),
        };
        assert_eq!(early_tick, Some(s1), "first animated publish must tick before the 119.4ms callback (ready={scene2_ready_ns}, target={p2})");
        assert!(start2_ns > 117_000_000 && start2_ns < 117_600_000, "successor latch near 117.3ms, got {start2_ns}");
        assert_eq!(p2, target1, "successor must target 121.11ms, not 132.22ms");

        let armed2 = gate.arm_callback();
        assert!(!armed2, "at most one native callback request in flight");
        callback_requests += u32::from(armed2);
        assert_eq!(callback_requests, 1);
        last_submitted = p2;
        assert_eq!(gate.on_publish(s2, true, anim2, armed2, p2 != 0, false, true), None, "successor before callback must defer");
        assert_eq!(gate.on_callback_done(s2, true, anim2), Some(s2), "callback releases deferred successor once");
        assert_eq!(gate.on_callback_done(s2, true, anim2), None, "spurious callback without request is ignored");
        ui_tx.send(UiMsg::AnimationTick { scene_seq: s2 }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        let (s3, anim3) = drain_scene(&comp_rx);
        assert!(s3 > s2 && anim3);

        gate.on_scene(anim3);
        let armed3 = gate.arm_callback();
        assert!(armed3);
        assert_eq!(gate.on_publish(s3, true, anim3, armed3, true, false, true), Some(s3));
        assert_eq!(gate.on_callback_done(s3, true, anim3), None, "completion before successor emits no extra tick");
        let armed4 = gate.arm_callback();
        assert!(armed4);
        assert_eq!(gate.on_publish(s3 + 1, true, true, armed4, true, false, true), Some(s3 + 1));

        let armed_dup = gate.arm_callback();
        assert!(!armed_dup);
        assert_eq!(gate.on_publish(s3 + 2, true, true, armed_dup, true, false, true), None);
        gate.on_scene(true);
        assert_eq!(gate.on_callback_done(s3 + 3, true, true), None, "superseding scene cancels old deferred tick");

        let ticks_before = events.lock().unwrap().iter().filter(|t| **t == "animation_tick").count();
        ui_tx.send(UiMsg::AnimationTick { scene_seq: s1 }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(events.lock().unwrap().iter().filter(|t| **t == "animation_tick").count(), ticks_before, "stale scene_seq tick is discarded");
        assert!(comp_rx.try_iter().next().is_none());

        assert!(gate.arm_callback());
        assert_eq!(gate.on_publish(s3, true, true, true, true, false, true), Some(s3));
        assert_eq!(gate.on_callback_done(s3, true, true), None);
        assert!(gate.arm_callback());
        assert_eq!(gate.on_publish(s3, false, true, true, true, false, true), None, "repeated motion on same scene issues no second tick");
        assert_eq!(gate.on_callback_done(s3, true, true), None);
        assert!(gate.arm_callback());
        assert_eq!(gate.on_publish(s3, true, true, false, true, false, true), None);
        assert_eq!(gate.on_publish(s3, false, true, false, true, false, true), None);
        assert_eq!(gate.on_callback_done(s3, true, true), Some(s3), "repeated motion preserves pending deferred tick once");

        ui_tx.send(UiMsg::App(ToyQuery::SetAnimating(false), Delivery::BeforeRender)).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        let (s_idle, anim_idle) = drain_scene(&comp_rx);
        assert!(!anim_idle);
        assert!(gate.arm_callback());
        assert_eq!(gate.on_publish(s_idle, true, true, false, true, false, true), None);
        gate.on_scene(anim_idle);
        assert_eq!(gate.on_publish(s_idle, true, anim_idle, false, true, false, true), None);
        assert_eq!(gate.on_callback_done(s_idle, true, anim_idle), None, "settled scene issues no tick");

        ui_tx.send(UiMsg::App(ToyQuery::SetAnimating(true), Delivery::BeforeRender)).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        let (s_live, _) = drain_scene(&comp_rx);
        shared.shell.set_lifecycle(Lifecycle::Hidden);
        let hidden_ticks = events.lock().unwrap().iter().filter(|t| **t == "animation_tick").count();
        ui_tx.send(UiMsg::AnimationTick { scene_seq: s_live }).unwrap();
        let _ = sync_ui_barrier(&ui_tx);
        assert_eq!(events.lock().unwrap().iter().filter(|t| **t == "animation_tick").count(), hidden_ticks, "tick while hidden is discarded");
        assert!(gate.arm_callback());
        assert_eq!(gate.on_publish(s_live, true, true, false, true, false, true), None);
        gate.on_hide();
        assert_eq!(gate.on_callback_done(s_live, false, true), None, "hide clears deferred tick");
        gate.on_resume();
        let _ = pacer.slot(ui_clock.as_ref(), last_submitted + 1_000_000, last_submitted);
        assert!(gate.arm_callback());
        assert_eq!(gate.on_publish(s_live, false, true, true, true, false, true), Some(s_live), "resume permits one restart on same seq after latch wait");
        assert_eq!(gate.on_callback_done(s_live, true, true), None);
        assert!(gate.arm_callback());
        assert_eq!(gate.on_publish(s_live, false, true, true, true, false, true), None, "restart permission is consumed");
        assert_eq!(gate.on_callback_done(s_live, true, true), None);

        assert!(gate.arm_callback());
        assert_eq!(gate.on_publish(s_live, true, true, false, true, false, true), None);
        gate.clear_deferred();
        assert_eq!(gate.on_callback_done(s_live, true, true), None, "geometry invalidation clears deferred tick");
        assert!(gate.arm_callback());
        assert_eq!(gate.on_publish(s_live, true, true, false, true, false, true), None);
        gate.reset();
        assert_eq!(gate.on_callback_done(s_live, true, true), None, "shutdown clears callback and deferred tick");

        let period_60 = 16_666_667u64;
        ui_clock.observe(last_submitted, period_60);
        let LatchSlot::Wait(latch_60) = pacer.slot(ui_clock.as_ref(), last_submitted + 1_000_000, last_submitted).unwrap() else {
            panic!("expected latch wait after refresh change to 60Hz")
        };
        let LatchSlot::Open { present_ns: p_60, .. } = pacer.slot(ui_clock.as_ref(), latch_60, last_submitted).unwrap() else {
            panic!("expected open on new 60Hz grid")
        };
        assert_eq!(p_60, last_submitted + period_60, "refresh change targets live 60Hz grid");

        let no_grid = NullPresentationClock;
        assert!(pacer.slot(&no_grid, last_submitted + 1_000_000, last_submitted).is_none());
        assert!(gate.arm_callback());
        assert!(gate.callback_inflight());
        assert_eq!(gate.on_publish(s_live, true, true, true, false, false, true), None, "no grid defers to callback");
        assert_eq!(gate.on_callback_done(s_live, true, true), Some(s_live));
        assert!(gate.arm_callback());
        assert_eq!(gate.on_publish(s_live, true, true, true, true, true, true), None, "host frame defers to callback");
        assert_eq!(gate.on_callback_done(s_live, true, true), Some(s_live));

        let mut gpu_work = GpuWorkTracker::default();
        assert!(gpu_work.caught_up());
        let done1 = gpu_work.record();
        let done2 = gpu_work.record();
        assert!(!gpu_work.caught_up(), "pending GPU submissions signal backlog");
        assert!(gate.arm_callback());
        assert_eq!(gate.on_publish(s_live, true, true, true, true, false, gpu_work.caught_up()), None, "GPU backlog defers early tick to callback");
        assert_eq!(gate.on_callback_done(s_live, true, true), Some(s_live), "callback releases tick deferred by GPU backlog");
        assert_eq!(gate.on_callback_done(s_live, true, true), None);
        done1();
        assert!(!gpu_work.caught_up(), "earlier completion leaves later submission pending");
        assert!(gate.arm_callback());
        assert_eq!(gate.on_publish(s_live, true, true, true, true, false, gpu_work.caught_up()), None);
        assert_eq!(gate.on_callback_done(s_live, true, true), Some(s_live));
        done2();
        assert!(gpu_work.caught_up(), "all completed GPU submissions clear backlog");
        assert!(gate.arm_callback());
        assert_eq!(gate.on_publish(s_live, true, true, true, true, false, gpu_work.caught_up()), Some(s_live), "caught-up GPU ticks early again");
        assert_eq!(gate.on_callback_done(s_live, true, true), None);

        shared.shell.set_lifecycle(Lifecycle::Active);
        ui_tx.send(UiMsg::Shutdown).unwrap();
        handle.join();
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
        assert_eq!(pick_present_mode(&mailbox_caps), wgpu::PresentMode::Mailbox);
        assert_eq!(pick_present_mode(&fifo_only_caps), wgpu::PresentMode::Fifo);
    }

    struct ScriptedFeedbackPlatform {
        telemetry: Arc<SharedTelemetry>,
        register: bool,
        deliver_immediately_at: Option<u64>,
    }

    impl CompositorPlatform for ScriptedFeedbackPlatform {
        fn create_popup_surface(
            &self,
            _: &wgpu::Instance,
            _: PopupSlot,
        ) -> Result<wgpu::Surface<'static>, String> {
            unreachable!()
        }
        fn request_main_frame_callback(&self) {}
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
                        generation: pending.generation,
                        opened_input_ns: pending.opened_input_ns,
                        presented_ns,
                    });
            }
            self.register
        }
        fn flush(&self) {}
    }

    struct ComposingPlatform;

    impl CompositorPlatform for ComposingPlatform {
        fn create_popup_surface(&self, _: &wgpu::Instance, _: PopupSlot) -> Result<wgpu::Surface<'static>, String> {
            unreachable!()
        }
        fn request_main_frame_callback(&self) {}
        fn set_popup_viewport(&self, _: PopupSlot, _: (f64, f64, f64, f64), _: (i32, i32)) {}
        fn request_popup_presentation_feedback(&self, _: PopupSlot, _: u64) -> bool {
            false
        }
        fn flush(&self) {}
    }

    struct NoGpuFactory;

    impl GpuBackendFactory for NoGpuFactory {
        fn create_instance(&self) -> wgpu::Instance {
            unreachable!("a composing compositor opens nothing before the canvas GPU exists")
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
            menu_visual: None,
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
        register_main_presentation_feedback(&telemetry, sample_meta(41_000_000, 42_000_000), |seq| {
            if let Some(meta) = telemetry.pending_feedback.lock().unwrap().remove(&seq) {
                telemetry
                    .window_frames
                    .lock()
                    .unwrap()
                    .push(meta.into_sample(50_000_000, true));
            }
            true
        });
        register_popup_presentation_feedback(
            &telemetry,
            &immediate,
            PendingPopupFeedback {
                slot: PopupSlot::Tooltip,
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
        register_main_presentation_feedback(&telemetry, sample_meta(60_000_000, 61_000_000), |_| false);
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
        assert_eq!(popup_frames[1].generation, 4);
    }

    #[test]
    fn menu_frame_visual_tracks_visible_entrance_heading_switch_exit_fade_and_excludes_fallback() {
        use ctk::{DefaultClass, DefaultTheme, Interaction, MenuCatalog, PopupItemSpec, PopupStack, SurfaceTone};

        let theme = DefaultTheme::default();
        let style = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let vp = ctk_scene::Rect::new(0.0, 0.0, 800.0, 600.0);
        let mut stack = PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
        stack.set_viewport(vp);

        stack.open_menu(
            1u8,
            "File".into(),
            vec![vec![PopupItemSpec::command("New", Some(1u8))]],
            ctk_scene::Rect::new(10.0, 0.0, 40.0, 24.0),
            &style,
            100_000_000,
        );
        stack.step_motion(100_000_000);
        let frame0 = stack.menu_scene(DefaultClass, 1.0, &theme).unwrap();
        let v_frame0 = menu_frame_visual(&frame0).expect("frame 0 layer exists");
        assert!(!v_frame0.visible && !v_frame0.exiting, "invisible opacity=0 frame 0 must report visible=false");

        stack.step_motion(140_000_000);
        let entering = stack.menu_scene(DefaultClass, 1.0, &theme).unwrap();
        let v_enter = menu_frame_visual(&entering).expect("visible entering frame");
        assert!(v_enter.visible && !v_enter.exiting && v_enter.generation.is_some() && v_enter.rows_id.is_some());

        stack.step_motion(400_000_000);
        let settled = stack.menu_scene(DefaultClass, 1.0, &theme).unwrap();
        let v_settled = menu_frame_visual(&settled).expect("settled open frame");
        assert!(v_settled.visible && v_settled.revision != v_enter.revision);

        stack.open_menu(
            2u8,
            "Edit".into(),
            vec![vec![PopupItemSpec::command("Undo", Some(2u8)), PopupItemSpec::command("Redo", Some(3u8))]],
            ctk_scene::Rect::new(60.0, 0.0, 40.0, 24.0),
            &style,
            420_000_000,
        );
        stack.step_motion(450_000_000);
        let switching = stack.menu_scene(DefaultClass, 1.0, &theme).unwrap();
        let v_switch = menu_frame_visual(&switching).expect("heading switch morph frame");
        assert!(v_switch.visible && !v_switch.exiting);
        assert_ne!(v_switch.rows_id, v_settled.rows_id, "heading switch must change rows_id even when generation stays the same");
        assert_ne!(v_switch.revision, v_settled.revision);

        assert!(stack.close_menu());
        stack.step_motion(500_000_000);
        stack.step_motion(540_000_000);
        let exiting = stack.menu_scene(DefaultClass, 1.0, &theme).unwrap();
        assert!(exiting.hit_regions.menu().is_none(), "hits are dropped during exit fade");
        let v_exit = menu_frame_visual(&exiting).expect("visible exit fade must still tag menu_visual");
        assert!(v_exit.visible && v_exit.exiting && v_exit.generation.is_none());

        let close_ms = style.motion.close.as_nanos() as u64;
        if close_ms >= 20_000_000 {
            stack.step_motion(500_000_000 + close_ms - close_ms / 20);
            let late_exit = stack.menu_scene(DefaultClass, 1.0, &theme).unwrap();
            let v_late = menu_frame_visual(&late_exit).expect("sub-0.001 late exit frame must still report layer present until removal");
            assert!(v_late.exiting && !v_late.visible);
        }

        stack.step_motion(900_000_000);
        assert!(stack.menu_scene(DefaultClass, 1.0, &theme).is_none());

        let shared = crate::state::RuntimeCore::default();
        let mut fallback_meta = sample_meta(10_000_000, 11_000_000);
        fallback_meta.menu_visual = Some(v_enter);
        register_main_presentation_feedback(&shared.telemetry, fallback_meta, |_| false);

        let mut seqs = Vec::new();
        for (input_ns, end_ns, visual) in [
            (20_000_000, 21_000_000, Some(v_enter)),
            (30_000_000, 31_000_000, Some(v_switch)),
            (40_000_000, 41_000_000, Some(v_exit)),
            (50_000_000, 51_000_000, None),
        ] {
            let mut meta = sample_meta(input_ns, end_ns);
            meta.menu_visual = visual;
            register_main_presentation_feedback(&shared.telemetry, meta, |seq| {
                seqs.push(seq);
                true
            });
        }
        shared.record_presented(
            11_111_111,
            seqs.into_iter().enumerate().map(|(i, seq)| crate::pacing::PresentedFrame {
                seq,
                presented_ns: ((i as u64) + 2) * 15_000_000,
            }),
            [],
        );
        let samples = shared.telemetry.window_frames.lock().unwrap();
        assert!(!samples[0].presented_feedback, "frame-end fallback must be tagged presented_feedback=false");
        assert!(samples[1..].iter().all(|s| s.presented_feedback), "real presentation feedback must be tagged true");
        assert_eq!(samples[1].menu_visual, Some(v_enter));
        assert_eq!(samples[2].menu_visual, Some(v_switch));
        assert_eq!(samples[3].menu_visual, Some(v_exit));
        assert_eq!(samples[4].menu_visual, None);
    }

    #[test]
    fn a_timed_present_waits_for_the_swapchain_to_report_when_it_was_shown() {
        let shared = crate::state::RuntimeCore::default();
        let mut timed = None;
        register_main_presentation_feedback(&shared.telemetry, sample_meta(70_000_000, 71_000_000), |seq| {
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
        let register = |input_ns: u64| {
            let mut timed = 0;
            register_main_presentation_feedback(&shared.telemetry, sample_meta(input_ns, input_ns + 1_000_000), |seq| {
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
    fn a_new_revision_repaints_the_rects_showing_a_pooled_texture_and_the_whole_window_for_a_direct_one() {
        let mut pool = LruTexturePool::<()>::default();
        pool.grow(2);
        let none = HashSet::new();
        let placed = |texture_id, refreshed, displaced| PoolPlacement { texture_id, refreshed, displaced };
        assert_eq!(pool.insert((7, 1, 0), 100, (), &none), placed(100, false, false));
        assert_eq!(pool.insert((7, 1, 0), 100, (), &none), placed(100, true, false), "a new revision replaces the pixels behind the same ID");
        assert_eq!(pool.insert((7, 2, 0), 100, (), &none), placed(101, false, false));
        assert_eq!(pool.insert((7, 3, 0), 100, (), &none), placed(100, false, true), "a slot taken over by another key is not a refresh of the old key's rects, and its old key is handed back");

        let mut scene = SceneTransaction::empty(ctk_scene::Size::new(400.0, 300.0), 1.0);
        let image = |rect: Rect, texture_id: u64| ctk_scene::DrawCmd::Image {
            rect, rotation: ctk_scene::Rotation::IDENTITY, uv: [0.0, 0.0, 1.0, 1.0], texture_id, tint: [1.0; 4],
            radii: ctk_scene::Radii::ZERO, cutout: false, transform: ctk_scene::TransformId::ROOT, clip: None, effect: ctk_scene::EffectId::ROOT,
        };
        let (row, bubble, other) = (Rect::new(10.0, 10.0, 40.0, 40.0), Rect::new(200.0, 100.0, 24.0, 24.0), Rect::new(10.0, 80.0, 40.0, 40.0));
        std::sync::Arc::make_mut(&mut scene.display_list).commands.extend([image(row, 100), image(other, 101), image(bubble, 100)]);
        let lru = TexturePoolSpec::LruPool { pool_id: 7, base_texture_id: 100, capacity: 2 };
        let mut pending = PendingSceneDamage::default();
        assert!(!pending.damage_upload(Some(&scene), lru, placed(102, true, false)), "a refreshed texture no rect paints wakes nothing");
        assert!(!pending.damage_upload(Some(&scene), lru, placed(100, false, false)), "a first upload shows with the scene that asks for it");
        assert!(pending.is_empty());
        assert!(pending.damage_upload(Some(&scene), lru, placed(100, true, false)));
        assert_eq!(pending.dirty_rects, vec![row.expand(1.0), bubble.expand(1.0)], "only the rects that paint the refreshed pooled texture");
        let direct = TexturePoolSpec::Direct { texture_id: 100 };
        let mut pending = PendingSceneDamage::default();
        assert!(!pending.damage_upload(Some(&scene), direct, placed(100, false, false)));
        assert!(pending.damage_upload(None, direct, placed(100, true, false)) && pending.full_redraw, "new pixels behind a direct texture repaint the whole window");
    }

    #[test]
    fn a_pool_full_of_one_drawings_rows_hands_back_the_offscreen_row_another_drawing_takes() {
        let mut pool = LruTexturePool::<()>::default();
        pool.grow(96);
        let drawing_a = |layer: u64| (7, layer, 1 << 1);
        let mut a_textures = HashMap::new();
        for layer in 0..96 {
            a_textures.insert(layer, pool.insert(drawing_a(layer), 1000, (), &HashSet::new()).texture_id);
        }
        let b_scene_paints = HashSet::new();
        let b_row = pool.insert((7, 40, 2 << 1), 1000, (), &b_scene_paints);
        assert_eq!(b_row, PoolPlacement { texture_id: a_textures[&0], refreshed: false, displaced: true },
            "drawing B's layer takes the oldest slot, and that slot's old key is handed back so A's row asks again");
        let a_scene_paints = (1..96).map(|layer| a_textures[&layer]).collect();
        assert_eq!(pool.insert(drawing_a(0), 1000, (), &a_scene_paints), PoolPlacement { texture_id: a_textures[&0], refreshed: false, displaced: true },
            "back in A, the row asks again and takes the slot only B's row used, never one of A's rows on screen");
    }

    #[test]
    fn a_device_reopen_hands_back_every_pooled_texture_so_no_holder_outlives_its_pixels() {
        let none = HashSet::new();
        let mut layer_thumbs = LruTexturePool::<()>::default();
        layer_thumbs.grow(96);
        let drawing_a = layer_thumbs.insert((7, 1, 1 << 1), 1000, (), &none).texture_id;
        let other = layer_thumbs.insert((7, 2, 1 << 1), 1000, (), &none).texture_id;
        let released: Vec<u64> = std::mem::take(&mut layer_thumbs).bound_texture_ids().collect();
        assert_eq!(released, vec![drawing_a, other], "every slot a holder may still show is handed back before the new device reuses its ID");
        layer_thumbs.grow(96);
        assert_eq!(layer_thumbs.insert((7, 1, 2 << 1), 1000, (), &none).texture_id, drawing_a, "the new device's first upload takes slot 0 again");
    }

    #[test]
    fn more_rows_on_screen_than_pool_slots_never_evict_a_row_on_screen() {
        let mut pool = LruTexturePool::<()>::default();
        pool.grow(2);
        let mut shown: HashMap<u64, u64> = HashMap::new();
        let mut uploads = 0;
        for _ in 0..10 {
            for row in 0..5 {
                if shown.contains_key(&row) { continue; }
                let painted = shown.values().copied().collect();
                let placed = pool.insert((7, row, 0), 100, (), &painted);
                uploads += 1;
                if placed.displaced { shown.retain(|_, texture| *texture != placed.texture_id); }
                shown.insert(row, placed.texture_id);
            }
        }
        assert_eq!(uploads, 5, "each row on screen uploads once and is never handed back to ask again");
        assert_eq!(pool.slots.len(), 5, "the pool grows to the rows on screen instead of cycling them");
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
            shape: ctk_scene::ShapeKind::Squircle,
            transform: ctk_scene::TransformId::ROOT,
            parent: None,
        });
        assert!(scene_needs_present(true, false, false, false, false, false, &clip_moved, &damage));

        let nav = Rect::new(720.0, 24.0, 160.0, 120.0);
        let motion = Rect::new(16.0, 8.0, 32.0, 32.0);
        let mut working = scene.clone();
        working.dirty_rects = vec![Rect::new(0.0, 0.0, 10.0, 10.0), nav];
        merge_motion_dirty_rects(&mut working, false, &[nav], &[motion]);
        assert!(working.dirty_rects.contains(&nav), "disjoint motion step must preserve pending host-image damage: {:?}", working.dirty_rects);
        assert!(working.dirty_rects.contains(&motion));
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
            input_region: None, slot: PopupSlot::Tooltip, generation: 4, anchor_rect: Rect::new(0., 0., 1., 1.),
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
        popups.close(PopupSlot::Tooltip);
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

    #[test]
    fn cross_fade_tags_outgoing_rails_distinctly_from_incoming_rails() {
        let make_rail = |cx: f32, ty0: f32, ty1: f32, tapered: bool| ctk_render::BackdropMask {
            shape: ctk_render::BackdropMaskShape::Rail {
                bounds: [cx * 2.0 - 70.0, ty0 * 2.0, 140.0, (ty1 - ty0) * 2.0],
                center_x_dp: cx,
                travel_y_dp: [ty0, ty1],
                thumb_y_dp: (ty0 + ty1) * 0.5,
                rail_scale: 40.0 / 36.0,
                px_per_dp: 2.0,
                tapered,
            },
            strength: 1.0,
            contrast: None,
            probe: [0.0; 4],
            clip_rect: [0.0; 4],
            clip_radii: [0.0; 4],
            clip_shape: ctk_scene::ShapeKind::Squircle,
            mesh_id: 0,
        };
        let outgoing: Vec<_> = [
            make_rail(390.0, 230.0, 410.0, true),
            make_rail(390.0, 434.0, 614.0, false),
        ]
        .into_iter()
        .map(tag_outgoing_mask)
        .collect();
        let incoming = [
            make_rail(390.0, 230.0, 410.0, true),
            make_rail(390.0, 434.0, 614.0, false),
        ];
        assert!(outgoing.iter().all(|m| m.mesh_id != 0), "outgoing rails must carry distinct layer tag: {outgoing:?}");
        let merged = merge_cross_fade_masks(&outgoing, &incoming, Some(0.0041));
        let opacities: Vec<f32> = merged.iter().map(|m| m.strength).collect();
        assert_eq!(opacities, vec![0.0041, 0.0041, 1.0, 1.0]);
        assert_ne!(merged[0].mesh_id, merged[2].mesh_id);
        assert_eq!(merged[0].mesh_id, merged[1].mesh_id);
        assert_eq!(merged[2].mesh_id, merged[3].mesh_id);
    }

    #[test]
    fn incoming_hides_content_cancels_transparent_paint_cross_fade_while_preserving_opaque_gallery_fades() {
        let scene = || SceneTransaction::empty(ctk_scene::Size::new(320.0, 240.0), 1.0);
        let mask = || ctk_render::BackdropMask {
            shape: ctk_render::BackdropMaskShape::Rounded {
                bounds: [0.0, 0.0, 80.0, 80.0],
                radii: [8.0; 4],
                circle: false,
            },
            strength: 1.0,
            contrast: None,
            probe: [0.0; 4],
            clip_rect: [0.0; 4],
            clip_radii: [0.0; 4],
            clip_shape: ctk_scene::ShapeKind::Squircle,
            mesh_id: 1,
        };
        let transition = ctk::MotionTokens::DEFAULT.cross_fade();
        let period = 16_000_000u64;

        let mut ui_motion = CompositorMotionState::new();
        let mut comp_motion = CompositorMotionState::new();
        let mut state = CrossFadeState::default();

        ui_motion.request_cross_fade(transition, 100_000_000);
        assert!(comp_motion.sync_from(&ui_motion));
        state.queue_outgoing(scene(), false);
        let mut captures = 0usize;
        let paint_fade = state.prepare_frame(&mut comp_motion, false, &scene(), 120_000_000, period, |_| {
            captures += 1;
            vec![mask()]
        });
        assert!(paint_fade.is_some(), "Paint->Paint tab switch must run chrome cross-fade");
        assert_eq!(captures, 1);
        assert_eq!(state.published_coverage(false, false, paint_fade), (false, false));

        let gallery_during_paint_fade =
            state.prepare_frame(&mut comp_motion, true, &scene(), 140_000_000, period, |_| {
                captures += 1;
                vec![mask()]
            });
        assert_eq!(
            gallery_during_paint_fade, None,
            "entering Gallery while a transparent Paint chrome cross-fade is active must cancel the transparent fade so Gallery never composites semi-transparent over black"
        );
        assert!(!state.has_outgoing_masks(), "cancelling transparent fade must clear outgoing masks");
        assert_eq!(state.published_coverage(true, true, gallery_during_paint_fade), (true, true));
        assert!(!comp_motion.is_active(), "cancelled transparent fade must stop motion animation");

        ui_motion.request_cross_fade(transition, 300_000_000);
        assert!(comp_motion.sync_from(&ui_motion));
        state.queue_outgoing(scene(), false);
        let paint_to_gallery =
            state.prepare_frame(&mut comp_motion, true, &scene(), 320_000_000, period, |_| {
                captures += 1;
                vec![mask()]
            });
        assert_eq!(
            paint_to_gallery, None,
            "direct Paint->Gallery transition must drop transparent outgoing scene instead of starting a transparent cross-fade"
        );
        assert_eq!(captures, 1, "dropped transparent outgoing scene must not be captured");
        assert_eq!(state.published_coverage(true, true, paint_to_gallery), (true, true));

        ui_motion.request_cross_fade(transition, 500_000_000);
        assert!(comp_motion.sync_from(&ui_motion));
        state.queue_outgoing(scene(), true);
        let gallery_to_gallery =
            state.prepare_frame(&mut comp_motion, true, &scene(), 520_000_000, period, |_| {
                captures += 1;
                Vec::new()
            });
        assert!(
            gallery_to_gallery.is_some(),
            "opaque Gallery->Gallery folder cross-fade must stay intact"
        );
        assert_eq!(captures, 2);
        assert_eq!(
            state.published_coverage(true, true, gallery_to_gallery),
            (false, true),
            "opaque Gallery->Gallery cross-fade keeps hides_content true while fading"
        );
    }

    #[test]
    fn sync_host_textures_replaces_stale_ids_across_many_generations() {
        let mut host_texture_revisions: HashMap<u64, (u64, u32)> = HashMap::new();
        let synced_host_textures: std::sync::Mutex<HashMap<u64, u64>> = std::sync::Mutex::new(HashMap::new());
        let settled_scene_seq = AtomicU64::new(0);
        let mut unregistered = 0usize;

        for generation in 1..=200u64 {
            let live_id = 0x4e41_564c_0000_0000 | generation;
            let stand_in_id = 0x4e41_5653_0000_0000 | generation;
            settled_scene_seq.store(generation, Ordering::Release);
            let changed = sync_host_texture_entries(
                [(live_id, generation, generation as u32), (stand_in_id, generation, generation as u32)],
                &mut host_texture_revisions,
                &synced_host_textures,
                &settled_scene_seq,
                |_, texture| {
                    if texture.is_none() {
                        unregistered += 1;
                    }
                    true
                },
            );
            assert!(changed.contains(&live_id) && changed.contains(&stand_in_id));
            let synced = synced_host_textures.lock().unwrap();
            assert_eq!(settled_scene_seq.load(Ordering::Acquire), 0, "generation {generation}: a changed texture clears the settled scene before its revisions are visible");
            assert_eq!(
                synced.len(),
                2,
                "generation {generation}: synced_host_textures must drop stale IDs instead of growing unboundedly"
            );
            assert_eq!(synced.get(&live_id), Some(&generation));
            assert_eq!(synced.get(&stand_in_id), Some(&generation));
            assert_eq!(host_texture_revisions.len(), 2);
        }
        assert_eq!(unregistered, 398);

        let unchanged = host_texture_revisions.iter().map(|(&id, &(revision, texture))| (id, revision, texture)).collect::<Vec<_>>();
        settled_scene_seq.store(7, Ordering::Release);
        assert!(sync_host_texture_entries(unchanged, &mut host_texture_revisions, &synced_host_textures, &settled_scene_seq, |_, _| true).is_empty());
        assert_eq!(settled_scene_seq.load(Ordering::Acquire), 7, "an unchanged sync keeps the settled scene");

        let _ = sync_host_texture_entries(
            std::iter::empty::<(u64, u64, u32)>(),
            &mut host_texture_revisions,
            &synced_host_textures,
            &settled_scene_seq,
            |_, _| true,
        );
        assert!(synced_host_textures.lock().unwrap().is_empty());
        assert!(host_texture_revisions.is_empty());
    }

    #[test]
    fn host_textures_settled_queries_revisions_without_calling_latest() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct ReadOnlyProbeSource {
            latest_calls: AtomicUsize,
            revisions: std::sync::Mutex<Vec<(u64, u64)>>,
        }

        impl crate::platform::HostTextureSource for ReadOnlyProbeSource {
            fn latest(&self) -> Vec<crate::platform::HostTexture> {
                self.latest_calls.fetch_add(1, Ordering::AcqRel);
                panic!("host_textures_settled must query revisions(), never latest()")
            }

            fn revisions(&self) -> Vec<(u64, u64)> {
                self.revisions.lock().unwrap().clone()
            }
        }

        let source = Arc::new(ReadOnlyProbeSource {
            latest_calls: AtomicUsize::new(0),
            revisions: std::sync::Mutex::new(vec![(11, 1), (12, 1)]),
        });
        let telemetry = SharedTelemetry::default();
        *telemetry.host_textures.lock().unwrap() = Some(source.clone());

        assert!(!telemetry.host_textures_settled(), "unsynced revisions must report not settled");
        assert_eq!(source.latest_calls.load(Ordering::Acquire), 0);

        let mut host_texture_revisions = HashMap::new();
        let _ = sync_host_texture_entries(
            [(11, 1, 1u32), (12, 1, 1u32)],
            &mut host_texture_revisions,
            &telemetry.synced_host_textures,
            &telemetry.settled_scene_seq,
            |_, _| true,
        );
        assert!(telemetry.host_textures_settled());

        *source.revisions.lock().unwrap() = vec![(12, 1)];
        assert!(!telemetry.host_textures_settled(), "stale synced ID must report not settled until replaced");

        let _ = sync_host_texture_entries(
            [(12, 1, 1u32)],
            &mut host_texture_revisions,
            &telemetry.synced_host_textures,
            &telemetry.settled_scene_seq,
            |_, _| true,
        );
        assert!(telemetry.host_textures_settled());
        assert_eq!(source.latest_calls.load(Ordering::Acquire), 0);
    }

    #[test]
    fn install_presented_updates_equal_scene_seq_motion_and_generation_cut_without_early_switch() {
        let shared = Arc::new(crate::state::RuntimeCore::default());
        let mut scrolls = ctk_scene::ScrollTree::new();
        let scroll_id = crate::state::push_test_scroll(&mut scrolls, ctk_scene::TransformId::ROOT);
        let mut transforms = ctk_scene::TransformTree::new();
        let mut frame = crate::state::Frame {
            content_gesture: None,
            editor_edge_back: None,
            platform: Arc::default(),
            scene_seq: 1,
            configure_generation: 1,
            chrome_backdrop: None,
            glass_still: None,
            hides_content: false,
            covers_canvas: false,
            scene: SceneTransaction::empty(ctk_scene::Size::new(300.0, 200.0), 1.0),
            direct_scroll_targets: vec![ctk::DirectScrollTarget {
                key: ctk::ScrollAreaKey(7),
                scroll_id,
                axis: ctk::GestureAxis::Vertical,
                viewport_rect: ctk_scene::Rect::new(0.0, 0.0, 200.0, 200.0),
                offset_y: 0.0,
                max_scroll_y: 200.0,
            }],
        };

        let s1 = shared.ui.sample_frame_with_motion(&frame, &scrolls, &transforms, |_| false, None).unwrap();
        assert!(shared.ui.install_presented(s1));
        assert_eq!(shared.ui.presented_hits().geometry_generation, 1);
        assert_eq!(shared.ui.presented_hits().scroll_offsets[0].offset_y, 0.0);

        scrolls.scroll_by(scroll_id, [0.0, 42.0], &mut transforms);
        let s1_moved = shared.ui.sample_frame_with_motion(&frame, &scrolls, &transforms, |_| false, None).unwrap();
        assert!(shared.ui.install_presented(s1_moved), "changed scroll offset at equal scene_seq must install");
        assert_eq!(shared.ui.presented_hits().scroll_offsets[0].offset_y, 42.0);
        assert_eq!(shared.ui.presented_hits().geometry_generation, 1);

        frame.configure_generation = 2;
        let s2 = shared.ui.sample_frame_with_motion(&frame, &scrolls, &transforms, |_| false, None).unwrap();
        let basis_pending = shared.ui.presented_hits.load().geometry_generation != 2;
        assert!(basis_pending, "pending generation 2 must block early hit installation before acceptance");
        assert!(shared.ui.install_presented(s2), "same scene_seq at new generation 2 must install at acceptance");
        assert_eq!(shared.ui.presented_hits().geometry_generation, 2);
    }

    #[test]
    fn inset_only_generation_publishes_one_partial_frame_and_skips_unaccepted_repeats() {
        use crate::state::{DisplayRotation, ShellLayout, SurfaceSize};

        let mut layout = ShellLayout {
            geometry_epoch: 1,
            size: SurfaceSize::Physical([400, 800]),
            scale: 2.0,
            configured: true,
            rotation: Some(DisplayRotation::R0),
            ..ShellLayout::default()
        };
        let cfg1 = SurfaceConfigure::from_layout(&layout, 1, false, 10);
        let mut tracker = MainConfigureTracker::default();
        tracker.presented(cfg1);

        layout.geometry_epoch = 2;
        layout.insets.keyboard.bottom = 120.0;
        let cfg2 = SurfaceConfigure::from_layout(&layout, 2, false, 20);
        assert!(
            !configure_forces_full_redraw(tracker.presented, cfg2),
            "inset-only keyboard slide generation must not force full redraw"
        );

        let vp = ctk_scene::Size::new(200.0, 400.0);
        let mut partial_scene = SceneTransaction::empty(vp, 2.0);
        partial_scene.full_redraw = false;
        partial_scene.dirty_rects.push(ctk_scene::Rect::new(0.0, 320.0, 200.0, 80.0));
        let mut damage = DamageTracker::new();
        damage.sync_clips(&partial_scene.clips, &partial_scene.transforms);

        let configuring1 = tracker.presented.is_none_or(|p| p.generation != cfg2.generation);
        assert!(configuring1);
        assert!(scene_needs_present(true, false, false, configuring1, false, false, &partial_scene, &damage));
        tracker.presented(cfg2);

        let mut idle_scene = SceneTransaction::empty(vp, 2.0);
        idle_scene.full_redraw = false;
        let configuring2 = tracker.presented.is_none_or(|p| p.generation != cfg2.generation);
        assert!(!configuring2, "presented configure bounds generation to one frame even before worker accepts");
        assert!(
            !scene_needs_present(true, false, false, should_publish_for_configure(configuring2, true, false), false, false, &idle_scene, &damage),
            "unaccepted generation with no new scene damage must not republish on later ticks"
        );
        assert!(
            scene_needs_present(true, false, false, should_publish_for_configure(configuring2, true, true), false, false, &idle_scene, &damage),
            "replaced zero-damage scene while basis is pending must still publish so its hits install"
        );

        let shared = Arc::new(crate::state::RuntimeCore::default());
        let (comp_tx, _comp_rx) = mpsc::channel();
        let (ui_tx, ui_rx) = mpsc::channel();
        struct NoopWaker;
        impl crate::platform::LoopWaker for NoopWaker { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }
        let mut router = crate::router::InputRouter::new(
            Arc::clone(&shared),
            crate::state::CompSender::new(comp_tx, Arc::new(NoopWaker)),
            crate::state::ShellUiSender::from_channel(ui_tx),
        );
        router.store_layout(ShellLayout { geometry_epoch: 1, configured: true, rotation: Some(DisplayRotation::R0), ..ShellLayout::default() }, 1, |_| {});
        router.store_layout(ShellLayout { geometry_epoch: 2, configured: true, rotation: Some(DisplayRotation::R90), ..ShellLayout::default() }, 2, |_| {});
        let scrolls = ctk_scene::ScrollTree::new();
        let transforms = ctk_scene::TransformTree::new();
        let frame_b1 = crate::state::Frame {
            content_gesture: None,
            editor_edge_back: Some(crate::state::EditorEdgeBack {
                insets: [0.0, 0.0],
                blocked: Vec::new(),
                policy: ctk::GesturePolicy::logical(1.0),
            }),
            platform: Arc::default(),
            scene_seq: 1,
            configure_generation: 2,
            chrome_backdrop: None,
            glass_still: None,
            hides_content: false,
            covers_canvas: false,
            scene: idle_scene.clone(),
            direct_scroll_targets: Vec::new(),
        };
        let leased_b1 = shared.ui.sample_frame_with_motion(&frame_b1, &scrolls, &transforms, |_| false, None).unwrap();
        let frame_b2 = crate::state::Frame {
            editor_edge_back: None,
            scene_seq: 2,
            ..frame_b1
        };
        let leased_b2 = shared.ui.sample_frame_with_motion(&frame_b2, &scrolls, &transforms, |_| false, None).unwrap();
        assert!(shared.ui.install_presented(leased_b1));
        assert!(shared.ui.presented_hits().editor_edge_back.is_some());
        assert!(shared.ui.install_presented(leased_b2), "B2 must supersede B1 hits when accepted");
        assert!(shared.ui.presented_hits().editor_edge_back.is_none());

        let mut actions = Vec::new();
        router.handle(crate::router::RouterInput::Touch {
            scale: 1.0,
            contacts: vec![crate::router::TouchInput {
                slot: 1,
                phase: ctk::PointerPhase::Down,
                position_logical: Some([6.0, 200.0]),
                press_grant: None,
                time: crate::router::InputTimestamp::same(10),
            }],
        }, |a| actions.push(a));
        router.handle(crate::router::RouterInput::Touch {
            scale: 1.0,
            contacts: vec![crate::router::TouchInput {
                slot: 1,
                phase: ctk::PointerPhase::Move,
                position_logical: Some([50.0, 200.0]),
                press_grant: None,
                time: crate::router::InputTimestamp::same(20),
            }],
        }, |a| actions.push(a));
        assert!(
            actions.iter().any(|a| matches!(a, crate::router::RouterAction::ContentTouch(_))),
            "after B2 disables edge Back and is accepted, edge swipe must follow B2 to canvas"
        );
        assert!(
            !ui_rx.try_iter().any(|m| matches!(m, crate::state::ShellUiMsg::BackGesture { .. })),
            "edge swipe after B2 must not trigger obsolete B1 edge Back"
        );

        let mut rot_layout = layout.clone();
        rot_layout.geometry_epoch = 3;
        rot_layout.rotation = Some(DisplayRotation::R90);
        assert!(configure_forces_full_redraw(tracker.presented, SurfaceConfigure::from_layout(&rot_layout, 3, false, 30)));
        let mut size_layout = layout.clone();
        size_layout.geometry_epoch = 3;
        size_layout.size = SurfaceSize::Physical([420, 800]);
        assert!(configure_forces_full_redraw(tracker.presented, SurfaceConfigure::from_layout(&size_layout, 3, false, 30)));

        let mut move_layout = layout;
        move_layout.geometry_epoch = 3;
        let move_cfg = SurfaceConfigure::from_layout(&move_layout, 0, false, 30);
        assert!(!configure_forces_full_redraw(tracker.presented, move_cfg));
        assert!(tracker.receive(move_cfg));
        assert_eq!(tracker.ready(3, Some(&idle_scene)), Some(move_cfg));
        let move_configuring = tracker.presented.is_none_or(|p| p.generation != move_cfg.generation);
        let move_serial = move_configuring.then_some(if tracker.presented.is_some_and(|p| p.serial == move_cfg.serial) { 0 } else { move_cfg.serial });
        assert_eq!(move_serial, Some(0));
        assert!(scene_needs_present(
            true,
            false,
            false,
            should_publish_for_configure(move_serial.is_some(), true, false),
            false,
            false,
            &idle_scene,
            &damage,
        ));
        tracker.presented(move_cfg);

        router.store_layout(ShellLayout { geometry_epoch: 3, configured: true, rotation: Some(DisplayRotation::R90), ..ShellLayout::default() }, 30, |_| {});
        let frame_move = crate::state::Frame {
            content_gesture: None,
            editor_edge_back: None,
            platform: Arc::default(),
            scene_seq: 3,
            configure_generation: 3,
            chrome_backdrop: None,
            glass_still: None,
            hides_content: false,
            covers_canvas: false,
            scene: idle_scene,
            direct_scroll_targets: Vec::new(),
        };
        let leased_move = shared.ui.sample_frame_with_motion(&frame_move, &scrolls, &transforms, |_| false, None).unwrap();
        assert!(shared.ui.install_presented(leased_move));
        assert_eq!(shared.ui.presented_hits().geometry_generation, 3);
        let mut move_actions = Vec::new();
        router.handle(crate::router::RouterInput::Touch {
            scale: 1.0,
            contacts: vec![crate::router::TouchInput {
                slot: 2,
                phase: ctk::PointerPhase::Down,
                position_logical: Some([40.0, 120.0]),
                press_grant: None,
                time: crate::router::InputTimestamp::same(40),
            }],
        }, |a| move_actions.push(a));
        assert!(move_actions.iter().any(|a| matches!(a, crate::router::RouterAction::ContentTouch(_))));
    }

    #[test]
    fn late_deferred_sample_never_overwrites_newer_immediate_scroll_in_same_scene() {
        let shared = Arc::new(crate::state::RuntimeCore::default());
        let mut scrolls = ctk_scene::ScrollTree::new();
        let scroll_id = crate::state::push_test_scroll(&mut scrolls, ctk_scene::TransformId::ROOT);
        let mut transforms = ctk_scene::TransformTree::new();
        let frame = crate::state::Frame {
            content_gesture: None,
            editor_edge_back: None,
            platform: Arc::default(),
            scene_seq: 1,
            configure_generation: 2,
            chrome_backdrop: None,
            glass_still: None,
            hides_content: false,
            covers_canvas: false,
            scene: SceneTransaction::empty(ctk_scene::Size::new(300.0, 200.0), 1.0),
            direct_scroll_targets: vec![ctk::DirectScrollTarget {
                key: ctk::ScrollAreaKey(7),
                scroll_id,
                axis: ctk::GestureAxis::Vertical,
                viewport_rect: ctk_scene::Rect::new(0.0, 0.0, 200.0, 200.0),
                offset_y: 0.0,
                max_scroll_y: 200.0,
            }],
        };

        let b1 = shared.ui.sample_frame_with_motion(&frame, &scrolls, &transforms, |_| false, None).unwrap();
        scrolls.scroll_by(scroll_id, [0.0, 10.0], &mut transforms);
        let b2 = shared.ui.sample_frame_with_motion(&frame, &scrolls, &transforms, |_| false, None).unwrap();

        assert!(shared.ui.install_presented(b1));
        assert_eq!(shared.ui.presented_hits().scroll_offsets[0].offset_y, 0.0);

        scrolls.scroll_by(scroll_id, [0.0, 10.0], &mut transforms);
        let prev = shared.ui.presented_hits.load();
        let b3 = shared.ui.sample_frame_with_motion(&frame, &scrolls, &transforms, |_| false, Some(&prev)).unwrap();
        assert!(shared.ui.install_presented(b3));
        assert_eq!(shared.ui.presented_hits().scroll_offsets[0].offset_y, 20.0);

        assert!(!shared.ui.install_presented(b2), "late B2 at offset 10 must not overwrite newer immediate B3 at offset 20");
        assert_eq!(shared.ui.presented_hits().scroll_offsets[0].offset_y, 20.0);

        scrolls.scroll_by(scroll_id, [0.0, 10.0], &mut transforms);
        let b4_deferred = shared.ui.sample_frame_with_motion(&frame, &scrolls, &transforms, |_| false, None).unwrap();
        scrolls.scroll_by(scroll_id, [0.0, -10.0], &mut transforms);
        let prev = shared.ui.presented_hits.load();
        let b5_back = shared.ui.sample_frame_with_motion(&frame, &scrolls, &transforms, |_| false, Some(&prev))
            .expect("return to previous offset while a deferred sample is in flight must advance sample_seq");
        assert!(shared.ui.install_presented(b5_back));
        assert!(!shared.ui.install_presented(b4_deferred), "late B4 at offset 30 must not overwrite B5 back at offset 20");
        assert_eq!(shared.ui.presented_hits().scroll_offsets[0].offset_y, 20.0);
    }

    #[test]
    fn cross_fade_drops_queued_and_active_outgoing_on_same_size_turn() {
        let mut cf = CrossFadeState::default();
        let mut ui_motion = CompositorMotionState::new();
        let mut motion = CompositorMotionState::new();
        let transition = ctk::MotionTokens::DEFAULT.cross_fade();
        let scene_a = SceneTransaction::empty(ctk_scene::Size::new(800.0, 600.0), 1.0);
        let scene_b = SceneTransaction::empty(ctk_scene::Size::new(800.0, 600.0), 1.0);
        let mask = || ctk_render::BackdropMask {
            shape: ctk_render::BackdropMaskShape::Rounded {
                bounds: [0.0, 0.0, 100.0, 100.0],
                radii: [0.0; 4],
                circle: false,
            },
            strength: 1.0,
            contrast: None,
            probe: [0.0; 4],
            clip_rect: [0.0, 0.0, 800.0, 600.0],
            clip_radii: [0.0; 4],
            clip_shape: ctk_scene::ShapeKind::Squircle,
            mesh_id: 0,
        };

        ui_motion.request_cross_fade(transition, 10_000_000);
        assert!(motion.sync_from(&ui_motion));
        cf.queue_outgoing(scene_a.clone(), false);
        let mut captured = false;
        cf.cancel(&mut motion);
        let alpha = cf.prepare_frame(&mut motion, false, &scene_b, 20_000_000, 16_000_000, |_| {
            captured = true;
            vec![mask()]
        });
        assert!(alpha.is_none() && !captured && cf.outgoing_masks().is_empty(), "turn at equal extent must drop queued outgoing before capture");

        ui_motion.request_cross_fade(transition, 100_000_000);
        assert!(motion.sync_from(&ui_motion));
        cf.queue_outgoing(scene_a, false);
        let active = cf.prepare_frame(&mut motion, false, &scene_b, 120_000_000, 16_000_000, |_| vec![mask()]);
        assert!(active.is_some() && !cf.outgoing_masks().is_empty(), "same-bound workspace cross-fade runs normally");
        cf.cancel(&mut motion);
        let after_turn = cf.prepare_frame(&mut motion, false, &scene_b, 140_000_000, 16_000_000, |_| vec![mask()]);
        assert!(after_turn.is_none() && cf.outgoing_masks().is_empty() && motion.cross_fade_opacity(140_000_000).is_none(), "turn at equal extent must cancel active cross-fade and clear outgoing masks");
    }
}
