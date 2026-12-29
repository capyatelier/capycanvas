use ctk_loop::{JobLane, LocalFuture, LoopWaker, MaybeSend, MaybeSync};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::task::{Context, Poll, Waker};

#[cfg(not(target_arch = "wasm32"))]
pub type PendingPipeline = Pin<Box<dyn Future<Output = Result<wgpu::RenderPipeline, String>> + Send>>;
#[cfg(target_arch = "wasm32")]
pub type PendingPipeline = Pin<Box<dyn Future<Output = Result<wgpu::RenderPipeline, String>>>>;

pub enum CompiledPipeline {
    Ready(wgpu::RenderPipeline),
    Pending(PendingPipeline),
}

impl CompiledPipeline {
    pub(crate) async fn finish(self) -> Result<wgpu::RenderPipeline, String> {
        match self {
            Self::Ready(pipeline) => Ok(pipeline),
            Self::Pending(pending) => pending.await,
        }
    }
}

pub trait PipelineCompiler: MaybeSend + MaybeSync + 'static {
    fn compile(&self, device: &wgpu::Device, desc: &wgpu::RenderPipelineDescriptor<'_>) -> CompiledPipeline;
}

pub struct DevicePipelineCompiler;

impl PipelineCompiler for DevicePipelineCompiler {
    #[cfg(not(target_arch = "wasm32"))]
    fn compile(&self, device: &wgpu::Device, desc: &wgpu::RenderPipelineDescriptor<'_>) -> CompiledPipeline {
        CompiledPipeline::Ready(device.create_render_pipeline(desc))
    }

    #[cfg(target_arch = "wasm32")]
    fn compile(&self, device: &wgpu::Device, desc: &wgpu::RenderPipelineDescriptor<'_>) -> CompiledPipeline {
        CompiledPipeline::Pending(Box::pin(device.create_render_pipeline_async(desc)))
    }
}

#[derive(Clone)]
pub struct PipelineHost {
    compiler: Arc<dyn PipelineCompiler>,
    lane: Option<JobLane>,
    waker: Option<Arc<dyn LoopWaker>>,
    in_flight: Arc<AtomicUsize>,
    corner_curve: ctk_scene::CornerCurve,
}

impl Default for PipelineHost {
    fn default() -> Self {
        Self::new(Arc::new(DevicePipelineCompiler), None, None)
    }
}

impl PipelineHost {
    pub fn new(compiler: Arc<dyn PipelineCompiler>, lane: Option<JobLane>, waker: Option<Arc<dyn LoopWaker>>) -> Self {
        Self { compiler, lane, waker, in_flight: Arc::default(), corner_curve: ctk_scene::CornerCurve::SQUIRCLE }
    }

    pub fn with_corner_curve(mut self, curve: ctk_scene::CornerCurve) -> Self {
        self.corner_curve = curve;
        self
    }

    pub fn corner_curve(&self) -> ctk_scene::CornerCurve {
        self.corner_curve
    }

    pub(crate) fn compile(&self, device: &wgpu::Device, desc: &wgpu::RenderPipelineDescriptor<'_>) -> CompiledPipeline {
        self.compiler.compile(device, desc)
    }

    pub(crate) fn sibling(&self) -> Self {
        Self { in_flight: Arc::default(), ..self.clone() }
    }

    pub(crate) fn pending(&self) -> bool {
        self.in_flight.load(Ordering::Acquire) != 0
    }

    pub(crate) fn wake(&self) {
        if let Some(waker) = &self.waker { waker.wake(); }
    }

    pub(crate) fn publish<T>(
        &self,
        work: impl Future<Output = Result<T, String>> + MaybeSend + 'static,
        store: impl FnOnce(T) + MaybeSend + 'static,
    ) {
        let mut work = Box::pin(work);
        if let Poll::Ready(result) = work.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            keep(result, store);
            return;
        }
        self.in_flight.fetch_add(1, Ordering::AcqRel);
        let (in_flight, waker) = (Arc::clone(&self.in_flight), self.waker.clone());
        let task = async move {
            keep(work.await, store);
            in_flight.fetch_sub(1, Ordering::AcqRel);
            if let Some(waker) = waker {
                waker.wake();
            }
        };
        match &self.lane {
            Some(lane) => {
                lane.spawn(Box::new(move || Box::pin(task) as LocalFuture));
            }
            #[cfg(not(target_arch = "wasm32"))]
            None => ctk_loop::run_detached("ctk-ui-pipelines", move || ctk_loop::block_on(task)),
            #[cfg(target_arch = "wasm32")]
            None => wasm_bindgen_futures::spawn_local(task),
        }
    }
}

fn keep<T>(result: Result<T, String>, store: impl FnOnce(T)) {
    match result {
        Ok(value) => store(value),
        Err(error) => ctk_loop::report_error(format_args!("ctk-render: a UI pipeline failed to compile and stays unavailable: {error}")),
    }
}

#[derive(Default)]
pub(crate) struct PipelineSlot {
    pipeline: OnceLock<wgpu::RenderPipeline>,
    started: Mutex<bool>,
}

impl PipelineSlot {
    pub(crate) fn get(&self) -> Option<&wgpu::RenderPipeline> {
        self.pipeline.get()
    }

    pub(crate) fn ensure(
        self: &Arc<Self>,
        host: &PipelineHost,
        compile: impl FnOnce() -> CompiledPipeline,
    ) -> Option<&wgpu::RenderPipeline> {
        if let Some(pipeline) = self.pipeline.get() {
            return Some(pipeline);
        }
        let mut started = self.started.lock().unwrap_or_else(PoisonError::into_inner);
        if !std::mem::replace(&mut *started, true) {
            let slot = Arc::clone(self);
            host.publish(compile().finish(), move |pipeline| {
                let _ = slot.pipeline.set(pipeline);
            });
        }
        drop(started);
        self.get()
    }
}
