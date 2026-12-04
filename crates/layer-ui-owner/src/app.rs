use crate::capy_app::{
    CapyActionSink, CapyContentSink, CapyCtkApp, CapyGpuFactory, CapySharedState, CapyUiEvent,
    FrameClockAdapter, HostServices,
};
use crate::owner::{OwnerInit, OwnerSender, owner_channel, spawn_owner_thread};
use crate::owner_state::{OwnerMsg, OwnerQuery};
use ctk_runtime::app::CtkAppHost;
use ctk_runtime::platform::{RuntimePlatform, ShellLaunchConfig};
use ctk_runtime::router::PenDeviceDescriptor;
use ctk_runtime::state::{Delivery, PopupFrameSample, ShellLayout, UiMsg, WindowFrameSample};
use layer_canvas_host::frame_clock::FrameClock;
use layer_canvas_host::surface::CanvasParent;
use layer_ui::{PenDeviceInfo, ScreenInfo, UiAction};
use layer_ui_app::TargetQuery;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

static GPU_LIFECYCLE: Mutex<usize> = Mutex::new(0);

struct LaunchLease(bool);

impl LaunchLease {
    fn acquire() -> Self {
        let mut active = GPU_LIFECYCLE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *active += 1;
        Self(true)
    }

    fn disarm(mut self) {
        self.0 = false;
    }
}

impl Drop for LaunchLease {
    fn drop(&mut self) {
        if self.0 {
            release_gpu_lifecycle();
        }
    }
}

fn release_gpu_lifecycle() {
    let mut active = GPU_LIFECYCLE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *active = active.saturating_sub(1);
    if *active == 0 {
        let _ = layer_host::gpu::finish_process_gpu();
    }
}

pub struct CanvasHostInit {
    pub parent: Arc<dyn CanvasParent>,
    pub surface_lease: Arc<dyn std::any::Any + Send + Sync>,
    pub screen: Option<ScreenInfo>,
    pub pen_info_fn: Arc<dyn Fn(&PenDeviceDescriptor) -> Arc<PenDeviceInfo> + Send + Sync>,
}

pub struct GpuApp {
    pub shared: Arc<CapySharedState>,
    pub owner: OwnerSender,
    host: CtkAppHost<CapyCtkApp>,
    owner_thread: Option<JoinHandle<()>>,
    closed: bool,
}

impl GpuApp {
    pub fn launch_with_platform<E: Send + 'static>(
        app_id: &str,
        initial_size: [u32; 2],
        services: Arc<dyn HostServices>,
        platform: Box<dyn RuntimePlatform<E>>,
        make_canvas_host: impl FnOnce(E) -> Result<CanvasHostInit, String>,
    ) -> Result<Self, String> {
        let lease = LaunchLease::acquire();
        static INIT: std::sync::Once = std::sync::Once::new();
        INIT.call_once(|| {
            services.init_process();
        });
        let owner_waker = platform.create_loop_waker()?;
        let canvas_platform = services.canvas_platform();
        let ui_clock = Arc::new(FrameClockAdapter(Arc::new(FrameClock::default())));
        let thread_cpu_ms = Arc::new(canvas_platform.thread_cpu_ms);
        let config = ShellLaunchConfig {
            app_id: app_id.to_owned(),
            title: "Capy Canvas".into(),
            initial_size,
            min_size: [280, 280],
        };
        let non_canvas_focus = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (owner, owner_rx) = owner_channel(owner_waker.clone());
        let chrome = Arc::default();
        let (mut host, embedded) = CtkAppHost::launch(
            config,
            CapyCtkApp::new(Arc::clone(&non_canvas_focus), owner.clone(), Arc::clone(&chrome)),
            Arc::new(CapyActionSink::new(owner.clone())),
            Arc::new(CapyGpuFactory(canvas_platform)),
            ui_clock,
            thread_cpu_ms,
            platform,
        )?;

        let canvas_init = make_canvas_host(embedded)?;
        let owner_thread = spawn_owner_thread(
            OwnerInit {
                parent: canvas_init.parent,
                surface_lease: canvas_init.surface_lease,
                services,
                shell: host.shell.clone(),
                waker: owner_waker,
                initial_logical: initial_size,
                initial_scale: host.initial_scale,
                screen: canvas_init.screen,
                non_canvas_focus,
                chrome,
            },
            owner.clone(),
            owner_rx,
            host.shared.clone(),
            host.ui_tx.clone(),
            host.comp_tx.clone(),
        )?;

        host.bind_content_sink(Arc::new(CapyContentSink::new(owner.clone(), canvas_init.pen_info_fn)));

        lease.disarm();
        let shared = host.shared.clone();
        Ok(Self {
            shared,
            owner,
            host,
            owner_thread: Some(owner_thread),
            closed: false,
        })
    }

    pub fn layout(&self) -> Arc<ShellLayout> {
        self.host.layout()
    }

    pub fn is_open(&self) -> bool {
        self.host.is_open()
    }

    pub fn maximize(&self) {
        self.host.maximize();
    }

    pub fn unmaximize(&self) {
        self.host.unmaximize();
    }

    pub fn set_logical_size(&self, size: [u32; 2]) {
        self.host.set_logical_size(size);
    }

    pub fn request_close(&self) {
        self.owner.send(OwnerMsg::RequestClose);
    }

    pub fn respond_document_close(
        &self,
        id: u32,
        decision: layer_ui::CloseDecision,
    ) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        self.owner.send(OwnerMsg::RespondDocumentClose {
            id,
            decision,
            reply: Some(tx),
        });
        rx.recv()
            .map_err(|_| "capy-owner stopped during close response".to_string())?
    }

    pub fn dispatch(&self, action: UiAction) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        self.owner.send(OwnerMsg::Dispatch(action, tx));
        rx.recv()
            .map_err(|_| "capy-owner stopped during dispatch".to_string())?
    }

    pub fn switch_workspace(&self, id: impl Into<String>) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        self.owner.send(OwnerMsg::SwitchWorkspace(id.into(), tx));
        rx.recv()
            .map_err(|_| "capy-owner stopped during switch_workspace".to_string())?
    }

    pub fn open_photo(&self, path: PathBuf) -> Result<[u32; 2], String> {
        let (tx, rx) = mpsc::channel();
        self.owner.send(OwnerMsg::OpenPath(path, tx));
        rx.recv()
            .map_err(|_| "capy-owner stopped during open_photo".to_string())?
    }

    pub fn query_owner(&self) -> Result<OwnerQuery, String> {
        let (tx, rx) = mpsc::channel();
        self.owner.send(OwnerMsg::Query(tx));
        rx.recv()
            .map_err(|_| "capy-owner stopped during query".to_string())
    }

    pub fn target_rect(&self, target: TargetQuery) -> Option<[f32; 4]> {
        let (tx, rx) = mpsc::channel();
        let _ = self.host.ui_tx.send(UiMsg::App(CapyUiEvent::QueryTarget(target, tx), Delivery::AfterRender));
        rx.recv_timeout(Duration::from_secs(5)).ok().flatten().map(|r| r.to_array())
    }

    pub fn sync_ui(&self) {
        let (tx, rx) = mpsc::channel();
        let _ = self.host.ui_tx.send(UiMsg::App(CapyUiEvent::Sync(tx), Delivery::AfterRender));
        let _ = rx.recv_timeout(Duration::from_secs(5));
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn query_inventory(&self) -> Option<layer_ui_app::WorkspaceInventory> {
        let (tx, rx) = mpsc::channel();
        let _ = self.host.ui_tx.send(UiMsg::App(CapyUiEvent::QueryInventory(tx), Delivery::AfterRender));
        rx.recv_timeout(Duration::from_secs(5)).ok()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn query_rename_text(&self) -> Option<String> {
        let (tx, rx) = mpsc::channel();
        let _ = self.host.ui_tx.send(UiMsg::App(CapyUiEvent::QueryRenameText(tx), Delivery::AfterRender));
        rx.recv_timeout(Duration::from_secs(5)).ok().flatten()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn query_hits(&self, points: Vec<[f32; 2]>) -> Vec<Option<String>> {
        let (tx, rx) = mpsc::channel();
        let _ = self.host.ui_tx.send(UiMsg::App(CapyUiEvent::QueryHits(points, tx), Delivery::AfterRender));
        rx.recv_timeout(Duration::from_secs(30)).unwrap_or_default()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn inject_ime(&self, ime: ctk::ImeEvent) {
        let _ = self.host.ui_tx.send(ctk_runtime::state::UiMsg::Ime {
            ime,
            input_ns: self.shared.now_ns(),
        });
    }

    pub fn menu_popup_mapped(&self) -> bool {
        self.host.menu_popup_mapped()
    }

    pub fn tooltip_popup_mapped(&self) -> bool {
        self.host.tooltip_popup_mapped()
    }

    pub fn popup_frames(&self) -> Vec<PopupFrameSample> {
        self.host.popup_frames()
    }

    pub fn clear_popup_frames(&self) {
        self.host.clear_popup_frames();
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn inject_owner_stall_ms(&self, ms: u64) {
        self.owner.send(OwnerMsg::InjectStallMs(ms));
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn open_project(&self, project: layer_core::Document) -> Result<[u32; 2], String> {
        let (tx, rx) = mpsc::channel();
        self.owner.send(OwnerMsg::OpenProject(Box::new(project), tx));
        rx.recv_timeout(Duration::from_secs(30))
            .map_err(|_| "Timed out opening project".to_string())?
    }

    pub fn window_frames(&self) -> Vec<WindowFrameSample> {
        self.host.window_frames()
    }

    pub fn clear_window_frames(&self) {
        self.host.clear_window_frames();
    }

    pub fn action_to_snapshot_ns(&self) -> Vec<u64> {
        self.host.action_to_snapshot_ns()
    }

    pub fn clear_action_to_snapshot_ns(&self) {
        self.host.clear_action_to_snapshot_ns();
    }

    pub fn observed_pointer(&self) -> Option<[f32; 2]> {
        self.host.observed_pointer()
    }

    pub fn clear_observed_pointer(&self) {
        self.host.clear_observed_pointer();
    }

    pub fn swapchain_reconfigures(&self) -> u64 {
        self.host.swapchain_reconfigures()
    }

    pub fn ui_presents(&self) -> u64 {
        self.host.ui_presents()
    }

    pub fn blocks_canvas(&self, pos: [f32; 2]) -> bool {
        self.host.hits_ui(pos)
    }

    pub fn applied_cursor(&self) -> ctk_scene::CursorIcon {
        self.host.cursor()
    }

    pub fn wait_configured(&self, timeout: Duration) -> Result<(), String> {
        self.host.wait_configured(timeout)
    }

    pub fn close(mut self) {
        self.shutdown_inner();
    }

    fn shutdown_inner(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        self.owner.send(OwnerMsg::Shutdown);

        if let Some(t) = self.owner_thread.take() {
            let _ = t.join();
        }
        self.host.finish_shutdown();
        release_gpu_lifecycle();
    }
}

impl Drop for GpuApp {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}
