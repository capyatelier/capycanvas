use crate::clock::{WebClock, now_ns};
use ctk_loop::{
    AsyncJob, Delivery, ExitNotice, FrameKind, FramePeriod, FrameRequests, FrameScheduler, HostFrame, Job, JobLane, JobRunner, LoopHost, LoopSlot, LoopStage, RuntimeClock,
    ShellJoin, Trigger, TurnYielder, WorkerLane,
};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;

const DEFAULT_PERIOD_NS: u64 = 16_666_667;
const JOB_SLICE_NS: u64 = 4_000_000;

type FrameHook = Rc<dyn Fn()>;
type TurnHook = Rc<dyn Fn()>;

struct Driver {
    requests: RefCell<FrameRequests>,
    frame_handle: Cell<Option<i32>>,
    timer: Cell<Option<i32>>,
    period: RefCell<FramePeriod>,
    port: Option<web_sys::MessagePort>,
    _on_message: Closure<dyn FnMut()>,
    on_frame: Closure<dyn FnMut(f64)>,
    on_hidden_frame: Closure<dyn FnMut()>,
    on_timer: Closure<dyn FnMut()>,
    before_turn: RefCell<Option<TurnHook>>,
    before_frame: RefCell<Option<FrameHook>>,
    after_turn: RefCell<Option<TurnHook>>,
}

impl Driver {
    fn new() -> Self {
        let on_message = Closure::<dyn FnMut()>::new(deliver);
        let port = web_sys::MessageChannel::new().ok().map(|channel| {
            channel.port2().set_onmessage(Some(on_message.as_ref().unchecked_ref()));
            channel.port1()
        });
        Self {
            requests: RefCell::default(),
            frame_handle: Cell::new(None),
            timer: Cell::new(None),
            period: RefCell::new(FramePeriod::new(DEFAULT_PERIOD_NS)),
            port,
            _on_message: on_message,
            on_frame: Closure::new(|time_ms: f64| frame(crate::clock::event_ns(time_ms), true)),
            on_hidden_frame: Closure::new(|| frame(now_ns(), false)),
            on_timer: Closure::new(wake_due),
            before_turn: RefCell::new(None),
            before_frame: RefCell::new(None),
            after_turn: RefCell::new(None),
        }
    }
}

thread_local! {
    static SCHEDULER: FrameScheduler = FrameScheduler::new(Arc::new(wake));
    static DRIVER: Driver = Driver::new();
    static JOBS: RefCell<VecDeque<Job>> = const { RefCell::new(VecDeque::new()) };
    static PRESENTED: Cell<bool> = const { Cell::new(false) };
    static PRESENT_WAITERS: RefCell<Vec<js_sys::Function>> = const { RefCell::new(Vec::new()) };
    static IN_TURN: Cell<bool> = const { Cell::new(false) };
    static HOST_FRAME: Cell<HostFrame> = const { Cell::new(HostFrame {
        serial: 0, timestamp_ns: 0, period_ns: DEFAULT_PERIOD_NS, active: false, visible: true,
    }) };
}

struct TurnGuard;

impl Drop for TurnGuard {
    fn drop(&mut self) {
        IN_TURN.set(false);
    }
}

struct FrameGuard;

impl Drop for FrameGuard {
    fn drop(&mut self) {
        update_host_frame(|frame| frame.active = false);
    }
}

fn update_host_frame(update: impl FnOnce(&mut HostFrame)) {
    HOST_FRAME.with(|slot| {
        let mut frame = slot.get();
        update(&mut frame);
        slot.set(frame);
    });
}

pub(crate) fn host_frame() -> HostFrame {
    HOST_FRAME.get()
}

pub fn first_presented() -> js_sys::Promise {
    js_sys::Promise::new(&mut |resolve, _| {
        if PRESENTED.get() {
            let _ = resolve.call0(&wasm_bindgen::JsValue::UNDEFINED);
        } else {
            PRESENT_WAITERS.with(|waiters| waiters.borrow_mut().push(resolve));
        }
    })
}

pub(crate) fn main_presented() {
    if PRESENTED.replace(true) {
        return;
    }
    for resolve in PRESENT_WAITERS.take() {
        let _ = resolve.call0(&wasm_bindgen::JsValue::UNDEFINED);
    }
}

pub struct FrameLoopHost;

impl LoopHost for FrameLoopHost {
    fn clock(&self) -> Arc<dyn RuntimeClock> {
        Arc::new(WebClock)
    }

    fn register(&self, stage: LoopStage, _name: &'static str) -> Result<LoopSlot, String> {
        let (id, waker) = SCHEDULER.with(|scheduler| scheduler.register(stage));
        Ok(LoopSlot::new(waker, move |start| {
            SCHEDULER.with(|scheduler| scheduler.start(id, start));
            Ok(Box::new(ScheduledJoin(id)) as Box<dyn ShellJoin>)
        }))
    }

    fn job_lane(&self, _name: &str) -> Result<JobLane, String> {
        Ok(ctk_loop::serial_lane(Arc::new(FrameLane)))
    }

    fn exit_signal(&self) -> (ExitNotice, Box<dyn ShellJoin>) {
        (Box::new(|| {}), Box::new(Detached))
    }

    fn worker_lane(&self, name: &str) -> Result<WorkerLane, String> {
        crate::workers::worker_lane(name)
    }
}

pub(crate) fn submit_frame_job(job: Job) -> bool {
    JOBS.with(|jobs| jobs.borrow_mut().push_back(job));
    wake();
    true
}

struct FrameLane;

impl JobRunner for FrameLane {
    fn submit(&self, job: Job) -> bool {
        submit_frame_job(job)
    }

    fn spawn(&self, job: AsyncJob) -> bool {
        wasm_bindgen_futures::spawn_local(job());
        true
    }

    fn turn_yielder(&self) -> TurnYielder {
        TurnYielder::via_submit(submit_frame_job)
    }
}

fn run_jobs() {
    let deadline = now_ns().saturating_add(JOB_SLICE_NS);
    while let Some(job) = JOBS.with(|jobs| jobs.borrow_mut().pop_front()) {
        job();
        if now_ns() >= deadline {
            break;
        }
    }
}

fn finish_turn(before: Delivery) {
    let pending = SCHEDULER.with(FrameScheduler::has_pending) || JOBS.with(|jobs| !jobs.borrow().is_empty());
    run(DRIVER.with(|driver| driver.requests.borrow_mut().end_turn(before, pending)));
}

fn run(trigger: Option<Trigger>) {
    let Some(trigger) = trigger else { return };
    let fallback = DRIVER.with(|driver| {
        let window = web_sys::window();
        match trigger {
            Trigger::Post => {
                let posted = driver.port.as_ref().is_some_and(|port| port.post_message(&wasm_bindgen::JsValue::UNDEFINED).is_ok());
                if posted { None } else { driver.requests.borrow_mut().post_failed() }
            }
            Trigger::Frame(kind) => {
                let handle = window.and_then(|window| match kind {
                    FrameKind::Animation => window.request_animation_frame(driver.on_frame.as_ref().unchecked_ref()).ok(),
                    FrameKind::Task => window
                        .set_timeout_with_callback_and_timeout_and_arguments_0(driver.on_hidden_frame.as_ref().unchecked_ref(), 0)
                        .ok(),
                });
                driver.frame_handle.set(handle);
                if handle.is_some() { None } else { driver.requests.borrow_mut().frame_failed(kind) }
            }
            Trigger::Timer(wake_ns) => {
                let delay_ms = (wake_ns.saturating_sub(now_ns()).div_ceil(1_000_000)).min(i32::MAX as u64) as i32;
                let handle = window.and_then(|window| {
                    window.set_timeout_with_callback_and_timeout_and_arguments_0(driver.on_timer.as_ref().unchecked_ref(), delay_ms).ok()
                });
                driver.timer.set(handle);
                if handle.is_some() { None } else { driver.requests.borrow_mut().timer_failed() }
            }
            Trigger::CancelTimer => {
                if let (Some(window), Some(timer)) = (window, driver.timer.take()) { window.clear_timeout_with_handle(timer); }
                None
            }
        }
    });
    run(fallback);
}

pub(crate) struct Detached;

impl ShellJoin for Detached {
    fn join(self: Box<Self>) {}
}

struct ScheduledJoin(u64);

impl ShellJoin for ScheduledJoin {
    fn join(self: Box<Self>) {}

    fn on_exit(self: Box<Self>, done: ExitNotice) {
        SCHEDULER.with(|scheduler| scheduler.on_exit(self.0, done));
    }
}

pub(crate) fn set_shell_hooks(before_turn: TurnHook, before_frame: FrameHook, after_turn: TurnHook) {
    DRIVER.with(|driver| {
        driver.before_turn.replace(Some(before_turn));
        driver.before_frame.replace(Some(before_frame));
        driver.after_turn.replace(Some(after_turn));
    });
}

pub(crate) fn clear_shell_hooks() {
    DRIVER.with(|driver| {
        driver.before_turn.take();
        driver.before_frame.take();
        driver.after_turn.take();
    });
}

pub(crate) fn set_visible(visible: bool) {
    update_host_frame(|frame| frame.visible = visible);
    let swap = DRIVER.with(|driver| driver.requests.borrow_mut().set_visible(visible));
    if let Some((cancelled, scheduled)) = swap {
        DRIVER.with(|driver| cancel_frame(driver, cancelled));
        run(Some(Trigger::Frame(scheduled)));
    }
    if visible {
        driver_frame_reset();
        request_frame();
    }
}

pub(crate) fn period_ns() -> u64 {
    DRIVER.with(|driver| driver.period.borrow().period_ns())
}

pub fn wake() {
    run(DRIVER.with(|driver| driver.requests.borrow_mut().wake()));
}

pub(crate) fn request_frame() {
    run(DRIVER.with(|driver| driver.requests.borrow_mut().request()).map(Trigger::Frame));
}

fn cancel_frame(driver: &Driver, kind: FrameKind) {
    let (Some(window), Some(handle)) = (web_sys::window(), driver.frame_handle.take()) else { return };
    match kind {
        FrameKind::Animation => drop(window.cancel_animation_frame(handle)),
        FrameKind::Task => window.clear_timeout_with_handle(handle),
    }
}

fn driver_frame_reset() {
    DRIVER.with(|driver| driver.period.borrow_mut().restart());
}

fn deliver() {
    if handle_turn(None, Delivery::Idle, true) {
        request_frame();
    }
}

pub(crate) fn deliver_sync() {
    if IN_TURN.get() {
        return;
    }
    let before = DRIVER.with(|driver| driver.requests.borrow_mut().begin_turn());
    if handle_turn(None, before, true) {
        request_frame();
    }
}

pub(crate) fn deliver_tap() {
    if IN_TURN.get() {
        return;
    }
    let before = DRIVER.with(|driver| driver.requests.borrow_mut().begin_turn());
    if handle_turn(None, before, false) {
        request_frame();
    }
}

fn wake_due() {
    let (before, due_by_ns) = DRIVER.with(|driver| {
        driver.timer.set(None);
        let mut requests = driver.requests.borrow_mut();
        requests.timer_fired();
        (requests.begin_turn(), requests.due_by(now_ns(), driver.period.borrow().period_ns()))
    });
    handle_turn(Some(due_by_ns), before, true);
    request_frame();
}

fn handle_turn(due_by_ns: Option<u64>, before: Delivery, run_pending_jobs: bool) -> bool {
    IN_TURN.set(true);
    let _guard = TurnGuard;
    before_turn();
    let changed = SCHEDULER.with(|scheduler| due_by_ns.map_or_else(|| scheduler.deliver(), |due_by_ns| scheduler.handle_due(due_by_ns)));
    after_turn();
    if run_pending_jobs {
        run_jobs();
    }
    finish_turn(before);
    changed
}

fn frame(time_ns: u64, visible: bool) {
    IN_TURN.set(true);
    let _guard = TurnGuard;
    let (period_ns, due_by_ns) = DRIVER.with(|driver| {
        driver.requests.borrow_mut().settle();
        driver.frame_handle.set(None);
        let period_ns = if visible {
            driver.period.borrow_mut().observe(time_ns)
        } else {
            driver.period.borrow().period_ns()
        };
        (period_ns, driver.requests.borrow().due_by(time_ns, period_ns).max(now_ns()))
    });
    update_host_frame(|frame| *frame = HostFrame {
        serial: frame.serial.wrapping_add(1).max(1),
        timestamp_ns: time_ns,
        period_ns,
        active: true,
        visible,
    });
    let _frame_guard = FrameGuard;
    let before = DRIVER.with(|driver| driver.requests.borrow_mut().begin_turn());
    before_turn();
    if let Some(hook) = DRIVER.with(|driver| driver.before_frame.borrow().clone()) {
        hook();
    }
    let next = SCHEDULER.with(|scheduler| scheduler.frame(due_by_ns));
    after_turn();
    if before == Delivery::Owed {
        run_jobs();
    }
    finish_turn(before);
    schedule(next, due_by_ns.max(now_ns()), period_ns);
}

fn before_turn() {
    if let Some(hook) = DRIVER.with(|driver| driver.before_turn.borrow().clone()) {
        hook();
    }
}

fn after_turn() {
    if let Some(hook) = DRIVER.with(|driver| driver.after_turn.borrow().clone()) {
        hook();
    }
}

fn schedule(next: Option<u64>, due_by_ns: u64, period_ns: u64) {
    for trigger in DRIVER.with(|driver| driver.requests.borrow_mut().arm(next, due_by_ns, period_ns)) {
        run(Some(trigger));
    }
}
