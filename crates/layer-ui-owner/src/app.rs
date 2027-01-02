use crate::capy_app::{
    CapyActionSink, CapyContentSink, CapyCtkApp, CapyGpuFactory, CapySharedState, CapyUiEvent,
    CapyUiSender, FrameClockAdapter, HostServices, PenInfoResolver,
};
use crate::owner::{OwnerInit, OwnerSender, owner_channel, start_owner_loop};
use crate::owner_state::{OwnerMsg, OwnerQuery};
use ctk_runtime::app::CtkAppHost;
use ctk_runtime::services::FileHandle;
use ctk_runtime::platform::{MODEL_STAGE, RuntimePlatform, ShellJoin, ShellLaunchConfig, Teardown};
use ctk_runtime::state::{Delivery, PopupFrameSample, ShellLayout, UiMsg, WindowFrameSample};
use layer_canvas_host::frame_clock::FrameClock;
use layer_canvas_host::surface::CanvasParent;
use layer_ui::{ScreenInfo, UiAction};
use layer_ui_app::TargetQuery;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct LaunchArgs {
    pub files: Vec<PathBuf>,
    pub window_size: Option<[u32; 2]>,
    #[cfg(any(test, feature = "bench"))]
    pub bench: Option<BenchArgs>,
}

#[cfg(any(test, feature = "bench"))]
#[derive(Debug, Default, PartialEq, Eq)]
pub struct BenchArgs {
    pub plan: PathBuf,
    pub out: PathBuf,
}

pub fn launch_args<S: AsRef<str>>(args: impl IntoIterator<Item = S>) -> Option<LaunchArgs> {
    let mut launch = LaunchArgs::default();
    let mut args = args.into_iter();
    let mut positional = false;
    #[cfg(any(test, feature = "bench"))]
    let (mut plan, mut out) = (None, None);
    while let Some(arg) = args.next() {
        let value = arg.as_ref();
        #[cfg(any(test, feature = "bench"))]
        if !positional {
            let flag = [("--bench-plan", &mut plan), ("--bench-out", &mut out)].into_iter().find_map(|(name, slot)| {
                let inline = value.strip_prefix(name).and_then(|rest| rest.strip_prefix('='));
                (value == name || inline.is_some()).then_some((inline, slot))
            });
            if let Some((inline, slot)) = flag {
                let path = match inline {
                    Some(path) => path.to_owned(),
                    None => args.next()?.as_ref().to_owned(),
                };
                *slot = Some(PathBuf::from(path)).filter(|path| !path.as_os_str().is_empty());
                slot.as_ref()?;
                continue;
            }
        }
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
    #[cfg(any(test, feature = "bench"))]
    {
        launch.bench = match (plan, out) {
            (Some(plan), Some(out)) if launch.files.is_empty() => Some(BenchArgs { plan, out }),
            (None, None) => None,
            _ => return None,
        };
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

#[derive(Clone)]
pub struct MenuActionSender {
    ui: CapyUiSender,
    owner: OwnerSender,
}

impl MenuActionSender {
    pub fn dispatch(&self, action: UiAction) {
        let _ = self.ui.send(UiMsg::App(CapyUiEvent::MenuAction(action), Delivery::Inline));
    }

    pub fn request_close(&self) {
        self.owner.send(OwnerMsg::RequestClose);
    }
}

pub struct GpuApp {
    pub shared: Arc<CapySharedState>,
    pub owner: OwnerSender,
    host: CtkAppHost<CapyCtkApp>,
    owner_thread: Option<Box<dyn ShellJoin>>,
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
        let owner_slot = platform.loop_host().register(MODEL_STAGE, "ctk-owner")?;
        let canvas_platform = services.canvas_platform();
        let ui_clock = Arc::new(FrameClockAdapter(Arc::new(FrameClock::default())));
        let thread_cpu_ms = canvas_platform.thread_cpu_ms;
        let thread_cpu_ms = Arc::new(move || thread_cpu_ms.map_or(0., |thread_cpu_ms| thread_cpu_ms()));
        let config = ShellLaunchConfig {
            app_id: app_id.to_owned(),
            title: "Capy Canvas".into(),
            initial_size,
            min_size: [280, 280],
        };
        let non_canvas_focus = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (owner, owner_rx) = owner_channel(owner_slot.waker.clone());
        let chrome = Arc::default();
        #[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "CapyActionSink uses Arc across native threads while Wasm channels are single-threaded"))]
        let action_sink = Arc::new(CapyActionSink::new(owner.clone()));
        let (mut host, embedded) = CtkAppHost::launch(
            config,
            CapyCtkApp::new(Arc::clone(&non_canvas_focus), owner.clone(), Arc::clone(&chrome)),
            action_sink,
            Arc::new(CapyGpuFactory(canvas_platform)),
            ui_clock,
            thread_cpu_ms,
            platform,
        )?;

        let canvas_init = make_canvas_host(embedded)?;
        let owner_thread = start_owner_loop(
            owner_slot,
            OwnerInit {
                loop_host: host.loop_host.clone(),
                parent: canvas_init.parent,
                surface_lease: canvas_init.surface_lease,
                services,
                platform: host.services.clone(),
                shell: host.shell.clone(),
                initial_logical: initial_size,
                initial_scale: host.initial_scale,
                form_factor: host.form_factor,
                screen: canvas_init.screen,
                memory_budget: layer_core::MemoryBudget::process(),
                non_canvas_focus,
                chrome,
                capture_language_key: crate::owner_state::capture_language_key_from_env(),
            },
            owner.clone(),
            owner_rx,
            host.shared.clone(),
            host.ui_tx.clone(),
            host.comp_tx.clone(),
        )?;

        #[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "CapyContentSink uses Arc across native threads while Wasm channels are single-threaded"))]
        let content_sink = Arc::new(CapyContentSink::new(owner.clone(), canvas_init.pen_info_fn));
        host.bind_content_sink(content_sink);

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

    pub fn menu_actions(&self) -> MenuActionSender {
        MenuActionSender { ui: self.host.ui_tx.clone(), owner: self.owner.clone() }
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

    pub fn open_files<F: Into<FileHandle>>(&self, files: Vec<F>) {
        send_open_files(&self.owner, files);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn run_until_closed(self, opens: Option<&ForwardedOpens>) {
        if let Some(opens) = opens {
            opens.bind(&self.owner);
        }
        self.host.wait_closed();
        self.close();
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

    pub fn awaits_font(&self) -> bool {
        ctk::style::text_measure::shared_resident_fonts().locale_awaits_font()
    }

    pub fn ui_presents(&self) -> u64 {
        self.host.ui_presents()
    }

    pub fn ui_settled(&self) -> bool {
        self.host.ui_settled()
    }

    pub fn sync_compositor(&self) -> bool {
        self.host.sync_compositor(Duration::from_secs(5))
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

    pub fn startup_failure(&self) -> Option<String> {
        self.host.startup_failure()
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
        let (finished, waiting) = self.host.loop_host.exit_signal();
        Teardown::default().after(self.owner_thread.take()).chain(self.host.teardown()).then(release_gpu_lifecycle).start(finished);
        waiting.join();
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct ForwardedState {
    forward: Option<Box<dyn Fn(Vec<FileHandle>) + Send>>,
    waiting: Vec<FileHandle>,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Default)]
pub struct ForwardedOpens(Arc<Mutex<ForwardedState>>);

#[cfg(not(target_arch = "wasm32"))]
impl ForwardedOpens {
    pub fn open<F: Into<FileHandle>>(&self, files: Vec<F>) {
        let mut state = self.0.lock().unwrap();
        let files = files.into_iter().map(Into::into);
        match &state.forward {
            Some(forward) => forward(files.collect()),
            None => state.waiting.extend(files),
        }
    }

    fn bind(&self, owner: &OwnerSender) {
        let owner = owner.clone();
        let forward = move |files: Vec<FileHandle>| send_open_files(&owner, files);
        let mut state = self.0.lock().unwrap();
        forward(std::mem::take(&mut state.waiting));
        state.forward = Some(Box::new(forward));
    }
}

fn send_open_files<F: Into<FileHandle>>(owner: &OwnerSender, files: Vec<F>) {
    if !files.is_empty() {
        owner.send(OwnerMsg::OpenFiles(files.into_iter().map(Into::into).collect()));
    }
}

impl Drop for GpuApp {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn l10_opens_forwarded_before_the_app_runs_reach_the_owner_in_order_then_go_straight_through() {
        struct NoWake;
        impl ctk_runtime::platform::LoopWaker for NoWake { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }
        let (owner, received) = crate::owner::owner_channel(std::sync::Arc::new(NoWake));
        let opens = super::ForwardedOpens::default();
        opens.open(vec![std::path::PathBuf::from("a.capy")]);
        opens.open(Vec::<super::FileHandle>::new());
        opens.open(vec![std::path::PathBuf::from("b.png")]);
        assert!(received.try_recv().is_err(), "nothing reaches an owner that is not bound yet");
        opens.bind(&owner);
        opens.open(vec![std::path::PathBuf::from("c.capy")]);
        let opened: Vec<_> = received.try_iter().map(|message| match message {
            crate::owner_state::OwnerMsg::OpenFiles(files) => files,
            _ => panic!("only opens are forwarded"),
        }).collect();
        let local = ctk_runtime::services::FileHandle::local;
        assert_eq!(opened, [vec![local("a.capy"), local("b.png")], vec![local("c.capy")]]);
    }

    #[test]
    fn launch_args_collect_paths_and_the_window_size() {
        let parse = |args: &[&str]| super::launch_args(args.iter().copied());
        let files = |names: &[&str]| names.iter().map(std::path::PathBuf::from).collect::<Vec<_>>();
        assert_eq!(parse(&["--verbose", "heavy.capy", "", "--", "--literal.capy"]),
            Some(super::LaunchArgs { files: files(&["heavy.capy", "--literal.capy"]), window_size: None, ..Default::default() }));
        assert_eq!(parse(&["--window-size", "412x891", "a.capy"]),
            Some(super::LaunchArgs { files: files(&["a.capy"]), window_size: Some([412, 891]), ..Default::default() }));
        assert_eq!(parse(&["--window-size=1440x900"]), Some(super::LaunchArgs { files: Vec::new(), window_size: Some([1440, 900]), ..Default::default() }));
        assert_eq!(parse(&["--", "--window-size=412x891"]),
            Some(super::LaunchArgs { files: files(&["--window-size=412x891"]), window_size: None, ..Default::default() }));
        assert_eq!(parse(&["--window-sizes", "a.capy"]), Some(super::LaunchArgs { files: files(&["a.capy"]), window_size: None, ..Default::default() }));
        for invalid in [&["--window-size", "279x900"][..], &["--window-size=wide"], &["--window-size"], &["--window-size", "412x"]] {
            assert_eq!(parse(invalid), None, "{invalid:?}");
        }
    }

    #[test]
    fn bench_launches_take_their_plan_and_results_folder_and_no_files() {
        let parse = |args: &[&str]| super::launch_args(args.iter().copied());
        let bench = |plan: &str, out: &str| Some(super::BenchArgs { plan: plan.into(), out: out.into() });
        let launch = parse(&["--bench-plan", "plan.json", "--bench-out=runs/a"]).unwrap();
        assert_eq!((launch.bench, launch.files), (bench("plan.json", "runs/a"), Vec::new()));
        assert_eq!(parse(&["--bench-plan", "plan.json", "--bench-out=runs/a", "a.capy"]), None, "a bench launch refuses files before it can forward them");
        assert_eq!(parse(&["--bench-out", "o", "--bench-plan=p.json"]).unwrap().bench, bench("p.json", "o"));
        assert_eq!(parse(&["--", "--bench-plan", "p.json"]).unwrap().bench, None);
        for invalid in [&["--bench-plan", "p.json"][..], &["--bench-out", "o"], &["--bench-plan"], &["--bench-plan=", "--bench-out", "o"]] {
            assert_eq!(parse(invalid), None, "{invalid:?}");
        }
    }
}
