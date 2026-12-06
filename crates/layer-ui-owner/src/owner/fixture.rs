use super::*;
use ctk_runtime::services::{PlatformServices, SystemSettings};
use layer_ui::UiLanguage;
use ctk_headless::SyntheticClock;
use layer_canvas_host::platform::CanvasPlatform;
use layer_canvas_host::render_thread::DetachedWorker;
use layer_canvas_host::surface::CanvasSurface;

struct ManualWaker;

impl LoopWaker for ManualWaker {
    fn wake(&self) {}
    fn wait_until(&self, _: Option<u64>) {}
}

struct DetachedShell;

impl ShellHandle for DetachedShell {
    fn send(&self, _: ShellCmd) {}
    fn stop(&self) {}
}

struct DetachedParent;

impl CanvasParent for DetachedParent {
    fn create_surface(&self, _: Arc<FrameClock>) -> Result<Box<dyn CanvasSurface>, String> {
        Err("the owner fixture's canvas worker is detached".into())
    }
}

pub(super) struct StorageGate {
    owner_thread: std::thread::ThreadId,
    held: std::sync::Mutex<bool>,
    released: std::sync::Condvar,
}

impl StorageGate {
    fn new() -> Self {
        Self { owner_thread: std::thread::current().id(), held: Default::default(), released: Default::default() }
    }

    fn pass(&self) {
        if std::thread::current().id() == self.owner_thread { return; }
        let mut held = self.held.lock().unwrap();
        while *held { held = self.released.wait(held).unwrap(); }
    }

    fn set(&self, held: bool) {
        *self.held.lock().unwrap() = held;
        self.released.notify_all();
    }
}

struct FixtureServices(Option<layer_host::StorageRoots>, Arc<StorageGate>, Option<layer_ui::Platform>);

impl HostServices for FixtureServices {
    fn platform(&self) -> layer_ui::Platform {
        self.2.unwrap_or(layer_ui::Platform::Gtk)
    }

    fn storage_roots(&self) -> Result<Option<layer_host::StorageRoots>, String> {
        self.1.pass();
        Ok(self.0.clone())
    }

    fn canvas_platform(&self) -> CanvasPlatform {
        CanvasPlatform::test()
    }

    fn workspace_store(&self) -> Option<layer_workspace::HostStore> {
        self.1.pass();
        self.2.and(self.0.as_ref()).and_then(|roots| layer_workspace::HostStore::shared(&roots.workspaces()).ok())
    }

    fn settings_store(&self) -> Result<Option<layer_host::SettingsStore>, String> {
        self.1.pass();
        Ok(self.0.as_ref().map(|roots| layer_host::SettingsStore::file(roots.settings())))
    }
}

pub(super) struct OwnerFixture {
    body: Box<ModelLoop<OwnerLoopState>>,
    owner: OwnerSender,
    dispatched: u64,
    storage: Arc<StorageGate>,
    platform: Arc<dyn PlatformServices>,
    pub(super) worker: DetachedWorker,
    pub(super) clock: Arc<SyntheticClock>,
    pub(super) ui: mpsc::Receiver<UiMsg>,
    _comp: mpsc::Receiver<CompMsg>,
}

impl OwnerFixture {
    pub(super) fn new(initial_logical: [u32; 2]) -> Self {
        Self::with_storage(initial_logical, None)
    }

    pub(super) fn with_storage(initial_logical: [u32; 2], storage: Option<layer_host::StorageRoots>) -> Self {
        Self::launch(initial_logical, storage, SystemSettings::default())
    }

    pub(super) fn launch(initial_logical: [u32; 2], storage: Option<layer_host::StorageRoots>, system: SystemSettings) -> Self {
        let platform: Arc<dyn PlatformServices> = Arc::new(ctk_runtime::services::UnsupportedServices::default());
        platform.system_settings().publish(system);
        Self::start(initial_logical, storage, platform, None)
    }

    pub(super) fn released(platform: layer_ui::Platform, storage: layer_host::StorageRoots) -> Self {
        Self::start([1200, 800], Some(storage), Arc::new(ctk_runtime::services::UnsupportedServices::default()), Some(platform))
    }

    pub(super) fn with_platform(initial_logical: [u32; 2], storage: Option<layer_host::StorageRoots>, platform: Arc<dyn PlatformServices>) -> Self {
        Self::start(initial_logical, storage, platform, None)
    }

    fn start(initial_logical: [u32; 2], storage: Option<layer_host::StorageRoots>, platform_services: Arc<dyn PlatformServices>,
        platform: Option<layer_ui::Platform>) -> Self {
        let clock = Arc::new(SyntheticClock::default());
        let waker: Arc<dyn LoopWaker> = Arc::new(ManualWaker);
        let shared = Arc::new(SharedState::with_clock(clock.clone()));
        let (owner, owner_rx) = owner_channel(waker.clone());
        owner.send(OwnerMsg::CanvasGeometry { layout: Arc::new(ctk_runtime::state::ShellLayout {
            geometry_epoch: 1,
            size: SurfaceSize::Logical(initial_logical),
            scale: 1.0,
            configured: true,
            ..Default::default()
        }) });
        let (ui_tx, ui) = mpsc::channel();
        let ui_tx = ChannelSender::new(ui_tx, waker.clone());
        let (comp_tx, comp) = mpsc::channel();
        let comp_tx = ChannelSender::new(comp_tx, waker.clone());
        let signals = Arc::new(OwnerSignals { waker: waker.clone(), queued: Mutex::default(), workspace: AtomicBool::new(false) });
        let wake: Arc<dyn WakeHost> = Arc::new(OwnerWakeHost { signals: signals.clone(), geometry_gate: Arc::clone(&shared.canvas_geometry) });
        let gate = Arc::new(StorageGate::new());
        let services = FixtureServices(storage, Arc::clone(&gate), platform);
        let platform = platform_services;
        let (saved_settings, localization) = saved_launch_settings(&services, platform.as_ref());
        let startup_doc = layer_ui::startup_drawing(None, &localization).unwrap();
        let (renderer, worker) = RenderWorker::detached(startup_doc.composition().color, wake.clone(), waker.clone());
        let init = OwnerInit {
            loop_host: Arc::new(ctk_runtime::platform::ThreadLoopHost::default()),
            parent: Arc::new(DetachedParent),
            surface_lease: Arc::new(()),
            services: Arc::new(services),
            platform: platform.clone(),
            shell: Arc::new(DetachedShell),
            initial_logical,
            initial_scale: 1.0,
            form_factor: ctk_runtime::platform::FormFactor::Desktop,
            screen: None,
            non_canvas_focus: Arc::default(),
            chrome: Arc::default(),
        };
        let rt = OwnerRuntime::with_renderer(init, shared.clone(), owner.clone(), wake, signals, ui_tx, comp_tx,
            (renderer, startup_doc, localization, saved_settings)).unwrap();
        let state = OwnerLoopState {
            rt,
            pace: FramePaceState::default(),
            last_workspace_tick: web_time::Instant::now(),
            next_stats_sample_ns: 0,
            tick: TickFlags::default(),
            closing_until: None,
            _exit: OwnerExit { gate: Arc::clone(&shared.canvas_geometry) },
        };
        Self { body: Box::new(ModelLoop::new(state, Inbox::new(owner_rx, waker))), owner, dispatched: 0, storage: gate, platform, worker, clock, ui, _comp: comp }
    }

    pub(super) fn deliver(&mut self) {
        self.worker.handle_commands();
        let _ = self.body.handle();
    }

    pub(super) fn turn(&mut self) {
        self.clock.advance_frame();
        self.deliver();
        let _ = self.body.render();
        self.worker.handle_commands();
    }

    pub(super) fn signal(&self, work: Box<dyn FnOnce() + Send>) {
        self.body.app().rt.signals.push(OwnerSignal::Local(work));
    }

    pub(super) fn workspace_due(&self) {
        self.body.app().rt.signals.workspace_due();
    }

    pub(super) fn hold_storage(&self, held: bool) {
        self.storage.set(held);
    }

    pub(super) fn send(&mut self, message: OwnerMsg) {
        self.owner.send(message);
    }

    pub(super) fn dispatch(&mut self, action: UiAction) {
        self.dispatched += 1;
        self.owner.send(OwnerMsg::DispatchAsync { action, seq: self.dispatched, accepted_ns: self.clock.now_ns() });
    }

    pub(super) fn finish_host_requests(&mut self, check: impl Fn(&Self)) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            self.turn();
            check(self);
            if !self.host_requests_busy() { return; }
            assert!(std::time::Instant::now() < deadline, "host requests never finished");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub(super) fn runtime(&self) -> &OwnerRuntime {
        &self.body.app().rt
    }

    pub(super) fn key(&mut self, keysym: u32, utf8: &str, pressed: bool) {
        let key = ctk::KeyPress { keysym, utf8: utf8.into(), modifiers: Default::default() };
        self.owner.send(OwnerMsg::Key { key, pressed, input_ns: self.clock.now_ns() });
    }

    pub(super) fn host_error(&self) -> Option<String> {
        self.body.app().rt.session.state().host_error.clone()
    }

    pub(super) fn pending_requests(&self) -> usize {
        self.body.app().rt.session.state().requests.len()
    }

    pub(super) fn closing(&self) -> bool {
        self.body.app().rt.close_state != WindowCloseState::Open
    }

    pub(super) fn publish_system_settings(&self, settings: SystemSettings) {
        self.platform.system_settings().publish(settings);
    }

    pub(super) fn action_seq(&self) -> u64 {
        self.body.app().rt.action_seq
    }

    pub(super) fn asked_to_show_drawings(&self) -> bool {
        self.ui.try_iter().any(|message| matches!(message, UiMsg::App(CapyUiEvent::ShowDrawings, _)))
    }

    pub(super) fn state(&self) -> &layer_ui::UiState {
        self.body.app().rt.session.state()
    }

    pub(super) fn language(&self) -> UiLanguage {
        self.body.app().rt.session.localization().language()
    }

    pub(super) fn session(&self) -> &UiSession<RenderWorker> {
        &self.body.app().rt.session
    }

    pub(super) fn background(&self) -> &ctk_runtime::lifecycle::BackgroundFlush {
        &self.body.app().rt.shared.shell.background
    }

    pub(super) fn host_requests_busy(&self) -> bool {
        self.body.app().rt.requests.busy()
    }

    pub(super) fn frame_demand(&self) -> Demand {
        self.body.app().rt.frame_demand(self.clock.now_ns())
    }

    pub(super) fn settle(&mut self, max_turns: usize) -> usize {
        (1..=max_turns).find(|_| {
            self.turn();
            self.frame_demand() == Demand::Wait
        }).unwrap_or_else(|| panic!("the owner still wants frames after {max_turns} turns: {:?}", self.frame_demand()))
    }
}
