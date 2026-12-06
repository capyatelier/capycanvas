use super::{DrawingTabStore, OwnerSender};
use crate::{HostServices, OwnerMsg, worker::SerialWorker};
use ctk_runtime::platform::ShellHandle;
use ctk_runtime::services::{FileChoice, FileChooserMode, FileChooserRequest, FileFilter, FileHandle, PlatformServices, ServiceError};
use layer_render::CanvasRenderer;
use layer_ui::{DestinationExpectation, DestinationFingerprint, DocumentLocation, DocumentRequest, HostRequestKind, Localizer, NewDrawingAction,
    PhotoOpenPolicy, ScreenInfo, UiAction, UiChange, UiSession, snapshot::RequestProgress};
use std::{collections::{HashMap, HashSet}, path::{Path, PathBuf}, sync::{Arc, atomic::{AtomicBool, Ordering}}};

mod clipboard;

type Session = UiSession<layer_canvas_host::render_thread::RenderWorker>;
type Tabs = DrawingTabStore<layer_canvas_host::render_thread::RenderWorker>;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct RequestId {
    tab: u64,
    drawing: u64,
    request: u32,
}

enum ResultKind {
    Action(Result<(), String>),
    Reused(Option<SaveDestination>, FileChooserRequest),
    Picked(Result<FileChoice, ServiceError>),
    Stopped,
    Saved(Result<(DocumentLocation, DestinationFingerprint), String>),
    Clip(clipboard::ClipResult),
    Dropped(Vec<FileHandle>, Option<layer_core::Point>),
}

pub(super) struct SaveDestination {
    location: DocumentLocation,
    path: PathBuf,
    expectation: Option<DestinationExpectation>,
}

impl SaveDestination {
    pub(super) fn existing(expected: DestinationExpectation) -> Self {
        let location = expected.location.clone();
        let path = location_path(&location);
        Self { location, path, expectation: Some(expected) }
    }

    fn reusable(expected: DestinationExpectation) -> Option<Self> {
        let existing = Self::existing(expected);
        (existing.path.is_absolute() && existing.expectation.as_ref().is_some_and(|e| e.can_reuse_path(&existing.path)))
            .then_some(existing)
    }

    fn chosen(file: &FileHandle, localization: &Localizer) -> Result<Self, String> {
        let location = native_location(file, localization)?;
        Ok(Self { location, path: file.local_path().map(Path::to_path_buf).unwrap_or_default(), expectation: None })
    }
}

fn location_path(location: &DocumentLocation) -> PathBuf {
    PathBuf::from(location.uri.strip_prefix("file://").unwrap_or(&location.uri))
}

fn document_chooser(request: &DocumentRequest, session: &Session) -> FileChooserRequest {
    let localization = session.localization();
    let (name, extensions) = request.file_types(localization);
    FileChooserRequest {
        mode: match request {
            DocumentRequest::Save { name, .. } => FileChooserMode::Save { name: name.clone() },
            _ => FileChooserMode::Open { multiple: matches!(request, DocumentRequest::Open) },
        },
        title: request.title(localization),
        accept_label: request.accept_label(localization),
        filters: vec![FileFilter { name, extensions }],
        folder: session.state().document_file.location.as_ref()
            .and_then(|location| location_path(location).parent().map(Path::to_path_buf))
            .filter(|folder| folder.is_absolute()).map(FileHandle::local),
    }
}

pub struct HostCompletion {
    id: RequestId,
    result: ResultKind,
}

type OpenedDrawing = (layer_core::Document, Option<DocumentLocation>, Option<DestinationFingerprint>);
type OpenReply = std::sync::mpsc::Sender<Result<[u32; 2], String>>;

#[derive(Clone)]
pub(super) struct OpenBatch {
    id: RequestId,
    rest: std::vec::IntoIter<FileHandle>,
    error: Option<String>,
    name: Option<String>,
}

impl OpenBatch {
    fn single(id: RequestId) -> Self { Self { id, rest: Vec::new().into_iter(), error: None, name: None } }
}

#[derive(Clone)]
pub(super) enum OpenOrigin {
    External(OpenReply),
    Request(OpenBatch),
}

impl OpenOrigin {
    pub(super) fn drawing_name(&self) -> Option<&str> {
        match self { Self::Request(batch) => batch.name.as_deref(), Self::External(_) => None }
    }
}

pub struct OpenedPath {
    pub(super) result: Result<OpenedDrawing, String>,
    pub(super) origin: OpenOrigin,
}

impl OpenedPath {
    pub(super) fn admitted(&self, tab: u64, active: &Session) -> bool {
        !active.state().document_file.busy || matches!(&self.origin, OpenOrigin::Request(batch)
            if batch.id.tab == tab && batch.id.drawing == active.engine().document().owner)
    }
}

fn requester<'a>(tabs: &'a mut Tabs, active: &'a mut Session, id: RequestId) -> Option<(&'a mut Session, bool)> {
    let selected = id.tab == tabs.selected();
    let session = if selected { active } else { tabs.entries.get_mut(&id.tab)?.parked.as_deref_mut()? };
    (session.engine().document().owner == id.drawing && session.state().requests.iter().any(|req| req.id == id.request))
        .then_some((session, selected))
}

pub(super) struct HostRequests {
    worker: SerialWorker,
    owner: OwnerSender,
    services: Arc<dyn HostServices>,
    platform: Arc<dyn PlatformServices>,
    running: HashMap<RequestId, Arc<AtomicBool>>,
    progress: HashMap<RequestId, Arc<RequestProgress>>,
    dialogs: HashSet<RequestId>,
    next_job: u64,
    drops: HashMap<RequestId, (Vec<FileHandle>, Option<layer_core::Point>)>,
    opening: usize,
}

impl HostRequests {
    pub(super) fn new(owner: OwnerSender, services: Arc<dyn HostServices>, platform: Arc<dyn PlatformServices>) -> Result<Self, String> {
        Ok(Self { worker: SerialWorker::new("capy-file-requests")?, owner, services, platform, running: HashMap::new(),
            progress: HashMap::new(), dialogs: HashSet::new(), next_job: 0, drops: HashMap::new(), opening: 0 })
    }

    pub(super) fn dropped(&mut self, tab: u64, drawing: u64, request: u32, files: Vec<FileHandle>, center: Option<layer_core::Point>) {
        self.drops.insert(RequestId { tab, drawing, request }, (files, center));
    }

    pub(super) fn progress(&self, tab: u64) -> Option<Arc<RequestProgress>> {
        self.progress.iter().find(|(id, _)| id.tab == tab).map(|(_, job)| job.clone())
    }

    fn track(&mut self, id: RequestId, session: &Session) {
        let Ok(request) = session.document_request(id.request) else { return };
        self.next_job += 1;
        self.progress.insert(id, Arc::new(RequestProgress { job: self.next_job, title: request.progress_title(session.localization()), cancellable: true }));
    }

    fn retire(&mut self, id: &RequestId) -> Option<Arc<AtomicBool>> {
        self.progress.remove(id);
        self.running.remove(id)
    }

    pub(super) fn busy(&self) -> bool { self.opening > 0 || !self.running.is_empty() }

    pub(super) fn open_path(&mut self, path: PathBuf, policy: PhotoOpenPolicy, localization: Arc<Localizer>, reply: OpenReply) {
        self.open(FileHandle::local(path), policy, localization, OpenOrigin::External(reply));
    }

    fn open(&mut self, file: FileHandle, policy: PhotoOpenPolicy, localization: Arc<Localizer>, origin: OpenOrigin) {
        self.load(origin, move |services| if is_capy_package(&file) {
            open_capy_package(&file, policy, &localization)
        } else {
            services.import_photo(&file, policy, &localization).map(|(drawing, location)| (drawing, location, None))
        });
    }

    fn load(&mut self, origin: OpenOrigin, job: impl FnOnce(&dyn HostServices) -> Result<OpenedDrawing, String> + Send + 'static) {
        let (owner, services, fallback) = (self.owner.clone(), self.services.clone(), origin.clone());
        self.opening += 1;
        if !self.worker.submit(move || {
            let result = job(services.as_ref());
            owner.send(OwnerMsg::OpenedPath(Box::new(OpenedPath { result, origin })));
        }) {
            self.owner.send(OwnerMsg::OpenedPath(Box::new(OpenedPath { result: Err("File worker stopped".into()), origin: fallback })));
        }
    }

    pub(super) fn opened(&mut self, tabs: &mut Tabs, active: &mut Session, origin: OpenOrigin, result: Result<[u32; 2], String>,
    ) -> Result<Option<UiChange>, String> {
        self.opening -= 1;
        let mut batch = match origin {
            OpenOrigin::External(reply) => {
                let _ = reply.send(result);
                return Ok(None);
            }
            OpenOrigin::Request(batch) => batch,
        };
        if let Err(error) = result { batch.error.get_or_insert(error); }
        let cancelled = self.running.get(&batch.id).is_some_and(|job| job.load(Ordering::Relaxed));
        if !cancelled && let Some(file) = batch.rest.next() {
            self.open(file, active.state().settings.photo_open, active.localization().clone(), OpenOrigin::Request(batch));
            return Ok(None);
        }
        self.retire(&batch.id);
        let shown = match requester(tabs, active, batch.id) {
            Some((session, selected)) => {
                let change = session.complete_document_request(batch.id.request, batch.error.clone().map_or(Ok(!cancelled), Err))?;
                selected.then_some(change)
            }
            None => None,
        };
        match (shown, batch.error) {
            (None, Some(error)) => Err(error),
            (shown, _) => Ok(shown),
        }
    }

    fn choose(&self, id: RequestId, chooser: FileChooserRequest) {
        let owner = self.owner.clone();
        let _ = self.platform.choose_files(chooser, Box::new(move |result| {
            owner.send(OwnerMsg::HostCompleted(HostCompletion { id, result: ResultKind::Picked(result) }));
        }));
    }

    fn submit(&self, id: RequestId, job: impl FnOnce() -> ResultKind + Send + 'static) {
        let owner = self.owner.clone();
        if !self.worker.submit(move || owner.send(OwnerMsg::HostCompleted(HostCompletion { id, result: job() }))) {
            self.owner.send(OwnerMsg::HostCompleted(HostCompletion {
                id, result: ResultKind::Stopped,
            }));
        }
    }

    pub(super) fn dispatch(&mut self, tab: u64, session: &mut Session, shell: &dyn ShellHandle, screen: Option<ScreenInfo>, untitled: u64,
    ) -> Result<u32, String> {
        let mut regions = super::service_fullscreen_requests(session, shell)?;
        let drawing = session.engine().document().owner;
        let (mut new, mut copies) = (Vec::new(), Vec::new());
        for req in &session.state().requests {
            let id = RequestId { tab, drawing, request: req.id };
            if self.running.contains_key(&id) { continue; }
            let services = self.services.clone();
            match &req.kind {
                HostRequestKind::SaveSettings { settings } => {
                    let settings = settings.clone();
                    self.submit(id, move || ResultKind::Action(services.settings_path()
                        .and_then(|path| path.map_or(Ok(()), |path| write_settings(&path, &settings)))));
                }
                HostRequestKind::Document { request: request @ DocumentRequest::Save { location, .. } } => {
                    let chooser = document_chooser(request, session);
                    match session.save_destination_expectation().filter(|e| Some(&e.location) == location.as_ref()) {
                        Some(expected) => self.submit(id, move || ResultKind::Reused(SaveDestination::reusable(expected), chooser)),
                        None => self.choose(id, chooser),
                    }
                }
                HostRequestKind::Document { request: request @ (DocumentRequest::Open | DocumentRequest::Place) } => match self.drops.remove(&id) {
                    Some((files, center)) => self.owner.send(OwnerMsg::HostCompleted(HostCompletion { id, result: ResultKind::Dropped(files, center) })),
                    None if matches!(request, DocumentRequest::Open) => self.choose(id, document_chooser(request, session)),
                    None => continue,
                },
                HostRequestKind::Document { request: DocumentRequest::New } => {
                    new.push(id);
                    continue;
                }
                HostRequestKind::Document { request: DocumentRequest::Copy { .. } } => copies.push(id),
                HostRequestKind::Document { request: DocumentRequest::Paste { .. } } => self.read_clipboard(id),
                _ => continue,
            }
            self.running.insert(id, Arc::default());
        }
        self.dialogs.retain(|id| id.tab != tab || id.drawing != drawing || new.contains(id));
        for id in new {
            if self.dialogs.insert(id) {
                regions |= session.dispatch(UiAction::NewDrawing { action: NewDrawingAction::Open { screen, untitled } })?.regions;
            } else if session.new_drawing_view().is_none() {
                self.dialogs.remove(&id);
                regions |= self.create(id, session)?;
            }
        }
        for id in copies { self.copy(session, id); }
        Ok(regions)
    }

    fn create(&mut self, id: RequestId, session: &mut Session) -> Result<u32, String> {
        let Some(order) = session.new_drawing_order().cloned() else { return Ok(session.complete_document_request(id.request, Ok(false))?.regions) };
        let localization = session.localization().clone();
        self.running.insert(id, Arc::default());
        let batch = OpenBatch { id, rest: Vec::new().into_iter(), error: None, name: Some(order.name.clone()) };
        self.load(OpenOrigin::Request(batch), move |_| order.project(order.paper.fallback(), &localization).map(|drawing| (drawing, None, None)));
        Ok(0)
    }

    pub(super) fn cancel(&self, job: u64) -> bool {
        self.progress.iter().find(|(_, progress)| progress.job == job)
            .and_then(|(id, _)| self.running.get(id)).inspect(|flag| flag.store(true, Ordering::Relaxed)).is_some()
    }

    fn save(&self, session: &mut Session, id: RequestId, destination: SaveDestination, job: Arc<AtomicBool>) {
        let capture = CapturedSave::new(session, id.request, destination).and_then(|save| {
            let renderer = session.engine().backend();
            Ok((save, renderer.capture_context()?, renderer.snapshot_gpu().ok()))
        });
        self.submit(id, move || ResultKind::Saved(capture.and_then(|(save, context, gpu)| {
            save.write(&job, |capture, cancelled| {
                context.install(capture)?;
                Ok(gpu.and_then(|gpu| gpu.package_preview(capture, cancelled)))
            })
        })));
    }

    pub(super) fn complete(&mut self, tabs: &mut Tabs, active: &mut Session, completion: HostCompletion,
    ) -> Result<Option<UiChange>, String> {
        let id = completion.id;
        let Some(job) = self.retire(&id) else { return Ok(None) };
        let Some((session, selected)) = requester(tabs, active, id) else { return Ok(None) };
        let cancelled = job.load(Ordering::Relaxed);
        let saving = matches!(session.document_request(id.request), Ok(DocumentRequest::Save { .. }));
        let placing = matches!(session.document_request(id.request), Ok(DocumentRequest::Place));
        let result = match completion.result {
            ResultKind::Reused(Some(destination), _) if !cancelled => {
                self.running.insert(id, job.clone());
                self.track(id, session);
                self.save(session, id, destination, job);
                return Ok(None);
            }
            ResultKind::Reused(None, chooser) if !cancelled => {
                self.running.insert(id, job);
                self.choose(id, chooser);
                return Ok(None);
            }
            ResultKind::Reused(..) => session.complete_document_request(id.request, Ok(false)),
            ResultKind::Picked(Ok(choice)) if saving && !cancelled => match choice.first() {
                Some(file) => match SaveDestination::chosen(&file, session.localization()) {
                    Ok(destination) => {
                        self.running.insert(id, job.clone());
                        self.track(id, session);
                        self.save(session, id, destination, job);
                        return Ok(None);
                    }
                    Err(error) => session.complete_document_request(id.request, Err(error)),
                },
                None => session.complete_document_request(id.request, Ok(false)),
            },
            ResultKind::Dropped(files, center) if placing && !cancelled => match session.image_placement_context(center, None) {
                Ok(context) => {
                    self.running.insert(id, job);
                    self.import_images(id, files.into_iter().map(clipboard::ImageSource::File).collect(), session, context);
                    return Ok(None);
                }
                Err(error) => session.complete_document_request(id.request, Err(error)),
            },
            ResultKind::Picked(Ok(FileChoice::Selected(files))) | ResultKind::Dropped(files, _) if !cancelled => {
                let mut rest = files.into_iter();
                match rest.next() {
                    Some(file) => {
                        self.running.insert(id, job);
                        self.track(id, session);
                        let (policy, localization) = (session.state().settings.photo_open, session.localization().clone());
                        self.open(file, policy, localization, OpenOrigin::Request(OpenBatch { id, rest, error: None, name: None }));
                        return Ok(None);
                    }
                    None => session.complete_document_request(id.request, Ok(false)),
                }
            }
            ResultKind::Picked(result) => session.complete_document_request(id.request, result.map(|_| false).map_err(String::from)),
            ResultKind::Saved(result) => finish_save(session, id.request, result, &job),
            ResultKind::Clip(result) => match self.finish_clip(session, id, result, job) {
                Some(outcome) => session.complete_document_request(id.request, outcome),
                None => return Ok(None),
            },
            ResultKind::Stopped if session.document_request(id.request).is_ok() =>
                session.complete_document_request(id.request, Err("File worker stopped".into())),
            ResultKind::Dropped(..) => session.complete_document_request(id.request, Ok(false)),
            ResultKind::Stopped => session.dispatch(UiAction::CompleteRequest { id: id.request, error: Some("File worker stopped".into()) }),
            ResultKind::Action(result) => session.dispatch(UiAction::CompleteRequest { id: id.request, error: result.err() }),
        }?;
        Ok(selected.then_some(result))
    }
}

pub(super) fn write_settings(path: &Path, settings: &layer_ui::Settings) -> Result<(), String> {
    serde_json::to_vec_pretty(settings).map_err(|e| e.to_string())
        .and_then(|bytes| layer_core::package::session_store::atomic_replace(path, &bytes))
}

fn native_location(file: &FileHandle, localization: &Localizer) -> Result<DocumentLocation, String> {
    let path = file.local_path().filter(|path| path.to_str().is_some() && path.file_name().and_then(|name| name.to_str()).is_some());
    path.map(|_| DocumentLocation { uri: file.uri().to_owned(), name: file.name().to_owned() })
        .ok_or_else(|| layer_ui::DocumentHostError::ChooseDeviceFile.message(localization))
}

pub(super) struct CapturedSave {
    project: layer_core::ArtworkCapture,
    path: PathBuf,
    location: DocumentLocation,
    expectation: Option<DestinationExpectation>,
    localization: Arc<Localizer>,
}

impl CapturedSave {
    pub(super) fn new<R: CanvasRenderer>(session: &mut UiSession<R>, id: u32, destination: SaveDestination) -> Result<Self, String> {
        let SaveDestination { location, expectation, path } = destination;
        let project = session.capture_project_save(id, location.clone())?;
        Ok(Self { project, path, location, expectation, localization: session.localization().clone() })
    }

    pub(super) fn write(mut self, cancelled: &AtomicBool, prepare: impl FnOnce(&mut layer_core::ArtworkCapture, &AtomicBool)
        -> Result<Option<layer_core::package::codec::CapturedPreview>, String>,
    ) -> Result<(DocumentLocation, DestinationFingerprint), String> {
        let path = &self.path;
        if !path.is_absolute() { return Err(self.localization.text(layer_ui::MessageId::COMMON_ACTION_FAILED).to_string()); }
        let preview = prepare(&mut self.project, cancelled)?;
        let package = layer_core::package::codec::PreparedPackage::prepare(&self.project, preview, cancelled)?;
        let mut fingerprint = None;
        layer_core::package::session_store::atomic_publish(path, |file| {
            let mut writer = layer_ui::FingerprintWriter::new(file);
            package.write(&mut writer, cancelled)?;
            fingerprint = Some(writer.finish());
            Ok(())
        }, || {
            if cancelled.load(Ordering::Relaxed) { return Err(self.localization.text(layer_ui::MessageId::COMMON_CANCEL).to_string()); }
            if let Some(expected) = &self.expectation {
                let observed = DestinationFingerprint::observe_path(path, expected.fingerprint.as_ref());
                if !expected.matches(observed.as_ref()) {
                    return Err(layer_ui::DocumentDeliveryMessage::DestinationChanged.message(&self.localization).to_string());
                }
            }
            Ok(())
        })?;
        Ok((self.location, fingerprint.ok_or("Missing saved package fingerprint")?))
    }
}

pub(super) fn finish_save<R: CanvasRenderer>(session: &mut UiSession<R>, id: u32,
    result: Result<(DocumentLocation, DestinationFingerprint), String>, cancelled: &AtomicBool,
) -> Result<UiChange, String> {
    match result {
        Ok((location, fingerprint)) => {
            let change = session.complete_document_request(id, Ok(true))?;
            session.record_destination_fingerprint(&location, fingerprint)?;
            Ok(change)
        }
        Err(_) if cancelled.load(Ordering::Relaxed) => session.complete_document_request(id, Ok(false)),
        Err(error) => session.complete_document_request(id, Err(error)),
    }
}

pub(super) fn is_capy_package(file: &FileHandle) -> bool {
    let Ok(mut reader) = file.read() else {
        return false;
    };
    let mut header = [0u8; 4];
    use std::io::Read;
    reader.read_exact(&mut header).is_ok() && &header == b"PK\x03\x04"
}

pub(super) fn open_capy_package(
    file: &FileHandle,
    policy: layer_ui::PhotoOpenPolicy,
    localization: &Localizer,
) -> Result<
    (
        layer_core::Document,
        Option<DocumentLocation>,
        Option<layer_ui::DestinationFingerprint>,
    ),
    String,
> {
    let reader = file.read().map_err(|e| e.to_string())?;
    let file_name = if file.name().is_empty() { "Drawing.capy" } else { file.name() };
    let cancelled = AtomicBool::new(false);
    let outcome = layer_ui::read_import_with_decoder(
        reader,
        layer_ui::ImportIntent::Open,
        policy,
        layer_ui::photo_name(file_name, localization),
        Default::default(),
        layer_ui::photo_decode_limits(),
        &cancelled,
        |_, _, _| Err("Unexpected photo decode for package".into()),
    )?;
    let imported = match outcome {
        layer_ui::ImportOutcome::Editable(imported) => imported,
        layer_ui::ImportOutcome::Package(outcome) => {
            return Err(layer_ui::PackageView::new(outcome)?.reason().to_owned());
        }
    };
    let fingerprint = imported.destination_fingerprint(&cancelled)?;
    let location = imported.source.adoption_location(Some(native_location(file, localization)?));
    Ok((imported.project, location, fingerprint))
}
