use super::*;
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

struct FixtureServices(Option<layer_host::StorageRoots>);

impl HostServices for FixtureServices {
    fn storage_roots(&self) -> Result<Option<layer_host::StorageRoots>, String> {
        Ok(self.0.clone())
    }

    fn canvas_platform(&self) -> CanvasPlatform {
        CanvasPlatform::test()
    }

    fn workspaces_dir(&self) -> Option<PathBuf> {
        None
    }
}

pub(super) struct OwnerFixture {
    body: Box<ModelLoop<OwnerLoopState>>,
    pub(super) worker: DetachedWorker,
    pub(super) clock: Arc<SyntheticClock>,
    _ui: mpsc::Receiver<UiMsg>,
    _comp: mpsc::Receiver<CompMsg>,
    _status: mpsc::Receiver<StatusInterest>,
}

impl OwnerFixture {
    pub(super) fn new(initial_logical: [u32; 2]) -> Self {
        Self::with_storage(initial_logical, None)
    }

    pub(super) fn with_storage(initial_logical: [u32; 2], storage: Option<layer_host::StorageRoots>) -> Self {
        Self::launch(initial_logical, storage, Vec::new())
    }

    pub(super) fn launch(initial_logical: [u32; 2], storage: Option<layer_host::StorageRoots>, languages: Vec<String>) -> Self {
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
        let wake: Arc<dyn WakeHost> = Arc::new(OwnerWakeHost {
            waker: waker.clone(),
            owner: owner.clone(),
            comp_tx: comp_tx.clone(),
            geometry_gate: Arc::clone(&shared.canvas_geometry),
        });
        let (status_activity, status) = mpsc::channel();
        let services = FixtureServices(storage);
        let platform = Arc::new(ctk_runtime::services::UnsupportedServices::with_languages(languages));
        let (saved_settings, localization) = saved_launch_settings(&services, platform.as_ref());
        let startup_doc = layer_ui::startup_drawing(None, &localization).unwrap();
        let (renderer, worker) = RenderWorker::detached(startup_doc.composition().color, wake.clone(), waker.clone());
        let init = OwnerInit {
            loop_host: Arc::new(ctk_runtime::platform::ThreadLoopHost),
            parent: Arc::new(DetachedParent),
            surface_lease: Arc::new(()),
            services: Arc::new(services),
            platform,
            shell: Arc::new(DetachedShell),
            waker: waker.clone(),
            initial_logical,
            initial_scale: 1.0,
            form_factor: ctk_runtime::platform::FormFactor::Desktop,
            screen: None,
            non_canvas_focus: Arc::default(),
            chrome: Arc::default(),
            status_activity,
        };
        let rt = OwnerRuntime::with_renderer(init, shared.clone(), owner.clone(), wake, ui_tx, comp_tx.clone(),
            (renderer, startup_doc, localization, saved_settings)).unwrap();
        let state = OwnerLoopState {
            rt,
            pace: FramePaceState::default(),
            last_workspace_tick: web_time::Instant::now(),
            next_stats_sample_ns: 0,
            tick: TickFlags::default(),
            _exit: OwnerExit { gate: Arc::clone(&shared.canvas_geometry), comp_tx },
        };
        Self { body: Box::new(ModelLoop::new(state, Inbox::new(owner_rx, waker))), worker, clock, _ui: ui, _comp: comp, _status: status }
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

    pub(super) fn language(&self) -> UiLanguage {
        self.body.app().rt.session.localization().language()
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
