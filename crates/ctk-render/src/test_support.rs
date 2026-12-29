use crate::{CompiledPipeline, PipelineCompiler};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Poll, Waker};

#[derive(Default)]
struct Held {
    outcome: Mutex<(Option<bool>, Vec<Waker>)>,
    requested: AtomicUsize,
}

#[derive(Clone, Default)]
pub struct HeldPipelines(Arc<Held>);

impl HeldPipelines {
    pub fn release(&self) {
        self.finish(true);
    }

    pub fn hold(&self) {
        self.0.outcome.lock().unwrap().0 = None;
    }

    pub fn refuse(&self) {
        self.finish(false);
    }

    pub fn requested(&self) -> usize {
        self.0.requested.load(Ordering::Acquire)
    }

    fn finish(&self, compiled: bool) {
        let waiting = {
            let mut outcome = self.0.outcome.lock().unwrap();
            outcome.0 = Some(compiled);
            std::mem::take(&mut outcome.1)
        };
        waiting.into_iter().for_each(Waker::wake);
    }
}

impl PipelineCompiler for HeldPipelines {
    fn compile(&self, device: &wgpu::Device, desc: &wgpu::RenderPipelineDescriptor<'_>) -> CompiledPipeline {
        self.0.requested.fetch_add(1, Ordering::AcqRel);
        let (held, mut pipeline) = (Arc::clone(&self.0), Some(device.create_render_pipeline(desc)));
        CompiledPipeline::Pending(Box::pin(std::future::poll_fn(move |cx| {
            let mut outcome = held.outcome.lock().unwrap();
            match outcome.0 {
                Some(true) => Poll::Ready(pipeline.take().ok_or_else(|| "already taken".to_owned())),
                Some(false) => Poll::Ready(Err("the test refused this pipeline".to_owned())),
                None => {
                    outcome.1.push(cx.waker().clone());
                    Poll::Pending
                }
            }
        })))
    }
}
