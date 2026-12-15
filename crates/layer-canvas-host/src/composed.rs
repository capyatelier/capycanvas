use ctk_loop::{MaybeSend, MaybeSync};
use layer_render_wgpu::SdrSurfaceColor;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub struct ComposedChromeState {
    pub revision: u64,
    pub surround: [f32; 4],
    pub backdrops: Vec<layer_render_wgpu::BackdropRegion>,
    pub style: layer_render_wgpu::BackdropBlurStyle,
    pub full_cache: bool,
}

#[derive(Clone)]
pub struct ComposedFrame {
    pub texture: wgpu::Texture,
    pub geometry: u64,
    pub physical: [u32; 2],
    pub scale: f64,
    pub corner_radius: f32,
    pub revision: u64,
    pub coverage: Vec<[u32; 4]>,
    pub glass_fallbacks: Vec<(layer_render_wgpu::BackdropRegion, [f32; 4])>,
    pub chrome: Option<Arc<ComposedChromeState>>,
    pub sampled_document: [u8; 16],
    pub feedback: u64,
    pub lease: Option<Arc<dyn FrameLease>>,
}

pub trait FrameLease: MaybeSend + MaybeSync {}

impl<T: MaybeSend + MaybeSync> FrameLease for T {}

impl ComposedFrame {
    pub fn shows_over(&self, canvas_geometry: u64, canvas_extent: [u32; 2], canvas_document: [u8; 16]) -> bool {
        self.geometry >= canvas_geometry && self.physical == canvas_extent
            && (self.sampled_document == [0; 16] || canvas_document == [0; 16] || self.sampled_document == canvas_document)
    }
}

pub trait PresentLayer: Fn() + MaybeSend + MaybeSync {}

impl<F: Fn() + MaybeSend + MaybeSync> PresentLayer for F {}

pub trait ComposedLayer: MaybeSend + MaybeSync {
    fn composes(&self) -> bool;
    fn owns_chrome(&self) -> bool { false }
    fn canvas_idle(&self) -> bool { false }
    fn canvas_hidden(&self) -> bool { false }
    fn wake_ui(&self) {}
    fn latest(&self) -> Option<ComposedFrame>;
    fn damage_since(&self, shown: u64, frame: &ComposedFrame) -> Vec<[u32; 4]>;
    fn commit(&self, _frame: &ComposedFrame, _physical: [u32; 2]) {}
    fn present_with(&self, present: Arc<dyn PresentLayer>);
    fn overlay(&self, device: &wgpu::Device, format: wgpu::TextureFormat, color: SdrSurfaceColor, quarter_turns: u32) -> Box<dyn ComposedOverlay>;
    fn canvas_gpu_opened(&self, adapter: &wgpu::Adapter, device: &wgpu::Device, queue: &wgpu::Queue);
    fn canvas_gpu_failed(&self, error: &str);
}

pub trait ComposedOverlay: MaybeSend {
    fn targets(&self, format: wgpu::TextureFormat, color: SdrSurfaceColor, quarter_turns: u32) -> bool;
    fn bind(&mut self, device: &wgpu::Device, texture: &wgpu::Texture) -> Option<(wgpu::RenderPipeline, wgpu::BindGroup)>;
    fn to_buffer(&self, rect: [u32; 4], texture: &wgpu::Texture) -> [u32; 4];
}
