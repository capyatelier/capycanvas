use crate::compositor::{
    CachedClip, avg_world_scale, device_offset, device_rect, resolve_cached_clip,
    resolve_scene_clips, scaled_thickness, surface_pixels,
};
use crate::pipeline_host::{CompiledPipeline, PipelineCompiler, PipelineHost};
use crate::presentation::TexelPipeline;
use crate::SurfaceColorSpace;
use ctk_scene::{DrawCmd, GlassMode, PixelRect, Rect, SceneTransaction, ShapeKind, StrokeAlign, TransformId, TransformTree};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub const CHROME_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
pub const CHROME_USAGE: wgpu::TextureUsages = wgpu::TextureUsages::RENDER_ATTACHMENT
    .union(wgpu::TextureUsages::COPY_SRC)
    .union(wgpu::TextureUsages::TEXTURE_BINDING);
pub const MAX_ELEVATED_LAYERS: usize = 3;
const ELEVATED_IDLE_FRAMES: u64 = 8;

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
    Superellipse { bounds: [f32; 4] },
    Triangle { points: [f32; 6], exterior: u32 },
    Arc { center: [f32; 2], radius: f32, band: f32, start: f32, sweep: f32, round_caps: bool },
    Rail { bounds: [f32; 4], center_x_dp: f32, travel_y_dp: [f32; 2], thumb_y_dp: f32, rail_scale: f32, px_per_dp: f32, tapered: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BackdropMask {
    pub shape: BackdropMaskShape,
    pub strength: f32,
    pub contrast: Option<ctk_scene::GlassContrast>,
    pub probe: [f32; 4],
    pub clip_rect: [f32; 4],
    pub clip_radii: [f32; 4],
    pub clip_shape: ShapeKind,
    pub mesh_id: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassPunch {
    pub cmd_idx: usize,
    pub overlap: Rect,
    pub painted: Rect,
    pub strength: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ElevatedLayerMasks {
    pub split_idx: usize,
    pub masks: Vec<BackdropMask>,
}

#[derive(Clone, Debug, Default)]
pub struct GlassClassification {
    pub masks: Vec<BackdropMask>,
    pub elevated: Vec<ElevatedLayerMasks>,
    pub punches: Vec<GlassPunch>,
    pub fallbacks: Vec<GlassFallback>,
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
    pub elevated: Vec<Vec<BackdropMask>>,
    pub still: Option<(wgpu::Texture, [f32; 4])>,
    pub blurs_artwork: bool,
}

#[derive(Clone)]
pub struct ElevatedChromeLayer {
    pub texture: wgpu::Texture,
    pub coverage: Vec<PixelRect>,
}

#[derive(Clone, Debug, Default)]
pub struct ChromeDamage {
    pub base: Vec<PixelRect>,
    pub elevated: Vec<Vec<PixelRect>>,
}

#[derive(Clone)]
pub struct ChromeFrame {
    pub texture: wgpu::Texture,
    pub elevated: Vec<ElevatedChromeLayer>,
    pub geometry: u64,
    pub turned_at: u64,
    pub physical: [u32; 2],
    pub scale: f64,
    pub corner_radius: f32,
    pub revision: u64,
    pub coverage: Vec<PixelRect>,
    pub glass_fallbacks: Vec<GlassFallback>,
    pub backdrop: Option<Arc<ChromeBackdrop>>,
    pub covers_canvas: bool,
    pub hides_content: bool,
    pub feedback: u64,
    lease: Option<Arc<ChromeLease>>,
    on_commit: Option<AcceptanceSlot>,
}

impl ChromeFrame {
    pub fn commit(&self) {
        if let Some(slot) = &self.on_commit {
            slot.commit();
        }
    }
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
    elevated: [Vec<wgpu::Texture>; CHROME_SLOTS],
    elevated_idle: Vec<u64>,
    generation: u64,
    rendered: [u64; CHROME_SLOTS],
    renders: u64,
    leased: [usize; CHROME_SLOTS],
    committed: u64,
    newest: Option<usize>,
    frame: Option<(u64, ChromeFrame)>,
    damage: VecDeque<(u64, ChromeDamage)>,
    ui_waits: bool,
    ui_wake: Option<Present>,
}

impl ChromeSlots {
    fn replace(&mut self, textures: Vec<wgpu::Texture>) {
        self.generation += 1;
        self.textures = textures;
        self.elevated = [Vec::new(), Vec::new()];
        self.elevated_idle.clear();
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

pub(crate) const SHADOW_REACH: f32 = 32.0;
const COVERAGE_TILE: u32 = 64;

pub fn chrome_coverage(scene: &SceneTransaction, extent: [u32; 2]) -> Vec<PixelRect> {
    chrome_coverage_range(scene, 0..scene.display_list.commands.len(), extent)
}

pub fn chrome_coverage_range(scene: &SceneTransaction, range: std::ops::Range<usize>, extent: [u32; 2]) -> Vec<PixelRect> {
    let scale = scene.display_list.scale;
    let [columns, rows] = extent.map(|side| side.div_ceil(COVERAGE_TILE) as usize);
    let mut covered = vec![false; columns * rows];
    let end = range.end.min(scene.display_list.commands.len());
    let start = range.start.min(end);
    for cmd in &scene.display_list.commands[start..end] {
        if matches!(cmd, DrawCmd::GlassRail { .. }) { continue; }
        let r = cmd.paint_world_bounds(&scene.transforms).expand(SHADOW_REACH).to_pixel_rect(scale, extent);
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

#[cfg(not(target_arch = "wasm32"))]
pub type ChromeAcceptance = Box<dyn FnOnce() + Send + 'static>;
#[cfg(target_arch = "wasm32")]
pub type ChromeAcceptance = Box<dyn FnOnce() + 'static>;

#[derive(Clone)]
struct AcceptanceSlot(Arc<Mutex<Option<ChromeAcceptance>>>);

impl AcceptanceSlot {
    #[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "Wasm chrome is single-threaded"))]
    fn new(accept: ChromeAcceptance) -> Self {
        Self(Arc::new(Mutex::new(Some(accept))))
    }

    fn commit(&self) {
        if let Some(accept) = self.0.lock().unwrap().take() {
            accept();
        }
    }
}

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

type OverlayPipelineCache = (wgpu::Device, Vec<((wgpu::TextureFormat, SurfaceColorSpace, u32), TexelPipeline)>);
pub struct ComposedChrome {
    composing: AtomicBool,
    canvas_idle: AtomicBool,
    canvas_hidden: AtomicBool,
    uses_glass: AtomicBool,
    extended_range: AtomicBool,
    slots: Arc<Mutex<ChromeSlots>>,
    present: Mutex<Option<Present>>,
    pending_configure: Mutex<Option<ChromeConfigure>>,
    configure_committer: Mutex<Option<Committer>>,
    feedback_requester: Mutex<Option<FeedbackRequester>>,
    next_feedback: AtomicU64,
    canvas_gpu: Mutex<CanvasGpuOpening>,
    overlay_pipelines: Mutex<Option<OverlayPipelineCache>>,
}

impl Default for ComposedChrome {
    fn default() -> Self {
        Self {
            composing: Default::default(), canvas_idle: Default::default(), canvas_hidden: Default::default(),
            uses_glass: AtomicBool::new(true), extended_range: Default::default(), slots: Default::default(), present: Default::default(),
            pending_configure: Default::default(), configure_committer: Default::default(),
            feedback_requester: Default::default(), next_feedback: Default::default(),
            canvas_gpu: Default::default(), overlay_pipelines: Default::default(),
        }
    }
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
        self.acquire_slot(None, 0).map(|(_, base, _, age, _)| (base, age))
    }

    pub fn acquire_layers(
        &self,
        device: &wgpu::Device,
        elevated_count: usize,
    ) -> Option<(usize, wgpu::Texture, Vec<wgpu::Texture>, u32, u8)> {
        self.acquire_slot(Some(device), elevated_count.min(MAX_ELEVATED_LAYERS))
    }

    fn acquire_slot(
        &self,
        device: Option<&wgpu::Device>,
        needed: usize,
    ) -> Option<(usize, wgpu::Texture, Vec<wgpu::Texture>, u32, u8)> {
        let mut slots = self.slots.lock().unwrap();
        let Some(slot) = (0..slots.textures.len()).find(|&slot| slots.newest != Some(slot) && slots.leased[slot] == 0) else {
            slots.ui_waits = true;
            return None;
        };
        slots.renders += 1;
        let age = match slots.rendered[slot] { 0 => 0, rendered => (slots.renders - rendered) as u32 };
        slots.rendered[slot] = slots.renders;
        for k in 0..needed {
            if k < slots.elevated_idle.len() {
                slots.elevated_idle[k] = 0;
            } else {
                slots.elevated_idle.push(0);
            }
        }
        for idle in slots.elevated_idle.iter_mut().skip(needed) {
            *idle = idle.saturating_add(1);
        }
        while slots.elevated_idle.last().is_some_and(|&idle| idle >= ELEVATED_IDLE_FRAMES) {
            slots.elevated_idle.pop();
            let keep = slots.elevated_idle.len();
            for bank in &mut slots.elevated {
                if bank.len() > keep {
                    bank.truncate(keep);
                }
            }
        }
        let base = slots.textures[slot].clone();
        let mut elevated_fresh = 0u8;
        let elevated = if let Some(device) = device && needed > 0 {
            let size = base.size();
            while slots.elevated[slot].len() < needed {
                let k = slots.elevated[slot].len();
                if k < 8 { elevated_fresh |= 1u8 << k; }
                let tex = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("ui elevated chrome"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: base.format(),
                    usage: CHROME_USAGE,
                    view_formats: &[],
                });
                slots.elevated[slot].push(tex);
            }
            slots.elevated[slot][..needed].to_vec()
        } else {
            Vec::new()
        };
        Some((slot, base, elevated, age, elevated_fresh))
    }

    pub fn elevated_bytes(&self) -> u64 {
        let slots = self.slots.lock().unwrap();
        slots.elevated.iter().flatten().map(|tex| {
            let s = tex.size();
            u64::from(s.width) * u64::from(s.height) * u64::from(tex.format().block_copy_size(None).unwrap_or(4))
        }).sum()
    }

    pub fn has_idle_elevated(&self, keep: usize) -> bool {
        let slots = self.slots.lock().unwrap();
        slots.elevated.iter().any(|bank| bank.len() > keep)
    }

    pub fn evict_elevated(&self, keep: usize) {
        let mut slots = self.slots.lock().unwrap();
        if slots.elevated_idle.len() > keep {
            slots.elevated_idle.truncate(keep);
        }
        for bank in &mut slots.elevated {
            if bank.len() > keep {
                bank.truncate(keep);
            }
        }
    }

    pub fn composes(&self) -> bool {
        self.composing.load(Ordering::Acquire)
    }

    pub fn set_canvas_idle(&self, idle: bool) { self.canvas_idle.store(idle, Ordering::Release); }
    pub fn canvas_idle(&self) -> bool { self.canvas_idle.load(Ordering::Acquire) }
    pub fn set_canvas_hidden(&self, hidden: bool) { self.canvas_hidden.store(hidden, Ordering::Release); }
    pub fn canvas_hidden(&self) -> bool { self.canvas_hidden.load(Ordering::Acquire) }
    pub fn set_uses_glass(&self, uses_glass: bool) { self.uses_glass.store(uses_glass, Ordering::Release); }
    pub fn uses_glass(&self) -> bool { self.uses_glass.load(Ordering::Acquire) }
    pub fn set_extended_range(&self, extended: bool) {
        if self.extended_range.swap(extended, Ordering::AcqRel) != extended { self.wake_ui(); }
    }
    pub fn extended_range(&self) -> bool { self.extended_range.load(Ordering::Acquire) }
    pub fn wake_ui(&self) { if let Some(wake) = self.slots.lock().unwrap().ui_wake.clone() { wake(); } }
    pub fn set_configure_committer(&self, committer: Committer) { *self.configure_committer.lock().unwrap() = Some(committer); }
    pub fn set_feedback_requester(&self, requester: FeedbackRequester) { *self.feedback_requester.lock().unwrap() = Some(requester); }
    pub fn mark_committed(&self, revision: u64) -> bool {
        let mut s = self.slots.lock().unwrap();
        (revision > s.committed).then(|| s.committed = revision).is_some()
    }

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
                (CanvasGpuOpening::Waiting(_), Err(_)) if self.composes() => return,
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
                    self.clear_frames().into_iter().collect()
                }
                _ => return,
            }
        };
        for wake in wakes {
            wake();
        }
    }

    pub fn canvas_gpu_lost(&self) {
        let wake = {
            let mut opening = self.canvas_gpu.lock().unwrap();
            if !matches!(*opening, CanvasGpuOpening::Opened(_)) { return; }
            let wake = self.clear_frames();
            *opening = CanvasGpuOpening::Waiting(wake.clone().into_iter().collect());
            wake
        };
        if let Some(wake) = wake { wake(); }
    }

    fn clear_frames(&self) -> Option<Present> {
        *self.overlay_pipelines.lock().unwrap() = None;
        let mut slots = self.slots.lock().unwrap();
        slots.replace(Vec::new());
        (slots.frame, slots.committed) = (None, 0);
        slots.damage.clear();
        slots.ui_wake.clone()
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
        elevated: Vec<ElevatedChromeLayer>,
        geometry: u64,
        turned_at: u64,
        physical: [u32; 2],
        scale: f64,
        corner_radius: f32,
        configure: Option<ChromeConfigure>,
        damage: &[PixelRect],
        elevated_damage: &[Vec<PixelRect>],
        coverage: Vec<PixelRect>,
        glass_fallbacks: Vec<GlassFallback>,
        backdrop: Option<Arc<ChromeBackdrop>>,
        covers_canvas: bool,
        hides_content: bool,
        on_commit: Option<ChromeAcceptance>,
    ) -> bool {
        let (previous_presented, revision, commit_slot) = {
            if let Some(next) = configure { self.queue_configure(next); }
            let mut slots = self.slots.lock().unwrap();
            let Some(newest) = slots.textures.iter().position(|slot| slot == texture) else { return false };
            let previous_presented = slots.frame.as_ref().is_none_or(|(_, p)| slots.committed >= p.revision && slots.leased.iter().all(|&n| n == 0));
            let generation = slots.generation;
            let resized = slots.frame.as_ref().is_none_or(|(shown, frame)| *shown != generation || frame.physical != physical);
            let revision = slots.frame.as_ref().map_or(1, |(_, frame)| frame.revision + 1);
            let feedback = self.next_feedback.swap(0, Ordering::AcqRel);
            let elevated_count = elevated.len();
            let on_commit = on_commit.map(AcceptanceSlot::new);
            let commit_slot = on_commit.clone();
            slots.frame = Some((
                generation,
                ChromeFrame {
                    texture: texture.clone(),
                    elevated,
                    geometry,
                    turned_at,
                    physical,
                    scale,
                    corner_radius,
                    revision,
                    coverage,
                    glass_fallbacks,
                    backdrop,
                    covers_canvas,
                    hides_content,
                    feedback,
                    lease: None,
                    on_commit,
                },
            ));
            slots.newest = Some(newest);
            let full = PixelRect { x: 0, y: 0, width: texture.width(), height: texture.height() };
            if slots.damage.len() == DAMAGE_HISTORY { slots.damage.pop_front(); }
            let recorded = if resized {
                ChromeDamage { base: vec![full], elevated: vec![vec![full]; elevated_count] }
            } else {
                ChromeDamage { base: damage.to_vec(), elevated: elevated_damage.to_vec() }
            };
            slots.damage.push_back((revision, recorded));
            (previous_presented, revision, commit_slot)
        };
        if let Some(present) = self.present.lock().unwrap().clone() {
            present();
            previous_presented
        } else {
            if self.mark_committed(revision)
                && let Some(slot) = commit_slot
            {
                slot.commit();
            }
            true
        }
    }

    pub fn latest(&self) -> Option<ChromeFrame> {
        let mut slots = self.slots.lock().unwrap();
        let (generation, mut frame) = slots.frame.clone()?;
        if let Some(slot) = slots.newest.filter(|_| generation == slots.generation) {
            slots.leased[slot] += 1;
            #[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "Composed chrome leases share Arc across native threads while Wasm GPU handles are single-threaded"))]
            { frame.lease = Some(Arc::new(ChromeLease { slots: Arc::clone(&self.slots), generation, slot })); }
        }
        Some(frame)
    }

    pub fn damage_since(&self, shown: u64, revision: u64, [width, height]: [u32; 2], elevated_count: usize) -> ChromeDamage {
        let slots = self.slots.lock().unwrap();
        let full = PixelRect { x: 0, y: 0, width, height };
        if slots.damage.front().is_none_or(|(oldest, _)| *oldest > shown + 1) {
            return ChromeDamage { base: vec![full], elevated: vec![vec![full]; elevated_count] };
        }
        let mut base = Vec::new();
        let mut elevated = vec![Vec::new(); elevated_count];
        for (published, dmg) in &slots.damage {
            if !(shown + 1..=revision).contains(published) { continue; }
            base.extend_from_slice(&dmg.base);
            for (dst, src) in elevated.iter_mut().zip(&dmg.elevated) {
                dst.extend_from_slice(src);
            }
        }
        ChromeDamage { base, elevated }
    }

    pub fn present_with(&self, present: Present) {
        *self.present.lock().unwrap() = Some(present);
    }

    pub fn overlay(&self, device: &wgpu::Device, format: wgpu::TextureFormat, space: SurfaceColorSpace, quarter_turns: u32) -> ChromeOverlay {
        let key = (format, space, quarter_turns % 4);
        if let Some((_, pipeline)) = self.overlay_pipelines.lock().unwrap().as_ref()
            .filter(|(cached, _)| cached == device)
            .and_then(|(_, entries)| entries.iter().find(|(k, _)| *k == key))
        {
            return ChromeOverlay::with_pipeline(pipeline.clone(), format, space, key.2);
        }
        let pipeline = ChromeOverlay::compile_pipeline(device, format, space, key.2);
        let mut guard = self.overlay_pipelines.lock().unwrap();
        let entries = match &mut *guard {
            Some((cached, entries)) if cached == device => entries,
            slot => &mut slot.insert((device.clone(), Vec::new())).1,
        };
        if !entries.iter().any(|(k, _)| *k == key) { entries.push((key, pipeline.clone())); }
        ChromeOverlay::with_pipeline(pipeline, format, space, key.2)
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
    base: VecDeque<(wgpu::Texture, wgpu::BindGroup)>,
    elevated: Vec<VecDeque<(wgpu::Texture, wgpu::BindGroup)>>,
    format: wgpu::TextureFormat,
    space: SurfaceColorSpace,
    quarter_turns: u32,
}

impl ChromeOverlay {
    fn compile_pipeline(device: &wgpu::Device, format: wgpu::TextureFormat, space: SurfaceColorSpace, quarter_turns: u32) -> TexelPipeline {
        let host = PipelineHost::new(Arc::new(CompiledAtOnce), None, None);
        let source = crate::shaders::overlay_shader(format, space, quarter_turns);
        TexelPipeline::new(device, &host, "UI over canvas", source, format, Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING))
    }

    fn with_pipeline(pipeline: TexelPipeline, format: wgpu::TextureFormat, space: SurfaceColorSpace, quarter_turns: u32) -> Self {
        Self { pipeline, base: VecDeque::new(), elevated: Vec::new(), format, space, quarter_turns: quarter_turns % 4 }
    }

    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, space: SurfaceColorSpace, quarter_turns: u32) -> Self {
        Self::with_pipeline(Self::compile_pipeline(device, format, space, quarter_turns), format, space, quarter_turns)
    }

    pub fn targets(&self, format: wgpu::TextureFormat, space: SurfaceColorSpace, quarter_turns: u32) -> bool {
        self.format == format && self.space == space && self.quarter_turns == quarter_turns % 4
    }

    fn bind_in(
        pipeline: &TexelPipeline,
        cache: &mut VecDeque<(wgpu::Texture, wgpu::BindGroup)>,
        device: &wgpu::Device,
        chrome: &wgpu::Texture,
    ) -> Option<(wgpu::RenderPipeline, wgpu::BindGroup)> {
        if cache.front().is_some_and(|(texture, _)| texture.size() != chrome.size() || texture.format() != chrome.format()) {
            cache.clear();
        }
        if !cache.iter().any(|(texture, _)| texture == chrome) {
            let group = pipeline.bind(device, "UI over canvas", &chrome.create_view(&Default::default()));
            if cache.len() == CHROME_SLOTS { cache.pop_front(); }
            cache.push_back((chrome.clone(), group));
        }
        let group = cache.iter().find(|(texture, _)| texture == chrome)?.1.clone();
        Some((pipeline.get()?.clone(), group))
    }

    pub fn bind(&mut self, device: &wgpu::Device, chrome: &wgpu::Texture) -> Option<(wgpu::RenderPipeline, wgpu::BindGroup)> {
        Self::bind_in(&self.pipeline, &mut self.base, device, chrome)
    }

    pub fn bind_elevated(
        &mut self,
        device: &wgpu::Device,
        layer: usize,
        chrome: &wgpu::Texture,
    ) -> Option<(wgpu::RenderPipeline, wgpu::BindGroup)> {
        if self.elevated.len() <= layer {
            self.elevated.resize_with(layer + 1, VecDeque::new);
        }
        Self::bind_in(&self.pipeline, &mut self.elevated[layer], device, chrome)
    }

    pub fn retain_elevated(&mut self, count: usize) {
        self.elevated.truncate(count);
    }

    pub fn to_buffer(&self, rect: PixelRect, chrome: &wgpu::Texture) -> PixelRect {
        crate::rotate_to_buffer(rect, [chrome.width(), chrome.height()], self.quarter_turns)
    }
}

fn surface_root_transform(transforms: &TransformTree, mut id: TransformId) -> TransformId {
    if id == TransformId::ROOT {
        return TransformId::ROOT;
    }
    for _ in 0..transforms.len() {
        match transforms.get(id).and_then(|node| node.parent) {
            Some(parent) if parent != TransformId::ROOT && parent != id => id = parent,
            _ => break,
        }
    }
    id
}

fn own_shadow(prev: &DrawCmd, cmd: &DrawCmd) -> bool {
    match (prev, cmd) {
        (
            DrawCmd::ShadowSdf { rect: sr, radii: srad, shape: ss, transform: st, .. },
            DrawCmd::GlassPanel { rect: gr, radii: grad, shape: gs, transform: gt, .. },
        ) => sr == gr && srad == grad && ss == gs && st == gt && !srad.has_negative(),
        (
            DrawCmd::ShadowSdf { rect: sr, radii: srad, shape: ss, transform: st, .. },
            DrawCmd::Popover { outline, glass: Some(_), transform: pt, .. },
        ) => *sr == outline.rect && *srad == ctk_scene::Radii::uniform(outline.radius) && *ss == outline.shape && st == pt,
        _ => false,
    }
}

fn surface_split_index(tx: &SceneTransaction, cmd_idx: usize) -> usize {
    let commands = &tx.display_list.commands;
    let cmd = &commands[cmd_idx];
    let root_tx = surface_root_transform(&tx.transforms, cmd.transform());
    let mut split = cmd_idx;
    if root_tx != TransformId::ROOT {
        while split > 0 && surface_root_transform(&tx.transforms, commands[split - 1].transform()) == root_tx {
            split -= 1;
        }
    } else {
        while split > 0 && own_shadow(&commands[split - 1], cmd) {
            split -= 1;
        }
    }
    split
}

fn blur_reach_logical(tx: &SceneTransaction) -> f32 {
    let levels = tx.display_list.blur_levels.clamp(3, 6) as f32;
    let offset = tx.display_list.blur_offset.max(0.0);
    let down = (0.5 * offset + 1.0) * (levels.exp2() - 4.0);
    let up = (offset + 1.0) * ((levels + 1.0).exp2() - 8.0);
    (12.0 + down + up).ceil() / tx.display_list.scale.max(0.1)
}

fn visible_cmd_bounds(tx: &SceneTransaction, cmd: &DrawCmd) -> Rect {
    if tx.effects.effective_opacity(cmd.effect()) <= 0.0 {
        return Rect::ZERO;
    }
    let world = cmd.world_bounds(&tx.transforms);
    if world.is_empty() {
        return Rect::ZERO;
    }
    match cmd.clip().and_then(|id| tx.clips.resolved(id, &tx.transforms)) {
        Some((clip, _)) => world.intersect(clip),
        None => world,
    }
}

fn at_rest(rect: Rect, scale: [f32; 2]) -> Rect {
    let [w, h] = [rect.width, rect.height];
    let [grow_x, grow_y] = [(w, scale[0]), (h, scale[1])].map(|(size, scale)| if scale > 0.0 && scale < 1.0 { size / scale - size } else { 0.0 });
    Rect::new(rect.x - grow_x * 0.5, rect.y - grow_y * 0.5, w + grow_x, h + grow_y)
}

fn glass_mode(cmd: &DrawCmd) -> Option<GlassMode> {
    match cmd {
        DrawCmd::GlassPanel { mode, .. } | DrawCmd::GlassPath { mode, .. } | DrawCmd::GlassArc { mode, .. } => Some(*mode),
        DrawCmd::Popover { glass, .. } => *glass,
        _ => None,
    }
}

fn is_menu_glass(cmd: &DrawCmd) -> bool {
    matches!(cmd, DrawCmd::Popover { glass: Some(GlassMode::ElevatedBlur), .. })
}

fn reserved_menu_start(tx: &SceneTransaction, cmd_idx: usize) -> Option<usize> {
    tx.display_list.layers.iter()
        .filter(|layer| layer.reserved_elevated && (layer.start..layer.end).contains(&cmd_idx))
        .map(|layer| layer.start)
        .min()
}

fn collect_elevated_splits(tx: &SceneTransaction) -> Vec<usize> {
    let mut groups: Vec<(usize, Rect)> = Vec::new();
    let mut menu_split: Option<usize> = None;
    for (cmd_idx, cmd) in tx.display_list.commands.iter().enumerate() {
        if glass_mode(cmd) != Some(GlassMode::ElevatedBlur) {
            continue;
        }
        let bounds = at_rest(visible_cmd_bounds(tx, cmd), tx.transforms.world_scale(cmd.transform()));
        if bounds.is_empty() {
            continue;
        }
        if let Some(start) = reserved_menu_start(tx, cmd_idx) {
            menu_split = Some(menu_split.map_or(start, |prev| prev.min(start)));
            continue;
        }
        let split_idx = surface_split_index(tx, cmd_idx);
        if is_menu_glass(cmd) {
            menu_split = Some(menu_split.map_or(split_idx, |prev| prev.min(split_idx)));
            continue;
        }
        match groups.iter_mut().find(|(idx, _)| *idx == split_idx) {
            Some((_, union)) => *union = union.union(bounds),
            None => groups.push((split_idx, bounds)),
        }
    }
    if let Some(menu_start) = menu_split {
        groups.retain(|(idx, _)| *idx < menu_start);
    }
    groups.sort_by_key(|(idx, _)| *idx);
    let reach = blur_reach_logical(tx);
    let lower_cap = if menu_split.is_some() { MAX_ELEVATED_LAYERS - 1 } else { MAX_ELEVATED_LAYERS };
    let mut splits = Vec::new();
    let mut layer_start = 0;
    for (split_idx, bounds) in groups {
        if splits.len() >= lower_cap {
            break;
        }
        if split_idx <= layer_start {
            continue;
        }
        let area = bounds.expand(reach);
        if tx.display_list.commands[layer_start..split_idx]
            .iter()
            .any(|prev| !visible_cmd_bounds(tx, prev).intersect(area).is_empty())
        {
            splits.push(split_idx);
            layer_start = split_idx;
        }
    }
    if let Some(menu_start) = menu_split {
        splits.push(menu_start);
    }
    splits
}

pub fn glass_path_triangles<'a>(scene: &'a SceneTransaction, scale: f32, origin: [f32; 2], transform: ctk_scene::TransformId, mesh: &'a [ctk_scene::display::MaskTriangle]) -> impl Iterator<Item = BackdropMaskShape> + 'a {
    let origin = device_rect(&scene.transforms, transform, Rect::new(origin[0], origin[1], 0., 0.), scale).scale(scale);
    let factors = scene.transforms.world_scale(transform).map(|v| v * scale);
    mesh.iter().map(move |t| BackdropMaskShape::Triangle {
        points: std::array::from_fn(|i| [origin.x, origin.y][i % 2] + t.points[i] * factors[i % 2]),
        exterior: t.exterior,
    })
}

fn resolve_clipped_px(clips: &[Option<CachedClip>], clip: Option<ctk_scene::ClipId>, item_px: Rect, viewport: Rect) -> Option<(crate::compositor::ShaderClip, Rect)> {
    let mut vis = item_px.intersect(viewport);
    if vis.is_empty() { return None; }
    let sc = resolve_cached_clip(clips, clip, item_px).to_shader_clip()?;
    if sc.rect[2] >= 0.0 { vis = vis.intersect(Rect::from_array(sc.rect)); }
    (!vis.is_empty()).then_some((sc, vis))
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

fn record_punch(ink: &[Rect], punches: &mut Vec<GlassPunch>, cmd_idx: usize, strength: f32, body_px: Rect, whole_shape: bool) {
    let overlap = ink.iter().fold(Rect::ZERO, |acc, &b| {
        let hit = body_px.intersect(b);
        if hit.is_empty() { acc } else if acc.is_empty() { hit } else { acc.union(hit) }
    });
    if !overlap.is_empty() {
        let painted = if whole_shape { body_px } else { overlap };
        punches.push(GlassPunch { cmd_idx, overlap, painted, strength });
    }
}

fn push_layer_mask(out: &mut GlassClassification, layer: usize, mask: BackdropMask) {
    if layer == 0 {
        out.masks.push(mask);
    } else {
        out.elevated[layer - 1].masks.push(mask);
    }
}

pub fn classify_glass(scene: &SceneTransaction, extent: [u32; 2]) -> GlassClassification {
    let mut out = GlassClassification::default();
    classify_glass_into(scene, extent, &mut out);
    out
}

pub fn classify_glass_into(scene: &SceneTransaction, extent: [u32; 2], out: &mut GlassClassification) {
    out.masks.clear();
    out.elevated.clear();
    out.punches.clear();
    out.fallbacks.clear();
    out.ink.clear();
    if extent[0] == 0 || extent[1] == 0 { return; }
    let splits = collect_elevated_splits(scene);
    out.elevated.extend(splits.into_iter().map(|split_idx| ElevatedLayerMasks { split_idx, masks: Vec::new() }));
    let scale = scene.display_list.scale.max(0.1);
    let viewport = Rect::new(0.0, 0.0, extent[0] as f32, extent[1] as f32);
    resolve_scene_clips(scene, scale, None, &mut out.clips);
    let (mut layer, mut covered) = (0usize, false);

    for (cmd_idx, cmd) in scene.display_list.commands.iter().enumerate() {
        while layer < out.elevated.len() && cmd_idx >= out.elevated[layer].split_idx {
            layer += 1;
            covered = false;
            out.ink.clear();
        }
        let opacity = scene.effects.effective_opacity(cmd.effect());
        if opacity <= 0.0 { continue; }
        match cmd {
            DrawCmd::QuadSdf { rect, fill, border_color, border_width, transform, clip, .. }
            | DrawCmd::ConcaveFillet { rect, fill, border_color, border_width, transform, clip, .. } => {
                let px = surface_pixels(&scene.transforms, *transform, *rect, scale);
                if let Some((_, vis)) = resolve_clipped_px(&out.clips, *clip, px, viewport) {
                    let bw = scaled_thickness(&scene.transforms, *transform, *border_width, scale);
                    push_fill_or_border(&mut out.ink, px, vis, fill[3] * opacity, border_color[3] * opacity, bw);
                    covered |= fill[3] * opacity >= 0.999 && vis.expand(1.0).intersect(viewport) == viewport && matches!(cmd, DrawCmd::QuadSdf { radii, shape, .. } if radii.0 == [0.0; 4] && *shape != ShapeKind::Superellipse);
                }
            }
            DrawCmd::Popover { outline, fill, border_color, border_width, glass, contrast, transform, clip, .. } => {
                let px = device_rect(&scene.transforms, *transform, outline.bounds(), scale).scale(scale);
                let Some((_, vis)) = resolve_clipped_px(&out.clips, *clip, px, viewport) else { continue };
                let is_contrast = glass.is_some() && contrast.is_some();
                if glass.is_some() {
                    let raw_strength = if is_contrast { opacity * fill[3] } else { opacity };
                    if raw_strength > 0.0 {
                        let wscale = scene.transforms.world_scale(*transform);
                        let body_px = device_rect(&scene.transforms, *transform, outline.rect, scale).scale(scale);
                        let r_px = outline.radius * avg_world_scale(&scene.transforms, *transform, scale);
                        let strength = if covered { 1.0 } else { raw_strength };
                        let probe = at_rest(scene.transforms.transform_rect(*transform, outline.rect), wscale).scale(scale).to_array();
                        if let Some((bc, _)) = resolve_clipped_px(&out.clips, *clip, body_px, viewport) {
                            let shape = BackdropMaskShape::Rounded {
                                bounds: body_px.to_array(),
                                radii: [r_px; 4],
                                circle: outline.shape == ShapeKind::Circle,
                            };
                            push_layer_mask(out, layer, BackdropMask { shape, strength, contrast: *contrast, probe, clip_rect: bc.rect, clip_radii: bc.radii, clip_shape: bc.shape, mesh_id: 0 });
                            if is_contrast {
                                out.fallbacks.push(GlassFallback { shape, color: [fill[0], fill[1], fill[2], strength] });
                            }
                        }
                        if let Some(pointer) = outline.pointer
                            && let Some(tri) = pointer.triangle()
                            && let Some((ac, _)) = resolve_clipped_px(&out.clips, *clip, device_rect(&scene.transforms, *transform, pointer.bounds(), scale).scale(scale), viewport)
                        {
                            let pt = |x, y| {
                                let r = device_rect(&scene.transforms, *transform, Rect::new(x, y, 0., 0.), scale).scale(scale);
                                [r.x, r.y]
                            };
                            let [p0, p1, p2] = [pt(tri[0], tri[1]), pt(tri[2], tri[3]), pt(tri[4], tri[5])];
                            let shape = BackdropMaskShape::Triangle { points: [p0[0], p0[1], p1[0], p1[1], p2[0], p2[1]], exterior: 6 };
                            push_layer_mask(out, layer, BackdropMask { shape, strength, contrast: *contrast, probe, clip_rect: ac.rect, clip_radii: ac.radii, clip_shape: ac.shape, mesh_id: 0 });
                            if is_contrast {
                                out.fallbacks.push(GlassFallback { shape, color: [fill[0], fill[1], fill[2], strength] });
                            }
                        }
                        record_punch(&out.ink, &mut out.punches, cmd_idx, raw_strength, vis, true);
                    }
                }
                let bw = scaled_thickness(&scene.transforms, *transform, *border_width, scale);
                push_fill_or_border(&mut out.ink, px, vis, if is_contrast { 0.0 } else { fill[3] * opacity }, border_color[3] * opacity, bw);
            }
            DrawCmd::StrokeQuad { rect, color, width, offset, align, transform, clip, .. } if color[3] * opacity > 0.0 && *width > 0.0 => {
                let expand = match align { StrokeAlign::Inside => *offset, StrokeAlign::Center => *offset + *width * 0.5, StrokeAlign::Outside => *offset + *width };
                let px = surface_pixels(&scene.transforms, *transform, rect.expand(expand.max(0.0)), scale);
                if let Some((_, vis)) = resolve_clipped_px(&out.clips, *clip, px, viewport) {
                    push_border_strips(&mut out.ink, px, scaled_thickness(&scene.transforms, *transform, *width, scale), vis);
                }
            }
            DrawCmd::ShadowSdf { .. } | DrawCmd::StrokeQuad { .. } => {}
            DrawCmd::Image { tint, .. } | DrawCmd::Icon { tint, .. } if tint[3] * opacity <= 0.0 => {}
            DrawCmd::RingArc { color, thickness, sweep_angle, .. } if color[3] * opacity <= 0.0 || *thickness <= 0.0 || sweep_angle.abs() <= 1e-6 => {}
            DrawCmd::FillQuad(_) | DrawCmd::StepArea { .. } | DrawCmd::Polyline { .. } | DrawCmd::GlyphRun { .. }
            | DrawCmd::TextRun(_) | DrawCmd::Custom(_) | DrawCmd::Image { .. } | DrawCmd::Icon { .. } | DrawCmd::RingArc { .. } => {
                let px = cmd.world_bounds(&scene.transforms).scale(scale);
                if let Some((_, vis)) = resolve_clipped_px(&out.clips, cmd.clip(), px, viewport) {
                    out.ink.push(vis);
                }
            }
            DrawCmd::GlassPanel { rect, radii, shape, tint, border_color, border_width, contrast, transform, clip, .. } => {
                let px = surface_pixels(&scene.transforms, *transform, *rect, scale);
                let Some((sc, vis)) = resolve_clipped_px(&out.clips, *clip, px, viewport) else { continue };
                let strength = if contrast.is_some() { opacity * tint[3] } else { opacity };
                if strength > 0.0 {
                    let r_px = radii.scale(avg_world_scale(&scene.transforms, *transform, scale)).0;
                    let mask_shape = match *shape {
                        ShapeKind::Superellipse => BackdropMaskShape::Superellipse { bounds: px.to_array() },
                        ShapeKind::Circle => BackdropMaskShape::Rounded { bounds: px.to_array(), radii: r_px, circle: true },
                        ShapeKind::Squircle => BackdropMaskShape::Rounded { bounds: px.to_array(), radii: r_px, circle: false },
                    };
                    let probe = at_rest(scene.transforms.transform_rect(*transform, *rect), scene.transforms.world_scale(*transform)).scale(scale).to_array();
                    let body = if covered { 1.0 } else { strength };
                    push_layer_mask(out, layer, BackdropMask { shape: mask_shape, strength: body, contrast: *contrast, probe, clip_rect: sc.rect, clip_radii: sc.radii, clip_shape: sc.shape, mesh_id: 0 });
                    if contrast.is_some() {
                        out.fallbacks.push(GlassFallback { shape: mask_shape, color: [tint[0], tint[1], tint[2], body] });
                    }
                    record_punch(&out.ink, &mut out.punches, cmd_idx, strength, vis, radii.has_negative());
                }
                let bw = scaled_thickness(&scene.transforms, *transform, *border_width, scale);
                push_fill_or_border(&mut out.ink, px, vis, if contrast.is_none() { tint[3] * opacity } else { 0.0 }, border_color[3] * opacity, bw);
            }
            DrawCmd::GlassPath { rect, origin, backdrop, tint, contrast, transform, clip, .. } => {
                let px = device_rect(&scene.transforms, *transform, *rect, scale).scale(scale);
                let Some((sc, vis)) = resolve_clipped_px(&out.clips, *clip, px, viewport) else { continue };
                let strength = if contrast.is_some() { opacity * tint[3] } else { opacity };
                if strength > 0.0 {
                    let probe = at_rest(scene.transforms.transform_rect(*transform, *rect), scene.transforms.world_scale(*transform)).scale(scale).to_array();
                    let body = if covered { 1.0 } else { strength };
                    if let Some(mesh) = backdrop {
                        for shape in glass_path_triangles(scene, scale, *origin, *transform, mesh) {
                            push_layer_mask(out, layer, BackdropMask { shape, strength: body, contrast: *contrast, probe, clip_rect: sc.rect, clip_radii: sc.radii, clip_shape: sc.shape, mesh_id: (cmd_idx as u64) + 1 });
                            if contrast.is_some() {
                                out.fallbacks.push(GlassFallback { shape, color: [tint[0], tint[1], tint[2], body] });
                            }
                        }
                    }
                    record_punch(&out.ink, &mut out.punches, cmd_idx, strength, vis, false);
                }
                if contrast.is_none() && tint[3] * opacity > 0.0 { out.ink.push(vis); }
            }
            DrawCmd::GlassArc { center, radius, thickness, start_angle, sweep_angle, round_caps, align, tint, contrast, transform, clip, .. } => {
                if *thickness <= 0.0 || sweep_angle.abs() <= 1e-6 { continue; }
                let (off, wscale) = (device_offset(&scene.transforms, *transform, scale), scene.transforms.world_scale(*transform));
                let (cx, cy) = ((center[0] * wscale[0] + off[0]) * scale, (center[1] * wscale[1] + off[1]) * scale);
                let r_scale = avg_world_scale(&scene.transforms, *transform, scale);
                let (r_px, t_px) = (radius.max(0.0) * r_scale, thickness.max(0.0) * r_scale);
                let (r_inner, r_outer) = match align {
                    StrokeAlign::Inside => ((r_px - t_px).max(0.0), r_px),
                    StrokeAlign::Center => ((r_px - t_px * 0.5).max(0.0), r_px + t_px * 0.5),
                    StrokeAlign::Outside => (r_px, r_px + t_px),
                };
                if r_outer <= r_inner { continue; }
                let span = r_outer + 1.5;
                let outer = Rect::new(cx - span, cy - span, span * 2.0, span * 2.0);
                let Some((sc, vis)) = resolve_clipped_px(&out.clips, *clip, outer, viewport) else { continue };
                let shape = BackdropMaskShape::Arc {
                    center: [cx, cy], radius: (r_inner + r_outer) * 0.5, band: r_outer - r_inner,
                    start: *start_angle, sweep: *sweep_angle, round_caps: *round_caps,
                };
                let strength = if contrast.is_some() { opacity * tint[3] } else { opacity };
                if strength > 0.0 {
                    let body = if covered { 1.0 } else { strength };
                    push_layer_mask(out, layer, BackdropMask { shape, strength: body, contrast: *contrast, probe: outer.to_array(), clip_rect: sc.rect, clip_radii: sc.radii, clip_shape: sc.shape, mesh_id: 0 });
                    if contrast.is_some() {
                        out.fallbacks.push(GlassFallback { shape, color: [tint[0], tint[1], tint[2], body] });
                    }
                    record_punch(&out.ink, &mut out.punches, cmd_idx, strength, vis, true);
                }
                if contrast.is_none() && tint[3] * opacity > 0.0 { out.ink.push(vis); }
            }
            DrawCmd::GlassRail { center_x, travel_y, thumb_half_extents, scale: rail_scale, tapered, thumb_transform, transform, clip, .. } => {
                let (off, wscale) = (device_offset(&scene.transforms, *transform, scale), scene.transforms.world_scale(*transform));
                let (thumb_off, thumb_wscale) = (device_offset(&scene.transforms, *thumb_transform, scale), scene.transforms.world_scale(*thumb_transform));
                let sc_dp = rail_scale.max(0.0) * (wscale[0] + wscale[1]) * 0.5;
                if sc_dp <= 0.0 { continue; }
                let center_x_dp = center_x * wscale[0] + off[0];
                let ty0 = travel_y[0] * wscale[1] + off[1];
                let ty1 = travel_y[1] * wscale[1] + off[1];
                let (ty0_dp, ty1_dp) = (ty0.min(ty1), ty0.max(ty1));
                let thumb_y_dp = travel_y[1] * thumb_wscale[1] + thumb_off[1];
                let half_w = thumb_half_extents[0].max(0.0) * sc_dp;
                let cap_y = thumb_half_extents[1].max(0.0) * sc_dp;
                let shadow_pad = 20.4;
                let outer_px = Rect::from_min_max(
                    (center_x_dp - half_w - shadow_pad) * scale - 1.0,
                    (ty0_dp.min(thumb_y_dp) - cap_y - shadow_pad) * scale - 1.0,
                    (center_x_dp + half_w + shadow_pad) * scale + 1.0,
                    (ty1_dp.max(thumb_y_dp) + cap_y + shadow_pad) * scale + 1.0,
                );
                let Some((sc, vis)) = resolve_clipped_px(&out.clips, *clip, outer_px, viewport) else { continue };
                let shape = BackdropMaskShape::Rail {
                    bounds: vis.to_array(),
                    center_x_dp,
                    travel_y_dp: [ty0_dp, ty1_dp],
                    thumb_y_dp,
                    rail_scale: sc_dp,
                    px_per_dp: scale,
                    tapered: *tapered,
                };
                push_layer_mask(out, layer, BackdropMask {
                    shape,
                    strength: opacity,
                    contrast: None,
                    probe: vis.to_array(),
                    clip_rect: sc.rect,
                    clip_radii: sc.radii,
                    clip_shape: sc.shape,
                    mesh_id: 0,
                });
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassFallback { pub shape: BackdropMaskShape, pub color: [f32; 4] }
