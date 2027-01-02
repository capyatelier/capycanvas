use std::collections::HashSet;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

pub use layer_render_wgpu::{DrawableTarget, OutputScale};
use layer_render_wgpu::SdrSurfaceColor;

use crate::{display_color::ViewColor, frame_clock::FrameClock, pacing::FrameFeedback};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    pub epoch: u64,
    pub position: [i32; 2],
    pub scale: OutputScale,
    pub corner_radius: f32,
}

static OPEN_WINDOWS: Mutex<Option<HashSet<u64>>> = Mutex::new(None);

pub(crate) struct WindowClaim(Option<u64>);

impl WindowClaim {
    pub(crate) fn of(target: &wgpu::SurfaceTargetUnsafe) -> Result<Self, String> {
        let wgpu::SurfaceTargetUnsafe::RawHandle { raw_window_handle, .. } = target else { return Ok(Self(None)) };
        let mut window = std::hash::DefaultHasher::new();
        std::hash::Hash::hash(raw_window_handle, &mut window);
        let window = std::hash::Hasher::finish(&window);
        if OPEN_WINDOWS.lock().unwrap().get_or_insert_default().insert(window) {
            Ok(Self(Some(window)))
        } else {
            Err("The canvas window already has a surface".into())
        }
    }
}

impl Drop for WindowClaim {
    fn drop(&mut self) {
        if let (Some(window), Some(open)) = (self.0, OPEN_WINDOWS.lock().unwrap().as_mut()) {
            open.remove(&window);
        }
    }
}

pub(crate) struct NativeSurface {
    surface: Option<wgpu::Surface<'static>>,
    _claim: WindowClaim,
}

impl NativeSurface {
    pub(crate) fn open(instance: &wgpu::Instance, target: wgpu::SurfaceTargetUnsafe) -> Result<Self, String> {
        let claim = WindowClaim::of(&target)?;
        let surface = unsafe { instance.create_surface_unsafe(target) }.map_err(|error| error.to_string())?;
        Ok(Self { surface: Some(surface), _claim: claim })
    }

    pub(crate) fn reopen(&mut self, instance: &wgpu::Instance, target: wgpu::SurfaceTargetUnsafe) -> Result<(), String> {
        self.surface = None;
        self._claim = WindowClaim(None);
        let claim = WindowClaim::of(&target)?;
        self.surface = Some(unsafe { instance.create_surface_unsafe(target) }.map_err(|error| error.to_string())?);
        self._claim = claim;
        Ok(())
    }
}

impl std::ops::Deref for NativeSurface {
    type Target = wgpu::Surface<'static>;
    fn deref(&self) -> &Self::Target {
        self.surface.as_ref().expect("an open canvas surface")
    }
}

#[derive(Default)]
pub struct LaunchCompletion {
    gpu: AtomicBool,
    parent: AtomicBool,
    ready_wake: std::sync::OnceLock<Arc<dyn Fn() + Send + Sync>>,
}

impl LaunchCompletion {
    pub fn gpu_completed(&self) {
        self.gpu.store(true, Ordering::Release);
        self.wake_if_ready();
    }
    pub fn parent_committed(&self) {
        self.parent.store(true, Ordering::Release);
        self.wake_if_ready();
    }
    pub fn ready(&self) -> bool {
        self.gpu.load(Ordering::Acquire) && self.parent.load(Ordering::Acquire)
    }
    pub fn wake_when_ready(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        let _ = self.ready_wake.set(wake);
        self.wake_if_ready();
    }
    fn wake_if_ready(&self) {
        if self.ready() && let Some(wake) = self.ready_wake.get() { wake(); }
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HdrOutput {
    SystemMapped(SdrSurfaceColor),
    ScreenHeadroom(SdrSurfaceColor),
}

impl HdrOutput {
    pub fn encoding(self) -> SdrSurfaceColor {
        let (Self::SystemMapped(encoding) | Self::ScreenHeadroom(encoding)) = self;
        encoding
    }
}

pub trait CanvasSurface: ctk_loop::MaybeSend + 'static {
    fn offscreen_format(&self) -> Option<wgpu::TextureFormat> {
        None
    }
    fn on_offscreen_frame(
        &mut self,
        _device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _texture: &wgpu::Texture,
        _extent: [u32; 2],
    ) {}
    fn on_offscreen_present(&mut self, _extent: [u32; 2]) {}
    fn on_surface_configured(&mut self) {}
    fn drawable_target(&self) -> Option<DrawableTarget> {
        Some(DrawableTarget::default())
    }
    fn set_wake(&mut self, _wake: Arc<dyn Fn() + Send + Sync>) {}
    fn take_surface_replaced(&mut self) -> bool {
        false
    }
    fn set_hdr_headroom_active(&mut self, _active: bool) {}
    fn check_identity_transform(
        &self,
        _surface: &wgpu::Surface<'_>,
        _adapter: &wgpu::Adapter,
    ) -> Result<(), String> {
        Ok(())
    }
    fn present_if_permitted(
        &mut self,
        _expected: DrawableTarget,
        _handoff: &mut dyn FnMut(&mut dyn CanvasSurface) -> Result<(), String>,
    ) -> Option<Result<bool, String>> {
        None
    }
    fn use_window_if_permitted(
        &mut self,
        _expected: DrawableTarget,
        _work: &mut dyn FnMut(&mut dyn CanvasSurface) -> Result<(), String>,
    ) -> Option<Result<bool, String>> {
        None
    }
    fn compositor_gpu(&mut self) -> Result<Option<String>, String>;
    fn target(&self) -> wgpu::SurfaceTargetUnsafe;
    fn describe_hdr(&mut self) -> Result<Option<HdrOutput>, String>;
    fn compositor_describes_wide_color(&mut self) -> Result<bool, String>;
    fn describe_sdr(&mut self) -> Result<ViewColor, String>;
    fn dispatch(&mut self) -> Result<(), String>;
    fn take_initial_commit(&mut self) -> bool;
    fn synchronize(&mut self) -> Result<(), String> {
        Ok(())
    }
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
    fn set_clock(&mut self, clock: Arc<FrameClock>);
    fn has_viewport(&self) -> bool;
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

#[cfg(test)]
mod tests {
    use super::WindowClaim;
    use std::num::NonZeroIsize;
    use wgpu::rwh::{RawWindowHandle, Win32WindowHandle};

    fn window(id: isize) -> wgpu::SurfaceTargetUnsafe {
        wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: None,
            raw_window_handle: RawWindowHandle::Win32(Win32WindowHandle::new(NonZeroIsize::new(id).unwrap())),
        }
    }

    #[test]
    fn inp_r6_a_native_window_holds_one_canvas_surface_until_it_closes() {
        let first = WindowClaim::of(&window(7)).unwrap();
        assert!(WindowClaim::of(&window(7)).is_err(), "a second surface on the same window is refused while the first is open");
        let other = WindowClaim::of(&window(8)).unwrap();
        drop(first);
        let reopened = WindowClaim::of(&window(7)).unwrap();
        drop((other, reopened));
    }
}
