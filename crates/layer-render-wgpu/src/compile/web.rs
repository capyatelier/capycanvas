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
}
impl Coordinator {
    pub fn new(device: &PipelineDevice) -> Result<Arc<Self>, GpuRasterError> {
        let coordinator = Arc::new(Self {
            queue: RefCell::new(Queue::new(4)),
            device: device.for_recipe(),
            waiting: RefCell::default(),
            driven: Default::default(),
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
            let next = {
                let mut queue = shared.queue.borrow_mut();
                if queue.required != 0 {
                    Err(Some(shared.wait()))
                } else if let Some(first) = queue.take(Instant::now(), allow_optional) {
                    let mut jobs = vec![first];
                    if jobs[0].class.required() && jobs[0].independent {
                        while jobs.len() < 4 {
                            let Some(key) = queue.selected(Instant::now(), false) else {
                                break;
                            };
                            let entry = &queue.entries[&key];
                            if !entry.independent || entry.class != jobs[0].class {
                                break;
                            }
                            let Some(job) = queue.take(Instant::now(), false) else {
                                break;
                            };
                            jobs.push(job);
                        }
                    }
                    Ok(jobs)
                } else if queue.optional == 0 {
                    Err(None)
                } else {
                    Err(Some(shared.wait()))
                }
            };
            let jobs = match next {
                Ok(jobs) => jobs,
                Err(Some(receiver)) => {
                    let _ = receiver.await;
                    return Ok(());
                }
                Err(None) => return Ok(()),
            };
            if !jobs[0].class.required() && jobs[0].independent {
                let receiver = shared.wait();
                wasm_bindgen_futures::spawn_local(async move {
                    let _ = run(shared, jobs).await;
                });
                let _ = receiver.await;
                Ok(())
            } else {
                run(shared, jobs).await.map_err(GpuRasterError::Effect)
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
async fn run(shared: Arc<Coordinator>, jobs: Vec<Running<Work>>) -> Result<(), String> {
    let internal = shared.device.push_error_scope(wgpu::ErrorFilter::Internal);
    let memory = shared
        .device
        .push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let validation = shared
        .device
        .push_error_scope(wgpu::ErrorFilter::Validation);
    let work: Vec<_> = jobs
        .into_iter()
        .map(|job| {
            (
                (job.key, job.class, job.independent),
                execute(job.work.begin),
                job.work.complete,
            )
        })
        .collect();
    let (validation, memory, internal) = (validation.pop(), memory.pop(), internal.pop());
    let mut results = Vec::new();
    for (key, future, complete) in work {
        results.push((key, future.await, complete));
    }
    let (a, b, c) = (validation.await, memory.await, internal.await);
    let error = a.or(b).or(c).map(|e| e.to_string());
    let mut result = Ok(());
    for ((key, class, independent), compiled, complete) in results {
        let compiled = compiled.and_then(|()| error.clone().map_or(Ok(()), Err));
        if let Some(complete) = complete {
            complete(&compiled);
        }
        result = result.and(compiled.clone());
        let wakes = shared
            .queue
            .borrow_mut()
            .finish(key, class, independent, compiled.map_err(Failed::Durable));
        wake_owners(wakes,|owner,error|shared.with_queue(|q|{q.fail(owner,error);}));
    }
    shared.notify();
    result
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
