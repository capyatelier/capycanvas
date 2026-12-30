#![cfg(target_arch = "wasm32")]

use ctk_loop::{LoopHost, Outcome, WorkerBlob, WorkerBuffer, WorkerFileOutput, WorkerInputFile, WorkerReadAt};
use ctk_runtime::services::{AppData, ClipboardSource, DataKinds, DataPayload, FileChoice, FileChooserMode, FileChooserRequest, FileFilter, PlatformServices};
use ctk_web::{FrameLoopHost, WebServices};
use std::io::{Read, Write};
use std::sync::Arc;
use wasm_bindgen::prelude::*;

const CLIP: &str = "application/x-capycanvas-clip";

async fn completed<T: 'static>(start: impl FnOnce(Box<dyn FnOnce(T)>)) -> T {
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let filled = slot.clone();
    let mut start = Some(start);
    let done = js_sys::Promise::new(&mut |resolve, _| {
        let filled = filled.clone();
        if let Some(start) = start.take() {
            start(Box::new(move |value| {
                *filled.borrow_mut() = Some(value);
                let _ = resolve.call0(&JsValue::NULL);
            }));
        }
    });
    let _ = wasm_bindgen_futures::JsFuture::from(done).await;
    slot.borrow_mut().take().expect("the service completed")
}

fn request(mode: FileChooserMode) -> FileChooserRequest {
    FileChooserRequest { mode, title: Arc::from("Smoke"), accept_label: Arc::from("Choose"),
        filters: vec![FileFilter { name: Arc::from("Text"), extensions: vec!["txt"] }], folder: None, staged: None }
}

#[wasm_bindgen]
pub async fn web5_clipboard_round_trip(png: Vec<u8>) -> Result<js_sys::Array, JsValue> {
    let services = WebServices::new(Vec::new());
    let payload = DataPayload { png: Some(png.into()), app: Some(AppData { media_type: CLIP, bytes: b"nonce-7".as_slice().into() }), ..DataPayload::default() };
    completed(|done| services.write_clipboard(ClipboardSource::Clipboard, payload, Box::new(done))).await.map_err(|error| JsValue::from_str(&error.to_string()))?;
    let read = completed(|done| { let _ = services.read_clipboard(ClipboardSource::Clipboard, DataKinds::APP | DataKinds::PNG, Box::new(done)); }).await
        .map_err(|error| JsValue::from_str(&error.to_string()))?.unwrap_or_default();
    Ok(js_sys::Array::of2(&js_sys::Uint8Array::from(read.png.as_deref().unwrap_or_default()),
        &JsValue::from_str(&read.app.map(|app| format!("{} {}", app.media_type, String::from_utf8_lossy(&app.bytes))).unwrap_or_default())))
}

#[wasm_bindgen]
pub async fn web5_open_and_save(save_text: String) -> Result<String, JsValue> {
    let services = WebServices::new(Vec::new());
    let opened = completed(|done| { let _ = services.choose_files(request(FileChooserMode::Open { multiple: false }), Box::new(done)); }).await;
    let Ok(FileChoice::Selected(files)) = opened else { return Err(JsValue::from_str(&format!("open: {opened:?}"))) };
    files[0].ensure_readable().await.map_err(|error| JsValue::from_str(&error.to_string()))?;
    let mut text = String::new();
    files[0].read().and_then(|mut input| input.read_to_string(&mut text)).map_err(|error| JsValue::from_str(&error.to_string()))?;
    let saved = completed(|done| { let _ = services.choose_files(request(FileChooserMode::Save { name: "saved.txt".into() }), Box::new(done)); }).await;
    let Ok(FileChoice::Selected(files)) = saved else { return Err(JsValue::from_str(&format!("save: {saved:?}"))) };
    files[0].write().and_then(|mut output| output.write_all(save_text.as_bytes())).map_err(|error| JsValue::from_str(&error.to_string()))?;
    Ok(format!("{}:{text}", files[0].name()))
}

#[wasm_bindgen]
pub async fn web_save_over_picked_file(text: String) -> Result<String, JsValue> {
    let services = WebServices::new(Vec::new());
    let opened = completed(|done| { let _ = services.choose_files(request(FileChooserMode::Open { multiple: false }), Box::new(done)); }).await;
    let Ok(FileChoice::Selected(files)) = opened else { return Err(JsValue::from_str(&format!("open: {opened:?}"))) };
    Ok(files[0].commit_bytes(text.into_bytes()).await.map_or_else(|error| error.to_string(), |()| "saved".into()))
}

#[wasm_bindgen]
pub fn web7_listen_for_launched_files() -> js_sys::Promise {
    js_sys::Promise::new(&mut |resolve, _| {
        let resolve = std::cell::RefCell::new(Some(resolve));
        ctk_web::on_launch_files(move |files| {
            let Some(resolve) = resolve.borrow_mut().take() else { return };
            wasm_bindgen_futures::spawn_local(async move {
                let mut text = String::new();
                let read = match files.first() {
                    Some(file) => file.ensure_readable().await.is_ok() && file.read().and_then(|mut input| input.read_to_string(&mut text)).is_ok(),
                    None => false,
                };
                let summary = format!("{} {}:{text}:{read}", files.len(), files.first().map_or("", |file| file.name()));
                let _ = resolve.call1(&JsValue::NULL, &summary.into());
            });
        });
    })
}

fn worker_read_psd_job(
    input: Vec<u8>,
    file: Box<dyn WorkerReadAt>,
) -> Result<WorkerFileOutput, String> {
    let len = file.byte_len();
    let take = usize::try_from(len.min(16)).map_err(|e| e.to_string())?;
    let mut head = vec![0u8; take];
    file.read_exact_at(0, &mut head).map_err(|e| e.to_string())?;
    Ok(WorkerFileOutput {
        meta: input,
        buffers: vec![WorkerBuffer::from_vec(head), WorkerBuffer::from_vec(len.to_le_bytes().to_vec())],
    })
}

#[wasm_bindgen]
pub async fn web_psd_worker_retains_dropped_file(glue: String) -> Result<String, JsValue> {
    ctk_web::set_glue_url(&glue);
    let services = WebServices::new(Vec::new());
    let req = FileChooserRequest {
        mode: FileChooserMode::Open { multiple: false },
        title: Arc::from("PSD"),
        accept_label: Arc::from("Open"),
        filters: vec![FileFilter { name: Arc::from("PSD"), extensions: vec!["psd"] }],
        folder: None,
        staged: None,
    };
    let opened = completed(|done| { let _ = services.choose_files(req, Box::new(done)); }).await;
    let Ok(FileChoice::Selected(files)) = opened else {
        return Err(JsValue::from_str(&format!("psd open: {opened:?}")));
    };
    let file = files.into_iter().next().ok_or_else(|| JsValue::from_str("missing psd file"))?;
    let name = file.name().to_owned();
    let blob_id = file.worker_blob_id().ok_or_else(|| JsValue::from_str("missing worker blob id"))?;
    let input_file = WorkerInputFile::PlatformBlob(WorkerBlob::new(blob_id, file.clone()));
    drop(file);
    Ok(format!("{name}:{}", read_psd_in_worker("services-psd", b"psd-meta", input_file).await?))
}

struct MemoryFile(std::io::Cursor<Vec<u8>>);

impl Read for MemoryFile {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> { self.0.read(buf) }
}

impl std::io::Seek for MemoryFile {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> { self.0.seek(pos) }
}

impl WorkerReadAt for MemoryFile {
    fn byte_len(&self) -> u64 { self.0.get_ref().len() as u64 }
    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
        let start = usize::try_from(offset).map_err(std::io::Error::other)?;
        let bytes = self.0.get_ref().get(start..start + buf.len()).ok_or(std::io::ErrorKind::UnexpectedEof)?;
        buf.copy_from_slice(bytes);
        Ok(())
    }
}

#[wasm_bindgen]
pub async fn web_worker_reads_memory_file(glue: String) -> Result<String, JsValue> {
    ctk_web::set_glue_url(&glue);
    let mut header = vec![0u8; 32];
    header[..4].copy_from_slice(b"8BPS");
    let input_file = WorkerInputFile::Reader(Box::new(move || Ok(Box::new(MemoryFile(std::io::Cursor::new(header))) as Box<dyn WorkerReadAt>)));
    read_psd_in_worker("services-memory", b"memory-meta", input_file).await
}

async fn read_psd_in_worker(lane: &str, meta: &[u8], input_file: WorkerInputFile) -> Result<String, JsValue> {
    let lane = FrameLoopHost.worker_lane(lane).map_err(|e| JsValue::from_str(&e))?;
    match lane.call_file(worker_read_psd_job, meta.to_vec(), input_file).await {
        Outcome::Done(output) => {
            let meta = String::from_utf8_lossy(&output.meta).into_owned();
            let head = output.buffers.first().ok_or_else(|| JsValue::from_str("missing head buffer"))?
                .read_range(0, 6).map_err(|e| JsValue::from_str(&e))?;
            let len_bytes = output.buffers.get(1).ok_or_else(|| JsValue::from_str("missing len buffer"))?
                .read_range(0, 8).map_err(|e| JsValue::from_str(&e))?;
            let len = u64::from_le_bytes(len_bytes.as_ref().try_into().map_err(|_| JsValue::from_str("bad len"))?);
            Ok(format!("{meta}:{}:{len}", String::from_utf8_lossy(&head[..4])))
        }
        Outcome::Cancelled => Err(JsValue::from_str("cancelled")),
        Outcome::Failed(error) => Err(JsValue::from_str(&error)),
    }
}
