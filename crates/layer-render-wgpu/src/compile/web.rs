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
    device: PipelineDevice,
    waiting: RefCell<Vec<futures_channel::oneshot::Sender<()>>>,
    driven: std::cell::Cell<bool>,
    failures: std::cell::Cell<u64>,
    failure: RefCell<String>,
}
impl Coordinator {
    pub fn new(device: &PipelineDevice) -> Result<Arc<Self>, GpuRasterError> {
        let coordinator = Arc::new(Self {
            queue: RefCell::new(Queue::new(IN_FLIGHT)),
            device: device.for_recipe(),
            waiting: RefCell::default(),
            driven: Default::default(),
            failures: Default::default(),
            failure: RefCell::default(),
        });
        Ok(coordinator)
    }
    pub(super) fn with_queue<T>(&self, work: impl FnOnce(&mut Queue<Work>) -> T) -> T {
        work(&mut self.queue.borrow_mut())
    }
    pub(super) fn notify(&self) {
        for waiting in std::mem::take(&mut *self.waiting.borrow_mut()) {
            let _ = waiting.send(());
        }
    }
    pub(super) fn notify_one(&self) {
        self.notify();
    }
    pub(super) fn drain(&self) {
        self.notify();
    }
    pub(super) fn drive(self: &Arc<Self>) {
        if self.driven.replace(true) {
            return;
        }
        let coordinator = Arc::downgrade(self);
        wasm_bindgen_futures::spawn_local(async move {
            while let Some(shared) = coordinator.upgrade() {
                if shared.with_queue(|queue| queue.stopped) {
                    return;
                }
                let changed = shared.wait();
                let _ = shared.step(true).await;
                let eligible = shared.with_queue(|queue| queue.wake_in(Instant::now()));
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
            let (jobs, running) = shared.with_queue(|queue| {
                let jobs = queue.admit(Instant::now(), allow_optional);
                (jobs, queue.required + queue.optional != 0)
            });
            if jobs.is_empty() && !running {
                return Ok(());
            }
            for job in jobs {
                wasm_bindgen_futures::spawn_local(run(shared.clone(), job));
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
