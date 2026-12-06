use crate::clock::now_ns;
use ctk_loop::{FrameScheduler, Job, JobLane, JobRunner, LoopHost, LoopRole, LoopStart, LoopWaker, RuntimeClock, ShellJoin};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::Arc;
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;

const DEFAULT_PERIOD_NS: u64 = 16_666_667;
const JOB_SLICE_NS: u64 = 4_000_000;

type FrameHook = Box<dyn Fn(u64, u64)>;
type TurnHook = Box<dyn Fn()>;

struct Driver {
    delivery_posted: Cell<bool>,
    frame_requested: Cell<bool>,
    timer: Cell<Option<i32>>,
    visible: Cell<bool>,
    last_frame_ns: Cell<u64>,
    period_ns: Cell<u64>,
    port: Option<web_sys::MessagePort>,
    _on_message: Closure<dyn FnMut()>,
    on_frame: Closure<dyn FnMut(f64)>,
    on_hidden_frame: Closure<dyn FnMut()>,
    on_timer: Closure<dyn FnMut()>,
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
            delivery_posted: Cell::new(false),
            frame_requested: Cell::new(false),
            timer: Cell::new(None),
            visible: Cell::new(true),
            last_frame_ns: Cell::new(0),
            period_ns: Cell::new(DEFAULT_PERIOD_NS),
            port,
            _on_message: on_message,
            on_frame: Closure::new(|time_ms: f64| frame(crate::clock::event_ns(time_ms))),
            on_hidden_frame: Closure::new(|| frame(now_ns())),
            on_timer: Closure::new(|| {
                DRIVER.with(|driver| driver.timer.set(None));
                request_frame();
            }),
            before_frame: RefCell::new(None),
            after_turn: RefCell::new(None),
        }
    }
}

thread_local! {
    static SCHEDULER: FrameScheduler = FrameScheduler::default();
    static DRIVER: Driver = Driver::new();
    static JOBS: RefCell<VecDeque<Job>> = const { RefCell::new(VecDeque::new()) };
}

pub struct FrameLoopHost;

impl LoopHost for FrameLoopHost {
    fn waker(&self, _clock: Arc<dyn RuntimeClock>) -> Arc<dyn LoopWaker> {
        Arc::new(FrameWaker)
    }

    fn start(&self, role: LoopRole, start: LoopStart, _waker: Arc<dyn LoopWaker>) -> Result<Box<dyn ShellJoin>, String> {
        SCHEDULER.with(|scheduler| scheduler.start(role, start));
        wake();
        Ok(Box::new(Detached))
    }

    fn job_lane(&self, _name: &str) -> Result<JobLane, String> {
        Ok(std::sync::Arc::new(FrameLane))
    }
}

struct FrameLane;

impl JobRunner for FrameLane {
    fn submit(&self, job: Job) -> bool {
        JOBS.with(|jobs| jobs.borrow_mut().push_back(job));
        wake();
        true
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
    if JOBS.with(|jobs| !jobs.borrow().is_empty()) {
        wake();
    }
}

pub struct FrameWaker;

impl LoopWaker for FrameWaker {
    fn wake(&self) {
        wake();
    }

    fn wait_until(&self, _deadline_ns: Option<u64>) {}
}

pub(crate) struct Detached;

impl ShellJoin for Detached {
    fn join(self: Box<Self>) {}
}

pub(crate) fn set_shell_hooks(before_frame: FrameHook, after_turn: TurnHook) {
    DRIVER.with(|driver| {
        driver.before_frame.replace(Some(before_frame));
        driver.after_turn.replace(Some(after_turn));
    });
}

pub(crate) fn set_visible(visible: bool) {
    if DRIVER.with(|driver| !driver.visible.replace(visible) && visible) {
        driver_frame_reset();
        request_frame();
    }
}

pub(crate) fn period_ns() -> u64 {
    DRIVER.with(|driver| driver.period_ns.get())
}

pub fn wake() {
    DRIVER.with(|driver| {
        if !driver.delivery_posted.replace(true)
            && let Some(port) = &driver.port
        {
            let _ = port.post_message(&wasm_bindgen::JsValue::UNDEFINED);
        }
    });
}

pub(crate) fn request_frame() {
    DRIVER.with(|driver| {
        if driver.frame_requested.replace(true) {
            return;
        }
        let Some(window) = web_sys::window() else { return };
        let requested = if driver.visible.get() {
            window.request_animation_frame(driver.on_frame.as_ref().unchecked_ref()).is_ok()
        } else {
            window
                .set_timeout_with_callback_and_timeout_and_arguments_0(driver.on_hidden_frame.as_ref().unchecked_ref(), 0)
                .is_ok()
        };
        driver.frame_requested.set(requested);
    });
}

fn driver_frame_reset() {
    DRIVER.with(|driver| driver.last_frame_ns.set(0));
}

fn deliver() {
    DRIVER.with(|driver| driver.delivery_posted.set(false));
    SCHEDULER.with(FrameScheduler::deliver);
    after_turn();
    run_jobs();
    request_frame();
}

fn frame(time_ns: u64) {
    let period_ns = DRIVER.with(|driver| {
        driver.frame_requested.set(false);
        let last = driver.last_frame_ns.replace(time_ns);
        let delta = time_ns.saturating_sub(last);
        if last != 0 && (4_000_000..=50_000_000).contains(&delta) {
            driver.period_ns.set((driver.period_ns.get() * 7 + delta) / 8);
        }
        driver.period_ns.get()
    });
    DRIVER.with(|driver| {
        if let Some(hook) = driver.before_frame.borrow().as_ref() {
            hook(time_ns, period_ns);
        }
    });
    let next = SCHEDULER.with(FrameScheduler::frame);
    after_turn();
    schedule(next, period_ns);
}

fn after_turn() {
    DRIVER.with(|driver| {
        if let Some(hook) = driver.after_turn.borrow().as_ref() {
            hook();
        }
    });
}

fn schedule(next: Option<u64>, period_ns: u64) {
    let Some(deadline) = next else { return };
    let now = now_ns();
    if deadline <= now.saturating_add(period_ns) {
        request_frame();
        return;
    }
    DRIVER.with(|driver| {
        let Some(window) = web_sys::window() else { return };
        if let Some(timer) = driver.timer.take() {
            window.clear_timeout_with_handle(timer);
        }
        let delay_ms = ((deadline - now) / 1_000_000).min(i32::MAX as u64) as i32;
        driver.timer.set(
            window
                .set_timeout_with_callback_and_timeout_and_arguments_0(driver.on_timer.as_ref().unchecked_ref(), delay_ms)
                .ok(),
        );
    });
}
