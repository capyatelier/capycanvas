use std::sync::{Arc, OnceLock, mpsc};
use std::thread::JoinHandle;
use std::time::Instant;

use accesskit::{ActionRequest, TreeUpdate};

use crate::router::ContentEventSink;
pub use ctk_render::ChromeWorkingSpace;
use crate::state::{CompSender, PopupSlot, RuntimeCore, ShellCmd, ShellUiSender};

pub trait RuntimeClock: Send + Sync + 'static {
    fn now_ns(&self) -> u64;
    fn on_wait_timeout(&self, _deadline_ns: u64) {}
}

pub struct StdMonotonicClock;

impl RuntimeClock for StdMonotonicClock {
    fn now_ns(&self) -> u64 {
        static ORIGIN: OnceLock<Instant> = OnceLock::new();
        let origin = *ORIGIN.get_or_init(Instant::now);
        origin
            .elapsed()
            .as_nanos()
            .min(u64::MAX as u128 - 1_000_000_000) as u64
            + 1_000_000_000
    }
}

pub trait LoopWaker: Send + Sync + 'static {
    fn wake(&self);
    fn wait_until(&self, deadline_ns: Option<u64>);
}

pub trait ShellHandle: Send + Sync + 'static {
    fn send(&self, cmd: ShellCmd);
    fn stop(&self);
}

pub trait PopupAck: Send + 'static {
    fn ack(&self, serial: u32, logical: [u32; 2]);
}

pub use ctk_render::{ChromeOutput, OutputPrimaries, OutputTransfer};

pub type DescribeSurface = std::sync::Arc<dyn Fn() + Send + Sync>;

pub struct PreferredOutput {
    pub encoding: ChromeOutput,
    pub identity: u64,
    pub describe: DescribeSurface,
}

pub trait CompositorPlatform: Send + 'static {
    fn srgb_description(&self, _slot: Option<PopupSlot>) -> Option<DescribeSurface> { None }
    fn offscreen_format(&self) -> Option<wgpu::TextureFormat> {
        None
    }
    fn on_offscreen_present(
        &self,
        _device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _slot: Option<PopupSlot>,
        _texture: &wgpu::Texture,
        _extent: [u32; 2],
        _damage: &[wgpu::SurfaceDamageRect],
    ) {}
    fn create_main_surface(
        &self,
        instance: &wgpu::Instance,
    ) -> Result<wgpu::Surface<'static>, String>;
    fn create_popup_surface(
        &self,
        instance: &wgpu::Instance,
        slot: PopupSlot,
    ) -> Result<wgpu::Surface<'static>, String>;
    fn crops_swapchain(&self) -> bool {
        true
    }
    fn set_main_viewport(&self, _source: (f64, f64, f64, f64), _dest: (i32, i32)) {}
    fn finish_main_viewport(&self, _source: (f64, f64, f64, f64), _dest: (i32, i32)) {}
    fn flush_before_main_present(&self) { self.flush(); }
    fn flush_main_commit(&self) { self.flush(); }
    fn ack_main_configure(&self, serial: u32, logical: [u32; 2]);
    fn request_main_frame_callback(&self);
    fn request_main_presentation_feedback(&self, seq: u64) -> bool;
    fn set_popup_viewport(
        &self,
        slot: PopupSlot,
        source: (f64, f64, f64, f64),
        dest: (i32, i32),
    );
    fn request_popup_presentation_feedback(&self, slot: PopupSlot, seq: u64) -> bool;
    fn commit_main_only(&self);
    fn flush(&self);
}

pub trait AccessibilityPlatform: Send + 'static {
    fn is_active(&self) -> bool {
        true
    }
    fn update_tree(&mut self, update: TreeUpdate);
    fn set_root_bounds(&mut self, width: f64, height: f64);
    fn set_focused(&mut self, focused: bool);
}

pub type AccessibilityFactory = Box<
    dyn FnOnce(
            TreeUpdate,
            Box<dyn Fn(ActionRequest) + Send + Sync>,
            Box<dyn Fn() + Send + Sync>,
        ) -> Box<dyn AccessibilityPlatform>
        + Send,
>;

#[derive(Clone)]
pub struct BackdropFrame {
    pub texture: wgpu::Texture,
    pub color_space: ctk_render::SurfaceColorSpace,
    pub extent: [u32; 2],
    pub reprojection: [f32; 6],
}

pub trait BackdropSource: Send + Sync + 'static {
    fn latest(&self) -> Option<BackdropFrame>;
}

pub struct GpuContext {
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

pub trait GpuBackendFactory: Send + Sync + 'static {
    fn create_instance(&self) -> wgpu::Instance;
    fn create_headless(&self, instance: &wgpu::Instance) -> Result<GpuContext, String>;
    fn create_for_surface(
        &self,
        instance: &wgpu::Instance,
        surface: &wgpu::Surface<'static>,
    ) -> Result<GpuContext, String>;
    fn on_shutdown(&self) {}
}

#[derive(Clone, Debug)]
pub struct ShellLaunchConfig {
    pub app_id: String,
    pub title: String,
    pub initial_size: [u32; 2],
    pub min_size: [u32; 2],
}

pub struct ShellReady<E> {
    pub embedded: E,
    pub compositor: Box<dyn CompositorPlatform>,
    pub shell: Arc<dyn ShellHandle>,
    pub initial_scale: f64,
}

pub type SpawnedShell<E> = (
    ShellReady<E>,
    mpsc::Sender<Arc<dyn ContentEventSink>>,
    JoinHandle<()>,
);

pub trait RuntimePlatform<E: Send + 'static>: Send + 'static {
    fn clock(&self) -> Arc<dyn RuntimeClock> {
        Arc::new(StdMonotonicClock)
    }
    fn thread_cpu_ms(&self) -> f64 {
        0.0
    }
    fn create_loop_waker(&self) -> Result<Arc<dyn LoopWaker>, String>;
    fn accessibility_factory(&self) -> AccessibilityFactory;
    fn spawn_shell(
        self: Box<Self>,
        config: ShellLaunchConfig,
        shared: Arc<RuntimeCore>,
        comp_tx: CompSender,
        ui_tx: ShellUiSender,
    ) -> Result<SpawnedShell<E>, String>;
}
