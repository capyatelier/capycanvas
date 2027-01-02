use super::*;
use ctk_runtime::services::{PlatformServices, SystemSettings};
use layer_ui::UiLanguage;
use ctk_headless::SyntheticClock;
use layer_canvas_host::platform::CanvasPlatform;
use layer_canvas_host::render_thread::DetachedWorker;
use layer_canvas_host::surface::CanvasSurface;

pub(super) struct ManualWaker;

impl LoopWaker for ManualWaker {
    fn wake(&self) {}
    fn wait_until(&self, _: Option<u64>) {}
}

struct DisconnectBeforeStartupWaker(Mutex<Option<DetachedWorker>>);

impl LoopWaker for DisconnectBeforeStartupWaker {
    fn wake(&self) {
        let mut slot = self.0.lock().unwrap();
        if slot.as_ref().is_some_and(DetachedWorker::received_retain_analyses)
            && let Some(worker) = slot.take()
        {
            worker.fail("simulated disconnect before Startup");
            drop(worker);
        }
    }
    fn wait_until(&self, _: Option<u64>) {}
}

enum SpawnDisconnect {
    Immediately,
    BeforeStartup,
}

pub(super) struct DetachedWorkerPool {
    workers: Mutex<Vec<DetachedWorker>>,
    hold_presented: AtomicBool,
    hold_whole: AtomicBool,
    hold_glass: AtomicBool,
    hold_newest_frame: AtomicBool,
    presents_launches: AtomicBool,
    publishes_backing: AtomicBool,
    disconnect_spawns: Mutex<std::collections::VecDeque<SpawnDisconnect>>,
    pause_barriers: AtomicBool,
    artwork_capture_texture: Mutex<Option<wgpu::Texture>>,
    startup_progress: Mutex<layer_render_wgpu::StartupProgress>,
    switch_intents: Mutex<Vec<Option<layer_canvas_host::render_thread::CanvasSwitchIntent>>>,
}

impl DetachedWorkerPool {
    pub(super) fn new() -> Self {
        Self {
            workers: Mutex::new(Vec::new()),
            hold_presented: AtomicBool::new(false),
            hold_whole: AtomicBool::new(false),
            hold_glass: AtomicBool::new(false),
            hold_newest_frame: AtomicBool::new(false),
            presents_launches: AtomicBool::new(false),
            publishes_backing: AtomicBool::new(false),
            disconnect_spawns: Mutex::new(std::collections::VecDeque::new()),
            pause_barriers: AtomicBool::new(false),
            artwork_capture_texture: Mutex::new(None),
            startup_progress: Mutex::new(layer_render_wgpu::StartupProgress::COMPLETE),
            switch_intents: Mutex::new(Vec::new()),
        }
    }

    pub(super) fn disconnect_next_before_startup(&self) {
        self.disconnect_spawns.lock().unwrap().push_back(SpawnDisconnect::BeforeStartup);
    }

    pub(super) fn disconnect_next_on_spawn(&self) {
        self.disconnect_spawns.lock().unwrap().push_back(SpawnDisconnect::Immediately);
    }

    pub(super) fn take_switch_intents(&self) -> Vec<Option<layer_canvas_host::render_thread::CanvasSwitchIntent>> {
        std::mem::take(&mut *self.switch_intents.lock().unwrap())
    }

    pub(super) fn set_artwork_capture_texture(&self, texture: Option<wgpu::Texture>) {
        *self.artwork_capture_texture.lock().unwrap() = texture.clone();
        for worker in self.workers.lock().unwrap().iter_mut() {
            worker.set_artwork_capture_texture(texture.clone());
        }
    }

    pub(super) fn set_hold_presented(&self, held: bool) {
        self.hold_presented.store(held, Ordering::Release);
        for worker in self.workers.lock().unwrap().iter() {
            worker.set_drawing_presented(!held);
        }
    }

    pub(super) fn set_hold_whole(&self, held: bool) {
        self.hold_whole.store(held, Ordering::Release);
        for worker in self.workers.lock().unwrap().iter() {
            worker.set_drawing_whole(!held);
        }
    }

    pub(super) fn set_hold_glass(&self, held: bool) {
        self.hold_glass.store(held, Ordering::Release);
        for worker in self.workers.lock().unwrap().iter() {
            worker.set_glass_ready(!held);
        }
    }

    pub(super) fn report_startup(&self, progress: layer_render_wgpu::StartupProgress) {
        *self.startup_progress.lock().unwrap() = progress;
        for worker in self.workers.lock().unwrap().iter_mut() {
            worker.report_startup(progress);
        }
    }

    pub(super) fn hold_newest_frame(&self) {
        self.hold_newest_frame.store(true, Ordering::Release);
        for worker in self.workers.lock().unwrap().iter_mut() {
            worker.hold_frames(true);
        }
    }

    pub(super) fn spawn(
        &self,
        color: layer_core::color::DocumentColor,
        wake: Arc<dyn WakeHost>,
        transition: Option<layer_canvas_host::render_thread::CanvasTransition>,
    ) -> RenderWorker {
        self.switch_intents.lock().unwrap().push(transition.as_ref().map(layer_canvas_host::render_thread::CanvasTransition::intent));
        let disconnect = self.disconnect_spawns.lock().unwrap().pop_front();
        let disconnect_now = matches!(disconnect, Some(SpawnDisconnect::Immediately));
        let disconnect_waker = matches!(disconnect, Some(SpawnDisconnect::BeforeStartup))
            .then(|| Arc::new(DisconnectBeforeStartupWaker(Mutex::new(None))));
        let waker: Arc<dyn LoopWaker> = match &disconnect_waker {
            Some(w) => w.clone(),
            None => Arc::new(ManualWaker),
        };
        let (renderer, mut worker) = RenderWorker::detached(color, wake, waker);
        renderer.set_test_surface_extent([1280, 800]);
        worker.hold_barriers();
        worker.report_startup(*self.startup_progress.lock().unwrap());
        worker.show_drawing();
        if self.hold_presented.load(Ordering::Acquire) {
            worker.set_drawing_presented(false);
        }
        if self.hold_whole.load(Ordering::Acquire) {
            worker.set_drawing_whole(false);
        }
        if self.hold_glass.load(Ordering::Acquire) {
            worker.set_glass_ready(false);
        }
        worker.hold_frames(self.hold_newest_frame.load(Ordering::Acquire));
        worker.set_artwork_capture_texture(self.artwork_capture_texture.lock().unwrap().clone());
        if self.presents_launches.load(Ordering::Acquire) {
            worker.present_launches();
        }
        if self.publishes_backing.load(Ordering::Acquire) {
            worker.publish_backing();
        }
        if disconnect_now {
            worker.fail("simulated disconnect on spawn");
            drop(worker);
        } else if let Some(w) = disconnect_waker {
            *w.0.lock().unwrap() = Some(worker);
        } else {
            self.workers.lock().unwrap().push(worker);
        }
        renderer
    }

    fn publish_backing(&self) {
        self.publishes_backing.store(true, Ordering::Release);
        for worker in self.workers.lock().unwrap().iter_mut() { worker.publish_backing(); }
    }

    fn hold_snapshots(&self) {
        for worker in self.workers.lock().unwrap().iter_mut() { worker.hold_snapshots(); }
    }

    fn answer_snapshots(&self, answer: &impl Fn(&layer_render::SnapshotRequest) -> Result<layer_render::SnapshotResult, String>) -> usize {
        self.workers.lock().unwrap().iter_mut().map(|worker| worker.answer_snapshots(answer)).sum()
    }

    fn hold_regions(&self) {
        for worker in self.workers.lock().unwrap().iter_mut() { worker.hold_regions(); }
    }

    fn answer_regions(&self, answer: &impl Fn(&layer_render::RegionTask) -> Result<layer_render::RegionOutput, String>) -> usize {
        self.workers.lock().unwrap().iter_mut().map(|worker| worker.answer_regions(answer)).sum()
    }

    fn hold_selection_paint(&self) {
        for worker in self.workers.lock().unwrap().iter_mut() { worker.hold_selection_paint(); }
    }

    fn answer_selection_paint(&self, answer: &impl Fn(&layer_render::SelectionPaint) -> Option<Result<layer_render::SelectionPaintResult, String>>) -> usize {
        self.workers.lock().unwrap().iter_mut().map(|worker| worker.answer_selection_paint(answer)).sum()
    }

    fn install_snapshot_gpu(&self, gpu: &layer_render_wgpu::snapshot::SnapshotGpu) {
        for worker in self.workers.lock().unwrap().iter_mut() { worker.install_snapshot_gpu(gpu.clone()); }
    }

    fn hold_color_prepare(&self) {
        for worker in self.workers.lock().unwrap().iter_mut() { worker.hold_color_prepare(); }
    }

    fn answer_color_prepare(&self, result: &Result<(), String>) -> usize {
        self.workers.lock().unwrap().iter_mut().map(|worker| worker.answer_color_prepare(result.clone())).sum()
    }

    fn hold_backing(&self, held: bool) {
        self.publishes_backing.store(true, Ordering::Release);
        for worker in self.workers.lock().unwrap().iter_mut() { worker.hold_backing(held); }
    }

    pub(super) fn set_pause_barriers(&self, paused: bool) {
        self.pause_barriers.store(paused, Ordering::Release);
    }

    pub(super) fn handle_commands(&self) {
        let held = self.hold_presented.load(Ordering::Acquire);
        let pause = self.pause_barriers.load(Ordering::Acquire);
        let startup = *self.startup_progress.lock().unwrap();
        let mut workers = self.workers.lock().unwrap();
        for worker in workers.iter_mut() {
            worker.handle_commands();
            worker.release_held(worker.held().len().saturating_sub(1));
            if !pause {
                worker.release_barriers();
                worker.hold_barriers();
            }
            worker.report_startup(startup);
            worker.show_drawing();
            if held {
                worker.set_drawing_presented(false);
            }
            if self.hold_whole.load(Ordering::Acquire) {
                worker.set_drawing_whole(false);
            }
            if self.hold_glass.load(Ordering::Acquire) {
                worker.set_glass_ready(false);
            }
        }
    }

    pub(super) fn report_launch_presented(&self) {
        let mut workers = self.workers.lock().unwrap();
        self.presents_launches.store(true, Ordering::Release);
        for worker in workers.iter_mut() {
            worker.present_launches();
        }
    }

    pub(super) fn artwork_captures(&self) -> usize {
        self.workers
            .lock()
            .unwrap()
            .iter()
            .map(DetachedWorker::artwork_captures)
            .sum()
    }

    pub(super) fn disconnect_all(&self) {
        self.workers.lock().unwrap().clear();
    }

    pub(super) fn take_frames(&self) -> usize {
        self.workers
            .lock()
            .unwrap()
            .iter_mut()
            .map(DetachedWorker::take_frames)
            .sum()
    }
}

struct DetachedShell {
    keys_handled: Arc<std::sync::atomic::AtomicU64>,
    close_windows: Arc<std::sync::atomic::AtomicU64>,
}

impl ShellHandle for DetachedShell {
    fn send(&self, cmd: ShellCmd) {
        if matches!(cmd, ShellCmd::CloseWindow) {
            self.close_windows.fetch_add(1, Ordering::AcqRel);
        }
    }
    fn stop(&self) {}
    fn note_key_handled(&self) {
        self.keys_handled.fetch_add(1, Ordering::AcqRel);
    }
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

#[derive(Default)]
struct BrowserJobs {
    jobs: Mutex<std::collections::VecDeque<ctk_runtime::platform::Job>>,
    spawned: Mutex<std::collections::VecDeque<ctk_runtime::platform::AsyncJob>>,
    counts: Mutex<std::collections::BTreeMap<String, usize>>,
}

struct BrowserLane(Arc<BrowserJobs>, String);

impl ctk_runtime::platform::JobRunner for BrowserLane {
    fn submit(&self, job: ctk_runtime::platform::Job) -> bool {
        *self.0.counts.lock().unwrap().entry(self.1.clone()).or_default() += 1;
        self.0.jobs.lock().unwrap().push_back(job);
        true
    }

    fn spawn(&self, job: ctk_runtime::platform::AsyncJob) -> bool {
        *self.0.counts.lock().unwrap().entry(self.1.clone()).or_default() += 1;
        self.0.spawned.lock().unwrap().push_back(job);
        true
    }
}

#[derive(Default)]
struct WorkerCount {
    submitted: std::sync::atomic::AtomicUsize,
    finished: std::sync::atomic::AtomicUsize,
}

struct HeldWorker(ctk_runtime::platform::WorkerLane, Arc<StorageGate>, Arc<WorkerCount>);

impl ctk_runtime::platform::WorkerRunner for HeldWorker {
    fn submit(&self, job: ctk_runtime::platform::WorkerJob, input: Vec<u8>, done: Box<dyn FnOnce(Outcome<Vec<u8>>) + Send>) {
        self.2.submitted.fetch_add(1, Ordering::AcqRel);
        let (gate, count) = (self.1.clone(), self.2.clone());
        self.0.submit(job, input, Box::new(move |outcome| {
            gate.pass();
            done(outcome);
            count.finished.fetch_add(1, Ordering::AcqRel);
        }));
    }

    fn submit_file(
        &self,
        job: ctk_runtime::platform::WorkerFileJob,
        input: Vec<u8>,
        file: ctk_runtime::platform::WorkerInputFile,
        done: ctk_runtime::platform::WorkerFileDone,
    ) {
        self.2.submitted.fetch_add(1, Ordering::AcqRel);
        let (gate, count) = (self.1.clone(), self.2.clone());
        self.0.submit_file(job, input, file, Box::new(move |outcome| {
            gate.pass();
            done(outcome);
            count.finished.fetch_add(1, Ordering::AcqRel);
        }));
    }

    fn cancel(&self) {
        self.0.cancel();
    }
}

struct Woken(std::sync::atomic::AtomicBool);

impl std::task::Wake for Woken {
    fn wake(self: Arc<Self>) { self.0.store(true, Ordering::Release); }
}

struct BrowserTask { future: ctk_runtime::platform::LocalFuture, woken: Arc<Woken> }

type ParkedAsyncJobs = Arc<Mutex<Option<Vec<ctk_runtime::platform::AsyncJob>>>>;

struct HeldLanes {
    inner: ctk_runtime::platform::ThreadLoopHost,
    gates: Mutex<std::collections::BTreeMap<String, Arc<StorageGate>>>,
    refused: Mutex<std::collections::BTreeMap<String, Arc<AtomicBool>>>,
    parked: Mutex<std::collections::BTreeMap<String, ParkedAsyncJobs>>,
    worker_counts: Mutex<std::collections::BTreeMap<String, Arc<WorkerCount>>>,
    browser: Option<Arc<BrowserJobs>>,
    browser_lanes: Option<&'static [&'static str]>,
    fail_workers: bool,
}

impl HeldLanes {
    fn gate(&self, name: &str) -> Arc<StorageGate> {
        self.gates.lock().unwrap().entry(name.to_owned()).or_insert_with(|| Arc::new(StorageGate::new())).clone()
    }

    fn refused(&self, name: &str) -> Arc<AtomicBool> {
        self.refused.lock().unwrap().entry(name.to_owned()).or_default().clone()
    }

    fn parked(&self, name: &str) -> ParkedAsyncJobs {
        self.parked.lock().unwrap().entry(name.to_owned()).or_default().clone()
    }

    fn worker_count(&self, name: &str) -> Arc<WorkerCount> {
        self.worker_counts.lock().unwrap().entry(name.to_owned()).or_default().clone()
    }
}

impl ctk_runtime::platform::LoopHost for HeldLanes {
    fn clock(&self) -> Arc<dyn ctk_runtime::platform::RuntimeClock> { self.inner.clock() }
    fn register(&self, stage: ctk_runtime::platform::LoopStage, name: &'static str) -> Result<ctk_runtime::platform::LoopSlot, String> { self.inner.register(stage, name) }
    fn job_lane(&self, name: &str) -> Result<ctk_runtime::platform::JobLane, String> {
        if let Some(browser) = &self.browser && self.browser_lanes.is_none_or(|lanes| lanes.contains(&name)) {
            return Ok(ctk_runtime::platform::serial_lane(Arc::new(BrowserLane(browser.clone(), name.to_owned()))));
        }
        Ok(Arc::new(HeldLane(self.inner.job_lane(name)?, self.gate(name), self.refused(name), self.parked(name))))
    }
    fn worker_lane(&self, name: &str) -> Result<ctk_runtime::platform::WorkerLane, String> {
        if self.fail_workers { return Err("Simulated browser worker unavailable".into()); }
        Ok(Arc::new(HeldWorker(self.inner.worker_lane(name)?, self.gate(name), self.worker_count(name))))
    }
    fn exit_signal(&self) -> (ctk_runtime::platform::ExitNotice, Box<dyn ctk_runtime::platform::ShellJoin>) { self.inner.exit_signal() }
}

struct HeldLane(ctk_runtime::platform::JobLane, Arc<StorageGate>, Arc<AtomicBool>, ParkedAsyncJobs);

impl ctk_runtime::platform::JobRunner for HeldLane {
    fn submit(&self, job: ctk_runtime::platform::Job) -> bool {
        if self.2.load(Ordering::Acquire) { return false; }
        let gate = self.1.clone();
        self.0.submit(Box::new(move || { gate.pass(); job() }))
    }

    fn spawn(&self, job: ctk_runtime::platform::AsyncJob) -> bool {
        if self.2.load(Ordering::Acquire) { return false; }
        if let Some(parked) = self.3.lock().unwrap().as_mut() {
            parked.push(job);
            return true;
        }
        let gate = self.1.clone();
        self.0.spawn(Box::new(move || {
            Box::pin(async move {
                gate.pass();
                job().await;
            })
        }))
    }
}

struct FixtureServices(
    Option<layer_host::StorageRoots>,
    Arc<StorageGate>,
    Option<layer_ui::Platform>,
    Option<Arc<dyn layer_host::gallery::GalleryBackend>>,
    bool,
    layer_host::photo_reader::Decoder,
    layer_host::photo_reader::LayeredDecoder,
    layer_host::photo_reader::PreviewDecoder,
    &'static [layer_ui::gallery::StarterDrawing],
);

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

    fn system_status(&self) -> Option<crate::SystemStatus> {
        None
    }

    fn workspace_store(&self) -> Option<layer_workspace::HostStore> {
        self.1.pass();
        self.2.and(self.0.as_ref()).and_then(|roots| layer_workspace::HostStore::shared(&roots.workspaces()).ok())
    }

    fn settings_store(&self) -> Result<Option<layer_host::SettingsStore>, String> {
        self.1.pass();
        Ok(self.0.as_ref().map(|roots| layer_host::SettingsStore::file(roots.settings())))
    }

    fn gallery_backend(
        &self,
        roots: Option<&layer_host::StorageRoots>,
    ) -> Option<Arc<dyn layer_host::gallery::GalleryBackend>> {
        if self.4 {
            return None;
        }
        self.3.clone().or_else(|| roots.and_then(crate::capy_app::default_gallery_backend))
    }

    fn photo_decoder(&self) -> layer_host::photo_reader::Decoder {
        self.5
    }

    fn photo_layers_decoder(&self) -> layer_host::photo_reader::LayeredDecoder {
        self.6
    }

    fn photo_preview_decoder(&self) -> layer_host::photo_reader::PreviewDecoder {
        self.7
    }

    fn starter_drawings(&self) -> &'static [layer_ui::gallery::StarterDrawing] {
        self.8
    }
}

pub(super) struct OwnerFixture {
    body: Box<ModelLoop<OwnerLoopState>>,
    pub(super) owner: OwnerSender,
    dispatched: u64,
    storage: Arc<StorageGate>,
    platform: Arc<dyn PlatformServices>,
    lanes: Arc<HeldLanes>,
    pub(super) worker: DetachedWorker,
    detached_pool: Option<Arc<DetachedWorkerPool>>,
    pub(super) clock: Arc<SyntheticClock>,
    pub(super) ui: mpsc::Receiver<UiMsg>,
    comp: mpsc::Receiver<CompMsg>,
    tasks: Vec<BrowserTask>,
    keys_handled: Arc<std::sync::atomic::AtomicU64>,
    close_windows: Arc<std::sync::atomic::AtomicU64>,
}

#[derive(Default)]
struct StartOptions {
    gallery: Option<Arc<dyn layer_host::gallery::GalleryBackend>>,
    no_gallery: bool,
    detached_spawns: bool,
    runtime_clock: Option<Arc<dyn ctk_runtime::platform::RuntimeClock>>,
    held_lanes: Vec<String>,
    photo_decoder: Option<layer_host::photo_reader::Decoder>,
    photo_layers_decoder: Option<layer_host::photo_reader::LayeredDecoder>,
    photo_preview_decoder: Option<layer_host::photo_reader::PreviewDecoder>,
    starter_drawings: &'static [layer_ui::gallery::StarterDrawing],
    browser_lanes: Option<&'static [&'static str]>,
    unconfigured: bool,
    fail_workers: bool,
    form_factor: Option<ctk_runtime::platform::FormFactor>,
}

impl OwnerFixture {
    pub(super) fn new(initial_logical: [u32; 2]) -> Self {
        Self::with_storage(initial_logical, None)
    }

    pub(super) fn unconfigured(initial_logical: [u32; 2]) -> Self {
        let platform: Arc<dyn PlatformServices> = Arc::new(ctk_runtime::services::UnsupportedServices::default());
        platform.system_settings().publish(SystemSettings::default());
        Self::start_with(initial_logical, None, platform, None, None, StartOptions { unconfigured: true, ..Default::default() })
    }

    pub(super) fn unconfigured_platform(initial_logical: [u32; 2], host_platform: layer_ui::Platform) -> Self {
        let platform: Arc<dyn PlatformServices> = Arc::new(ctk_runtime::services::UnsupportedServices::default());
        platform.system_settings().publish(SystemSettings::default());
        Self::start_with(initial_logical, None, platform, Some(host_platform), None, StartOptions { unconfigured: true, ..Default::default() })
    }

    pub(super) fn with_storage(initial_logical: [u32; 2], storage: Option<layer_host::StorageRoots>) -> Self {
        Self::launch(initial_logical, storage, SystemSettings::default())
    }

    pub(super) fn launch(initial_logical: [u32; 2], storage: Option<layer_host::StorageRoots>, system: SystemSettings) -> Self {
        let platform: Arc<dyn PlatformServices> = Arc::new(ctk_runtime::services::UnsupportedServices::default());
        platform.system_settings().publish(system);
        Self::start(initial_logical, storage, platform, None, None)
    }

    pub(super) fn browser(initial_logical: [u32; 2]) -> Self {
        Self::start(initial_logical, None, Arc::new(ctk_runtime::services::UnsupportedServices::default()), None, Some(Arc::default()))
    }

    pub(super) fn phone_device(initial_logical: [u32; 2], system: SystemSettings) -> Self {
        let platform: Arc<dyn PlatformServices> = Arc::new(ctk_runtime::services::UnsupportedServices::default());
        platform.system_settings().publish(system);
        Self::start_with(
            initial_logical,
            None,
            platform,
            Some(layer_ui::Platform::Android),
            None,
            StartOptions { form_factor: Some(ctk_runtime::platform::FormFactor::Phone), ..Default::default() },
        )
    }

    pub(super) fn web(initial_logical: [u32; 2]) -> Self {
        Self::start(initial_logical, None, Arc::new(ctk_runtime::services::UnsupportedServices::default()), Some(layer_ui::Platform::Web), Some(Arc::default()))
    }

    pub(super) fn web_phone(initial_logical: [u32; 2]) -> Self {
        Self::start_with(
            initial_logical,
            None,
            Arc::new(ctk_runtime::services::UnsupportedServices::default()),
            Some(layer_ui::Platform::Web),
            Some(Arc::default()),
            StartOptions { form_factor: Some(ctk_runtime::platform::FormFactor::Phone), ..Default::default() },
        )
    }

    pub(super) fn phone_with_storage(web_batch: bool, initial_logical: [u32; 2], storage: layer_host::StorageRoots) -> Self {
        let platform: Arc<dyn PlatformServices> = Arc::new(ctk_runtime::services::UnsupportedServices::default());
        platform.system_settings().publish(SystemSettings::default());
        Self::start_with(
            initial_logical,
            Some(storage),
            platform,
            Some(if web_batch { layer_ui::Platform::Web } else { layer_ui::Platform::Android }),
            None,
            StartOptions { detached_spawns: true, form_factor: Some(ctk_runtime::platform::FormFactor::Phone), ..Default::default() },
        )
    }

    pub(super) fn web_without_workers(initial_logical: [u32; 2]) -> Self {
        Self::start_with(initial_logical, None, Arc::new(ctk_runtime::services::UnsupportedServices::default()), Some(layer_ui::Platform::Web), Some(Arc::default()), StartOptions { fail_workers: true, ..Default::default() })
    }

    pub(super) fn web_with_services(storage: layer_host::StorageRoots, services: Arc<dyn PlatformServices>, fail_workers: bool) -> Self {
        Self::start_with([1200, 800], Some(storage), services, Some(layer_ui::Platform::Web), Some(Arc::default()), StartOptions { detached_spawns: true, fail_workers, ..Default::default() })
    }

    pub(super) fn released(platform: layer_ui::Platform, storage: layer_host::StorageRoots) -> Self {
        Self::released_with(platform, storage, Arc::new(ctk_runtime::services::UnsupportedServices::default()))
    }

    pub(super) fn released_with(platform: layer_ui::Platform, storage: layer_host::StorageRoots, services: Arc<dyn PlatformServices>) -> Self {
        Self::start([1200, 800], Some(storage), services, Some(platform), None)
    }

    pub(super) fn released_detached(platform: layer_ui::Platform, storage: layer_host::StorageRoots) -> Self {
        Self::start_with([1194, 834], Some(storage), Arc::new(ctk_runtime::services::UnsupportedServices::default()), Some(platform), None, StartOptions { detached_spawns: true, ..Default::default() })
    }

    pub(super) fn released_detached_outside(platform: layer_ui::Platform, storage: layer_host::StorageRoots, services: Arc<dyn PlatformServices>) -> Self {
        Self::start_with([1194, 834], Some(storage), services, Some(platform), None, StartOptions { detached_spawns: true, no_gallery: true, ..Default::default() })
    }

    pub(super) fn released_detached_outside_holding(platform: layer_ui::Platform, storage: layer_host::StorageRoots, services: Arc<dyn PlatformServices>, held_lanes: &[&str]) -> Self {
        let held_lanes = held_lanes.iter().map(|name| (*name).to_owned()).collect();
        Self::start_with([1194, 834], Some(storage), services, Some(platform), None, StartOptions { detached_spawns: true, no_gallery: true, held_lanes, ..Default::default() })
    }

    pub(super) fn with_platform_outside(initial_logical: [u32; 2], storage: Option<layer_host::StorageRoots>, platform: Arc<dyn PlatformServices>) -> Self {
        Self::start_with(initial_logical, storage, platform, None, None, StartOptions { no_gallery: true, ..Default::default() })
    }

    pub(super) fn released_detached_holding(platform: layer_ui::Platform, storage: layer_host::StorageRoots, held_lanes: &[&str]) -> Self {
        let held_lanes = held_lanes.iter().map(|name| (*name).to_owned()).collect();
        Self::start_with([1194, 834], Some(storage), Arc::new(ctk_runtime::services::UnsupportedServices::default()), Some(platform), None, StartOptions { detached_spawns: true, held_lanes, ..Default::default() })
    }

    pub(super) fn with_platform(initial_logical: [u32; 2], storage: Option<layer_host::StorageRoots>, platform: Arc<dyn PlatformServices>) -> Self {
        Self::start(initial_logical, storage, platform, None, None)
    }

    pub(super) fn with_gallery(
        initial_logical: [u32; 2],
        storage: layer_host::StorageRoots,
        gallery: Arc<dyn layer_host::gallery::GalleryBackend>,
    ) -> Self {
        Self::with_gallery_holding(initial_logical, storage, gallery, &[])
    }

    pub(super) fn with_gallery_holding(
        initial_logical: [u32; 2],
        storage: layer_host::StorageRoots,
        gallery: Arc<dyn layer_host::gallery::GalleryBackend>,
        held_lanes: &[&str],
    ) -> Self {
        let platform: Arc<dyn PlatformServices> = Arc::new(ctk_runtime::services::UnsupportedServices::default());
        platform.system_settings().publish(SystemSettings::default());
        let held_lanes = held_lanes.iter().map(|name| (*name).to_owned()).collect();
        Self::start_with(initial_logical, Some(storage), platform, None, None, StartOptions { gallery: Some(gallery), detached_spawns: true, held_lanes, ..Default::default() })
    }

    pub(super) fn with_gallery_workspaces_holding(
        initial_logical: [u32; 2],
        ui_platform: layer_ui::Platform,
        storage: layer_host::StorageRoots,
        gallery: Arc<dyn layer_host::gallery::GalleryBackend>,
        held_lanes: &[&str],
    ) -> Self {
        let platform: Arc<dyn PlatformServices> = Arc::new(ctk_runtime::services::UnsupportedServices::default());
        platform.system_settings().publish(SystemSettings::default());
        let held_lanes = held_lanes.iter().map(|name| (*name).to_owned()).collect();
        Self::start_with(initial_logical, Some(storage), platform, Some(ui_platform), None, StartOptions { gallery: Some(gallery), detached_spawns: true, held_lanes, ..Default::default() })
    }

    pub(super) fn with_gallery_on_browser_lanes(
        initial_logical: [u32; 2],
        storage: layer_host::StorageRoots,
        gallery: Arc<dyn layer_host::gallery::GalleryBackend>,
    ) -> Self {
        let platform: Arc<dyn PlatformServices> = Arc::new(ctk_runtime::services::UnsupportedServices::default());
        platform.system_settings().publish(SystemSettings::default());
        let browser_lanes = Some(&["capy-gallery", "capy-gallery-open"][..]);
        Self::start_with(initial_logical, Some(storage), platform, None, Some(Arc::default()), StartOptions { gallery: Some(gallery), detached_spawns: true, browser_lanes, ..Default::default() })
    }

    pub(super) fn with_gallery_and_preview_decoder(
        initial_logical: [u32; 2],
        storage: layer_host::StorageRoots,
        gallery: Arc<dyn layer_host::gallery::GalleryBackend>,
        photo_preview_decoder: layer_host::photo_reader::PreviewDecoder,
    ) -> Self {
        let platform: Arc<dyn PlatformServices> = Arc::new(ctk_runtime::services::UnsupportedServices::default());
        platform.system_settings().publish(SystemSettings::default());
        let options = StartOptions { gallery: Some(gallery), detached_spawns: true, photo_preview_decoder: Some(photo_preview_decoder), ..Default::default() };
        Self::start_with(initial_logical, Some(storage), platform, None, None, options)
    }

    pub(super) fn with_starter_gallery(
        storage: layer_host::StorageRoots,
        gallery: Arc<dyn layer_host::gallery::GalleryBackend>,
    ) -> Self {
        let platform: Arc<dyn PlatformServices> = Arc::new(ctk_runtime::services::UnsupportedServices::default());
        platform.system_settings().publish(SystemSettings::default());
        let options = StartOptions { gallery: Some(gallery), detached_spawns: true, starter_drawings: test_starter_drawings(), ..Default::default() };
        Self::start_with([1280, 800], Some(storage), platform, None, None, options)
    }

    pub(super) fn with_photo_decoder(
        storage: Option<layer_host::StorageRoots>,
        platform: Arc<dyn PlatformServices>,
        photo_decoder: layer_host::photo_reader::Decoder,
    ) -> Self {
        let options = StartOptions { detached_spawns: true, photo_decoder: Some(photo_decoder), ..Default::default() };
        Self::start_with([1200, 800], storage, platform, None, None, options)
    }

    pub(super) fn with_photo_decoders(
        storage: Option<layer_host::StorageRoots>,
        platform: Arc<dyn PlatformServices>,
        photo_decoder: layer_host::photo_reader::Decoder,
        photo_layers_decoder: layer_host::photo_reader::LayeredDecoder,
    ) -> Self {
        let options = StartOptions {
            detached_spawns: true,
            photo_decoder: Some(photo_decoder),
            photo_layers_decoder: Some(photo_layers_decoder),
            ..Default::default()
        };
        Self::start_with([1200, 800], storage, platform, None, None, options)
    }

    pub(super) fn with_gallery_and_platform(
        initial_logical: [u32; 2],
        storage: layer_host::StorageRoots,
        gallery: Arc<dyn layer_host::gallery::GalleryBackend>,
        platform: Arc<dyn PlatformServices>,
    ) -> Self {
        Self::start_with(initial_logical, Some(storage), platform, None, None, StartOptions { gallery: Some(gallery), detached_spawns: true, ..Default::default() })
    }

    pub(super) fn with_storage_detached(
        initial_logical: [u32; 2],
        storage: Option<layer_host::StorageRoots>,
    ) -> Self {
        let platform: Arc<dyn PlatformServices> = Arc::new(ctk_runtime::services::UnsupportedServices::default());
        platform.system_settings().publish(SystemSettings::default());
        Self::start_with(initial_logical, storage, platform, None, None, StartOptions { detached_spawns: true, ..Default::default() })
    }

    pub(super) fn with_clock(initial_logical: [u32; 2], runtime_clock: Arc<dyn ctk_runtime::platform::RuntimeClock>) -> Self {
        Self::start_with(initial_logical, None, Arc::new(ctk_runtime::services::UnsupportedServices::default()), None, None, StartOptions { runtime_clock: Some(runtime_clock), ..Default::default() })
    }

    pub(super) fn publish_backing(&mut self) {
        self.worker.publish_backing();
        if let Some(pool) = &self.detached_pool { pool.publish_backing(); }
    }

    pub(super) fn hold_snapshots(&mut self) {
        self.worker.hold_snapshots();
        if let Some(pool) = &self.detached_pool { pool.hold_snapshots(); }
    }

    pub(super) fn answer_snapshots(&mut self, answer: impl Fn(&layer_render::SnapshotRequest) -> Result<layer_render::SnapshotResult, String>) -> usize {
        self.worker.answer_snapshots(&answer) + self.detached_pool.as_ref().map_or(0, |pool| pool.answer_snapshots(&answer))
    }

    pub(super) fn hold_regions(&mut self) {
        self.worker.hold_regions();
        if let Some(pool) = &self.detached_pool { pool.hold_regions(); }
    }

    pub(super) fn answer_regions(&mut self, answer: impl Fn(&layer_render::RegionTask) -> Result<layer_render::RegionOutput, String>) -> usize {
        self.worker.answer_regions(&answer) + self.detached_pool.as_ref().map_or(0, |pool| pool.answer_regions(&answer))
    }

    pub(super) fn hold_selection_paint(&mut self) {
        self.worker.hold_selection_paint();
        if let Some(pool) = &self.detached_pool { pool.hold_selection_paint(); }
    }

    pub(super) fn answer_selection_paint(&mut self, answer: impl Fn(&layer_render::SelectionPaint) -> Option<Result<layer_render::SelectionPaintResult, String>>) -> usize {
        self.worker.answer_selection_paint(&answer) + self.detached_pool.as_ref().map_or(0, |pool| pool.answer_selection_paint(&answer))
    }

    pub(super) fn install_snapshot_gpu(&mut self, gpu: layer_render_wgpu::snapshot::SnapshotGpu) {
        self.worker.install_snapshot_gpu(gpu.clone());
        if let Some(pool) = &self.detached_pool { pool.install_snapshot_gpu(&gpu); }
    }

    pub(super) fn hold_color_prepare(&mut self) {
        self.worker.hold_color_prepare();
        if let Some(pool) = &self.detached_pool { pool.hold_color_prepare(); }
    }

    pub(super) fn answer_color_prepare(&mut self, result: Result<(), String>) -> usize {
        self.worker.answer_color_prepare(result.clone()) + self.detached_pool.as_ref().map_or(0, |pool| pool.answer_color_prepare(&result))
    }

    pub(super) fn hold_backing(&mut self, held: bool) {
        self.worker.hold_backing(held);
        if let Some(pool) = &self.detached_pool { pool.hold_backing(held); }
    }

    pub(super) fn set_hold_presented(&self, held: bool) {
        self.worker.set_drawing_presented(!held);
        if let Some(pool) = &self.detached_pool {
            pool.set_hold_presented(held);
        }
    }

    pub(super) fn hold_newest_frame(&self) {
        self.detached_pool.as_ref().expect("only spawned workers hold frames").hold_newest_frame();
    }

    pub(super) fn set_hold_whole(&self, held: bool) {
        self.worker.set_drawing_whole(!held);
        if let Some(pool) = &self.detached_pool {
            pool.set_hold_whole(held);
        }
    }

    pub(super) fn set_hold_glass(&self, held: bool) {
        self.worker.set_glass_ready(!held);
        if let Some(pool) = &self.detached_pool {
            pool.set_hold_glass(held);
        }
    }

    pub(super) fn report_startup(&mut self, progress: layer_render_wgpu::StartupProgress) {
        self.worker.report_startup(progress);
        if let Some(pool) = &self.detached_pool {
            pool.report_startup(progress);
        }
    }

    fn start(initial_logical: [u32; 2], storage: Option<layer_host::StorageRoots>, platform_services: Arc<dyn PlatformServices>,
        platform: Option<layer_ui::Platform>, browser: Option<Arc<BrowserJobs>>) -> Self {
        Self::start_with(initial_logical, storage, platform_services, platform, browser, StartOptions::default())
    }

    fn start_with(
        initial_logical: [u32; 2],
        storage: Option<layer_host::StorageRoots>,
        platform_services: Arc<dyn PlatformServices>,
        platform: Option<layer_ui::Platform>,
        browser: Option<Arc<BrowserJobs>>,
        options: StartOptions,
    ) -> Self {
        let StartOptions { gallery, no_gallery, detached_spawns, runtime_clock, held_lanes, photo_decoder, photo_layers_decoder, photo_preview_decoder, starter_drawings, browser_lanes, unconfigured, fail_workers, form_factor } = options;
        let clock = Arc::new(SyntheticClock::default());
        let waker: Arc<dyn LoopWaker> = Arc::new(ManualWaker);
        let shared = Arc::new(SharedState::with_clock(runtime_clock.unwrap_or_else(|| clock.clone())));
        let (owner, owner_rx) = owner_channel(waker.clone());
        if !unconfigured {
            owner.send(OwnerMsg::CanvasGeometry { layout: Arc::new(ctk_runtime::state::ShellLayout {
                geometry_epoch: 1,
                size: SurfaceSize::Logical(initial_logical),
                scale: 1.0,
                configured: true,
                ..Default::default()
            }) });
        }
        let (ui_tx, ui) = mpsc::channel();
        let ui_tx = ChannelSender::new(ui_tx, waker.clone());
        let (comp_tx, comp) = mpsc::channel();
        let comp_tx = ChannelSender::new(comp_tx, waker.clone());
        let signals = Arc::new(OwnerSignals { waker: waker.clone(), queued: Mutex::default(), workspace: AtomicBool::new(false) });
        let wake: Arc<dyn WakeHost> = Arc::new(OwnerWakeHost { signals: signals.clone(), geometry_gate: Arc::clone(&shared.canvas_geometry) });
        let gate = Arc::new(StorageGate::new());
        let services = FixtureServices(
            storage,
            Arc::clone(&gate),
            platform,
            gallery,
            no_gallery,
            photo_decoder.unwrap_or(layer_host::photo_reader::local),
            photo_layers_decoder.unwrap_or(layer_host::photo_reader::local_layers),
            photo_preview_decoder.unwrap_or(layer_host::photo_reader::local_preview),
            starter_drawings,
        );
        let platform = platform_services;
        let (saved_settings, localization) = saved_launch_settings(&services, &platform.system_settings().current().languages);
        let lanes = Arc::new(HeldLanes { inner: Default::default(), gates: Default::default(), refused: Default::default(), parked: Default::default(), worker_counts: Default::default(), browser, browser_lanes, fail_workers });
        for name in &held_lanes {
            lanes.gate(name).set(true);
        }
        let memory_budget = crate::test_memory_budget();
        let startup_doc = layer_ui::startup_drawing(None, &localization, memory_budget.clone());
        let (renderer, mut worker) = RenderWorker::detached(startup_doc.composition().color, wake.clone(), waker.clone());
        let keys_handled = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let close_windows = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let detached_pool = detached_spawns.then(|| Arc::new(DetachedWorkerPool::new()));
        if detached_pool.is_some() {
            renderer.set_test_surface_extent([1280, 800]);
            worker.hold_barriers();
        }
        let surface_lease: Arc<dyn std::any::Any + Send + Sync> = match &detached_pool {
            Some(pool) => Arc::clone(pool) as Arc<dyn std::any::Any + Send + Sync>,
            None => Arc::new(()),
        };
        let init = OwnerInit {
            loop_host: lanes.clone(),
            parent: Arc::new(DetachedParent),
            surface_lease,
            services: Arc::new(services),
            platform: platform.clone(),
            shell: Arc::new(DetachedShell { keys_handled: Arc::clone(&keys_handled), close_windows: Arc::clone(&close_windows) }),
            initial_logical,
            initial_scale: 1.0,
            form_factor: form_factor.unwrap_or(ctk_runtime::platform::FormFactor::Desktop),
            screen: None,
            memory_budget,
            non_canvas_focus: Arc::default(),
            chrome: Arc::default(),
            capture_language_key: true,
        };
        let rt = OwnerRuntime::with_renderer(init, shared.clone(), owner.clone(), wake, signals, ui_tx, comp_tx,
            (renderer, startup_doc, localization, saved_settings)).unwrap();
        let state = OwnerLoopState {
            rt,
            pace: Pace::Idle,
            urgency: Urgency::default(),
            down_expedited: false,
            ui_deadline_ns: None,
            last_workspace_tick: web_time::Instant::now(),
            next_stats_sample_ns: 0,
            closing_until: None,
        };
        Self { body: Box::new(ModelLoop::new(state, Inbox::new(owner_rx, waker))), owner, dispatched: 0, storage: gate, platform, lanes, worker, detached_pool, clock, ui, comp, tasks: Vec::new(), keys_handled, close_windows }
    }

    pub(super) fn set_pause_barriers(&mut self, paused: bool) {
        if let Some(pool) = &self.detached_pool {
            pool.set_pause_barriers(paused);
            if !paused {
                self.worker.release_barriers();
                self.worker.hold_barriers();
                pool.handle_commands();
            }
        }
    }

    pub(super) fn deliver(&mut self) -> ctk_runtime::platform::Handled {
        self.worker.handle_commands();
        if let Some(pool) = &self.detached_pool {
            if !pool.pause_barriers.load(Ordering::Acquire) {
                self.worker.release_barriers();
                self.worker.hold_barriers();
            }
            pool.handle_commands();
        }
        let handled = self.body.handle();
        self.run_browser_jobs();
        handled
    }

    fn run_browser_jobs(&mut self) {
        let Some(browser) = self.lanes.browser.clone() else { return };
        loop {
            let job = browser.jobs.lock().unwrap().pop_front();
            let Some(job) = job else { break };
            job();
        }
        loop {
            let spawn = browser.spawned.lock().unwrap().pop_front();
            let Some(spawn) = spawn else { break };
            self.tasks.push(BrowserTask { future: spawn(), woken: Arc::new(Woken(std::sync::atomic::AtomicBool::new(true))) });
        }
        self.tasks.retain_mut(|task| {
            if !task.woken.0.swap(false, Ordering::AcqRel) { return true; }
            let waker = std::task::Waker::from(task.woken.clone());
            task.future.as_mut().poll(&mut std::task::Context::from_waker(&waker)).is_pending()
        });
    }

    pub(super) fn browser_tasks(&self) -> usize { self.tasks.len() }

    pub(super) fn browser_lane_jobs(&self, name: &str) -> usize {
        self.lanes.browser.as_ref().and_then(|browser| browser.counts.lock().unwrap().get(name).copied()).unwrap_or(0)
    }

    pub(super) fn worker_lane_jobs(&self, name: &str) -> usize {
        self.lanes.worker_count(name).submitted.load(Ordering::Acquire)
    }

    pub(super) fn worker_lane_working(&self, name: &str) -> bool {
        let count = self.lanes.worker_count(name);
        count.finished.load(Ordering::Acquire) < count.submitted.load(Ordering::Acquire)
    }

    pub(super) fn step_at_clock(&mut self) {
        self.deliver();
        while self.body.has_carried() {
            self.deliver();
        }
        let _ = self.body.render();
        self.worker.handle_commands();
        if let Some(pool) = &self.detached_pool {
            if !pool.pause_barriers.load(Ordering::Acquire) {
                self.worker.release_barriers();
                self.worker.hold_barriers();
            }
            pool.handle_commands();
        }
    }

    pub(super) fn turn(&mut self) {
        self.clock.advance_frame();
        self.step_at_clock();
    }

    pub(super) fn render_wake(&mut self) -> Option<u64> {
        self.clock.advance_frame();
        self.body.render()
    }

    pub(super) fn down_expedited(&self) -> bool {
        self.body.app().down_expedited
    }

    pub(super) fn render_now(&mut self) -> Option<u64> {
        self.body.render()
    }

    pub(super) fn signal(&self, work: Box<dyn FnOnce() + Send>) {
        self.body.app().rt.signals.push(OwnerSignal::Local(work));
    }

    pub(super) fn workspace_due(&self) {
        self.body.app().rt.signals.workspace_due();
    }

    pub(super) fn hold_lane(&self, name: &str, held: bool) {
        self.lanes.gate(name).set(held);
    }

    pub(super) fn refuse_lane(&self, name: &str, refused: bool) {
        self.lanes.refused(name).store(refused, Ordering::Release);
    }

    pub(super) fn park_lane_async(&self, name: &str) {
        *self.lanes.parked(name).lock().unwrap() = Some(Vec::new());
    }

    pub(super) fn drop_parked_lane_async(&self, name: &str) -> usize {
        self.lanes.parked(name).lock().unwrap().take().map_or(0, |jobs| jobs.len())
    }

    pub(super) fn close_window_count(&self) -> u64 {
        self.close_windows.load(Ordering::Acquire)
    }

    pub(super) fn shut_down_releasing(&mut self, held: &[&str]) {
        use ctk_runtime::platform::Handled;
        self.send(OwnerMsg::Shutdown);
        for lane in held {
            for _ in 0..10 {
                assert_eq!(self.deliver(), Handled::Changed, "the owner stays up while {lane} holds its work");
            }
            self.hold_lane(lane, false);
        }
        self.wait_until("the owner stops once its lanes drain", |owner| owner.deliver() == Handled::Stop);
    }

    pub(super) fn hold_storage(&self, held: bool) {
        self.storage.set(held);
    }

    pub(super) fn send(&mut self, message: OwnerMsg) {
        self.owner.send(message);
    }

    pub(super) fn sender(&self) -> OwnerSender {
        self.owner.clone()
    }

    pub(super) fn dispatch(&mut self, action: UiAction) {
        self.dispatched += 1;
        self.owner.send(OwnerMsg::DispatchAsync { action, seq: self.dispatched, accepted_ns: self.clock.now_ns(), surface: None });
    }

    pub(super) fn finish_host_requests(&mut self, check: impl Fn(&Self)) {
        self.wait_until("host requests never finished", |owner| {
            owner.turn();
            check(owner);
            !owner.host_requests_busy()
        });
    }

    fn wait_until(&mut self, failure: &str, mut done: impl FnMut(&mut Self) -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while !done(self) {
            assert!(std::time::Instant::now() < deadline, "{failure}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub(super) fn compositor_messages(&self) -> Vec<CompMsg> {
        self.comp.try_iter().collect()
    }

    pub(super) fn ui_messages(&self) -> Vec<UiMsg> {
        self.ui.try_iter().collect()
    }

    pub(super) fn artwork_captures(&self) -> usize {
        self.worker.artwork_captures()
            + self
                .detached_pool
                .as_ref()
                .map_or(0, |pool| pool.artwork_captures())
    }

    pub(super) fn set_artwork_capture_texture(&mut self, texture: Option<wgpu::Texture>) {
        self.worker.set_artwork_capture_texture(texture.clone());
        if let Some(pool) = &self.detached_pool {
            pool.set_artwork_capture_texture(texture);
        }
    }

    pub(super) fn take_frames(&mut self) -> usize {
        self.worker.take_frames()
            + self
                .detached_pool
                .as_ref()
                .map_or(0, |pool| pool.take_frames())
    }

    pub(super) fn take_switch_intents(&self) -> Vec<Option<layer_canvas_host::render_thread::CanvasSwitchIntent>> {
        self.detached_pool
            .as_ref()
            .map_or_else(Vec::new, |pool| pool.take_switch_intents())
    }

    pub(super) fn disconnect_next_spawn_before_startup(&self) {
        if let Some(pool) = &self.detached_pool {
            pool.disconnect_next_before_startup();
        }
    }

    pub(super) fn disconnect_next_spawn_immediately(&self) {
        if let Some(pool) = &self.detached_pool {
            pool.disconnect_next_on_spawn();
        }
    }

    pub(super) fn disconnect_workers(&self) {
        if let Some(pool) = &self.detached_pool {
            pool.disconnect_all();
        }
    }

    pub(super) fn runtime(&self) -> &OwnerRuntime {
        &self.body.app().rt
    }

    pub(super) fn app_mut(&mut self) -> &mut OwnerLoopState {
        self.body.app_mut()
    }

    pub(super) fn report_launch_presented(&mut self) {
        self.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        self.worker.show_drawing();
        self.worker.present_launches();
        if let Some(pool) = &self.detached_pool {
            pool.report_launch_presented();
        }
    }

    pub(super) fn key(&mut self, keysym: u32, utf8: &str, pressed: bool) {
        self.key_with(keysym, utf8, pressed, Default::default());
    }

    pub(super) fn key_with(&mut self, keysym: u32, utf8: &str, pressed: bool, modifiers: ctk::KeyModifiers) {
        let key = ctk::KeyPress { keysym, utf8: utf8.into(), modifiers };
        self.owner.send(OwnerMsg::Key { key, pressed, input_ns: self.clock.now_ns(), divider: None });
    }

    pub(super) fn notice(&self) -> Option<String> {
        self.body.app().rt.session.state().notice.as_ref().map(|notice| notice.text.clone())
    }

    pub(super) fn canvas_stopped(&self) -> bool {
        self.body.app().rt.session.rendering_suspended()
    }

    pub(super) fn host_error(&self) -> Option<String> {
        self.body.app().rt.session.state().host_error.clone()
    }

    pub(super) fn pending_requests(&self) -> usize {
        self.body.app().rt.session.state().requests.len()
    }

    pub(super) fn screen(&self) -> Option<layer_ui::ScreenInfo> {
        self.body.app().rt.screen
    }

    pub(super) fn closing(&self) -> bool {
        self.body.app().rt.window_ends()
    }

    pub(super) fn publish_system_settings(&self, settings: SystemSettings) {
        self.platform.system_settings().publish(settings);
    }

    pub(super) fn action_seq(&self) -> u64 {
        self.body.app().rt.action_seq.get()
    }

    pub(super) fn keys_handled(&self) -> u64 {
        self.keys_handled.load(Ordering::Acquire)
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

    pub(super) fn drain_post_render_with(&mut self, inbox: &mut ctk_runtime::model::Inbox<OwnerMsg>) {
        self.body.app_mut().drain_post_render_batch(inbox);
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
            self.deliver();
            self.frame_demand() == Demand::Wait
        }).unwrap_or_else(|| panic!("the owner still wants frames after {max_turns} turns: {:?}", self.frame_demand()))
    }
}

fn test_starter_drawings() -> &'static [layer_ui::gallery::StarterDrawing] {
    static STARTERS: std::sync::OnceLock<[layer_ui::gallery::StarterDrawing; 3]> = std::sync::OnceLock::new();
    STARTERS.get_or_init(|| {
        let mut bytes = Vec::new();
        let interpretation = layer_core::color::source::SourceInterpretation {
            channels: layer_core::color::source::SourceChannels::Rgba,
            depth: layer_core::color::SampleDepth::U8,
            profile: layer_core::color::ColorProfile::Builtin(layer_core::color::RgbSpace::Srgb),
            profile_assumed: false,
        };
        let rows = [
            [180u8, 120, 90, 255, 90, 140, 200, 255],
            [70, 160, 110, 255, 220, 200, 150, 255],
        ];
        layer_color::photo::write_webp_rows(
            &mut bytes,
            [2, 2],
            &interpretation,
            &layer_color::photo::DeliveryMetadata::default(),
            1 << 20,
            |y, out| {
                out.copy_from_slice(&rows[y as usize]);
                Ok(())
            },
        )
        .unwrap();
        let webp: &'static [u8] = bytes.leak();
        layer_ui::gallery::STARTER_DRAWINGS.map(|drawing| layer_ui::gallery::StarterDrawing {
            name: drawing.name,
            webp,
        })
    })
}
