use super::*;
use crate::PipelineDevice;
use std::{cell::RefCell, future::Future, pin::Pin, rc::Rc, sync::Arc};

type Completion = Pin<Box<dyn Future<Output = Result<(), String>>>>;
type CompleteCallback = Box<dyn FnOnce(&Result<(), String>)>;
pub(super) struct Work {
    begin: Box<dyn FnOnce() -> Completion>,
    complete: Option<CompleteCallback>,
}
pub(crate) struct Coordinator {
    queue: RefCell<Queue<Work>>,
    pacer: RefCell<FramePacer>,
    device: PipelineDevice,
    waiting: RefCell<Vec<futures_channel::oneshot::Sender<()>>>,
    driven: std::cell::Cell<bool>,
    failures: std::cell::Cell<u64>,
    failure: RefCell<String>,
}

#[derive(Clone)]
pub struct CompileFrameDriver {
    coordinator: Arc<Coordinator>,
    id: u64,
}
impl CompileFrameDriver {
    pub fn note_present(&self) { self.coordinator.note_present(); }
    pub fn step_frame(&self, serial: u64, now_ns: u64, present_pending: bool) -> CompileFrameWake {
        self.coordinator.step_frame(serial, now_ns, present_pending)
    }
    pub fn set_hidden(&self, hidden: bool) { self.coordinator.set_hidden(hidden); }
    pub fn disable(&self) { self.coordinator.disable_frame_pacing(self.id); }
}

impl Coordinator {
    pub fn new(device: &PipelineDevice) -> Result<Arc<Self>, GpuRasterError> {
        Ok(Arc::new(Self {
            queue: RefCell::new(browser_queue(HARDWARE_CONCURRENCY.with(|threads| *threads))),
            pacer: RefCell::default(),
            device: device.for_recipe(),
            waiting: RefCell::default(),
            driven: Default::default(),
            failures: Default::default(),
            failure: RefCell::default(),
        }))
    }
    pub(super) fn with_queue<T>(&self, work: impl FnOnce(&mut Queue<Work>) -> T) -> T {
        work(&mut self.queue.borrow_mut())
    }
    fn is_unpaced(&self) -> bool { self.pacer.borrow().is_unpaced() }
    fn wake_frame_if_needed(&self) {
        if let Some(waker) = self.pacer.borrow().frame_waker(&self.queue.borrow(), Instant::now()) {
            waker();
        }
    }
    pub(super) fn notify(&self) {
        for waiting in std::mem::take(&mut *self.waiting.borrow_mut()) { let _ = waiting.send(()); }
        self.wake_frame_if_needed();
    }
    pub(super) fn notify_one(&self) { self.notify(); }
    pub(super) fn drain(&self) { self.notify(); }
    pub(super) fn enable_frame_pacing(self: &Arc<Self>, wake: Arc<dyn Fn() + Send + Sync>) -> CompileFrameDriver {
        let id = self.pacer.borrow_mut().enable(&self.queue.borrow(), wake);
        self.notify();
        CompileFrameDriver { coordinator: self.clone(), id }
    }
    fn disable_frame_pacing(&self, id: u64) {
        if self.pacer.borrow_mut().disable(id) { self.notify(); }
    }
    pub(super) fn set_hidden(&self, hidden: bool) {
        if self.pacer.borrow_mut().set_hidden(&self.queue.borrow(), hidden) { self.notify(); }
    }
    fn note_present(&self) {
        self.pacer.borrow_mut().note_present(&mut self.queue.borrow_mut(), Instant::now());
        self.wake_frame_if_needed();
    }
    fn step_frame(self: &Arc<Self>, serial: u64, now_ns: u64, present_pending: bool) -> CompileFrameWake {
        let now = Instant::now();
        let (job, wake) = {
            let (mut queue, mut pacer) = (self.queue.borrow_mut(), self.pacer.borrow_mut());
            (
                pacer.admit_for_frame(&mut queue, now, serial, true, present_pending),
                pacer.next_frame_wake(&queue, now, now_ns),
            )
        };
        if let Some(job) = job { wasm_bindgen_futures::spawn_local(run(self.clone(), job)); }
        wake
    }
    pub(super) fn drive(self: &Arc<Self>) {
        if self.driven.replace(true) { return; }
        let coordinator = Arc::downgrade(self);
        wasm_bindgen_futures::spawn_local(async move {
            while let Some(shared) = coordinator.upgrade() {
                if shared.with_queue(|queue| queue.stopped) { return; }
                let changed = shared.wait();
                let eligible = if shared.is_unpaced() {
                    let _ = shared.step(true).await;
                    shared.with_queue(|queue| queue.wake_in(Instant::now()))
                } else {
                    None
                };
                drop(shared);
                match eligible {
                    Some(delay) => changed_or_elapsed(changed, delay).await,
                    None => drop(changed.await),
                }
            }
        });
    }
    fn wait(&self) -> futures_channel::oneshot::Receiver<()> {
        let (sender, receiver) = futures_channel::oneshot::channel();
        self.waiting.borrow_mut().push(sender);
        receiver
    }
    pub(super) fn step(
        self: &Arc<Self>,
        allow_optional: bool,
    ) -> Pin<Box<dyn Future<Output = Result<(), GpuRasterError>>>> {
        let shared = self.clone();
        Box::pin(async move {
            let changed = shared.wait();
            let failures = shared.failures.get();
            let unpaced = shared.is_unpaced();
            let (jobs, running) = shared.with_queue(|queue| {
                let now = Instant::now();
                if unpaced {
                    let jobs = queue.admit(now, allow_optional);
                    (jobs, queue.required + queue.optional != 0)
                } else {
                    let active = queue.required + queue.optional != 0
                        || queue.admissible(now, allow_optional).is_some()
                        || queue.wake_in(now).is_some();
                    (Vec::new(), active)
                }
            });
            if jobs.is_empty() && !running { return Ok(()); }
            if unpaced {
                for job in jobs { wasm_bindgen_futures::spawn_local(run(shared.clone(), job)); }
            } else {
                shared.wake_frame_if_needed();
            }
            let _ = changed.await;
            if shared.failures.get() == failures {
                Ok(())
            } else {
                Err(GpuRasterError::Effect(shared.failure.borrow().clone()))
            }
        })
    }
}
#[wasm_bindgen::prelude::wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_name = setTimeout)]
    fn set_timeout(callback: &wasm_bindgen::closure::Closure<dyn FnMut()>, milliseconds: u32) -> i32;
    #[wasm_bindgen(js_name = clearTimeout)]
    fn clear_timeout(id: i32);
    #[wasm_bindgen(thread_local_v2, js_namespace = navigator, js_name = hardwareConcurrency)]
    static HARDWARE_CONCURRENCY: Option<f64>;
}
async fn changed_or_elapsed(changed: futures_channel::oneshot::Receiver<()>, delay: Duration) {
    let (elapsed, timer) = futures_channel::oneshot::channel();
    let mut elapsed = Some(elapsed);
    let callback = wasm_bindgen::closure::Closure::<dyn FnMut()>::new(move || {
        if let Some(elapsed) = elapsed.take() {
            let _ = elapsed.send(());
        }
    });
    let id = set_timeout(&callback, delay.as_micros().div_ceil(1000).min(u32::MAX.into()) as u32);
    let _ = futures_util::future::select(changed, timer).await;
    clear_timeout(id);
}
async fn run(shared: Arc<Coordinator>, job: Running<Work>) {
    let internal = shared.device.push_error_scope(wgpu::ErrorFilter::Internal);
    let memory = shared
        .device
        .push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let validation = shared
        .device
        .push_error_scope(wgpu::ErrorFilter::Validation);
    let compiled = execute(job.work.begin);
    let (validation, memory, internal) = (validation.pop(), memory.pop(), internal.pop());
    let compiled = compiled.await;
    let (a, b, c) = (validation.await, memory.await, internal.await);
    let error = a.or(b).or(c).map(|e| e.to_string());
    let compiled = compiled.and_then(|()| error.map_or(Ok(()), Err));
    if let Some(complete) = job.work.complete {
        complete(&compiled);
    }
    if let Err(error) = &compiled
        && job.class.required()
    {
        *shared.failure.borrow_mut() = error.clone();
        shared.failures.set(shared.failures.get() + 1);
    }
    let wakes = shared.queue.borrow_mut().finish(
        job.key,
        job.class,
        job.independent,
        compiled.map_err(Failed::Durable),
    );
    wake_owners(wakes, |owner, error| {
        shared.with_queue(|q| {
            q.fail(owner, error);
        })
    });
    shared.notify();
}

pub(super) fn pipeline<T: Resource>(recipe: Deferred<T>) -> Work {
    let done = Rc::new(recipe.validation());
    let validation = done.clone();
    Work {
        begin: Box::new(move || {
            validation.begin();
            recipe.compile_async()
        }),
        complete: Some(Box::new(move |result| {
            done.finish(result);
            drop(done);
        })),
    }
}
pub(super) fn task(work: impl Task) -> Work {
    Work {
        begin: Box::new(move || Box::pin(std::future::ready(work()))),
        complete: None,
    }
}
pub(super) fn asynchronous(work: impl FnOnce() -> Completion + 'static) -> Work {
    Work {
        begin: Box::new(work),
        complete: None,
    }
}
