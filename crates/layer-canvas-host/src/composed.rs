use ctk_loop::{MaybeSend, MaybeSync};
use layer_render_wgpu::SdrSurfaceColor;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub struct ComposedChromeState {
    pub revision: u64,
    pub surround: [f32; 4],
    pub backdrops: Vec<layer_render_wgpu::BackdropRegion>,
    pub elevated_backdrops: Vec<Vec<layer_render_wgpu::BackdropRegion>>,
    pub style: layer_render_wgpu::BackdropBlurStyle,
    pub still: Option<(wgpu::Texture, [f32; 4])>,
    pub blurs_artwork: bool,
}

#[derive(Clone)]
pub struct ElevatedComposedLayer {
    pub texture: wgpu::Texture,
    pub coverage: Vec<[u32; 4]>,
}

#[derive(Clone, Debug, Default)]
pub struct ComposedDamage {
    pub base: Vec<[u32; 4]>,
    pub elevated: Vec<Vec<[u32; 4]>>,
}

#[derive(Clone)]
pub struct ComposedFrame {
    pub texture: wgpu::Texture,
    pub elevated: Vec<ElevatedComposedLayer>,
    pub geometry: u64,
    pub physical: [u32; 2],
    pub scale: f64,
    pub corner_radius: f32,
    pub revision: u64,
    pub coverage: Vec<[u32; 4]>,
    pub glass_fallbacks: Vec<(layer_render_wgpu::BackdropRegion, [f32; 4])>,
    pub chrome: Option<Arc<ComposedChromeState>>,
    pub covers_canvas: bool,
    pub hides_content: bool,
    pub feedback: u64,
    pub lease: Option<Arc<dyn FrameLease>>,
}

pub trait FrameLease: MaybeSend + MaybeSync {}

impl<T: MaybeSend + MaybeSync> FrameLease for T {}

impl ComposedFrame {
    pub fn shows_over(&self, canvas_geometry: u64, canvas_extent: [u32; 2]) -> bool {
        self.geometry >= canvas_geometry && self.physical == canvas_extent
    }

    pub fn self_contained_ui(&self) -> bool {
        self.covers_canvas || self.hides_content || self.chrome.as_ref().is_some_and(|c| c.still.is_some())
    }

    pub fn needs_artwork_source(&self) -> bool {
        !self.covers_canvas && self.chrome.as_ref().is_some_and(|c| c.blurs_artwork && c.still.is_none() && !c.backdrops.is_empty())
    }
}

pub trait PresentLayer: Fn() + MaybeSend + MaybeSync {}

impl<F: Fn() + MaybeSend + MaybeSync> PresentLayer for F {}

pub trait ComposedLayer: MaybeSend + MaybeSync {
    fn composes(&self) -> bool;
    fn owns_chrome(&self) -> bool { false }
    fn canvas_idle(&self) -> bool { false }
    fn canvas_hidden(&self) -> bool { false }
    fn uses_glass(&self) -> bool { true }
    fn wake_ui(&self) {}
    fn latest(&self) -> Option<ComposedFrame>;
    fn damage_since(&self, shown: u64, frame: &ComposedFrame) -> ComposedDamage;
    fn commit(&self, _frame: &ComposedFrame, _physical: [u32; 2]) {}
    fn present_with(&self, present: Arc<dyn PresentLayer>);
    fn overlay(&self, device: &wgpu::Device, format: wgpu::TextureFormat, color: SdrSurfaceColor, quarter_turns: u32) -> Box<dyn ComposedOverlay>;
    fn canvas_gpu_opened(&self, adapter: &wgpu::Adapter, device: &wgpu::Device, queue: &wgpu::Queue);
    fn canvas_gpu_failed(&self, error: &str);
}

pub trait ComposedOverlay: MaybeSend {
    fn targets(&self, format: wgpu::TextureFormat, color: SdrSurfaceColor, quarter_turns: u32) -> bool;
    fn bind(&mut self, device: &wgpu::Device, texture: &wgpu::Texture) -> Option<(wgpu::RenderPipeline, wgpu::BindGroup)>;
    fn bind_elevated(&mut self, device: &wgpu::Device, _layer: usize, texture: &wgpu::Texture) -> Option<(wgpu::RenderPipeline, wgpu::BindGroup)> {
        self.bind(device, texture)
    }
    fn retain_elevated(&mut self, _count: usize) {}
    fn to_buffer(&self, rect: [u32; 4], texture: &wgpu::Texture) -> [u32; 4];
}
