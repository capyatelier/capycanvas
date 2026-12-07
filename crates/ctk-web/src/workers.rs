use ctk_loop::{Outcome, PendingJobs, WorkerDone, WorkerJob, WorkerLane, WorkerReply, WorkerRunner};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::sync::{Arc, Once};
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

pub(crate) fn worker_lane(name: &str) -> Result<WorkerLane, String> {
    if GLUE.with(|glue| glue.borrow().is_none()) {
        return Err("Browser workers need the app's glue URL".into());
    }
    let id = NEXT_LANE.with(|next| next.replace(next.get().wrapping_add(1)));
    let lane = Lane { name: name.into(), worker: None, jobs: PendingJobs::default() };
    LANES.with(|lanes| lanes.borrow_mut().insert(id, lane));
    Ok(Arc::new(WebWorkers(id)))
}

struct WebWorkers(u32);

impl WorkerRunner for WebWorkers {
    fn submit(&self, job: WorkerJob, input: Vec<u8>, done: WorkerDone) {
        let refused = LANES.with(|lanes| match lanes.borrow_mut().get_mut(&self.0) {
            None => Some((done, "The worker lane stopped".to_owned())),
            Some(lane) => {
                let id = lane.jobs.issue(done);
                lane.post(self.0, id, job, input).err().and_then(|error| lane.jobs.withdraw(id).map(|done| (done, error)))
            }
        });
        if let Some((done, error)) = refused {
            done(Outcome::Failed(error));
        }
    }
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
    fn post(&mut self, lane: u32, id: u32, job: WorkerJob, input: Vec<u8>) -> Result<(), String> {
        if self.worker.is_none() {
            self.worker = Some(start(lane, &self.name)?);
        }
        let worker = &self.worker.as_ref().ok_or("The worker did not start")?.worker;
        let bytes = js_sys::Uint8Array::new_with_length(input.len() as u32);
        bytes.copy_from(&input);
        drop(input);
        let message = js_sys::Object::new();
        set(&message, "id", &id.into())?;
        set(&message, "job", &(job as usize as f64).into())?;
        set(&message, "input", &bytes)?;
        worker.post_message_with_transfer(&message, &js_sys::Array::of1(&bytes.buffer())).map_err(describe)
    }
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

fn receive(lane: u32, data: JsValue) {
    let output = get(&data, "output").dyn_into::<js_sys::Uint8Array>().ok();
    let outcome = match output {
        Some(output) => Outcome::Done(output.to_vec()),
        None => Outcome::Failed(get(&data, "error").as_string().unwrap_or_else(|| "The worker job failed".into())),
    };
    let reply = match get(&data, "id").as_f64() {
        Some(id) => WorkerReply::Answer(id as u32, outcome),
        None => WorkerReply::Unreadable("The worker sent a reply without its job".into()),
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

#[wasm_bindgen]
pub fn ctk_run_worker_job(job: usize, input: Vec<u8>) -> Result<Vec<u8>, JsValue> {
    static REPORT_PANICS: Once = Once::new();
    REPORT_PANICS.call_once(crate::report_panics);
    let job = unsafe { std::mem::transmute::<usize, WorkerJob>(job) };
    job(input).map_err(|error| JsValue::from_str(&error))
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
