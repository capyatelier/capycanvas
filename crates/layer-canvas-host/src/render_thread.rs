//! Bounded frame handoff and canvas GPU/WSI owner. No GTK calls on the worker.
//! Small dab/layer records cross threads; live canvas pixels remain on the GPU.
use crate::{
    composed::{ComposedFrame, ComposedLayer, ComposedOverlay},
    frame_clock::{FrameClock, PresentTiming},
    pacing::{FrameAim, FrameFeedback},
    platform::{CanvasPlatform, InkPresentation},
    surface::{CanvasParent, CanvasSurface, DrawableTarget, Geometry, HdrOutput, LaunchCompletion, OutputScale},
};
use layer_core::{AssetId, authored::{SceneSnapshot, OccurrenceHandle, SourceTarget, EvaluationContext}};
use layer_render::{
    BackendError, BrushSource, BrushSourceDelta, CanvasRenderer, CursorSegment, Dab, DabBatch, FrameDemand, FramePacket, HostImage,
    InkFrame, ReadbackImage, TipOutline, ViewState,
};
use layer_render_wgpu::{Demand, DemandState, Head, Input, Outlook, Stamp, TargetRetention, ViewportPresenter, WgpuRasterizer, WorkerFacts};
use ctk_loop::{ChannelSender, Handled, HostFrame, LoopBody, LoopHost, LoopStage, LoopWaker, RuntimeClock, ShellJoin};
use std::{
    cell::Cell,
    collections::{HashMap, VecDeque},
    future::Future,
    pin::Pin,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    task::Poll,
    time::Duration,
};
mod color;
#[cfg(any(test, feature = "test-support"))]
pub use color::set_color_provider_hook;
#[cfg(test)]
mod tests;
#[cfg(any(test, feature = "test-support"))]
mod detached_test_support;
fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub trait WakeHost: Send + Sync + 'static {
    fn wake_canvas(&self);
    fn chrome_ready(&self, owner: u64);
    fn brush_stamp(&self, owner: u64);
    fn schedule_local(&self, work: Box<dyn FnOnce() + Send>);
    fn canvas_frame_queued(&self) {}
    fn canvas_frames_submitted(&self, _frames: usize) {}
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NavigatorTarget {
    pub generation: u64,
    pub extent: [u32; 2],
    pub placement: layer_render_wgpu::OverviewPlacement,
}

#[derive(Clone)]
pub struct PublishedNavigator {
    pub generation: u64,
    pub texture: wgpu::Texture,
    pub revision: u64,
    pub document_extent: [u32; 2],
}

pub type NavigatorSlot = Arc<std::sync::Mutex<Option<PublishedNavigator>>>;

struct NavigatorSurface {
    target: Option<NavigatorTarget>,
    presenter: Option<ViewportPresenter>,
    texture: Option<wgpu::Texture>,
    document_extent: [u32; 2],
    slot: NavigatorSlot,
    revision: u64,
}
impl Drop for NavigatorSurface {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.slot.lock() { *slot = None; }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SurfaceProbeInfo {
    pub backend: String,
    pub adapter: String,
    pub vendor: u32,
    pub device: u32,
    pub driver: String,
    pub timestamp_queries: bool,
    pub gpu_phases: bool,
    pub format: String,
    pub present_mode: String,
    pub buffer_extent: [u32; 2],
    pub maximum_frame_latency: u32,
    pub swap_chain_addresses: Vec<String>,
}

fn surface_validation_failure(watch: &layer_host::DeviceWatch) -> String {
    let cause = watch.failure().unwrap_or_else(|| "the device reported no error".into());
    format!("Canvas surface validation failed: {cause}")
}

struct ComposedDraw {
    base: (wgpu::RenderPipeline, wgpu::BindGroup, wgpu::Texture, Vec<[u32; 4]>),
    base_damage: Vec<[u32; 4]>,
    elevated: Vec<(wgpu::RenderPipeline, wgpu::BindGroup, wgpu::Texture, Vec<[u32; 4]>)>,
    elevated_damage: Vec<Vec<[u32; 4]>>,
}

fn released(report: &FrameReport, wake: &Arc<dyn WakeHost>, status: &Arc<ChromeStatus>) {
    std::sync::atomic::fence(Ordering::SeqCst);
    if report.owner_parked.swap(false, Ordering::SeqCst) {
        wake_canvas(wake, status);
    }
}
fn wake_canvas(wake: &Arc<dyn WakeHost>, status: &Arc<ChromeStatus>) {
    status.woken();
    if status.accepting.load(Ordering::Acquire) { wake.wake_canvas(); }
}
struct Replies { sender: mpsc::Sender<Reply>, wake: Arc<dyn WakeHost>, status: Arc<ChromeStatus> }
impl Replies {
    fn send(&self, reply: Reply) -> Result<(), Box<mpsc::SendError<Reply>>> {
        self.sender.send(reply).map_err(Box::new)?;
        wake_canvas(&self.wake, &self.status);
        Ok(())
    }
}
fn notify_chrome_ready(wake: &Arc<dyn WakeHost>, status: &Arc<ChromeStatus>) {
    if status.accepting.load(Ordering::Acquire) { wake.chrome_ready(status.owner); }
}
fn notify_brush_stamp(wake: &Arc<dyn WakeHost>, status: &Arc<ChromeStatus>) {
    if status.accepting.load(Ordering::Acquire) { wake.brush_stamp(status.owner); }
}

const CHROME_PREPARING: u64 = u64::MAX;
const CHROME_READY: u64 = u64::MAX - 1;
const CHROME_RETIRED: u64 = u64::MAX - 2;
pub struct ChromeStatus {
    owner: u64,
    accepting: AtomicBool,
    value: AtomicU64,
    wakes: AtomicU64,
    waker: std::sync::Mutex<Option<std::task::Waker>>,
}
impl ChromeStatus {
    pub fn new(owner: u64) -> Self {
        Self {owner,accepting:AtomicBool::new(true),value:AtomicU64::new(CHROME_PREPARING),wakes:AtomicU64::new(0),waker:Default::default()}
    }
    pub fn owner(&self) -> u64 { self.owner }
    pub fn accepting(&self) -> bool { self.accepting.load(Ordering::Acquire) }
    fn woken(&self) {
        let waker = { let mut waker = self.waker.lock().unwrap(); self.wakes.fetch_add(1, Ordering::AcqRel); waker.take() };
        if let Some(waker) = waker { waker.wake(); }
    }
    pub async fn wake_after(self: Arc<Self>, seen: u64) {
        std::future::poll_fn(|context| {
            let mut waker = self.waker.lock().unwrap();
            if self.wakes.load(Ordering::Acquire) != seen { std::task::Poll::Ready(()) }
            else { *waker = Some(context.waker().clone()); std::task::Poll::Pending }
        }).await
    }
    pub fn wakes(&self) -> u64 { self.wakes.load(Ordering::Acquire) }
    pub fn state(&self) -> crate::glass::ChromeState {
        use crate::glass::ChromeState;
        match self.value.load(Ordering::Acquire) {
            CHROME_PREPARING => ChromeState::Preparing(self.owner),
            CHROME_READY => ChromeState::Ready(self.owner),
            CHROME_RETIRED => ChromeState::Retired(self.owner),
            revision => ChromeState::Visible(self.owner, revision),
        }
    }
    fn publish(&self, revision: u64) {
        assert!(revision < CHROME_RETIRED);
        self.value.store(revision, Ordering::Release);
    }
}

fn frame_chrome_flags(frame: &ComposedFrame) -> (bool, bool, bool) {
    frame.chrome.as_ref().map_or((false, false, false), |c| {
        (
            c.still.is_some(),
            !c.backdrops.is_empty(),
            c.elevated_backdrops.iter().any(|layer| !layer.is_empty()),
        )
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ComposedRoute {
    Canvas(ViewState),
    Ui { draw_held_base: bool },
    Geometry,
    Hold,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
enum FirstChrome {
    #[default]
    Preparing,
    Ready,
    Granted,
    Submitted,
    Visible,
}

type ReadbackWaker = Arc<std::sync::Mutex<Option<std::task::Waker>>>;
type SnapshotReply = mpsc::Sender<Result<layer_render_wgpu::snapshot::SnapshotJob, String>>;
pub struct Readback(mpsc::Receiver<Result<ReadbackImage, String>>, ReadbackWaker);
struct ReadbackReply(Option<mpsc::Sender<Result<ReadbackImage, String>>>, ReadbackWaker);
impl ReadbackReply {
    fn send(&self, image: Result<ReadbackImage, String>) {
        if let Some(sender) = &self.0 { let _ = sender.send(image); }
    }
}
impl Drop for ReadbackReply {
    fn drop(&mut self) {
        drop(self.0.take());
        let waker = self.1.lock().unwrap().take();
        if let Some(waker) = waker { waker.wake(); }
    }
}
impl Readback {
    fn channel() -> (ReadbackReply, Self) {
        let (tx, rx) = mpsc::channel();
        let waker = ReadbackWaker::default();
        (ReadbackReply(Some(tx), waker.clone()), Self(rx, waker))
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn wait(self) -> Result<ReadbackImage, String> {
        match self.0.recv_timeout(Duration::from_secs(30)) {
            Ok(image) => image,
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("GPU worker stopped".into()),
            Err(mpsc::RecvTimeoutError::Timeout) => Err("Canvas readback timed out".into()),
        }
    }
    pub async fn received(self) -> Result<ReadbackImage, String> {
        std::future::poll_fn(|context| {
            *self.1.lock().unwrap() = Some(context.waker().clone());
            match self.0.try_recv() {
                Ok(image) => Poll::Ready(image),
                Err(mpsc::TryRecvError::Disconnected) => Poll::Ready(Err("GPU worker stopped".into())),
                Err(mpsc::TryRecvError::Empty) => Poll::Pending,
            }
        }).await
    }
}

fn chrome_uses_glass(chrome: Option<&Arc<dyn ComposedLayer>>) -> bool {
    chrome.is_none_or(|layer| layer.uses_glass())
}

fn workspace_presenter(
    renderer: &WgpuRasterizer,
    format: wgpu::TextureFormat,
    color: layer_render_wgpu::SdrSurfaceColor,
    uses_glass: bool,
) -> Result<ViewportPresenter, String> {
    let mut presenter = ViewportPresenter::for_surface(renderer, format, color).map_err(error)?;
    presenter.set_uses_glass(renderer, uses_glass);
    presenter.prepare_chrome(renderer);
    Ok(presenter)
}

const SYSTEM_MAPPED_HEADROOM: f32 = 100.;

#[derive(Clone, Copy)]
struct HdrPresentation {
    output: Option<HdrOutput>,
    headroom: f32,
    preview_sdr: bool,
}

impl HdrPresentation {
    fn view(self) -> (layer_render_wgpu::HdrViewMode, f32) {
        use layer_render_wgpu::HdrViewMode as M;
        if self.preview_sdr {
            (M::SdrRendition, 1.)
        } else {
            match self.output {
                Some(HdrOutput::SystemMapped(_)) => (M::Compositor, 1.),
                Some(HdrOutput::ScreenHeadroom(_)) => (M::Shoulder, self.headroom),
                None => (M::Shoulder, 1.),
            }
        }
    }

    fn apply(self, presenter: &mut ViewportPresenter, renderer: &WgpuRasterizer, rendition: Option<layer_core::color::hdr::SdrRendition>) -> Result<(), String> {
        let (mode, headroom) = self.view();
        presenter.set_hdr_view(renderer, rendition, headroom, mode).map_err(error)
    }

    fn display_headroom(self) -> f32 {
        match self.output {
            Some(HdrOutput::SystemMapped(_)) => SYSTEM_MAPPED_HEADROOM,
            Some(HdrOutput::ScreenHeadroom(_)) => self.headroom,
            None => 1.,
        }
    }
}

#[derive(Default)]
struct ChromeHandoff {
    requested: u64,
    published: u64,
    first: FirstChrome,
}
impl ChromeHandoff {
    fn request(&mut self, revision: u64) -> bool {
        if matches!(self.first, FirstChrome::Granted | FirstChrome::Submitted) || revision < self.requested { return false; }
        self.requested = revision;
        true
    }
    fn changed(&self) -> bool { self.requested != self.published }
    fn needs_publication(&self) -> bool {
        self.can_present() && (self.changed() || self.first == FirstChrome::Granted)
    }
    fn ready(&mut self) { assert_eq!(self.first, FirstChrome::Preparing); self.first = FirstChrome::Ready; }
    fn grant(&mut self, revision: u64) -> bool {
        if self.first != FirstChrome::Ready { return false; }
        assert!(revision >= self.requested);
        self.requested = revision;
        self.first = FirstChrome::Granted;
        true
    }
    fn can_present(&self) -> bool {
        matches!(self.first, FirstChrome::Granted | FirstChrome::Visible)
    }
    fn publish(&mut self) -> Option<u64> {
        assert!(self.can_present());
        if !self.changed() && self.first == FirstChrome::Visible { return None; }
        self.published = self.requested;
        self.first = if self.first == FirstChrome::Granted { FirstChrome::Submitted } else { FirstChrome::Visible };
        Some(self.published)
    }
    fn initial_applied(&mut self) -> bool {
        if self.first != FirstChrome::Submitted { return false; }
        self.first = FirstChrome::Visible;
        true
    }
}

struct ChromePresentation {
    revision: u64,
    surround: [f32; 4],
    backdrops: Vec<layer_render_wgpu::BackdropRegion>,
    style: layer_render_wgpu::BackdropBlurStyle,
    backdrop_hold: bool,
    overviews: Vec<layer_render_wgpu::OverviewPlacement>,
}
enum ChromeUpdate {
    Current(ChromePresentation, u64),
    Initial(ChromePresentation),
}

#[derive(Default)]
struct ChromeRequests {
    considered_input: u64,
    first: Option<(u64, ChromePresentation)>,
    latest: Option<(u64, ChromePresentation)>,
}
enum PreparationCommand<T> { Command(T), Ready, Wait, Closed }
fn preparation_command(receiver: &CommandInbox, ready: bool, report: &FrameReport) -> PreparationCommand<Command> {
    let sent = report.sent.load(Ordering::Acquire);
    match receiver.try_recv() {
        Ok(command) => PreparationCommand::Command(command),
        Err(mpsc::TryRecvError::Empty) => {
            report.handled.store(sent, Ordering::Release);
            if ready { PreparationCommand::Ready } else { PreparationCommand::Wait }
        },
        Err(mpsc::TryRecvError::Disconnected) => PreparationCommand::Closed,
    }
}
fn publish_host_demand(report: &FrameReport, demand: FrameDemand, wake: &Arc<dyn WakeHost>, chrome: &Arc<ChromeStatus>) -> bool {
    let pending = demand == FrameDemand::Work;
    let due = match demand { FrameDemand::WaitUntil(at) => Some(at), _ => None };
    let moved = std::mem::replace(&mut *report.due.lock().unwrap_or_else(std::sync::PoisonError::into_inner), due) != due;
    let changed = report.pending_work.swap(pending, Ordering::AcqRel) != pending || moved;
    if changed {
        wake_canvas(wake, chrome);
    }
    changed
}
const STEP_BUDGET: u32 = 32;
const CANVAS_QUIET: Duration = Duration::from_millis(50);
const INK_SETTLE: Duration = Duration::from_millis(100);
const INK_PAUSE: Duration = Duration::from_secs(1);
#[derive(Clone)]
struct WorkerWait {
    clock: Arc<dyn RuntimeClock>,
    deadline_ns: Rc<Cell<Option<u64>>>,
    credits: Rc<Cell<u32>>,
}
impl WorkerWait {
    fn new(clock: Arc<dyn RuntimeClock>) -> Self { Self { clock, deadline_ns: Rc::default(), credits: Rc::new(Cell::new(STEP_BUDGET)) } }
    fn begin_poll(&self) {
        self.deadline_ns.set(None);
        self.credits.set(STEP_BUDGET);
    }
    async fn until(&self, deadline_ns: Option<u64>) {
        self.deadline_ns.set(deadline_ns);
        let mut yielded = false;
        std::future::poll_fn(|_| if std::mem::replace(&mut yielded, true) { Poll::Ready(()) } else { Poll::Pending }).await
    }
    fn will_yield(&self, demand: Demand) -> bool {
        !matches!(demand, Demand::Runnable if self.credits.get() > 1)
    }
    async fn park(&self, demand: Demand) {
        let deadline_ns = match demand {
            Demand::Runnable if self.credits.get() > 1 => return self.credits.set(self.credits.get() - 1),
            Demand::Runnable => ctk_loop::RUN_AGAIN,
            Demand::Due(at) => Some(at),
            Demand::Blocked(_) | Demand::Idle => None,
        };
        self.until(deadline_ns).await
    }
}
type WorkerRun = Pin<Box<dyn Future<Output = Result<(), String>>>>;
type WorkerFinish = Box<dyn FnOnce(Result<(), String>, WorkerRun)>;
#[cfg(target_arch = "wasm32")]
const COMPILE_STAGE: LoopStage = LoopStage(400);

#[cfg(target_arch = "wasm32")]
struct CompilePacerState {
    driver: std::cell::RefCell<Option<layer_render_wgpu::CompileFrameDriver>>,
    chrome: Option<Arc<dyn ComposedLayer>>,
    observed_chrome_rev: Cell<u64>,
    present_blocked_serial: Cell<u64>,
    stopped: Cell<bool>,
    waker: Arc<dyn LoopWaker>,
}

#[cfg(target_arch = "wasm32")]
impl CompilePacerState {
    fn new(waker: Arc<dyn LoopWaker>, chrome: Option<Arc<dyn ComposedLayer>>) -> Self {
        Self {
            driver: std::cell::RefCell::new(None),
            chrome: chrome.filter(|layer| layer.composes()),
            observed_chrome_rev: Cell::new(0),
            present_blocked_serial: Cell::new(0),
            stopped: Cell::new(false),
            waker,
        }
    }
    fn note_present(&self) {
        if let Some(driver) = self.driver.borrow().as_ref() {
            driver.note_present();
        }
    }
    fn stop(&self) {
        self.stopped.set(true);
        if let Some(driver) = self.driver.borrow_mut().take() { driver.disable(); }
        self.waker.wake();
    }
}

#[cfg(target_arch = "wasm32")]
struct CompilePacerLoop {
    clock: Arc<dyn RuntimeClock>,
    state: Rc<CompilePacerState>,
}

#[cfg(target_arch = "wasm32")]
impl LoopBody for CompilePacerLoop {
    fn handle(&mut self) -> Handled {
        if self.state.stopped.get() { Handled::Stop } else { Handled::Changed }
    }
    fn render(&mut self) -> Option<u64> {
        if self.state.stopped.get() { return None; }
        let driver = self.state.driver.borrow().clone()?;
        let frame = self.clock.host_frame()?;
        if !frame.visible {
            driver.set_hidden(true);
            return None;
        }
        driver.set_hidden(false);
        if !frame.active { return None; }
        let unseen_chrome = self
            .state
            .chrome
            .as_ref()
            .and_then(|chrome| chrome.latest())
            .is_some_and(|latest| latest.revision != self.state.observed_chrome_rev.get());
        let present_pending = self.state.present_blocked_serial.get() == frame.serial || unseen_chrome;
        match driver.step_frame(frame.serial, self.clock.now_ns(), present_pending) {
            layer_render_wgpu::CompileFrameWake::NextFrame => ctk_loop::RUN_AGAIN,
            layer_render_wgpu::CompileFrameWake::At(deadline_ns) => Some(deadline_ns),
            layer_render_wgpu::CompileFrameWake::Idle => None,
        }
    }
}

struct WorkerLoop {
    run: Option<WorkerRun>,
    waker: std::task::Waker,
    wait: WorkerWait,
    finish: Option<WorkerFinish>,
    exited: Arc<AtomicBool>,
    #[cfg(target_arch = "wasm32")]
    compile_pacer: Rc<CompilePacerState>,
}
impl LoopBody for WorkerLoop {
    fn handle(&mut self) -> Handled {
        if self.run.is_some() { Handled::Changed } else { Handled::Stop }
    }
    fn render(&mut self) -> Option<u64> {
        let mut run = self.run.take()?;
        self.wait.begin_poll();
        let polled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run.as_mut().poll(&mut std::task::Context::from_waker(&self.waker))
        }));
        let result = match polled {
            Ok(Poll::Pending) => {
                self.run = Some(run);
                return self.wait.deadline_ns.get();
            }
            Ok(Poll::Ready(result)) => result,
            Err(payload) => Err(payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_else(|| "GPU worker panicked".into())),
        };
        if let Some(finish) = self.finish.take() { finish(result, run); }
        self.waker.wake_by_ref();
        ctk_loop::RUN_AGAIN
    }
}
impl Drop for WorkerLoop {
    fn drop(&mut self) {
        #[cfg(target_arch = "wasm32")]
        self.compile_pacer.stop();
        self.exited.store(true, Ordering::Release);
    }
}
struct WorkerThread {
    join: Box<dyn ShellJoin>,
    exited: Arc<AtomicBool>,
    #[cfg(target_arch = "wasm32")]
    _compile_join: Box<dyn ShellJoin>,
}
impl WorkerThread {
    fn is_finished(&self) -> bool { self.exited.load(Ordering::Acquire) }
}
struct PreparationSignal { waker:Arc<dyn LoopWaker>,ready:AtomicBool,notices:AtomicU64 }
impl PreparationSignal {
    fn new(waker: Arc<dyn LoopWaker>) -> Self { Self { waker, ready: AtomicBool::new(false), notices: AtomicU64::new(0) } }
    fn notify(&self) {
        self.notices.fetch_add(1, Ordering::AcqRel);
        if !self.ready.swap(true,Ordering::AcqRel) { self.waker.wake(); }
    }
}
const SERVICE_RESERVE: u32 = 8;
struct CommandInbox {
    commands: mpsc::Receiver<Command>,
    preparation: Arc<PreparationSignal>,
    queued: std::cell::RefCell<VecDeque<Command>>,
    passed_over: Cell<u32>,
}
impl CommandInbox {
    fn new(commands: mpsc::Receiver<Command>, preparation: Arc<PreparationSignal>) -> Self {
        Self { commands, preparation, queued: Default::default(), passed_over: Cell::new(0) }
    }
    fn receive_queued(&self) -> bool {
        let mut queued = self.queued.borrow_mut();
        while queued.len() < STEP_BUDGET as usize {
            match self.commands.try_recv() {
                Ok(Command::Present(newer)) if matches!(queued.back(), Some(Command::Present(_))) =>
                    if let Some(Command::Present(waiting)) = queued.back_mut() && newer.is_some() { *waiting = newer; },
                Ok(command) => queued.push_back(command),
                Err(mpsc::TryRecvError::Empty) => return true,
                Err(mpsc::TryRecvError::Disconnected) => return false,
            }
        }
        true
    }
    fn try_recv(&self) -> Result<Command, mpsc::TryRecvError> {
        let connected = self.receive_queued();
        let mut queued = self.queued.borrow_mut();
        let reserved = self.passed_over.get() >= SERVICE_RESERVE && !queued.is_empty();
        let visible = queued.iter().any(Command::changes_the_picture);
        if !reserved && !visible && self.preparation.ready.swap(false, Ordering::AcqRel) {
            if !queued.is_empty() { self.passed_over.set(self.passed_over.get() + 1); }
            return Ok(Command::PreparationReady);
        }
        let next = if reserved { 0 } else { queued.iter().position(|command| !command.is_derived()).unwrap_or(0) };
        self.passed_over.set(if next == 0 { 0 } else { self.passed_over.get() + 1 });
        queued.remove(next).ok_or(if connected { mpsc::TryRecvError::Empty } else { mpsc::TryRecvError::Disconnected })
    }
    fn frame_due(&self) -> bool {
        self.receive_queued();
        self.queued.borrow().iter().any(|command| matches!(command, Command::Frame(..)))
    }
    fn command_waiting(&self, deferred: &VecDeque<Command>, deferred_open: bool, pending_frames: bool) -> bool {
        self.receive_queued();
        !self.queued.borrow().is_empty()
            || (deferred_open && deferred.front().is_some_and(|command| command.ready_after_frames(pending_frames)))
    }
}
fn submit_ready_frame<R: CanvasRenderer>(
    renderer: &mut R,
    packet: FramePacket<'_>,
    preview: Option<&layer_render::TransformPreview>,
    live_edit_frame: Option<layer_render::LiveEditFrame>,
    ink: InkFrame,
    report: &FrameReport,
) -> std::task::Poll<Result<Option<layer_render::Refusal>, R::Error>> {
    let result = match renderer.submission_turn(packet, preview) {
        layer_render::SubmissionTurn::Ready(ready) => {
            renderer.set_ink(ink);
            renderer.submit_ready(ready, packet).map_err(|error| (None, error))
        }
        layer_render::SubmissionTurn::Held => return std::task::Poll::Pending,
        layer_render::SubmissionTurn::Refused(refusal, error) => Err((Some(refusal), error)),
    };
    report.filter_skips.store(renderer.skipped_filter_previews(), Ordering::Release);
    report.filter_refusals.store(renderer.refused_filter_bakes(), Ordering::Release);
    let fallback_stroke = {
        let op = packet.operation();
        if op.0 != 0 { op } else { live_edit_frame.map_or(layer_core::StrokeId(0), |f| f.attempt) }
    };
    std::task::Poll::Ready(match result {
        Ok(()) => Ok(None),
        Err((refusal, error)) if R::is_memory_refusal(&error) => Ok(Some(refusal.or_else(|| renderer.take_refused_stroke())
            .unwrap_or(layer_render::Refusal { stroke: fallback_stroke, drawn: 0, hits: 0 }))),
        Err((_, error)) => Err(error),
    })
}
fn submit_frame<R: CanvasRenderer>(renderer: &mut R, frame: &mut Frame, report: &FrameReport, candidates: &mut LiveCandidatePresentation)
    -> std::task::Poll<Result<Option<layer_render::Refusal>, R::Error>> {
    loop {
        match submit_ready_frame(renderer, frame.packet(), frame.transform_preview.as_ref(), frame.live_edit_frame, frame.ink, report) {
            std::task::Poll::Ready(Ok(Some(refusal))) => match frame.refuse(report, refusal) {
                std::task::Poll::Ready(true) => {},
                std::task::Poll::Ready(false) => {
                    if frame.live_preview_attempt() == Some(refusal.stroke) { candidates.failed = Some((refusal.stroke, true)); }
                    return std::task::Poll::Ready(Ok(Some(refusal)));
                }
                std::task::Poll::Pending => return std::task::Poll::Pending,
            },
            std::task::Poll::Ready(Ok(None)) => {
                if renderer.has_pending_submission() { frame.pending_rasters.0.clear(); }
                return std::task::Poll::Ready(Ok(None));
            }
            submitted => return submitted,
        }
    }
}
fn admit_frame<T, E>(frame: Option<T>, pending: &mut VecDeque<T>, mut draw: impl FnMut(&mut T) -> Result<bool, E>) -> Result<usize, E> {
    let mut admitted = 0;
    while let Some(frame) = pending.front_mut() {
        if !draw(frame)? { break; }
        pending.pop_front();
        admitted += 1;
    }
    if let Some(mut frame) = frame {
        if pending.is_empty() && draw(&mut frame)? { admitted += 1; }
        else { pending.push_back(frame); }
    }
    Ok(admitted)
}
impl ChromeRequests {
    fn request(&mut self, chrome: ChromePresentation, after_input: u64) {
        let newest = self.latest.as_ref().or(self.first.as_ref());
        if newest.is_some_and(|(_, newest)| newest.revision > chrome.revision) { return; }
        match &mut self.first {
            None => self.first = Some((after_input, chrome)),
            Some((after, current)) if *after == after_input => *current = chrome,
            Some(_) => self.latest = Some((after_input, chrome)),
        }
    }
    fn considered(&mut self, input: u64) { self.considered_input = self.considered_input.max(input); }
    fn take_ready(&mut self) -> Option<ChromePresentation> {
        if self.first.as_ref().is_none_or(|(after, _)| *after > self.considered_input) { return None; }
        let (_, chrome) = self.first.take().unwrap();
        self.first = self.latest.take();
        Some(chrome)
    }
}

fn input_frame_order(order: &mut u64, dabs: usize, terminal: bool) -> u64 {
    if dabs == 0 && !terminal { return 0; }
    *order += 1;
    *order
}

#[cfg(not(target_arch = "wasm32"))]
pub type ArtworkCaptured = Box<dyn FnOnce(Option<wgpu::Texture>) + Send>;
#[cfg(target_arch = "wasm32")]
pub type ArtworkCaptured = Box<dyn FnOnce(Option<wgpu::Texture>)>;
struct ArtworkCaptureReply(Option<ArtworkCaptured>);
impl ArtworkCaptureReply {
    fn send(mut self, texture: Option<wgpu::Texture>) {
        if let Some(done) = self.0.take() {
            done(texture);
        }
    }
}
impl Drop for ArtworkCaptureReply {
    fn drop(&mut self) {
        if let Some(done) = self.0.take() {
            done(None);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
type ProofPublished = Box<dyn FnOnce(Result<(), String>) + Send>;
#[cfg(target_arch = "wasm32")]
type ProofPublished = Box<dyn FnOnce(Result<(), String>)>;
struct ProofReply(Option<ProofPublished>);
impl ProofReply {
    fn send(mut self, result: Result<(), String>) {
        if let Some(published) = self.0.take() { published(result); }
    }
}
impl Drop for ProofReply {
    fn drop(&mut self) {
        if let Some(published) = self.0.take() { published(Err("Proof GPU publication stopped".into())); }
    }
}

#[derive(Default)]
struct BarrierSlot {
    value: std::sync::OnceLock<Result<(), String>>,
    waker: std::sync::Mutex<Option<std::task::Waker>>,
}
impl BarrierSlot {
    fn complete(&self, result: Result<(), String>) {
        let waker = { let mut waker = self.waker.lock().unwrap(); let _ = self.value.set(result); waker.take() };
        if let Some(waker) = waker { waker.wake(); }
    }
}

#[derive(Clone)]
pub struct FrameBarrier(Arc<BarrierSlot>);
struct BarrierRequest { value: Arc<BarrierSlot> }
impl Drop for BarrierRequest {
    fn drop(&mut self) { self.value.complete(Err("GPU worker stopped before capture".into())); }
}
impl FrameBarrier {
    pub async fn resolve(self) -> Result<(), String> {
        std::future::poll_fn(|context| {
            let mut waker = self.0.waker.lock().unwrap();
            if let Some(result) = self.0.value.get() { std::task::Poll::Ready(result.clone()) }
            else { *waker = Some(context.waker().clone()); std::task::Poll::Pending }
        }).await
    }
}
impl RenderWorker {
    pub fn take_cancelled_thumbnail(&mut self) -> Option<u64> { self.cancelled_thumbnails.pop_front() }
    pub fn await_frames(&self) -> Result<FrameBarrier, String> {
        if self.retirement.is_some() {
            return Ok(FrameBarrier(self.report.final_barrier.clone()));
        }
        let value = Arc::new(BarrierSlot::default());
        if self.failure.get().is_some() {
            value.complete(Ok(()));
        } else {
            self.send(Command::FrameBarrier(BarrierRequest { value: value.clone() })).map_err(error)?;
        }
        Ok(FrameBarrier(value))
    }
}

#[derive(Clone, Default)]
struct Overlays {
    selection: Option<layer_core::Selection>,
    selection_overlay: Option<layer_render::SelectionOverlay>,
    crop: Option<layer_render::CropOverlay>,
    paper: Option<layer_render::PaperOverlay>,
    paper_generation: u64,
    vector_preview: Option<layer_render::VectorPreview>,
    vector_motion: Option<layer_render::VectorMotion>,
    vector_motion_paths: Option<Arc<[layer_core::authored::vector::PathItem]>>,
    edited_layer: Option<layer_render::EditedLayer>,
    vector_selection: Option<layer_core::authored::VectorItemSelection>,
    working_layer: Option<OccurrenceHandle>,
    clipping: [bool; 2],
}

struct Frame {
    overlays: Arc<Overlays>,
    time_seconds: f32,
    view: ViewState,
    extent: [u32; 2],
    scene: Arc<SceneSnapshot>,
    inspect_mask: Option<OccurrenceHandle>,
    transform_preview: Option<layer_render::TransformPreview>,
    fill_preview: Option<layer_render::FillPreview>,
    fill_reveal: Option<layer_render::FillReveal>,
    canvas_transition: layer_render::CanvasFade,
    live_edit_frame: Option<layer_render::LiveEditFrame>,
    scene_preview_active: bool,
    selection_overlays: Arc<layer_core::authored::SelectionOverlays>,
    dabs: Arc<[Dab]>,
    batches: Vec<DabBatch>,
    restore_rasters: Vec<(SourceTarget, layer_core::raster::RasterRevision)>,
    stamp_publication: Option<(SourceTarget, layer_core::raster::RasterRevision)>,
    reset: bool,
    input_order: u64,
    composite: bool,
    commit_rasters: bool,
    blend_space: layer_core::BlendSpace,
    present: bool,
    chrome: ChromePresentation,
    aim: FrameAim,
    // Every queued producer must resolve its immutable roots, even on failure.
    pending_rasters: PendingRasters,
    memory_refusals: u64,
    held: layer_render_wgpu::HeadHold,
    ink: InkFrame,
    draw: u64,
    #[cfg(any(test, feature = "bench"))]
    queued_ns: u64,
}
#[derive(Default)]
struct PendingRasters(Vec<(layer_core::raster::RasterRevision, layer_core::StrokeId)>);
impl Drop for PendingRasters {
    fn drop(&mut self) {
        for (raster, _) in self.0.drain(..).filter(|(raster, _)| raster.try_data().is_none()) {
            let _ = raster.fail(layer_core::raster::RasterFailure::Stopped("GPU worker stopped before raster capture".into()));
        }
    }
}
impl PendingRasters {
    fn fail(&mut self, cause: &str, owned: impl Fn(layer_core::StrokeId) -> bool) {
        for (raster, _) in self.0.extract_if(.., |(_, owner)| owned(*owner)).filter(|(raster, _)| raster.try_data().is_none()) {
            let _ = raster.publish(Err(cause.into()));
        }
    }
    fn take(
        &mut self,
        carried: &mut Self,
        scene: layer_core::SceneView<'_>,
        stamp_publication: Option<&(SourceTarget, layer_core::raster::RasterRevision)>,
    ) {
        if carried.0.is_empty() { return; }
        let mut pending = frame_rasters(scene);
        if let Some((target, rev)) = stamp_publication
            && rev.try_data().is_none()
        {
            pending.push((*target, rev.clone()));
        }
        self.0.extend(carried.0.extract_if(.., |(raster, _)| pending.iter().any(|(_, held)| held == raster)));
    }
}
fn frame_rasters(scene: layer_core::SceneView<'_>) -> Vec<(SourceTarget, layer_core::raster::RasterRevision)> {
    let outer = scene.targets().filter_map(|target| Some((target, scene.raster(target)?.clone())));
    outer.chain(layer_render_wgpu::pending_rasters(scene)).filter(|(_, raster)| raster.try_data().is_none()).collect()
}
impl Frame {
    fn withdraw_stroke_dabs(&mut self, stroke: layer_core::StrokeId, drew: bool) -> bool {
        if !self.batches.iter().any(|b| b.stroke_id == stroke) {
            return false;
        }
        let mut dabs = self.dabs.to_vec();
        let withdrew = layer_render::withdraw_stroke(&mut self.batches, &mut dabs, stroke, drew);
        if withdrew {
            self.dabs = Arc::from(dabs);
            let InkFrame { mark, canvas_update, final_stroke } = self.ink;
            let painted = mark.is_some_and(|mark| mark.stroke != stroke);
            self.ink = InkFrame {
                mark: mark.filter(|_| painted),
                canvas_update: canvas_update && painted,
                final_stroke: final_stroke.filter(|settled| *settled != stroke),
            };
        }
        withdrew
    }
    fn live_preview_attempt(&self) -> Option<layer_core::StrokeId> {
        self.live_edit_frame
            .filter(|live| matches!(live.mode, layer_render::LiveEditFrameMode::Preview | layer_render::LiveEditFrameMode::IntentionalEmpty))
            .map(|live| live.attempt)
    }
    fn withdraw_refused(&mut self, report: &FrameReport, failed: Option<(layer_core::StrokeId, bool)>) -> bool {
        let repeat = !self.batches.iter().any(|b| b.kind == layer_render::DabBatchKind::Preview);
        let failed = |a| failed.is_some_and(|(failed, whole)| failed == a && (whole || repeat));
        if self.live_preview_attempt().is_some_and(|a| a.0 <= report.invalidated_live_attempt.load(Ordering::Acquire) || failed(a)) {
            self.batches.clear();
            self.dabs = Arc::from([]);
            self.restore_rasters.clear();
            self.live_edit_frame = None;
            self.ink = InkFrame::default();
            return true;
        }
        let mut refusals = report.refusals.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        refusals.retain(|refusal| refusal.number > self.memory_refusals);
        let mut withdrew = false;
        for refusal in refusals.iter_mut().filter(|refusal| refusal.stroke.0 != 0 || refusal.steps) {
            withdrew |= self.withdraw_stroke_dabs(refusal.stroke, refusal.drawn != 0);
            refusal.steps &= !self.commit_rasters;
        }
        let abandoned = withdrew && self.batches.is_empty();
        if abandoned {
            self.pending_rasters.fail("Not enough memory to submit the raster edit", |owner| owner.0 != 0 && refusals.iter().any(|refusal| refusal.stroke == owner));
        }
        abandoned
    }
    fn refuse(&mut self, report: &FrameReport, refusal: layer_render::Refusal) -> std::task::Poll<bool> {
        let trimmed = self.withdraw_stroke_dabs(refusal.stroke, refusal.drawn != 0);
        if !trimmed && refusal.drawn != 0 && !self.batches.is_empty() { return std::task::Poll::Pending; }
        let retries = trimmed && !self.batches.is_empty();
        if !retries {
            self.pending_rasters.fail("Not enough memory to submit the raster edit", |owner| owner == refusal.stroke);
        }
        report.refuse(Refusal { number: 0, stroke: refusal.stroke, drawn: refusal.drawn, hits: refusal.hits, steps: !self.commit_rasters });
        std::task::Poll::Ready(retries)
    }
    fn waits_for_raster(&self) -> bool {
        self.scene.view().targets().any(|t| self.scene.view().raster(t).is_some_and(|r| r.try_data().is_none()))
            || self.stamp_publication.as_ref().is_some_and(|(_, r)| r.try_data().is_none())
    }
    fn packet(&self) -> FramePacket<'_> {
        FramePacket {
            commit_rasters: self.commit_rasters,
            time_seconds: self.time_seconds,
            view: self.view,
            document_extent: self.extent,
            scene: self.scene.view(),
            inspect_mask: self.inspect_mask,
            selection_overlays: Some(&self.selection_overlays),
            dabs: &self.dabs,
            dab_batches: &self.batches,
            restore_rasters: &self.restore_rasters,
            stamp_publication: self.stamp_publication.as_ref().map(|(target, revision)| (*target, revision)),
            reset_layers: self.reset,
            composite_all: self.composite,
            blend_space: self.blend_space,
        }
    }
}

#[derive(Clone)]
struct Presentation {
    view: ViewState,
    geometry: Geometry,
    cursor: Vec<CursorSegment>,
    picker: Option<layer_render::ColorPickerOverlay>,
}
impl Presentation {
    fn matches(&self, view: ViewState, geometry: Geometry, cursor: &[CursorSegment], picker: Option<layer_render::ColorPickerOverlay>) -> bool {
        self.view == view && self.geometry == geometry && self.cursor.as_slice() == cursor && self.picker == picker
    }
}
fn presentation_needed(view: Option<ViewState>, changed: bool, scene: impl FnOnce(ViewState) -> bool) -> bool {
    view.is_some_and(|view| changed || scene(view))
}

fn frame_requests_ink(dabs: &[Dab], previous: Option<&Overlays>, next: &Overlays) -> bool {
    !dabs.is_empty()
        || next.vector_preview.as_ref().is_some_and(|preview| {
            previous
                .and_then(|current| current.vector_preview.as_ref())
                .map(|current| current.revision)
                != Some(preview.revision)
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InkReadiness {
    Hidden,
    Settling,
    Navigating,
    Inking,
}

struct SurfacePresentation {
    navigation_mode: wgpu::PresentMode,
    navigation_usage: wgpu::TextureUsages,
    ink_shared: bool,
    readiness: InkReadiness,
    inked_at: Option<web_time::Instant>,
}

impl SurfacePresentation {
    fn new(navigation_mode: wgpu::PresentMode, navigation_usage: wgpu::TextureUsages, ink_shared: bool) -> Self {
        Self { navigation_mode, navigation_usage, ink_shared, readiness: InkReadiness::Settling, inked_at: None }
    }

    fn request_ink(&mut self, now: web_time::Instant) {
        self.readiness = InkReadiness::Inking;
        self.inked_at = Some(now);
    }

    fn redraw_ui(&mut self, now: web_time::Instant, brush_over_canvas: bool) {
        let pause = if brush_over_canvas { INK_PAUSE } else { INK_SETTLE };
        if self.readiness == InkReadiness::Inking && self.inked_at.is_none_or(|inked| now.saturating_duration_since(inked) >= pause) {
            self.readiness = InkReadiness::Settling;
        }
    }

    fn settling(&self) -> bool {
        self.ink_shared && self.readiness == InkReadiness::Settling
    }

    fn settle(&mut self) {
        if self.readiness == InkReadiness::Settling {
            self.readiness = InkReadiness::Inking;
        }
    }

    fn mode(&mut self, presented: Option<ViewState>, view: ViewState, canvas_shown: bool, geometry_changed: bool) -> wgpu::PresentMode {
        self.readiness = match self.readiness {
            _ if !canvas_shown => InkReadiness::Hidden,
            InkReadiness::Hidden => InkReadiness::Settling,
            InkReadiness::Inking if geometry_changed || presented.is_some_and(|presented| presented != view) => InkReadiness::Navigating,
            readiness => readiness,
        };
        self.current()
    }

    fn ui_mode(&mut self, canvas_shown: bool) -> wgpu::PresentMode {
        self.readiness = if canvas_shown { InkReadiness::Settling } else { InkReadiness::Hidden };
        self.current()
    }

    fn current(&self) -> wgpu::PresentMode {
        if self.ink_shared && self.readiness == InkReadiness::Inking {
            wgpu::PresentMode::SharedDemandRefresh
        } else {
            self.navigation_mode
        }
    }
}

fn drop_transition_off_thread(native: NativeTransition) {
    ctk_loop::run_detached("capy-transition-drop", move || drop(native));
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CanvasSwitchIntent {
    #[default]
    SameDocument,
    TabSwitch,
    SurfaceOnly,
}

impl CanvasSwitchIntent {
    pub fn captures_held(self) -> bool {
        !matches!(self, Self::SurfaceOnly)
    }
}

#[derive(Clone, Default)]
pub struct CanvasTransition {
    state: Arc<std::sync::Mutex<TransitionState>>,
    extent: [u32; 2],
    intent: CanvasSwitchIntent,
    reduced_motion: bool,
}
#[derive(Default)]
struct TransitionState {
    ready: bool,
    value: Option<NativeTransition>,
    wake: Option<ChannelSender<Command>>,
    forward: Option<TransitionReply>,
}
impl Drop for TransitionState {
    fn drop(&mut self) {
        if let Some(native) = self.value.take() { drop_transition_off_thread(native); }
    }
}
enum WorkerSurface {
    Surface(crate::surface::NativeSurface),
    Offscreen {
        format: wgpu::TextureFormat,
        texture: Option<wgpu::Texture>,
    },
}

enum AcquiredCanvasTarget {
    Surface(wgpu::SurfaceTexture),
    Offscreen(wgpu::Texture),
}

impl AcquiredCanvasTarget {
    fn texture(&self) -> &wgpu::Texture {
        match self {
            Self::Surface(surface_texture) => &surface_texture.texture,
            Self::Offscreen(texture) => texture,
        }
    }
}

struct NativeTransition {
    surface: WorkerSurface,
    instance: wgpu::Instance,
    child: Box<dyn CanvasSurface>,
    held: Option<layer_render_wgpu::HeldCanvas>,
    intent: CanvasSwitchIntent,
    parents: Vec<ParentRelease>,
    presented_serial: Option<u64>,
}
#[derive(Default)]
struct ParentReleased {
    done: AtomicBool,
    waker: std::sync::Mutex<Option<std::task::Waker>>,
    on_release: std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>>,
}
impl ParentReleased {
    #[cfg(test)]
    async fn wait(&self) {
        std::future::poll_fn(|context| {
            let mut waker = self.waker.lock().unwrap();
            if self.done.load(Ordering::Acquire) { std::task::Poll::Ready(()) }
            else { *waker = Some(context.waker().clone()); std::task::Poll::Pending }
        }).await
    }
}
struct ParentRelease(Arc<ParentReleased>);
impl Drop for ParentRelease {
    fn drop(&mut self) {
        let (waker, on_release) = {
            let mut waker = self.0.waker.lock().unwrap();
            let mut on_release = self.0.on_release.lock().unwrap();
            self.0.done.store(true, Ordering::Release);
            (waker.take(), on_release.take())
        };
        if let Some(waker) = waker { waker.wake(); }
        if let Some(on_release) = on_release { on_release(); }
    }
}
struct TransitionReply(CanvasTransition, Option<ParentRelease>);
impl CanvasTransition {
    pub fn new(extent: [u32; 2]) -> Self {
        Self::with_intent(extent, CanvasSwitchIntent::SameDocument)
    }
    pub fn with_intent(extent: [u32; 2], intent: CanvasSwitchIntent) -> Self {
        Self { extent, intent, ..Default::default() }
    }
    pub fn with_reduced_motion(mut self, reduced: bool) -> Self {
        self.reduced_motion = reduced;
        self
    }
    pub fn intent(&self) -> CanvasSwitchIntent { self.intent }
    pub fn reduced_motion(&self) -> bool { self.reduced_motion }
    fn listen(&self, commands: ChannelSender<Command>) {
        let mut state = self.state.lock().unwrap();
        if state.ready { let _ = commands.send(Command::Wake); }
        else { state.wake = Some(commands); }
    }
    fn take(&self) -> Option<Option<NativeTransition>> {
        let mut state = self.state.try_lock().ok()?;
        state.ready.then(|| self.take_value(&mut state))
    }
    fn take_value(&self, state: &mut TransitionState) -> Option<NativeTransition> {
        state.value.take()
    }
}
impl TransitionReply {
    fn finish(mut self, value: Option<NativeTransition>) { self.publish(value); }
    fn publish(&mut self, mut value: Option<NativeTransition>) {
        let mut state = self.0.state.lock().unwrap();
        if state.ready { return; }
        if let Some(native) = &mut value && let Some(parent) = self.1.take() { native.parents.push(parent); }
        if let Some(native) = value.as_mut() {
            native.intent = self.0.intent;
            if !self.0.intent.captures_held()
                && let Some(held) = native.held.take()
            {
                ctk_loop::run_detached("capy-transition-drop", move || drop(held));
            }
        }
        state.ready = true;
        if let Some(forward) = state.forward.take() { drop(state); forward.finish(value); return; }
        state.value = value;
        if let Some(wake) = state.wake.take() { let _ = wake.send(Command::Wake); }
    }
}
impl Drop for TransitionReply {
    fn drop(&mut self) { self.publish(None); }
}

enum Command {
    LaunchFrame(Option<LaunchRequest>),
    FrameBarrier(BarrierRequest),
    CaptureArtwork(ArtworkCaptureReply),
    CanvasTransition(layer_render::CanvasFade),
    ReducedMotion(bool),
    Hidden(bool),
    Proof(Option<Arc<layer_color::ProofLut>>, bool, bool, ProofReply),
    HdrView(Option<layer_core::color::hdr::SdrRendition>, bool),
    PrepareColor(Box<color::Request>),
    AdoptColor(u64),
    DiscardColor(u64, mpsc::Sender<()>),
    MovingLayer(Option<OccurrenceHandle>),
    MovingPixels(Vec<(SourceTarget, layer_core::Selection)>),
    Retouch(Option<layer_render::RetouchPreparation>),
    Liquify(Vec<SourceTarget>),
    DiscardWash(SourceTarget),
    CancelActiveStamp(SourceTarget, layer_core::StrokeId),
    EndWash(SourceTarget, layer_core::raster::RasterIdentity),
    DisplayRate(u32),
    WatercolorEvaporation(f32),
    Regions(Option<layer_render::RegionPreparation>),
    OutlineMap(u64, Option<layer_render::OutlineMapWish>),
    Look(u64, Option<layer_render::LookRequest>),
    LoadObjectWeights(Arc<[u8]>),
    WarmLooks,
    StampDisplay(layer_render::StampDisplay),
    RetireStrokeSources,
    Startup(
        u64,
        Box<(layer_core::Document, layer_core::BrushSnapshot, bool)>,
    ),
    RequireLiveColors(u64),
    FinishStartupCatalog,
    PrepareContext(Box<(layer_core::Document, layer_core::BrushSnapshot, layer_render::PreparationContext)>),
    SelectionPaint(u64, layer_render::SelectionPaint),
    CancelSelectionPaint(u64),
    QuickMaskThumbnail(Option<layer_core::Selection>),
    Region(u64, layer_render::RegionTask),
    CancelRegion(u64),
    EffectValidation(layer_render::EffectValidationRequest),
    Telemetry(bool),
    Thumbnail(u64, layer_render::ThumbnailTarget),
    BrushStamp(u64, layer_render::BrushStampRequest),
    CancelBrushStamp,
    BrushStampMoving(bool),
    Analysis(layer_core::ArtworkQuery, mpsc::Sender<Result<layer_render_wgpu::effect_analysis::Job, String>>),
    AcceptAnalysis(layer_render_wgpu::effect_analysis::Candidate),
    RetainAnalyses(Vec<OccurrenceHandle>),
    Snapshot(layer_render::SnapshotRequest, SnapshotReply),
    ColorSample(layer_render::ColorSampleRequest),
    Navigator(Option<NavigatorTarget>),
    Frame(Box<Frame>, Option<Presentation>),
    Wake,
    PreparationReady,
    Present(Option<Presentation>),
    Asset(AssetId, layer_core::ProjectAsset),
    RawAsset {
        id: AssetId,
        width: u32,
        height: u32,
        stride: u32,
        format: layer_render::PixelFormat,
        bytes: Vec<u8>,
    },
    Release(AssetId),
    Capture(crate::display_color::ViewColor, ReadbackReply),
    Stop,
    Park(TransitionReply),
    #[cfg(any(test, feature = "test-support"))]
    PendingDependency(mpsc::Sender<(usize, bool)>),
}
impl Command {
    fn ready_after_frames(&self, pending: bool) -> bool { !pending || !matches!(self, Self::LaunchFrame(Some(_))) }
    fn is_derived(&self) -> bool {
        matches!(self, Self::Thumbnail(..) | Self::QuickMaskThumbnail(_) | Self::BrushStamp(..) | Self::CancelBrushStamp | Self::BrushStampMoving(_) | Self::EffectValidation(_) | Self::Navigator(_))
    }
    fn changes_the_picture(&self) -> bool { matches!(self, Self::Present(_) | Self::StampDisplay(_)) }
    fn waits_behind_a_held_frame(&self) -> bool {
        !matches!(self, Self::Stop | Self::Park(_) | Self::CanvasTransition(_) | Self::ReducedMotion(_) | Self::Hidden(_) | Self::Wake | Self::PreparationReady | Self::StampDisplay(_) | Self::RequireLiveColors(_))
    }
    fn presentation(&self) -> Option<&Presentation> {
        match self {
            Self::Frame(_, presentation) | Self::Present(presentation) => presentation.as_ref(),
            _ => None,
        }
    }
    fn take_presentation(&mut self) -> Option<Presentation> {
        match self {
            Self::Frame(_, presentation) | Self::Present(presentation) => presentation.take(),
            _ => None,
        }
    }
}
#[derive(Default)]
struct LiveCandidateSlot {
    pending: Option<(layer_core::StrokeId, u64)>,
    last_presented: u64,
    presented: u64,
}

impl LiveCandidateSlot {
    fn credit(&mut self) -> Option<u64> {
        let (_, candidate) = self.pending.take().filter(|&(_, c)| c != 0 && c != self.last_presented)?;
        self.last_presented = candidate;
        self.presented = self.presented.saturating_add(1);
        Some(self.presented)
    }
}

#[derive(Default)]
struct LiveCandidatePresentation {
    nonempty: LiveCandidateSlot,
    empty: LiveCandidateSlot,
    invalidated: u64,
    failed: Option<(layer_core::StrokeId, bool)>,
}

impl LiveCandidatePresentation {
    fn note_invalidated(&mut self, attempt_id: u64) {
        self.invalidated = self.invalidated.max(attempt_id);
        self.nonempty.pending.take_if(|(a, _)| a.0 <= self.invalidated);
        self.empty.pending.take_if(|(a, _)| a.0 <= self.invalidated);
    }

    fn note_submitted_frame(&mut self, frame: Option<layer_render::LiveEditFrame>) {
        if !matches!(frame.map(|l| l.mode), Some(layer_render::LiveEditFrameMode::Preview | layer_render::LiveEditFrameMode::IntentionalEmpty)) {
            (self.nonempty.pending, self.empty.pending) = (None, None);
        }
    }

    fn note_outcome(&mut self, outcome: &layer_render::LiveEditOutcome) {
        use layer_render::LiveEditOutcomeKind::{IntentionalEmpty, Refused, Rendered};
        let key = (outcome.receipt.attempt, outcome.receipt.candidate);
        match outcome.kind {
            Rendered if key.0.0 > self.invalidated => (self.nonempty.pending, self.empty.pending) = (Some(key), None),
            IntentionalEmpty if key.0.0 > self.invalidated => (self.empty.pending, self.nonempty.pending) = (Some(key), None),
            Refused if self.nonempty.pending == Some(key) => self.nonempty.pending = None,
            _ => {}
        }
    }

    fn on_present(&mut self, presented: bool) -> (Option<u64>, Option<u64>) {
        if !presented { return (None, None); }
        (self.nonempty.credit(), self.empty.credit())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PresentedReceipt {
    pub document: (u64, layer_core::PortableId),
    pub complete: bool,
}

#[derive(Default)]
struct FrameReport {
    fill_preview:std::sync::RwLock<Option<(u64,u64)>>,
    final_barrier: Arc<BarrierSlot>,
    pending_work: AtomicBool,
    due: std::sync::Mutex<Option<web_time::Instant>>,
    settling: AtomicBool,
    owner_parked: AtomicBool,
    settled: AtomicBool,
    retouch_miss: std::sync::atomic::AtomicU64,
    memory_refusals: std::sync::atomic::AtomicU64,
    refusals: std::sync::Mutex<Vec<Refusal>>,
    filter_skips: std::sync::atomic::AtomicU64,
    filter_refusals: std::sync::atomic::AtomicU64,
    paper_drawn: std::sync::atomic::AtomicU64,
    showing_drawing: AtomicBool,
    presented_receipt: std::sync::Mutex<Option<PresentedReceipt>>,
    glass_ready: AtomicBool,
    presenter_generation: AtomicU64,
    showing_navigator: AtomicBool,
    region_cache_prepared: AtomicBool,
    compiling_shaders: AtomicBool,
    sent: AtomicU64,
    handled: AtomicU64,
    wet: std::sync::Mutex<layer_render::WetStatus>,
    paint_timing: std::sync::Mutex<Option<(u64, f64, bool)>>,
    live_edit_outcomes: std::sync::Mutex<VecDeque<layer_render::LiveEditOutcome>>,
    has_live_edit_outcomes: AtomicBool,
    invalidated_live_attempt: AtomicU64,
    yield_cutoff: Arc<AtomicU64>,
}
#[derive(Clone, Copy)]
struct Refusal { number: u64, stroke: layer_core::StrokeId, drawn: u64, hits: u64, steps: bool }
impl FrameReport {
    fn presented_receipt(&self) -> Option<PresentedReceipt> { *self.presented_receipt.lock().unwrap_or_else(std::sync::PoisonError::into_inner) }
    fn set_presented_receipt(&self, next: Option<PresentedReceipt>) -> bool {
        let mut slot = self.presented_receipt.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        (*slot != next).then(|| *slot = next).is_some()
    }
    fn send(&self, commands: &ChannelSender<Command>, command: Command) -> Result<(), BackendError> {
        commands.send_noted(command, || { self.sent.fetch_add(1, Ordering::AcqRel); }).map_err(|_| BackendError("GPU worker stopped"))
    }

    fn refuse(&self, refusal: Refusal) {
        let mut refusals = self.refusals.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let number = self.memory_refusals.load(Ordering::Acquire) + 1;
        refusals.push(Refusal { number, ..refusal });
        self.memory_refusals.store(number, Ordering::Release);
    }

    fn take_live_edit_outcome(&self) -> Option<layer_render::LiveEditOutcome> {
        if !self.has_live_edit_outcomes.load(Ordering::Acquire) {
            return None;
        }
        let mut queue = self
            .live_edit_outcomes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let outcome = queue.pop_front();
        if queue.is_empty() {
            self.has_live_edit_outcomes.store(false, Ordering::Release);
        }
        outcome
    }

    fn push_live_edit_outcomes(
        &self,
        candidates: &mut LiveCandidatePresentation,
        outcomes: impl IntoIterator<Item = layer_render::LiveEditOutcome>,
        commit_rasters: bool,
    ) -> bool {
        let invalidated = self.invalidated_live_attempt.load(Ordering::Acquire);
        candidates.note_invalidated(invalidated);
        let mut pushed = false;
        for live_outcome in outcomes {
            let attempt = live_outcome.receipt.attempt;
            if attempt.0 <= invalidated { continue; }
            candidates.note_outcome(&live_outcome);
            if !live_outcome.drawn() {
                candidates.failed = Some((attempt, !commit_rasters));
            } else {
                candidates.failed.take_if(|(failed, _)| *failed == attempt);
            }
            self.live_edit_outcomes.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push_back(live_outcome);
            self.has_live_edit_outcomes.store(true, Ordering::Release);
            pushed = true;
        }
        pushed
    }
}
enum Reply {
    LaunchPresented(LaunchRequest),
    ColorAdopted(u64, HashMap<AssetId, BrushSource>, layer_render_wgpu::snapshot::SnapshotGpu, Option<layer_render_wgpu::ShaderActivity>),
    Initialized(crate::display_color::ViewColor, HashMap<AssetId, BrushSource>, layer_render_wgpu::snapshot::SnapshotGpu, Option<layer_render_wgpu::ShaderActivity>),
    Startup(u64, layer_render_wgpu::StartupProgress),
    SnapLoading(Option<(u16, u16)>),
    BrushSources(Vec<BrushSourceDelta>),
    Region(u64, Result<layer_render::RegionOutput, String>),
    OutlineMap(u64, layer_render::OutlineMap),
    Look(u64, layer_render::Look),
    SelectionPaintAck(u64, Result<bool, String>),
    SelectionPaint(u64, Result<layer_render::SelectionPaintResult, String>),
    EffectValidation(layer_render::EffectValidationResult),
    Thumbnail(ReadbackImage),
    BrushStamp(Result<ReadbackImage, String>),
    ThumbnailCancelled(u64),
    ColorSample(Result<layer_render::ColorSample, String>),
    ObjectWeightsFailed,
    DisplayHeadroom(f32),
    Screen(layer_color::screen::ScreenColor),
    Error(String),
}

const MEMORY_REFUSED: BackendError = BackendError("Not enough memory to finish this edit");
const WORKER_UNAVAILABLE: BackendError = BackendError("Selection worker unavailable");
fn thumbnail_error_stops_worker(
    failure: &layer_render_wgpu::GpuRasterError,
    device_lost: bool,
) -> bool {
    WgpuRasterizer::is_renderer_unavailable(failure) || device_lost
}
fn selection_reply_error(err: <WgpuRasterizer as CanvasRenderer>::Error) -> String {
    if WgpuRasterizer::is_memory_refusal(&err) {
        MEMORY_REFUSED.0.into()
    } else if WgpuRasterizer::is_renderer_unavailable(&err) {
        WORKER_UNAVAILABLE.0.into()
    } else {
        error(err)
    }
}
pub const SCREEN_CHECK_DELAY: Duration = Duration::from_millis(250);

#[cfg(any(test, feature = "test-support"))]
static NEXT_STARTUP_PAUSE: std::sync::Mutex<Option<Arc<AtomicBool>>> = std::sync::Mutex::new(None);

enum WorkerJob<T> { Preparing(mpsc::Receiver<Result<T, String>>), Running(T) }
impl<T> WorkerJob<T> {
    fn ready(&mut self) -> Result<Option<&mut T>, BackendError> {
        if let Self::Preparing(receiver) = self {
            match receiver.try_recv() {
                Ok(Ok(job)) => *self = Self::Running(job),
                Err(mpsc::TryRecvError::Empty) => return Ok(None),
                _ => return Err(BackendError("Could not start the operation")),
            }
        }
        let Self::Running(job) = self else { unreachable!() }; Ok(Some(job))
    }
}
#[derive(Default)]
struct WorkerSlots {
    navigator: NavigatorSlot,
    report: Arc<FrameReport>,
    probe: Arc<std::sync::Mutex<Option<SurfaceProbeInfo>>>,
}

/// Two in-flight paint frames, including the frame being presented. GTK never
/// waits on a worker lock, Vulkan acquire, or a GPU completion fence.
pub struct RenderWorker {
    platform: CanvasPlatform,
    parent: Option<Box<dyn std::any::Any>>,
    wake: Arc<dyn WakeHost>,
    navigator: NavigatorSlot,
    navigator_sent: Option<NavigatorTarget>,
    probe_info: Arc<std::sync::Mutex<Option<SurfaceProbeInfo>>>,
    ink: InkFrame,
    transition: Option<CanvasTransition>,
    retirement: Option<crate::retirement::Retirement>,
    overlays: Arc<Overlays>,
    snapshot_job: Option<WorkerJob<layer_render_wgpu::snapshot::SnapshotJob>>,
    analysis_job: Option<WorkerJob<layer_render_wgpu::effect_analysis::Job>>,
    analysis_candidate: Option<layer_render_wgpu::effect_analysis::Candidate>,
    shader_activity: Option<layer_render_wgpu::ShaderActivity>,
    #[cfg(any(test, feature = "test-support"))]
    reported_shader_idle: AtomicUsize,
    #[cfg(any(test, feature = "test-support"))]
    startup_pause: Option<Arc<AtomicBool>>,
    pub proof_owner: u64,
    hdr_view: Option<(Option<layer_core::color::hdr::SdrRendition>, bool)>,
    transform_preview: Option<layer_render::TransformPreview>,
    fill_preview: Option<layer_render::FillPreview>,
    fill_reveal: Option<layer_render::FillReveal>,
    canvas_transition: layer_render::CanvasFade,
    canvas_transition_dirty: bool,
    reduced_motion: bool,
    moving_layer: Option<OccurrenceHandle>,
    moving_pixels: Vec<(SourceTarget, layer_core::Selection)>,
    initialized: bool,
    pub display_headroom: f32,
    pub screen_color: layer_color::screen::ScreenColor,
    snapshot_gpu: Option<layer_render_wgpu::snapshot::SnapshotGpu>,
    pub view_color: crate::display_color::ViewColor,
    first_frame_sent: bool,
    sent: Option<FrameAim>,
    draws: u64,
    submit_refused: AtomicBool,
    launch_requested: Option<LaunchRequest>,
    launch_presented: Vec<LaunchRequest>,
    selection_overlays: Arc<layer_core::authored::SelectionOverlays>,
    settling_roots: Vec<layer_core::raster::RasterRevision>,
    last_stamp_display: layer_render::StampDisplay,
    live_edit_frame: Option<layer_render::LiveEditFrame>,
    scene_preview_active: bool,
    shared_dabs: Option<Arc<[Dab]>>,
    guarded_rasters: Vec<(layer_core::raster::RasterRevision, layer_core::StrokeId)>,
    settling_view: Option<Presentation>,
    view_sent: bool,
    memory_refusals: u64,
    pub startup: layer_render_wgpu::StartupProgress,
    live_colors_requested: Option<u64>,
    snap_loading: Option<(u16, u16)>,
    startup_generation: u64,
    startup_key: Option<(layer_render_wgpu::ShaderDocument, layer_render_wgpu::ShaderBrushKey, bool)>,
    region: Option<Result<layer_render::RegionOutput, String>>,
    region_pending: bool,
    region_generation: u64,
    selection_generation: u64,
    selection_update_pending: bool,
    selection_ack: Option<Result<bool, String>>,
    selection_paint: Option<Result<layer_render::SelectionPaintResult, String>>,
    quick_thumbnail: Option<layer_core::Selection>,
    pub clock: Arc<FrameClock>,
    telemetry: Arc<std::sync::Mutex<layer_render::RendererTelemetry>>,
    observed_telemetry: std::cell::RefCell<layer_render::RendererTelemetry>,
    telemetry_enabled: bool,
    commands: ChannelSender<Command>,
    chrome_updates: mpsc::Sender<ChromeUpdate>,
    chrome_sent: Option<u64>,
    initial_chrome_granted: bool,
    input_order: u64,
    replies: mpsc::Receiver<Reply>,
    failure: Arc<std::sync::OnceLock<String>>,
    in_flight: Arc<AtomicUsize>,
    hidden: bool,
    report: Arc<FrameReport>,
    retouch: Option<layer_render::RetouchPreparation>,
    liquify: Vec<SourceTarget>,
    regions:Option<layer_render::RegionPreparation>,
    outline_map_generation: u64,
    outline_map_wish: Option<layer_render::OutlineMapWish>,
    outline_map: Option<layer_render::OutlineMap>,
    look_generation: u64,
    look_request_id: Option<u64>,
    looks_warm: bool,
    looks: VecDeque<layer_render::Look>,
    object_weights_sent: bool,
    object_weights_failed: bool,
    thread: Option<WorkerThread>,
    color: layer_core::color::DocumentColor,
    next_color_request: u64,
    pending_color: Option<color::Pending>,
    awaiting_color_adoption: Option<u64>,
    brush_sources: HashMap<AssetId, BrushSource>,
    thumbnails: VecDeque<ReadbackImage>,
    brush_stamps: VecDeque<Result<ReadbackImage, String>>,
    cancelled_thumbnails: VecDeque<u64>,
    color_sample: Option<Result<layer_render::ColorSample, String>>,
    color_sample_pending: bool,
    effect_validation_pending: bool,
    effect_validation: Option<layer_render::EffectValidationResult>,
    pub geometry: Option<Geometry>,
    pub present_frames: bool,
    view_only: bool,
    pub surround: [f32; 4],
    pub picker: Option<layer_render::ColorPickerOverlay>,
    pub cursor: Vec<CursorSegment>,
    pub overviews: Vec<layer_render_wgpu::OverviewPlacement>,
    pub backdrops: Vec<layer_render_wgpu::BackdropRegion>,
    pub backdrop_style: layer_render_wgpu::BackdropBlurStyle,
    pub backdrop_hold: bool,
    pub chrome: u64,
    presented_chrome: Arc<ChromeStatus>,
    aim: FrameAim,
    #[cfg(any(test, feature = "test-support"))]
    pub stats: Arc<std::sync::Mutex<crate::timing::Stats>>,
}
impl RenderWorker {
    pub fn navigator_handle(&self) -> NavigatorSlot { self.navigator.clone() }
    pub fn navigator_target(&self) -> Option<NavigatorTarget> { self.navigator_sent }
    pub fn set_navigator(&mut self, target: Option<NavigatorTarget>) -> Result<(), BackendError> {
        if self.navigator_sent == target { return Ok(()); }
        self.navigator_sent = target;
        self.send(Command::Navigator(target))
    }
    pub fn capture_artwork(&self, on_done: ArtworkCaptured) {
        let _ = self.send(Command::CaptureArtwork(ArtworkCaptureReply(Some(on_done))));
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_test_surface_extent(&self, extent: [u32; 2]) {
        if let Ok(mut slot) = self.probe_info.lock() {
            *slot = Some(SurfaceProbeInfo {
                backend: "Test".into(),
                adapter: "Test".into(),
                format: "Rgba8UnormSrgb".into(),
                present_mode: "Mailbox".into(),
                buffer_extent: extent,
                maximum_frame_latency: 2,
                ..SurfaceProbeInfo::default()
            });
        }
    }
    pub fn surface_probe_info(&self) -> Option<SurfaceProbeInfo> { self.probe_info.lock().ok()?.clone() }
    pub fn switch_extent(&self) -> Option<[u32; 2]> {
        let drawable = |[w, h]: &[u32; 2]| *w > 0 && *h > 0;
        self.surface_probe_info()
            .map(|info| info.buffer_extent)
            .filter(drawable)
            .or_else(|| self.transition.as_ref().map(|t| t.extent).filter(drawable))
    }
    pub fn set_recorder(&self, recorder: Option<Arc<crate::frame_record::FrameRecorder>>) {
        self.clock.set_recorder(recorder);
    }
    fn chrome_presentation(&self) -> ChromePresentation {
        ChromePresentation {
            revision: self.chrome,
            surround: self.surround,
            backdrops: self.backdrops.clone(),
            style: self.backdrop_style,
            backdrop_hold: self.backdrop_hold,
            overviews: self.overviews.clone(),
        }
    }
    pub fn launch_request_due(&self, frame: Option<u64>) -> bool {
        self.launch_requested.as_ref().map(|request| request.frame) != frame
    }
    pub fn invalidate_launch_frame(&mut self, frame: Option<u64>) -> Result<bool, String> {
        if self.launch_request_due(frame) {
            self.request_launch_frame(None, 0)?;
        }
        Ok(frame.is_some() && self.launch_requested.is_none())
    }
    pub fn request_launch_frame(&mut self, frame: Option<u64>, owner: u64) -> Result<(), String> {
        if self.launch_request_due(frame) {
            let request = frame.map(|frame| LaunchRequest::new(frame, owner));
            self.send(Command::LaunchFrame(request.clone())).map_err(error)?;
            self.launch_requested = request;
        }
        Ok(())
    }
    pub fn take_launch_presented(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.launch_presented).into_iter()
            .filter(|receipt| self.launch_requested.as_ref().is_some_and(|current| current.matches(receipt)))
            .map(|receipt| receipt.frame).collect()
    }
    pub fn present_chrome(&mut self) -> Result<(), BackendError> {
        if self.chrome_sent != Some(self.chrome) {
            self.chrome_updates.send(ChromeUpdate::Current(self.chrome_presentation(), self.input_order))
                .map_err(|_| BackendError("GPU worker stopped"))?;
            self.chrome_sent = Some(self.chrome);
            self.send(Command::Wake)?;
        }
        Ok(())
    }
    pub fn start_chrome(&mut self, revision: u64) -> Result<(), String> {
        assert_eq!(revision, self.chrome);
        self.chrome_updates.send(ChromeUpdate::Initial(self.chrome_presentation())).map_err(error)?;
        self.chrome_sent = Some(revision);
        self.send(Command::Wake).map_err(error)
    }
    pub fn grant_ready_chrome(&mut self) -> Result<bool, String> {
        if self.initial_chrome_granted || !matches!(self.presented_chrome.state(), crate::glass::ChromeState::Ready(_)) { return Ok(false); }
        self.start_chrome(self.chrome)?;
        self.initial_chrome_granted = true;
        Ok(true)
    }
    pub fn chrome_status(&self) -> &Arc<ChromeStatus> { &self.presented_chrome }
    #[cfg(any(test, feature = "test-support"))]
    pub fn reported_shader_idle(&self) -> Option<(bool, bool)> {
        let reported = self.reported_shader_idle.load(Ordering::Acquire);
        (reported != 0).then_some((reported & 2 != 0, reported & 4 != 0))
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn pending_dependency(&self) -> Result<mpsc::Receiver<(usize, bool)>, BackendError> {
        let (sender, receiver) = mpsc::channel();
        self.send(Command::PendingDependency(sender))?;
        Ok(receiver)
    }
    pub fn set_hidden(&mut self, hidden: bool) {
        if hidden { self.clock.release_presentations(); }
        if self.hidden != hidden && self.send(Command::Hidden(hidden)).is_ok() { self.hidden = hidden; }
    }
    pub fn release_presentations(&self) {
        self.clock.release_presentations();
    }
    pub fn set_hdr_view(&mut self, rendition: Option<layer_core::color::hdr::SdrRendition>, preview_sdr: bool) -> Result<(), String> {
        if self.hdr_view != Some((rendition, preview_sdr)) {
            self.send(Command::HdrView(rendition, preview_sdr)).map_err(error)?;
            self.hdr_view = Some((rendition, preview_sdr));
        }
        Ok(())
    }

    pub fn set_proof(&self, lut: Option<Arc<layer_color::ProofLut>>, enabled: bool, gamut: bool,
        published: impl FnOnce(Result<(), String>) + ctk_loop::MaybeSend + 'static) {
        let _ = self.send(Command::Proof(lut, enabled, gamut, ProofReply(Some(Box::new(published)))));
    }
    pub fn request_capture(&self, view: crate::display_color::ViewColor) -> Result<Readback, String> {
        let (reply, readback) = Readback::channel();
        self.send(Command::Capture(view, reply)).map_err(error)?;
        Ok(readback)
    }
    pub fn telemetry_enabled(&self) -> bool { self.telemetry_enabled }

    #[allow(clippy::too_many_arguments)]
    pub fn new_with_host(
        loop_host: &dyn LoopHost,
        stage: LoopStage,
        platform: CanvasPlatform,
        parent: impl CanvasParent + 'static,
        lease: Option<Box<dyn std::any::Any>>,
        wake: Arc<dyn WakeHost>,
        color: layer_core::color::DocumentColor,
        localization: Arc<layer_ui::Localizer>,
        transition: Option<CanvasTransition>,
        chrome: Option<Arc<dyn ComposedLayer>>,
    ) -> Result<Self, String> {
        let parent: Box<dyn CanvasParent> = Box::new(parent);
        let slot = loop_host.register(stage, "canvas-gpu")?;
        let waker = slot.waker.clone();
        let clock = loop_host.clock();
        #[cfg(target_arch = "wasm32")]
        let (compile_pacer, compile_join) = {
            let compile_slot = loop_host.register(COMPILE_STAGE, "shader-compile")?;
            let state = Rc::new(CompilePacerState::new(compile_slot.waker.clone(), chrome.clone()));
            let (loop_state, loop_clock) = (state.clone(), clock.clone());
            let join = compile_slot.start(Box::new(move || {
                Some(Box::new(CompilePacerLoop { clock: loop_clock, state: loop_state }) as Box<dyn LoopBody>)
            }))?;
            (state, join)
        };
        #[cfg(target_arch = "wasm32")]
        let (worker_compile_pacer, finish_compile_pacer) = (compile_pacer.clone(), compile_pacer.clone());
        let (mut renderer, receiver, chrome_requests, reply) = Self::channels(platform, color, wake.clone(), waker.clone());
        let (clock_wake, clock_status) = (wake.clone(), renderer.presented_chrome.clone());
        renderer.clock.set_wake(Arc::new(move || wake_canvas(&clock_wake, &clock_status)));
        let worker_clock_waker = waker.clone();
        renderer.clock.set_worker_wake(Arc::new(move || worker_clock_waker.wake()));
        renderer.parent = lease;
        renderer.transition = transition.clone();
        if let Some(chrome) = &chrome {
            let (commands, report) = (renderer.commands.clone(), renderer.report.clone());
            chrome.present_with(Arc::new(move || { let _ = report.send(&commands, Command::Wake); }));
        }
        #[cfg(any(test, feature = "test-support"))]
        { renderer.startup_pause = NEXT_STARTUP_PAUSE.lock().unwrap().take(); }
        #[cfg(any(test, feature = "test-support"))]
        let pause = renderer.startup_pause.clone();
        let worker_failure = renderer.failure.clone();
        let worker_clock = renderer.clock.clone();
        let count = renderer.in_flight.clone();
        let finish_report = renderer.report.clone();
        let worker_report = renderer.report.clone();
        let worker_telemetry = renderer.telemetry.clone();
        let failure_wake = wake.clone();
        let worker_chrome = renderer.presented_chrome.clone();
        let finished_chrome = renderer.presented_chrome.clone();
        let worker_navigator = renderer.navigator.clone();
        let worker_probe_info = renderer.probe_info.clone();
        if let Some(transition) = &transition { transition.listen(renderer.commands.clone()); }
        let preparation = Arc::new(PreparationSignal::new(waker.clone()));
        #[cfg(any(test, feature = "test-support"))]
        let worker_stats = Some(renderer.stats.clone());
        #[cfg(all(feature = "bench", not(any(test, feature = "test-support"))))]
        let worker_stats = None;
        let exited = Arc::new(AtomicBool::new(false));
        let worker_exited = exited.clone();
        let task_waker = ctk_loop::task_waker(waker.clone());
        let join = slot.start(Box::new(move || {
            let final_barrier = BarrierRequest { value: worker_report.final_barrier.clone() };
            let receiver = Rc::new(CommandInbox::new(receiver, preparation.clone()));
            let worker_receiver = receiver.clone();
            let worker_reply = reply.clone();
            let wait = WorkerWait::new(clock);
            let worker_wait = wait.clone();
            let run = async move {
                #[cfg(any(test, feature = "test-support"))]
                if let Some(pause) = pause {
                    while pause.load(Ordering::Acquire) {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
                let slots = WorkerSlots {
                    navigator: worker_navigator,
                    report: worker_report.clone(),
                    probe: worker_probe_info,
                };
                let opening = Worker::new(WorkerHost {
                    platform, parent, transition, chrome: chrome.clone(), runtime: worker_wait.clock.clone(),
                    #[cfg(target_arch = "wasm32")]
                    compile_pacer: Some(worker_compile_pacer),
                }, wake, worker_clock, worker_chrome, slots, color, &localization).await;
                if let Some(chrome) = &chrome {
                    match &opening {
                        Ok(worker) => chrome.canvas_gpu_opened(worker.renderer.adapter(), worker.renderer.device(), worker.renderer.queue()),
                        Err(error) => chrome.canvas_gpu_failed(error),
                    }
                }
                let mut worker = opening?;
                worker.bind_preparation(preparation);
                worker.run(
                    (&worker_receiver, &chrome_requests, &worker_reply),
                    &worker_telemetry,
                    &count,
                    &worker_report,
                    &worker_wait,
                    #[cfg(any(test, feature = "bench"))]
                    worker_stats,
                ).await
            };
            let finish: WorkerFinish = Box::new(move |result, run| {
                let _final_barrier = final_barrier;
                #[cfg(target_arch = "wasm32")]
                finish_compile_pacer.stop();
                finished_chrome.value.store(CHROME_RETIRED, Ordering::Release);
                if finish_report.set_presented_receipt(None) {
                    wake_canvas(&failure_wake, &finished_chrome);
                }
                if let Err(error) = &result {
                    ctk_loop::report_error(format_args!("Canvas GPU worker failed: {error}"));
                }
                drop(run);
                drop(receiver);
                if let Err(error) = result {
                    let _ = worker_failure.set(error.clone());
                    let _ = reply.send(Reply::Error(error));
                    wake_canvas(&failure_wake, &finished_chrome);
                }
            });
            Some(Box::new(WorkerLoop {
                run: Some(Box::pin(run)), waker: task_waker, wait, finish: Some(finish), exited: worker_exited,
                #[cfg(target_arch = "wasm32")]
                compile_pacer,
            }) as Box<dyn LoopBody>)
        }))?;
        renderer.thread = Some(WorkerThread {
            join, exited,
            #[cfg(target_arch = "wasm32")]
            _compile_join: compile_join,
        });
        Ok(renderer)
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn detached(color: layer_core::color::DocumentColor, wake: Arc<dyn WakeHost>, waker: Arc<dyn LoopWaker>) -> (Self, DetachedWorker) {
        let (mut worker, commands, chrome, replies) = Self::channels(CanvasPlatform::test(), color, wake, waker);
        worker.initialized = true;
        let detached = DetachedWorker {
            commands, _chrome: chrome, replies, report: worker.report.clone(), in_flight: worker.in_flight.clone(), wake: worker.wake.clone(),
            startup_generation: 0, startup_generations: Vec::new(), live_colors_requests: Vec::new(), launch_requests: Vec::new(), pending_launch: None, presents_launches: false, hdr_views: Vec::new(), hidden: false, frames: 0, views: Vec::new(), artwork_captures: 0, artwork_capture_texture: None, held_barriers: None,
            held_snapshots: None, held_regions: None, held_selection_paints: None, snapshot_gpu: None, held_color_prepares: None, publishes_backing: false, held_backing: None, live_frames: None, held_live_outcomes: VecDeque::new(), held_frames: None, proof_lut: None, color_samples: Vec::new(),
            showing: AtomicBool::new(false), hold_presented: AtomicBool::new(false), hold_whole: AtomicBool::new(false), last_document: std::sync::Mutex::new(None),
        };
        (worker, detached)
    }
    fn channels(platform: CanvasPlatform, color: layer_core::color::DocumentColor, wake: Arc<dyn WakeHost>, waker: Arc<dyn LoopWaker>) -> (Self, mpsc::Receiver<Command>, mpsc::Receiver<ChromeUpdate>, mpsc::Sender<Reply>) {
        static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);
        let proof_owner = NEXT_OWNER.fetch_add(1, Ordering::Relaxed);
        let (commands, receiver) = ctk_loop::channel(waker);
        let (chrome_updates, chrome_requests) = mpsc::channel();
        let (reply, replies) = mpsc::channel();
        let presented_chrome = Arc::new(ChromeStatus::new(proof_owner));
        let renderer = Self {
            platform,
            parent: None,
            wake,
            navigator: Arc::default(),
            navigator_sent: None,
            probe_info: Arc::default(),
            ink: InkFrame::default(),
            transition: None,
            retirement: None,
            overlays: Arc::default(),
            selection_overlays: Arc::default(),
            snapshot_job: None,
            analysis_job: None,
            analysis_candidate: None,
            shader_activity: None,
            #[cfg(any(test, feature = "test-support"))]
            reported_shader_idle: AtomicUsize::new(0),
            #[cfg(any(test, feature = "test-support"))]
            startup_pause: None,
            proof_owner,
            hdr_view: None,
            transform_preview: None,
            fill_preview: None,
            fill_reveal: None,
            canvas_transition: Default::default(),
            canvas_transition_dirty: false,
            reduced_motion: false,
            moving_layer: None,
            moving_pixels: Vec::new(),
            initialized: false,
            display_headroom: 1.,
            screen_color: Default::default(),
            snapshot_gpu: None,
            view_color: Default::default(),
            first_frame_sent: false,
            sent: None,
            draws: 0,
            submit_refused: AtomicBool::new(false),
            launch_requested: None,
            launch_presented: Vec::new(),
            settling_roots: Vec::new(),
            last_stamp_display: layer_render::StampDisplay::default(),
            live_edit_frame: None,
            scene_preview_active: false,
            shared_dabs: None,
            guarded_rasters: Vec::new(),
            settling_view: None,
            view_sent: false,
            memory_refusals: 0,
            startup: Default::default(),
            live_colors_requested: None,
            snap_loading: None,
            startup_generation: 0,
            startup_key: None,
            region: None,
            region_pending: false,
            region_generation: 0,
            selection_generation: 0,
            selection_update_pending: false,
            selection_ack: None,
            selection_paint: None,
            quick_thumbnail: None,
            clock: Arc::default(),
            aim: FrameAim::default(),
            telemetry: Arc::default(),
            observed_telemetry: Default::default(),
            telemetry_enabled: false,
            commands,
            chrome_updates,
            chrome_sent: None,
            initial_chrome_granted: false,
            input_order: 0,
            replies,
            failure: Arc::default(),
            in_flight: Arc::default(),
            hidden: false,
            report: Arc::default(),
            retouch: None,
            liquify: Vec::new(),
            regions:None,
            outline_map_generation: 0,
            outline_map_wish: None,
            outline_map: None,
            look_generation: 0,
            look_request_id: None,
            looks_warm: false,
            looks: VecDeque::new(),
            object_weights_sent: false,
            object_weights_failed: false,
            thread: None,
            color,
            next_color_request: 0,
            pending_color: None,
            awaiting_color_adoption: None,
            brush_sources: HashMap::new(),
            thumbnails: VecDeque::new(),
            brush_stamps: VecDeque::new(),
            cancelled_thumbnails: VecDeque::new(),
            color_sample: None,
            color_sample_pending: false,
            effect_validation_pending: false,
            effect_validation: None,
            geometry: None,
            present_frames: true,
            view_only: false,
            surround: [0.033; 4],
            picker: None,
            cursor: Vec::new(),
            overviews: Vec::new(),
            backdrops: Vec::new(),
            backdrop_style: Default::default(),
            backdrop_hold: false,
            chrome: 0,
            presented_chrome,
            #[cfg(any(test, feature = "test-support"))]
            stats: Arc::default(),
        };
        (renderer, receiver, chrome_requests, reply)
    }
    fn send(&self, command: Command) -> Result<(), BackendError> {
        self.report.send(&self.commands, command)
    }
    pub fn finish_startup_catalog(&self) -> Result<(), String> {
        self.send(Command::FinishStartupCatalog).map_err(error)
    }
    pub fn startup_needs_update(
        &self,
        document: &layer_core::Document,
        brush: &layer_core::BrushSnapshot,
        transform: bool,
    ) -> bool {
        self.startup_key.as_ref().is_none_or(|(key, old, previous)| {
            !key.matches(document) || *old != layer_render_wgpu::ShaderBrushKey::new(document, brush) || *previous != transform
        })
    }
    pub fn prepare_startup(
        &mut self,
        document: layer_core::Document,
        brush: layer_core::BrushSnapshot,
        transform: bool,
    ) -> Result<(), String> {
        self.present_frames=true;
        self.queue_startup(document, brush, transform)
    }
    fn queue_startup(
        &mut self,
        document: layer_core::Document,
        brush: layer_core::BrushSnapshot,
        transform: bool,
    ) -> Result<(), String> {
        self.startup_generation += 1;
        self.startup_key = Some((layer_render_wgpu::ShaderDocument::new(&document), layer_render_wgpu::ShaderBrushKey::new(&document, &brush), transform));
        self.startup = Default::default();
        self.send(Command::Startup(
            self.startup_generation,
            Box::new((document, brush, transform)),
        ))
        .map_err(error)
    }
    pub fn started(&self) -> bool {
        self.initialized
    }
    pub fn aim_frame(&mut self, now_ns: u64, scheduled: Option<crate::pacing::Scheduled>, stroke: bool) -> u64 {
        let (aim, presentation_ns) = self.clock.aim(now_ns, scheduled, stroke);
        self.aim = aim;
        presentation_ns
    }
    pub fn aim(&self) -> FrameAim {
        self.aim
    }
    pub fn last_draw(&self) -> u64 {
        self.draws
    }
    pub fn take_sent(&mut self) -> Option<FrameAim> {
        self.sent.take()
    }
    pub fn submit_open(&self) -> bool {
        !self.has_pending_submission() && self.slot_free()
    }
    pub fn owes_view(&self, view: ViewState) -> bool {
        self.has_pending_submission() && self.geometry.is_some_and(|geometry|
            self.settling_view.as_ref().is_none_or(|old| !old.matches(view, geometry, &self.cursor, self.picker)))
    }
    fn send_view(&mut self, view: ViewState, geometry: Geometry) -> Result<(), BackendError> {
        let next = Presentation { view, geometry, cursor: self.cursor.clone(), picker: self.picker };
        self.send(Command::Present(Some(next.clone())))?;
        self.geometry = Some(geometry);
        self.settling_view = Some(next);
        note_view(&view);
        Ok(())
    }
    pub fn send_geometry_past_full_slots(&mut self, view: ViewState, geometry: Geometry) -> Result<(), BackendError> {
        if self.geometry.is_none() || self.slot_free() { return Ok(()); }
        self.send_view(view, geometry)
    }
    pub fn take_view_sent(&mut self) -> bool { std::mem::take(&mut self.view_sent) }
    pub fn take_refused(&self) -> bool {
        self.submit_refused.swap(false, Ordering::Relaxed)
    }
    pub fn park(&self) {
        self.report.owner_parked.store(true, Ordering::SeqCst);
        std::sync::atomic::fence(Ordering::SeqCst);
    }
    pub fn ready_for(&mut self, view_only: bool) -> Result<bool, String> {
        self.view_only = view_only;
        self.ready()
    }
    pub fn is_retired(&self) -> bool {
        self.retirement.is_some()
    }
    pub fn ready(&mut self) -> Result<bool, String> {
        if let Some(error) = self.failure.get().cloned() {
            self.stop();
            return Err(error);
        }
        if self.retirement.is_some() { return Err("GPU worker retired".into()); }
        while let Ok(reply) = self.replies.try_recv() {
            if let Some(id) = self.awaiting_color_adoption {
                match reply {
                    Reply::ColorAdopted(current, brush_sources, gpu, activity) if current == id => {
                        self.shader_activity = activity;
                        // Keep the new renderer's pipeline/cache context. Exact
                        // source samples remain shared with existing file jobs.
                        self.awaiting_color_adoption = None;
                        self.brush_sources = brush_sources;
                        self.snapshot_gpu = Some(gpu);
                    }
                    Reply::DisplayHeadroom(headroom) => self.display_headroom = headroom,
                    Reply::Screen(color) => self.screen_color = color,
                    Reply::SnapLoading(progress) => self.snap_loading = progress,
                    Reply::BrushStamp(image) => self.brush_stamps.push_back(image),
                    Reply::ObjectWeightsFailed => {
                        self.object_weights_sent = false;
                        self.object_weights_failed = true;
                    }
                Reply::Error(error) => { self.stop(); return Err(error); },
                    _ => (),
                }
                continue;
            }
            match reply {
                Reply::ColorAdopted(..) => (),
                Reply::LaunchPresented(frame) => self.launch_presented.push(frame),
                Reply::Initialized(color, brush_sources, gpu, activity) => {
                    self.shader_activity = activity;
                    self.initialized = true;
                    self.view_color = color;
                    self.brush_sources = brush_sources;
                    self.snapshot_gpu = Some(gpu);
                },
                Reply::Startup(generation, progress) => {
                    if generation == self.startup_generation {
                        self.startup = progress;
                    }
                }
                Reply::SnapLoading(progress) => self.snap_loading = progress,
                Reply::BrushSources(deltas) => {
                    for delta in deltas {
                        match delta {
                            BrushSourceDelta::Upsert(id, source) => {
                                self.brush_sources.insert(id, source);
                            }
                            BrushSourceDelta::Remove(id) => {
                                self.brush_sources.remove(&id);
                            }
                        }
                    }
                }
                Reply::SelectionPaintAck(generation, result) => {
                    if generation == self.selection_generation {
                        self.selection_update_pending = false; self.selection_ack = Some(result);
                    }
                }
                Reply::SelectionPaint(generation, result) => {
                    if generation == self.selection_generation { self.selection_paint = Some(result); }
                }
                Reply::Region(generation, result) => {
                    if generation == self.region_generation {
                        self.region_pending = false;
                        self.region = Some(result);
                    }
                }
                Reply::OutlineMap(generation, map) => {
                    if generation == self.outline_map_generation {
                        self.outline_map = Some(map);
                    }
                }
                Reply::Look(generation, look) => if generation == self.look_generation { self.looks.push_back(look); },
                Reply::EffectValidation(result) => {
                    self.effect_validation_pending = false;
                    self.effect_validation = Some(result);
                }
                Reply::Thumbnail(image) => self.thumbnails.push_back(image),
                Reply::BrushStamp(image) => self.brush_stamps.push_back(image),
                Reply::ThumbnailCancelled(id) => self.cancelled_thumbnails.push_back(id),
                Reply::ColorSample(color) => {
                    self.color_sample = Some(color);
                    self.color_sample_pending = false;
                }
                Reply::ObjectWeightsFailed => {
                    self.object_weights_sent = false;
                    self.object_weights_failed = true;
                }
                Reply::DisplayHeadroom(headroom) => self.display_headroom = headroom,
                Reply::Screen(color) => self.screen_color = color,
                Reply::Error(error) => { self.stop(); return Err(error); },
            }
        }
        if self.thread.as_ref().is_some_and(|t| t.is_finished()) {
            self.stop();
            return Err("GPU worker stopped".into());
        }
        Ok(self.admits())
    }
    fn admits(&self) -> bool {
        self.initialized && (!self.first_frame_sent || self.startup.canvas_ready) && self.slot_free()
    }
    fn slot_free(&self) -> bool {
        self.clock.admits_frame(self.in_flight.load(Ordering::Acquire), self.frame_slots(), (self.platform.monotonic_ns)())
    }
    fn frame_slots(&self) -> usize {
        (self.platform.frames_in_flight - usize::from(self.view_only)).max(1)
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn worker_is_retired(&self) -> bool {
        self.retirement.as_ref().is_some_and(|retirement| retirement.is_complete())
    }
    pub fn region_cache_prepared(&self) -> bool {
        self.report.region_cache_prepared.load(Ordering::Acquire)
    }
    pub fn compiling_shaders(&self) -> bool {
        self.report.compiling_shaders.load(Ordering::Acquire)
    }
    pub fn undrawn_frames(&self) -> u64 {
        self.in_flight.load(Ordering::Acquire) as u64
    }
    pub fn frames_drawn(&self) -> bool {
        self.undrawn_frames() == 0
    }
    pub fn presented_receipt(&self) -> Option<PresentedReceipt> {
        self.report.presented_receipt()
    }
    pub fn glass_ready(&self) -> bool {
        self.report.glass_ready.load(Ordering::Acquire)
    }
    pub fn presenter_generation(&self) -> u64 {
        self.report.presenter_generation.load(Ordering::Acquire)
    }
    pub fn frames_idle(&self) -> bool {
        self.report.handled.load(Ordering::Acquire) == self.report.sent.load(Ordering::Acquire)
            && self.frames_drawn()
            && !self.has_pending_submission()
            && !self.report.pending_work.load(Ordering::Acquire)
            && self.report.settled.load(Ordering::Acquire)
    }
    pub fn snapshot_gpu(&self) -> Result<layer_render_wgpu::snapshot::SnapshotGpu, String> {
        #[cfg(any(test, feature = "test-support"))]
        if self.thread.is_none() && let Some(gpu) = &self.snapshot_gpu { return Ok(gpu.clone()); }
        if self.thread.as_ref().is_none_or(|thread| thread.is_finished()) {
            return Err("Canvas renderer stopped".into());
        }
        self.snapshot_gpu.clone().ok_or_else(|| "Canvas renderer is still preparing".into())
    }
    pub fn stop_for_switch(&mut self, transition: CanvasTransition) -> crate::retirement::Retirement {
        let parent = self.parent.take();
        let released = Arc::new(ParentReleased::default());
        let state = std::rc::Rc::new(std::cell::RefCell::new((2u8, parent)));
        let on_retired = state.clone();
        let release_local = crate::retirement::local_callback(move || {
            let mut guard = state.borrow_mut();
            guard.0 -= 1;
            if guard.0 == 0 { guard.1.take(); }
        });
        let wake = self.wake.clone();
        *released.on_release.lock().unwrap() = Some(Box::new(move || wake.schedule_local(release_local)));
        let retirement = self.stop_with(Command::Park(TransitionReply(transition, Some(ParentRelease(released)))));
        retirement.on_complete(move || {
            let mut guard = on_retired.borrow_mut();
            guard.0 -= 1;
            if guard.0 == 0 { guard.1.take(); }
        });
        retirement
    }
    pub fn stop(&mut self) -> crate::retirement::Retirement { self.stop_with(Command::Stop) }
    fn stop_with(&mut self, command: Command) -> crate::retirement::Retirement {
        if let Some(retirement) = &self.retirement { return retirement.clone(); }
        #[cfg(any(test, feature = "test-support"))]
        if let Some(pause) = &self.startup_pause { pause.store(false, Ordering::Release); }
        let _ = self.discard_prepared_color();
        self.clock.release_presentations();
        self.presented_chrome.accepting.store(false, Ordering::Release);
        self.report.set_presented_receipt(None);
        let _ = self.send(command);
        self.commands = ChannelSender::new(mpsc::channel().0, self.commands.waker().clone());
        self.chrome_updates = mpsc::channel().0;
        let replies = std::mem::replace(&mut self.replies, mpsc::channel().1);
        let resources = (replies, self.snapshot_gpu.take(), self.snapshot_job.take(), self.analysis_job.take(),
            self.analysis_candidate.take(), self.shader_activity.take(), std::mem::take(&mut self.brush_sources),
            std::mem::take(&mut self.thumbnails), std::mem::take(&mut self.brush_stamps),
            self.color_sample.take(), self.region.take(),
            self.outline_map_wish.take(), self.outline_map.take(),
            std::mem::take(&mut self.looks),
            std::mem::take(&mut self.overlays), self.startup_key.take());
        let retirement = if let Some(thread) = self.thread.take() {
            let wake = self.wake.clone();
            crate::retirement::reap_with(thread.join, resources, self.parent.take(), move |work| wake.schedule_local(work))
        } else {
            self.report.final_barrier.complete(Err("GPU worker stopped before capture".into()));
            drop(resources);
            let finished = crate::retirement::Retirement::default();
            finished.complete();
            finished
        };
        self.retirement = Some(retirement.clone());
        self.startup = Default::default();
        self.live_colors_requested = None;
        retirement
    }
}
impl Drop for RenderWorker {
    fn drop(&mut self) {
        self.stop();
    }
}
fn note_view(view: &ViewState) {
    let Some(log) = layer_core::run_log::running() else { return; };
    let [a, b, c, d, ..] = view.document_to_surface;
    log.view((a * d - b * c).abs().sqrt(), [view.width_px, view.height_px]);
}
impl CanvasRenderer for RenderWorker {
    fn wet_status(&mut self) -> layer_render::WetStatus {
        let current = self.in_flight.load(Ordering::Acquire) == 0 && !self.has_pending_submission();
        let mut status = self.report.wet.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        layer_render::WetStatus {
            wet: status.wet.iter().copied().map(|mut wash| { if !current { wash.current_capture = None; } wash }).collect(), dropped: std::mem::take(&mut status.dropped), quiet: std::mem::take(&mut status.quiet),
            unowned: std::mem::take(&mut status.unowned), restores: status.restores.as_mut().map(std::mem::take),
        }
    }
    fn discard_wash(&mut self, target: SourceTarget) { let _ = self.send(Command::DiscardWash(target)); }
    fn end_wash(&mut self, target: SourceTarget, pending: layer_core::raster::RasterIdentity) {
        let _ = self.send(Command::EndWash(target, pending));
    }
    fn set_display_rate(&mut self, hertz: u32) { let _ = self.send(Command::DisplayRate(hertz)); }
    fn set_watercolor_evaporation(&mut self, evaporation: f32) { let _ = self.send(Command::WatercolorEvaporation(evaporation)); }
    fn shader_input(&mut self) { if let Some(activity) = &self.shader_activity { activity.input(); } }
    fn yield_idle_work(&mut self) { self.report.yield_cutoff.fetch_max(self.last_draw(), Ordering::Release); }
    fn shader_idle(&self, idle: bool, speculative_idle: bool) {
        #[cfg(any(test, feature = "test-support"))]
        self.reported_shader_idle.store(1 | usize::from(idle) << 1 | usize::from(speculative_idle) << 2, Ordering::Release);
        if let Some(activity) = &self.shader_activity { activity.idle(idle, speculative_idle); }
    }
    fn preparation_key(&self, document: &layer_core::Document) -> Option<Arc<dyn layer_render::PreparationKey>> {
        Some(Arc::new(layer_render_wgpu::ShaderDocument::new(document)))
    }
    fn prepare_context(&mut self, document: &layer_core::Document, brush: &layer_core::BrushSnapshot, context: layer_render::PreparationContext) {
        let _ = self.send(Command::PrepareContext(Box::new((document.clone(), brush.clone(), context))));
    }
    fn shaders_need_update(&self, document: &layer_core::Document, brush: &layer_core::BrushSnapshot, transform: bool) -> bool {
        self.startup_needs_update(document, brush, transform)
    }
    fn paint_ready(&self, document: &layer_core::Document, brush: &layer_core::BrushSnapshot, transform: bool) -> bool {
        self.startup.brush_ready && !self.startup_needs_update(document, brush, transform)
    }
    fn live_colors_ready(&mut self) -> bool {
        if self.startup.live_colors_ready {
            return true;
        }
        if self.live_colors_requested != Some(self.startup_generation) {
            self.live_colors_requested = Some(self.startup_generation);
            let _ = self.send(Command::RequireLiveColors(self.startup_generation));
        }
        false
    }
    fn brush_unavailable(&self, document: &layer_core::Document, brush: &layer_core::BrushSnapshot, transform: bool) -> bool {
        self.startup.brush_unavailable && !self.startup_needs_update(document, brush, transform)
    }
    fn brush_loading_progress(&self, document: &layer_core::Document, brush: &layer_core::BrushSnapshot, transform: bool) -> Option<(u16, u16)> {
        (!self.startup.brush_ready
            && !self.startup_needs_update(document, brush, transform)
            && self.startup.brush_total > 0
            && self.startup.brush_done < self.startup.brush_total)
            .then_some((self.startup.brush_done, self.startup.brush_total))
    }
    fn document_color(&self) -> layer_core::color::DocumentColor { self.color }
    fn adopt_prepared_color(&mut self, color: layer_core::color::DocumentColor) -> Result<bool, Self::Error> { self.adopt_color(color) }
    fn supports_tiled_sources(&self) -> bool { true }
    fn supports_raster_damage(&self) -> bool { true }
    fn memory_headroom(&self) -> Option<u64> {
        self.snapshot_gpu.as_ref().and_then(|gpu| gpu.memory_headroom())
    }
    fn snap_selection_available(&self, extent: [u32; 2]) -> bool {
        self.snapshot_gpu.as_ref().is_some_and(|gpu| gpu.snap_selection_available(extent))
    }
    fn object_weights_loaded(&self) -> bool {
        self.object_weights_sent
            || self.snapshot_gpu.as_ref().is_some_and(|gpu| gpu.object_weights_loaded())
    }
    fn snap_loading_progress(&self) -> Option<(u16, u16)> { self.snap_loading }
    fn load_object_weights(&mut self, bytes: Arc<[u8]>) -> Result<(), Self::Error> {
        self.send(Command::LoadObjectWeights(bytes))?;
        self.object_weights_sent = true;
        self.object_weights_failed = false;
        Ok(())
    }
    fn take_object_weights_failure(&mut self) -> bool {
        let _ = self.ready();
        std::mem::take(&mut self.object_weights_failed)
    }
    fn take_paint_timing(&self) -> Option<(u64, f64, bool)> {
        self.report
            .paint_timing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
    fn new_drawing_working_bytes(&self,viewport:[u32;2])->Option<u64> {
        self.snapshot_gpu.as_ref().map(|gpu|gpu.new_drawing_working_bytes(viewport))
    }
    fn preflight_image_object_affine(&self,scene:layer_core::SceneView<'_>,object:layer_core::ImageObjectHandle,
        affine:layer_core::Affine64,view:ViewState,
    )->Result<(),Self::Error> {
        self.snapshot_gpu.as_ref().ok_or(BackendError("Canvas renderer is unavailable"))?
            .preflight_image_object_affine(scene,object,affine,view).map_err(|_|BackendError("Image sampling request is unsupported"))
    }
    fn is_memory_refusal(error: &Self::Error) -> bool { *error == MEMORY_REFUSED }
    fn is_renderer_unavailable(error: &Self::Error) -> bool { *error == WORKER_UNAVAILABLE || error.0 == "GPU worker stopped" }
    fn take_refused_stroke(&mut self) -> Option<layer_render::Refusal> {
        let next = self.memory_refusals + 1;
        let refusals = self.report.refusals.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let refusal = refusals.iter().find(|refusal| refusal.number == next).map(|refusal| layer_render::Refusal { stroke: refusal.stroke, drawn: refusal.drawn, hits: refusal.hits })?;
        drop(refusals);
        self.memory_refusals = next;
        if refusal.drawn == 0 && refusal.stroke.0 != 0 {
            for (raster, _) in self.guarded_rasters.iter().filter(|(raster, closing)| *closing == refusal.stroke && raster.try_data().is_none()) {
                let _ = raster.publish(Err("Not enough memory to submit the raster edit".into()));
            }
        }
        Some(refusal)
    }
    fn skipped_filter_previews(&self) -> u64 { self.report.filter_skips.load(Ordering::Acquire) }
    fn refused_filter_bakes(&self) -> u64 { self.report.filter_refusals.load(Ordering::Acquire) }
    fn poll_pending(&mut self, view: ViewState) -> Result<(), Self::Error> {
        if self.owes_view(view) && let Some(geometry) = self.geometry {
            self.send_view(view, geometry)?;
            self.view_sent = true;
        }
        if self.report.memory_refusals.load(Ordering::Acquire) != self.memory_refusals { return Err(MEMORY_REFUSED); }
        Ok(())
    }
    fn has_pending_submission(&self) -> bool {
        self.settling_roots.iter().any(|r| r.try_data().is_none())
            || self.report.settling.load(Ordering::Acquire)
    }
    fn set_stamp_display(&mut self, display: layer_render::StampDisplay) {
        if self.last_stamp_display != display && self.send(Command::StampDisplay(display)).is_ok() {
            self.last_stamp_display = display;
        }
    }
    fn cancel_active_stamp(&mut self, target: SourceTarget, stroke_id: layer_core::StrokeId) {
        if stroke_id.is_transient() {
            self.report.invalidated_live_attempt.fetch_max(stroke_id.0, Ordering::AcqRel);
        }
        let _ = self.send(Command::CancelActiveStamp(target, stroke_id));
    }
    fn set_live_edit_frame(&mut self, frame: Option<layer_render::LiveEditFrame>) {
        self.live_edit_frame = frame;
    }
    fn set_scene_preview_active(&mut self, active: bool) {
        self.scene_preview_active = active;
    }
    fn set_shared_dabs(&mut self, dabs: Option<Arc<[Dab]>>) {
        self.shared_dabs = dabs;
    }
    fn set_ink(&mut self, ink: InkFrame) {
        self.ink = ink;
    }
    fn take_live_edit_outcome(&mut self) -> Option<layer_render::LiveEditOutcome> {
        self.report.take_live_edit_outcome()
    }
    fn has_live_edit_outcomes(&self) -> bool {
        self.report.has_live_edit_outcomes.load(Ordering::Acquire)
    }
    fn can_submit(&self) -> bool {
        let open = self.submit_open();
        if !open {
            self.submit_refused.store(true, Ordering::Relaxed);
        }
        open
    }
    fn next_frame(&self) -> FrameDemand {
        if self.has_pending_submission()
            || self.report.pending_work.load(Ordering::Acquire)
            || self.region.is_some()
            || self.selection_ack.is_some()
            || self.selection_paint.is_some()
            || self.effect_validation.is_some()
            || self.color_sample.is_some()
            || self.outline_map.is_some()
            || !self.looks.is_empty()
            || self.object_weights_failed
            || !self.launch_presented.is_empty()
            || self.report.retouch_miss.load(Ordering::Acquire) != 0
            || self.report.has_live_edit_outcomes.load(Ordering::Acquire)
            || self.report.memory_refusals.load(Ordering::Acquire) != self.memory_refusals
        {
            FrameDemand::Work
        } else {
            self.report.due.lock().unwrap_or_else(std::sync::PoisonError::into_inner).map_or(FrameDemand::Wait, FrameDemand::WaitUntil)
        }
    }
    fn set_transform_preview(
        &mut self,
        preview: Option<&layer_render::TransformPreview>,
    ) -> Result<(), Self::Error> {
        self.transform_preview = preview.cloned();
        Ok(())
    }
    fn set_fill_preview(&mut self,preview:Option<layer_render::FillPreview>) {self.fill_preview=preview;}
    fn fill_preview_ready(&self)->Option<(u64,u64)> {self.report.fill_preview.try_read().ok().and_then(|key|*key)}
    fn set_fill_reveal(&mut self,reveal:Option<layer_render::FillReveal>) {self.fill_reveal=reveal;}
    fn showing_drawing(&self) -> bool { self.report.showing_drawing.load(Ordering::Acquire) }
    fn showing_navigator(&self) -> bool { self.report.showing_navigator.load(Ordering::Acquire) }
    fn set_canvas_transition(&mut self, fade: layer_render::CanvasFade) {
        if self.canvas_transition != fade {
            self.canvas_transition = fade;
            self.canvas_transition_dirty = true;
        }
    }
    fn flush_canvas_transition(&mut self) {
        if self.canvas_transition_dirty {
            self.canvas_transition_dirty = false;
            let _ = self.send(Command::CanvasTransition(self.canvas_transition));
        }
    }
    fn set_reduced_motion(&mut self, reduced: bool) {
        if self.reduced_motion != reduced && self.send(Command::ReducedMotion(reduced)).is_ok() {
            self.reduced_motion = reduced;
        }
    }
    fn prepare_moving_layer(&mut self, layer: Option<OccurrenceHandle>) {
        if self.moving_layer != layer && self.send(Command::MovingLayer(layer)).is_ok() {
            self.moving_layer = layer;
        }
    }
    fn prepare_moving_pixels(&mut self, pixels: Vec<(SourceTarget, layer_core::Selection)>) {
        if self.moving_pixels != pixels && self.send(Command::MovingPixels(pixels.clone())).is_ok() {
            self.moving_pixels = pixels;
        }
    }
    fn prepare_retouch(&mut self, retouch: Option<&layer_render::RetouchPreparation>) {
        if self.retouch.as_ref() != retouch && self.send(Command::Retouch(retouch.cloned())).is_ok() {
            self.retouch = retouch.cloned();
        }
    }
    fn prepare_liquify(&mut self, targets: Vec<SourceTarget>) {
        if self.liquify != targets && self.send(Command::Liquify(targets.clone())).is_ok() { self.liquify = targets; }
    }
    fn prepare_regions(&mut self, regions:Option<&layer_render::RegionPreparation>) {
        if self.regions.as_ref()!=regions && self.send(Command::Regions(regions.cloned())).is_ok() {self.regions=regions.cloned();}
    }
    fn prepare_outline_map(&mut self, wish: Option<&layer_render::OutlineMapWish>) {
        let (same_target, same_pause) = match (&self.outline_map_wish, wish) {
            (None, None) => return,
            (Some(old), Some(new)) => (old.same_target(new), old.paused == new.paused),
            _ => (false, false),
        };
        if same_target && same_pause { return; }
        if !same_target {
            self.outline_map_generation = self.outline_map_generation.wrapping_add(1);
            self.outline_map = None;
        }
        if self.send(Command::OutlineMap(self.outline_map_generation, wish.cloned())).is_ok() {
            self.outline_map_wish = wish.cloned();
        }
    }
    fn take_outline_map(&mut self) -> Option<layer_render::OutlineMap> {
        self.ready().ok()?;
        self.outline_map.take()
    }
    fn warm_looks(&mut self) { if !self.looks_warm { self.looks_warm = self.send(Command::WarmLooks).is_ok(); } }
    fn prepare_look(&mut self, request: Option<&layer_render::LookRequest>) {
        let next_id = request.map(|r| r.id);
        if next_id == self.look_request_id { return; }
        if request.is_none() {
            self.look_generation = self.look_generation.wrapping_add(1);
            self.looks.clear();
        }
        if self.send(Command::Look(self.look_generation, request.cloned())).is_ok() { self.look_request_id = next_id; }
    }
    fn take_look(&mut self) -> Option<layer_render::Look> { self.ready().ok()?; self.looks.pop_front() }
    fn take_retouch_miss(&mut self) -> Option<layer_core::StrokeId> {
        let stroke = self.report.retouch_miss.swap(0, Ordering::AcqRel);
        (stroke != 0).then_some(layer_core::StrokeId(stroke))
    }
    fn retire_stroke_sources(&mut self) {
        let _ = self.send(Command::RetireStrokeSources);
    }
    fn paint_selection(&mut self, update: &layer_render::SelectionPaint) -> Result<bool,Self::Error> {
        self.ready().map_err(|_| WORKER_UNAVAILABLE)?;
        if let Some(ack) = self.selection_ack.take() {
            return ack.map_err(|message| {
                if message == MEMORY_REFUSED.0 {
                    MEMORY_REFUSED
                } else if message == WORKER_UNAVAILABLE.0 {
                    WORKER_UNAVAILABLE
                } else {
                    ctk_loop::report_error(format_args!("Selection paint: {message}"));
                    BackendError("Selection painting failed")
                }
            });
        }
        if !self.selection_update_pending {
            self.send(Command::SelectionPaint(self.selection_generation, update.clone()))?;
            self.selection_update_pending = true;
        }
        Ok(false)
    }
    fn take_selection_paint(&mut self) -> Option<Result<layer_render::SelectionPaintResult,Self::Error>> {
        self.ready().ok()?;
        self.selection_paint.take().map(|r| {
            r.map_err(|message| {
                if message == MEMORY_REFUSED.0 {
                    MEMORY_REFUSED
                } else if message == WORKER_UNAVAILABLE.0 {
                    WORKER_UNAVAILABLE
                } else {
                    BackendError("Selection capture failed")
                }
            })
        })
    }
    fn cancel_selection_paint(&mut self) {
        self.selection_generation = self.selection_generation.wrapping_add(1);
        self.selection_update_pending = false; self.selection_ack = None; self.selection_paint = None;
        Arc::make_mut(&mut self.overlays).selection = None;
        let _ = self.send(Command::CancelSelectionPaint(self.selection_generation));
    }
    fn set_quick_mask_thumbnail(&mut self, selection: Option<&layer_core::Selection>) {
        if self.quick_thumbnail.as_ref() != selection {
            self.quick_thumbnail = selection.cloned();
            let _ = self.send(Command::QuickMaskThumbnail(self.quick_thumbnail.clone()));
        }
    }
    fn set_selection_overlay(&mut self, overlay: Option<layer_render::SelectionOverlay>) {
        if self.overlays.selection_overlay != overlay {
            let state = Arc::make_mut(&mut self.overlays);
            state.selection_overlay = overlay;
            state.selection = None;
        }
    }
    fn set_clipping_preview(&mut self, shadows: bool, highlights: bool) {
        if self.overlays.clipping != [shadows, highlights] {
            Arc::make_mut(&mut self.overlays).clipping = [shadows, highlights];
        }
    }
    fn set_crop_overlay(&mut self, overlay: Option<layer_render::CropOverlay>) {
        if self.overlays.crop != overlay { Arc::make_mut(&mut self.overlays).crop = overlay; }
    }
    fn set_vector_preview(&mut self, preview: Option<layer_render::VectorPreview>) {
        let key = |value: &layer_render::VectorPreview| (value.owner, Arc::as_ptr(&value.paths), value.revision);
        if self.overlays.vector_preview.as_ref().map(key) != preview.as_ref().map(key) {
            Arc::make_mut(&mut self.overlays).vector_preview = preview;
        }
    }
    fn set_vector_motion(&mut self, motion: Option<layer_render::VectorMotion>) {
        let key = |value: &layer_render::VectorMotion| (value.owner, Arc::as_ptr(&value.items), value.transform);
        if self.overlays.vector_motion.as_ref().map(key) != motion.as_ref().map(key) {
            Arc::make_mut(&mut self.overlays).vector_motion = motion;
        }
    }
    fn set_vector_motion_paths(&mut self, paths: Option<Arc<[layer_core::authored::vector::PathItem]>>) {
        if self.overlays.vector_motion_paths.as_ref().map(Arc::as_ptr) != paths.as_ref().map(Arc::as_ptr) {
            Arc::make_mut(&mut self.overlays).vector_motion_paths = paths;
        }
    }
    fn set_edited_layer(&mut self, edited: Option<layer_render::EditedLayer>) {
        if self.overlays.edited_layer != edited { Arc::make_mut(&mut self.overlays).edited_layer = edited; }
    }
    fn set_vector_selection(&mut self, selection: Option<&layer_core::authored::VectorItemSelection>) {
        if self.overlays.vector_selection.as_ref() != selection {
            Arc::make_mut(&mut self.overlays).vector_selection = selection.cloned();
        }
    }
    fn set_working_layer(&mut self, layer: Option<OccurrenceHandle>) {
        if self.overlays.working_layer != layer { Arc::make_mut(&mut self.overlays).working_layer = layer; }
    }
    fn set_paper_overlay(&mut self, overlay: Option<layer_render::PaperOverlay>) {
        if self.overlays.paper != overlay {
            let state = Arc::make_mut(&mut self.overlays);
            if state.paper.as_ref().map(|value| &value.paper) != overlay.as_ref().map(|value| &value.paper) {
                state.paper_generation += 1;
            }
            state.paper = overlay;
        }
    }
    fn paper_overlay_ready(&self, paper: &layer_core::paper::PaperBinding) -> bool {
        self.overlays.paper.as_ref().is_some_and(|value| value.paper == *paper)
            && self.report.paper_drawn.load(Ordering::Acquire) == self.overlays.paper_generation
    }
    fn request_region(
        &mut self,
        request: layer_render::RegionTask,
    ) -> Result<bool, Self::Error> {
        if self.region_pending {
            return Ok(false);
        }
        self.send(Command::Region(self.region_generation, request))?;
        self.region_pending = true;
        Ok(true)
    }
    fn cancel_region(&mut self) {
        self.region_generation = self.region_generation.wrapping_add(1);
        self.region_pending = false;
        self.region = None;
        let _ = self.send(Command::CancelRegion(self.region_generation));
    }
    fn take_region(&mut self) -> Option<Result<layer_render::RegionOutput, Self::Error>> {
        self.ready().ok()?;
        self.region.take().map(|result| {
            result.map_err(|message| {
                if message == MEMORY_REFUSED.0 {
                    MEMORY_REFUSED
                } else if message == WORKER_UNAVAILABLE.0 {
                    WORKER_UNAVAILABLE
                } else {
                    BackendError("Region detection failed")
                }
            })
        })
    }
    fn set_selection_outline(&mut self, selection: Option<&layer_core::Selection>) -> Result<(), Self::Error> {
        if self.overlays.selection.as_ref().map(|s| s.content_version().identity())
            != selection.map(|s| s.content_version().identity())
        {
            Arc::make_mut(&mut self.overlays).selection = selection.cloned();
        }
        Ok(())
    }
    fn request_effect_validation(
        &mut self,
        request: layer_render::EffectValidationRequest,
    ) -> Result<bool, Self::Error> {
        if self.effect_validation_pending {
            return Ok(false);
        }
        self.send(Command::EffectValidation(request))?;
        self.effect_validation_pending = true;
        Ok(true)
    }
    fn take_effect_validation(&mut self) -> Option<layer_render::EffectValidationResult> {
        self.ready().ok()?;
        self.effect_validation.take()
    }
    fn set_telemetry_enabled(&mut self, enabled: bool) {
        if self.telemetry_enabled != enabled {
            self.telemetry_enabled = enabled;
            let _ = self.send(Command::Telemetry(enabled));
        }
    }
    fn telemetry(&self) -> layer_render::RendererTelemetry {
        let mut observed = self.observed_telemetry.borrow_mut();
        if let Ok(latest) = self.telemetry.try_lock() { observed.clone_from(&latest); }
        let mut telemetry = observed.clone();
        if let Some(gpu) = &self.snapshot_gpu {
            telemetry.memory = gpu.memory_snapshot().or(telemetry.memory);
            telemetry.memory_budget = gpu.budget_snapshot().or(telemetry.memory_budget);
        }
        telemetry.frame_rate = self.clock.frame_rate((self.platform.monotonic_ns)());
        telemetry
    }
    fn request_thumbnail(
        &mut self,
        id: u64,
        target: layer_render::ThumbnailTarget,
    ) -> Result<(), Self::Error> {
        self.send(Command::Thumbnail(id, target))
    }
    fn take_thumbnail(&mut self) -> Option<Result<ReadbackImage, Self::Error>> {
        self.thumbnails.pop_front().map(Ok)
    }
    fn request_brush_stamp(&mut self, id:u64, request:&layer_render::BrushStampRequest) -> Result<bool,Self::Error> {
        self.send(Command::BrushStamp(id,request.clone()))?;
        Ok(true)
    }
    fn take_brush_stamp(&mut self) -> Option<Result<ReadbackImage,Self::Error>> {
        if self.ready().is_err() { return Some(Err(BackendError("GPU worker failed"))); }
        self.brush_stamps.pop_front().map(|result|result.map_err(|_|BackendError("Brush preview failed")))
    }
    fn cancel_brush_stamp(&mut self) { let _ = self.send(Command::CancelBrushStamp); }
    fn set_brush_stamp_moving(&mut self, moving: bool) { let _ = self.send(Command::BrushStampMoving(moving)); }
    fn request_effect_analysis(&mut self, query: layer_core::ArtworkQuery) -> Result<bool, Self::Error> {
        if self.analysis_job.is_some() || self.analysis_candidate.is_some() { return Ok(false); }
        let (sender, receiver) = mpsc::channel();
        self.send(Command::Analysis(query, sender))?;
        self.analysis_job = Some(WorkerJob::Preparing(receiver));
        Ok(true)
    }
    fn take_effect_analysis(&mut self) -> Option<Result<(), Self::Error>> {
        let result = match self.analysis_job.as_mut()?.ready() {
            Ok(Some(job)) => job.take()?,
            Ok(None) => return None,
            Err(error) => { self.analysis_job = None; return Some(Err(error)); }
        };
        self.analysis_job = None;
        Some(result.map(|candidate| self.analysis_candidate = Some(candidate)).map_err(|_| BackendError("Could not update the adjustment")))
    }
    fn accept_effect_analysis(&mut self) -> Result<(), Self::Error> {
        if let Some(candidate) = self.analysis_candidate.take() { self.send(Command::AcceptAnalysis(candidate))?; }
        Ok(())
    }
    fn cancel_effect_analysis(&mut self) { self.analysis_job = None; self.analysis_candidate = None; }
    fn retain_effect_analyses(&mut self, layers: &[OccurrenceHandle]) -> Result<(), Self::Error> {
        self.send(Command::RetainAnalyses(layers.to_vec()))
    }
    fn request_snapshot(&mut self, request: layer_render::SnapshotRequest) -> Result<bool, Self::Error> {
        if self.snapshot_job.is_some() { return Ok(false); }
        let (sender, receiver) = mpsc::channel();
        self.send(Command::Snapshot(request, sender))?;
        self.snapshot_job = Some(WorkerJob::Preparing(receiver));
        Ok(true)
    }
    fn take_snapshot(&mut self) -> Option<Result<layer_render::SnapshotResult, Self::Error>> {
        let result = match self.snapshot_job.as_mut()?.ready() {
            Ok(Some(job)) => job.take()?,
            Ok(None) => return None,
            Err(error) => { self.snapshot_job = None; return Some(Err(error)); }
        };
        self.snapshot_job = None;
        Some(result.map_err(|_| BackendError("Could not complete the operation")))
    }
    fn cancel_snapshot(&mut self) { self.snapshot_job = None; }
    fn request_color_sample(
        &mut self,
        request: layer_render::ColorSampleRequest,
    ) -> Result<bool, Self::Error> {
        if self.color_sample_pending {
            return Ok(false);
        }
        self.send(Command::ColorSample(request))?;
        self.color_sample_pending = true;
        Ok(true)
    }
    fn take_color_sample(&mut self) -> Option<Result<layer_render::ColorSample, Self::Error>> {
        self.ready().ok()?;
        self.color_sample
            .take()
            .map(|result| result.map_err(|_| BackendError("Color sample unavailable")))
    }
    type Error = BackendError;
    fn tip_outline(&self, asset: &AssetId) -> Option<&TipOutline> {
        self.brush_sources.get(asset).map(|source| source.outline.as_ref())
    }
    fn tip_bounds(&self, asset: &AssetId) -> Option<layer_render::TipBounds> {
        self.brush_sources.get(asset).map(|source| source.bounds)
    }
    fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> {
        Ok(())
    }
    fn prepare_asset(&mut self, asset: &AssetId, image: HostImage<'_>) -> Result<(), Self::Error> {
        let row = (image.width as usize)
            .checked_mul(image.format.channels() as usize)
            .ok_or(BackendError("Invalid source image"))?;
        let stride = image.stride as usize;
        let size = stride
            .checked_mul(image.height as usize)
            .ok_or(BackendError("Invalid source image"))?;
        if image.width == 0 || image.height == 0 || stride < row || image.bytes.len() < size {
            return Err(BackendError("Invalid source image"));
        }
        self.brush_sources.remove(asset);
        self.send(Command::RawAsset {
            id: asset.clone(),
            width: image.width,
            height: image.height,
            stride: image.stride,
            format: image.format,
            bytes: image.bytes[..size].to_vec(),
        })
    }
    fn prepare_project_asset(
        &mut self,
        asset: &AssetId,
        source: layer_core::ProjectAsset,
    ) -> Result<(), Self::Error> {
        let source = layer_core::ProjectAsset::from_packed(source.extent, source.format, source.bytes)
            .map_err(|_| BackendError("Invalid source image"))?;
        if self
            .brush_sources
            .get(asset)
            .is_some_and(|existing| !Arc::ptr_eq(&existing.image.bytes, &source.bytes))
        {
            self.brush_sources.remove(asset);
        }
        self.send(Command::Asset(asset.clone(), source))
    }
    fn release_asset(&mut self, asset: &AssetId) {
        self.brush_sources.remove(asset);
        let _ = self.send(Command::Release(asset.clone()));
    }
    fn submit(&mut self, packet: FramePacket<'_>) -> Result<(), Self::Error> {
        let Some(geometry) = self.geometry else {
            return Err(BackendError("Canvas not allocated"));
        };
        if self.in_flight.load(Ordering::Acquire) >= self.platform.frames_in_flight {
            return Err(BackendError("Canvas frame queue full"));
        }
        match packet.selection_overlays {
            Some(visibility) if visibility != self.selection_overlays.as_ref() => self.selection_overlays = Arc::new(visibility.clone()),
            None if *self.selection_overlays != layer_core::authored::SelectionOverlays::default() => self.selection_overlays = Arc::default(),
            _ => (),
        }
        if let Some(log) = layer_core::run_log::running() { log.drawing(packet.document_extent); }
        note_view(&packet.view);
        self.guarded_rasters.retain(|(raster, _)| raster.try_data().is_none());
        let owner = |target| packet.dab_batches.iter().find(|batch| batch.target == target
            && (batch.stroke_end || matches!(batch.kind, layer_render::DabBatchKind::RasterOperation(_)))).map_or(layer_core::StrokeId(0), |batch| batch.stroke_id);
        let stamp_publication = packet.stamp_publication.map(|(target, revision)| (target, revision.clone()));
        let mut pending_rasters = PendingRasters::default();
        for (target, raster) in (if packet.commit_rasters {
            frame_rasters(packet.scene)
        } else {
            Vec::new()
        })
        .into_iter()
            .chain(
                packet
                    .commit_rasters
                    .then(|| stamp_publication.clone())
                    .flatten()
                    .filter(|(_, raster)| raster.try_data().is_none()),
            )
        {
            if self.guarded_rasters.iter().any(|(guarded, _)| *guarded == raster) { continue; }
            self.guarded_rasters.push((raster.clone(), owner(target)));
            pending_rasters.0.push((raster, owner(target)));
        }
        let input_order = if self.present_frames {
            input_frame_order(&mut self.input_order, packet.dabs.len(), packet.dab_batches.iter().any(|batch| batch.stroke_end))
        } else { 0 };
        #[cfg_attr(target_arch="wasm32",expect(clippy::arc_with_non_send_sync,reason="Shared scene ownership includes single-threaded Wasm Liquify fields"))]
        let scene = Arc::new(packet.scene.snapshot());
        let frame = Frame {
            overlays: self.overlays.clone(),
            time_seconds: packet.time_seconds,
            view: packet.view,
            extent: packet.document_extent,
            scene,
            inspect_mask: packet.inspect_mask,
            transform_preview: self.transform_preview.clone(),
            fill_preview: self.fill_preview.clone(),
            fill_reveal: self.fill_reveal,
            canvas_transition: self.canvas_transition,
            live_edit_frame: self.live_edit_frame,
            scene_preview_active: self.scene_preview_active,
            selection_overlays: self.selection_overlays.clone(),
            pending_rasters,
            memory_refusals: self.memory_refusals,
            dabs: self
                .shared_dabs
                .take()
                .filter(|s| s.len() == packet.dabs.len())
                .unwrap_or_else(|| Arc::from(packet.dabs)),
            batches: packet.dab_batches.to_vec(),
            restore_rasters: packet.restore_rasters.to_vec(),
            stamp_publication,
            reset: packet.reset_layers,
            input_order,
            composite: packet.composite_all,
            commit_rasters: packet.commit_rasters,
            blend_space: packet.blend_space,
            present: self.present_frames,
            chrome: self.chrome_presentation(),
            aim: self.aim,
            held: Default::default(),
            ink: std::mem::take(&mut self.ink),
            draw: self.draws + 1,
            #[cfg(any(test, feature = "bench"))]
            queued_ns: (self.platform.monotonic_ns)(),
        };
        self.in_flight.fetch_add(1, Ordering::Release);
        self.wake.canvas_frame_queued();
        self.settling_view = None;
        let stamp_end = packet.commit_rasters
            && packet.dab_batches.iter().any(|b| {
                b.kind == layer_render::DabBatchKind::Persistent
                    && b.style.uses_stamp_storage()
                    && b.stroke_end
            });
        let healing_end = packet.dab_batches.iter().any(|b| b.stroke_end && b.style.execution.heals());
        self.settling_roots = if healing_end || stamp_end {
            frame.pending_rasters.0.iter().map(|(raster, _)| raster.clone()).collect()
        } else {
            Vec::new()
        };
        let presentation = self.present_frames.then(|| Presentation {
            view: packet.view, geometry, cursor: self.cursor.clone(), picker: self.picker,
        });
        let aim = frame.aim;
        self.draws = frame.draw;
        if let Err(e) = self.send(Command::Frame(Box::new(frame), presentation)) {
            self.in_flight.fetch_sub(1, Ordering::Release);
            self.wake.canvas_frames_submitted(1);
            return Err(e);
        }
        self.clock.frame_submitted();
        self.first_frame_sent = true;
        self.sent = Some(aim);
        self.canvas_transition_dirty = false;
        Ok(())
    }
}

#[cfg(any(test, feature = "test-support"))]
pub struct DetachedWorker {
    commands: mpsc::Receiver<Command>,
    _chrome: mpsc::Receiver<ChromeUpdate>,
    replies: mpsc::Sender<Reply>,
    report: Arc<FrameReport>,
    in_flight: Arc<AtomicUsize>,
    wake: Arc<dyn WakeHost>,
    startup_generation: u64,
    startup_generations: Vec<u64>,
    live_colors_requests: Vec<u64>,
    launch_requests: Vec<Option<u64>>,
    pending_launch: Option<LaunchRequest>,
    presents_launches: bool,
    hdr_views: Vec<(Option<layer_core::color::hdr::SdrRendition>, bool)>,
    hidden: bool,
    frames: usize,
    views: Vec<ViewState>,
    artwork_captures: usize,
    artwork_capture_texture: Option<wgpu::Texture>,
    held_barriers: Option<Vec<BarrierRequest>>,
    held_snapshots: Option<Vec<(layer_render::SnapshotRequest, SnapshotReply)>>,
    held_regions: Option<Vec<(u64, layer_render::RegionTask)>>,
    held_selection_paints: Option<Vec<(u64, layer_render::SelectionPaint)>>,
    snapshot_gpu: Option<layer_render_wgpu::snapshot::SnapshotGpu>,
    held_color_prepares: Option<Vec<mpsc::Sender<Result<(), String>>>>,
    publishes_backing: bool,
    held_backing: Option<Vec<Frame>>,
    live_frames: Option<Vec<detached_test_support::LoggedPacket>>,
    held_live_outcomes: VecDeque<layer_render::LiveEditOutcome>,
    held_frames: Option<Vec<Frame>>,
    proof_lut: Option<Arc<layer_color::ProofLut>>,
    color_samples: Vec<u64>,
    showing: AtomicBool,
    hold_presented: AtomicBool,
    hold_whole: AtomicBool,
    last_document: std::sync::Mutex<Option<(u64, layer_core::PortableId)>>,
}

#[cfg(any(test, feature = "test-support"))]
impl DetachedWorker {
    pub fn answer_color_samples(&mut self, rgba: [f32; 4]) {
        for request_id in self.color_samples.drain(..) { let _ = self.replies.send(Reply::ColorSample(Ok(layer_render::ColorSample { request_id, rgba, layer: None }))); }
    }
    pub fn hold_snapshots(&mut self) { self.held_snapshots.get_or_insert_with(Vec::new); }
    pub fn answer_snapshots(&mut self, answer: impl Fn(&layer_render::SnapshotRequest) -> Result<layer_render::SnapshotResult, String>) -> usize {
        let held = self.held_snapshots.as_mut().map(std::mem::take).unwrap_or_default();
        for (request, sender) in &held { let _ = sender.send(Ok(layer_render_wgpu::snapshot::SnapshotJob::finished(answer(request)))); }
        held.len()
    }
    pub fn hold_regions(&mut self) { self.held_regions.get_or_insert_with(Vec::new); }
    pub fn answer_regions(&mut self, answer: impl Fn(&layer_render::RegionTask) -> Result<layer_render::RegionOutput, String>) -> usize {
        let held = self.held_regions.as_mut().map(std::mem::take).unwrap_or_default();
        for (generation, task) in &held { let _ = self.replies.send(Reply::Region(*generation, answer(task))); }
        if !held.is_empty() { self.wake.wake_canvas(); }
        held.len()
    }
    pub fn hold_selection_paint(&mut self) { self.held_selection_paints.get_or_insert_with(Vec::new); }
    pub fn answer_selection_paint(&mut self, answer: impl Fn(&layer_render::SelectionPaint) -> Option<Result<layer_render::SelectionPaintResult, String>>) -> usize {
        let held = self.held_selection_paints.as_mut().map(std::mem::take).unwrap_or_default();
        for (generation, update) in &held {
            let _ = self.replies.send(Reply::SelectionPaintAck(*generation, Ok(true)));
            if let Some(result) = answer(update) { let _ = self.replies.send(Reply::SelectionPaint(*generation, result)); }
        }
        if !held.is_empty() { self.wake.wake_canvas(); }
        held.len()
    }
    pub fn install_snapshot_gpu(&mut self, gpu: layer_render_wgpu::snapshot::SnapshotGpu) {
        self.snapshot_gpu = Some(gpu.clone());
        let _ = self.replies.send(Reply::Initialized(Default::default(), Default::default(), gpu, Default::default()));
        self.wake.wake_canvas();
    }
    pub fn hold_color_prepare(&mut self) { self.held_color_prepares.get_or_insert_with(Vec::new); }
    pub fn answer_color_prepare(&mut self, result: Result<(), String>) -> usize {
        let held = self.held_color_prepares.as_mut().map(std::mem::take).unwrap_or_default();
        for reply in &held { let _ = reply.send(result.clone()); }
        if !held.is_empty() { self.wake.wake_canvas(); }
        held.len()
    }
    pub fn hold_barriers(&mut self) { self.held_barriers.get_or_insert_with(Vec::new); }
    pub fn release_barriers(&mut self) -> usize {
        let held = self.held_barriers.take().unwrap_or_default();
        for request in &held { request.value.complete(Ok(())); }
        held.len()
    }
    pub fn handle_commands(&mut self) {
        while let Ok(command) = self.commands.try_recv() {
            match command {
                Command::FrameBarrier(request) => if let Some(held) = &mut self.held_barriers { held.push(request) },
                Command::Present(Some(presentation)) => self.views.push(presentation.view),
                Command::CaptureArtwork(reply) => {
                    self.artwork_captures += 1;
                    reply.send(self.artwork_capture_texture.clone());
                }
                Command::Snapshot(request, sender) => if let Some(held) = &mut self.held_snapshots { held.push((request, sender)) },
                Command::Region(generation, task) => if let Some(held) = &mut self.held_regions { held.push((generation, task)) },
                Command::SelectionPaint(generation, update) => if let Some(held) = &mut self.held_selection_paints { held.push((generation, update)) },
                Command::PrepareColor(request) => if let Some(held) = &mut self.held_color_prepares { held.push(request.reply) },
                Command::AdoptColor(id) => if let Some(gpu) = self.snapshot_gpu.clone() {
                    let _ = self.replies.send(Reply::ColorAdopted(id, Default::default(), gpu, Default::default()));
                    self.wake.wake_canvas();
                },
                Command::DiscardColor(_, reply) => {
                    let _ = reply.send(());
                    self.wake.wake_canvas();
                },
                Command::Startup(generation, _) => {
                    self.startup_generation = generation;
                    self.startup_generations.push(generation);
                }
                Command::RequireLiveColors(generation) => {
                    self.live_colors_requests.push(generation);
                }
                Command::LaunchFrame(request) => {
                    self.launch_requests.push(request.as_ref().map(|request| request.frame));
                    self.pending_launch = request;
                    if self.presents_launches { self.complete_launch_frame(); }
                }
                Command::Frame(frame, _) => match &mut self.held_frames {
                    Some(held) => held.push(*frame),
                    None => self.finish_frame(*frame),
                },
                Command::HdrView(rendition, preview_sdr) => self.hdr_views.push((rendition, preview_sdr)),
                Command::Proof(lut, _, _, reply) => {
                    self.proof_lut = lut;
                    reply.send(Ok(()));
                }
                Command::Hidden(hidden) => self.hidden = hidden,
                Command::ColorSample(request) => self.color_samples.push(request.request_id),
                Command::Stop | Command::Park(_) => self.held_backing.iter_mut().for_each(Vec::clear),
                _ => {}
            }
        }
        self.report.settled.store(true, Ordering::Release);
        self.report.handled.store(self.report.sent.load(Ordering::Acquire), Ordering::Release);
    }
    pub fn release_wake(&self) -> bool {
        self.report.owner_parked.swap(false, Ordering::SeqCst)
    }
    pub fn settle_merge(&self, settling: bool) {
        self.report.settling.store(settling, Ordering::Release);
    }
    pub fn report_startup(&self, progress: layer_render_wgpu::StartupProgress) {
        let _ = self.replies.send(Reply::Startup(self.startup_generation, progress));
        self.wake.wake_canvas();
    }
    pub fn fail(&self, error: &str) {
        let _ = self.replies.send(Reply::Error(error.into()));
        self.wake.wake_canvas();
    }
    pub fn received_retain_analyses(&self) -> bool {
        while let Ok(command) = self.commands.try_recv() {
            if matches!(command, Command::RetainAnalyses(_)) {
                return true;
            }
        }
        false
    }
    pub(super) fn sync_presented_receipt(&self) {
        let next = (self.showing.load(Ordering::Acquire) && !self.hold_presented.load(Ordering::Acquire))
            .then(|| *self.last_document.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
            .flatten()
            .map(|document| PresentedReceipt { document, complete: !self.hold_whole.load(Ordering::Acquire) });
        if self.report.set_presented_receipt(next) {
            self.wake.wake_canvas();
        }
    }
    pub fn show_drawing(&self) {
        self.showing.store(true, Ordering::Release);
        self.report.showing_drawing.store(true, Ordering::Release);
        self.report.glass_ready.store(true, Ordering::Release);
        self.sync_presented_receipt();
    }
    pub fn show_navigator(&self) {
        self.report.showing_navigator.store(true, Ordering::Release);
    }
    pub fn set_drawing_whole(&self, whole: bool) {
        self.hold_whole.store(!whole, Ordering::Release);
        self.sync_presented_receipt();
    }
    pub fn set_drawing_presented(&self, presented: bool) {
        self.hold_presented.store(!presented, Ordering::Release);
        self.sync_presented_receipt();
    }
    pub fn set_glass_ready(&self, ready: bool) {
        self.report.glass_ready.store(ready, Ordering::Release);
    }
    pub fn replace_presenter(&self) {
        self.report.presenter_generation.fetch_add(1, Ordering::AcqRel);
        self.pending_launch_cancel();
    }
    fn pending_launch_cancel(&self) {
        wake_canvas(&self.wake, &Arc::new(ChromeStatus::new(0)));
    }
    pub fn hold_picture_until(&self, due: web_time::Instant) {
        publish_host_demand(&self.report, FrameDemand::WaitUntil(due), &self.wake, &Arc::new(ChromeStatus::new(0)));
    }
    pub fn take_frames(&mut self) -> usize { std::mem::take(&mut self.frames) }
    pub fn artwork_captures(&self) -> usize { self.artwork_captures }
    pub fn take_views(&mut self) -> Vec<ViewState> { std::mem::take(&mut self.views) }
    pub fn set_artwork_capture_texture(&mut self, texture: Option<wgpu::Texture>) {
        self.artwork_capture_texture = texture;
    }
    pub fn take_startup_generations(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.startup_generations)
    }
    pub fn take_live_colors_requests(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.live_colors_requests)
    }
    pub fn proof_lut(&self) -> Option<Arc<layer_color::ProofLut>> {
        self.proof_lut.clone()
    }
    pub fn take_launch_requests(&mut self) -> Vec<Option<u64>> {
        std::mem::take(&mut self.launch_requests)
    }
    pub fn present_launches(&mut self) {
        self.presents_launches = true;
        self.complete_launch_frame();
    }
    pub fn complete_launch_frame(&mut self) -> bool {
        let Some(request) = self.pending_launch.take() else { return false };
        let _ = self.replies.send(Reply::LaunchPresented(request));
        true
    }
    pub fn frames_in_flight(&self) -> Arc<AtomicUsize> {
        Arc::clone(&self.in_flight)
    }
    pub fn report_display_headroom(&self, headroom: f32) {
        let _ = self.replies.send(Reply::DisplayHeadroom(headroom));
    }
    pub fn hidden(&self) -> bool {
        self.hidden
    }
    pub fn take_hdr_views(&mut self) -> Vec<(Option<layer_core::color::hdr::SdrRendition>, bool)> {
        std::mem::take(&mut self.hdr_views)
    }
}

#[derive(Clone)]
struct LaunchRequest {
    frame: u64,
    owner: u64,
    completion: Arc<LaunchCompletion>,
}
impl LaunchRequest {
    fn new(frame: u64, owner: u64) -> Self {
        Self {frame, owner, completion: Arc::new(LaunchCompletion::default())}
    }
    fn matches(&self, receipt: &Self) -> bool { Arc::ptr_eq(&self.completion, &receipt.completion) }
}
#[derive(Default)]
struct LaunchFrame {
    requested: Option<LaunchRequest>,
    submitted: bool,
}
impl LaunchFrame {
    fn request(&mut self, request: Option<LaunchRequest>) {
        self.requested = request;
        self.submitted = false;
    }
    fn submit(&mut self, owner: Option<u64>, ready: bool, presented: Option<Arc<dyn Fn() + Send + Sync>>) -> Option<Arc<LaunchCompletion>> {
        if self.submitted || !ready { return None; }
        let request = self.requested.as_ref()?;
        if owner != Some(request.owner) { return None; }
        self.submitted = true;
        if let Some(presented) = presented { request.completion.wake_when_ready(presented); }
        Some(request.completion.clone())
    }
    fn waiting(&self) -> bool { self.requested.is_some() && !self.submitted }
    fn take_presented(&mut self) -> Option<LaunchRequest> {
        if !self.submitted || !self.requested.as_ref()?.completion.ready() { return None; }
        self.submitted = false;
        self.requested.take()
    }
}

struct WorkerHost {
    platform: CanvasPlatform,
    parent: Box<dyn CanvasParent>,
    transition: Option<CanvasTransition>,
    chrome: Option<Arc<dyn ComposedLayer>>,
    runtime: Arc<dyn RuntimeClock>,
    #[cfg(target_arch = "wasm32")]
    compile_pacer: Option<Rc<CompilePacerState>>,
}

struct Worker {
    platform: CanvasPlatform,
    clock: Arc<FrameClock>,
    runtime: Arc<dyn RuntimeClock>,
    #[cfg(target_arch = "wasm32")]
    compile_pacer: Option<Rc<CompilePacerState>>,
    transition: Option<CanvasTransition>,
    awaiting_switch_handoff: bool,
    last_fade_present_ns: Option<u64>,
    display_rate_hz: u32,
    preparation: Option<Arc<PreparationSignal>>,
    captures: VecDeque<PendingCapture>,
    capture_flights: VecDeque<CaptureFlight>,
    capture_front_waits: bool,
    preparation_wake:Option<layer_host::PreparationWake>,
    watch: layer_host::DeviceWatch,
    device_failure: Option<layer_host::gpu::FailureWake>,
    overlays: Option<Arc<Overlays>>,
    // Drop Vulkan's surface before the wl_surface (field declaration order).
    surface: WorkerSurface,
    instance: wgpu::Instance,
    child: Box<dyn CanvasSurface>,
    renderer: WgpuRasterizer,
    presenter: ViewportPresenter,
    document_capture: Option<ViewportPresenter>,
    prepared_color: Option<color::Prepared>,
    color_preparation: Option<color::Preparation>,
    config: wgpu::SurfaceConfiguration,
    presentation: SurfacePresentation,
    presented_view: Option<ViewState>,
    presented_at: Option<web_time::Instant>,
    surface_configured: bool,
    view_color: crate::display_color::ViewColor,
    last_view: Option<ViewState>,
    pending_presentation: Option<Presentation>,
    surround: [f32; 4],
    backdrop_hold: bool,
    geometry: Option<Geometry>,
    geometry_changed: bool,
    wake: Arc<dyn WakeHost>,
    chrome_layer: Option<Arc<dyn ComposedLayer>>,
    chrome_overlay: Option<Box<dyn ComposedOverlay>>,
    shown_chrome: u64,
    elevated_idle_deadline_ns: Option<u64>,
    navigator: NavigatorSurface,
    probe_info: Arc<std::sync::Mutex<Option<SurfaceProbeInfo>>>,
    drawn: u64,
    picker: Option<layer_render::ColorPickerOverlay>,
    cursor: Vec<CursorSegment>,
    overviews: Vec<layer_render_wgpu::OverviewPlacement>,
    pending_present: bool,
    pending_canvas_present: bool,
    pending_aim: FrameAim,
    presented_serial: Option<u64>,
    hdr: HdrPresentation,
    hdr_float_supported: bool,
    sdr_described: bool,
    hdr_attempted: bool,
    hdr_rendition: Option<layer_core::color::hdr::SdrRendition>,
    hdr_headroom_active: Option<bool>,
    screen_reported: Option<u64>,
    last_canvas_draw: Option<web_time::Instant>,
    deferred_chrome_deadline: Option<web_time::Instant>,
    chrome: ChromeHandoff,
    chrome_requests: ChromeRequests,
    presented_chrome: Arc<ChromeStatus>,
    initial_completion: Option<Arc<AtomicBool>>,
    launch_frame: LaunchFrame,
    backing_publications: Vec<layer_core::raster::RasterRevision>,
    hidden: bool,
    carried: PendingRasters,
    report: Arc<FrameReport>,
    live_candidates: LiveCandidatePresentation,
    rendered_live_preview: Option<layer_core::StrokeId>,
}
impl Worker {
    fn flush_brush_source_deltas(&mut self, reply: &Replies) -> Result<(), String> {
        let deltas = self.renderer.take_brush_source_deltas();
        if !deltas.is_empty() {
            reply.send(Reply::BrushSources(deltas)).map_err(error)?;
        }
        Ok(())
    }
    async fn run(
        mut self,
        (receiver, chrome_requests, reply): (
            &CommandInbox,
            &mpsc::Receiver<ChromeUpdate>,
            &mpsc::Sender<Reply>,
        ),
        worker_telemetry: &std::sync::Mutex<layer_render::RendererTelemetry>,
        count: &Arc<AtomicUsize>,
        report: &Arc<FrameReport>,
        wait: &WorkerWait,
        #[cfg(any(test, feature = "bench"))] worker_stats: Option<Arc<std::sync::Mutex<crate::timing::Stats>>>,
    ) -> Result<(), String> {
        self.renderer.set_yield_cutoff(Arc::clone(&report.yield_cutoff));
        let reply = &Replies { sender: reply.clone(), wake: self.wake.clone(), status: self.presented_chrome.clone() };
        if reply.send(Reply::Initialized(
            self.view_color,
            self.renderer.take_brush_sources_baseline(),
            self.renderer.snapshot_gpu(),
            self.renderer.shader_activity(),
        )).is_err() {
            return Ok(());
        }
        self.report_display(reply)?;
        #[cfg(any(test, feature = "bench"))]
        let mut timing = crate::timing::Timing::new(self.renderer.device(), worker_stats, self.platform);
        let mut telemetry_enabled = false;
        let mut startup_input = None;
        let mut startup_generation = None;
        let mut require_live_colors = None;
        let mut startup_progress = layer_render_wgpu::StartupProgress::default();
        let mut snap_loading = None;
        let mut document_capture_warmed = false;
        let mut pending_frames: VecDeque<Box<Frame>> = VecDeque::new();
        let mut frame_barrier: Option<BarrierRequest> = None;
        let mut park = None;
        let mut deferred: VecDeque<Command> = VecDeque::new();
        let mut selection_generation = 0;
        let mut pending_selection_paint: Option<(u64, layer_render::SelectionPaint)> = None;
        let mut region_generation = 0;
        let mut outline_map_generation = 0;
        let mut look_generation = 0;
        let mut pending_thumbnails = VecDeque::new();
        let mut thumbnail_progress = false;
        let mut thumbnail_waiting = false;
        let mut pending_stamp = None;
        let mut stamp_flight = false;
        let mut last_canvas_frame = self.runtime.now_ns();
        let mut unsampled_frame = false;
        let mut document_drawn = false;
        let mut demand = Demand::Runnable;
        let mut command_streak = 0;
        loop {
            let next_demand = std::mem::replace(&mut demand, Demand::Runnable);
            if wait.will_yield(next_demand) {
                self.flush_host_if_free(!pending_frames.is_empty(), report, #[cfg(any(test, feature = "test-support"))] count)?;
            }
            wait.park(next_demand).await;
            self.advance_captures().await;
            self.advance_color();
            let reserve = command_streak >= SERVICE_RESERVE;
            let preparation_progress = self.renderer.preparation_progress();
            if !matches!(self.chrome.first, FirstChrome::Granted | FirstChrome::Submitted) {
                for request in chrome_requests.try_iter().take(STEP_BUDGET as usize) {
                    match request {
                        ChromeUpdate::Current(chrome, after_input) => {
                            if self.chrome.first == FirstChrome::Visible {
                                self.chrome_requests.request(chrome, after_input);
                            } else {
                                self.set_chrome(&chrome)?;
                            }
                        },
                        ChromeUpdate::Initial(chrome) => if self.chrome.grant(chrome.revision) {
                            self.apply_chrome(&chrome, false);
                            self.pending_present = true;
                            break;
                        },
                    }
                }
            }
            self.apply_pending_chrome()?;
            if let Some(failure) = self.watch.failure() {
                return Err(failure);
            }
            self.child.dispatch()?;
            self.sync_compilation_hidden();
            self.sync_hdr_headroom_request();
            if let Some(frame) = self.launch_frame.take_presented() {
                reply.send(Reply::LaunchPresented(frame)).map_err(error)?;
            }
            if self.chrome.first == FirstChrome::Submitted && self.child.take_initial_commit() {
                self.complete_initial_chrome()?;
            }
            self.prepare_initial_chrome();
            let (revision, screen) = self.child.screen_color();
            if self.screen_reported != Some(revision) {
                self.screen_reported = Some(revision);
                if std::mem::replace(&mut self.hdr.headroom, screen.headroom()) != self.hdr.headroom {
                    self.show_hdr_view(reply)?;
                }
                reply.send(Reply::Screen(screen)).map_err(error)?;
            }
            if let Some((_, document, brush, transform)) = &startup_input
                && self
                    .renderer
                    .startup_needs_update(document, brush, *transform)
            {
                self.sync_uses_glass();
                let presenter = &mut self.presenter;
                self.renderer
                    .prepare_startup_with_presenter(document, brush, *transform, |renderer| {
                        let _ = presenter.prepare_chrome(renderer);
                    })
                    .map_err(error)?;
            }
            if require_live_colors.is_some() && require_live_colors == startup_generation {
                require_live_colors = None;
                let _ = self.renderer.live_colors_ready();
            }
            let mut progress = self.renderer.poll_startup().map_err(error)?;
            self.flush_brush_source_deltas(reply)?;
            let presenter_ready = self.prepare_and_report_glass(report);
            if let Some(failure) = self.presenter.required_error(&self.renderer) {
                return Err(failure);
            }
            progress.canvas_ready &= presenter_ready;
            progress.brush_ready &= presenter_ready;
            progress.live_colors_ready &= presenter_ready;
            progress.complete &= presenter_ready;
            if progress.canvas_ready && !document_capture_warmed {
                document_capture_warmed = true;
                self.warm_document_capture();
            }
            if let Some(generation) = startup_generation {
                if progress != startup_progress {
                    startup_progress = progress;
                    reply
                        .send(Reply::Startup(generation, progress))
                        .map_err(error)?;
                }
                if progress.complete {
                    startup_input = None;
                }
                if progress.complete && progress.live_colors_ready {
                    startup_generation = None;
                }
            }
            if let Some(view) = self.last_view {
                let had_pending = self.renderer.has_pending_submission();
                match self.renderer.poll_pending(view) {
                    Err(refused) if WgpuRasterizer::is_memory_refusal(&refused) => while let Some(refusal) = self.renderer.take_refused_stroke() {
                        report.refuse(Refusal { number: 0, stroke: refusal.stroke, drawn: refusal.drawn, hits: refusal.hits, steps: false });
                    },
                    result => result.map_err(error)?,
                }
                if had_pending {
                    self.note_polled_present(view);
                    if !self.renderer.has_pending_submission() && self.renderer.host_frame_demand() == FrameDemand::Work {
                        wake_canvas(&self.wake, &self.presented_chrome);
                    }
                    self.check_backing_publications();
                    self.report_frame(report);
                }
            }
            let admitted = admit_frame(None, &mut pending_frames,
                |frame| self.draw_ready_frame(frame, &startup_progress, report, #[cfg(any(test, feature = "bench"))] &mut timing))?;
            self.flush_brush_source_deltas(reply)?;
            if admitted != 0 {
                last_canvas_frame = self.runtime.now_ns();
                document_drawn = true;
                unsampled_frame = true;
                self.release_frames(report, count, admitted);
                self.check_backing_publications();
            }
            if frame_barrier.is_some() && pending_frames.is_empty() && !self.renderer.has_pending_submission() {
                let request = frame_barrier.take().unwrap();
                request.value.complete(Ok(()));
            }
            let deferred_open = frame_barrier.is_none() && document_drawn;
            let queued = if reserve {
                None
            } else if deferred_open && deferred.front().is_some_and(|command| command.ready_after_frames(!pending_frames.is_empty())) {
                Some(deferred.pop_front().unwrap())
            } else {
                match receiver.try_recv() {
                    Ok(command) => Some(command),
                    Err(mpsc::TryRecvError::Empty) => None,
                    Err(mpsc::TryRecvError::Disconnected) => break,
                }
            };
            if queued.is_none() && (self.host_frame().is_none() || !reserve || !receiver.frame_due()) {
                self.flush_present(!pending_frames.is_empty(), report, #[cfg(any(test, feature = "test-support"))] count)?;
            }
            let sample_due = std::mem::take(&mut unsampled_frame) || queued.is_none();
            if telemetry_enabled && sample_due {
                let mut sample = self.renderer.telemetry();
                sample.resident_bytes += self.presenter.proof_storage_bytes();
                if let Ok(mut latest) = worker_telemetry.try_lock() { *latest = sample; }
            }
            if queued.is_none() {
                #[cfg(any(test, feature = "test-support"))]
                timing.presented(self.child.take_presented());
                #[cfg(any(test, feature = "test-support"))]
                timing.camera_feedback(self.child.take_camera_feedback());
                while let Some(image) = self.renderer.take_thumbnail() {
                    reply
                        .send(Reply::Thumbnail(image.map_err(error)?))
                        .map_err(error)?;
                }
                let canvas_idle = pending_frames.is_empty() && !receiver.frame_due() && !self.renderer.has_pending_submission();
                let stamp_image = if canvas_idle {
                    self.renderer.take_brush_stamp()
                } else {
                    self.renderer.take_arrived_brush_stamp()
                };
                if let Some(image) = stamp_image {
                    stamp_flight = false;
                    reply.send(Reply::BrushStamp(image.map_err(error))).map_err(error)?;
                    notify_brush_stamp(&self.wake, &self.presented_chrome);
                }
                if !stamp_flight && canvas_idle
                    && let Some((id,request)) = pending_stamp.as_ref()
                {
                    match self.renderer.request_brush_stamp(*id,request) {
                        Ok(true) => { pending_stamp=None; stamp_flight=true; },
                        Ok(false) => (),
                        Err(failure) => {
                            pending_stamp=None;
                            reply.send(Reply::BrushStamp(Err(error(failure)))).map_err(error)?;
                            notify_brush_stamp(&self.wake, &self.presented_chrome);
                        },
                    }
                }
                if let Some(color) = self.renderer.take_color_sample() {
                    reply
                        .send(Reply::ColorSample(color.map_err(error)))
                        .map_err(error)?;
                }
                if let Some(result) = self.renderer.take_selection_paint() {
                    reply.send(Reply::SelectionPaint(selection_generation, result.map_err(selection_reply_error))).map_err(error)?;
                }
                if let Some(region) = self.renderer.take_region() {
                    reply
                        .send(Reply::Region(region_generation, region.map_err(selection_reply_error)))
                        .map_err(error)?;
                }
                if let Some(map) = self.renderer.take_outline_map() {
                    reply.send(Reply::OutlineMap(outline_map_generation, map)).map_err(error)?;
                }
                if let Some(look) = self.renderer.take_look() { reply.send(Reply::Look(look_generation, look)).map_err(error)?; }
                if let Some(result) = self.renderer.take_effect_validation() {
                    reply.send(Reply::EffectValidation(result)).map_err(error)?;
                }
            }
            let progress = self.renderer.snap_loading_progress();
            if progress != snap_loading {
                snap_loading = progress;
                reply.send(Reply::SnapLoading(progress)).map_err(error)?;
            }
            // A small preview can wait through continuous drawing/navigation.
            // Batching bounds interruption when input resumes during idle work;
            // the quiet period keeps those batches from competing every frame.
            let frame_admissible = self.can_admit_frame(
                frame_barrier.is_some(),
                &pending_frames,
                &startup_progress,
            );
            let between_frames = !frame_admissible && frame_barrier.is_none();
            let quiet_eligible = between_frames && !self.renderer.has_pending_submission();
            let quiet = last_canvas_frame.saturating_add(CANVAS_QUIET.as_nanos() as u64);
            let quiet_ready = queued.is_none() && quiet_eligible && self.runtime.now_ns() >= quiet;
            let thumbnail_ready = quiet_ready && !pending_thumbnails.is_empty();
            let ready = !document_drawn
                && frame_admissible
                && self.renderer.raster_preparation_ready(preparation_progress);
            let next = match queued {
                Some(command) => PreparationCommand::Command(command),
                None if reserve => PreparationCommand::Wait,
                None => preparation_command(receiver, ready, report),
            };
            let mut command = match next {
                PreparationCommand::Command(command) => command,
                PreparationCommand::Closed => break,
                idle => {
                    if thumbnail_ready && thumbnail_waiting && self.renderer.has_ready_decodes() {
                        thumbnail_progress = true;
                        thumbnail_waiting = false;
                    }
                    if !(thumbnail_ready && thumbnail_progress)
                        && !receiver.frame_due()
                        && self.renderer.drain_ready_decodes().map_err(error)?
                        && thumbnail_waiting
                    {
                        thumbnail_progress = true;
                        thumbnail_waiting = false;
                    }
                    if frame_barrier.is_none() && thumbnail_ready && thumbnail_progress
                        && !receiver.frame_due()
                        && let Some(&(id, target)) = pending_thumbnails.front()
                    {
                        let result = self.renderer.prepare_thumbnail_batch(target).and_then(|batch| {
                            if batch.is_ready() {
                                self.renderer.request_thumbnail(id, target).map(|_| layer_render_wgpu::ThumbnailBatch::Ready)
                            } else {
                                Ok(batch)
                            }
                        });
                        self.report_frame(report);
                        match result {
                            Ok(layer_render_wgpu::ThumbnailBatch::Progressed) => {
                                thumbnail_progress = true;
                                thumbnail_waiting = false;
                            }
                            Ok(layer_render_wgpu::ThumbnailBatch::Waiting) => {
                                thumbnail_progress = false;
                                thumbnail_waiting = true;
                            }
                            Ok(layer_render_wgpu::ThumbnailBatch::Ready) => {
                                pending_thumbnails.pop_front();
                                thumbnail_progress = !pending_thumbnails.is_empty();
                                thumbnail_waiting = false;
                            }
                            Err(failure)
                                if thumbnail_error_stops_worker(
                                    &failure,
                                    self.renderer.is_device_lost() || self.watch.failure().is_some(),
                                ) =>
                            {
                                return Err(error(failure));
                            }
                            Err(_) => {
                                pending_thumbnails.pop_front();
                                thumbnail_progress = !pending_thumbnails.is_empty();
                                thumbnail_waiting = false;
                                reply.send(Reply::ThumbnailCancelled(id)).map_err(error)?;
                            }
                        }
                    }
                    if pending_selection_paint.is_some()
                        && between_frames
                        && !receiver.frame_due()
                        && !receiver.command_waiting(&deferred, deferred_open, !pending_frames.is_empty())
                        && self.renderer.selection_paint_step_runnable()
                    {
                        let (generation, update) = pending_selection_paint.take().unwrap();
                        if generation == selection_generation {
                            pending_selection_paint = self.step_selection_paint(generation, update, reply, report)?;
                        }
                    }
                    if (quiet_ready && self.renderer.object_prefetch_runnable() || between_frames && self.renderer.look_runnable())
                        && !receiver.command_waiting(&deferred, deferred_open, !pending_frames.is_empty())
                    {
                        if quiet_ready && self.renderer.object_prefetch_runnable() {
                            self.renderer.step_object_prefetch().map_err(error)?;
                        } else {
                            self.renderer.step_look_work().map_err(error)?;
                        }
                        if let Some(map) = self.renderer.take_outline_map() {
                            reply.send(Reply::OutlineMap(outline_map_generation, map)).map_err(error)?;
                        }
                        if let Some(look) = self.renderer.take_look() { reply.send(Reply::Look(look_generation, look)).map_err(error)?; }
                        self.report_frame(report);
                    }
                    self.clock.expire_presentations((self.platform.monotonic_ns)());
                    let stamp = self.stamp();
                    let mut outlook = self.publish_demand(report, stamp);
                    if outlook.quiet.is_some_and(|quiet| quiet.need.is_none() && quiet.at <= stamp.ns) { outlook = self.report_frame(report); }
                    let now = stamp.ns;
                    let quiet_work = quiet_eligible
                        && ((thumbnail_progress && !pending_thumbnails.is_empty()) || self.renderer.object_prefetch_runnable());
                    let frames_pending = !pending_frames.is_empty();
                    let selection_runnable = between_frames
                        && (self.renderer.look_runnable() || pending_selection_paint.is_some() && self.renderer.selection_paint_step_runnable());
                    let facts = WorkerFacts {
                        work: reserve || matches!(idle, PreparationCommand::Ready) || receiver.command_waiting(&deferred, deferred_open, frames_pending) || self.captures_runnable()
                            || selection_runnable
                            || self.chrome_quiet_due_at(stamp)
                            || self.fade_tick_due_at(now, frames_pending),
                        submission: self.renderer.has_pending_submission(),
                        head: pending_frames.front().map_or(Head::Absent, |frame| self.head(frame, &startup_progress, frame_barrier.is_some())),
                        visible: !self.hidden && self.host_frame().is_none_or(|frame| frame.visible),
                        presenting: (self.pending_present && !self.host_present_spent()) || if self.presenter.uses_glass() { !self.presenter.glass_ready() } else { !self.presenter.chrome_ready() } || !self.chrome.can_present() || self.chrome.first != FirstChrome::Visible
                            || self.child.feedback_pending() || self.clock.presentation_pending() || self.launch_frame.submitted,
                        polls: [quiet_work.then_some(quiet), self.revisit(stamp, frames_pending)],
                    };
                    demand = layer_render_wgpu::classify(&DemandState::worker(now, outlook, facts));
                    command_streak = 0;
                    continue;
                }
            };
            command_streak += 1;
            #[cfg(any(test, feature = "test-support"))]
            if let Command::PendingDependency(reply) = command {
                let missing = pending_frames.front().is_some_and(|frame|
                    frame.pending_rasters.0.iter().any(|(raster, _)| raster.try_data().is_none()));
                let _ = reply.send((pending_frames.len(), missing));
                continue;
            }
            let waits_for_deferred_frame = matches!(command, Command::StampDisplay(_))
                && deferred.iter().any(|earlier| matches!(earlier, Command::Frame(..)));
            if frame_barrier.is_some()
                && (command.waits_behind_a_held_frame() || waits_for_deferred_frame)
            {
                if let Some(presentation) = command.presentation().cloned() {
                    for earlier in &mut deferred {
                        earlier.take_presentation();
                    }
                    self.pending_presentation = Some(presentation);
                    self.apply_presentation()?;
                    self.flush_owed_present(!pending_frames.is_empty(), report, #[cfg(any(test, feature = "test-support"))] count)?;
                }
                deferred.push_back(command);
                continue;
            }
            if !document_drawn
                && matches!(
                    command,
                    Command::Region(..)
                        | Command::SelectionPaint(..)
                        | Command::Thumbnail(..)
                        | Command::Analysis(..)
                        | Command::AcceptAnalysis(..)
                        | Command::RetainAnalyses(..)
                        | Command::Snapshot(..)
                        | Command::ColorSample(_)
                )
            {
                deferred.push_back(command);
                continue;
            }
            if !command.ready_after_frames(!pending_frames.is_empty()) {
                deferred.push_back(command);
                continue;
            }
            if let Some(presentation) = command.take_presentation() { self.pending_presentation = Some(presentation); }
            match command {
                #[cfg(any(test, feature = "test-support"))]
                Command::PendingDependency(_) => unreachable!(),
                Command::StampDisplay(display) => {
                    self.renderer.set_stamp_display(display);
                    if self.renderer.has_pending_submission()
                        && let Some(view) = self.last_view
                    {
                        let _ = self.renderer.poll_pending(view);
                        self.note_polled_present(view);
                        self.flush_owed_present(!pending_frames.is_empty(), report, #[cfg(any(test, feature = "test-support"))] count)?;
                    }
                    self.report_frame(report);
                }
                Command::FrameBarrier(request) => frame_barrier = Some(request),
                Command::HdrView(rendition, preview_sdr) => {
                    if rendition.is_some() && !self.hdr_attempted { self.enable_hdr()?; }
                    self.hdr_rendition = rendition;
                    self.hdr.preview_sdr = preview_sdr;
                    self.sync_hdr_headroom_request();
                    self.renderer.set_ui_rendition(rendition).map_err(error)?;
                    self.show_hdr_view(reply)?;
                }
                Command::LaunchFrame(request) => {
                    self.pending_present |= request.is_some() && self.last_view.is_some();
                    self.launch_frame.request(request);
                }
                Command::Proof(lut, enabled, gamut, reply) => {
                    let result = self.presenter.set_proof(&self.renderer, lut, enabled, gamut).map_err(error);
                    if result.is_ok() { self.pending_present = self.last_view.is_some(); }
                    reply.send(result);
                }
                Command::PrepareColor(request) => self.prepare_color(*request, !pending_frames.is_empty()),
                Command::AdoptColor(id) => {
                    pending_selection_paint = None;
                    self.adopt_color(id, telemetry_enabled)?;
                    startup_input = None;
                    startup_generation = None;
                    require_live_colors = None;
                    startup_progress = layer_render_wgpu::StartupProgress::COMPLETE;
                    document_drawn = true;
                    self.report_frame(report);
                    reply.send(Reply::ColorAdopted(id, self.renderer.take_brush_sources_baseline(), self.renderer.snapshot_gpu(), self.renderer.shader_activity())).map_err(error)?;
                }
                Command::DiscardColor(id, reply) => {
                    self.discard_color(id);
                    let _ = reply.send(());
                    self.wake.wake_canvas();
                }
                Command::MovingLayer(layer) => self.renderer.prepare_moving_layer(layer),
                Command::MovingPixels(pixels) => self.renderer.prepare_moving_pixels(pixels),
                Command::Retouch(retouch) => self.renderer.prepare_retouch(retouch.as_ref()),
                Command::Liquify(targets) => self.renderer.prepare_liquify(targets),
                Command::DiscardWash(target) => self.renderer.discard_wash(target),
                Command::CancelActiveStamp(target, stroke_id) => {
                    if stroke_id.is_transient() {
                        report.invalidated_live_attempt.fetch_max(stroke_id.0, Ordering::AcqRel);
                        self.live_candidates.note_invalidated(stroke_id.0);
                        self.drop_invalidated_live_preview();
                    }
                    for frame in &mut pending_frames {
                        if frame.live_preview_attempt().is_none() {
                            frame.withdraw_stroke_dabs(stroke_id, false);
                        }
                    }
                    self.renderer.cancel_active_stamp(target, stroke_id);
                }
                Command::EndWash(target, pending) => self.renderer.end_wash(target, pending),
                Command::DisplayRate(hertz) => {
                    self.display_rate_hz = hertz;
                    self.renderer.set_display_rate(hertz);
                }
                Command::WatercolorEvaporation(evaporation) => self.renderer.set_watercolor_evaporation(evaporation),
                Command::Regions(regions)=>self.renderer.prepare_regions(regions.as_ref()),
                Command::OutlineMap(generation, wish) => {
                    outline_map_generation = generation;
                    self.renderer.prepare_outline_map(wish.as_ref());
                }
                Command::Look(generation, request) => { look_generation = generation; self.renderer.prepare_look(request.as_ref()); }
                Command::WarmLooks => self.renderer.warm_looks(),
                Command::LoadObjectWeights(bytes) => {
                    if let Err(err) = self.renderer.load_object_weights(bytes) {
                        ctk_loop::report_error(format_args!("Selection model load: {err}"));
                        reply.send(Reply::ObjectWeightsFailed).map_err(error)?;
                    }
                }
                Command::RetireStrokeSources => self.renderer.retire_stroke_sources(),
                Command::Startup(generation, inputs) => {
                    let (document, brush, transform) = *inputs;
                    startup_input = Some((generation, document, brush, transform));
                    startup_generation = Some(generation);
                    startup_progress = Default::default();
                }
                Command::RequireLiveColors(generation) => {
                    require_live_colors = Some(generation);
                }
                Command::FinishStartupCatalog => self.renderer.finish_startup_catalog(),
                Command::PrepareContext(inputs) => {
                    let (document, brush, context) = *inputs;
                    self.renderer.prepare_context(&document, &brush, context);
                }
                Command::SelectionPaint(generation, update) => {
                    if generation != selection_generation { continue; }
                    pending_selection_paint = self.step_selection_paint(generation, update, reply, report)?;
                }
                Command::CancelSelectionPaint(generation) => {
                    selection_generation = generation;
                    pending_selection_paint = None;
                    self.renderer.cancel_selection_paint();
                    self.overlays = None;
                }
                Command::QuickMaskThumbnail(selection) => self.renderer.set_quick_mask_thumbnail(selection.as_ref()),
                Command::CancelRegion(generation) => {
                    region_generation = generation;
                    deferred.retain(|c| !matches!(c, Command::Region(..)));
                    self.renderer.cancel_region();
                }
                Command::Region(generation, request) => {
                    if generation != region_generation { continue; }
                    let result = self.renderer.request_region(request);
                    if !matches!(result, Ok(true)) {
                        reply
                            .send(Reply::Region(generation, Err(result
                                .err()
                                .map(selection_reply_error)
                                .unwrap_or_else(|| "Region detector is busy".into()))))
                            .map_err(error)?;
                    }
                }
                Command::EffectValidation(request) => {
                    let request_id = request.request_id;
                    let result = self.renderer.request_effect_validation(request);
                    if !matches!(result, Ok(true)) {
                        reply
                            .send(Reply::EffectValidation(
                                layer_render::EffectValidationResult {
                                    request_id,
                                    result: Err(result
                                        .err()
                                        .map(error)
                                        .unwrap_or_else(|| "Filter validator busy".into())),
                                },
                            ))
                            .map_err(error)?;
                    }
                }
                Command::Telemetry(enabled) => {
                    telemetry_enabled = enabled;
                    self.renderer.set_telemetry_enabled(enabled);
                }
                Command::BrushStamp(id, request) => { pending_stamp=Some((id,request)); }
                Command::CancelBrushStamp => { pending_stamp=None; stamp_flight=false; self.renderer.cancel_brush_stamp(); }
                Command::BrushStampMoving(moving) => self.renderer.set_brush_stamp_moving(moving),
                Command::Thumbnail(id, target) => {
                    if pending_thumbnails.is_empty() {
                        thumbnail_progress = true;
                        thumbnail_waiting = false;
                    }
                    pending_thumbnails.push_back((id, target));
                }
                Command::Analysis(query, sender) => {
                    let _ = sender.send(layer_render_wgpu::effect_analysis::Job::start(self.renderer.snapshot_gpu(), query));
                }
                Command::AcceptAnalysis(candidate) => { self.renderer.apply_effect_analysis(candidate); self.report_frame(report); },
                Command::RetainAnalyses(layers) => { self.renderer.retain_effect_analyses(&layers).map_err(error)?; self.report_frame(report); },
                Command::Snapshot(request, sender) => {
                    let _ = sender.send(self.renderer.start_snapshot(request).map_err(error));
                }
                Command::ColorSample(request) => {
                    let result = self.renderer.request_color_sample(request);
                    if !matches!(result, Ok(true)) {
                        reply
                            .send(Reply::ColorSample(Err(result
                                .err()
                                .map(error)
                                .unwrap_or_else(|| "Color sampler is busy".into()))))
                            .map_err(error)?;
                    }
                }
                Command::Wake => (),
                Command::PreparationReady => {
                    if let Some(wake) = &self.preparation_wake { wake.take(); }
                    self.check_backing_publications();
                    self.present_navigator()?;
                    if thumbnail_waiting {
                        thumbnail_progress = true;
                        thumbnail_waiting = false;
                    }
                }
                Command::Present(_) => {
                    self.apply_presentation()?;
                    self.pending_present = true;
                    self.flush_owed_present(!pending_frames.is_empty(), report, #[cfg(any(test, feature = "test-support"))] count)?;
                }
                Command::Frame(frame, _) => {
                    self.chrome_requests.considered(frame.input_order);
                    let admitted = admit_frame(Some(frame), &mut pending_frames,
                        |frame| self.draw_ready_frame(frame, &startup_progress, report, #[cfg(any(test, feature = "bench"))] &mut timing))?;
                    self.flush_brush_source_deltas(reply)?;
                    if admitted != 0 {
                        last_canvas_frame = self.runtime.now_ns();
                        document_drawn = true;
                        unsampled_frame = true;
                        if thumbnail_waiting {
                            thumbnail_progress = !pending_thumbnails.is_empty();
                            thumbnail_waiting = false;
                        }
                        self.release_frames(report, count, admitted);
                    }
                }
                Command::Asset(id, asset) => {
                    self.renderer
                        .prepare_project_asset(&id, asset)
                        .map_err(error)?;
                    self.flush_brush_source_deltas(reply)?;
                }
                Command::RawAsset {
                    id,
                    width,
                    height,
                    stride,
                    format,
                    bytes,
                } => {
                    self.renderer
                        .prepare_asset(
                            &id,
                            HostImage { width, height, stride, format, bytes: &bytes },
                        )
                        .map_err(error)?;
                    self.flush_brush_source_deltas(reply)?;
                }
                Command::Release(id) => {
                    self.renderer.release_asset(&id);
                    self.flush_brush_source_deltas(reply)?;
                }
                Command::Capture(color, reply) => self.captures.push_back(PendingCapture { color, reply, presenter: None }),
                Command::CanvasTransition(alpha) => {
                    self.renderer.set_canvas_transition(alpha);
                    self.pending_present |= self.last_view.is_some_and(|view| {
                        self.presenter.needs_present(&self.renderer, view, self.surround)
                    });
                }
                Command::ReducedMotion(reduced) => {
                    if self.presenter.set_reduced_motion(reduced) {
                        self.sync_tab_switch_fading();
                        self.pending_present |= self.last_view.is_some_and(|view| {
                            self.presenter.needs_present(&self.renderer, view, self.surround)
                        });
                    }
                }
                Command::Hidden(hidden) => {
                    if hidden { self.clock.release_presentations(); }
                    self.hidden = hidden;
                    self.sync_compilation_hidden();
                    self.sync_hdr_headroom_request();
                }
                Command::Navigator(target) => {
                    let generation_changed = self.navigator.target.map(|t| t.generation)
                        != target.map(|t| t.generation);
                    if target.is_none() || generation_changed {
                        self.clear_published_navigator();
                    }
                    self.navigator.target = target;
                    self.sync_navigator_visibility();
                    self.report_frame(report);
                    self.present_navigator()?;
                }
                Command::CaptureArtwork(reply) => {
                    self.flush_host_if_free(!pending_frames.is_empty(), report, #[cfg(any(test, feature = "test-support"))] count)?;
                    let texture = self.capture_document_artwork().await;
                    reply.send(texture);
                }
                Command::Stop => break,
                Command::Park(reply) => {
                    self.flush_host_if_free(!pending_frames.is_empty(), report, #[cfg(any(test, feature = "test-support"))] count)?;
                    park = Some(reply);
                    break;
                },
            }
        }
        let undrawn = pending_frames.len() + std::iter::from_fn(|| receiver.try_recv().ok()).chain(deferred)
            .filter(|command| matches!(command, Command::Frame(..))).count();
        self.wake.canvas_frames_submitted(undrawn);
        report.final_barrier.complete(Ok(()));
        if let Some(reply) = park {
            if let Some(transition) = self.transition.take() {
                let mut state = transition.state.lock().unwrap();
                if state.ready { reply.finish(transition.take_value(&mut state)); }
                else { state.forward = Some(reply); }
            } else {
                let intent = reply.0.intent;
                let held = intent.captures_held()
                    .then(|| self.presenter.capture_held(self.renderer.device(), self.renderer.queue()))
                    .flatten();
                reply.finish(Some(NativeTransition {
                    surface: self.surface,
                    instance: self.instance,
                    child: self.child,
                    held,
                    intent,
                    parents: Vec::new(),
                    presented_serial: self.presented_serial,
                }));
            }
        }
        Ok(())
    }
    async fn new(
        WorkerHost {
            platform, parent, transition, chrome, runtime,
            #[cfg(target_arch = "wasm32")]
            compile_pacer,
        }: WorkerHost,
        wake: Arc<dyn WakeHost>,
        clock: Arc<FrameClock>,
        presented_chrome: Arc<ChromeStatus>,
        WorkerSlots { navigator, report, probe }: WorkerSlots,
        color: layer_core::color::DocumentColor,
        localization: &layer_ui::Localizer,
    ) -> Result<Self, String> {
        let requested_intent = transition.as_ref().map(CanvasTransition::intent);
        let requested_reduced_motion = transition.as_ref().is_some_and(CanvasTransition::reduced_motion);
        let (mut child, inherited, held, transition, presented_serial, awaiting_switch_handoff) =
            match transition.as_ref().map(CanvasTransition::take) {
                Some(Some(Some(NativeTransition { surface, mut child, held, intent, presented_serial, .. }))) => {
                    child.set_clock(clock.clone());
                    let held = held.map(|h| h.with_crossfade_distinct(intent == CanvasSwitchIntent::TabSwitch));
                    (child, Some(surface), held, None, presented_serial, intent.captures_held())
                }
                Some(None) => (
                    parent.create_surface(clock.clone())?,
                    None,
                    None,
                    transition,
                    None,
                    requested_intent.is_some_and(CanvasSwitchIntent::captures_held),
                ),
                Some(Some(None)) | None => (
                    parent.create_surface(clock.clone())?,
                    None,
                    None,
                    None,
                    None,
                    false,
                ),
            };
        layer_host::gpu::release_failed_process_gpu(|| {
            if let Some(chrome) = &chrome { chrome.canvas_gpu_lost(); }
        })?;
        let compositor_gpu = child.compositor_gpu()?;
        let launcher_chose_gpu = layer_host::gpu::launcher_chose_gpu(|name| std::env::var_os(name));
        let instance = platform.create_instance();
        let (gpu, surface, config, view_color, hdr_float_supported, hdr_output, sdr_described, ink_shared) =
            if let Some(offscreen_format) = child.offscreen_format() {
                let gpu = layer_host::gpu::process_gpu_headless(
                    &instance,
                    localization,
                    layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance),
                ).await?;
                let hdr_output = if color.depth.is_float() { child.describe_hdr()? } else { None };
                let format = if hdr_output.is_some() { wgpu::TextureFormat::Rgba16Float } else { offscreen_format };
                let config = wgpu::SurfaceConfiguration {
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::COPY_SRC
                        | wgpu::TextureUsages::COPY_DST,
                    format,
                    color_space: wgpu::SurfaceColorSpace::Srgb,
                    width: 1,
                    height: 1,
                    present_mode: wgpu::PresentMode::Mailbox,
                    desired_maximum_frame_latency: 2,
                    alpha_mode: wgpu::CompositeAlphaMode::PreMultiplied,
                    view_formats: vec![],
                };
                (
                    gpu,
                    WorkerSurface::Offscreen { format, texture: None },
                    config,
                    crate::display_color::ViewColor::Srgb,
                    true,
                    hdr_output,
                    false,
                    false,
                )
            } else {
                let surface = match inherited {
                    Some(WorkerSurface::Surface(surface)) => surface,
                    _ => crate::surface::NativeSurface::open(&instance, child.target())?,
                };
                let preferred = |adapter: &wgpu::Adapter| layer_host::gpu::prefers_compositor_adapter(
                    &adapter.get_info(), compositor_gpu.as_deref(), launcher_chose_gpu);
                let gpu = layer_host::gpu::process_gpu(&instance, &surface, localization,
                    layer_host::gpu::AdapterChoice::Prefer(&preferred), &|caps| platform.surface_refusal(caps)).await?;
                let adapter = gpu.factory.adapter();
                child.check_identity_transform(&surface, adapter)?;
                let caps = surface.get_capabilities(adapter);
                let mut config = surface
                    .get_default_config(adapter, 1, 1)
                    .ok_or("Canvas swapchain unavailable")?;
                let (hdr_color_spaces, hdr_color_space) = platform.hdr_color_space;
                let hdr_float_supported = caps
                    .color_spaces(wgpu::TextureFormat::Rgba16Float)
                    .contains(hdr_color_spaces);
                let hdr_output = if color.depth.is_float() && hdr_float_supported {
                    child.describe_hdr()?
                } else { None };
                let (format, color_space, sdr_described, view_color) = if hdr_output.is_some() {
                    (wgpu::TextureFormat::Rgba16Float, hdr_color_space, false, crate::display_color::ViewColor::Srgb)
                } else {
                    let sdr = crate::display_color::ViewColor::sdr_surface(&caps, child.compositor_describes_wide_color()?)
                        .ok_or(crate::platform::EIGHT_BIT_SURFACE)?;
                    let view_color = if sdr.described { child.describe_sdr()? } else { crate::display_color::ViewColor::Srgb };
                    (sdr.format, sdr.color_space, sdr.described, view_color)
                };
                let ink_shared = platform.ink == InkPresentation::FrontBuffer && caps.present_modes.contains(&wgpu::PresentMode::SharedDemandRefresh);
                config.color_space = color_space;
                config.format = if ink_shared { crate::display_color::ViewColor::front_buffer_format(&caps, format, color_space) } else { format };
                (platform.configure_surface)(&mut config, &caps);
                config.desired_maximum_frame_latency = platform.frames_in_flight as u32;
                config.usage |= caps.usages & wgpu::TextureUsages::COPY_DST;
                eprintln!(
                    "Canvas GPU: {:?}, {:?}, {:?}; compositor GPU {compositor_gpu:?}, launcher choice {launcher_chose_gpu}",
                    adapter.get_info(),
                    config.present_mode,
                    config.format
                );
                if let Some(log) = layer_core::run_log::running() {
                    let card = adapter.get_info();
                    log.note(layer_core::run_log::Note::Card { name: &card.name, api: card.backend.to_str(), driver: &card.driver });
                    log.note(layer_core::run_log::Note::Surface { present: &format!("{:?}", config.present_mode), format: &format!("{:?}", config.format) });
                }
                eprintln!("Canvas color: {:?}; available: {:?}", config.color_space, caps.format_capabilities);
                (
                    gpu,
                    WorkerSurface::Surface(surface),
                    config,
                    view_color,
                    hdr_float_supported,
                    hdr_output,
                    sdr_described,
                    ink_shared,
                )
            };
        let mut renderer = *gpu.factory.rasterizer(color).map_err(error)?;
        let renderer_runtime = runtime.clone();
        renderer.set_runtime_clock(Arc::new(move || renderer_runtime.now_ns()));
        renderer.set_navigator_visible(false);
        #[cfg(target_arch = "wasm32")]
        if let Some(pacer) = &compile_pacer {
            let waker = pacer.waker.clone();
            let driver = renderer.enable_compile_frame_pacing(Arc::new(move || waker.wake()));
            *pacer.driver.borrow_mut() = Some(driver);
            pacer.waker.wake();
        }
        renderer.drive_shader_compilation();
        renderer.configure_ui_previews(view_color.space()).map_err(error)?;
        let mut presenter = workspace_presenter(&renderer, config.format, hdr_output.map_or_else(|| view_color.surface(), HdrOutput::encoding), chrome_uses_glass(chrome.as_ref()))?;
        presenter.set_reduced_motion(requested_reduced_motion);
        presenter.adopt_held(held);
        renderer.set_tab_switch_fading(presenter.tab_switch_fading());
        clock.set_present_timing(PresentTiming::for_surface(config.present_mode, platform.ink));
        report.presenter_generation.fetch_add(1, Ordering::AcqRel);
        let wake_canvas = Arc::clone(&wake);
        child.set_wake(Arc::new(move || wake_canvas.wake_canvas()));
        let worker = Self {
            clock,
            runtime,
            #[cfg(target_arch = "wasm32")]
            compile_pacer,
            transition,
            awaiting_switch_handoff,
            last_fade_present_ns: None,
            display_rate_hz: 0,
            watch: gpu.watch,
            device_failure: None,
            preparation:None,captures:VecDeque::new(),capture_flights:VecDeque::new(),capture_front_waits:false,preparation_wake:None,
            view_color,
            overlays: None,
            platform,
            surface,
            instance,
            child,
            renderer,
            presenter,
            document_capture: None,
            prepared_color: None,
            color_preparation: None,
            presentation: SurfacePresentation::new(config.present_mode, config.usage, ink_shared),
            config,
            presented_view: None,
            presented_at: None,
            surface_configured: false,
            last_view: None,
            pending_presentation: None,
            surround: [0.; 4],
            backdrop_hold: false,
            geometry: None,
            geometry_changed: false,
            chrome_layer: chrome,
            chrome_overlay: None,
            shown_chrome: 0,
            elevated_idle_deadline_ns: None,
            wake,
            navigator: NavigatorSurface { target: None, presenter: None, texture: None, document_extent: [0, 0], slot: navigator, revision: 0 },
            probe_info: probe,
            drawn: 0,
            picker: None,
            cursor: Vec::new(),
            overviews: Vec::new(),
            pending_present: false,
            pending_canvas_present: false,
            pending_aim: FrameAim::default(),
            presented_serial,
            hdr: HdrPresentation { output: hdr_output, headroom: 1., preview_sdr: false },
            hdr_float_supported,
            sdr_described,
            hdr_attempted: color.depth.is_float(),
            hdr_rendition: color.depth.is_float().then_some(Default::default()),
            hdr_headroom_active: None,
            screen_reported: None,
            last_canvas_draw: None,
            deferred_chrome_deadline: None,
            chrome: ChromeHandoff::default(),
            chrome_requests: ChromeRequests::default(),
            presented_chrome,
            initial_completion: None,
            launch_frame: LaunchFrame::default(),
            backing_publications: Vec::new(),
            hidden: false,
            carried: PendingRasters::default(),
            report,
            live_candidates: LiveCandidatePresentation::default(),
            rendered_live_preview: None,
        };
        worker.record_probe([0, 0], Vec::new());
        Ok(worker)
    }
    fn live_preview_invalidated(&self) -> bool {
        self.rendered_live_preview.is_some_and(|a| a.0 <= self.report.invalidated_live_attempt.load(Ordering::Acquire))
    }
    pub(super) fn clear_pending_present(&mut self) {
        self.pending_present = false;
        self.pending_canvas_present = false;
    }
    fn drop_invalidated_live_preview(&mut self) -> bool {
        if !self.live_preview_invalidated() { return false; }
        self.clear_pending_present();
        self.live_candidates.note_invalidated(self.report.invalidated_live_attempt.load(Ordering::Acquire));
        true
    }
    fn note_polled_present(&mut self, view: ViewState) {
        let needs_present = self.presenter.needs_present(&self.renderer, view, self.surround);
        self.pending_present |= needs_present;
        if !self.renderer.has_pending_submission() {
            self.pending_canvas_present |= needs_present;
        }
    }
    fn check_backing_publications(&mut self) {
        let mut completed = false;
        self.backing_publications.retain(|pub_rev| {
            if pub_rev.host_backed() || pub_rev.failed() {
                completed = true;
                false
            } else {
                true
            }
        });
        if completed {
            wake_canvas(&self.wake, &self.presented_chrome);
        }
    }
    fn host_frame(&self) -> Option<HostFrame> {
        self.runtime.host_frame()
    }
    fn host_present_spent(&self) -> bool {
        self.host_frame().is_some_and(|frame| !frame.active || self.presented_serial == Some(frame.serial))
    }
    fn sync_tab_switch_fading(&mut self) {
        let fading = self.presenter.tab_switch_fading();
        self.renderer.set_tab_switch_fading(fading);
        if !fading {
            self.last_fade_present_ns = None;
        }
    }
    fn live_view(&self) -> Option<ViewState> {
        let owns_surface = self.owns_active_surface();
        self.last_view.filter(|&view| self.renderer.live_view_ready(view, owns_surface))
    }
    fn cancel_held_for_hidden_or_idle(&mut self, canvas_idle: bool) {
        self.presenter.clear_held(canvas_idle);
        if canvas_idle {
            self.sync_presented_receipt(&self.report, false);
        }
        self.awaiting_switch_handoff = false;
        self.sync_tab_switch_fading();
    }
    fn sync_uses_glass(&mut self) {
        self.presenter.set_uses_glass(&self.renderer, chrome_uses_glass(self.chrome_layer.as_ref()));
    }
    fn prepare_and_report_glass(&mut self, report: &FrameReport) -> bool {
        self.sync_uses_glass();
        let presenter_ready = self.presenter.prepare_chrome(&self.renderer);
        let glass_ready = self.presenter.glass_ready();
        if report.glass_ready.swap(glass_ready, Ordering::AcqRel) != glass_ready {
            wake_canvas(&self.wake, &self.presented_chrome);
        }
        presenter_ready
    }
    fn uses_idle_or_gallery_ui_route(&self, chrome: &dyn ComposedLayer, frame: &ComposedFrame) -> bool {
        chrome.canvas_idle()
            || (frame.covers_canvas
                && chrome.canvas_hidden()
                && self.chrome.first == FirstChrome::Visible
                && !self.pending_present
                && !self.launch_frame.waiting()
                && !self.chrome.needs_publication())
    }
    fn drawable_target(&self) -> Option<DrawableTarget> {
        self.child.drawable_target()
    }

    fn camera_matches_chrome(&self, frame: &ComposedFrame, view: ViewState, min_generation: u64) -> bool {
        self.geometry.is_some_and(|geom| {
            frame.turned_at.max(min_generation) <= geom.epoch
                && geom.epoch <= frame.geometry
                && [view.width_px, view.height_px] == frame.physical
                && geom.scale == OutputScale::new(frame.scale)
        })
    }

    fn select_composed_route(&self, chrome: &dyn ComposedLayer, frame: &ComposedFrame, target: Option<DrawableTarget>) -> ComposedRoute {
        let Some(target) = target else { return ComposedRoute::Hold };
        if frame.geometry < target.generation {
            return ComposedRoute::Hold;
        }
        if self.uses_idle_or_gallery_ui_route(chrome, frame) {
            return if frame.revision == self.shown_chrome {
                ComposedRoute::Hold
            } else {
                ComposedRoute::Ui { draw_held_base: false }
            };
        }
        if let Some(view) = self.live_view().filter(|_| {
            self.chrome.can_present()
                && self.presenter.pipelines_ready(&self.renderer)
                && self.presenter.chrome_ready()
        }) {
            return if self.camera_matches_chrome(frame, view, target.generation) {
                ComposedRoute::Canvas(view)
            } else {
                ComposedRoute::Geometry
            };
        }
        if frame.revision == self.shown_chrome {
            return ComposedRoute::Hold;
        }
        let needs_base = !frame.self_contained_ui() || frame.needs_artwork_source();
        if !needs_base {
            ComposedRoute::Ui { draw_held_base: false }
        } else if !self.presenter.tab_switch_fade_started()
            && self.chrome.first != FirstChrome::Submitted
            && self.presented_view.is_none()
            && self.presenter.has_compatible_held(
                &self.renderer,
                frame.physical,
                target.quarter_turns,
                frame.turned_at,
            )
        {
            ComposedRoute::Ui { draw_held_base: true }
        } else {
            ComposedRoute::Hold
        }
    }
    fn prepare_composed_route(
        &mut self,
        chrome: &dyn ComposedLayer,
        frame: &ComposedFrame,
        target: Option<DrawableTarget>,
    ) -> ComposedRoute {
        match self.select_composed_route(chrome, frame, target) {
            ComposedRoute::Canvas(view) => {
                let (has_still, _, has_elevated) = frame_chrome_flags(frame);
                if self.presenter.canvas_glass_ready(&self.renderer, has_still, has_elevated) {
                    ComposedRoute::Canvas(view)
                } else {
                    ComposedRoute::Hold
                }
            }
            ComposedRoute::Ui { draw_held_base } => {
                let (has_still, has_base, has_elevated) = frame_chrome_flags(frame);
                let ready = self.presenter.ui_pipelines_ready(
                    &self.renderer,
                    has_still,
                    has_base,
                    has_elevated,
                    !frame.glass_fallbacks.is_empty(),
                    draw_held_base,
                );
                if ready {
                    ComposedRoute::Ui { draw_held_base }
                } else {
                    ComposedRoute::Hold
                }
            }
            route => route,
        }
    }
    fn fade_period_ns(&self) -> u64 {
        self.host_frame()
            .map(|frame| frame.period_ns)
            .or_else(|| self.clock.refresh())
            .or_else(|| (self.display_rate_hz > 0).then(|| 1_000_000_000 / u64::from(self.display_rate_hz)))
            .unwrap_or_else(|| self.clock.period())
            .max(1_000_000)
    }
    fn next_fade_target_ns(&self) -> Option<u64> {
        let end = self.presenter.tab_switch_fade_end_ns()?;
        let period = self.fade_period_ns();
        let base = self
            .last_fade_present_ns
            .unwrap_or_else(|| end.saturating_sub(layer_render::CANVAS_FADE_NS));
        let next = base.saturating_add(period);
        Some(if base < end { next.min(end) } else { next })
    }
    fn composed_canvas_presentable(&self) -> bool {
        let Some(chrome) = self.composed_chrome() else { return true; };
        let Some(frame) = chrome.latest() else { return false; };
        matches!(self.select_composed_route(chrome.as_ref(), &frame, self.drawable_target()), ComposedRoute::Canvas(_))
    }
    fn settle_actionable(&self, frames_pending: bool) -> bool {
        !frames_pending
            && !self.pending_present
            && !self.hidden
            && self.host_frame().is_none_or(|frame| frame.visible)
            && self.drawable_target().is_some()
            && self.canvas_shown()
            && self.live_view().is_some()
            && !self.live_preview_invalidated()
            && self.transition.is_none()
            && self.chrome.can_present()
            && self.presenter.pipelines_ready(&self.renderer)
            && self.presenter.chrome_ready()
            && self.composed_canvas_presentable()
    }
    fn fade_tick_actionable(&self, frames_pending: bool) -> bool {
        self.presenter.tab_switch_fading()
            && !self.renderer.has_pending_submission()
            && !self.clock.presentation_pending()
            && self.settle_actionable(frames_pending)
    }
    fn fade_tick_due_at(&self, now: u64, frames_pending: bool) -> bool {
        if !self.fade_tick_actionable(frames_pending) {
            return false;
        }
        if self.host_frame().is_some() {
            !self.host_present_spent() && self.last_fade_present_ns.is_none_or(|last| now > last)
        } else {
            self.next_fade_target_ns().is_some_and(|target| target <= now)
        }
    }
    fn tab_switch_fade_deadline(&self, stamp: Stamp, frames_pending: bool) -> Option<u64> {
        if !self.fade_tick_actionable(frames_pending) {
            return None;
        }
        let target = self.next_fade_target_ns()?;
        let at = if let Some(frame) = self.host_frame() {
            if self.host_present_spent() {
                frame.next_wake_ns(stamp.ns)
            } else {
                target
            }
        } else {
            target
        };
        (at > stamp.ns).then_some(at)
    }
    fn present_owed(&self) -> bool {
        if self.live_preview_invalidated() {
            return false;
        }
        let live = self.live_view().is_some();
        self.pending_present && live
            || self.chrome_unshown() && (self.geometry_changed || self.presents_chrome_alone())
            || self.chrome.needs_publication() && live
    }
    fn flush_host_if_free(&mut self, pending_frames: bool, report: &FrameReport, #[cfg(any(test, feature = "test-support"))] count: &AtomicUsize) -> Result<(), String> {
        if self.host_frame().is_some() && !self.host_present_spent() {
            self.flush_present(pending_frames, report, #[cfg(any(test, feature = "test-support"))] count)?;
        }
        Ok(())
    }
    fn sync_compilation_hidden(&self) {
        let host_hidden = self.host_frame().is_some_and(|frame| !frame.visible);
        self.renderer.set_compilation_hidden(self.hidden || host_hidden || self.drawable_target().is_none());
    }
    #[cfg(any(target_arch = "wasm32", test))]
    fn present_blocked_for_compile(&mut self) -> bool {
        if self.hidden || self.transition.is_some() || self.host_present_spent() {
            return false;
        }
        let Some(target) = self.drawable_target() else { return false; };
        let Some(chrome) = self.composed_chrome() else {
            return self.pending_present
                && self.live_view().is_some()
                && self.presenter.pipelines_ready(&self.renderer)
                && self.presenter.chrome_ready();
        };
        let Some(frame) = chrome.latest() else { return false; };
        match self.prepare_composed_route(chrome.as_ref(), &frame, Some(target)) {
            ComposedRoute::Canvas(_) => self.pending_present || frame.revision != self.shown_chrome,
            ComposedRoute::Ui { .. } => true,
            ComposedRoute::Geometry | ComposedRoute::Hold => false,
        }
    }
    fn sync_present_blocked(&mut self) {
        #[cfg(target_arch = "wasm32")]
        if let Some(pacer) = self.compile_pacer.clone() {
            if let Some(rev) = self.composed_chrome().and_then(|c| c.latest()).map(|f| f.revision) {
                pacer.observed_chrome_rev.set(rev);
            }
            if let Some(frame) = self.host_frame().filter(|frame| frame.active) {
                let blocked = self.present_blocked_for_compile();
                if blocked {
                    pacer.present_blocked_serial.set(frame.serial);
                } else if pacer.present_blocked_serial.get() == frame.serial {
                    pacer.present_blocked_serial.set(0);
                }
            }
        }
    }
    fn flush_owed_present(&mut self, pending_frames: bool, report: &FrameReport, #[cfg(any(test, feature = "test-support"))] count: &AtomicUsize) -> Result<(), String> {
        if self.host_present_spent() { return Ok(()); }
        self.flush_present(pending_frames, report, #[cfg(any(test, feature = "test-support"))] count)
    }
    fn flush_present(&mut self, pending_frames: bool, report: &FrameReport, #[cfg(any(test, feature = "test-support"))] count: &AtomicUsize) -> Result<(), String> {
        if let Some(chrome) = self.composed_chrome()
            && (chrome.canvas_idle() || (chrome.canvas_hidden() && chrome.latest().is_some_and(|frame| frame.covers_canvas || frame.hides_content)))
        {
            self.cancel_held_for_hidden_or_idle(chrome.canvas_idle());
        }
        self.settle(pending_frames);
        let now = web_time::Instant::now();
        let canvas_present = self.pending_present && self.live_view().is_some();
        let chrome_unshown = self.chrome_unshown();
        let chrome_quiet_at = self.last_canvas_draw.map(|draw| draw + self.canvas_quiet_after());
        let chrome_alone = self.composed_chrome().is_none() || chrome_quiet_at.is_none_or(|due| due <= now);
        let chrome_present = chrome_unshown && (self.geometry_changed || chrome_alone);
        if canvas_present || chrome_present {
            self.deferred_chrome_deadline = None;
            self.present(self.pending_aim, #[cfg(any(test, feature = "bench"))] None, #[cfg(any(test, feature = "test-support"))] None)?;
            if !self.pending_present { self.pending_aim = FrameAim::default(); }
        } else {
            self.deferred_chrome_deadline = (!self.hidden && self.drawable_target().is_some() && chrome_unshown && !chrome_alone)
                .then_some(chrome_quiet_at)
                .flatten();
            self.publish_chrome(#[cfg(any(test, feature = "test-support"))] count.load(Ordering::Acquire))?;
        }
        self.sync_presented_receipt(report, false);
        self.update_elevated_idle();
        self.sync_present_blocked();
        Ok(())
    }
    /// Publish whether the renderer has work for later frames, and wake an
    /// idle canvas when it newly does. A retouching stroke that missed its
    /// source is kept for the session to replay.
    fn stamp(&self) -> Stamp { Stamp::at(self.runtime.now_ns()) }
    fn revisit(&self, stamp: Stamp, frames_pending: bool) -> Option<u64> {
        let screen = if self.hdr.output.is_some() { Some(stamp.after(Duration::from_millis(100))) }
            else if self.child.watching_display() { Some(stamp.after(SCREEN_CHECK_DELAY)) }
            else { None };
        let floor = self.host_present_spent().then(|| self.host_frame().map(|frame| frame.next_wake_ns(stamp.ns))).flatten();
        let clamp = |at: u64| floor.map_or(at, |floor| at.max(floor));
        let deferred = floor.filter(|_| !self.hidden && self.present_owed());
        screen.into_iter()
            .chain(self.color_deadline())
            .chain(self.elevated_idle_deadline_ns)
            .chain(deferred)
            .chain(self.tab_switch_fade_deadline(stamp, frames_pending))
            .chain(self.chrome_quiet_deadline(stamp).map(clamp))
            .chain(self.ink_settle_deadline(frames_pending).into_iter().chain(self.glass_settle_deadline(frames_pending)).map(|due| clamp(stamp.ns(due))))
            .min()
    }
    fn owns_active_surface(&self) -> bool {
        self.renderer.showing_drawing() && self.renderer.active_document().is_some()
            && self.presenter.committed_main_document() == self.renderer.active_document()
    }
    fn reconcile_presented_receipt(&self, report: &FrameReport, renderer_settled: bool) -> bool {
        let Some(receipt) = report.presented_receipt() else { return false; };
        let matches = self.renderer.showing_drawing()
            && self.renderer.active_document() == Some(receipt.document)
            && self.presenter.committed_main_document() == Some(receipt.document);
        let next = if !matches { None } else if !receipt.complete && renderer_settled && self.pending_presentation.is_none()
            && self.last_view.is_some_and(|v| self.presenter.committed_matches_output(&self.renderer, v))
        { Some(PresentedReceipt { document: receipt.document, complete: true }) } else { return false; };
        report.set_presented_receipt(next)
    }
    fn sync_presented_receipt(&self, report: &FrameReport, renderer_settled: bool) {
        if self.reconcile_presented_receipt(report, renderer_settled) {
            wake_canvas(&self.wake, &self.presented_chrome);
        }
    }
    fn record_settlement(&mut self) {
        if let Some(stroke) = self.renderer.take_settled_final() {
            let at = (self.drawn, (self.platform.monotonic_ns)());
            self.clock.recorder().with(|recorder| recorder.settled(stroke, at));
        }
    }
    fn report_frame(&mut self, report: &FrameReport) -> Outlook {
        self.record_settlement();
        let showing = self.renderer.showing_drawing();
        let navigator = self.renderer.showing_navigator();
        let drawing_changed = report.showing_drawing.swap(showing, Ordering::AcqRel) != showing;
        let presented_changed = self.reconcile_presented_receipt(report, false);
        let navigator_changed = report.showing_navigator.swap(navigator, Ordering::AcqRel) != navigator;
        if drawing_changed || presented_changed || navigator_changed {
            wake_canvas(&self.wake, &self.presented_chrome);
        }
        if let Ok(mut key)=report.fill_preview.try_write(){*key=self.renderer.fill_preview_ready();}
        if let Some(stroke) = self.renderer.take_retouch_miss() {
            report.retouch_miss.store(stroke.0, Ordering::Release);
        }
        let layer_render::WetStatus { wet, dropped, quiet, unowned, restores } = self.renderer.wet_status();
        let mut status = report.wet.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let changed = status.wet.iter().map(|w| (w.target, w.stroke)).ne(wet.iter().map(|w| (w.target, w.stroke)))
            || !dropped.is_empty() || !quiet.is_empty() || !unowned.is_empty() || restores.as_ref().is_some_and(|items| !items.is_empty());
        if let Some(restores) = restores { status.record_restores(restores); }
        status.wet = wet;
        status.dropped.extend(dropped);
        status.quiet.extend(quiet);
        status.unowned.extend(unowned);
        drop(status);
        if changed { wake_canvas(&self.wake, &self.presented_chrome); }
        if let Some(state) = &self.overlays && let Some(overlay) = &state.paper
            && self.renderer.paper_overlay_ready(&overlay.paper) {
            report.paper_drawn.store(state.paper_generation, Ordering::Release);
        }
        self.publish_demand(report, self.stamp())
    }
    fn publish_demand(&self, report: &FrameReport, stamp: Stamp) -> Outlook {
        let settling = self.renderer.has_pending_submission();
        if report.settling.swap(settling, Ordering::AcqRel) && !settling {
            wake_canvas(&self.wake, &self.presented_chrome);
        }
        if let Some(timing) = self.renderer.take_paint_timing() {
            *report.paint_timing.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(timing);
        }
        let outlook = self.renderer.outlook(stamp);
        let demand = WgpuRasterizer::host_demand(outlook, stamp);
        let renderer_settled = demand != FrameDemand::Work && !settling && self.renderer.settled();
        let settled = renderer_settled
            && (self.hidden || !self.pending_present && !self.presenter.backdrop_settling() && !self.presenter.tab_switch_fading() && !self.chrome_unshown() && !self.chrome.changed());
        report.settled.store(settled, Ordering::Release);
        self.sync_presented_receipt(report, renderer_settled);
        report.region_cache_prepared.store(self.renderer.region_cache_prepared(), Ordering::Release);
        report.compiling_shaders.store(self.renderer.compiling_shaders(), Ordering::Release);
        publish_host_demand(report, demand, &self.wake, &self.presented_chrome);
        outlook
    }
    fn release_frames(&self, report: &Arc<FrameReport>, count: &Arc<AtomicUsize>, admitted: usize) {
        self.wake.canvas_frames_submitted(admitted);
        if self.platform.release_after_gpu || self.hidden || !self.owns_active_surface() {
            let count = Arc::clone(count);
            let wake = Arc::clone(&self.wake);
            let presented_chrome = Arc::clone(&self.presented_chrome);
            let preparation = self.preparation.clone();
            let report = Arc::clone(report);
            self.renderer.on_gpu_done(move || {
                let previous = count.fetch_sub(admitted, Ordering::AcqRel);
                released(&report, &wake, &presented_chrome);
                if previous == admitted
                    && let Some(prep) = &preparation
                {
                    prep.notify();
                }
            });
        } else {
            count.fetch_sub(admitted, Ordering::AcqRel);
            released(report, &self.wake, &self.presented_chrome);
        }
    }
    fn hdr_headroom_wanted(&self) -> bool {
        self.hdr.output.is_some()
            && self.hdr_rendition.is_some()
            && !self.hdr.preview_sdr
            && !self.hidden
            && self.chrome_layer.as_ref().is_none_or(|chrome| !chrome.canvas_hidden() && !chrome.canvas_idle())
    }
    fn sync_hdr_headroom_request(&mut self) {
        let wanted = self.hdr_headroom_wanted();
        if self.hdr_headroom_active != Some(wanted) {
            self.hdr_headroom_active = Some(wanted);
            self.child.set_hdr_headroom_active(wanted);
        }
    }
    fn report_display(&self, reply: &Replies) -> Result<(), String> {
        reply.send(Reply::DisplayHeadroom(self.hdr.display_headroom())).map_err(error)
    }
    fn show_hdr_view(&mut self, reply: &Replies) -> Result<(), String> {
        self.hdr.apply(&mut self.presenter, &self.renderer, self.hdr_rendition)?;
        self.pending_present = self.last_view.is_some();
        self.report_display(reply)
    }
    fn enable_hdr(&mut self) -> Result<(), String> {
        self.hdr_attempted = true;
        if !self.hdr_float_supported { return Ok(()); }
        let Some(output) = self.child.describe_hdr()? else { return Ok(()); };
        let mut presenter = workspace_presenter(&self.renderer, wgpu::TextureFormat::Rgba16Float, output.encoding(), chrome_uses_glass(self.chrome_layer.as_ref()))?;
        presenter.inherit_proof(&self.renderer, &self.presenter);
        self.presenter = presenter;
        self.report.set_presented_receipt(None);
        self.report.presenter_generation.fetch_add(1, Ordering::AcqRel);
        self.launch_frame.request(None);
        let glass_ready = self.presenter.glass_ready();
        self.report.glass_ready.store(glass_ready, Ordering::Release);
        wake_canvas(&self.wake, &self.presented_chrome);
        self.hdr.output = Some(output);
        self.config.format = wgpu::TextureFormat::Rgba16Float;
        self.config.color_space = self.platform.hdr_color_space.1;
        if let WorkerSurface::Offscreen { format, texture } = &mut self.surface { (*format, *texture) = (self.config.format, None); }
        self.surface_configured = false;
        self.last_view = None;
        self.pending_presentation = None;
        self.clear_pending_present();
        Ok(())
    }
    fn can_admit_frame(
        &self,
        frame_barrier: bool,
        pending_frames: &VecDeque<Box<Frame>>,
        startup: &layer_render_wgpu::StartupProgress,
    ) -> bool {
        !frame_barrier
            && startup.canvas_ready
            && pending_frames.front().is_some_and(|frame| {
                (frame.dabs.is_empty() || startup.brush_ready)
                    && (!frame.waits_for_raster() || self.renderer.raster_ready())
            })
            && self.renderer.can_submit()
    }
    fn bind_child_wake(&mut self) {
        let wake_canvas = Arc::clone(&self.wake);
        let worker_waker = self.preparation.as_ref().map(|p| Arc::clone(&p.waker));
        self.child.set_wake(Arc::new(move || {
            if let Some(waker) = &worker_waker { waker.wake(); }
            wake_canvas.wake_canvas();
        }));
    }
    fn bind_preparation(&mut self, preparation: Arc<PreparationSignal>) {
        let signal = preparation.clone();
        let wake = layer_host::PreparationWake::new(Arc::new(move || signal.notify()));
        wake.install(&mut self.renderer);
        self.device_failure = Some(self.watch.wake_on_failure(wake.signal()));
        self.preparation_wake = Some(wake);
        self.preparation = Some(preparation);
        self.bind_child_wake();
    }
    fn preparation_notices(&self) -> u64 {
        self.preparation.as_ref().map_or(0, |preparation| preparation.notices.load(Ordering::Acquire))
    }
    fn head(&self, frame: &Frame, startup: &layer_render_wgpu::StartupProgress, frame_barrier: bool) -> Head {
        let eligible = startup.canvas_ready && (frame.dabs.is_empty() || startup.brush_ready);
        let held = frame_barrier.then_some(Input::Gpu)
            .or_else(|| (frame.waits_for_raster() && !self.renderer.raster_ready()).then_some(Input::Name))
            .or(frame.held.input(self.preparation_notices()));
        Head::of(self.renderer.can_submit(), eligible, held)
    }
    fn draw_ready_frame(
        &mut self,
        frame: &mut Frame,
        startup: &layer_render_wgpu::StartupProgress,
        report: &FrameReport,
        #[cfg(any(test, feature = "bench"))] timing: &mut crate::timing::Timing,
    ) -> Result<bool, String> {
        let notices = self.preparation_notices();
        let withdrew = frame.withdraw_refused(report, self.live_candidates.failed);
        let drawn = if withdrew {
            self.renderer.set_canvas_transition(frame.canvas_transition);
            self.carried.0.append(&mut frame.pending_rasters.0);
            Ok(true)
        } else {
            if frame.commit_rasters { frame.pending_rasters.take(&mut self.carried, frame.scene.view(), frame.stamp_publication.as_ref()); }
            if self.head(frame, startup, false) != Head::Drawable {
                return Ok(false);
            }
            #[cfg(any(test, feature = "bench"))]
            timing.begin(frame.queued_ns, self.clock.recorder().with(|recorder| recorder.flags().detail).unwrap_or(false));
            self.draw(frame, notices, report, #[cfg(any(test, feature = "bench"))] timing)
        };
        if !matches!(drawn, Ok(false)) && !frame.restore_rasters.is_empty() {
            let refused = layer_render::refuse_wet_restores(&mut self.renderer, &frame.restore_rasters);
            report.wet.lock().unwrap_or_else(std::sync::PoisonError::into_inner).record_restores(refused);
        }
        if withdrew { return Ok(true); }
        if !drawn? { self.report_frame(report); return Ok(false); }
        if let Some((_, pub_rev)) = &frame.stamp_publication {
            self.backing_publications.push(pub_rev.clone());
        }
        self.check_backing_publications();
        self.report_frame(report);
        Ok(true)
    }
    fn apply_pending_chrome(&mut self) -> Result<(), String> {
        while let Some(chrome) = self.chrome_requests.take_ready() { self.set_chrome(&chrome)?; }
        Ok(())
    }
    fn publish_chrome(&mut self, #[cfg(any(test, feature = "test-support"))] queued_frames_at_admission: usize) -> Result<(), String> {
        self.apply_pending_chrome()?;
        if self.chrome.needs_publication() && self.live_view().is_some() {
            self.present(FrameAim::default(), #[cfg(any(test, feature = "bench"))] None, #[cfg(any(test, feature = "test-support"))] Some(queued_frames_at_admission))?;
        }
        Ok(())
    }
    fn warm_document_capture(&mut self) {
        if self.document_capture.is_none() {
            self.document_capture = ViewportPresenter::for_surface(
                &self.renderer,
                wgpu::TextureFormat::Rgba8Unorm,
                layer_render_wgpu::SdrSurfaceColor::Srgb,
            )
            .ok();
        }
        if let Some(presenter) = self.document_capture.as_mut() {
            presenter.inherit_proof(&self.renderer, &self.presenter);
            presenter.warm_document_capture(&self.renderer);
        }
    }
    async fn capture_document_artwork(&mut self) -> Option<wgpu::Texture> {
        const GALLERY_CAPTURE_MAX_SIDE: u32 = 1024;
        if let Some(texture) = self
            .presenter
            .capture_document_immediate(&self.renderer, GALLERY_CAPTURE_MAX_SIDE)
        {
            return Some(texture);
        }
        if self.document_capture.is_none() {
            self.document_capture = ViewportPresenter::for_surface(
                &self.renderer,
                wgpu::TextureFormat::Rgba8Unorm,
                layer_render_wgpu::SdrSurfaceColor::Srgb,
            )
            .ok();
        }
        let presenter = self.document_capture.as_mut()?;
        presenter.inherit_proof(&self.renderer, &self.presenter);
        presenter
            .capture_document_async(&mut self.renderer, GALLERY_CAPTURE_MAX_SIDE)
            .await
            .ok()
            .flatten()
    }
    fn present_navigator(&mut self) -> Result<(), String> {
        let Some(target) = self.navigator.target.filter(|t| t.extent[0] > 0 && t.extent[1] > 0) else { return Ok(()) };
        if self.navigator.presenter.is_none() {
            self.navigator.presenter = Some(ViewportPresenter::for_overview_surface(&self.renderer,
                wgpu::TextureFormat::Rgba8Unorm, layer_render_wgpu::SdrSurfaceColor::Srgb).map_err(error)?);
        }
        if let Some(presenter) = self.navigator.presenter.as_mut() {
            presenter.inherit_proof(&self.renderer, &self.presenter);
            presenter.set_overviews(&self.renderer, &[target.placement]);
        }
        if !self.renderer.showing_navigator() || self.awaiting_switch_handoff { return Ok(()); }
        let document_extent = self.renderer.document_extent();
        let Some(presenter) = self.navigator.presenter.as_mut() else { return Ok(()) };
        if !presenter.pipelines_ready(&self.renderer) || !presenter.needs_overview_present(&self.renderer, target.extent) { return Ok(()); }
        if self.navigator.texture.as_ref().is_none_or(|t| [t.width(), t.height()] != target.extent)
            || self.navigator.document_extent != document_extent
        {
            self.navigator.texture = Some(self.renderer.device().create_texture(&wgpu::TextureDescriptor {
                label: Some("navigator overview"),
                size: wgpu::Extent3d { width: target.extent[0], height: target.extent[1], depth_or_array_layers: 1 },
                mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            }));
            self.navigator.document_extent = document_extent;
        }
        let Some(texture) = self.navigator.texture.as_ref() else { return Ok(()) };
        presenter.present_overviews(&self.renderer, &texture.create_view(&Default::default()), target.extent).map_err(error)?;
        self.navigator.revision += 1;
        if let Ok(mut slot) = self.navigator.slot.lock() {
            *slot = Some(PublishedNavigator {
                generation: target.generation,
                texture: texture.clone(),
                revision: self.navigator.revision,
                document_extent,
            });
        }
        self.wake.wake_canvas();
        Ok(())
    }
    fn set_chrome(&mut self, chrome: &ChromePresentation) -> Result<(), String> {
        let visible = self.chrome.first == FirstChrome::Visible;
        let owned = self.composed_chrome().is_some_and(|c| c.owns_chrome()) && visible;
        if !owned && !self.chrome.request(chrome.revision) { return Ok(()); }
        self.apply_chrome(chrome, owned);
        Ok(())
    }
    fn clear_published_navigator(&mut self) {
        self.navigator.texture = None;
        self.navigator.document_extent = [0, 0];
        if let Some(presenter) = &mut self.navigator.presenter {
            presenter.set_target_retention(layer_render_wgpu::TargetRetention::Discarded);
        }
        if let Ok(mut slot) = self.navigator.slot.lock() {
            *slot = None;
        }
    }
    fn sync_navigator_visibility(&mut self) {
        let visible = self.navigator.target.is_some() || !self.overviews.is_empty();
        self.renderer.set_navigator_visible(visible);
    }
    fn apply_chrome(&mut self, chrome: &ChromePresentation, owned: bool) {
        self.backdrop_hold = chrome.backdrop_hold;
        self.sync_uses_glass();
        if owned { self.presenter.set_backdrop_hold(chrome.backdrop_hold); } else {
            self.surround = chrome.surround;
            self.presenter.set_backdrop(&self.renderer, &chrome.backdrops, chrome.style, chrome.backdrop_hold);
        }
        self.overviews.clone_from(&chrome.overviews);
        self.presenter.set_overviews(&self.renderer, &self.overviews);
        self.sync_navigator_visibility();
    }
    fn complete_initial_chrome(&mut self) -> Result<bool, String> {
        if !self.chrome.initial_applied() { return Ok(false); }
        self.child.synchronize()?;
        self.presented_chrome.publish(self.chrome.published);
        notify_chrome_ready(&self.wake, &self.presented_chrome);
        Ok(true)
    }
    fn prepare_initial_chrome(&mut self) {
        if self.chrome.first != FirstChrome::Preparing { return; }
        if let Some(done) = &self.initial_completion {
            if done.load(Ordering::Acquire) {
                self.chrome.ready();
                self.initial_completion = None;
                self.presented_chrome.value.store(CHROME_READY, Ordering::Release);
                notify_chrome_ready(&self.wake, &self.presented_chrome);
            }
        } else if self.live_view().is_some()
            && self.presenter.pipelines_ready(&self.renderer) && self.presenter.chrome_ready() {
            let done = Arc::new(AtomicBool::new(false));
            let completed = done.clone();
            let preparation = self.preparation.clone();
            self.renderer.on_gpu_done(move || {
                completed.store(true, Ordering::Release);
                if let Some(preparation) = &preparation { preparation.notify(); }
            });
            self.initial_completion = Some(done);
        }
    }
    fn set_view(&mut self, view: ViewState, geometry: Geometry) -> Result<(), String> {
        self.presenter.set_corner_radius(geometry.corner_radius * geometry.scale.factor());
        self.last_view = Some(view);
        self.geometry_changed |= self.geometry != Some(geometry);
        self.geometry = Some(geometry);
        self.pending_present = true;
        Ok(())
    }
    fn apply_presentation(&mut self) -> Result<(), String> {
        let Some(Presentation { view, geometry, cursor, picker }) = self.pending_presentation.take() else { return Ok(()); };
        self.set_view(view, geometry)?;
        self.cursor = cursor;
        self.picker = picker;
        self.presenter.set_color_picker(self.picker);
        self.presenter.set_cursor(self.renderer.device(), &self.cursor, geometry.scale);
        Ok(())
    }
    fn apply_overlays(&mut self, state: &Arc<Overlays>, #[cfg(any(test, feature = "test-support"))] timing: &mut crate::timing::Timing) -> Result<(), String> {
        if self.overlays.as_ref().is_some_and(|current| Arc::ptr_eq(current, state)) { return Ok(()); }
        let Overlays { selection, selection_overlay, crop, paper, paper_generation: _, vector_preview, vector_motion, vector_motion_paths, edited_layer, vector_selection, working_layer, clipping } = &**state;
        self.renderer.set_selection_overlay(*selection_overlay);
        self.renderer.set_selection_outline(selection.as_ref()).map_err(error)?;
        self.renderer.set_crop_overlay(*crop);
        self.renderer.set_vector_preview(vector_preview.clone());
        self.renderer.set_vector_motion(vector_motion.clone());
        self.renderer.set_vector_motion_paths(vector_motion_paths.clone());
        self.renderer.set_edited_layer(edited_layer.clone());
        self.renderer.set_vector_selection(vector_selection.as_ref());
        self.renderer.set_working_layer(*working_layer);
        self.renderer.set_clipping_preview(clipping[0], clipping[1]);
        self.renderer.set_paper_overlay(paper.clone());
        #[cfg(any(test, feature = "test-support"))]
        if self.overlays.as_ref().and_then(|current| current.paper.as_ref()) != state.paper.as_ref() { timing.paper_overlay(); }
        self.overlays = Some(state.clone());
        Ok(())
    }
    fn step_selection_paint(
        &mut self,
        generation: u64,
        update: layer_render::SelectionPaint,
        reply: &Replies,
        report: &FrameReport,
    ) -> Result<Option<(u64, layer_render::SelectionPaint)>, String> {
        match self.renderer.paint_selection(&update) {
            Ok(true) => {
                reply.send(Reply::SelectionPaintAck(generation, Ok(true))).map_err(error)?;
                self.report_frame(report);
                Ok(None)
            }
            Ok(false) => Ok(Some((generation, update))),
            Err(err) => {
                reply.send(Reply::SelectionPaintAck(generation, Err(selection_reply_error(err)))).map_err(error)?;
                self.report_frame(report);
                Ok(None)
            }
        }
    }
    fn draw(
        &mut self,
        frame: &mut Frame,
        notices: u64,
        report: &FrameReport,
        #[cfg(any(test, feature = "bench"))] timing: &mut crate::timing::Timing,
    ) -> Result<bool, String> {
        if let Some(failure) = self.watch.failure() {
            return Err(failure);
        }
        let requested_present = self.pending_present;
        if frame.present {
            self.set_chrome(&frame.chrome)?;
            self.apply_pending_chrome()?;
            self.apply_presentation()?;
        }
        #[cfg(any(test, feature = "bench"))]
        let bench = self.clock.recorder().with(|recorder| recorder.flags());
        #[cfg(any(test, feature = "bench"))]
        self.renderer.set_profile(bench.map(|flags| flags.profile));
        #[cfg(any(test, feature = "bench"))]
        self.clock.recorder().with(|recorder| recorder.work_before(|| self.renderer.work_counters()));
        #[cfg(any(test, feature = "bench"))]
        timing.rendering(&mut self.renderer, bench.is_some_and(|flags| flags.detail));
        self.renderer
            .resize_surface(frame.view.width_px, frame.view.height_px)
            .map_err(error)?;
        if let Some(target) = self.drawable_target() {
            let expected = ViewportPresenter::buffer_extent(frame.view, target.quarter_turns);
            self.presenter.charge_surface(self.target_extent(expected), self.config.format);
        }
        let ink_draw = frame_requests_ink(&frame.dabs, self.overlays.as_deref(), &frame.overlays);
        self.apply_overlays(&frame.overlays, #[cfg(any(test, feature = "test-support"))] timing)?;
        let _presentation = self.renderer.prioritize_raster_presentation();
        #[cfg(any(test, feature = "test-support"))]
        if frame.waits_for_raster() {
            timing.raster_commit();
        }
        self.renderer.set_fill_preview(frame.fill_preview.clone());
        self.renderer.set_transform_preview(frame.transform_preview.as_ref()).map_err(error)?;
        self.renderer.set_fill_reveal(frame.fill_reveal);
        self.renderer.set_canvas_transition(frame.canvas_transition);
        self.renderer.set_live_edit_frame(frame.live_edit_frame);
        self.renderer.set_scene_preview_active(frame.scene_preview_active);
        self.renderer.set_yield_draw(frame.draw);
        let outcome = submit_frame(&mut self.renderer, frame, report, &mut self.live_candidates);
        self.renderer.set_yield_draw(0);
        if frame.live_edit_frame.is_some()
            && report.push_live_edit_outcomes(&mut self.live_candidates, std::iter::from_fn(|| self.renderer.take_live_edit_outcome()), frame.commit_rasters)
        {
            wake_canvas(&self.wake, &self.presented_chrome);
        }
        match outcome {
            std::task::Poll::Pending => {
                let blocked = self.renderer.outlook(self.stamp()).blocked;
                frame.held.held(notices, blocked);
                return Ok(false);
            }
            std::task::Poll::Ready(result) => if result.map_err(error)?.is_some() {
                self.carried.0.append(&mut frame.pending_rasters.0);
                wake_canvas(&self.wake, &self.presented_chrome);
                return Ok(true);
            },
        }
        self.drawn = frame.draw;
        if let Some(attempt) = frame.live_preview_attempt() {
            if frame.commit_rasters { self.rendered_live_preview = Some(attempt); }
            if attempt.0 <= report.invalidated_live_attempt.load(Ordering::Acquire) {
                self.live_candidates.note_invalidated(attempt.0);
                self.renderer.cancel_active_stamp(frame.live_edit_frame.unwrap().target, attempt);
                self.clear_pending_present();
                return Ok(true);
            }
        } else if frame.commit_rasters {
            self.rendered_live_preview = None;
        }
        self.live_candidates.note_submitted_frame(frame.live_edit_frame);
        frame.restore_rasters.clear();
        #[cfg(any(test, feature = "test-support"))]
        timing.photo_frame(frame.scene.view());
        #[cfg(any(test, feature = "bench"))]
        timing.mark(0);
        if !frame.present {return Ok(true);}
        if ink_draw {
            self.presentation.request_ink(web_time::Instant::now());
        }
        self.pending_present = presentation_needed(self.last_view, requested_present || self.chrome.changed() || self.geometry_changed,
            |view| self.presenter.needs_present(&self.renderer, view, self.surround));
        self.pending_canvas_present |= self.pending_present;
        if self.pending_present {
            if self.live_view().is_some() {
                self.last_canvas_draw = Some(web_time::Instant::now());
                self.deferred_chrome_deadline = None;
            }
            if self.host_frame().is_some() {
                self.pending_aim = frame.aim;
            } else {
                self.present(
                    frame.aim,
                    #[cfg(any(test, feature = "bench"))]
                    Some(timing),
                    #[cfg(any(test, feature = "test-support"))]
                    None,
                )?;
            }
        }
        self.present_navigator()?;
        Ok(true)
    }
    fn canvas_quiet_after(&self) -> Duration {
        let period = self.host_frame().map_or_else(|| self.clock.period(), |frame| frame.period_ns).max(1_000_000);
        Duration::from_nanos(2 * period)
    }

    fn chrome_quiet_due_at(&self, stamp: Stamp) -> bool {
        !self.host_present_spent()
            && self.deferred_chrome_deadline.is_some_and(|due| {
                !self.hidden && self.drawable_target().is_some() && self.chrome_unshown() && due <= stamp.instant
            })
    }

    fn chrome_quiet_deadline(&self, stamp: Stamp) -> Option<u64> {
        self.deferred_chrome_deadline
            .filter(|&due| !self.hidden && self.drawable_target().is_some() && self.chrome_unshown() && due > stamp.instant)
            .map(|due| stamp.ns(due))
    }

    fn chrome_unshown(&self) -> bool {
        let Some(chrome) = self.composed_chrome() else { return false; };
        let Some(frame) = chrome.latest() else { return false; };
        if frame.revision == self.shown_chrome {
            return false;
        }
        match self.select_composed_route(chrome.as_ref(), &frame, self.drawable_target()) {
            ComposedRoute::Canvas(_) | ComposedRoute::Ui { .. } => true,
            ComposedRoute::Geometry => false,
            ComposedRoute::Hold => self.transition.is_some(),
        }
    }

    fn canvas_shown(&self) -> bool {
        self.composed_chrome().is_none_or(|chrome| !chrome.canvas_hidden() && !chrome.canvas_idle())
    }

    fn ink_settle_deadline(&self, frames_pending: bool) -> Option<web_time::Instant> {
        (self.settle_actionable(frames_pending)
            && !self.chrome_unshown()
            && self.presentation.settling())
            .then_some(self.presented_at?)
            .map(|presented| presented + INK_SETTLE)
    }

    fn glass_settle_deadline(&self, frames_pending: bool) -> Option<web_time::Instant> {
        (self.settle_actionable(frames_pending) && self.presenter.backdrop_settling())
            .then_some(self.presented_at?)
            .map(|presented| presented + self.canvas_quiet_after())
    }

    fn update_elevated_idle(&mut self) {
        const ELEVATED_IDLE_NS: u64 = 150_000_000;
        if self.presenter.has_idle_elevated_backdrops() {
            let now = self.runtime.now_ns();
            let deadline = *self.elevated_idle_deadline_ns.get_or_insert(now.saturating_add(ELEVATED_IDLE_NS));
            if now >= deadline {
                self.presenter.evict_idle_elevated_backdrops();
                self.elevated_idle_deadline_ns = None;
            }
        } else {
            self.elevated_idle_deadline_ns = None;
        }
    }

    fn settle(&mut self, frames_pending: bool) {
        self.update_elevated_idle();
        if frames_pending || self.pending_present {
            return;
        }
        let now = web_time::Instant::now();
        if self.ink_settle_deadline(frames_pending).is_some_and(|due| due <= now) {
            self.presentation.settle();
            self.pending_present = true;
        }
        self.pending_present |= self.glass_settle_deadline(frames_pending).is_some_and(|due| due <= now);
        if self.fade_tick_due_at(self.runtime.now_ns(), frames_pending) {
            self.pending_present = true;
        }
    }

    fn presents_chrome_alone(&self) -> bool {
        self.composed_chrome().is_none()
            || self.last_canvas_draw.is_none_or(|draw| draw.elapsed() >= self.canvas_quiet_after())
    }

    fn composed_chrome(&self) -> Option<Arc<dyn ComposedLayer>> {
        self.chrome_layer.clone().filter(|chrome| chrome.composes())
    }

    fn chrome_overlay(&mut self, chrome: &Arc<dyn ComposedLayer>, frame: &ComposedFrame) -> Option<ComposedDraw> {
        let damage = chrome.damage_since(self.shown_chrome, frame);
        let (format, color, turns) = (self.config.format, self.presenter.surface_color(), self.presenter.quarter_turns());
        let overlay = match self.chrome_overlay.take() {
            Some(overlay) if overlay.targets(format, color, turns) => overlay,
            _ => chrome.overlay(self.renderer.device(), format, color, turns),
        };
        let overlay = self.chrome_overlay.insert(overlay);
        overlay.retain_elevated(frame.elevated.len());
        let base_damage = damage.base.iter().map(|&rect| overlay.to_buffer(rect, &frame.texture)).collect::<Vec<_>>();
        let coverage = frame.coverage.iter().map(|&rect| overlay.to_buffer(rect, &frame.texture)).collect::<Vec<_>>();
        let (pipeline, group) = overlay.bind(self.renderer.device(), &frame.texture)?;
        let mut elevated = Vec::with_capacity(frame.elevated.len());
        let mut elevated_damage = Vec::with_capacity(frame.elevated.len());
        for (k, layer) in frame.elevated.iter().enumerate() {
            let cov = layer.coverage.iter().map(|&rect| overlay.to_buffer(rect, &layer.texture)).collect::<Vec<_>>();
            let dmg = damage.elevated.get(k).map_or_else(Vec::new, |d| d.iter().map(|&rect| overlay.to_buffer(rect, &layer.texture)).collect());
            let Some((ep, eg)) = overlay.bind_elevated(self.renderer.device(), k, &layer.texture) else { continue };
            elevated.push((ep, eg, layer.texture.clone(), cov));
            elevated_damage.push(dmg);
        }
        Some(ComposedDraw {
            base: (pipeline, group, frame.texture.clone(), coverage),
            base_damage,
            elevated,
            elevated_damage,
        })
    }

    fn show_chrome(&mut self, chrome: &Arc<dyn ComposedLayer>, frame: &ComposedFrame) {
        if let Some(state) = &frame.chrome {
            self.surround = state.surround;
            self.presenter.set_still(&self.renderer, state.still.as_ref().map(|(texture, paper)| (texture, *paper)));
            self.presenter.set_backdrop(&self.renderer, &state.backdrops, state.style, self.backdrop_hold);
            self.presenter.set_elevated_backdrop(&self.renderer, &state.elevated_backdrops, state.style, self.backdrop_hold);
        }
        let (base, base_damage, elevated, elevated_damage) = self.chrome_overlay(chrome, frame)
            .map_or_else(Default::default, |draw| (Some(draw.base), draw.base_damage, draw.elevated, draw.elevated_damage));
        self.presenter.overlay(base, base_damage);
        self.presenter.elevated_overlays(elevated, elevated_damage);
    }

    fn configure_surface(&mut self) {
        let shared = self.config.present_mode == wgpu::PresentMode::SharedDemandRefresh;
        self.config.usage = self.desired_usage(self.config.present_mode);
        self.config.desired_maximum_frame_latency = if shared { 1 } else { self.platform.frames_in_flight as u32 };
        let swap_chain_addresses = match &mut self.surface {
            WorkerSurface::Surface(surface) => {
                surface.configure(self.renderer.device(), &self.config);
                self.child.on_surface_configured();
                (self.platform.swap_chain_addresses)(surface)
            }
            WorkerSurface::Offscreen { format, texture } => {
                *texture = Some(self.renderer.device().create_texture(
                    &wgpu::TextureDescriptor {
                        label: Some("offscreen canvas surface"),
                        size: wgpu::Extent3d {
                            width: self.config.width.max(1),
                            height: self.config.height.max(1),
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: *format,
                        usage: self.config.usage,
                        view_formats: &[],
                    },
                ));
                Vec::new()
            }
        };
        self.record_probe([self.config.width, self.config.height], swap_chain_addresses);
        self.clock
            .set_present_timing(PresentTiming::for_surface(self.config.present_mode, self.platform.ink));
        self.surface_configured = true;
        self.presenter.set_target_retention(TargetRetention::for_surface(&self.config));
    }

    fn record_probe(&self, buffer_extent: [u32; 2], swap_chain_addresses: Vec<String>) {
        let adapter_info = self.renderer.adapter().get_info();
        if let Ok(mut slot) = self.probe_info.lock() {
            *slot = Some(SurfaceProbeInfo {
                backend: format!("{:?}", adapter_info.backend),
                vendor: adapter_info.vendor,
                device: adapter_info.device,
                driver: format!("{} {}", adapter_info.driver, adapter_info.driver_info).trim().to_owned(),
                timestamp_queries: self.renderer.device().features().contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS),
                gpu_phases: self.renderer.times_gpu_phases(),
                adapter: adapter_info.name,
                format: format!("{:?}", self.config.format),
                present_mode: format!("{:?}", self.config.present_mode),
                buffer_extent,
                maximum_frame_latency: self.config.desired_maximum_frame_latency,
                swap_chain_addresses,
            });
        }
    }

    fn present(
        &mut self,
        aim: FrameAim,
        #[cfg(any(test, feature = "bench"))] timing: Option<&mut crate::timing::Timing>,
        #[cfg(any(test, feature = "test-support"))] queued_frames_at_chrome_admission: Option<usize>,
    ) -> Result<(), String> {
        if let Some(transition) = &self.transition {
            let Some(native) = transition.take() else { return Ok(()); };
            self.transition = None;
            if let Some(mut native) = native {
                self.clock.release_presentations();
                native.child.set_clock(self.clock.clone());
                if self.hdr.output.is_some() { let _ = native.child.describe_hdr()?; }
                else if self.sdr_described { let _ = native.child.describe_sdr()?; }
                self.surface = native.surface;
                self.instance = native.instance;
                self.child = native.child;
                self.bind_child_wake();
                self.hdr_headroom_active = None;
                self.sync_hdr_headroom_request();
                self.surface_configured = false;
                self.awaiting_switch_handoff = native.intent.captures_held();
                self.presenter.adopt_held(
                    native.held.map(|h| h.with_crossfade_distinct(native.intent == CanvasSwitchIntent::TabSwitch)),
                );
                self.last_fade_present_ns = None;
                self.sync_tab_switch_fading();
                self.presented_serial = self.presented_serial.max(native.presented_serial);
            } else {
                self.awaiting_switch_handoff = false;
                self.sync_tab_switch_fading();
            }
        }
        if self.host_present_spent() || self.drop_invalidated_live_preview() {
            return Ok(());
        }
        let Some(target) = self.drawable_target() else {
            return Ok(());
        };
        if let Some(chrome) = self.composed_chrome() {
            let Some(frame) = chrome.latest() else {
                self.pending_present = false;
                return Ok(());
            };
            if self.uses_idle_or_gallery_ui_route(chrome.as_ref(), &frame) {
                self.cancel_held_for_hidden_or_idle(chrome.canvas_idle());
            }
            match self.prepare_composed_route(chrome.as_ref(), &frame, Some(target)) {
                ComposedRoute::Canvas(view) => {
                    self.present_to_surface(view, target, Some((chrome, frame)), aim, #[cfg(any(test, feature = "bench"))] timing, #[cfg(any(test, feature = "test-support"))] queued_frames_at_chrome_admission)?;
                }
                ComposedRoute::Ui { draw_held_base } => self.present_ui_alone(&chrome, &frame, target, draw_held_base)?,
                ComposedRoute::Geometry => self.pending_present = false,
                ComposedRoute::Hold => {}
            }
            return Ok(());
        }
        if !self.chrome.can_present() { return Ok(()); }
        if !self.presenter.pipelines_ready(&self.renderer) || !self.presenter.chrome_ready() {return Ok(());}
        if self.geometry.is_none_or(|g| g.epoch < target.generation) { return Ok(()); }
        let Some(view) = self.live_view() else { return Ok(()); };
        self.present_to_surface(view, target, None, aim, #[cfg(any(test, feature = "bench"))] timing, #[cfg(any(test, feature = "test-support"))] queued_frames_at_chrome_admission)?;
        Ok(())
    }

    fn present_if_permitted(
        child: &mut dyn CanvasSurface,
        expected: DrawableTarget,
        mut handoff: impl FnMut(&mut dyn CanvasSurface) -> Result<(), String>,
    ) -> Result<bool, String> {
        if let Some(res) = child.present_if_permitted(expected, &mut handoff) {
            return res;
        }
        if child.drawable_target() != Some(expected) {
            return Ok(false);
        }
        handoff(child)?;
        Ok(true)
    }

    fn use_window_if_permitted(
        child: &mut dyn CanvasSurface,
        expected: DrawableTarget,
        mut work: impl FnMut(&mut dyn CanvasSurface) -> Result<(), String>,
    ) -> Result<bool, String> {
        if let Some(res) = child.use_window_if_permitted(expected, &mut work) {
            return res;
        }
        if child.drawable_target() != Some(expected) {
            return Ok(false);
        }
        work(child)?;
        Ok(true)
    }

    fn present_acquired(
        child: &mut dyn CanvasSurface,
        renderer: &WgpuRasterizer,
        target: AcquiredCanvasTarget,
        composed: Option<(&dyn ComposedLayer, &ComposedFrame)>,
        physical: [u32; 2],
    ) {
        match target {
            AcquiredCanvasTarget::Surface(surface_texture) => {
                if let Some((chrome, frame)) = composed {
                    chrome.commit(frame, physical);
                }
                renderer.queue().present(surface_texture);
            }
            AcquiredCanvasTarget::Offscreen(texture) => {
                child.on_offscreen_frame(renderer.device(), renderer.queue(), &texture, physical);
                if let Some((chrome, frame)) = composed {
                    chrome.commit(frame, physical);
                }
                child.on_offscreen_present(physical);
            }
        }
    }

    fn present_ui_alone(
        &mut self,
        chrome: &Arc<dyn ComposedLayer>,
        frame: &ComposedFrame,
        drawable: DrawableTarget,
        draw_held_base: bool,
    ) -> Result<(), String> {
        let view = ViewState { width_px: frame.physical[0].max(1), height_px: frame.physical[1].max(1), document_to_surface: [1., 0., 0., 1., 0., 0.] };
        let present_mode = self.presentation.ui_mode(self.canvas_shown());
        let Some(target) = self.acquire_target(view, drawable, present_mode)? else { return Ok(()) };
        self.presenter.set_surface_rotation(drawable.quarter_turns);
        self.presenter.set_min_held_generation(frame.turned_at);
        let target_view = target.texture().create_view(&Default::default());
        let mut encoder = self.renderer.device().create_command_encoder(&Default::default());
        self.show_chrome(chrome, frame);
        if frame.chrome.is_none() {
            self.presenter.set_elevated_backdrop(&self.renderer, &[], Default::default(), false);
        }
        let scale = OutputScale::new(frame.scale);
        self.presenter.set_corner_radius(frame.corner_radius * scale.factor());
        self.presenter.encode_ui(&self.renderer, &mut encoder, &target_view, view, draw_held_base, &frame.glass_fallbacks).map_err(error)?;
        let (mut commands, mut target) = (Some(encoder.finish()), Some(target));
        drop(target_view);
        let presented = Self::present_if_permitted(self.child.as_mut(), drawable, |child| {
            if let Some(commands) = commands.take() {
                self.renderer.submit_commands([commands]);
            }
            child.geometry(Geometry { epoch: frame.geometry, position: [0, 0], scale, corner_radius: frame.corner_radius });
            child.set_viewport_crop([view.width_px, view.height_px], scale);
            if let Some(target) = target.take() {
                Self::present_acquired(child, &self.renderer, target, Some((chrome.as_ref(), frame)), frame.physical);
            }
            Ok(())
        })?;
        self.presenter.commit_present(presented);
        if presented {
            self.shown_chrome = frame.revision;
            if let Some(frame) = self.host_frame() {
                self.presented_serial = Some(frame.serial);
            }
            #[cfg(target_arch = "wasm32")]
            if let Some(pacer) = &self.compile_pacer {
                pacer.note_present();
            }
        } else if self.drawable_target().is_none() {
            self.shown_chrome = 0;
            self.surface_configured = false;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn present_to_surface(
        &mut self,
        view: ViewState,
        drawable: DrawableTarget,
        composed: Option<(Arc<dyn ComposedLayer>, ComposedFrame)>,
        aim: FrameAim,
        #[cfg(any(test, feature = "bench"))] mut timing: Option<&mut crate::timing::Timing>,
        #[cfg(any(test, feature = "test-support"))] queued_frames_at_chrome_admission: Option<usize>,
    ) -> Result<bool, String> {
        if composed.as_ref().is_some_and(|(_, frame)| frame.revision != self.shown_chrome) {
            self.presentation.redraw_ui(web_time::Instant::now(), !self.cursor.is_empty());
        }
        let mode_changed = drawable.quarter_turns != self.presenter.quarter_turns()
            || composed.as_ref().is_some_and(|(_, f)| f.turned_at > self.presenter.committed_generation());
        let present_mode = self.presentation.mode(self.presented_view, view, self.canvas_shown(), mode_changed);
        #[cfg(any(test, feature = "bench"))]
        let acquired = match timing.as_deref_mut() {
            Some(timing) => timing.acquire(|| self.acquire_target(view, drawable, present_mode))?,
            None => self.acquire_target(view, drawable, present_mode)?,
        };
        #[cfg(not(any(test, feature = "bench")))]
        let acquired = self.acquire_target(view, drawable, present_mode)?;
        let Some(surface) = acquired else {
            self.pending_present = true;
            return Ok(false);
        };
        self.publish_inner(surface, drawable, composed, aim, #[cfg(any(test, feature = "bench"))] timing, #[cfg(any(test, feature = "test-support"))] queued_frames_at_chrome_admission)
    }

    fn desired_usage(&self, present_mode: wgpu::PresentMode) -> wgpu::TextureUsages {
        if present_mode == wgpu::PresentMode::SharedDemandRefresh {
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_DST
        } else {
            self.presentation.navigation_usage
        }
    }

    fn target_extent(&self, expected: [u32; 2]) -> [u32; 2] {
        if !self.child.has_viewport() {
            return expected;
        }
        let bucket = |px: u32| px.max(1).div_ceil(128) * 128;
        let needed = [bucket(expected[0]), bucket(expected[1])];
        if !self.surface_configured {
            return needed;
        }
        let kept = |current: u32, needed: u32| if current > needed + 256 { needed } else { current.max(needed) };
        [kept(self.config.width, needed[0]), kept(self.config.height, needed[1])]
    }

    fn acquire_target(
        &mut self,
        view: ViewState,
        drawable: DrawableTarget,
        present_mode: wgpu::PresentMode,
    ) -> Result<Option<AcquiredCanvasTarget>, String> {
        let expected = ViewportPresenter::buffer_extent(view, drawable.quarter_turns);
        let target_extent = self.target_extent(expected);
        let desired_usage = self.desired_usage(present_mode);
        let needs_configure = !self.surface_configured
            || [self.config.width, self.config.height] != target_extent
            || self.config.present_mode != present_mode
            || self.config.usage != desired_usage;
        let acquired = if matches!(self.surface, WorkerSurface::Offscreen { .. }) {
            if self.drawable_target() != Some(drawable) {
                return Ok(None);
            }
            if needs_configure {
                self.config.present_mode = present_mode;
                self.config.width = target_extent[0];
                self.config.height = target_extent[1];
                self.configure_surface();
            }
            match &self.surface {
                WorkerSurface::Offscreen { texture, .. } => texture.clone().map(AcquiredCanvasTarget::Offscreen),
                WorkerSurface::Surface(_) => unreachable!(),
            }
        } else {
            let shared = present_mode == wgpu::PresentMode::SharedDemandRefresh;
            let next_latency = if shared { 1 } else { self.platform.frames_in_flight as u32 };
            let (mut configured, mut lost, mut swap_chain_addresses, mut acquired) = (false, false, Vec::new(), None);
            let permitted = Self::use_window_if_permitted(self.child.as_mut(), drawable, |child| {
                let WorkerSurface::Surface(surface) = &mut self.surface else { unreachable!() };
                let mut configure = |surface: &mut crate::surface::NativeSurface, config: &wgpu::SurfaceConfiguration, child: &mut dyn CanvasSurface| {
                    surface.configure(self.renderer.device(), config);
                    child.on_surface_configured();
                    swap_chain_addresses = (self.platform.swap_chain_addresses)(surface);
                    configured = true;
                };
                if child.take_surface_replaced() {
                    surface.reopen(&self.instance, child.target())?;
                    child.check_identity_transform(surface, self.renderer.adapter())?;
                    lost = true;
                }
                if lost || needs_configure {
                    (self.config.present_mode, self.config.width, self.config.height) = (present_mode, target_extent[0], target_extent[1]);
                    (self.config.usage, self.config.desired_maximum_frame_latency) = (desired_usage, next_latency);
                    configure(surface, &self.config, child);
                }
                if lost { return Ok(()); }
                match surface.get_current_texture() {
                    wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => {
                        acquired = Some(AcquiredCanvasTarget::Surface(t));
                    }
                    wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {}
                    wgpu::CurrentSurfaceTexture::Outdated => configure(surface, &self.config, child),
                    wgpu::CurrentSurfaceTexture::Lost => {
                        surface.reopen(&self.instance, child.target())?;
                        child.check_identity_transform(surface, self.renderer.adapter())?;
                        configure(surface, &self.config, child);
                        lost = true;
                    }
                    wgpu::CurrentSurfaceTexture::Validation => return Err(surface_validation_failure(&self.watch)),
                }
                Ok(())
            })?;
            if !permitted {
                return Ok(None);
            }
            if lost {
                self.shown_chrome = 0;
                self.presented_view = None;
                self.presenter.commit_present(false);
                self.presenter.set_target_retention(TargetRetention::Discarded);
            }
            if configured {
                self.record_probe([self.config.width, self.config.height], swap_chain_addresses);
                self.clock.set_present_timing(PresentTiming::for_surface(self.config.present_mode, self.platform.ink));
                self.surface_configured = true;
                self.presenter.set_target_retention(TargetRetention::for_surface(&self.config));
            }
            acquired
        };
        let Some(target) = acquired else {
            return Ok(None);
        };
        let actual = [target.texture().width(), target.texture().height()];
        let fits = if self.child.has_viewport() {
            actual[0] >= expected[0] && actual[1] >= expected[1]
        } else {
            actual == expected
        };
        if !fits {
            self.surface_configured = false;
            return Ok(None);
        }
        Ok(Some(target))
    }

    fn publish_inner(
        &mut self,
        target: AcquiredCanvasTarget,
        drawable: DrawableTarget,
        composed: Option<(Arc<dyn ComposedLayer>, ComposedFrame)>,
        aim: FrameAim,
        #[cfg(any(test, feature = "bench"))] mut timing: Option<&mut crate::timing::Timing>,
        #[cfg(any(test, feature = "test-support"))] queued_frames_at_chrome_admission: Option<usize>,
    ) -> Result<bool, String> {
        let _presentation = self.renderer.prioritize_raster_presentation();
        self.presenter.set_surface_rotation(drawable.quarter_turns);
        match &composed {
            Some((chrome, frame)) => self.show_chrome(chrome, frame),
            None => {
                self.presenter.overlay(None, []);
                self.presenter.elevated_overlays(Vec::new(), Vec::new());
            }
        }
        let camera = self.last_view.expect("rendered document");
        let geom = self.geometry.expect("rendered geometry");
        self.presenter.set_min_held_generation(composed.as_ref().map_or(0, |(_, f)| f.turned_at));
        let surround = self.surround;
        #[cfg(any(test, feature = "test-support"))]
        if let Some(timing) = &timing {
            timing.camera_work(&self.renderer);
            timing.hdr_view(self.hdr_rendition);
        }
        let view = target.texture().create_view(&Default::default());
        let mut encoder = self
            .renderer
            .device()
            .create_command_encoder(&Default::default());
        self.presenter
            .encode(&self.renderer, &mut encoder, &view, camera, surround)
            .map_err(error)?;
        #[cfg(any(test, feature = "test-support"))]
        if let Some(timing) = &timing {
            timing.backdrop(self.presenter.backdrop_frames());
            timing.overview(
                (!self.overviews.is_empty()).then(|| self.renderer.canvas_preview_revision()),
            );
        }
        #[cfg(any(test, feature = "bench"))]
        if let Some(timing) = &mut timing {
            timing.encoded(&mut self.renderer, &mut encoder);
        }
        let commands = encoder.finish();
        drop(view);
        #[cfg(any(test, feature = "bench"))]
        if let Some(timing) = &timing {
            timing.mark(1);
        }
        if self.drop_invalidated_live_preview() {
            self.presenter.commit_present(false);
            return Ok(false);
        }
        let mut commands = Some(commands);
        let mut target = Some(target);
        let mut ticket = None;
        let mut readiness = None;
        let presented = Self::present_if_permitted(self.child.as_mut(), drawable, |child| {
            if self.chrome.first == FirstChrome::Granted {
                child.synchronize()?;
                child.initial_commit();
            }
            let _ = child.geometry(geom);
            if let Some(stroke) = self.renderer.take_settled_final() {
                let at = (self.drawn, (self.platform.monotonic_ns)());
                self.clock.recorder().with(|recorder| recorder.settled(stroke, at));
            }
            let submit_ns = (self.platform.monotonic_ns)();
            ticket = self.clock.recorder().with(|recorder| recorder.begin((self.drawn, submit_ns), self.renderer.take_composed_ink())).flatten();
            let present_id = ticket.map_or(0, |t| t.id);
            if let Some(commands) = commands.take() {
                self.renderer.submit_commands([commands]);
            }
            #[cfg(any(test, feature = "bench"))]
            if let Some(timing) = &timing {
                timing.mark(2);
            }
            let presented_wake = self.preparation.clone().map(|preparation| Arc::new(move || preparation.notify()) as Arc<dyn Fn() + Send + Sync>);
            if let Some(completion) = self.launch_frame.submit(
                self.renderer.active_document().map(|(owner, _)| owner),
                self.renderer.showing_drawing() && !self.renderer.has_pending_submission(),
                presented_wake,
            ) {
                let done = completion.clone();
                self.renderer.on_gpu_done(move || done.gpu_completed());
                child.launch_frame(completion);
            }
            let ink = self.pending_canvas_present && self.presented_view.is_none_or(|presented| presented == camera);
            let feedback = FrameFeedback { presentation: self.clock.presenting((self.platform.monotonic_ns)(), ink), present_id, ..FrameFeedback::new(aim) };
            readiness = (aim.period_ns != 0).then(|| feedback.clone());
            #[cfg(any(test, feature = "test-support"))]
            child.feedback_camera(timing.as_ref().map_or(0, |t| t.id()), feedback, camera.document_to_surface, self.renderer.canvas_preview_revision(), composed.as_ref().map_or(self.chrome.requested, |(_, f)| f.revision), queued_frames_at_chrome_admission);
            #[cfg(not(any(test, feature = "test-support")))]
            child.feedback(0, feedback);
            #[cfg(any(test, feature = "bench"))]
            if let Some(timing) = &timing {
                timing.mark(3);
            }
            child.set_viewport_crop([camera.width_px, camera.height_px], geom.scale);
            if let Some(frame) = readiness.clone() {
                let (clock, now_ns) = (self.clock.clone(), self.platform.monotonic_ns);
                self.renderer.on_gpu_done(move || clock.frame_ready(&frame, now_ns()));
            } else {
                #[cfg(any(test, feature = "bench"))]
                if present_id != 0 {
                    let (clock, now_ns) = (self.clock.clone(), self.platform.monotonic_ns);
                    self.renderer.on_gpu_done(move || clock.gpu_done(present_id, now_ns()));
                }
            }
            if let Some(target) = target.take() {
                let composed_ref = composed.as_ref().map(|(c, f)| (c.as_ref(), f));
                Self::present_acquired(child, &self.renderer, target, composed_ref, [camera.width_px, camera.height_px]);
            }
            Ok(())
        })?;
        self.presenter.commit_present(presented);
        self.sync_tab_switch_fading();
        if !presented {
            if self.drawable_target().is_none() {
                self.surface_configured = false;
                self.shown_chrome = 0;
            }
            self.pending_present = true;
            return Ok(false);
        }
        self.presenter.set_committed_generation(geom.epoch);
        if let Some((_, frame)) = &composed {
            self.shown_chrome = frame.revision;
        }
        self.presented_view = Some(camera);
        if self.presenter.tab_switch_fading() {
            self.last_fade_present_ns = Some(self.runtime.now_ns());
        }
        if let Some(frame) = &readiness {
            self.clock.frame_handed(frame, true);
        }
        if self.renderer.showing_drawing() { self.awaiting_switch_handoff = false; }
        let next_receipt = self.presenter.committed_main_document().filter(|&d| Some(d) == self.renderer.active_document())
            .and_then(|document| if self.renderer.live_view_ready(camera, false) { Some(PresentedReceipt { document, complete: self.presenter.committed_main_whole() }) }
                else { self.report.presented_receipt().filter(|r| r.document == document).map(|_| PresentedReceipt { document, complete: false }) });
        if self.report.set_presented_receipt(next_receipt) { wake_canvas(&self.wake, &self.presented_chrome); }
        let (credited_nonempty, credited_empty) = self.live_candidates.on_present(true);
        if let Some(count) = credited_nonempty {
            layer_render_wgpu::performance_trace::counter(c"Capy live edit presented candidates", count);
            #[cfg(any(test, feature = "test-support"))]
            if let Some(timing) = &timing { timing.live_candidates(count); }
        }
        if let Some(count) = credited_empty {
            layer_render_wgpu::performance_trace::counter(c"Capy live edit presented empty", count);
        }
        let presented_ns = (self.platform.monotonic_ns)();
        if let Some(ticket) = ticket {
            self.clock.recorder().with(|recorder| recorder.handed(ticket.id, true, presented_ns));
            #[cfg(any(test, feature = "bench"))]
            if ticket.detail {
                let (counters, submission) = (self.renderer.work_counters(), self.renderer.submitted_updates());
                let phases: Vec<_> = self.renderer.take_profiled_phases().into_iter()
                    .map(|(submission, phase, elapsed_ns)| crate::frame_record::PhaseSample { submission, phase, elapsed_ns }).collect();
                self.clock.recorder().with(|recorder| {
                    recorder.work(ticket.id, counters, submission);
                    recorder.phases(&phases);
                });
            }
        }
        self.clock.submitted(presented_ns);
        if let Some(state) = composed.as_ref().and_then(|(_, frame)| frame.chrome.as_ref()) {
            if self.chrome.first == FirstChrome::Granted {
                self.chrome.requested = state.revision;
                if self.chrome.publish().is_some() { notify_chrome_ready(&self.wake, &self.presented_chrome); }
            } else if self.chrome.first == FirstChrome::Visible && state.revision > self.chrome.published {
                (self.chrome.requested, self.chrome.published) = (state.revision, state.revision);
                self.presented_chrome.publish(state.revision);
                notify_chrome_ready(&self.wake, &self.presented_chrome);
            }
        } else if let Some(revision) = self.chrome.publish() {
            if self.chrome.first == FirstChrome::Visible { self.presented_chrome.publish(revision); }
            if self.chrome.first == FirstChrome::Submitted { notify_chrome_ready(&self.wake, &self.presented_chrome); }
        }
        #[cfg(any(test, feature = "bench"))]
        if let Some(timing) = timing {
            timing.end(&mut self.renderer, ticket.map(|ticket| (self.clock.clone(), ticket.id)));
        }
        self.pending_present = self.launch_frame.waiting() && self.last_view.is_some();
        self.pending_canvas_present = false;
        self.geometry_changed = false;
        self.presented_at = Some(web_time::Instant::now());
        if let Some(frame) = self.host_frame() {
            self.presented_serial = Some(frame.serial);
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(pacer) = &self.compile_pacer {
            pacer.note_present();
        }
        self.renderer.after_present();
        self.present_navigator()?;
        Ok(true)
    }
    fn capture_presenter(&self, color: crate::display_color::ViewColor, geometry: Geometry) -> Result<ViewportPresenter, String> {
        let mut presenter = ViewportPresenter::for_surface(&self.renderer, wgpu::TextureFormat::Rgba8UnormSrgb, color.surface()).map_err(error)?;
        presenter.inherit_proof(&self.renderer, &self.presenter);
        presenter.inherit_backdrop(&self.renderer, &self.presenter);
        let mode = if self.hdr.preview_sdr {
            layer_render_wgpu::HdrViewMode::SdrRendition
        } else {
            layer_render_wgpu::HdrViewMode::Shoulder
        };
        presenter.set_hdr_view(&self.renderer, self.hdr_rendition, 1., mode).map_err(error)?;
        presenter.set_color_picker(self.picker);
        presenter.set_cursor(self.renderer.device(), &self.cursor, geometry.scale);
        presenter.set_overviews(&self.renderer, &self.overviews);
        Ok(presenter)
    }
    fn submit_capture(&mut self) -> Option<CaptureFlight> {
        let capture = self.captures.front_mut()?;
        let Some((view, geometry)) = self.last_view.zip(self.geometry) else {
            self.captures.pop_front().unwrap().reply.send(Err("Canvas has not rendered".into()));
            return None;
        };
        let (held, color) = (capture.presenter.take(), capture.color);
        let presenter = match held.map_or_else(|| self.capture_presenter(color, geometry), Ok) {
            Ok(presenter) => presenter,
            Err(failure) => {
                self.captures.pop_front().unwrap().reply.send(Err(failure));
                return None;
            }
        };
        let capture = self.captures.front_mut().unwrap();
        let presenter = capture.presenter.insert(presenter);
        if !presenter.readback_ready(&self.renderer) { return None; }
        let mut capture = self.captures.pop_front().unwrap();
        match capture.presenter.as_mut().unwrap().submit_readback_rgba8(&self.renderer, view, self.surround) {
            Ok(mapped) => Some((Box::pin(mapped), capture.reply)),
            Err(failure) => {
                capture.reply.send(Err(error(failure)));
                None
            }
        }
    }
    fn captures_runnable(&self) -> bool {
        self.captures.front().is_some_and(|capture| capture.presenter.is_none()) || !self.capture_flights.is_empty() && !self.capture_front_waits
    }
    async fn advance_captures(&mut self) {
        let mut submitted = self.submit_capture();
        if submitted.is_none() && self.capture_flights.is_empty() { return; }
        std::future::poll_fn(|context| {
            if let Some((mut mapped, reply)) = submitted.take() {
                match mapped.as_mut().poll(context) {
                    Poll::Ready(result) => {
                        reply.send(result.map_err(error));
                        return Poll::Ready(());
                    }
                    Poll::Pending => self.capture_flights.push_back((mapped, reply)),
                }
            }
            self.capture_front_waits = self.capture_flights[0].0.as_mut().poll(context).map(|result| {
                let (_, reply) = self.capture_flights.pop_front().unwrap();
                reply.send(result.map_err(error));
            }).is_pending();
            Poll::Ready(())
        }).await
    }
}

struct PendingCapture {
    color: crate::display_color::ViewColor,
    reply: ReadbackReply,
    presenter: Option<ViewportPresenter>,
}
type CaptureFlight = (Pin<Box<dyn Future<Output = Result<ReadbackImage, layer_render_wgpu::GpuRasterError>>>>, ReadbackReply);

#[cfg(test)]
mod live_edit_presentation_tests {
    use super::LiveCandidatePresentation;
    use layer_core::StrokeId;
    use layer_render::{LiveEditOutcome, LiveEditOutcomeKind, LiveEditReceipt};

    fn live_outcome(kind: LiveEditOutcomeKind, attempt: StrokeId, candidate: u64) -> LiveEditOutcome {
        LiveEditOutcome { receipt: LiveEditReceipt { attempt, candidate, ..Default::default() }, kind }
    }

    #[test]
    fn live_edit_presented_candidates_counts_each_presented_candidate_once_and_ignores_pans() {
        let target = layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(0));
        let frame = |attempt: u64, candidate: u64, mode: layer_render::LiveEditFrameMode| {
            Some(layer_render::LiveEditFrame {
                attempt: StrokeId::transient(attempt),
                candidate, scene: 0, ordinal: 0, carried_before: false,
                target,
                mode,
                sub_range: None,
                tile_size: None,
                step_work: 0,
            })
        };
        let mut tracker = LiveCandidatePresentation::default();
        tracker.note_outcome(&live_outcome(LiveEditOutcomeKind::Deferred, StrokeId::transient(1), 1));
        tracker.note_submitted_frame(frame(1, 1, layer_render::LiveEditFrameMode::Preview));
        assert_eq!(tracker.on_present(true), (None, None));

        tracker.note_outcome(&live_outcome(LiveEditOutcomeKind::Rendered, StrokeId::transient(2), 1));
        tracker.note_submitted_frame(frame(2, 1, layer_render::LiveEditFrameMode::Preview));
        assert_eq!(tracker.on_present(false), (None, None));
        tracker.note_submitted_frame(frame(3, 0, layer_render::LiveEditFrameMode::Restore));
        assert_eq!(tracker.on_present(true), (None, None));

        tracker.note_outcome(&live_outcome(LiveEditOutcomeKind::Rendered, StrokeId::transient(4), 2));
        tracker.note_submitted_frame(frame(4, 2, layer_render::LiveEditFrameMode::Preview));
        assert_eq!(tracker.on_present(false), (None, None));
        tracker.note_outcome(&live_outcome(LiveEditOutcomeKind::Rendered, StrokeId::transient(5), 3));
        tracker.note_submitted_frame(frame(5, 3, layer_render::LiveEditFrameMode::Preview));
        assert_eq!(tracker.on_present(true), (Some(1), None));
        assert_eq!(tracker.on_present(true), (None, None));

        tracker.note_outcome(&live_outcome(LiveEditOutcomeKind::Rendered, StrokeId::transient(6), 3));
        tracker.note_submitted_frame(frame(6, 3, layer_render::LiveEditFrameMode::Preview));
        assert_eq!(tracker.on_present(true), (None, None));

        tracker.note_outcome(&live_outcome(LiveEditOutcomeKind::IntentionalEmpty, StrokeId::transient(7), 4));
        tracker.note_submitted_frame(frame(7, 4, layer_render::LiveEditFrameMode::IntentionalEmpty));
        assert_eq!(tracker.on_present(true), (None, Some(1)));
        assert_eq!(tracker.on_present(true), (None, None));

        tracker.note_outcome(&live_outcome(LiveEditOutcomeKind::Rendered, StrokeId::transient(8), 5));
        tracker.note_submitted_frame(frame(8, 5, layer_render::LiveEditFrameMode::Preview));
        assert_eq!(tracker.on_present(true), (Some(2), None));

        tracker.note_outcome(&live_outcome(LiveEditOutcomeKind::IntentionalEmpty, StrokeId::transient(9), 6));
        tracker.note_submitted_frame(frame(9, 6, layer_render::LiveEditFrameMode::IntentionalEmpty));
        assert_eq!(tracker.on_present(true), (None, Some(2)));
    }

    #[test]
    fn live_edit_outcome_flag_clears_when_drained_before_push_finishes() {
        let report = super::FrameReport::default();
        let mut candidates = LiveCandidatePresentation::default();
        assert!(report.push_live_edit_outcomes(
            &mut candidates,
            [live_outcome(LiveEditOutcomeKind::Rendered, StrokeId::transient(1), 1)],
            true,
        ));
        let mut drained = Vec::new();
        let mut step = 0usize;
        let outcomes = std::iter::from_fn(|| {
            step += 1;
            match step {
                1 => Some(live_outcome(LiveEditOutcomeKind::Rendered, StrokeId::transient(2), 2)),
                2 => {
                    while let Some(outcome) = report.take_live_edit_outcome() {
                        drained.push(outcome);
                    }
                    None
                }
                _ => None,
            }
        });
        assert!(report.push_live_edit_outcomes(&mut candidates, outcomes, true));
        assert_eq!(drained.len(), 2);
        assert!(
            !report
                .has_live_edit_outcomes
                .load(std::sync::atomic::Ordering::Acquire),
            "draining the live edit queue must not leave has_live_edit_outcomes stuck true"
        );
        assert!(report.live_edit_outcomes.lock().unwrap().is_empty());
    }

    #[test]
    fn live_edit_presented_candidates_retains_credit_through_held_and_deferred_successor() {
        let target = layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(0));
        let frame = |attempt: u64, candidate: u64, mode: layer_render::LiveEditFrameMode| {
            Some(layer_render::LiveEditFrame {
                attempt: StrokeId::transient(attempt),
                candidate, scene: 0, ordinal: 0, carried_before: false,
                target,
                mode,
                sub_range: None,
                tile_size: None,
                step_work: 0,
            })
        };
        let mut tracker = LiveCandidatePresentation::default();
        tracker.note_outcome(&live_outcome(LiveEditOutcomeKind::Rendered, StrokeId::transient(1), 1));
        tracker.note_submitted_frame(frame(1, 1, layer_render::LiveEditFrameMode::Preview));
        assert_eq!(tracker.on_present(false), (None, None));

        tracker.note_outcome(&live_outcome(LiveEditOutcomeKind::Deferred, StrokeId::transient(2), 2));
        tracker.note_submitted_frame(frame(2, 2, layer_render::LiveEditFrameMode::Preview));
        assert_eq!(
            tracker.on_present(true),
            (Some(1), None),
            "presenting preserved candidate A after candidate B defers must still credit A"
        );

        tracker.note_outcome(&live_outcome(LiveEditOutcomeKind::Rendered, StrokeId::transient(3), 3));
        tracker.note_submitted_frame(frame(3, 3, layer_render::LiveEditFrameMode::Preview));
        assert_eq!(tracker.on_present(false), (None, None));
        assert_eq!(
            tracker.on_present(true),
            (Some(2), None),
            "presenting preserved candidate after a Held frame must still credit it"
        );
    }

    #[test]
    fn live_edit_invalidated_attempt_dropped_at_dequeue_and_never_presented() {
        use super::*;
        let target = layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(0));
        let make_live = |attempt: u64, candidate: u64, mode: layer_render::LiveEditFrameMode| {
            layer_render::LiveEditFrame {
                attempt: StrokeId::transient(attempt),
                candidate, scene: 0, ordinal: 0, carried_before: false,
                target,
                mode,
                sub_range: None,
                tile_size: None,
                step_work: 0,
            }
        };
        let mut tracker = LiveCandidatePresentation::default();
        tracker.note_outcome(&live_outcome(LiveEditOutcomeKind::Rendered, StrokeId::transient(4), 10));
        tracker.note_invalidated(StrokeId::transient(4).0);
        assert_eq!(tracker.on_present(true), (None, None));
        tracker.note_outcome(&live_outcome(LiveEditOutcomeKind::Rendered, StrokeId::transient(4), 10));
        tracker.note_outcome(&live_outcome(LiveEditOutcomeKind::IntentionalEmpty, StrokeId::transient(3), 9));
        assert_eq!(tracker.on_present(true), (None, None));
        tracker.note_outcome(&live_outcome(LiveEditOutcomeKind::Rendered, StrokeId::transient(5), 11));
        assert_eq!(tracker.on_present(true), (Some(1), None));

        let doc = layer_core::Document::new(
            layer_core::authored::PortableId::random(),
            64,
            64,
            layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
        );
        let style = layer_render::DabStyle::for_brush(
            &layer_core::default_brush(layer_core::DefaultBrushPreset::GPen),
            layer_core::StrokeTool::Brush,
        );
        let make_frame = |live: layer_render::LiveEditFrame| Frame {
            overlays: Arc::default(),
            time_seconds: 0.0,
            view: ViewState { width_px: 64, height_px: 64, document_to_surface: [1., 0., 0., 1., 0., 0.] },
            extent: [64, 64],
            scene: Arc::new(doc.scene().snapshot()),
            inspect_mask: None,
            transform_preview: None,
            fill_preview: None,
            fill_reveal: None,
            canvas_transition: layer_render::CanvasFade::default(),
            live_edit_frame: Some(live),
            scene_preview_active: false,
            selection_overlays: Arc::default(),
            dabs: Arc::from([]),
            batches: vec![DabBatch {
                preview_end: None,
                stroke_id: live.attempt,
                target,
                kind: layer_render::DabBatchKind::Preview,
                stroke_start: true,
                stroke_end: true,
                held_preview: false,
                first_dab: 0,
                dab_count: 0,
                first_stroke_dab: 0,
                style: style.clone(),
                damage: layer_core::Rect::EMPTY,
            }],
            restore_rasters: Vec::new(),
            stamp_publication: None,
            reset: false,
            input_order: 0,
            composite: false,
            commit_rasters: true,
            blend_space: layer_core::BlendSpace::Linear,
            present: true,
            chrome: ChromePresentation {
                revision: 0,
                surround: [0.; 4],
                backdrops: Vec::new(),
                style: Default::default(),
                backdrop_hold: false,
                overviews: Vec::new(),
            },
            aim: FrameAim::default(),
            pending_rasters: PendingRasters::default(),
            memory_refusals: 0,
            held: layer_render_wgpu::HeadHold::default(),
            ink: InkFrame::default(),
            draw: 0,
            #[cfg(any(test, feature = "bench"))]
            queued_ns: 0,
        };
        let report = super::FrameReport::default();
        report.invalidated_live_attempt.store(StrokeId::transient(4).0, Ordering::Release);
        let mut stale = make_frame(make_live(4, 10, layer_render::LiveEditFrameMode::Preview));
        assert!(stale.withdraw_refused(&report, None));
        assert!(stale.batches.is_empty());
        assert!(stale.live_edit_frame.is_none());

        let mut fresh = make_frame(make_live(5, 11, layer_render::LiveEditFrameMode::Preview));
        assert!(!fresh.withdraw_refused(&report, None));
        assert_eq!(fresh.batches.len(), 1);
        assert_eq!(fresh.live_edit_frame.unwrap().attempt, StrokeId::transient(5));

        let mut candidates = LiveCandidatePresentation::default();
        let (six, eight) = (StrokeId::transient(6), StrokeId::transient(8));
        report.push_live_edit_outcomes(&mut candidates, [live_outcome(LiveEditOutcomeKind::Deferred, six, 12)], false);
        let mut failed_sibling = make_frame(make_live(6, 12, layer_render::LiveEditFrameMode::Preview));
        assert!(failed_sibling.withdraw_refused(&report, candidates.failed), "a slice after its attempt's failed slice never draws");
        assert!(failed_sibling.batches.is_empty() && failed_sibling.live_edit_frame.is_none());
        let mut retry = make_frame(make_live(7, 12, layer_render::LiveEditFrameMode::Preview));
        assert!(!retry.withdraw_refused(&report, candidates.failed));

        report.push_live_edit_outcomes(&mut candidates, [live_outcome(LiveEditOutcomeKind::Refused, eight, 13)], true);
        let mut repeat = make_frame(make_live(8, 13, layer_render::LiveEditFrameMode::Preview));
        repeat.batches.clear();
        assert!(repeat.withdraw_refused(&report, candidates.failed), "a repeat of a failed final never draws");
        let mut same_attempt_retry = make_frame(make_live(8, 13, layer_render::LiveEditFrameMode::Preview));
        assert!(!same_attempt_retry.withdraw_refused(&report, candidates.failed));
        report.push_live_edit_outcomes(&mut candidates, [live_outcome(LiveEditOutcomeKind::Rendered, eight, 13)], true);
        let mut later_repeat = make_frame(make_live(8, 13, layer_render::LiveEditFrameMode::Preview));
        later_repeat.batches.clear();
        assert!(!later_repeat.withdraw_refused(&report, candidates.failed), "a drawn retry clears the failure");
    }
}

