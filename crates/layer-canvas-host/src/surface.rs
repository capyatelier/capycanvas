use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub use layer_render_wgpu::OutputScale;

use crate::{display_color::ViewColor, frame_clock::FrameClock, pacing::FrameFeedback};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    pub epoch: u64,
    pub position: [i32; 2],
    pub scale: OutputScale,
    pub corner_radius: f32,
}

#[derive(Default)]
pub struct LaunchCompletion {
    gpu: AtomicBool,
    parent: AtomicBool,
}

impl LaunchCompletion {
    pub fn gpu_completed(&self) {
        self.gpu.store(true, Ordering::Release);
    }
    pub fn parent_committed(&self) {
        self.parent.store(true, Ordering::Release);
    }
    pub fn ready(&self) -> bool {
        self.gpu.load(Ordering::Acquire) && self.parent.load(Ordering::Acquire)
    }
}

pub trait CanvasParent: ctk_loop::MaybeSend + ctk_loop::MaybeSync + 'static {
    fn create_surface(
        &self,
        clock: Arc<FrameClock>,
    ) -> Result<Box<dyn CanvasSurface>, String>;
}

impl CanvasParent for Arc<dyn CanvasParent> {
    fn create_surface(
        &self,
        clock: Arc<FrameClock>,
    ) -> Result<Box<dyn CanvasSurface>, String> {
        (**self).create_surface(clock)
    }
}

#[cfg(any(test, feature = "test-support"))]
pub type CameraFeedbackSample = (u64, [f32; 6], u64, u64, Option<usize>);

pub trait CanvasSurface: ctk_loop::MaybeSend + 'static {
    fn offscreen_format(&self) -> Option<wgpu::TextureFormat> {
        None
    }
    fn on_offscreen_present(&mut self, _extent: [u32; 2]) {}
    fn on_surface_configured(&mut self) {}
    fn attached(&self) -> bool {
        true
    }
    fn present_attached(&self, present: &mut dyn FnMut()) -> bool {
        present();
        true
    }
    fn compositor_gpu(&mut self) -> Result<Option<String>, String>;
    fn target(&self) -> wgpu::SurfaceTargetUnsafe;
    fn describe_hdr(&mut self) -> Result<Option<layer_render_wgpu::SdrSurfaceColor>, String>;
    fn compositor_describes_wide_color(&mut self) -> Result<bool, String>;
    fn describe_sdr(&mut self) -> Result<ViewColor, String>;
    fn dispatch(&mut self) -> Result<(), String>;
    fn take_initial_commit(&mut self) -> bool;
    fn synchronize(&mut self, synchronized: bool) -> Result<(), String>;
    fn screen_color(&self) -> (u64, layer_color::screen::ScreenColor);
    #[cfg(any(test, feature = "test-support"))]
    fn take_presented(&mut self) -> Vec<[u64; 4]> {
        Vec::new()
    }
    #[cfg(any(test, feature = "test-support"))]
    fn take_camera_feedback(&mut self) -> Vec<CameraFeedbackSample> {
        Vec::new()
    }
    fn feedback_pending(&self) -> bool;
    fn watching_display(&self) -> bool;
    fn observe_draw_work(&self, elapsed_ns: u64);
    fn set_clock(&mut self, clock: Arc<FrameClock>);
    fn has_viewport(&self) -> bool;
    fn buffer_quarter_turns(&self) -> u32 {
        0
    }
    fn geometry(&mut self, geometry: Geometry) -> bool;
    fn initial_commit(&self);
    fn launch_frame(&self, completion: Arc<LaunchCompletion>);
    fn feedback(&mut self, id: u64, frame: FrameFeedback);
    #[cfg(any(test, feature = "test-support"))]
    fn feedback_camera(
        &mut self,
        id: u64,
        frame: FrameFeedback,
        _matrix: [f32; 6],
        _revision: u64,
        _chrome_revision: u64,
        _queued_frames_at_chrome_admission: Option<usize>,
    ) {
        self.feedback(id, frame);
    }
    fn set_viewport_crop(&mut self, physical: [u32; 2], scale: OutputScale);
}
