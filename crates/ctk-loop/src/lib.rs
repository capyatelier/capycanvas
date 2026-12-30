mod frame;
#[cfg(any(target_os = "linux", target_os = "android"))]
pub mod linux;
#[cfg(not(target_arch = "wasm32"))]
mod stepped;
mod worker;

pub use frame::{Delivery, FrameKind, FramePeriod, FrameRequests, FrameScheduler, NextTurn, Trigger, TurnRequest};
#[cfg(not(target_arch = "wasm32"))]
pub use stepped::SteppedLoopHost;
pub use worker::{
    PendingJobs, Settled, WorkerBlob, WorkerBuffer, WorkerByteSource, WorkerCall, WorkerDone,
    WorkerFileCall, WorkerFileDone, WorkerFileJob, WorkerFileOpener, WorkerFileOutput,
    WorkerInputFile, WorkerJob, WorkerLane, WorkerReadAt, WorkerReply, WorkerRunner, lane_workers,
};

pub use error_sink::{report_error, set_error_sink};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread::JoinHandle;
use std::time::Instant;

#[cfg(not(target_arch = "wasm32"))]
pub trait MaybeSend: Send {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send + ?Sized> MaybeSend for T {}
#[cfg(target_arch = "wasm32")]
pub trait MaybeSend {}
#[cfg(target_arch = "wasm32")]
impl<T: ?Sized> MaybeSend for T {}

#[cfg(not(target_arch = "wasm32"))]
pub trait MaybeSync: Sync {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Sync + ?Sized> MaybeSync for T {}
#[cfg(target_arch = "wasm32")]
pub trait MaybeSync {}
#[cfg(target_arch = "wasm32")]
impl<T: ?Sized> MaybeSync for T {}

pub fn run_detached(name: &str, work: impl FnOnce() + MaybeSend + 'static) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let pending = Arc::new(Mutex::new(Some(work)));
        let detached = pending.clone();
        let spawned = std::thread::Builder::new().name(name.into()).spawn(move || {
            let work = detached.lock().unwrap().take();
            if let Some(work) = work {
                work();
            }
        });
        if spawned.is_ok() {
            return;
        }
        let work = pending.lock().unwrap().take();
        if let Some(work) = work {
            work();
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = name;
        work();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostFrame {
    pub serial: u64,
    pub timestamp_ns: u64,
    pub period_ns: u64,
    pub active: bool,
    pub visible: bool,
}

impl HostFrame {
    pub fn next_wake_ns(self, now_ns: u64) -> u64 {
        if self.visible {
            now_ns.saturating_add(1)
        } else {
            now_ns.saturating_add(self.period_ns.max(1_000_000))
        }
    }
}

pub trait RuntimeClock: Send + Sync + 'static {
    fn now_ns(&self) -> u64;
    fn host_frame(&self) -> Option<HostFrame> {
        None
    }
}

impl RuntimeClock for fn() -> u64 {
    fn now_ns(&self) -> u64 {
        self()
    }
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

#[cfg(not(target_arch = "wasm32"))]
pub struct CondvarWaker {
    clock: Arc<dyn RuntimeClock>,
    signaled: Mutex<bool>,
    cv: std::sync::Condvar,
}

#[cfg(not(target_arch = "wasm32"))]
impl CondvarWaker {
    pub fn new(clock: Arc<dyn RuntimeClock>) -> Self {
        Self { clock, signaled: Mutex::new(false), cv: std::sync::Condvar::new() }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl LoopWaker for CondvarWaker {
    fn wake(&self) {
        *self.signaled.lock().unwrap() = true;
        self.cv.notify_all();
    }

    fn wait_until(&self, deadline_ns: Option<u64>) {
        let mut signaled = self.signaled.lock().unwrap();
        while !*signaled {
            match deadline_ns {
                None => signaled = self.cv.wait(signaled).unwrap(),
                Some(deadline) => {
                    let now = self.clock.now_ns();
                    if now >= deadline {
                        break;
                    }
                    signaled = self.cv.wait_timeout(signaled, std::time::Duration::from_nanos(deadline - now)).unwrap().0;
                }
            }
        }
        *signaled = false;
    }
}

pub struct ChannelSender<T> {
    tx: mpsc::Sender<T>,
    waker: Arc<dyn LoopWaker>,
}

impl<T> Clone for ChannelSender<T> {
    fn clone(&self) -> Self {
        Self { tx: self.tx.clone(), waker: self.waker.clone() }
    }
}

impl<T> ChannelSender<T> {
    pub fn new(tx: mpsc::Sender<T>, waker: Arc<dyn LoopWaker>) -> Self {
        Self { tx, waker }
    }

    pub fn send(&self, msg: T) -> Result<(), mpsc::SendError<T>> {
        self.send_noted(msg, || {})
    }

    pub fn send_noted(&self, msg: T, queued: impl FnOnce()) -> Result<(), mpsc::SendError<T>> {
        self.tx.send(msg)?;
        queued();
        self.waker.wake();
        Ok(())
    }

    pub fn waker(&self) -> &Arc<dyn LoopWaker> {
        &self.waker
    }
}

pub fn channel<T>(waker: Arc<dyn LoopWaker>) -> (ChannelSender<T>, mpsc::Receiver<T>) {
    let (tx, rx) = mpsc::channel();
    (ChannelSender::new(tx, waker), rx)
}

pub type ExitNotice = Job;

pub trait ShellJoin: MaybeSend + 'static {
    fn join(self: Box<Self>);

    fn on_exit(self: Box<Self>, done: ExitNotice) {
        run_detached("ctk-exit", move || {
            self.join();
            done();
        });
    }
}

impl ShellJoin for JoinHandle<()> {
    fn join(self: Box<Self>) {
        let _ = (*self).join();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handled {
    Idle,
    Changed,
    Stop,
}

pub trait LoopBody: 'static {
    fn handle(&mut self) -> Handled;
    fn render(&mut self) -> Option<u64>;
}

pub const RUN_AGAIN: Option<u64> = Some(0);

#[cfg(not(target_arch = "wasm32"))]
pub type LoopStart = Box<dyn FnOnce() -> Option<Box<dyn LoopBody>> + Send>;
#[cfg(target_arch = "wasm32")]
pub type LoopStart = Box<dyn FnOnce() -> Option<Box<dyn LoopBody>>>;

struct TaskWake(Arc<dyn LoopWaker>);

impl std::task::Wake for TaskWake {
    fn wake(self: Arc<Self>) {
        self.0.wake();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.wake();
    }
}

pub fn task_waker(waker: Arc<dyn LoopWaker>) -> std::task::Waker {
    Arc::new(TaskWake(waker)).into()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LoopStage(pub u16);

type SlotStart = Box<dyn FnOnce(LoopStart) -> Result<Box<dyn ShellJoin>, String> + Send>;

pub struct LoopSlot {
    pub waker: Arc<dyn LoopWaker>,
    start: SlotStart,
}

impl LoopSlot {
    pub fn new(
        waker: Arc<dyn LoopWaker>,
        start: impl FnOnce(LoopStart) -> Result<Box<dyn ShellJoin>, String> + Send + 'static,
    ) -> Self {
        Self { waker, start: Box::new(start) }
    }

    pub fn start(self, body: LoopStart) -> Result<Box<dyn ShellJoin>, String> {
        (self.start)(body)
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub type Job = Box<dyn FnOnce() + Send>;
#[cfg(target_arch = "wasm32")]
pub type Job = Box<dyn FnOnce()>;

pub type LocalFuture = std::pin::Pin<Box<dyn std::future::Future<Output = ()>>>;

#[cfg(not(target_arch = "wasm32"))]
pub type AsyncJob = Box<dyn FnOnce() -> LocalFuture + Send>;
#[cfg(target_arch = "wasm32")]
pub type AsyncJob = Box<dyn FnOnce() -> LocalFuture>;

#[derive(Clone, Copy)]
pub struct TurnYielder {
    #[cfg(target_arch = "wasm32")]
    submit: Option<fn(Job) -> bool>,
}

impl TurnYielder {
    pub const fn immediate() -> Self {
        Self {
            #[cfg(target_arch = "wasm32")]
            submit: None,
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub const fn via_submit(submit: fn(Job) -> bool) -> Self {
        Self { submit: Some(submit) }
    }

    pub fn yield_turn(self) -> YieldTurn {
        YieldTurn {
            #[cfg(target_arch = "wasm32")]
            submit: self.submit,
            #[cfg(target_arch = "wasm32")]
            state: None,
            yielded: false,
        }
    }
}

#[cfg(target_arch = "wasm32")]
struct YieldState {
    ready: bool,
    waker: Option<std::task::Waker>,
}

pub struct YieldTurn {
    #[cfg(target_arch = "wasm32")]
    submit: Option<fn(Job) -> bool>,
    #[cfg(target_arch = "wasm32")]
    state: Option<Arc<Mutex<YieldState>>>,
    yielded: bool,
}

impl std::future::Future for YieldTurn {
    type Output = ();

    fn poll(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<()> {
        #[cfg(target_arch = "wasm32")]
        if let Some(submit) = self.submit {
            if let Some(state) = &self.state {
                let mut guard = state.lock().unwrap();
                if guard.ready {
                    return std::task::Poll::Ready(());
                }
                guard.waker = Some(cx.waker().clone());
                return std::task::Poll::Pending;
            }
            let state = Arc::new(Mutex::new(YieldState {
                ready: false,
                waker: Some(cx.waker().clone()),
            }));
            let wake_state = Arc::clone(&state);
            let queued = submit(Box::new(move || {
                let waker = {
                    let mut guard = wake_state.lock().unwrap();
                    guard.ready = true;
                    guard.waker.take()
                };
                if let Some(waker) = waker {
                    waker.wake();
                }
            }));
            if !queued {
                return std::task::Poll::Ready(());
            }
            self.state = Some(state);
            return std::task::Poll::Pending;
        }
        if self.yielded {
            std::task::Poll::Ready(())
        } else {
            self.yielded = true;
            cx.waker().wake_by_ref();
            std::task::Poll::Pending
        }
    }
}

pub trait JobRunner: MaybeSend + MaybeSync + 'static {
    fn submit(&self, job: Job) -> bool;

    #[cfg(not(target_arch = "wasm32"))]
    fn spawn(&self, job: AsyncJob) -> bool {
        self.submit(Box::new(move || block_on(job())))
    }

    #[cfg(target_arch = "wasm32")]
    fn spawn(&self, job: AsyncJob) -> bool;

    fn turn_yielder(&self) -> TurnYielder {
        TurnYielder::immediate()
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn block_on<F: std::future::Future>(future: F) -> F::Output {
    let waker = Arc::new(CondvarWaker::new(Arc::new(StdMonotonicClock)));
    let task = task_waker(waker.clone());
    let mut future = std::pin::pin!(future);
    loop {
        if let std::task::Poll::Ready(value) = future.as_mut().poll(&mut std::task::Context::from_waker(&task)) {
            return value;
        }
        waker.wait_until(None);
    }
}

fn panic_message(panic: Box<dyn std::any::Any + Send>) -> String {
    panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|text| (*text).to_owned()))
        .unwrap_or_else(|| "The job panicked".into())
}

struct CatchUnwind<F>(std::pin::Pin<Box<F>>);

impl<F: std::future::Future> std::future::Future for CatchUnwind<F> {
    type Output = Result<F::Output, String>;

    fn poll(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<Self::Output> {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.0.as_mut().poll(cx))) {
            Ok(poll) => poll.map(Ok),
            Err(panic) => std::task::Poll::Ready(Err(panic_message(panic))),
        }
    }
}

pub type JobLane = Arc<dyn JobRunner>;

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome<T> {
    Done(T),
    Cancelled,
    Failed(String),
}

struct Completion<T, Done: FnOnce(Outcome<T>)>(Option<Done>, std::marker::PhantomData<fn(T)>);

impl<T, Done: FnOnce(Outcome<T>)> Completion<T, Done> {
    fn finish(mut self, outcome: Outcome<T>) {
        if let Some(done) = self.0.take() {
            done(outcome);
        }
    }
}

impl<T, Done: FnOnce(Outcome<T>)> Drop for Completion<T, Done> {
    fn drop(&mut self) {
        if let Some(done) = self.0.take() {
            done(Outcome::Failed("The job lane stopped before the job ran".into()));
        }
    }
}

impl dyn JobRunner {
    pub fn run(&self, job: impl FnOnce() + MaybeSend + 'static) -> bool {
        self.submit(Box::new(job))
    }

    pub fn request<T: 'static>(
        &self,
        cancelled: impl Fn() -> bool + MaybeSend + 'static,
        job: impl FnOnce() -> T + MaybeSend + 'static,
        done: impl FnOnce(Outcome<T>) + MaybeSend + 'static,
    ) {
        let completion = Completion(Some(done), std::marker::PhantomData);
        self.run(move || {
            let outcome = if cancelled() {
                Outcome::Cancelled
            } else {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).map_or_else(|panic| Outcome::Failed(panic_message(panic)), Outcome::Done)
            };
            completion.finish(outcome);
        });
    }

    pub fn request_async<T: 'static, F: std::future::Future<Output = T> + 'static>(
        &self,
        cancelled: impl Fn() -> bool + MaybeSend + 'static,
        job: impl FnOnce() -> F + MaybeSend + 'static,
        done: impl FnOnce(Outcome<T>) + MaybeSend + 'static,
    ) {
        let completion = Completion(Some(done), std::marker::PhantomData);
        self.spawn(Box::new(move || {
            Box::pin(async move {
                let outcome = if cancelled() {
                    Outcome::Cancelled
                } else {
                    CatchUnwind(Box::pin(job())).await.map_or_else(Outcome::Failed, Outcome::Done)
                };
                completion.finish(outcome);
            })
        }));
    }
}

#[derive(Default)]
struct DrainNotice(Option<Job>);

impl Drop for DrainNotice {
    fn drop(&mut self) {
        if let Some(notice) = self.0.take() {
            notice();
        }
    }
}

struct DrainingLane {
    lane: JobLane,
    notice: Mutex<DrainNotice>,
}

impl JobRunner for DrainingLane {
    fn submit(&self, job: Job) -> bool {
        self.lane.submit(job)
    }

    fn spawn(&self, job: AsyncJob) -> bool {
        self.lane.spawn(job)
    }

    fn turn_yielder(&self) -> TurnYielder {
        self.lane.turn_yielder()
    }
}

impl Drop for DrainingLane {
    fn drop(&mut self) {
        let notice = std::mem::take(self.notice.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner));
        self.lane.run(move || drop(notice));
    }
}

#[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "Lanes without threads share the loop's thread"))]
pub fn notify_when_drained(lane: JobLane, drained: impl FnOnce() + MaybeSend + 'static) -> JobLane {
    Arc::new(DrainingLane { lane, notice: Mutex::new(DrainNotice(Some(Box::new(drained)))) })
}

enum QueuedJob {
    Run(Job),
    Spawn(AsyncJob),
}

#[derive(Default)]
struct SerialState {
    queued: VecDeque<QueuedJob>,
    running: bool,
}

struct SerialQueue {
    lane: JobLane,
    state: Mutex<SerialState>,
}

impl SerialQueue {
    fn state(&self) -> std::sync::MutexGuard<'_, SerialState> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn start_next(self: &Arc<Self>) {
        let next = {
            let mut state = self.state();
            if state.running {
                return;
            }
            let Some(next) = state.queued.pop_front() else { return };
            state.running = true;
            next
        };
        let turn = SerialTurn(Arc::clone(self));
        match next {
            QueuedJob::Run(job) => self.lane.submit(Box::new(move || {
                let _turn = turn;
                job();
            })),
            QueuedJob::Spawn(job) => self.lane.spawn(Box::new(move || {
                let future = job();
                Box::pin(async move {
                    let _turn = turn;
                    future.await;
                })
            })),
        };
    }
}

struct SerialTurn(Arc<SerialQueue>);

impl Drop for SerialTurn {
    fn drop(&mut self) {
        self.0.state().running = false;
        self.0.start_next();
    }
}

struct SerialLane(Arc<SerialQueue>);

impl SerialLane {
    fn queue(&self, job: QueuedJob) -> bool {
        self.0.state().queued.push_back(job);
        self.0.start_next();
        true
    }
}

impl JobRunner for SerialLane {
    fn submit(&self, job: Job) -> bool {
        self.queue(QueuedJob::Run(job))
    }

    fn spawn(&self, job: AsyncJob) -> bool {
        self.queue(QueuedJob::Spawn(job))
    }

    fn turn_yielder(&self) -> TurnYielder {
        self.0.lane.turn_yielder()
    }
}

#[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "Lanes without threads share the loop's thread"))]
pub fn serial_lane(lane: JobLane) -> JobLane {
    Arc::new(SerialLane(Arc::new(SerialQueue { lane, state: Mutex::default() })))
}

struct StoppedLane;

impl JobRunner for StoppedLane {
    fn submit(&self, _job: Job) -> bool {
        false
    }

    #[cfg(target_arch = "wasm32")]
    fn spawn(&self, _job: AsyncJob) -> bool {
        false
    }
}

pub fn stopped_lane() -> JobLane {
    Arc::new(StoppedLane)
}

pub trait LoopHost: Send + Sync + 'static {
    fn clock(&self) -> Arc<dyn RuntimeClock>;
    fn register(&self, stage: LoopStage, name: &'static str) -> Result<LoopSlot, String>;
    fn job_lane(&self, name: &str) -> Result<JobLane, String>;
    fn exit_signal(&self) -> (ExitNotice, Box<dyn ShellJoin>);

    fn lane_end(&self, lane: JobLane) -> Box<dyn ShellJoin> {
        let (last_job, end) = self.exit_signal();
        Box::new(LaneEnd { lane, last_job, end })
    }

    fn worker_lane(&self, name: &str) -> Result<WorkerLane, String> {
        self.job_lane(name).map(lane_workers)
    }
}

enum TeardownStep {
    Exit(Box<dyn ShellJoin>),
    Run(ExitNotice),
}

#[derive(Default)]
#[must_use]
pub struct Teardown(VecDeque<TeardownStep>);

impl Teardown {
    pub fn after(mut self, join: Option<Box<dyn ShellJoin>>) -> Self {
        self.0.extend(join.map(TeardownStep::Exit));
        self
    }

    pub fn then(mut self, work: impl FnOnce() + MaybeSend + 'static) -> Self {
        self.0.push_back(TeardownStep::Run(Box::new(work)));
        self
    }

    pub fn chain(mut self, next: Teardown) -> Self {
        self.0.extend(next.0);
        self
    }

    pub fn start(mut self, done: ExitNotice) {
        loop {
            match self.0.pop_front() {
                None => return done(),
                Some(TeardownStep::Run(work)) => work(),
                Some(TeardownStep::Exit(join)) => return join.on_exit(Box::new(move || self.start(done))),
            }
        }
    }
}

struct LaneEnd {
    lane: JobLane,
    last_job: ExitNotice,
    end: Box<dyn ShellJoin>,
}

impl ShellJoin for LaneEnd {
    fn join(self: Box<Self>) {
        self.lane.submit(self.last_job);
        self.end.join();
    }
}

struct ExitWait(mpsc::Receiver<()>);

impl ShellJoin for ExitWait {
    fn join(self: Box<Self>) {
        let _ = self.0.recv();
    }
}

type GateWaiters = Option<Vec<Arc<dyn LoopWaker>>>;

#[derive(Clone)]
pub struct StartGate(Arc<Mutex<GateWaiters>>);

impl StartGate {
    pub fn closed() -> Self {
        Self(Arc::new(Mutex::new(Some(Vec::new()))))
    }

    pub fn open(&self) {
        let wakers = self.0.lock().unwrap().take();
        for waker in wakers.into_iter().flatten() {
            waker.wake();
        }
    }

    pub fn host(&self, host: Arc<dyn LoopHost>) -> Arc<dyn LoopHost> {
        Arc::new(GatedHost { host, gate: self.clone() })
    }

    fn is_open(&self) -> bool {
        self.0.lock().unwrap().is_none()
    }

    fn watch(&self, waker: &Arc<dyn LoopWaker>) -> bool {
        let mut waiting = self.0.lock().unwrap();
        if let Some(wakers) = waiting.as_mut() {
            wakers.push(waker.clone());
        }
        waiting.is_some()
    }
}

struct GatedHost {
    host: Arc<dyn LoopHost>,
    gate: StartGate,
}

impl LoopHost for GatedHost {
    fn clock(&self) -> Arc<dyn RuntimeClock> {
        self.host.clock()
    }

    fn register(&self, stage: LoopStage, name: &'static str) -> Result<LoopSlot, String> {
        let slot = self.host.register(stage, name)?;
        if !self.gate.watch(&slot.waker) {
            return Ok(slot);
        }
        let gate = self.gate.clone();
        Ok(LoopSlot::new(slot.waker.clone(), move |start| {
            slot.start(Box::new(move || Some(Box::new(GatedBody { gate, start: Some(start), body: None }) as Box<dyn LoopBody>)))
        }))
    }

    fn job_lane(&self, name: &str) -> Result<JobLane, String> {
        self.host.job_lane(name)
    }

    fn worker_lane(&self, name: &str) -> Result<WorkerLane, String> {
        self.host.worker_lane(name)
    }

    fn exit_signal(&self) -> (ExitNotice, Box<dyn ShellJoin>) {
        self.host.exit_signal()
    }
}

struct GatedBody {
    gate: StartGate,
    start: Option<LoopStart>,
    body: Option<Box<dyn LoopBody>>,
}

impl LoopBody for GatedBody {
    fn handle(&mut self) -> Handled {
        if self.body.is_none() {
            if !self.gate.is_open() {
                return Handled::Idle;
            }
            self.body = self.start.take().and_then(|start| start());
        }
        self.body.as_mut().map_or(Handled::Stop, |body| body.handle())
    }

    fn render(&mut self) -> Option<u64> {
        self.body.as_mut().and_then(|body| body.render())
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct ThreadLane(Mutex<mpsc::Sender<Job>>);

#[cfg(not(target_arch = "wasm32"))]
impl JobRunner for ThreadLane {
    fn submit(&self, job: Job) -> bool {
        self.0.lock().unwrap().send(job).is_ok()
    }
}

pub fn run(body: &mut dyn LoopBody, waker: &dyn LoopWaker) {
    while body.handle() != Handled::Stop {
        match body.render() {
            RUN_AGAIN => {}
            deadline_ns => waker.wait_until(deadline_ns),
        }
    }
}

pub type WakerFactory = Arc<dyn Fn() -> Result<Arc<dyn LoopWaker>, String> + Send + Sync>;

pub struct ThreadLoopHost {
    clock: Arc<dyn RuntimeClock>,
    wakers: WakerFactory,
}

impl ThreadLoopHost {
    pub fn new(clock: Arc<dyn RuntimeClock>, wakers: WakerFactory) -> Self {
        Self { clock, wakers }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_condvars(clock: Arc<dyn RuntimeClock>) -> Self {
        let waker_clock = clock.clone();
        Self::new(clock, Arc::new(move || Ok(Arc::new(CondvarWaker::new(waker_clock.clone())) as Arc<dyn LoopWaker>)))
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for ThreadLoopHost {
    fn default() -> Self {
        Self::with_condvars(Arc::new(StdMonotonicClock))
    }
}

impl LoopHost for ThreadLoopHost {
    fn clock(&self) -> Arc<dyn RuntimeClock> {
        self.clock.clone()
    }

    fn register(&self, _stage: LoopStage, name: &'static str) -> Result<LoopSlot, String> {
        let waker = (self.wakers)()?;
        let thread_waker = waker.clone();
        Ok(LoopSlot::new(waker, move |start| spawn_loop(name, start, thread_waker)))
    }

    fn exit_signal(&self) -> (ExitNotice, Box<dyn ShellJoin>) {
        let (finished, wait) = mpsc::sync_channel(1);
        let notice: ExitNotice = Box::new(move || {
            let _ = finished.send(());
        });
        (notice, Box::new(ExitWait(wait)))
    }

    fn job_lane(&self, name: &str) -> Result<JobLane, String> {
        spawn_lane(name)
    }
}

#[cfg(target_arch = "wasm32")]
fn spawn_lane(_name: &str) -> Result<JobLane, String> {
    Err("This platform runs jobs without threads".into())
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_lane(name: &str) -> Result<JobLane, String> {
    let (tx, rx) = mpsc::channel::<Job>();
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            while let Ok(job) = rx.recv() {
                job();
            }
        })
        .map_err(|error| error.to_string())?;
    Ok(Arc::new(ThreadLane(Mutex::new(tx))))
}

#[cfg(target_arch = "wasm32")]
fn spawn_loop(_name: &'static str, _start: LoopStart, _waker: Arc<dyn LoopWaker>) -> Result<Box<dyn ShellJoin>, String> {
    Err("This platform runs loops without threads".into())
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_loop(name: &'static str, start: LoopStart, waker: Arc<dyn LoopWaker>) -> Result<Box<dyn ShellJoin>, String> {
    let thread = std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            if let Some(mut body) = start() {
                run(body.as_mut(), waker.as_ref());
            }
        })
        .map_err(|error| error.to_string())?;
    Ok(Box::new(thread))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::time::Duration;

    struct LongTurn {
        entered: mpsc::Sender<()>,
        release: mpsc::Receiver<()>,
        released: bool,
        turns: u32,
    }

    impl LoopBody for LongTurn {
        fn handle(&mut self) -> Handled {
            self.turns += 1;
            if self.turns > 1 {
                return Handled::Stop;
            }
            self.entered.send(()).unwrap();
            self.released = self.release.recv_timeout(Duration::from_secs(10)).is_ok();
            Handled::Changed
        }

        fn render(&mut self) -> Option<u64> {
            None
        }
    }

    #[test]
    fn a_send_returns_while_the_loop_is_inside_a_long_turn() {
        let waker: Arc<dyn LoopWaker> = Arc::new(CondvarWaker::new(Arc::new(StdMonotonicClock)));
        let (tx, rx) = mpsc::channel();
        let sender = ChannelSender::new(tx, waker.clone());
        let ((entered, entry), (release, held)) = (mpsc::channel(), mpsc::channel());
        let looping = std::thread::spawn(move || {
            let mut body = LongTurn { entered, release: held, released: false, turns: 0 };
            run(&mut body, &*waker);
            body.released
        });
        entry.recv_timeout(Duration::from_secs(10)).expect("the loop enters its long turn");
        sender.send(7).unwrap();
        release.send(()).unwrap();
        assert!(looping.join().unwrap(), "the send returned before the loop's turn was released");
        assert_eq!(rx.try_recv(), Ok(7));
    }

    struct Counter {
        inbox: mpsc::Receiver<u32>,
        seen: mpsc::Sender<(String, u32)>,
        renders: u32,
    }

    impl LoopBody for Counter {
        fn handle(&mut self) -> Handled {
            match self.inbox.try_iter().find(|value| *value == 0) {
                Some(_) => Handled::Stop,
                None => Handled::Changed,
            }
        }

        fn render(&mut self) -> Option<u64> {
            self.renders += 1;
            let name = std::thread::current().name().unwrap_or_default().to_owned();
            self.seen.send((name, self.renders)).unwrap();
            (self.renders == 1).then_some(0)
        }
    }

    #[test]
    fn requests_report_each_outcome_once_and_a_panic_leaves_the_lane_running() {
        let lane = ThreadLoopHost::default().job_lane("request-test").unwrap();
        let (tx, rx) = mpsc::channel();
        let report = |tx: &mpsc::Sender<Outcome<u32>>| {
            let tx = tx.clone();
            move |outcome| tx.send(outcome).unwrap()
        };
        lane.request(|| false, || 7, report(&tx));
        lane.request(|| true, || unreachable!(), report(&tx));
        lane.request(|| false, || panic!("broken codec"), report(&tx));
        lane.request(|| false, || 9, report(&tx));
        let wait = Duration::from_secs(5);
        assert_eq!(rx.recv_timeout(wait).unwrap(), Outcome::Done(7));
        assert_eq!(rx.recv_timeout(wait).unwrap(), Outcome::Cancelled);
        assert_eq!(rx.recv_timeout(wait).unwrap(), Outcome::Failed("broken codec".into()));
        assert_eq!(rx.recv_timeout(wait).unwrap(), Outcome::Done(9));
        struct Closed;
        impl JobRunner for Closed {
            fn submit(&self, _job: Job) -> bool {
                false
            }
        }
        (&Closed as &dyn JobRunner).request(|| false, || 1, report(&tx));
        assert!(matches!(rx.try_recv(), Ok(Outcome::Failed(_))));
    }

    #[test]
    fn async_requests_run_on_the_lane_and_report_each_outcome_once() {
        let lane = ThreadLoopHost::default().job_lane("async-test").unwrap();
        let (tx, rx) = mpsc::channel();
        let report = |tx: &mpsc::Sender<Outcome<u32>>| {
            let tx = tx.clone();
            move |outcome| tx.send(outcome).unwrap()
        };
        let worker = ThreadLoopHost::default().worker_lane("async-test-worker").unwrap();
        lane.request_async(|| false, move || async move {
            match worker.call(|input| Ok(input.into_iter().rev().collect()), vec![1, 2]).await {
                Outcome::Done(output) => u32::from(output[0]),
                _ => 0,
            }
        }, report(&tx));
        lane.request_async(|| true, || async { unreachable!() }, report(&tx));
        lane.request_async(|| false, || async { panic!("broken future") }, report(&tx));
        let wait = Duration::from_secs(5);
        assert_eq!(rx.recv_timeout(wait).unwrap(), Outcome::Done(2));
        assert_eq!(rx.recv_timeout(wait).unwrap(), Outcome::Cancelled);
        assert_eq!(rx.recv_timeout(wait).unwrap(), Outcome::Failed("broken future".into()));
    }

    #[test]
    fn a_worker_lane_reports_a_cancelled_request_at_once_then_outputs_and_failures_in_order_and_its_calls_resolve() {
        fn reverse(mut input: Vec<u8>) -> Result<Vec<u8>, String> {
            input.reverse();
            Ok(input)
        }
        fn refuse(_input: Vec<u8>) -> Result<Vec<u8>, String> {
            Err("broken codec".into())
        }
        let lane = ThreadLoopHost::default().worker_lane("worker-test").unwrap();
        let (tx, rx) = mpsc::channel();
        let report = |tx: &mpsc::Sender<Outcome<Vec<u8>>>| {
            let tx = tx.clone();
            move |outcome| tx.send(outcome).unwrap()
        };
        lane.request(|| true, reverse, vec![4], report(&tx));
        assert_eq!(rx.try_recv().unwrap(), Outcome::Cancelled);
        lane.request(|| false, reverse, vec![1, 2, 3], report(&tx));
        lane.request(|| false, refuse, Vec::new(), report(&tx));
        let wait = Duration::from_secs(5);
        assert_eq!(rx.recv_timeout(wait).unwrap(), Outcome::Done(vec![3, 2, 1]));
        assert_eq!(rx.recv_timeout(wait).unwrap(), Outcome::Failed("broken codec".into()));
        let waker = Arc::new(CondvarWaker::new(Arc::new(StdMonotonicClock)));
        let mut call = std::pin::pin!(lane.call(reverse, vec![5, 6]));
        let task = task_waker(waker.clone());
        loop {
            if let std::task::Poll::Ready(outcome) = call.as_mut().poll(&mut std::task::Context::from_waker(&task)) {
                assert_eq!(outcome, Outcome::Done(vec![6, 5]));
                break;
            }
            waker.wait_until(None);
        }
    }

    #[test]
    fn a_task_waker_wakes_its_loop_and_detached_work_runs_off_the_caller() {
        let waker = Arc::new(CondvarWaker::new(Arc::new(StdMonotonicClock)));
        task_waker(waker.clone()).wake_by_ref();
        waker.wait_until(None);
        let (tx, rx) = mpsc::channel();
        run_detached("detached-test", move || tx.send(std::thread::current().name().map(str::to_owned)).unwrap());
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap().as_deref(), Some("detached-test"));
    }

    #[test]
    fn a_thread_lane_runs_jobs_in_order_off_the_submitter_and_ends_with_its_last_handle() {
        let lane = ThreadLoopHost::default().job_lane("lane-test").unwrap();
        let (tx, rx) = mpsc::channel();
        let submitter = std::thread::current().id();
        for index in 0..3 {
            let tx = tx.clone();
            assert!(lane.submit(Box::new(move || tx.send((index, std::thread::current().id())).unwrap())));
        }
        drop((lane, tx));
        for index in 0..3 {
            let (received, thread) = rx.recv_timeout(Duration::from_secs(1)).unwrap();
            assert_eq!(received, index);
            assert_ne!(thread, submitter);
        }
        assert!(matches!(rx.recv_timeout(Duration::from_secs(1)), Err(mpsc::RecvTimeoutError::Disconnected)));
    }

    #[test]
    fn a_draining_lane_notifies_after_its_last_handle_drops_and_every_job_and_capture_is_gone() {
        struct Capture(mpsc::Sender<&'static str>);
        impl Drop for Capture {
            fn drop(&mut self) {
                self.0.send("capture dropped").unwrap();
            }
        }
        let (tx, rx) = mpsc::channel();
        let drained = tx.clone();
        let lane = notify_when_drained(ThreadLoopHost::default().job_lane("drain-test").unwrap(), move || drained.send("drained").unwrap());
        let (release, held) = mpsc::channel::<()>();
        let (capture, follow_up, reply) = (Capture(tx.clone()), lane.clone(), tx);
        lane.run(move || {
            held.recv().unwrap();
            let _capture = capture;
            follow_up.run(move || reply.send("follow-up").unwrap());
        });
        drop(lane);
        assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
        release.send(()).unwrap();
        let order: Vec<_> = (0..3).map(|_| rx.recv_timeout(Duration::from_secs(5)).unwrap()).collect();
        assert_eq!(order, ["capture dropped", "follow-up", "drained"]);
    }

    #[derive(Default)]
    struct Interleaved {
        jobs: Mutex<VecDeque<Job>>,
        spawned: Mutex<VecDeque<AsyncJob>>,
    }

    impl JobRunner for Interleaved {
        fn submit(&self, job: Job) -> bool {
            self.jobs.lock().unwrap().push_back(job);
            true
        }

        fn spawn(&self, job: AsyncJob) -> bool {
            self.spawned.lock().unwrap().push_back(job);
            true
        }
    }

    impl Interleaved {
        fn turn(&self, tasks: &mut Vec<LocalFuture>) {
            loop {
                let job = self.jobs.lock().unwrap().pop_front();
                let Some(job) = job else { break };
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
            }
            loop {
                let spawn = self.spawned.lock().unwrap().pop_front();
                let Some(spawn) = spawn else { break };
                tasks.push(spawn());
            }
            let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
            tasks.retain_mut(|task| task.as_mut().poll(&mut cx).is_pending());
        }
    }

    type Log = Arc<Mutex<Vec<&'static str>>>;

    fn logged(log: &Log, entry: &'static str) -> impl FnOnce() + Send + 'static {
        let log = Arc::clone(log);
        move || log.lock().unwrap().push(entry)
    }

    fn logged_async(log: &Log, entry: &'static str, gate: Option<Arc<std::sync::atomic::AtomicBool>>) -> AsyncJob {
        let log = Arc::clone(log);
        Box::new(move || {
            Box::pin(async move {
                log.lock().unwrap().push(entry);
                if let Some(gate) = gate {
                    std::future::poll_fn(|_| if gate.load(std::sync::atomic::Ordering::Acquire) { std::task::Poll::Ready(()) } else { std::task::Poll::Pending }).await;
                    log.lock().unwrap().push("A end");
                }
            })
        })
    }

    #[test]
    fn a_serial_lane_runs_sync_and_async_jobs_one_at_a_time_in_order_and_drains_last() {
        let browser = Arc::new(Interleaved::default());
        let log = Log::default();
        let gate = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let other = serial_lane(browser.clone());
        let lane = notify_when_drained(serial_lane(browser.clone()), logged(&log, "drain"));
        lane.spawn(logged_async(&log, "A", Some(gate.clone())));
        let clone = lane.clone();
        clone.run(logged(&log, "B"));
        clone.spawn(logged_async(&log, "C", None));
        drop((lane, clone));
        other.run(logged(&log, "other lane"));
        browser.submit(Box::new(logged(&log, "frame callback")));
        let mut tasks = Vec::new();
        for _ in 0..4 {
            browser.turn(&mut tasks);
        }
        assert_eq!(*log.lock().unwrap(), ["other lane", "frame callback", "A"]);
        gate.store(true, std::sync::atomic::Ordering::Release);
        for _ in 0..6 {
            browser.turn(&mut tasks);
        }
        assert_eq!(*log.lock().unwrap(), ["other lane", "frame callback", "A", "A end", "B", "C", "drain"]);
    }

    #[test]
    fn a_serial_lane_moves_on_after_a_dropped_or_panicking_job_and_queues_jobs_submitted_from_a_job() {
        let browser = Arc::new(Interleaved::default());
        let log = Log::default();
        let lane = serial_lane(browser.clone());
        let again = lane.clone();
        let reentrant = logged(&log, "reentrant");
        lane.run(move || {
            again.run(reentrant);
            panic!("the job fails after queueing another");
        });
        lane.run(logged(&log, "after the panic"));
        lane.spawn(logged_async(&log, "suspended", Some(Arc::default())));
        lane.run(logged(&log, "after the cancel"));
        let mut tasks = Vec::new();
        for _ in 0..4 {
            browser.turn(&mut tasks);
        }
        assert_eq!(*log.lock().unwrap(), ["after the panic", "suspended"]);
        tasks.clear();
        for _ in 0..2 {
            browser.turn(&mut tasks);
        }
        assert_eq!(*log.lock().unwrap(), ["after the panic", "suspended", "after the cancel", "reentrant"]);
    }

    #[test]
    fn a_stopped_lane_refuses_jobs_and_fails_requests_at_once() {
        let lane = stopped_lane();
        assert!(!lane.submit(Box::new(|| unreachable!())));
        let (tx, rx) = mpsc::channel();
        lane.request(|| false, || unreachable!(), move |outcome: Outcome<()>| tx.send(outcome).unwrap());
        assert_eq!(rx.try_recv().unwrap(), Outcome::Failed("The job lane stopped before the job ran".into()));
    }

    #[test]
    fn thread_host_runs_a_body_on_its_own_thread_until_it_breaks_waking_on_sends_and_due_deadlines() {
        let slot = ThreadLoopHost::default().register(LoopStage(0), "canvas-gpu").unwrap();
        let (tx, inbox) = channel(slot.waker.clone());
        let (seen, renders) = mpsc::channel();
        let join = slot.start(Box::new(move || Some(Box::new(Counter { inbox, seen, renders: 0 }) as Box<dyn LoopBody>))).unwrap();
        let wait = Duration::from_secs(5);
        assert_eq!(renders.recv_timeout(wait).unwrap(), ("canvas-gpu".to_owned(), 1));
        assert_eq!(renders.recv_timeout(wait).unwrap().1, 2);
        assert!(renders.recv_timeout(Duration::from_millis(50)).is_err());
        tx.send(7).unwrap();
        assert_eq!(renders.recv_timeout(wait).unwrap().1, 3);
        tx.send(0).unwrap();
        join.join();
        assert!(renders.try_recv().is_err());
    }

    #[test]
    fn a_gated_loop_builds_its_body_only_once_the_gate_opens_and_reports_when_it_exits() {
        let gate = StartGate::closed();
        let slot = gate.host(Arc::new(ThreadLoopHost::default())).register(LoopStage(0), "gated").unwrap();
        let (tx, inbox) = channel(slot.waker.clone());
        let (seen, renders) = mpsc::channel();
        let (built_tx, built) = mpsc::channel();
        let join = slot
            .start(Box::new(move || {
                built_tx.send(()).unwrap();
                Some(Box::new(Counter { inbox, seen, renders: 0 }) as Box<dyn LoopBody>)
            }))
            .unwrap();
        let wait = Duration::from_secs(5);
        tx.send(7).unwrap();
        assert!(built.recv_timeout(Duration::from_millis(50)).is_err());
        gate.open();
        built.recv_timeout(wait).unwrap();
        assert_eq!(renders.recv_timeout(wait).unwrap().1, 1);
        let (exited_tx, exited) = mpsc::channel();
        join.on_exit(Box::new(move || exited_tx.send(()).unwrap()));
        assert!(exited.recv_timeout(Duration::from_millis(50)).is_err());
        tx.send(0).unwrap();
        exited.recv_timeout(wait).unwrap();
    }
}
