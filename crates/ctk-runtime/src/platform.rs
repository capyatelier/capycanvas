use std::sync::{Arc, mpsc};

use accesskit::{ActionRequest, TreeUpdate};

use crate::router::ContentEventSink;
use crate::services::PlatformServices;
pub use ctk::style::text_measure::SharedFonts;
pub use ctk_render::ChromeWorkingSpace;
pub use ctk_loop::{
    AsyncJob, ExitNotice, Handled, Job, JobLane, JobRunner, LocalFuture, LoopBody, LoopHost, LoopSlot, LoopStage, LoopStart, LoopWaker,
    MaybeSend, MaybeSync, Outcome, RuntimeClock, ShellJoin, StartGate, StdMonotonicClock, Teardown, ThreadLoopHost, TurnYielder, WakerFactory,
    WorkerBlob, WorkerBuffer, WorkerByteSource, WorkerFileCall, WorkerFileDone, WorkerFileJob, WorkerFileOpener, WorkerFileOutput,
    WorkerInputFile, WorkerJob, WorkerLane, WorkerReadAt, WorkerRunner, notify_when_drained, report_error, run_detached, serial_lane, stopped_lane,
};
#[cfg(not(target_arch = "wasm32"))]
pub use ctk_loop::{CondvarWaker, SteppedLoopHost};
use crate::state::{CompSender, PopupSlot, RuntimeCore, ShellCmd, ShellUiSender};

pub const MODEL_STAGE: LoopStage = LoopStage(100);
pub const CONTENT_STAGE: LoopStage = LoopStage(150);
pub const UI_STAGE: LoopStage = LoopStage(200);
pub const SHELL_STAGE: LoopStage = LoopStage(250);
pub const COMPOSITOR_STAGE: LoopStage = LoopStage(300);

pub trait ShellHandle: Send + Sync + 'static {
    fn send(&self, cmd: ShellCmd);
    fn stop(&self);
    fn note_key_handled(&self) {}
}

pub trait PopupAck: Send + 'static {
    fn ack(&self, serial: u32, logical: [u32; 2]);
    fn presented(&self) {}
}

pub use ctk_render::{
    ChromeConfigure, ChromeOutput, CommitConfigure, CompiledPipeline, DevicePipelineCompiler, OutputPrimaries, OutputTransfer, PendingPipeline, PipelineCompiler,
    RequestFeedback,
};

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
    fn composes_chrome(&self) -> bool {
        false
    }
    fn composed_configure_committer(&self) -> Option<Arc<dyn ctk_render::CommitConfigure>> {
        None
    }
    fn composed_presentation_feedback(&self) -> Option<Arc<dyn ctk_render::RequestFeedback>> {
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
    fn prefers_first_surface_format(&self) -> bool {
        false
    }
    fn set_main_viewport(&self, _source: (f64, f64, f64, f64), _dest: (i32, i32)) {}
    fn finish_main_viewport(&self, _source: (f64, f64, f64, f64), _dest: (i32, i32)) {}
    fn flush_before_main_present(&self) {}
    fn flush_main_commit(&self) {}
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
    fn popup_closed(&self, _slot: PopupSlot, _generation: u64) {}
    fn commit_main_only(&self);
    fn flush(&self);
    fn present_attached(&self, present: &mut dyn FnMut()) -> bool {
        present();
        true
    }
}

pub trait AccessibilityPlatform: MaybeSend + 'static {
    fn is_active(&self) -> bool {
        true
    }
    fn update_tree(&mut self, update: TreeUpdate);
    fn set_root_bounds(&mut self, width: f64, height: f64);
    fn set_focused(&mut self, focused: bool);
}

#[cfg(not(target_arch = "wasm32"))]
pub type AccessibilityAction = Box<dyn Fn(ActionRequest) + Send + Sync>;
#[cfg(target_arch = "wasm32")]
pub type AccessibilityAction = Box<dyn Fn(ActionRequest)>;
#[cfg(not(target_arch = "wasm32"))]
pub type AccessibilityActivated = Box<dyn Fn() + Send + Sync>;
#[cfg(target_arch = "wasm32")]
pub type AccessibilityActivated = Box<dyn Fn()>;

pub type AccessibilityFactory =
    Box<dyn FnOnce(TreeUpdate, AccessibilityAction, AccessibilityActivated) -> Box<dyn AccessibilityPlatform> + Send>;

#[derive(Clone)]
pub struct BackdropFrame {
    pub texture: wgpu::Texture,
    pub color_space: ctk_render::SurfaceColorSpace,
    pub extent: [u32; 2],
    pub logical_extent: [u32; 2], pub cache_extent: [u32; 2],
    pub document: [u8; 16], pub geometry_epoch: u64,
    pub blur_levels: u32, pub blur_offset: f32,
    pub valid: Vec<ctk_scene::PixelRect>, pub revision: u64,
    pub reprojection: [f32; 6],
    pub damage: Vec<ctk_scene::PixelRect>,
}

impl BackdropFrame {
    pub fn covers(&self, rect: ctk_scene::PixelRect) -> bool {
        ctk_render::backdrop_covers(self.reprojection, &self.valid, self.cache_extent, rect)
    }
    pub fn compatible(&self, doc: [u8; 16], extent: [u32; 2], epoch: u64, levels: u32, offset: f32) -> bool {
        (doc == [0; 16] || self.document == doc) && self.logical_extent == extent
            && (epoch == 0 || self.geometry_epoch == epoch)
            && self.blur_levels == levels.clamp(3, 6) && (self.blur_offset - offset).abs() < 1e-4
    }
}

pub trait BackdropSource: MaybeSend + MaybeSync + 'static {
    fn latest(&self) -> Option<BackdropFrame>;
    fn revision(&self) -> u64 { 0 }
}

#[derive(Clone)]
pub struct HostTexture {
    pub id: u64,
    pub texture: wgpu::Texture,
    pub revision: u64,
}

pub trait HostTextureSource: MaybeSend + MaybeSync + 'static {
    fn latest(&self) -> Vec<HostTexture>;
}

pub struct GpuContext {
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

pub trait GpuBackendFactory: ctk_loop::MaybeSend + ctk_loop::MaybeSync + 'static {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormFactor { Desktop, Tablet, Phone }

impl FormFactor {
    pub fn from_smallest_display_width(width: f32) -> Self {
        if width >= 600.0 { Self::Tablet } else { Self::Phone }
    }
}

pub struct ShellReady<E> {
    pub embedded: E,
    pub compositor: Box<dyn CompositorPlatform>,
    pub shell: Arc<dyn ShellHandle>,
    pub services: Arc<dyn PlatformServices>,
    pub initial_scale: f64,
    pub form_factor: FormFactor,
}

pub struct ShellExit(mpsc::Receiver<()>);

pub struct ShellExitNotice {
    _sender: mpsc::SyncSender<()>,
}

impl ShellExit {
    pub fn pair() -> (ShellExitNotice, Self) {
        let (notice, exit) = mpsc::sync_channel(0);
        (ShellExitNotice { _sender: notice }, Self(exit))
    }
}

impl ShellJoin for ShellExit {
    fn join(self: Box<Self>) {
        let _ = self.0.recv();
    }
}

pub type SpawnedShell<E> = (
    ShellReady<E>,
    mpsc::Sender<Arc<dyn ContentEventSink>>,
    Box<dyn ShellJoin>,
);

pub trait RuntimePlatform<E: Send + 'static>: Send + 'static {
    fn thread_cpu_ms(&self) -> f64 {
        0.0
    }
    fn shared_fonts(&self) -> SharedFonts {
        SharedFonts::System
    }
    fn loop_host(&self) -> Arc<dyn LoopHost>;
    fn accessibility_factory(&self) -> AccessibilityFactory;
    fn pipeline_compiler(&self) -> Arc<dyn PipelineCompiler> {
        Arc::new(DevicePipelineCompiler)
    }
    fn spawn_shell(
        self: Box<Self>,
        config: ShellLaunchConfig,
        shared: Arc<RuntimeCore>,
        comp_tx: CompSender,
        ui_tx: ShellUiSender,
    ) -> Result<SpawnedShell<E>, String>;
}

#[cfg(test)]
mod tests {
    use super::{ShellExit, ShellJoin};
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn a_shell_on_the_os_main_thread_releases_join_only_when_it_detaches() {
        let (notice, exit) = ShellExit::pair();
        let join: Box<dyn ShellJoin> = Box::new(exit);
        let (joined_tx, joined_rx) = mpsc::channel();
        let waiter = std::thread::spawn(move || {
            join.join();
            joined_tx.send(()).unwrap();
        });
        assert!(joined_rx.recv_timeout(Duration::from_millis(50)).is_err());
        drop(notice);
        joined_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        waiter.join().unwrap();
    }
}
