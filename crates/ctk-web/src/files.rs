use ctk_runtime::services::{Completion, FileChoice, FileChooserMode, FileChooserRequest, FileFilter, FileHandle, PlatformFile, ReadSeek, ServiceError};
use std::cell::{Cell, RefCell};
use std::io::{self, Cursor, Write};
use std::path::Path;
use std::sync::Arc;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

thread_local! {
    static HANDLES: RefCell<Vec<JsValue>> = const { RefCell::new(Vec::new()) };
    static NEXT_FILE: Cell<u64> = const { Cell::new(1) };
}

struct WebFile {
    name: String,
    uri: String,
    bytes: Arc<[u8]>,
    handle: Option<usize>,
}

impl WebFile {
    fn handle(name: String, bytes: Arc<[u8]>, handle: Option<JsValue>) -> FileHandle {
        let id = NEXT_FILE.with(|next| next.replace(next.get() + 1));
        let handle = handle.map(|handle| HANDLES.with(|handles| {
            let mut handles = handles.borrow_mut();
            handles.push(handle);
            handles.len() - 1
        }));
        FileHandle::new(Self { uri: format!("web-file:{id}/{name}"), name, bytes, handle })
    }
}

impl PlatformFile for WebFile {
    fn name(&self) -> &str { &self.name }
    fn uri(&self) -> &str { &self.uri }
    fn local_path(&self) -> Option<&Path> { None }
    fn read(&self) -> io::Result<Box<dyn ReadSeek>> { Ok(Box::new(Cursor::new(self.bytes.clone()))) }
    fn write(&self) -> io::Result<Box<dyn Write + Send>> {
        Ok(Box::new(WebWriter { name: self.name.clone(), handle: self.handle, bytes: Vec::new() }))
    }
    fn commit_bytes(&self, bytes: Vec<u8>, done: Completion<()>) {
        let handle = self
            .handle
            .and_then(|index| HANDLES.with(|handles| handles.borrow().get(index).cloned()));
        let name = self.name.clone();
        match handle {
            Some(handle) => {
                wasm_bindgen_futures::spawn_local(async move {
                    let array = js_sys::Uint8Array::from(bytes.as_slice());
                    let result = write_handle(&handle, &array)
                        .await
                        .map_err(|error| ServiceError::Failed(format!("{error:?}")));
                    done(result);
                });
            }
            None => {
                let array = js_sys::Uint8Array::from(bytes.as_slice());
                let result = download(&name, &array)
                    .map_err(|error| ServiceError::Failed(format!("{error:?}")));
                done(result);
            }
        }
    }
}

struct WebWriter {
    name: String,
    handle: Option<usize>,
    bytes: Vec<u8>,
}

impl Write for WebWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

impl Drop for WebWriter {
    fn drop(&mut self) {
        if self.bytes.is_empty() { return; }
        let bytes = js_sys::Uint8Array::from(self.bytes.as_slice());
        match self.handle.and_then(|index| HANDLES.with(|handles| handles.borrow().get(index).cloned())) {
            Some(handle) => {
                let name = self.name.clone();
                wasm_bindgen_futures::spawn_local(async move {
                    if let Err(error) = write_handle(&handle, &bytes).await {
                        web_sys::console::error_2(&format!("Saving {name} failed").into(), &error);
                    }
                });
            }
            None => {
                if let Err(error) = download(&self.name, &bytes) {
                    web_sys::console::error_2(&format!("Downloading {} failed", self.name).into(), &error);
                }
            }
        }
    }
}

fn method(target: &JsValue, name: &str) -> Result<js_sys::Function, JsValue> {
    js_sys::Reflect::get(target, &name.into())?.dyn_into().map_err(|_| JsValue::from_str(&format!("{name} is unavailable")))
}

async fn call(target: &JsValue, name: &str, args: &[&JsValue]) -> Result<JsValue, JsValue> {
    let function = method(target, name)?;
    let result = match args {
        [] => function.call0(target)?,
        [first] => function.call1(target, first)?,
        [first, second, ..] => function.call2(target, first, second)?,
    };
    match result.dyn_into::<js_sys::Promise>() {
        Ok(promise) => JsFuture::from(promise).await,
        Err(value) => Ok(value),
    }
}

async fn write_handle(handle: &JsValue, bytes: &js_sys::Uint8Array) -> Result<(), JsValue> {
    let writable = call(handle, "createWritable", &[]).await?;
    call(&writable, "write", &[bytes]).await?;
    call(&writable, "close", &[]).await?;
    Ok(())
}

fn download(name: &str, bytes: &js_sys::Uint8Array) -> Result<(), JsValue> {
    let parts = js_sys::Array::of1(bytes);
    let blob = web_sys::Blob::new_with_u8_array_sequence(&parts)?;
    let url = web_sys::Url::create_object_url_with_blob(&blob)?;
    let document = web_sys::window().and_then(|window| window.document()).ok_or("No document")?;
    let anchor: web_sys::HtmlAnchorElement = document.create_element("a")?.unchecked_into();
    anchor.set_href(&url);
    anchor.set_download(name);
    anchor.click();
    web_sys::Url::revoke_object_url(&url)
}

pub(crate) async fn file_bytes(file: &web_sys::File) -> Result<Arc<[u8]>, JsValue> {
    let buffer = JsFuture::from(file.array_buffer()).await?;
    Ok(js_sys::Uint8Array::new(&buffer).to_vec().into())
}

pub(crate) async fn from_file(file: web_sys::File, handle: Option<JsValue>) -> Result<FileHandle, JsValue> {
    let bytes = file_bytes(&file).await?;
    Ok(WebFile::handle(file.name(), bytes, handle))
}

pub(crate) async fn from_handle(handle: JsValue) -> Result<FileHandle, JsValue> {
    let file: web_sys::File = call(&handle, "getFile", &[]).await?.dyn_into()?;
    from_file(file, Some(handle)).await
}

fn picker_types(filters: &[FileFilter]) -> js_sys::Array {
    filters.iter().filter(|filter| !filter.extensions.is_empty()).map(|filter| {
        let extensions = filter.extensions.iter().map(|extension| JsValue::from_str(&format!(".{extension}"))).collect::<js_sys::Array>();
        let accept = js_sys::Object::new();
        let _ = js_sys::Reflect::set(&accept, &"application/octet-stream".into(), &extensions);
        let entry = js_sys::Object::new();
        let _ = js_sys::Reflect::set(&entry, &"description".into(), &JsValue::from_str(&filter.name));
        let _ = js_sys::Reflect::set(&entry, &"accept".into(), &accept);
        JsValue::from(entry)
    }).collect()
}

fn refusal(error: JsValue) -> Result<FileChoice, ServiceError> {
    let name = js_sys::Reflect::get(&error, &"name".into()).ok().and_then(|name| name.as_string()).unwrap_or_default();
    match name.as_str() {
        "AbortError" => Ok(FileChoice::Cancelled),
        "NotAllowedError" | "SecurityError" => Err(ServiceError::Denied),
        _ => Err(ServiceError::Failed(js_sys::Reflect::get(&error, &"message".into()).ok().and_then(|m| m.as_string()).unwrap_or(name))),
    }
}

pub(crate) fn choose(request: FileChooserRequest, done: Completion<FileChoice>) {
    wasm_bindgen_futures::spawn_local(async move { done(pick(request).await) });
}

async fn pick(request: FileChooserRequest) -> Result<FileChoice, ServiceError> {
    let window: JsValue = web_sys::window().ok_or(ServiceError::Unsupported)?.into();
    let options = js_sys::Object::new();
    let types = picker_types(&request.filters);
    if types.length() > 0 {
        let _ = js_sys::Reflect::set(&options, &"types".into(), &types);
    }
    match request.mode {
        FileChooserMode::Open { multiple } if method(&window, "showOpenFilePicker").is_ok() => {
            let _ = js_sys::Reflect::set(&options, &"multiple".into(), &multiple.into());
            let handles = match call(&window, "showOpenFilePicker", &[&options]).await {
                Ok(handles) => js_sys::Array::from(&handles),
                Err(error) => return refusal(error),
            };
            let mut files = Vec::new();
            for handle in handles.iter() {
                files.push(from_handle(handle).await.map_err(|error| ServiceError::Failed(format!("{error:?}")))?);
            }
            Ok(FileChoice::Selected(files))
        }
        FileChooserMode::Open { multiple } => input_files(&crate::formats::accept_list(&request.filters), multiple).await,
        FileChooserMode::OpenFolder => Err(ServiceError::Unsupported),
        FileChooserMode::Save { name } if method(&window, "showSaveFilePicker").is_ok() => {
            let _ = js_sys::Reflect::set(&options, &"suggestedName".into(), &JsValue::from_str(&name));
            match call(&window, "showSaveFilePicker", &[&options]).await {
                Ok(handle) => {
                    let name = js_sys::Reflect::get(&handle, &"name".into()).ok().and_then(|name| name.as_string()).unwrap_or(name);
                    Ok(FileChoice::Selected(vec![WebFile::handle(name, Arc::from([]), Some(handle))]))
                }
                Err(error) => refusal(error),
            }
        }
        FileChooserMode::Save { name } => Ok(FileChoice::Selected(vec![WebFile::handle(name, Arc::from([]), None)])),
    }
}

async fn input_files(accept: &str, multiple: bool) -> Result<FileChoice, ServiceError> {
    let document = web_sys::window().and_then(|window| window.document()).ok_or(ServiceError::Unsupported)?;
    let input: web_sys::HtmlInputElement = document.create_element("input").map_err(|_| ServiceError::Unsupported)?.unchecked_into();
    input.set_type("file");
    input.set_accept(accept);
    input.set_multiple(multiple);
    let chosen = js_sys::Promise::new(&mut |resolve, _| {
        let settle = Closure::once_into_js(move |event: web_sys::Event| { let _ = resolve.call1(&JsValue::NULL, &event.type_().into()); });
        let _ = input.add_event_listener_with_callback("change", settle.unchecked_ref());
        let _ = input.add_event_listener_with_callback("cancel", settle.unchecked_ref());
    });
    input.click();
    let _ = JsFuture::from(chosen).await;
    let Some(list) = input.files().filter(|list| list.length() > 0) else { return Ok(FileChoice::Cancelled) };
    let mut files = Vec::new();
    for index in 0..list.length() {
        let Some(file) = list.get(index) else { continue };
        files.push(from_file(file, None).await.map_err(|error| ServiceError::Failed(format!("{error:?}")))?);
    }
    Ok(FileChoice::Selected(files))
}

pub fn on_launch_files(open: impl Fn(Vec<FileHandle>) + 'static) {
    let Some(queue) = web_sys::window().and_then(|window| js_sys::Reflect::get(&window, &"launchQueue".into()).ok()).filter(|queue| !queue.is_undefined()) else { return };
    let open = std::rc::Rc::new(open);
    let consumer = Closure::<dyn FnMut(JsValue)>::new(move |params: JsValue| {
        let handles = js_sys::Reflect::get(&params, &"files".into()).map(|files| js_sys::Array::from(&files)).unwrap_or_default();
        let open = open.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let mut files = Vec::new();
            for handle in handles.iter() {
                match from_handle(handle).await {
                    Ok(file) => files.push(file),
                    Err(error) => web_sys::console::error_2(&"Opening a launched file failed".into(), &error),
                }
            }
            if !files.is_empty() { open(files); }
        });
    });
    if let Ok(set) = method(&queue, "setConsumer") {
        let _ = set.call1(&queue, consumer.as_ref());
    }
    consumer.forget();
}
