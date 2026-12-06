#![cfg(target_arch = "wasm32")]

use ctk_runtime::services::{AppData, ClipboardSource, DataKinds, DataPayload, FileChoice, FileChooserMode, FileChooserRequest, FileFilter, PlatformServices};
use ctk_web::WebServices;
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
        filters: vec![FileFilter { name: Arc::from("Text"), extensions: vec!["txt"] }], folder: None }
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
    let mut text = String::new();
    files[0].read().and_then(|mut input| input.read_to_string(&mut text)).map_err(|error| JsValue::from_str(&error.to_string()))?;
    let saved = completed(|done| { let _ = services.choose_files(request(FileChooserMode::Save { name: "saved.txt".into() }), Box::new(done)); }).await;
    let Ok(FileChoice::Selected(files)) = saved else { return Err(JsValue::from_str(&format!("save: {saved:?}"))) };
    files[0].write().and_then(|mut output| output.write_all(save_text.as_bytes())).map_err(|error| JsValue::from_str(&error.to_string()))?;
    Ok(format!("{}:{text}", files[0].name()))
}

#[wasm_bindgen]
pub fn web7_listen_for_launched_files() -> js_sys::Promise {
    js_sys::Promise::new(&mut |resolve, _| {
        let resolve = std::cell::RefCell::new(Some(resolve));
        ctk_web::on_launch_files(move |files| {
            let mut text = String::new();
            let read = files.first().map(|file| file.read().and_then(|mut input| input.read_to_string(&mut text)));
            let summary = format!("{} {}:{text}:{}", files.len(), files.first().map_or("", |file| file.name()), read.is_some_and(|read| read.is_ok()));
            if let Some(resolve) = resolve.borrow_mut().take() {
                let _ = resolve.call1(&JsValue::NULL, &summary.into());
            }
        });
    })
}
