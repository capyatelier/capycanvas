use crate::capy_app::{
    CapyActionSink, CapyContentSink, CapyCtkApp, CapyGpuFactory, CapySharedState, CapyUiEvent,
    FrameClockAdapter, HostServices, PenInfoResolver,
};
use crate::owner::{OwnerInit, OwnerSender, owner_channel, start_owner_loop};
use crate::owner_state::{OwnerMsg, OwnerQuery, StatusInterest};
use ctk_runtime::app::CtkAppHost;
use ctk_runtime::platform::{RuntimePlatform, ShellJoin, ShellLaunchConfig};
use ctk_runtime::state::{Delivery, PopupFrameSample, ShellLayout, UiMsg, WindowFrameSample};
use layer_canvas_host::frame_clock::FrameClock;
use layer_canvas_host::surface::CanvasParent;
use layer_ui::{ScreenInfo, UiAction};
use layer_ui_app::TargetQuery;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct LaunchArgs {
    pub files: Vec<PathBuf>,
    pub window_size: Option<[u32; 2]>,
}

pub fn launch_args<S: AsRef<str>>(args: impl IntoIterator<Item = S>) -> Option<LaunchArgs> {
    let mut launch = LaunchArgs::default();
    let mut args = args.into_iter();
    let mut positional = false;
    while let Some(arg) = args.next() {
        let value = arg.as_ref();
        if positional {
            if !value.is_empty() { launch.files.push(PathBuf::from(value)); }
        } else if value == "--" {
            positional = true;
        } else if value == "--window-size" {
            launch.window_size = Some(window_size(args.next()?.as_ref())?);
        } else if let Some(size) = value.strip_prefix("--window-size=") {
            launch.window_size = Some(window_size(size)?);
        } else if !value.is_empty() && !value.starts_with("--") {
            launch.files.push(PathBuf::from(value));
        }
    }
    Some(launch)
}

fn window_size(text: &str) -> Option<[u32; 2]> {
    let (width, height) = text.split_once('x')?;
    let size = [width.parse().ok()?, height.parse().ok()?];
    size.iter().all(|&side| side >= 280).then_some(size)
}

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
    pub pen_info_fn: PenInfoResolver,
}

pub struct GpuApp {
    pub shared: Arc<CapySharedState>,
    pub owner: OwnerSender,
    host: CtkAppHost<CapyCtkApp>,
    owner_thread: Option<Box<dyn ShellJoin>>,
    status_thread: Option<JoinHandle<()>>,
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
            layer_ui_kit::CapyTheme::install_ui_font();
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
        let (status_tx, status_rx) = mpsc::channel();
        let (mut host, embedded) = CtkAppHost::launch(
            config,
            CapyCtkApp::new(Arc::clone(&non_canvas_focus), owner.clone(), Arc::clone(&chrome))
                .with_status_subscription(status_tx.clone()),
            Arc::new(CapyActionSink::new(owner.clone())),
            Arc::new(CapyGpuFactory(canvas_platform)),
            ui_clock,
            thread_cpu_ms,
            platform,
        )?;

        chrome.bind_gate(Arc::clone(&host.shared.canvas_geometry));
        let canvas_init = make_canvas_host(embedded)?;
        let status_services = services.clone();
        let status_owner = owner.clone();
        let owner_thread = start_owner_loop(
            host.loop_host.as_ref(),
            OwnerInit {
                loop_host: host.loop_host.clone(),
                parent: canvas_init.parent,
                surface_lease: canvas_init.surface_lease,
                services,
                platform: host.services.clone(),
                shell: host.shell.clone(),
                waker: owner_waker,
                initial_logical: initial_size,
                initial_scale: host.initial_scale,
                form_factor: host.form_factor,
                screen: canvas_init.screen,
                non_canvas_focus,
                chrome,
                status_activity: status_tx,
            },
            owner.clone(),
            owner_rx,
            host.shared.clone(),
            host.ui_tx.clone(),
            host.comp_tx.clone(),
        )?;

        host.bind_content_sink(Arc::new(CapyContentSink::new(owner.clone(), canvas_init.pen_info_fn)));

        let status_thread = std::thread::Builder::new().name("capy-status".into()).spawn(move || {
            if let Some(order) = status_services.window_control_order() {
                status_owner.send(OwnerMsg::WindowControlOrder(order));
            }
            run_system_status(status_rx, || status_services.system_status(), |status| {
                status_owner.send(OwnerMsg::SystemStatus(status));
                true
            });
        }).ok();
        lease.disarm();
        let shared = host.shared.clone();
        Ok(Self {
            shared,
            owner,
            host,
            owner_thread: Some(owner_thread),
            status_thread,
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

    pub fn open_files(&self, paths: Vec<PathBuf>) {
        if !paths.is_empty() {
            self.owner.send(OwnerMsg::OpenFiles(paths.into_iter().map(ctk_runtime::services::FileHandle::local).collect()));
        }
    }

    pub fn query_owner(&self) -> Result<OwnerQuery, String> {
        let (tx, rx) = mpsc::channel();
        self.owner.send(OwnerMsg::Query(tx));
        rx.recv()
            .map_err(|_| "capy-owner stopped during query".to_string())
    }

    fn query_after_render<T>(&self, timeout: Duration, request: impl FnOnce(mpsc::Sender<T>) -> CapyUiEvent) -> Option<T> {
        let (tx, rx) = mpsc::channel();
        self.host.ui_tx.send(UiMsg::App(request(tx), Delivery::AfterRender)).ok()?;
        rx.recv_timeout(timeout).ok()
    }

    pub fn target_rect(&self, target: TargetQuery) -> Option<[f32; 4]> {
        self.query_after_render(Duration::from_secs(5), |reply| CapyUiEvent::QueryTarget(target, reply))?.map(|r| r.to_array())
    }

    pub fn sync_ui(&self) {
        self.query_after_render(Duration::from_secs(5), CapyUiEvent::Sync);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn query_inventory(&self) -> Option<layer_ui_app::WorkspaceInventory> {
        self.query_after_render(Duration::from_secs(5), CapyUiEvent::QueryInventory)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn query_rename_text(&self) -> Option<String> {
        self.query_after_render(Duration::from_secs(5), CapyUiEvent::QueryRenameText)?
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn query_hits(&self, points: Vec<[f32; 2]>) -> Vec<Option<String>> {
        self.query_after_render(Duration::from_secs(30), |reply| CapyUiEvent::QueryHits(points, reply)).unwrap_or_default()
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
    pub fn readback_canvas(&self) -> Result<layer_render::ReadbackImage, String> {
        let (tx, rx) = mpsc::channel();
        self.owner.send(OwnerMsg::CaptureCanvas(tx));
        rx.recv_timeout(Duration::from_secs(10)).map_err(|e| e.to_string())??.wait()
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

    pub fn ui_settled(&self) -> bool {
        self.host.ui_settled()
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
            t.join();
        }
        self.host.finish_shutdown();
        if let Some(t) = self.status_thread.take() { let _ = t.join(); }
        release_gpu_lifecycle();
    }
}

fn run_system_status(
    rx: mpsc::Receiver<StatusInterest>,
    mut sample: impl FnMut() -> Option<(layer_ui_kit::components::header::SystemStatus, Duration)>,
    mut publish: impl FnMut(layer_ui_kit::components::header::SystemStatus) -> bool,
) {
    let mut visible = false;
    let mut live_ink = false;
    let mut last = None;
    let mut deadline: Option<std::time::Instant> = None;
    loop {
        let request = if !visible || live_ink {
            match rx.recv() { Ok(request) => Some(request), Err(_) => break }
        } else if let Some(due) = deadline {
            match rx.recv_timeout(due.saturating_duration_since(std::time::Instant::now())) {
                Ok(request) => Some(request),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else { None };
        match request {
            Some(StatusInterest::Visible(value)) => {
                if visible != value { visible = value; last = None; deadline = None; }
                continue;
            }
            Some(StatusInterest::LiveInk(value)) => {
                if live_ink != value { live_ink = value; deadline = None; }
                continue;
            }
            None => {}
        }
        let Some((status, delay)) = sample() else { break };
        deadline = Some(std::time::Instant::now() + delay.max(Duration::from_millis(1)));
        if last.as_ref() != Some(&status) {
            last = Some(status.clone());
            if !publish(status) { break; }
        }
    }
}

impl Drop for GpuApp {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}


#[cfg(test)]
mod status_tests {
    use super::*;

    #[test]
    fn status_worker_samples_only_visible_subscription_and_restarts_on_reopen() {
        let (tx, rx) = mpsc::channel();
        tx.send(StatusInterest::Visible(false)).unwrap();
        tx.send(StatusInterest::Visible(true)).unwrap();
        tx.send(StatusInterest::LiveInk(true)).unwrap();
        tx.send(StatusInterest::Visible(false)).unwrap();
        tx.send(StatusInterest::Visible(true)).unwrap();
        tx.send(StatusInterest::LiveInk(false)).unwrap();
        drop(tx);
        let mut samples = 0;
        let mut published = Vec::new();
        run_system_status(rx, || {
            samples += 1;
            Some((layer_ui_kit::components::header::SystemStatus { clock_text: Some("12:34".into()), battery: None }, Duration::from_secs(60)))
        }, |status| {
            published.push(status);
            true
        });
        assert_eq!(samples, 2);
        assert_eq!(published.len(), 2);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn launch_args_collect_paths_and_the_window_size() {
        let parse = |args: &[&str]| super::launch_args(args.iter().copied());
        let files = |names: &[&str]| names.iter().map(std::path::PathBuf::from).collect::<Vec<_>>();
        assert_eq!(parse(&["--verbose", "heavy.capy", "", "--", "--literal.capy"]),
            Some(super::LaunchArgs { files: files(&["heavy.capy", "--literal.capy"]), window_size: None }));
        assert_eq!(parse(&["--window-size", "412x891", "a.capy"]),
            Some(super::LaunchArgs { files: files(&["a.capy"]), window_size: Some([412, 891]) }));
        assert_eq!(parse(&["--window-size=1440x900"]), Some(super::LaunchArgs { files: Vec::new(), window_size: Some([1440, 900]) }));
        assert_eq!(parse(&["--", "--window-size=412x891"]),
            Some(super::LaunchArgs { files: files(&["--window-size=412x891"]), window_size: None }));
        assert_eq!(parse(&["--window-sizes", "a.capy"]), Some(super::LaunchArgs { files: files(&["a.capy"]), window_size: None }));
        for invalid in [&["--window-size", "279x900"][..], &["--window-size=wide"], &["--window-size"], &["--window-size", "412x"]] {
            assert_eq!(parse(invalid), None, "{invalid:?}");
        }
    }
}
