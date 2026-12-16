use crate::compositor::{
    CachedClip, avg_world_scale, blur_owners, collect_elevated_ui_beneath, device_offset,
    device_rect, resolve_cached_clip, resolve_scene_clips, scaled_thickness, surface_pixels,
};
use crate::pipeline_host::{CompiledPipeline, PipelineCompiler, PipelineHost};
use crate::presentation::TexelPipeline;
use crate::SurfaceColorSpace;
use ctk_scene::{DrawCmd, PixelRect, Rect, SceneTransaction, ShapeKind, StrokeAlign};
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
    Arc { center: [f32; 2], radius: f32, band: f32, start: f32, sweep: f32, round_caps: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BackdropMask {
    pub shape: BackdropMaskShape,
    pub strength: f32,
    pub contrast: Option<ctk_scene::GlassContrast>,
    pub probe: [f32; 4],
    pub clip_rect: [f32; 4],
    pub clip_radii: [f32; 4],
    pub mesh_id: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassPunch {
    pub cmd_idx: usize,
    pub overlap: Rect,
    pub strength: f32,
}

#[derive(Clone, Debug, Default)]
pub struct GlassClassification {
    pub masks: Vec<BackdropMask>,
    pub punches: Vec<GlassPunch>,
    pub sample_rects: Vec<PixelRect>,
    pub fallbacks: Vec<GlassFallback>,
    pub elevated_cmds: Vec<usize>,
    clips: Vec<Option<CachedClip>>,
    ink: Vec<Rect>,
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
    fn replace(&mut self, textures: Vec<wgpu::Texture>) {
        self.generation += 1;
        self.textures = textures;
        self.rendered = [0; CHROME_SLOTS];
        self.leased = [0; CHROME_SLOTS];
        self.newest = None;
    }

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

    pub fn set_textures(&self, device: &wgpu::Device, textures: [wgpu::Texture; CHROME_SLOTS]) {
        let opening = self.canvas_gpu.lock().unwrap();
        if matches!(&*opening, CanvasGpuOpening::Opened(gpu) if gpu.device != *device) { return; }
        self.slots.lock().unwrap().replace(textures.into());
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
        let wakes = {
            let mut opening = self.canvas_gpu.lock().unwrap();
            match (&mut *opening, opened) {
                (CanvasGpuOpening::Waiting(waiting), opened) => {
                    let waiting = std::mem::take(waiting);
                    *opening = match opened {
                        Ok(gpu) => CanvasGpuOpening::Opened(gpu),
                        Err(error) => CanvasGpuOpening::Failed(error),
                    };
                    waiting
                }
                (CanvasGpuOpening::Opened(current), Ok(gpu)) if current.device != gpu.device => {
                    *current = gpu;
                    let mut slots = self.slots.lock().unwrap();
                    slots.replace(Vec::new());
                    slots.frame = None;
                    slots.ui_wake.clone().into_iter().collect()
                }
                _ => return,
            }
        };
        for wake in wakes {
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
            let Some(newest) = slots.textures.iter().position(|slot| slot == texture) else { return };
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
            slots.newest = Some(newest);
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

pub fn glass_path_triangles<'a>(scene: &'a SceneTransaction, scale: f32, origin: [f32; 2], transform: ctk_scene::TransformId, mesh: &'a [ctk_scene::display::MaskTriangle]) -> impl Iterator<Item = BackdropMaskShape> + 'a {
    let origin = device_rect(&scene.transforms, transform, Rect::new(origin[0], origin[1], 0., 0.), scale).scale(scale);
    let factors = scene.transforms.world_scale(transform).map(|v| v * scale);
    mesh.iter().map(move |t| BackdropMaskShape::Triangle {
        points: std::array::from_fn(|i| [origin.x, origin.y][i % 2] + t.points[i] * factors[i % 2]),
        exterior: t.exterior,
    })
}

fn resolve_clipped_px(clips: &[Option<CachedClip>], clip: Option<ctk_scene::ClipId>, item_px: Rect, viewport: Rect) -> Option<([f32; 4], [f32; 4], Rect)> {
    let mut vis = item_px.intersect(viewport);
    if vis.is_empty() { return None; }
    let (cr, cr_r) = resolve_cached_clip(clips, clip, item_px).to_shader_clip()?;
    if cr[2] >= 0.0 { vis = vis.intersect(Rect::from_array(cr)); }
    (!vis.is_empty()).then_some((cr, cr_r, vis))
}

fn push_border_strips(ink: &mut Vec<Rect>, rect: Rect, bw: f32, clip_vis: Rect) {
    let t = (bw + 1.0).max(1.0);
    for strip in [
        Rect::new(rect.x, rect.y, rect.width, t.min(rect.height)),
        Rect::new(rect.x, (rect.max_y() - t).max(rect.y), rect.width, t.min(rect.height)),
        Rect::new(rect.x, rect.y, t.min(rect.width), rect.height),
        Rect::new((rect.max_x() - t).max(rect.x), rect.y, t.min(rect.width), rect.height),
    ] {
        let vis = strip.intersect(clip_vis);
        if !vis.is_empty() { ink.push(vis); }
    }
}

fn push_fill_or_border(ink: &mut Vec<Rect>, px: Rect, vis: Rect, fill_a: f32, border_a: f32, bw_px: f32) {
    if fill_a > 0.0 {
        ink.push(vis);
    } else if bw_px > 0.0 && border_a > 0.0 {
        push_border_strips(ink, px, bw_px, vis);
    }
}

fn record_punch(ink: &[Rect], punches: &mut Vec<GlassPunch>, cmd_idx: usize, strength: f32, body_px: Rect) {
    let overlap = ink.iter().fold(Rect::ZERO, |acc, &b| {
        let hit = body_px.intersect(b);
        if hit.is_empty() { acc } else if acc.is_empty() { hit } else { acc.union(hit) }
    });
    if !overlap.is_empty() {
        punches.push(GlassPunch { cmd_idx, overlap, strength });
    }
}

fn record_elevated(out: &mut GlassClassification, cmd: &DrawCmd, scene: &SceneTransaction, scale: f32, extent: [u32; 2], vis: Rect) {
    let sr = cmd.world_bounds(&scene.transforms).to_pixel_rect(scale, extent);
    if !sr.is_empty() { out.sample_rects.push(sr); }
    out.ink.push(vis);
}

pub fn classify_glass(scene: &SceneTransaction, extent: [u32; 2]) -> GlassClassification {
    let mut out = GlassClassification::default();
    classify_glass_into(scene, extent, &mut out);
    out
}

pub fn classify_glass_into(scene: &SceneTransaction, extent: [u32; 2], out: &mut GlassClassification) {
    out.masks.clear();
    out.punches.clear();
    out.sample_rects.clear();
    out.fallbacks.clear();
    out.elevated_cmds.clear();
    out.ink.clear();
    if extent[0] == 0 || extent[1] == 0 { return; }
    collect_elevated_ui_beneath(scene, &mut out.elevated_cmds);
    let scale = scene.display_list.scale.max(0.1);
    let viewport = Rect::new(0.0, 0.0, extent[0] as f32, extent[1] as f32);
    resolve_scene_clips(scene, scale, &mut out.clips);
    let weight = scene.display_list.glass_fallback_weight;

    for (cmd_idx, cmd) in scene.display_list.commands.iter().enumerate() {
        let opacity = scene.effects.effective_opacity(cmd.effect());
        if opacity <= 0.0 { continue; }
        match cmd {
            DrawCmd::QuadSdf { rect, fill, border_color, border_width, transform, clip, .. }
            | DrawCmd::ConcaveFillet { rect, fill, border_color, border_width, transform, clip, .. } => {
                let px = surface_pixels(&scene.transforms, *transform, *rect, scale);
                if let Some((_, _, vis)) = resolve_clipped_px(&out.clips, *clip, px, viewport) {
                    let bw = scaled_thickness(&scene.transforms, *transform, *border_width, scale);
                    push_fill_or_border(&mut out.ink, px, vis, fill[3] * opacity, border_color[3] * opacity, bw);
                }
            }
            DrawCmd::Popover { outline, fill, border_color, border_width, transform, clip, .. } => {
                let px = device_rect(&scene.transforms, *transform, outline.bounds(), scale).scale(scale);
                if let Some((_, _, vis)) = resolve_clipped_px(&out.clips, *clip, px, viewport) {
                    let bw = scaled_thickness(&scene.transforms, *transform, *border_width, scale);
                    push_fill_or_border(&mut out.ink, px, vis, fill[3] * opacity, border_color[3] * opacity, bw);
                }
            }
            DrawCmd::StrokeQuad { rect, color, width, offset, align, transform, clip, .. } if color[3] * opacity > 0.0 && *width > 0.0 => {
                let expand = match align { StrokeAlign::Inside => *offset, StrokeAlign::Center => *offset + *width * 0.5, StrokeAlign::Outside => *offset + *width };
                let px = surface_pixels(&scene.transforms, *transform, rect.expand(expand.max(0.0)), scale);
                if let Some((_, _, vis)) = resolve_clipped_px(&out.clips, *clip, px, viewport) {
                    push_border_strips(&mut out.ink, px, scaled_thickness(&scene.transforms, *transform, *width, scale), vis);
                }
            }
            DrawCmd::ShadowSdf { .. } | DrawCmd::StrokeQuad { .. } => {}
            DrawCmd::Image { tint, .. } | DrawCmd::Icon { tint, .. } if tint[3] * opacity <= 0.0 => {}
            DrawCmd::RingArc { color, thickness, sweep_angle, .. } if color[3] * opacity <= 0.0 || *thickness <= 0.0 || sweep_angle.abs() <= 1e-6 => {}
            DrawCmd::FillQuad(_) | DrawCmd::StepArea { .. } | DrawCmd::Polyline { .. } | DrawCmd::GlyphRun { .. }
            | DrawCmd::TextRun(_) | DrawCmd::Custom(_) | DrawCmd::Image { .. } | DrawCmd::Icon { .. } | DrawCmd::RingArc { .. } => {
                let px = cmd.world_bounds(&scene.transforms).scale(scale);
                if let Some((_, _, vis)) = resolve_clipped_px(&out.clips, cmd.clip(), px, viewport) {
                    out.ink.push(vis);
                }
            }
            DrawCmd::GlassPanel { rect, radii, shape, tint, border_color, border_width, contrast, transform, clip, .. } => {
                let px = surface_pixels(&scene.transforms, *transform, *rect, scale);
                let Some((clip_rect, clip_radii, vis)) = resolve_clipped_px(&out.clips, *clip, px, viewport) else { continue };
                if out.elevated_cmds.binary_search(&cmd_idx).is_ok() {
                    record_elevated(out, cmd, scene, scale, extent, vis);
                    continue;
                }
                let strength = if contrast.is_some() { opacity * tint[3] } else { opacity };
                if strength > 0.0 {
                    let r_px = radii.scale(avg_world_scale(&scene.transforms, *transform, scale)).0;
                    let mask_shape = BackdropMaskShape::Rounded { bounds: px.to_array(), radii: r_px, circle: *shape == ShapeKind::Circle };
                    let probe = scene.transforms.transform_rect(*transform, *rect).scale(scale).to_array();
                    out.masks.push(BackdropMask { shape: mask_shape, strength, contrast: *contrast, probe, clip_rect, clip_radii, mesh_id: 0 });
                    if contrast.is_some() && weight < 1.0 && tint[3] > 0.0 {
                        out.fallbacks.push(GlassFallback { shape: mask_shape, color: [tint[0], tint[1], tint[2], strength] });
                    }
                    record_punch(&out.ink, &mut out.punches, cmd_idx, strength, vis);
                }
                let bw = scaled_thickness(&scene.transforms, *transform, *border_width, scale);
                push_fill_or_border(&mut out.ink, px, vis, if contrast.is_none() { tint[3] * opacity } else { 0.0 }, border_color[3] * opacity, bw);
            }
            DrawCmd::GlassPath { rect, origin, backdrop, tint, contrast, transform, clip, .. } => {
                let px = device_rect(&scene.transforms, *transform, *rect, scale).scale(scale);
                let Some((clip_rect, clip_radii, vis)) = resolve_clipped_px(&out.clips, *clip, px, viewport) else { continue };
                if out.elevated_cmds.binary_search(&cmd_idx).is_ok() {
                    record_elevated(out, cmd, scene, scale, extent, vis);
                    continue;
                }
                let strength = if contrast.is_some() { opacity * tint[3] } else { opacity };
                if strength > 0.0 {
                    let probe = scene.transforms.transform_rect(*transform, *rect).scale(scale).to_array();
                    if let Some(mesh) = backdrop {
                        for shape in glass_path_triangles(scene, scale, *origin, *transform, mesh) {
                            out.masks.push(BackdropMask { shape, strength, contrast: *contrast, probe, clip_rect, clip_radii, mesh_id: (cmd_idx as u64) + 1 });
                            if contrast.is_some() && weight < 1.0 && tint[3] > 0.0 {
                                out.fallbacks.push(GlassFallback { shape, color: [tint[0], tint[1], tint[2], strength] });
                            }
                        }
                    }
                    record_punch(&out.ink, &mut out.punches, cmd_idx, strength, vis);
                }
                if contrast.is_none() && tint[3] * opacity > 0.0 { out.ink.push(vis); }
            }
            DrawCmd::GlassArc { center, radius, thickness, start_angle, sweep_angle, round_caps, align, tint, transform, clip, .. } => {
                if *thickness <= 0.0 || sweep_angle.abs() <= 1e-6 { continue; }
                let (off, wscale) = (device_offset(&scene.transforms, *transform, scale), scene.transforms.world_scale(*transform));
                let (cx, cy) = ((center[0] * wscale[0] + off[0]) * scale, (center[1] * wscale[1] + off[1]) * scale);
                let r_scale = scale * (wscale[0] + wscale[1]) * 0.5;
                let (r_px, t_px) = (radius.max(0.0) * r_scale, thickness.max(0.0) * r_scale);
                let (r_inner, r_outer) = match align {
                    StrokeAlign::Inside => ((r_px - t_px).max(0.0), r_px),
                    StrokeAlign::Center => ((r_px - t_px * 0.5).max(0.0), r_px + t_px * 0.5),
                    StrokeAlign::Outside => (r_px, r_px + t_px),
                };
                if r_outer <= r_inner { continue; }
                let span = r_outer + 1.5;
                let outer = Rect::new(cx - span, cy - span, span * 2.0, span * 2.0);
                let Some((clip_rect, clip_radii, vis)) = resolve_clipped_px(&out.clips, *clip, outer, viewport) else { continue };
                if out.elevated_cmds.binary_search(&cmd_idx).is_ok() {
                    record_elevated(out, cmd, scene, scale, extent, vis);
                    continue;
                }
                let shape = BackdropMaskShape::Arc {
                    center: [cx, cy], radius: (r_inner + r_outer) * 0.5, band: r_outer - r_inner,
                    start: *start_angle, sweep: *sweep_angle, round_caps: *round_caps,
                };
                out.masks.push(BackdropMask { shape, strength: opacity, contrast: None, probe: outer.to_array(), clip_rect, clip_radii, mesh_id: 0 });
                record_punch(&out.ink, &mut out.punches, cmd_idx, opacity, vis);
                if tint[3] * opacity > 0.0 { out.ink.push(vis); }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassFallback { pub shape: BackdropMaskShape, pub color: [f32; 4] }
