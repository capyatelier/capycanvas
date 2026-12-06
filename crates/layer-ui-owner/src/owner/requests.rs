use super::{DrawingTabStore, OwnerSender};
use crate::{HostServices, OwnerMsg, worker::SerialWorker};
use ctk_runtime::platform::ShellHandle;
use layer_render::CanvasRenderer;
use layer_ui::{DestinationExpectation, DestinationFingerprint, DocumentLocation, DocumentRequest, HostRequestKind, Localizer, UiAction, UiChange, UiSession};
use std::{collections::HashMap, path::{Path, PathBuf}, sync::{Arc, atomic::{AtomicBool, Ordering}}};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct RequestId {
    tab: u64,
    drawing: u64,
    request: u32,
}

enum ResultKind {
    Action(Result<(), String>),
    Chosen(Result<Option<SaveDestination>, String>),
    Stopped,
    Saved(Result<(DocumentLocation, DestinationFingerprint), String>),
}

pub(super) struct SaveDestination {
    location: DocumentLocation,
    path: PathBuf,
    expectation: Option<DestinationExpectation>,
}

impl SaveDestination {
    pub(super) fn existing(expected: DestinationExpectation) -> Self {
        let location = expected.location.clone();
        let path = PathBuf::from(location.uri.strip_prefix("file://").unwrap_or(&location.uri));
        Self { location, path, expectation: Some(expected) }
    }

    fn choose(services: &dyn HostServices, request: &str, name: &str, expected: Option<DestinationExpectation>,
        localization: &Localizer,
    ) -> Result<Option<Self>, String> {
        if let Some(expected) = expected {
            let existing = Self::existing(expected);
            if existing.path.is_absolute() && existing.expectation.as_ref().is_some_and(|e| e.can_reuse_path(&existing.path)) {
                return Ok(Some(existing));
            }
        }
        services.choose_save_file(request, name)?.map(|path| {
            let location = native_location(&path, localization)?;
            Ok(Self { location, path, expectation: None })
        }).transpose()
    }
}

pub struct HostCompletion {
    id: RequestId,
    result: ResultKind,
}

type OpenedDrawing = (layer_core::Document, Option<DocumentLocation>, Option<DestinationFingerprint>);
type OpenReply = std::sync::mpsc::Sender<Result<[u32; 2], String>>;

pub struct OpenedPath {
    pub(super) result: Result<OpenedDrawing, String>,
    pub(super) reply: OpenReply,
}

pub(super) struct HostRequests {
    worker: SerialWorker,
    owner: OwnerSender,
    running: HashMap<RequestId, Arc<AtomicBool>>,
    opening: usize,
}

impl HostRequests {
    pub(super) fn new(owner: OwnerSender) -> Result<Self, String> {
        Ok(Self { worker: SerialWorker::new("capy-file-requests")?, owner, running: HashMap::new(), opening: 0 })
    }

    pub(super) fn busy(&self) -> bool { self.opening > 0 || !self.running.is_empty() }

    pub(super) fn open_finished(&mut self) { self.opening -= 1; }

    pub(super) fn open_path(&mut self, path: PathBuf, policy: layer_ui::PhotoOpenPolicy, localization: Arc<Localizer>,
        services: Arc<dyn HostServices>, reply: OpenReply,
    ) {
        let owner = self.owner.clone();
        let completed = reply.clone();
        if !self.worker.submit(move || {
            let result = if is_capy_package(&path) {
                open_capy_package(&path, policy, &localization)
            } else {
                services.import_photo(&path, policy, &localization).map(|(drawing, location)| (drawing, location, None))
            };
            owner.send(OwnerMsg::OpenedPath(Box::new(OpenedPath { result, reply: completed })));
        }) {
            let _ = reply.send(Err("File worker stopped".into()));
        } else { self.opening += 1; }
    }

    fn submit(&self, id: RequestId, job: impl FnOnce() -> ResultKind + Send + 'static) {
        let owner = self.owner.clone();
        if !self.worker.submit(move || owner.send(OwnerMsg::HostCompleted(HostCompletion { id, result: job() }))) {
            self.owner.send(OwnerMsg::HostCompleted(HostCompletion {
                id, result: ResultKind::Stopped,
            }));
        }
    }

    pub(super) fn dispatch(
        &mut self, tab: u64, session: &mut UiSession<layer_canvas_host::render_thread::RenderWorker>,
        shell: &dyn ShellHandle, services: &Arc<dyn HostServices>,
    ) -> Result<u32, String> {
        let regions = super::service_fullscreen_requests(session, shell)?;
        for req in &session.state().requests {
            let id = RequestId { tab, drawing: session.engine().document().owner, request: req.id };
            if self.running.contains_key(&id) { continue; }
            match &req.kind {
                HostRequestKind::SaveSettings { settings } => {
                    let settings = settings.clone();
                    let services = services.clone();
                    self.submit(id, move || ResultKind::Action(services.settings_path().and_then(|path| match path {
                        Some(path) => serde_json::to_vec_pretty(&settings).map_err(|e| e.to_string())
                            .and_then(|bytes| layer_core::package::session_store::atomic_replace(&path, &bytes)),
                        None => Ok(()),
                    })));
                }
                HostRequestKind::Document { request: request @ DocumentRequest::Save { location, name } } => {
                    let expectation = session.save_destination_expectation().filter(|e| Some(&e.location) == location.as_ref());
                    let (title, name) = (request.title(session.localization()), name.clone());
                    let services = services.clone();
                    let localization = session.localization().clone();
                    self.submit(id, move || ResultKind::Chosen(SaveDestination::choose(
                        services.as_ref(), &title, &name, expectation, &localization,
                    )));
                }
                _ => continue,
            }
            self.running.insert(id, Arc::default());
        }
        Ok(regions)
    }

    pub(super) fn cancel(&self, tab: u64, drawing: u64, request: u32) -> bool {
        self.running.get(&RequestId { tab, drawing, request }).inspect(|job| job.store(true, Ordering::Relaxed)).is_some()
    }

    fn save(&self, session: &mut UiSession<layer_canvas_host::render_thread::RenderWorker>, id: RequestId, destination: SaveDestination, job: Arc<AtomicBool>) {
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

    pub(super) fn complete(
        &mut self, tabs: &mut DrawingTabStore<layer_canvas_host::render_thread::RenderWorker>,
        active: &mut UiSession<layer_canvas_host::render_thread::RenderWorker>, completion: HostCompletion,
    ) -> Result<Option<UiChange>, String> {
        let id = completion.id;
        let Some(job) = self.running.remove(&id) else { return Ok(None) };
        let selected = id.tab == tabs.selected();
        let session = if selected { active } else {
            let Some(session) = tabs.entries.get_mut(&id.tab).and_then(|tab| tab.parked.as_deref_mut()) else { return Ok(None) };
            session
        };
        if session.engine().document().owner != id.drawing || !session.state().requests.iter().any(|req| req.id == id.request) {
            return Ok(None);
        }
        let result = match completion.result {
            ResultKind::Chosen(Ok(Some(destination))) if !job.load(Ordering::Relaxed) => {
                self.running.insert(id, job.clone());
                self.save(session, id, destination, job);
                return Ok(None);
            }
            ResultKind::Chosen(result) => session.complete_document_request(id.request, result.map(|_| false)),
            ResultKind::Saved(result) => finish_save(session, id.request, result, &job),
            ResultKind::Stopped if session.document_request(id.request).is_ok() =>
                session.complete_document_request(id.request, Err("File worker stopped".into())),
            ResultKind::Stopped => session.dispatch(UiAction::CompleteRequest { id: id.request, error: Some("File worker stopped".into()) }),
            ResultKind::Action(result) => session.dispatch(UiAction::CompleteRequest { id: id.request, error: result.err() }),
        }?;
        Ok(selected.then_some(result))
    }
}

fn native_location(path: &Path, localization: &Localizer) -> Result<DocumentLocation, String> {
    let error = || layer_ui::DocumentHostError::ChooseDeviceFile.message(localization);
    let absolute = std::path::absolute(path).map_err(|e| e.to_string())?;
    let path = absolute.to_str().ok_or_else(error)?;
    let name = absolute.file_name().and_then(|s| s.to_str()).ok_or_else(error)?.to_owned();
    let uri = if cfg!(windows) { path.to_owned() } else { format!("file://{path}") };
    Ok(DocumentLocation { uri, name })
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

pub(super) fn is_capy_package(path: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut header = [0u8; 4];
    use std::io::Read;
    file.read_exact(&mut header).is_ok() && &header == b"PK\x03\x04"
}

pub(super) fn open_capy_package(
    path: &Path,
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
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Drawing.capy".into());
    let cancelled = AtomicBool::new(false);
    let outcome = layer_ui::read_import_with_decoder(
        file,
        layer_ui::ImportIntent::Open,
        policy,
        layer_ui::photo_name(&file_name, localization),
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
    let location = imported.source.adoption_location(Some(native_location(path, localization)?));
    Ok((imported.project, location, fingerprint))
}
