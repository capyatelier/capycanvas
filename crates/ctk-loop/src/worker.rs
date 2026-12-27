use crate::{Completion, JobLane, MaybeSend, MaybeSync, Outcome};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

pub type WorkerJob = fn(Vec<u8>) -> Result<Vec<u8>, String>;

pub trait WorkerReadAt: std::io::Read + std::io::Seek + Send + Sync + 'static {
    fn byte_len(&self) -> u64;
    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<()>;
}

#[cfg(not(target_arch = "wasm32"))]
pub type WorkerFileOpener = Box<dyn FnOnce() -> std::io::Result<Box<dyn WorkerReadAt>> + Send>;
#[cfg(target_arch = "wasm32")]
pub type WorkerFileOpener = Box<dyn FnOnce() -> std::io::Result<Box<dyn WorkerReadAt>>>;

pub struct WorkerBlob {
    id: u64,
    _owner: Arc<dyn std::any::Any + Send + Sync>,
}

impl WorkerBlob {
    pub fn new(id: u64, owner: impl std::any::Any + Send + Sync + 'static) -> Self {
        Self { id, _owner: Arc::new(owner) }
    }

    pub fn id(&self) -> u64 {
        self.id
    }
}

pub enum WorkerInputFile {
    PlatformBlob(WorkerBlob),
    Reader(WorkerFileOpener),
}

pub trait WorkerByteSource: Send + Sync + 'static {
    fn byte_len(&self) -> u64;
    fn read_range(&self, offset: u64, len: usize) -> Result<Arc<[u8]>, String>;
    fn read_all(&self) -> Result<Vec<u8>, String> {
        let len = usize::try_from(self.byte_len()).map_err(|_| "Worker buffer length overflow".to_owned())?;
        Ok(self.read_range(0, len)?.to_vec())
    }
}

#[derive(Clone)]
pub struct WorkerBuffer(WorkerBufferKind);

#[derive(Clone)]
enum WorkerBufferKind {
    Arc(Arc<[u8]>),
    Vec(Arc<Vec<u8>>),
    External(Arc<dyn WorkerByteSource>),
}

impl std::fmt::Debug for WorkerBuffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkerBuffer").field("len", &self.byte_len()).finish()
    }
}

impl WorkerBuffer {
    pub fn from_arc(bytes: Arc<[u8]>) -> Self {
        Self(WorkerBufferKind::Arc(bytes))
    }

    pub fn from_vec(bytes: Vec<u8>) -> Self {
        Self(WorkerBufferKind::Vec(Arc::new(bytes)))
    }

    pub fn from_external(source: Arc<dyn WorkerByteSource>) -> Self {
        Self(WorkerBufferKind::External(source))
    }

    pub fn byte_len(&self) -> u64 {
        match &self.0 {
            WorkerBufferKind::Arc(bytes) => bytes.len() as u64,
            WorkerBufferKind::Vec(bytes) => bytes.len() as u64,
            WorkerBufferKind::External(source) => source.byte_len(),
        }
    }

    pub fn as_slice(&self) -> Option<&[u8]> {
        match &self.0 {
            WorkerBufferKind::Arc(bytes) => Some(bytes),
            WorkerBufferKind::Vec(bytes) => Some(bytes.as_slice()),
            WorkerBufferKind::External(_) => None,
        }
    }

    pub fn shared_arc(&self) -> Option<Arc<[u8]>> {
        match &self.0 {
            WorkerBufferKind::Arc(bytes) => Some(Arc::clone(bytes)),
            WorkerBufferKind::Vec(_) | WorkerBufferKind::External(_) => None,
        }
    }

    pub fn into_vec(self) -> Result<Vec<u8>, String> {
        match self.0 {
            WorkerBufferKind::Vec(bytes) => Ok(Arc::try_unwrap(bytes).unwrap_or_else(|arc| (*arc).clone())),
            WorkerBufferKind::Arc(bytes) => Ok(bytes.to_vec()),
            WorkerBufferKind::External(source) => source.read_all(),
        }
    }

    pub fn read_range(&self, offset: u64, len: usize) -> Result<Arc<[u8]>, String> {
        let end = offset.checked_add(len as u64).ok_or_else(|| "Worker buffer range overflow".to_owned())?;
        if end > self.byte_len() {
            return Err("Worker buffer range out of bounds".into());
        }
        if len == 0 {
            return Ok(Arc::from([]));
        }
        match &self.0 {
            WorkerBufferKind::Arc(bytes) => {
                let start = usize::try_from(offset).map_err(|_| "Worker buffer offset overflow".to_owned())?;
                if start == 0 && len == bytes.len() {
                    Ok(Arc::clone(bytes))
                } else {
                    Ok(Arc::from(&bytes[start..start + len]))
                }
            }
            WorkerBufferKind::Vec(bytes) => {
                let start = usize::try_from(offset).map_err(|_| "Worker buffer offset overflow".to_owned())?;
                Ok(Arc::from(&bytes[start..start + len]))
            }
            WorkerBufferKind::External(source) => source.read_range(offset, len),
        }
    }
}

#[derive(Debug)]
pub struct WorkerFileOutput {
    pub meta: Vec<u8>,
    pub buffers: Vec<WorkerBuffer>,
}

pub type WorkerFileJob = fn(Vec<u8>, Box<dyn WorkerReadAt>) -> Result<WorkerFileOutput, String>;

#[cfg(not(target_arch = "wasm32"))]
pub type WorkerDone = Box<dyn FnOnce(Outcome<Vec<u8>>) + Send>;
#[cfg(target_arch = "wasm32")]
pub type WorkerDone = Box<dyn FnOnce(Outcome<Vec<u8>>)>;

#[cfg(not(target_arch = "wasm32"))]
pub type WorkerFileDone = Box<dyn FnOnce(Outcome<WorkerFileOutput>) + Send>;
#[cfg(target_arch = "wasm32")]
pub type WorkerFileDone = Box<dyn FnOnce(Outcome<WorkerFileOutput>)>;

pub trait WorkerRunner: MaybeSend + MaybeSync + 'static {
    fn submit(&self, job: WorkerJob, input: Vec<u8>, done: WorkerDone);
    fn submit_file(&self, _job: WorkerFileJob, _input: Vec<u8>, _file: WorkerInputFile, done: WorkerFileDone) {
        done(Outcome::Failed("Seekable worker file jobs are unavailable".into()));
    }
    fn cancel(&self) {}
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

    pub fn request_file(
        &self,
        cancelled: impl Fn() -> bool + MaybeSend + 'static,
        job: WorkerFileJob,
        input: Vec<u8>,
        file: WorkerInputFile,
        done: impl FnOnce(Outcome<WorkerFileOutput>) + MaybeSend + 'static,
    ) {
        let completion = Completion(Some(done), std::marker::PhantomData);
        if cancelled() {
            return completion.finish(Outcome::Cancelled);
        }
        self.submit_file(job, input, file, Box::new(move |outcome| {
            completion.finish(match outcome {
                Outcome::Done(_) if cancelled() => Outcome::Cancelled,
                outcome => outcome,
            })
        }));
    }

    pub fn call_file(&self, job: WorkerFileJob, input: Vec<u8>, file: WorkerInputFile) -> WorkerFileCall {
        let reply = Arc::new(Mutex::new(FileReply::default()));
        let sender = reply.clone();
        self.request_file(|| false, job, input, file, move |outcome| {
            let waker = {
                let mut reply = sender.lock().unwrap();
                reply.outcome = Some(outcome);
                reply.waker.take()
            };
            if let Some(waker) = waker {
                waker.wake();
            }
        });
        WorkerFileCall(reply)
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

#[derive(Default)]
struct FileReply {
    outcome: Option<Outcome<WorkerFileOutput>>,
    waker: Option<Waker>,
}

pub struct WorkerFileCall(Arc<Mutex<FileReply>>);

impl Future for WorkerFileCall {
    type Output = Outcome<WorkerFileOutput>;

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

pub enum WorkerReply {
    Answer(u32, Outcome<Vec<u8>>),
    FileAnswer(u32, Outcome<WorkerFileOutput>),
    Unreadable(String),
    Stopped(String),
    Cancelled,
}

impl WorkerReply {
    pub fn answer(id: Option<f64>, outcome: Outcome<Vec<u8>>) -> Self {
        match id.filter(|id| id.fract() == 0. && (0. ..=f64::from(u32::MAX)).contains(id)) {
            Some(id) => Self::Answer(id as u32, outcome),
            None => Self::Unreadable("The worker sent a reply without its job".into()),
        }
    }

    pub fn file_answer(id: Option<f64>, outcome: Outcome<WorkerFileOutput>) -> Self {
        match id.filter(|id| id.fract() == 0. && (0. ..=f64::from(u32::MAX)).contains(id)) {
            Some(id) => Self::FileAnswer(id as u32, outcome),
            None => Self::Unreadable("The worker sent a reply without its job".into()),
        }
    }
}

enum PendingDone {
    Bytes(WorkerDone),
    File(WorkerFileDone),
}

enum SettledCall {
    Bytes(WorkerDone, Outcome<Vec<u8>>),
    File(WorkerFileDone, Outcome<WorkerFileOutput>),
}

impl PendingDone {
    fn fail(self, error: String) -> SettledCall {
        match self {
            Self::Bytes(done) => SettledCall::Bytes(done, Outcome::Failed(error)),
            Self::File(done) => SettledCall::File(done, Outcome::Failed(error)),
        }
    }

    fn cancel(self) -> SettledCall {
        match self {
            Self::Bytes(done) => SettledCall::Bytes(done, Outcome::Cancelled),
            Self::File(done) => SettledCall::File(done, Outcome::Cancelled),
        }
    }
}

#[derive(Default)]
pub struct PendingJobs {
    pending: std::collections::BTreeMap<u32, PendingDone>,
    next_id: u32,
}

#[must_use]
pub struct Settled {
    calls: Vec<SettledCall>,
    pub stopped: bool,
}

impl Settled {
    pub fn deliver(self) {
        for call in self.calls {
            match call {
                SettledCall::Bytes(done, outcome) => done(outcome),
                SettledCall::File(done, outcome) => done(outcome),
            }
        }
    }
}

impl PendingJobs {
    pub fn issue(&mut self, done: WorkerDone) -> u32 {
        let id = self.next_id;
        self.next_id = id.wrapping_add(1);
        self.pending.insert(id, PendingDone::Bytes(done));
        id
    }

    pub fn issue_file(&mut self, done: WorkerFileDone) -> u32 {
        let id = self.next_id;
        self.next_id = id.wrapping_add(1);
        self.pending.insert(id, PendingDone::File(done));
        id
    }

    pub fn withdraw(&mut self, id: u32) -> Option<WorkerDone> {
        match self.pending.remove(&id) {
            Some(PendingDone::Bytes(done)) => Some(done),
            Some(other) => {
                self.pending.insert(id, other);
                None
            }
            None => None,
        }
    }

    pub fn withdraw_file(&mut self, id: u32) -> Option<WorkerFileDone> {
        match self.pending.remove(&id) {
            Some(PendingDone::File(done)) => Some(done),
            Some(other) => {
                self.pending.insert(id, other);
                None
            }
            None => None,
        }
    }

    pub fn settle(&mut self, reply: WorkerReply) -> Settled {
        match reply {
            WorkerReply::Answer(id, outcome) => {
                let calls = match self.pending.remove(&id) {
                    Some(PendingDone::Bytes(done)) => vec![SettledCall::Bytes(done, outcome)],
                    Some(PendingDone::File(done)) => match outcome {
                        Outcome::Done(_) => vec![SettledCall::File(
                            done,
                            Outcome::Failed("The worker returned an unexpected reply format".into()),
                        )],
                        Outcome::Cancelled => vec![SettledCall::File(done, Outcome::Cancelled)],
                        Outcome::Failed(error) => vec![SettledCall::File(done, Outcome::Failed(error))],
                    },
                    None => Vec::new(),
                };
                Settled { calls, stopped: false }
            }
            WorkerReply::FileAnswer(id, outcome) => {
                let calls = match self.pending.remove(&id) {
                    Some(PendingDone::File(done)) => vec![SettledCall::File(done, outcome)],
                    Some(PendingDone::Bytes(done)) => match outcome {
                        Outcome::Done(_) => vec![SettledCall::Bytes(
                            done,
                            Outcome::Failed("The worker returned an unexpected reply format".into()),
                        )],
                        Outcome::Cancelled => vec![SettledCall::Bytes(done, Outcome::Cancelled)],
                        Outcome::Failed(error) => vec![SettledCall::Bytes(done, Outcome::Failed(error))],
                    },
                    None => Vec::new(),
                };
                Settled { calls, stopped: false }
            }
            WorkerReply::Unreadable(error) | WorkerReply::Stopped(error) => Settled {
                calls: std::mem::take(&mut self.pending)
                    .into_values()
                    .map(|done| done.fail(error.clone()))
                    .collect(),
                stopped: true,
            },
            WorkerReply::Cancelled => Settled {
                calls: std::mem::take(&mut self.pending)
                    .into_values()
                    .map(PendingDone::cancel)
                    .collect(),
                stopped: true,
            },
        }
    }

    pub fn is_pending(&self, id: u32) -> bool { self.pending.contains_key(&id) }
    pub fn len(&self) -> usize { self.pending.len() }
    pub fn is_empty(&self) -> bool { self.pending.is_empty() }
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

    fn submit_file(&self, job: WorkerFileJob, input: Vec<u8>, file: WorkerInputFile, done: WorkerFileDone) {
        self.0.request(
            || false,
            move || match file {
                WorkerInputFile::Reader(open) => {
                    let reader = open().map_err(|error| error.to_string())?;
                    job(input, reader)
                }
                WorkerInputFile::PlatformBlob(_) => {
                    Err("Platform file blobs require a browser worker".into())
                }
            },
            move |outcome| {
                done(match outcome {
                    Outcome::Done(result) => result.map_or_else(Outcome::Failed, Outcome::Done),
                    Outcome::Cancelled => Outcome::Cancelled,
                    Outcome::Failed(error) => Outcome::Failed(error),
                })
            },
        );
    }
}

pub fn lane_workers(lane: JobLane) -> WorkerLane {
    #[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "Lanes without threads share the loop's thread"))]
    Arc::new(LaneWorkers(lane))
}

#[cfg(test)]
mod tests {
    use super::*;

    type Log = Arc<Mutex<Vec<(u32, Outcome<Vec<u8>>)>>>;

    fn recorder(log: &Log, job: u32) -> WorkerDone {
        let log = log.clone();
        Box::new(move |outcome| log.lock().unwrap().push((job, outcome)))
    }

    #[test]
    fn t6_a_reply_settles_only_its_own_job_and_a_duplicate_or_unknown_one_settles_nothing() {
        let log = Arc::default();
        let mut jobs = PendingJobs::default();
        let first = jobs.issue(recorder(&log, 0));
        let second = jobs.issue(recorder(&log, 1));
        for (id, byte) in [(second, 7), (second, 8), (first + 100, 9)] {
            let settled = jobs.settle(WorkerReply::Answer(id, Outcome::Done(vec![byte])));
            assert!(!settled.stopped, "an answer never stops the lane");
            settled.deliver();
        }
        assert_eq!(*log.lock().unwrap(), vec![(1, Outcome::Done(vec![7]))]);
        assert_eq!(jobs.len(), 1, "the job without a reply is still awaited");
    }

    #[test]
    fn t6_an_unreadable_reply_or_a_dead_worker_fails_every_awaited_job_once_and_a_late_reply_is_inert() {
        for reply in [WorkerReply::Unreadable("messageerror".into()), WorkerReply::Stopped("worker died".into())] {
            let log = Arc::default();
            let mut jobs = PendingJobs::default();
            let first = jobs.issue(recorder(&log, 0));
            jobs.issue(recorder(&log, 1));
            let settled = jobs.settle(reply);
            assert!(settled.stopped, "a reply no job can be matched to stops the lane");
            settled.deliver();
            assert!(jobs.is_empty());
            assert!(log.lock().unwrap().iter().all(|(_, outcome)| matches!(outcome, Outcome::Failed(_))));
            assert_eq!(log.lock().unwrap().len(), 2);
            jobs.settle(WorkerReply::Answer(first, Outcome::Done(vec![1]))).deliver();
            assert_eq!(log.lock().unwrap().len(), 2);
        }
    }

    #[test]
    fn t6_a_reply_whose_job_id_is_not_a_whole_u32_settles_no_job_by_a_cast_and_fails_every_awaited_job() {
        for id in [0.5, -1., f64::NAN, f64::INFINITY, 4_294_967_296.] {
            let log = Arc::default();
            let mut jobs = PendingJobs::default();
            jobs.issue(recorder(&log, 0));
            jobs.issue(recorder(&log, 1));
            let settled = jobs.settle(WorkerReply::answer(Some(id), Outcome::Done(vec![9])));
            assert!(settled.stopped, "the reply with id {id} cannot be matched to its job");
            settled.deliver();
            assert!(jobs.is_empty());
            assert!(log.lock().unwrap().iter().all(|(_, outcome)| matches!(outcome, Outcome::Failed(_))), "no job takes the reply with id {id}");
        }
    }

    #[test]
    fn t6_a_job_whose_send_fails_is_failed_at_once_and_the_rest_stay_awaited() {
        let log = Arc::default();
        let mut jobs = PendingJobs::default();
        jobs.issue(recorder(&log, 0));
        let refused = jobs.issue(recorder(&log, 1));
        jobs.withdraw(refused).unwrap()(Outcome::Failed("postMessage threw".into()));
        assert_eq!(*log.lock().unwrap(), vec![(1, Outcome::Failed("postMessage threw".into()))]);
        assert_eq!(jobs.len(), 1);
    }

    #[test]
    fn cancelling_worker_lane_settles_every_pending_job_as_cancelled_and_stops_lane() {
        let log = Arc::default();
        let mut jobs = PendingJobs::default();
        let first = jobs.issue(recorder(&log, 0));
        jobs.issue(recorder(&log, 1));
        let settled = jobs.settle(WorkerReply::Cancelled);
        assert!(settled.stopped);
        settled.deliver();
        assert!(jobs.is_empty());
        assert_eq!(
            *log.lock().unwrap(),
            vec![(0, Outcome::Cancelled), (1, Outcome::Cancelled)]
        );
        jobs.settle(WorkerReply::Answer(first, Outcome::Done(vec![1]))).deliver();
        assert_eq!(log.lock().unwrap().len(), 2);
    }
}
