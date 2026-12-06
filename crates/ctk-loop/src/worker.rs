use crate::{Completion, JobLane, MaybeSend, MaybeSync, Outcome};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

pub type WorkerJob = fn(Vec<u8>) -> Result<Vec<u8>, String>;

#[cfg(not(target_arch = "wasm32"))]
pub type WorkerDone = Box<dyn FnOnce(Outcome<Vec<u8>>) + Send>;
#[cfg(target_arch = "wasm32")]
pub type WorkerDone = Box<dyn FnOnce(Outcome<Vec<u8>>)>;

pub trait WorkerRunner: MaybeSend + MaybeSync + 'static {
    fn submit(&self, job: WorkerJob, input: Vec<u8>, done: WorkerDone);
}

pub type WorkerLane = Arc<dyn WorkerRunner>;

impl dyn WorkerRunner {
    pub fn request(
        &self,
        cancelled: impl Fn() -> bool + MaybeSend + 'static,
        job: WorkerJob,
        input: Vec<u8>,
        done: impl FnOnce(Outcome<Vec<u8>>) + MaybeSend + 'static,
    ) {
        let completion = Completion(Some(done), std::marker::PhantomData);
        if cancelled() {
            return completion.finish(Outcome::Cancelled);
        }
        self.submit(job, input, Box::new(move |outcome| {
            completion.finish(match outcome {
                Outcome::Done(_) if cancelled() => Outcome::Cancelled,
                outcome => outcome,
            })
        }));
    }

    pub fn call(&self, job: WorkerJob, input: Vec<u8>) -> WorkerCall {
        let reply = Arc::new(Mutex::new(Reply::default()));
        let sender = reply.clone();
        self.request(|| false, job, input, move |outcome| {
            let waker = {
                let mut reply = sender.lock().unwrap();
                reply.outcome = Some(outcome);
                reply.waker.take()
            };
            if let Some(waker) = waker {
                waker.wake();
            }
        });
        WorkerCall(reply)
    }
}

#[derive(Default)]
struct Reply {
    outcome: Option<Outcome<Vec<u8>>>,
    waker: Option<Waker>,
}

pub struct WorkerCall(Arc<Mutex<Reply>>);

impl Future for WorkerCall {
    type Output = Outcome<Vec<u8>>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut reply = self.0.lock().unwrap();
        match reply.outcome.take() {
            Some(outcome) => Poll::Ready(outcome),
            None => {
                reply.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

struct LaneWorkers(JobLane);

impl WorkerRunner for LaneWorkers {
    fn submit(&self, job: WorkerJob, input: Vec<u8>, done: WorkerDone) {
        self.0.request(|| false, move || job(input), move |outcome| {
            done(match outcome {
                Outcome::Done(result) => result.map_or_else(Outcome::Failed, Outcome::Done),
                Outcome::Cancelled => Outcome::Cancelled,
                Outcome::Failed(error) => Outcome::Failed(error),
            })
        });
    }
}

pub fn lane_workers(lane: JobLane) -> WorkerLane {
    #[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "Lanes without threads share the loop's thread"))]
    Arc::new(LaneWorkers(lane))
}
