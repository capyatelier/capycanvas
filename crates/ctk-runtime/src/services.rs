use std::fmt;
use std::io::{self, Read, Seek, Write};
use std::ops::{BitOr, Deref};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use arc_swap::ArcSwap;

use crate::platform::{Job, MaybeSend, MaybeSync};

#[cfg(not(target_arch = "wasm32"))]
pub type Completion<T> = Box<dyn FnOnce(Result<T, ServiceError>) + Send>;
#[cfg(target_arch = "wasm32")]
pub type Completion<T> = Box<dyn FnOnce(Result<T, ServiceError>)>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServiceError {
    Unsupported,
    Denied,
    NotFound,
    Changed,
    Failed(String),
}

impl fmt::Display for ServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => f.write_str("This device does not offer that service"),
            Self::Denied => f.write_str("The system denied access"),
            Self::NotFound => f.write_str("The file could not be found"),
            Self::Changed => f.write_str("The file changed while it was being saved"),
            Self::Failed(reason) => f.write_str(reason),
        }
    }
}

impl From<ServiceError> for String {
    fn from(error: ServiceError) -> Self { error.to_string() }
}

#[must_use]
pub struct Pending(Option<Job>);

impl Pending {
    pub fn new(cancel: impl FnOnce() + MaybeSend + 'static) -> Self { Self(Some(Box::new(cancel))) }
    pub fn done() -> Self { Self(None) }
    pub fn cancel(self) {
        if let Some(cancel) = self.0 { cancel(); }
    }
}

pub fn complete_on_worker<T: MaybeSend + 'static>(
    done: Completion<T>, work: impl FnOnce() -> Result<T, ServiceError> + MaybeSend + 'static,
) {
    ctk_loop::run_detached("ctk-service", move || done(work()));
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServiceCapabilities {
    pub show_in_files: bool,
    pub share_files: bool,
    pub folder_picker: bool,
    pub photo_picker: bool,
    pub save_picker_empties_file: bool,
    pub saves_download: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PersistedFolder {
    pub label: String,
    pub place: Option<String>,
    pub token: String,
}

fn non_empty_trimmed(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn windows_root_label(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let stripped = trimmed.strip_prefix(r"\\?\").unwrap_or(trimmed);
    let bytes = stripped.as_bytes();
    if bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes[2..].iter().all(|&b| b == b'\\' || b == b'/')
    {
        return Some(stripped[..2].to_owned());
    }
    if let Some(unc) = stripped.strip_prefix(r"\\") {
        let rest = unc.trim_end_matches(['\\', '/']);
        if !rest.is_empty() && rest.matches('\\').count() == 1 {
            return Some(format!(r"\\{rest}"));
        }
    }
    None
}

pub fn folder_label_for_path(path: &Path) -> Option<String> {
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        if let Some(drive) = windows_root_label(name) {
            return Some(drive);
        }
        if let Some(trimmed) = non_empty_trimmed(name) {
            return Some(trimmed);
        }
    }
    for component in path.components() {
        if let std::path::Component::Prefix(prefix) = component {
            let raw = prefix.as_os_str().to_string_lossy();
            let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
            let trimmed = stripped.trim().trim_end_matches(['\\', '/']);
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    let raw = path.to_string_lossy();
    if let Some(drive) = windows_root_label(&raw) {
        return Some(drive);
    }
    non_empty_trimmed(&raw)
}

pub fn default_persisted_folder(file: &FileHandle) -> PersistedFolder {
    if let Some(path) = file.local_path() {
        let label = folder_label_for_path(path)
            .or_else(|| non_empty_trimmed(file.name()))
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let place = path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        PersistedFolder {
            label,
            place,
            token: path.to_string_lossy().into_owned(),
        }
    } else {
        let label = non_empty_trimmed(file.name())
            .or_else(|| file.uri().rsplit(['/', ':']).find_map(non_empty_trimmed))
            .unwrap_or_else(|| file.uri().to_owned());
        PersistedFolder {
            label,
            place: None,
            token: file.uri().to_owned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhotoRepresentation {
    pub identifier: String,
    pub extension: Option<String>,
    pub is_camera_raw: bool,
}

pub type PhotoRepresentationPicker = fn(&[PhotoRepresentation]) -> Option<usize>;

pub trait PlatformServices: MaybeSend + MaybeSync + 'static {
    fn choose_files(&self, request: FileChooserRequest, done: Completion<FileChoice>) -> Pending;
    fn choose_photos(&self, _pick: PhotoRepresentationPicker, done: Completion<FileChoice>) -> Pending {
        complete_on_worker(done, || Err(ServiceError::Unsupported));
        Pending::done()
    }
    fn clipboard_kinds(&self, source: ClipboardSource) -> DataKinds;
    fn read_clipboard(&self, source: ClipboardSource, accept: DataKinds, done: Completion<Option<DataPayload>>) -> Pending;
    fn write_clipboard(&self, source: ClipboardSource, payload: DataPayload, done: Completion<()>);
    fn open_uri(&self, _uri: &str, done: Completion<()>) { complete_on_worker(done, || Err(ServiceError::Unsupported)); }
    fn capabilities(&self) -> ServiceCapabilities { ServiceCapabilities::default() }
    fn has_user_activation(&self) -> bool { true }
    fn download_target(&self, _name: &str) -> Option<FileHandle> { None }
    fn saved_file(&self, _uri: &str, _name: &str) -> Option<FileHandle> { None }
    fn reveal_file(&self, _file: &FileHandle, done: Completion<()>) { complete_on_worker(done, || Err(ServiceError::Unsupported)); }
    fn share_files(&self, _files: Vec<FileHandle>, done: Completion<()>) { complete_on_worker(done, || Err(ServiceError::Unsupported)); }
    fn persist_folder_access(&self, file: &FileHandle, done: Completion<PersistedFolder>) {
        done(Ok(default_persisted_folder(file)));
    }
    fn reconnect_folder_token(&self, _token: &str, done: Completion<bool>) {
        done(Ok(false));
    }
    fn release_folder_access(&self, _token: &str) {}
    fn system_settings(&self) -> &SystemSettingsSource;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileChooserMode {
    Open { multiple: bool },
    OpenFolder,
    Save { name: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileFilter {
    pub name: Arc<str>,
    pub extensions: Vec<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChooserRequest {
    pub mode: FileChooserMode,
    pub title: Arc<str>,
    pub accept_label: Arc<str>,
    pub filters: Vec<FileFilter>,
    pub folder: Option<FileHandle>,
    pub staged: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileChoice {
    Selected(Vec<FileHandle>),
    Cancelled,
}

impl FileChoice {
    pub fn first(self) -> Option<FileHandle> {
        match self {
            Self::Selected(files) => files.into_iter().next(),
            Self::Cancelled => None,
        }
    }
}

pub trait ReadSeek: Read + Seek + Send {}
impl<T: Read + Seek + Send> ReadSeek for T {}

pub trait PlatformFile: Send + Sync + 'static {
    fn name(&self) -> &str;
    fn uri(&self) -> &str;
    fn local_path(&self) -> Option<&Path>;
    fn byte_len(&self) -> Option<u64> { None }
    fn read(&self) -> io::Result<Box<dyn ReadSeek>>;
    fn write(&self) -> io::Result<Box<dyn Write + Send>>;
    fn read_prefix(&self, max_bytes: usize, done: Completion<Vec<u8>>) {
        let result = self
            .read()
            .and_then(|input| {
                let mut bytes = Vec::new();
                input.take(max_bytes as u64).read_to_end(&mut bytes)?;
                Ok(bytes)
            })
            .map_err(|error| ServiceError::Failed(error.to_string()));
        done(result);
    }
    fn ensure_readable(&self, done: Completion<()>) { done(Ok(())); }
    fn entry(&self) -> Option<FileHandle> { None }
    fn request_write_access(&self, _ask: bool, done: Completion<()>) { done(Err(ServiceError::Unsupported)); }
    fn current(&self, done: Completion<FileHandle>) { done(Err(ServiceError::Unsupported)); }
    fn read_range(&self, offset: u64, max_bytes: usize, done: Completion<Vec<u8>>) {
        let result = self
            .read()
            .and_then(|mut input| {
                input.seek(io::SeekFrom::Start(offset))?;
                let mut bytes = Vec::new();
                input.take(max_bytes as u64).read_to_end(&mut bytes)?;
                Ok(bytes)
            })
            .map_err(|error| ServiceError::Failed(error.to_string()));
        done(result);
    }
    fn as_any(&self) -> Option<&dyn std::any::Any> { None }
    fn worker_blob_id(&self) -> Option<u64> { None }
    fn commit_bytes(&self, bytes: Vec<u8>, done: Completion<()>) {
        let result = self
            .write()
            .and_then(|mut output| {
                output.write_all(&bytes)?;
                output.flush()
            })
            .map_err(|error| ServiceError::Failed(error.to_string()));
        done(result);
    }
    fn same_entry(&self, other: &FileHandle, done: Completion<bool>) {
        let canonical = |path: &Path| path.canonicalize().ok();
        let same_path = self.local_path().zip(other.local_path()).is_some_and(|(a, b)| a == b || canonical(a).is_some_and(|a| canonical(b) == Some(a)));
        done(Ok(self.uri() == other.uri() || same_path));
    }
}

struct CompletionState<T> {
    result: Option<Result<T, ServiceError>>,
    waker: Option<std::task::Waker>,
}

pub struct ServiceFuture<T> {
    state: Arc<Mutex<CompletionState<T>>>,
}

impl<T> ServiceFuture<T> {
    fn pair() -> (Self, Completion<T>)
    where
        T: crate::platform::MaybeSend + 'static,
    {
        let state = Arc::new(Mutex::new(CompletionState { result: None, waker: None }));
        let complete = Arc::clone(&state);
        let done: Completion<T> = Box::new(move |result| {
            let waker = {
                let mut guard = complete.lock().unwrap();
                guard.result = Some(result);
                guard.waker.take()
            };
            if let Some(waker) = waker {
                waker.wake();
            }
        });
        (Self { state }, done)
    }
}

impl<T> std::future::Future for ServiceFuture<T> {
    type Output = Result<T, ServiceError>;

    fn poll(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        let mut guard = self.state.lock().unwrap();
        if let Some(result) = guard.result.take() {
            std::task::Poll::Ready(result)
        } else {
            guard.waker = Some(cx.waker().clone());
            std::task::Poll::Pending
        }
    }
}

pub type CommitFuture = ServiceFuture<()>;

#[derive(Clone)]
pub struct FileHandle(Arc<dyn PlatformFile>);

impl FileHandle {
    pub fn new(file: impl PlatformFile) -> Self { Self(Arc::new(file)) }
    pub fn local(path: impl Into<PathBuf>) -> Self { Self::new(LocalFile::new(path.into())) }
    pub fn commit_bytes(&self, bytes: Vec<u8>) -> CommitFuture {
        let (future, done) = ServiceFuture::pair();
        self.0.commit_bytes(bytes, done);
        future
    }
    pub fn read_prefix(&self, max_bytes: usize) -> ServiceFuture<Vec<u8>> {
        let (future, done) = ServiceFuture::pair();
        self.0.read_prefix(max_bytes, done);
        future
    }
    pub fn ensure_readable(&self) -> CommitFuture {
        let (future, done) = ServiceFuture::pair();
        self.0.ensure_readable(done);
        future
    }
    pub fn request_write_access(&self, ask: bool) -> CommitFuture {
        let (future, done) = ServiceFuture::pair();
        self.0.request_write_access(ask, done);
        future
    }
    pub fn current(&self) -> ServiceFuture<FileHandle> {
        let (future, done) = ServiceFuture::pair();
        self.0.current(done);
        future
    }
    pub fn read_range(&self, offset: u64, max_bytes: usize) -> ServiceFuture<Vec<u8>> {
        let (future, done) = ServiceFuture::pair();
        self.0.read_range(offset, max_bytes, done);
        future
    }
    pub fn same_entry(&self, other: &FileHandle) -> ServiceFuture<bool> {
        let (future, done) = ServiceFuture::pair();
        self.0.same_entry(other, done);
        future
    }
}

impl From<PathBuf> for FileHandle {
    fn from(path: PathBuf) -> Self { Self::local(path) }
}

impl Deref for FileHandle {
    type Target = dyn PlatformFile;
    fn deref(&self) -> &Self::Target { &*self.0 }
}

impl PartialEq for FileHandle {
    fn eq(&self, other: &Self) -> bool { self.uri() == other.uri() }
}

impl Eq for FileHandle {}

impl fmt::Debug for FileHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.debug_tuple("FileHandle").field(&self.uri()).finish() }
}

struct LocalFile {
    path: PathBuf,
    uri: String,
    name: String,
}

impl LocalFile {
    fn new(path: PathBuf) -> Self {
        let path = std::path::absolute(&path).unwrap_or(path);
        let text = path.to_string_lossy();
        let uri = if cfg!(windows) { text.into_owned() } else { format!("file://{text}") };
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        Self { path, uri, name }
    }
}

impl PlatformFile for LocalFile {
    fn name(&self) -> &str { &self.name }
    fn uri(&self) -> &str { &self.uri }
    fn local_path(&self) -> Option<&Path> { Some(&self.path) }
    fn byte_len(&self) -> Option<u64> { std::fs::metadata(&self.path).ok().map(|m| m.len()) }
    fn read(&self) -> io::Result<Box<dyn ReadSeek>> { Ok(Box::new(std::fs::File::open(&self.path)?)) }
    fn write(&self) -> io::Result<Box<dyn Write + Send>> { Ok(Box::new(std::fs::File::create(&self.path)?)) }
}

pub const IMAGE_TYPES: [&str; 15] = [
    "image/x-exr", "image/tiff", "image/png", "image/webp", "image/bmp", "image/x-bmp", "image/x-ms-bmp",
    "image/jpeg", "image/gif", "image/heif", "image/heic", "image/avif",
    "image/x-tga", "image/tga", "image/x-targa",
];

pub const SVG_TYPE: &str = "image/svg+xml";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DataKinds(u8);

impl DataKinds {
    pub const TEXT: Self = Self(1);
    pub const PNG: Self = Self(2);
    pub const FILES: Self = Self(4);
    pub const APP: Self = Self(8);
    pub const SVG: Self = Self(16);

    pub const fn empty() -> Self { Self(0) }
    pub const fn is_empty(self) -> bool { self.0 == 0 }
    pub const fn contains(self, other: Self) -> bool { self.0 & other.0 == other.0 }
    pub const fn intersection(self, other: Self) -> Self { Self(self.0 & other.0) }
}

impl BitOr for DataKinds {
    type Output = Self;
    fn bitor(self, other: Self) -> Self { Self(self.0 | other.0) }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppData {
    pub media_type: &'static str,
    pub bytes: Arc<[u8]>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DataPayload {
    pub text: Option<String>,
    pub png: Option<Arc<[u8]>>,
    pub svg: Option<Arc<[u8]>>,
    pub files: Vec<FileHandle>,
    pub app: Option<AppData>,
}

impl DataPayload {
    pub fn text(text: impl Into<String>) -> Self { Self { text: Some(text.into()), ..Self::default() } }

    pub fn kinds(&self) -> DataKinds {
        [
            (self.text.is_some(), DataKinds::TEXT),
            (self.png.is_some(), DataKinds::PNG),
            (self.svg.is_some(), DataKinds::SVG),
            (!self.files.is_empty(), DataKinds::FILES),
            (self.app.is_some(), DataKinds::APP),
        ].into_iter().filter(|(present, _)| *present).fold(DataKinds::empty(), |kinds, (_, kind)| kinds | kind)
    }

    pub fn accepted(self, accept: DataKinds) -> Option<Self> {
        let payload = Self {
            text: self.text.filter(|_| accept.contains(DataKinds::TEXT)),
            png: self.png.filter(|_| accept.contains(DataKinds::PNG)),
            svg: self.svg.filter(|_| accept.contains(DataKinds::SVG)),
            files: if accept.contains(DataKinds::FILES) { self.files } else { Vec::new() },
            app: self.app.filter(|_| accept.contains(DataKinds::APP)),
        };
        (!payload.kinds().is_empty()).then_some(payload)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardSource {
    Clipboard,
    Primary,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropPhase {
    Enter,
    Move,
    Leave,
    Drop,
}

#[derive(Clone, Debug, Default)]
pub struct DropFeedback(Arc<AtomicU8>);

impl DropFeedback {
    pub fn decide(&self, accept: bool) { self.0.store(if accept { 2 } else { 1 }, Ordering::Release); }

    pub fn accepts(&self) -> Option<bool> {
        match self.0.load(Ordering::Acquire) {
            0 => None,
            decided => Some(decided == 2),
        }
    }
}

impl PartialEq for DropFeedback {
    fn eq(&self, other: &Self) -> bool { Arc::ptr_eq(&self.0, &other.0) }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DragSession {
    kinds: DataKinds,
    feedback: DropFeedback,
}

impl DragSession {
    pub fn new(kinds: DataKinds) -> Self { Self { kinds, feedback: DropFeedback::default() } }

    pub fn kinds(&self) -> DataKinds { self.kinds }

    pub fn wanted(&self) -> bool { !self.kinds.is_empty() }

    pub fn accepts(&self) -> bool { self.wanted() && self.feedback.accepts() != Some(false) }

    pub fn input(&self, phase: DropPhase, position_logical: [f32; 2], files: Option<Vec<FileHandle>>, time_ns: u64) -> DropInput {
        let payload = files.map(|files| DataPayload { files, ..DataPayload::default() });
        DropInput { phase, position_logical, kinds: self.kinds, payload, feedback: self.feedback.clone(), time_ns }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DropInput {
    pub phase: DropPhase,
    pub position_logical: [f32; 2],
    pub kinds: DataKinds,
    pub payload: Option<DataPayload>,
    pub feedback: DropFeedback,
    pub time_ns: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SystemSettings {
    pub dark: Option<bool>,
    pub accent: Option<[u8; 3]>,
    pub reduced_motion: bool,
    pub high_contrast: bool,
    pub text_scale: f32,
    pub long_press_ms: Option<u32>,
    pub drag_threshold: Option<u32>,
    pub touch_slop_pt: Option<f32>,
    pub double_tap_ms: Option<u32>,
    pub caret_blink_ms: Option<u32>,
    pub clock_24h: Option<bool>,
    pub window_controls: Option<ctk::WindowControlOrder>,
    pub languages: Vec<String>,
}

impl Default for SystemSettings {
    fn default() -> Self {
        Self {
            dark: None,
            accent: None,
            reduced_motion: false,
            high_contrast: false,
            text_scale: 1.0,
            long_press_ms: None,
            drag_threshold: None,
            touch_slop_pt: None,
            double_tap_ms: None,
            caret_blink_ms: None,
            clock_24h: None,
            window_controls: None,
            languages: Vec::new(),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
type SettingsSubscriber = Arc<dyn Fn() + Send + Sync>;
#[cfg(target_arch = "wasm32")]
type SettingsSubscriber = Arc<dyn Fn()>;

pub struct SystemSettingsSource {
    current: ArcSwap<SystemSettings>,
    subscribers: Mutex<Vec<SettingsSubscriber>>,
}

impl Default for SystemSettingsSource {
    fn default() -> Self { Self::new(SystemSettings::default()) }
}

impl SystemSettingsSource {
    pub fn new(initial: SystemSettings) -> Self {
        Self { current: ArcSwap::from_pointee(initial), subscribers: Mutex::default() }
    }

    pub fn current(&self) -> Arc<SystemSettings> { self.current.load_full() }

    pub fn publish(&self, next: SystemSettings) {
        if *self.current.load_full() == next { return; }
        self.current.store(Arc::new(next));
        let subscribers = self.subscribers.lock().unwrap().clone();
        for changed in subscribers { changed(); }
    }

    pub fn subscribe(&self, changed: SettingsSubscriber) { self.subscribers.lock().unwrap().push(changed); }
}

#[derive(Default)]
pub struct UnsupportedServices {
    settings: SystemSettingsSource,
}

impl UnsupportedServices {
    pub fn with_languages(languages: Vec<String>) -> Self {
        Self { settings: SystemSettingsSource::new(SystemSettings { languages, ..SystemSettings::default() }) }
    }
}

impl PlatformServices for UnsupportedServices {
    fn choose_files(&self, _request: FileChooserRequest, done: Completion<FileChoice>) -> Pending {
        complete_on_worker(done, || Err(ServiceError::Unsupported));
        Pending::done()
    }

    fn clipboard_kinds(&self, _source: ClipboardSource) -> DataKinds { DataKinds::empty() }

    fn read_clipboard(&self, _source: ClipboardSource, _accept: DataKinds, done: Completion<Option<DataPayload>>) -> Pending {
        complete_on_worker(done, || Err(ServiceError::Unsupported));
        Pending::done()
    }

    fn write_clipboard(&self, _source: ClipboardSource, _payload: DataPayload, done: Completion<()>) {
        complete_on_worker(done, || Err(ServiceError::Unsupported));
    }

    fn system_settings(&self) -> &SystemSettingsSource { &self.settings }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_files_keep_the_saved_location_format() {
        let file = FileHandle::local("drawings/Saved drawing.capy");
        let absolute = std::env::current_dir().unwrap().join("drawings/Saved drawing.capy");
        let text = absolute.to_str().unwrap();
        assert_eq!(file.uri(), if cfg!(windows) { text.to_owned() } else { format!("file://{text}") });
        assert_eq!((file.name(), file.local_path()), ("Saved drawing.capy", Some(absolute.as_path())));
        assert_eq!(file, FileHandle::local(absolute));
    }

    #[test]
    fn payloads_keep_only_accepted_kinds() {
        let payload = DataPayload { png: Some(Arc::from(&b"png"[..])), ..DataPayload::text("caption") };
        assert_eq!(payload.kinds(), DataKinds::TEXT | DataKinds::PNG);
        assert_eq!(payload.clone().accepted(DataKinds::TEXT | DataKinds::FILES), Some(DataPayload::text("caption")));
        assert_eq!(payload.accepted(DataKinds::FILES), None);
    }

    #[test]
    fn commit_bytes_future_waits_for_async_completion() {
        type PendingCommit = Arc<Mutex<Option<(Vec<u8>, Completion<()>)>>>;
        struct DeferredFile {
            pending: PendingCommit,
        }
        impl PlatformFile for DeferredFile {
            fn name(&self) -> &str { "Deferred.capy" }
            fn uri(&self) -> &str { "web-file:1/Deferred.capy" }
            fn local_path(&self) -> Option<&Path> { None }
            fn read(&self) -> io::Result<Box<dyn ReadSeek>> { Err(io::Error::other("unused")) }
            fn write(&self) -> io::Result<Box<dyn Write + Send>> { Err(io::Error::other("unused")) }
            fn commit_bytes(&self, bytes: Vec<u8>, done: Completion<()>) {
                *self.pending.lock().unwrap() = Some((bytes, done));
            }
        }
        let pending = Arc::new(Mutex::new(None));
        let handle = FileHandle::new(DeferredFile { pending: Arc::clone(&pending) });
        let mut fut = handle.commit_bytes(b"payload".to_vec());
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);
        assert!(std::future::Future::poll(std::pin::Pin::new(&mut fut), &mut cx).is_pending());
        let (written, done) = pending.lock().unwrap().take().unwrap();
        assert_eq!(written, b"payload");
        done(Ok(()));
        assert_eq!(
            std::future::Future::poll(std::pin::Pin::new(&mut fut), &mut cx),
            std::task::Poll::Ready(Ok(()))
        );
    }

    #[test]
    fn default_persisted_folder_labels_drive_and_filesystem_roots() {
        struct RawLocalFile {
            path: PathBuf,
            uri: String,
        }
        impl PlatformFile for RawLocalFile {
            fn name(&self) -> &str { "" }
            fn uri(&self) -> &str { &self.uri }
            fn local_path(&self) -> Option<&Path> { Some(&self.path) }
            fn read(&self) -> io::Result<Box<dyn ReadSeek>> { Err(io::Error::other("unused")) }
            fn write(&self) -> io::Result<Box<dyn Write + Send>> { Err(io::Error::other("unused")) }
        }
        let drive = FileHandle::new(RawLocalFile { path: PathBuf::from(r"E:\"), uri: r"E:\".into() });
        let persisted_drive = default_persisted_folder(&drive);
        assert_eq!(persisted_drive.label, "E:");
        assert_eq!(persisted_drive.place, None);
        assert_eq!(persisted_drive.token, r"E:\");

        let unc = FileHandle::new(RawLocalFile {
            path: PathBuf::from(r"\\server\share\"),
            uri: r"\\server\share\".into(),
        });
        assert_eq!(default_persisted_folder(&unc).label, r"\\server\share");

        let root = FileHandle::new(RawLocalFile { path: PathBuf::from("/"), uri: "file:///".into() });
        let persisted_root = default_persisted_folder(&root);
        assert_eq!(persisted_root.label, "/");
        assert_eq!(persisted_root.place, None);

        let folder = FileHandle::new(RawLocalFile {
            path: PathBuf::from("/home/painter/Projects/Comics"),
            uri: "file:///home/painter/Projects/Comics".into(),
        });
        let persisted_folder = default_persisted_folder(&folder);
        assert_eq!(persisted_folder.label, "Comics");
        assert_eq!(persisted_folder.place.as_deref(), Some("Projects"));
    }
}
