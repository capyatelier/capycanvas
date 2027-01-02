use ctk_runtime::services::{Completion, FileChoice, FileChooserMode, FileChooserRequest, FileFilter, FileHandle, PlatformFile, ReadSeek, ServiceError};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::io::{self, Cursor, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

thread_local! {
    static HANDLES: RefCell<Vec<JsValue>> = const { RefCell::new(Vec::new()) };
    static BLOBS: RefCell<BTreeMap<u64, web_sys::File>> = const { RefCell::new(BTreeMap::new()) };
    static NEXT_FILE: Cell<u64> = const { Cell::new(1) };
    static DIR_HANDLE_TRANSPORT: RefCell<Option<js_sys::Function>> = const { RefCell::new(None) };
}

pub fn configure_dir_handle_transport(transport: js_sys::Function) {
    DIR_HANDLE_TRANSPORT.with(|slot| *slot.borrow_mut() = Some(transport));
}

fn push_handle(value: JsValue) -> usize {
    HANDLES.with(|handles| {
        let mut handles = handles.borrow_mut();
        handles.push(value);
        handles.len() - 1
    })
}

fn get_handle(index: usize) -> Option<JsValue> {
    HANDLES.with(|handles| handles.borrow().get(index).cloned())
}

pub(crate) fn worker_blob(id: u64) -> Option<web_sys::File> {
    BLOBS.with(|blobs| blobs.borrow().get(&id).cloned())
}

struct WebFile {
    name: String,
    uri: String,
    size: Option<u64>,
    bytes: Arc<Mutex<Option<Arc<[u8]>>>>,
    file: Option<usize>,
    blob_id: Option<u64>,
    handle: Option<usize>,
}

impl Drop for WebFile {
    fn drop(&mut self) {
        if let Some(blob_id) = self.blob_id {
            BLOBS.with(|blobs| {
                blobs.borrow_mut().remove(&blob_id);
            });
        }
    }
}

impl WebFile {
    fn handle(name: String, size: Option<u64>, bytes: Option<Arc<[u8]>>, file: Option<web_sys::File>, handle: Option<JsValue>) -> FileHandle {
        let id = NEXT_FILE.with(|next| next.replace(next.get() + 1));
        let blob_id = file.as_ref().map(|blob| {
            BLOBS.with(|blobs| {
                blobs.borrow_mut().insert(id, blob.clone());
            });
            id
        });
        let file = file.map(|file| push_handle(file.into()));
        let handle = handle.map(push_handle);
        FileHandle::new(Self { uri: format!("web-file:{id}/{name}"), name, size, bytes: Arc::new(Mutex::new(bytes)), file, blob_id, handle })
    }
    fn directory(uri: String, name: String, handle: JsValue) -> FileHandle {
        let handle = Some(push_handle(handle));
        FileHandle::new(Self { uri, name, size: Some(0), bytes: Arc::new(Mutex::new(None)), file: None, blob_id: None, handle })
    }
    fn snapshot(name: String, uri: String, file: web_sys::File) -> FileHandle {
        let id = NEXT_FILE.with(|next| next.replace(next.get() + 1));
        let size = Some(file.size() as u64);
        BLOBS.with(|blobs| blobs.borrow_mut().insert(id, file));
        FileHandle::new(Self { name, uri, size, bytes: Arc::default(), file: None, blob_id: Some(id), handle: None })
    }
    fn file_object(&self) -> Option<web_sys::File> {
        self.file.and_then(get_handle).and_then(|value| value.dyn_into().ok()).or_else(|| self.blob_id.and_then(worker_blob))
    }
    fn is_download(&self) -> bool { self.handle.is_none() && self.file.is_none() }
}

pub fn web_file(file: &FileHandle) -> Option<web_sys::File> {
    file.as_any()?.downcast_ref::<WebFile>()?.file_object()
}

impl PlatformFile for WebFile {
    fn name(&self) -> &str { &self.name }
    fn uri(&self) -> &str { &self.uri }
    fn local_path(&self) -> Option<&Path> { None }
    fn byte_len(&self) -> Option<u64> { self.size }
    fn as_any(&self) -> Option<&dyn std::any::Any> { Some(self) }
    fn read(&self) -> io::Result<Box<dyn ReadSeek>> {
        let bytes = self.bytes.lock().unwrap().clone().ok_or_else(|| io::Error::other("Web file bytes were not loaded"))?;
        Ok(Box::new(Cursor::new(bytes)))
    }
    fn worker_blob_id(&self) -> Option<u64> {
        self.blob_id
    }
    fn read_prefix(&self, max_bytes: usize, done: Completion<Vec<u8>>) { self.read_range(0, max_bytes, done) }
    fn read_range(&self, offset: u64, max_bytes: usize, done: Completion<Vec<u8>>) {
        if let Some(bytes) = self.bytes.lock().unwrap().clone() {
            let start = bytes.len().min(offset as usize);
            return done(Ok(bytes[start..bytes.len().min(start + max_bytes)].to_vec()));
        }
        let Some(file) = self.file_object() else { return done(Ok(Vec::new())); };
        wasm_bindgen_futures::spawn_local(async move {
            done(file_range(&file, offset, max_bytes).await.map_err(service_error));
        });
    }
    fn entry(&self) -> Option<FileHandle> {
        self.handle.map(|handle| FileHandle::new(Self { name: self.name.clone(), uri: self.uri.clone(), size: None, bytes: Arc::default(), file: None, blob_id: None, handle: Some(handle) }))
    }
    fn request_write_access(&self, ask: bool, done: Completion<()>) {
        let Some(handle) = self.handle.and_then(get_handle) else { return done(Err(ServiceError::Unsupported)); };
        wasm_bindgen_futures::spawn_local(async move {
            done(match request_readwrite(&handle, ask).await {
                Ok(true) => Ok(()),
                Ok(false) => Err(ServiceError::Denied),
                Err(error) => Err(service_error(error)),
            });
        });
    }
    fn current(&self, done: Completion<FileHandle>) {
        let Some(handle) = self.handle.and_then(get_handle) else { return done(Err(ServiceError::Unsupported)); };
        let (name, uri) = (self.name.clone(), self.uri.clone());
        wasm_bindgen_futures::spawn_local(async move {
            let file = async { call(&handle, "getFile", &[]).await?.dyn_into::<web_sys::File>() }.await;
            done(file.map(|file| WebFile::snapshot(name, uri, file)).map_err(service_error));
        });
    }
    fn ensure_readable(&self, done: Completion<()>) {
        if self.bytes.lock().unwrap().is_some() { return done(Ok(())); }
        let Some(file) = self.file_object() else { return done(Ok(())); };
        let slot = Arc::clone(&self.bytes);
        wasm_bindgen_futures::spawn_local(async move {
            done(file_bytes(&file).await.map(|b| *slot.lock().unwrap() = Some(b)).map_err(|e| ServiceError::Failed(format!("{e:?}"))));
        });
    }
    fn write(&self) -> io::Result<Box<dyn Write + Send>> { Ok(Box::new(WebWriter { name: self.name.clone(), handle: self.handle, bytes: Vec::new() })) }
    fn commit_bytes(&self, bytes: Vec<u8>, done: Completion<()>) {
        let (handle, name) = (self.handle.and_then(get_handle), self.name.clone());
        match handle {
            Some(handle) => wasm_bindgen_futures::spawn_local(async move {
                let array = js_sys::Uint8Array::from(bytes.as_slice());
                done(write_handle(&handle, &array).await);
            }),
            None => done(download(&name, &js_sys::Uint8Array::from(bytes.as_slice())).map_err(|e| ServiceError::Failed(format!("{e:?}")))),
        }
    }
    fn same_entry(&self, other: &FileHandle, done: Completion<bool>) {
        if self.uri == other.uri() { return done(Ok(true)); }
        let other = other.as_any().and_then(|any| any.downcast_ref::<WebFile>());
        if self.is_download() || other.is_some_and(WebFile::is_download) { return done(Ok(false)); }
        let (Some(entry), Some(other)) = (self.handle.and_then(get_handle), other.and_then(|other| other.handle).and_then(get_handle)) else {
            return done(Err(ServiceError::Unsupported));
        };
        wasm_bindgen_futures::spawn_local(async move {
            done(call(&entry, "isSameEntry", &[&other]).await.map(|same| same.as_bool() != Some(false)).map_err(|e| ServiceError::Failed(format!("{e:?}"))));
        });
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
                        web_sys::console::error_2(&format!("Saving {name} failed").into(), &error.to_string().into());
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

async fn write_handle(handle: &JsValue, bytes: &js_sys::Uint8Array) -> Result<(), ServiceError> {
    let before = file_stamp(handle).await.map_err(service_error)?;
    let writable = call(handle, "createWritable", &[]).await.map_err(service_error)?;
    let written = async {
        call(&writable, "write", &[bytes]).await.map_err(service_error)?;
        if file_stamp(handle).await.map_err(service_error)? != before { return Err(ServiceError::Changed); }
        call(&writable, "close", &[]).await.map_err(service_error)
    }.await;
    if written.is_err() { let _ = call(&writable, "abort", &[]).await; }
    written.map(drop)
}

async fn file_stamp(handle: &JsValue) -> Result<(f64, f64), JsValue> {
    let file: web_sys::File = call(handle, "getFile", &[]).await?.dyn_into()?;
    Ok((file.size(), file.last_modified()))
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

async fn file_range(file: &web_sys::File, offset: u64, max_bytes: usize) -> Result<Vec<u8>, JsValue> {
    let start = file.size().min(offset as f64);
    let slice = file.slice_with_f64_and_f64(start, file.size().min(start + max_bytes as f64))?;
    let buffer = JsFuture::from(slice.array_buffer()).await?;
    Ok(js_sys::Uint8Array::new(&buffer).to_vec())
}

pub(crate) async fn file_bytes(file: &web_sys::File) -> Result<Arc<[u8]>, JsValue> {
    let buffer = JsFuture::from(file.array_buffer()).await?;
    Ok(js_sys::Uint8Array::new(&buffer).to_vec().into())
}

pub fn blob_file(file: web_sys::File) -> FileHandle {
    from_file(file, None)
}

pub(crate) fn from_file(file: web_sys::File, handle: Option<JsValue>) -> FileHandle {
    let name = file.name();
    let size = file.size().max(0.0) as u64;
    WebFile::handle(name, Some(size), None, Some(file), handle)
}

pub(crate) async fn from_handle(handle: JsValue) -> Result<FileHandle, JsValue> {
    let file: web_sys::File = call(&handle, "getFile", &[]).await?.dyn_into()?;
    Ok(from_file(file, Some(handle)))
}

fn web_mime(name: &str) -> &'static str {
    match Path::new(name).extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("json") => "application/json",
        Some("png") => "image/png",
        _ => "application/octet-stream",
    }
}

pub(crate) fn share(files: Vec<FileHandle>, done: Completion<()>) {
    wasm_bindgen_futures::spawn_local(async move { done(share_async(files).await); });
}

async fn share_async(files: Vec<FileHandle>) -> Result<(), ServiceError> {
    if files.is_empty() { return Ok(()); }
    let mut prepared = Vec::with_capacity(files.len());
    for file in files {
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut file.read().map_err(|e| ServiceError::Failed(e.to_string()))?, &mut bytes)
            .map_err(|e| ServiceError::Failed(e.to_string()))?;
        prepared.push((file.name().to_owned(), bytes));
    }
    if let Some(navigator) = web_sys::window().map(|w| JsValue::from(w.navigator())) && method(&navigator, "share").is_ok() {
        let js_files = js_sys::Array::new();
        for (name, bytes) in &prepared {
            let bag = web_sys::FilePropertyBag::new();
            bag.set_type(web_mime(name));
            if let Ok(f) = web_sys::File::new_with_u8_array_sequence_and_options(&js_sys::Array::of1(&js_sys::Uint8Array::from(bytes.as_slice())), name, &bag) {
                js_files.push(&f);
            }
        }
        let data = js_sys::Object::new();
        let _ = js_sys::Reflect::set(&data, &"files".into(), &js_files);
        if call(&navigator, "canShare", &[&data]).await.ok().and_then(|v| v.as_bool()).unwrap_or(false) {
            return match call(&navigator, "share", &[&data]).await {
                Ok(_) => Ok(()),
                Err(e) if js_sys::Reflect::get(&e, &"name".into()).ok().and_then(|n| n.as_string()).as_deref() == Some("AbortError") => Ok(()),
                Err(e) => Err(ServiceError::Failed(format!("{e:?}"))),
            };
        }
    }
    for (name, bytes) in prepared { download(&name, &js_sys::Uint8Array::from(bytes.as_slice())).map_err(|e| ServiceError::Failed(format!("{e:?}")))?; }
    Ok(())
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

fn service_error(error: JsValue) -> ServiceError {
    let name = js_sys::Reflect::get(&error, &"name".into()).ok().and_then(|name| name.as_string()).unwrap_or_default();
    match name.as_str() {
        "NotFoundError" => ServiceError::NotFound,
        "NotAllowedError" | "SecurityError" => ServiceError::Denied,
        _ => ServiceError::Failed(
            js_sys::Reflect::get(&error, &"message".into())
                .ok()
                .and_then(|m| m.as_string())
                .filter(|m| !m.is_empty())
                .unwrap_or_else(|| if name.is_empty() { format!("{error:?}") } else { name }),
        ),
    }
}

fn refusal(error: JsValue) -> Result<FileChoice, ServiceError> {
    let name = js_sys::Reflect::get(&error, &"name".into()).ok().and_then(|name| name.as_string()).unwrap_or_default();
    if name == "AbortError" { Ok(FileChoice::Cancelled) } else { Err(service_error(error)) }
}

pub(crate) fn choose(request: FileChooserRequest, done: Completion<FileChoice>) {
    wasm_bindgen_futures::spawn_local(async move { done(pick(request).await) });
}

pub(crate) fn reconnect_directory(token: String, done: Completion<bool>) {
    wasm_bindgen_futures::spawn_local(async move {
        done(Ok(request_dir_permission(&token).await.unwrap_or(false)));
    });
}

pub(crate) fn forget_directory(token: String) {
    if !token.starts_with("dir:") {
        return;
    }
    wasm_bindgen_futures::spawn_local(async move {
        let _ = forget_dir_handle(&token).await;
    });
}

async fn call_handle_store(
    operation: &str,
    uri: Option<&str>,
    handles: Option<&js_sys::Array>,
) -> Result<JsValue, JsValue> {
    let transport = DIR_HANDLE_TRANSPORT
        .with(|slot| slot.borrow().clone())
        .ok_or_else(|| JsValue::from_str("Folder handle store unavailable"))?;
    let request = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&request, &"operation".into(), &JsValue::from_str(operation));
    let metadata = js_sys::Object::new();
    if let Some(uri) = uri {
        let _ = js_sys::Reflect::set(&metadata, &"uri".into(), &JsValue::from_str(uri));
    }
    let _ = js_sys::Reflect::set(&request, &"metadata".into(), &metadata);
    let _ = js_sys::Reflect::set(&request, &"buffers".into(), &js_sys::Array::new());
    if let Some(handles) = handles {
        let _ = js_sys::Reflect::set(&request, &"handles".into(), handles);
    }
    let promise: js_sys::Promise = transport.call1(&JsValue::NULL, &request)?.dyn_into()?;
    JsFuture::from(promise).await
}

async fn store_dir_handle(key: &str, handle: &JsValue) -> Result<(), JsValue> {
    let entry = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&entry, &"uri".into(), &JsValue::from_str(key));
    let _ = js_sys::Reflect::set(&entry, &"handle".into(), handle);
    let handles = js_sys::Array::of1(&entry);
    call_handle_store("remember-handles", None, Some(&handles)).await?;
    Ok(())
}

async fn load_dir_handle(key: &str) -> Result<Option<JsValue>, JsValue> {
    let val = call_handle_store("read-handle", Some(key), None).await?;
    Ok((!val.is_undefined() && !val.is_null()).then_some(val))
}

async fn forget_dir_handle(key: &str) -> Result<(), JsValue> {
    call_handle_store("forget-handle", Some(key), None).await?;
    Ok(())
}

async fn request_dir_permission(key: &str) -> Result<bool, JsValue> {
    if !key.starts_with("dir:") {
        return Ok(false);
    }
    let Some(handle) = load_dir_handle(key).await? else {
        return Ok(false);
    };
    request_readwrite(&handle, true).await
}

async fn request_readwrite(handle: &JsValue, ask: bool) -> Result<bool, JsValue> {
    let opts = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&opts, &"mode".into(), &"readwrite".into());
    let granted = |state: JsValue| state.as_string().as_deref() == Some("granted");
    Ok(granted(call(handle, "queryPermission", &[&opts]).await?) || ask && granted(call(handle, "requestPermission", &[&opts]).await?))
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
        FileChooserMode::OpenFolder if method(&window, "showDirectoryPicker").is_ok() => {
            let opts = js_sys::Object::new();
            let _ = js_sys::Reflect::set(&opts, &"mode".into(), &"readwrite".into());
            let handle = match call(&window, "showDirectoryPicker", &[&opts]).await {
                Ok(handle) => handle,
                Err(error) => return refusal(error),
            };
            let name = js_sys::Reflect::get(&handle, &"name".into())
                .ok()
                .and_then(|v| v.as_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Folder".into());
            let seq = NEXT_FILE.with(|next| next.replace(next.get() + 1));
            let now = js_sys::Date::now() as u64;
            let key = format!("dir:{now:x}-{seq}");
            store_dir_handle(&key, &handle).await.map_err(|e| ServiceError::Failed(format!("{e:?}")))?;
            Ok(FileChoice::Selected(vec![WebFile::directory(key, name, handle)]))
        }
        FileChooserMode::OpenFolder => Err(ServiceError::Unsupported),
        FileChooserMode::Save { name } if method(&window, "showSaveFilePicker").is_ok() => {
            let _ = js_sys::Reflect::set(&options, &"suggestedName".into(), &JsValue::from_str(&name));
            let _ = js_sys::Reflect::set(&options, &"excludeAcceptAllOption".into(), &JsValue::from_bool(types.length() > 0));
            match call(&window, "showSaveFilePicker", &[&options]).await {
                Ok(handle) => {
                    let name = js_sys::Reflect::get(&handle, &"name".into()).ok().and_then(|name| name.as_string()).unwrap_or(name);
                    let size = call(&handle, "getFile", &[]).await.ok().and_then(|file| file.dyn_into::<web_sys::File>().ok()).map(|file| file.size().max(0.0) as u64);
                    Ok(FileChoice::Selected(vec![WebFile::handle(name, size, Some(Arc::from([])), None, Some(handle))]))
                }
                Err(error) => refusal(error),
            }
        }
        FileChooserMode::Save { name } => Ok(FileChoice::Selected(vec![download_target(name)])),
    }
}

pub(crate) fn download_target(name: String) -> FileHandle {
    WebFile::handle(name, Some(0), Some(Arc::from([])), None, None)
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
        files.push(from_file(file, None));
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
