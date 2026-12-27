use ctk_loop::{
    Outcome, PendingJobs, WorkerBuffer, WorkerByteSource, WorkerDone, WorkerFileDone,
    WorkerFileJob, WorkerFileOpener, WorkerFileOutput, WorkerInputFile, WorkerJob, WorkerLane, WorkerReadAt,
    WorkerReply, WorkerRunner,
};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::future::Future;
use std::io::{self, Read, Seek, SeekFrom};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::{Arc, Once};
use std::task::{Context, Poll, Waker};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

const BOOTSTRAP: &str = include_str!("worker.js");

struct Started {
    worker: web_sys::Worker,
    _on_message: Closure<dyn FnMut(web_sys::MessageEvent)>,
    _on_message_error: Closure<dyn FnMut(web_sys::MessageEvent)>,
    _on_error: Closure<dyn FnMut(web_sys::Event)>,
}

impl Drop for Started {
    fn drop(&mut self) {
        self.worker.set_onmessage(None);
        self.worker.set_onmessageerror(None);
        self.worker.set_onerror(None);
        self.worker.terminate();
    }
}

struct Lane {
    name: String,
    worker: Option<Started>,
    jobs: PendingJobs,
}

thread_local! {
    static GLUE: RefCell<Option<String>> = const { RefCell::new(None) };
    static BOOTSTRAP_URL: RefCell<Option<String>> = const { RefCell::new(None) };
    static LANES: RefCell<BTreeMap<u32, Lane>> = const { RefCell::new(BTreeMap::new()) };
    static NEXT_LANE: Cell<u32> = const { Cell::new(0) };
}

pub fn set_glue_url(url: &str) {
    GLUE.with(|glue| *glue.borrow_mut() = Some(url.into()));
}

pub type WorkerTransferJob = fn(Vec<u8>, js_sys::Uint8Array) -> Result<Vec<u8>, String>;

#[derive(Clone)]
pub struct TransferWorkerLane(Arc<WebWorkers>);

#[derive(Default)]
struct TransferReply {
    outcome: Option<Outcome<Vec<u8>>>,
    waker: Option<Waker>,
}

pub struct TransferCall(Rc<RefCell<TransferReply>>);

impl Future for TransferCall {
    type Output = Outcome<Vec<u8>>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut reply = self.0.borrow_mut();
        match reply.outcome.take() {
            Some(outcome) => Poll::Ready(outcome),
            None => {
                reply.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

fn create_lane(name: &str) -> Result<Arc<WebWorkers>, String> {
    if GLUE.with(|glue| glue.borrow().is_none()) {
        return Err("Browser workers need the app's glue URL".into());
    }
    let id = NEXT_LANE.with(|next| next.replace(next.get().wrapping_add(1)));
    let lane = Lane { name: name.into(), worker: None, jobs: PendingJobs::default() };
    LANES.with(|lanes| lanes.borrow_mut().insert(id, lane));
    Ok(Arc::new(WebWorkers(id)))
}

pub(crate) fn worker_lane(name: &str) -> Result<WorkerLane, String> {
    create_lane(name).map(|workers| workers as WorkerLane)
}

pub fn transfer_worker_lane(name: &str) -> Result<TransferWorkerLane, String> {
    create_lane(name).map(TransferWorkerLane)
}

impl TransferWorkerLane {
    pub fn submit(
        &self,
        job: WorkerTransferJob,
        input: Vec<u8>,
        payload: js_sys::Uint8Array,
        done: WorkerDone,
    ) {
        let lane = self.0.0;
        let refused = LANES.with(|lanes| match lanes.borrow_mut().get_mut(&lane) {
            None => Some((done, "The worker lane stopped".to_owned())),
            Some(entry) => {
                let id = entry.jobs.issue(done);
                entry
                    .post(
                        lane,
                        id,
                        job as usize,
                        &js_sys::Uint8Array::from(input.as_slice()),
                        None,
                        Some(&payload),
                    )
                    .err()
                    .and_then(|error| entry.jobs.withdraw(id).map(|done| (done, error)))
            }
        });
        if let Some((done, error)) = refused {
            done(Outcome::Failed(error));
        }
    }

    pub fn call(
        &self,
        job: WorkerTransferJob,
        input: Vec<u8>,
        payload: js_sys::Uint8Array,
    ) -> TransferCall {
        let reply = Rc::new(RefCell::new(TransferReply::default()));
        let sender = reply.clone();
        self.submit(
            job,
            input,
            payload,
            Box::new(move |outcome| {
                let waker = {
                    let mut reply = sender.borrow_mut();
                    reply.outcome = Some(outcome);
                    reply.waker.take()
                };
                if let Some(waker) = waker {
                    waker.wake();
                }
            }),
        );
        TransferCall(reply)
    }

    pub fn cancel(&self) {
        settle(self.0.0, WorkerReply::Cancelled);
    }
}

struct WebWorkers(u32);

impl WorkerRunner for WebWorkers {
    fn submit(&self, job: WorkerJob, input: Vec<u8>, done: WorkerDone) {
        let lane = self.0;
        let issued = LANES.with(|lanes| match lanes.borrow_mut().get_mut(&lane) {
            None => Err(done),
            Some(entry) => Ok(entry.jobs.issue(done)),
        });
        let id = match issued {
            Ok(id) => id,
            Err(done) => return done(Outcome::Failed("The worker lane stopped".into())),
        };
        let staged = js_sys::Uint8Array::new_with_length(input.len() as u32);
        stage(input, staged, 0, Box::new(move |staged| {
            let refused = LANES.with(|lanes| {
                let mut lanes = lanes.borrow_mut();
                let entry = lanes.get_mut(&lane).filter(|entry| entry.jobs.is_pending(id))?;
                let error = entry.post(lane, id, job as usize, &staged, None, None).err()?;
                entry.jobs.withdraw(id).map(|done| (done, error))
            });
            if let Some((done, error)) = refused {
                done(Outcome::Failed(error));
            }
        }));
    }

    fn submit_file(&self, job: WorkerFileJob, input: Vec<u8>, file: WorkerInputFile, done: WorkerFileDone) {
        let (blob, owner) = match file {
            WorkerInputFile::PlatformBlob(platform_blob) => match crate::files::worker_blob(platform_blob.id()) {
                Some(file) => (file, Some(platform_blob)),
                None => {
                    done(Outcome::Failed("The selected file is no longer available".into()));
                    return;
                }
            },
            WorkerInputFile::Reader(open) => match read_into_file(open) {
                Ok(file) => (file, None),
                Err(error) => {
                    done(Outcome::Failed(error));
                    return;
                }
            },
        };
        let refused = LANES.with(|lanes| match lanes.borrow_mut().get_mut(&self.0) {
            None => Some((done, "The worker lane stopped".to_owned())),
            Some(lane) => {
                let id = lane.jobs.issue_file(done);
                lane.post(self.0, id, job as usize, &js_sys::Uint8Array::from(input.as_slice()), Some(&blob), None)
                    .err()
                    .and_then(|error| lane.jobs.withdraw_file(id).map(|done| (done, error)))
            }
        });
        drop(owner);
        if let Some((done, error)) = refused {
            done(Outcome::Failed(error));
        }
    }

    fn cancel(&self) {
        settle(self.0, WorkerReply::Cancelled);
    }
}

fn read_into_file(open: WorkerFileOpener) -> Result<web_sys::File, String> {
    let reader = open().map_err(|error| error.to_string())?;
    let mut bytes = vec![0; usize::try_from(reader.byte_len()).map_err(|error| error.to_string())?];
    reader.read_exact_at(0, &mut bytes).map_err(|error| error.to_string())?;
    let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(bytes.as_slice()));
    web_sys::File::new_with_u8_array_sequence(&parts, "input").map_err(describe)
}

impl Drop for WebWorkers {
    fn drop(&mut self) {
        let lane = LANES.with(|lanes| lanes.borrow_mut().remove(&self.0));
        if let Some(mut lane) = lane {
            drop(lane.worker);
            lane.jobs.settle(WorkerReply::Stopped("The worker lane stopped".into())).deliver();
        }
    }
}

impl Lane {
    fn post(
        &mut self,
        lane: u32,
        id: u32,
        job: usize,
        bytes: &js_sys::Uint8Array,
        file: Option<&web_sys::File>,
        payload: Option<&js_sys::Uint8Array>,
    ) -> Result<(), String> {
        if self.worker.is_none() {
            self.worker = Some(start(lane, &self.name)?);
        }
        let worker = &self.worker.as_ref().ok_or("The worker did not start")?.worker;
        let message = js_sys::Object::new();
        set(&message, "id", &id.into())?;
        set(&message, "job", &(job as f64).into())?;
        set(&message, "input", bytes)?;
        if let Some(file) = file {
            set(&message, "file", file.as_ref())?;
        }
        let transfer = if let Some(payload) = payload {
            set(&message, "payload", payload)?;
            js_sys::Array::of2(&bytes.buffer(), &payload.buffer())
        } else {
            js_sys::Array::of1(&bytes.buffer())
        };
        worker.post_message_with_transfer(&message, &transfer).map_err(describe)
    }
}

const STAGING_CHUNK: usize = 4 << 20;

fn stage(input: Vec<u8>, staged: js_sys::Uint8Array, offset: usize, posted: Box<dyn FnOnce(js_sys::Uint8Array)>) {
    let end = input.len().min(offset + STAGING_CHUNK);
    staged.subarray(offset as u32, end as u32).copy_from(&input[offset..end]);
    if end == input.len() {
        drop(input);
        return posted(staged);
    }
    crate::host::submit_frame_job(Box::new(move || stage(input, staged, end, posted)));
}

fn start(lane: u32, name: &str) -> Result<Started, String> {
    let glue = GLUE.with(|glue| glue.borrow().clone()).ok_or("Browser workers need the app's glue URL")?;
    let options = web_sys::WorkerOptions::new();
    options.set_type(web_sys::WorkerType::Module);
    options.set_name(name);
    let worker = web_sys::Worker::new_with_options(&bootstrap_url()?, &options).map_err(describe)?;
    let on_message = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |event: web_sys::MessageEvent| receive(lane, event.data()));
    let on_message_error = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |_: web_sys::MessageEvent| {
        settle(lane, WorkerReply::Unreadable("The worker's reply could not be read".into()));
    });
    let on_error = Closure::<dyn FnMut(web_sys::Event)>::new(move |event: web_sys::Event| {
        event.prevent_default();
        let message = event.dyn_ref::<web_sys::ErrorEvent>().map(web_sys::ErrorEvent::message);
        settle(lane, WorkerReply::Stopped(message.filter(|message| !message.is_empty()).unwrap_or_else(|| "The worker stopped".into())));
    });
    worker.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
    worker.set_onmessageerror(Some(on_message_error.as_ref().unchecked_ref()));
    worker.set_onerror(Some(on_error.as_ref().unchecked_ref()));
    let init = js_sys::Object::new();
    set(&init, "glue", &glue.into())?;
    set(&init, "module", &wasm_bindgen::module())?;
    worker.post_message(&init).map_err(describe)?;
    Ok(Started { worker, _on_message: on_message, _on_message_error: on_message_error, _on_error: on_error })
}

struct WebWorkerBuffer(js_sys::Uint8Array);

#[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
unsafe impl Send for WebWorkerBuffer {}
#[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
unsafe impl Sync for WebWorkerBuffer {}

impl WorkerByteSource for WebWorkerBuffer {
    fn byte_len(&self) -> u64 {
        u64::from(self.0.byte_length())
    }

    fn read_range(&self, offset: u64, len: usize) -> Result<Arc<[u8]>, String> {
        let start = u32::try_from(offset).map_err(|_| "Worker buffer offset overflow".to_owned())?;
        let count = u32::try_from(len).map_err(|_| "Worker buffer length overflow".to_owned())?;
        let end = start
            .checked_add(count)
            .filter(|&end| end <= self.0.byte_length())
            .ok_or_else(|| "Worker buffer range out of bounds".to_owned())?;
        Ok(Arc::from(self.0.subarray(start, end).to_vec()))
    }

    fn read_all(&self) -> Result<Vec<u8>, String> {
        Ok(self.0.to_vec())
    }
}

fn receive(lane: u32, data: JsValue) {
    let id = get(&data, "id").as_f64();
    let reply = if let Ok(meta) = get(&data, "meta").dyn_into::<js_sys::Uint8Array>() {
        let buffers_value = get(&data, "buffers");
        if !js_sys::Array::is_array(&buffers_value) {
            WorkerReply::file_answer(id, Outcome::Failed("The worker returned invalid transfer buffers".into()))
        } else {
            let array = js_sys::Array::from(&buffers_value);
            let mut buffers = Vec::with_capacity(array.length() as usize);
            let mut valid = true;
            for item in array.iter() {
                match item.dyn_into::<js_sys::Uint8Array>() {
                    Ok(bytes) => buffers.push(WorkerBuffer::from_external(Arc::new(WebWorkerBuffer(bytes)))),
                    Err(_) => {
                        valid = false;
                        break;
                    }
                }
            }
            if valid {
                WorkerReply::file_answer(
                    id,
                    Outcome::Done(WorkerFileOutput {
                        meta: meta.to_vec(),
                        buffers,
                    }),
                )
            } else {
                WorkerReply::file_answer(id, Outcome::Failed("The worker returned a non-binary transfer buffer".into()))
            }
        }
    } else {
        let output = get(&data, "output").dyn_into::<js_sys::Uint8Array>().ok();
        let outcome = match output {
            Some(output) => Outcome::Done(output.to_vec()),
            None => Outcome::Failed(get(&data, "error").as_string().unwrap_or_else(|| "The worker job failed".into())),
        };
        WorkerReply::answer(id, outcome)
    };
    settle(lane, reply);
    if get(&data, "fatal").is_truthy() {
        settle(lane, WorkerReply::Stopped("The worker stopped".into()));
    }
}

fn settle(lane: u32, reply: WorkerReply) {
    let settled = LANES.with(|lanes| {
        let mut lanes = lanes.borrow_mut();
        let entry = lanes.get_mut(&lane)?;
        let settled = entry.jobs.settle(reply);
        let worker = if settled.stopped { entry.worker.take() } else { None };
        Some((settled, worker))
    });
    if let Some((settled, worker)) = settled {
        drop(worker);
        settled.deliver();
    }
}

fn bootstrap_url() -> Result<String, String> {
    BOOTSTRAP_URL.with(|url| {
        if let Some(url) = url.borrow().clone() {
            return Ok(url);
        }
        let options = web_sys::BlobPropertyBag::new();
        options.set_type("text/javascript");
        let blob = web_sys::Blob::new_with_str_sequence_and_options(&js_sys::Array::of1(&BOOTSTRAP.into()), &options).map_err(describe)?;
        let created = web_sys::Url::create_object_url_with_blob(&blob).map_err(describe)?;
        *url.borrow_mut() = Some(created.clone());
        Ok(created)
    })
}

const WEB_BLOB_CACHE_BYTES: usize = 64 * 1024;
const WEB_BLOB_MAX_SLICE_BYTES: usize = 16 * 1024 * 1024;

struct WebBlobState {
    blob: web_sys::Blob,
    reader: web_sys::FileReaderSync,
    pos: u64,
    cache_offset: u64,
    cache: Vec<u8>,
}

impl WebBlobState {
    fn read_slice(&self, offset: u64, len: usize) -> io::Result<Vec<u8>> {
        let end = offset
            .checked_add(len as u64)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Blob offset overflow"))?;
        let slice = self
            .blob
            .slice_with_f64_and_f64(offset as f64, end as f64)
            .map_err(|error| io::Error::other(describe(error)))?;
        let buffer = self
            .reader
            .read_as_array_buffer(&slice)
            .map_err(|error| io::Error::other(describe(error)))?;
        Ok(js_sys::Uint8Array::new(&buffer).to_vec())
    }

    fn read_at_into(&mut self, file_len: u64, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || offset >= file_len {
            return Ok(0);
        }
        let avail = (file_len - offset).min(buf.len() as u64) as usize;
        let cache_end = self.cache_offset.saturating_add(self.cache.len() as u64);
        if offset >= self.cache_offset && offset.saturating_add(avail as u64) <= cache_end {
            let start = (offset - self.cache_offset) as usize;
            buf[..avail].copy_from_slice(&self.cache[start..start + avail]);
            return Ok(avail);
        }
        if avail <= WEB_BLOB_CACHE_BYTES {
            let fill = WEB_BLOB_CACHE_BYTES.min((file_len - offset) as usize);
            let data = self.read_slice(offset, fill)?;
            let take = avail.min(data.len());
            buf[..take].copy_from_slice(&data[..take]);
            self.cache_offset = offset;
            self.cache = data;
            return Ok(take);
        }
        let mut done = 0usize;
        while done < avail {
            let step = (avail - done).min(WEB_BLOB_MAX_SLICE_BYTES);
            let data = self.read_slice(offset + done as u64, step)?;
            if data.is_empty() {
                break;
            }
            let take = data.len().min(avail - done);
            buf[done..done + take].copy_from_slice(&data[..take]);
            done += take;
        }
        Ok(done)
    }
}

struct WebBlobReader {
    len: u64,
    state: RefCell<WebBlobState>,
}

#[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
unsafe impl Send for WebBlobReader {}
#[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
unsafe impl Sync for WebBlobReader {}

impl WebBlobReader {
    fn new(blob: web_sys::Blob) -> Result<Self, String> {
        let size = blob.size();
        let len = if size.is_finite() && size >= 0.0 {
            size as u64
        } else {
            return Err("Invalid file size".into());
        };
        let reader = web_sys::FileReaderSync::new().map_err(describe)?;
        Ok(Self {
            len,
            state: RefCell::new(WebBlobState {
                blob,
                reader,
                pos: 0,
                cache_offset: 0,
                cache: Vec::new(),
            }),
        })
    }
}

impl Read for WebBlobReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let state = self.state.get_mut();
        let pos = state.pos;
        let n = state.read_at_into(self.len, pos, buf)?;
        state.pos = state.pos.saturating_add(n as u64);
        Ok(n)
    }
}

impl Seek for WebBlobReader {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        let state = self.state.get_mut();
        let next = match style {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::End(delta) => self.len.checked_add_signed(delta),
            SeekFrom::Current(delta) => state.pos.checked_add_signed(delta),
        }
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Seek before start of file"))?;
        state.pos = next;
        Ok(next)
    }
}

impl WorkerReadAt for WebBlobReader {
    fn byte_len(&self) -> u64 {
        self.len
    }

    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        if offset.checked_add(buf.len() as u64).is_none_or(|end| end > self.len) {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "Read past end of file"));
        }
        let mut state = self.state.borrow_mut();
        let mut done = 0usize;
        while done < buf.len() {
            let n = state.read_at_into(self.len, offset + done as u64, &mut buf[done..])?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "Unexpected end of file"));
            }
            done += n;
        }
        Ok(())
    }
}

#[wasm_bindgen]
pub fn ctk_run_worker_job(job: usize, input: Vec<u8>) -> Result<Vec<u8>, JsValue> {
    static REPORT_PANICS: Once = Once::new();
    REPORT_PANICS.call_once(crate::report_panics);
    let job = unsafe { std::mem::transmute::<usize, WorkerJob>(job) };
    job(input).map_err(|error| JsValue::from_str(&error))
}

#[wasm_bindgen]
pub fn ctk_run_worker_transfer_job(
    job: usize,
    input: Vec<u8>,
    payload: js_sys::Uint8Array,
) -> Result<Vec<u8>, JsValue> {
    static REPORT_PANICS: Once = Once::new();
    REPORT_PANICS.call_once(crate::report_panics);
    let job = unsafe { std::mem::transmute::<usize, WorkerTransferJob>(job) };
    job(input, payload).map_err(|error| JsValue::from_str(&error))
}

#[wasm_bindgen]
pub fn ctk_run_worker_file_job(
    job: usize,
    input: Vec<u8>,
    file: web_sys::Blob,
) -> Result<JsValue, JsValue> {
    static REPORT_PANICS: Once = Once::new();
    REPORT_PANICS.call_once(crate::report_panics);
    let reader = WebBlobReader::new(file).map_err(|error| JsValue::from_str(&error))?;
    let job = unsafe { std::mem::transmute::<usize, WorkerFileJob>(job) };
    let output = job(input, Box::new(reader)).map_err(|error| JsValue::from_str(&error))?;
    let meta = js_sys::Uint8Array::from(output.meta.as_slice());
    let buffers = js_sys::Array::new();
    for buffer in output.buffers {
        let array = match buffer.as_slice() {
            Some(slice) => js_sys::Uint8Array::from(slice),
            None => {
                let len = usize::try_from(buffer.byte_len())
                    .map_err(|_| JsValue::from_str("Worker buffer exceeds address space"))?;
                let bytes = buffer
                    .read_range(0, len)
                    .map_err(|error| JsValue::from_str(&error))?;
                js_sys::Uint8Array::from(&bytes[..])
            }
        };
        buffers.push(&array);
    }
    let result = js_sys::Object::new();
    set(&result, "meta", &meta).map_err(|error| JsValue::from_str(&error))?;
    set(&result, "buffers", &buffers).map_err(|error| JsValue::from_str(&error))?;
    Ok(result.into())
}

fn get(object: &JsValue, key: &str) -> JsValue {
    js_sys::Reflect::get(object, &key.into()).unwrap_or(JsValue::UNDEFINED)
}

fn set(object: &js_sys::Object, key: &str, value: &JsValue) -> Result<(), String> {
    js_sys::Reflect::set(object, &key.into(), value).map(drop).map_err(describe)
}

fn describe(error: JsValue) -> String {
    error.as_string().unwrap_or_else(|| format!("{error:?}"))
}
