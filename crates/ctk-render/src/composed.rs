use crate::compositor::blur_owners;
use crate::pipeline_host::{CompiledPipeline, PipelineCompiler, PipelineHost};
use crate::presentation::TexelPipeline;
use crate::SurfaceColorSpace;
use ctk_scene::{PixelRect, Rect, SceneTransaction};
use std::sync::atomic::{AtomicBool, Ordering};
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

#[derive(Clone)]
pub struct ChromeFrame {
    pub texture: wgpu::Texture,
    pub geometry: u64,
    pub physical: [u32; 2],
    pub scale: f64,
    pub corner_radius: f32,
    pub revision: u64,
    pub coverage: Vec<PixelRect>,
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

type Present = Arc<dyn PresentChrome>;
type Committer = Arc<dyn CommitConfigure>;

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
    frame: Mutex<Option<ChromeFrame>>,
    damage: Mutex<Vec<PixelRect>>,
    present: Mutex<Option<Present>>,
    pending_configure: Mutex<Option<ChromeConfigure>>,
    configure_committer: Mutex<Option<Committer>>,
    canvas_gpu: Mutex<CanvasGpuOpening>,
}

const UNTAKEN_DAMAGE_RECTS: usize = 8;

impl ComposedChrome {
    pub fn compose(&self) {
        self.composing.store(true, Ordering::Release);
    }

    pub fn composes(&self) -> bool {
        self.composing.load(Ordering::Acquire)
    }

    pub fn set_canvas_idle(&self, idle: bool) { self.canvas_idle.store(idle, Ordering::Release); }
    pub fn canvas_idle(&self) -> bool { self.canvas_idle.load(Ordering::Acquire) }
    pub fn set_canvas_hidden(&self, hidden: bool) { self.canvas_hidden.store(hidden, Ordering::Release); }
    pub fn canvas_hidden(&self) -> bool { self.canvas_hidden.load(Ordering::Acquire) }
    pub fn set_configure_committer(&self, committer: Committer) { *self.configure_committer.lock().unwrap() = Some(committer); }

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
    ) {
        {
            if let Some(next) = configure { self.queue_configure(next); }
            let mut frame = self.frame.lock().unwrap();
            let resized = frame.as_ref().is_none_or(|frame| frame.texture != *texture || frame.physical != physical);
            let revision = frame.as_ref().map_or(1, |frame| frame.revision + 1);
            *frame = Some(ChromeFrame { texture: texture.clone(), geometry, physical, scale, corner_radius, revision, coverage });
            let mut untaken = self.damage.lock().unwrap();
            let full = PixelRect { x: 0, y: 0, width: texture.width(), height: texture.height() };
            untaken.extend(if resized { std::slice::from_ref(&full) } else { damage });
            if untaken.len() > UNTAKEN_DAMAGE_RECTS {
                let bounds = untaken.iter().copied().reduce(PixelRect::union).unwrap_or(full);
                *untaken = vec![bounds];
            }
        }
        let present = self.present.lock().unwrap().clone();
        if let Some(present) = present { present(); }
    }

    pub fn latest(&self) -> Option<ChromeFrame> {
        self.frame.lock().unwrap().clone()
    }

    pub fn take_damage(&self) -> Vec<PixelRect> {
        std::mem::take(&mut *self.damage.lock().unwrap())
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
    bound: Option<(wgpu::Texture, wgpu::BindGroup)>,
    format: wgpu::TextureFormat,
    space: SurfaceColorSpace,
    quarter_turns: u32,
}

impl ChromeOverlay {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, space: SurfaceColorSpace, quarter_turns: u32) -> Self {
        let host = PipelineHost::new(Arc::new(CompiledAtOnce), None, None);
        let source = crate::shaders::overlay_shader(format, space, quarter_turns);
        let pipeline = TexelPipeline::new(device, &host, "UI over canvas", source, format, Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING));
        Self { pipeline, bound: None, format, space, quarter_turns }
    }

    pub fn targets(&self, format: wgpu::TextureFormat, space: SurfaceColorSpace, quarter_turns: u32) -> bool {
        self.format == format && self.space == space && self.quarter_turns == quarter_turns % 4
    }

    pub fn bind(&mut self, device: &wgpu::Device, chrome: &wgpu::Texture) -> Option<(wgpu::RenderPipeline, wgpu::BindGroup)> {
        if self.bound.as_ref().is_none_or(|(texture, _)| texture != chrome) {
            let group = self.pipeline.bind(device, "UI over canvas", &chrome.create_view(&Default::default()));
            self.bound = Some((chrome.clone(), group));
        }
        Some((self.pipeline.get()?.clone(), self.bound.as_ref()?.1.clone()))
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
            damage.iter().map(move |d| d.intersect(bounds))
        })
        .filter(|r| !r.is_empty())
        .collect()
}
