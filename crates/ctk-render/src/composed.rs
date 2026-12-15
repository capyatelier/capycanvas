use crate::compositor::{blur_owners, owns_blur_without_plane};
use crate::pipeline_host::{CompiledPipeline, PipelineCompiler, PipelineHost};
use crate::presentation::TexelPipeline;
use crate::SurfaceColorSpace;
use ctk_scene::{DrawCmd, PixelRect, Rect, SceneTransaction, ShapeKind};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub const CHROME_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
pub const CHROME_USAGE: wgpu::TextureUsages = wgpu::TextureUsages::RENDER_ATTACHMENT
    .union(wgpu::TextureUsages::COPY_SRC)
    .union(wgpu::TextureUsages::TEXTURE_BINDING);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChromeConfigure {
    pub generation: u64,
    pub serial: u32,
    pub logical: [u32; 2],
    pub physical: [u32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BackdropMaskShape {
    Rounded { bounds: [f32; 4], radii: [f32; 4], circle: bool },
    Triangle { points: [f32; 6], exterior: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BackdropMask {
    pub shape: BackdropMaskShape,
    pub contrast: Option<ctk_scene::GlassContrast>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChromeBackdrop {
    pub revision: u64,
    pub document: [u8; 16],
    pub surround: [f32; 4],
    pub blur_levels: u32,
    pub blur_offset: f32,
    pub regions: Vec<BackdropMask>,
}

#[derive(Clone)]
pub struct ChromeFrame {
    pub texture: wgpu::Texture,
    pub geometry: u64,
    pub physical: [u32; 2],
    pub scale: f64,
    pub corner_radius: f32,
    pub revision: u64,
    pub coverage: Vec<PixelRect>,
    pub glass_fallbacks: Vec<GlassFallback>,
    pub backdrop: Option<Arc<ChromeBackdrop>>,
    pub backdrop_demand: Vec<PixelRect>,
    pub sampled_document: [u8; 16],
    pub feedback: u64,
    lease: Option<Arc<ChromeLease>>,
}

struct ChromeLease {
    slots: Arc<Mutex<ChromeSlots>>,
    generation: u64,
    slot: usize,
}

impl Drop for ChromeLease {
    fn drop(&mut self) {
        let wake = self.slots.lock().unwrap().release(self.generation, self.slot);
        if let Some(wake) = wake { wake(); }
    }
}

const CHROME_SLOTS: usize = 2;
const DAMAGE_HISTORY: usize = 8;

#[derive(Default)]
struct ChromeSlots {
    textures: Vec<wgpu::Texture>,
    generation: u64,
    rendered: [u64; CHROME_SLOTS],
    renders: u64,
    leased: [usize; CHROME_SLOTS],
    newest: Option<usize>,
    frame: Option<(u64, ChromeFrame)>,
    damage: VecDeque<(u64, Vec<PixelRect>)>,
    ui_waits: bool,
    ui_wake: Option<Present>,
}

impl ChromeSlots {
    fn release(&mut self, generation: u64, slot: usize) -> Option<Present> {
        if generation != self.generation { return None; }
        self.leased[slot] -= 1;
        (self.leased[slot] == 0 && std::mem::take(&mut self.ui_waits)).then(|| self.ui_wake.clone()).flatten()
    }
}

const SHADOW_REACH: f32 = 32.0;
const COVERAGE_TILE: u32 = 64;

pub fn chrome_coverage(scene: &SceneTransaction, extent: [u32; 2]) -> Vec<PixelRect> {
    let scale = scene.display_list.scale;
    let [columns, rows] = extent.map(|side| side.div_ceil(COVERAGE_TILE) as usize);
    let mut covered = vec![false; columns * rows];
    for cmd in &scene.display_list.commands {
        let r = cmd.world_bounds(&scene.transforms).expand(SHADOW_REACH).to_pixel_rect(scale, extent);
        if r.is_empty() { continue; }
        let tiles = |from: u32, len: u32| (from / COVERAGE_TILE) as usize..(from + len).div_ceil(COVERAGE_TILE) as usize;
        for row in tiles(r.y, r.height) {
            covered[row * columns..][tiles(r.x, r.width)].fill(true);
        }
    }
    let mut rects: Vec<PixelRect> = Vec::new();
    let mut open: Vec<(usize, usize, usize)> = Vec::new();
    for row in 0..rows {
        let mut runs = Vec::new();
        let mut column = 0;
        while column < columns {
            if !covered[row * columns + column] { column += 1; continue; }
            let start = column;
            while column < columns && covered[row * columns + column] { column += 1; }
            runs.push((start, column));
        }
        let mut next = Vec::new();
        for (start, end) in runs {
            let y = row as u32 * COVERAGE_TILE;
            let height = COVERAGE_TILE.min(extent[1] - y);
            match open.iter().find(|(s, e, _)| (*s, *e) == (start, end)) {
                Some(&(_, _, index)) => { rects[index].height += height; next.push((start, end, index)); }
                None => {
                    let x = start as u32 * COVERAGE_TILE;
                    rects.push(PixelRect { x, y, width: (end as u32 * COVERAGE_TILE).min(extent[0]) - x, height });
                    next.push((start, end, rects.len() - 1));
                }
            }
        }
        open = next;
    }
    rects
}

pub trait PresentChrome: Fn() + ctk_loop::MaybeSend + ctk_loop::MaybeSync {}

impl<F: Fn() + ctk_loop::MaybeSend + ctk_loop::MaybeSync> PresentChrome for F {}

pub trait CommitConfigure: Fn(u32, [u32; 2]) + ctk_loop::MaybeSend + ctk_loop::MaybeSync {}

impl<F: Fn(u32, [u32; 2]) + ctk_loop::MaybeSend + ctk_loop::MaybeSync> CommitConfigure for F {}

pub trait RequestFeedback: Fn(u64) + ctk_loop::MaybeSend + ctk_loop::MaybeSync {}

impl<F: Fn(u64) + ctk_loop::MaybeSend + ctk_loop::MaybeSync> RequestFeedback for F {}

type Present = Arc<dyn PresentChrome>;
type Committer = Arc<dyn CommitConfigure>;
type FeedbackRequester = Arc<dyn RequestFeedback>;

#[derive(Clone)]
pub struct CanvasGpu {
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

enum CanvasGpuOpening {
    Waiting(Vec<Present>),
    Opened(CanvasGpu),
    Failed(String),
}

impl Default for CanvasGpuOpening {
    fn default() -> Self {
        Self::Waiting(Vec::new())
    }
}

#[derive(Default)]
pub struct ComposedChrome {
    composing: AtomicBool,
    canvas_idle: AtomicBool,
    canvas_hidden: AtomicBool,
    slots: Arc<Mutex<ChromeSlots>>,
    present: Mutex<Option<Present>>,
    pending_configure: Mutex<Option<ChromeConfigure>>,
    configure_committer: Mutex<Option<Committer>>,
    feedback_requester: Mutex<Option<FeedbackRequester>>,
    next_feedback: AtomicU64,
    canvas_gpu: Mutex<CanvasGpuOpening>,
}

impl ComposedChrome {
    pub fn compose(&self, ui_wake: Present) {
        self.slots.lock().unwrap().ui_wake = Some(ui_wake);
        self.composing.store(true, Ordering::Release);
    }

    pub fn set_textures(&self, textures: [wgpu::Texture; CHROME_SLOTS]) {
        let mut slots = self.slots.lock().unwrap();
        slots.generation += 1;
        slots.textures = textures.into();
        slots.rendered = [0; CHROME_SLOTS];
        slots.leased = [0; CHROME_SLOTS];
        slots.newest = None;
    }

    pub fn acquire(&self) -> Option<(wgpu::Texture, u32)> {
        let mut slots = self.slots.lock().unwrap();
        let Some(slot) = (0..slots.textures.len()).find(|&slot| slots.newest != Some(slot) && slots.leased[slot] == 0) else {
            slots.ui_waits = true;
            return None;
        };
        slots.renders += 1;
        let age = match slots.rendered[slot] { 0 => 0, rendered => (slots.renders - rendered) as u32 };
        slots.rendered[slot] = slots.renders;
        Some((slots.textures[slot].clone(), age))
    }

    pub fn composes(&self) -> bool {
        self.composing.load(Ordering::Acquire)
    }

    pub fn set_canvas_idle(&self, idle: bool) { self.canvas_idle.store(idle, Ordering::Release); }
    pub fn canvas_idle(&self) -> bool { self.canvas_idle.load(Ordering::Acquire) }
    pub fn set_canvas_hidden(&self, hidden: bool) { self.canvas_hidden.store(hidden, Ordering::Release); }
    pub fn canvas_hidden(&self) -> bool { self.canvas_hidden.load(Ordering::Acquire) }
    pub fn wake_ui(&self) { if let Some(wake) = self.slots.lock().unwrap().ui_wake.clone() { wake(); } }
    pub fn set_configure_committer(&self, committer: Committer) { *self.configure_committer.lock().unwrap() = Some(committer); }
    pub fn set_feedback_requester(&self, requester: FeedbackRequester) { *self.feedback_requester.lock().unwrap() = Some(requester); }

    pub fn time_next_publish(&self, seq: u64) -> bool {
        let timed = self.feedback_requester.lock().unwrap().is_some();
        if timed { self.next_feedback.store(seq, Ordering::Release); }
        timed
    }

    pub fn request_feedback(&self, seq: u64) {
        if seq == 0 { return; }
        let requester = self.feedback_requester.lock().unwrap().clone();
        if let Some(request) = requester { request(seq); }
    }

    pub fn commit_configure(&self, generation: u64, physical: [u32; 2]) -> bool {
        let ready = {
            let mut pending = self.pending_configure.lock().unwrap();
            match *pending {
                Some(cfg) if cfg.generation <= generation && cfg.physical == physical => pending.take(),
                _ => None,
            }
        };
        let Some(cfg) = ready else { return false };
        if let Some(commit) = self.configure_committer.lock().unwrap().clone() {
            commit(cfg.serial, cfg.logical);
        }
        true
    }

    pub fn open_canvas_gpu(&self, opened: Result<CanvasGpu, String>) {
        let waiting = {
            let mut opening = self.canvas_gpu.lock().unwrap();
            let CanvasGpuOpening::Waiting(waiting) = &mut *opening else { return };
            let waiting = std::mem::take(waiting);
            *opening = match opened {
                Ok(gpu) => CanvasGpuOpening::Opened(gpu),
                Err(error) => CanvasGpuOpening::Failed(error),
            };
            waiting
        };
        for wake in waiting {
            wake();
        }
    }

    pub fn gpu(&self) -> Option<CanvasGpu> {
        match &*self.canvas_gpu.lock().unwrap() {
            CanvasGpuOpening::Opened(gpu) => Some(gpu.clone()),
            _ => None,
        }
    }

    pub fn canvas_gpu(&self, wake: &Present) -> Result<Option<CanvasGpu>, String> {
        match &mut *self.canvas_gpu.lock().unwrap() {
            CanvasGpuOpening::Opened(gpu) => Ok(Some(gpu.clone())),
            CanvasGpuOpening::Failed(error) => Err(error.clone()),
            CanvasGpuOpening::Waiting(waiting) => {
                if !waiting.iter().any(|queued| Arc::ptr_eq(queued, wake)) {
                    waiting.push(wake.clone());
                }
                Ok(None)
            }
        }
    }

    pub fn queue_configure(&self, next: ChromeConfigure) {
        let mut pending = self.pending_configure.lock().unwrap();
        *pending = Some(match *pending {
            Some(prev) if prev.generation > next.generation => prev,
            Some(prev) => ChromeConfigure {
                generation: next.generation,
                serial: if next.serial != 0 { next.serial } else { prev.serial },
                logical: next.logical,
                physical: next.physical,
            },
            None => next,
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn publish(
        &self,
        texture: &wgpu::Texture,
        geometry: u64,
        physical: [u32; 2],
        scale: f64,
        corner_radius: f32,
        configure: Option<ChromeConfigure>,
        damage: &[PixelRect],
        coverage: Vec<PixelRect>,
        glass_fallbacks: Vec<GlassFallback>,
        backdrop: Option<Arc<ChromeBackdrop>>,
        backdrop_demand: Vec<PixelRect>,
        sampled_document: [u8; 16],
    ) {
        {
            if let Some(next) = configure { self.queue_configure(next); }
            let mut slots = self.slots.lock().unwrap();
            let generation = slots.generation;
            let resized = slots.frame.as_ref().is_none_or(|(shown, frame)| *shown != generation || frame.physical != physical);
            let revision = slots.frame.as_ref().map_or(1, |(_, frame)| frame.revision + 1);
            let feedback = self.next_feedback.swap(0, Ordering::AcqRel);
            slots.frame = Some((
                generation,
                ChromeFrame {
                    texture: texture.clone(),
                    geometry,
                    physical,
                    scale,
                    corner_radius,
                    revision,
                    coverage,
                    glass_fallbacks,
                    backdrop,
                    backdrop_demand,
                    sampled_document,
                    feedback,
                    lease: None,
                },
            ));
            slots.newest = slots.textures.iter().position(|slot| slot == texture);
            let full = PixelRect { x: 0, y: 0, width: texture.width(), height: texture.height() };
            if slots.damage.len() == DAMAGE_HISTORY { slots.damage.pop_front(); }
            slots.damage.push_back((revision, if resized { vec![full] } else { damage.to_vec() }));
        }
        let present = self.present.lock().unwrap().clone();
        if let Some(present) = present { present(); }
    }

    pub fn latest(&self) -> Option<ChromeFrame> {
        let mut slots = self.slots.lock().unwrap();
        let (generation, mut frame) = slots.frame.clone()?;
        if let Some(slot) = slots.newest.filter(|_| generation == slots.generation) {
            slots.leased[slot] += 1;
            frame.lease = Some(Arc::new(ChromeLease { slots: Arc::clone(&self.slots), generation, slot }));
        }
        Some(frame)
    }

    pub fn damage_since(&self, shown: u64, revision: u64, [width, height]: [u32; 2]) -> Vec<PixelRect> {
        let slots = self.slots.lock().unwrap();
        if slots.damage.front().is_none_or(|(oldest, _)| *oldest > shown + 1) {
            return vec![PixelRect { x: 0, y: 0, width, height }];
        }
        slots.damage.iter().filter(|(published, _)| (shown + 1..=revision).contains(published)).flat_map(|(_, rects)| rects.iter().copied()).collect()
    }

    pub fn present_with(&self, present: Present) {
        *self.present.lock().unwrap() = Some(present);
    }
}

struct CompiledAtOnce;

impl PipelineCompiler for CompiledAtOnce {
    fn compile(&self, device: &wgpu::Device, desc: &wgpu::RenderPipelineDescriptor<'_>) -> CompiledPipeline {
        CompiledPipeline::Ready(device.create_render_pipeline(desc))
    }
}

pub struct ChromeOverlay {
    pipeline: TexelPipeline,
    bound: VecDeque<(wgpu::Texture, wgpu::BindGroup)>,
    format: wgpu::TextureFormat,
    space: SurfaceColorSpace,
    quarter_turns: u32,
}

impl ChromeOverlay {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, space: SurfaceColorSpace, quarter_turns: u32) -> Self {
        let host = PipelineHost::new(Arc::new(CompiledAtOnce), None, None);
        let source = crate::shaders::overlay_shader(format, space, quarter_turns);
        let pipeline = TexelPipeline::new(device, &host, "UI over canvas", source, format, Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING));
        Self { pipeline, bound: VecDeque::new(), format, space, quarter_turns }
    }

    pub fn targets(&self, format: wgpu::TextureFormat, space: SurfaceColorSpace, quarter_turns: u32) -> bool {
        self.format == format && self.space == space && self.quarter_turns == quarter_turns % 4
    }

    pub fn bind(&mut self, device: &wgpu::Device, chrome: &wgpu::Texture) -> Option<(wgpu::RenderPipeline, wgpu::BindGroup)> {
        if !self.bound.iter().any(|(texture, _)| texture == chrome) {
            let group = self.pipeline.bind(device, "UI over canvas", &chrome.create_view(&Default::default()));
            if self.bound.len() == CHROME_SLOTS { self.bound.pop_front(); }
            self.bound.push_back((chrome.clone(), group));
        }
        let group = self.bound.iter().find(|(texture, _)| texture == chrome)?.1.clone();
        Some((self.pipeline.get()?.clone(), group))
    }

    pub fn to_buffer(&self, rect: PixelRect, chrome: &wgpu::Texture) -> PixelRect {
        crate::rotate_to_buffer(rect, [chrome.width(), chrome.height()], self.quarter_turns)
    }
}

pub fn glass_damage(scene: &SceneTransaction, backdrop_damage: &[PixelRect]) -> Vec<Rect> {
    if backdrop_damage.is_empty() { return Vec::new(); }
    let scale = scene.display_list.scale.max(f32::EPSILON);
    let damage: Vec<Rect> = backdrop_damage.iter()
        .map(|r| Rect::new(r.x as f32 / scale, r.y as f32 / scale, r.width as f32 / scale, r.height as f32 / scale))
        .collect();
    blur_owners(scene)
        .flat_map(|cmd| {
            let bounds = cmd.world_bounds(&scene.transforms);
            let whole = matches!(cmd, DrawCmd::GlassPanel { contrast: Some(contrast), .. } | DrawCmd::GlassPath { contrast: Some(contrast), .. } if contrast.probes());
            damage.iter().map(move |d| match d.intersect(bounds) {
                hit if whole && !hit.is_empty() => bounds.expand(1.0),
                hit => hit,
            })
        })
        .filter(|r| !r.is_empty())
        .collect()
}

pub fn glass_sample_rects(scene: &SceneTransaction, extent: [u32; 2]) -> Vec<PixelRect> {
    let scale = scene.display_list.scale;
    blur_owners(scene).filter(|cmd| scene.effects.effective_opacity(cmd.effect()) > 0.0)
        .map(|cmd| cmd.world_bounds(&scene.transforms).to_pixel_rect(scale, extent)).filter(|r| !r.is_empty()).collect()
}

pub fn glass_path_triangles<'a>(scene: &'a SceneTransaction, scale: f32, origin: [f32; 2], transform: ctk_scene::TransformId, mesh: &'a [ctk_scene::display::MaskTriangle]) -> impl Iterator<Item = BackdropMaskShape> + 'a {
    let origin = scene.transforms.transform_rect(transform, Rect::new(origin[0], origin[1], 0., 0.));
    let factors = scene.transforms.world_scale(transform);
    mesh.iter().map(move |t| BackdropMaskShape::Triangle {
        points: std::array::from_fn(|i| ([origin.x, origin.y][i % 2] + t.points[i] * factors[i % 2]) * scale),
        exterior: t.exterior,
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassFallback { pub shape: BackdropMaskShape, pub color: [f32; 4] }

pub fn glass_fallbacks(scene: &SceneTransaction) -> Vec<GlassFallback> {
    if scene.display_list.glass_fallback_weight >= 1.0 { return Vec::new(); }
    let scale = scene.display_list.scale;
    let mut out = Vec::new();
    for cmd in &scene.display_list.commands {
        if owns_blur_without_plane(scene, cmd) { continue; }
        match cmd {
            DrawCmd::GlassPanel { radii, shape, tint, contrast: Some(_), transform, effect, .. } => {
                let opacity = scene.effects.effective_opacity(*effect);
                if opacity <= 0.0 || tint[3] <= 0.0 { continue; }
                let [sx, sy] = scene.transforms.world_scale(*transform);
                out.push(GlassFallback {
                    shape: BackdropMaskShape::Rounded {
                        bounds: cmd.world_bounds(&scene.transforms).scale(scale).to_array(),
                        radii: radii.scale(scale * (sx + sy) * 0.5).0, circle: *shape == ShapeKind::Circle,
                    },
                    color: [tint[0], tint[1], tint[2], tint[3] * opacity],
                });
            }
            DrawCmd::GlassPath { origin, backdrop: Some(mesh), tint, contrast: Some(_), transform, effect, .. } => {
                let opacity = scene.effects.effective_opacity(*effect);
                if opacity <= 0.0 || tint[3] <= 0.0 { continue; }
                let color = [tint[0], tint[1], tint[2], tint[3] * opacity];
                out.extend(glass_path_triangles(scene, scale, *origin, *transform, mesh).map(|shape| GlassFallback { shape, color }));
            }
            _ => {}
        }
    }
    out
}
