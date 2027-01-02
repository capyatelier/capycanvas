use super::{DrawingTabStore, OwnerSender};
use crate::{HostServices, OwnerMsg};
use ctk_runtime::platform::{JobLane, LoopHost, MaybeSend, Outcome, ShellHandle, TurnYielder, WorkerLane};
use ctk_runtime::services::{FileChoice, FileChooserMode, FileChooserRequest, FileFilter, FileHandle, PlatformFile, PlatformServices, ServiceError};
use ctk_runtime::state::{CompMsg, CompSender, TextureKey, TexturePoolSpec};
use layer_canvas_host::render_thread::FrameBarrier;
use layer_render::CanvasRenderer;
use layer_host::ExportPresetStore;
use layer_host::gallery::{GalleryFuture, LocalFiles, ReadyGuard, Replacing, SaveGuard, StagedStoreWrite, WritePermit, WriteTo};
use layer_host::brush_files::{BrushJobBudget, ReadBrushes, export_abr, read_brush_file, write_capybrushes};
use layer_host::delivery::{Comparison, Pixels};
use layer_host::papers::PaperTask;
use layer_ui::brush_library::BrushLibraryAction;
use layer_ui::brush_pack::{
    BrushExportTarget, BrushImportRefusal, BrushLibraryHostRequest,
    ImportPackFilePlan, ImportPackSkipped, StagedBrushBackup,
};
use layer_ui::paper_library::{BRUSH_ASSET_BYTES, BRUSH_ASSET_ENTRIES, BrushAssetCapacity, BrushAssetKind, PaperRequest, PaperResult};
use layer_workspace::HostStore;
use layer_render_wgpu::snapshot::{CaptureControl, SnapshotGpu, VectorFallbackCapture};
use layer_ui::{ChooserFolder, ColorAction, ColorEditorDialogAction, ColorLibrary, ColorLibraryAction, PaletteCommand, PalettePromptAction, ColorFeatureError, DestinationFingerprint, DocumentExport, DocumentHostErrorCopy, DocumentLocation,
    DocumentRequest, DoubtReason, DoubtTarget, Expected, ExportDialogAction, ImageLayerDestination, ExportDialogCapabilities, ExportDialogContext, ExportDialogPresetWrite, ExportDialogPreview,
    ExportFormat, ExportPresets, ExportRecipe, ExportRepeat, FileObservation, HostRequestKind, Localizer, PhotoOpenPolicy, ScreenInfo,
    UiAction, UiChange, UiSession, snapshot::RequestProgress, verified_write};
use std::{collections::{BTreeMap, HashMap, HashSet}, future::Future, path::{Path, PathBuf}, sync::{Arc, atomic::{AtomicBool, Ordering}}};

mod clipboard;
mod color;
mod profiles;
pub(super) mod psd_worker;
pub use psd_worker::observe_file_in_worker;

type Session = UiSession<layer_canvas_host::render_thread::RenderWorker>;
type Tabs = DrawingTabStore<layer_canvas_host::render_thread::RenderWorker>;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct RequestId {
    pub(super) tab: u64,
    pub(super) drawing: u64,
    request: u32,
}

enum ResultKind {
    Action(Result<(), String>),
    SettingsSaved { result: Result<String, String> },
    SettingsLoaded { generation: u64, saved: Option<String> },
    Reused(Option<SaveDestination>, Chooser),
    Picked(Result<FileChoice, ServiceError>),
    Cancelled,
    Failed(String),
    Saved(Result<SavedTarget, SaveFailure>, Option<FileHandle>, Option<Box<GallerySaveReply>>),
    Clip(clipboard::ClipResult),
    Dropped(Vec<FileHandle>, Option<layer_core::Point>, Option<ImageLayerDestination>),
    ExportSource(Result<(DocumentExport, ExportPresets), String>),
    ExportPsdRepeat(Box<Result<PsdRepeatPrompt, String>>),
    PackageSaved(Result<(), String>),
    SourcePrepared(Result<SourcePrepared, String>),
    SourceCompared(Result<(Pixels, Pixels), String>, u64),
    Color(color::ColorResult),
    Profiles(profiles::ProfileResult),
    Exported(Result<bool, String>, Result<(), ColorFeatureError>, Option<layer_ui::Place>),
    Preset(Result<ExportDialogPresetWrite, ColorFeatureError>),
    Preview(u64, Result<Comparison, ColorFeatureError>),
    Properties(Result<layer_ui::InspectedDocumentInfo, String>),
    Keymap(Result<Option<String>, String>),
    Credits(Option<Arc<layer_ui::CreditsDocument>>),
    SelectionModel(Option<Arc<[u8]>>),
    Palette(Result<Option<ColorLibraryAction>, String>),
    Then(Result<FileChoice, ServiceError>, FileJob),
    Paper(Box<PaperTask>, Result<PaperResult, String>, bool),
    FontPicked(Result<FileChoice, ServiceError>),
    Font(Result<Arc<str>, String>),
    DeviceFonts,
    PaperPicked(Box<PaperTask>, Result<FileChoice, ServiceError>, layer_host::photo_reader::Decoder),
    PaperLibrary(Box<PaperTask>, Result<PaperResult, String>, Result<PaperResult, String>),
    Lookup(Result<Arc<layer_core::Lut3d>, String>),
    BrushPicked { choice: Result<FileChoice, ServiceError>, mixed: bool },
    BrushBackupStaged { mixed_other_files: bool, capacity: BrushAssetCapacity, asset_count: usize, asset_bytes: u64, source_name: String, read: Box<ReadBrushes> },
    BrushAssetsAdmitted(Result<BrushLibraryAction, String>),
    BrushExportReady { name: String, ext: &'static str, title: Arc<str>, accept: Arc<str>, result: Result<Vec<u8>, String> },
    ChooserStaged(Chooser, Result<StagedStoreWrite, String>, bool),
    ExportBytesChosen { staged: StagedStoreWrite, choice: Result<FileChoice, ServiceError> },
    ExportPackageDone(Result<(), String>),
    PackagePicked(StagedStoreWrite, Result<FileChoice, ServiceError>),
    Staged(Result<Staged, String>),
    StagedPicked(StagedStoreWrite, StagedOutput, Result<FileChoice, ServiceError>),
}

struct Staged {
    staged: StagedStoreWrite,
    output: StagedOutput,
    chooser: Chooser,
}

enum StagedOutput {
    Save(PickedMode, Result<WritePermit, String>),
    Export(Box<StagedExport>),
}

struct StagedExport {
    recipe: ExportRecipe,
    psd_report: Option<layer_psd::ExportReport>,
    remember: Option<(ExportPresets, ExportPresets)>,
    presets: Option<ExportPresetStore>,
    reservations: Vec<layer_core::MemoryReservation>,
}

enum OwnFileSource {
    Gallery(Arc<dyn layer_host::gallery::GalleryBackend>, layer_ui::gallery::GalleryRef),
    Handle(FileHandle, Option<WorkerLane>),
    Path(PathBuf, LocalFiles),
    Unreachable,
}
pub(super) struct OwnFileCheck { pub(super) place: layer_ui::Place, source: OwnFileSource, verified: Option<DestinationFingerprint> }
impl OwnFileCheck {
    async fn look_for(own: Option<&Self>, ours: Option<&DestinationFingerprint>, mode: PickedMode, verified: bool) -> Option<(layer_ui::Place, layer_host::gallery::OwnFile)> {
        let check = own.filter(|_| !matches!(mode, PickedMode::Download) && !(matches!(mode, PickedMode::SaveAs) && verified))?;
        let ours = matches!(mode, PickedMode::Copy | PickedMode::SaveAs).then_some(ours).flatten();
        let res = layer_host::gallery::look_at_own_file(check.verified.as_ref(), ours, |limit| async move {
            match &check.source {
                OwnFileSource::Gallery(b, r) => b.observe_file(r, limit).await,
                OwnFileSource::Handle(h, w) => observe_handle(h, limit, w.as_ref()).await.unwrap_or(FileObservation::Unreadable),
                OwnFileSource::Path(p, l) => l.observe(p, limit),
                OwnFileSource::Unreachable => FileObservation::Unreadable,
            }
        }).await;
        Some((check.place.clone(), res))
    }
}

async fn admit_brush_assets(services: &dyn HostServices, pictures: BTreeMap<String, Vec<u8>>, loc: &Localizer, control: &CaptureControl, yielder: TurnYielder) -> Result<bool, String> {
    if control.is_cancelled() { return Ok(false); }
    if !pictures.is_empty() && let Some(store) = services.paper_store().ok().flatten() {
        let cancel = control.clone();
        return store.admit_brush_assets(pictures, move || cancel.is_cancelled(), move || yielder.yield_turn()).await.map_err(|e| e.message(loc));
    }
    Ok(true)
}

async fn load_brush_pictures(services: &dyn HostServices, pictures: impl IntoIterator<Item = (BrushAssetKind, String)>) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut pngs = BTreeMap::new();
    for (kind, name) in pictures {
        if let Some(asset) = layer_core::recipe::built_in_picture(&name) {
            if layer_core::brush_pictures::brush_pictures().comes_later(asset) {
                let (files, file) = services.packaged_files().zip(layer_core::tip_masks::picture_file(asset)).ok_or("Brush assets are unavailable")?;
                pngs.insert(name, files.read(&file).await.map_err(|error| error.to_string())?.to_vec());
            }
            continue;
        }
        let store = services.paper_store().ok().flatten().ok_or("Brush assets are unavailable")?;
        let png = store.read_asset_png(kind, &name).await?;
        pngs.insert(name, png);
    }
    Ok(pngs)
}

fn skipped_brushes(read: &mut ReadBrushes, loc: &Localizer) -> impl Iterator<Item = ImportPackSkipped> {
    std::mem::take(&mut read.skipped).into_iter().map(|(source_name, reason)| ImportPackSkipped { source_name, reason: reason.message(loc) })
}

struct MemoryFile { name: String, uri: String, bytes: Arc<[u8]> }
impl PlatformFile for MemoryFile {
    fn name(&self) -> &str { &self.name }
    fn uri(&self) -> &str { &self.uri }
    fn local_path(&self) -> Option<&Path> { None }
    fn byte_len(&self) -> Option<u64> { Some(self.bytes.len() as u64) }
    fn read(&self) -> std::io::Result<Box<dyn ctk_runtime::services::ReadSeek>> { Ok(Box::new(std::io::Cursor::new(self.bytes.clone()))) }
    fn write(&self) -> std::io::Result<Box<dyn std::io::Write + Send>> { Err(std::io::Error::other("Read-only export")) }
}

pub(super) fn sanitize_export_filename(name: &str, fallback: &str, ext: &str) -> String {
    let clean: String = name.trim().chars().map(|c| if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c }).collect();
    let stem = clean.trim_matches(|c: char| c.is_whitespace() || c == '.');
    let stem = if stem.is_empty() { fallback } else { stem };
    if stem.rsplit_once('.').is_some_and(|(_, e)| e.eq_ignore_ascii_case(ext)) { stem.to_owned() } else { format!("{stem}.{ext}") }
}

pub(super) enum Dropped { Files(Vec<FileHandle>, Option<layer_core::Point>, Option<ImageLayerDestination>), Brushes(Vec<FileHandle>, bool) }

struct PsdRepeatPrompt {
    source: DocumentExport,
    presets: ExportPresets,
    recipe: ExportRecipe,
    new_losses: Vec<layer_psd::ExportChangeItem>,
    repeat_location: Option<DocumentLocation>,
}

struct ExportOrder {
    source: DocumentExport,
    barrier: Option<FrameBarrier>,
    recipe: ExportRecipe,
    remember: Option<(ExportPresets, ExportPresets)>,
    psd_report: Option<layer_psd::ExportReport>,
}

pub(super) struct SourcePrepared {
    workflow: Box<layer_ui::SourceWorkflow>,
    description: Option<String>,
    image: Arc<layer_core::color::source::SourceImage>,
    clipped: u64,
}

struct SourceEdit {
    workflow: Box<layer_ui::SourceWorkflow>,
    device: layer_core::MemoryDevice,
    rasterize: bool,
}

async fn prepare_source(workflow: layer_ui::SourceWorkflow, barrier: Option<FrameBarrier>, profile: Option<layer_core::color::ColorProfile>,
    cancelled: &AtomicBool,
) -> Result<SourcePrepared, String> {
    if let Some(barrier) = barrier { barrier.resolve().await?; }
    let description = layer_color::profile_description_optional(&workflow.original.interpretation.profile)?;
    let profile = workflow.resolve_profile(profile)?;
    let (image, clipped) = workflow.prepare(profile, layer_color::photo::PhotoMemoryBudget::conversion_encode_limit(), || cancelled.load(Ordering::Relaxed))?;
    Ok(SourcePrepared { workflow: Box::new(workflow), description, image, clipped })
}

struct PreviewJob {
    id: RequestId,
    revision: u64,
    control: CaptureControl,
}

type FileJob = Box<dyn FnOnce(Option<FileHandle>) -> ResultKind + Send>;

pub(super) enum SaveTarget {
    Path(PathBuf),
    Handle(FileHandle),
}

pub(super) struct SavedTarget {
    pub(super) place: layer_ui::Place,
    pub(super) fingerprint: DestinationFingerprint,
    pub(super) conflict_copy: Option<(String, String)>,
}

pub(super) struct ActiveGallerySave {
    pub(super) tab_id: u64,
    pub(super) key: layer_ui::gallery::DrawingKey,
    pub(super) identity: super::gallery::DocumentIdentity,
    pub(super) folder: layer_ui::gallery::FolderId,
    pub(super) target: Option<layer_ui::gallery::GalleryRef>,
    pub(super) revision: u64,
    pub(super) canvas_size: [u32; 2],
    pub(super) has_import_report: bool,
    pub(super) has_import_notes: bool,
    pub(super) mark_seen_doc: Option<layer_core::PortableId>,
}
pub(super) struct GallerySavePlan {
    pub(super) lane: JobLane,
    pub(super) backend: Arc<dyn layer_host::gallery::GalleryBackend>,
    pub(super) active: ActiveGallerySave,
    pub(super) stack: Option<String>,
    pub(super) desired_name: String,
    pub(super) snapshot_gpu: Option<SnapshotGpu>,
}
pub(super) struct GallerySaveReply {
    pub(super) result: Result<layer_host::gallery::GallerySaveResult, layer_host::gallery::GalleryBackendError>,
    pub(super) preview_thumb: Option<layer_host::gallery::GalleryDecodedThumb>,
}
pub struct SaveAsk {
    pub(super) id: RequestId,
    pub(super) target: DoubtTarget,
    pub(super) file: DestinationFingerprint,
    pub(super) reply: futures_channel::oneshot::Sender<Result<WritePermit, String>>,
    pub(super) sent: bool,
}

pub struct SaveGone {
    pub(super) id: RequestId,
    pub(super) target: layer_ui::gallery::GalleryRef,
    pub(super) reply: futures_channel::oneshot::Sender<GallerySavePlan>,
}
impl SaveGone {
    async fn ask(id: RequestId, target: layer_ui::gallery::GalleryRef, owner: &OwnerSender, control: &CaptureControl) -> Option<GallerySavePlan> {
        if control.is_cancelled() { return None; }
        let (reply, rx) = futures_channel::oneshot::channel();
        owner.send(OwnerMsg::SavedFileGone(Self { id, target, reply }));
        layer_core::unless_cancelled(control.cancellation_flag(), rx).await?.ok()
    }
}

#[derive(Default)]
pub(super) struct HostSave {
    pub(super) frozen: Option<FrozenSave>,
    pub(super) gallery: Option<ActiveGallerySave>,
    pub(super) proof: Option<layer_host::session_stores::SaveProof>,
    pub(super) ask: Option<SaveAsk>,
    pub(super) newest: Option<layer_host::recovery::Capture>,
}

#[derive(Clone)]
struct OwnerGuard {
    id: RequestId,
    target: DoubtTarget,
    owner: OwnerSender,
    control: CaptureControl,
    kept: Option<(Arc<dyn layer_host::gallery::GalleryBackend>, String)>,
}

impl SaveGuard for OwnerGuard {
    fn target_in_recently_deleted(&self) -> GalleryFuture<'_, bool> {
        Box::pin(async move { match &self.kept { Some((gallery, uri)) => gallery.in_recently_deleted(uri).await, None => false } })
    }
    fn protect<'a>(&'a self, staged: &'a DestinationFingerprint) -> GalleryFuture<'a, Result<WritePermit, String>> {
        let (reply, rx) = futures_channel::oneshot::channel();
        self.owner.send(OwnerMsg::ProtectSave(SaveAsk {
            id: self.id,
            target: self.target.clone(),
            file: staged.clone(),
            reply,
            sent: false,
        }));
        let control = self.control.clone();
        Box::pin(async move {
            match layer_core::unless_cancelled(control.cancellation_flag(), rx).await {
                Some(Ok(result)) => result,
                _ => {
                    layer_core::cancel(control.cancellation_flag());
                    Err("The save was cancelled".into())
                }
            }
        })
    }
}
#[derive(Default)]
pub(super) struct HostComplete {
    pub(super) change: Option<UiChange>,
    pub(super) parked_notice: Option<String>,
    pub(super) checkpoint: bool,
    pub(super) gallery_save: Option<(ActiveGallerySave, Option<GallerySaveReply>, bool)>,
}
pub(super) enum FrozenSave {
    Capture(Box<PackageCapture>),
    Prepared(Box<layer_core::package::codec::PreparedPackage>),
}
impl FrozenSave {
    async fn encode_staged(self, name: &str, cancelled: &AtomicBool) -> Result<StagedStoreWrite, String> {
        let package = match self {
            Self::Capture(c) => c.prepare(cancelled).await?,
            Self::Prepared(p) => *p,
        };
        #[cfg(not(target_arch = "wasm32"))]
        return StagedStoreWrite::stage(Some(name), |mut out| package.write(&mut out, cancelled));
        #[cfg(target_arch = "wasm32")]
        { let _ = name; encode_package(&package, cancelled).await.map(|(b, fp)| StagedStoreWrite::Bytes(b, fp)) }
    }
}
pub(super) enum SaveFailure {
    AskDialog { chooser: Box<Chooser>, drop_kept: bool, gone: Option<DocumentLocation>, frozen: Box<FrozenSave> },
    Doubt { place: Option<Box<layer_ui::Place>>, reason: DoubtReason, detail: Option<String> },
    UnnamedDoubt { place: Option<Box<layer_ui::Place>>, detail: Option<String> },
    Untouched,
    Error(String),
}
impl SaveFailure {
    fn take_reason(&mut self) -> Option<String> {
        match self {
            Self::Doubt { detail, .. } | Self::UnnamedDoubt { detail, .. } => detail.take(),
            Self::Error(error) => { let reason = std::mem::take(error); *self = Self::Untouched; Some(reason) }
            Self::AskDialog { .. } | Self::Untouched => None,
        }
    }
}
impl std::fmt::Debug for SaveFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AskDialog { drop_kept, gone, .. } => write!(f, "AskDialog({drop_kept}, {gone:?})"),
            Self::Doubt { place, reason, detail } => write!(f, "Doubt({place:?}, {reason:?}, {detail:?})"),
            Self::UnnamedDoubt { place, detail } => write!(f, "UnnamedDoubt({place:?}, {detail:?})"),
            Self::Untouched => f.write_str("Untouched"),
            Self::Error(detail) => write!(f, "Error({detail:?})"),
        }
    }
}

pub(super) struct SaveDestination {
    location: DocumentLocation,
    target: SaveTarget,
    expected: Option<Expected>,
}

impl SaveDestination {
    pub(super) fn existing(location: DocumentLocation, expected: Expected) -> Self {
        let path = location.local_path().unwrap_or_else(|| PathBuf::from(&location.uri));
        Self { location, target: SaveTarget::Path(path), expected: Some(expected) }
    }

    async fn writable(location: DocumentLocation, file: Option<FileHandle>) -> Option<Self> {
        if let Some(file) = file {
            file.request_write_access(true).await.ok()?;
            return Some(Self { location, target: SaveTarget::Handle(file), expected: None });
        }
        let path = location.local_path()?;
        (path.is_absolute() && std::fs::OpenOptions::new().write(true).open(&path).is_ok())
            .then_some(Self { location, target: SaveTarget::Path(path), expected: None })
    }

    pub(super) fn chosen(file: &FileHandle, localization: &Localizer) -> Result<Self, String> {
        let location = file_location(file, localization)?;
        let target = match file.local_path() {
            Some(path) => SaveTarget::Path(path.to_path_buf()),
            None => SaveTarget::Handle(file.clone()),
        };
        Ok(Self { location, target, expected: None })
    }

    pub(super) fn extension(&self) -> &str {
        match &self.target {
            SaveTarget::Path(path) => path.extension().and_then(|v| v.to_str()).unwrap_or(""),
            SaveTarget::Handle(_) => Path::new(&self.location.name)
                .extension()
                .and_then(|v| v.to_str())
                .unwrap_or(""),
        }
    }
}

fn document_folder(session: &Session) -> Option<FileHandle> {
    session.state().document_file.location.as_ref()
        .and_then(|location| location.local_path()?.parent().map(Path::to_path_buf))
        .filter(|folder| folder.is_absolute()).map(FileHandle::local)
}

#[derive(Debug)]
pub(super) struct Chooser {
    request: FileChooserRequest,
    folder: Option<ChooserFolder>,
}

fn document_chooser(request: &DocumentRequest, session: &Session) -> Chooser {
    let localization = session.localization();
    let (name, extensions) = request.file_types(localization);
    Chooser { folder: request.chooser_folder(), request: FileChooserRequest {
        mode: match request {
            DocumentRequest::Save { name, .. } => FileChooserMode::Save { name: name.clone() },
            _ => FileChooserMode::Open { multiple: matches!(request, DocumentRequest::Open | DocumentRequest::Place) },
        },
        title: request.title(localization),
        accept_label: request.accept_label(localization),
        filters: vec![FileFilter { name, extensions }],
        folder: document_folder(session), staged: None,
    } }
}

fn keymap_chooser(session: &Session, name: Option<&str>) -> Chooser {
    let copy = layer_ui::NativeCopy::new(session.localization()).shortcuts;
    let (title, mode) = match name {
        Some(name) => (copy.export_menu, FileChooserMode::Save { name: name.to_owned() }),
        None => (copy.import_menu, FileChooserMode::Open { multiple: false }),
    };
    Chooser { folder: None, request: FileChooserRequest { mode, accept_label: title.clone(), title,
        filters: vec![FileFilter { name: copy.keymap, extensions: vec!["capykeys"] }], folder: None, staged: None } }
}

fn read_keymap(file: &FileHandle, localization: &Localizer) -> Result<Option<String>, String> {
    use std::io::Read;
    let failed = |detail: std::io::Error| format!("{}\n{detail}", localization.text(layer_ui::MessageId::COMMON_ACTION_FAILED));
    let mut bytes = Vec::new();
    file.read().and_then(|input| input.take(1 << 20).read_to_end(&mut bytes)).map_err(failed)?;
    String::from_utf8(bytes).map(Some).map_err(|_| localization.text(layer_ui::MessageId::SETTINGS_KEYMAP_INVALID).to_string())
}

fn read_lookup(file: &FileHandle, localization: &Localizer) -> Result<Arc<layer_core::Lut3d>, String> {
    use std::io::Read;
    let failed = || layer_ui::DocumentHostError::LookupImportFailed.message(localization).to_string();
    let mut bytes = Vec::new();
    file.read().and_then(|input| input.take(layer_core::Lut3d::MAX_TEXT_BYTES as u64 + 1).read_to_end(&mut bytes)).map_err(|_| failed())?;
    layer_core::Lut3d::parse_cube_named(&bytes, file.name()).map(Arc::new).map_err(str::to_string)
}

fn export_chooser(
    recipe: &ExportRecipe,
    psd_report: Option<&layer_psd::ExportReport>,
    name: &str,
    session: &Session,
) -> Chooser {
    let localization = session.localization();
    let copy = layer_ui::color_feature_copy::ExportCopy::new(localization);
    let (file_name, filter_name, extensions) = if recipe.format == ExportFormat::Psd {
        let use_psb = psd_report.is_some_and(|report| report.use_psb);
        (
            recipe.psd_filename(name, use_psb),
            ExportFormat::psd_localized_name(use_psb, localization),
            ExportFormat::psd_extensions(use_psb).to_vec(),
        )
    } else {
        (
            recipe.filename(name),
            recipe.format.localized_name(localization),
            recipe.format.extensions().to_vec(),
        )
    };
    Chooser { folder: Some(ChooserFolder::Export), request: FileChooserRequest {
        mode: FileChooserMode::Save { name: file_name },
        title: copy.title.clone(),
        accept_label: copy.export.clone(),
        filters: vec![FileFilter { name: filter_name, extensions }],
        folder: document_folder(session), staged: None,
    } }
}

fn preset_store(services: &dyn HostServices, localization: &Localizer) -> Result<ExportPresetStore, ColorFeatureError> {
    services.export_presets()?.ok_or_else(|| ColorFeatureError::Diagnostic(localization.text(layer_ui::MessageId::COMMON_ACTION_FAILED).to_string()))
}

#[cfg(target_arch = "wasm32")]
async fn export_bytes(gpu: SnapshotGpu, capture: layer_core::ArtworkCapture, recipe: ExportRecipe, control: CaptureControl, worker: Option<WorkerLane>, yielder: TurnYielder,
) -> Result<layer_host::export_worker::ExportOutput, ColorFeatureError> {
    if recipe.format == ExportFormat::Svg {
        return layer_host::export_worker::export_svg(&gpu, capture, recipe, control, move |bytes| {
            let worker = worker.clone();
            async move {
                let worker = worker.ok_or("The export worker did not start")?;
                match worker.call(layer_host::export_worker::job, bytes).await {
                    Outcome::Done(bytes) => Ok(bytes),
                    Outcome::Cancelled => Err("Snapshot capture cancelled".into()),
                    Outcome::Failed(error) => Err(error.into()),
                }
            }
        }, move || yielder.yield_turn()).await;
    }
    let worker = worker.ok_or("The export worker did not start")?;
    let layer_host::export_worker::ExportRequest { bytes, reservations, .. } = layer_host::export_worker::request(gpu, capture, recipe, control).await?;
    let outcome = worker.call(layer_host::export_worker::job, bytes).await;
    drop(reservations);
    match outcome {
        Outcome::Done(bytes) => layer_host::export_worker::ExportOutput::admit(bytes),
        Outcome::Cancelled => Err("Snapshot capture cancelled".into()),
        Outcome::Failed(error) => Err(error.into()),
    }
}

async fn export_staged(gpu: SnapshotGpu, capture: layer_core::ArtworkCapture, recipe: ExportRecipe, name: &str, control: CaptureControl, worker: Option<WorkerLane>, yielder: TurnYielder,
) -> Result<(StagedStoreWrite, Vec<layer_core::MemoryReservation>), ColorFeatureError> {
    #[cfg(not(target_arch = "wasm32"))]
    { let _ = (worker, yielder); Ok((layer_host::export::stage_capture(&gpu, capture, &recipe, name, control)?, Vec::new())) }
    #[cfg(target_arch = "wasm32")]
    { let _ = name; let out = export_bytes(gpu, capture, recipe, control, worker, yielder).await?; let fp = DestinationFingerprint::read(&out.bytes[..]).map_err(ColorFeatureError::from)?; Ok((StagedStoreWrite::Bytes(out.bytes, fp), out.reservations)) }
}

async fn write_export(gpu: SnapshotGpu, order: ExportOrder, (target, own, local): (SaveTarget, Option<OwnFileCheck>, LocalFiles), control: CaptureControl, presets: Option<ExportPresetStore>, localization: Arc<Localizer>,
    (worker, psd_worker, yielder): (Option<WorkerLane>, Option<WorkerLane>, TurnYielder),
) -> ResultKind {
    let ExportOrder { source, barrier, recipe, remember, .. } = order;
    let cancel = localization.text(layer_ui::MessageId::COMMON_CANCEL).to_string();
    let ready = match barrier {
        Some(barrier) => barrier.resolve().await,
        None => Ok(()),
    };
    let mut own_doubt = None;
    let file = match target { SaveTarget::Path(p) => FileHandle::local(p), SaveTarget::Handle(f) => f };
    let stage_name = if file.name().is_empty() { "export" } else { file.name() };
    let result = match ready {
        Ok(()) => match export_staged(gpu, source.capture, recipe, stage_name, control.clone(), worker, yielder).await {
            Ok(_) if control.is_cancelled() => Err(cancel),
            Ok((staged, reservations)) => {
                let outcome = deliver_picked(Some((file, staged)), own.as_ref(), None, (PickedMode::Export, false), &ReadyGuard::new(Ok(WritePermit::not_a_save())), (&local, psd_worker.as_ref()), control.cancellation_flag()).await;
                drop(reservations);
                own_doubt = outcome.own_doubt();
                outcome.write.into_non_save().map(|()| true).map_err(|e| e.to_string())
            }
            Err(reason) => Err(reason.message(&localization)),
        },
        Err(error) => Err(error),
    };
    let remembered = remember_presets(&result, remember, presets).await;
    ResultKind::Exported(result, remembered, own_doubt)
}

async fn remember_presets(result: &Result<bool, String>, remember: Option<(ExportPresets, ExportPresets)>, presets: Option<ExportPresetStore>,
) -> Result<(), ColorFeatureError> {
    match (result, remember, presets) {
        (Ok(true), Some((expected, next)), Some(store)) if expected != next => store.replace(&expected, &next).await,
        _ => Ok(()),
    }
}

fn admit_export(session: &mut Session, id: u32, recipe: &ExportRecipe, psd_report: Option<&layer_psd::ExportReport>, destination: &SaveDestination,
) -> Result<(), String> {
    let DocumentRequest::Export { owner, .. } = *session.document_request(id)? else { return Err("Not an export".into()) };
    let extension = destination.extension();
    if recipe.format == ExportFormat::Psd {
        let expected = ExportFormat::psd_extensions(psd_report.is_some_and(|report| report.use_psb))[0];
        if !extension.eq_ignore_ascii_case(expected) {
            return Err(layer_ui::DocumentDeliveryMessage::ExportExtension { extension: expected.into() }.message(session.localization()));
        }
    } else if !recipe.format.accepts_extension(extension) {
        return Err(layer_ui::DocumentDeliveryMessage::ExportExtension { extension: recipe.format.extension().into() }.message(session.localization()));
    }
    session.prepare_export_with_psd_report(id, owner, recipe.clone(), destination.location.clone(), psd_report.cloned())
}

pub struct HostCompletion {
    id: RequestId,
    result: ResultKind,
}

impl HostCompletion {
    pub(super) fn id(&self) -> RequestId { self.id }
    pub(super) fn tab(&self) -> u64 { self.id.tab }
    pub(super) fn updates_file_state(&self) -> bool { matches!(self.result, ResultKind::Saved(..) | ResultKind::Exported(.., Some(_))) }
}

pub(super) struct OpenedPsd {
    pub(super) source_name: String,
    pub(super) saved_composite: Option<layer_psd::SavedComposite>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OpenedKind {
    New,
    Unowned,
    Import(layer_ui::ImportSource),
}

pub(super) struct OpenedDrawing {
    pub(super) project: layer_core::Document,
    pub(super) location: Option<DocumentLocation>,
    pub(super) fingerprint: Option<DestinationFingerprint>,
    pub(super) psd: Option<OpenedPsd>,
    pub(super) kind: OpenedKind,
}

impl OpenedDrawing {
    pub(super) fn new_drawing(project: layer_core::Document) -> Self {
        Self { project, location: None, fingerprint: None, psd: None, kind: OpenedKind::New }
    }

    pub(super) fn unowned(project: layer_core::Document) -> Self {
        Self { project, location: None, fingerprint: None, psd: None, kind: OpenedKind::Unowned }
    }

    pub(super) fn imported(imported: layer_ui::ImportedDocument, location: Option<DocumentLocation>, fingerprint: Option<DestinationFingerprint>) -> Self {
        Self {
            project: imported.project,
            location,
            fingerprint,
            psd: None,
            kind: OpenedKind::Import(imported.source),
        }
    }
}

pub(super) enum Opened {
    Drawing(Box<OpenedDrawing>),
    Interpret(Box<layer_ui::ImportedDocument>, Option<DocumentLocation>),
    Package(layer_ui::PackageView, FileHandle),
}

enum Parked {
    Open { imported: Box<layer_ui::ImportedDocument>, location: Option<DocumentLocation>, display_name: Option<String>, batch: OpenBatch, job: CaptureControl },
    Package { view: layer_ui::PackageView, original: FileHandle, batch: OpenBatch, job: CaptureControl, saving: Option<layer_ui::PackageAction> },
    Images { images: Box<layer_ui::ImageImportBatch>, rest: Vec<clipboard::ImageSource>, context: layer_ui::ImagePlacementContext, job: CaptureControl },
    Staged(Staged),
}
type OpenReply = std::sync::mpsc::Sender<Result<[u32; 2], String>>;

pub(super) struct OpenBatch {
    id: RequestId,
    rest: std::vec::IntoIter<FileHandle>,
    error: Option<String>,
    name: Option<String>,
}

impl OpenBatch {
    fn single(id: RequestId) -> Self { Self { id, rest: Vec::new().into_iter(), error: None, name: None } }
}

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
    pub(super) result: Result<Opened, String>,
    pub(super) origin: OpenOrigin,
    pub(super) file: Option<FileHandle>,
    pub(super) display_name: Option<String>,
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

struct KeptFile {
    drawing: u64,
    location: DocumentLocation,
    file: FileHandle,
}

pub(super) struct HostRequests {
    worker: JobLane,
    previews: JobLane,
    lane_work: std::sync::Weak<()>,
    psd_worker: Option<WorkerLane>,
    psd_probes: Arc<()>,
    export_worker: Option<WorkerLane>,
    worker_jobs: HashMap<RequestId, WorkerLane>,
    owner: OwnerSender,
    comp: CompSender,
    services: Arc<dyn HostServices>,
    platform: Arc<dyn PlatformServices>,
    memory_budget: layer_core::MemoryBudget,
    fonts: crate::fonts::FontShop,
    running: HashMap<RequestId, CaptureControl>,
    pub(super) saves: HashMap<RequestId, HostSave>,
    pub(super) save_run: Option<super::save_run::SaveRun>,
    progress: HashMap<RequestId, Arc<RequestProgress>>,
    dialogs: HashSet<RequestId>,
    exports: HashMap<RequestId, ExportOrder>,
    parked: Vec<(RequestId, Parked)>,
    sources: HashMap<RequestId, SourceEdit>,
    colors: HashMap<RequestId, color::ColorEdit>,
    library: Arc<[layer_ui::saved_profiles::SavedProfile]>,
    profiles_listed: bool,
    preview: Option<PreviewJob>,
    before: Option<(RequestId, Option<bool>)>,
    next_job: u64,
    drops: HashMap<RequestId, Dropped>,
    opening: usize,
    papers_listed: bool,
    next_brush_stage: u64,
    staged_backup: Option<(u64, ReadBrushes)>,
    kept: HashMap<u64, KeptFile>,
    device_name: String,
    local_files: layer_host::gallery::LocalFiles,
    gallery: Option<Arc<dyn layer_host::gallery::GalleryBackend>>,
    settings_base: layer_ui::Settings,
    settings_saving: Option<(RequestId, Box<layer_ui::Settings>)>,
    settings_gen: u64,
    settings_reload_in_flight: bool,
    checkpoint_needed: bool,
}

pub(super) async fn stage_brush_handles(
    files: Vec<FileHandle>, document_ppi: Option<f64>, budget: &mut BrushJobBudget,
    cancelled: &AtomicBool, worker: Option<&WorkerLane>, yielder: TurnYielder,
) -> Outcome<Vec<(String, Result<ReadBrushes, BrushImportRefusal>)>> {
    let mut results = Vec::with_capacity(files.len());
    for file in files {
        if cancelled.load(Ordering::Acquire) { return Outcome::Cancelled; }
        let name = file.name().to_owned();
        let remaining = budget.max_bytes.saturating_sub(budget.used_bytes);
        let res = if budget.used_files >= budget.max_files {
            Err(BrushImportRefusal::TooManyFiles)
        } else if file.byte_len().is_some_and(|len| len > remaining) {
            Err(BrushImportRefusal::MemoryBudget)
        } else if let Some(lane) = worker {
            match psd_worker::read_brush_file_in_worker(lane, &file, &name, document_ppi, budget, cancelled, yielder).await {
                Outcome::Done(res) => res,
                Outcome::Cancelled => return Outcome::Cancelled,
                Outcome::Failed(error) => return Outcome::Failed(error),
            }
        } else {
            file.ensure_readable()
                .await
                .map_err(|_| BrushImportRefusal::Unreadable)
                .and_then(|()| file.read().map_err(|_| BrushImportRefusal::Unreadable))
                .and_then(|mut r| read_brush_file(&mut r, &name, document_ppi, budget, cancelled))
        };
        if matches!(res, Err(BrushImportRefusal::Cancelled)) || cancelled.load(Ordering::Acquire) { return Outcome::Cancelled; }
        results.push((name, res));
    }
    Outcome::Done(results)
}

impl HostRequests {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(host: &dyn LoopHost, files: JobLane, owner: OwnerSender, comp: CompSender, services: Arc<dyn HostServices>,
        platform: Arc<dyn PlatformServices>, memory_budget: layer_core::MemoryBudget, fonts: crate::fonts::FontShop) -> Result<Self, String> {
        let lane_work = Arc::new(());
        let (worker, previews) = (super::drained_lane(files, &lane_work, &owner), super::drained_lane(host.job_lane("capy-export-previews")?, &lane_work, &owner));
        Ok(Self { worker, previews, lane_work: Arc::downgrade(&lane_work), psd_worker: host.worker_lane("capy-psd").ok(), psd_probes: Arc::new(()),
            export_worker: if cfg!(target_arch = "wasm32") { host.worker_lane("capy-export").ok() } else { None }, worker_jobs: HashMap::new(), owner, comp, services, platform, memory_budget, fonts,
            running: HashMap::new(), saves: HashMap::new(), save_run: None, progress: HashMap::new(), dialogs: HashSet::new(), exports: HashMap::new(), parked: Vec::new(), sources: HashMap::new(), colors: HashMap::new(), library: Arc::from([]), profiles_listed: false, preview: None, before: None,
            next_job: 0, drops: HashMap::new(), opening: 0, papers_listed: false, next_brush_stage: 0, staged_backup: None, kept: HashMap::new(),
            device_name: super::gallery::resolve_device_name(),
            local_files: layer_host::gallery::LocalFiles::default(),
            gallery: None,
            settings_base: layer_ui::Settings::default(), settings_saving: None, settings_gen: 0, settings_reload_in_flight: false, checkpoint_needed: false })
    }

    pub(super) fn set_local_files(&mut self, local_files: layer_host::gallery::LocalFiles) {
        self.local_files = local_files;
    }

    pub(super) fn set_gallery_backend(&mut self, gallery: Option<Arc<dyn layer_host::gallery::GalleryBackend>>) { self.gallery = gallery; }
    pub(super) fn web_psd_worker(&self) -> Option<WorkerLane> { self.uses_web_worker().then(|| self.psd_worker.clone()).flatten() }
    fn picked_save_mode(&self, session: &Session) -> PickedMode {
        if self.platform.capabilities().saves_download { PickedMode::Download }
        else if session.active_save_purpose() == Some(layer_ui::SavePurpose::Copy) { PickedMode::Copy }
        else { PickedMode::SaveAs }
    }
    pub(super) fn own_file_check(&self, tab: u64, session: &Session) -> Option<OwnFileCheck> {
        let (verified, file) = (session.destination_fingerprint().cloned(), &session.state().document_file);
        let (place, source) = match file.origin.clone() {
            layer_ui::DocumentOrigin::Gallery { folder, entry } => {
                let r = layer_ui::gallery::GalleryRef { folder, entry };
                let s = self.gallery.as_ref().map_or(OwnFileSource::Unreachable, |b| OwnFileSource::Gallery(Arc::clone(b), r.clone()));
                (layer_ui::Place::Gallery { reference: r, path: file.location.clone() }, s)
            }
            layer_ui::DocumentOrigin::External => {
                let (loc, drawing) = (file.location.clone()?, session.engine().document().owner);
                let s = self.kept.get(&tab).filter(|k| k.drawing == drawing && k.location == loc).map(|k| k.file.clone())
                    .or_else(|| self.platform.saved_file(&loc.uri, &loc.name)).map(|f| OwnFileSource::Handle(f, self.web_psd_worker()))
                    .or_else(|| loc.local_path().map(|p| OwnFileSource::Path(p.to_path_buf(), self.local_files.clone())))
                    .unwrap_or(OwnFileSource::Unreachable);
                (layer_ui::Place::Outside(loc), s)
            }
            layer_ui::DocumentOrigin::GalleryPending => return None,
        };
        Some(OwnFileCheck { place, source, verified })
    }

    pub(super) fn classify_files(&self, files: Vec<FileHandle>, drop: Option<(layer_ui::FileDropTarget, layer_core::Point)>) {
        let owner = self.owner.clone();
        let zip_probe = self.uses_web_worker().then(|| self.psd_worker.clone()).flatten();
        let probe_guard = zip_probe.as_ref().map(|_| Arc::clone(&self.psd_probes));
        self.worker.request_async(|| false, move || async move {
            let _probe = probe_guard;
            psd_worker::classify_files(files, zip_probe.as_ref()).await
        }, move |outcome| { if let Outcome::Done(Some(files)) = outcome { owner.send(OwnerMsg::ClassifiedFiles { files, drop }); } });
    }

    fn uses_web_worker(&self) -> bool { self.services.platform().web() }

    fn stage_brush_files(&mut self, id: RequestId, ppi: Option<f64>, loc: Arc<Localizer>, files: Vec<FileHandle>, mixed_other_files: bool) {
        self.track_title(id, loc.text(layer_ui::MessageId::BRUSH_LIBRARY_IMPORTING));
        let require_worker = self.uses_web_worker();
        let worker = require_worker.then(|| self.psd_worker.clone()).flatten();
        if let Some(lane) = &worker { self.worker_jobs.insert(id, lane.clone()); }
        let (services, control, yielder) = (self.services.clone(), self.running.get(&id).cloned().unwrap_or_default(), self.worker.turn_yielder());
        self.submit_async(id, move || async move {
            let unavailable = || loc.text(layer_ui::MessageId::DOCUMENTS_IMPORT_ERROR_WORKER_UNAVAILABLE).to_string();
            if require_worker && worker.is_none() { return ResultKind::BrushAssetsAdmitted(Err(unavailable())); }
            let mut budget = BrushJobBudget::for_process();
            let mut results = match stage_brush_handles(files, ppi, &mut budget, control.cancellation_flag(), worker.as_ref(), yielder).await {
                Outcome::Done(results) => results,
                Outcome::Cancelled => return ResultKind::Cancelled,
                Outcome::Failed(_) => return ResultKind::BrushAssetsAdmitted(Err(unavailable())),
            };
            let default_cap = BrushAssetCapacity { used_entries: 0, max_entries: BRUSH_ASSET_ENTRIES, used_bytes: 0, max_bytes: BRUSH_ASSET_BYTES };
            let (capacity, existing) = match services.paper_store().ok().flatten() {
                Some(s) => s.brush_asset_inventory().await.unwrap_or_else(|_| (default_cap, HashSet::new())),
                None => (default_cap, HashSet::new()),
            };
            if control.is_cancelled() { return ResultKind::Cancelled; }
            if results.len() == 1 && matches!(&results[0].1, Ok(read) if read.pack.library.is_some()) {
                let (source_name, Ok(mut read)) = results.pop().unwrap() else { unreachable!() };
                let (asset_count, asset_bytes) = match layer_ui::brush_pack::fit_library_pictures(
                    std::slice::from_mut(&mut read.pack), &mut read.pictures, capacity, &existing,
                ) {
                    Ok(needed) | Err(needed) => needed,
                };
                return ResultKind::BrushBackupStaged { mixed_other_files, capacity, asset_count, asset_bytes, source_name, read: Box::new(read) };
            }
            let (mut packs, mut skipped) = (Vec::new(), Vec::new());
            for (source_name, res) in results {
                match res {
                    Ok(mut read) if read.pack.library.is_none() => {
                        skipped.extend(skipped_brushes(&mut read, &loc));
                        packs.push((source_name, read));
                    }
                    Ok(_) => skipped.push(ImportPackSkipped {
                        source_name,
                        reason: BrushImportRefusal::Unreadable.message(&loc),
                    }),
                    Err(reason) => skipped.push(ImportPackSkipped {
                        source_name,
                        reason: reason.message(&loc),
                    }),
                }
            }
            let format_skipped = |items: &[ImportPackSkipped]| {
                items.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")
            };
            if packs.is_empty() {
                let err = if skipped.is_empty() {
                    BrushImportRefusal::Unreadable.message(&loc)
                } else {
                    format_skipped(&skipped)
                };
                return ResultKind::BrushAssetsAdmitted(Err(err));
            }
            let mut pictures: BTreeMap<_, _> = packs.iter_mut().flat_map(|(_, read)| std::mem::take(&mut read.pictures)).collect();
            let mut brush_packs: Vec<_> = packs.iter_mut().map(|(_, read)| std::mem::take(&mut read.pack)).collect();
            if let Err((needed_entries, needed_bytes)) = layer_ui::brush_pack::fit_library_pictures(&mut brush_packs, &mut pictures, capacity, &existing)
                && let Some(err) = layer_ui::import_capacity_error(capacity, needed_entries, needed_bytes, &loc)
            {
                let err = if skipped.is_empty() { err } else { format!("{err}\n{}", format_skipped(&skipped)) };
                return ResultKind::BrushAssetsAdmitted(Err(err));
            }
            match admit_brush_assets(services.as_ref(), pictures, &loc, &control, yielder).await {
                Ok(true) => {}
                Ok(false) => return ResultKind::Cancelled,
                Err(err) => {
                    let err = if skipped.is_empty() { err } else { format!("{err}\n{}", format_skipped(&skipped)) };
                    return ResultKind::BrushAssetsAdmitted(Err(err));
                }
            }
            let files = packs.into_iter().zip(brush_packs).map(|((source_name, read), pack)| ImportPackFilePlan { source_name, pack, notes: read.notes }).collect();
            ResultKind::BrushAssetsAdmitted(Ok(BrushLibraryAction::CommitImportPack { files, skipped }))
        });
    }

    pub(super) fn deliver_exported_package(&mut self, tab: u64, drawing: u64, pkg: layer_workspace::ExportedPackage, loc: &Localizer) {
        let (ext, fallback) = match pkg.kind { layer_workspace::PackageKind::WorkspaceBackup => ("capyworkspace", "Workspace"), layer_workspace::PackageKind::Toolbar => ("capytoolbar", "Toolbar") };
        self.deliver_exported_bytes(RequestId { tab, drawing, request: 0 }, sanitize_export_filename(&pkg.name, fallback, ext), ext,
            loc.text(layer_ui::MessageId::COMMAND_EXPORT_DOCUMENT), loc.text(layer_ui::MessageId::COMMON_SAVE), pkg.bytes);
    }

    fn deliver_exported_bytes(&mut self, id: RequestId, file_name: String, ext: &'static str, title: Arc<str>, accept: Arc<str>, bytes: Vec<u8>) {
        if self.platform.capabilities().share_files {
            let owner = self.owner.clone();
            let handle = FileHandle::new(MemoryFile { uri: format!("memory:{file_name}"), name: file_name, bytes: Arc::from(bytes) });
            self.platform.share_files(vec![handle], Box::new(move |res| {
                owner.send(OwnerMsg::HostCompleted(HostCompletion { id, result: ResultKind::ExportPackageDone(res.map_err(String::from)) }));
            }));
            return;
        }
        let chooser = Chooser {
            folder: Some(ChooserFolder::Export),
            request: FileChooserRequest { mode: FileChooserMode::Save { name: file_name }, title: title.clone(), accept_label: accept, filters: vec![FileFilter { name: title, extensions: vec![ext] }], folder: None, staged: None },
        };
        self.choose_staged_bytes(id, chooser, bytes);
    }

    pub(super) fn sweep_brush_assets(&self, mut referenced: std::collections::BTreeSet<String>, ws_store: Option<HostStore>, loc: Arc<Localizer>) {
        let services = self.services.clone();
        self.worker.request_async(|| false, move || async move {
            let Some(store) = services.paper_store().ok().flatten() else { return };
            if let Some(ws) = ws_store { referenced.extend(layer_workspace::store_pending_brush_assets(&ws, &loc).await); }
            #[cfg(not(target_arch = "wasm32"))]
            if let Ok(Some(roots)) = services.storage_roots() && let Ok(entries) = std::fs::read_dir(roots.workspaces())
                && entries.flatten().any(|e| { let s = e.file_name().to_string_lossy().into_owned(); s.starts_with("workspaces.") && s.ends_with(".sqlite3") && s != "workspaces.sqlite3" })
            { return; }
            let _ = store.sweep_brush_assets(&referenced).await;
        }, |_| {});
    }

    pub(super) fn dropped(&mut self, tab: u64, drawing: u64, request: u32, dropped: Dropped) {
        self.drops.insert(RequestId { tab, drawing, request }, dropped);
    }

    pub(super) fn progress(&self, tab: u64) -> Option<Arc<RequestProgress>> {
        self.progress.iter().find(|(id, _)| id.tab == tab && !self.saves.contains_key(id)).map(|(_, job)| job.clone())
    }

    pub(super) fn save_progress(&self, tab: u64) -> Option<Arc<RequestProgress>> {
        self.progress.iter().find(|(id, _)| id.tab == tab && self.saves.contains_key(id)).map(|(_, job)| job.clone())
    }

    pub(super) fn new_job(&mut self) -> u64 { self.next_job += 1; self.next_job }

    fn track_title(&mut self, id: RequestId, title: Arc<str>) {
        let job = self.new_job();
        self.progress.insert(id, Arc::new(RequestProgress { job, title, cancellable: true }));
    }

    fn track(&mut self, id: RequestId, session: &Session) {
        if let Ok(r) = session.document_request(id.request) { self.track_title(id, r.progress_title(session.localization())); }
    }

    fn retire(&mut self, id: &RequestId) -> Option<CaptureControl> {
        self.settings_saving.take_if(|(saving, _)| saving == id);
        self.worker_jobs.remove(id);
        self.progress.remove(id);
        self.running.remove(id)
    }

    pub(super) fn is_save(&self, id: RequestId) -> bool { self.saves.contains_key(&id) }
    pub(super) fn take_checkpoint_needed(&mut self) -> bool {
        std::mem::take(&mut self.checkpoint_needed)
    }

    fn end_save(&mut self, id: RequestId, answered: bool) -> Option<HostSave> {
        let mut save = self.saves.remove(&id)?;
        if let Some(proof) = save.proof.take() {
            if answered {
                proof.answer();
            }
            self.checkpoint_needed = true;
        }
        Some(save)
    }

    pub(super) fn answer_save_proof(&mut self, id: RequestId) -> bool {
        self.saves.get_mut(&id).and_then(|save| save.proof.take()).map(|proof| proof.answer()).is_some()
    }

    pub(super) fn install_save_proof(&mut self, id: RequestId, proof: layer_host::session_stores::SaveProof) -> bool {
        if let Some(save) = self.saves.get_mut(&id)
            && let Some(ask) = save.ask.take()
            && ask.reply.send(Ok(proof.permit())).is_ok()
        {
            if let Some(old) = save.proof.replace(proof) {
                old.answer();
            }
            return true;
        }
        proof.answer();
        false
    }

    fn saved_by_run(&self, tab: u64) -> bool { self.save_run.as_ref().is_some_and(|run| run.saves(tab)) }
    pub(super) fn save_asks(&self, tab: u64) -> bool { self.parked.iter().any(|(id, _)| id.tab == tab && self.saves.contains_key(id)) }
    pub(super) fn cancel_save(&self, tab: u64) { for (id, job) in &self.running { if id.tab == tab && self.saves.contains_key(id) { job.cancel(); } } }
    pub(super) fn save_refused(&mut self, tab: u64, reason: String) -> Option<String> {
        match self.save_run.as_mut().filter(|run| run.saves(tab)) { Some(run) => { run.keep_reason(reason); None } None => Some(reason) }
    }
    pub(super) fn busy(&self) -> bool { self.opening > 0 || !self.running.is_empty() || self.settings_reload_in_flight }
    pub(super) fn non_save_busy(&self) -> bool { self.opening > 0 || self.running.keys().any(|id| !self.saves.contains_key(id)) || self.settings_reload_in_flight }
    pub(super) fn active_gallery_saves(&self) -> impl Iterator<Item = &ActiveGallerySave> + Clone { self.saves.values().filter_map(|s| s.gallery.as_ref()) }
    pub(super) fn gallery_writes_to(&self, target: &layer_ui::gallery::GalleryRef) -> bool { self.active_gallery_saves().any(|w| w.target.as_ref() == Some(target)) }
    pub(super) fn gallery_writes_to_any(&self, targets: &[layer_ui::gallery::GalleryRef]) -> bool { targets.iter().any(|t| self.gallery_writes_to(t)) }
    pub(super) fn gallery_writes_key(&self, key: layer_ui::gallery::DrawingKey) -> bool { self.active_gallery_saves().any(|w| w.key == key) }

    pub(super) fn note_settings_restored(&mut self, settings: &layer_ui::Settings) {
        self.settings_base = settings.clone();
        self.settings_gen = self.settings_gen.wrapping_add(1);
    }

    fn save_settings(&mut self, id: RequestId, settings: &layer_ui::Settings, session: &Session) {
        let next = Box::new(settings.clone());
        let base = self.settings_saving.replace((id, next.clone())).map_or_else(|| self.settings_base.clone(), |(_, saving)| *saving);
        self.settings_gen = self.settings_gen.wrapping_add(1);
        let (services, localization) = (self.services.clone(), session.localization().clone());
        self.submit(id, move || ResultKind::SettingsSaved {
            result: services
                .settings_store()
                .and_then(|store| {
                    store
                        .ok_or_else(|| localization.text(layer_ui::MessageId::COMMON_ACTION_FAILED).to_string())?
                        .write_changes(&base, &next)
                })
                .map_err(|detail| layer_ui::DocumentDeliveryMessage::SavePreferences { detail }.message(&localization)),
        });
    }

    pub(super) fn save_last_settings(&mut self, tab: u64, session: &Session) {
        let last = session.state().requests.iter().rev().find_map(|r| match &r.kind {
            HostRequestKind::SaveSettings { settings } => Some((RequestId { tab, drawing: session.engine().document().owner, request: r.id }, settings)),
            _ => None,
        });
        if let Some((id, settings)) = last.filter(|(id, _)| !self.running.contains_key(id)) {
            self.save_settings(id, settings, session);
        }
    }

    fn has_pending_settings_save(&self, tabs: &Tabs, active: &Session) -> bool {
        let queued = |session: &Session| {
            session.state().requests.iter().any(|r| matches!(r.kind, HostRequestKind::SaveSettings { .. }))
        };
        queued(active) || tabs.entries.values().any(|entry| entry.parked.as_deref().is_some_and(queued))
    }

    pub(super) fn reload_saved_settings(&mut self, tabs: &Tabs, active: &Session) {
        if self.settings_reload_in_flight || self.settings_saving.is_some() || self.has_pending_settings_save(tabs, active) {
            return;
        }
        self.settings_reload_in_flight = true;
        let generation = self.settings_gen;
        let services = self.services.clone();
        let owner = self.owner.clone();
        self.worker.request(
            || false,
            move || services.settings_store().ok().flatten().and_then(|store| store.read()),
            move |outcome| {
                let saved = match outcome {
                    Outcome::Done(saved) => saved,
                    Outcome::Cancelled | Outcome::Failed(_) => None,
                };
                owner.send(OwnerMsg::HostCompleted(HostCompletion {
                    id: RequestId { tab: 0, drawing: 0, request: 0 },
                    result: ResultKind::SettingsLoaded { generation, saved },
                }));
            },
        );
    }

    pub(super) fn retire_lanes(&mut self) {
        (self.worker, self.previews) = (ctk_runtime::platform::stopped_lane(), ctk_runtime::platform::stopped_lane());
    }

    pub(super) fn lanes_drained(&self) -> bool { self.lane_work.strong_count() == 0 }

    pub(super) fn platform(&self) -> Arc<dyn PlatformServices> { Arc::clone(&self.platform) }

    pub(super) fn keep_file(&mut self, tab: u64, drawing: u64, location: &DocumentLocation, file: &FileHandle) {
        if let Some(file) = file.entry().filter(|_| file.uri() == location.uri) {
            self.kept.insert(tab, KeptFile { drawing, location: location.clone(), file });
        }
    }

    pub(super) fn forget_file(&mut self, tab: u64) {
        self.kept.remove(&tab);
    }

    pub(super) fn forget_tab(&mut self, tab: u64) { self.kept.remove(&tab); self.parked.retain(|(id, _)| id.tab != tab); }
    fn is_parked(&self, id: &RequestId) -> bool { self.parked.iter().any(|(k, _)| k == id) }
    fn park(&mut self, id: RequestId, entry: Parked, session: &Session) -> UiChange {
        self.parked.push((id, entry));
        UiChange { revision: session.state().revision, regions: layer_ui::regions::HOST, ..Default::default() }
    }
    fn sync_parked_prompt(&self, tab: u64, drawing: u64, session: &mut Session) -> Result<UiChange, String> {
        let waiting = |id: RequestId, p: &Parked| id.tab == tab && id.drawing == drawing && !matches!(p, Parked::Package { saving: Some(_), .. });
        let mut out = UiChange::default();
        if let Some(shown) = session.import_prompt().map(|p| p.id()) {
            if self.parked.iter().any(|(id, p)| id.request == shown && waiting(*id, p)) { return Ok(out); }
            out = session.clear_import_prompt();
        }
        let Some((id, entry)) = self.parked.iter().find(|(id, p)| waiting(*id, p)) else { return Ok(out) };
        Ok(out.merged(match entry {
            Parked::Open { imported, .. } => session.prompt_interpretation(id.request, imported.interpretation_required(session.state().settings.photo_open).ok_or("No interpretation is needed")?)?,
            Parked::Images { images, .. } => session.prompt_interpretation(id.request, images.pending_source().ok_or("No image needs a profile")?)?,
            Parked::Package { view, .. } => session.prompt_package(id.request, view.clone())?,
            Parked::Staged(staged) => { let FileChooserMode::Save { name } = &staged.chooser.request.mode else { return Err("Not a save".into()) }; session.prompt_choose_file(id.request, name.clone())? }
        }))
    }

    pub(super) fn open_path(&mut self, path: PathBuf, policy: PhotoOpenPolicy, localization: Arc<Localizer>, reply: OpenReply) {
        self.open(FileHandle::local(path), policy, localization, OpenOrigin::External(reply));
    }

    fn open(&mut self, file: FileHandle, policy: PhotoOpenPolicy, localization: Arc<Localizer>, origin: OpenOrigin) {
        let ask = matches!(origin, OpenOrigin::Request(_));
        let (owner, services) = (self.owner.clone(), self.services.clone());
        let control = match &origin {
            OpenOrigin::Request(batch) => {
                if cfg!(target_arch = "wasm32") && let Some(lane) = &self.psd_worker {
                    self.worker_jobs.insert(batch.id, lane.clone());
                }
                self.running.get(&batch.id).cloned().unwrap_or_default()
            }
            OpenOrigin::External(_) => CaptureControl::default(),
        };
        let psd_worker = if cfg!(target_arch = "wasm32") { self.psd_worker.clone() } else { None };
        let require_worker_for_layered = cfg!(target_arch = "wasm32");
        let yielder = self.worker.turn_yielder();
        let fonts = self.fonts.clone();
        let cancel_check = control.clone();
        let opened = file.clone();
        let display_name = (!file.name().is_empty()).then(|| file.name().to_owned());
        self.opening += 1;
        self.worker.request_async(
            move || cancel_check.is_cancelled(),
            move || async move {
                open_file_async(
                    file,
                    open_photo_decoder(services.as_ref()),
                    policy,
                    &localization,
                    control,
                    ask,
                    psd_worker,
                    require_worker_for_layered,
                    yielder,
                    Some(&fonts),
                )
                .await
            },
            move |outcome| {
                let result = match outcome {
                    Outcome::Done(result) => result,
                    Outcome::Cancelled => Err("The file was not opened".into()),
                    Outcome::Failed(error) => Err(error),
                };
                owner.send(OwnerMsg::OpenedPath(Box::new(OpenedPath { result, origin, file: Some(opened), display_name })));
            },
        );
    }

    fn load(
        &mut self,
        origin: OpenOrigin,
        display_name: Option<String>,
        job: impl FnOnce(&dyn HostServices, &AtomicBool) -> Result<Opened, String> + MaybeSend + 'static,
    ) {
        let (owner, services) = (self.owner.clone(), self.services.clone());
        let control = match &origin { OpenOrigin::Request(batch) => self.running.get(&batch.id).cloned().unwrap_or_default(), OpenOrigin::External(_) => CaptureControl::default() };
        self.opening += 1;
        self.worker.request(|| false, move || job(services.as_ref(), control.cancellation_flag()), move |outcome| {
            let result = match outcome {
                Outcome::Done(result) => result,
                Outcome::Cancelled => Err("The file was not opened".into()),
                Outcome::Failed(error) => Err(error),
            };
            owner.send(OwnerMsg::OpenedPath(Box::new(OpenedPath { result, origin, file: None, display_name })));
        });
    }

    pub(super) fn cancelled(&self, origin: &OpenOrigin) -> bool {
        matches!(origin, OpenOrigin::Request(batch) if self.running.get(&batch.id).is_some_and(CaptureControl::is_cancelled))
    }

    pub(super) fn prompt(
        &mut self,
        tabs: &mut Tabs,
        active: &mut Session,
        origin: OpenOrigin,
        opened: Opened,
        display_name: Option<String>,
    ) -> Result<Option<UiChange>, String> {
        self.opening -= 1;
        let OpenOrigin::Request(batch) = origin else { return Ok(None) };
        let id = batch.id;
        self.progress.remove(&id);
        let job = self.running.remove(&id).unwrap_or_default();
        let Some((session, selected)) = requester(tabs, active, id) else { return Ok(None) };
        let change = match opened {
            Opened::Interpret(imported, location) => self.park(id, Parked::Open { imported, location, display_name, batch, job }, session),
            Opened::Package(view, original) => {
                if let Some(preview) = view.preview() {
                    let [width, height] = preview.size();
                    let mut rgba = preview.pixels().to_vec();
                    crate::pixel_work::premultiply_rgba8(&mut rgba);
                    let texture_id = layer_ui_app::TextureNamespace::Comparison.texture(2);
                    let _ = self.comp.send(CompMsg::UploadTexture { key: TextureKey { namespace: layer_ui_app::TextureNamespace::Comparison.id(), id: texture_id,
                        sub_id: u64::from(id.request), revision: 0 }, pool: TexturePoolSpec::Direct { texture_id }, width, height, rgba });
                }
                self.park(id, Parked::Package { view, original, batch, job, saving: None }, session)
            }
            Opened::Drawing(_) => return Err("A drawing needs no choice".into()),
        };
        if !selected { session.defer_publication(change); return Ok(None); }
        Ok(Some(change))
    }

    fn resume(&mut self, id: RequestId, decision: layer_ui::ImportDecision, session: &mut Session) -> Result<u32, String> {
        use layer_ui::{ImportDecision as D, PackageAction as P};
        let pos = self.parked.iter().position(|(k, _)| *k == id);
        match (pos.map(|i| self.parked.remove(i).1), decision) {
            (Some(Parked::Open { imported, location, display_name, batch, job }), D::Interpret(profile)) => {
                self.running.insert(id, job);
                self.track(id, session);
                self.load(OpenOrigin::Request(batch), display_name, move |_, cancelled| {
                    let mut imported = *imported;
                    imported.interpret(profile)?;
                    let fingerprint = imported.destination_fingerprint(cancelled)?;
                    Ok(Opened::Drawing(Box::new(OpenedDrawing::imported(imported, location, fingerprint))))
                });
                Ok(0)
            }
            (Some(Parked::Package { view, original, batch, job, .. }), D::Package(action @ (P::CopyOriginal | P::ExportPreview))) => {
                let summary = view.summary(session.localization());
                let (preview, view_copy) = (action == P::ExportPreview, view.clone());
                let (title, name, extension) = if preview { (summary.export_preview, "Preview.png", "png") } else { (summary.copy_original, "Copy.capy", "capy") };
                let stem = Some(layer_ui::gallery::capy_file_stem(original.name())).filter(|stem| !stem.is_empty());
                let download = self.platform.download_target(&stem.map_or_else(|| name.to_owned(), |stem| format!("{stem}.{extension}")));
                self.parked.insert(pos.unwrap(), (id, Parked::Package { view, original, batch, job, saving: Some(action) }));
                if let Some(download) = download { return Ok(self.save_package(id, session, Ok(FileChoice::Selected(vec![download])), None)?.regions); }
                let request = FileChooserRequest { mode: FileChooserMode::Save { name: name.into() }, title: title.clone(),
                    accept_label: session.localization().text(layer_ui::MessageId::COMMON_SAVE), filters: vec![FileFilter { name: title, extensions: vec![extension] }],
                    folder: document_folder(session), staged: None };
                let chooser = Chooser { request, folder: Some(if preview { ChooserFolder::Export } else { ChooserFolder::Save }) };
                self.running.insert(id, CaptureControl::default());
                if self.platform.capabilities().save_picker_empties_file {
                    self.stage_chooser(id, chooser, move |name| {
                        let cancel = AtomicBool::new(false);
                        StagedStoreWrite::stage(Some(name), |mut out| if preview { view_copy.export_preview(&mut out, &cancel) } else { view_copy.copy_original(&mut out, &cancel) })
                    }, true);
                } else {
                    self.choose(id, chooser);
                }
                Ok(0)
            }
            (Some(Parked::Images { mut images, rest, context, job }), D::Interpret(profile)) => {
                self.running.insert(id, job.clone());
                self.track(id, session);
                if cfg!(target_arch = "wasm32") {
                    let lane = self.psd_worker.clone();
                    let yielder = self.worker.turn_yielder();
                    let localization = session.localization().clone();
                    if let Some(lane) = &lane {
                        self.worker_jobs.insert(id, lane.clone());
                    }
                    self.submit_async(id, move || async move {
                        let images = match images.interpret(profile, job.is_cancelled()) {
                            Ok(()) => clipboard::read_images_async(*images, rest, lane, true, localization, job, yielder).await,
                            Err(err) => Err(err),
                        };
                        ResultKind::Clip(clipboard::ClipResult::Imported(images, context))
                    });
                } else {
                    let decoder = self.services.photo_decoder();
                    self.submit_async(id, move || async move {
                        for src in &rest { if let clipboard::ImageSource::File(file) = src { let _ = file.ensure_readable().await; } }
                        let images = images.interpret(profile, job.is_cancelled()).and_then(|()| clipboard::read_images(*images, rest, decoder, job.cancellation_flag()));
                        ResultKind::Clip(clipboard::ClipResult::Imported(images, context))
                    });
                }
                Ok(0)
            }
            (Some(Parked::Staged(staged)), D::ChooseFile) => {
                self.choose_staged(id, staged);
                Ok(0)
            }
            (Some(Parked::Images { .. } | Parked::Staged(_)), _) => {
                self.end_save(id, true);
                Ok(session.complete_document_request(id.request, Ok(false))?.regions)
            }
            (Some(Parked::Open { mut batch, job, .. } | Parked::Package { mut batch, job, .. }), _) => match batch.rest.next() {
                Some(file) => {
                    self.running.insert(id, job);
                    self.track(id, session);
                    self.open(file, session.state().settings.photo_open, session.localization().clone(), OpenOrigin::Request(batch));
                    Ok(0)
                }
                None => Ok(session.complete_document_request(id.request, batch.error.map_or(Ok(false), Err))?.regions),
            },
            (None, _) => Ok(0),
        }
    }

    fn source_step(&mut self, id: RequestId, session: &mut Session) -> Result<u32, String> {
        let Some(edit) = self.sources.get(&id) else {
            let workflow = layer_ui::SourceWorkflow::begin(session, id.request)?;
            let barrier = session.engine().backend().await_frames()?;
            let rasterize = workflow.rasterize();
            self.sources.insert(id, SourceEdit { workflow: Box::new(workflow.clone()), device: session.engine().backend().snapshot_gpu()?.memory_device(), rasterize });
            let job = CaptureControl::default();
            self.running.insert(id, job.clone());
            self.submit_async(id, move || async move { ResultKind::SourcePrepared(prepare_source(workflow, Some(barrier), None, job.cancellation_flag()).await) });
            return Ok(0);
        };
        match session.take_source_decision(id.request) {
            Some(layer_ui::SourceDecision::Profile(profile)) => {
                let workflow = (*edit.workflow).clone();
                let job = CaptureControl::default();
                self.running.insert(id, job.clone());
                self.submit_async(id, move || async move { ResultKind::SourcePrepared(prepare_source(workflow, None, Some(profile), job.cancellation_flag()).await) });
                Ok(0)
            }
            Some(layer_ui::SourceDecision::Apply) => {
                let SourceEdit { mut workflow, device, .. } = self.sources.remove(&id).ok_or("No source edit is open")?;
                let current = device == session.engine().backend().snapshot_gpu()?.memory_device();
                workflow.commit(session, false, current)?;
                Ok(session.complete_document_request(id.request, Ok(true))?.regions)
            }
            Some(layer_ui::SourceDecision::Cancel) => {
                self.sources.remove(&id);
                Ok(session.complete_document_request(id.request, Ok(false))?.regions)
            }
            None => Ok(0),
        }
    }

    fn source_prepared(&mut self, id: RequestId, session: &mut Session, prepared: SourcePrepared, job: CaptureControl) -> Result<UiChange, String> {
        let SourcePrepared { mut workflow, description, image, clipped } = prepared;
        let edit = self.sources.get_mut(&id).ok_or("No source edit is open")?;
        let change = match session.source_dialog() {
            Some(_) => UiChange::default(),
            None => session.begin_source_dialog(id.request, workflow.adds_layer(), &workflow.original.interpretation, description)?,
        };
        let gpu = session.engine().backend().snapshot_gpu()?;
        let candidate = workflow.preview(session, image, job.is_cancelled(), edit.device == gpu.memory_device())?;
        let (project, context) = (workflow.project.clone(), workflow.context.clone());
        edit.workflow = workflow;
        self.running.insert(id, job.clone());
        self.submit_async(id, move || async move {
            ResultKind::SourceCompared(layer_host::delivery::compare_documents(gpu, [project, candidate], context, job).await, clipped)
        });
        Ok(change)
    }

    fn source_compared(&mut self, id: RequestId, session: &mut Session, images: Result<(Pixels, Pixels), String>, clipped: u64) -> Result<UiChange, String> {
        let edit = self.sources.get_mut(&id).ok_or("No source edit is open")?;
        let result = images.and_then(|(before, after)| {
            edit.workflow.comparison_completed()?;
            Ok([(0, before), (1, after)])
        });
        let rasterize = edit.rasterize;
        let result = result.map(|images| self.upload_comparison(id, clipped, images));
        session.source_dialog_prepared(id.request, rasterize.then_some(clipped > 0), result.err())
    }

    fn save_package(&mut self, id: RequestId, session: &mut Session, choice: Result<FileChoice, ServiceError>, staged: Option<StagedStoreWrite>) -> Result<UiChange, String> {
        let Some((_, Parked::Package { view, original, saving: Some(action), .. })) = self.parked.iter().find(|(k, _)| *k == id) else { return Err("No package choice is open".into()) };
        match choice.map(FileChoice::first) {
            Ok(Some(file)) => {
                let (view, original, preview, local) = (view.clone(), original.clone(), *action == layer_ui::PackageAction::ExportPreview, self.local_files.clone());
                let refusal = view.summary(session.localization()).destination_error.to_string();
                self.running.insert(id, CaptureControl::default());
                self.submit_async(id, move || async move { ResultKind::PackageSaved(write_package(&view, &original, &file, preview, &refusal, staged, &local).await) });
                Ok(UiChange::default())
            }
            Ok(None) => self.reprompt_package(id, session),
            Err(error) => {
                session.set_host_error(Some(String::from(error)));
                self.reprompt_package(id, session)
            }
        }
    }

    fn reprompt_package(&mut self, id: RequestId, session: &mut Session) -> Result<UiChange, String> {
        let Some((_, Parked::Package { saving, .. })) = self.parked.iter_mut().find(|(k, _)| *k == id) else { return Err("No package choice is open".into()) };
        *saving = None;
        Ok(UiChange { revision: session.state().revision, regions: layer_ui::regions::HOST, ..Default::default() })
    }

    pub(super) fn opened(&mut self, tabs: &mut Tabs, active: &mut Session, origin: OpenOrigin, result: Result<[u32; 2], String>,
    ) -> Result<Option<UiChange>, String> {
        self.opening -= 1;
        let mut batch = match origin {
            OpenOrigin::External(reply) => {
                let localized = result.map_err(|err| layer_ui::localize_psd_error(err, active.localization()));
                let _ = reply.send(localized);
                return Ok(None);
            }
            OpenOrigin::Request(batch) => batch,
        };
        let cancelled = self.running.get(&batch.id).is_some_and(CaptureControl::is_cancelled);
        if let Err(error) = result && !cancelled { batch.error.get_or_insert(error); }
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

    fn choose(&self, id: RequestId, chooser: Chooser) {
        self.choose_into(id, chooser, ResultKind::Picked);
    }

    fn choose_then(&self, id: RequestId, chooser: Chooser, then: impl FnOnce(Option<FileHandle>) -> ResultKind + Send + 'static) {
        let then: FileJob = Box::new(then);
        self.choose_into(id, chooser, move |result| ResultKind::Then(result, then));
    }

    fn choose_into(&self, id: RequestId, chooser: Chooser, picked: impl FnOnce(Result<FileChoice, ServiceError>) -> ResultKind + Send + 'static) {
        let stopped = self.owner.clone();
        self.worker.request(|| false, self.chooser_launch(id, chooser, picked), move |outcome| {
            if let Outcome::Failed(error) = outcome {
                stopped.send(OwnerMsg::HostCompleted(HostCompletion { id, result: ResultKind::Failed(error) }));
            }
        });
    }

    fn stage_chooser(&self, id: RequestId, chooser: Chooser, stage: impl FnOnce(&str) -> Result<StagedStoreWrite, String> + MaybeSend + 'static, package: bool) {
        self.submit(id, move || {
            let staged = match &chooser.request.mode { FileChooserMode::Save { name } => stage(name), _ => unreachable!() };
            ResultKind::ChooserStaged(chooser, staged, package)
        });
    }

    fn choose_staged_bytes(&self, id: RequestId, chooser: Chooser, bytes: Vec<u8>) {
        let empties = self.platform.capabilities().save_picker_empties_file;
        self.stage_chooser(id, chooser, move |name| StagedStoreWrite::stage_bytes(empties.then_some(name), &bytes), false);
    }

    fn choose_now(&self, id: RequestId, chooser: Chooser) {
        ctk_runtime::platform::run_detached("capy-file-chooser", self.chooser_launch(id, chooser, ResultKind::Picked));
    }

    fn chooser_launch(&self, id: RequestId, chooser: Chooser, picked: impl FnOnce(Result<FileChoice, ServiceError>) -> ResultKind + Send + 'static) -> impl FnOnce() + MaybeSend + 'static {
        let (owner, services, platform) = (self.owner.clone(), self.services.clone(), self.platform.clone());
        let Chooser { mut request, folder } = chooser;
        move || {
            let remembered = folder.and_then(|folder| Some((services.storage_roots().ok()??, folder)));
            let start = remembered.as_ref().and_then(|(roots, folder)| roots.remembered_folder(*folder))
                .or_else(|| folder.filter(|folder| folder.starts_in_downloads()).and_then(|_| services.downloads_dir()).filter(|path| path.is_dir()));
            if let Some(path) = start {
                request.folder = Some(FileHandle::local(path));
            }
            let _ = platform.choose_files(request, Box::new(move |result| {
                if let (Some((roots, folder)), Ok(FileChoice::Selected(files))) = (&remembered, &result)
                    && let Some(path) = files.first().and_then(|file| file.local_path()) {
                    let _ = roots.remember_folder(*folder, path);
                }
                owner.send(OwnerMsg::HostCompleted(HostCompletion { id, result: picked(result) }));
            }));
        }
    }

    fn export_step(&mut self, id: RequestId, repeat: Option<ExportRepeat>, session: &mut Session) -> Result<u32, String> {
        let request = id.request;
        let services = self.services.clone();
        if session.export_dialog_confirmed(request) {
            let localization = session.localization().clone();
            let recipe = session.export_dialog_recipe(request).map_err(|error| error.message(&localization))?;
            let psd_report = (recipe.format == ExportFormat::Psd)
                .then(|| session.export_dialog_psd_report(request).ok().flatten())
                .flatten();
            let repeat_location = (recipe.format == ExportFormat::Psd)
                .then(|| session.export_dialog_psd_repeat_location(request).ok().flatten())
                .flatten();
            let order = ExportOrder {
                source: session.export_dialog_source(request)?, barrier: None,
                recipe,
                remember: session.export_dialog_remember_write(request).ok(),
                psd_report,
            };
            self.choose_export(id, session, order, repeat_location)
        } else if self.dialogs.contains(&id) {
            if let Some(write) = session.take_export_preset_request(request) {
                let store = preset_store(services.as_ref(), session.localization());
                self.submit_async(id, move || async move {
                    let written = match (write, store) {
                        (Ok(write), Ok(store)) => store.replace(&write.expected, &write.next).await.map(|()| write),
                        (Err(error), _) | (_, Err(error)) => Err(error),
                    };
                    ResultKind::Preset(written)
                });
            }
            self.request_preview(id, session);
            Ok(0)
        } else if let Some(last) = repeat {
            let source = session.capture_project_export(request)?;
            let barrier = session.engine().backend().await_frames()?;
            if last.recipe.format == ExportFormat::Psd {
                let current_report = layer_psd::analyze_psd_export(&source.capture.artwork)
                    .map(|analysis| analysis.report)
                    .map_err(|error| error.to_string())?;
                let check = layer_ui::check_psd_export_repeat(last.psd_report.as_ref(), &current_report);
                if check.needs_confirmation() {
                    let color = source.composition().color;
                    let localization = session.localization().clone();
                    let recipe = last.recipe;
                    let repeat_location = (!check.extension_changed).then_some(last.location);
                    let new_losses = check.new_losses;
                    self.running.insert(id, CaptureControl::default());
                    self.submit_async(id, move || async move {
                        let presets = match services.export_presets() {
                            Ok(Some(store)) => store.read().await,
                            Ok(None) => Ok(ExportPresets::default()),
                            Err(error) => Err(error),
                        };
                        ResultKind::ExportPsdRepeat(Box::new(
                            barrier
                                .resolve()
                                .await
                                .and(presets)
                                .and_then(|presets| {
                                    presets
                                        .validate_profiles(color)
                                        .map_err(|error| error.preset_message(&localization))?;
                                    Ok(PsdRepeatPrompt {
                                        source,
                                        presets,
                                        recipe,
                                        new_losses,
                                        repeat_location,
                                    })
                                }),
                        ))
                    });
                    return Ok(0);
                }
                let order = ExportOrder {
                    source,
                    barrier: Some(barrier),
                    recipe: last.recipe,
                    remember: None,
                    psd_report: Some(current_report),
                };
                return self.choose_export(id, session, order, Some(last.location));
            }
            let order = ExportOrder { source, barrier: Some(barrier),
                recipe: last.recipe, remember: None, psd_report: None };
            self.choose_export(id, session, order, Some(last.location))
        } else {
            let source = session.capture_project_export(request)?;
            let barrier = session.engine().backend().await_frames()?;
            let color = source.composition().color;
            let localization = session.localization().clone();
            self.running.insert(id, CaptureControl::default());
            self.submit_async(id, move || async move {
                let presets = match services.export_presets() {
                    Ok(Some(store)) => store.read().await,
                    Ok(None) => Ok(ExportPresets::default()),
                    Err(error) => Err(error),
                };
                ResultKind::ExportSource(barrier.resolve().await.and(presets).and_then(|presets| {
                    presets.validate_profiles(color).map_err(|error| error.preset_message(&localization))?;
                    Ok((source, presets))
                }))
            });
            Ok(0)
        }
    }

    fn choose_export(&mut self, id: RequestId, session: &mut Session, order: ExportOrder, repeat: Option<DocumentLocation>) -> Result<u32, String> {
        let DocumentRequest::Export { name, .. } = session.document_request(id.request)? else { return Err("Not an export".into()) };
        let chooser = export_chooser(&order.recipe, order.psd_report.as_ref(), name, session);
        self.exports.insert(id, order);
        match repeat {
            Some(location) => {
                self.running.insert(id, CaptureControl::default());
                let file = self.platform.saved_file(&location.uri, &location.name);
                self.submit_async(id, move || async move { ResultKind::Reused(SaveDestination::writable(location, file).await, chooser) });
            }
            None => self.choose_destination(id, session, chooser)?,
        }
        Ok(0)
    }

    fn choose_destination(&mut self, id: RequestId, session: &mut Session, chooser: Chooser) -> Result<(), String> {
        if !self.platform.capabilities().save_picker_empties_file {
            self.running.insert(id, CaptureControl::default());
            self.choose(id, chooser);
            return Ok(());
        }
        self.stage_export(id, session, chooser)
    }

    fn choose_frozen_save(&mut self, id: RequestId, session: &mut Session, chooser: Chooser, frozen: FrozenSave) -> Result<(), String> {
        if !self.platform.capabilities().save_picker_empties_file {
            self.saves.entry(id).or_default().frozen = Some(frozen);
            self.running.insert(id, CaptureControl::default());
            self.choose(id, chooser);
            return Ok(());
        }
        let FileChooserMode::Save { name } = &chooser.request.mode else { return Err("Not a save".into()) };
        let (name, mode, owner) = (name.clone(), self.picked_save_mode(session), self.owner.clone());
        self.stage(id, session, chooser, move |job| async move {
            let staged = frozen.encode_staged(&name, job.cancellation_flag()).await?;
            let permit = if matches!(mode, PickedMode::Download) {
                Ok(WritePermit::not_a_save())
            } else {
                OwnerGuard { id, target: DoubtTarget::Unknown, owner, control: job.clone(), kept: None }
                    .protect(staged.fingerprint())
                    .await
            };
            if job.is_cancelled() {
                return Err("The save was cancelled".into());
            }
            Ok((staged, StagedOutput::Save(mode, permit)))
        });
        Ok(())
    }

    fn stage_export(&mut self, id: RequestId, session: &Session, chooser: Chooser) -> Result<(), String> {
        let name = match &chooser.request.mode { FileChooserMode::Save { name } => name.clone(), _ => return Err("Not an export".into()) };
        let ExportOrder { source, barrier, recipe, remember, psd_report } = self.exports.remove(&id).ok_or("Export was not prepared")?;
        let gpu = session.engine().backend().snapshot_gpu()?;
        let presets = self.services.export_presets()?;
        let (localization, worker, yielder) = (session.localization().clone(), self.export_worker.clone(), self.worker.turn_yielder());
        if let Some(lane) = &worker {
            self.worker_jobs.insert(id, lane.clone());
        }
        self.stage(id, session, chooser, move |job| async move {
            if let Some(barrier) = barrier { barrier.resolve().await?; }
            let (staged, reservations) = export_staged(gpu, source.capture, recipe.clone(), &name, job, worker, yielder).await.map_err(|reason| reason.message(&localization))?;
            Ok((staged, StagedOutput::Export(Box::new(StagedExport { recipe, psd_report, remember, presets, reservations }))))
        });
        Ok(())
    }

    fn stage<F: Future<Output = Result<(StagedStoreWrite, StagedOutput), String>> + 'static>(&mut self, id: RequestId, session: &Session, chooser: Chooser,
        build: impl FnOnce(CaptureControl) -> F + MaybeSend + 'static,
    ) {
        let job = CaptureControl::default();
        self.running.insert(id, job.clone());
        self.track(id, session);
        self.submit_async(id, move || async move { ResultKind::Staged(build(job).await.map(|(staged, output)| Staged { staged, output, chooser })) });
    }

    fn choose_staged(&mut self, id: RequestId, Staged { staged, output, mut chooser }: Staged) {
        chooser.request.staged = staged.path().map(Path::to_path_buf);
        self.running.insert(id, CaptureControl::default());
        self.choose_into(id, chooser, move |choice| ResultKind::StagedPicked(staged, output, choice));
    }

    fn write_staged(&mut self, id: RequestId, session: &mut Session, choice: Result<FileChoice, ServiceError>, staged: StagedStoreWrite, output: StagedOutput, cancelled: bool) {
        let (own, local, worker, loc) = (self.own_file_check(id.tab, session), self.local_files.clone(), self.web_psd_worker(), session.localization().clone());
        let picked = if cancelled { Ok(None) } else { choice.map_err(String::from).and_then(|c| c.first().map(|f| SaveDestination::chosen(&f, &loc).map(|d| (f, d))).transpose()) };
        let job = CaptureControl::default();
        self.running.insert(id, job.clone());
        match output {
            StagedOutput::Save(mode, permit) => {
                let fp = staged.fingerprint().clone();
                let (target, dest_loc, picker_err) = match picked { Ok(Some((f, d))) => (Some((f, staged)), Some(d.location), None), Ok(None) => (None, None, None), Err(e) => (None, None, Some(e)) };
                self.submit_async(id, move || async move {
                    let keep = target.as_ref().map(|(f, _)| f.clone());
                    let outcome = deliver_picked(target, own.as_ref(), Some(&fp), (mode, true), &ReadyGuard::new(permit), (&local, worker.as_ref()), job.cancellation_flag()).await;
                    ResultKind::Saved(map_picked_save(dest_loc, fp, mode, outcome, picker_err, &loc), keep, None)
                });
            }
            StagedOutput::Export(export) => {
                let StagedExport { recipe, psd_report, remember, presets, reservations } = *export;
                let (target, picker_err) = match picked.and_then(|p| p.map(|(f, d)| admit_export(session, id.request, &recipe, psd_report.as_ref(), &d).map(|()| (f, staged))).transpose()) {
                    Ok(t) => (t, None), Err(e) => (None, Some(e)),
                };
                let changed = layer_ui::DocumentDeliveryMessage::DestinationChanged.message(&loc).to_string();
                self.submit_async(id, move || async move {
                    let outcome = deliver_picked(target, own.as_ref(), None, (PickedMode::Export, true), &ReadyGuard::new(Ok(WritePermit::not_a_save())), (&local, worker.as_ref()), job.cancellation_flag()).await;
                    drop(reservations);
                    let own_doubt = outcome.own_doubt();
                    let written = match (picker_err, outcome.write) { (Some(e), _) => Err(e), (None, PickedWrite::Nothing) => Ok(false), (None, w) => w.into_non_save().map(|()| true).map_err(|e| if e == ServiceError::Changed { changed } else { e.to_string() }) };
                    let remembered = remember_presets(&written, remember, presets).await;
                    ResultKind::Exported(written, remembered, own_doubt)
                });
            }
        }
    }

    fn export_dialog_capabilities() -> ExportDialogCapabilities {
        ExportDialogCapabilities {
            profile_import: true,
            formats: vec![
                ExportFormat::Png,
                ExportFormat::Psd,
                ExportFormat::Svg,
                ExportFormat::Tiff,
                ExportFormat::Jpeg,
                ExportFormat::Webp,
                ExportFormat::PngHdr,
                ExportFormat::JpegHdr,
                ExportFormat::AvifHdr,
                ExportFormat::Exr,
            ],
        }
    }

    fn begin_dialog(&mut self, id: RequestId, session: &mut Session, source: DocumentExport, presets: ExportPresets) -> Result<UiChange, String> {
        let capabilities = Self::export_dialog_capabilities();
        let profiles = layer_ui::ExportForm::new_localized(session.engine().document(), session.localization()).profiles;
        session.begin_export_dialog(id.request, ExportDialogContext::new(source, capabilities, profiles), presets)?;
        self.dialogs.insert(id);
        self.request_preview(id, session);
        Ok(UiChange { revision: session.state().revision, regions: layer_ui::regions::HOST, ..Default::default() })
    }

    fn begin_psd_repeat_dialog(&mut self, id: RequestId, session: &mut Session, prompt: PsdRepeatPrompt) -> Result<UiChange, String> {
        let capabilities = Self::export_dialog_capabilities();
        let profiles = layer_ui::ExportForm::new_localized(session.engine().document(), session.localization()).profiles;
        session.begin_psd_repeat_dialog(
            id.request,
            ExportDialogContext::new(prompt.source, capabilities, profiles),
            prompt.presets,
            prompt.recipe,
            prompt.new_losses,
            prompt.repeat_location,
        )?;
        self.dialogs.insert(id);
        Ok(UiChange { revision: session.state().revision, regions: layer_ui::regions::HOST, ..Default::default() })
    }

    fn request_preview(&mut self, id: RequestId, session: &Session) {
        let Some(published) = session.export_dialog().filter(|published| published.id == id.request) else { return };
        if !published.view.show_comparison {
            if let Some(job) = self.preview.take() { job.control.cancel(); }
            return;
        }
        let revision = published.view.preview_revision;
        if self.preview.as_ref().is_some_and(|job| job.id == id && job.revision == revision) { return; }
        if let Some(job) = self.preview.take() { job.control.cancel(); }
        let (Ok(recipe), Ok(source), Ok(gpu)) = (session.export_dialog_recipe(id.request), session.export_dialog_source(id.request),
            session.engine().backend().snapshot_gpu()) else { return };
        let control = CaptureControl::default();
        let before = self.before.filter(|(shown, _)| *shown == id).map(|(_, transparent)| transparent);
        self.preview = Some(PreviewJob { id, revision, control: control.clone() });
        let owner = self.owner.clone();
        let cancel = control.clone();
        self.previews.request_async(move || cancel.is_cancelled(), move || layer_host::delivery::compare(gpu, source.capture, recipe, control, before), move |outcome| {
            let images = match outcome {
                Outcome::Done(images) => images,
                Outcome::Failed(error) => Err(error.into()),
                Outcome::Cancelled => return,
            };
            owner.send(OwnerMsg::HostCompleted(HostCompletion { id, result: ResultKind::Preview(revision, images) }));
        });
    }

    fn show_preview(&mut self, id: RequestId, revision: u64, images: Result<Comparison, ColorFeatureError>) -> Option<ExportDialogPreview> {
        if self.preview.as_ref().is_none_or(|job| job.id != id || job.revision != revision || job.control.is_cancelled()) { return None; }
        let Ok(Comparison { before, after, preview }) = images else {
            self.preview = None;
            return None;
        };
        if before.is_some() { self.before = Some((id, preview.transparent)); }
        self.upload_comparison(id, revision, before.map(|before| (0, before)).into_iter().chain([(1, after)]));
        Some(preview)
    }

    fn upload_comparison(&self, id: RequestId, revision: u64, images: impl IntoIterator<Item = (u64, Pixels)>) {
        for (index, ([width, height], rgba)) in images {
            let texture_id = layer_ui_app::TextureNamespace::Comparison.texture(index);
            let _ = self.comp.send(CompMsg::UploadTexture {
                key: TextureKey { namespace: layer_ui_app::TextureNamespace::Comparison.id(), id: texture_id, sub_id: u64::from(id.request), revision },
                pool: TexturePoolSpec::Direct { texture_id }, width, height, rgba,
            });
        }
    }

    fn begin_export(&mut self, id: RequestId, session: &mut Session, destination: SaveDestination, job: CaptureControl) -> Result<(), String> {
        let order = self.exports.remove(&id).ok_or("Export was not prepared")?;
        let own = self.own_file_check(id.tab, session);
        admit_export(session, id.request, &order.recipe, order.psd_report.as_ref(), &destination)?;
        let gpu = session.engine().backend().snapshot_gpu()?;
        let presets = self.services.export_presets()?;
        let localization = session.localization().clone();
        self.running.insert(id, job.clone());
        self.track(id, session);
        let (local, worker, psd_worker, yielder) = (self.local_files.clone(), self.export_worker.clone(), self.web_psd_worker(), self.worker.turn_yielder());
        if let Some(lane) = &worker {
            self.worker_jobs.insert(id, lane.clone());
        }
        self.submit_async(id, move || write_export(gpu, order, (destination.target, own, local), job, presets, localization, (worker, psd_worker, yielder)));
        Ok(())
    }

    fn open_link(&self, id: RequestId, url: &str) {
        let owner = self.owner.clone();
        self.platform.open_uri(url, Box::new(move |result| {
            owner.send(OwnerMsg::HostCompleted(HostCompletion { id, result: ResultKind::Action(result.map_err(String::from)) }));
        }));
    }

    fn submit(&self, id: RequestId, job: impl FnOnce() -> ResultKind + MaybeSend + 'static) {
        let (cancelled, done) = self.completion(id);
        self.worker.request(cancelled, job, done);
    }

    fn submit_async<F: Future<Output = ResultKind> + 'static>(&self, id: RequestId, job: impl FnOnce() -> F + MaybeSend + 'static) {
        let (cancelled, done) = self.completion(id);
        self.worker.request_async(cancelled, job, done);
    }

    fn completion(&self, id: RequestId) -> (impl Fn() -> bool + MaybeSend + 'static, impl FnOnce(Outcome<ResultKind>) + MaybeSend + 'static) {
        let owner = self.owner.clone();
        let control = self.running.get(&id).cloned();
        (move || control.as_ref().is_some_and(CaptureControl::is_cancelled), move |outcome| {
            let result = match outcome {
                Outcome::Done(result) => result,
                Outcome::Cancelled => ResultKind::Cancelled,
                Outcome::Failed(error) => ResultKind::Failed(error),
            };
            owner.send(OwnerMsg::HostCompleted(HostCompletion { id, result }));
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn dispatch(&mut self, tabs: &layer_ui::DocumentTabs, session: &mut Session, shell: &dyn ShellHandle, screen: Option<ScreenInfo>, untitled_override: Option<u64>,
        fallback_gpu: Option<SnapshotGpu>, mut prepare_gallery_save: impl FnMut(u64, &Session) -> Option<GallerySavePlan>,
    ) -> Result<u32, String> {
        let (tab, untitled) = (tabs.selected(), untitled_override.unwrap_or_else(|| tabs.upcoming()));
        let mut regions = super::service_window_requests(session, shell, tabs, &self.owner)?;
        let drawing = session.engine().document().owner;
        let (mut new, mut copies, mut exports, mut colors, mut parked, mut sources, mut prompts, mut saves) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut changes = Vec::new();
        regions |= self.service_profiles(tab, drawing, session);
        self.parked.retain(|(id, _)| id.tab != tab || (id.drawing == drawing && session.state().requests.iter().any(|req| req.id == id.request)));
        let stale_saves: Vec<_> = self.saves.keys()
            .filter(|id| id.tab == tab && id.drawing == drawing && !self.running.contains_key(id) && !self.parked.iter().any(|(k, _)| k == *id))
            .copied()
            .collect();
        for id in stale_saves {
            self.end_save(id, false);
        }
        if !std::mem::replace(&mut self.papers_listed, true) && let Some(store) = self.services.paper_store().ok().flatten() {
            let task = PaperTask::with_store(session, None, store)?;
            self.submit_async(RequestId { tab, drawing, request: 0 }, move || async move {
                let (papers, tips) = task.list_library().await;
                ResultKind::PaperLibrary(Box::new(task), papers, tips)
            });
        }
        for req in &session.state().requests {
            let id = RequestId { tab, drawing, request: req.id };
            if self.running.contains_key(&id) { continue; }
            if self.is_parked(&id) {
                parked.push(id);
                continue;
            }
            let services = self.services.clone();
            match &req.kind {
                HostRequestKind::SaveSettings { settings } => {
                    if self.settings_saving.is_some() {
                        continue;
                    }
                    self.save_settings(id, settings, session);
                }
                HostRequestKind::Document { request: DocumentRequest::Save { .. } } => {
                    saves.push(id);
                    continue;
                }
                HostRequestKind::Document { request: request @ (DocumentRequest::Open | DocumentRequest::Place) } => match self.drops.remove(&id) {
                    Some(Dropped::Files(files, center, destination)) => self.owner.send(OwnerMsg::HostCompleted(HostCompletion { id, result: ResultKind::Dropped(files, center, destination) })),
                    _ => self.choose_now(id, document_chooser(request, session)),
                },
                HostRequestKind::Document { request: request @ DocumentRequest::ImportLookup { .. } } => self.choose(id, document_chooser(request, session)),
                HostRequestKind::Document { request: DocumentRequest::New } => {
                    new.push(id);
                    continue;
                }
                HostRequestKind::Document { request: DocumentRequest::Properties } if session.document_properties().is_none() => {
                    let info = layer_ui::DocumentInfo::capture(&session.document_snapshot()?);
                    self.submit(id, move || ResultKind::Properties(info.inspect()));
                }
                HostRequestKind::Document { request: DocumentRequest::Export { repeat, .. } } => {
                    exports.push((id, repeat.clone()));
                    continue;
                }
                HostRequestKind::ExportKeymap { name, text } => self.choose_staged_bytes(id, keymap_chooser(session, Some(name)), text.as_bytes().to_vec()),
                HostRequestKind::ImportKeymap => {
                    let localization = session.localization().clone();
                    self.choose_then(id, keymap_chooser(session, None), move |file| ResultKind::Keymap(file.map_or(Ok(None), |file| read_keymap(&file, &localization))));
                }
                HostRequestKind::AddFont => self.choose_into(id, font_chooser(session), ResultKind::FontPicked),
                HostRequestKind::UseDeviceFonts => {
                    let fonts = self.fonts.clone();
                    self.submit_async(id, move || async move { fonts.list_device(true).await; ResultKind::DeviceFonts });
                }
                HostRequestKind::LoadCredits => {
                    let packaged = services.packaged_files();
                    self.submit_async(id, move || async move {
                        let document = match packaged {
                            Some(files) => files
                                .read(layer_ui::CREDITS_FILE_NAME)
                                .await
                                .ok()
                                .and_then(|bytes| layer_ui::parse_credits(&bytes)),
                            None => None,
                        };
                        ResultKind::Credits(document)
                    });
                }
                HostRequestKind::LoadSelectionModel => {
                    let packaged = services.packaged_files();
                    self.submit_async(id, move || async move {
                        let bytes = match packaged {
                            Some(files) => files.read(layer_ui::SELECTION_MODEL_FILE_NAME).await.ok(),
                            None => None,
                        };
                        ResultKind::SelectionModel(bytes)
                    });
                }
                HostRequestKind::Document { request: DocumentRequest::RasterizeSource { .. } | DocumentRequest::RepairSourceProfile { .. } } => {
                    sources.push(id);
                    continue;
                }
                HostRequestKind::Document { request: DocumentRequest::ChangeColor { .. } | DocumentRequest::ColorHistory { .. } } => {
                    changes.push(id);
                    continue;
                }
                HostRequestKind::Document { request: DocumentRequest::Copy { .. } } => copies.push(id),
                HostRequestKind::Document { request: DocumentRequest::Paste { .. } } => self.read_clipboard(id),
                HostRequestKind::ColorSlot { .. } | HostRequestKind::PropertyColor { .. } | HostRequestKind::GradientColor { .. } => {
                    colors.push(req.id);
                    continue;
                }
                HostRequestKind::PaletteCommand { command: PaletteCommand::ImportPalette } => {
                    let fallback = session.localization().text(layer_ui::MessageId::CREATION_PALETTE_IMPORTED);
                    self.choose_then(id, palette_chooser(session, None), move |file| ResultKind::Palette(file.map_or(Ok(None), |file| import_palette(&file, &fallback))));
                }
                HostRequestKind::PaletteCommand { command: PaletteCommand::ExportPalette { id: palette, format } } => {
                    match session.state().color_library.export_palette(*palette, *format) {
                        Ok(export) => self.choose_staged_bytes(id, palette_chooser(session, Some((export.file_name, *format))), export.bytes),
                        Err(error) => self.submit(id, move || ResultKind::Action(Err(error))),
                    }
                }
                HostRequestKind::PaletteCommand { .. } => {
                    prompts.push(req.id);
                    continue;
                }
                HostRequestKind::OpenLink { link } => self.open_link(id, link.url()),
                HostRequestKind::Paper { request } => {
                    let localization = session.localization().clone();
                    let unavailable = || localization.text(layer_ui::MessageId::DOCUMENTS_ERROR_CANVAS_UNAVAILABLE).to_string();
                    let task = self.services.paper_store().ok().flatten().ok_or_else(unavailable)
                        .and_then(|store| PaperTask::with_store(session, Some(req.id), store));
                    let decode = self.services.photo_decoder();
                    match task {
                        Ok(task) if task.imports() => self.choose_into(id, paper_chooser(&localization, request), move |choice| {
                            ResultKind::PaperPicked(Box::new(task), choice, decode)
                        }),
                        Ok(task) => self.submit_async(id, move || async move {
                            let result = task.work_async(None::<(std::io::Cursor<&[u8]>, &str)>, &AtomicBool::new(false), decode).await;
                            ResultKind::Paper(Box::new(task), result, false)
                        }),
                        Err(error) => self.submit(id, move || ResultKind::Action(Err(error))),
                    }
                }
                HostRequestKind::BrushLibrary { request } => match request {
                    BrushLibraryHostRequest::PickImport => match self.drops.remove(&id) {
                        Some(Dropped::Brushes(files, mixed)) => self.owner.send(OwnerMsg::HostCompleted(HostCompletion { id, result: ResultKind::BrushPicked { choice: Ok(FileChoice::Selected(files)), mixed } })),
                        _ => {
                            let loc = session.localization();
                            let title = loc.text(layer_ui::MessageId::BRUSH_LIBRARY_IMPORT);
                            let chooser = Chooser { folder: Some(ChooserFolder::Artwork), request: FileChooserRequest {
                                mode: FileChooserMode::Open { multiple: true }, title: title.clone(),
                                accept_label: loc.text(layer_ui::MessageId::DOCUMENTS_IMPORT_ACCEPT),
                                filters: vec![FileFilter { name: title, extensions: vec!["capybrushes", "abr", "sut", "sutg", "brush", "brushset"] }], folder: None, staged: None,
                            } };
                            self.choose_into(id, chooser, move |choice| ResultKind::BrushPicked { choice, mixed: false });
                        }
                    },
                    BrushLibraryHostRequest::CommitRestoreBackup { token, mode } => {
                        let (loc, mode, yielder) = (session.localization().clone(), *mode, self.worker.turn_yielder());
                        let staged = self.staged_backup.take().filter(|(t, _)| *t == *token).map(|(_, f)| f);
                        self.submit_async(id, move || async move {
                            let Some(mut read) = staged else { return ResultKind::BrushAssetsAdmitted(Err("Brush restore session expired".into())); };
                            let skipped = skipped_brushes(&mut read, &loc).collect();
                            ResultKind::BrushAssetsAdmitted(admit_brush_assets(services.as_ref(), read.pictures, &loc, &CaptureControl::default(), yielder).await.map(|_| BrushLibraryAction::CommitRestoreBackup { pack: Box::new(read.pack), mode, skipped }))
                        });
                    }
                    BrushLibraryHostRequest::Export { target } => {
                        let (tools, loc, target) = (session.editing_state().tools, session.localization().clone(), target.clone());
                        let (title, fallback) = match target {
                            BrushExportTarget::LibraryBackup => (layer_ui::MessageId::BRUSH_LIBRARY_EXPORT_BACKUP, "Brushes Backup"),
                            BrushExportTarget::Library { .. } => (layer_ui::MessageId::BRUSH_LIBRARY_EXPORT_LIBRARY, "Brushes"),
                            BrushExportTarget::Brush { .. } | BrushExportTarget::Set { .. } => (layer_ui::MessageId::BRUSH_LIBRARY_EXPORT_SET, "Brushes"),
                        };
                        let (title, accept) = (loc.text(title), loc.text(layer_ui::MessageId::COMMON_SAVE));
                        self.submit_async(id, move || async move {
                            let mut name = format!("{fallback}.capybrushes");
                            let result = async {
                                let pack = tools.capture_brush_pack(&target, &loc)?;
                                name = sanitize_export_filename(pack.name.as_deref().unwrap_or(fallback), fallback, "capybrushes");
                                let pngs = load_brush_pictures(services.as_ref(), pack.pictures().into_iter().map(|(name, kind)| (kind, name))).await?;
                                let mut bytes = Vec::new();
                                write_capybrushes(&mut bytes, &pack, |_, name| pngs.get(name).cloned().ok_or(BrushImportRefusal::MissingAsset))
                                    .map_err(|e| e.message(&loc))?;
                                Ok(bytes)
                            }.await;
                            ResultKind::BrushExportReady { name, ext: "capybrushes", title, accept, result }
                        });
                    }
                    BrushLibraryHostRequest::ExportAbr { target } => {
                        let (tools, loc, target) = (session.editing_state().tools, session.localization().clone(), target.clone());
                        let (title, accept) = (loc.text(layer_ui::MessageId::BRUSH_LIBRARY_EXPORT_ABR_TITLE), loc.text(layer_ui::MessageId::COMMON_SAVE));
                        self.submit_async(id, move || async move {
                            let fallback = "Brushes";
                            let mut name = format!("{fallback}.abr");
                            let result = async {
                                let pack = tools.capture_abr_pack(&target, &loc)?;
                                name = sanitize_export_filename(pack.name.as_deref().unwrap_or(fallback), fallback, "abr");
                                let pngs = load_brush_pictures(services.as_ref(), pack.abr_assets()).await?;
                                export_abr(&pack, |_, name| pngs.get(name).cloned().ok_or(BrushImportRefusal::MissingAsset))
                                    .map_err(|e| e.message(&loc))
                            }.await;
                            ResultKind::BrushExportReady { name, ext: "abr", title, accept, result }
                        });
                    }
                },
                _ => continue,
            }
            self.running.insert(id, CaptureControl::default());
        }
        let open: Vec<_> = new.iter().chain(exports.iter().map(|(id, _)| id)).copied().collect();
        self.dialogs.retain(|id| id.tab != tab || id.drawing != drawing || open.contains(id));
        if let Some(job) = self.preview.take_if(|job| !self.dialogs.contains(&job.id)) { job.control.cancel(); }
        for id in saves {
            regions |= layer_ui::regions::DOCUMENT | layer_ui::regions::COMMANDS;
            if let Err(error) = self.start_save(id, session, fallback_gpu.clone(), &mut prepare_gallery_save) {
                let shown = self.save_refused(id.tab, error);
                regions |= session.complete_document_request(id.request, shown.map_or(Ok(false), Err))?.regions;
                self.end_save(id, true);
            }
        }
        for (id, repeat) in exports {
            regions |= match self.export_step(id, repeat, session) {
                Ok(regions) => regions,
                Err(error) => session.complete_document_request(id.request, Err(error))?.regions,
            };
        }
        for request in colors {
            regions |= session.dispatch(UiAction::ColorEditor { action: ColorEditorDialogAction::Open { request } })?.regions;
        }
        for request in prompts {
            regions |= session.dispatch(UiAction::PalettePrompt { action: PalettePromptAction::Open { request } })?.regions;
        }
        for id in new {
            if session.new_drawing_order().is_some() && session.new_drawing_view().is_none() {
                self.dialogs.remove(&id);
                regions |= self.create(id, session)?;
            } else if self.dialogs.insert(id) {
                regions |= session.dispatch(UiAction::OpenNewDrawing { screen, untitled })?.regions;
            } else if session.new_drawing_view().is_none() {
                self.dialogs.remove(&id);
                regions |= self.create(id, session)?;
            }
        }
        for id in copies { self.copy(session, id); }
        self.sources.retain(|id, _| id.tab != tab || id.drawing != drawing || session.state().requests.iter().any(|req| req.id == id.request));
        for id in sources {
            regions |= match self.source_step(id, session) {
                Ok(regions) => regions,
                Err(error) => {
                    self.sources.remove(&id);
                    session.complete_document_request(id.request, Err(error))?.regions
                }
            };
        }
        let live: Vec<_> = session.state().requests.iter().map(|req| req.id).collect();
        let stale: Vec<_> = self.colors.keys().filter(|id| id.tab == tab && id.drawing == drawing && !live.contains(&id.request)).copied().collect();
        for id in stale { self.forget_color(&id); }
        for id in changes {
            regions |= match self.color_step(id, session) {
                Ok(regions) => regions,
                Err(error) => {
                    self.forget_color(&id);
                    session.complete_document_request(id.request, Err(error))?.regions
                }
            };
        }
        for id in parked {
            if let Some(decision) = session.take_import_decision(id.request) { regions |= self.resume(id, decision, session)?; }
        }
        regions |= self.sync_parked_prompt(tab, drawing, session)?.regions;
        Ok(regions)
    }

    pub(super) fn serve_save(&mut self, tab: u64, session: &mut Session, fallback_gpu: Option<SnapshotGpu>,
        prepare_gallery_save: impl FnOnce(u64, &Session) -> Option<GallerySavePlan>,
    ) -> Result<(), String> {
        let Some(request) = session.state().requests.iter().find(|req| matches!(req.kind, HostRequestKind::Document { request: DocumentRequest::Save { .. } })).map(|req| req.id) else { return Ok(()) };
        let id = RequestId { tab, drawing: session.engine().document().owner, request };
        self.start_save(id, session, fallback_gpu, prepare_gallery_save).or_else(|error| {
            let ended = session.complete_document_request(request, Ok(false))?;
            session.defer_publication(ended);
            self.end_save(id, true);
            Err(error)
        })
    }

    fn start_save(&mut self, id: RequestId, session: &mut Session, fallback_gpu: Option<SnapshotGpu>,
        prepare_gallery_save: impl FnOnce(u64, &Session) -> Option<GallerySavePlan>,
    ) -> Result<(), String> {
        let request = session.document_request(id.request)?;
        let DocumentRequest::Save { location, save_as, .. } = request else { return Err("Not a save".into()) };
        if !save_as && session.state().document_file.origin.is_gallery() {
            let plan = prepare_gallery_save(id.tab, session).ok_or_else(|| session.localization().text(layer_ui::MessageId::COMMON_ACTION_FAILED).to_string())?;
            return self.save_gallery(session, id, plan);
        }
        let chooser = (!self.saved_by_run(id.tab)).then(|| document_chooser(request, session));
        let kept = (!*save_as).then_some(location.as_ref()).flatten().and_then(|loc| {
            self.kept.get(&id.tab).filter(|k| k.drawing == id.drawing && k.location == *loc)
                .map(|k| k.file.clone())
                .or_else(|| self.platform.saved_file(&loc.uri, &loc.name))
        });
        let bound = (!*save_as).then(|| session.save_expected().filter(|(loc, _)| Some(loc) == location.as_ref()).and_then(|(loc, expected)| {
            kept.map(|file| SaveDestination { location: loc.clone(), target: SaveTarget::Handle(file), expected: Some(expected.clone()) })
                .or_else(|| loc.local_path().is_some().then(|| SaveDestination::existing(loc, expected)))
        })).flatten();
        let project = session.capture_project_save(id.request)?;
        let frozen = FrozenSave::Capture(Box::new(PackageCapture::new_with_gpu(session, project, fallback_gpu)?));
        let Some(destination) = bound else {
            let chooser = chooser.ok_or_else(|| open_to_save(session.state().document_file.title(), session.localization()))?;
            self.saves.insert(id, HostSave::default());
            return self.choose_frozen_save(id, session, chooser, frozen).inspect_err(|_| drop(self.saves.remove(&id)));
        };
        let job = CaptureControl::default();
        self.saves.insert(id, HostSave::default());
        self.running.insert(id, job.clone());
        self.track(id, session);
        self.save_frozen(session, id, destination, chooser, frozen, job);
        Ok(())
    }

    fn create(&mut self, id: RequestId, session: &mut Session) -> Result<u32, String> {
        let Some(order) = session.take_new_drawing_order() else { return Ok(session.complete_document_request(id.request, Ok(false))?.regions) };
        let localization = session.localization().clone();
        let budget = self.memory_budget.clone();
        self.running.insert(id, CaptureControl::default());
        let batch = OpenBatch { id, rest: Vec::new().into_iter(), error: None, name: Some(order.name.clone()) };
        self.load(OpenOrigin::Request(batch), None, move |_, _| order.project(order.paper.fallback(), &localization, budget).map(|drawing| Opened::Drawing(Box::new(OpenedDrawing::new_drawing(drawing)))));
        Ok(0)
    }

    pub(super) fn cancel(&mut self, job: u64) -> Option<u64> {
        let id = self.progress.iter().find(|(_, progress)| progress.job == job).map(|(&id, _)| id)?;
        self.running.get(&id)?.cancel();
        if let Some(lane) = self.worker_jobs.remove(&id)
            && !self.psd_worker.as_ref().is_some_and(|psd| Arc::ptr_eq(psd, &lane) && Arc::strong_count(&self.psd_probes) > 1)
            && !self.worker_jobs.values().any(|other| Arc::ptr_eq(other, &lane))
        {
            lane.cancel();
        }
        Some(id.tab)
    }

    fn save_frozen(&self, session: &Session, id: RequestId, destination: SaveDestination, chooser: Option<Chooser>, frozen: FrozenSave, job: CaptureControl) {
        let file = match &destination.target { SaveTarget::Handle(file) => Some(file.clone()), SaveTarget::Path(_) => None };
        let mode = self.picked_save_mode(session);
        let guard: Box<dyn SaveGuard> = if destination.expected.is_none() && matches!(mode, PickedMode::Download) {
            Box::new(ReadyGuard::new(Ok(WritePermit::not_a_save())))
        } else {
            let target = if matches!(mode, PickedMode::Copy) {
                DoubtTarget::Unknown
            } else {
                DoubtTarget::Location { location: destination.location.clone() }
            };
            let kept = self.gallery.clone().zip(file.as_ref().filter(|_| destination.expected.is_some()).map(|file| file.uri().to_owned()));
            Box::new(OwnerGuard { id, target, owner: self.owner.clone(), control: job.clone(), kept })
        };
        let host = SaveHost {
            device_name: self.device_name.clone(),
            local_files: self.local_files.clone(),
            worker: self.web_psd_worker(),
            chooser,
            own: destination.expected.is_none().then(|| self.own_file_check(id.tab, session)).flatten(),
            mode,
            guard,
        };
        let save = CapturedSave::from_frozen(frozen, destination, session.localization().clone(), host);
        self.submit_async(id, move || async move {
            ResultKind::Saved(save.write_async(job.cancellation_flag()).await, file, None)
        });
    }

    fn save_gallery(&mut self, session: &mut Session, id: RequestId, plan: GallerySavePlan) -> Result<(), String> {
        let GallerySavePlan { lane, backend, active, stack, desired_name, snapshot_gpu } = plan;
        let known_fps = session.known_destination_fingerprints();
        let project = session.capture_project_save(id.request)?;
        let package = PackageCapture::new_with_gpu(session, project, snapshot_gpu)?;
        let meta = layer_host::gallery::ThumbMeta { canvas_size: Some(active.canvas_size), has_import_report: active.has_import_report, has_import_notes: active.has_import_notes };
        let mut place = (active.target.clone(), active.folder.clone(), stack, desired_name);
        let job = CaptureControl::default();
        self.running.insert(id, job.clone());
        self.saves.insert(id, HostSave { gallery: Some(active), ..Default::default() });
        self.track(id, session);
        let (owner, device_name, sent) = (self.owner.clone(), self.device_name.clone(), Arc::new(AtomicBool::new(false)));
        let (sent_body, sent_done, control, cancel_check) = (Arc::clone(&sent), sent, job.clone(), job);
        let owner_done = owner.clone();
        lane.request_async(
            move || cancel_check.is_cancelled(),
            move || async move {
                let send = |result| { sent_body.store(true, Ordering::Release); owner.send(OwnerMsg::HostCompleted(HostCompletion { id, result })); };
                let fail = |e, thumb| {
                    send(ResultKind::Saved(Err(SaveFailure::Untouched), None, Some(Box::new(GallerySaveReply { result: Err(layer_host::gallery::GalleryBackendError::Io(e)), preview_thumb: thumb }))));
                };
                let (preview_thumb, prepared, packaged) = match package.prepare_gallery(control.cancellation_flag()).await {
                    Ok(v) => v,
                    Err(e) => return fail(e, None),
                };
                if control.is_cancelled() { return send(ResultKind::Cancelled); }
                let prepared = Arc::new(prepared);
                let result = loop {
                    let (target, folder, stack, desired_name) = &place;
                    let write = match gallery_writer(Arc::clone(&prepared), control.clone()).await { Ok(w) => w, Err(e) => return fail(e, preview_thumb) };
                    let result = match target {
                        Some(target) => {
                            let guard = OwnerGuard {
                                id,
                                target: DoubtTarget::Gallery(target.clone()),
                                owner: owner.clone(),
                                control: control.clone(),
                                kept: None,
                            };
                            backend.write_package(target, WriteTo::Over { known: &known_fps, guard: &guard }, &device_name, control.cancellation_flag(), write).await
                        }
                        None => match backend.create_unique_entry(folder, stack.as_deref(), desired_name).await {
                            Ok(target) => backend.write_package(&target, WriteTo::New, &device_name, control.cancellation_flag(), write).await,
                            Err(e) => Err(e),
                        },
                    };
                    let (Some(gone), Err(layer_host::gallery::GalleryBackendError::NotFound(_))) = (target, &result) else { break result };
                    let Some(mut plan) = SaveGone::ask(id, gone.clone(), &owner, &control).await else { break result };
                    if let Some(stack) = &plan.stack && !backend.has_folder(&gone.folder, stack).await { plan.stack = None; }
                    place = (plan.active.target, plan.active.folder, plan.stack, plan.desired_name);
                };
                let (target, folder, _, desired_name) = place;
                let original_name = target.as_ref().map_or(desired_name, |r| layer_ui::gallery::capy_file_stem(r.entry.file_name()).to_owned());
                let written = result.as_ref().ok().map(|s| (s.id.clone(), s.modified_ms, s.bytes));
                let save_result = map_gallery_save(&folder, target.as_ref(), &original_name, &result);
                send(ResultKind::Saved(save_result, None, Some(Box::new(GallerySaveReply { result, preview_thumb }))));
                if let Some((saved_id, modified_ms, bytes)) = written { backend.put_thumbnail(&saved_id, modified_ms, bytes, meta, packaged, true).await; }
            },
            move |outcome| if !sent_done.load(Ordering::Acquire) {
                let result = match outcome { Outcome::Done(()) => return, Outcome::Cancelled => ResultKind::Cancelled, Outcome::Failed(e) => ResultKind::Failed(e) };
                owner_done.send(OwnerMsg::HostCompleted(HostCompletion { id, result }));
            },
        );
        Ok(())
    }

    pub(super) fn complete(&mut self, tabs: &mut Tabs, active: &mut Session, completion: HostCompletion) -> Result<HostComplete, String> {
        let id = completion.id;
        let mut out = HostComplete::default();
        let result = self.complete_inner(tabs, active, completion, &mut out);
        if !self.running.contains_key(&id) && !self.is_parked(&id) {
            self.end_save(id, result.is_ok());
        }
        out.checkpoint |= self.take_checkpoint_needed();
        out.change = result?;
        Ok(out)
    }

    fn complete_inner(&mut self, tabs: &mut Tabs, active: &mut Session, completion: HostCompletion, out: &mut HostComplete,
    ) -> Result<Option<UiChange>, String> {
        let id = completion.id;
        if let ResultKind::SettingsLoaded { generation, saved } = completion.result {
            self.settings_reload_in_flight = false;
            if generation != self.settings_gen || self.settings_saving.is_some() || self.has_pending_settings_save(tabs, active) {
                return Ok(None);
            }
            let Some(text) = saved else { return Ok(None) };
            let loaded = layer_ui::Settings::restore_for(active.state().platform, &text, active.localization());
            self.settings_base = loaded.clone();
            if loaded == active.state().settings {
                return Ok(None);
            }
            return Ok(Some(active.dispatch(UiAction::RestoreSettings { settings: Box::new(loaded) })?));
        }
        if let ResultKind::SettingsSaved { result } = completion.result {
            let saving = self.settings_saving.take();
            let Some(((_, attempted), _)) = saving.zip(self.retire(&id)) else { return Ok(None) };
            let (error, merged_text) = match result {
                Ok(text) => (None, Some(text)),
                Err(error) => (Some(error), None),
            };
            let mut change = UiChange::default();
            if let Some((session, selected)) = requester(tabs, active, id) {
                let done = session.dispatch(UiAction::CompleteRequest { id: id.request, error })?;
                if selected { change = done; }
            }
            if let Some(text) = merged_text {
                if self.has_pending_settings_save(tabs, active) {
                    self.settings_base = *attempted;
                } else {
                    let merged = layer_ui::Settings::restore_for(active.state().platform, &text, active.localization());
                    self.settings_base = merged.clone();
                    if merged != active.state().settings {
                        let restored = active.dispatch(UiAction::RestoreSettings { settings: Box::new(merged) })?;
                        change = change.merged(restored);
                    }
                }
            }
            if change.regions == 0 && change.revision == 0 && active.state().requests.iter().any(|r| matches!(r.kind, HostRequestKind::SaveSettings { .. })) {
                change.regions = layer_ui::regions::HOST;
                change.revision = active.state().revision;
            }
            return Ok((change.regions != 0 || change.revision != 0).then_some(change));
        }
        if let ResultKind::PaperLibrary(task, papers, tips) = completion.result {
            let papers = task.adopt(active, papers, false)?;
            return Ok(task.adopt(active, tips, false)?.or(papers));
        }
        let completion = match completion.result {
            ResultKind::ChooserStaged(mut chooser, Ok(staged), package) => {
                chooser.request.staged = staged.path().map(Path::to_path_buf);
                self.choose_into(id, chooser, move |choice| if package { ResultKind::PackagePicked(staged, choice) } else { ResultKind::ExportBytesChosen { staged, choice } });
                return Ok(None);
            }
            ResultKind::ChooserStaged(_, Err(e), false) => ResultKind::ExportPackageDone(Err(e)),
            ResultKind::ChooserStaged(_, Err(e), true) => ResultKind::PackageSaved(Err(e)),
            ResultKind::ExportBytesChosen { staged, choice } => {
                match choice.map(FileChoice::first) {
                    Ok(Some(file)) => {
                        let (local, worker) = (self.local_files.clone(), self.uses_web_worker().then(|| self.psd_worker.clone()).flatten());
                        self.submit_async(id, move || async move {
                            ResultKind::ExportPackageDone(deliver_verified(&file, staged, &local, worker.as_ref()).await.map_err(String::from))
                        });
                        return Ok(None);
                    }
                    Ok(None) => ResultKind::ExportPackageDone(Ok(())),
                    Err(e) => ResultKind::ExportPackageDone(Err(e.into())),
                }
            }
            result => result,
        };
        if let ResultKind::ExportPackageDone(result) = completion {
            if id.request == 0 { return result.map(|()| None); }
            let Some(_) = self.retire(&id) else { return Ok(None) };
            let Some((session, selected)) = requester(tabs, active, id) else { return Ok(None) };
            let change = session.dispatch(UiAction::CompleteRequest { id: id.request, error: result.err() })?;
            return Ok(selected.then_some(change));
        }
        let completion = match completion {
            ResultKind::Preview(revision, images) => {
                let Some(preview) = self.show_preview(id, revision, images) else { return Ok(None) };
                let Some((session, selected)) = requester(tabs, active, id) else { return Ok(None) };
                let change = session.dispatch(UiAction::ExportDialog { id: id.request, action: ExportDialogAction::Preview { value: preview } })?;
                return Ok(selected.then_some(change));
            }
            ResultKind::Color(color::ColorResult::Compared(revision, result)) => return self.color_compared(tabs, active, id, revision, result),
            ResultKind::Profiles(result) => return self.profile_result(active, id, result),
            ResultKind::Preset(result) => {
                let Some((session, selected)) = requester(tabs, active, id) else { return Ok(None) };
                let action = ExportDialogAction::PresetResult { result: Box::new(result) };
                let change = session.dispatch(UiAction::ExportDialog { id: id.request, action })?;
                return Ok(selected.then_some(change));
            }
            result => result,
        };
        let Some(job) = self.retire(&id) else {
            if !self.is_parked(&id) {
                self.end_save(id, false);
            }
            return Ok(None);
        };
        let cancelled = job.is_cancelled();
        if matches!(completion, ResultKind::BrushPicked { .. } | ResultKind::BrushBackupStaged { .. } | ResultKind::BrushAssetsAdmitted(_)) {
            let completion = match completion {
                ResultKind::BrushPicked { choice: Ok(FileChoice::Selected(files)), mixed } if !files.is_empty() && !cancelled => {
                    let ppi = match requester(tabs, active, id) { Some((s, _)) => s.engine().document().composition().resolution, None => active.engine().document().composition().resolution }.map(|r| r.pixels_per_inch()[0]);
                    self.running.insert(id, job);
                    self.stage_brush_files(id, ppi, active.localization().clone(), files, mixed);
                    return Ok(None);
                }
                other => other,
            };
            let mut change = UiChange::default();
            if let Some((session, selected)) = requester(tabs, active, id) {
                let done = session.dispatch(UiAction::CompleteRequest { id: id.request, error: None })?;
                if selected { change = done; }
            }
            let err = match completion {
                ResultKind::BrushAssetsAdmitted(Ok(action)) => match active.dispatch_workspace_completion(UiAction::BrushLibrary { action }) {
                    Ok(applied) => { change = change.merged(applied); None }
                    Err(error) => Some(error),
                },
                ResultKind::BrushBackupStaged { mixed_other_files, capacity, asset_count, asset_bytes, source_name, read } if !cancelled => {
                    self.next_brush_stage += 1;
                    let token = self.next_brush_stage;
                    self.staged_backup = Some((token, *read));
                    change = change.merged(active.open_brush_restore_sheet(StagedBrushBackup { token, source_name, asset_count, asset_bytes, capacity, mixed_other_files }));
                    None
                }
                ResultKind::BrushPicked { choice: Err(e), .. } if !cancelled => Some(e.into()),
                ResultKind::BrushAssetsAdmitted(Err(error)) if !cancelled => Some(error),
                _ => None,
            };
            if let Some(error) = err { change = change.merged(active.publish_window_notice(error)); }
            return Ok((change.regions != 0 || change.revision != 0).then_some(change));
        }
        if let ResultKind::Paper(task, result, cancelled) = completion {
            let selected = id.tab == tabs.selected();
            let requester_session = if selected {
                Some(&mut *active)
            } else {
                tabs.entries.get_mut(&id.tab).and_then(|entry| entry.parked.as_deref_mut())
            };
            let Some(session) = requester_session.filter(|s| {
                s.engine().document().owner == id.drawing && s.state().requests.iter().any(|req| req.id == id.request)
            }) else {
                self.exports.remove(&id);
                self.forget_color(&id);
                return Ok(None);
            };
            let sync = (!selected && !cancelled)
                .then(|| result.as_ref().ok().map(|ok| ok.sync_payload(task.action())))
                .flatten();
            let change = task.adopt(session, result, cancelled)?;
            self.exports.remove(&id);
            if selected {
                return Ok(change);
            }
            return Ok(sync.map(|payload| active.apply_parked_paper_sync(payload)));
        }
        let Some((session, selected)) = requester(tabs, active, id) else {
            self.exports.remove(&id);
            self.forget_color(&id);
            let gallery_reply = match completion { ResultKind::Saved(_, _, reply) => reply.map(|r| *r), _ => None };
            out.gallery_save = self.end_save(id, false).and_then(|s| s.gallery).map(|a| (a, gallery_reply, cancelled));
            return Ok(None);
        };
        let packaging = self.parked.iter().any(|(k, p)| *k == id && matches!(p, Parked::Package { saving: Some(_), .. }));
        let exporting = matches!(session.document_request(id.request), Ok(DocumentRequest::Export { .. }));
        let saving = matches!(session.document_request(id.request), Ok(DocumentRequest::Save { .. }));
        let placing = matches!(session.document_request(id.request), Ok(DocumentRequest::Place));
        let lookup = matches!(session.document_request(id.request), Ok(DocumentRequest::ImportLookup { .. }));
        let result = match completion {
            ResultKind::Picked(choice) if packaging => self.save_package(id, session, choice, None),
            ResultKind::PackagePicked(staged, choice) if packaging => self.save_package(id, session, choice, Some(staged)),
            ResultKind::PackagePicked(..) => session.complete_document_request(id.request, Ok(false)),
            ResultKind::Clip(clipboard::ClipResult::Imported(Ok(clipboard::Imported::Ask(images, rest)), context)) if !cancelled => {
                self.progress.remove(&id);
                Ok(self.park(id, Parked::Images { images, rest, context, job }, session))
            }
            ResultKind::SourcePrepared(Ok(prepared)) => match self.source_prepared(id, session, prepared, job) {
                Ok(change) => Ok(change),
                Err(error) if session.source_dialog().is_some() => session.source_dialog_prepared(id.request, None, Some(error)),
                Err(error) => session.complete_document_request(id.request, Err(error)),
            },
            ResultKind::SourcePrepared(Err(error)) if session.source_dialog().is_some() => session.source_dialog_prepared(id.request, None, Some(error)),
            ResultKind::SourcePrepared(Err(error)) => session.complete_document_request(id.request, Err(error)),
            ResultKind::SourceCompared(images, clipped) => self.source_compared(id, session, images, clipped),
            ResultKind::Color(color::ColorResult::Ready(ready)) => match self.color_ready(id, session, ready) {
                Ok(change) => Ok(change),
                Err(error) => {
                    self.forget_color(&id);
                    session.complete_document_request(id.request, Err(error))
                }
            },
            ResultKind::PackageSaved(saved) => {
                if let Err(error) = saved { session.set_host_error(Some(error)); }
                self.reprompt_package(id, session)
            }
            ResultKind::Reused(Some(destination), _) if exporting && !cancelled => match self.begin_export(id, session, destination, job) {
                Ok(()) => return Ok(None),
                Err(error) => session.complete_document_request(id.request, Err(error)),
            },
            ResultKind::Picked(Ok(choice)) if exporting && !cancelled => match choice.first().map(|file| SaveDestination::chosen(&file, session.localization())) {
                Some(Ok(destination)) => match self.begin_export(id, session, destination, job) {
                    Ok(()) => return Ok(None),
                    Err(error) => session.complete_document_request(id.request, Err(error)),
                },
                Some(Err(error)) => session.complete_document_request(id.request, Err(error)),
                None => session.complete_document_request(id.request, Ok(false)),
            },
            ResultKind::Reused(None, chooser) if !cancelled => match self.choose_destination(id, session, chooser) {
                Ok(()) => return Ok(None),
                Err(error) => session.complete_document_request(id.request, Err(error)),
            },
            ResultKind::Staged(Ok(staged)) if !cancelled && self.platform.has_user_activation() => {
                self.choose_staged(id, staged);
                return Ok(None);
            }
            ResultKind::Staged(Ok(staged)) if !cancelled => Ok(self.park(id, Parked::Staged(staged), session)),
            ResultKind::Staged(Err(error)) if !cancelled => session.complete_document_request(id.request, Err(error)),
            ResultKind::Staged(_) => session.complete_document_request(id.request, Ok(false)),
            ResultKind::StagedPicked(staged, output, choice) => {
                self.write_staged(id, session, choice, staged, output, cancelled);
                return Ok(None);
            }
            ResultKind::Reused(..) => session.complete_document_request(id.request, Ok(false)),
            ResultKind::Picked(Ok(choice)) if saving && !cancelled => match choice.first() {
                Some(file) => match (SaveDestination::chosen(&file, session.localization()), self.saves.get_mut(&id).and_then(|s| s.frozen.take())) {
                    (Ok(destination), Some(frozen)) => {
                        self.running.insert(id, job.clone());
                        self.track(id, session);
                        self.save_frozen(session, id, destination, None, frozen, job);
                        return Ok(None);
                    }
                    (Err(error), _) => session.complete_document_request(id.request, Err(error)),
                    (Ok(_), None) => session.complete_document_request(id.request, Err("No saved snapshot".into())),
                },
                None => session.complete_document_request(id.request, Ok(false)),
            },
            ResultKind::Picked(Ok(choice)) if lookup && !cancelled => match choice.first() {
                Some(file) => {
                    let localization = session.localization().clone();
                    self.running.insert(id, job);
                    self.submit_async(id, move || async move {
                        let _ = file.ensure_readable().await;
                        ResultKind::Lookup(read_lookup(&file, &localization))
                    });
                    return Ok(None);
                }
                None => session.complete_document_request(id.request, Ok(false)),
            },
            ResultKind::Lookup(Ok(lookup)) if !cancelled => match session.apply_lookup(id.request, lookup) {
                Ok(applied) => session.complete_document_request(id.request, Ok(applied)),
                Err(error) => session.complete_document_request(id.request, Err(error)),
            },
            ResultKind::Lookup(result) => session.complete_document_request(id.request, result.map(|_| false)),
            ResultKind::Picked(Ok(FileChoice::Selected(files))) if placing && !cancelled => match session.image_placement_context(None, None) {
                Ok(context) => {
                    self.running.insert(id, job);
                    self.import_images(id, files.into_iter().map(clipboard::ImageSource::File).collect(), session, context);
                    return Ok(None);
                }
                Err(error) => session.complete_document_request(id.request, Err(error)),
            },
            ResultKind::Dropped(files, center, destination) if placing && !cancelled => match session.image_placement_context(center, destination) {
                Ok(context) => {
                    self.running.insert(id, job);
                    self.import_images(id, files.into_iter().map(clipboard::ImageSource::File).collect(), session, context);
                    return Ok(None);
                }
                Err(error) => session.complete_document_request(id.request, Err(error)),
            },
            ResultKind::Picked(Ok(FileChoice::Selected(files))) | ResultKind::Dropped(files, ..) if !cancelled => {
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
            ResultKind::Saved(Err(SaveFailure::AskDialog { chooser, drop_kept, gone, frozen }), _, _) => {
                if drop_kept { self.kept.remove(&id.tab); }
                let gone_change = gone
                    .map(|location| session.answer_save(id.request, Some(layer_ui::Place::Outside(location)), layer_ui::FileOutcome::Gone).map(|(_, c)| c))
                    .transpose()?;
                let answered = self.answer_save_proof(id);
                out.checkpoint = gone_change.is_some() || answered;
                let outcome = if !cancelled {
                    match self.choose_frozen_save(id, session, *chooser, *frozen) {
                        Ok(()) => {
                            if let Some(change) = gone_change {
                                if selected { return Ok(Some(change)); }
                                session.defer_publication(change);
                            }
                            return Ok(None);
                        }
                        Err(error) => session.complete_document_request(id.request, Err(error)),
                    }
                } else {
                    session.complete_document_request(id.request, Ok(false))
                };
                outcome.map(|done| gone_change.map_or(done, |change| change.merged(done)))
            }
            ResultKind::Saved(mut result, file, gallery_reply) => {
                let active_gallery = self.saves.get_mut(&id).and_then(|s| s.gallery.take());
                let saved = result.as_ref().ok().and_then(|s| s.place.location().map(|l| (l.clone(), s.conflict_copy.is_some())));
                out.checkpoint = matches!(&result, Ok(_) | Err(SaveFailure::Doubt { .. } | SaveFailure::UnnamedDoubt { .. }));
                if let Err(failure) = &mut result && !cancelled && self.saved_by_run(id.tab) && let Some(reason) = failure.take_reason() { self.save_refused(id.tab, reason); }
                if !selected {
                    out.parked_notice = save_window_notice(&result, session.localization(), job.cancellation_flag());
                }
                let change = finish_save(session, id.request, result, job.cancellation_flag());
                if let (Ok(_), Some((saved_loc, is_sibling))) = (&change, saved) {
                    if is_sibling {
                        self.kept.remove(&id.tab);
                    } else if let Some(file) = file
                        && session.state().document_file.location.as_ref() == Some(&saved_loc)
                    {
                        self.keep_file(id.tab, id.drawing, &saved_loc, &file);
                    }
                }
                out.gallery_save = active_gallery.map(|a| (a, gallery_reply.map(|r| *r), cancelled));
                change
            }
            ResultKind::ExportSource(Ok((source, presets))) => match self.begin_dialog(id, session, source, presets) {
                Ok(change) => Ok(change),
                Err(error) => session.complete_document_request(id.request, Err(error)),
            },
            ResultKind::ExportSource(Err(error)) => session.complete_document_request(id.request, Err(error)),
            ResultKind::ExportPsdRepeat(result) => match *result {
                Ok(prompt) => match self.begin_psd_repeat_dialog(id, session, prompt) {
                    Ok(change) => Ok(change),
                    Err(error) => session.complete_document_request(id.request, Err(error)),
                },
                Err(error) => session.complete_document_request(id.request, Err(error)),
            },
            ResultKind::Properties(Ok(info)) => session.show_document_properties(id.request, info),
            ResultKind::Properties(Err(error)) => session.complete_document_request(id.request, Err(error)),
            ResultKind::Exported(result, remembered, own_doubt) => {
                let mut change = finish_export(session, id.request, result, &job)?;
                if let Some(place) = own_doubt {
                    change = change.merged(session.answer_file(Some(place), layer_ui::FileOutcome::UnnamedDoubt)?.1);
                    out.checkpoint = true;
                }
                if let Err(reason) = remembered { session.set_host_error_copy(Some(DocumentHostErrorCopy::ExportPreferences(reason))); }
                Ok(change)
            }
            ResultKind::Clip(result) => match self.finish_clip(session, id, result, job) {
                Some(outcome) => session.complete_document_request(id.request, outcome),
                None => return Ok(None),
            },
            ResultKind::Failed(error) if session.document_request(id.request).is_ok() => {
                let active_gallery = self.end_save(id, false).and_then(|s| s.gallery);
                if active_gallery.is_some() {
                    out.gallery_save = active_gallery.map(|a| (a, Some(GallerySaveReply { result: Err(layer_host::gallery::GalleryBackendError::Io(error.clone())), preview_thumb: None }), cancelled));
                    session.complete_document_request(id.request, Ok(false))
                } else {
                    let shown = if saving { self.save_refused(id.tab, error) } else { Some(error) };
                    out.parked_notice = shown.clone().filter(|_| !selected && saving);
                    session.complete_document_request(id.request, shown.map_or(Ok(false), Err))
                }
            }
            ResultKind::Cancelled if session.document_request(id.request).is_ok() => {
                out.gallery_save = self.saves.get_mut(&id).and_then(|s| s.gallery.take()).map(|a| (a, None, true));
                session.complete_document_request(id.request, Ok(false))
            }
            ResultKind::Dropped(..) => session.complete_document_request(id.request, Ok(false)),
            ResultKind::Keymap(Ok(Some(text))) => match session.dispatch_workspace_completion(UiAction::Preferences { action: layer_ui::PreferenceAction::ImportKeymap { text } }) {
                Ok(imported) => session.dispatch(UiAction::CompleteRequest { id: id.request, error: None })
                    .map(|done| UiChange { regions: imported.regions | done.regions, ..done }),
                Err(error) => session.dispatch(UiAction::CompleteRequest { id: id.request, error: Some(error) }),
            },
            ResultKind::Keymap(result) => session.dispatch(UiAction::CompleteRequest { id: id.request, error: result.err() }),
            ResultKind::Credits(document) => session.complete_credits_load(id.request, document),
            ResultKind::SelectionModel(bytes) => session.complete_selection_model_load(id.request, bytes),
            ResultKind::Cancelled => session.dispatch(UiAction::CompleteRequest { id: id.request, error: None }),
            ResultKind::Failed(error) => session.dispatch(UiAction::CompleteRequest { id: id.request, error: Some(error) }),
            ResultKind::Action(result) => session.dispatch(UiAction::CompleteRequest { id: id.request, error: result.err() }),
            ResultKind::Preview(..) | ResultKind::Preset(_) | ResultKind::Color(color::ColorResult::Compared(..)) | ResultKind::Profiles(_) => unreachable!("handled before retiring the job"),
            ResultKind::Palette(Ok(Some(action))) => match session.dispatch_workspace_completion(UiAction::Color { action: ColorAction::Library { action } }) {
                Ok(imported) => session.dispatch(UiAction::CompleteRequest { id: id.request, error: None })
                    .map(|done| imported.merged(done)),
                Err(error) => session.dispatch(UiAction::CompleteRequest { id: id.request, error: Some(error) }),
            },
            ResultKind::Palette(result) => session.dispatch(UiAction::CompleteRequest { id: id.request, error: result.err() }),
            ResultKind::Then(Ok(choice), then) => {
                self.running.insert(id, job);
                let file = choice.first();
                self.submit_async(id, move || async move {
                    if let Some(ref f) = file { let _ = f.ensure_readable().await; }
                    then(file)
                });
                return Ok(None);
            }
            ResultKind::Then(Err(error), _) => session.dispatch(UiAction::CompleteRequest { id: id.request, error: Some(error.into()) }),
            ResultKind::FontPicked(result) => match result.map(|choice| choice.first()) {
                Ok(Some(file)) if !cancelled => {
                    self.running.insert(id, job);
                    let (fonts, localization) = (self.fonts.clone(), session.localization().clone());
                    self.submit_async(id, move || async move {
                        let _ = file.ensure_readable().await;
                        let added = match read_font(&file) { Some(bytes) => fonts.add(bytes).await, None => None };
                        ResultKind::Font(added.ok_or_else(|| layer_ui::file_open_failure(&localization, file.name())))
                    });
                    return Ok(None);
                }
                result => session.dispatch(UiAction::CompleteRequest { id: id.request, error: result.err().map(String::from) }),
            },
            ResultKind::Font(Ok(font)) => {
                let known = session.know_fonts(&self.fonts.fonts.known());
                let worn = session.wear_added_font(font)?;
                session.dispatch(UiAction::CompleteRequest { id: id.request, error: None }).map(|done| known.merged(worn).merged(done))
            }
            ResultKind::DeviceFonts => {
                let known = session.know_fonts(&self.fonts.fonts.known());
                let shown = session.show_device_fonts();
                session.dispatch(UiAction::CompleteRequest { id: id.request, error: None }).map(|done| known.merged(shown).merged(done))
            }
            ResultKind::Font(Err(error)) => session.dispatch(UiAction::CompleteRequest { id: id.request, error: Some(error) }),
            ResultKind::PaperPicked(task, Ok(choice), decode) => match choice.first() {
                Some(file) => {
                    self.running.insert(id, job.clone());
                    self.submit_async(id, move || async move {
                        let _ = file.ensure_readable().await;
                        let result = match file.read() {
                            Ok(input) => task.work_async(Some((input, file_stem(&file))), job.cancellation_flag(), decode).await,
                            Err(error) => Err(error.to_string()),
                        };
                        ResultKind::Paper(task, result, job.is_cancelled())
                    });
                    return Ok(None);
                }
                None => task.adopt(session, Err(String::new()), true).map(Option::unwrap_or_default),
            },
            ResultKind::PaperPicked(task, Err(error), _) => task.adopt(session, Err(error.into()), false).map(Option::unwrap_or_default),
            ResultKind::BrushExportReady { name, ext, title, accept, result } => match result {
                Ok(bytes) => {
                    self.running.insert(id, job);
                    self.deliver_exported_bytes(id, name, ext, title, accept, bytes);
                    return Ok(None);
                }
                Err(error) => session.dispatch(UiAction::CompleteRequest { id: id.request, error: Some(error) }),
            },
            ResultKind::Paper(..) | ResultKind::PaperLibrary(..) | ResultKind::SettingsSaved { .. } | ResultKind::SettingsLoaded { .. } | ResultKind::BrushPicked { .. } | ResultKind::BrushBackupStaged { .. } | ResultKind::BrushAssetsAdmitted(_) | ResultKind::ChooserStaged(..) | ResultKind::ExportBytesChosen { .. } | ResultKind::ExportPackageDone(_) => unreachable!(),
        }?;
        self.exports.remove(&id);
        if !selected && result.regions != 0 { session.defer_publication(result); return Ok(None); }
        Ok(selected.then_some(result))
    }
}

fn paper_chooser(localization: &Localizer, request: &PaperRequest) -> Chooser {
    let tip = matches!(request, PaperRequest::ImportTip);
    let title = localization.text(if tip { layer_ui::MessageId::BRUSH_SETTINGS_TIP_IMPORT } else { layer_ui::MessageId::RESOURCES_PAPER_IMPORT });
    let extensions = if tip { vec!["png", "jpg", "jpeg"] } else { layer_color::photo::extensions().collect() };
    Chooser { folder: Some(ChooserFolder::Artwork), request: FileChooserRequest {
        mode: FileChooserMode::Open { multiple: false }, title, accept_label: localization.text(layer_ui::MessageId::DOCUMENTS_IMPORT_ACCEPT),
        filters: vec![FileFilter { name: layer_ui::DocumentDeliveryCopy::new(localization).images.as_ref().into(), extensions }], folder: None, staged: None,
    } }
}

fn font_chooser(session: &Session) -> Chooser {
    let localization = session.localization();
    let title = localization.text(layer_ui::MessageId::FONTS_ADD);
    Chooser { folder: None, request: FileChooserRequest { mode: FileChooserMode::Open { multiple: false }, accept_label: title.clone(), title,
        filters: vec![FileFilter { name: localization.text(layer_ui::MessageId::FONTS_TITLE), extensions: vec!["ttf", "otf", "ttc"] }], folder: None, staged: None } }
}

fn read_font(file: &FileHandle) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    file.read().and_then(|input| input.take(layer_host::font_store::MAX_FONT_BYTES + 1).read_to_end(&mut bytes)).ok()?;
    (bytes.len() as u64 <= layer_host::font_store::MAX_FONT_BYTES).then_some(bytes)
}

fn palette_chooser(session: &Session, export: Option<(String, layer_ui::PaletteFormat)>) -> Chooser {
    let copy = layer_ui::NativeCopy::new(session.localization()).palettes;
    let (mode, title, filter) = match export {
        Some((name, format)) => (FileChooserMode::Save { name }, copy.export, FileFilter { name: format.label().into(), extensions: vec![format.extension()] }),
        None => (FileChooserMode::Open { multiple: false }, copy.import, FileFilter { name: copy.title, extensions: layer_ui::PaletteFormat::IMPORT_EXTENSIONS.to_vec() }),
    };
    Chooser { folder: None, request: FileChooserRequest { mode, accept_label: title.clone(), title, filters: vec![filter], folder: None, staged: None } }
}

fn file_stem(file: &FileHandle) -> &str { file.name().rsplit_once('.').map_or(file.name(), |(stem, _)| stem) }

fn import_palette(file: &FileHandle, fallback: &str) -> Result<Option<ColorLibraryAction>, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    file.read().and_then(|input| input.take(ColorLibrary::MAX_IMPORT_BYTES as u64 + 1).read_to_end(&mut bytes)).map_err(|e| e.to_string())?;
    let stem = file_stem(file);
    ColorLibrary::import_file(&bytes, if stem.is_empty() { fallback } else { stem }).map(Some)
}

fn file_location(file: &FileHandle, localization: &Localizer) -> Result<DocumentLocation, String> {
    if let Some(path) = file.local_path() {
        let valid = path.to_str().is_some() && path.file_name().and_then(|name| name.to_str()).is_some();
        if !valid {
            return Err(layer_ui::DocumentHostError::ChooseDeviceFile.message(localization));
        }
    }
    let location = DocumentLocation { uri: file.uri().to_owned(), name: file.name().to_owned() };
    let valid = !location.uri.is_empty()
        && !location.name.is_empty()
        && !location.uri.chars().any(char::is_control)
        && !location.name.chars().any(char::is_control);
    if !valid {
        return Err(layer_ui::DocumentHostError::ChooseDeviceFile.message(localization));
    }
    Ok(location)
}

struct SaveHost {
    device_name: String,
    local_files: layer_host::gallery::LocalFiles,
    worker: Option<WorkerLane>,
    chooser: Option<Chooser>,
    own: Option<OwnFileCheck>,
    mode: PickedMode,
    guard: Box<dyn SaveGuard>,
}

pub(super) struct CapturedSave {
    frozen: FrozenSave,
    target: SaveTarget,
    location: DocumentLocation,
    expected: Option<Expected>,
    localization: Arc<Localizer>,
    host: SaveHost,
}

impl CapturedSave {
    #[cfg(test)]
    pub(super) fn new<R: CanvasRenderer>(session: &mut UiSession<R>, id: u32, destination: SaveDestination) -> Result<Self, String> {
        let project = session.capture_project_save(id)?;
        let frozen = FrozenSave::Capture(Box::new(PackageCapture { project, barrier: None, gpu: None }));
        let host = SaveHost { device_name: String::new(), local_files: LocalFiles::default(), worker: None, chooser: None, own: None, mode: PickedMode::SaveAs, guard: Box::new(ReadyGuard::new(Ok(WritePermit::without_storage()))) };
        Ok(Self::from_frozen(frozen, destination, session.localization().clone(), host))
    }

    fn from_frozen(frozen: FrozenSave, destination: SaveDestination, localization: Arc<Localizer>, host: SaveHost) -> Self {
        let SaveDestination { location, target, expected } = destination;
        Self { frozen, target, location, expected, localization, host }
    }

    #[cfg(test)]
    pub(super) fn write(self, cancelled: &AtomicBool) -> Result<SavedTarget, SaveFailure> {
        pollster::block_on(self.write_async(cancelled))
    }

    pub(super) async fn write_async(mut self, cancelled: &AtomicBool) -> Result<SavedTarget, SaveFailure> {
        if self.expected.is_some()
            && let SaveTarget::Handle(file) = &self.target
            && let Err(err) = file.request_write_access(self.host.chooser.is_some()).await
        {
            return match (err, self.host.chooser.take()) {
                (err @ (ServiceError::Denied | ServiceError::NotFound), Some(chooser)) => Err(SaveFailure::AskDialog {
                    chooser: Box::new(chooser),
                    drop_kept: matches!(err, ServiceError::Denied),
                    gone: matches!(err, ServiceError::NotFound).then_some(self.location),
                    frozen: Box::new(self.frozen),
                }),
                (ServiceError::NotFound, None) => Err(SaveFailure::Doubt { place: Some(Box::new(layer_ui::Place::Outside(self.location))), reason: DoubtReason::Gone,
                    detail: Some(layer_ui::DocumentDeliveryMessage::DestinationChanged.message(&self.localization).to_string()) }),
                (ServiceError::Denied, None) => Err(SaveFailure::Error(open_to_save(&self.location.name, &self.localization))),
                (err, _) => Err(SaveFailure::Error(err.to_string())),
            };
        }
        let package = match self.frozen {
            FrozenSave::Prepared(package) => *package,
            FrozenSave::Capture(capture) => capture.prepare(cancelled).await.map_err(SaveFailure::Error)?,
        };
        if cancelled.load(Ordering::Relaxed) {
            return Err(SaveFailure::Error(self.localization.text(layer_ui::MessageId::COMMON_CANCEL).to_string()));
        }
        let Some(expected) = self.expected else {
            let (file, staged) = match self.target {
                #[cfg(not(target_arch = "wasm32"))]
                SaveTarget::Path(p) => (FileHandle::local(p), StagedStoreWrite::stage(Some(if self.location.name.is_empty() { "Drawing.capy" } else { &self.location.name }), |mut o| package.write(&mut o, cancelled)).map_err(SaveFailure::Error)?),
                #[cfg(target_arch = "wasm32")]
                SaveTarget::Path(p) => { let (b, fp) = encode_package(&package, cancelled).await.map_err(SaveFailure::Error)?; (FileHandle::local(p), StagedStoreWrite::Bytes(b, fp)) }
                SaveTarget::Handle(f) => { let (b, fp) = encode_package(&package, cancelled).await.map_err(SaveFailure::Error)?; (f, StagedStoreWrite::Bytes(b, fp)) }
            };
            let fp = staged.fingerprint().clone();
            let outcome = deliver_picked(Some((file, staged)), self.host.own.as_ref(), Some(&fp), (self.host.mode, false), self.host.guard.as_ref(), (&self.host.local_files, self.host.worker.as_ref()), cancelled).await;
            return map_picked_save(Some(self.location), fp, self.host.mode, outcome, None, &self.localization);
        };
        let write_to = match &expected { Expected::New => WriteTo::New, Expected::Known(known) => WriteTo::Over { known, guard: self.host.guard.as_ref() } };
        match self.target {
            SaveTarget::Path(path) => {
                let mut write = |mut out: &mut dyn std::io::Write| package.write(&mut out, cancelled);
                let result = self.host.local_files.save(&path, write_to, &self.host.device_name, cancelled, &mut write).await;
                let (_, meta, conflict_copy) = result
                    .map_err(|err| map_outside_error(err, &self.location.name, |target| path_target_location(&path, &self.location, target, &self.localization), self.host.chooser.map(|c| (c, package)), &self.localization))?;
                let orig_stem = Some(layer_ui::gallery::capy_file_stem(&self.location.name)).filter(|s| !s.is_empty()).unwrap_or("Drawing").to_owned();
                let final_path = meta.local_path.as_deref().unwrap_or(&path);
                let location = if final_path == path { self.location } else { file_location(&FileHandle::local(final_path), &self.localization).map_err(SaveFailure::Error)? };
                Ok(SavedTarget { place: layer_ui::Place::Outside(location), fingerprint: meta.fingerprint, conflict_copy: conflict_copy.map(|copy| (orig_stem, copy)) })
            }
            SaveTarget::Handle(file) => {
                let (bytes, fingerprint) = encode_package(&package, cancelled).await.map_err(SaveFailure::Error)?;
                let store = HandleSaveStore { file: &file, name: &self.location.name, worker: self.host.worker.as_ref() };
                let result = layer_host::gallery::save_staged(
                    &store, &layer_ui::gallery::FolderId::primary(), &self.location.name, write_to, &self.host.device_name, cancelled,
                    Ok(layer_host::gallery::StagedStoreWrite::Bytes(bytes, fingerprint)),
                ).await;
                let (_, meta, _) = result.map_err(|err| map_outside_error(err, &self.location.name, |_| self.location.clone(), self.host.chooser.map(|c| (c, package)), &self.localization))?;
                Ok(SavedTarget { place: layer_ui::Place::Outside(self.location), fingerprint: meta.fingerprint, conflict_copy: None })
            }
        }
    }
}

pub(super) struct PackageCapture {
    project: layer_core::ArtworkCapture,
    barrier: Option<FrameBarrier>,
    gpu: Option<SnapshotGpu>,
}

impl PackageCapture {
    pub(super) fn new(session: &Session, project: layer_core::ArtworkCapture) -> Result<Self, String> {
        Self::new_with_gpu(session, project, None)
    }

    pub(super) fn new_with_gpu(session: &Session, project: layer_core::ArtworkCapture, fallback_gpu: Option<SnapshotGpu>) -> Result<Self, String> {
        let renderer = session.engine().backend();
        let barrier = (!session.rendering_suspended()).then(|| renderer.await_frames()).transpose()?;
        Ok(Self { project, barrier, gpu: renderer.snapshot_gpu().ok().or(fallback_gpu) })
    }

    async fn prepare(mut self, cancelled: &AtomicBool) -> Result<layer_core::package::codec::PreparedPackage, String> {
        let preview = package_preview(self.barrier, self.gpu, &mut self.project, cancelled).await?;
        layer_core::package::codec::PreparedPackage::prepare_async(&self.project, preview, cancelled).await
    }

    async fn prepare_gallery(mut self, cancelled: &AtomicBool) -> Result<(Option<layer_host::gallery::GalleryDecodedThumb>, layer_core::package::codec::PreparedPackage, Option<layer_host::gallery::ThumbImage>), String> {
        let preview = package_preview(self.barrier, self.gpu, &mut self.project, cancelled).await?;
        let preview_thumb = preview.as_ref().map(|p| super::gallery::decoded_thumb_from_preview(&p.preview));
        let (prepared, packaged) = prepare_gallery_package(&self.project, preview, cancelled).await?;
        Ok((preview_thumb, prepared, packaged))
    }

    pub(super) async fn encode(self, cancelled: &AtomicBool) -> Result<(Vec<u8>, DestinationFingerprint), String> {
        let package = self.prepare(cancelled).await?;
        encode_package(&package, cancelled).await
    }
}

pub(super) async fn prepare_gallery_package(
    capture: &layer_core::ArtworkCapture,
    preview: Option<layer_core::package::codec::CapturedPreview>,
    cancelled: &AtomicBool,
) -> Result<(layer_core::package::codec::PreparedPackage, Option<layer_host::gallery::ThumbImage>), String> {
    let image = preview.as_ref().map(|p| layer_host::gallery::ThumbImage::png(p.preview.encoded().clone()));
    let prepared = layer_core::package::codec::PreparedPackage::prepare_async(capture, preview, cancelled).await?;
    let packaged = image.filter(|_| prepared.preview_status == layer_core::package::codec::PreviewStatus::Included);
    Ok((prepared, packaged))
}

#[cfg(not(target_arch = "wasm32"))]
async fn gallery_writer(prepared: Arc<layer_core::package::codec::PreparedPackage>, control: CaptureControl) -> Result<layer_host::gallery::PackageWriter, String> {
    if control.is_cancelled() { return Err("The drawing was not saved".into()); }
    Ok(Box::new(move |mut writer| prepared.write(&mut writer, control.cancellation_flag())))
}

#[cfg(target_arch = "wasm32")]
async fn gallery_writer(prepared: Arc<layer_core::package::codec::PreparedPackage>, control: CaptureControl) -> Result<layer_host::gallery::PackageWriter, String> {
    let mut bytes = Vec::new();
    prepared.write_async(&mut bytes, control.cancellation_flag()).await?;
    Ok(Box::new(move |writer| std::io::Write::write_all(writer, &bytes).map_err(|e| e.to_string())))
}

#[cfg(test)]
pub(super) fn stale_gallery_saved_completion(tab: u64, drawing: u64, request: u32, saved: layer_host::gallery::GallerySaveResult) -> HostCompletion {
    let place = layer_ui::Place::Gallery { reference: saved.id.clone(), path: saved.local_path.as_deref().map(|p| super::gallery::gallery_file_location(p, &saved.id)) };
    let target = SavedTarget { place, fingerprint: saved.fingerprint.clone(), conflict_copy: None };
    HostCompletion {
        id: RequestId { tab, drawing, request },
        result: ResultKind::Saved(Ok(target), None, Some(Box::new(GallerySaveReply { result: Ok(saved), preview_thumb: None }))),
    }
}

fn map_gallery_save(
    folder: &layer_ui::gallery::FolderId,
    existing_ref: Option<&layer_ui::gallery::GalleryRef>,
    original_name: &str,
    result: &Result<layer_host::gallery::GallerySaveResult, layer_host::gallery::GalleryBackendError>,
) -> Result<SavedTarget, SaveFailure> {
    use layer_host::gallery::GalleryBackendError as E;
    let ref_for = |rel: &str| layer_ui::gallery::GalleryEntryId::new(rel.to_owned()).ok().map(|entry| layer_ui::gallery::GalleryRef { folder: folder.clone(), entry });
    match result {
        Ok(saved) => Ok(SavedTarget {
            place: layer_ui::Place::Gallery { reference: saved.id.clone(), path: saved.local_path.as_deref().map(|p| super::gallery::gallery_file_location(p, &saved.id)) },
            fingerprint: saved.fingerprint.clone(),
            conflict_copy: saved.conflict_copy.as_ref().map(|c| (original_name.to_owned(), c.clone())),
        }),
        Err(E::Unverified { target, written, .. }) => {
            let place = ref_for(target).map(|reference| Box::new(layer_ui::Place::Gallery { reference, path: None }));
            if place.is_some() || existing_ref.is_some() {
                Err(SaveFailure::Doubt { place, reason: DoubtReason::Unverified { written: written.clone() }, detail: None })
            } else {
                Err(SaveFailure::UnnamedDoubt { place: None, detail: None })
            }
        }
        Err(E::NotFound(rel)) => {
            let place = ref_for(rel).or_else(|| existing_ref.cloned()).map(|reference| Box::new(layer_ui::Place::Gallery { reference, path: None }));
            Err(SaveFailure::Doubt { place, reason: DoubtReason::Gone, detail: None })
        }
        Err(_) => Err(SaveFailure::Untouched),
    }
}

#[derive(Clone, Copy, Default)]
pub(super) enum PickedMode { #[default] SaveAs, Copy, Download, Export }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Delivered { Verified, Unverified, Mismatch }
pub(crate) enum PickedWrite { Nothing, NotStarted(String), Done(Result<Delivered, ServiceError>) }
pub(super) struct PickedOutcome { pub(super) write: PickedWrite, pub(super) own: Option<(layer_ui::Place, layer_host::gallery::OwnFile)> }
impl PickedOutcome { pub(super) fn own_doubt(&self) -> Option<layer_ui::Place> { match &self.own { Some((p, layer_host::gallery::OwnFile::Other)) => Some(p.clone()), _ => None } } }
impl PickedWrite {
    pub(super) fn into_non_save(self) -> Result<(), ServiceError> {
        match self {
            Self::Nothing | Self::Done(Ok(Delivered::Verified | Delivered::Unverified)) => Ok(()),
            Self::NotStarted(e) => Err(ServiceError::Failed(e)),
            Self::Done(Ok(Delivered::Mismatch)) => Err(ServiceError::Failed("Saved file could not be verified".into())),
            Self::Done(Err(e)) => Err(e),
        }
    }
}
async fn matches_chosen(file: &FileHandle, fp: &DestinationFingerprint, local: &LocalFiles, worker: Option<&WorkerLane>) -> Option<bool> {
    let limit = Some(fp.bytes.saturating_add(1));
    let obs = match file.local_path() { Some(p) => local.observe(p, limit), None => observe_handle(file, limit, worker).await? };
    Some(verified_write(fp, &obs))
}
pub(super) async fn deliver_picked(
    target: Option<(FileHandle, StagedStoreWrite)>, own: Option<&OwnFileCheck>, ours: Option<&DestinationFingerprint>,
    (mode, self_writing): (PickedMode, bool), guard: &dyn SaveGuard, (local, worker): (&LocalFiles, Option<&WorkerLane>), cancelled: &AtomicBool,
) -> PickedOutcome {
    let write = match target {
        Some((file, staged)) => match layer_host::gallery::begin_replacing(Ok(&staged), guard, cancelled).await {
            Ok(replacing) => {
                let res = deliver_staged(&file, staged, &replacing, local, worker).await;
                let own = OwnFileCheck::look_for(own, ours, mode, matches!(res, Ok(Delivered::Verified))).await;
                return PickedOutcome { write: PickedWrite::Done(res), own };
            }
            Err(err) => PickedWrite::NotStarted(err.to_string()),
        },
        None => PickedWrite::Nothing,
    };
    PickedOutcome { write, own: if self_writing { OwnFileCheck::look_for(own, ours, mode, false).await } else { None } }
}
fn map_picked_save(
    picked: Option<DocumentLocation>, fp: DestinationFingerprint, mode: PickedMode,
    outcome: PickedOutcome, picker_err: Option<String>, loc: &Localizer,
) -> Result<SavedTarget, SaveFailure> {
    let failed = || loc.text(layer_ui::MessageId::COMMON_ACTION_FAILED).to_string();
    let refused = |e: ServiceError| if e == ServiceError::Changed { layer_ui::DocumentDeliveryMessage::DestinationChanged.message(loc).to_string() } else { e.to_string() };
    if matches!(mode, PickedMode::Download) {
        return picker_err.map(Err).unwrap_or_else(|| outcome.write.into_non_save().map_err(refused))
            .map_or_else(|e| Err(SaveFailure::Error(e)), |()| Err(SaveFailure::Untouched));
    }
    if matches!(mode, PickedMode::SaveAs) && matches!(outcome.write, PickedWrite::Done(Ok(Delivered::Verified))) {
        return Ok(SavedTarget { place: layer_ui::Place::Outside(picked.unwrap()), fingerprint: fp, conflict_copy: None });
    }
    let may_have_written = matches!(outcome.write, PickedWrite::Done(Ok(Delivered::Unverified | Delivered::Mismatch) | Err(ServiceError::Failed(_) | ServiceError::Unsupported)));
    let err = picker_err.or_else(|| match outcome.write {
        PickedWrite::NotStarted(e) => Some(e),
        PickedWrite::Done(Err(e)) => Some(refused(e)),
        PickedWrite::Done(Ok(Delivered::Mismatch)) => Some(failed()),
        PickedWrite::Done(Ok(Delivered::Unverified)) if matches!(mode, PickedMode::SaveAs) => Some(failed()),
        _ => None,
    });
    match outcome.own {
        Some((place, layer_host::gallery::OwnFile::Ours)) => Ok(SavedTarget { place, fingerprint: fp, conflict_copy: None }),
        Some((place, layer_host::gallery::OwnFile::Other)) => Err(SaveFailure::UnnamedDoubt { place: Some(Box::new(place)), detail: err }),
        None if matches!(mode, PickedMode::SaveAs) && may_have_written => Err(SaveFailure::Doubt {
            place: Some(Box::new(layer_ui::Place::Outside(picked.unwrap()))), reason: DoubtReason::Unverified { written: vec![fp] }, detail: Some(err.unwrap_or_else(failed)),
        }),
        _ => err.map_or(Err(SaveFailure::Untouched), |e| Err(SaveFailure::Error(e))),
    }
}
pub(crate) async fn deliver_verified(file: &FileHandle, staged: StagedStoreWrite, local: &LocalFiles, worker: Option<&WorkerLane>) -> Result<(), ServiceError> {
    deliver_picked(Some((file.clone(), staged)), None, None, (PickedMode::Export, false), &ReadyGuard::new(Ok(WritePermit::not_a_save())), (local, worker), &AtomicBool::new(false)).await.write.into_non_save()
}

pub(crate) async fn deliver_staged(
    file: &FileHandle,
    staged: StagedStoreWrite,
    replacing: &Replacing,
    local: &LocalFiles,
    worker: Option<&WorkerLane>,
) -> Result<Delivered, ServiceError> {
    let fp = staged.fingerprint().clone();
    if matches_chosen(file, &fp, local, worker).await == Some(true) {
        return Ok(Delivered::Verified);
    }
    if let Err(refusal) = replacing.permit() {
        let obs = match file.local_path() {
            Some(path) => local.observe(path, Some(1)),
            None => observe_handle(file, Some(1), worker).await.unwrap_or(FileObservation::Unreadable),
        };
        if !matches!(obs, FileObservation::Missing)
            && !matches!(obs, FileObservation::Present(seen) if seen.bytes == 0)
        {
            return Err(ServiceError::Failed(refusal.to_string()));
        }
    }
    match (staged, file.local_path()) {
        #[cfg(not(target_arch = "wasm32"))]
        (StagedStoreWrite::File(staged, _), _) if !staged.path().exists() => return Ok(Delivered::Mismatch),
        #[cfg(not(target_arch = "wasm32"))]
        (StagedStoreWrite::File(staged, _), Some(path)) => layer_core::package::session_store::atomic_publish(path, |out| {
            std::io::copy(&mut std::fs::File::open(staged.path()).map_err(|e| e.to_string())?, out).map(drop).map_err(|e| e.to_string())
        }, || Ok(())).map_err(ServiceError::Failed)?,
        #[cfg(not(target_arch = "wasm32"))]
        (StagedStoreWrite::File(staged, _), None) => file.commit_bytes(std::fs::read(staged.path()).map_err(|e| ServiceError::Failed(e.to_string()))?).await?,
        (StagedStoreWrite::Bytes(bytes, _), Some(path)) => layer_core::package::session_store::atomic_replace(path, &bytes).map_err(ServiceError::Failed)?,
        (StagedStoreWrite::Bytes(bytes, _), None) => file.commit_bytes(bytes).await?,
    }
    Ok(match matches_chosen(file, &fp, local, worker).await { Some(true) => Delivered::Verified, None => Delivered::Unverified, Some(false) => Delivered::Mismatch })
}

async fn package_preview(barrier: Option<FrameBarrier>, gpu: Option<SnapshotGpu>, capture: &mut layer_core::ArtworkCapture, cancelled: &AtomicBool,
) -> Result<Option<layer_core::package::codec::CapturedPreview>, String> {
    if let Some(barrier) = barrier { let _ = barrier.resolve().await; }
    match gpu {
        Some(gpu) => {
            if gpu.capture_vector_fallbacks_async(capture, cancelled).await == VectorFallbackCapture::Cancelled {
                return Err("Package operation cancelled".into());
            }
            Ok(gpu.package_preview_async(capture, cancelled).await)
        }
        None => Ok(None),
    }
}

async fn encode_package(package: &layer_core::package::codec::PreparedPackage, cancelled: &AtomicBool) -> Result<(Vec<u8>, DestinationFingerprint), String> {
    let mut bytes = Vec::new();
    let mut writer = layer_ui::FingerprintWriter::new(&mut bytes);
    package.write_async(&mut writer, cancelled).await?;
    let fingerprint = writer.finish();
    Ok((bytes, fingerprint))
}

async fn observe_handle(file: &FileHandle, limit: Option<u64>, worker: Option<&WorkerLane>) -> Option<FileObservation> {
    let snapshot = match file.current().await {
        Ok(snapshot) => snapshot,
        Err(ServiceError::Unsupported) => return None,
        Err(ServiceError::NotFound) => return Some(FileObservation::Missing),
        Err(_) => return Some(FileObservation::Unreadable),
    };
    if let Some(lane) = worker { return Some(psd_worker::observe_file_in_worker(lane, &snapshot, limit).await); }
    Some(snapshot.read().map_or(FileObservation::Unreadable, |reader| DestinationFingerprint::observe_reader(reader, limit)))
}

struct HandleSaveStore<'a> {
    file: &'a FileHandle,
    name: &'a str,
    worker: Option<&'a WorkerLane>,
}

impl layer_host::gallery::SaveStore for HandleSaveStore<'_> {
    fn existing_stems<'a>(&'a self, _: &'a layer_ui::gallery::FolderId, _: &'a str) -> layer_host::gallery::GalleryFuture<'a, Result<Vec<String>, layer_host::gallery::GalleryBackendError>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }
    fn commit_staged<'a>(&'a self, _: &'a layer_ui::gallery::FolderId, rel_path: &'a str, _: layer_host::gallery::Over<'a>, staged: &'a mut layer_host::gallery::StagedStoreWrite) -> layer_host::gallery::GalleryFuture<'a, Result<layer_host::gallery::StoreWriteMeta, layer_host::gallery::GalleryBackendError>> {
        use layer_host::gallery::{GalleryBackendError as E, StoreWriteMeta};
        if rel_path != self.name { return Box::pin(std::future::ready(Err(E::CannotCreateBeside(String::new())))); }
        let (bytes, fp) = match staged.as_bytes_mut() {
            Ok((bytes, fp)) => (std::mem::take(bytes), fp.clone()),
            Err(err) => return Box::pin(std::future::ready(Err(err))),
        };
        let len = bytes.len() as u64;
        Box::pin(async move {
            self.file.commit_bytes(bytes).await.map_err(|err| match err {
                ServiceError::NotFound => E::NotFound(err.to_string()),
                ServiceError::Denied => E::ReadOnly(err.to_string()),
                ServiceError::Changed => E::AlreadyExists(rel_path.to_owned()),
                other => E::Io(other.to_string()),
            })?;
            Ok(StoreWriteMeta { fingerprint: fp, modified_ms: 0, bytes: len, local_path: None, actual_rel_path: None })
        })
    }
    fn observe_file<'a>(&'a self, _: &'a layer_ui::gallery::FolderId, _: &'a str, limit: Option<u64>) -> layer_host::gallery::GalleryFuture<'a, FileObservation> {
        Box::pin(async move { observe_handle(self.file, limit, self.worker).await.unwrap_or(FileObservation::Unreadable) })
    }
}

fn path_target_location(path: &Path, default: &DocumentLocation, target: &str, localization: &Localizer) -> DocumentLocation {
    if path.file_name().and_then(|n| n.to_str()) == Some(target) {
        return default.clone();
    }
    let actual = path.parent().map_or_else(|| PathBuf::from(target), |p| p.join(target));
    file_location(&FileHandle::local(&actual), localization)
        .unwrap_or_else(|_| DocumentLocation { uri: actual.to_string_lossy().into_owned(), name: target.to_owned() })
}

fn map_outside_error(
    error: layer_host::gallery::GalleryBackendError,
    name: &str,
    resolve: impl FnOnce(&str) -> DocumentLocation,
    chooser: Option<(Chooser, layer_core::package::codec::PreparedPackage)>,
    localization: &Localizer,
) -> SaveFailure {
    use layer_host::gallery::GalleryBackendError as E;
    let frozen = |package| Box::new(FrozenSave::Prepared(Box::new(package)));
    match (error, chooser) {
        (E::NotFound(target), Some((chooser, package))) => SaveFailure::AskDialog { chooser: Box::new(chooser), drop_kept: false, gone: Some(resolve(&target)), frozen: frozen(package) },
        (E::NotFound(target), None) => SaveFailure::Doubt { place: Some(Box::new(layer_ui::Place::Outside(resolve(&target)))), reason: DoubtReason::Gone,
            detail: Some(layer_ui::DocumentDeliveryMessage::DestinationChanged.message(localization).to_string()) },
        (E::CannotCreateBeside(_), Some((chooser, package))) => SaveFailure::AskDialog { chooser: Box::new(chooser), drop_kept: false, gone: None, frozen: frozen(package) },
        (E::ReadOnly(_), Some((chooser, package))) => SaveFailure::AskDialog { chooser: Box::new(chooser), drop_kept: true, gone: None, frozen: frozen(package) },
        (E::CannotCreateBeside(_), None) => SaveFailure::Error(layer_ui::DocumentDeliveryMessage::DestinationChanged.message(localization).to_string()),
        (E::ReadOnly(_), None) => SaveFailure::Error(open_to_save(name, localization)),
        (E::Unverified { target, written, cause }, _) => SaveFailure::Doubt { place: Some(Box::new(layer_ui::Place::Outside(resolve(&target)))), reason: DoubtReason::Unverified { written }, detail: Some(cause.to_string()) },
        (E::Unreachable(_), _) => SaveFailure::Error(localization.text(layer_ui::MessageId::COMMON_ACTION_FAILED).to_string()),
        (other, _) => SaveFailure::Error(other.to_string()),
    }
}

pub(super) fn open_to_save(name: &str, localization: &Localizer) -> String {
    let mut args = layer_ui::FluentArgs::new();
    args.set("name", name);
    localization.format(layer_ui::MessageId::DOCUMENTS_SAVE_OPEN_FIRST, &args)
}

fn save_window_notice(result: &Result<SavedTarget, SaveFailure>, loc: &Localizer, cancelled: &AtomicBool) -> Option<String> {
    let cancel = cancelled.load(Ordering::Relaxed);
    match result {
        Ok(SavedTarget { conflict_copy: Some((original, copy)), .. }) => {
            let mut args = layer_ui::FluentArgs::new();
            args.set("name", original.as_str());
            args.set("copy", copy.as_str());
            Some(loc.format(layer_ui::MessageId::GALLERY_NOTICE_CONFLICT, &args))
        }
        Err(SaveFailure::Doubt { reason, detail, .. }) if !(matches!(reason, DoubtReason::Gone) && cancel) => detail.clone(),
        Err(SaveFailure::UnnamedDoubt { detail, .. }) if !cancel => detail.clone(),
        Err(SaveFailure::Error(error)) if !cancel => Some(error.clone()),
        _ => None,
    }
}

pub(super) fn finish_save<R: CanvasRenderer>(session: &mut UiSession<R>, id: u32, result: Result<SavedTarget, SaveFailure>, cancelled: &AtomicBool) -> Result<UiChange, String> {
    match result {
        Ok(saved) => {
            let mut change = session.complete_save(
                id,
                Some(saved.place),
                layer_ui::FileOutcome::Verified(saved.fingerprint),
                None,
            )?;
            if let Some((original, copy)) = saved.conflict_copy {
                let mut args = layer_ui::FluentArgs::new();
                args.set("name", original.as_str());
                args.set("copy", copy.as_str());
                let msg = session.localization().format(layer_ui::MessageId::GALLERY_NOTICE_CONFLICT, &args);
                change = change.merged(session.publish_window_notice(msg));
            }
            Ok(change)
        }
        Err(SaveFailure::Doubt { place, reason, detail }) => {
            let error = (!(matches!(reason, DoubtReason::Gone) && cancelled.load(Ordering::Relaxed))).then_some(detail).flatten();
            let outcome = match reason {
                DoubtReason::Gone => layer_ui::FileOutcome::Gone,
                DoubtReason::Unverified { written } => layer_ui::FileOutcome::Unverified(written),
            };
            session.complete_save(id, place.map(|p| *p), outcome, error)
        }
        Err(SaveFailure::UnnamedDoubt { place, detail }) => session.complete_save(id, place.map(|p| *p), layer_ui::FileOutcome::UnnamedDoubt, (!cancelled.load(Ordering::Relaxed)).then_some(detail).flatten()),
        Err(SaveFailure::Untouched | SaveFailure::AskDialog { .. }) => session.complete_save(id, None, layer_ui::FileOutcome::Untouched, None),
        Err(_) if cancelled.load(Ordering::Relaxed) => session.complete_save(id, None, layer_ui::FileOutcome::Untouched, None),
        Err(SaveFailure::Error(error)) => session.complete_save(id, None, layer_ui::FileOutcome::Untouched, Some(error)),
    }
}

fn finish_export(session: &mut Session, id: u32, result: Result<bool, String>, job: &CaptureControl) -> Result<UiChange, String> {
    match result {
        Ok(exported) => session.complete_document_request(id, Ok(exported)),
        Err(_) if job.is_cancelled() => session.complete_document_request(id, Ok(false)),
        Err(error) => session.complete_document_request(id, Err(error)),
    }
}

#[cfg(target_arch = "wasm32")]
pub(super) type OpenPhotoDecoder = layer_host::photo_reader::Decoder;
#[cfg(not(target_arch = "wasm32"))]
pub(super) type OpenPhotoDecoder = layer_host::photo_reader::LayeredDecoder;

pub(super) fn open_photo_decoder(services: &dyn HostServices) -> OpenPhotoDecoder {
    #[cfg(target_arch = "wasm32")]
    { services.photo_decoder() }
    #[cfg(not(target_arch = "wasm32"))]
    { services.photo_layers_decoder() }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn open_file_async(
    file: FileHandle,
    decoder: OpenPhotoDecoder,
    policy: PhotoOpenPolicy,
    localization: &Localizer,
    control: CaptureControl,
    ask: bool,
    psd_worker: Option<WorkerLane>,
    require_worker_for_layered: bool,
    yielder: ctk_runtime::platform::TurnYielder,
    fonts: Option<&crate::fonts::FontShop>,
) -> Result<Opened, String> {
    let (mut source, layered_tiff) = if require_worker_for_layered || psd_worker.is_some() {
        let prefix = file.read_prefix(layer_psd::procreate::SNIFF_PREFIX_BYTES).await.map_err(|e| e.to_string())?;
        let procreate = match psd_worker::is_procreate_file_async(&file, &prefix, psd_worker.as_ref()).await {
            Outcome::Done(procreate) => procreate,
            Outcome::Cancelled => return Err("The file was not opened".into()),
            Outcome::Failed(error) => return Err(error),
        };
        let layered_tiff = !procreate
            && match psd_worker::is_layered_tiff_file_async(&file, &prefix, psd_worker.as_ref(), control.cancellation_flag()).await {
                Outcome::Done(layered) => layered,
                Outcome::Cancelled => return Err("The file was not opened".into()),
                Outcome::Failed(_) => false,
            };
        (
            layer_ui::ImportSource::identify(&prefix, procreate || layered_tiff, layer_ui::ImportIntent::Open).ok(),
            layered_tiff,
        )
    } else {
        (None, false)
    };
    if source == Some(layer_ui::ImportSource::Psd) {
        let Some(lane) = psd_worker.as_ref() else {
            return Err(localization.text(layer_ui::MessageId::DOCUMENTS_IMPORT_ERROR_WORKER_UNAVAILABLE).to_string());
        };
        let source_name = if file.name().is_empty() {
            "Drawing.psd".to_owned()
        } else {
            file.name().to_owned()
        };
        let req = psd_worker::encode_open_request(&source_name)?;
        let input_file = psd_worker::worker_input_file(&file);
        match lane.call_file(psd_worker::psd_open_file_worker_job, req, input_file).await {
            Outcome::Done(output) => {
                return psd_worker::decode_open_response_async(output, source_name, control, yielder)
                    .await
                    .map(|drawing| Opened::Drawing(Box::new(drawing)));
            }
            Outcome::Cancelled => return Err("The file was not opened".into()),
            Outcome::Failed(error) if layered_tiff && error == psd_worker::LAYERED_TIFF_FALLBACK => {
                source = Some(layer_ui::ImportSource::Photo);
            }
            Outcome::Failed(error) => return Err(error),
        }
    }
    if let (Some(layer_ui::ImportSource::Photo), Some(lane)) = (source, &psd_worker) {
        let req = psd_worker::encode_picture_request(&open_name(&file, localization), policy)?;
        return match lane.call_file(psd_worker::picture_package_file_worker_job, req, psd_worker::worker_input_file(&file)).await {
            Outcome::Done(output) => psd_worker::decode_picture_open_response_async(output, policy, ask, control, yielder).await,
            Outcome::Cancelled => Err("The file was not opened".into()),
            Outcome::Failed(error) => Err(error),
        };
    }
    let _ = file.ensure_readable().await;
    let cancelled = control.cancellation_flag();
    let Some(shop) = fonts else {
        return read_open(file, decoder, policy, localization, cancelled, ask);
    };
    shop.with_fonts(|error| error == layer_ui::SVG_ERROR_PENDING_FONTS, |fonts| {
        let reader = file.read().map_err(|e| e.to_string())?;
        read_open_from_reader_with_limits_and_fonts(
            file.clone(),
            reader,
            decoder,
            policy,
            layer_ui::photo_decode_limits(),
            localization,
            cancelled,
            ask,
            Some(fonts),
        )
    }).await
}

pub(super) fn open_name(file: &FileHandle, localization: &Localizer) -> Arc<str> {
    layer_ui::photo_name(if file.name().is_empty() { "Drawing.capy" } else { file.name() }, localization)
}

pub(super) fn read_open(file: FileHandle, decoder: OpenPhotoDecoder, policy: PhotoOpenPolicy, localization: &Localizer,
    cancelled: &AtomicBool, ask: bool,
) -> Result<Opened, String> {
    let reader = file.read().map_err(|e| e.to_string())?;
    read_open_from_reader_with_limits(file, reader, decoder, policy, layer_ui::photo_decode_limits(), localization, cancelled, ask)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn read_open_from_reader_with_limits(
    file: FileHandle,
    reader: Box<dyn ctk_runtime::services::ReadSeek>,
    decoder: OpenPhotoDecoder,
    policy: PhotoOpenPolicy,
    photo_limits: layer_color::photo::DecodeLimits,
    localization: &Localizer,
    cancelled: &AtomicBool,
    ask: bool,
) -> Result<Opened, String> {
    read_open_from_reader_with_limits_and_fonts(
        file,
        reader,
        decoder,
        policy,
        photo_limits,
        localization,
        cancelled,
        ask,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn read_open_from_reader_with_limits_and_fonts(
    file: FileHandle,
    reader: Box<dyn ctk_runtime::services::ReadSeek>,
    decoder: OpenPhotoDecoder,
    policy: PhotoOpenPolicy,
    photo_limits: layer_color::photo::DecodeLimits,
    localization: &Localizer,
    cancelled: &AtomicBool,
    ask: bool,
    fonts: Option<&dyn layer_text::FontSource>,
) -> Result<Opened, String> {
    let name = open_name(&file, localization);
    #[cfg(target_arch = "wasm32")]
    let outcome = layer_ui::read_import_with_decoder_and_fonts(
        reader, layer_ui::ImportIntent::Open, policy, Arc::clone(&name), Some(localization), Default::default(), photo_limits, cancelled, fonts,
        |mut input, limits, cancelled| decoder(&mut input, limits, cancelled),
    )?;
    #[cfg(not(target_arch = "wasm32"))]
    let outcome = layer_ui::read_import_with_layered_decoder_and_fonts(
        reader, layer_ui::ImportIntent::Open, policy, Arc::clone(&name), localization, Default::default(), photo_limits, cancelled, fonts,
        |mut input, limits, cancelled| decoder(&mut input, limits, cancelled),
    )?;
    match outcome {
        layer_ui::ImportOutcome::Package(outcome) => {
            let view = layer_ui::PackageView::new(outcome)?;
            if ask { Ok(Opened::Package(view, file)) } else { Err(view.reason().to_owned()) }
        }
        layer_ui::ImportOutcome::Editable(imported) => {
            let location = imported.source.adoption_location(file_location(&file, localization).ok());
            if ask && imported.interpretation_required(policy).is_some() { return Ok(Opened::Interpret(Box::new(imported), location)); }
            let fingerprint = imported.destination_fingerprint(cancelled)?;
            let psd = matches!(imported.source, layer_ui::ImportSource::Psd | layer_ui::ImportSource::Svg).then(|| OpenedPsd {
                source_name: imported.psd_source_name.unwrap_or_else(|| name.to_string()),
                saved_composite: imported.saved_composite,
            });
            Ok(Opened::Drawing(Box::new(OpenedDrawing {
                project: imported.project,
                location,
                fingerprint,
                psd,
                kind: OpenedKind::Import(imported.source),
            })))
        }
    }
}

async fn write_package(view: &layer_ui::PackageView, original: &FileHandle, destination: &FileHandle, preview: bool, refusal: &str, staged: Option<StagedStoreWrite>, local: &LocalFiles) -> Result<(), String> {
    let cancelled = AtomicBool::new(false);
    let same = destination.same_entry(original).await.map_err(|_| refusal.to_owned())?;
    let stage = |want_preview| StagedStoreWrite::stage(None, |mut out| if want_preview { view.export_preview(&mut out, &cancelled) } else { view.copy_original(&mut out, &cancelled) });
    if same {
        let emptied = destination.local_path().is_none() && destination.byte_len() == Some(0);
        let replaced = preview && match &staged { Some(s) => matches_chosen(destination, s.fingerprint(), local, None).await == Some(true), None => false };
        if emptied || replaced {
            let restore = match staged { Some(s) if !preview => s, _ => stage(false)? };
            deliver_verified(destination, restore, local, None).await?;
        }
        return Err(refusal.to_owned());
    }
    let staged = match staged { Some(s) => s, None => stage(preview)? };
    deliver_verified(destination, staged, local, None).await.map_err(String::from)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::owner::tests::DummyRenderer;
    use ctk_runtime::services::{Completion, PlatformFile, ReadSeek};
    use layer_host::gallery::{AndroidRawEntry, GalleryBackendError};
    use layer_ui::{CommandId, Platform, UiLanguage};
    use std::io::{Cursor, Write};
    use std::sync::Mutex;

    type DeferredCommit = Arc<Mutex<Option<(Vec<u8>, Completion<()>)>>>;

    struct MemoryHandle {
        name: String,
        uri: String,
        bytes: Arc<Mutex<Vec<u8>>>,
        fail_commit: Option<String>,
        comparison: Option<Result<bool, ServiceError>>,
        reported_length: Option<Option<u64>>,
        deferred: Option<DeferredCommit>,
    }

    impl MemoryHandle {
        fn new(uri: &str, name: &str, bytes: &Arc<Mutex<Vec<u8>>>) -> Self {
            Self { name: name.to_owned(), uri: uri.to_owned(), bytes: Arc::clone(bytes), fail_commit: None, comparison: None, reported_length: None, deferred: None }
        }

        fn pair(uri: &str, name: &str, initial: &[u8]) -> (FileHandle, Arc<Mutex<Vec<u8>>>) {
            let bytes = Arc::new(Mutex::new(initial.to_vec()));
            (FileHandle::new(Self::new(uri, name, &bytes)), bytes)
        }

        fn failing(uri: &str, name: &str, initial: &[u8], reason: &str) -> (FileHandle, Arc<Mutex<Vec<u8>>>) {
            let bytes = Arc::new(Mutex::new(initial.to_vec()));
            (FileHandle::new(Self { fail_commit: Some(reason.to_owned()), ..Self::new(uri, name, &bytes) }), bytes)
        }

        fn deferred(
            uri: &str,
            name: &str,
            initial: &[u8],
        ) -> (FileHandle, Arc<Mutex<Vec<u8>>>, DeferredCommit) {
            let bytes = Arc::new(Mutex::new(initial.to_vec()));
            let deferred = Arc::new(Mutex::new(None));
            (FileHandle::new(Self { deferred: Some(Arc::clone(&deferred)), ..Self::new(uri, name, &bytes) }), bytes, deferred)
        }
    }

    impl PlatformFile for MemoryHandle {
        fn name(&self) -> &str { &self.name }
        fn uri(&self) -> &str { &self.uri }
        fn local_path(&self) -> Option<&Path> { None }
        fn byte_len(&self) -> Option<u64> { self.reported_length.unwrap_or_else(|| Some(self.bytes.lock().unwrap().len() as u64)) }
        fn as_any(&self) -> Option<&dyn std::any::Any> { Some(self) }
        fn same_entry(&self, other: &FileHandle, done: Completion<bool>) {
            let other = other.as_any().and_then(|any| any.downcast_ref::<Self>());
            done(self.comparison.clone().unwrap_or_else(|| other.map(|other| Arc::ptr_eq(&self.bytes, &other.bytes)).ok_or(ServiceError::Unsupported)));
        }
        fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> {
            Ok(Box::new(Cursor::new(self.bytes.lock().unwrap().clone())))
        }
        fn current(&self, done: Completion<FileHandle>) {
            done(Ok(FileHandle::new(Self::new(&self.uri, &self.name, &self.bytes))));
        }
        fn write(&self) -> std::io::Result<Box<dyn Write + Send>> {
            struct Sink(Arc<Mutex<Vec<u8>>>, Vec<u8>);
            impl Write for Sink {
                fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                    self.1.extend_from_slice(buf);
                    Ok(buf.len())
                }
                fn flush(&mut self) -> std::io::Result<()> {
                    *self.0.lock().unwrap() = self.1.clone();
                    Ok(())
                }
            }
            Ok(Box::new(Sink(Arc::clone(&self.bytes), Vec::new())))
        }
        fn commit_bytes(&self, bytes: Vec<u8>, done: Completion<()>) {
            if let Some(reason) = &self.fail_commit {
                done(Err(ServiceError::Failed(reason.clone())));
                return;
            }
            if let Some(slot) = &self.deferred {
                *slot.lock().unwrap() = Some((bytes, done));
                return;
            }
            *self.bytes.lock().unwrap() = bytes;
            done(Ok(()));
        }
    }

    fn save_request_id(session: &UiSession<DummyRenderer>) -> u32 {
        session
            .state()
            .requests
            .iter()
            .find(|r| matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::Save { .. } }))
            .expect("save request")
            .id
    }

    fn use_temporary_storage() {
        let temp_dir = std::env::temp_dir().join(format!("capy-requests-nonlocal-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&temp_dir);
        let _ = layer_core::temp_files::set_directory(temp_dir);
    }

    #[test]
    fn save_as_accepts_writable_nonlocal_handle() {
        use_temporary_storage();
        let localization = Localizer::shared(UiLanguage::English);
        let cases = [
            ("content://com.android.externalstorage.documents/document/primary%3ADocuments%2FSketch.capy", "Sketch.capy", Platform::Android),
            ("web-file:1/Sketch.capy", "Sketch.capy", Platform::Web),
        ];

        for (uri, name, platform) in cases {
            let mut session = UiSession::from_project_localized(
                DummyRenderer,
                layer_ui::new_drawing(64, 64, &localization).unwrap(),
                layer_ui::BeginSource::Clean,
                [800, 600],
                platform,
                localization.clone(),
            )
            .unwrap();
            let doc_id = session.engine().document().artwork.id;
            session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
            let expected_layers = session.engine().document().artwork.occurrences.len();
            assert!(session.state().document_file.modified);

            session.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs }).unwrap();
            let id = save_request_id(&session);

            let (handle, bytes, deferred) = MemoryHandle::deferred(uri, name, &[]);
            assert!(handle.local_path().is_none());
            let destination = SaveDestination::chosen(&handle, &localization)
                .expect("non-local handle must be accepted by SaveDestination::chosen");
            let save = CapturedSave::new(&mut session, id, destination).unwrap();

            let cancelled = AtomicBool::new(false);
            let mut fut = std::pin::pin!(save.write_async(&cancelled));
            let waker = std::task::Waker::noop();
            let mut cx = std::task::Context::from_waker(waker);

            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            let (committed_bytes, done) = loop {
                assert!(
                    Future::poll(fut.as_mut(), &mut cx).is_pending(),
                    "write_async must wait for async commit before completing ({uri})"
                );
                if let Some(queued) = deferred.lock().unwrap().take() {
                    break queued;
                }
                assert!(std::time::Instant::now() < deadline, "commit queued ({uri})");
                std::thread::sleep(std::time::Duration::from_millis(2));
            };
            assert!(
                session.state().document_file.modified,
                "dirty flag must stay set until commit resolves ({uri})"
            );

            assert!(!committed_bytes.is_empty());
            *bytes.lock().unwrap() = committed_bytes.clone();
            done(Ok(()));

            let result = match Future::poll(fut.as_mut(), &mut cx) {
                std::task::Poll::Ready(res) => res,
                std::task::Poll::Pending => panic!("commit finished but future stayed pending"),
            };
            let SavedTarget { place, fingerprint, .. } = result.as_ref().expect("save succeeded");
            let saved_loc = place.location().expect("outside save location");
            assert_eq!(saved_loc.uri, uri);
            assert_eq!(saved_loc.name, name);
            assert_eq!(fingerprint.bytes, committed_bytes.len() as u64);

            finish_save(&mut session, id, result, &cancelled).unwrap();
            assert!(!session.state().document_file.modified);
            assert_eq!(
                session.state().document_file.location.as_ref().map(|l| l.uri.as_str()),
                Some(uri)
            );

            let reopened = read_open(
                handle,
                layer_host::photo_reader::local_layers,
                PhotoOpenPolicy::default(),
                &localization,
                &cancelled,
                false,
            )
            .expect("saved non-local package must reopen through the same handle");
            let Opened::Drawing(opened) = reopened else { panic!("expected master drawing") };
            let OpenedDrawing { project: reopened_doc, location: reopened_loc, fingerprint: reopened_fp, .. } = *opened;
            assert_eq!(reopened_doc.artwork.id, doc_id);
            assert_eq!(reopened_doc.artwork.occurrences.len(), expected_layers);
            assert_eq!(reopened_loc.as_ref().map(|l| l.uri.as_str()), Some(uri));
            assert_eq!(reopened_fp.map(|fp| fp.bytes), Some(committed_bytes.len() as u64));
        }
    }

    #[test]
    fn save_as_nonlocal_cancel_and_failed_commit_preserve_previous_bytes_and_dirty_state() {
        let localization = Localizer::shared(UiLanguage::English);

        let mut cancel_session = UiSession::from_project_localized(
            DummyRenderer,
            layer_ui::new_drawing(64, 64, &localization).unwrap(),
            layer_ui::BeginSource::Clean,
            [800, 600],
            Platform::Android,
            localization.clone(),
        )
        .unwrap();
        cancel_session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
        cancel_session.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs }).unwrap();
        let cancel_id = save_request_id(&cancel_session);
        let (cancel_handle, cancel_bytes) =
            MemoryHandle::pair("content://doc/Cancel.capy", "Cancel.capy", b"previous-version");
        let cancel_dest = SaveDestination::chosen(&cancel_handle, &localization).unwrap();
        let cancel_flag = AtomicBool::new(true);
        let cancel_result = CapturedSave::new(&mut cancel_session, cancel_id, cancel_dest)
            .map_err(SaveFailure::Error)
            .and_then(|save| pollster::block_on(save.write_async(&cancel_flag)));
        assert!(cancel_result.is_err());
        finish_save(&mut cancel_session, cancel_id, cancel_result, &cancel_flag).unwrap();
        assert!(cancel_session.state().document_file.modified);
        assert!(cancel_session.state().host_error.is_none());
        assert_eq!(&*cancel_bytes.lock().unwrap(), b"previous-version");

        let mut fail_session = UiSession::from_project_localized(
            DummyRenderer,
            layer_ui::new_drawing(64, 64, &localization).unwrap(),
            layer_ui::BeginSource::Clean,
            [800, 600],
            Platform::Web,
            localization.clone(),
        )
        .unwrap();
        fail_session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
        fail_session.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs }).unwrap();
        let fail_id = save_request_id(&fail_session);
        let (fail_handle, fail_bytes) =
            MemoryHandle::failing("web-file:2/Fail.capy", "Fail.capy", b"previous-web", "Quota exceeded");
        let fail_dest = SaveDestination::chosen(&fail_handle, &localization).unwrap();
        let fail_flag = AtomicBool::new(false);
        let fail_result = CapturedSave::new(&mut fail_session, fail_id, fail_dest)
            .map_err(SaveFailure::Error)
            .and_then(|save| pollster::block_on(save.write_async(&fail_flag)));
        assert!(fail_result.is_err());
        finish_save(&mut fail_session, fail_id, fail_result, &fail_flag).unwrap();
        assert!(fail_session.state().document_file.modified);
        assert!(fail_session.state().host_error.is_some());
        assert_eq!(&*fail_bytes.lock().unwrap(), b"previous-web");
    }

    #[test]
    fn save_as_waits_for_unread_package_tiles_instead_of_blocking_on_them() {
        use layer_core::package::{codec::{self, OpenOutcome, PreparedPackage}, store_io::FileFuture, ByteRange, ByteSource, ImmutableBacking, RangeState};
        use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey, TILE_SIZE};
        use std::task::{Context, Poll, Waker};

        struct Gated {
            bytes: Arc<[u8]>,
            gate: Mutex<(bool, Vec<Waker>)>,
        }
        impl Gated {
            fn set(&self, open: bool) {
                let wakers = {
                    let mut gate = self.gate.lock().unwrap();
                    gate.0 = open;
                    std::mem::take(&mut gate.1)
                };
                wakers.into_iter().for_each(Waker::wake);
            }
        }
        impl ByteSource for Gated {
            fn byte_len(&self) -> u64 { self.bytes.byte_len() }
            fn resident_bytes(&self) -> usize { 0 }
            fn poll(&self, offset: u64, length: usize) -> Result<RangeState, String> {
                if self.gate.lock().unwrap().0 { self.bytes.poll(offset, length) } else { Ok(RangeState::Pending) }
            }
            fn wait(&self, offset: u64, length: usize) -> FileFuture<'_, ByteRange> {
                Box::pin(std::future::poll_fn(move |cx| {
                    let mut gate = self.gate.lock().unwrap();
                    if !gate.0 {
                        gate.1.push(cx.waker().clone());
                        return Poll::Pending;
                    }
                    Poll::Ready(match self.bytes.poll(offset, length)? {
                        RangeState::Ready(bytes) => Ok(bytes),
                        RangeState::Pending => Err("Unread test range".into()),
                    })
                }))
            }
        }

        let localization = Localizer::shared(UiLanguage::English);
        let cancelled = AtomicBool::new(false);
        let mut drawing = layer_ui::new_drawing(TILE_SIZE * 2, TILE_SIZE, &localization).unwrap();
        let samples = [12, 34, 56, 255].repeat((TILE_SIZE * TILE_SIZE) as usize);
        let descriptor = drawing.composition().color.paint_descriptor();
        let Some(layer_core::SourceTarget::Paint(paint)) = drawing.working.target else { panic!("new drawings target paint") };
        drawing.artwork.paint.get_mut(paint).unwrap().raster = RasterRevision::backed(RasterData {
            tiles: [0, 1].map(|column| {
                (TileKey { plane: RasterPlane::Color, coordinate: [column, 0] }, RasterTile::backed(TileBlob::encode(descriptor, &samples).unwrap()))
            }).into(),
            ..Default::default()
        });
        let mut packaged = Vec::new();
        let capture = layer_core::Editor::new(drawing).capture(1, Default::default()).unwrap();
        PreparedPackage::prepare(&capture, None, &cancelled).unwrap().write(&mut packaged, &cancelled).unwrap();
        let source = Arc::new(Gated { bytes: packaged.into(), gate: Mutex::new((true, Vec::new())) });
        let OpenOutcome::Candidate { artwork, memory, .. } =
            codec::open(ImmutableBacking::new(source.clone()).unwrap(), Default::default(), &cancelled).unwrap()
        else {
            panic!("the package must open lazily")
        };
        let opened = layer_core::Document::from_artwork(artwork).unwrap().with_memory(memory);
        let mut session =
            UiSession::from_project_localized(DummyRenderer, opened, layer_ui::BeginSource::Clean, [800, 600], Platform::Web, localization.clone()).unwrap();
        session.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs }).unwrap();
        let id = save_request_id(&session);
        let (handle, saved) = MemoryHandle::pair("web-file:3/Orca.capy", "Orca.capy", &[]);
        let save = CapturedSave::new(&mut session, id, SaveDestination::chosen(&handle, &localization).unwrap()).unwrap();

        source.set(false);
        let (polled, release) = std::sync::mpsc::channel::<()>();
        let releaser = {
            let source = source.clone();
            std::thread::spawn(move || {
                let _ = release.recv_timeout(std::time::Duration::from_secs(5));
                source.set(true);
            })
        };
        let mut write = std::pin::pin!(save.write_async(&cancelled));
        let first = write.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        let _ = polled.send(());
        releaser.join().unwrap();
        assert!(first.is_pending(), "saving must wait for unread tiles instead of blocking on them");
        pollster::block_on(write).unwrap();

        let saved: Arc<[u8]> = saved.lock().unwrap().clone().into();
        let OpenOutcome::Candidate { artwork, .. } =
            codec::open(ImmutableBacking::new(Arc::new(saved)).unwrap(), Default::default(), &cancelled).unwrap()
        else {
            panic!("the saved package must reopen")
        };
        let tiles = artwork.paint.get(paint).unwrap().raster.wait_data().unwrap().tiles.values().map(|tile| tile.wait_backing().unwrap()).collect::<Vec<_>>();
        assert_eq!(tiles.len(), 2);
        assert_ne!(tiles[0].resource_id(), tiles[1].resource_id());
        assert!(tiles.iter().all(|tile| tile.decode_on_worker().unwrap() == samples));
    }

    #[test]
    fn read_only_package_actions_write_other_entries_restore_an_emptied_original_and_never_write_unidentified_ones() {
        use layer_core::package::{codec::OpenOutcome, preview::Preview, ImmutableBacking};
        let original_bytes = b"an unsupported package kept byte for byte";
        let preview = Preview::from_rgba([1, 1], Arc::from([16, 32, 48, 255])).unwrap();
        let view = layer_ui::PackageView::new(OpenOutcome::Preserved {
            source: ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(&original_bytes[..]))).unwrap(),
            preview: Some(preview.clone()),
            outputs: Vec::new(),
            reason: "unsupported".into(),
        })
        .unwrap();
        let refused: Result<(), String> = Err("Choose a different file".into());
        let (original, original_kept) = MemoryHandle::pair("web-file:4/Unsupported.capy", "Unsupported.capy", original_bytes);
        let write = |original: &FileHandle, destination: &FileHandle, preview_only| {
            pollster::block_on(write_package(&view, original, destination, preview_only, "Choose a different file", None, &LocalFiles::default()))
        };
        for (preview_only, expected) in [(false, &original_bytes[..]), (true, preview.encoded().as_ref())] {
            let (distinct, written) = MemoryHandle::pair("web-file:5/Unsupported.capy", "Unsupported.capy", b"previous");
            write(&original, &distinct, preview_only).unwrap();
            assert_eq!(written.lock().unwrap().as_slice(), expected);
            for picked_again in [original.clone(), FileHandle::new(MemoryHandle::new("web-file:6/Unsupported.capy", "Unsupported.capy", &original_kept))] {
                original_kept.lock().unwrap().clear();
                assert_eq!(write(&original, &picked_again, preview_only), refused);
                assert_eq!(original_kept.lock().unwrap().as_slice(), original_bytes);
                *original_kept.lock().unwrap() = b"edited elsewhere".to_vec();
                assert_eq!(write(&original, &picked_again, preview_only), refused);
                assert_eq!(original_kept.lock().unwrap().as_slice(), b"edited elsewhere");
            }
            for uri in ["content://doc/Unsupported.capy", "web-file:9/Unsupported.capy"] {
                let unmeasured = MemoryHandle { reported_length: Some(None), ..MemoryHandle::new(uri, "Unsupported.capy", &original_kept) };
                assert_eq!(write(&original, &FileHandle::new(unmeasured), preview_only), refused);
                assert_eq!(original_kept.lock().unwrap().as_slice(), b"edited elsewhere");
            }
            for comparison in [Err(ServiceError::Unsupported), Err(ServiceError::Failed("NotFoundError".into())), Ok(false)] {
                let written = Arc::new(Mutex::new(b"previous".to_vec()));
                let download = comparison == Ok(false);
                let destination = MemoryHandle { comparison: Some(comparison), ..MemoryHandle::new("web-file:7/Preview.png", "Preview.png", &written) };
                assert_eq!(write(&original, &FileHandle::new(destination), preview_only), if download { Ok(()) } else { refused.clone() });
                assert_eq!(written.lock().unwrap().as_slice(), if download { expected } else { &b"previous"[..] });
            }
            original_kept.lock().unwrap().clear();
            let failing = MemoryHandle { fail_commit: Some("Quota exceeded".into()), ..MemoryHandle::new("web-file:8/Unsupported.capy", "Unsupported.capy", &original_kept) };
            assert_eq!(write(&original, &FileHandle::new(failing), preview_only), Err("Quota exceeded".into()));
        }
    }

    #[test]
    fn nonlocal_handles_work_for_export_extensions_and_never_probe_as_local_paths() {
        let localization = Localizer::shared(UiLanguage::English);
        let (png_handle, _) = MemoryHandle::pair("content://doc/Export.png", "Export.png", &[]);
        let dest = SaveDestination::chosen(&png_handle, &localization).unwrap();
        assert_eq!(dest.extension(), "png");
        assert!(dest.location.local_path().is_none());
        assert!(pollster::block_on(SaveDestination::writable(dest.location.clone(), None)).is_none());

        assert!(DocumentLocation {
            uri: "file:///home/user/Art.capy".into(),
            name: "Art.capy".into(),
        }.local_path().is_some());
        assert!(DocumentLocation {
            uri: r"C:\Users\Artist\Art.capy".into(),
            name: "Art.capy".into(),
        }.local_path().is_some());
        assert!(DocumentLocation {
            uri: "web-file:9/Art.capy".into(),
            name: "Art.capy".into(),
        }.local_path().is_none());
    }

    #[test]
    fn stage_brush_handles_refuses_oversized_file_before_ensure_readable() {
        use std::sync::atomic::AtomicUsize;

        struct OversizedFile {
            declared_len: u64,
            ensure_calls: Arc<AtomicUsize>,
            read_calls: Arc<AtomicUsize>,
        }

        impl PlatformFile for OversizedFile {
            fn name(&self) -> &str { "huge.abr" }
            fn uri(&self) -> &str { "web-file:1/huge.abr" }
            fn local_path(&self) -> Option<&Path> { None }
            fn byte_len(&self) -> Option<u64> { Some(self.declared_len) }
            fn ensure_readable(&self, done: Completion<()>) {
                self.ensure_calls.fetch_add(1, Ordering::SeqCst);
                done(Ok(()));
            }
            fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> {
                self.read_calls.fetch_add(1, Ordering::SeqCst);
                Ok(Box::new(Cursor::new(Vec::<u8>::new())))
            }
            fn write(&self) -> std::io::Result<Box<dyn Write + Send>> {
                Err(std::io::Error::other("read-only"))
            }
        }

        let ensure_calls = Arc::new(AtomicUsize::new(0));
        let read_calls = Arc::new(AtomicUsize::new(0));
        let handle = FileHandle::new(OversizedFile {
            declared_len: 2048,
            ensure_calls: Arc::clone(&ensure_calls),
            read_calls: Arc::clone(&read_calls),
        });
        let mut budget = BrushJobBudget::for_process().with_max_bytes(1024);
        let cancel = AtomicBool::new(false);
        let Outcome::Done(results) = pollster::block_on(stage_brush_handles(
            vec![handle], None, &mut budget, &cancel, None, TurnYielder::immediate(),
        )) else { panic!("expected Outcome::Done") };
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].0, "huge.abr");
        assert!(matches!(results[0].1, Err(BrushImportRefusal::MemoryBudget)));
        assert_eq!(ensure_calls.load(Ordering::SeqCst), 0);
        assert_eq!(read_calls.load(Ordering::SeqCst), 0);
    }

    type Replacement = (usize, Vec<u8>);

    struct HeldCompletions(Arc<Mutex<Vec<Completion<()>>>>);

    impl HeldCompletions {
        fn new() -> Self { Self(Arc::new(Mutex::new(Vec::new()))) }
        fn weak(&self) -> std::sync::Weak<Mutex<Vec<Completion<()>>>> { Arc::downgrade(&self.0) }
    }

    impl std::ops::Deref for HeldCompletions {
        type Target = Mutex<Vec<Completion<()>>>;
        fn deref(&self) -> &Self::Target { &self.0 }
    }

    impl Drop for HeldCompletions {
        fn drop(&mut self) {
            if let Ok(mut list) = self.0.lock() {
                for done in list.drain(..) { done(Err(ServiceError::Failed("test dropped".into()))); }
            }
        }
    }

    #[derive(Clone)]
    struct PickedFile {
        uri: String,
        bytes: Arc<Mutex<Vec<u8>>>,
        access: Arc<Mutex<Result<(), ServiceError>>>,
        asked: Arc<std::sync::atomic::AtomicUsize>,
        handle: bool,
        snapshot: Option<Vec<u8>>,
        replace_after_reads: Arc<Mutex<Option<Replacement>>>,
        held: Option<std::sync::Weak<Mutex<Vec<Completion<()>>>>>,
        held_access: Option<std::sync::Weak<Mutex<Vec<Completion<()>>>>>,
        current_err: Arc<Mutex<Option<ServiceError>>>,
        tamper_commit: Arc<Mutex<Option<Vec<u8>>>>,
    }

    impl PickedFile {
        fn new(uri: &str, bytes: &[u8]) -> Self {
            Self { uri: uri.into(), bytes: Arc::new(Mutex::new(bytes.to_vec())), access: Arc::new(Mutex::new(Ok(()))), asked: Arc::default(), handle: true,
                snapshot: None, replace_after_reads: Arc::default(), held: None, held_access: None, current_err: Arc::default(), tamper_commit: Arc::default() }
        }

        fn asked(&self) -> usize { self.asked.load(Ordering::SeqCst) }

        fn contents(&self) -> Vec<u8> { self.bytes.lock().unwrap().clone() }

        fn layers(&self) -> usize {
            let opened = read_open(FileHandle::new(self.clone()), layer_host::photo_reader::local_layers, PhotoOpenPolicy::default(),
                &Localizer::shared(UiLanguage::English), &AtomicBool::new(false), false);
            let Ok(Opened::Drawing(drawing)) = opened else { panic!("the saved file reopens as a drawing") };
            drawing.project.artwork.occurrences.len()
        }
    }

    impl PlatformFile for PickedFile {
        fn name(&self) -> &str { self.uri.rsplit('/').next().unwrap() }
        fn uri(&self) -> &str { &self.uri }
        fn local_path(&self) -> Option<&Path> { None }
        fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> { Ok(Box::new(Cursor::new(self.contents()))) }
        fn write(&self) -> std::io::Result<Box<dyn Write + Send>> { Err(std::io::Error::other("unused")) }
        fn entry(&self) -> Option<FileHandle> { self.handle.then(|| FileHandle::new(self.clone())) }
        fn request_write_access(&self, ask: bool, done: Completion<()>) {
            self.asked.fetch_add(usize::from(ask), Ordering::SeqCst);
            if let Some(held) = &self.held_access {
                match held.upgrade() {
                    Some(list) => list.lock().unwrap().push(done),
                    None => done(Err(ServiceError::Failed("test dropped".into()))),
                }
                return;
            }
            done(self.access.lock().unwrap().clone());
        }
        fn current(&self, done: Completion<FileHandle>) {
            if let Some(err) = self.current_err.lock().unwrap().clone() {
                done(Err(err));
                return;
            }
            done(Ok(FileHandle::new(Self { snapshot: Some(self.contents()), ..self.clone() })));
        }
        fn read_range(&self, offset: u64, max_bytes: usize, done: Completion<Vec<u8>>) {
            let contents = self.contents();
            let read = match &self.snapshot {
                Some(taken) if *taken != contents => Err(ServiceError::Failed("The file changed after it was opened for reading".into())),
                _ => {
                    let start = contents.len().min(offset as usize);
                    Ok(contents[start..contents.len().min(start + max_bytes)].to_vec())
                }
            };
            let mut replace = self.replace_after_reads.lock().unwrap();
            if let Some((reads, _)) = replace.as_mut() { *reads -= 1; }
            if let Some((0, bytes)) = replace.take_if(|(reads, _)| *reads == 0) { *self.bytes.lock().unwrap() = bytes; }
            done(read);
        }
        fn commit_bytes(&self, bytes: Vec<u8>, done: Completion<()>) {
            match &self.held {
                Some(held) => match held.upgrade() {
                    Some(list) => {
                        let stored = self.tamper_commit.lock().unwrap().take().unwrap_or(bytes);
                        let slot = Arc::clone(&self.bytes);
                        list.lock().unwrap().push(Box::new(move |result| {
                            if result.is_ok() {
                                *slot.lock().unwrap() = stored;
                            }
                            done(result);
                        }));
                    }
                    None => done(Err(ServiceError::Failed("test dropped".into()))),
                },
                None => {
                    let stored = self.tamper_commit.lock().unwrap().take().unwrap_or(bytes);
                    *self.bytes.lock().unwrap() = stored;
                    done(Ok(()));
                }
            }
        }
    }

    fn fingerprint(bytes: &[u8]) -> DestinationFingerprint {
        let mut writer = layer_ui::FingerprintWriter::new(std::io::sink());
        writer.write_all(bytes).unwrap();
        writer.finish()
    }

    type Fixture = crate::owner::fixture::OwnerFixture;

    const ORCA: &[u8] = include_bytes!("../../../layer-core/tests/compat/1.0.15/app-preview.capy");

    fn turn_until(owner: &mut Fixture, what: &str, done: impl Fn(&Fixture) -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        owner.turn();
        while !done(owner) {
            assert!(std::time::Instant::now() < deadline, "{what}");
            owner.turn();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    fn settle(owner: &mut Fixture, what: &str, done: impl Fn(&Fixture) -> bool) {
        turn_until(owner, what, |owner| done(owner) && !owner.session().document_busy() && !owner.host_requests_busy() && owner.pending_requests() == 0);
    }

    fn opened(file: &PickedFile) -> (Fixture, ctk_headless::HeadlessServices) {
        use_temporary_storage();
        let chooser = ctk_headless::HeadlessServices::default();
        chooser.answer(FileChoice::Selected(vec![FileHandle::new(file.clone())]));
        let mut owner = Fixture::with_photo_decoder(None, Arc::new(chooser.clone()), layer_host::photo_reader::local);
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        let uri = file.uri.clone();
        settle(&mut owner, "the picked drawing opens", move |owner| owner.state().document_file.location.as_ref().is_some_and(|location| location.uri == uri));
        (owner, chooser)
    }

    thread_local! { static REASON: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) }; }

    #[test]
    fn a_run_never_asks_for_access_and_names_the_drawing_while_save_still_asks() {
        for (access, reason) in [(ServiceError::Denied, "“Orca.capy” isn’t saved yet. Open it and choose Save."),
            (ServiceError::NotFound, "The saved drawing changed or is unavailable. Use Save As to keep both copies.")] {
            let file = PickedFile::new("web-file:1/Orca.capy", ORCA);
            let (mut owner, chooser) = opened(&file);
            edit(&mut owner);
            *file.access.lock().unwrap() = Err(access);
            let tab = owner.runtime().drawing_tabs.selected();
            owner.app_mut().rt.save_drawings(vec![tab], |_, ended| REASON.set(ended.reason));
            settle(&mut owner, "the run ends", |owner| owner.runtime().requests.save_run.is_none());
            assert_eq!((REASON.take().as_deref(), owner.state().host_error.as_deref()), (Some(reason), None));
            assert_eq!((file.asked(), chooser.chooser_requests().len()), (0, 1));
            assert!(owner.state().document_file.modified && !owner.state().document_file.busy);

            owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
            settle(&mut owner, "save asks for a place", |owner| chooser.chooser_requests().len() == 2 && !owner.state().document_file.busy);
            assert_eq!(file.asked(), 1);
        }
    }

    #[test]
    fn a_run_leaves_a_save_that_waits_for_an_answer_alone_and_names_its_drawing() {
        let (mut owner, chooser) = opened(&PickedFile::new("web-file:1/Orca.capy", ORCA));
        picker_empties_file(&chooser, true);
        chooser.set_user_activation(false);
        edit(&mut owner);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        turn_until(&mut owner, "the built drawing asks for a location", |owner| owner.session().import_prompt().is_some());
        let tab = owner.runtime().drawing_tabs.selected();
        owner.app_mut().rt.save_drawings(vec![tab], |_, ended| REASON.set(ended.reason.filter(|_| ended.unsaved.len() == 1)));
        assert_eq!(REASON.take().as_deref(), Some("“Orca.capy” isn’t saved yet. Open it and choose Save."));
        assert!(owner.session().import_prompt().is_some() && owner.runtime().requests.saves.len() == 1, "the question stays");

        owner.send(OwnerMsg::RequestClose);
        for _ in 0..32 { owner.turn(); }
        assert!(owner.runtime().close_state == crate::owner::WindowCloseState::Open && owner.session().import_prompt().is_some(), "closing the window leaves it to the painter too");
    }

    const DRIVE: &str = "content://drive/tree/root";
    const DRIVE_TRASH: &str = "content://drive/tree/root/document/trash";

    #[derive(Default)]
    struct DriveFolder { trash: AtomicBool, deleted: AtomicBool, listed: Mutex<Vec<String>> }

    impl layer_host::gallery::AndroidGalleryBridge for DriveFolder {
        fn list(&self, _: &str, tree: Option<&str>) -> Result<layer_host::gallery::Listing<AndroidRawEntry>, GalleryBackendError> {
            let Some(tree) = tree else { return Ok(Vec::new().into()) };
            self.listed.lock().unwrap().push(tree.into());
            let entry = |rel_path: &str, directory, id: &str| AndroidRawEntry { rel_path: rel_path.into(), directory, size: 1, modified_ms: 1, uri: format!("{DRIVE}/document/{id}") };
            let (trash, deleted) = (self.trash.load(Ordering::SeqCst), self.deleted.load(Ordering::SeqCst));
            if tree == DRIVE_TRASH { return Ok(deleted.then(|| entry("Orca.capy", false, "Orca.capy")).into_iter().collect::<Vec<_>>().into()); }
            let orca = entry(if deleted { ".recently-deleted/Orca.capy" } else { "Orca.capy" }, false, "Orca.capy");
            Ok(trash.then(|| entry(".recently-deleted", true, "trash")).into_iter().chain([orca]).collect::<Vec<_>>().into())
        }
        fn has_saf_tree(&self, _: &str) -> bool { true }
        fn open_read(&self, uri: &str) -> Result<std::fs::File, GalleryBackendError> { Err(GalleryBackendError::NotFound(uri.into())) }
        fn write_from_file(&self, _: &str, _: Option<&str>, path: &str, _: &Path, _: bool) -> Result<layer_host::gallery::AndroidWriteReply, GalleryBackendError> { Err(GalleryBackendError::ReadOnly(path.into())) }
        fn rename(&self, _: &str, _: Option<&str>, _: &str, _: &str, _: bool) -> Result<(), GalleryBackendError> { self.deleted.store(true, Ordering::SeqCst); Ok(()) }
        fn remove(&self, _: &str, _: Option<&str>, path: &str, _: bool) -> Result<(), GalleryBackendError> { Err(GalleryBackendError::ReadOnly(path.into())) }
        fn mkdir(&self, _: &str, _: Option<&str>, _: &str) -> Result<(), GalleryBackendError> { self.trash.store(true, Ordering::SeqCst); Ok(()) }
    }

    #[test]
    fn save_through_a_handle_into_recently_deleted_asks_for_a_place() {
        use layer_host::gallery::GalleryBackend;
        let root = std::env::temp_dir().join(format!("capy-kept-handle-{}", layer_core::PortableId::random()));
        let added = layer_ui::gallery::FolderId("added-1".into());
        for (provider, deleted_here, listed) in [("drive", false, vec![DRIVE, DRIVE_TRASH]), ("drive", true, vec![DRIVE_TRASH]), ("cloud", false, vec![])] {
            let file = PickedFile::new(&format!("content://{provider}/document/Orca.capy"), ORCA);
            let (mut owner, chooser) = opened(&file);
            let drive = Arc::new(DriveFolder { trash: AtomicBool::new(!deleted_here), ..Default::default() });
            let gallery = Arc::new(layer_host::gallery::AndroidGalleryBackend::new(Arc::clone(&drive), "Capy Canvas Test".into(), &layer_host::storage::StorageRoots::within(&root)));
            gallery.set_added_folders(&[layer_ui::SavedAddedFolder::new(added.clone(), "Drive".into(), None, DRIVE.into()).unwrap()]);
            owner.app_mut().rt.requests.set_gallery_backend(Some(Arc::clone(&gallery) as Arc<dyn GalleryBackend>));
            edit_and_save(&mut owner);
            let saved = file.contents();
            assert!(saved != ORCA && !owner.state().document_file.modified && chooser.chooser_requests().len() == 1);

            if deleted_here {
                let card = layer_ui::gallery::GalleryRef { folder: added.clone(), entry: layer_ui::gallery::GalleryEntryId("Orca.capy".into()) };
                pollster::block_on(gallery.move_to_trash(&[card], 1));
                assert!(drive.deleted.load(Ordering::SeqCst));
                drive.listed.lock().unwrap().clear();
            }
            drive.deleted.store(true, Ordering::SeqCst);
            edit_and_save(&mut owner);
            let asks = provider == "drive";
            assert_eq!((chooser.chooser_requests().len(), file.contents() == saved, owner.state().document_file.modified), (1 + usize::from(asks), asks, asks), "{provider} {deleted_here}");
            assert_eq!(*drive.listed.lock().unwrap(), listed);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    fn edit_and_save(owner: &mut Fixture) -> usize {
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        settle(owner, "the edit applies", |owner| owner.state().document_file.modified);
        let layers = owner.session().engine().document().artwork.occurrences.len();
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        settle(owner, "the save settles", |owner| !owner.state().document_file.busy);
        layers
    }

    fn close_tab(owner: &mut Fixture, tab: u64) {
        let drawing = owner.session().engine().document().owner;
        owner.send(OwnerMsg::CloseDrawingTab(tab.to_string()));
        settle(owner, "the drawing closes", move |owner| !owner.runtime().drawing_tabs.order().contains(&tab) || owner.session().engine().document().owner != drawing);
    }

    #[test]
    fn saving_an_opened_drawing_again_writes_to_its_file_without_a_picker() {
        let file = PickedFile::new("web-file:1/Orca.capy", ORCA);
        let (mut owner, chooser) = opened(&file);
        for save in 1..=2 {
            let layers = edit_and_save(&mut owner);
            assert_eq!(chooser.chooser_requests().len(), 1, "save {save} asks for no location");
            assert!(!owner.state().document_file.modified, "save {save} clears the unsaved mark");
            assert_eq!(file.layers(), layers, "save {save} reaches the opened file");
        }
        assert_eq!(file.asked(), 2);
        assert_eq!(owner.host_error(), None);
    }

    #[test]
    fn a_drawing_whose_file_the_platform_can_reopen_saves_there_and_asks_only_once_it_changed_or_refuses() {
        let file = PickedFile { handle: false, ..PickedFile::new("content://documents/1/Orca.capy", ORCA) };
        let (mut owner, chooser) = opened(&file);
        chooser.reaches(FileHandle::new(file.clone()));
        for save in 1..=2 {
            let layers = edit_and_save(&mut owner);
            assert_eq!(chooser.chooser_requests().len(), 1, "save {save} asks for no location");
            assert!(!owner.state().document_file.modified, "save {save} clears the unsaved mark");
            assert_eq!(file.layers(), layers, "save {save} reaches the opened file");
        }
        let saved = file.contents();
        *file.access.lock().unwrap() = Err(ServiceError::Denied);
        edit_and_save(&mut owner);
        assert_eq!((chooser.chooser_requests().len(), file.contents() == saved), (2, true), "a refusal asks for a location");
        *file.access.lock().unwrap() = Ok(());
        *file.bytes.lock().unwrap() = b"saved by another app".to_vec();
        edit_and_save(&mut owner);
        assert_eq!((chooser.chooser_requests().len(), file.contents()), (3, b"saved by another app".to_vec()), "a changed file asks for a location");
        assert_eq!(owner.host_error(), None);
    }

    #[test]
    fn export_again_writes_to_the_file_the_platform_can_reopen() {
        let file = PickedFile::new("content://documents/2/Orca.png", b"");
        let destination = || pollster::block_on(SaveDestination::writable(DocumentLocation { uri: file.uri.clone(), name: "Orca.png".into() }, Some(FileHandle::new(file.clone()))));
        assert!(matches!(destination().unwrap().target, SaveTarget::Handle(chosen) if chosen.uri() == file.uri));
        *file.access.lock().unwrap() = Err(ServiceError::Denied);
        assert!(destination().is_none(), "a file that can't be written asks for a location");
    }

    #[test]
    fn refused_write_access_keeps_the_edits_and_asks_for_a_location_once() {
        let file = PickedFile::new("web-file:1/Orca.capy", ORCA);
        *file.access.lock().unwrap() = Err(ServiceError::Denied);
        let (mut owner, chooser) = opened(&file);
        for save in 2..=3 {
            edit_and_save(&mut owner);
            let requests = chooser.chooser_requests();
            assert_eq!(requests.len(), save, "save {} falls back to the save picker", save - 1);
            assert_eq!(requests[save - 1].mode, FileChooserMode::Save { name: "Orca.capy".into() });
            assert!(owner.state().document_file.modified, "the cancelled fallback keeps the unsaved mark");
            assert_eq!(file.contents(), ORCA);
        }
        assert_eq!(file.asked(), 1, "a refusal is not asked again");
        assert_eq!(owner.host_error(), None);
    }

    #[test]
    fn a_file_changed_since_it_was_opened_goes_to_save_as_and_later_saves_follow_the_new_file() {
        let file = PickedFile::new("web-file:1/Orca.capy", ORCA);
        let (mut owner, chooser) = opened(&file);
        *file.bytes.lock().unwrap() = b"saved by another app".to_vec();
        let copy = PickedFile::new("web-file:2/Orca copy.capy", b"");
        chooser.answer(FileChoice::Selected(vec![FileHandle::new(copy.clone())]));
        let layers = edit_and_save(&mut owner);
        assert_eq!(chooser.chooser_requests().len(), 2, "the changed file asks for a location");
        assert_eq!((file.asked(), file.contents()), (1, b"saved by another app".to_vec()));
        assert_eq!(copy.layers(), layers);
        let layers = edit_and_save(&mut owner);
        assert_eq!(chooser.chooser_requests().len(), 2, "the chosen file is reused");
        assert_eq!((copy.asked(), copy.layers()), (1, layers));
        assert!(!owner.state().document_file.modified);
    }

    #[test]
    fn restored_closed_and_replaced_drawings_never_write_through_a_kept_file() {
        let file = PickedFile::new("web-file:1/Orca.capy", ORCA);
        let (mut owner, chooser) = opened(&file);
        let first = owner.runtime().drawing_tabs.selected();
        edit_and_save(&mut owner);
        assert_eq!(chooser.chooser_requests().len(), 1);
        let saved = file.contents();
        let recovered = PickedFile { handle: false, ..PickedFile::new(&file.uri, ORCA) };
        owner.send(OwnerMsg::OpenFiles(vec![FileHandle::new(recovered)]));
        settle(&mut owner, "the recovered copy opens", move |owner| owner.runtime().drawing_tabs.selected() != first);
        assert_eq!(owner.state().document_file.location, owner.runtime().drawing_tabs.session_for(owner.session(), first).unwrap().state().document_file.location);
        let restored = owner.runtime().drawing_tabs.selected();
        let copy = PickedFile::new("web-file:2/Restored.capy", b"");
        chooser.answer(FileChoice::Selected(vec![FileHandle::new(copy.clone())]));
        let layers = edit_and_save(&mut owner);
        assert_eq!(chooser.chooser_requests().len(), 2, "a restored drawing at the same location asks for a location");
        assert_eq!((file.contents(), copy.layers()), (saved.clone(), layers));
        let kept = |owner: &Fixture| owner.runtime().requests.kept.keys().copied().collect::<std::collections::BTreeSet<_>>();
        assert_eq!(kept(&owner), [first, restored].into());
        close_tab(&mut owner, restored);
        assert_eq!(kept(&owner), [first].into(), "closing a tab forgets its file");
        close_tab(&mut owner, first);
        assert!(kept(&owner).is_empty(), "replacing the last drawing forgets its file");
        assert_eq!(file.contents(), saved);
    }

    #[test]
    fn a_file_replaced_while_a_save_encodes_keeps_the_other_writers_bytes() {
        let file = PickedFile::new("web-file:1/Orca.capy", ORCA);
        let handle = FileHandle::new(file.clone());
        let known = [fingerprint(ORCA)];
        let (cancelled, localization) = (AtomicBool::new(false), Localizer::shared(UiLanguage::English));
        *file.bytes.lock().unwrap() = b"saved by another tab".to_vec();
        let store = HandleSaveStore { file: &handle, name: "Orca.capy", worker: None };
        let staged = layer_host::gallery::StagedStoreWrite::Bytes(b"encoded drawing".to_vec(), fingerprint(b"encoded drawing"));
        let published = pollster::block_on(layer_host::gallery::save_staged(
            &store, &layer_ui::gallery::FolderId::primary(), "Orca.capy", WriteTo::Over { known: &known, guard: &ReadyGuard::new(Ok(WritePermit::without_storage())) }, "", &cancelled, Ok(staged),
        )).map_err(|err| map_outside_error(err, "Orca.capy", |_| DocumentLocation { uri: "web-file:1/Orca.capy".into(), name: "Orca.capy".into() }, None, &localization));
        assert!(matches!(published, Err(SaveFailure::Error(msg)) if msg == layer_ui::DocumentDeliveryMessage::DestinationChanged.message(&localization)));
        assert_eq!(file.contents(), b"saved by another tab");
    }

    #[test]
    fn a_file_replaced_between_reads_of_one_check_counts_as_changed() {
        struct MidReadChanged(Vec<u8>, usize);
        impl std::io::Read for MidReadChanged {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.1 >= 2 {
                    return Err(std::io::Error::other("The file changed after it was opened for reading"));
                }
                let start = self.1 * 64 * 1024;
                let end = self.0.len().min(start + buf.len().min(64 * 1024));
                self.1 += 1;
                let len = end.saturating_sub(start);
                buf[..len].copy_from_slice(&self.0[start..start + len]);
                Ok(len)
            }
        }
        impl std::io::Seek for MidReadChanged {
            fn seek(&mut self, _: std::io::SeekFrom) -> std::io::Result<u64> { Ok(0) }
        }
        struct FailingSnapshot(Vec<u8>);
        impl PlatformFile for FailingSnapshot {
            fn name(&self) -> &str { "Orca.capy" }
            fn uri(&self) -> &str { "web-file:1/Orca.capy" }
            fn local_path(&self) -> Option<&Path> { None }
            fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> { Ok(Box::new(MidReadChanged(self.0.clone(), 0))) }
            fn write(&self) -> std::io::Result<Box<dyn Write + Send>> { Err(std::io::Error::other("unused")) }
            fn current(&self, done: Completion<FileHandle>) { done(Ok(FileHandle::new(Self(self.0.clone())))); }
        }
        let original: Vec<u8> = (0..(192 * 1024)).map(|index| index as u8).collect();
        let fp = fingerprint(&original);
        let observed = pollster::block_on(observe_handle(
            &FileHandle::new(FailingSnapshot(original)),
            Some(fp.bytes + 1),
            None,
        )).unwrap_or(FileObservation::Unreadable);
        assert_eq!(observed, FileObservation::Unreadable);
        assert!(!matches!(layer_ui::before_write(std::slice::from_ref(&fp), &observed), layer_ui::SaveTargetDecision::Replace(_)));
    }

    #[test]
    fn a_cancelled_save_as_never_keeps_the_file_it_chose() {
        let file = PickedFile { handle: false, ..PickedFile::new("web-file:1/Orca.capy", ORCA) };
        let (mut owner, chooser) = opened(&file);
        let held = HeldCompletions::new();
        let backup = PickedFile { held: Some(held.weak()), ..PickedFile::new("web-file:1/Orca.capy", b"") };
        chooser.answer(FileChoice::Selected(vec![FileHandle::new(backup.clone())]));
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        settle(&mut owner, "the edit applies", |owner| owner.state().document_file.modified);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        turn_until(&mut owner, "the save as reaches the chosen file", |_| !held.lock().unwrap().is_empty());
        let job = owner.runtime().requests.save_progress(owner.runtime().drawing_tabs.selected()).expect("the save shows its progress").job;
        assert!(owner.runtime().requests.progress(owner.runtime().drawing_tabs.selected()).is_none());
        owner.send(OwnerMsg::CancelRequest(job));
        owner.turn();
        let commit = held.lock().unwrap().remove(0);
        commit(Err(ServiceError::Failed("cancelled".into())));
        settle(&mut owner, "the cancelled save settles", |owner| !owner.state().document_file.busy);
        assert!(owner.state().document_file.modified, "the cancelled save keeps the unsaved mark");
        *backup.bytes.lock().unwrap() = ORCA.to_vec();
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        turn_until(&mut owner, "the next save finishes", |owner| !owner.session().document_busy() || !held.lock().unwrap().is_empty());
        assert!(held.lock().unwrap().is_empty(), "the next save never writes through the cancelled choice");
        settle(&mut owner, "the next save settles", |owner| !owner.state().document_file.busy);
        assert_eq!(chooser.chooser_requests().len(), 3, "the next save asks for a location");
        assert_eq!((backup.asked(), backup.contents()), (0, ORCA.to_vec()));
    }

    fn cancel_the_held_write(owner: &mut Fixture, held: &Mutex<Vec<Completion<()>>>) {
        turn_until(owner, "the save reaches the file", |_| !held.lock().unwrap().is_empty());
        owner.send(OwnerMsg::CancelRequest(save_progress(owner).expect("the save shows its progress").job));
        owner.turn();
        let commit = held.lock().unwrap().remove(0);
        commit(Ok(()));
        settle(owner, "the save settles", |owner| !owner.state().document_file.busy);
    }

    #[test]
    fn a_save_cancelled_after_its_write_began_stays_unsaved_when_the_file_holds_other_bytes() {
        let held = HeldCompletions::new();
        let file = PickedFile { held: Some(held.weak()), ..PickedFile::new("web-file:1/Orca.capy", ORCA) };
        let (mut owner, _) = opened(&file);
        edit(&mut owner);
        *file.tamper_commit.lock().unwrap() = Some(b"half a drawing".to_vec());
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        cancel_the_held_write(&mut owner, &held);
        assert_eq!(file.contents(), b"half a drawing");
        assert!(owner.host_error().is_some(), "the painter hears about the unconfirmed file");
        owner.dispatch(UiAction::Invoke { command: CommandId::Undo });
        settle(&mut owner, "undo settles", |owner| !owner.session().engine().can_undo());
        assert!(owner.state().document_file.modified, "undo never vouches for a file that holds other bytes");
    }

    #[test]
    fn a_save_that_breaks_off_stays_unsaved_through_undo_and_an_emptied_file_is_repaired() {
        let held = HeldCompletions::new();
        let file = PickedFile { held: Some(held.weak()), ..PickedFile::new("content://documents/1/Orca.capy", ORCA) };
        let (mut owner, chooser) = opened(&file);
        let layers = edit(&mut owner);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        turn_until(&mut owner, "the save reaches the file", |_| !held.lock().unwrap().is_empty());
        file.bytes.lock().unwrap().clear();
        let commit = held.lock().unwrap().remove(0);
        commit(Err(ServiceError::Failed("No space left".into())));
        settle(&mut owner, "the broken save settles", |owner| !owner.state().document_file.busy);
        assert!(owner.host_error().is_some_and(|error| error.contains("No space left")));
        owner.dispatch(UiAction::Invoke { command: CommandId::Undo });
        settle(&mut owner, "undo settles", |owner| !owner.session().engine().can_undo());
        assert!(owner.state().document_file.modified, "undo never vouches for a file the save has emptied");
        owner.dispatch(UiAction::Invoke { command: CommandId::Redo });
        settle(&mut owner, "redo settles", |owner| !owner.session().engine().can_redo());
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        turn_until(&mut owner, "the next save reaches the same file", |_| !held.lock().unwrap().is_empty());
        let commit = held.lock().unwrap().remove(0);
        commit(Ok(()));
        settle(&mut owner, "the repair settles", |owner| !owner.state().document_file.busy);
        assert_eq!((file.layers(), chooser.chooser_requests().len(), owner.state().document_file.modified), (layers, 1, false));
    }

    #[test]
    fn a_file_changed_while_it_is_written_keeps_the_other_bytes_and_asks_for_a_location() {
        let held = HeldCompletions::new();
        let file = PickedFile { held: Some(held.weak()), ..PickedFile::new("web-file:1/Orca.capy", ORCA) };
        let (mut owner, chooser) = opened(&file);
        edit(&mut owner);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        turn_until(&mut owner, "the save reaches the file", |_| !held.lock().unwrap().is_empty());
        *file.bytes.lock().unwrap() = b"saved by another app".to_vec();
        let commit = held.lock().unwrap().remove(0);
        commit(Err(ServiceError::Changed));
        settle(&mut owner, "the refused save settles", |owner| !owner.state().document_file.busy);
        assert_eq!((file.contents(), chooser.chooser_requests().len()), (b"saved by another app".to_vec(), 2), "the changed file asks for a location");
        assert!(owner.state().document_file.modified, "the drawing stays unsaved");
        assert_eq!(owner.host_error(), None);
    }

    #[test]
    fn a_save_as_into_a_file_changed_while_it_is_written_says_so_and_keeps_the_drawing_unsaved() {
        let (mut owner, chooser) = opened(&PickedFile::new("web-file:1/Orca.capy", ORCA));
        picker_empties_file(&chooser, true);
        let held = HeldCompletions::new();
        let copy = PickedFile { held: Some(held.weak()), ..PickedFile::new("web-file:2/Copy.capy", b"saved by another app") };
        chooser.answer(FileChoice::Selected(vec![FileHandle::new(copy.clone())]));
        edit(&mut owner);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        turn_until(&mut owner, "the save reaches the file", |_| !held.lock().unwrap().is_empty());
        let commit = held.lock().unwrap().remove(0);
        commit(Err(ServiceError::Changed));
        settle(&mut owner, "the refused save settles", |owner| !owner.state().document_file.busy);
        assert_eq!(copy.contents(), b"saved by another app");
        assert!(owner.state().document_file.modified, "the drawing stays unsaved");
        let changed = layer_ui::DocumentDeliveryMessage::DestinationChanged.message(owner.session().localization()).to_string();
        assert_eq!(owner.host_error(), Some(changed));
    }

    #[test]
    fn a_save_as_cancelled_after_its_write_began_is_saved_and_keeps_its_file() {
        let (mut owner, chooser) = opened(&PickedFile::new("web-file:1/Orca.capy", ORCA));
        let held = HeldCompletions::new();
        let copy = PickedFile { held: Some(held.weak()), ..PickedFile::new("web-file:2/Copy.capy", b"previous") };
        chooser.answer(FileChoice::Selected(vec![FileHandle::new(copy.clone())]));
        let layers = edit(&mut owner);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        cancel_the_held_write(&mut owner, &held);
        assert_eq!(copy.layers(), layers);
        assert!(!owner.state().document_file.modified, "the file holds the drawing");
        assert_eq!(owner.state().document_file.location.as_ref().map(|location| location.uri.as_str()), Some("web-file:2/Copy.capy"));
        assert_eq!(owner.host_error(), None);
        edit(&mut owner);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        turn_until(&mut owner, "the next save reaches the same file", |_| !held.lock().unwrap().is_empty());
        assert_eq!(chooser.chooser_requests().len(), 2, "the next save asks for no location");
        let commit = held.lock().unwrap().remove(0);
        commit(Ok(()));
        settle(&mut owner, "the next save settles", |owner| !owner.state().document_file.busy);
        assert!(!owner.state().document_file.modified);
    }

    #[test]
    fn cancelling_the_save_of_a_closing_drawing_keeps_it_open_even_when_the_file_was_written() {
        let held = HeldCompletions::new();
        let file = PickedFile { held: Some(held.weak()), ..PickedFile::new("web-file:1/Orca.capy", ORCA) };
        let (mut owner, _) = opened(&file);
        let layers = edit(&mut owner);
        let drawing = owner.session().engine().document().owner;
        let tab = owner.runtime().drawing_tabs.selected();
        owner.send(OwnerMsg::CloseDrawingTab(tab.to_string()));
        turn_until(&mut owner, "the close asks", |owner| layer_ui::pending_close_confirm(&owner.state().requests).is_some());
        let (id, _) = layer_ui::pending_close_confirm(&owner.state().requests).unwrap();
        owner.send(OwnerMsg::RespondDocumentClose { id, decision: layer_ui::CloseDecision::Save, reply: None });
        cancel_the_held_write(&mut owner, &held);
        assert_eq!((file.layers(), owner.session().engine().document().owner), (layers, drawing), "the drawing stays open");
        assert!(owner.session().engine().can_undo(), "with its steps");
        assert!(!owner.state().document_file.modified && !owner.state().document_file.close_ready);
    }

    #[test]
    fn a_save_cancelled_before_its_write_begins_leaves_the_file() {
        let (file, bytes) = MemoryHandle::pair("web-file:1/Orca.capy", "Orca.capy", ORCA);
        let store = HandleSaveStore { file: &file, name: "Orca.capy", worker: None };
        let known = [fingerprint(ORCA)];
        let saved = pollster::block_on(layer_host::gallery::save_staged(&store, &layer_ui::gallery::FolderId::primary(), "Orca.capy",
            WriteTo::Over { known: &known, guard: &ReadyGuard::new(Ok(WritePermit::without_storage())) }, "", &AtomicBool::new(true), Ok(layer_host::gallery::StagedStoreWrite::Bytes(b"newer".to_vec(), fingerprint(b"newer")))));
        assert!(saved.is_err());
        assert_eq!(&*bytes.lock().unwrap(), ORCA);
    }

    const FILE_REQUESTS: &str = "capy-file-requests";

    #[test]
    fn file_open_shows_the_picker_while_queued_file_work_holds_the_lane_and_opens_the_file_after_it() {
        use_temporary_storage();
        let file = PickedFile::new("web-file:1/Orca.capy", ORCA);
        let chooser = ctk_headless::HeadlessServices::default();
        chooser.answer(FileChoice::Selected(vec![FileHandle::new(file.clone())]));
        let mut owner = Fixture::with_photo_decoder(None, Arc::new(chooser.clone()), layer_host::photo_reader::local);
        owner.hold_lane(FILE_REQUESTS, true);
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        turn_until(&mut owner, "the picker shows while queued file work holds the lane", |_| chooser.chooser_requests().len() == 1);
        let uri = file.uri.clone();
        let opened = move |owner: &Fixture| owner.state().document_file.location.as_ref().is_some_and(|location| location.uri == uri);
        for _ in 0..20 {
            owner.turn();
        }
        assert!(!opened(&owner), "the picked file is read after the queued file work");
        owner.hold_lane(FILE_REQUESTS, false);
        settle(&mut owner, "the picked drawing opens", opened);
    }

    #[test]
    fn a_brush_import_queued_behind_the_startup_brush_cleanup_keeps_its_tip() {
        use layer_core::tip_masks::{encode_tip_png, tip_asset_id, tip_identity};
        use layer_ui::brush_pack::{BrushArchiveKind, BrushArchiveManifest, PackBrush, PortableBrushRef};
        let dir = std::env::temp_dir().join(format!("capy-sweep-import-{}", layer_core::PortableId::random()));
        let roots = layer_host::StorageRoots::within(&dir);
        let tip = |fill: u8| {
            let pixels = vec![fill; 64 * 64];
            let png = encode_tip_png(64, 64, &pixels).unwrap();
            (layer_ui::paper_library::sha256_hex(&png), png)
        };
        let (orphan, orphan_png) = tip(17);
        layer_host::papers::admit_brush_assets(&roots.papers(), &BTreeMap::from([(orphan.clone(), orphan_png)])).unwrap();
        let (imported, imported_png) = tip(201);
        let mut manifest = BrushArchiveManifest::empty(BrushArchiveKind::Pack);
        manifest.brushes.push(PackBrush {
            uid: layer_core::PortableId::random(),
            base: PortableBrushRef::Builtin(layer_core::DefaultBrushPreset::Paintbrush),
            name: "Imported tip".into(),
            set: None,
            settings: Default::default(),
            colors: Default::default(),
            curves: Default::default(),
            tip: Some(layer_ui::SavedBrushTip::image(tip_asset_id(&tip_identity(64, 64, &[201; 64 * 64])))),
            second_tip: None,
            texture: None,
            brush_type: None,
            options: None,
            meta: None,
        });
        let mut archive = Vec::new();
        write_capybrushes(&mut archive, &manifest.into_pack().unwrap(), |_, _| Ok(imported_png.clone())).unwrap();

        let mut owner = Fixture::released(Platform::Android, roots.clone());
        owner.hold_lane(FILE_REQUESTS, true);
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        turn_until(&mut owner, "the startup cleanup is queued", |owner| owner.runtime().brush_assets_swept);
        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::new(MemoryFile { uri: "memory:imported.capybrushes".into(), name: "imported.capybrushes".into(), bytes: Arc::from(archive) })],
            target: layer_ui::FileDropTarget::Canvas,
            position_logical: [200.0, 200.0],
        });
        for _ in 0..20 {
            owner.turn();
        }
        assert!(layer_host::papers::read_tip_png(&roots.papers(), &orphan).is_ok(), "the cleanup waits in line with file work");
        owner.hold_lane(FILE_REQUESTS, false);
        settle(&mut owner, "the import is admitted", |_| layer_host::papers::read_tip_png(&roots.papers(), &imported).is_ok());
        settle(&mut owner, "the imported brush is in the library", |owner| {
            layer_ui::ResolvedLibrary::of(&owner.runtime().session.editing_state().tools).all_sets().iter().any(|s| s.is_own())
        });
        for _ in 0..20 {
            owner.turn();
        }
        assert!(layer_host::papers::read_tip_png(&roots.papers(), &orphan).is_err(), "the cleanup ran");
        assert!(layer_host::papers::read_tip_png(&roots.papers(), &imported).is_ok(), "the imported tip survives the cleanup queued before it");

        owner.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::GPen as u32 });
        settle(&mut owner, "no canvas frame is due", |owner| owner.frame_demand() == ctk_runtime::model::Demand::Wait);
        owner.hold_lane(FILE_REQUESTS, true);
        owner.send(OwnerMsg::RequestBrushSwatches(vec![(layer_ui::OWN_BRUSH_FIRST, None)]));
        owner.turn();
        assert_eq!(owner.pending_requests(), 1, "the library picture asks for its tip");
        assert!(owner.host_requests_busy(), "the tip is being read before the owner sleeps");
        owner.hold_lane(FILE_REQUESTS, false);
        settle(&mut owner, "the tip is read", |_| true);
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn picker_empties_file(chooser: &ctk_headless::HeadlessServices, empties: bool) {
        chooser.set_capabilities(ctk_runtime::services::ServiceCapabilities { save_picker_empties_file: empties, ..Default::default() });
    }

    fn progress(owner: &Fixture) -> Option<Arc<RequestProgress>> {
        owner.runtime().requests.progress(owner.runtime().drawing_tabs.selected())
    }

    fn save_progress(owner: &Fixture) -> Option<Arc<RequestProgress>> {
        owner.runtime().requests.save_progress(owner.runtime().drawing_tabs.selected())
    }

    fn edit(owner: &mut Fixture) -> usize {
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        settle(owner, "the edit applies", |owner| owner.state().document_file.modified);
        owner.session().engine().document().artwork.occurrences.len()
    }

    fn save_as_while_held(owner: &mut Fixture) {
        owner.hold_lane(FILE_REQUESTS, true);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        turn_until(owner, "the save starts", |owner| owner.runtime().requests.busy());
    }

    #[test]
    fn save_as_builds_the_drawing_before_the_picker_only_where_the_picker_empties_the_file() {
        for empties in [false, true] {
            let file = PickedFile::new("web-file:1/Orca.capy", ORCA);
            let (mut owner, chooser) = opened(&file);
            picker_empties_file(&chooser, empties);
            let held = HeldCompletions::new();
            let copy = PickedFile { held: Some(held.weak()), ..PickedFile::new("web-file:2/Copy.capy", b"previous") };
            chooser.answer(FileChoice::Selected(vec![FileHandle::new(copy)]));
            edit(&mut owner);
            save_as_while_held(&mut owner);
            assert_eq!(save_progress(&owner).is_some(), empties, "only a picker that empties the file waits for the built drawing, with Cancel");
            assert!(progress(&owner).is_none());
            assert_eq!(chooser.chooser_requests().len(), 1);
            owner.hold_lane(FILE_REQUESTS, false);
            turn_until(&mut owner, "the save reaches the chosen file", |_| !held.lock().unwrap().is_empty());
            assert_eq!(chooser.chooser_requests().len(), 2);
            assert_eq!(save_progress(&owner).is_some(), !empties, "an emptied file is written without a Cancel");
            assert!(progress(&owner).is_none());
            let commit = held.lock().unwrap().remove(0);
            commit(Ok(()));
            settle(&mut owner, "the save settles", |owner| !owner.state().document_file.busy);
            assert!(!owner.state().document_file.modified);
            assert_eq!(owner.state().document_file.location.as_ref().map(|location| location.uri.as_str()), Some("web-file:2/Copy.capy"));
        }
    }

    #[test]
    fn a_playing_filter_keeps_playing_during_a_frozen_save_and_rests_behind_other_progress() {
        use layer_render::FrameDemand;
        let file = PickedFile::new("web-file:1/Orca.capy", ORCA);
        let (mut owner, chooser) = opened(&file);
        picker_empties_file(&chooser, true);
        let play_ready = |owner: &mut Fixture| {
            owner.worker.show_drawing();
            owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
            for _ in 0..8 { owner.turn(); }
        };
        play_ready(&mut owner);
        owner.dispatch(UiAction::Effect { action: layer_ui::EffectAction::Insert { effect: "vhs".into() } });
        play_ready(&mut owner);
        assert_eq!(owner.session().frame_demand(), FrameDemand::Animate);
        save_as_while_held(&mut owner);
        play_ready(&mut owner);
        assert!(save_progress(&owner).is_some());
        assert!(progress(&owner).is_none());
        let during_save = owner.session().engine().animation_time();
        assert_eq!(owner.session().frame_demand(), FrameDemand::Animate, "a frozen save never pauses effects");
        for _ in 0..8 { owner.turn(); }
        assert!(owner.session().engine().animation_time() > during_save, "the filter keeps playing during a frozen save");

        chooser.answer(FileChoice::Selected(vec![FileHandle::new(PickedFile::new("web-file:2/Other.capy", ORCA))]));
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        turn_until(&mut owner, "foreground open shows progress beside save", |o| progress(o).is_some());
        play_ready(&mut owner);
        assert!(save_progress(&owner).is_some());
        assert_eq!(owner.session().frame_demand(), FrameDemand::Wait, "nothing moves behind foreground progress");
        let rested = owner.session().engine().animation_time();
        owner.send(OwnerMsg::CancelRequest(progress(&owner).unwrap().job));
        owner.hold_lane(FILE_REQUESTS, false);
        turn_until(&mut owner, "requests settle", |o| !o.session().document_busy() && progress(o).is_none());
        for _ in 0..8 { owner.turn(); }
        assert_eq!(owner.session().frame_demand(), FrameDemand::Animate);
        assert!(owner.session().engine().animation_time() > rested, "the filter plays on");
    }

    #[test]
    fn a_save_as_cancelled_while_it_builds_opens_no_picker_and_leaves_the_file() {
        let file = PickedFile::new("web-file:1/Orca.capy", ORCA);
        let (mut owner, chooser) = opened(&file);
        picker_empties_file(&chooser, true);
        let copy = PickedFile::new("web-file:2/Copy.capy", b"previous");
        chooser.answer(FileChoice::Selected(vec![FileHandle::new(copy.clone())]));
        edit(&mut owner);
        save_as_while_held(&mut owner);
        owner.send(OwnerMsg::CancelRequest(save_progress(&owner).expect("the save shows Cancel while it builds").job));
        owner.turn();
        owner.hold_lane(FILE_REQUESTS, false);
        settle(&mut owner, "the cancelled save settles", |owner| !owner.state().document_file.busy);
        assert_eq!(chooser.chooser_requests().len(), 1, "no picker opens");
        assert_eq!(copy.contents(), b"previous");
        assert!(owner.state().document_file.modified);
        assert_eq!(owner.host_error(), None);
    }

    #[test]
    fn a_drawing_built_after_the_gesture_expired_asks_before_opening_the_picker() {
        let file = PickedFile::new("web-file:1/Orca.capy", ORCA);
        let (mut owner, chooser) = opened(&file);
        picker_empties_file(&chooser, true);
        chooser.set_user_activation(false);
        let layers = edit(&mut owner);
        let copy = PickedFile::new("web-file:2/Copy.capy", b"previous");
        for choose in [false, true] {
            if choose { chooser.answer(FileChoice::Selected(vec![FileHandle::new(copy.clone())])); }
            owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
            turn_until(&mut owner, "the built drawing asks for a location", |owner| owner.session().import_prompt().is_some());
            let Some(layer_ui::ImportPromptView::ChooseFile { id, name, .. }) = owner.session().import_prompt() else { panic!("the choose file prompt is shown") };
            assert_eq!(name, "Orca.capy");
            assert_eq!(chooser.chooser_requests().len(), 1, "no picker opens without a fresh gesture");
            let action = if choose { layer_ui::ImportPromptAction::Use } else { layer_ui::ImportPromptAction::Cancel };
            owner.dispatch(UiAction::ImportPrompt { id, action });
            settle(&mut owner, "the save settles", |owner| !owner.state().document_file.busy);
            assert!(owner.runtime().requests.parked.is_empty(), "the built drawing is released");
            assert_eq!(chooser.chooser_requests().len(), 1 + usize::from(choose));
            assert_eq!(owner.state().document_file.modified, !choose);
        }
        assert_eq!(copy.layers(), layers);
        assert_eq!(owner.host_error(), None);
    }

    struct CountingLane {
        inner: Option<WorkerLane>,
        cancels: Arc<std::sync::atomic::AtomicUsize>,
    }
    impl ctk_runtime::platform::WorkerRunner for CountingLane {
        fn submit(&self, job: ctk_runtime::platform::WorkerJob, input: Vec<u8>, done: Box<dyn FnOnce(Outcome<Vec<u8>>) + Send>) {
            if let Some(inner) = &self.inner { inner.submit(job, input, done); }
        }
        fn submit_file(&self, job: ctk_runtime::platform::WorkerFileJob, input: Vec<u8>, file: ctk_runtime::platform::WorkerInputFile, done: ctk_runtime::platform::WorkerFileDone) {
            if let Some(inner) = &self.inner { inner.submit_file(job, input, file, done); }
        }
        fn cancel(&self) {
            self.cancels.fetch_add(1, Ordering::Relaxed);
            if let Some(inner) = &self.inner { inner.cancel(); }
        }
    }

    #[test]
    fn cancelling_one_request_on_a_shared_worker_lane_leaves_other_requests_running() {
        let cancels = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let lane: WorkerLane = Arc::new(CountingLane { inner: None, cancels: Arc::clone(&cancels) });
        let dir = std::env::temp_dir().join(format!("capy-cancel-lane-{}", layer_core::PortableId::random()));
        let mut owner = Fixture::released(Platform::Mac, layer_host::StorageRoots::within(&dir));
        let requests = &mut owner.app_mut().rt.requests;
        let (a, b) = (RequestId { tab: 1, drawing: 1, request: 1 }, RequestId { tab: 1, drawing: 1, request: 2 });
        let (ca, cb) = (CaptureControl::default(), CaptureControl::default());
        for (id, job, ctrl) in [(a, 10, &ca), (b, 11, &cb)] {
            requests.running.insert(id, ctrl.clone());
            requests.progress.insert(id, Arc::new(RequestProgress { job, title: "Export".into(), cancellable: true }));
            requests.worker_jobs.insert(id, Arc::clone(&lane));
        }
        assert!(requests.cancel(10).is_some());
        assert!(ca.is_cancelled());
        assert!(!cb.is_cancelled());
        assert_eq!(cancels.load(Ordering::Relaxed), 0);
        assert!(requests.cancel(11).is_some());
        assert!(cb.is_cancelled());
        assert_eq!(cancels.load(Ordering::Relaxed), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn sample_tip_pack(set_name: &str, fill: u8) -> (Vec<u8>, String) {
        use layer_core::tip_masks::{encode_tip_png, tip_asset_id, tip_identity};
        use layer_ui::brush_pack::{BrushArchiveKind, BrushArchiveManifest, PackBrush, PortableBrushRef};
        let pixels = vec![fill; 16 * 16];
        let png = encode_tip_png(16, 16, &pixels).unwrap();
        let sha = layer_ui::paper_library::sha256_hex(&png);
        let mut manifest = BrushArchiveManifest::empty(BrushArchiveKind::Pack);
        manifest.name = Some(set_name.into());
        manifest.brushes.push(PackBrush {
            uid: layer_core::PortableId::random(),
            base: PortableBrushRef::Builtin(layer_core::DefaultBrushPreset::Paintbrush),
            name: format!("{set_name} Brush"),
            set: None,
            settings: Default::default(),
            colors: Default::default(),
            curves: Default::default(),
            tip: Some(layer_ui::SavedBrushTip::image(tip_asset_id(&tip_identity(16, 16, &pixels)))),
            second_tip: None,
            texture: None,
            brush_type: None,
            options: None,
            meta: None,
        });
        let mut archive = Vec::new();
        write_capybrushes(&mut archive, &manifest.into_pack().unwrap(), |_, _| Ok(png.clone())).unwrap();
        (archive, sha)
    }

    fn own_set_names(owner: &Fixture) -> Vec<String> {
        let tools = &owner.runtime().session.editing_state().tools;
        let resolved = layer_ui::ResolvedLibrary::of(tools);
        let loc = owner.runtime().session.localization();
        resolved.all_sets().iter().filter(|s| s.is_own()).map(|&s| resolved.set_label(tools, s, loc).to_string()).collect()
    }

    #[test]
    fn web_brush_import_uses_worker_without_page_reads_and_refuses_when_worker_is_missing() {
        let (archive, tip_id) = sample_tip_pack("Web Worker Pack", 111);

        let dir_ok = std::env::temp_dir().join(format!("capy-web-brush-ok-{}", layer_core::PortableId::random()));
        let roots_ok = layer_host::StorageRoots::within(&dir_ok);
        let chooser_ok = ctk_headless::HeadlessServices::default();
        let (file_ok, page_reads_ok) = psd_worker::tests::DroppedFile::new("pack.capybrushes", archive.clone());
        chooser_ok.answer(FileChoice::Selected(vec![FileHandle::new(file_ok)]));
        let mut ok_owner = Fixture::web_with_services(roots_ok.clone(), Arc::new(chooser_ok), false);
        ok_owner.report_launch_presented();
        settle(&mut ok_owner, "workspace ready", |o| !o.runtime().session.workspace_read_only());
        ok_owner.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RequestImport });
        settle(&mut ok_owner, "web brush import completes", |o| {
            own_set_names(o).iter().any(|n| n == "Web Worker Pack")
        });
        assert_eq!(page_reads_ok.load(Ordering::Relaxed), 0, "page thread must never read brush file when worker is required");
        assert!(ok_owner.worker_lane_jobs("capy-psd") >= 1, "web brush import must run on capy-psd worker");
        assert!(layer_host::papers::read_tip_png(&roots_ok.papers(), &tip_id).is_ok());
        drop(ok_owner);
        let _ = std::fs::remove_dir_all(&dir_ok);

        let dir_fail = std::env::temp_dir().join(format!("capy-web-brush-noworker-{}", layer_core::PortableId::random()));
        let roots_fail = layer_host::StorageRoots::within(&dir_fail);
        let chooser_fail = ctk_headless::HeadlessServices::default();
        let (file_fail, page_reads_fail) = psd_worker::tests::DroppedFile::new("pack.capybrushes", archive);
        chooser_fail.answer(FileChoice::Selected(vec![FileHandle::new(file_fail)]));
        let mut fail_owner = Fixture::web_with_services(roots_fail.clone(), Arc::new(chooser_fail), true);
        fail_owner.report_launch_presented();
        settle(&mut fail_owner, "workspace ready", |o| !o.runtime().session.workspace_read_only());
        fail_owner.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RequestImport });
        let expected = fail_owner.runtime().session.localization()
            .text(layer_ui::MessageId::DOCUMENTS_IMPORT_ERROR_WORKER_UNAVAILABLE)
            .to_string();
        settle(&mut fail_owner, "missing worker refuses import", |o| {
            o.pending_requests() == 0 && !o.runtime().requests.busy()
        });
        assert_eq!(page_reads_fail.load(Ordering::Relaxed), 0, "missing worker must never fall back to page read");
        assert!(own_set_names(&fail_owner).is_empty(), "missing worker must import no brushes");
        assert!(layer_host::papers::read_tip_png(&roots_fail.papers(), &tip_id).is_err(), "missing worker must store no pictures");
        assert_eq!(fail_owner.notice().as_deref(), Some(expected.as_str()));
        drop(fail_owner);
        let _ = std::fs::remove_dir_all(&dir_fail);
    }

    #[test]
    fn brush_import_picker_and_drop_show_progress_and_cancel_leaves_nothing_while_sibling_worker_job_survives() {
        let (archive, tip_id) = sample_tip_pack("Cancel Pack", 145);
        for from_drop in [false, true] {
            let dir = std::env::temp_dir().join(format!("capy-brush-cancel-{from_drop}-{}", layer_core::PortableId::random()));
            let roots = layer_host::StorageRoots::within(&dir);
            let chooser = ctk_headless::HeadlessServices::default();
            if !from_drop {
                chooser.answer(FileChoice::Selected(vec![FileHandle::new(MemoryFile {
                    uri: "memory:cancel.capybrushes".into(),
                    name: "cancel.capybrushes".into(),
                    bytes: Arc::from(archive.clone()),
                })]));
            }
            let mut owner = Fixture::web_with_services(roots.clone(), Arc::new(chooser), false);
            owner.report_launch_presented();
            settle(&mut owner, "workspace ready", |o| !o.runtime().session.workspace_read_only());
            owner.app_mut().rt.session.set_host_error(None);
            let cancels = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let inner = owner.app_mut().rt.requests.psd_worker.take().expect("capy-psd worker lane");
            let counting: WorkerLane = Arc::new(CountingLane { inner: Some(inner), cancels: Arc::clone(&cancels) });
            owner.app_mut().rt.requests.psd_worker = Some(Arc::clone(&counting));
            owner.hold_lane("capy-psd", true);
            if from_drop {
                owner.send(OwnerMsg::FileDrop {
                    files: vec![FileHandle::new(MemoryFile {
                        uri: "memory:cancel.capybrushes".into(),
                        name: "cancel.capybrushes".into(),
                        bytes: Arc::from(archive.clone()),
                    })],
                    target: layer_ui::FileDropTarget::Canvas,
                    position_logical: [200.0, 200.0],
                });
            } else {
                owner.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RequestImport });
            }
            turn_until(&mut owner, "brush import shows progress", |o| progress(o).is_some());
            let shown = progress(&owner).unwrap();
            assert!(shown.cancellable);
            assert_eq!(shown.title.as_ref(), "Importing brushes");

            let sibling_id = RequestId { tab: 999, drawing: 999, request: 999 };
            owner.app_mut().rt.requests.worker_jobs.insert(sibling_id, Arc::clone(&counting));
            let sibling_reply = Arc::new(Mutex::new(None));
            let sibling_store = Arc::clone(&sibling_reply);
            counting.submit(
                Ok,
                b"alive".to_vec(),
                Box::new(move |outcome| *sibling_store.lock().unwrap() = Some(outcome)),
            );

            owner.send(OwnerMsg::CancelRequest(shown.job));
            owner.turn();
            assert_eq!(cancels.load(Ordering::Relaxed), 0, "from_drop={from_drop}: cancel must not stop shared lane while sibling is tracked");
            owner.hold_lane("capy-psd", false);
            settle(&mut owner, "cancelled brush import settles", |o| {
                o.pending_requests() == 0 && !o.runtime().requests.busy() && progress(o).is_none()
            });
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while sibling_reply.lock().unwrap().is_none() {
                assert!(std::time::Instant::now() < deadline, "sibling worker job never finished");
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert!(
                matches!(sibling_reply.lock().unwrap().as_ref(), Some(Outcome::Done(bytes)) if bytes == b"alive"),
                "from_drop={from_drop}: sibling job on capy-psd must survive cancel",
            );
            assert_eq!(owner.host_error(), None, "from_drop={from_drop}: cancel must leave no host_error");
            assert_eq!(owner.notice(), None, "from_drop={from_drop}: cancel must leave no notice");
            assert!(own_set_names(&owner).is_empty(), "from_drop={from_drop}: cancel must add no brushes");
            assert!(layer_host::papers::read_tip_png(&roots.papers(), &tip_id).is_err(), "from_drop={from_drop}: cancel must store no pictures");
            drop(owner);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn cancel_after_brush_pictures_publish_keeps_both_pictures_and_brushes() {
        let (archive, tip_id) = sample_tip_pack("Published Pack", 155);
        let dir = std::env::temp_dir().join(format!("capy-brush-cancel-published-{}", layer_core::PortableId::random()));
        let roots = layer_host::StorageRoots::within(&dir);
        let mut owner = Fixture::web_with_services(roots.clone(), Arc::new(ctk_headless::HeadlessServices::default()), false);
        owner.report_launch_presented();
        settle(&mut owner, "workspace ready", |o| !o.runtime().session.workspace_read_only());
        owner.hold_lane("capy-psd", true);
        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::new(MemoryFile {
                uri: "memory:published.capybrushes".into(),
                name: "published.capybrushes".into(),
                bytes: Arc::from(archive),
            })],
            target: layer_ui::FileDropTarget::Canvas,
            position_logical: [200.0, 200.0],
        });
        turn_until(&mut owner, "brush import shows progress", |o| progress(o).is_some() && o.worker_lane_jobs("capy-psd") >= 1);
        let shown = progress(&owner).unwrap();
        owner.hold_lane("capy-psd", false);
        turn_until(&mut owner, "pictures publish before HostCompleted runs", |_| {
            layer_host::papers::read_tip_png(&roots.papers(), &tip_id).is_ok()
        });
        assert!(owner.app_mut().rt.requests.cancel(shown.job).is_some());
        settle(&mut owner, "brushes still arrive after late cancel", |o| {
            own_set_names(o).iter().any(|n| n == "Published Pack")
        });
        assert!(layer_host::papers::read_tip_png(&roots.papers(), &tip_id).is_ok());
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancelling_brush_import_keeps_renamed_zip_drop_probe_alive() {
        let (first_pack, first_tip) = sample_tip_pack("Cancelled Import", 165);
        let (second_pack, second_tip) = sample_tip_pack("Renamed Drop Pack", 175);
        let dir = std::env::temp_dir().join(format!("capy-brush-cancel-probe-{}", layer_core::PortableId::random()));
        let roots = layer_host::StorageRoots::within(&dir);
        let chooser = ctk_headless::HeadlessServices::default();
        chooser.answer(FileChoice::Selected(vec![FileHandle::new(MemoryFile {
            uri: "memory:first.capybrushes".into(),
            name: "first.capybrushes".into(),
            bytes: Arc::from(first_pack),
        })]));
        let mut owner = Fixture::web_with_services(roots.clone(), Arc::new(chooser), false);
        owner.report_launch_presented();
        settle(&mut owner, "workspace ready", |o| !o.runtime().session.workspace_read_only());
        let cancels = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let inner = owner.app_mut().rt.requests.psd_worker.take().expect("capy-psd worker lane");
        owner.app_mut().rt.requests.psd_worker = Some(Arc::new(CountingLane { inner: Some(inner), cancels: Arc::clone(&cancels) }));

        owner.hold_lane("capy-psd", true);
        owner.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RequestImport });
        turn_until(&mut owner, "first import running on held lane", |o| progress(o).is_some() && o.worker_lane_jobs("capy-psd") >= 1);
        let shown = progress(&owner).unwrap();
        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::new(MemoryFile {
                uri: "memory:renamed.bin".into(),
                name: "renamed.bin".into(),
                bytes: Arc::from(second_pack),
            })],
            target: layer_ui::FileDropTarget::Canvas,
            position_logical: [200.0, 200.0],
        });
        owner.turn();
        owner.send(OwnerMsg::CancelRequest(shown.job));
        owner.turn();
        assert_eq!(cancels.load(Ordering::Relaxed), 0, "cancel must not stop capy-psd while a drop probe is active");
        owner.hold_lane("capy-psd", false);
        settle(&mut owner, "second renamed drop arrives after first import cancels", |o| {
            own_set_names(o).iter().any(|n| n == "Renamed Drop Pack")
        });
        assert!(!own_set_names(&owner).iter().any(|n| n == "Cancelled Import"));
        assert!(layer_host::papers::read_tip_png(&roots.papers(), &first_tip).is_err());
        assert!(layer_host::papers::read_tip_png(&roots.papers(), &second_tip).is_ok());
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn brush_import_uses_requesting_drawings_ppi_after_tab_switch() {
        use layer_psd::sqlite::{Value as SqlVal, test_database};
        struct DeferredChooser {
            base: ctk_headless::HeadlessServices,
            pending: Mutex<Vec<ctk_runtime::services::Completion<FileChoice>>>,
        }
        impl PlatformServices for DeferredChooser {
            fn system_settings(&self) -> &ctk_runtime::services::SystemSettingsSource { self.base.system_settings() }
            fn choose_files(&self, _: FileChooserRequest, done: ctk_runtime::services::Completion<FileChoice>) -> ctk_runtime::services::Pending {
                self.pending.lock().unwrap().push(done);
                ctk_runtime::services::Pending::done()
            }
            fn read_clipboard(&self, s: ctk_runtime::services::ClipboardSource, a: ctk_runtime::services::DataKinds, d: ctk_runtime::services::Completion<Option<ctk_runtime::services::DataPayload>>) -> ctk_runtime::services::Pending {
                self.base.read_clipboard(s, a, d)
            }
            fn write_clipboard(&self, s: ctk_runtime::services::ClipboardSource, p: ctk_runtime::services::DataPayload, d: ctk_runtime::services::Completion<()>) {
                self.base.write_clipboard(s, p, d)
            }
            fn clipboard_kinds(&self, s: ctk_runtime::services::ClipboardSource) -> ctk_runtime::services::DataKinds {
                self.base.clipboard_kinds(s)
            }
        }
        let doc_with_ppi = |ppi: u32| {
            let mut doc = layer_core::Document::new(
                layer_core::PortableId::random(), 64, 64,
                layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
            );
            doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().resolution = Some(layer_core::ImageResolution::ppi(ppi));
            doc
        };
        let (u_root, u_brush) = (vec![1u8; 16], vec![2u8; 16]);
        let sut_mm = test_database(&[
            ("Manager", "CREATE TABLE Manager(RootUuid BLOB)", vec![vec![SqlVal::Blob(u_root.clone())]]),
            ("Node", "CREATE TABLE Node(NodeUuid BLOB, NodeName TEXT, NodeVariantID INTEGER, NodeFirstChildUuid BLOB, NodeNextUuid BLOB)", vec![
                vec![SqlVal::Blob(u_root), SqlVal::Text("Root".into()), SqlVal::Int(0), SqlVal::Blob(u_brush.clone()), SqlVal::Blob(vec![0])],
                vec![SqlVal::Blob(u_brush), SqlVal::Text("Inch Brush".into()), SqlVal::Int(10), SqlVal::Blob(vec![0]), SqlVal::Blob(vec![0])],
            ]),
            ("Variant", "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushSizeUnit INTEGER, BrushHardness REAL, BrushInterval REAL)", vec![
                vec![SqlVal::Int(10), SqlVal::Real(25.4), SqlVal::Int(2), SqlVal::Real(80.0), SqlVal::Real(15.0)],
            ]),
        ]);
        let own_brush_sizes = |o: &Fixture| -> Vec<f32> {
            let tools = &o.runtime().session.editing_state().tools;
            let resolved = layer_ui::ResolvedLibrary::of(tools);
            resolved.all_sets().iter().filter(|s| s.is_own())
                .flat_map(|&s| resolved.brushes_of(s))
                .filter_map(|&id| tools.brush(id).ok().map(|b| b.diameter))
                .collect()
        };

        let dir = std::env::temp_dir().join(format!("capy-brush-ppi-{}", layer_core::PortableId::random()));
        let roots = layer_host::StorageRoots::within(&dir);
        let chooser = Arc::new(DeferredChooser { base: ctk_headless::HeadlessServices::default(), pending: Mutex::default() });
        let mut owner = Fixture::web_with_services(roots, Arc::clone(&chooser) as Arc<dyn PlatformServices>, false);
        owner.report_launch_presented();
        settle(&mut owner, "workspace ready", |o| !o.runtime().session.workspace_read_only());
        owner.app_mut().rt.adopt_project(doc_with_ppi(300), layer_ui::BeginSource::Clean, false, crate::owner::SwapPublish::ShowOpened).unwrap();
        owner.dispatch(UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } });
        turn_until(&mut owner, "300 PPI tab modified", |o| o.runtime().session.state().document_file.modified);

        owner.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RequestImport });
        turn_until(&mut owner, "picker opens on 300 PPI tab", |_| !chooser.pending.lock().unwrap().is_empty());
        owner.app_mut().rt.adopt_project(doc_with_ppi(72), layer_ui::BeginSource::Clean, false, crate::owner::SwapPublish::ShowOpened).unwrap();
        assert_eq!(owner.runtime().drawing_tabs.tabs.order().len(), 2);

        let reply = chooser.pending.lock().unwrap().pop().unwrap();
        reply(Ok(FileChoice::Selected(vec![FileHandle::new(MemoryFile {
            uri: "memory:inch.sut".into(),
            name: "inch.sut".into(),
            bytes: Arc::from(sut_mm.clone()),
        })])));
        settle(&mut owner, "mm brush imports into active session", |o| !own_brush_sizes(o).is_empty());
        let sizes = own_brush_sizes(&owner);
        assert!(sizes.iter().any(|&d| (d - 300.0).abs() < 1.0), "expected 300 px from requesting tab's 300 PPI, got {sizes:?}");
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);

        let dir_gone = std::env::temp_dir().join(format!("capy-brush-ppi-gone-{}", layer_core::PortableId::random()));
        let chooser_gone = Arc::new(DeferredChooser { base: ctk_headless::HeadlessServices::default(), pending: Mutex::default() });
        let mut owner_gone = Fixture::web_with_services(layer_host::StorageRoots::within(&dir_gone), Arc::clone(&chooser_gone) as Arc<dyn PlatformServices>, false);
        owner_gone.report_launch_presented();
        settle(&mut owner_gone, "workspace ready", |o| !o.runtime().session.workspace_read_only());
        owner_gone.app_mut().rt.adopt_project(doc_with_ppi(300), layer_ui::BeginSource::Clean, true, crate::owner::SwapPublish::ShowOpened).unwrap();
        owner_gone.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RequestImport });
        turn_until(&mut owner_gone, "picker opens on replaceable 300 PPI start drawing", |_| !chooser_gone.pending.lock().unwrap().is_empty());
        owner_gone.app_mut().rt.adopt_project(doc_with_ppi(72), layer_ui::BeginSource::Clean, false, crate::owner::SwapPublish::ShowOpened).unwrap();
        assert_eq!(owner_gone.runtime().drawing_tabs.tabs.order().len(), 1);
        let reply = chooser_gone.pending.lock().unwrap().pop().unwrap();
        reply(Ok(FileChoice::Selected(vec![FileHandle::new(MemoryFile {
            uri: "memory:inch-gone.sut".into(),
            name: "inch-gone.sut".into(),
            bytes: Arc::from(sut_mm),
        })])));
        settle(&mut owner_gone, "mm brush falls back to active drawing PPI when requester is gone", |o| !own_brush_sizes(o).is_empty());
        let sizes_gone = own_brush_sizes(&owner_gone);
        assert!(sizes_gone.iter().any(|&d| (d - 72.0).abs() < 1.0), "expected 72 px fallback from active tab, got {sizes_gone:?}");
        drop(owner_gone);
        let _ = std::fs::remove_dir_all(&dir_gone);
    }

    #[test]
    fn two_consecutive_brush_drops_both_arrive() {
        let (pack_a, tip_a) = sample_tip_pack("Drop One", 61);
        let (pack_b, tip_b) = sample_tip_pack("Drop Two", 191);
        let dir = std::env::temp_dir().join(format!("capy-two-brush-drops-{}", layer_core::PortableId::random()));
        let roots = layer_host::StorageRoots::within(&dir);
        let mut owner = Fixture::web_with_services(roots.clone(), Arc::new(ctk_headless::HeadlessServices::default()), false);
        owner.report_launch_presented();
        settle(&mut owner, "workspace ready", |o| !o.runtime().session.workspace_read_only());
        owner.hold_lane("capy-psd", true);
        for (name, bytes) in [("one.capybrushes", pack_a), ("two.capybrushes", pack_b)] {
            owner.send(OwnerMsg::FileDrop {
                files: vec![FileHandle::new(MemoryFile {
                    uri: format!("memory:{name}"),
                    name: name.into(),
                    bytes: Arc::from(bytes),
                })],
                target: layer_ui::FileDropTarget::Canvas,
                position_logical: [200.0, 200.0],
            });
        }
        turn_until(&mut owner, "both drops enter running requests", |o| o.runtime().requests.running.len() >= 2);
        assert!(progress(&owner).is_some());
        owner.hold_lane("capy-psd", false);
        settle(&mut owner, "both dropped brush sets arrive", |o| {
            let names = own_set_names(o);
            names.iter().any(|n| n == "Drop One") && names.iter().any(|n| n == "Drop Two")
        });
        assert_eq!(owner.pending_requests(), 0);
        assert!(progress(&owner).is_none());
        assert!(layer_host::papers::read_tip_png(&roots.papers(), &tip_a).is_ok());
        assert!(layer_host::papers::read_tip_png(&roots.papers(), &tip_b).is_ok());
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pasted_brush_files_import_like_dropped_ones() {
        let dir = std::env::temp_dir().join(format!("capy-pasted-brushes-{}", layer_core::PortableId::random()));
        let services = Arc::new(ctk_headless::HeadlessServices::default());
        let mut owner = Fixture::web_with_services(layer_host::StorageRoots::within(&dir), Arc::clone(&services) as Arc<dyn PlatformServices>, false);
        owner.report_launch_presented();
        settle(&mut owner, "workspace ready", |o| !o.runtime().session.workspace_read_only());
        let files = [("Pasted One", 61), ("Pasted Two", 191)].map(|(set, shade)| FileHandle::new(MemoryFile {
            uri: format!("memory:{set}.capybrushes"),
            name: format!("{set}.capybrushes"),
            bytes: Arc::from(sample_tip_pack(set, shade).0),
        }));
        services.write_clipboard(ctk_runtime::services::ClipboardSource::Clipboard,
            ctk_runtime::services::DataPayload { files: files.into(), ..Default::default() }, Box::new(|_| {}));
        let layers = owner.session().state().layers.len();
        owner.dispatch(UiAction::Invoke { command: layer_ui::CommandId::PasteImage });
        settle(&mut owner, "both pasted files arrive in one set", |o| own_set_names(o) == ["Imported brushes"]);
        assert_eq!(owner.host_error(), None);
        assert_eq!(owner.session().state().layers.len(), layers);
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dropped_brushes_keep_read_only_and_regaining_ownership_behavior() {
        use ctk_runtime::lifecycle::{Lifecycle, PlatformEvent};
        let (pack_checking, _) = sample_tip_pack("Regained Pack", 81);
        let (pack_readonly, _) = sample_tip_pack("Blocked Pack", 91);
        let dir = std::env::temp_dir().join(format!("capy-brush-drop-ws-{}", layer_core::PortableId::random()));
        let roots = layer_host::StorageRoots::within(&dir);
        let mut owner = Fixture::released(Platform::Android, roots);
        owner.turn();
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        settle(&mut owner, "workspace ready", |o| !o.runtime().session.workspace_read_only());
        owner.report_launch_presented();
        owner.turn();

        owner.send(OwnerMsg::Platform(PlatformEvent::Lifecycle(Lifecycle::Hidden)));
        turn_until(&mut owner, "workspace suspended into checking", |o| {
            o.runtime().workspaces.as_ref().is_some_and(layer_workspace::WorkspaceController::suspend_settled)
                && o.runtime().session.workspace_access() == layer_ui::WorkspaceAccess::Checking
        });
        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::new(MemoryFile {
                uri: "memory:regained.capybrushes".into(),
                name: "regained.capybrushes".into(),
                bytes: Arc::from(pack_checking),
            })],
            target: layer_ui::FileDropTarget::Canvas,
            position_logical: [200.0, 200.0],
        });
        settle(&mut owner, "drop while checking queues without error", |o| {
            o.runtime().session.has_queued_brush_input()
        });
        assert_eq!(owner.notice(), None);
        assert_eq!(owner.host_error(), None);
        owner.send(OwnerMsg::Platform(PlatformEvent::Lifecycle(Lifecycle::Active)));
        settle(&mut owner, "queued drop applies once writable", |o| {
            !o.runtime().session.workspace_read_only()
                && own_set_names(o).iter().any(|n| n == "Regained Pack")
        });

        let prev_notice = owner.runtime().session.state().notice.as_ref().map(|n| n.id);
        owner.app_mut().rt.workspaces = None;
        let _ = owner.app_mut().rt.session.set_workspace_access(layer_ui::WorkspaceAccess::OwnerLost);
        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::new(MemoryFile {
                uri: "memory:readonly.capybrushes".into(),
                name: "readonly.capybrushes".into(),
                bytes: Arc::from(pack_readonly),
            })],
            target: layer_ui::FileDropTarget::Canvas,
            position_logical: [200.0, 200.0],
        });
        settle(&mut owner, "drop while read-only surfaces notice", |o| {
            o.runtime().session.state().notice.as_ref().map(|n| n.id) != prev_notice
        });
        assert!(owner.notice().unwrap().contains("ownership"));
        assert!(!own_set_names(&owner).iter().any(|n| n == "Blocked Pack"));
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn brush_import_and_backup_land_on_active_session_when_drawing_changes() {
        let blank_doc = || layer_core::Document::new(
            layer_core::PortableId::random(),
            64,
            64,
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        let drop_brush = |owner: &mut Fixture, name: &str, bytes: Vec<u8>| {
            owner.send(OwnerMsg::FileDrop {
                files: vec![FileHandle::new(MemoryFile {
                    uri: format!("memory:{name}"),
                    name: name.into(),
                    bytes: Arc::from(bytes),
                })],
                target: layer_ui::FileDropTarget::Canvas,
                position_logical: [200.0, 200.0],
            });
        };

        let (pack_a, tip_a) = sample_tip_pack("Replaced Start Pack", 131);
        let (pack_b, tip_b) = sample_tip_pack("Second Tab Pack", 141);
        let dir = std::env::temp_dir().join(format!("capy-brush-active-session-{}", layer_core::PortableId::random()));
        let roots = layer_host::StorageRoots::within(&dir);
        let mut owner = Fixture::web_with_services(roots.clone(), Arc::new(ctk_headless::HeadlessServices::default()), false);
        owner.report_launch_presented();
        settle(&mut owner, "workspace ready", |o| !o.runtime().session.workspace_read_only());

        let backup_pack = owner.runtime().session.editing_state().tools
            .capture_brush_pack(&BrushExportTarget::LibraryBackup, owner.runtime().session.localization())
            .unwrap();
        let mut backup_bytes = Vec::new();
        write_capybrushes(&mut backup_bytes, &backup_pack, |_, _| Err(BrushImportRefusal::MissingAsset)).unwrap();

        let start_doc = owner.runtime().session.engine().document().owner;
        assert!(owner.runtime().drawing_tabs.startup_replaceable);
        owner.hold_lane("capy-psd", true);
        drop_brush(&mut owner, "replaced.capybrushes", pack_a);
        turn_until(&mut owner, "first brush import enters capy-psd worker", |o| o.worker_lane_jobs("capy-psd") >= 1);
        owner.app_mut().rt.adopt_project(blank_doc(), layer_ui::BeginSource::Clean, false, crate::owner::SwapPublish::ShowOpened).unwrap();
        assert_ne!(owner.runtime().session.engine().document().owner, start_doc);
        assert_eq!(owner.runtime().drawing_tabs.tabs.order().len(), 1);
        owner.hold_lane("capy-psd", false);
        settle(&mut owner, "brushes land on active session when start drawing is replaced", |o| {
            own_set_names(o).iter().any(|n| n == "Replaced Start Pack")
        });
        assert!(layer_host::papers::read_tip_png(&roots.papers(), &tip_a).is_ok());

        owner.dispatch(UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } });
        turn_until(&mut owner, "drawing becomes modified", |o| o.runtime().session.state().document_file.modified);
        let tab1_id = owner.runtime().drawing_tabs.selected();
        let jobs_before_tab2 = owner.worker_lane_jobs("capy-psd");
        owner.hold_lane("capy-psd", true);
        drop_brush(&mut owner, "tab2.capybrushes", pack_b);
        turn_until(&mut owner, "second brush import enters capy-psd worker", |o| o.worker_lane_jobs("capy-psd") > jobs_before_tab2);
        owner.app_mut().rt.adopt_project(blank_doc(), layer_ui::BeginSource::Clean, false, crate::owner::SwapPublish::ShowOpened).unwrap();
        assert_eq!(owner.runtime().drawing_tabs.tabs.order().len(), 2);
        owner.hold_lane("capy-psd", false);
        settle(&mut owner, "brushes land on active second tab", |o| {
            own_set_names(o).iter().any(|n| n == "Second Tab Pack")
        });
        assert!(layer_host::papers::read_tip_png(&roots.papers(), &tip_b).is_ok());
        assert!(
            owner.runtime().drawing_tabs.entries.get(&tab1_id)
                .and_then(|e| e.parked.as_deref())
                .is_some_and(|s| s.state().requests.is_empty()),
            "parked requester tab must have its completed request retired",
        );

        let jobs_before_backup = owner.worker_lane_jobs("capy-psd");
        owner.hold_lane("capy-psd", true);
        drop_brush(&mut owner, "backup.capybrushes", backup_bytes);
        turn_until(&mut owner, "backup import enters capy-psd worker", |o| o.worker_lane_jobs("capy-psd") > jobs_before_backup);
        owner.app_mut().rt.adopt_project(blank_doc(), layer_ui::BeginSource::Clean, false, crate::owner::SwapPublish::ShowOpened).unwrap();
        assert_eq!(owner.runtime().drawing_tabs.tabs.order().len(), 3);
        owner.hold_lane("capy-psd", false);
        settle(&mut owner, "staged backup restore sheet opens on active tab", |o| {
            matches!(
                o.runtime().session.state().brush_settings.as_ref()
                    .and_then(|v| v.library.as_deref())
                    .and_then(|l| l.sheet.as_ref()),
                Some(layer_ui::BrushLibrarySheetView::RestoreBackup { source_name, .. }) if source_name == "backup.capybrushes"
            )
        });

        let prev_notice = owner.runtime().session.state().notice.as_ref().map(|n| n.id);
        let jobs_before_err = owner.worker_lane_jobs("capy-psd");
        owner.hold_lane("capy-psd", true);
        drop_brush(&mut owner, "broken.capybrushes", b"PK\x03\x04bad".to_vec());
        turn_until(&mut owner, "broken brush import enters capy-psd worker", |o| o.worker_lane_jobs("capy-psd") > jobs_before_err);
        owner.app_mut().rt.adopt_project(blank_doc(), layer_ui::BeginSource::Clean, false, crate::owner::SwapPublish::ShowOpened).unwrap();
        assert_eq!(owner.runtime().drawing_tabs.tabs.order().len(), 4);
        owner.hold_lane("capy-psd", false);
        settle(&mut owner, "broken brush import error settles on active tab", |o| {
            o.runtime().session.state().notice.as_ref().map(|n| n.id) != prev_notice
        });
        assert!(owner.notice().unwrap_or_default().contains("broken.capybrushes"));

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_drawing_starts_with_the_current_brush_color_and_palette() {
        let dir = std::env::temp_dir().join(format!("capy-new-drawing-tools-{}", layer_core::PortableId::random()));
        let mut owner = Fixture::web_with_services(layer_host::StorageRoots::within(&dir), Arc::new(ctk_headless::HeadlessServices::default()), false);
        owner.report_launch_presented();
        settle(&mut owner, "workspace ready", |o| !o.runtime().session.workspace_read_only());
        let red = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.8, 0.1, 0.2, 1.]).unwrap();
        let pen = layer_core::DefaultBrushPreset::GPen as u32;
        owner.dispatch(UiAction::SelectBrush { id: pen });
        owner.dispatch(UiAction::SetBrushSize { value: 47. });
        owner.dispatch(UiAction::Color { action: layer_ui::ColorAction::Definition { color: red } });
        owner.dispatch(UiAction::Color { action: layer_ui::ColorAction::Library { action: layer_ui::ColorLibraryAction::SelectPalette { id: 2 } } });
        settle(&mut owner, "brush, color and palette chosen", |o| {
            let chosen = o.runtime().session.editing_state();
            (chosen.preset, chosen.colors.definition(), chosen.color_library.active) == (pen, red, 2)
        });
        let current = owner.runtime().session.editing_state();

        let drawing = layer_core::Document::new(
            layer_core::PortableId::random(), 64, 64,
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        owner.app_mut().rt.adopt_project(drawing, layer_ui::BeginSource::Clean, false, crate::owner::SwapPublish::ShowOpened).unwrap();
        assert_eq!(owner.runtime().session.editing_state(), current);
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_as_writes_provisional_fallback_without_gpu_or_on_loss_and_replaces_it_on_next_gpu_save() {
        use layer_core::authored::{Affine64, vector::{Anchor, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Record, Stroke, Style, Subpath, VectorObject}};
        use layer_core::package::{ImmutableBacking, archive::Directory, codec::{OpenOutcome, PreparedPackage}};
        use layer_render_wgpu::WgpuRasterizer;

        let localization = Localizer::shared(UiLanguage::English);
        let cancel = AtomicBool::new(false);
        let w = Affine64([2., 0., 0., 1., 12., -4.]);
        let line = PathItem::new(
            ItemId(1),
            Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([10., 12.]), Anchor::corner([34., 26.])], false)]).unwrap()),
            Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), 4.))])),
        );
        let anchored = VectorObject::from_records(vec![Record::Path(line.clone())]).with_transform(w).unwrap();
        let mut doc = layer_ui::new_drawing(128, 96, &localization).unwrap();
        let (_, edit) = doc.create_vector_layer_edit("Anchored", anchored, None, 0).unwrap();
        doc.apply(edit).unwrap();
        let mut seed_bytes = Vec::new();
        let seed_capture = layer_core::Editor::new(doc.clone()).capture(1, Default::default()).unwrap();
        PreparedPackage::prepare(&seed_capture, None, &cancel).unwrap().write(&mut seed_bytes, &cancel).unwrap();

        let fallback_manifest = |bytes: &[u8]| -> serde_json::Value {
            let mut cur = std::io::Cursor::new(bytes);
            let dir = Directory::read(&mut cur, 16, 1 << 20).unwrap();
            let manifest: serde_json::Value = serde_json::from_slice(&dir.read_member(&mut cur, dir.member("manifest.json").unwrap(), 1 << 20).unwrap()).unwrap();
            manifest["objects"].as_array().unwrap().iter()
                .find(|r| r["type"] == "capy.vector-object/1").unwrap()["data"]["fallback"].clone()
        };
        let reopen = |bytes: Vec<u8>| -> layer_core::Artwork {
            let backing = ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap();
            match layer_core::package::codec::open(backing, Default::default(), &cancel).unwrap() {
                OpenOutcome::Candidate { artwork, .. } => artwork,
                other => panic!("{other:?}"),
            }
        };

        let seed_file = PickedFile::new("web-file:1/Anchored.capy", &seed_bytes);
        let (mut owner, chooser) = opened(&seed_file);
        let out_no_gpu = PickedFile::new("web-file:2/AnchoredNoGpu.capy", &[]);
        chooser.answer(FileChoice::Selected(vec![FileHandle::new(out_no_gpu.clone())]));
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        settle(&mut owner, "Save As without GPU settles", |owner| !owner.state().document_file.busy);
        assert_eq!(owner.host_error(), None);
        let no_gpu_bytes = out_no_gpu.contents();
        assert_eq!(fallback_manifest(&no_gpu_bytes)["interpolation"], "nearest");
        let opened_no_gpu = reopen(no_gpu_bytes);
        let reopened_vec = opened_no_gpu.vectors.iter().next().unwrap().2;
        assert_eq!(reopened_vec.transform(), w);
        assert_eq!(reopened_vec.paths().next().unwrap().1, &line);
        assert!(reopened_vec.fallback().is_some_and(|fb| fb.stale) && reopened_vec.needs_fallback_capture());

        let lost_renderer = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let lost_gpu = lost_renderer.snapshot_gpu();
        lost_renderer.renderer_factory().on_device_lost()("simulated loss".into());
        let lost_capture = layer_core::Editor::new(layer_core::Document::from_artwork(opened_no_gpu).unwrap()).capture(1, Default::default()).unwrap();
        let barrier = owner.session().engine().backend().await_frames().unwrap();
        owner.turn();
        let (lost_bytes, _) = pollster::block_on(PackageCapture {
            project: lost_capture,
            barrier: Some(barrier),
            gpu: Some(lost_gpu),
        }.encode(&cancel)).unwrap();
        assert_eq!(fallback_manifest(&lost_bytes)["interpolation"], "nearest");
        let opened_after_loss = reopen(lost_bytes);
        let after_loss_vec = opened_after_loss.vectors.iter().next().unwrap().2;
        assert_eq!(after_loss_vec.transform(), w);
        assert_eq!(after_loss_vec.paths().next().unwrap().1, &line);
        assert!(after_loss_vec.fallback().is_some_and(|fb| fb.stale) && after_loss_vec.needs_fallback_capture());

        let working_renderer = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let working_gpu = working_renderer.snapshot_gpu();
        let recovery_capture = layer_core::Editor::new(layer_core::Document::from_artwork(opened_after_loss).unwrap()).capture(1, Default::default()).unwrap();
        let barrier = owner.session().engine().backend().await_frames().unwrap();
        owner.turn();
        let (gpu_bytes, _) = pollster::block_on(PackageCapture {
            project: recovery_capture,
            barrier: Some(barrier),
            gpu: Some(working_gpu),
        }.encode(&cancel)).unwrap();
        assert!(fallback_manifest(&gpu_bytes).get("interpolation").is_none());
        let final_art = reopen(gpu_bytes);
        let final_vec = final_art.vectors.iter().next().unwrap().2;
        assert_eq!(final_vec.transform(), w);
        assert_eq!(final_vec.paths().next().unwrap().1, &line);
        assert!(final_vec.fallback().is_some() && !final_vec.needs_fallback_capture());
        assert!(final_vec.fallback().unwrap().image.extent[0] > 1 && final_vec.fallback().unwrap().image.extent[1] > 1);
    }

    #[test]
    fn save_target_outside_path_save_twice_replaced_beside_and_missing_asks_dialog() {
        use_temporary_storage();
        let dir = std::env::temp_dir().join(format!("capy-save-target-path-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Orca.capy");
        std::fs::write(&path, ORCA).unwrap();

        let chooser = ctk_headless::HeadlessServices::default();
        chooser.answer(FileChoice::Selected(vec![FileHandle::local(&path)]));
        let mut owner = Fixture::with_photo_decoder(None, Arc::new(chooser.clone()), layer_host::photo_reader::local);
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        let uri = FileHandle::local(&path).uri().to_owned();
        settle(&mut owner, "local file opens", move |o| o.state().document_file.location.as_ref().is_some_and(|l| l.uri == uri));

        for _ in 0..2 {
            edit_and_save(&mut owner);
            assert_eq!(chooser.chooser_requests().len(), 1);
            assert!(!owner.state().document_file.modified);
            assert_eq!(owner.host_error(), None);
        }

        std::fs::write(&path, b"rival drawing").unwrap();
        edit_and_save(&mut owner);
        assert_eq!(chooser.chooser_requests().len(), 1);
        assert_eq!(std::fs::read(&path).unwrap(), b"rival drawing");
        assert!(!owner.state().document_file.modified);
        let sibling_loc = owner.state().document_file.location.clone().unwrap();
        assert_ne!(sibling_loc.uri, FileHandle::local(&path).uri());
        let sibling_path = sibling_loc.local_path().unwrap();
        assert!(sibling_path.is_file());

        std::fs::remove_file(&sibling_path).unwrap();
        edit_and_save(&mut owner);
        assert_eq!(chooser.chooser_requests().len(), 2, "missing outside file opens Save dialog once");
        assert!(!sibling_path.exists(), "missing outside file is never recreated");
        assert!(owner.state().document_file.modified);
        assert_eq!(owner.state().document_file.location.as_ref(), Some(&sibling_loc), "cancelling dialog keeps binding");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_target_outside_handle_unreadable_missing_and_tampered_undo() {
        let file = PickedFile::new("web-file:1/Orca.capy", ORCA);
        let (mut owner, chooser) = opened(&file);
        let baseline = owner.session().destination_fingerprint().cloned().unwrap();

        *file.current_err.lock().unwrap() = Some(ServiceError::Failed("temporarily offline".into()));
        edit_and_save(&mut owner);
        assert_eq!(chooser.chooser_requests().len(), 1, "unreadable handle must not open Save dialog");
        assert!(owner.state().document_file.modified);

        *file.current_err.lock().unwrap() = Some(ServiceError::NotFound);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        settle(&mut owner, "missing save cancels", |o| !o.state().document_file.busy);
        assert_eq!(chooser.chooser_requests().len(), 2, "missing handle opens Save dialog once");
        assert!(owner.state().document_file.modified);

        *file.current_err.lock().unwrap() = None;
        *file.tamper_commit.lock().unwrap() = Some(b"tampered bytes".to_vec());
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        settle(&mut owner, "tampered save fails read-back", |o| !o.state().document_file.busy);
        assert_eq!(chooser.chooser_requests().len(), 2, "handle remains kept after unreadable or cancelled fallback");
        assert!(owner.state().document_file.modified);
        assert!(owner.host_error().is_some());
        assert_eq!(owner.session().destination_fingerprint(), Some(&baseline));

        owner.dispatch(UiAction::Invoke { command: CommandId::Undo });
        settle(&mut owner, "undo settles", |o| !o.state().document_file.busy);
        assert!(owner.state().document_file.modified, "undo back to saved step stays unsaved after unverified write");
    }

    #[test]
    fn save_target_outside_path_save_as_onto_existing_replaces_in_turn() {
        let dir = std::env::temp_dir().join(format!("capy-save-target-saveas-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Target.capy");
        std::fs::write(&path, b"chosen original X").unwrap();

        let mut owner = Fixture::new([800, 600]);
        let _ = owner.app_mut().rt.session.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs }).unwrap();
        let req_id = owner.session().state().requests.iter().find(|r| matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::Save { .. } })).unwrap().id;
        let dest = SaveDestination::chosen(&FileHandle::local(&path), owner.session().localization()).unwrap();
        let cancel = AtomicBool::new(false);
        let swap_path = path.clone();
        let save = CapturedSave::new(&mut owner.app_mut().rt.session, req_id, dest).unwrap();
        std::fs::write(&swap_path, b"rival Y").unwrap();
        let res = save.write(&cancel);
        assert!(res.is_ok(), "confirmed Save As pick replaces target in turn");
        assert_ne!(std::fs::read(&path).unwrap(), b"rival Y");
        let siblings: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| p != &path).collect();
        assert!(siblings.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    enum MovingAction {
        Move(PathBuf),
        Tamper(PathBuf, Vec<u8>),
        Cancel,
    }

    struct MovingPicker {
        inner: ctk_headless::HeadlessServices,
        actions: Mutex<std::collections::VecDeque<MovingAction>>,
        requests: Mutex<Vec<FileChooserRequest>>,
        moved_inodes: Mutex<Vec<Option<u64>>>,
    }

    impl MovingPicker {
        fn new() -> Arc<Self> {
            let inner = ctk_headless::HeadlessServices::default();
            inner.set_capabilities(ctk_runtime::services::ServiceCapabilities { save_picker_empties_file: true, ..Default::default() });
            Arc::new(Self {
                inner,
                actions: Mutex::default(),
                requests: Mutex::default(),
                moved_inodes: Mutex::default(),
            })
        }

        fn push(&self, action: MovingAction) { self.actions.lock().unwrap().push_back(action); }
        fn requests(&self) -> Vec<FileChooserRequest> { self.requests.lock().unwrap().clone() }
        fn last_inode(&self) -> Option<u64> { self.moved_inodes.lock().unwrap().last().copied().flatten() }
    }

    #[cfg(unix)]
    fn file_inode(path: &Path) -> u64 {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path).unwrap().ino()
    }

    impl PlatformServices for MovingPicker {
        fn choose_files(&self, request: FileChooserRequest, done: Completion<FileChoice>) -> ctk_runtime::services::Pending {
            if !matches!(request.mode, FileChooserMode::Save { .. }) {
                return self.inner.choose_files(request, done);
            }
            let staged = request.staged.clone();
            self.requests.lock().unwrap().push(request);
            let action = self.actions.lock().unwrap().pop_front().unwrap_or(MovingAction::Cancel);
            let choice = match action {
                MovingAction::Cancel => FileChoice::Cancelled,
                MovingAction::Move(dest) => {
                    match &staged {
                        Some(src) => std::fs::rename(src, &dest).unwrap(),
                        None => std::fs::write(&dest, b"").unwrap(),
                    }
                    #[cfg(unix)]
                    let ino = Some(file_inode(&dest));
                    #[cfg(not(unix))]
                    let ino = None;
                    self.moved_inodes.lock().unwrap().push(ino);
                    FileChoice::Selected(vec![FileHandle::local(dest)])
                }
                MovingAction::Tamper(dest, bad) => {
                    if let Some(src) = &staged {
                        let _ = std::fs::remove_file(src);
                    }
                    std::fs::write(&dest, bad).unwrap();
                    self.moved_inodes.lock().unwrap().push(None);
                    FileChoice::Selected(vec![FileHandle::local(dest)])
                }
            };
            ctk_runtime::services::complete_on_worker(done, move || Ok(choice));
            ctk_runtime::services::Pending::done()
        }
        fn clipboard_kinds(&self, source: ctk_runtime::services::ClipboardSource) -> ctk_runtime::services::DataKinds { self.inner.clipboard_kinds(source) }
        fn read_clipboard(&self, source: ctk_runtime::services::ClipboardSource, accept: ctk_runtime::services::DataKinds, done: Completion<Option<ctk_runtime::services::DataPayload>>) -> ctk_runtime::services::Pending {
            self.inner.read_clipboard(source, accept, done)
        }
        fn write_clipboard(&self, source: ctk_runtime::services::ClipboardSource, payload: ctk_runtime::services::DataPayload, done: Completion<()>) {
            self.inner.write_clipboard(source, payload, done)
        }
        fn capabilities(&self) -> ctk_runtime::services::ServiceCapabilities { self.inner.capabilities() }
        fn has_user_activation(&self) -> bool { self.inner.has_user_activation() }
        fn system_settings(&self) -> &ctk_runtime::services::SystemSettingsSource { self.inner.system_settings() }
    }

    #[test]
    fn ios_save_as_moves_staged_file_verifies_without_rewriting_and_handles_cancel_and_tamper() {
        use_temporary_storage();
        let dir = std::env::temp_dir().join(format!("capy-ios-saveas-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("Orca.capy");
        let renamed = dir.join("Sketch 2.capy");
        std::fs::write(&source, ORCA).unwrap();
        std::fs::write(&renamed, b"existing destination").unwrap();

        let picker = MovingPicker::new();
        picker.inner.answer(FileChoice::Selected(vec![FileHandle::local(&source)]));
        let mut owner = Fixture::with_photo_decoder(None, picker.clone(), layer_host::photo_reader::local);
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        let source_uri = FileHandle::local(&source).uri().to_owned();
        settle(&mut owner, "source opens", move |o| o.state().document_file.location.as_ref().is_some_and(|l| l.uri == source_uri));

        let layers = edit(&mut owner);
        picker.push(MovingAction::Move(renamed.clone()));
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        settle(&mut owner, "save as settles", |o| !o.state().document_file.busy);

        let staged_first = picker.requests()[0].staged.clone().expect("Save As passes a staged file");
        assert!(!staged_first.exists());
        assert!(!staged_first.parent().unwrap().exists(), "temp folder is cleaned up after move");
        assert!(!owner.state().document_file.modified);
        assert_eq!(owner.host_error(), None);
        assert_eq!(owner.state().document_file.location.as_ref().map(|l| l.name.as_str()), Some("Sketch 2.capy"));
        #[cfg(unix)]
        assert_eq!(Some(file_inode(&renamed)), picker.last_inode(), "look-first verifies without rewriting");
        let reopened = read_open(FileHandle::local(&renamed), layer_host::photo_reader::local_layers, PhotoOpenPolicy::default(),
            &Localizer::shared(UiLanguage::English), &AtomicBool::new(false), false);
        let Ok(Opened::Drawing(drawing)) = reopened else { panic!("saved drawing reopens") };
        assert_eq!(drawing.project.artwork.occurrences.len(), layers);

        edit(&mut owner);
        let untouched = dir.join("Untouched.capy");
        std::fs::write(&untouched, b"keep intact").unwrap();
        picker.push(MovingAction::Cancel);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        settle(&mut owner, "cancelled save as settles", |o| !o.state().document_file.busy);
        let staged_cancel = picker.requests()[1].staged.clone().expect("cancelled Save As received staged file");
        assert!(!staged_cancel.exists());
        assert!(!staged_cancel.parent().unwrap().exists(), "temp folder is cleaned up on cancel");
        assert_eq!(std::fs::read(&untouched).unwrap(), b"keep intact");
        assert!(owner.state().document_file.modified);

        let tampered = dir.join("Tampered.capy");
        std::fs::write(&tampered, b"prior").unwrap();
        picker.push(MovingAction::Tamper(tampered.clone(), b"corrupt".to_vec()));
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        settle(&mut owner, "tampered save as settles", |o| !o.state().document_file.busy);
        let staged_tamper = picker.requests()[2].staged.clone().expect("tampered Save As received staged file");
        assert!(!staged_tamper.parent().unwrap().exists());
        assert!(owner.state().document_file.modified);
        assert!(owner.host_error().is_some());
        owner.dispatch(UiAction::Invoke { command: CommandId::Undo });
        settle(&mut owner, "undo settles", |o| !o.state().document_file.busy);
        assert!(!owner.state().document_file.modified, "unverified Save As to another file leaves original clean across Undo");
        assert_eq!(owner.session().destination_doubt(), None);

        edit(&mut owner);
        picker.push(MovingAction::Tamper(renamed.clone(), b"corrupt own".to_vec()));
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        settle(&mut owner, "tampered save as onto same file settles", |o| !o.state().document_file.busy);
        assert!(owner.state().document_file.modified);
        assert!(owner.host_error().is_some());
        owner.dispatch(UiAction::Invoke { command: CommandId::Undo });
        settle(&mut owner, "undo after own tamper settles", |o| !o.state().document_file.busy);
        assert!(owner.state().document_file.modified, "unverified Save As onto the drawing's own file stays modified across Undo");
        assert_eq!(owner.state().document_file.status, layer_ui::SaveStatus::Doubt);
        assert!(owner.session().known_destination_fingerprints().is_empty());

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ios_small_pickers_stage_finished_files_and_restore_preview_over_original() {
        use_temporary_storage();
        let dir = std::env::temp_dir().join(format!("capy-ios-small-pickers-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let picker = MovingPicker::new();
        let mut owner = Fixture::with_photo_decoder(None, picker.clone(), layer_host::photo_reader::local);

        let keymap_dest = dir.join("Shortcuts.capykeys");
        std::fs::write(&keymap_dest, b"old keymap").unwrap();
        picker.push(MovingAction::Cancel);
        owner.dispatch(UiAction::OpenSettings { page: layer_ui::SettingsPage::Shortcuts });
        owner.dispatch(UiAction::Preferences { action: layer_ui::PreferenceAction::ExportKeymap });
        settle(&mut owner, "cancelled keymap export", |_| picker.requests().len() == 1);
        let keymap_cancel = picker.requests()[0].staged.clone().expect("ExportKeymap passes a staged file");
        assert!(!keymap_cancel.parent().unwrap().exists());
        assert_eq!(owner.host_error(), None);
        assert_eq!(std::fs::read(&keymap_dest).unwrap(), b"old keymap");

        picker.push(MovingAction::Move(keymap_dest.clone()));
        owner.dispatch(UiAction::Preferences { action: layer_ui::PreferenceAction::ExportKeymap });
        settle(&mut owner, "keymap export", |_| picker.requests().len() == 2);
        let keymap_moved = picker.requests()[1].staged.clone().expect("ExportKeymap passes a staged file");
        assert!(!keymap_moved.parent().unwrap().exists());
        assert_eq!(owner.host_error(), None);
        #[cfg(unix)]
        assert_eq!(Some(file_inode(&keymap_dest)), picker.last_inode());
        assert!(!std::fs::read(&keymap_dest).unwrap().is_empty());

        let palette_id = owner.state().color_library.palettes[0].id;
        let palette_dest = dir.join("Palette.gpl");
        std::fs::write(&palette_dest, b"old palette").unwrap();
        picker.push(MovingAction::Move(palette_dest.clone()));
        owner.dispatch(UiAction::PaletteCommand {
            request: 0,
            command: PaletteCommand::ExportPalette { id: palette_id, format: layer_ui::PaletteFormat::Gpl },
        });
        settle(&mut owner, "palette export", |_| picker.requests().len() == 3);
        let palette_moved = picker.requests()[2].staged.clone().expect("ExportPalette passes a staged file");
        assert!(!palette_moved.parent().unwrap().exists());
        assert_eq!(owner.host_error(), None);
        #[cfg(unix)]
        assert_eq!(Some(file_inode(&palette_dest)), picker.last_inode());
        assert!(std::fs::read_to_string(&palette_dest).unwrap().starts_with("GIMP Palette"));

        let (loc, cancel) = (Localizer::shared(UiLanguage::English), AtomicBool::new(false));
        let capture = layer_core::Editor::new(layer_ui::new_drawing(8, 8, &loc).unwrap()).capture(1, Default::default()).unwrap();
        let context = capture.artwork.outputs.get(capture.artwork.default_output).unwrap().context.clone();
        let captured = layer_core::package::codec::CapturedPreview { checkpoint: capture.checkpoint, context,
            preview: layer_core::package::preview::Preview::from_rgba([1, 1], Arc::from([16, 32, 48, 255])).unwrap() };
        let mut drawing = Vec::new();
        layer_core::package::codec::PreparedPackage::prepare(&capture, Some(captured), &cancel).unwrap().write(&mut drawing, &cancel).unwrap();
        use layer_core::package::archive::{Directory, InputMember, crc32, write_archive};
        let directory = Directory::read(&mut Cursor::new(&drawing), 64, 1 << 20).unwrap();
        let mut members: Vec<_> = directory.members.iter().map(|member| (member.name.clone(),
            directory.read_member(&mut Cursor::new(&drawing), member, 1 << 26).unwrap())).collect();
        let manifest = &mut members.iter_mut().find(|(name, _)| name == "manifest.json").unwrap().1;
        let mut json: serde_json::Value = serde_json::from_slice(manifest).unwrap();
        json["objects"].as_array_mut().unwrap().iter_mut().find(|record| record["type"] == "capy.occurrence/3").unwrap()["data"]["example_future"] = true.into();
        *manifest = serde_json::to_vec(&json).unwrap();
        let mut inputs: Vec<_> = members.iter().map(|(n, d)| (n.as_str(), Cursor::new(d.as_slice()))).collect();
        let mut inputs: Vec<_> = inputs.iter_mut().map(|(name, input)| InputMember { name, length: input.get_ref().len() as u64, crc32: crc32(input.get_ref()), input }).collect();
        let mut original_bytes = Vec::new();
        write_archive(&mut original_bytes, &mut inputs, 1 << 26).unwrap();
        let pkg_path = dir.join("Future.capy");
        std::fs::write(&pkg_path, &original_bytes).unwrap();
        picker.inner.answer(FileChoice::Selected(vec![FileHandle::local(&pkg_path)]));
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        let pkg_prompt = |o: &Fixture| o.session().import_prompt().filter(|p| matches!(p, layer_ui::ImportPromptView::Package { .. })).map(|p| p.id());
        turn_until(&mut owner, "view-only package opens", |o| pkg_prompt(o).is_some() && !o.host_requests_busy());

        let copy_dest = dir.join("FutureCopy.capy");
        picker.push(MovingAction::Move(copy_dest.clone()));
        let prompt_id = pkg_prompt(&owner).unwrap();
        owner.dispatch(UiAction::ImportPrompt { id: prompt_id, action: layer_ui::ImportPromptAction::Package { action: layer_ui::PackageAction::CopyOriginal } });
        turn_until(&mut owner, "package copy finishes", |o| pkg_prompt(o).is_some() && !o.host_requests_busy() && picker.requests().len() == 4);
        assert_eq!(owner.host_error(), None);
        assert_eq!(std::fs::read(&copy_dest).unwrap(), original_bytes);
        let copy_staged = picker.requests()[3].staged.clone().expect("CopyOriginal passes a staged file");
        assert!(!copy_staged.parent().unwrap().exists());
        #[cfg(unix)]
        assert_eq!(Some(file_inode(&copy_dest)), picker.last_inode());

        picker.push(MovingAction::Move(pkg_path.clone()));
        let prompt_id = pkg_prompt(&owner).unwrap();
        owner.dispatch(UiAction::ImportPrompt { id: prompt_id, action: layer_ui::ImportPromptAction::Package { action: layer_ui::PackageAction::ExportPreview } });
        turn_until(&mut owner, "preview over original refused and restored", |o| pkg_prompt(o).is_some() && !o.host_requests_busy() && picker.requests().len() == 5);
        let preview_staged = picker.requests()[4].staged.clone().expect("ExportPreview passes a staged file");
        assert!(!preview_staged.parent().unwrap().exists());
        assert_eq!(std::fs::read(&pkg_path).unwrap(), original_bytes, "original package restored when preview overwrote it");
        assert!(owner.host_error().is_some());

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ios_save_as_survives_background_while_picker_is_open_and_keeps_dest_untouched_on_drop() {
        use ctk_runtime::lifecycle::{Lifecycle, PlatformEvent};
        use_temporary_storage();
        struct HeldPicker {
            inner: ctk_headless::HeadlessServices,
            held: Mutex<Vec<(FileChooserRequest, Completion<FileChoice>)>>,
        }
        impl PlatformServices for HeldPicker {
            fn choose_files(&self, request: FileChooserRequest, done: Completion<FileChoice>) -> ctk_runtime::services::Pending {
                if !matches!(request.mode, FileChooserMode::Save { .. }) {
                    return self.inner.choose_files(request, done);
                }
                self.held.lock().unwrap().push((request, done));
                ctk_runtime::services::Pending::done()
            }
            fn clipboard_kinds(&self, s: ctk_runtime::services::ClipboardSource) -> ctk_runtime::services::DataKinds { self.inner.clipboard_kinds(s) }
            fn read_clipboard(&self, s: ctk_runtime::services::ClipboardSource, a: ctk_runtime::services::DataKinds, d: Completion<Option<ctk_runtime::services::DataPayload>>) -> ctk_runtime::services::Pending { self.inner.read_clipboard(s, a, d) }
            fn write_clipboard(&self, s: ctk_runtime::services::ClipboardSource, p: ctk_runtime::services::DataPayload, d: Completion<()>) { self.inner.write_clipboard(s, p, d) }
            fn capabilities(&self) -> ctk_runtime::services::ServiceCapabilities { self.inner.capabilities() }
            fn has_user_activation(&self) -> bool { self.inner.has_user_activation() }
            fn system_settings(&self) -> &ctk_runtime::services::SystemSettingsSource { self.inner.system_settings() }
        }

        let dir = std::env::temp_dir().join(format!("capy-ios-bg-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("Orca.capy");
        let dest = dir.join("Existing.capy");
        std::fs::write(&source, ORCA).unwrap();
        std::fs::write(&dest, b"keep-until-confirmed").unwrap();

        let inner = ctk_headless::HeadlessServices::default();
        inner.set_capabilities(ctk_runtime::services::ServiceCapabilities { save_picker_empties_file: true, ..Default::default() });
        inner.answer(FileChoice::Selected(vec![FileHandle::local(&source)]));
        let picker = Arc::new(HeldPicker { inner, held: Mutex::default() });
        let mut owner = Fixture::with_photo_decoder(None, picker.clone(), layer_host::photo_reader::local);
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        let source_uri = FileHandle::local(&source).uri().to_owned();
        settle(&mut owner, "source opens", move |o| o.state().document_file.location.as_ref().is_some_and(|l| l.uri == source_uri));

        let layers = edit(&mut owner);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        turn_until(&mut owner, "save picker opens", |_| !picker.held.lock().unwrap().is_empty());
        let (req, done) = picker.held.lock().unwrap().remove(0);
        let staged_path = req.staged.expect("Save As passes a staged file");
        let staged_dir = staged_path.parent().unwrap().to_path_buf();
        assert!(staged_path.exists());
        assert_eq!(std::fs::read(&dest).unwrap(), b"keep-until-confirmed");

        owner.send(OwnerMsg::Platform(PlatformEvent::Lifecycle(Lifecycle::Hidden)));
        for _ in 0..8 { owner.turn(); }
        assert!(staged_path.exists(), "staged file stays alive while dialog is open in background");
        assert_eq!(std::fs::read(&dest).unwrap(), b"keep-until-confirmed", "destination stays untouched in background");
        assert!(owner.state().document_file.modified);

        owner.send(OwnerMsg::Platform(PlatformEvent::Lifecycle(Lifecycle::Active)));
        for _ in 0..4 { owner.turn(); }
        std::fs::rename(&staged_path, &dest).unwrap();
        #[cfg(unix)]
        let moved_ino = file_inode(&dest);
        done(Ok(FileChoice::Selected(vec![FileHandle::local(&dest)])));
        settle(&mut owner, "resumed save completes", |o| !o.state().document_file.busy);
        assert!(!staged_dir.exists(), "temp folder cleaned up after resumed move");
        assert!(!owner.state().document_file.modified);
        assert_eq!(owner.host_error(), None);
        #[cfg(unix)]
        assert_eq!(file_inode(&dest), moved_ino);
        let reopened = read_open(FileHandle::local(&dest), layer_host::photo_reader::local_layers, PhotoOpenPolicy::default(),
            &Localizer::shared(UiLanguage::English), &AtomicBool::new(false), false);
        let Ok(Opened::Drawing(drawing)) = reopened else { panic!("resumed save reopens") };
        assert_eq!(drawing.project.artwork.occurrences.len(), layers);

        edit(&mut owner);
        let second_dest = dir.join("Untouched.capy");
        std::fs::write(&second_dest, b"untouched-on-background-drop").unwrap();
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        turn_until(&mut owner, "second save picker opens", |_| !picker.held.lock().unwrap().is_empty());
        let (req2, done2) = picker.held.lock().unwrap().remove(0);
        let staged_path2 = req2.staged.expect("second Save As passes a staged file");
        owner.send(OwnerMsg::Platform(PlatformEvent::Lifecycle(Lifecycle::Hidden)));
        for _ in 0..8 { owner.turn(); }
        drop(done2);
        drop(owner);
        assert_eq!(std::fs::read(&second_dest).unwrap(), b"untouched-on-background-drop");
        assert!(!staged_path2.parent().unwrap().exists(), "temp folder cleaned up when picker closure drops");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn whose_answer_save_as_sibling_and_export_unverified_leave_original_alone() {
        let orig = PickedFile::new("web-file:1/Orig.capy", ORCA);
        let (mut owner, chooser) = opened(&orig);
        let baseline = owner.session().destination_fingerprint().cloned().unwrap();
        assert!(!owner.state().document_file.modified);

        let copy = PickedFile { tamper_commit: Arc::new(Mutex::new(Some(b"tampered copy".to_vec()))), ..PickedFile::new("web-file:2/Copy.capy", ORCA) };
        chooser.answer(FileChoice::Selected(vec![FileHandle::new(copy)]));
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        settle(&mut owner, "save as copy fails verification", |o| !o.state().document_file.busy);
        assert!(!owner.state().document_file.modified, "unverified Save As to a different path must leave original clean");
        assert_eq!(owner.session().destination_doubt(), None);
        assert_eq!(owner.session().known_destination_fingerprints(), vec![baseline.clone()]);

        let export_tamper = PickedFile {
            tamper_commit: Arc::new(Mutex::new(Some(b"bad png".to_vec()))),
            ..PickedFile::new("web-file:3/Out.png", b"")
        };
        chooser.answer(FileChoice::Selected(vec![FileHandle::new(export_tamper)]));
        owner.dispatch(UiAction::Invoke { command: CommandId::ExportDocument });
        turn_until(&mut owner, "export dialog opens", |o| o.session().export_dialog().is_some());
        let export_id = owner.session().export_dialog().unwrap().id;
        owner.dispatch(UiAction::RespondExportDialog { id: export_id, export: true });
        settle(&mut owner, "export finishes", |o| !o.state().document_file.busy);
        assert!(!owner.state().document_file.modified, "export failure leaves original clean");
        assert_eq!(owner.session().destination_doubt(), None);
        assert_eq!(owner.session().known_destination_fingerprints(), vec![baseline.clone()]);

        let dir = std::env::temp_dir().join(format!("capy-whose-answer-sib-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Orig.capy");
        std::fs::write(&path, ORCA).unwrap();
        let chooser2 = ctk_headless::HeadlessServices::default();
        chooser2.answer(FileChoice::Selected(vec![FileHandle::local(path.clone())]));
        let mut owner2 = Fixture::with_photo_decoder(None, Arc::new(chooser2.clone()), layer_host::photo_reader::local);
        owner2.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        settle(&mut owner2, "local file opens", |o| o.state().document_file.location.is_some() && !o.state().document_file.busy);
        let local_baseline = owner2.session().destination_fingerprint().cloned().unwrap();

        let probes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let probes_c = Arc::clone(&probes);
        let probed_backend = layer_host::gallery::NativeGalleryBackend::new(
            vec![layer_host::gallery::GalleryFolderRoot {
                id: layer_ui::gallery::FolderId::primary(),
                role: layer_ui::gallery::FolderRole::Primary,
                kind: layer_ui::gallery::GalleryFolderKind::Documents { folder_name: None },
                path: dir.clone(),
                access_override: None,
            }],
            layer_host::gallery::ThumbnailCache::new(dir.join("thumbs")),
        )
        .with_cloud_probe(Arc::new(move |_, _| {
            if probes_c.fetch_add(1, Ordering::SeqCst) == 1 {
                layer_ui::gallery::CloudState::Evicted
            } else {
                layer_ui::gallery::CloudState::Local
            }
        }));
        owner2.app_mut().rt.requests.set_local_files(layer_host::gallery::GalleryBackend::local_files(&probed_backend));
        std::fs::write(&path, b"modified externally").unwrap();
        edit(&mut owner2);
        owner2.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        settle(&mut owner2, "sibling write fails readback verification", |o| !o.state().document_file.busy);
        assert!(owner2.host_error().is_some());
        assert_eq!(owner2.session().destination_doubt(), None);
        assert_eq!(
            owner2.session().known_destination_fingerprints(),
            vec![local_baseline],
            "unverified sibling write must never attach sibling bytes as replace permission for original"
        );
        owner2.dispatch(UiAction::Invoke { command: CommandId::Undo });
        settle(&mut owner2, "undo after sibling unverified", |o| !o.session().engine().can_undo());
        assert!(!owner2.state().document_file.modified, "undo returns original to clean after sibling unverified");
        drop(owner2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn whose_answer_outside_gone_recorded_on_cancelled_chooser_and_cancelled_access() {
        let dir = std::env::temp_dir().join(format!("capy-whose-answer-gone-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Gone.capy");
        std::fs::write(&path, ORCA).unwrap();
        let chooser = ctk_headless::HeadlessServices::default();
        chooser.answer(FileChoice::Selected(vec![FileHandle::local(path.clone())]));
        let mut owner = Fixture::with_photo_decoder(None, Arc::new(chooser.clone()), layer_host::photo_reader::local);
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        settle(&mut owner, "outside file opens", |o| o.state().document_file.location.is_some() && !o.state().document_file.busy);

        std::fs::remove_file(&path).unwrap();
        edit(&mut owner);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        settle(&mut owner, "missing outside file opens and cancels dialog", |o| !o.state().document_file.busy);
        assert_eq!(chooser.chooser_requests().len(), 2);
        owner.dispatch(UiAction::Invoke { command: CommandId::Undo });
        settle(&mut owner, "undo back to original checkpoint", |o| !o.session().engine().can_undo());
        assert!(owner.state().document_file.modified, "confirmed missing outside file must stay unsaved after cancelling chooser and Undo");
        assert_eq!(
            owner.session().destination_doubt(),
            Some(layer_ui::DestinationDoubt {
                target: DoubtTarget::Location { location: owner.state().document_file.location.clone().unwrap() },
                reason: DoubtReason::Gone,
            })
        );
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);

        let held_access = HeldCompletions::new();
        let file = PickedFile { held_access: Some(held_access.weak()), ..PickedFile::new("web-file:1/GoneCancel.capy", ORCA) };
        let (mut owner, chooser) = opened(&file);
        edit(&mut owner);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        turn_until(&mut owner, "write access pending", |_| !held_access.lock().unwrap().is_empty());
        owner.send(OwnerMsg::CancelRequest(save_progress(&owner).expect("save shows progress").job));
        owner.turn();
        let access = held_access.lock().unwrap().remove(0);
        access(Err(ServiceError::NotFound));
        settle(&mut owner, "cancelled missing save settles", |o| !o.state().document_file.busy);
        assert_eq!(chooser.chooser_requests().len(), 1, "cancel suppresses chooser");
        owner.dispatch(UiAction::Invoke { command: CommandId::Undo });
        settle(&mut owner, "undo back to original checkpoint", |o| !o.session().engine().can_undo());
        assert!(owner.state().document_file.modified, "confirmed missing outside file must stay unsaved when cancelled while access pending");
        assert_eq!(
            owner.session().destination_doubt(),
            Some(layer_ui::DestinationDoubt {
                target: DoubtTarget::Location { location: owner.state().document_file.location.clone().unwrap() },
                reason: DoubtReason::Gone,
            })
        );
    }

    #[derive(Clone)]
    pub(crate) struct AliasLocalFile {
        pub(crate) uri: String,
        pub(crate) name: String,
        pub(crate) path: PathBuf,
    }
    impl PlatformFile for AliasLocalFile {
        fn name(&self) -> &str { &self.name }
        fn uri(&self) -> &str { &self.uri }
        fn local_path(&self) -> Option<&Path> { None }
        fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> { Ok(Box::new(std::fs::File::open(&self.path)?)) }
        fn write(&self) -> std::io::Result<Box<dyn Write + Send>> { Err(std::io::Error::other("unused")) }
        fn current(&self, done: Completion<FileHandle>) { done(Ok(FileHandle::new(self.clone()))); }
        fn commit_bytes(&self, bytes: Vec<u8>, done: Completion<()>) {
            done(std::fs::write(&self.path, bytes).map_err(|e| ServiceError::Failed(e.to_string())));
        }
    }

    #[test]
    fn two_saves_to_one_picked_file_run_one_after_the_other() {
        let (held1, held2, held3) = (HeldCompletions::new(), HeldCompletions::new(), HeldCompletions::new());
        let file1 = PickedFile { held: Some(held1.weak()), ..PickedFile::new("web-file:1/Shared.capy", b"") };
        let file2 = PickedFile { bytes: Arc::clone(&file1.bytes), held: Some(held2.weak()), ..PickedFile::new("web-file:1/Shared.capy", b"") };
        let file3 = PickedFile { bytes: Arc::clone(&file1.bytes), held: Some(held3.weak()), ..PickedFile::new("web-file:1/Shared.capy", b"") };
        let make = |f: PickedFile| {
            let c = ctk_headless::HeadlessServices::default();
            c.answer(FileChoice::Selected(vec![FileHandle::new(f)]));
            Fixture::with_photo_decoder(None, Arc::new(c), layer_host::photo_reader::local)
        };
        let (mut owner1, mut owner2, mut owner3) = (make(file1.clone()), make(file2.clone()), make(file3));
        let layers1 = edit(&mut owner1);
        edit(&mut owner2);
        let layers2 = edit(&mut owner2);
        edit(&mut owner3);

        owner1.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        turn_until(&mut owner1, "first enters turn", |_| !held1.lock().unwrap().is_empty());
        owner2.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        owner3.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        turn_until(&mut owner2, "second running", |o| o.session().document_busy());
        turn_until(&mut owner3, "third running", |o| save_progress(o).is_some());
        for _ in 0..8 { owner2.turn(); owner3.turn(); std::thread::sleep(std::time::Duration::from_millis(5)); }
        assert!(held2.lock().unwrap().is_empty() && held3.lock().unwrap().is_empty());

        owner3.send(OwnerMsg::CancelRequest(save_progress(&owner3).unwrap().job));
        settle(&mut owner3, "cancelled wait settles", |o| !o.state().document_file.busy);
        assert!(held3.lock().unwrap().is_empty() && held2.lock().unwrap().is_empty());
        assert_eq!((owner3.state().document_file.status, owner3.session().destination_doubt()), (layer_ui::SaveStatus::Unsaved, None));

        (held1.lock().unwrap().remove(0))(Ok(()));
        settle(&mut owner1, "first finishes", |o| !o.state().document_file.busy);
        assert_eq!((owner1.state().document_file.status, file1.layers()), (layer_ui::SaveStatus::CleanSaved, layers1));

        turn_until(&mut owner2, "second enters turn", |_| !held2.lock().unwrap().is_empty());
        (held2.lock().unwrap().remove(0))(Ok(()));
        settle(&mut owner2, "second finishes", |o| !o.state().document_file.busy);
        assert_eq!((owner2.state().document_file.status, file2.layers()), (layer_ui::SaveStatus::CleanSaved, layers2));
    }

    #[test]
    fn export_over_own_file_by_another_address_marks_unsaved_without_replace_right() {
        let dir = std::env::temp_dir().join(format!("capy-export-alias-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let own_path = dir.join("Orig.capy");
        std::fs::write(&own_path, ORCA).unwrap();

        let chooser = ctk_headless::HeadlessServices::default();
        chooser.answer(FileChoice::Selected(vec![FileHandle::local(&own_path)]));
        let mut owner = Fixture::with_photo_decoder(None, Arc::new(chooser), layer_host::photo_reader::local);
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        settle(&mut owner, "local opens", |o| o.state().document_file.location.is_some() && !o.state().document_file.busy);

        let renderer = layer_render_wgpu::WgpuRasterizer::new_native_headless(owner.session().engine().document().composition().color).unwrap();
        let gpu = renderer.snapshot_gpu();
        let capture = owner.session().engine().capture_artwork(0).unwrap();
        let mut staged = layer_host::export::stage_capture(&gpu, capture, &ExportRecipe::web_share(), "Side.png", CaptureControl::default()).unwrap();
        assert!(staged.path().is_some(), "native export stages to a file, not bytes in memory");
        assert!(staged.as_bytes_mut().is_err());

        let run_export = |owner: &mut Fixture, target: SaveTarget| {
            owner.dispatch(UiAction::Invoke { command: CommandId::ExportDocument });
            turn_until(owner, "export dialog opens", |o| o.session().export_dialog().is_some());
            let req = owner.session().export_dialog().unwrap().id;
            let id = RequestId { tab: owner.runtime().drawing_tabs.selected(), drawing: owner.session().engine().document().owner, request: req };
            let source = owner.session().capture_project_export(req).unwrap();
            let own = owner.runtime().requests.own_file_check(id.tab, owner.session());
            let loc = owner.session().localization().clone();
            let yielder = owner.runtime().requests.worker.turn_yielder();
            let result = pollster::block_on(write_export(gpu.clone(), ExportOrder { source, barrier: None, recipe: ExportRecipe::web_share(), remember: None, psd_report: None }, (target, own, LocalFiles::default()), CaptureControl::default(), None, loc, (None, None, yielder)));
            owner.app_mut().rt.requests.running.insert(id, CaptureControl::default());
            owner.send(OwnerMsg::HostCompleted(HostCompletion { id, result }));
            settle(owner, "export finishes", |o| !o.state().document_file.busy);
        };

        let side_path = dir.join("Side.png");
        run_export(&mut owner, SaveTarget::Path(side_path.clone()));
        assert!(std::fs::read(&side_path).unwrap().starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!(owner.state().document_file.status, layer_ui::SaveStatus::CleanSaved);

        let alias = AliasLocalFile { uri: "content://alias/Export.png".into(), name: "Export.png".into(), path: own_path.clone() };
        run_export(&mut owner, SaveTarget::Handle(FileHandle::new(alias)));
        let exported = std::fs::read(&own_path).unwrap();
        assert!(exported.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!((owner.state().document_file.status, owner.state().document_file.modified), (layer_ui::SaveStatus::Doubt, true));
        assert!(owner.session().known_destination_fingerprints().is_empty());

        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        settle(&mut owner, "plain save writes beside", |o| !o.state().document_file.busy);
        assert_eq!(std::fs::read(&own_path).unwrap(), exported);
        assert_eq!(owner.state().document_file.status, layer_ui::SaveStatus::CleanSaved);
        assert_ne!(owner.state().document_file.location.as_ref().and_then(|l| l.local_path()), Some(own_path));
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn self_writing_picker_cancelled_still_looks_at_own_file() {
        use_temporary_storage();
        let dir = std::env::temp_dir().join(format!("capy-cancel-selfwrite-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let own_path = dir.join("Orca.capy");
        std::fs::write(&own_path, ORCA).unwrap();

        let chooser = ctk_headless::HeadlessServices::default();
        chooser.set_capabilities(ctk_runtime::services::ServiceCapabilities { save_picker_empties_file: true, ..Default::default() });
        chooser.answer(FileChoice::Selected(vec![FileHandle::local(&own_path)]));
        let mut owner = Fixture::with_photo_decoder(None, Arc::new(chooser.clone()), layer_host::photo_reader::local);
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        settle(&mut owner, "local opens", |o| o.state().document_file.location.is_some() && !o.state().document_file.busy);

        edit(&mut owner);
        std::fs::write(&own_path, b"").unwrap();
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        settle(&mut owner, "cancelled self-writing save settles", |o| chooser.chooser_requests().len() == 2 && !o.state().document_file.busy);
        assert_eq!((owner.state().document_file.status, owner.state().document_file.modified, owner.host_error()), (layer_ui::SaveStatus::Doubt, true, None));
        assert!(owner.session().known_destination_fingerprints().is_empty());
        owner.dispatch(UiAction::Invoke { command: CommandId::Undo });
        settle(&mut owner, "undo settles", |o| !o.session().engine().can_undo());
        assert_eq!((owner.state().document_file.status, owner.state().document_file.modified), (layer_ui::SaveStatus::Doubt, true));
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn download_save_as_leaves_unsaved_dot_without_binding_or_doubt() {
        let chooser = ctk_headless::HeadlessServices::default();
        chooser.set_capabilities(ctk_runtime::services::ServiceCapabilities { saves_download: true, ..Default::default() });
        let mut owner = Fixture::with_photo_decoder(None, Arc::new(chooser.clone()), layer_host::photo_reader::local);
        let layers = edit(&mut owner);

        for command in [CommandId::SaveDocument, CommandId::SaveDocumentAs] {
            let download = PickedFile { current_err: Arc::new(Mutex::new(Some(ServiceError::Unsupported))), ..PickedFile::new("download:Drawing.capy", b"") };
            chooser.answer(FileChoice::Selected(vec![FileHandle::new(download.clone())]));
            owner.dispatch(UiAction::Invoke { command });
            settle(&mut owner, "download settles", |o| !o.state().document_file.busy);
            assert_eq!(download.layers(), layers);
            assert_eq!((owner.state().document_file.status, owner.state().document_file.modified, owner.state().document_file.location.as_ref(), owner.session().destination_doubt(), owner.host_error()),
                (layer_ui::SaveStatus::Unsaved, true, None, None, None));
        }
    }

    fn edit_during_save(owner: &mut Fixture) -> usize {
        let before = owner.session().engine().document().artwork.occurrences.len();
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        turn_until(owner, "edit applies during save", |o| {
            o.session().engine().document().artwork.occurrences.len() == before + 1
        });
        before + 1
    }

    struct DeferredSaveChooser {
        base: ctk_headless::HeadlessServices,
        pending: Mutex<Vec<Completion<FileChoice>>>,
    }
    impl PlatformServices for DeferredSaveChooser {
        fn system_settings(&self) -> &ctk_runtime::services::SystemSettingsSource { self.base.system_settings() }
        fn choose_files(&self, request: FileChooserRequest, done: Completion<FileChoice>) -> ctk_runtime::services::Pending {
            if matches!(request.mode, FileChooserMode::Save { .. }) {
                self.pending.lock().unwrap().push(done);
                return ctk_runtime::services::Pending::done();
            }
            self.base.choose_files(request, done)
        }
        fn clipboard_kinds(&self, s: ctk_runtime::services::ClipboardSource) -> ctk_runtime::services::DataKinds { self.base.clipboard_kinds(s) }
        fn read_clipboard(&self, s: ctk_runtime::services::ClipboardSource, a: ctk_runtime::services::DataKinds, d: Completion<Option<ctk_runtime::services::DataPayload>>) -> ctk_runtime::services::Pending {
            self.base.read_clipboard(s, a, d)
        }
        fn write_clipboard(&self, s: ctk_runtime::services::ClipboardSource, p: ctk_runtime::services::DataPayload, d: Completion<()>) {
            self.base.write_clipboard(s, p, d)
        }
    }

    #[test]
    fn held_outside_save_allows_paint_undo_and_tab_switch_and_parks_answer() {
        let held1 = HeldCompletions::new();
        let file1 = PickedFile { held: Some(held1.weak()), ..PickedFile::new("web-file:1/Orca.capy", ORCA) };
        let (mut owner, chooser) = opened(&file1);
        owner.report_launch_presented();
        let tab_a = owner.runtime().drawing_tabs.selected();

        let file2 = PickedFile::new("web-file:2/Beta.capy", ORCA);
        chooser.answer(FileChoice::Selected(vec![FileHandle::new(file2)]));
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        settle(&mut owner, "second tab opens", |o| o.runtime().drawing_tabs.order().len() == 2);
        let tab_b = owner.runtime().drawing_tabs.selected();
        assert_ne!(tab_a, tab_b);
        owner.send(OwnerMsg::SelectDrawingTab(tab_a.to_string()));
        settle(&mut owner, "returns to tab A", |o| o.runtime().drawing_tabs.selected() == tab_a);

        let layers1 = edit(&mut owner);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        turn_until(&mut owner, "first save reaches file", |_| !held1.lock().unwrap().is_empty());
        assert!(!owner.state().document_file.busy);
        assert!(owner.session().document_busy());
        assert_eq!(owner.state().document_file.status, layer_ui::SaveStatus::Saving);
        assert!(!owner.session().command(CommandId::SaveDocument).enabled);
        assert!(!owner.session().command(CommandId::SaveDocumentAs).enabled);

        let layers_extra = edit_during_save(&mut owner);
        assert_eq!(layers_extra, layers1 + 1);
        owner.dispatch(UiAction::Invoke { command: CommandId::Undo });
        turn_until(&mut owner, "undo returns to frozen point during save", |o| {
            o.session().engine().document().artwork.occurrences.len() == layers1
        });
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        for _ in 0..8 { owner.turn(); }
        assert_eq!(held1.lock().unwrap().len(), 1);

        (held1.lock().unwrap().remove(0))(Ok(()));
        settle(&mut owner, "first save settles clean", |o| !o.session().document_busy());
        assert_eq!(owner.state().document_file.status, layer_ui::SaveStatus::CleanSaved);
        assert!(!owner.state().document_file.modified);
        assert_eq!(file1.layers(), layers1);

        let held_renamed = HeldCompletions::new();
        let renamed = PickedFile { held: Some(held_renamed.weak()), ..PickedFile::new("web-file:3/Renamed.capy", b"") };
        let layers2 = edit(&mut owner);
        chooser.answer(FileChoice::Selected(vec![FileHandle::new(renamed.clone())]));
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        turn_until(&mut owner, "save as reaches file", |_| !held_renamed.lock().unwrap().is_empty());
        assert!(!owner.state().document_file.busy && owner.session().document_busy());

        let layers3 = edit_during_save(&mut owner);
        assert_eq!(layers3, layers2 + 1);
        owner.send(OwnerMsg::SelectDrawingTab(tab_b.to_string()));
        turn_until(&mut owner, "switches to tab B while A saves", |o| o.runtime().drawing_tabs.selected() == tab_b);

        (held_renamed.lock().unwrap().remove(0))(Ok(()));
        settle(&mut owner, "parked save settles", |o| {
            !o.runtime().drawing_tabs.session_for(o.session(), tab_a).unwrap().document_busy()
        });
        assert_eq!(owner.runtime().drawing_tabs.selected(), tab_b);
        assert_eq!(renamed.layers(), layers2);
        let parked_a = owner.runtime().drawing_tabs.session_for(owner.session(), tab_a).unwrap();
        assert_eq!(parked_a.save_status(), layer_ui::SaveStatus::Unsaved);
        assert!(parked_a.state().document_file.modified);
        assert_eq!(parked_a.state().document_file.location.as_ref().map(|l| l.name.as_str()), Some("Renamed.capy"));
        let tab_a_snap = owner.runtime().snapshot.document.tabs.iter().find(|t| t.id == tab_a.to_string()).unwrap();
        assert!(tab_a_snap.modified);
        assert_eq!(tab_a_snap.location, "web-file:3/Renamed.capy");

        owner.send(OwnerMsg::SelectDrawingTab(tab_a.to_string()));
        settle(&mut owner, "returns to tab A for error test", |o| o.runtime().drawing_tabs.selected() == tab_a);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        turn_until(&mut owner, "parked error save reaches file", |_| !held_renamed.lock().unwrap().is_empty());
        owner.send(OwnerMsg::SelectDrawingTab(tab_b.to_string()));
        turn_until(&mut owner, "switches to tab B before failure", |o| o.runtime().drawing_tabs.selected() == tab_b);
        (held_renamed.lock().unwrap().remove(0))(Err(ServiceError::Failed("Disk full".into())));
        settle(&mut owner, "parked failure settles", |o| {
            !o.runtime().drawing_tabs.session_for(o.session(), tab_a).unwrap().document_busy()
        });
        assert!(owner.runtime().snapshot.host.notice.as_ref().is_some_and(|n| n.text.contains("Disk full")));
    }

    #[test]
    fn properties_during_frozen_save_survives_save_completion() {
        use_temporary_storage();
        let file = PickedFile::new("web-file:1/Orca.capy", ORCA);
        let chooser = Arc::new(DeferredSaveChooser { base: ctk_headless::HeadlessServices::default(), pending: Mutex::default() });
        chooser.base.answer(FileChoice::Selected(vec![FileHandle::new(file.clone())]));
        let mut owner = Fixture::with_photo_decoder(None, Arc::clone(&chooser) as Arc<dyn PlatformServices>, layer_host::photo_reader::local);
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        settle(&mut owner, "file opens", |o| o.state().document_file.location.is_some());
        let layers = edit(&mut owner);

        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        turn_until(&mut owner, "save picker opens", |_| !chooser.pending.lock().unwrap().is_empty());
        assert!(!owner.state().document_file.busy && owner.session().document_busy());

        owner.dispatch(UiAction::Invoke { command: CommandId::DocumentProperties });
        turn_until(&mut owner, "properties opens during save", |o| o.session().document_properties().is_some());
        assert!(owner.state().document_file.busy);
        assert_eq!(owner.state().document_file.status, layer_ui::SaveStatus::Saving);

        let copy = PickedFile::new("web-file:2/Copy.capy", b"");
        let reply = chooser.pending.lock().unwrap().remove(0);
        reply(Ok(FileChoice::Selected(vec![FileHandle::new(copy.clone())])));
        turn_until(&mut owner, "save answers while properties stays", |o| {
            o.state().document_file.status == layer_ui::SaveStatus::CleanSaved
        });
        assert_eq!(copy.layers(), layers);
        let props_id = owner.session().document_properties().expect("properties survives save completion").id;
        assert!(owner.state().document_file.busy);

        owner.dispatch(UiAction::RespondDocumentProperties { id: props_id, appearance: false });
        settle(&mut owner, "properties closes cleanly", |o| o.session().document_properties().is_none());
    }

    #[test]
    fn save_as_refuses_export_until_answer() {
        let file = PickedFile::new("web-file:1/Orca.capy", ORCA);
        let (mut owner, chooser) = opened(&file);
        let layers = edit(&mut owner);

        let held = HeldCompletions::new();
        let other = PickedFile { held: Some(held.weak()), ..PickedFile::new("web-file:2/Other.capy", b"") };
        chooser.answer(FileChoice::Selected(vec![FileHandle::new(other.clone())]));
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        turn_until(&mut owner, "save as reaches file", |_| !held.lock().unwrap().is_empty());
        assert!(!owner.state().document_file.busy && owner.session().document_busy());
        assert!(!owner.session().command(CommandId::ExportDocument).enabled);

        owner.dispatch(UiAction::Invoke { command: CommandId::ExportDocument });
        for _ in 0..8 { owner.turn(); }
        assert!(owner.session().export_dialog().is_none());
        assert!(!owner.state().requests.iter().any(|r| matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::Export { .. } })));

        (held.lock().unwrap().remove(0))(Ok(()));
        settle(&mut owner, "save as settles", |o| !o.session().document_busy());
        assert_eq!(other.layers(), layers);
        assert!(owner.session().command(CommandId::ExportDocument).enabled);
    }

    #[test]
    fn ask_dialog_fallback_after_edits_writes_first_frozen_picture() {
        use_temporary_storage();
        let file = PickedFile::new("web-file:1/Orca.capy", ORCA);
        let chooser = Arc::new(DeferredSaveChooser { base: ctk_headless::HeadlessServices::default(), pending: Mutex::default() });
        chooser.base.answer(FileChoice::Selected(vec![FileHandle::new(file.clone())]));
        let mut owner = Fixture::with_photo_decoder(None, Arc::clone(&chooser) as Arc<dyn PlatformServices>, layer_host::photo_reader::local);
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        settle(&mut owner, "file opens", |o| o.state().document_file.location.is_some());

        *file.access.lock().unwrap() = Err(ServiceError::Denied);
        let layers1 = edit(&mut owner);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        turn_until(&mut owner, "fallback picker opens", |_| !chooser.pending.lock().unwrap().is_empty());
        assert!(!owner.state().document_file.busy && owner.session().document_busy());

        let layers2 = edit_during_save(&mut owner);
        assert_eq!(layers2, layers1 + 1);

        let fallback = PickedFile::new("web-file:2/Fallback.capy", b"");
        let reply = chooser.pending.lock().unwrap().remove(0);
        reply(Ok(FileChoice::Selected(vec![FileHandle::new(fallback.clone())])));
        settle(&mut owner, "fallback save settles", |o| !o.session().document_busy());

        assert_eq!(fallback.layers(), layers1);
        assert_eq!(owner.state().document_file.status, layer_ui::SaveStatus::Unsaved);
        assert!(owner.state().document_file.modified);
        assert_eq!(owner.state().document_file.location.as_ref().map(|l| l.name.as_str()), Some("Fallback.capy"));

        owner.dispatch(UiAction::Invoke { command: CommandId::Undo });
        settle(&mut owner, "undo returns to first frozen picture", |o| o.state().document_file.status == layer_ui::SaveStatus::CleanSaved);
    }

    #[test]
    fn converted_copy_opens_unsaved() {
        let chooser = ctk_headless::HeadlessServices::default();
        let mut owner = Fixture::with_photo_decoder(None, Arc::new(chooser), layer_host::photo_reader::local);
        edit(&mut owner);
        let source_tab = owner.runtime().drawing_tabs.selected();
        owner.app_mut().rt.session.dispatch(UiAction::Invoke { command: CommandId::ConvertColorSpace }).unwrap();
        let req = owner.session().state().requests.iter().find(|r| {
            matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::ChangeColor { .. } })
        }).unwrap().id;
        let mut workflow = layer_ui::ColorWorkflow::begin(owner.session(), req).unwrap();
        let change = layer_color::DocumentColorChange::Convert { space: layer_core::color::RgbSpace::DisplayP3, options: Default::default() };
        let _ = workflow.select(Some(change), true).unwrap();
        let mut copy = workflow.original.clone();
        copy.artwork.id = layer_core::PortableId::random();
        workflow.candidate = Some(copy);
        workflow.comparison_completed().unwrap();
        let id = RequestId { tab: source_tab, drawing: owner.session().engine().document().owner, request: req };
        let rt = &mut owner.app_mut().rt;
        let device = rt.requests.memory_budget.register_device(Default::default());
        rt.requests.colors.insert(id, color::ColorEdit {
            workflow: Box::new(workflow),
            device,
            job: None,
            adoption: None,
        });
        rt.requests.apply_color(id, &mut rt.session).unwrap();
        settle(&mut owner, "converted copy opens", |o| {
            o.runtime().drawing_tabs.order().len() == 2 && o.runtime().drawing_tabs.selected() != source_tab
        });
        assert_eq!(owner.state().document_file.status, layer_ui::SaveStatus::Unsaved);
        assert!(owner.state().document_file.modified);
        assert!(owner.state().document_file.location.is_none());
    }

    #[test]
    fn frozen_save_shows_nonmodal_cancel_notice_and_defers_to_foreground_progress() {
        let held = HeldCompletions::new();
        let file = PickedFile { held: Some(held.weak()), ..PickedFile::new("web-file:1/Orca.capy", ORCA) };
        let (mut owner, chooser) = opened(&file);
        edit(&mut owner);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        turn_until(&mut owner, "save reaches held write", |_| !held.lock().unwrap().is_empty());
        assert!(owner.runtime().snapshot.progress.is_none(), "frozen save stays out of snapshot.progress");
        let saving = owner.runtime().snapshot.save_progress.clone().expect("frozen save publishes save_progress");
        assert!(saving.cancellable);
        let expected_title = DocumentRequest::Save { location: None, name: String::new(), save_as: false }.progress_title(owner.session().localization());
        assert_eq!(saving.title, expected_title);

        owner.hold_lane(FILE_REQUESTS, true);
        chooser.answer(FileChoice::Selected(vec![FileHandle::new(PickedFile::new("web-file:2/Other.capy", ORCA))]));
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        turn_until(&mut owner, "foreground open tracked on same tab", |o| o.runtime().snapshot.progress.is_some());
        let opening = owner.runtime().snapshot.progress.clone().expect("foreground request wins snapshot.progress");
        assert_ne!(opening.job, saving.job);
        assert_eq!(owner.runtime().snapshot.save_progress.as_ref().map(|p| p.job), Some(saving.job));

        owner.send(OwnerMsg::CancelRequest(saving.job));
        owner.turn();
        (held.lock().unwrap().remove(0))(Err(ServiceError::Failed("cancelled".into())));
        turn_until(&mut owner, "cancelled save settles while foreground open stays", |o| {
            o.runtime().requests.saves.is_empty() && o.runtime().snapshot.save_progress.is_none()
        });
        assert_eq!(owner.runtime().snapshot.progress.as_ref().map(|p| p.job), Some(opening.job));
        assert!(owner.state().document_file.modified);

        owner.send(OwnerMsg::CancelRequest(opening.job));
        owner.hold_lane(FILE_REQUESTS, false);
        settle(&mut owner, "foreground open settles", |o| o.runtime().snapshot.progress.is_none());
        assert!(owner.state().document_file.modified);
    }

    fn untagged_gif_bytes() -> Vec<u8> {
        let mut gif = b"GIF89a\x01\x00\x01\x00\x91\x00\x00".to_vec();
        gif.extend_from_slice(&[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255]);
        gif.extend_from_slice(&[0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 0x01, 0, 0x3B]);
        gif
    }

    fn opened_with_photos(file: &PickedFile) -> (Fixture, ctk_headless::HeadlessServices) {
        let (mut owner, chooser) = opened(file);
        owner.dispatch(UiAction::Preferences {
            action: layer_ui::PreferenceAction::Edit {
                id: layer_ui::PreferenceId::MissingProfile,
                value: layer_ui::PreferenceValue::Choice(1),
            },
        });
        settle(&mut owner, "ask policy applied", |o| o.state().settings.photo_open.missing_profile == layer_ui::MissingProfilePolicy::Ask);
        (owner, chooser)
    }

    #[test]
    fn choose_file_then_photo_interpret_shows_in_arrival_order_and_clears_on_retire() {
        let file = PickedFile::new("web-file:1/Orca.capy", ORCA);
        let (mut owner, chooser) = opened_with_photos(&file);
        picker_empties_file(&chooser, true);
        chooser.set_user_activation(false);
        let layers = edit(&mut owner);

        let photo = PickedFile::new("web-file:2/photo.gif", &untagged_gif_bytes());
        let copy = PickedFile::new("web-file:3/Copy.capy", b"previous");
        owner.hold_lane(FILE_REQUESTS, true);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        turn_until(&mut owner, "save starts staging", |o| o.runtime().requests.busy());
        chooser.answer(FileChoice::Selected(vec![FileHandle::new(photo.clone())]));
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        turn_until(&mut owner, "open queued behind save", |o| o.runtime().requests.opening == 1);
        owner.hold_lane(FILE_REQUESTS, false);

        turn_until(&mut owner, "both save and open park prompts", |o| o.runtime().requests.parked.len() == 2);
        let Some(layer_ui::ImportPromptView::ChooseFile { id: save_prompt_id, name, .. }) = owner.session().import_prompt() else {
            panic!("first-arriving ChooseFile prompt must not be overwritten: {:?}", owner.session().import_prompt());
        };
        assert_eq!(name, "Orca.capy");

        chooser.answer(FileChoice::Selected(vec![FileHandle::new(copy.clone())]));
        owner.dispatch(UiAction::ImportPrompt { id: save_prompt_id, action: layer_ui::ImportPromptAction::Use });
        turn_until(&mut owner, "interpret prompt promoted after save prompt answered", |o| {
            matches!(o.session().import_prompt(), Some(layer_ui::ImportPromptView::Interpret { .. }))
        });
        let Some(layer_ui::ImportPromptView::Interpret { id: open_prompt_id, .. }) = owner.session().import_prompt() else {
            unreachable!();
        };
        assert_ne!(open_prompt_id, save_prompt_id);
        owner.dispatch(UiAction::ImportPrompt { id: open_prompt_id, action: layer_ui::ImportPromptAction::Use });
        settle(&mut owner, "photo opens and save settles", |o| {
            o.runtime().drawing_tabs.order().len() == 2 && o.runtime().requests.parked.is_empty() && !o.runtime().requests.busy()
        });
        assert_eq!(copy.layers(), layers);

        chooser.answer(FileChoice::Selected(vec![FileHandle::new(photo.clone())]));
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        turn_until(&mut owner, "prompt shown before retire", |o| o.session().import_prompt().is_some());
        let retired_id = owner.session().import_prompt().unwrap().id();
        let change = owner.app_mut().rt.session.complete_document_request(retired_id, Ok(false)).unwrap();
        owner.app_mut().rt.publish_snapshot(change, super::super::SnapshotSource::Action);
        turn_until(&mut owner, "retiring request clears its prompt", |o| {
            o.session().import_prompt().is_none() && o.runtime().requests.parked.is_empty()
        });

        chooser.answer(FileChoice::Selected(vec![FileHandle::new(photo)]));
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        turn_until(&mut owner, "prompt shown before tab close", |o| o.session().import_prompt().is_some());
        let tab = owner.runtime().drawing_tabs.selected();
        owner.app_mut().rt.requests.forget_tab(tab);
        assert!(owner.runtime().requests.parked.is_empty(), "closing a tab drops its parked prompts");
    }

    #[test]
    fn photo_interpret_then_choose_file_shows_in_arrival_order_even_against_request_id() {
        let file = PickedFile { access: Arc::new(Mutex::new(Err(ServiceError::Denied))), ..PickedFile::new("web-file:1/Orca.capy", ORCA) };
        let (mut owner, chooser) = opened_with_photos(&file);
        picker_empties_file(&chooser, true);
        chooser.set_user_activation(false);
        let layers = edit(&mut owner);

        let photo = PickedFile::new("web-file:2/photo.gif", &untagged_gif_bytes());
        let copy = PickedFile::new("web-file:3/Copy.capy", b"previous");
        owner.hold_lane(FILE_REQUESTS, true);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        turn_until(&mut owner, "save queued first with lower request id", |o| o.runtime().requests.busy());
        chooser.answer(FileChoice::Selected(vec![FileHandle::new(photo)]));
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        turn_until(&mut owner, "open queued second with higher request id", |o| o.runtime().requests.opening == 1);
        owner.hold_lane(FILE_REQUESTS, false);

        turn_until(&mut owner, "both prompts park with interpret arriving first", |o| o.runtime().requests.parked.len() == 2);
        let (first_id, second_id) = (owner.runtime().requests.parked[0].0.request, owner.runtime().requests.parked[1].0.request);
        assert!(first_id > second_id, "interpret arrived first despite having the higher request id ({first_id} > {second_id})");
        let Some(layer_ui::ImportPromptView::Interpret { id: open_prompt_id, .. }) = owner.session().import_prompt() else {
            panic!("first-arriving Interpret prompt must be shown: {:?}", owner.session().import_prompt());
        };
        assert_eq!(open_prompt_id, first_id);

        owner.dispatch(UiAction::ImportPrompt { id: open_prompt_id, action: layer_ui::ImportPromptAction::Cancel });
        turn_until(&mut owner, "choose file promoted after interpret cancelled", |o| {
            matches!(o.session().import_prompt(), Some(layer_ui::ImportPromptView::ChooseFile { .. }))
        });
        let Some(layer_ui::ImportPromptView::ChooseFile { id: save_prompt_id, .. }) = owner.session().import_prompt() else {
            unreachable!();
        };
        assert_eq!(save_prompt_id, second_id);

        chooser.answer(FileChoice::Selected(vec![FileHandle::new(copy.clone())]));
        owner.dispatch(UiAction::ImportPrompt { id: save_prompt_id, action: layer_ui::ImportPromptAction::Use });
        settle(&mut owner, "promoted save finishes cleanly", |o| !o.session().document_busy() && o.runtime().requests.parked.is_empty());
        assert_eq!(copy.layers(), layers);
        assert_eq!(owner.state().document_file.status, layer_ui::SaveStatus::CleanSaved);
    }

    #[test]
    fn third_request_completing_before_dispatch_keeps_answered_prompt_and_promotes_next() {
        let file = PickedFile::new("web-file:1/Orca.capy", ORCA);
        let (mut owner, chooser) = opened_with_photos(&file);
        picker_empties_file(&chooser, true);
        chooser.set_user_activation(false);
        edit(&mut owner);

        let photo = PickedFile::new("web-file:2/photo.gif", &untagged_gif_bytes());
        owner.hold_lane(FILE_REQUESTS, true);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        turn_until(&mut owner, "save starts staging", |o| o.runtime().requests.busy());
        chooser.answer(FileChoice::Selected(vec![FileHandle::new(photo)]));
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        turn_until(&mut owner, "open queued behind save", |o| o.runtime().requests.opening == 1);
        owner.hold_lane(FILE_REQUESTS, false);

        turn_until(&mut owner, "both prompts park", |o| o.runtime().requests.parked.len() == 2);
        let Some(layer_ui::ImportPromptView::ChooseFile { id: save_prompt_id, .. }) = owner.session().import_prompt() else {
            panic!("expected ChooseFile first: {:?}", owner.session().import_prompt());
        };
        let open_prompt_id = owner.runtime().requests.parked[1].0.request;

        owner.hold_lane(FILE_REQUESTS, true);
        owner.dispatch(UiAction::Invoke { command: CommandId::Website });
        turn_until(&mut owner, "third request running", |o| {
            o.session().state().requests.iter().any(|r| matches!(r.kind, HostRequestKind::OpenLink { .. }))
        });
        let link_req = owner.session().state().requests.iter().find(|r| matches!(r.kind, HostRequestKind::OpenLink { .. })).unwrap().id;
        let tab = owner.runtime().drawing_tabs.selected();
        let drawing = owner.session().engine().document().owner;
        let link_id = RequestId { tab, drawing, request: link_req };

        let answer_change = owner.app_mut().rt.session.dispatch(UiAction::ImportPrompt {
            id: save_prompt_id,
            action: layer_ui::ImportPromptAction::Cancel,
        }).unwrap();
        let rt = &mut owner.app_mut().rt;
        let done = rt.requests.complete(&mut rt.drawing_tabs, &mut rt.session, HostCompletion {
            id: link_id,
            result: ResultKind::Action(Ok(())),
        }).unwrap();
        let merged = done.change.map_or(answer_change, |c| answer_change.merged(c));
        rt.publish_snapshot(merged, super::super::SnapshotSource::Action);
        owner.hold_lane(FILE_REQUESTS, false);

        let Some(layer_ui::ImportPromptView::Interpret { id: shown_id, .. }) = owner.session().import_prompt() else {
            panic!("answered first prompt must count and promote second prompt: {:?}", owner.session().import_prompt());
        };
        assert_eq!(shown_id, open_prompt_id);
        assert_eq!(owner.runtime().requests.parked.len(), 1);
    }

    const RECOVERY_LANE: &str = "capy-recovery";

    enum ProtectFault { Refuse, Panic }

    struct WrapRecovery { inner: Box<dyn layer_host::recovery::RecoverySession>, fault: ProtectFault }

    impl layer_host::recovery::RecoverySession for WrapRecovery {
        fn stores(&self) -> &layer_host::session_stores::SessionStores { self.inner.stores() }
        fn next(&self, live: &[&str]) -> layer_ui::session_recovery::RecoveryStep { self.inner.next(live) }
        fn begin<'a>(&'a mut self, k: &'a str) -> layer_host::recovery::Pending<'a, Result<layer_ui::session_recovery::RestoreTicket, String>> { self.inner.begin(k) }
        fn restore<'a>(&'a mut self, t: &'a layer_ui::session_recovery::RestoreTicket) -> layer_host::recovery::Pending<'a, Result<Option<layer_host::recovery::Restored>, layer_core::package::session_store::Refusal>> { self.inner.restore(t) }
        fn copy<'a>(&'a mut self, k: &'a str) -> layer_host::recovery::Pending<'a, Result<Box<layer_ui::SessionRestore>, String>> { self.inner.copy(k) }
        fn end<'a>(&'a mut self, t: &'a layer_ui::session_recovery::RestoreTicket, r: Result<u64, layer_core::package::session_store::Refusal>) -> layer_host::recovery::Pending<'a, Result<(), String>> { self.inner.end(t, r) }
        fn end_unsaved<'a>(&'a mut self, t: &'a layer_ui::session_recovery::RestoreTicket) -> layer_host::recovery::Pending<'a, Result<(), String>> { self.inner.end_unsaved(t) }
        fn choose<'a>(&'a mut self, k: &'a str, c: layer_ui::session_recovery::RestoreChoice) -> layer_host::recovery::Pending<'a, Result<(), String>> { self.inner.choose(k, c) }
        fn checkpoint<'a>(&'a mut self, live: Vec<layer_ui::session_recovery::SessionDrawing>, active: u64, clean: bool, captures: Vec<layer_host::recovery::Capture>) -> layer_host::recovery::Pending<'a, Result<(), String>> { self.inner.checkpoint(live, active, clean, captures) }
        fn protect(&mut self, _: layer_host::session_stores::SaveHold, _: DoubtTarget, _: DestinationFingerprint, _: layer_host::recovery::Capture) -> layer_host::recovery::Pending<'_, Result<Option<layer_host::session_stores::SaveProof>, String>> {
            match self.fault {
                ProtectFault::Refuse => Box::pin(std::future::ready(Err("disk full".into()))),
                ProtectFault::Panic => panic!("simulated protect panic"),
            }
        }
        fn close<'a>(&'a mut self, k: &'a str) -> layer_host::recovery::Pending<'a, Result<(), String>> { self.inner.close(k) }
        fn settle<'a>(&'a mut self, k: Option<&'a str>) -> layer_host::recovery::Pending<'a, Result<Option<String>, String>> { self.inner.settle(k) }
        fn reopen<'a>(&'a mut self, q: layer_host::recovery::ReopenQuery) -> layer_host::recovery::Pending<'a, Option<layer_host::recovery::Reopened>> { self.inner.reopen(q) }
        fn discard_set_aside<'a>(&'a self, p: &'a Path) -> layer_host::recovery::Pending<'a, Result<(), String>> { self.inner.discard_set_aside(p) }
        fn set_put_away_cutoff(&mut self, cutoff: u64) { self.inner.set_put_away_cutoff(cutoff); }
        fn set_sweep_yield(&mut self, pending: Arc<std::sync::atomic::AtomicUsize>) { self.inner.set_sweep_yield(pending); }
        fn take_warnings(&mut self) -> Vec<String> { self.inner.take_warnings() }
    }

    fn temp_roots(label: &str) -> (PathBuf, layer_host::StorageRoots) {
        let dir = std::env::temp_dir().join(format!("capy-p3-{label}-{}", layer_core::PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let roots = layer_host::StorageRoots::within(&dir);
        let _ = layer_core::temp_files::set_directory(roots.temp.clone());
        (dir, roots)
    }

    fn start_recovery_owner(roots: &layer_host::StorageRoots, chooser: &ctk_headless::HeadlessServices) -> Fixture {
        let mut owner = Fixture::released_detached_outside(Platform::Gtk, roots.clone(), Arc::new(chooser.clone()));
        turn_until(&mut owner, "recovery ready", |o| {
            !o.runtime().session.workspace_read_only()
                && o.runtime().recovery.as_ref().is_some_and(|r| r.is_ready() && r.is_idle())
        });
        owner
    }

    fn opened_with_recovery(label: &str, file: &PickedFile) -> (PathBuf, layer_host::StorageRoots, Fixture, ctk_headless::HeadlessServices) {
        let (dir, roots) = temp_roots(label);
        let chooser = ctk_headless::HeadlessServices::default();
        chooser.answer(FileChoice::Selected(vec![FileHandle::new(file.clone())]));
        let mut owner = start_recovery_owner(&roots, &chooser);
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        let uri = file.uri.clone();
        settle(&mut owner, "drawing opens with recovery", move |o| {
            o.state().document_file.location.as_ref().is_some_and(|l| l.uri == uri)
                && o.runtime().recovery.as_ref().is_some_and(|r| r.is_idle())
        });
        (dir, roots, owner, chooser)
    }

    fn install_protect_fault(owner: &Fixture, fault: ProtectFault) {
        let rec = owner.runtime().recovery.as_ref().unwrap();
        let inner = rec.take_window().unwrap();
        rec.replace_window(Box::new(WrapRecovery { inner, fault }));
    }

    fn unprotected_text(owner: &Fixture) -> String {
        owner.session().localization().text(layer_ui::MessageId::DOCUMENTS_SAVE_UNPROTECTED).to_string()
    }

    fn active_save_job(owner: &Fixture) -> Option<u64> {
        owner.runtime().requests.progress.iter()
            .find(|(id, _)| owner.runtime().requests.saves.contains_key(id))
            .map(|(_, p)| p.job)
    }

    #[test]
    fn no_proof_no_picker() {
        let file = PickedFile::new("web-file:1/Orca.capy", ORCA);
        let (dir, _, mut owner, chooser) = opened_with_recovery("no-proof-no-picker", &file);
        picker_empties_file(&chooser, true);
        let expected_err = unprotected_text(&owner);
        let layers = edit(&mut owner);

        owner.hold_lane(RECOVERY_LANE, true);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        turn_until(&mut owner, "save waits for protection before picker", |o| {
            o.runtime().requests.saves.values().any(|s| s.ask.as_ref().is_some_and(|a| a.sent))
        });
        assert_eq!(chooser.chooser_requests().len(), 1, "picker must not open before protection answers");
        let job = active_save_job(&owner).unwrap();
        owner.send(OwnerMsg::CancelRequest(job));
        settle(&mut owner, "cancelled save ends without opening picker", |o| o.runtime().requests.saves.is_empty());
        assert_eq!(chooser.chooser_requests().len(), 1, "cancelled protection must not open picker");
        owner.hold_lane(RECOVERY_LANE, false);
        turn_until(&mut owner, "recovery finishes cancelled job", |o| o.runtime().recovery.as_ref().is_some_and(|r| r.is_idle()));

        install_protect_fault(&owner, ProtectFault::Refuse);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        settle(&mut owner, "plain save over handle refused", |o| o.runtime().requests.saves.is_empty());
        assert_eq!(owner.host_error().as_deref(), Some(expected_err.as_str()));
        assert_eq!(chooser.chooser_requests().len(), 1, "plain save refusal opens no picker");
        assert_eq!(file.contents(), ORCA);

        let existing = PickedFile::new("web-file:2/Existing.capy", b"existing artwork");
        chooser.answer(FileChoice::Selected(vec![FileHandle::new(existing.clone())]));
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        settle(&mut owner, "save as over non-empty existing refused", |o| o.runtime().requests.saves.is_empty());
        assert_eq!(existing.contents(), b"existing artwork");
        assert_eq!(owner.host_error().as_deref(), Some(expected_err.as_str()));

        let fresh = PickedFile::new("web-file:3/Fresh.capy", b"");
        chooser.answer(FileChoice::Selected(vec![FileHandle::new(fresh.clone())]));
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        settle(&mut owner, "save as to emptied/new file writes", |o| o.runtime().requests.saves.is_empty());
        assert_eq!(fresh.layers(), layers);
        assert_eq!(file.contents(), ORCA);
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refused_storage_leaves_the_file_and_creates_a_new_one() {
        let (dir, roots) = temp_roots("refused-storage");
        let orig_path = dir.join("Art.capy");
        let existing_path = dir.join("Other.capy");
        let new_path = dir.join("BrandNew.capy");
        let zero_path = dir.join("Empty.capy");
        std::fs::write(&orig_path, ORCA).unwrap();
        std::fs::write(&existing_path, b"keep-other").unwrap();
        std::fs::write(&zero_path, b"").unwrap();

        let chooser = ctk_headless::HeadlessServices::default();
        chooser.answer(FileChoice::Selected(vec![FileHandle::local(orig_path.clone())]));
        let mut owner = start_recovery_owner(&roots, &chooser);
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        settle(&mut owner, "local file opens", |o| {
            o.state().document_file.location.as_ref().is_some_and(|l| l.name == "Art.capy")
                && o.runtime().recovery.as_ref().is_some_and(|r| r.is_idle())
        });
        let expected_err = unprotected_text(&owner);
        install_protect_fault(&owner, ProtectFault::Refuse);
        let layers = edit(&mut owner);

        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        settle(&mut owner, "plain save refused", |o| o.runtime().requests.saves.is_empty());
        assert_eq!(owner.host_error().as_deref(), Some(expected_err.as_str()));
        assert_eq!(std::fs::read(&orig_path).unwrap(), ORCA);

        chooser.answer(FileChoice::Selected(vec![FileHandle::local(existing_path.clone())]));
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        settle(&mut owner, "save as over existing refused", |o| o.runtime().requests.saves.is_empty());
        assert_eq!(std::fs::read(&existing_path).unwrap(), b"keep-other");

        std::fs::write(&orig_path, b"external change").unwrap();
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        settle(&mut owner, "conflict copy beside succeeds without permit", |o| o.runtime().requests.saves.is_empty());
        assert_eq!(std::fs::read(&orig_path).unwrap(), b"external change");
        let conflict_loc = owner.state().document_file.location.clone().unwrap();
        assert_ne!(conflict_loc.name, "Art.capy");
        let conflict_bytes = std::fs::read(conflict_loc.local_path().unwrap()).unwrap();
        let Ok(layer_core::package::codec::OpenOutcome::Candidate { artwork, .. }) =
            layer_core::package::codec::open(layer_core::package::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(conflict_bytes))).unwrap(), Default::default(), &AtomicBool::new(false))
        else { panic!("conflict copy must be a valid package") };
        assert_eq!(artwork.occurrences.len(), layers);

        let layers = edit(&mut owner);
        chooser.answer(FileChoice::Selected(vec![FileHandle::local(new_path.clone())]));
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        settle(&mut owner, "save as to new file succeeds", |o| o.runtime().requests.saves.is_empty());
        assert!(new_path.exists());
        assert_eq!(owner.state().document_file.location.as_ref().unwrap().name, "BrandNew.capy");

        let layers2 = edit(&mut owner);
        assert!(layers2 > layers);
        chooser.answer(FileChoice::Selected(vec![FileHandle::local(zero_path.clone())]));
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs });
        settle(&mut owner, "save as to 0-byte file succeeds", |o| o.runtime().requests.saves.is_empty());
        assert!(!std::fs::read(&zero_path).unwrap().is_empty());
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_storage_writes_as_today() {
        let file = PickedFile::new("web-file:1/Orca.capy", ORCA);
        let (mut owner, _) = opened(&file);
        assert!(owner.runtime().recovery.is_none());
        let layers = edit_and_save(&mut owner);
        assert_eq!(file.layers(), layers);
        drop(owner);

        let (dir_bad, roots_bad) = temp_roots("no-storage-open-fail");
        std::fs::create_dir_all(roots_bad.sessions().parent().unwrap()).unwrap();
        std::fs::write(roots_bad.sessions(), b"not a directory").unwrap();
        let file_bad = PickedFile::new("web-file:2/Orca.capy", ORCA);
        let chooser_bad = ctk_headless::HeadlessServices::default();
        chooser_bad.answer(FileChoice::Selected(vec![FileHandle::new(file_bad.clone())]));
        let mut owner_bad = Fixture::released_detached_outside(Platform::Gtk, roots_bad, Arc::new(chooser_bad));
        turn_until(&mut owner_bad, "unavailable storage finishes opening", |o| {
            !o.runtime().session.workspace_read_only()
                && o.runtime().recovery.as_ref().is_some_and(|r| !r.is_ready() && r.is_idle())
        });
        owner_bad.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        settle(&mut owner_bad, "opens with unavailable storage", |o| {
            o.state().document_file.location.as_ref().is_some_and(|l| l.uri == file_bad.uri)
        });
        let layers = edit_and_save(&mut owner_bad);
        assert_eq!(file_bad.layers(), layers);
        drop(owner_bad);
        let _ = std::fs::remove_dir_all(&dir_bad);

        let file_lost = PickedFile::new("web-file:3/Orca.capy", ORCA);
        let (dir_lost, _, mut owner_lost, _) = opened_with_recovery("no-storage-lost", &file_lost);
        install_protect_fault(&owner_lost, ProtectFault::Panic);
        let layers1 = edit_and_save(&mut owner_lost);
        assert_eq!(file_lost.layers(), layers1);
        assert!(owner_lost.runtime().recovery.as_ref().is_some_and(|r| !r.is_ready()));
        let layers2 = edit_and_save(&mut owner_lost);
        assert_eq!(file_lost.layers(), layers2);
        drop(owner_lost);
        let _ = std::fs::remove_dir_all(&dir_lost);
    }

    fn read_private_copy(owner: &Fixture, tab: u64) -> (usize, layer_ui::SessionDocumentState) {
        let stores = owner.runtime().recovery.as_ref().unwrap().stores().unwrap();
        let binding = stores.bindings().into_iter().find(|(id, _)| *id == tab).unwrap().1;
        let open = pollster::block_on(binding.with_store(async |store| {
            store.load(layer_core::ProjectLimits::default(), &AtomicBool::new(false)).await.map_err(String::from)
        })).unwrap().expect("private copy exists");
        let state: layer_ui::SessionDocumentState = serde_json::from_value(open.metadata.value).unwrap();
        (open.editor.document().artwork.occurrences.len(), state)
    }

    #[test]
    fn a_save_during_a_stroke_or_transform_ends_without_waiting() {
        use ctk_runtime::router::InputTimestamp;
        use layer_render::{SnapshotRequest, SnapshotResult};
        use layer_ui::{ContactPhase, PointerButton};
        let held = HeldCompletions::new();
        let file = PickedFile { held: Some(held.weak()), ..PickedFile::new("web-file:1/Orca.capy", ORCA) };
        let (dir, _, mut owner, _) = opened_with_recovery("stroke-and-transform", &file);
        let tab = owner.runtime().drawing_tabs.selected();
        owner.publish_backing();
        owner.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        let send_pointer = |owner: &mut Fixture, phase: ContactPhase, pos: [f32; 2]| {
            owner.clock.advance_ms(16);
            owner.send(OwnerMsg::Pointer {
                id: 1,
                phase,
                button: PointerButton::Primary,
                position_physical: pos,
                time: InputTimestamp::same(owner.clock.now_ns()),
                dismiss_surfaces: Arc::default(),
            });
            owner.turn();
        };

        let layers_frozen = edit(&mut owner);
        owner.hold_lane(FILE_REQUESTS, true);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        turn_until(&mut owner, "save freezes and queues on file lane", |o| !o.runtime().requests.saves.is_empty() && !o.session().has_pending_document_request());
        send_pointer(&mut owner, ContactPhase::Down, [600.0, 400.0]);
        send_pointer(&mut owner, ContactPhase::Move, [650.0, 440.0]);
        let _ = owner.deliver();
        owner.turn();
        assert!(owner.session().engine().has_active_stroke() && !owner.session().can_capture_session());
        owner.hold_lane(FILE_REQUESTS, false);
        turn_until(&mut owner, "save protects without waiting for pen up", |o| {
            o.runtime().requests.saves.values().any(|s| s.proof.is_some()) && held.lock().unwrap().len() == 1
        });
        assert!(owner.session().engine().has_active_stroke());
        let attempted = owner.runtime().requests.saves.values().find_map(|s| s.proof.as_ref().map(|p| p.file().clone())).unwrap();
        let (copy_layers, copy_state) = read_private_copy(&owner, tab);
        assert!(copy_layers >= layers_frozen);
        assert!(copy_state.unpublished && matches!(&copy_state.doubt, Some(d) if matches!(&d.reason, DoubtReason::Unverified { written } if written.contains(&attempted))));
        (held.lock().unwrap().remove(0))(Ok(()));
        settle(&mut owner, "save completes while stroke stays active", |o| o.runtime().requests.saves.is_empty());
        assert!(owner.session().engine().has_active_stroke());
        assert_eq!(file.layers(), layers_frozen);
        assert!(owner.host_error().is_none());

        send_pointer(&mut owner, ContactPhase::Up, [680.0, 460.0]);
        settle(&mut owner, "active stroke finishes", |o| !o.session().engine().has_active_stroke());

        let answer_bounds = |owner: &mut Fixture| {
            for _ in 0..64 {
                owner.turn();
                owner.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
                owner.answer_snapshots(|req| match req {
                    SnapshotRequest::Bounds(_) => Ok(SnapshotResult::Bounds(layer_core::Rect { min: layer_core::Point { x: 100., y: 80. }, max: layer_core::Point { x: 300., y: 240. } })),
                    SnapshotRequest::TransformPixels(plan) => Ok(SnapshotResult::TransformPixels(plan.output.clone())),
                    other => Err(format!("unexpected {other:?}")),
                });
                if owner.state().layer_tools.tool == layer_ui::LayerCanvasTool::Transform { break; }
            }
            assert_eq!(owner.state().layer_tools.tool, layer_ui::LayerCanvasTool::Transform);
        };

        let layers_frozen2 = edit(&mut owner);
        owner.hold_lane(FILE_REQUESTS, true);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        turn_until(&mut owner, "second save freezes before transform", |o| !o.runtime().requests.saves.is_empty() && !o.session().has_pending_document_request());
        let layers_between = layers_frozen2 + 1;
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        turn_until(&mut owner, "in-between layer applies", |o| o.session().engine().document().artwork.occurrences.len() == layers_between);
        send_pointer(&mut owner, ContactPhase::Down, [600.0, 400.0]);
        send_pointer(&mut owner, ContactPhase::Move, [650.0, 440.0]);
        send_pointer(&mut owner, ContactPhase::Up, [680.0, 460.0]);
        turn_until(&mut owner, "in-between stroke commits", |o| !o.session().engine().has_active_stroke() && !o.session().engine().has_pending_input() && o.session().can_capture_session());
        owner.clock.advance_ms(layer_ui::session_recovery::CHECKPOINT_INTERVAL_MS);
        turn_until(&mut owner, "in-between work checkpoints before transform", |o| {
            o.runtime().recovery.as_ref().is_some_and(|r| r.is_idle() && r.is_current(tab, &o.session().session_stamp()))
        });
        owner.hold_snapshots();
        owner.dispatch(UiAction::Invoke { command: CommandId::ScaleRotate });
        answer_bounds(&mut owner);
        assert!(!owner.session().can_capture_session());
        owner.hold_lane(FILE_REQUESTS, false);
        turn_until(&mut owner, "save protects without waiting for transform", |o| {
            o.runtime().requests.saves.values().any(|s| s.proof.is_some()) && held.lock().unwrap().len() == 1
        });
        assert_eq!(owner.state().layer_tools.tool, layer_ui::LayerCanvasTool::Transform);
        let attempted2 = owner.runtime().requests.saves.values().find_map(|s| s.proof.as_ref().map(|p| p.file().clone())).unwrap();
        let (copy_layers2, copy_state2) = read_private_copy(&owner, tab);
        assert_eq!(copy_layers2, layers_between, "checkpointed work finished in between stays in the private copy");
        assert!(copy_state2.unpublished && matches!(&copy_state2.doubt, Some(d) if matches!(&d.reason, DoubtReason::Unverified { written } if written.contains(&attempted2))));
        (held.lock().unwrap().remove(0))(Ok(()));
        settle(&mut owner, "save finishes while transform stays open", |o| o.runtime().requests.saves.is_empty());
        assert_eq!(owner.state().layer_tools.tool, layer_ui::LayerCanvasTool::Transform);
        assert_eq!(file.layers(), layers_frozen2);
        assert_eq!(owner.state().document_file.status, layer_ui::SaveStatus::Unsaved);
        assert!(owner.host_error().is_none());

        owner.dispatch(UiAction::Invoke { command: CommandId::CancelTransform });
        turn_until(&mut owner, "transform closes", |o| o.state().layer_tools.tool != layer_ui::LayerCanvasTool::Transform);
        owner.clock.advance_ms(layer_ui::session_recovery::CHECKPOINT_INTERVAL_MS);
        turn_until(&mut owner, "post-answer checkpoint settles after transform closes", |o| {
            o.runtime().recovery.as_ref().is_some_and(|r| r.is_idle() && r.is_current(tab, &o.session().session_stamp()))
        });
        let (copy_layers3, copy_state3) = read_private_copy(&owner, tab);
        assert_eq!(copy_layers3, layers_between);
        assert!(copy_state3.doubt.is_none());
        drop(owner);
        drop(held);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn properties_behind_a_save_never_blocks_its_protection() {
        let file = PickedFile::new("web-file:1/Orca.capy", ORCA);
        let (dir, _, mut owner, _) = opened_with_recovery("properties-behind-save", &file);
        let layers = edit(&mut owner);
        owner.hold_lane(FILE_REQUESTS, true);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        turn_until(&mut owner, "save freezes", |o| !o.runtime().requests.saves.is_empty() && !o.session().has_pending_document_request());
        owner.dispatch(UiAction::Invoke { command: CommandId::DocumentProperties });
        turn_until(&mut owner, "properties queued behind save", |o| o.session().has_pending_document_request());
        owner.hold_lane(FILE_REQUESTS, false);
        turn_until(&mut owner, "save protects and finishes while properties opens", |o| {
            o.runtime().requests.saves.is_empty()
                && !o.state().document_file.modified
                && o.session().document_properties().is_some()
                && o.runtime().recovery.as_ref().is_some_and(|r| r.is_idle())
        });
        assert_eq!(file.layers(), layers);
        assert!(owner.host_error().is_none());
        let props_id = owner.session().document_properties().unwrap().id;
        owner.dispatch(UiAction::RespondDocumentProperties { id: props_id, appearance: false });
        settle(&mut owner, "properties closes cleanly", |o| o.session().document_properties().is_none());
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancel_while_protecting_leaves_no_doubt() {
        let file = PickedFile::new("web-file:1/Orca.capy", ORCA);
        let (dir, roots, mut owner, _) = opened_with_recovery("cancel-while-protecting", &file);
        edit(&mut owner);
        owner.hold_lane(RECOVERY_LANE, true);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        turn_until(&mut owner, "protect job queued on recovery lane", |o| {
            o.runtime().requests.saves.values().any(|s| s.ask.as_ref().is_some_and(|a| a.sent))
        });
        let job = active_save_job(&owner).unwrap();
        owner.send(OwnerMsg::CancelRequest(job));
        settle(&mut owner, "cancelled save completes immediately while recovery lane is held", |o| o.runtime().requests.saves.is_empty());
        assert_eq!(file.contents(), ORCA);
        assert!(owner.session().destination_doubt().is_none());
        assert_eq!(owner.state().document_file.status, layer_ui::SaveStatus::Unsaved);

        owner.hold_lane(RECOVERY_LANE, false);
        let tab = owner.runtime().drawing_tabs.selected();
        turn_until(&mut owner, "late proof answered and post-answer checkpoint settles", |o| {
            o.runtime().recovery.as_ref().is_some_and(|r| r.is_idle() && r.is_current(tab, &o.session().session_stamp()))
        });
        drop(owner);

        let reopened = start_recovery_owner(&roots, &ctk_headless::HeadlessServices::default());
        assert!(reopened.session().destination_doubt().is_none(), "cancelled protection must leave no doubt after restart");
        drop(reopened);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn background_and_shutdown_keep_later_stroke() {
        let held = HeldCompletions::new();
        let file = PickedFile { held: Some(held.weak()), ..PickedFile::new("web-file:1/Orca.capy", ORCA) };
        let (dir, roots, mut owner, _) = opened_with_recovery("bg-keeps-later-stroke", &file);
        let layers_frozen = edit(&mut owner);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        turn_until(&mut owner, "protection succeeds and write is held", |o| {
            o.runtime().requests.saves.values().any(|s| s.proof.is_some()) && held.lock().unwrap().len() == 1
        });
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        turn_until(&mut owner, "later edit applies during held save", |o| {
            o.session().engine().document().artwork.occurrences.len() == layers_frozen + 1
        });
        let layers_after = owner.session().engine().document().artwork.occurrences.len();

        owner.send(OwnerMsg::Platform(ctk_runtime::lifecycle::PlatformEvent::Lifecycle(ctk_runtime::lifecycle::Lifecycle::Suspended)));
        let tab = owner.runtime().drawing_tabs.selected();
        turn_until(&mut owner, "background checkpoint captures later edit", |o| {
            o.runtime().recovery.as_ref().is_some_and(|r| r.is_idle() && r.is_current(tab, &o.session().session_stamp()))
        });
        drop(owner);
        drop(held);

        let reopened = start_recovery_owner(&roots, &ctk_headless::HeadlessServices::default());
        assert_eq!(reopened.session().engine().document().artwork.occurrences.len(), layers_after, "later edit during save survives restart");
        assert!(reopened.session().destination_doubt().is_some(), "unanswered save keeps its attempt on restart");
        drop(reopened);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn verified_then_crash_keeps_attempt() {
        let held = HeldCompletions::new();
        let file = PickedFile { held: Some(held.weak()), ..PickedFile::new("web-file:1/Orca.capy", ORCA) };
        let (dir, roots, mut owner, _) = opened_with_recovery("verified-then-crash", &file);
        let layers = edit(&mut owner);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        turn_until(&mut owner, "save protected and write held", |o| {
            o.runtime().requests.saves.values().any(|s| s.proof.is_some()) && held.lock().unwrap().len() == 1
        });
        (held.lock().unwrap().remove(0))(Ok(()));
        assert_eq!(file.layers(), layers, "new bytes are already on the file");
        drop(owner);

        let chooser2 = ctk_headless::HeadlessServices::default();
        chooser2.answer(FileChoice::Selected(vec![FileHandle::new(PickedFile { held: None, ..file.clone() })]));
        let mut reopened = start_recovery_owner(&roots, &chooser2);
        let doubt = reopened.session().destination_doubt().expect("crash before answer must keep attempt");
        assert!(matches!(doubt.reason, DoubtReason::Unverified { ref written } if !written.is_empty()), "{doubt:?}");

        reopened.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        let tab = reopened.runtime().drawing_tabs.selected();
        settle(&mut reopened, "follow-up save settles and checkpoints", |o| {
            o.runtime().requests.saves.is_empty()
                && !o.state().document_file.modified
                && o.runtime().recovery.as_ref().is_some_and(|r| r.is_idle() && r.is_current(tab, &o.session().session_stamp()))
        });
        assert!(reopened.session().destination_doubt().is_none());
        drop(reopened);

        let third = start_recovery_owner(&roots, &ctk_headless::HeadlessServices::default());
        assert!(third.session().destination_doubt().is_none(), "post-answer checkpoint drops the attempt");
        assert_eq!(third.state().document_file.status, layer_ui::SaveStatus::CleanSaved);
        drop(third);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recovery_loss_during_protection_resolves_waiting_save() {
        let file = PickedFile::new("web-file:1/Orca.capy", ORCA);
        let (dir, _, mut owner, _) = opened_with_recovery("recovery-loss-protect", &file);
        let expected_err = unprotected_text(&owner);
        let layers = edit(&mut owner);

        owner.refuse_lane(RECOVERY_LANE, true);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        settle(&mut owner, "refused recovery lane refuses save without hanging", |o| o.runtime().requests.saves.is_empty());
        assert_eq!(owner.host_error().as_deref(), Some(expected_err.as_str()));
        assert_eq!(file.contents(), ORCA);
        assert!(owner.runtime().recovery.as_ref().is_some_and(|r| r.is_ready()));
        owner.refuse_lane(RECOVERY_LANE, false);

        install_protect_fault(&owner, ProtectFault::Panic);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        settle(&mut owner, "panicking protect loses window and completes via no-storage path", |o| o.runtime().requests.saves.is_empty());
        assert_eq!(file.layers(), layers);
        assert!(owner.runtime().recovery.as_ref().is_some_and(|r| !r.is_ready()));
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shutdown_releases_a_waiting_save() {
        use ctk_runtime::platform::Handled;
        let file1 = PickedFile::new("web-file:1/Orca.capy", ORCA);
        let (dir1, _, mut owner1, _) = opened_with_recovery("shutdown-handed-over", &file1);
        edit(&mut owner1);
        owner1.hold_lane(RECOVERY_LANE, true);
        owner1.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        turn_until(&mut owner1, "save handed over to held recovery lane", |o| {
            o.runtime().requests.saves.values().any(|s| s.ask.as_ref().is_some_and(|a| a.sent))
        });
        let stop = |owner: &mut Fixture, what: &str| {
            owner.send(OwnerMsg::Shutdown);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            while owner.deliver() != Handled::Stop {
                assert!(std::time::Instant::now() < deadline, "{what}");
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        stop(&mut owner1, "shutdown drains handed-over waiting save without releasing recovery lane");
        assert_eq!(file1.contents(), ORCA);
        owner1.hold_lane(RECOVERY_LANE, false);
        drop(owner1);
        let _ = std::fs::remove_dir_all(&dir1);

        let file2 = PickedFile::new("web-file:2/Orca.capy", ORCA);
        let (dir2, roots2) = temp_roots("shutdown-queued-opening");
        let chooser2 = ctk_headless::HeadlessServices::default();
        let mut owner2 = Fixture::released_detached_outside_holding(Platform::Gtk, roots2, Arc::new(chooser2.clone()), &[RECOVERY_LANE]);
        turn_until(&mut owner2, "workspace opens while recovery lane is held", |o| !o.runtime().session.workspace_read_only());
        edit(&mut owner2);
        chooser2.answer(FileChoice::Selected(vec![FileHandle::new(file2.clone())]));
        owner2.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        turn_until(&mut owner2, "save queued behind opening recovery", |o| {
            o.runtime().requests.saves.values().any(|s| s.ask.as_ref().is_some_and(|a| !a.sent))
        });
        stop(&mut owner2, "shutdown drains queued waiting save without releasing recovery lane");
        assert_eq!(file2.contents(), ORCA);
        owner2.hold_lane(RECOVERY_LANE, false);
        drop(owner2);
        let _ = std::fs::remove_dir_all(&dir2);
    }
}
