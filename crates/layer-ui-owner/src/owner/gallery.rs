use super::requests::psd_worker;
use super::{OwnerRuntime, OwnerSender, SnapshotSource, drained_lane, wall_now_ms};
use crate::capy_app::{CapyUiEvent, GalleryWatchGuard};
use crate::owner_state::OwnerMsg;
use ctk_runtime::platform::{JobLane, Outcome, TurnYielder, WorkerLane};
use ctk_runtime::services::{
    FileChoice, FileChooserMode, FileChooserRequest, FileFilter, FileHandle, PlatformFile,
    PlatformServices, ReadSeek, ServiceError,
};
use ctk_runtime::state::{CompMsg, Delivery, TextureKey, TexturePoolSpec, UiMsg};
use layer_core::PortableId;
#[cfg(not(target_arch = "wasm32"))]
use layer_core::package::ImmutableBacking;
use layer_core::package::codec::{CapturedPreview, PreparedPackage, PreviewStatus};
use layer_core::package::preview::Preview;
use layer_host::gallery::{
    GalleryBackend, GalleryBackendError, GalleryDecodedThumb, GalleryListing, GallerySaveResult,
    ImageThumbSource, OpenedGalleryFile, PackageWriter, StagedGalleryFile, ThumbImage, ThumbMeta, cloud_state_allows_read, premultiply_rgba,
};
use layer_render_wgpu::snapshot::SnapshotGpu;
use layer_ui::gallery::{
    CloudState, DocumentOrigin, FolderId, GalleryAccessState, GalleryAction, GalleryCapabilities,
    GalleryDrawing, GalleryEntryId, GalleryImportBatchResult, GalleryImportFileKind, GalleryImportable,
    GalleryImportFileOutcome, GalleryImportProgressState, GalleryImportSummaryState,
    GalleryLeaveAction, GalleryRef, GalleryRoute, GallerySaveSchedule, GallerySaveTrigger,
    GalleryState, GalleryThumb, GalleryView, GalleryWriteDisposition, MAX_SEEN_IMPORT_REPORTS_BYTES,
    OpenConflictAction, RenameTarget, ScreenMode, SeenImportReports, classify_import_file_kind,
    default_stack_name, is_system_import_file, next_untitled_number,
    resolve_open_conflict, stack_join, stack_parent, stack_rebase, unique_name,
};
use layer_ui::{
    CommandId, DestinationFingerprint, DocumentLocation, FingerprintWriter, FluentArgs,
    GallerySaveToken, Localizer, MessageId, UiAction, UiChange,
};
use layer_ui_app::TextureNamespace;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::sync::atomic::{AtomicBool, Ordering};

const GALLERY_POLL_INTERVAL_NS: u64 = 2_000_000_000;
const MS_TO_NS: u64 = 1_000_000;
const THUMB_JOBS: usize = 2;
const THUMB_TEXTURE_BYTES: usize = 96 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct GalleryTexture {
    stamp: u64,
    texture_id: u64,
    edge: u32,
}

fn thumb_bound(count: usize) -> u32 {
    let mut side = layer_core::package::preview::MAX_PREVIEW_DIMENSION;
    while side > 1 && (side * side * 4) as usize > THUMB_TEXTURE_BYTES / count.max(1) {
        side /= 2;
    }
    side
}

fn fit_thumb(thumb: GalleryDecodedThumb, bound: u32) -> Option<GalleryDecodedThumb> {
    if thumb.width.max(thumb.height) <= bound {
        return Some(thumb);
    }
    let mut preview = layer_color::AreaPreview::new([thumb.width, thumb.height], [bound; 2]).ok()?;
    let mut row = vec![[0.; 4]; thumb.width as usize];
    for bytes in thumb.rgba.chunks_exact(row.len() * 4) {
        for (pixel, src) in row.iter_mut().zip(bytes.as_chunks::<4>().0) {
            *pixel = src.map(|v| f32::from(v) / 255.);
        }
        preview.push(&row).ok()?;
    }
    let ([width, height], pixels) = preview.finish().ok()?;
    let rgba = pixels.into_iter().flatten().map(|v| (v * 255.).round() as u8).collect();
    Some(GalleryDecodedThumb { width, height, rgba })
}

fn thumb_key(thumb: &GalleryThumb) -> (u64, u64) {
    (layer_ui_app::gallery_thumb_key(&thumb.id), ctk::hash_key((thumb.modified_ms, thumb.bytes)))
}

pub(crate) struct LoadedThumb {
    pixels: GalleryDecodedThumb,
    cache: Option<ThumbImage>,
}

#[cfg(any(target_arch = "wasm32", test))]
fn image_thumbnail_worker_job(mut input: impl layer_host::photo_reader::Input, bound: u32) -> Result<Vec<u8>, String> {
    let preview = layer_host::photo_reader::thumbnail(
        &mut input, layer_host::photo_reader::local_preview, layer_ui::photo_decode_limits(), &AtomicBool::new(false),
    )?;
    let GalleryDecodedThumb { mut rgba, width, height } = fit_thumb(decoded_thumb_from_preview(&preview), bound).ok_or("Invalid thumbnail")?;
    rgba.extend_from_slice(preview.encoded());
    rgba.extend_from_slice(&width.to_le_bytes());
    rgba.extend_from_slice(&height.to_le_bytes());
    Ok(rgba)
}

#[cfg(any(target_arch = "wasm32", test))]
fn worker_thumb(mut rgba: Vec<u8>) -> Option<LoadedThumb> {
    let (payload, size) = rgba.split_last_chunk::<8>()?;
    let width = u32::from_le_bytes(size[..4].try_into().ok()?);
    let height = u32::from_le_bytes(size[4..].try_into().ok()?);
    if width.min(height) == 0 || width.max(height) > layer_core::package::preview::MAX_PREVIEW_DIMENSION {
        return None;
    }
    let len = (width * height * 4) as usize;
    let cache = ThumbImage::png(payload.get(len..)?.into());
    rgba.truncate(len);
    Some(LoadedThumb { pixels: GalleryDecodedThumb { width, height, rgba }, cache: Some(cache) })
}

pub(crate) struct OpenedGalleryDrawing {
    pub(crate) document: layer_core::Document,
    pub(crate) location: DocumentLocation,
    pub(crate) fingerprint: Option<DestinationFingerprint>,
    pub(crate) modified_ms: u64,
    pub(crate) bytes: u64,
}

pub(crate) enum SingleGalleryImportResult {
    Psd {
        saved: GallerySaveResult,
        document: Box<layer_core::Document>,
        source_name: String,
        saved_composite: Option<layer_psd::SavedComposite>,
        preview_thumb: Option<GalleryDecodedThumb>,
        canvas_size: [u32; 2],
        has_import_report: bool,
        has_import_notes: bool,
    },
    Drawing {
        drawing: GalleryDrawing,
        preview_thumb: Option<GalleryDecodedThumb>,
    },
    Cancelled,
    Failed {
        reason: String,
        access_banner: Option<GalleryAccessState>,
    },
}

pub(crate) enum CopySource {
    Stored(GalleryRef),
    Read(Vec<u8>),
}

async fn read_gallery_copy(backend: &dyn GalleryBackend, source: &GalleryRef) -> Result<Vec<u8>, String> {
    let opened = backend.open_file(source).await.map_err(|e| e.to_string())?;
    let bytes = match (opened.bytes_data, opened.local_path) {
        (Some(bytes), _) => bytes,
        (None, Some(path)) => std::fs::read(&path).map_err(|e| e.to_string())?,
        (None, None) => Vec::new(),
    };
    if bytes.is_empty() { Err("Drawing file is unavailable".into()) } else { Ok(bytes) }
}

pub(crate) enum GalleryDone {
    Listed(Result<GalleryListing, GalleryBackendError>),
    SeenReportsLoaded(SeenImportReports),
    StampChecked(u64),
    ImageSourceRead {
        thumb: GalleryThumb,
        bound: u32,
        source: ImageThumbSource,
        meta: Option<ThumbMeta>,
    },
    ThumbnailDecoded {
        thumb: GalleryThumb,
        bound: u32,
        result: Option<LoadedThumb>,
    },
    Saved {
        write_id: u64,
        tab_id: u64,
        identity: DocumentIdentity,
        checkpoint: u64,
        canvas_size: [u32; 2],
        has_import_report: bool,
        has_import_notes: bool,
        mark_seen_doc: Option<PortableId>,
        result: Result<(GallerySaveResult, GallerySaveToken), GalleryBackendError>,
        preview_thumb: Option<GalleryDecodedThumb>,
    },
    Opened {
        target: GalleryRef,
        reload_tab: Option<(u64, DocumentIdentity)>,
        open_report: bool,
        result: Result<Box<OpenedGalleryDrawing>, String>,
    },
    OpenChecked {
        target: GalleryRef,
        tab_id: u64,
        tab_identity: DocumentIdentity,
        open_report: bool,
        action: OpenConflictAction,
    },
    Mutated {
        result: Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>,
        close_tabs: Vec<GalleryRef>,
        renamed_stack: Option<(Option<FolderId>, String, String)>,
        clear_selection: bool,
    },
    ImportChosen(Result<FileChoice, ServiceError>, MessageId),
    ListedFileOpened {
        file: GalleryImportable,
        result: Result<FileHandle, String>,
    },
    ImportStep {
        batch_id: u64,
        completed: usize,
        total: usize,
        next_name: Option<String>,
        finished_drawing: Option<GalleryDrawing>,
        preview_thumb: Option<GalleryDecodedThumb>,
    },
    SingleImported {
        batch_id: u64,
        result: Box<SingleGalleryImportResult>,
    },
    Imported {
        batch_id: u64,
        result: GalleryImportBatchResult,
        access_banner: Option<GalleryAccessState>,
    },
    ExportCopyRead {
        request: FileChooserRequest,
        bytes: Vec<u8>,
    },
    ExportCopyChosen {
        source: CopySource,
        result: Result<FileChoice, ServiceError>,
    },
    SharePrepared(Vec<FileHandle>),
    ReconnectChosen(Result<FileChoice, ServiceError>),
    AddFolderChosen {
        reconnect: Option<FolderId>,
        result: Result<FileChoice, ServiceError>,
    },
    AddedFolderPersisted {
        reconnect: Option<FolderId>,
        result: Result<ctk_runtime::services::PersistedFolder, ServiceError>,
    },
    AddedFolderTokenReconnected {
        folder: FolderId,
        granted: bool,
    },
    AddedFoldersApplied {
        generation: u64,
        refreshed_tokens: Vec<(FolderId, String)>,
        watch_roots: Vec<std::path::PathBuf>,
    },
    PlatformOp(Result<(), String>),
}

enum GalleryMutation {
    RenameDrawing { id: GalleryRef, new_name: String },
    RenameStack { location: Option<FolderId>, old_name: String, new_name: String },
    Duplicate { targets: Vec<GalleryRef>, dest_folder: FolderId },
    MoveToStack { targets: Vec<GalleryRef>, stack_name: String },
    Unstack { targets: Vec<GalleryRef> },
    Ungroup { folders: Vec<(FolderId, String)> },
    MoveToTrash { targets: Vec<GalleryRef>, now_ms: u64 },
    RestoreFromTrash { targets: Vec<GalleryRef> },
    DeletePermanently { targets: Vec<GalleryRef> },
    EmptyTrash,
    MoveToPrimary { targets: Vec<GalleryRef> },
    CreateFolder { folder: FolderId, parent: Option<String>, name: String },
    DeleteFolder { dirs: Vec<(FolderId, String)>, targets: Vec<GalleryRef>, now_ms: u64 },
    MoveToLocation { targets: Vec<GalleryRef>, dest_folder: FolderId, dest_stack: Option<String> },
    ReconnectFolder { uri: String, name: String },
}

struct MemoryGalleryFile {
    name: String,
    uri: String,
    bytes: Arc<[u8]>,
}

impl PlatformFile for MemoryGalleryFile {
    fn name(&self) -> &str {
        &self.name
    }
    fn uri(&self) -> &str {
        &self.uri
    }
    fn local_path(&self) -> Option<&std::path::Path> {
        None
    }
    fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> {
        Ok(Box::new(std::io::Cursor::new(Arc::clone(&self.bytes))))
    }
    fn write(&self) -> std::io::Result<Box<dyn std::io::Write + Send>> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "Gallery share handle is read-only",
        ))
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct NativeOpenerGalleryFile {
    name: String,
    uri: String,
    open: layer_host::gallery::NativeFileOpener,
}

#[cfg(not(target_arch = "wasm32"))]
impl PlatformFile for NativeOpenerGalleryFile {
    fn name(&self) -> &str {
        &self.name
    }
    fn uri(&self) -> &str {
        &self.uri
    }
    fn local_path(&self) -> Option<&std::path::Path> {
        None
    }
    fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> {
        Ok(Box::new((self.open)()?))
    }
    fn write(&self) -> std::io::Result<Box<dyn std::io::Write + Send>> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "Gallery handle is read-only",
        ))
    }
}

struct UriFolderFile {
    uri: String,
}

impl PlatformFile for UriFolderFile {
    fn name(&self) -> &str {
        ""
    }
    fn uri(&self) -> &str {
        &self.uri
    }
    fn local_path(&self) -> Option<&std::path::Path> {
        None
    }
    fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "Folder handle is not readable",
        ))
    }
    fn write(&self) -> std::io::Result<Box<dyn std::io::Write + Send>> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "Folder handle is not writable",
        ))
    }
}

fn opened_gallery_handle(file: OpenedGalleryFile) -> Option<FileHandle> {
    if let Some(path) = file.local_path {
        return Some(FileHandle::local(path));
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(open) = file.open_native {
        return Some(FileHandle::new(NativeOpenerGalleryFile {
            name: file.name,
            uri: file.uri,
            open,
        }));
    }
    file.bytes_data.map(|bytes| {
        FileHandle::new(MemoryGalleryFile {
            name: file.name,
            uri: file.uri,
            bytes: Arc::from(bytes),
        })
    })
}

fn packaged_preview(prepared: &PreparedPackage, image: Option<ThumbImage>) -> Option<ThumbImage> {
    image.filter(|_| prepared.preview_status == PreviewStatus::Included)
}

#[cfg(not(target_arch = "wasm32"))]
async fn gallery_package_writer(
    capture: &layer_core::ArtworkCapture,
    preview: Option<CapturedPreview>,
    cancelled: AtomicBool,
) -> Result<(PackageWriter, Option<ThumbImage>), String> {
    let image = preview.as_ref().map(|preview| ThumbImage::png(preview.preview.encoded().clone()));
    let prepared = PreparedPackage::prepare(capture, preview, &cancelled)?;
    let image = packaged_preview(&prepared, image);
    Ok((Box::new(move |mut writer| {
        prepared.write(&mut writer, &cancelled)
    }), image))
}

#[cfg(target_arch = "wasm32")]
async fn gallery_package_writer(
    capture: &layer_core::ArtworkCapture,
    preview: Option<CapturedPreview>,
    cancelled: AtomicBool,
) -> Result<(PackageWriter, Option<ThumbImage>), String> {
    let image = preview.as_ref().map(|preview| ThumbImage::png(preview.preview.encoded().clone()));
    let prepared = PreparedPackage::prepare_async(capture, preview, &cancelled).await?;
    let image = packaged_preview(&prepared, image);
    let mut bytes = Vec::new();
    prepared.write_async(&mut bytes, &cancelled).await?;
    Ok((Box::new(move |writer| {
        std::io::Write::write_all(writer, &bytes).map_err(|error| error.to_string())
    }), image))
}

pub struct GalleryReply(pub(crate) GalleryDone);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct DocumentIdentity {
    document_id: PortableId,
    owner: u64,
}

impl DocumentIdentity {
    pub(super) fn of_session<R: layer_render::CanvasRenderer>(session: &layer_ui::UiSession<R>) -> Self {
        Self {
            document_id: session.engine().document().scene().artwork().id,
            owner: session.engine().document().owner,
        }
    }
}

struct CapturedGalleryWrite {
    tab_id: u64,
    identity: DocumentIdentity,
    capture: layer_core::authored::ArtworkCapture,
    token: GallerySaveToken,
    revision: u64,
    canvas_size: [u32; 2],
    has_import_report: bool,
    has_import_notes: bool,
    mark_seen_doc: Option<PortableId>,
    context: Option<layer_canvas_host::render_thread::ContextCapture>,
    gpu: Option<layer_render_wgpu::snapshot::SnapshotGpu>,
    existing_ref: Option<GalleryRef>,
    expected_fp: Option<DestinationFingerprint>,
    stack: Option<String>,
    desired_name: String,
    save_folder: FolderId,
    device_name: String,
}

struct LeavingTile {
    modified_ms: u64,
    original_saved: Option<(GalleryRef, u64)>,
}

enum HeldRead {
    Open { target: GalleryRef, open_report: bool },
    Duplicate { targets: Vec<GalleryRef>, dest_folder: FolderId },
    Share(Vec<GalleryRef>),
}

impl HeldRead {
    fn targets(&self) -> &[GalleryRef] {
        match self {
            Self::Open { target, .. } => std::slice::from_ref(target),
            Self::Duplicate { targets, .. } | Self::Share(targets) => targets,
        }
    }
}

struct InFlightWrite {
    identity: DocumentIdentity,
    target: Option<GalleryRef>,
    original_name: String,
    checkpoint: u64,
    revision: u64,
    canvas_size: [u32; 2],
    waits_for_flush: bool,
    leaving_tile: Option<LeavingTile>,
    held_recovery: Option<u64>,
    pending_closing: Option<Box<CapturedGalleryWrite>>,
}

enum GalleryTabTarget {
    Pending {
        stack: Option<String>,
    },
    Saved {
        id: GalleryRef,
        saved_meta: Option<(u64, u64)>,
    },
}

struct GalleryTab {
    identity: DocumentIdentity,
    last_revision: u64,
    target: GalleryTabTarget,
    schedule: GallerySaveSchedule,
    live_key: Option<u64>,
    psd_first_save_source: Option<String>,
    pending_psd_first_save_notice: bool,
    pending_psd_mark_seen: bool,
}

impl GalleryTab {
    fn pending(
        identity: DocumentIdentity,
        last_revision: u64,
        stack: Option<String>,
        schedule: GallerySaveSchedule,
    ) -> Self {
        Self {
            identity,
            last_revision,
            target: GalleryTabTarget::Pending { stack },
            schedule,
            live_key: None,
            psd_first_save_source: None,
            pending_psd_first_save_notice: false,
            pending_psd_mark_seen: false,
        }
    }

    fn saved(
        identity: DocumentIdentity,
        last_revision: u64,
        id: GalleryRef,
        saved_meta: Option<(u64, u64)>,
        schedule: GallerySaveSchedule,
    ) -> Self {
        Self {
            identity,
            last_revision,
            target: GalleryTabTarget::Saved { id, saved_meta },
            schedule,
            live_key: None,
            psd_first_save_source: None,
            pending_psd_first_save_notice: false,
            pending_psd_mark_seen: false,
        }
    }

    fn document_id(&self) -> PortableId {
        self.identity.document_id
    }

    fn saved_ref(&self) -> Option<&GalleryRef> {
        match &self.target {
            GalleryTabTarget::Saved { id, .. } => Some(id),
            GalleryTabTarget::Pending { .. } => None,
        }
    }

    fn saved_ref_mut(&mut self) -> Option<&mut GalleryRef> {
        match &mut self.target {
            GalleryTabTarget::Saved { id, .. } => Some(id),
            GalleryTabTarget::Pending { .. } => None,
        }
    }

    fn pending_stack(&self) -> Option<&str> {
        match &self.target {
            GalleryTabTarget::Pending { stack } => stack.as_deref(),
            GalleryTabTarget::Saved { .. } => None,
        }
    }

    fn saved_meta(&self) -> Option<(u64, u64)> {
        match &self.target {
            GalleryTabTarget::Saved { saved_meta, .. } => *saved_meta,
            GalleryTabTarget::Pending { .. } => None,
        }
    }

    fn stack_scope(&self) -> Option<&str> {
        match &self.target {
            GalleryTabTarget::Pending { stack } => stack.as_deref(),
            GalleryTabTarget::Saved { id, .. } => {
                id.entry.0.split_once('/').map(|(dir, _)| dir)
            }
        }
    }

    fn tile_ref(&self, tab_id: u64, save_folder: &FolderId) -> GalleryRef {
        match &self.target {
            GalleryTabTarget::Saved { id, .. } => id.clone(),
            GalleryTabTarget::Pending { .. } => GalleryRef::pending(save_folder.clone(), tab_id),
        }
    }

    fn live_key_mut(&mut self) -> &mut Option<u64> {
        &mut self.live_key
    }

    fn take_live_key(&mut self) -> Option<u64> {
        self.live_key.take()
    }
}

enum Launch {
    Waiting,
    Decided,
}

#[derive(Clone, PartialEq, Eq)]
enum ImportFinish {
    Summary,
    Quiet,
    Open { tile: Option<GalleryRef> },
}

struct ActiveGalleryImport {
    batch_id: u64,
    cancel: Arc<AtomicBool>,
    stack: Option<String>,
    save_folder: FolderId,
    finish: ImportFinish,
}

struct QueuedGalleryImport {
    files: Vec<(FileHandle, Option<GalleryImportFileKind>)>,
    stack: Option<String>,
    save_folder: FolderId,
    finish: ImportFinish,
}

struct DepartedCanvasSize {
    id: GalleryRef,
    version: Option<(u64, u64)>,
    size: [u32; 2],
}

pub(super) struct OwnerGallery {
    lane: Option<JobLane>,
    open_lane: Option<JobLane>,
    import_lane: Option<JobLane>,
    import_worker: Option<WorkerLane>,
    lane_work: Weak<()>,
    backend: Option<Arc<dyn GalleryBackend>>,
    platform: Arc<dyn PlatformServices>,
    owner: OwnerSender,
    _watcher: Option<GalleryWatchGuard>,
    pub(super) state: GalleryState,
    capabilities: GalleryCapabilities,
    tabs: HashMap<u64, GalleryTab>,
    live_slots: HashMap<PortableId, u64>,
    next_live_slot: u64,
    in_flight_writes: HashMap<u64, InFlightWrite>,
    next_write_id: u64,
    departed_size: Option<DepartedCanvasSize>,
    closing_hero: Option<(u64, PortableId)>,
    opening: Option<GalleryRef>,
    held_reads: Vec<HeldRead>,
    wanted_thumbs: HashMap<u64, u64>,
    pending_thumbs: VecDeque<GalleryThumb>,
    in_flight_thumbs: HashSet<(u64, u64, u32)>,
    uploaded_thumbs: HashMap<u64, GalleryTexture>,
    next_thumb_texture: u64,
    listing_in_flight: bool,
    listing_queued: bool,
    mutations_in_flight: usize,
    added_folders_generation: u64,
    folder_picker_in_flight: bool,
    staged_copy: Option<(FileChooserRequest, Vec<u8>)>,
    stamp_check_in_flight: bool,
    last_dir_stamp: u64,
    next_poll_ns: u64,
    launch: Launch,
    canvas_idle: bool,
    canvas_reveal: bool,
    glass_ready: bool,
    pub(super) pending_new_stack: Option<Option<String>>,
    device_name: String,
    snapshot_gpu: Option<SnapshotGpu>,
    seen_import_reports: SeenImportReports,
    seen_reports_path: Option<PathBuf>,
    active_import: Option<ActiveGalleryImport>,
    queued_imports: VecDeque<QueuedGalleryImport>,
    queued_import_summaries: VecDeque<GalleryImportSummaryState>,
    next_import_batch_id: u64,
}

impl OwnerGallery {
    fn import_chosen(&self, failure: MessageId) -> ctk_runtime::services::Completion<FileChoice> {
        let owner = self.owner.clone();
        Box::new(move |result| owner.send(OwnerMsg::Gallery(GalleryReply(GalleryDone::ImportChosen(result, failure)))))
    }

    pub(super) fn new(
        lane: Option<JobLane>,
        import_lane: Option<JobLane>,
        backend: Option<Arc<dyn GalleryBackend>>,
        platform: Arc<dyn PlatformServices>,
        owner: OwnerSender,
        watcher: Option<GalleryWatchGuard>,
    ) -> Self {
        let caps = platform.capabilities();
        let capabilities = GalleryCapabilities {
            show_in_files: caps.show_in_files,
            share_files: caps.share_files,
            folder_picker: caps.folder_picker,
            photo_picker: caps.photo_picker,
        };
        let mut state = GalleryState::default();
        if let Some(backend) = &backend {
            state.folders = backend.initial_folders();
        }
        Self {
            lane,
            open_lane: None,
            import_lane,
            import_worker: None,
            lane_work: Weak::new(),
            backend,
            platform,
            owner,
            _watcher: watcher,
            state,
            capabilities,
            tabs: HashMap::new(),
            live_slots: HashMap::new(),
            next_live_slot: 1,
            in_flight_writes: HashMap::new(),
            next_write_id: 1,
            departed_size: None,
            closing_hero: None,
            opening: None,
            held_reads: Vec::new(),
            wanted_thumbs: HashMap::new(),
            pending_thumbs: VecDeque::new(),
            in_flight_thumbs: HashSet::new(),
            uploaded_thumbs: HashMap::new(),
            next_thumb_texture: 0,
            listing_in_flight: false,
            listing_queued: false,
            mutations_in_flight: 0,
            added_folders_generation: 0,
            folder_picker_in_flight: false,
            staged_copy: None,
            stamp_check_in_flight: false,
            last_dir_stamp: 0,
            next_poll_ns: 0,
            launch: Launch::Waiting,
            canvas_idle: false,
            canvas_reveal: false,
            glass_ready: true,
            pending_new_stack: None,
            device_name: resolve_device_name(),
            snapshot_gpu: None,
            seen_import_reports: SeenImportReports::default(),
            seen_reports_path: None,
            active_import: None,
            queued_imports: VecDeque::new(),
            queued_import_summaries: VecDeque::new(),
            next_import_batch_id: 1,
        }
    }

    pub(super) fn is_enabled(&self) -> bool {
        self.backend.is_some() && self.lane.is_some()
    }

    pub(super) fn retire_lanes(&mut self) {
        if let Some(import) = &self.active_import {
            import.cancel.store(true, Ordering::Relaxed);
        }
        (self.lane, self.open_lane, self.import_lane, self.import_worker) = (None, None, None, None);
    }

    pub(super) fn lanes_drained(&self) -> bool {
        self.lane_work.strong_count() == 0
    }

    pub(super) fn is_gallery_screen(&self) -> bool {
        self.is_enabled() && self.state.screen == ScreenMode::Gallery
    }

    pub(super) fn is_canvas_idle(&self) -> bool {
        self.is_enabled() && self.canvas_idle && self.state.screen == ScreenMode::Gallery
    }

    pub(super) fn launch_pending(&self) -> bool {
        matches!(self.launch, Launch::Waiting)
    }

    pub(super) fn awaits_launch_drawing(&self) -> bool {
        self.is_enabled() && self.launch_pending() && self.state.screen == ScreenMode::Canvas
    }

    pub(super) fn settle_launch(&mut self) {
        self.launch = Launch::Decided;
    }

    fn live_texture_id(&mut self, document_id: PortableId) -> u64 {
        let slot = *self.live_slots.entry(document_id).or_insert_with(|| {
            let next = self.next_live_slot;
            self.next_live_slot = self.next_live_slot.wrapping_add(1).max(1);
            next
        });
        TextureNamespace::GalleryLive.texture(slot)
    }

    pub(super) fn has_pending_flush_writes(&self) -> bool {
        self.in_flight_writes.values().any(|w| w.waits_for_flush)
            || self
                .tabs
                .values()
                .any(|tab| tab.schedule.pending_trigger().is_some_and(GallerySaveTrigger::waits_for_flush))
    }

    fn alloc_write_id(&mut self) -> u64 {
        let id = self.next_write_id;
        self.next_write_id = self.next_write_id.wrapping_add(1).max(1);
        id
    }

    fn writes_to(&self, target: &GalleryRef) -> bool {
        self.in_flight_writes.values().any(|write| write.target.as_ref() == Some(target))
    }

    fn writes_to_any(&self, targets: &[GalleryRef]) -> bool {
        targets.iter().any(|target| self.writes_to(target))
    }

    fn hold_read(&mut self, read: HeldRead) {
        if let HeldRead::Open { target, .. } = &read {
            self.opening = Some(target.clone());
            self.held_reads.retain(|held| !matches!(held, HeldRead::Open { .. }));
        }
        self.held_reads.push(read);
    }

    fn open_lane_after_writes(&mut self, target: &GalleryRef, open_report: bool) -> Option<JobLane> {
        if self.writes_to(target) {
            self.hold_read(HeldRead::Open { target: target.clone(), open_report });
            return None;
        }
        self.open_lane.clone().or_else(|| self.lane.clone())
    }

    fn take_written_reads(&mut self) -> Vec<HeldRead> {
        let (ready, held) = std::mem::take(&mut self.held_reads).into_iter().partition(|read| !self.writes_to_any(read.targets()));
        self.held_reads = held;
        ready
    }

    fn active_write_for_document(&self, identity: DocumentIdentity) -> Option<u64> {
        self.in_flight_writes
            .iter()
            .find_map(|(&write_id, write)| (write.identity == identity).then_some(write_id))
    }

    fn active_write_for_document_mut(
        &mut self,
        identity: DocumentIdentity,
    ) -> Option<&mut InFlightWrite> {
        self.in_flight_writes
            .values_mut()
            .find(|write| write.identity == identity)
    }

    pub(super) fn can_return_to_canvas(&self, tab_count: usize) -> bool {
        tab_count > 0 && !self.canvas_idle
    }

    fn tab_for_ref(&self, target: &GalleryRef) -> Option<u64> {
        if let Some(tab_id) = self
            .tabs
            .iter()
            .find_map(|(&tab_id, tab)| (tab.saved_ref() == Some(target)).then_some(tab_id))
        {
            return Some(tab_id);
        }
        self.state
            .pending_drawings
            .iter()
            .find(|d| &d.id == target)
            .and_then(|d| d.open_tab)
    }

    fn ensure_tab_mut(
        &mut self,
        tab_id: u64,
        identity: DocumentIdentity,
        checkpoint: u64,
        revision: u64,
        modified: bool,
        now_ms: u64,
    ) -> &mut GalleryTab {
        self.tabs.entry(tab_id).or_insert_with(|| {
            let schedule = if modified {
                GallerySaveSchedule::for_new_created(checkpoint, now_ms)
            } else {
                GallerySaveSchedule::for_staged_blank(checkpoint)
            };
            GalleryTab::pending(identity, revision, None, schedule)
        })
    }

    fn refresh_list(&mut self) {
        let (Some(lane), Some(backend)) = (&self.lane, &self.backend) else {
            return;
        };
        if self.listing_in_flight {
            self.listing_queued = true;
            return;
        }
        self.listing_in_flight = true;
        self.listing_queued = false;
        let backend = Arc::clone(backend);
        let owner = self.owner.clone();
        let now_ms = wall_now_ms();
        lane.request_async(
            || false,
            move || async move { backend.list(now_ms).await },
            move |outcome| {
                let result = match outcome {
                    Outcome::Done(result) => result,
                    Outcome::Cancelled => return,
                    Outcome::Failed(error) => Err(GalleryBackendError::Io(error)),
                };
                owner.send(OwnerMsg::Gallery(GalleryReply(GalleryDone::Listed(result))));
            },
        );
    }

    fn check_directory_stamp(&mut self) {
        let (Some(lane), Some(backend)) = (&self.lane, &self.backend) else {
            return;
        };
        if self.stamp_check_in_flight || self.listing_in_flight {
            return;
        }
        self.stamp_check_in_flight = true;
        let backend = Arc::clone(backend);
        let owner = self.owner.clone();
        lane.request_async(
            || false,
            move || async move { backend.directory_stamp().await },
            move |outcome| {
                if let Outcome::Done(stamp) = outcome {
                    owner.send(OwnerMsg::Gallery(GalleryReply(GalleryDone::StampChecked(stamp))));
                }
            },
        );
    }

    fn sync_open_tab_markers(
        &mut self,
        live_tabs: &[u64],
        tab_size: &impl Fn(u64) -> Option<[u32; 2]>,
    ) {
        let live: HashSet<u64> = live_tabs.iter().copied().collect();
        self.tabs.retain(|tab_id, _| live.contains(tab_id));
        let tabs = &self.tabs;
        let creating_new = self.state.creating_new;
        let import_active = self.state.import_progress.is_some();
        self.state.pending_drawings.retain(|pending| match pending.open_tab {
            Some(tab_id) => {
                live.contains(&tab_id)
                    && tabs.get(&tab_id).is_some_and(|tab| tab.saved_ref().is_none())
            }
            None => creating_new || (pending.importing && import_active),
        });
        for pending in &mut self.state.pending_drawings {
            if let Some(tab_id) = pending.open_tab
                && let Some(size) = tab_size(tab_id).filter(|&[w, h]| w > 0 && h > 0)
            {
                pending.canvas_size = Some(size);
            }
        }
        for drawing in &mut self.state.drawings {
            drawing.open_tab = tabs
                .iter()
                .find_map(|(&tab_id, tab)| (tab.saved_ref() == Some(&drawing.id)).then_some(tab_id));
        }
    }

    fn effective_canvas_size(
        &self,
        id: &GalleryRef,
        open_tab: Option<u64>,
        version: (u64, u64),
        stored: Option<[u32; 2]>,
        tab_size: &impl Fn(u64) -> Option<[u32; 2]>,
    ) -> Option<[u32; 2]> {
        if let Some(tab_id) = open_tab.or_else(|| {
            self.tabs
                .iter()
                .find_map(|(&tab_id, tab)| (tab.saved_ref() == Some(id)).then_some(tab_id))
        }) && let Some(size) = tab_size(tab_id).filter(|&[w, h]| w > 0 && h > 0)
        {
            return Some(size);
        }
        let mut pending: Option<(bool, u64, [u32; 2])> = None;
        for (&write_id, write) in &self.in_flight_writes {
            let candidate = if let Some(closing) = &write.pending_closing
                && closing.existing_ref.as_ref().or(write.target.as_ref()) == Some(id)
            {
                Some((true, write_id, closing.canvas_size))
            } else if write.target.as_ref() == Some(id) {
                Some((false, write_id, write.canvas_size))
            } else {
                None
            };
            if let Some((is_closing, wid, size)) = candidate
                && size[0] > 0
                && size[1] > 0
                && pending.is_none_or(|(p_closing, p_wid, _)| (is_closing, wid) > (p_closing, p_wid))
            {
                pending = Some((is_closing, wid, size));
            }
        }
        if let Some((_, _, size)) = pending {
            return Some(size);
        }
        if let Some(ref departed) = self.departed_size
            && &departed.id == id
            && departed.version.is_none_or(|meta| meta == version)
            && stored.is_none()
        {
            return Some(departed.size);
        }
        stored
    }

    pub(super) fn view(
        &mut self,
        live_tabs: &[u64],
        active_tab: u64,
        active_canvas_size: [u32; 2],
        active_paper_color: Option<[f32; 4]>,
        tab_size: impl Fn(u64) -> Option<[u32; 2]>,
        localization: &Localizer,
    ) -> GalleryView {
        if !self.is_enabled() {
            return GalleryView::default();
        }
        self.sync_open_tab_markers(live_tabs, &tab_size);
        let can_return = self.can_return_to_canvas(live_tabs.len());
        let mut view = self.state.view(self.capabilities, can_return, localization);
        for item in &mut view.items {
            match item {
                layer_ui::gallery::GalleryItem::Drawing(d) => {
                    d.canvas_size = self.effective_canvas_size(
                        &d.id,
                        d.open_tab,
                        (d.modified_ms, d.bytes),
                        d.canvas_size,
                        &tab_size,
                    );
                }
                layer_ui::gallery::GalleryItem::Stack(s) => {
                    if let Some(cover) = &s.cover {
                        s.cover_size = self.effective_canvas_size(
                            &cover.id,
                            None,
                            (cover.modified_ms, cover.bytes),
                            s.cover_size,
                            &tab_size,
                        );
                    }
                    for (thumb, size) in &mut s.behind {
                        *size = self.effective_canvas_size(
                            &thumb.id,
                            None,
                            (thumb.modified_ms, thumb.bytes),
                            *size,
                            &tab_size,
                        );
                    }
                }
                layer_ui::gallery::GalleryItem::Importable(_) => {}
            }
        }
        view.opening = self.opening.clone();
        if can_return {
            view.active_drawing = self.tabs.get(&active_tab).and_then(|tab| match &tab.target {
                GalleryTabTarget::Saved { id, .. } => Some(id.clone()),
                GalleryTabTarget::Pending { .. } => self
                    .state
                    .pending_drawings
                    .iter()
                    .find(|d| d.open_tab == Some(active_tab))
                    .map(|d| d.id.clone()),
            });
            view.active_canvas_size = Some(active_canvas_size);
            view.active_paper_color = active_paper_color;
        }
        view
    }
}

pub(super) fn active_document_paper_color(doc: &layer_core::Document) -> Option<[f32; 4]> {
    let paper = doc.bottom_paper()?;
    if !doc.scene().visible(paper) {
        return None;
    }
    let rgba = doc
        .scene()
        .effect(paper)?
        .constant_color()?
        .encoded_in(layer_core::color::RgbSpace::Srgb)
        .ok()?;
    Some(rgba.map(|c| c.clamp(0.0, 1.0)))
}

fn pending_tab_id_from_ref(target: &GalleryRef) -> Option<u64> {
    target
        .entry
        .0
        .strip_prefix(".pending-")
        .and_then(|s| s.strip_suffix(".capy"))
        .and_then(|s| s.parse::<u64>().ok())
}

fn resolve_device_name() -> String {
    for key in ["HOSTNAME", "COMPUTERNAME"] {
        if let Ok(name) = std::env::var(key)
            && !name.trim().is_empty()
        {
            return name.trim().to_owned();
        }
    }
    "this device".to_owned()
}

fn gallery_file_location(path: &std::path::Path, entry: &GalleryRef) -> DocumentLocation {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_else(|| entry.entry.file_name())
        .to_owned();
    DocumentLocation {
        uri: path.to_string_lossy().into_owned(),
        name,
    }
}

pub(super) fn gallery_import_chooser(localization: &Localizer) -> FileChooserRequest {
    let mut extensions = vec!["capy", "psd", "psb", "clip", "procreate"];
    extensions.extend(layer_color::photo::extensions());
    let title = localization.text(MessageId::GALLERY_IMPORT);
    FileChooserRequest {
        mode: FileChooserMode::Open { multiple: true },
        title: title.clone(),
        accept_label: title,
        filters: vec![FileFilter {
            name: localization.text(MessageId::GALLERY_TITLE),
            extensions,
        }],
        folder: None,
    }
}

fn gallery_export_copy_chooser(name: &str, localization: &Localizer) -> FileChooserRequest {
    let file_name = if name.ends_with(".capy") {
        name.to_owned()
    } else {
        format!("{name}.capy")
    };
    let title = localization.text(MessageId::GALLERY_ACTION_SAVE_COPY);
    FileChooserRequest {
        mode: FileChooserMode::Save { name: file_name },
        title: title.clone(),
        accept_label: localization.text(MessageId::COMMON_SAVE),
        filters: vec![FileFilter {
            name: localization.text(MessageId::GALLERY_TITLE),
            extensions: vec!["capy"],
        }],
        folder: None,
    }
}

fn remap_ref(reference: &mut GalleryRef, remaps: &[(GalleryRef, GalleryRef)]) -> bool {
    if let Some((_, next)) = remaps.iter().find(|(old, _)| old == reference) {
        *reference = next.clone();
        true
    } else {
        false
    }
}

impl OwnerRuntime {
    fn monotonic_ms(&self) -> u64 {
        self.now_ns() / MS_TO_NS
    }

    pub(super) fn start_gallery(&mut self, owner_tx: OwnerSender) {
        let roots = self.services.storage_roots().ok().flatten();
        let backend = self.services.gallery_backend(roots.as_ref());
        let lane = backend
            .as_ref()
            .and_then(|_| match self.loop_host.job_lane("capy-gallery") {
                Ok(lane) => Some(lane),
                Err(error) => {
                    eprintln!("capy-owner gallery unavailable: {error}");
                    None
                }
            });
        let available = backend.is_some() && lane.is_some();
        let availability_change = self.session.set_gallery_available(available);
        self.session.defer_publication(availability_change);
        let (Some(backend), Some(lane)) = (backend, lane) else {
            return;
        };
        let lane_work = Arc::new(());
        let lane = drained_lane(lane, &lane_work, &owner_tx);
        let import_lane = self
            .loop_host
            .job_lane("capy-gallery-import")
            .ok()
            .map(|import| drained_lane(import, &lane_work, &owner_tx))
            .or_else(|| Some(lane.clone()));
        let open_lane = self.loop_host.job_lane("capy-gallery-open").ok().map(|open| drained_lane(open, &lane_work, &owner_tx));
        let saved_added = self.session.state().settings.gallery_added_folders.clone();
        let watcher = if saved_added.is_empty() {
            let watch_roots = backend.local_watch_roots();
            let watch_owner = owner_tx.clone();
            self.services.watch_gallery(
                &watch_roots,
                Arc::new(move || watch_owner.send(OwnerMsg::GalleryWatched)),
            )
        } else {
            None
        };
        let platform = self.requests.platform();
        let seen_reports_path = roots.as_ref().map(|roots| roots.import_reports_seen());
        self.gallery = OwnerGallery::new(
            Some(lane),
            import_lane,
            Some(backend),
            platform,
            owner_tx,
            watcher,
        );
        #[cfg(target_arch = "wasm32")]
        {
            self.gallery.import_worker = self.loop_host.worker_lane("capy-gallery-import-worker").ok();
        }
        self.gallery.open_lane = open_lane;
        self.gallery.lane_work = Arc::downgrade(&lane_work);
        self.gallery.seen_reports_path = seen_reports_path.clone();
        self.refresh_gallery_snapshot_gpu();
        if let (Some(path), Some(lane)) = (seen_reports_path, &self.gallery.lane) {
            let owner = self.gallery.owner.clone();
            lane.request(
                || false,
                move || read_seen_import_reports(&path),
                move |outcome| {
                    if let Outcome::Done(seen) = outcome {
                        owner.send(OwnerMsg::Gallery(GalleryReply(
                            GalleryDone::SeenReportsLoaded(seen),
                        )));
                    }
                },
            );
        }
        if self.recovery.is_none() {
            self.gallery.settle_launch();
        }
        let startup_tab = self.drawing_tabs.selected();
        if let Ok(change) = self.session.set_document_origin(DocumentOrigin::GalleryPending) {
            self.session.defer_publication(change);
        }
        let startup_identity = DocumentIdentity::of_session(&self.session);
        let startup_rev = self.session.engine().document().revision;
        let startup_cp = self.session.document_checkpoint();
        self.set_gallery_tab(
            startup_tab,
            GalleryTab::pending(
                startup_identity,
                startup_rev,
                None,
                GallerySaveSchedule::for_staged_blank(startup_cp),
            ),
        );
        let last_view = self.session.state().settings.last_view.clone();
        self.gallery.state.open_last_view(&last_view);
        self.gallery.state.order = self.session.state().settings.gallery_order.clone();
        self.gallery.state.files = self.session.state().settings.gallery_files;
        self.gallery.canvas_idle = self.gallery.state.screen == ScreenMode::Gallery;
        if saved_added.is_empty() {
            self.gallery.refresh_list();
        } else {
            self.spawn_apply_added_folders(saved_added);
        }
    }

    pub(super) fn open_gallery_without_launch_drawing(&mut self) {
        if !self.gallery.awaits_launch_drawing() {
            return;
        }
        self.gallery.state.open_last_view(&layer_ui::gallery::LastView::default());
        self.gallery.canvas_idle = self.drawing_tabs.startup_replaceable && !self.session.state().document_file.modified;
        self.publish_gallery_snapshot();
    }

    fn show_screen(&mut self, screen: ScreenMode) {
        if !self.gallery.is_enabled() {
            return;
        }
        self.gallery.settle_launch();
        if screen == ScreenMode::Canvas {
            self.gallery.closing_hero = None;
        }
        self.gallery.state.screen = screen;
        self.remember_last_view();
    }

    fn save_gallery_order(&mut self) {
        let order = self.gallery.state.order.clone();
        if let Ok(change) = self.session.dispatch(UiAction::SetGalleryOrder { order }) {
            self.batch_regions |= change.regions;
        }
    }

    fn remember_last_view(&mut self) {
        let view = self.gallery.state.last_view();
        if self.session.state().settings.last_view != view
            && let Ok(change) = self.session.dispatch(UiAction::SetGalleryLastView { view })
        {
            self.batch_regions |= change.regions;
        }
    }

    pub(super) fn gallery_untitled_number(&self, stack: Option<&str>, skip_tab: Option<u64>) -> u64 {
        let mut taken: Vec<String> = self
            .gallery
            .state
            .existing_names_in_scope(stack)
            .into_iter()
            .map(str::to_owned)
            .collect();
        for &tab_id in self.drawing_tabs.order() {
            if Some(tab_id) == skip_tab {
                continue;
            }
            if self.gallery.canvas_idle && tab_id == self.drawing_tabs.selected() {
                continue;
            }
            if let Some(tab) = self.gallery.tabs.get(&tab_id) {
                if tab.schedule.is_staged_untouched() {
                    continue;
                }
                if tab.stack_scope() != stack {
                    continue;
                }
            }
            if let Some(session) = self.drawing_tabs.session_for(&self.session, tab_id) {
                if let Some(name) = &session.state().document_file.unsaved_name {
                    taken.push(name.clone());
                } else if let Some(loc) = &session.state().document_file.location {
                    taken.push(layer_ui::gallery::capy_file_stem(&loc.name).to_owned());
                } else if let Some(tab) = session
                    .state()
                    .tabs
                    .iter()
                    .find(|t| t.id == tab_id.to_string())
                {
                    taken.push(tab.title.clone());
                }
            }
        }
        let refs: Vec<&str> = taken.iter().map(String::as_str).collect();
        next_untitled_number(&refs, &self.localization)
    }

    fn gallery_next_untitled_name(&self, stack: Option<&str>, skip_tab: Option<u64>) -> String {
        let number = self.gallery_untitled_number(stack, skip_tab);
        let mut args = FluentArgs::new();
        args.set("number", number);
        self.localization
            .format(MessageId::DOCUMENTS_UNTITLED_NUMBERED, &args)
    }

    pub(super) fn register_adopted_gallery_tab(&mut self, tab_id: u64) {
        if !self.gallery.is_enabled() {
            return;
        }
        let now_ms = self.monotonic_ms();
        let session = if tab_id == self.drawing_tabs.selected() {
            Some(self.session.as_mut())
        } else {
            self.drawing_tabs
                .entries
                .get_mut(&tab_id)
                .and_then(|entry| entry.parked.as_deref_mut())
        };
        let Some(session) = session else {
            return;
        };
        let identity = DocumentIdentity::of_session(session);
        let rev = session.engine().document().revision;
        let origin = session.state().document_file.origin.clone();
        let cp = session.document_checkpoint();
        let saved_cp = session.saved_checkpoint();
        let has_unsaved = session.has_unsaved_gallery_edits();
        let pending_import_source = session.pending_import_source().map(str::to_owned);
        let pending_import_mark_seen = session.pending_import_mark_seen();
        match origin {
            DocumentOrigin::Gallery { folder, entry } => {
                let schedule = if has_unsaved {
                    GallerySaveSchedule::for_recovered_dirty(Some(saved_cp), cp, now_ms)
                } else {
                    GallerySaveSchedule::for_opened(cp)
                };
                let mut tab =
                    GalleryTab::saved(identity, rev, GalleryRef { folder, entry }, None, schedule);
                tab.psd_first_save_source = pending_import_source;
                self.set_gallery_tab(tab_id, tab);
            }
            DocumentOrigin::GalleryPending => {
                let pending_import = session.is_pending_import();
                let schedule = if has_unsaved {
                    GallerySaveSchedule::for_recovered_dirty(None, cp, now_ms)
                } else if pending_import {
                    GallerySaveSchedule::for_pending_import(cp)
                } else {
                    GallerySaveSchedule::for_staged_blank(cp)
                };
                let mut tab = GalleryTab::pending(identity, rev, None, schedule);
                tab.psd_first_save_source = pending_import_source;
                tab.pending_psd_mark_seen = pending_import_mark_seen;
                self.set_gallery_tab(tab_id, tab);
                if has_unsaved || pending_import {
                    self.ensure_pending_gallery_tile(tab_id, wall_now_ms());
                }
            }
            DocumentOrigin::External => {}
        }
        self.gallery.canvas_idle = false;
    }

    pub(super) fn ensure_creating_gallery_tile(
        &mut self,
        order: Option<&layer_ui::NewDrawingOrder>,
    ) {
        if !self.gallery.is_enabled() {
            return;
        }
        if order.is_none()
            && self.gallery.state.pending_drawings.iter().any(|d| d.open_tab.is_none())
        {
            return;
        }
        let stack = self
            .gallery
            .pending_new_stack
            .as_ref()
            .and_then(|s| s.clone());
        self.gallery
            .state
            .pending_drawings
            .retain(|d| d.open_tab.is_some() || d.importing);
        let name = order
            .map(|o| o.name.clone())
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| self.gallery_next_untitled_name(stack.as_deref(), None));
        let canvas_size = order.map(|o| o.setup.extent());
        let save_folder = self.gallery.state.save_folder_id();
        let modified_ms = self.next_leaving_modified_ms(wall_now_ms());
        let drawing = GalleryDrawing {
            id: GalleryRef::pending(save_folder.clone(), 0),
            name,
            stack,
            canvas_size,
            modified_ms,
            bytes: 0,
            cloud: CloudState::Local,
            on_this_device: save_folder == FolderId::fallback(),
            open_tab: None,
            deleted_ms: None,
            original_stack: None,
            has_import_report: false,
            has_import_notes: false,
            importing: false,
        };
        self.gallery.state.pending_drawings.push(drawing);
    }

    pub(super) fn on_new_drawing_adopted_gallery(&mut self) {
        if !self.gallery.is_enabled() {
            return;
        }
        let tab_id = self.drawing_tabs.selected();
        if let Ok(change) = self.session.set_document_origin(DocumentOrigin::GalleryPending) {
            self.session.defer_publication(change);
        }
        self.gallery.state.creating_new = false;
        self.gallery
            .state
            .pending_drawings
            .retain(|d| d.open_tab.is_some() || d.importing);
        let stack = self.gallery.pending_new_stack.take().flatten();
        if self.session.state().document_file.unsaved_name.is_none() {
            let name = self.gallery_next_untitled_name(stack.as_deref(), Some(tab_id));
            self.session.name_new_drawing(&name);
        }
        let identity = DocumentIdentity::of_session(&self.session);
        let rev = self.session.engine().document().revision;
        let cp = self.session.document_checkpoint();
        let leaving_ms = self.next_leaving_modified_ms(wall_now_ms());
        let idle_now_ms = self.monotonic_ms();
        self.set_gallery_tab(
            tab_id,
            GalleryTab::pending(
                identity,
                rev,
                stack,
                GallerySaveSchedule::for_new_created(cp, idle_now_ms),
            ),
        );
        self.clear_gallery_hero_textures();
        self.ensure_pending_gallery_tile(tab_id, leaving_ms);
        self.show_opened_drawing();
    }

    pub(super) fn show_opened_drawing(&mut self) {
        if !self.gallery.is_enabled() {
            return;
        }
        self.gallery.canvas_idle = false;
        self.gallery.state.select_mode = false;
        self.gallery.state.clear_selection();
        self.gallery.state.rename = None;
        self.show_screen(ScreenMode::Canvas);
        self.publish_gallery_transition_now();
    }

    pub(super) fn on_pending_import_adopted_gallery(&mut self, psd_source_name: Option<String>) {
        if !self.gallery.is_enabled() {
            return;
        }
        let tab_id = self.drawing_tabs.selected();
        if let Ok(change) = self.session.set_document_origin(DocumentOrigin::GalleryPending) {
            self.session.defer_publication(change);
        }
        self.session.set_pending_import(true);
        self.gallery.state.creating_new = false;
        self.gallery.pending_new_stack = None;
        self.gallery
            .state
            .pending_drawings
            .retain(|d| d.open_tab.is_some() || d.importing);
        let identity = DocumentIdentity::of_session(&self.session);
        let doc = self.session.engine().document();
        let rev = doc.revision;
        let has_report = doc.import_report().is_some();
        let cp = self.session.document_checkpoint();
        self.session
            .set_pending_import_metadata(psd_source_name.clone(), has_report);
        let mut tab = GalleryTab::pending(
            identity,
            rev,
            None,
            GallerySaveSchedule::for_pending_import(cp),
        );
        tab.psd_first_save_source = psd_source_name;
        tab.pending_psd_mark_seen = has_report;
        self.set_gallery_tab(tab_id, tab);
        self.show_opened_drawing();
        self.checkpoint_recovery_soon();
    }

    pub(super) fn note_gallery_session_state(&mut self) {
        if !self.gallery.is_enabled() {
            return;
        }
        let creating = self.gallery.pending_new_stack.is_some()
            && self.session.new_drawing_view().is_none()
            && self.requests.busy();
        self.gallery.state.creating_new = creating;
        if self.gallery.pending_new_stack.is_some()
            && self.session.new_drawing_view().is_none()
            && !self.requests.busy()
        {
            self.gallery.pending_new_stack = None;
        }
        if self.session.engine().has_active_stroke() {
            let _ = self.ui_tx.send(UiMsg::App(CapyUiEvent::SnapScreenSwitch, Delivery::Inline));
        }
        let tab_id = self.drawing_tabs.selected();
        if self.gallery.canvas_idle || !self.session.state().document_file.origin.is_gallery() {
            return;
        }
        let identity = DocumentIdentity::of_session(&self.session);
        let cp = self.session.document_checkpoint();
        let rev = self.session.engine().document().revision;
        let modified = self.session.state().document_file.modified;
        let now_ms = self.monotonic_ms();
        let (was_untouched, rev_changed) = {
            let tab = self.ensure_gallery_tab_mut(tab_id, identity, cp, rev, modified, now_ms);
            if !modified && tab.schedule.is_staged_untouched() {
                return;
            }
            let was_untouched = tab.schedule.is_staged_untouched();
            let rev_changed = tab.last_revision != rev;
            tab.last_revision = rev;
            tab.schedule.note_edit(cp, now_ms);
            (was_untouched, rev_changed)
        };
        if rev_changed
            && cp == self.session.saved_checkpoint()
            && self.session.has_unsaved_gallery_edits()
            && let Some(tab) = self.gallery.tabs.get_mut(&tab_id)
        {
            tab.schedule.note_raster_edit(cp, now_ms);
        }
        if was_untouched && modified {
            self.gallery.canvas_idle = false;
            self.show_screen(ScreenMode::Canvas);
        }
    }

    fn refresh_gallery_snapshot_gpu(&mut self) {
        if let Ok(gpu) = self.session.engine().backend().snapshot_gpu() {
            self.gallery.snapshot_gpu = Some(gpu);
        }
    }

    pub(super) fn note_gallery_canvas_frame_ready(&mut self) {
        if self.gallery.is_enabled() {
            self.refresh_gallery_snapshot_gpu();
            if self.gallery.state.screen == ScreenMode::Canvas {
                self.reveal_gallery_canvas();
            }
        }
    }

    fn reveal_gallery_canvas(&mut self) {
        self.gallery.canvas_reveal = true;
        self.maybe_reveal_gallery_canvas();
    }

    pub(super) fn maybe_reveal_gallery_canvas(&mut self) {
        let glass_ready = self.session.engine().backend().glass_ready();
        if std::mem::replace(&mut self.gallery.glass_ready, glass_ready) != glass_ready {
            let _ = self.ui_tx.send(UiMsg::App(CapyUiEvent::GlassReady(glass_ready), Delivery::Inline));
        }
        if self.gallery.canvas_reveal && self.awaiting_document_frame.is_none() && self.session.engine().backend().drawing_complete() {
            self.gallery.canvas_reveal = false;
            let _ = self.ui_tx.send(UiMsg::App(CapyUiEvent::CanvasReady, Delivery::Inline));
        }
    }

    pub(super) fn publish_gallery_snapshot(&mut self) {
        let change = UiChange {
            revision: self.session.state().revision,
            regions: layer_ui::regions::HOST | layer_ui::regions::DOCUMENT,
            ..Default::default()
        };
        self.publish_snapshot(change, SnapshotSource::Action);
    }

    pub(super) fn service_gallery_requests(&mut self) -> Result<u32, String> {
        let mut actions = Vec::new();
        let mut regions = 0;
        while let Some((id, action)) = self
            .session
            .state()
            .requests
            .iter()
            .find_map(|req| match &req.kind {
                layer_ui::HostRequestKind::Gallery { action } => Some((req.id, action.clone())),
                _ => None,
            })
        {
            regions |= self
                .session
                .dispatch(UiAction::CompleteRequest { id, error: None })?
                .regions;
            actions.push(action);
        }
        let acted = !actions.is_empty();
        for action in actions {
            self.handle_gallery_action(action);
        }
        if acted {
            self.remember_last_view();
        }
        Ok(regions)
    }

    pub(super) fn handle_gallery_action(&mut self, action: GalleryAction) {
        if !self.gallery.is_enabled() {
            return;
        }
        match action {
            GalleryAction::OpenScreen => self.open_gallery_screen(),
            GalleryAction::ReturnToCanvas => {
                if self.gallery.can_return_to_canvas(self.drawing_tabs.order().len()) {
                    self.gallery.state.rename = None;
                    self.gallery.state.select_mode = false;
                    self.gallery.state.clear_selection();
                    self.show_screen(ScreenMode::Canvas);
                    self.publish_gallery_snapshot();
                    self.reveal_gallery_canvas();
                }
            }
            GalleryAction::SaveActive => {
                let discarded = self.session.discard_filter_trial();
                if discarded.regions != 0 || discarded.needs_present() {
                    self.publish_snapshot(discarded, SnapshotSource::Action);
                }
                let tab_id = self.drawing_tabs.selected();
                let started =
                    self.request_gallery_save_tab(tab_id, GallerySaveTrigger::ManualSave);
                if started {
                    if let Some(tab) = self.gallery.tabs.get_mut(&tab_id)
                        && tab.psd_first_save_source.is_some()
                    {
                        tab.pending_psd_first_save_notice = true;
                    }
                } else {
                    let saved_info = self.gallery.tabs.get_mut(&tab_id).and_then(|tab| {
                        let target_ref = tab.saved_ref()?.clone();
                        let source_name = tab.psd_first_save_source.take()?;
                        tab.pending_psd_first_save_notice = false;
                        Some((target_ref, source_name))
                    });
                    if let Some((target_ref, source_name)) = saved_info {
                        let current_name = self
                            .gallery
                            .state
                            .drawings
                            .iter()
                            .find(|d| d.id == target_ref)
                            .map(|d| d.name.clone());
                        self.raise_psd_first_save_notice(
                            tab_id,
                            &target_ref,
                            current_name.as_deref(),
                            &source_name,
                        );
                        self.checkpoint_recovery_soon();
                        self.publish_gallery_snapshot();
                    }
                }
            }
            GalleryAction::OpenDrawing { target } => self.open_gallery_drawing_with_report(target, false),
            GalleryAction::OpenImportReport { target } => {
                self.gallery.state.import_summary = self.gallery.queued_import_summaries.pop_front();
                self.open_gallery_drawing_with_report(target, true);
            }
            GalleryAction::CancelImport => {
                if let Some(active) = &self.gallery.active_import {
                    active.cancel.store(true, Ordering::Release);
                }
                if let Some(worker) = &self.gallery.import_worker {
                    worker.cancel();
                }
            }
            GalleryAction::ImportSummaryToggleGroup { group } => {
                if let Some(summary) = self.gallery.state.import_summary.as_mut() {
                    summary.toggle_group(group);
                    self.publish_gallery_snapshot();
                }
            }
            GalleryAction::ImportSummaryShowAll { group } => {
                if let Some(summary) = self.gallery.state.import_summary.as_mut() {
                    summary.show_all_group(group);
                    self.publish_gallery_snapshot();
                }
            }
            GalleryAction::ImportSummaryOpenDrawing { target, open_report } => {
                self.gallery.state.import_summary = self.gallery.queued_import_summaries.pop_front();
                self.open_gallery_drawing_with_report(target, open_report);
            }
            GalleryAction::ImportSummaryClose => {
                self.gallery.state.import_summary = self.gallery.queued_import_summaries.pop_front();
                self.publish_gallery_snapshot();
            }
            GalleryAction::EnterStack { name } => {
                self.gallery.state.route = GalleryRoute::Stack { name };
                self.gallery.state.rename = None;
                self.gallery.state.select_mode = false;
                self.gallery.state.clear_selection();
                self.publish_gallery_snapshot();
            }
            GalleryAction::EnterTrash => {
                self.gallery.state.route = GalleryRoute::Trash;
                self.gallery.state.rename = None;
                self.gallery.state.select_mode = false;
                self.gallery.state.clear_selection();
                self.publish_gallery_snapshot();
            }
            GalleryAction::LeaveStack => {
                self.gallery.state.route = match self.gallery.state.shown_stack().and_then(stack_parent) {
                    Some(parent) => GalleryRoute::Stack { name: parent.to_owned() },
                    None => GalleryRoute::Root,
                };
                self.gallery.state.rename = None;
                self.gallery.state.select_mode = false;
                self.gallery.state.clear_selection();
                self.publish_gallery_snapshot();
            }
            GalleryAction::SelectLocation { folder } => {
                self.gallery.state.active_location = folder;
                self.gallery.state.route = GalleryRoute::Root;
                self.gallery.state.rename = None;
                self.gallery.state.select_mode = false;
                self.gallery.state.clear_selection();
                self.publish_gallery_snapshot();
            }
            GalleryAction::CreateFolder { folder, name, parent } => {
                let target_folder = folder
                    .clone()
                    .unwrap_or_else(|| self.gallery.state.save_folder_id());
                if folder.is_some() {
                    self.gallery.state.active_location = folder;
                }
                let existing = self.gallery.state.child_stack_names(parent.as_deref());
                let refs: Vec<&str> = existing.iter().map(String::as_str).collect();
                let stack_name = name.unwrap_or_else(|| {
                    layer_ui::gallery::default_stack_name(&refs, &self.localization)
                });
                self.gallery.state.route = GalleryRoute::Stack { name: stack_join(parent.as_deref(), &stack_name) };
                self.gallery.state.rename = None;
                self.gallery.state.select_mode = false;
                self.gallery.state.clear_selection();
                self.publish_gallery_snapshot();
                self.run_gallery_mutation(
                    Vec::new(),
                    None,
                    false,
                    GalleryMutation::CreateFolder { folder: target_folder, parent, name: stack_name },
                );
            }
            GalleryAction::RemoveAddedFolder { folder } => {
                let mut saved = self.session.state().settings.gallery_added_folders.clone();
                if let Some(removed) = saved.iter().find(|entry| entry.id == folder) {
                    let token = removed.token.clone();
                    let used_by_primary = self
                        .gallery
                        .backend
                        .as_ref()
                        .is_some_and(|backend| backend.is_primary_folder_token(&token));
                    if !used_by_primary
                        && !saved.iter().any(|entry| entry.id != folder && entry.token == token)
                    {
                        self.gallery.platform.release_folder_access(&token);
                    }
                }
                saved.retain(|entry| entry.id != folder);
                self.apply_saved_added_folders(saved);
                self.gallery.state.folders.retain(|f| f.id != folder);
                if self.gallery.state.active_location.as_ref() == Some(&folder) {
                    self.gallery.state.active_location = None;
                    self.gallery.state.route = GalleryRoute::Root;
                }
                self.gallery.state.rename = None;
                self.gallery.state.select_mode = false;
                self.gallery.state.clear_selection();
                self.publish_gallery_snapshot();
            }
            GalleryAction::AddFolder => {
                self.open_add_folder_picker(None);
            }
            GalleryAction::ReconnectAddedFolder { folder } => {
                let token = self
                    .session
                    .state()
                    .settings
                    .gallery_added_folders
                    .iter()
                    .find(|entry| entry.id == folder)
                    .map(|entry| entry.token.clone());
                if let Some(token) = token {
                    let owner = self.gallery.owner.clone();
                    let folder_id = folder.clone();
                    self.gallery.platform.reconnect_folder_token(
                        &token,
                        Box::new(move |result| {
                            owner.send(OwnerMsg::Gallery(GalleryReply(
                                GalleryDone::AddedFolderTokenReconnected {
                                    folder: folder_id,
                                    granted: result.unwrap_or(false),
                                },
                            )));
                        }),
                    );
                } else {
                    self.open_add_folder_picker(Some(folder));
                }
            }
            GalleryAction::RevealCurrentFolder => {
                let active_id = self.gallery.state.save_folder_id();
                let stack = match &self.gallery.state.route {
                    GalleryRoute::Stack { name } => Some(name.as_str()),
                    _ => None,
                };
                if let Some(path) = self
                    .gallery
                    .backend
                    .as_ref()
                    .and_then(|backend| backend.folder_path(&active_id, stack))
                {
                    self.reveal_gallery_path(path);
                } else if let Some(first) = self
                    .gallery
                    .state
                    .visible_items()
                    .into_iter()
                    .find_map(|item| match item {
                        layer_ui::gallery::GalleryItem::Drawing(d) => Some(d.id),
                        layer_ui::gallery::GalleryItem::Stack(s) => s.cover.map(|thumb| thumb.id),
                        layer_ui::gallery::GalleryItem::Importable(file) => Some(file.id),
                    })
                {
                    self.reveal_gallery_target(first);
                }
            }
            GalleryAction::RevealStack { name } => {
                let active_id = self.gallery.state.save_folder_id();
                if let Some(path) = self
                    .gallery
                    .backend
                    .as_ref()
                    .and_then(|backend| backend.folder_path(&active_id, Some(&name)))
                {
                    self.reveal_gallery_path(path);
                } else if let Some(first) = self.gallery.state.drawings_within(&name).first().map(|d| d.id.clone()) {
                    self.reveal_gallery_target(first);
                }
            }
            GalleryAction::MoveToLocation { targets, folder } => {
                if !targets.is_empty() {
                    self.run_gallery_mutation(
                        Vec::new(),
                        None,
                        true,
                        GalleryMutation::MoveToLocation {
                            targets,
                            dest_folder: folder,
                            dest_stack: Some(String::new()),
                        },
                    );
                }
            }
            GalleryAction::CreateNew => {
                let stack = match &self.gallery.state.route {
                    GalleryRoute::Stack { name } => Some(name.clone()),
                    _ => None,
                };
                self.gallery.pending_new_stack = Some(stack);
                self.gallery.state.rename = None;
                self.gallery.state.select_mode = false;
                self.gallery.state.clear_selection();
                let (seq, now_ns) = (self.action_seq.get(), self.now_ns());
                self.handle_dispatch_async(
                    UiAction::Invoke { command: CommandId::NewDocument },
                    seq,
                    now_ns,
                    false,
                );
                self.flush_batch_snapshot();
            }
            GalleryAction::CreateQuick { preset } => {
                let stack = match &self.gallery.state.route {
                    GalleryRoute::Stack { name } => Some(name.clone()),
                    _ => None,
                };
                let name = self.gallery_next_untitled_name(stack.as_deref(), None);
                self.gallery.pending_new_stack = Some(stack);
                self.gallery.state.rename = None;
                self.gallery.state.select_mode = false;
                self.gallery.state.clear_selection();
                match self.session.create_quick_drawing(preset, self.screen, name) {
                    Ok(mut change) => {
                        self.dispatch_host_requests(&mut change);
                        self.pending_regions |= change.regions;
                        self.batch_regions |= change.regions;
                        self.batch_force_notify = true;
                        self.flush_batch_snapshot();
                    }
                    Err(error) => {
                        self.gallery.pending_new_stack = None;
                        self.surface_host_error(error);
                    }
                }
            }
            GalleryAction::Import => {
                let request = gallery_import_chooser(&self.localization);
                let _ = self.gallery.platform.choose_files(request, self.gallery.import_chosen(MessageId::GALLERY_ERROR_CHOOSER));
            }
            GalleryAction::ImportPhotos => {
                let _ = self.gallery.platform.choose_photos(
                    pick_photo_representation,
                    self.gallery.import_chosen(MessageId::GALLERY_ERROR_IMPORT),
                );
            }
            GalleryAction::ImportFile { target } => {
                if self.gallery.state.importables.iter().any(|file| file.id == target) {
                    self.gallery.state.open_import_file_prompt(target);
                    self.publish_gallery_snapshot();
                }
            }
            GalleryAction::ConfirmImportFile { id, target } => {
                if self.gallery.state.take_import_file_prompt(id, Some(&target)).is_some() {
                    self.publish_gallery_snapshot();
                    self.import_listed_gallery_file(target);
                }
            }
            GalleryAction::CancelImportFile { id } => {
                if self.gallery.state.take_import_file_prompt(id, None).is_some() {
                    self.publish_gallery_snapshot();
                }
            }
            GalleryAction::ChooseCopyFile { id } => {
                if self.gallery.state.take_copy_file_prompt(id).is_some() {
                    self.publish_gallery_snapshot();
                    if let Some((request, bytes)) = self.gallery.staged_copy.take() {
                        self.choose_gallery_copy(request, CopySource::Read(bytes));
                    }
                }
            }
            GalleryAction::CancelCopyFile { id } => {
                if self.gallery.state.take_copy_file_prompt(id).is_some() {
                    self.gallery.staged_copy = None;
                    self.publish_gallery_snapshot();
                }
            }
            GalleryAction::BeginRename { target } => {
                if self.gallery.state.begin_rename(target) {
                    self.publish_gallery_snapshot();
                }
            }
            GalleryAction::EditRename { id, text } => {
                if self.gallery.state.edit_rename(id, text, &self.localization) {
                    self.publish_gallery_snapshot();
                }
            }
            GalleryAction::CancelRename { id } => {
                if self.gallery.state.cancel_rename(id) {
                    self.publish_gallery_snapshot();
                }
            }
            GalleryAction::CommitRename { id } => self.commit_gallery_rename(id, false),
            GalleryAction::CommitRenameOnBlur { id } => self.commit_gallery_rename(id, true),
            GalleryAction::Duplicate { targets } => self.duplicate_gallery_targets(targets),
            GalleryAction::Stack { targets, into_stack } => {
                self.stack_gallery_targets(targets, into_stack);
            }
            GalleryAction::Unstack { targets } => self.unstack_gallery_targets(targets),
            GalleryAction::Delete { targets } => self.delete_gallery_targets(targets),
            GalleryAction::DeleteStack { name, location } => {
                if self.gallery.state.active_location != location {
                    return;
                }
                let targets: Vec<GalleryRef> = self
                    .gallery
                    .state
                    .drawings_within(&name)
                    .into_iter()
                    .map(|drawing| drawing.id.clone())
                    .collect();
                let dirs = self.gallery.state.stack_dirs_within(&name);
                self.run_gallery_mutation(
                    targets.clone(),
                    None,
                    true,
                    GalleryMutation::DeleteFolder { dirs, targets, now_ms: wall_now_ms() },
                );
            }
            GalleryAction::Restore { targets } => self.restore_gallery_targets(targets),
            GalleryAction::DeletePermanently { targets } => {
                self.delete_permanently_gallery_targets(targets);
            }
            GalleryAction::EmptyTrash => self.empty_gallery_trash(),
            GalleryAction::MoveToPrimary { targets } => self.move_gallery_targets_to_primary(targets),
            GalleryAction::MoveStackToPrimary { name, location } => {
                if self.gallery.state.active_location != location {
                    return;
                }
                let targets: Vec<GalleryRef> = self
                    .gallery
                    .state
                    .drawings_within(&name)
                    .into_iter()
                    .filter(|drawing| drawing.on_this_device)
                    .map(|drawing| drawing.id.clone())
                    .collect();
                if !targets.is_empty() {
                    self.move_gallery_targets_to_primary(targets);
                }
            }
            GalleryAction::Share { targets } => self.share_gallery_targets(targets),
            GalleryAction::RevealInFiles { target } => self.reveal_gallery_target(target),
            GalleryAction::ToggleSelectMode => {
                self.gallery.state.toggle_select_mode();
                self.publish_gallery_snapshot();
            }
            GalleryAction::ShowFiles { files } => {
                self.gallery.state.files = files;
                if let Ok(change) = self.session.dispatch(UiAction::SetGalleryFiles { files }) {
                    self.batch_regions |= change.regions;
                }
                self.publish_gallery_snapshot();
            }
            GalleryAction::Reorder { items, before } => {
                if self.gallery.state.reorder(&items, before.as_ref()) {
                    self.save_gallery_order();
                    self.publish_gallery_snapshot();
                }
            }
            GalleryAction::ToggleSelectFolder { name } => {
                self.gallery.state.toggle_select_folder(name);
                self.publish_gallery_snapshot();
            }
            GalleryAction::Ungroup { names, location } => {
                if self.gallery.state.active_location == location {
                    self.ungroup_gallery_folders(names);
                }
            }
            GalleryAction::StartSelecting { item } => {
                self.gallery.state.start_selecting(item);
                self.publish_gallery_snapshot();
            }
            GalleryAction::ToggleSelect { target } => {
                self.gallery.state.toggle_select(target);
                self.publish_gallery_snapshot();
            }
            GalleryAction::SelectAll => {
                self.gallery.state.select_all_visible();
                self.publish_gallery_snapshot();
            }
            GalleryAction::ClearSelection => {
                self.gallery.state.clear_selection();
                self.publish_gallery_snapshot();
            }
            GalleryAction::ReconnectFolder => {
                if self.gallery.capabilities.folder_picker {
                    let initial_folder = self
                        .gallery
                        .backend
                        .as_ref()
                        .and_then(|backend| backend.reconnect_initial_uri())
                        .map(|uri| FileHandle::new(UriFolderFile { uri }));
                    let request = FileChooserRequest {
                        mode: FileChooserMode::OpenFolder,
                        title: self.localization.text(MessageId::GALLERY_ACTION_CHOOSE_FOLDER),
                        accept_label: self.localization.text(MessageId::GALLERY_ACTION_CHOOSE_FOLDER),
                        filters: Vec::new(),
                        folder: initial_folder,
                    };
                    self.choose_folder(request, GalleryDone::ReconnectChosen);
                } else {
                    self.gallery.state.banner = None;
                    self.gallery.refresh_list();
                    self.publish_gallery_snapshot();
                }
            }
            GalleryAction::RetryFolder => {
                self.gallery.state.banner = None;
                self.gallery.refresh_list();
                self.publish_gallery_snapshot();
            }
            GalleryAction::DismissNotice => {
                self.gallery.state.safari_notice_dismissed = true;
                self.gallery.state.banner = None;
                self.publish_gallery_snapshot();
            }
        }
    }

    fn next_leaving_modified_ms(&self, now_ms: u64) -> u64 {
        self.gallery
            .state
            .drawings
            .iter()
            .chain(self.gallery.state.pending_drawings.iter())
            .map(|d| d.modified_ms)
            .max()
            .map_or(now_ms, |max_ms| now_ms.max(max_ms.saturating_add(1)))
    }

    fn prepare_leaving_gallery_tile(&mut self, tab_id: u64, leaving_ms: u64) -> Option<LeavingTile> {
        let saved_id = self
            .gallery
            .tabs
            .get(&tab_id)
            .and_then(GalleryTab::saved_ref)
            .cloned();
        if let Some(id) = saved_id {
            if let Some(existing) = self
                .gallery
                .state
                .drawings
                .iter_mut()
                .find(|d| d.id == id && d.deleted_ms.is_none())
            {
                let original_ms = existing.modified_ms;
                existing.modified_ms = leaving_ms;
                return Some(LeavingTile {
                    modified_ms: leaving_ms,
                    original_saved: Some((id, original_ms)),
                });
            }
            return Some(LeavingTile {
                modified_ms: leaving_ms,
                original_saved: Some((id, leaving_ms)),
            });
        }
        self.ensure_pending_gallery_tile(tab_id, leaving_ms);
        Some(LeavingTile {
            modified_ms: leaving_ms,
            original_saved: None,
        })
    }

    fn clear_gallery_hero_textures(&mut self) {
        self.gallery.closing_hero = None;
        let presented_id = TextureNamespace::TransitionHero.texture(0);
        let whole_id = TextureNamespace::TransitionHero.texture(1);
        self.host_textures.remove_extra(presented_id);
        self.host_textures.remove_extra(whole_id);
        let _ = self.ui_tx.send(UiMsg::App(
            CapyUiEvent::TransitionHeroPresented(None),
            Delivery::BeforeRender,
        ));
        let _ = self.ui_tx.send(UiMsg::App(
            CapyUiEvent::TransitionHeroWhole(None),
            Delivery::BeforeRender,
        ));
        let _ = self.comp_tx.send(CompMsg::HostTexturesChanged);
    }

    fn install_presented_gallery_hero(&mut self, tab_id: u64) {
        let document = self.session.engine().document().scene().artwork().id;
        let copy = self.session.engine().backend().copy_presented_paper(document);
        let _ = self.ui_tx.send(UiMsg::App(
            CapyUiEvent::TransitionHeroPending(copy.is_none()),
            Delivery::Inline,
        ));
        let Some(copy) = copy else {
            self.clear_gallery_hero_textures();
            return;
        };
        let presented_id = TextureNamespace::TransitionHero.texture(0);
        let whole_id = TextureNamespace::TransitionHero.texture(1);
        self.host_textures.set_extra(presented_id, copy.texture.clone());
        let _ = self.ui_tx.send(UiMsg::App(
            CapyUiEvent::TransitionHeroPresented(Some((presented_id, copy.placement))),
            Delivery::BeforeRender,
        ));
        if copy.matches_document {
            let save_folder = self.gallery.state.save_folder_id();
            let entry_key = self
                .gallery
                .tabs
                .get(&tab_id)
                .filter(|tab| tab.document_id() == document)
                .map(|tab| layer_ui_app::gallery_thumb_key(&tab.tile_ref(tab_id, &save_folder)))
                .unwrap_or(0);
            self.apply_gallery_whole_texture(tab_id, document, entry_key, copy.texture);
        } else {
            self.host_textures.remove_extra(whole_id);
            let _ = self.ui_tx.send(UiMsg::App(
                CapyUiEvent::TransitionHeroWhole(None),
                Delivery::BeforeRender,
            ));
            let _ = self.comp_tx.send(CompMsg::HostTexturesChanged);
        }
    }

    fn return_to_drawing_folder(&mut self) {
        if let Some(drawing) = self.session.state().document_file.origin.gallery_ref() {
            self.gallery.state.return_to_drawing_folder(&drawing);
        }
    }

    fn open_gallery_screen(&mut self) {
        let discarded = self.session.discard_filter_trial();
        if discarded.regions != 0 || discarded.needs_present() {
            self.publish_snapshot(discarded, SnapshotSource::Action);
        }
        self.abandon_content_touches();
        self.routed_blur();
        self.return_to_drawing_folder();
        self.gallery.state.rename = None;
        self.gallery.state.select_mode = false;
        self.gallery.state.clear_selection();
        let tab_id = self.drawing_tabs.selected();
        if self.session.state().document_file.origin.is_gallery() {
            self.note_gallery_session_state();
            let identity = DocumentIdentity::of_session(&self.session);
            let rev = self.session.engine().document().revision;
            let cp = self.session.document_checkpoint();
            let idle_now_ms = self.monotonic_ms();
            let wall_ms = wall_now_ms();
            let action = self
                .ensure_gallery_tab_mut(tab_id, identity, cp, rev, false, idle_now_ms)
                .schedule
                .leave_action(cp, idle_now_ms);
            match action {
                GalleryLeaveAction::DiscardBlankTab => {
                    if self.drawing_tabs.order().len() > 1 {
                        let _ = self.close_active_tab_inner(true, super::CanvasSwitchIntent::SurfaceOnly);
                        self.clear_gallery_tab_state(tab_id);
                    } else {
                        self.gallery.canvas_idle = true;
                        self.reset_navigator_host(true);
                        let _ = self.session.renderer_mut().set_navigator(None);
                        self.clear_gallery_tab_state(tab_id);
                        self.drawing_tabs.startup_replaceable = true;
                    }
                    self.clear_gallery_hero_textures();
                    self.show_screen(ScreenMode::Gallery);
                    self.publish_gallery_transition_now();
                    self.gallery.refresh_list();
                    self.checkpoint_recovery_soon();
                    return;
                }
                GalleryLeaveAction::KeepTabAndSave => {
                    let leaving_ms = self.next_leaving_modified_ms(wall_ms);
                    let leaving_tile = self.prepare_leaving_gallery_tile(tab_id, leaving_ms);
                    self.install_presented_gallery_hero(tab_id);
                    self.show_screen(ScreenMode::Gallery);
                    self.publish_gallery_transition_now();
                    self.capture_gallery_live_artwork(tab_id);
                    self.start_gallery_save_tab_with_leaving(
                        tab_id,
                        GallerySaveTrigger::LeaveToGallery,
                        leaving_tile,
                    );
                }
                GalleryLeaveAction::KeepTabWaitInFlight => {
                    let leaving_ms = self.next_leaving_modified_ms(wall_ms);
                    let leaving_tile = self.prepare_leaving_gallery_tile(tab_id, leaving_ms);
                    if let Some(in_flight) = self.gallery.active_write_for_document_mut(identity) {
                        in_flight.leaving_tile = leaving_tile;
                    }
                    self.install_presented_gallery_hero(tab_id);
                    self.show_screen(ScreenMode::Gallery);
                    self.publish_gallery_transition_now();
                    self.capture_gallery_live_artwork(tab_id);
                }
                GalleryLeaveAction::KeepTabClean => {
                    self.ensure_pending_gallery_tile(tab_id, wall_ms);
                    self.install_presented_gallery_hero(tab_id);
                    self.show_screen(ScreenMode::Gallery);
                    self.publish_gallery_transition_now();
                    self.capture_gallery_live_artwork(tab_id);
                }
            }
        } else {
            self.clear_gallery_hero_textures();
            self.show_screen(ScreenMode::Gallery);
            self.publish_gallery_transition_now();
        }
        self.gallery.refresh_list();
        self.checkpoint_recovery_soon();
    }

    fn ensure_pending_gallery_tile(&mut self, tab_id: u64, now_ms: u64) {
        let Some(tab) = self.gallery.tabs.get(&tab_id) else {
            return;
        };
        if tab.saved_ref().is_some() {
            return;
        }
        let stack = tab.pending_stack().map(str::to_owned);
        let name = if let Some(existing) = self
            .drawing_tabs
            .session_for(&self.session, tab_id)
            .and_then(|s| s.state().document_file.unsaved_name.clone())
        {
            existing
        } else {
            let generated = self.gallery_next_untitled_name(stack.as_deref(), Some(tab_id));
            if tab_id == self.drawing_tabs.selected() {
                self.session.name_new_drawing(&generated);
            }
            generated
        };
        let (canvas_size, has_import_report, has_import_notes) = self
            .drawing_tabs
            .session_for(&self.session, tab_id)
            .map_or((None, false, false), |s| {
                let doc = s.engine().document();
                (
                    Some(doc.composition().size),
                    doc.import_report().is_some(),
                    doc.has_import_notes(),
                )
            });
        let save_folder = self.gallery.state.save_folder_id();
        let pending_ref = GalleryRef::pending(save_folder.clone(), tab_id);
        let drawing = GalleryDrawing {
            id: pending_ref,
            name,
            stack,
            canvas_size,
            modified_ms: now_ms,
            bytes: 0,
            cloud: CloudState::Local,
            on_this_device: save_folder == FolderId::fallback(),
            open_tab: Some(tab_id),
            deleted_ms: None,
            original_stack: None,
            has_import_report,
            has_import_notes,
            importing: false,
        };
        self.gallery
            .state
            .pending_drawings
            .retain(|d| d.open_tab != Some(tab_id));
        self.gallery.state.pending_drawings.push(drawing);
    }

    fn capture_gallery_live_artwork(&mut self, tab_id: u64) {
        let document_id = self.session.engine().document().scene().artwork().id;
        let save_folder = self.gallery.state.save_folder_id();
        let entry_key = self
            .gallery
            .tabs
            .get(&tab_id)
            .filter(|tab| tab.document_id() == document_id)
            .map(|tab| layer_ui_app::gallery_thumb_key(&tab.tile_ref(tab_id, &save_folder)))
            .unwrap_or(0);
        let owner = self.gallery.owner.clone();
        self.session
            .engine()
            .backend()
            .capture_artwork(Box::new(move |texture| {
                owner.send(OwnerMsg::GalleryArtworkCaptured {
                    tab_id,
                    document_id,
                    entry_key,
                    texture,
                });
            }));
    }

    pub(super) fn on_gallery_artwork_captured(
        &mut self,
        tab_id: u64,
        document_id: PortableId,
        entry_key: u64,
        texture: Option<wgpu::Texture>,
    ) {
        if let Some(texture) = texture {
            self.apply_gallery_whole_texture(tab_id, document_id, entry_key, texture);
        } else if self.gallery.closing_hero == Some((tab_id, document_id)) {
            self.gallery.closing_hero = None;
        }
        let _ = self.ui_tx.send(UiMsg::App(
            CapyUiEvent::TransitionHeroPending(false),
            Delivery::Inline,
        ));
    }

    fn apply_gallery_whole_texture(
        &mut self,
        tab_id: u64,
        document_id: PortableId,
        entry_key: u64,
        texture: wgpu::Texture,
    ) {
        let mut updated = false;
        let matches_active = self.drawing_tabs.selected() == tab_id
            && self.session.engine().document().scene().artwork().id == document_id;
        let matches_closing = self.gallery.closing_hero == Some((tab_id, document_id))
            && self.gallery.state.screen == ScreenMode::Gallery;
        if matches_active || matches_closing {
            if matches_closing {
                self.gallery.closing_hero = None;
            }
            let whole_id = TextureNamespace::TransitionHero.texture(1);
            self.host_textures.set_extra(whole_id, texture.clone());
            let _ = self.ui_tx.send(UiMsg::App(
                CapyUiEvent::TransitionHeroWhole(Some(whole_id)),
                Delivery::BeforeRender,
            ));
            updated = true;
        }
        let matches_tab = entry_key != 0
            && self.drawing_tabs.order().contains(&tab_id)
            && self
                .gallery
                .tabs
                .get(&tab_id)
                .is_some_and(|tab| tab.document_id() == document_id);
        if matches_tab {
            let live_id = self.gallery.live_texture_id(document_id);
            let save_folder = self.gallery.state.save_folder_id();
            let (target_key, old_key) = {
                let tab = self.gallery.tabs.get_mut(&tab_id).unwrap();
                let current_key =
                    layer_ui_app::gallery_thumb_key(&tab.tile_ref(tab_id, &save_folder));
                let target_key = if current_key != 0 { current_key } else { entry_key };
                let old_key = tab.live_key_mut().replace(target_key);
                (target_key, old_key)
            };
            if let Some(old_key) = old_key
                && old_key != target_key
                && !self
                    .gallery
                    .tabs
                    .values()
                    .any(|tab| tab.live_key == Some(old_key))
            {
                let _ = self.ui_tx.send(UiMsg::App(
                    CapyUiEvent::GalleryLiveTexture { key: old_key, texture: None },
                    Delivery::BeforeRender,
                ));
            }
            self.host_textures.set_extra(live_id, texture);
            let _ = self.ui_tx.send(UiMsg::App(
                CapyUiEvent::GalleryLiveTexture {
                    key: target_key,
                    texture: Some(live_id),
                },
                Delivery::BeforeRender,
            ));
            updated = true;
        }
        if updated {
            let _ = self.comp_tx.send(CompMsg::HostTexturesChanged);
        }
    }

    fn set_gallery_tab(&mut self, tab_id: u64, tab: GalleryTab) {
        let next_doc = tab.document_id();
        let next_key = tab.live_key;
        if let Some(old) = self.gallery.tabs.insert(tab_id, tab)
            && (old.document_id() != next_doc || old.live_key != next_key)
        {
            self.release_tab_live_texture(old.document_id(), old.live_key);
        }
    }

    fn remove_gallery_tab(&mut self, tab_id: u64) {
        if let Some(old) = self.gallery.tabs.remove(&tab_id) {
            self.release_tab_live_texture(old.document_id(), old.live_key);
        }
    }

    fn ensure_gallery_tab_mut(
        &mut self,
        tab_id: u64,
        identity: DocumentIdentity,
        checkpoint: u64,
        revision: u64,
        modified: bool,
        now_ms: u64,
    ) -> &mut GalleryTab {
        if self
            .gallery
            .tabs
            .get(&tab_id)
            .is_some_and(|tab| tab.identity != identity)
        {
            self.remove_gallery_tab(tab_id);
        }
        self.gallery
            .ensure_tab_mut(tab_id, identity, checkpoint, revision, modified, now_ms)
    }

    fn release_tab_live_texture(&mut self, document_id: PortableId, live_key: Option<u64>) {
        let mut changed = false;
        let doc_still_open = self
            .gallery
            .tabs
            .values()
            .any(|tab| tab.document_id() == document_id);
        if !doc_still_open && let Some(slot) = self.gallery.live_slots.remove(&document_id) {
            self.host_textures
                .remove_extra(TextureNamespace::GalleryLive.texture(slot));
            changed = true;
        }
        if let Some(key) = live_key
            && !self.gallery.tabs.values().any(|tab| tab.live_key == Some(key))
        {
            let _ = self.ui_tx.send(UiMsg::App(
                CapyUiEvent::GalleryLiveTexture { key, texture: None },
                Delivery::BeforeRender,
            ));
            changed = true;
        }
        if changed {
            let _ = self.comp_tx.send(CompMsg::HostTexturesChanged);
        }
    }

    pub(super) fn clear_gallery_tab_state(&mut self, tab_id: u64) {
        self.gallery
            .state
            .pending_drawings
            .retain(|d| d.open_tab != Some(tab_id));
        self.remove_gallery_tab(tab_id);
    }

    pub(super) fn request_gallery_save_tab(
        &mut self,
        tab_id: u64,
        trigger: GallerySaveTrigger,
    ) -> bool {
        if !self.gallery.is_enabled() {
            return false;
        }
        let Some(session) = self.drawing_tabs.session_for(&self.session, tab_id) else {
            return false;
        };
        if !session.state().document_file.origin.is_gallery() {
            return false;
        }
        let identity = DocumentIdentity::of_session(session);
        let cp = session.document_checkpoint();
        let rev = session.engine().document().revision;
        let now_ms = self.monotonic_ms();
        let modified = session.state().document_file.modified;
        let disposition = {
            let tab = self.ensure_gallery_tab_mut(tab_id, identity, cp, rev, modified, now_ms);
            let disp = tab.schedule.request_write(trigger, cp, now_ms);
            if matches!(disp, GalleryWriteDisposition::Skip)
                && matches!(trigger, GallerySaveTrigger::ManualSave)
                && modified
            {
                GalleryWriteDisposition::WriteNow
            } else {
                disp
            }
        };
        match disposition {
            GalleryWriteDisposition::Skip => false,
            GalleryWriteDisposition::DeferUntilInFlightFinishes { wait_for_flush } => {
                if wait_for_flush
                    && let Some(in_flight) = self.gallery.active_write_for_document_mut(identity)
                {
                    in_flight.waits_for_flush = true;
                }
                true
            }
            GalleryWriteDisposition::WriteNow => {
                self.start_gallery_save_tab(tab_id, trigger)
            }
        }
    }

    fn start_gallery_save_tab(&mut self, tab_id: u64, trigger: GallerySaveTrigger) -> bool {
        self.start_gallery_save_tab_with_leaving(tab_id, trigger, None)
    }

    fn capture_gallery_write_for_tab(&self, tab_id: u64) -> Result<CapturedGalleryWrite, String> {
        let is_active = tab_id == self.drawing_tabs.selected();
        let session = self
            .drawing_tabs
            .session_for(&self.session, tab_id)
            .ok_or_else(|| self.localization.text(MessageId::COMMON_ACTION_FAILED).to_string())?;
        if !session.state().document_file.origin.is_gallery() {
            return Err(self.localization.text(MessageId::COMMON_ACTION_FAILED).to_string());
        }
        let (capture, token) = session.capture_gallery_save()?;
        let identity = DocumentIdentity::of_session(session);
        let doc = session.engine().document();
        let revision = doc.revision;
        let canvas_size = doc.composition().size;
        let has_import_report = doc.import_report().is_some();
        let has_import_notes = doc.has_import_notes();
        let context = is_active
            .then(|| session.engine().backend().capture_context())
            .transpose()?;
        let gpu = is_active
            .then(|| session.engine().backend().snapshot_gpu().ok())
            .flatten()
            .or_else(|| self.gallery.snapshot_gpu.clone());
        let expected_fp = session.destination_fingerprint().cloned();
        let existing_ref = self
            .gallery
            .tabs
            .get(&tab_id)
            .filter(|tab| tab.identity == identity)
            .and_then(GalleryTab::saved_ref)
            .cloned()
            .or_else(|| session.state().document_file.origin.gallery_ref());
        let stack = self
            .gallery
            .tabs
            .get(&tab_id)
            .filter(|tab| tab.identity == identity)
            .and_then(GalleryTab::pending_stack)
            .map(str::to_owned);
        let mark_seen_doc = self
            .gallery
            .tabs
            .get(&tab_id)
            .filter(|tab| tab.identity == identity)
            .and_then(|tab| tab.pending_psd_mark_seen.then_some(tab.document_id()));
        let desired_name = session
            .state()
            .document_file
            .unsaved_name
            .clone()
            .unwrap_or_else(|| self.gallery_next_untitled_name(stack.as_deref(), Some(tab_id)));
        Ok(CapturedGalleryWrite {
            tab_id,
            identity,
            capture,
            token,
            revision,
            canvas_size,
            has_import_report,
            has_import_notes,
            mark_seen_doc,
            context,
            gpu,
            existing_ref,
            expected_fp,
            stack,
            desired_name,
            save_folder: self.gallery.state.save_folder_id(),
            device_name: self.gallery.device_name.clone(),
        })
    }

    fn spawn_captured_gallery_write(
        &mut self,
        captured: CapturedGalleryWrite,
        waits_for_flush: bool,
        leaving_tile: Option<LeavingTile>,
        held_recovery: Option<u64>,
    ) -> bool {
        let (Some(lane), Some(backend)) = (&self.gallery.lane, &self.gallery.backend) else {
            return false;
        };
        let backend = Arc::clone(backend);
        let owner = self.gallery.owner.clone();
        let lane = Arc::clone(lane);
        let write_id = self.gallery.alloc_write_id();
        let CapturedGalleryWrite {
            tab_id,
            identity,
            mut capture,
            token,
            revision,
            canvas_size,
            has_import_report,
            has_import_notes,
            mark_seen_doc,
            context,
            gpu,
            existing_ref,
            expected_fp,
            stack,
            desired_name,
            save_folder,
            device_name,
        } = captured;
        let cp = token.edit_checkpoint();
        let original_name = existing_ref
            .as_ref()
            .map(|r| layer_ui::gallery::capy_file_stem(r.entry.file_name()).to_owned())
            .unwrap_or_else(|| desired_name.clone());
        if let Some(tab) = self
            .gallery
            .tabs
            .get_mut(&tab_id)
            .filter(|tab| tab.identity == identity)
        {
            tab.schedule.begin_write(cp);
        }
        self.gallery.in_flight_writes.insert(
            write_id,
            InFlightWrite {
                identity,
                target: existing_ref.clone(),
                original_name,
                checkpoint: cp,
                revision,
                canvas_size,
                waits_for_flush,
                leaving_tile,
                held_recovery,
                pending_closing: None,
            },
        );
        lane.request_async(
            || false,
            move || async move {
                let cancelled = AtomicBool::new(false);
                if let Some(context) = context
                    && let Ok(resolved) = context.resolve().await
                {
                    let _ = layer_canvas_host::render_thread::install_context(
                        resolved,
                        &mut capture,
                    );
                }
                let preview = match gpu {
                    Some(gpu) => gpu.package_preview_async(&capture, &cancelled).await,
                    None => None,
                };
                let preview_thumb = preview
                    .as_ref()
                    .map(|preview| decoded_thumb_from_preview(&preview.preview));
                let (write, packaged) = match gallery_package_writer(&capture, preview, cancelled).await {
                    Ok(prepared) => prepared,
                    Err(error) => {
                        return (
                            token,
                            Err(GalleryBackendError::Io(error)),
                            preview_thumb,
                        );
                    }
                };
                let target = match existing_ref {
                    Some(target) => target,
                    None => match backend
                        .create_unique_entry(&save_folder, stack.as_deref(), &desired_name)
                        .await
                    {
                        Ok(target) => target,
                        Err(error) => {
                            return (token, Err(error), preview_thumb);
                        }
                    },
                };
                let result = backend
                    .write_package(&target, expected_fp.as_ref(), &device_name, write)
                    .await;
                if let Ok(saved) = &result {
                    let meta = ThumbMeta { canvas_size: Some(canvas_size), has_import_report, has_import_notes };
                    backend.put_thumbnail(&saved.id, saved.modified_ms, saved.bytes, meta, packaged);
                }
                (token, result, preview_thumb)
            },
            move |outcome| {
                let (result, preview_thumb) = match outcome {
                    Outcome::Done((token, result, preview_thumb)) => (result.map(|saved| (saved, token)), preview_thumb),
                    Outcome::Cancelled => (Err(GalleryBackendError::Io("The drawing was not saved".into())), None),
                    Outcome::Failed(error) => (Err(GalleryBackendError::Io(error)), None),
                };
                owner.send(OwnerMsg::Gallery(GalleryReply(GalleryDone::Saved {
                    write_id,
                    tab_id,
                    identity,
                    checkpoint: cp,
                    canvas_size,
                    has_import_report,
                    has_import_notes,
                    mark_seen_doc,
                    result,
                    preview_thumb,
                })));
            },
        );
        true
    }

    fn start_gallery_save_tab_with_leaving(
        &mut self,
        tab_id: u64,
        trigger: GallerySaveTrigger,
        leaving_tile: Option<LeavingTile>,
    ) -> bool {
        if !self.gallery.is_enabled() {
            return false;
        }
        let Ok(captured) = self.capture_gallery_write_for_tab(tab_id) else {
            return false;
        };
        self.spawn_captured_gallery_write(
            captured,
            trigger.waits_for_flush(),
            leaving_tile,
            None,
        )
    }

    fn start_closing_gallery_write(&mut self, closing_tab: u64, leaving_tile: Option<LeavingTile>) -> bool {
        let held = self.hold_closing_recovery(closing_tab);
        match self.capture_gallery_write_for_tab(closing_tab) {
            Ok(captured) => {
                if !self.spawn_captured_gallery_write(captured, true, leaving_tile, held) {
                    self.session.notify_window(
                        self.localization.text(MessageId::COMMON_ACTION_FAILED).to_string(),
                    );
                }
            }
            Err(error) => self.session.notify_window(error),
        }
        held.is_some()
    }

    pub(super) fn flush_all_gallery_tabs(&mut self, trigger: GallerySaveTrigger) {
        if !self.gallery.is_enabled() {
            return;
        }
        self.note_gallery_session_state();
        let order = self.drawing_tabs.order().to_vec();
        for tab_id in order {
            self.request_gallery_save_tab(tab_id, trigger);
        }
    }

    pub(super) fn flush_outgoing_gallery_tab(&mut self, outgoing_tab: u64) {
        if !self.gallery.is_enabled() {
            return;
        }
        self.note_gallery_session_state();
        self.request_gallery_save_tab(outgoing_tab, GallerySaveTrigger::SwitchTab);
    }

    fn begin_closing_gallery_tab(&mut self, closing_tab: u64) -> bool {
        if !self.gallery.is_enabled() {
            return false;
        }
        self.note_gallery_session_state();
        let Some(session) = self.drawing_tabs.session_for(&self.session, closing_tab) else {
            return false;
        };
        if !session.state().document_file.origin.is_gallery() {
            return false;
        }
        let identity = DocumentIdentity::of_session(session);
        let cp = session.document_checkpoint();
        let rev = session.engine().document().revision;
        let modified = session.state().document_file.modified;
        let now_ms = self.monotonic_ms();
        let disposition = {
            let tab = self.ensure_gallery_tab_mut(closing_tab, identity, cp, rev, modified, now_ms);
            tab.schedule.request_write(GallerySaveTrigger::CloseTab, cp, now_ms)
        };
        match disposition {
            GalleryWriteDisposition::Skip => false,
            GalleryWriteDisposition::WriteNow => {
                let leaving_ms = self.next_leaving_modified_ms(wall_now_ms());
                let leaving_tile = self.prepare_leaving_gallery_tile(closing_tab, leaving_ms);
                self.start_closing_gallery_write(closing_tab, leaving_tile)
            }
            GalleryWriteDisposition::DeferUntilInFlightFinishes { .. } => {
                let leaving_ms = self.next_leaving_modified_ms(wall_now_ms());
                let leaving_tile = self.prepare_leaving_gallery_tile(closing_tab, leaving_ms);
                let Some(in_flight_id) = self.gallery.active_write_for_document(identity) else {
                    return self.start_closing_gallery_write(closing_tab, leaving_tile);
                };
                let held = self.hold_closing_recovery(closing_tab);
                let (in_flight_cp, in_flight_rev) = {
                    let w = &self.gallery.in_flight_writes[&in_flight_id];
                    (w.checkpoint, w.revision)
                };
                let needs_follow_up = cp != in_flight_cp || rev != in_flight_rev;
                let (follow_up, attach_held) = if needs_follow_up {
                    match self.capture_gallery_write_for_tab(closing_tab) {
                        Ok(captured) => (Some(Box::new(captured)), held),
                        Err(error) => {
                            self.session.notify_window(error);
                            (None, None)
                        }
                    }
                } else {
                    (None, held)
                };
                if let Some(in_flight) = self.gallery.in_flight_writes.get_mut(&in_flight_id) {
                    in_flight.waits_for_flush = true;
                    in_flight.held_recovery = attach_held;
                    in_flight.pending_closing = follow_up;
                    if let Some(next_leaving) = leaving_tile {
                        match in_flight.leaving_tile.as_mut() {
                            Some(existing) => existing.modified_ms = existing.modified_ms.max(next_leaving.modified_ms),
                            None => in_flight.leaving_tile = Some(next_leaving),
                        }
                    }
                }
                held.is_some()
            }
        }
    }

    fn preserve_departing_gallery_size(&mut self, closing_tab: u64) {
        let Some(session) = self.drawing_tabs.session_for(&self.session, closing_tab) else {
            return;
        };
        let size = session.engine().document().composition().size;
        if size[0] == 0 || size[1] == 0 {
            return;
        }
        let Some((id, saved_meta)) = self
            .gallery
            .tabs
            .get(&closing_tab)
            .and_then(|tab| tab.saved_ref().cloned().map(|id| (id, tab.saved_meta())))
        else {
            return;
        };
        let has_write = self.gallery.in_flight_writes.values().any(|w| {
            w.target.as_ref() == Some(&id)
                || w.pending_closing
                    .as_ref()
                    .and_then(|p| p.existing_ref.as_ref())
                    == Some(&id)
        });
        if has_write {
            return;
        }
        if let Some(existing) = self.gallery.state.drawings.iter_mut().find(|d| {
            d.id == id
                && d.deleted_ms.is_none()
                && saved_meta.is_none_or(|meta| meta == (d.modified_ms, d.bytes))
        }) && existing.canvas_size.is_none()
        {
            existing.canvas_size = Some(size);
        }
        self.gallery.departed_size = Some(DepartedCanvasSize { id, version: saved_meta, size });
    }

    pub(super) fn handle_closing_last_gallery_tab(&mut self, closing_tab: u64) -> bool {
        if !self.gallery.is_enabled() || !self.session.state().document_file.origin.is_gallery() {
            return false;
        }
        self.return_to_drawing_folder();
        let keep_recovery = self.begin_closing_gallery_tab(closing_tab);
        self.preserve_departing_gallery_size(closing_tab);
        let closing_doc_id = self.session.engine().document().scene().artwork().id;
        self.install_presented_gallery_hero(closing_tab);
        self.capture_gallery_live_artwork(closing_tab);
        self.clear_gallery_tab_state(closing_tab);
        self.gallery.closing_hero = Some((closing_tab, closing_doc_id));
        self.retire_last_gallery_tab_to_idle(closing_tab, keep_recovery);
        true
    }

    fn retire_last_gallery_tab_to_idle(&mut self, closing_tab: u64, keep_recovery: bool) {
        match layer_ui::startup_drawing(self.screen, &self.localization, self.memory_budget.clone()) {
            Ok(doc) => {
                match self.session.discard_closed_document(doc) {
                    Ok(change) => self.batch_regions |= change.regions,
                    Err(error) => {
                        self.gallery.closing_hero = None;
                        let _ = self.ui_tx.send(UiMsg::App(
                            CapyUiEvent::TransitionHeroPending(false),
                            Delivery::Inline,
                        ));
                        self.publish_document_close_reset();
                        self.surface_host_error(error);
                        return;
                    }
                }
                self.refresh_gallery_snapshot_gpu();
                self.drawing_tabs.startup_replaceable = true;
                self.gallery.canvas_idle = true;
                self.reset_navigator_host(true);
                let _ = self.session.renderer_mut().set_navigator(None);
                self.show_screen(ScreenMode::Gallery);
                if !keep_recovery {
                    self.take_recovered_tab(closing_tab, false);
                }
                self.gallery.refresh_list();
                self.publish_gallery_snapshot();
                self.checkpoint_recovery_soon();
            }
            Err(error) => {
                self.gallery.closing_hero = None;
                let _ = self.ui_tx.send(UiMsg::App(
                    CapyUiEvent::TransitionHeroPending(false),
                    Delivery::Inline,
                ));
                self.publish_document_close_reset();
                self.surface_host_error(error);
            }
        }
    }

    pub(super) fn flush_closing_gallery_tab_before_drop(&mut self, closing_tab: u64) -> bool {
        if !self.gallery.is_enabled() {
            return false;
        }
        let keep_recovery = self.begin_closing_gallery_tab(closing_tab);
        self.preserve_departing_gallery_size(closing_tab);
        self.clear_gallery_tab_state(closing_tab);
        keep_recovery
    }

    pub(super) fn request_gallery_thumbs(&mut self, requests: Arc<[GalleryThumb]>) {
        let gallery = &mut self.gallery;
        gallery.wanted_thumbs.clear();
        gallery.pending_thumbs.clear();
        for thumb in requests.iter() {
            let (key, stamp) = thumb_key(thumb);
            if gallery.wanted_thumbs.insert(key, stamp).is_none() {
                gallery.pending_thumbs.push_back(thumb.clone());
            }
        }
        let bound = thumb_bound(gallery.wanted_thumbs.len());
        let covered = !gallery.is_gallery_screen();
        let mut retained_bytes = gallery.wanted_thumbs.len() * (bound as usize) * (bound as usize) * 4;
        gallery.uploaded_thumbs.retain(|key, texture| {
            let wanted = gallery.wanted_thumbs.get(key);
            let fits = wanted.is_some_and(|&stamp| stamp == texture.stamp)
                || (covered && wanted.is_none() && {
                    let bytes = (texture.edge as usize) * (texture.edge as usize) * 4;
                    retained_bytes.saturating_add(bytes) <= THUMB_TEXTURE_BYTES && {
                        retained_bytes += bytes;
                        true
                    }
                });
            let keep = texture.edge <= bound && fits;
            if !keep {
                let _ = self.comp_tx.send(CompMsg::ReleaseTexture { texture_id: texture.texture_id });
            }
            keep
        });
        self.fill_gallery_thumbs();
    }

    pub(super) fn release_hidden_gallery_thumbs(&mut self) {
        if self.gallery.is_gallery_screen() {
            return;
        }
        let gallery = &mut self.gallery;
        gallery.uploaded_thumbs.retain(|key, texture| {
            let keep = gallery.wanted_thumbs.get(key) == Some(&texture.stamp);
            if !keep {
                let _ = self.comp_tx.send(CompMsg::ReleaseTexture { texture_id: texture.texture_id });
            }
            keep
        });
    }

    fn fill_gallery_thumbs(&mut self) {
        let gallery = &mut self.gallery;
        let (Some(lane), Some(backend)) = (&gallery.lane, &gallery.backend) else { return };
        let bound = thumb_bound(gallery.wanted_thumbs.len());
        while gallery.in_flight_thumbs.len() < THUMB_JOBS {
            let Some(thumb) = gallery.pending_thumbs.pop_front() else { break };
            let (key, stamp) = thumb_key(&thumb);
            if gallery.uploaded_thumbs.get(&key).is_some_and(|texture| texture.stamp == stamp)
                || gallery.state.unavailable_thumbs.get(&thumb.id) == Some(&(thumb.modified_ms, thumb.bytes))
                || !gallery.in_flight_thumbs.insert((key, stamp, bound))
            {
                continue;
            }
            let backend = backend.clone();
            let owner = gallery.owner.clone();
            let file = thumb.clone();
            lane.request_async(
                || false,
                move || async move {
                    let GalleryThumb { id, modified_ms, bytes } = file;
                    if layer_ui::gallery::listed_import_kind(id.entry.file_name()).is_some() {
                        let source = backend.read_image_source(&id, modified_ms, bytes).await.ok()?;
                        return match source {
                            ImageThumbSource::Cached(decoded) => Some((ImageThumbSource::Cached(fit_thumb(decoded, bound)?), None)),
                            other => Some((other, None)),
                        };
                    }
                    let (meta, decoded) = backend.read_thumbnail(&id, modified_ms, bytes).await.ok()??;
                    let source = match decoded {
                        Some(decoded) => ImageThumbSource::Cached(fit_thumb(decoded, bound)?),
                        None => ImageThumbSource::Unavailable,
                    };
                    Some((source, Some(meta)))
                },
                move |outcome| {
                    let (source, meta) = match outcome {
                        Outcome::Done(Some(read)) => read,
                        _ => (ImageThumbSource::Unavailable, None),
                    };
                    owner.send(OwnerMsg::Gallery(GalleryReply(GalleryDone::ImageSourceRead { thumb, bound, source, meta })));
                },
            );
        }
    }

    fn decode_image_thumbnail(&mut self, thumb: GalleryThumb, bound: u32, source: ImageThumbSource) {
        let owner = self.gallery.owner.clone();
        let reply = move |thumb, result| owner.send(OwnerMsg::Gallery(GalleryReply(GalleryDone::ThumbnailDecoded { thumb, bound, result })));
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(lane) = &self.gallery.import_lane {
            let decode = self.services.photo_preview_decoder();
            lane.request(
                || false,
                move || {
                    let preview = source.decode(decode)?;
                    let pixels = fit_thumb(decoded_thumb_from_preview(&preview), bound)?;
                    Some(LoadedThumb { pixels, cache: Some(ThumbImage::compact(&preview)) })
                },
                move |outcome| reply(thumb, match outcome {
                    Outcome::Done(result) => result,
                    Outcome::Cancelled | Outcome::Failed(_) => None,
                }),
            );
            return;
        }
        #[cfg(target_arch = "wasm32")]
        if let (Some(worker), ImageThumbSource::Encoded(mut opened)) = (&self.gallery.import_worker, source)
            && let Some(file) = (self.services.gallery_file_handle())(&mut opened).or_else(|| opened_gallery_handle(opened))
        {
            worker.request_file(
                || false,
                |request, file| {
                    let bound = u32::from_le_bytes(request.try_into().map_err(|_| "Invalid thumbnail size")?);
                    let meta = image_thumbnail_worker_job(file, bound)?;
                    Ok(ctk_runtime::platform::WorkerFileOutput { meta, buffers: Vec::new() })
                },
                bound.to_le_bytes().to_vec(), psd_worker::worker_input_file(&file),
                move |outcome| reply(thumb, match outcome {
                    Outcome::Done(output) => worker_thumb(output.meta),
                    Outcome::Cancelled | Outcome::Failed(_) => None,
                }),
            );
            return;
        }
        self.finish_gallery_thumb(thumb, bound, None);
    }

    fn note_gallery_drawing_meta(&mut self, thumb: &GalleryThumb, meta: ThumbMeta) {
        let Some(drawing) = self.gallery.state.drawings.iter_mut()
            .find(|d| d.id == thumb.id && d.modified_ms == thumb.modified_ms && d.bytes == thumb.bytes)
        else {
            return;
        };
        let read = (meta.canvas_size, meta.has_import_report, meta.has_import_notes);
        if (drawing.canvas_size, drawing.has_import_report, drawing.has_import_notes) != read {
            (drawing.canvas_size, drawing.has_import_report, drawing.has_import_notes) = read;
            self.batch_regions |= layer_ui::regions::HOST | layer_ui::regions::DOCUMENT;
        }
    }

    fn wants_thumb(&self, thumb: &GalleryThumb, bound: u32) -> bool {
        let (key, stamp) = thumb_key(thumb);
        self.gallery.wanted_thumbs.get(&key) == Some(&stamp) && bound == thumb_bound(self.gallery.wanted_thumbs.len())
    }

    fn finish_gallery_thumb(&mut self, thumb: GalleryThumb, bound: u32, result: Option<LoadedThumb>) {
        let (key, stamp) = thumb_key(&thumb);
        self.gallery.in_flight_thumbs.remove(&(key, stamp, bound));
        if self.wants_thumb(&thumb, bound) {
            let GalleryThumb { id, modified_ms, bytes } = thumb;
            if let Some(LoadedThumb { pixels, cache }) = result {
                let size = [pixels.width, pixels.height];
                if let (Some(image), Some(lane), Some(backend)) = (cache, &self.gallery.lane, &self.gallery.backend) {
                    let (backend, reference) = (backend.clone(), id.clone());
                    let meta = ThumbMeta { canvas_size: Some(size), ..ThumbMeta::default() };
                    lane.run(move || backend.put_thumbnail(&reference, modified_ms, bytes, meta, Some(image)));
                }
                if let Some(file) = self.gallery.state.importables.iter_mut().find(|f| f.id == id && f.modified_ms == modified_ms && f.bytes == bytes) {
                    file.preview_size = Some(size);
                }
                self.upload_gallery_decoded_thumb(&id, modified_ms, bytes, pixels);
            } else {
                let state = &mut self.gallery.state;
                let card = stack_parent(&id.entry.0) != state.shown_stack() && state.route != GalleryRoute::Trash;
                state.unavailable_thumbs.insert(id, (modified_ms, bytes));
                if card {
                    self.batch_regions |= layer_ui::regions::HOST | layer_ui::regions::DOCUMENT;
                }
            }
        }
        self.fill_gallery_thumbs();
    }

    pub(super) fn on_gallery_watched(&mut self) {
        if !self.gallery.is_enabled() {
            return;
        }
        self.gallery.check_directory_stamp();
    }

    pub(super) fn poll_gallery(&mut self, now_ns: u64) -> Option<u64> {
        if !self.gallery.is_enabled() {
            return None;
        }
        self.note_gallery_session_state();
        let now_ms = now_ns / MS_TO_NS;
        let mut earliest: Option<u64> = None;
        if !self.session.engine().has_active_stroke() {
            let order = self.drawing_tabs.order().to_vec();
            let mut due_tabs = Vec::new();
            for tab_id in order {
                let Some(session) = self.drawing_tabs.session_for(&self.session, tab_id) else {
                    continue;
                };
                if !session.state().document_file.origin.is_gallery() {
                    continue;
                }
                let cp = session.document_checkpoint();
                if let Some(due_ms) = self
                    .gallery
                    .tabs
                    .get(&tab_id)
                    .and_then(|tab| tab.schedule.next_due_ms(cp))
                {
                    if now_ms >= due_ms {
                        due_tabs.push(tab_id);
                    } else {
                        let deadline = due_ms.saturating_mul(MS_TO_NS);
                        earliest = Some(earliest.map_or(deadline, |cur| cur.min(deadline)));
                    }
                }
            }
            for tab_id in due_tabs {
                self.request_gallery_save_tab(tab_id, GallerySaveTrigger::IdlePause);
            }
        }
        if self.gallery.is_gallery_screen() {
            if self.gallery.next_poll_ns == 0 || now_ns >= self.gallery.next_poll_ns {
                self.gallery.next_poll_ns = now_ns.saturating_add(GALLERY_POLL_INTERVAL_NS);
                self.gallery.check_directory_stamp();
            }
            earliest = Some(earliest.map_or(self.gallery.next_poll_ns, |cur| {
                cur.min(self.gallery.next_poll_ns)
            }));
        }
        earliest
    }

    fn set_importing_gallery_tile(
        &mut self,
        batch_id: u64,
        name: String,
        stack: Option<String>,
        save_folder: FolderId,
    ) {
        if self.gallery.state.import_progress.as_ref().is_some_and(|progress| progress.quiet) {
            return;
        }
        self.gallery
            .state
            .pending_drawings
            .retain(|d| !d.importing);
        let modified_ms = self.next_leaving_modified_ms(wall_now_ms());
        let id = GalleryRef {
            folder: save_folder.clone(),
            entry: GalleryEntryId(format!(".pending-import-{batch_id}.capy")),
        };
        self.gallery.state.pending_drawings.push(GalleryDrawing {
            id,
            name,
            stack,
            canvas_size: None,
            modified_ms,
            bytes: 0,
            cloud: CloudState::Local,
            on_this_device: save_folder == FolderId::fallback(),
            open_tab: None,
            deleted_ms: None,
            original_stack: None,
            has_import_report: false,
            has_import_notes: false,
            importing: true,
        });
    }

    fn upload_gallery_decoded_thumb(
        &mut self,
        id: &GalleryRef,
        modified_ms: u64,
        bytes: u64,
        thumb: GalleryDecodedThumb,
    ) {
        let key = layer_ui_app::gallery_thumb_key(id);
        let stamp = ctk::hash_key((modified_ms, bytes));
        let gallery = &mut self.gallery;
        let bound = thumb_bound(gallery.wanted_thumbs.len());
        let edge = thumb.width.max(thumb.height);
        let spare = gallery.uploaded_thumbs.len() + gallery.wanted_thumbs.len() < layer_ui::gallery::THUMB_PREFETCH_LIMIT;
        if edge > bound || !gallery.wanted_thumbs.get(&key).map_or(spare, |&wanted| wanted == stamp) {
            return;
        }
        gallery.state.unavailable_thumbs.remove(id);
        let texture_id = TextureNamespace::GalleryThumb.texture(gallery.next_thumb_texture);
        gallery.next_thumb_texture = (gallery.next_thumb_texture + 1) % (1 << 24);
        if let Some(previous) = gallery.uploaded_thumbs.insert(key, GalleryTexture { stamp, texture_id, edge }) {
            let _ = self.comp_tx.send(CompMsg::ReleaseTexture { texture_id: previous.texture_id });
        }
        let _ = self.comp_tx.send(CompMsg::UploadTexture {
            key: TextureKey {
                namespace: TextureNamespace::GalleryThumb.id(),
                id: key,
                sub_id: (u64::from(thumb.width) << 32) | u64::from(thumb.height),
                revision: stamp,
            },
            pool: TexturePoolSpec::Direct { texture_id },
            width: thumb.width,
            height: thumb.height,
            rgba: thumb.rgba,
        });
    }

    fn upsert_gallery_drawing(&mut self, drawing: GalleryDrawing) {
        if let Some(existing) = self
            .gallery
            .state
            .drawings
            .iter_mut()
            .find(|existing| existing.id == drawing.id)
        {
            *existing = drawing;
        } else {
            self.gallery.state.drawings.push(drawing);
        }
    }

    fn persist_seen_import_reports(&self) {
        let (Some(path), Some(lane)) = (&self.gallery.seen_reports_path, &self.gallery.lane) else {
            return;
        };
        let Ok(bytes) = self.gallery.seen_import_reports.to_bytes() else {
            return;
        };
        let path = path.clone();
        lane.request(
            || false,
            move || {
                let _ = layer_core::package::session_store::atomic_replace(&path, &bytes);
            },
            |_| {},
        );
    }

    fn mark_import_report_seen(&mut self, document_id: PortableId) {
        if !self
            .gallery
            .seen_import_reports
            .mark_seen(document_id.to_string())
        {
            return;
        }
        self.persist_seen_import_reports();
    }

    pub(super) fn maybe_open_gallery_import_report(&mut self, force_open: bool) -> Option<UiChange> {
        let report = self.session.engine().document().import_report()?;
        if report.is_clean() {
            return None;
        }
        let document_id = self.session.engine().document().scene().artwork().id;
        let doc_key = document_id.to_string();
        if force_open || !self.gallery.seen_import_reports.contains(&doc_key) {
            self.mark_import_report_seen(document_id);
            let change = self.session.open_import_report();
            self.batch_regions |= change.regions;
            return Some(change);
        }
        None
    }

    fn raise_psd_first_save_notice(
        &mut self,
        tab_id: u64,
        target_ref: &GalleryRef,
        saved_name: Option<&str>,
        source_name: &str,
    ) {
        let location = self
            .gallery
            .state
            .folders
            .iter()
            .find(|folder| folder.id == target_ref.folder)
            .map(|folder| folder.label(&self.localization))
            .unwrap_or_else(|| self.localization.text(MessageId::GALLERY_TITLE).to_string());
        let orig_stem = source_name
            .rsplit_once('.')
            .map_or(source_name, |(stem, _)| stem);
        let orig_ext = source_name
            .rsplit_once('.')
            .map(|(_, ext)| ext)
            .filter(|ext| ext.eq_ignore_ascii_case("psd") || ext.eq_ignore_ascii_case("psb"))
            .unwrap_or("psd");
        let current_stem = saved_name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(orig_stem);
        let next_stem = unique_name(current_stem, &[orig_stem]);
        let suggested_name = format!("{next_stem}.{}", orig_ext.to_ascii_lowercase());
        if tab_id == self.drawing_tabs.selected() {
            self.session.clear_pending_import_source();
            self.session.raise_psd_first_save_notice(location, suggested_name);
        } else if let Some(entry) = self.drawing_tabs.entries.get_mut(&tab_id)
            && let Some(parked) = entry.parked.as_deref_mut()
        {
            parked.clear_pending_import_source();
            parked.raise_psd_first_save_notice(location, suggested_name);
        }
    }

    pub(super) fn import_gallery_files(&mut self, files: Vec<FileHandle>) {
        let classified = files.into_iter().map(|file| (file, None)).collect();
        self.import_gallery_files_classified(classified);
    }

    pub(super) fn import_gallery_files_classified(
        &mut self,
        files: Vec<(FileHandle, Option<GalleryImportFileKind>)>,
    ) {
        let stack = match &self.gallery.state.route {
            GalleryRoute::Stack { name } => Some(name.clone()),
            _ => None,
        };
        let save_folder = self.gallery.state.save_folder_id();
        self.import_gallery_files_into(files, save_folder, stack, ImportFinish::Summary);
    }

    pub(super) fn import_opened_pictures(&mut self, pictures: Vec<(FileHandle, Option<GalleryImportFileKind>)>) {
        let finish = if pictures.len() == 1 { ImportFinish::Open { tile: None } } else { ImportFinish::Summary };
        if finish == ImportFinish::Summary && self.gallery.state.screen == ScreenMode::Canvas {
            self.open_gallery_screen();
        }
        self.handle_gallery_action(GalleryAction::SelectLocation { folder: None });
        let save_folder = self.gallery.state.save_folder_id();
        self.import_gallery_files_into(pictures, save_folder, None, finish);
    }

    fn import_gallery_files_into(
        &mut self,
        files: Vec<(FileHandle, Option<GalleryImportFileKind>)>,
        save_folder: FolderId,
        stack: Option<String>,
        finish: ImportFinish,
    ) {
        if !self.gallery.is_enabled() {
            return;
        }
        let files: Vec<(FileHandle, Option<GalleryImportFileKind>)> = files
            .into_iter()
            .filter(|(file, _)| !is_system_import_file(file.name()))
            .collect();
        if files.is_empty() {
            return;
        }
        let queued = QueuedGalleryImport { files, stack, save_folder, finish };
        if self.gallery.active_import.is_some() {
            self.gallery.queued_imports.push_back(queued);
            return;
        }
        self.start_queued_gallery_import(queued);
    }

    fn add_starter_drawings(&mut self) {
        let files = self
            .services
            .starter_drawings()
            .iter()
            .rev()
            .map(|drawing| {
                let name = format!("{}.webp", self.localization.text(drawing.name));
                let file = MemoryGalleryFile { uri: name.clone(), name, bytes: Arc::from(drawing.webp) };
                (FileHandle::new(file), Some(GalleryImportFileKind::Image))
            })
            .collect();
        let primary = self.gallery.state.primary_folder_id();
        self.import_gallery_files_into(files, primary, None, ImportFinish::Quiet);
    }

    fn import_listed_gallery_file(&mut self, target: GalleryRef) {
        let Some(file) = self.gallery.state.importables.iter().find(|file| file.id == target).cloned() else {
            return;
        };
        let (Some(lane), Some(backend)) = (&self.gallery.lane, &self.gallery.backend) else {
            return;
        };
        self.gallery.opening = Some(target.clone());
        let backend = Arc::clone(backend);
        let owner = self.gallery.owner.clone();
        let failed = self.localization.text(MessageId::COMMON_ACTION_FAILED).to_string();
        let platform_handle = self.services.gallery_file_handle();
        lane.request_async(
            || false,
            move || async move {
                let mut opened = backend.open_import_file(&target).await.map_err(|error| error.to_string())?;
                platform_handle(&mut opened).or_else(|| opened_gallery_handle(opened)).ok_or(failed)
            },
            move |outcome| {
                let result = match outcome {
                    Outcome::Done(result) => result,
                    Outcome::Cancelled => return,
                    Outcome::Failed(reason) => Err(reason),
                };
                owner.send(OwnerMsg::Gallery(GalleryReply(GalleryDone::ListedFileOpened { file, result })));
            },
        );
        self.publish_gallery_snapshot();
    }

    fn finish_active_gallery_import(&mut self, batch_id: u64) -> Option<ActiveGalleryImport> {
        let finished = self.gallery.active_import.take_if(|active| active.batch_id == batch_id);
        if self
            .gallery
            .state
            .import_progress
            .as_ref()
            .is_some_and(|progress| progress.batch_id == batch_id)
        {
            self.gallery.state.import_progress = None;
        }
        self.gallery
            .state
            .pending_drawings
            .retain(|d| !d.importing);
        finished
    }

    fn start_next_queued_gallery_import(&mut self) {
        if self.gallery.active_import.is_some() {
            return;
        }
        if let Some(next) = self.gallery.queued_imports.pop_front() {
            self.start_queued_gallery_import(next);
        }
    }

    fn start_queued_gallery_import(&mut self, queued: QueuedGalleryImport) {
        self.refresh_gallery_snapshot_gpu();
        let Some(lane) = self
            .gallery
            .import_lane
            .as_ref()
            .or(self.gallery.lane.as_ref())
            .cloned()
        else {
            return;
        };
        let Some(backend) = self.gallery.backend.as_ref().map(Arc::clone) else {
            return;
        };
        let QueuedGalleryImport { files, stack, save_folder, finish } = queued;
        if files.is_empty() {
            return;
        }
        let owner = self.gallery.owner.clone();
        let decoder = super::requests::open_photo_decoder(self.services.as_ref());
        let mut policy = self.session.state().settings.photo_open;
        policy.missing_profile = layer_ui::MissingProfilePolicy::AssumeSrgb;
        let localization = self.localization.clone();
        let device_name = self.gallery.device_name.clone();
        let gpu = self.gallery.snapshot_gpu.clone();
        let import_worker = self.gallery.import_worker.clone();
        let yielder = lane.turn_yielder();

        let batch_id = self.gallery.next_import_batch_id;
        self.gallery.next_import_batch_id = self.gallery.next_import_batch_id.wrapping_add(1).max(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let total = files.len();
        let first_name = import_desired_name(files[0].0.name(), &localization);
        let quiet = finish == ImportFinish::Quiet;
        self.gallery.active_import = Some(ActiveGalleryImport {
            batch_id,
            cancel: Arc::clone(&cancel),
            stack: stack.clone(),
            save_folder: save_folder.clone(),
            finish,
        });
        self.gallery.state.import_progress = Some(GalleryImportProgressState {
            batch_id,
            completed: 0,
            total,
            current_name: first_name.clone(),
            quiet,
        });
        self.set_importing_gallery_tile(batch_id, first_name, stack.clone(), save_folder.clone());
        self.publish_gallery_snapshot();

        if total == 1 {
            let (file, preclassified) = files.into_iter().next().unwrap();
            lane.request_async(
                || false,
                move || async move {
                    let memory_budget = layer_core::MemoryBudget::process();
                    let runtime = GalleryImportRuntime {
                        worker: import_worker.as_ref(),
                        yielder,
                        memory_budget: &memory_budget,
                    };
                    import_single_gallery_file_classified(
                        backend.as_ref(),
                        &file,
                        preclassified,
                        &save_folder,
                        stack.as_deref(),
                        &device_name,
                        decoder,
                        policy,
                        gpu.as_ref(),
                        &runtime,
                        &localization,
                        &cancel,
                    )
                    .await
                },
                move |outcome| {
                    let result = match outcome {
                        Outcome::Done(result) => result,
                        Outcome::Cancelled => SingleGalleryImportResult::Cancelled,
                        Outcome::Failed(reason) => SingleGalleryImportResult::Failed {
                            reason,
                            access_banner: None,
                        },
                    };
                    owner.send(OwnerMsg::Gallery(GalleryReply(
                        GalleryDone::SingleImported {
                            batch_id,
                            result: Box::new(result),
                        },
                    )));
                },
            );
            return;
        }

        let file_names: Vec<String> = files.iter().map(|(file, _)| file.name().to_owned()).collect();
        let recorded = Arc::new(Mutex::new(Vec::<GalleryImportFileOutcome>::with_capacity(total)));
        let recorded_done = Arc::clone(&recorded);
        let step_owner = owner.clone();
        lane.request_async(
            || false,
            move || async move {
                let memory_budget = layer_core::MemoryBudget::process();
                let runtime = GalleryImportRuntime {
                    worker: import_worker.as_ref(),
                    yielder,
                    memory_budget: &memory_budget,
                };
                let mut outcomes = Vec::with_capacity(total);
                let mut was_cancelled = false;
                let mut access_banner = None;
                let record = |outcome: &GalleryImportFileOutcome| {
                    if let Ok(mut guard) = recorded.lock() {
                        guard.push(outcome.clone());
                    }
                };
                for (index, (file, preclassified)) in files.iter().enumerate() {
                    if cancel.load(Ordering::Relaxed) {
                        was_cancelled = true;
                        for (remaining, _) in &files[index..] {
                            let item = GalleryImportFileOutcome::Cancelled {
                                file_name: remaining.name().to_owned(),
                            };
                            record(&item);
                            outcomes.push(item);
                        }
                        break;
                    }
                    let outcome = import_batch_gallery_file_classified(
                        backend.as_ref(),
                        file,
                        *preclassified,
                        &save_folder,
                        stack.as_deref(),
                        &device_name,
                        decoder,
                        policy,
                        gpu.as_ref(),
                        &runtime,
                        &localization,
                        &cancel,
                    )
                    .await;
                    let next_name = files
                        .get(index + 1)
                        .map(|(next, _)| import_desired_name(next.name(), &localization));
                    match outcome {
                        BatchFileStep::Done {
                            outcome,
                            drawing,
                            preview_thumb,
                        } => {
                            if matches!(outcome, GalleryImportFileOutcome::Cancelled { .. }) {
                                was_cancelled = true;
                            }
                            record(&outcome);
                            outcomes.push(outcome);
                            step_owner.send(OwnerMsg::Gallery(GalleryReply(
                                GalleryDone::ImportStep {
                                    batch_id,
                                    completed: index + 1,
                                    total,
                                    next_name: (!was_cancelled).then_some(next_name).flatten(),
                                    finished_drawing: drawing.map(|d| *d),
                                    preview_thumb,
                                },
                            )));
                            if was_cancelled {
                                for (remaining, _) in &files[index + 1..] {
                                    let item = GalleryImportFileOutcome::Cancelled {
                                        file_name: remaining.name().to_owned(),
                                    };
                                    record(&item);
                                    outcomes.push(item);
                                }
                                break;
                            }
                        }
                        BatchFileStep::StopBatch {
                            file_name,
                            reason,
                            access,
                        } => {
                            access_banner = access;
                            let first = GalleryImportFileOutcome::Failed {
                                file_name,
                                reason: reason.clone(),
                            };
                            record(&first);
                            outcomes.push(first);
                            for (remaining, _) in &files[index + 1..] {
                                let item = GalleryImportFileOutcome::Failed {
                                    file_name: remaining.name().to_owned(),
                                    reason: reason.clone(),
                                };
                                record(&item);
                                outcomes.push(item);
                            }
                            break;
                        }
                    }
                }
                (
                    GalleryImportBatchResult {
                        files: outcomes,
                        cancelled: was_cancelled,
                    },
                    access_banner,
                )
            },
            move |outcome| {
                let (result, access_banner) =
                    settle_batch_import_outcome(outcome, &recorded_done, &file_names);
                owner.send(OwnerMsg::Gallery(GalleryReply(GalleryDone::Imported {
                    batch_id,
                    result,
                    access_banner,
                })));
            },
        );
    }

    fn open_gallery_drawing_with_report(&mut self, target: GalleryRef, open_report: bool) {
        if target.is_pending() {
            let tab_id = self
                .gallery
                .tab_for_ref(&target)
                .or_else(|| pending_tab_id_from_ref(&target).filter(|id| self.drawing_tabs.order().contains(id)));
            if let Some(tab_id) = tab_id {
                self.gallery.canvas_idle = false;
                if tab_id != self.drawing_tabs.selected()
                    && let Err(error) = self.select_drawing_tab(&tab_id.to_string())
                {
                    self.report_tab_switch_failure(error);
                    return;
                }
                self.maybe_open_gallery_import_report(open_report);
                self.show_screen(ScreenMode::Canvas);
                self.publish_gallery_transition_now();
                self.publish_gallery_snapshot();
                self.reveal_gallery_canvas();
            }
            return;
        }
        if let Some(drawing) = self.gallery.state.drawings.iter().find(|d| d.id == target) {
            if drawing.deleted_ms.is_some() || drawing.importing {
                return;
            }
            match drawing.cloud {
                CloudState::Evicted => {
                    if let (Some(lane), Some(backend)) = (&self.gallery.lane, &self.gallery.backend) {
                        let backend = Arc::clone(backend);
                        let target = target.clone();
                        let owner = self.gallery.owner.clone();
                        lane.request_async(
                            || false,
                            move || async move {
                                backend.start_download(&target).await.map_err(|e| e.to_string())
                            },
                            move |outcome| {
                                if let Outcome::Done(result) = outcome {
                                    owner.send(OwnerMsg::Gallery(GalleryReply(
                                        GalleryDone::PlatformOp(result),
                                    )));
                                }
                            },
                        );
                    }
                    return;
                }
                CloudState::Downloading { .. } => return,
                _ => {}
            }
        }
        if let Some(tab_id) = self.gallery.tab_for_ref(&target)
            && let Some((tab_identity, dirty, expected_fp)) = self
                .drawing_tabs
                .session_for(&self.session, tab_id)
                .map(|session| {
                    let cp = session.document_checkpoint();
                    let is_dirty = session.state().document_file.modified
                        || self
                            .gallery
                            .tabs
                            .get(&tab_id)
                            .is_some_and(|tab| tab.schedule.is_dirty(cp));
                    (DocumentIdentity::of_session(session), is_dirty, session.destination_fingerprint().cloned())
                })
        {
            let current_meta = self
                .gallery
                .state
                .drawings
                .iter()
                .find(|d| d.id == target)
                .map(|d| (d.modified_ms, d.bytes));
            let saved_meta = self.gallery.tabs.get(&tab_id).and_then(GalleryTab::saved_meta);
            let unchanged = match (current_meta, saved_meta) {
                (Some(current), Some(saved)) => current == saved,
                (Some(_), None) | (None, _) => false,
            };
            if dirty || unchanged {
                if tab_id != self.drawing_tabs.selected()
                    && let Err(error) = self.select_drawing_tab(&tab_id.to_string())
                {
                    self.report_tab_switch_failure(error);
                    return;
                }
                self.gallery.canvas_idle = false;
                self.maybe_open_gallery_import_report(open_report);
                self.show_screen(ScreenMode::Canvas);
                self.publish_gallery_transition_now();
                self.publish_gallery_snapshot();
                self.reveal_gallery_canvas();
                return;
            }
            let Some(lane) = self.gallery.open_lane_after_writes(&target, open_report) else {
                return;
            };
            if let Some(backend) = &self.gallery.backend {
                let backend = Arc::clone(backend);
                let owner = self.gallery.owner.clone();
                let target_clone = target.clone();
                self.gallery.opening = Some(target.clone());
                lane.request_async(
                    || false,
                    move || async move {
                        let observed = backend.observe_file(&target_clone, expected_fp.as_ref()).await;
                        resolve_open_conflict(dirty, expected_fp.as_ref(), &observed)
                    },
                    move |outcome| {
                        if let Outcome::Done(action) = outcome {
                            owner.send(OwnerMsg::Gallery(GalleryReply(GalleryDone::OpenChecked {
                                target,
                                tab_id,
                                tab_identity,
                                open_report,
                                action,
                            })));
                        }
                    },
                );
                return;
            }
        }
        self.spawn_gallery_open(target, None, open_report);
    }

    fn spawn_gallery_open(&mut self, target: GalleryRef, reload_tab: Option<(u64, DocumentIdentity)>, open_report: bool) {
        let (Some(lane), Some(backend)) = (self.gallery.open_lane_after_writes(&target, open_report), &self.gallery.backend) else {
            return;
        };
        let backend = Arc::clone(backend);
        let owner = self.gallery.owner.clone();
        let decoder = super::requests::open_photo_decoder(self.services.as_ref());
        let policy = self.session.state().settings.photo_open;
        let localization = self.localization.clone();
        let worker = self.gallery.import_worker.clone();
        let platform_handle = self.services.gallery_file_handle();
        let yielder = lane.turn_yielder();
        self.gallery.opening = Some(target.clone());
        lane.request_async(
            || false,
            move || async move {
                read_gallery_drawing(backend.as_ref(), target, worker.as_ref(), platform_handle, decoder, policy, &localization, yielder).await
            },
            move |outcome| {
                match outcome {
                    Outcome::Done(Ok((target, document, location, fingerprint, modified_ms, bytes))) => {
                        owner.send(OwnerMsg::Gallery(GalleryReply(GalleryDone::Opened {
                            target,
                            reload_tab,
                            open_report,
                            result: Ok(Box::new(OpenedGalleryDrawing {
                                document,
                                location,
                                fingerprint,
                                modified_ms,
                                bytes,
                            })),
                        })));
                    }
                    Outcome::Done(Err(error)) => {
                        owner.send(OwnerMsg::Gallery(GalleryReply(GalleryDone::Opened {
                            target: GalleryRef {
                                folder: FolderId::primary(),
                                entry: GalleryEntryId("unknown".into()),
                            },
                            reload_tab,
                            open_report,
                            result: Err(error),
                        })));
                    }
                    Outcome::Failed(error) => {
                        owner.send(OwnerMsg::Gallery(GalleryReply(GalleryDone::Opened {
                            target: GalleryRef {
                                folder: FolderId::primary(),
                                entry: GalleryEntryId("unknown".into()),
                            },
                            reload_tab,
                            open_report,
                            result: Err(error),
                        })));
                    }
                    Outcome::Cancelled => {}
                }
            },
        );
    }

    fn run_gallery_mutation(
        &mut self,
        close_tabs: Vec<GalleryRef>,
        renamed_stack: Option<(Option<FolderId>, String, String)>,
        clear_selection: bool,
        mutation: GalleryMutation,
    ) {
        let (Some(lane), Some(backend)) = (&self.gallery.lane, &self.gallery.backend) else {
            return;
        };
        let backend = Arc::clone(backend);
        let owner = self.gallery.owner.clone();
        self.gallery.mutations_in_flight += 1;
        lane.request_async(
            || false,
            move || async move {
                match mutation {
                    GalleryMutation::RenameDrawing { id, new_name } => {
                        backend.rename_drawing(&id, &new_name).await.map(|next| vec![(id, next)])
                    }
                    GalleryMutation::RenameStack { location, old_name, new_name } => {
                        backend.rename_stack(location.as_ref(), &old_name, &new_name).await
                    }
                    GalleryMutation::Duplicate { targets, dest_folder } => {
                        for target in &targets {
                            backend.duplicate_drawing(target, &dest_folder).await?;
                        }
                        Ok(Vec::new())
                    }
                    GalleryMutation::MoveToStack { targets, stack_name } => {
                        backend.move_to_stack(&targets, &stack_name).await
                    }
                    GalleryMutation::Unstack { targets } => backend.unstack(&targets).await,
                    GalleryMutation::Ungroup { folders } => {
                        let mut remaps = Vec::new();
                        for (folder, path) in &folders {
                            remaps.extend(backend.ungroup_folder(folder, path).await?);
                        }
                        Ok(remaps)
                    }
                    GalleryMutation::MoveToTrash { targets, now_ms } => {
                        backend.move_to_trash(&targets, now_ms).await
                    }
                    GalleryMutation::RestoreFromTrash { targets } => {
                        backend.restore_from_trash(&targets).await
                    }
                    GalleryMutation::DeletePermanently { targets } => {
                        backend.delete_permanently(&targets).await.map(|()| Vec::new())
                    }
                    GalleryMutation::EmptyTrash => backend.empty_trash().await.map(|()| Vec::new()),
                    GalleryMutation::MoveToPrimary { targets } => {
                        backend.move_to_primary(&targets).await
                    }
                    GalleryMutation::CreateFolder { folder, parent, name } => {
                        backend.create_folder(&folder, parent.as_deref(), &name).await.map(|_| Vec::new())
                    }
                    GalleryMutation::DeleteFolder { dirs, targets, now_ms } => {
                        let remaps = if targets.is_empty() { Vec::new() } else { backend.move_to_trash(&targets, now_ms).await? };
                        for (folder, path) in &dirs {
                            let removed = backend.delete_empty_folder(folder, path).await;
                            if targets.is_empty() {
                                removed?;
                            }
                        }
                        Ok(remaps)
                    }
                    GalleryMutation::MoveToLocation { targets, dest_folder, dest_stack } => {
                        backend
                            .move_to_location(&targets, &dest_folder, dest_stack.as_deref())
                            .await
                    }
                    GalleryMutation::ReconnectFolder { uri, name } => {
                        backend.reconnect_folder(&uri, &name).await.map(|()| Vec::new())
                    }
                }
            },
            move |outcome| {
                let result = match outcome {
                    Outcome::Done(result) => result,
                    Outcome::Cancelled => return,
                    Outcome::Failed(error) => Err(GalleryBackendError::Io(error)),
                };
                owner.send(OwnerMsg::Gallery(GalleryReply(GalleryDone::Mutated {
                    result,
                    close_tabs,
                    renamed_stack,
                    clear_selection,
                })));
            },
        );
    }

    fn commit_gallery_rename(&mut self, id: u64, focus_left: bool) {
        let Some(draft) = self
            .gallery
            .state
            .rename
            .as_ref()
            .filter(|draft| draft.id == id)
            .cloned()
        else {
            return;
        };
        let valid = match self
            .gallery
            .state
            .validate_rename(&draft.target, &draft.text, &self.localization)
        {
            Ok(name) if name == self.gallery.state.current_name(&draft.target) => {
                self.gallery.state.rename = None;
                self.publish_gallery_snapshot();
                return;
            }
            Ok(name) => name,
            Err(error) if focus_left => {
                self.gallery.state.rename = None;
                self.session.notify_window(error);
                self.publish_gallery_snapshot();
                return;
            }
            Err(error) => {
                if let Some(rename) = self.gallery.state.rename.as_mut() {
                    rename.error = Some(error);
                }
                self.publish_gallery_snapshot();
                return;
            }
        };
        self.gallery.state.rename = None;
        self.publish_gallery_snapshot();
        match draft.target {
            RenameTarget::Drawing(id) => {
                self.run_gallery_mutation(
                    Vec::new(),
                    None,
                    false,
                    GalleryMutation::RenameDrawing { id, new_name: valid },
                );
            }
            RenameTarget::Stack { name: old_name, location } => {
                if location != self.gallery.state.active_location {
                    return;
                }
                let renamed_stack = Some((location.clone(), old_name.clone(), stack_join(stack_parent(&old_name), &valid)));
                self.run_gallery_mutation(
                    Vec::new(),
                    renamed_stack,
                    false,
                    GalleryMutation::RenameStack { location, old_name, new_name: valid },
                );
            }
        }
    }

    fn duplicate_gallery_targets(&mut self, targets: Vec<GalleryRef>) {
        let dest_folder = self.gallery.state.save_folder_id();
        self.duplicate_gallery_into(targets, dest_folder);
    }

    fn duplicate_gallery_into(&mut self, targets: Vec<GalleryRef>, dest_folder: FolderId) {
        if self.gallery.writes_to_any(&targets) {
            return self.gallery.hold_read(HeldRead::Duplicate { targets, dest_folder });
        }
        self.run_gallery_mutation(
            Vec::new(),
            None,
            true,
            GalleryMutation::Duplicate { targets, dest_folder },
        );
    }

    fn stack_gallery_targets(&mut self, targets: Vec<GalleryRef>, into_stack: Option<String>) {
        if targets.is_empty() {
            return;
        }
        let stack_name = into_stack.unwrap_or_else(|| {
            let shown = self.gallery.state.shown_stack();
            let existing = self.gallery.state.child_stack_names(shown);
            let refs: Vec<&str> = existing.iter().map(String::as_str).collect();
            stack_join(shown, &default_stack_name(&refs, &self.localization))
        });
        self.run_gallery_mutation(
            Vec::new(),
            None,
            true,
            GalleryMutation::MoveToStack { targets, stack_name },
        );
    }

    fn ungroup_gallery_folders(&mut self, names: Vec<String>) {
        let mut folders = Vec::new();
        let mut ordered = false;
        for name in names {
            ordered |= self.gallery.state.ungroup_order(&name);
            folders.extend(self.gallery.state.stack_folders(&name).into_iter().map(|folder| (folder, name.clone())));
        }
        if folders.is_empty() {
            return;
        }
        if ordered {
            self.save_gallery_order();
        }
        self.run_gallery_mutation(Vec::new(), None, true, GalleryMutation::Ungroup { folders });
    }

    fn unstack_gallery_targets(&mut self, targets: Vec<GalleryRef>) {
        self.run_gallery_mutation(Vec::new(), None, true, GalleryMutation::Unstack { targets });
    }

    fn delete_gallery_targets(&mut self, targets: Vec<GalleryRef>) {
        if targets.is_empty() {
            return;
        }
        let close_tabs = targets.clone();
        let now_ms = wall_now_ms();
        self.run_gallery_mutation(
            close_tabs,
            None,
            true,
            GalleryMutation::MoveToTrash { targets, now_ms },
        );
    }

    fn restore_gallery_targets(&mut self, targets: Vec<GalleryRef>) {
        self.run_gallery_mutation(
            Vec::new(),
            None,
            true,
            GalleryMutation::RestoreFromTrash { targets },
        );
    }

    fn delete_permanently_gallery_targets(&mut self, targets: Vec<GalleryRef>) {
        let close_tabs = targets.clone();
        self.run_gallery_mutation(
            close_tabs,
            None,
            true,
            GalleryMutation::DeletePermanently { targets },
        );
    }

    fn empty_gallery_trash(&mut self) {
        self.run_gallery_mutation(Vec::new(), None, true, GalleryMutation::EmptyTrash);
    }

    fn move_gallery_targets_to_primary(&mut self, targets: Vec<GalleryRef>) {
        self.run_gallery_mutation(
            Vec::new(),
            None,
            true,
            GalleryMutation::MoveToPrimary { targets },
        );
    }

    fn share_gallery_targets(&mut self, targets: Vec<GalleryRef>) {
        if targets.is_empty() {
            return;
        }
        if self.gallery.writes_to_any(&targets) {
            return self.gallery.hold_read(HeldRead::Share(targets));
        }
        let (Some(lane), Some(backend)) = (&self.gallery.lane, &self.gallery.backend) else {
            return;
        };
        let owner = self.gallery.owner.clone();
        if self.gallery.capabilities.share_files {
            let backend = Arc::clone(backend);
            lane.request_async(
                || false,
                move || async move {
                    let mut handles = Vec::with_capacity(targets.len());
                    for target in targets {
                        if let Ok(opened) = backend.open_file(&target).await
                            && let Some(handle) = opened_gallery_handle(opened)
                        {
                            handles.push(handle);
                        }
                    }
                    handles
                },
                move |outcome| {
                    if let Outcome::Done(handles) = outcome
                        && !handles.is_empty()
                    {
                        owner.send(OwnerMsg::Gallery(GalleryReply(GalleryDone::SharePrepared(
                            handles,
                        ))));
                    }
                },
            );
            return;
        }
        let source = targets[0].clone();
        let name = self
            .gallery
            .state
            .drawings
            .iter()
            .find(|d| d.id == source)
            .map_or("Drawing", |d| d.name.as_str());
        let request = gallery_export_copy_chooser(name, &self.localization);
        if !self.gallery.platform.capabilities().save_picker_empties_file {
            return self.choose_gallery_copy(request, CopySource::Stored(source));
        }
        let backend = Arc::clone(backend);
        lane.request_async(
            || false,
            move || async move { read_gallery_copy(backend.as_ref(), &source).await },
            move |outcome| {
                let done = match outcome {
                    Outcome::Done(Ok(bytes)) => GalleryDone::ExportCopyRead { request, bytes },
                    Outcome::Done(Err(error)) | Outcome::Failed(error) => GalleryDone::PlatformOp(Err(error)),
                    Outcome::Cancelled => return,
                };
                owner.send(OwnerMsg::Gallery(GalleryReply(done)));
            },
        );
    }

    fn choose_gallery_copy(&self, request: FileChooserRequest, source: CopySource) {
        let owner = self.gallery.owner.clone();
        let _ = self.gallery.platform.choose_files(
            request,
            Box::new(move |result| {
                owner.send(OwnerMsg::Gallery(GalleryReply(GalleryDone::ExportCopyChosen {
                    source,
                    result,
                })));
            }),
        );
    }

    fn reveal_gallery_path(&mut self, path: std::path::PathBuf) {
        let owner = self.gallery.owner.clone();
        self.gallery.platform.reveal_file(
            &FileHandle::local(path),
            Box::new(move |result| {
                owner.send(OwnerMsg::Gallery(GalleryReply(GalleryDone::PlatformOp(
                    result.map_err(String::from),
                ))));
            }),
        );
    }

    fn reveal_gallery_target(&mut self, target: GalleryRef) {
        let Some(backend) = &self.gallery.backend else {
            return;
        };
        let Some(path) = backend.open_path(&target) else {
            return;
        };
        self.reveal_gallery_path(path);
    }

    fn spawn_apply_added_folders(&mut self, folders: Vec<layer_ui::SavedAddedFolder>) {
        let (Some(lane), Some(backend)) = (&self.gallery.lane, &self.gallery.backend) else {
            return;
        };
        self.gallery.added_folders_generation = self.gallery.added_folders_generation.wrapping_add(1);
        let generation = self.gallery.added_folders_generation;
        let backend = Arc::clone(backend);
        let owner = self.gallery.owner.clone();
        lane.request_async(
            || false,
            move || async move {
                let refreshed_tokens = backend.set_added_folders(&folders);
                let watch_roots = backend.local_watch_roots();
                (refreshed_tokens, watch_roots)
            },
            move |outcome| {
                if let Outcome::Done((refreshed_tokens, watch_roots)) = outcome {
                    owner.send(OwnerMsg::Gallery(GalleryReply(GalleryDone::AddedFoldersApplied {
                        generation,
                        refreshed_tokens,
                        watch_roots,
                    })));
                }
            },
        );
    }

    fn apply_saved_added_folders(&mut self, folders: Vec<layer_ui::SavedAddedFolder>) {
        let (seq, now_ns) = (self.action_seq.get(), self.now_ns());
        self.handle_dispatch_async(
            UiAction::SetGalleryAddedFolders { folders: folders.clone() },
            seq,
            now_ns,
            false,
        );
        self.spawn_apply_added_folders(folders);
    }

    fn open_add_folder_picker(&mut self, reconnect: Option<FolderId>) {
        if !self.gallery.capabilities.folder_picker {
            return;
        }
        let title_id = if reconnect.is_some() {
            MessageId::GALLERY_SIDEBAR_RECONNECT
        } else {
            MessageId::GALLERY_SIDEBAR_ADD_FOLDER
        };
        let request = FileChooserRequest {
            mode: FileChooserMode::OpenFolder,
            title: self.localization.text(title_id),
            accept_label: self.localization.text(MessageId::GALLERY_ACTION_CHOOSE_FOLDER),
            filters: Vec::new(),
            folder: None,
        };
        self.choose_folder(request, move |result| GalleryDone::AddFolderChosen { reconnect, result });
    }

    fn choose_folder(
        &mut self,
        request: FileChooserRequest,
        reply: impl FnOnce(Result<FileChoice, ServiceError>) -> GalleryDone + Send + 'static,
    ) {
        if std::mem::replace(&mut self.gallery.folder_picker_in_flight, true) {
            return;
        }
        let owner = self.gallery.owner.clone();
        let _ = self.gallery.platform.choose_files(
            request,
            Box::new(move |result| owner.send(OwnerMsg::Gallery(GalleryReply(reply(result))))),
        );
    }

    fn notify_service_failure(&mut self, message: MessageId, error: impl std::fmt::Display) {
        eprintln!("gallery: {error}");
        self.session.notify_window(self.localization.text(message).to_string());
        self.publish_gallery_snapshot();
    }

    fn close_tabs_for_deleted_refs(&mut self, deleted: &[GalleryRef]) {
        if deleted.is_empty() {
            return;
        }
        let tabs_to_close: Vec<u64> = self
            .gallery
            .tabs
            .iter()
            .filter_map(|(&tab_id, tab)| {
                tab.saved_ref()
                    .is_some_and(|reference| deleted.contains(reference))
                    .then_some(tab_id)
            })
            .collect();
        for tab_id in tabs_to_close {
            self.clear_gallery_tab_state(tab_id);
            if !self.drawing_tabs.order().contains(&tab_id) {
                continue;
            }
            if self.drawing_tabs.order().len() > 1 {
                if tab_id == self.drawing_tabs.selected() {
                    let intent = self.canvas_switch_intent();
                    let _ = self.close_active_tab_inner(false, intent);
                } else {
                    self.drawing_tabs.tabs.close(tab_id);
                    self.drawing_tabs.entries.remove(&tab_id);
                    self.take_recovered_tab(tab_id, false);
                }
            } else {
                self.retire_last_gallery_tab_to_idle(tab_id, false);
            }
        }
    }

    fn apply_gallery_remaps(&mut self, remaps: &[(GalleryRef, GalleryRef)]) {
        if remaps.is_empty() {
            return;
        }
        let backend = self.gallery.backend.clone();
        let tab_ids: Vec<u64> = self.gallery.tabs.keys().copied().collect();
        for tab_id in tab_ids {
            let Some((updated_ref, old_key, new_key, live_doc)) = ({
                let Some(tab) = self.gallery.tabs.get_mut(&tab_id) else {
                    continue;
                };
                let doc_id = tab.document_id();
                let Some(reference) = tab.saved_ref_mut() else {
                    continue;
                };
                let old_key = layer_ui_app::gallery_thumb_key(reference);
                if !remap_ref(reference, remaps) {
                    continue;
                }
                let updated_ref = reference.clone();
                let new_key = layer_ui_app::gallery_thumb_key(&updated_ref);
                let live_doc = if let Some(live_key) = tab.live_key_mut()
                    && *live_key == old_key
                {
                    *live_key = new_key;
                    Some(doc_id)
                } else {
                    None
                };
                Some((updated_ref, old_key, new_key, live_doc))
            }) else {
                continue;
            };
            if let Some(doc_id) = live_doc {
                let live_id = self.gallery.live_texture_id(doc_id);
                let _ = self.ui_tx.send(UiMsg::App(
                    CapyUiEvent::GalleryLiveTexture { key: old_key, texture: None },
                    Delivery::BeforeRender,
                ));
                let _ = self.ui_tx.send(UiMsg::App(
                    CapyUiEvent::GalleryLiveTexture {
                        key: new_key,
                        texture: Some(live_id),
                    },
                    Delivery::BeforeRender,
                ));
            }
            let location = backend
                .as_ref()
                .and_then(|backend| backend.open_path(&updated_ref))
                .map(|path| gallery_file_location(&path, &updated_ref));
            let origin = DocumentOrigin::Gallery {
                folder: updated_ref.folder.clone(),
                entry: updated_ref.entry.clone(),
            };
            if tab_id == self.drawing_tabs.selected() {
                if let Ok(change) = self.session.sync_gallery_identity(origin, location, None) {
                    self.batch_regions |= change.regions;
                }
            } else if let Some(entry) = self.drawing_tabs.entries.get_mut(&tab_id)
                && let Some(parked) = entry.parked.as_deref_mut()
                && let Ok(change) = parked.sync_gallery_identity(origin, location, None)
            {
                parked.defer_publication(change);
            }
            self.checkpoint_recovery_soon();
        }
        let selected: Vec<GalleryRef> = self.gallery.state.selected.iter().cloned().collect();
        self.gallery.state.selected.clear();
        for mut reference in selected {
            remap_ref(&mut reference, remaps);
            self.gallery.state.selected.insert(reference);
        }
        if let Some(ref mut departed) = self.gallery.departed_size {
            remap_ref(&mut departed.id, remaps);
        }
    }

    pub(super) fn on_gallery(&mut self, GalleryReply(done): GalleryReply) {
        if matches!(done, GalleryDone::Opened { .. } | GalleryDone::OpenChecked { .. }) {
            self.gallery.opening = None;
        }
        match done {
            GalleryDone::Listed(Ok(listing)) => {
                let first_listing = !self.gallery.state.listed;
                self.gallery.listing_in_flight = false;
                self.gallery.state.listed = true;
                self.gallery.last_dir_stamp = listing.dir_stamp;
                self.gallery.state.folders = listing.folders;
                self.gallery.state.subdirectories = listing.subfolders;
                let previous = std::mem::take(&mut self.gallery.state.drawings);
                let known: HashMap<_, _> = previous.iter().map(|drawing| (&drawing.id, drawing)).collect();
                let departed = self.gallery.departed_size.as_ref();
                let mut downloaded = Vec::new();
                self.gallery.state.drawings = listing
                    .entries
                    .into_iter()
                    .map(|entry| {
                        let mut drawing = entry.drawing;
                        if let Some(seen) = known.get(&drawing.id).filter(|seen| (seen.modified_ms, seen.bytes) == (drawing.modified_ms, drawing.bytes)) {
                            if !cloud_state_allows_read(seen.cloud) && cloud_state_allows_read(drawing.cloud) {
                                downloaded.push(GalleryThumb { id: drawing.id.clone(), modified_ms: drawing.modified_ms, bytes: drawing.bytes });
                            } else if drawing.canvas_size.is_none() {
                                drawing.canvas_size = seen.canvas_size;
                                drawing.has_import_report = seen.has_import_report;
                                drawing.has_import_notes = seen.has_import_notes;
                            }
                        }
                        if drawing.canvas_size.is_none()
                            && let Some(departed) = departed
                            && departed.id == drawing.id
                            && departed.version.is_none_or(|meta| meta == (drawing.modified_ms, drawing.bytes))
                        {
                            drawing.canvas_size = Some(departed.size);
                        }
                        drawing
                    })
                    .collect();
                for thumb in downloaded {
                    let (key, stamp) = thumb_key(&thumb);
                    if let Some(texture) = self.gallery.uploaded_thumbs.remove(&key) {
                        let _ = self.comp_tx.send(CompMsg::ReleaseTexture { texture_id: texture.texture_id });
                    }
                    if self.gallery.wanted_thumbs.get(&key) == Some(&stamp) {
                        self.gallery.pending_thumbs.push_back(thumb);
                    }
                }
                self.gallery.state.importables = listing.importables;
                for (id, (modified_ms, bytes)) in std::mem::take(&mut self.gallery.state.unavailable_thumbs) {
                    let thumb = GalleryThumb { id, modified_ms, bytes };
                    let (key, stamp) = thumb_key(&thumb);
                    if self.gallery.wanted_thumbs.get(&key) == Some(&stamp) {
                        self.gallery.pending_thumbs.push_back(thumb);
                    }
                }
                self.fill_gallery_thumbs();
                for write in self.gallery.in_flight_writes.values() {
                    if let Some(lt) = &write.leaving_tile
                        && let Some((orig_id, _)) = &lt.original_saved
                        && let Some(existing) = self
                            .gallery
                            .state
                            .drawings
                            .iter_mut()
                            .find(|d| d.id == *orig_id && d.deleted_ms.is_none())
                    {
                        existing.modified_ms = existing.modified_ms.max(lt.modified_ms);
                    }
                }
                self.gallery.state.prune_selection();
                if self.gallery.mutations_in_flight == 0 {
                    self.gallery.state.leave_missing_stack();
                }
                if self
                    .gallery
                    .state
                    .primary_folder()
                    .is_some_and(|folder| folder.access == layer_ui::gallery::GalleryAccessState::Ready)
                    && matches!(
                        self.gallery.state.banner,
                        Some(
                            layer_ui::gallery::GalleryAccessState::Unreachable
                                | layer_ui::gallery::GalleryAccessState::ReadOnly
                        )
                    )
                {
                    self.gallery.state.banner = None;
                }
                if first_listing && self.gallery.state.primary_is_empty() {
                    self.add_starter_drawings();
                }
                if self.gallery.listing_queued {
                    self.gallery.refresh_list();
                }
                self.publish_gallery_snapshot();
            }
            GalleryDone::Listed(Err(error)) => {
                self.gallery.listing_in_flight = false;
                self.gallery.state.listed = true;
                if let Some(access) = error.access_state() {
                    self.gallery.state.banner = Some(access);
                }
                self.publish_gallery_snapshot();
            }
            GalleryDone::SeenReportsLoaded(loaded) => {
                self.gallery.seen_import_reports.merge_loaded(loaded);
            }
            GalleryDone::StampChecked(stamp) => {
                self.gallery.stamp_check_in_flight = false;
                if stamp != self.gallery.last_dir_stamp {
                    self.gallery.refresh_list();
                }
            }
            GalleryDone::ImageSourceRead { thumb, bound, source, meta } => {
                if let Some(meta) = meta {
                    self.note_gallery_drawing_meta(&thumb, meta);
                }
                match source {
                    ImageThumbSource::Encoded(_) if self.wants_thumb(&thumb, bound) => self.decode_image_thumbnail(thumb, bound, source),
                    ImageThumbSource::Cached(pixels) => self.finish_gallery_thumb(thumb, bound, Some(LoadedThumb { pixels, cache: None })),
                    _ => self.finish_gallery_thumb(thumb, bound, None),
                }
            }
            GalleryDone::ThumbnailDecoded { thumb, bound, result } => self.finish_gallery_thumb(thumb, bound, result),
            GalleryDone::Saved {
                write_id,
                tab_id,
                identity,
                checkpoint: saved_cp,
                canvas_size,
                has_import_report,
                has_import_notes,
                mark_seen_doc,
                result,
                preview_thumb,
            } => {
                let in_flight = self.gallery.in_flight_writes.remove(&write_id);
                let (original_name, leaving_tile, held_recovery, mut pending_closing) = match in_flight {
                    Some(w) => (Some(w.original_name), w.leaving_tile, w.held_recovery, w.pending_closing),
                    None => (None, None, None, None),
                };
                let succeeded = result.is_ok();
                let matches_live_tab = self.drawing_tabs.order().contains(&tab_id)
                    && self
                        .drawing_tabs
                        .session_for(&self.session, tab_id)
                        .is_some_and(|session| DocumentIdentity::of_session(session) == identity);
                let mut follow_up_target: Option<(
                    GalleryRef,
                    DestinationFingerprint,
                    Option<DocumentLocation>,
                )> = None;
                match result {
                    Ok((mut saved, token)) => {
                        if let Some(ref lt) = leaving_tile {
                            saved.modified_ms = saved.modified_ms.max(lt.modified_ms);
                            if let Some((ref orig_id, orig_ms)) = lt.original_saved
                                && *orig_id != saved.id
                                && let Some(orig) = self
                                    .gallery
                                    .state
                                    .drawings
                                    .iter_mut()
                                    .find(|d| d.id == *orig_id && d.deleted_ms.is_none())
                            {
                                orig.modified_ms = orig_ms.min(saved.modified_ms.saturating_sub(1));
                                if matches_live_tab && orig.open_tab == Some(tab_id) {
                                    orig.open_tab = None;
                                }
                            }
                        }
                        let key = layer_ui_app::gallery_thumb_key(&saved.id);
                        let saved_stack = saved
                            .id
                            .entry
                            .0
                            .split_once('/')
                            .map(|(dir, _)| dir.to_owned());
                        if self.gallery.departed_size.as_ref().is_some_and(|departed| departed.id == saved.id) {
                            self.gallery.departed_size = None;
                        }
                        if let Some(existing) = self
                            .gallery
                            .state
                            .drawings
                            .iter_mut()
                            .find(|d| d.id == saved.id)
                        {
                            existing.name = saved.name.clone();
                            existing.stack = saved_stack;
                            existing.canvas_size = Some(canvas_size);
                            existing.modified_ms = saved.modified_ms;
                            existing.bytes = saved.bytes;
                            existing.on_this_device = saved.id.folder == FolderId::fallback();
                            existing.has_import_report = has_import_report;
                            existing.has_import_notes = has_import_notes;
                            existing.importing = false;
                            if matches_live_tab {
                                existing.open_tab = Some(tab_id);
                            }
                        } else {
                            self.gallery.state.drawings.push(GalleryDrawing {
                                id: saved.id.clone(),
                                name: saved.name.clone(),
                                stack: saved_stack,
                                canvas_size: Some(canvas_size),
                                modified_ms: saved.modified_ms,
                                bytes: saved.bytes,
                                cloud: CloudState::Local,
                                on_this_device: saved.id.folder == FolderId::fallback(),
                                open_tab: matches_live_tab.then_some(tab_id),
                                deleted_ms: None,
                                original_stack: None,
                                has_import_report,
                                has_import_notes,
                                importing: false,
                            });
                        }
                        if let Some(doc_id) = mark_seen_doc {
                            self.mark_import_report_seen(doc_id);
                        }
                        let location = saved
                            .local_path
                            .as_deref()
                            .map(|path| gallery_file_location(path, &saved.id));
                        if pending_closing.is_some() {
                            follow_up_target =
                                Some((saved.id.clone(), saved.fingerprint.clone(), location.clone()));
                        }
                        if matches_live_tab {
                            if let Some(thumb) = preview_thumb {
                                self.upload_gallery_decoded_thumb(
                                    &saved.id,
                                    saved.modified_ms,
                                    saved.bytes,
                                    thumb,
                                );
                            }
                            self.gallery
                                .state
                                .pending_drawings
                                .retain(|d| d.open_tab != Some(tab_id));
                            let session_rev = self
                                .drawing_tabs
                                .session_for(&self.session, tab_id)
                                .map_or(0, |s| s.engine().document().revision);
                            let existing_live = self
                                .gallery
                                .tabs
                                .get_mut(&tab_id)
                                .filter(|tab| tab.identity == identity)
                                .and_then(GalleryTab::take_live_key);
                            let first_save_source = if let Some(tab) = self
                                .gallery
                                .tabs
                                .get_mut(&tab_id)
                                .filter(|tab| tab.identity == identity)
                            {
                                tab.target = GalleryTabTarget::Saved {
                                    id: saved.id.clone(),
                                    saved_meta: Some((saved.modified_ms, saved.bytes)),
                                };
                                tab.pending_psd_mark_seen = false;
                                if tab.pending_psd_first_save_notice {
                                    tab.pending_psd_first_save_notice = false;
                                    tab.psd_first_save_source.take()
                                } else {
                                    None
                                }
                            } else {
                                self.set_gallery_tab(
                                    tab_id,
                                    GalleryTab::saved(
                                        identity,
                                        session_rev,
                                        saved.id.clone(),
                                        Some((saved.modified_ms, saved.bytes)),
                                        GallerySaveSchedule::for_opened(saved_cp),
                                    ),
                                );
                                None
                            };
                            let origin = DocumentOrigin::Gallery {
                                folder: saved.id.folder.clone(),
                                entry: saved.id.entry.clone(),
                            };
                            if tab_id == self.drawing_tabs.selected() {
                                if let Ok(change) = self.session.record_gallery_save(
                                    token,
                                    origin,
                                    location,
                                    Some(saved.fingerprint),
                                ) {
                                    self.batch_regions |= change.regions;
                                }
                            } else if let Some(entry) = self.drawing_tabs.entries.get_mut(&tab_id)
                                && let Some(parked) = entry.parked.as_deref_mut()
                                && let Ok(change) = parked.record_gallery_save(
                                    token,
                                    origin,
                                    location,
                                    Some(saved.fingerprint),
                                )
                            {
                                parked.defer_publication(change);
                            }
                            if let Some(source_name) = first_save_source {
                                self.raise_psd_first_save_notice(
                                    tab_id,
                                    &saved.id,
                                    Some(&saved.name),
                                    &source_name,
                                );
                            }
                            if !self.window_close_queued
                                && self.close_state == super::WindowCloseState::Open
                            {
                                self.checkpoint_recovery_soon();
                            }
                            if let Some(old_key) = existing_live {
                                let doc_id = self.gallery.tabs.get_mut(&tab_id).map(|tab| {
                                    *tab.live_key_mut() = Some(key);
                                    tab.document_id()
                                });
                                if old_key != key
                                    && let Some(doc_id) = doc_id
                                {
                                    let live_id = self.gallery.live_texture_id(doc_id);
                                    let _ = self.ui_tx.send(UiMsg::App(
                                        CapyUiEvent::GalleryLiveTexture { key: old_key, texture: None },
                                        Delivery::BeforeRender,
                                    ));
                                    let _ = self.ui_tx.send(UiMsg::App(
                                        CapyUiEvent::GalleryLiveTexture { key, texture: Some(live_id) },
                                        Delivery::BeforeRender,
                                    ));
                                }
                            }
                        }
                        if let Some(copy_name) = saved.conflict_copy {
                            let mut args = FluentArgs::new();
                            args.set("name", original_name.as_deref().unwrap_or(saved.name.as_str()));
                            args.set("copy", copy_name.as_str());
                            let message = self
                                .localization
                                .format(MessageId::GALLERY_NOTICE_CONFLICT, &args);
                            self.session.notify_window(message);
                        }
                        self.gallery.refresh_list();
                    }
                    Err(error) => {
                        if matches_live_tab
                            && let Some(tab) = self
                                .gallery
                                .tabs
                                .get_mut(&tab_id)
                                .filter(|tab| tab.identity == identity)
                        {
                            tab.pending_psd_first_save_notice = false;
                        }
                        if pending_closing.is_none() {
                            if let Some(access) = error.access_state() {
                                self.gallery.state.banner = Some(access);
                            }
                            self.session.notify_window(error.to_string());
                        }
                    }
                }
                if let Some(mut follow_up) = pending_closing.take() {
                    if let Some((saved_id, fingerprint, location)) = follow_up_target {
                        follow_up.existing_ref = Some(saved_id.clone());
                        follow_up.expected_fp = Some(fingerprint.clone());
                        if let Some(held_id) = held_recovery {
                            let origin = DocumentOrigin::Gallery {
                                folder: saved_id.folder,
                                entry: saved_id.entry,
                            };
                            self.update_held_recovery_gallery_save(
                                held_id,
                                origin,
                                location,
                                fingerprint,
                                saved_cp,
                            );
                        }
                    }
                    let follow_up_leaving = leaving_tile.map(|lt| LeavingTile {
                        modified_ms: lt.modified_ms,
                        original_saved: None,
                    });
                    if !self.spawn_captured_gallery_write(*follow_up, true, follow_up_leaving, held_recovery)
                        && held_recovery.is_some()
                    {
                        self.checkpoint_recovery_soon();
                    }
                } else if let Some(held_id) = held_recovery {
                    if succeeded {
                        self.release_held_recovery(held_id);
                    } else {
                        self.checkpoint_recovery_soon();
                    }
                }
                if matches_live_tab
                    && let Some(session) = self.drawing_tabs.session_for(&self.session, tab_id)
                {
                    let current_cp = session.document_checkpoint();
                    let now_ms = self.monotonic_ms();
                    let follow_up = self
                        .gallery
                        .tabs
                        .get_mut(&tab_id)
                        .and_then(|tab| {
                            tab.schedule.finish_write(saved_cp, succeeded, current_cp, now_ms)
                        });
                    if let Some(trigger) = follow_up {
                        self.start_gallery_save_tab(tab_id, trigger);
                    }
                }
                for read in self.gallery.take_written_reads() {
                    match read {
                        HeldRead::Open { target, open_report } => self.open_gallery_drawing_with_report(target, open_report),
                        HeldRead::Duplicate { targets, dest_folder } => self.duplicate_gallery_into(targets, dest_folder),
                        HeldRead::Share(targets) => self.share_gallery_targets(targets),
                    }
                }
                self.publish_gallery_snapshot();
                self.drain_queued_requests();
                self.settle_background();
            }
            GalleryDone::Opened { target, reload_tab, open_report, result } => match result {
                Ok(opened) => {
                    let OpenedGalleryDrawing {
                        document,
                        location,
                        fingerprint,
                        modified_ms,
                        bytes,
                    } = *opened;
                    let adopted = if let Some((tab_id, tab_identity)) = reload_tab {
                        let matches = self
                            .drawing_tabs
                            .session_for(&self.session, tab_id)
                            .is_some_and(|session| DocumentIdentity::of_session(session) == tab_identity);
                        if !matches {
                            self.publish_gallery_snapshot();
                            return;
                        }
                        if tab_id != self.drawing_tabs.selected()
                            && let Err(error) = self.select_drawing_tab(&tab_id.to_string())
                        {
                            self.report_tab_switch_failure(error);
                            self.publish_gallery_snapshot();
                            return;
                        }
                        let tab_dirty = self.session.state().document_file.modified
                            || self.gallery.tabs.get(&tab_id).is_some_and(|tab| {
                                tab.schedule.is_dirty(self.session.document_checkpoint())
                            });
                        if self.drawing_tabs.selected() != tab_id
                            || DocumentIdentity::of_session(&self.session) != tab_identity
                            || self.session.state().document_file.busy
                            || tab_dirty
                        {
                            self.publish_gallery_snapshot();
                            return;
                        }
                        let replaced = self.adopt_project(document, Some(location.clone()), true);
                        self.drawing_tabs.startup_replaceable = false;
                        replaced.map(|_| self.drawing_tabs.selected())
                    } else {
                        self.adopt_project(document, Some(location.clone()), false)
                            .map(|_| self.drawing_tabs.selected())
                    };
                    match adopted {
                        Ok(tab_id) => {
                            let origin = DocumentOrigin::Gallery {
                                folder: target.folder.clone(),
                                entry: target.entry.clone(),
                            };
                            if let Ok(change) = self.session.sync_gallery_identity(
                                origin,
                                Some(location),
                                fingerprint,
                            ) {
                                self.batch_regions |= change.regions;
                            }
                            let identity = DocumentIdentity::of_session(&self.session);
                            let rev = self.session.engine().document().revision;
                            let cp = self.session.document_checkpoint();
                            self.set_gallery_tab(
                                tab_id,
                                GalleryTab::saved(
                                    identity,
                                    rev,
                                    target.clone(),
                                    Some((modified_ms, bytes)),
                                    GallerySaveSchedule::for_opened(cp),
                                ),
                            );
                            self.gallery.canvas_idle = false;
                            self.gallery.state.rename = None;
                            self.gallery.state.select_mode = false;
                            self.gallery.state.clear_selection();
                            self.maybe_open_gallery_import_report(open_report);
                            self.show_screen(ScreenMode::Canvas);
                            self.publish_gallery_transition_now();
                            self.publish_gallery_snapshot();
                            self.checkpoint_recovery_soon();
                            self.reveal_gallery_canvas();
                        }
                        Err(error) => self.surface_host_error(error),
                    }
                }
                Err(error) => self.surface_host_error(error),
            },
            GalleryDone::OpenChecked { target, tab_id, tab_identity, open_report, action } => match action {
                OpenConflictAction::UseOpenTab | OpenConflictAction::KeepLocalDirty => {
                    if !self
                        .drawing_tabs
                        .session_for(&self.session, tab_id)
                        .is_some_and(|session| DocumentIdentity::of_session(session) == tab_identity)
                    {
                        self.publish_gallery_snapshot();
                        return;
                    }
                    if tab_id != self.drawing_tabs.selected()
                        && let Err(error) = self.select_drawing_tab(&tab_id.to_string())
                    {
                        self.report_tab_switch_failure(error);
                        self.publish_gallery_snapshot();
                        return;
                    }
                    if self.drawing_tabs.selected() != tab_id {
                        self.publish_gallery_snapshot();
                        return;
                    }
                    self.gallery.canvas_idle = false;
                    self.maybe_open_gallery_import_report(open_report);
                    self.show_screen(ScreenMode::Canvas);
                    self.publish_gallery_transition_now();
                    self.publish_gallery_snapshot();
                    self.reveal_gallery_canvas();
                }
                OpenConflictAction::ReloadRemoteDropUndo => {
                    self.spawn_gallery_open(target, Some((tab_id, tab_identity)), open_report);
                }
                OpenConflictAction::DeferOffline => {
                    self.gallery.state.banner = Some(GalleryAccessState::Unreachable);
                    self.publish_gallery_snapshot();
                }
            },
            GalleryDone::Mutated {
                result,
                close_tabs,
                renamed_stack,
                clear_selection,
            } => {
                self.gallery.mutations_in_flight = self.gallery.mutations_in_flight.saturating_sub(1);
                match result {
                    Ok(remaps) => {
                        self.close_tabs_for_deleted_refs(&close_tabs);
                        self.apply_gallery_remaps(&remaps);
                        let renamed_folder = renamed_stack
                            .as_ref()
                            .map(|(location, old_name, new_name)| (location.as_ref(), old_name.as_str(), new_name.as_str()));
                        if self.gallery.state.remap_order(&remaps, renamed_folder) {
                            self.save_gallery_order();
                        }
                        if let Some((location, old_name, new_name)) = renamed_stack
                            && self.gallery.state.active_location == location
                        {
                            if let GalleryRoute::Stack { name } = &self.gallery.state.route
                                && let Some(name) = stack_rebase(name, &old_name, &new_name)
                            {
                                self.gallery.state.route = GalleryRoute::Stack { name };
                                self.remember_last_view();
                            }
                            for tab in self.gallery.tabs.values_mut() {
                                if let GalleryTabTarget::Pending { stack: Some(stack) } = &mut tab.target
                                    && let Some(rebased) = stack_rebase(stack, &old_name, &new_name)
                                {
                                    *stack = rebased;
                                }
                            }
                        }
                        if clear_selection {
                            self.gallery.state.select_mode = false;
                            self.gallery.state.clear_selection();
                        }
                        self.gallery.refresh_list();
                    }
                    Err(error) => {
                        if let Some(access) = error.access_state() {
                            self.gallery.state.banner = Some(access);
                        }
                        self.session.notify_window(error.to_string());
                    }
                }
                self.publish_gallery_snapshot();
            }
            GalleryDone::ListedFileOpened { file, result } => match result {
                Ok(handle) => {
                    let finish = ImportFinish::Open { tile: Some(file.id.clone()) };
                    self.import_gallery_files_into(vec![(handle, None)], file.id.folder, file.stack, finish);
                }
                Err(error) => {
                    self.gallery.opening.take_if(|opening| *opening == file.id);
                    self.notify_service_failure(MessageId::GALLERY_ERROR_IMPORT, error);
                    self.publish_gallery_snapshot();
                }
            },
            GalleryDone::ImportChosen(choice, failure) => match choice {
                Ok(FileChoice::Selected(files)) => self.import_gallery_files(files),
                Ok(FileChoice::Cancelled) => {}
                Err(error) => self.notify_service_failure(failure, error),
            },
            GalleryDone::ImportStep {
                batch_id,
                completed,
                total,
                next_name,
                finished_drawing,
                preview_thumb,
            } => {
                if let Some(drawing) = finished_drawing {
                    if let Some(thumb) = preview_thumb {
                        self.upload_gallery_decoded_thumb(
                            &drawing.id,
                            drawing.modified_ms,
                            drawing.bytes,
                            thumb,
                        );
                    }
                    self.upsert_gallery_drawing(drawing);
                }
                if self
                    .gallery
                    .state
                    .import_progress
                    .as_ref()
                    .is_some_and(|progress| progress.batch_id == batch_id)
                {
                    if let Some(next_name) = next_name {
                        let (stack, save_folder) = self
                            .gallery
                            .active_import
                            .as_ref()
                            .filter(|active| active.batch_id == batch_id)
                            .map(|active| (active.stack.clone(), active.save_folder.clone()))
                            .unwrap_or_else(|| {
                                let stack = match &self.gallery.state.route {
                                    GalleryRoute::Stack { name } => Some(name.clone()),
                                    _ => None,
                                };
                                (stack, self.gallery.state.save_folder_id())
                            });
                        if let Some(progress) = self.gallery.state.import_progress.as_mut() {
                            progress.completed = completed;
                            progress.total = total;
                            progress.current_name = next_name.clone();
                        }
                        self.set_importing_gallery_tile(batch_id, next_name, stack, save_folder);
                    } else {
                        if let Some(progress) = self.gallery.state.import_progress.as_mut() {
                            progress.completed = completed;
                            progress.total = total;
                        }
                        self.gallery
                            .state
                            .pending_drawings
                            .retain(|d| !d.importing);
                    }
                }
                self.publish_gallery_snapshot();
            }
            GalleryDone::SingleImported { batch_id, result } => {
                let finish = self.finish_active_gallery_import(batch_id).map(|import| import.finish);
                let tile = match &finish {
                    Some(ImportFinish::Open { tile: Some(tile) }) => self.gallery.opening.take_if(|opening| opening == tile),
                    _ => None,
                };
                match *result {
                    SingleGalleryImportResult::Psd {
                        saved,
                        document,
                        source_name,
                        saved_composite,
                        preview_thumb,
                        canvas_size,
                        has_import_report,
                        has_import_notes,
                    } => {
                        if let Some(thumb) = preview_thumb {
                            self.upload_gallery_decoded_thumb(
                                &saved.id,
                                saved.modified_ms,
                                saved.bytes,
                                thumb,
                            );
                        }
                        let saved_stack = saved
                            .id
                            .entry
                            .0
                            .split_once('/')
                            .map(|(dir, _)| dir.to_owned());
                        let location = saved
                            .local_path
                            .as_deref()
                            .map(|path| gallery_file_location(path, &saved.id));
                        match self.adopt_project(*document, location.clone(), false) {
                            Ok(_) => {
                                let tab_id = self.drawing_tabs.selected();
                                let origin = DocumentOrigin::Gallery {
                                    folder: saved.id.folder.clone(),
                                    entry: saved.id.entry.clone(),
                                };
                                if let Ok(change) = self.session.sync_gallery_identity(
                                    origin,
                                    location,
                                    Some(saved.fingerprint),
                                ) {
                                    self.batch_regions |= change.regions;
                                }
                                let identity = DocumentIdentity::of_session(&self.session);
                                let rev = self.session.engine().document().revision;
                                let cp = self.session.document_checkpoint();
                                self.set_gallery_tab(
                                    tab_id,
                                    GalleryTab::saved(
                                        identity,
                                        rev,
                                        saved.id.clone(),
                                        Some((saved.modified_ms, saved.bytes)),
                                        GallerySaveSchedule::for_opened(cp),
                                    ),
                                );
                                if has_import_report {
                                    self.mark_import_report_seen(identity.document_id);
                                }
                                let psd_change = self.session.finish_psd_open(source_name, saved_composite);
                                self.batch_regions |= psd_change.regions;
                                self.upsert_gallery_drawing(GalleryDrawing {
                                    id: saved.id.clone(),
                                    name: saved.name.clone(),
                                    stack: saved_stack,
                                    canvas_size: Some(canvas_size),
                                    modified_ms: saved.modified_ms,
                                    bytes: saved.bytes,
                                    cloud: CloudState::Local,
                                    on_this_device: saved.id.folder == FolderId::fallback(),
                                    open_tab: Some(tab_id),
                                    deleted_ms: None,
                                    original_stack: None,
                                    has_import_report,
                                    has_import_notes,
                                    importing: false,
                                });
                                self.gallery.canvas_idle = false;
                                self.gallery.state.rename = None;
                                self.gallery.state.select_mode = false;
                                self.gallery.state.clear_selection();
                                self.show_screen(ScreenMode::Canvas);
                                self.publish_gallery_transition_now();
                                self.publish_gallery_snapshot();
                                self.gallery.refresh_list();
                                self.checkpoint_recovery_soon();
                                self.reveal_gallery_canvas();
                            }
                            Err(error) => {
                                self.gallery.refresh_list();
                                self.surface_host_error(error);
                            }
                        }
                    }
                    SingleGalleryImportResult::Drawing { drawing, preview_thumb } => {
                        if let Some(thumb) = preview_thumb {
                            self.upload_gallery_decoded_thumb(
                                &drawing.id,
                                drawing.modified_ms,
                                drawing.bytes,
                                thumb,
                            );
                        }
                        let target = drawing.id.clone();
                        self.upsert_gallery_drawing(drawing);
                        self.gallery.refresh_list();
                        if matches!(finish, Some(ImportFinish::Open { .. })) {
                            self.open_gallery_drawing_with_report(target, false);
                            if let (Some(reading), Some(tile)) = (self.gallery.opening.as_mut(), tile) {
                                *reading = tile;
                            }
                        }
                        self.publish_gallery_snapshot();
                    }
                    SingleGalleryImportResult::Cancelled => {
                        self.publish_gallery_snapshot();
                    }
                    SingleGalleryImportResult::Failed { reason, access_banner } => {
                        if let Some(access) = access_banner {
                            self.gallery.state.banner = Some(access);
                        }
                        self.session.notify_window(reason);
                        self.publish_gallery_snapshot();
                    }
                }
                self.start_next_queued_gallery_import();
            }
            GalleryDone::Imported { batch_id, result, access_banner } => {
                let quiet = self.finish_active_gallery_import(batch_id).is_some_and(|import| import.finish == ImportFinish::Quiet);
                let imported_count = result.imported_count();
                if !quiet {
                    if let Some(access) = access_banner {
                        self.gallery.state.banner = Some(access);
                    }
                    let summary = GalleryImportSummaryState::new(result);
                    if self.gallery.state.import_summary.is_some() {
                        self.gallery.queued_import_summaries.push_back(summary);
                    } else {
                        self.gallery.state.import_summary = Some(summary);
                    }
                }
                if imported_count > 0 {
                    self.gallery.refresh_list();
                }
                self.start_next_queued_gallery_import();
                self.publish_gallery_snapshot();
            }
            GalleryDone::ExportCopyRead { request, bytes } if self.gallery.platform.has_user_activation() => {
                self.choose_gallery_copy(request, CopySource::Read(bytes))
            }
            GalleryDone::ExportCopyRead { request, bytes } => {
                let FileChooserMode::Save { name } = &request.mode else { return };
                self.gallery.state.open_copy_file_prompt(name.clone());
                self.gallery.staged_copy = Some((request, bytes));
                self.publish_gallery_snapshot();
            }
            GalleryDone::ExportCopyChosen { source, result } => {
                let files = match result {
                    Ok(FileChoice::Selected(files)) => files,
                    Ok(FileChoice::Cancelled) => return,
                    Err(error) => return self.notify_service_failure(MessageId::GALLERY_ERROR_CHOOSER, error),
                };
                let Some(dest) = files.into_iter().next() else {
                    return;
                };
                let (Some(lane), Some(backend)) = (&self.gallery.lane, &self.gallery.backend) else {
                    return;
                };
                let backend = Arc::clone(backend);
                let owner = self.gallery.owner.clone();
                lane.request_async(
                    || false,
                    move || async move {
                        let bytes = match source {
                            CopySource::Read(bytes) => bytes,
                            CopySource::Stored(source) => read_gallery_copy(backend.as_ref(), &source).await?,
                        };
                        dest.commit_bytes(bytes).await.map_err(String::from)
                    },
                    move |outcome| {
                        let result = match outcome {
                            Outcome::Done(result) => result,
                            Outcome::Cancelled => return,
                            Outcome::Failed(error) => Err(error),
                        };
                        owner.send(OwnerMsg::Gallery(GalleryReply(GalleryDone::PlatformOp(result))));
                    },
                );
            }
            GalleryDone::SharePrepared(handles) => {
                let owner = self.gallery.owner.clone();
                self.gallery.platform.share_files(
                    handles,
                    Box::new(move |result| {
                        owner.send(OwnerMsg::Gallery(GalleryReply(GalleryDone::PlatformOp(
                            result.map_err(String::from),
                        ))));
                    }),
                );
            }
            GalleryDone::ReconnectChosen(result) => {
                self.gallery.folder_picker_in_flight = false;
                match result {
                    Ok(FileChoice::Selected(files)) => {
                        if let Some(folder) = files.into_iter().next() {
                            let uri = folder.uri().to_owned();
                            let name = folder.name().to_owned();
                            self.gallery.state.banner = None;
                            self.run_gallery_mutation(
                                Vec::new(),
                                None,
                                false,
                                GalleryMutation::ReconnectFolder { uri, name },
                            );
                        }
                    }
                    Ok(FileChoice::Cancelled) => {}
                    Err(error) => self.notify_service_failure(MessageId::GALLERY_ERROR_CHOOSER, error),
                }
            }
            GalleryDone::AddedFolderTokenReconnected { folder, granted } => {
                if granted {
                    let saved = self.session.state().settings.gallery_added_folders.clone();
                    self.spawn_apply_added_folders(saved);
                    self.gallery.state.active_location = Some(folder);
                    self.gallery.state.route = GalleryRoute::Root;
                    self.remember_last_view();
                    self.publish_gallery_snapshot();
                } else {
                    self.open_add_folder_picker(Some(folder));
                }
            }
            GalleryDone::AddedFoldersApplied {
                generation,
                refreshed_tokens,
                watch_roots,
            } => {
                if generation != self.gallery.added_folders_generation {
                    return;
                }
                let watch_owner = self.gallery.owner.clone();
                self.gallery._watcher = self.services.watch_gallery(
                    &watch_roots,
                    Arc::new(move || watch_owner.send(OwnerMsg::GalleryWatched)),
                );
                if !refreshed_tokens.is_empty() {
                    let mut saved = self.session.state().settings.gallery_added_folders.clone();
                    let mut changed = false;
                    for (folder_id, next_token) in refreshed_tokens {
                        if let Some(entry) = saved.iter_mut().find(|entry| entry.id == folder_id)
                            && entry.token != next_token
                            && let Ok(updated) = layer_ui::SavedAddedFolder::new(
                                entry.id.clone(),
                                entry.label.clone(),
                                entry.place.clone(),
                                next_token,
                            )
                        {
                            *entry = updated;
                            changed = true;
                        }
                    }
                    if changed {
                        let (seq, now_ns) = (self.action_seq.get(), self.now_ns());
                        self.handle_dispatch_async(
                            UiAction::SetGalleryAddedFolders { folders: saved },
                            seq,
                            now_ns,
                            false,
                        );
                    }
                }
                self.gallery.refresh_list();
            }
            GalleryDone::AddFolderChosen { reconnect, result } => {
                self.gallery.folder_picker_in_flight = false;
                match result {
                    Ok(FileChoice::Selected(files)) => {
                        if let Some(handle) = files.into_iter().next() {
                            let owner = self.gallery.owner.clone();
                            self.gallery.platform.persist_folder_access(
                                &handle,
                                Box::new(move |persisted| {
                                    owner.send(OwnerMsg::Gallery(GalleryReply(
                                        GalleryDone::AddedFolderPersisted { reconnect, result: persisted },
                                    )));
                                }),
                            );
                        }
                    }
                    Ok(FileChoice::Cancelled) => {}
                    Err(error) => self.notify_service_failure(MessageId::GALLERY_ERROR_CHOOSER, error),
                }
            }
            GalleryDone::AddedFolderPersisted { reconnect, result } => match result {
                Ok(persisted) => {
                    if self
                        .gallery
                        .backend
                        .as_ref()
                        .is_some_and(|backend| backend.is_primary_folder_token(&persisted.token))
                    {
                        let mut args = FluentArgs::new();
                        args.set("name", persisted.label.as_str());
                        self.session.notify_window(
                            self.localization.format(MessageId::GALLERY_ERROR_STACK_EXISTS, &args),
                        );
                        self.publish_gallery_snapshot();
                        return;
                    }
                    let mut saved = self.session.state().settings.gallery_added_folders.clone();
                    let active_id = if let Some(target_id) = reconnect {
                        let validated = match layer_ui::SavedAddedFolder::new(
                            target_id.clone(),
                            persisted.label,
                            persisted.place,
                            persisted.token,
                        ) {
                            Ok(entry) => entry,
                            Err(error) => {
                                self.notify_service_failure(MessageId::GALLERY_ERROR_ADD_FOLDER, error);
                                return;
                            }
                        };
                        if let Some(existing) = saved.iter_mut().find(|entry| entry.id == target_id) {
                            *existing = validated;
                        } else {
                            saved.push(validated);
                        }
                        target_id
                    } else if let Some(existing) = saved.iter().find(|entry| entry.token == persisted.token) {
                        existing.id.clone()
                    } else {
                        let id = FolderId(format!("added-{}", PortableId::random()));
                        let validated = match layer_ui::SavedAddedFolder::new(
                            id.clone(),
                            persisted.label,
                            persisted.place,
                            persisted.token,
                        ) {
                            Ok(entry) => entry,
                            Err(error) => {
                                self.notify_service_failure(MessageId::GALLERY_ERROR_ADD_FOLDER, error);
                                return;
                            }
                        };
                        saved.push(validated);
                        id
                    };
                    self.apply_saved_added_folders(saved);
                    self.gallery.state.active_location = Some(active_id);
                    self.gallery.state.route = GalleryRoute::Root;
                    self.remember_last_view();
                    self.gallery.state.rename = None;
                    self.gallery.state.select_mode = false;
                    self.gallery.state.clear_selection();
                    self.publish_gallery_snapshot();
                }
                Err(error) => self.notify_service_failure(MessageId::GALLERY_ERROR_ADD_FOLDER, error),
            },
            GalleryDone::PlatformOp(Err(error)) => self.notify_service_failure(MessageId::COMMON_ACTION_FAILED, error),
            GalleryDone::PlatformOp(Ok(())) => {}
        }
    }
}

fn read_seen_import_reports(path: &Path) -> SeenImportReports {
    let Ok(file) = std::fs::File::open(path) else {
        return SeenImportReports::default();
    };
    let mut bytes = Vec::new();
    if file
        .take(MAX_SEEN_IMPORT_REPORTS_BYTES)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return SeenImportReports::default();
    }
    SeenImportReports::parse_lenient(&bytes)
}

fn pick_photo_representation(offered: &[ctk_runtime::services::PhotoRepresentation]) -> Option<usize> {
    offered.iter().position(|rep| {
        !rep.is_camera_raw
            && rep.extension.as_deref().is_some_and(|ext| {
                layer_color::photo::extensions().any(|supported| ext.eq_ignore_ascii_case(supported))
            })
    })
}

fn import_desired_name(file_name: &str, localization: &Localizer) -> String {
    let base = file_name.rsplit(['/', '\\']).next().unwrap_or(file_name);
    let stem = base.rsplit_once('.').map_or(base, |(stem, _)| stem);
    if stem.trim().is_empty() {
        localization.text(MessageId::DOCUMENTS_UNTITLED).to_string()
    } else {
        stem.to_owned()
    }
}

struct GalleryImportRuntime<'a> {
    worker: Option<&'a WorkerLane>,
    yielder: TurnYielder,
    memory_budget: &'a layer_core::MemoryBudget,
}

struct WebStageBudget {
    package_limit: u64,
    storage_scope: Option<String>,
    storage_available: Option<u64>,
}

impl WebStageBudget {
    fn storage_limit(&self) -> Option<u64> {
        self.storage_available
            .map(|avail| avail.saturating_sub(layer_core::package::storage_budget::RESERVE_HEADROOM))
    }

    fn reserve(
        &self,
        bytes: u64,
        desired_name: &str,
    ) -> Result<Option<layer_core::package::storage_budget::StorageReservation>, ImportFileError> {
        let (Some(scope), Some(_)) = (self.storage_scope.as_deref(), self.storage_available) else {
            return Ok(None);
        };
        match layer_core::package::storage_budget::StorageBudget::process().admit(
            scope,
            bytes,
            layer_core::package::storage_budget::RESERVE_HEADROOM,
        ) {
            layer_core::package::storage_budget::StorageAdmission::Granted(reservation) => {
                Ok(Some(reservation))
            }
            layer_core::package::storage_budget::StorageAdmission::Refused => {
                Err(stage_disk_full_error(desired_name))
            }
            layer_core::package::storage_budget::StorageAdmission::NeedsFacts => Ok(None),
        }
    }
}

async fn web_stage_budget(
    backend: &dyn GalleryBackend,
    folder: &FolderId,
    project_limits: layer_core::ProjectLimits,
    memory_budget: &layer_core::MemoryBudget,
) -> WebStageBudget {
    let package_limit = layer_ui::ImportSource::Master
        .input_bytes_limit(project_limits, layer_ui::photo_decode_limits())
        .min(layer_psd::PsdImportLimits::default().max_file_bytes)
        .min(memory_budget.import_headroom_bytes());
    let (storage_scope, storage_available) = match backend.storage_estimate(folder).await {
        Some(facts) => {
            let scope = facts.scope.clone();
            let has_available = facts.available_bytes.is_some();
            let budget = layer_core::package::storage_budget::StorageBudget::process();
            budget.publish(facts);
            let available = if has_available {
                budget.available_bytes(&scope)
            } else {
                None
            };
            (Some(scope), available)
        }
        None => (None, None),
    };
    WebStageBudget {
        package_limit,
        storage_scope,
        storage_available,
    }
}

fn map_worker_stage_error(
    err: psd_worker::WorkerStageError,
    desired_name: &str,
    localization: &Localizer,
) -> ImportFileError {
    match err {
        psd_worker::WorkerStageError::Cancelled => ImportFileError::Cancelled,
        psd_worker::WorkerStageError::StorageUnavailable => stage_disk_full_error(desired_name),
        psd_worker::WorkerStageError::TooLarge => ImportFileError::File(
            layer_ui::localize_psd_error(layer_ui::PSD_ERROR_TOO_LARGE.into(), localization),
        ),
        psd_worker::WorkerStageError::Failed(reason) => {
            if reason == layer_core::package::storage_budget::STORAGE_UNAVAILABLE {
                stage_disk_full_error(desired_name)
            } else {
                ImportFileError::File(layer_ui::localize_psd_error(reason, localization))
            }
        }
    }
}

type PrefetchedReader = (Vec<u8>, Box<dyn ctk_runtime::services::ReadSeek>);

const IMPORT_SNIFF_PREFIX_BYTES: usize = 256;

pub(super) fn gallery_import_kind(class: layer_host::brush_files::PrefixClass, file_name: &str, prefix: &[u8]) -> GalleryImportFileKind {
    match class {
        layer_host::brush_files::PrefixClass::BrushArchive
        | layer_host::brush_files::PrefixClass::WorkspacePackage(_) => {
            GalleryImportFileKind::Unsupported
        }
        layer_host::brush_files::PrefixClass::Drawing => GalleryImportFileKind::Capy,
        layer_host::brush_files::PrefixClass::LayeredDrawing => GalleryImportFileKind::Psd,
        layer_host::brush_files::PrefixClass::Image => GalleryImportFileKind::Image,
        layer_host::brush_files::PrefixClass::Other => {
            let kind = classify_import_file_kind(file_name, prefix);
            if prefix.starts_with(b"PK\x03\x04") && kind == GalleryImportFileKind::Image {
                GalleryImportFileKind::Capy
            } else {
                kind
            }
        }
    }
}

async fn classify_gallery_import_file_async(
    file: &FileHandle,
    worker: Option<&WorkerLane>,
    backend: &dyn GalleryBackend,
    desired_name: &str,
    localization: &Localizer,
    cancelled: &AtomicBool,
) -> Result<(GalleryImportFileKind, Option<PrefetchedReader>), ImportFileError> {
    let file_name = file.name();
    if worker.is_some() || file.worker_blob_id().is_some() || file.local_path().is_some() {
        let prefix = file
            .read_prefix(IMPORT_SNIFF_PREFIX_BYTES)
            .await
            .map_err(|e| ImportFileError::File(e.to_string()))?;
        let class = match layer_host::brush_files::classify_prefix(&prefix, file_name) {
            layer_host::brush_files::PrefixClass::Other if prefix.starts_with(b"PK\x03\x04") => {
                match psd_worker::zip_class(file, worker).await {
                    Outcome::Done(class) => class,
                    Outcome::Cancelled => return Err(ImportFileError::Cancelled),
                    Outcome::Failed(_) => layer_host::brush_files::PrefixClass::Other,
                }
            }
            class => class,
        };
        let mut kind = gallery_import_kind(class, file_name, &prefix);
        if class == layer_host::brush_files::PrefixClass::Image && layer_psd::sniff_tiff(&prefix) {
            match psd_worker::is_layered_tiff_file_async(file, &prefix, worker, cancelled).await {
                Outcome::Done(true) => kind = GalleryImportFileKind::Psd,
                Outcome::Done(false) | Outcome::Failed(_) => {}
                Outcome::Cancelled => return Err(ImportFileError::Cancelled),
            }
        }
        return Ok((kind, None));
    }
    let mut reader = file.read().map_err(|e| ImportFileError::File(e.to_string()))?;
    let mut buf = [0u8; IMPORT_SNIFF_PREFIX_BYTES];
    let mut filled = 0usize;
    while filled < buf.len() {
        let n = reader.read(&mut buf[filled..]).map_err(|e| ImportFileError::File(e.to_string()))?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    let class = match layer_host::brush_files::classify_prefix(&buf[..filled], file_name) {
        layer_host::brush_files::PrefixClass::Other if buf[..filled].starts_with(b"PK\x03\x04") => {
            #[cfg(not(target_arch = "wasm32"))]
            if !Path::new(file_name).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("capy")) && reader.stream_position().is_err() {
                let facts = |dir: &Path| backend.storage_facts(dir).map_err(|err| err.to_string());
                let limit = layered_input_limit(layer_core::ProjectLimits::for_import());
                reader = psd_worker::spool_pipe(&buf[..filled], reader, limit, facts, cancelled)
                    .map_err(|err| map_capy_spool_error(err, desired_name, localization, GalleryBackendError::Io))?;
            }
            #[cfg(target_arch = "wasm32")]
            let _ = (backend, desired_name, localization, cancelled);
            psd_worker::zip_class_of(&mut reader)
        }
        class => class,
    };
    let mut kind = gallery_import_kind(class, file_name, &buf[..filled]);
    if class == layer_host::brush_files::PrefixClass::Image
        && layer_psd::sniff_tiff(&buf[..filled])
        && let Ok(at) = reader.stream_position()
    {
        if reader.seek(SeekFrom::Start(0)).is_ok() && layer_psd::is_layered_tiff(&mut reader, cancelled) {
            kind = GalleryImportFileKind::Psd;
        }
        if cancelled.load(Ordering::Acquire) {
            return Err(ImportFileError::Cancelled);
        }
        let _ = reader.seek(SeekFrom::Start(at));
    }
    Ok((kind, Some((buf[..filled].to_vec(), reader))))
}

fn layered_input_limit(project_limits: layer_core::ProjectLimits) -> u64 {
    layer_psd::PsdImportLimits::default().max_file_bytes
        .min(layer_ui::ImportSource::Psd.input_bytes_limit(project_limits, layer_ui::photo_decode_limits()))
}

fn settle_batch_import_outcome(
    outcome: Outcome<(GalleryImportBatchResult, Option<GalleryAccessState>)>,
    recorded: &Mutex<Vec<GalleryImportFileOutcome>>,
    file_names: &[String],
) -> (GalleryImportBatchResult, Option<GalleryAccessState>) {
    match outcome {
        Outcome::Done(pair) => pair,
        Outcome::Cancelled => {
            let mut outcomes = recorded
                .lock()
                .map(|mut guard| std::mem::take(&mut *guard))
                .unwrap_or_default();
            for remaining in file_names.iter().skip(outcomes.len()) {
                outcomes.push(GalleryImportFileOutcome::Cancelled {
                    file_name: remaining.clone(),
                });
            }
            (
                GalleryImportBatchResult {
                    files: outcomes,
                    cancelled: true,
                },
                None,
            )
        }
        Outcome::Failed(error) => {
            let mut outcomes = recorded
                .lock()
                .map(|mut guard| std::mem::take(&mut *guard))
                .unwrap_or_default();
            for remaining in file_names.iter().skip(outcomes.len()) {
                outcomes.push(GalleryImportFileOutcome::Failed {
                    file_name: remaining.clone(),
                    reason: error.clone(),
                });
            }
            (
                GalleryImportBatchResult {
                    files: outcomes,
                    cancelled: false,
                },
                None,
            )
        }
    }
}

fn decoded_thumb_from_preview(preview: &Preview) -> GalleryDecodedThumb {
    let [width, height] = preview.size();
    GalleryDecodedThumb {
        width,
        height,
        rgba: premultiply_rgba(preview.pixels()),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn backing_from_staged_file(file: std::fs::File, length: u64) -> Result<ImmutableBacking, String> {
    ImmutableBacking::new(Arc::new(layer_core::tile_io::ReadSource::file(
        Arc::new(file),
        length,
    )))
    .map_err(str::to_owned)
}

fn map_stage_io_error(error: std::io::Error, name: &str) -> GalleryBackendError {
    if error.kind() == std::io::ErrorKind::StorageFull
        || matches!(error.raw_os_error(), Some(28 | 112 | 122))
    {
        GalleryBackendError::DiskFull {
            name: name.to_owned(),
            detail: layer_core::package::storage_budget::STORAGE_UNAVAILABLE.into(),
        }
    } else if matches!(
        error.kind(),
        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem
    ) {
        GalleryBackendError::ReadOnly(error.to_string())
    } else {
        GalleryBackendError::Io(error.to_string())
    }
}

fn stage_disk_full_error(desired_name: &str) -> ImportFileError {
    ImportFileError::from_backend(GalleryBackendError::DiskFull {
        name: desired_name.to_owned(),
        detail: layer_core::package::storage_budget::STORAGE_UNAVAILABLE.into(),
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn map_capy_spool_error<E>(
    err: layer_core::package::spool::SpoolError<E>,
    desired_name: &str,
    localization: &Localizer,
    facts_err: impl FnOnce(E) -> GalleryBackendError,
) -> ImportFileError {
    match err {
        layer_core::package::spool::SpoolError::Cancelled => ImportFileError::Cancelled,
        layer_core::package::spool::SpoolError::LimitExceeded => {
            ImportFileError::File(layer_ui::localize_psd_error(
                layer_ui::PSD_ERROR_TOO_LARGE.into(),
                localization,
            ))
        }
        layer_core::package::spool::SpoolError::StorageUnavailable => {
            stage_disk_full_error(desired_name)
        }
        layer_core::package::spool::SpoolError::Facts(err) => {
            ImportFileError::from_backend(facts_err(err))
        }
        layer_core::package::spool::SpoolError::Read(err) => {
            ImportFileError::File(err.to_string())
        }
        layer_core::package::spool::SpoolError::Write(err) => {
            ImportFileError::from_backend(map_stage_io_error(err, desired_name))
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct PrefixedReader {
    prefix: Vec<u8>,
    pos: usize,
    inner: Box<dyn ctk_runtime::services::ReadSeek>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Read for PrefixedReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.pos < self.prefix.len() {
            let take = (self.prefix.len() - self.pos).min(buf.len());
            buf[..take].copy_from_slice(&self.prefix[self.pos..self.pos + take]);
            self.pos += take;
            return Ok(take);
        }
        self.inner.read(buf)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Seek for PrefixedReader {
    fn seek(&mut self, _pos: SeekFrom) -> std::io::Result<u64> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "Illegal seek",
        ))
    }
}

fn map_worker_call_outcome(
    outcome: Outcome<ctk_runtime::platform::WorkerFileOutput>,
    desired_name: &str,
    localization: &Localizer,
    cancelled: &AtomicBool,
) -> Result<ctk_runtime::platform::WorkerFileOutput, ImportFileError> {
    match outcome {
        Outcome::Done(output) => Ok(output),
        Outcome::Cancelled => Err(ImportFileError::Cancelled),
        Outcome::Failed(_) if cancelled.load(Ordering::Acquire) => Err(ImportFileError::Cancelled),
        Outcome::Failed(err) if err == layer_core::package::storage_budget::STORAGE_UNAVAILABLE => {
            Err(stage_disk_full_error(desired_name))
        }
        Outcome::Failed(err) => Err(ImportFileError::File(layer_ui::localize_psd_error(err, localization))),
    }
}

async fn publish_staged_import(
    backend: &dyn GalleryBackend,
    staged: &mut StagedGalleryFile,
    desired_name: &str,
    fingerprint: DestinationFingerprint,
    storage_reservation: Option<layer_core::package::storage_budget::StorageReservation>,
    cancelled: &AtomicBool,
) -> Result<GallerySaveResult, ImportFileError> {
    if cancelled.load(Ordering::Acquire) { return Err(ImportFileError::Cancelled); }
    let saved = backend
        .publish_staged_file(staged, desired_name, fingerprint, &mut || {
            if cancelled.load(Ordering::Acquire) { Err(GalleryBackendError::Io("Image import cancelled".into())) } else { Ok(()) }
        })
        .await
        .map_err(|err| if cancelled.load(Ordering::Acquire) { ImportFileError::Cancelled } else { ImportFileError::from_backend(err) })?;
    if let Some(mut reservation) = storage_reservation {
        let _ = reservation.written(saved.bytes);
    }
    Ok(saved)
}

#[allow(clippy::too_many_arguments)]
async fn publish_prepared_package_staged(
    backend: &dyn GalleryBackend,
    folder: &FolderId,
    stack: Option<&str>,
    desired_name: &str,
    prepared: &PreparedPackage,
    memory_budget: &layer_core::MemoryBudget,
    localization: &Localizer,
    cancelled: &AtomicBool,
) -> Result<GallerySaveResult, ImportFileError> {
    use std::io::Write;
    if cancelled.load(Ordering::Acquire) {
        return Err(ImportFileError::Cancelled);
    }
    let layer_host::gallery::GalleryStageTarget {
        dir: stage_dir,
        stack: validated_stack,
    } = backend
        .stage_dir(folder, stack)
        .await
        .map_err(ImportFileError::from_backend)?;
    let (mut staged, fingerprint, storage_reservation, _memory_reservation) = match stage_dir {
        #[cfg(not(target_arch = "wasm32"))]
        Some(dir) => {
            let (mut staged, staged_file) =
                StagedGalleryFile::create_in_dir(folder.clone(), validated_stack, &dir)
                    .map_err(ImportFileError::from_backend)?;
            let fingerprint = {
                let mut writer = FingerprintWriter::new(std::io::BufWriter::new(&staged_file));
                prepared.write(&mut writer, cancelled).map_err(|err| {
                    if cancelled.load(Ordering::Acquire) {
                        ImportFileError::Cancelled
                    } else {
                        ImportFileError::from_backend(GalleryBackendError::Io(err))
                    }
                })?;
                writer.flush().map_err(|err| {
                    ImportFileError::from_backend(map_stage_io_error(err, desired_name))
                })?;
                writer.finish()
            };
            staged.sync(&staged_file).map_err(|err| {
                ImportFileError::from_backend(map_stage_io_error(err, desired_name))
            })?;
            drop(staged_file);
            (staged, fingerprint, None, None)
        }
        #[cfg(target_arch = "wasm32")]
        Some(_) => unreachable!(),
        None => {
            let budget = web_stage_budget(
                backend,
                folder,
                layer_core::ProjectLimits::for_import(),
                memory_budget,
            )
            .await;
            let limit = budget
                .storage_limit()
                .map_or(budget.package_limit, |storage| budget.package_limit.min(storage));
            struct BoundedVecWriter {
                bytes: Vec<u8>,
                limit: u64,
                hit_storage_limit: bool,
                storage_limit: Option<u64>,
            }
            impl Write for BoundedVecWriter {
                fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                    let next = (self.bytes.len() as u64).saturating_add(buf.len() as u64);
                    if next > self.limit {
                        self.hit_storage_limit =
                            self.storage_limit.is_some_and(|storage| next > storage);
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::StorageFull,
                            layer_core::package::storage_budget::STORAGE_UNAVAILABLE,
                        ));
                    }
                    self.bytes.extend_from_slice(buf);
                    Ok(buf.len())
                }
                fn flush(&mut self) -> std::io::Result<()> {
                    Ok(())
                }
            }
            let mut sink = BoundedVecWriter {
                bytes: Vec::new(),
                limit,
                hit_storage_limit: false,
                storage_limit: budget.storage_limit(),
            };
            let fingerprint = {
                let mut writer = FingerprintWriter::new(&mut sink);
                let write_res = prepared.write(&mut writer, cancelled);
                if let Err(err) = write_res {
                    if cancelled.load(Ordering::Acquire) {
                        return Err(ImportFileError::Cancelled);
                    }
                    if sink.hit_storage_limit {
                        return Err(stage_disk_full_error(desired_name));
                    }
                    if err.contains(layer_core::package::storage_budget::STORAGE_UNAVAILABLE) {
                        return Err(ImportFileError::File(layer_ui::localize_psd_error(
                            layer_ui::PSD_ERROR_TOO_LARGE.into(),
                            localization,
                        )));
                    }
                    return Err(ImportFileError::from_backend(GalleryBackendError::Io(err)));
                }
                writer.flush().map_err(|err| {
                    ImportFileError::from_backend(map_stage_io_error(err, desired_name))
                })?;
                writer.finish()
            };
            let staged_len = sink.bytes.len() as u64;
            let memory_reservation = memory_budget.admit_import(staged_len).ok_or_else(|| {
                ImportFileError::File(layer_ui::localize_psd_error(
                    layer_ui::PSD_ERROR_TOO_LARGE.into(),
                    localization,
                ))
            })?;
            let storage_reservation = budget.reserve(staged_len, desired_name)?;
            (
                StagedGalleryFile::from_bytes(folder.clone(), validated_stack, sink.bytes),
                fingerprint,
                storage_reservation,
                Some(memory_reservation),
            )
        }
    };
    publish_staged_import(
        backend,
        &mut staged,
        desired_name,
        fingerprint,
        storage_reservation,
        cancelled,
    )
    .await
}

fn batch_stop_access(error: &GalleryBackendError) -> Option<Option<GalleryAccessState>> {
    match error {
        GalleryBackendError::DiskFull { .. } => Some(None),
        GalleryBackendError::ReadOnly(_) | GalleryBackendError::Unreachable(_) => {
            Some(error.access_state())
        }
        _ => None,
    }
}

#[derive(Debug)]
enum ImportFileError {
    Cancelled,
    File(String),
    Storage {
        reason: String,
        access: Option<GalleryAccessState>,
    },
}

impl ImportFileError {
    fn from_backend(error: GalleryBackendError) -> Self {
        if let Some(access) = batch_stop_access(&error) {
            Self::Storage {
                reason: error.to_string(),
                access,
            }
        } else {
            Self::File(error.to_string())
        }
    }
}

struct ImportedGalleryCapy {
    id: GalleryRef,
    name: String,
    modified_ms: u64,
    bytes: u64,
    canvas_size: Option<[u32; 2]>,
    preview_thumb: Option<GalleryDecodedThumb>,
    has_import_report: bool,
    has_import_notes: bool,
    short_summary: Option<String>,
}

impl ImportedGalleryCapy {
    fn from_save(
        saved: GallerySaveResult,
        canvas_size: Option<[u32; 2]>,
        preview_thumb: Option<GalleryDecodedThumb>,
        has_import_report: bool,
        has_import_notes: bool,
        short_summary: Option<String>,
    ) -> Self {
        Self {
            id: saved.id,
            name: saved.name,
            modified_ms: saved.modified_ms,
            bytes: saved.bytes,
            canvas_size,
            preview_thumb,
            has_import_report,
            has_import_notes,
            short_summary,
        }
    }

    fn into_drawing(self) -> (GalleryDrawing, Option<GalleryDecodedThumb>) {
        let stack = self
            .id
            .entry
            .0
            .split_once('/')
            .map(|(dir, _)| dir.to_owned());
        let drawing = GalleryDrawing {
            id: self.id.clone(),
            name: self.name,
            stack,
            canvas_size: self.canvas_size,
            modified_ms: self.modified_ms,
            bytes: self.bytes,
            cloud: CloudState::Local,
            on_this_device: self.id.folder == FolderId::fallback(),
            open_tab: None,
            deleted_ms: None,
            original_stack: None,
            has_import_report: self.has_import_report,
            has_import_notes: self.has_import_notes,
            importing: false,
        };
        (drawing, self.preview_thumb)
    }
}

enum PsdGalleryImport {
    Imported(Box<ImportedGalleryPsd>),
    FallbackToPhoto(Option<PrefetchedReader>),
}

struct ImportedGalleryPsd {
    saved: GallerySaveResult,
    document: Option<Box<layer_core::Document>>,
    source_name: String,
    saved_composite: Option<layer_psd::SavedComposite>,
    preview_thumb: Option<GalleryDecodedThumb>,
    canvas_size: [u32; 2],
    has_import_report: bool,
    has_import_notes: bool,
    short_summary: Option<String>,
}

enum BatchFileStep {
    Done {
        outcome: GalleryImportFileOutcome,
        drawing: Option<Box<GalleryDrawing>>,
        preview_thumb: Option<GalleryDecodedThumb>,
    },
    StopBatch {
        file_name: String,
        reason: String,
        access: Option<GalleryAccessState>,
    },
}

fn gallery_drawing_from_save(
    saved: &GallerySaveResult,
    canvas_size: Option<[u32; 2]>,
    has_import_report: bool,
    has_import_notes: bool,
) -> GalleryDrawing {
    let stack = saved
        .id
        .entry
        .0
        .split_once('/')
        .map(|(dir, _)| dir.to_owned());
    GalleryDrawing {
        id: saved.id.clone(),
        name: saved.name.clone(),
        stack,
        canvas_size,
        modified_ms: saved.modified_ms,
        bytes: saved.bytes,
        cloud: CloudState::Local,
        on_this_device: saved.id.folder == FolderId::fallback(),
        open_tab: None,
        deleted_ms: None,
        original_stack: None,
        has_import_report,
        has_import_notes,
        importing: false,
    }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
async fn import_single_gallery_file(
    backend: &dyn GalleryBackend,
    file: &FileHandle,
    folder: &FolderId,
    stack: Option<&str>,
    device_name: &str,
    decoder: super::requests::OpenPhotoDecoder,
    policy: layer_ui::PhotoOpenPolicy,
    gpu: Option<&SnapshotGpu>,
    runtime: &GalleryImportRuntime<'_>,
    localization: &Localizer,
    cancelled: &Arc<AtomicBool>,
) -> SingleGalleryImportResult {
    import_single_gallery_file_classified(
        backend, file, None, folder, stack, device_name, decoder, policy, gpu, runtime, localization, cancelled,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn import_single_gallery_file_classified(
    backend: &dyn GalleryBackend,
    file: &FileHandle,
    preclassified: Option<GalleryImportFileKind>,
    folder: &FolderId,
    stack: Option<&str>,
    device_name: &str,
    decoder: super::requests::OpenPhotoDecoder,
    policy: layer_ui::PhotoOpenPolicy,
    gpu: Option<&SnapshotGpu>,
    runtime: &GalleryImportRuntime<'_>,
    localization: &Localizer,
    cancelled: &Arc<AtomicBool>,
) -> SingleGalleryImportResult {
    if cancelled.load(Ordering::Acquire) {
        return SingleGalleryImportResult::Cancelled;
    }
    let file_name = file.name().to_owned();
    let desired = import_desired_name(&file_name, localization);
    let (mut kind, mut prefetched) = match preclassified {
        Some(kind) => (kind, None),
        None => match classify_gallery_import_file_async(file, runtime.worker, backend, &desired, localization, cancelled).await {
            Ok(classified) => classified,
            Err(ImportFileError::Cancelled) => return SingleGalleryImportResult::Cancelled,
            Err(ImportFileError::File(reason) | ImportFileError::Storage { reason, .. }) => {
                return SingleGalleryImportResult::Failed {
                    reason,
                    access_banner: None,
                };
            }
        },
    };
    if kind == GalleryImportFileKind::Psd {
        match import_psd_as_capy_with_prefetched(
            backend,
            file,
            prefetched,
            folder,
            stack,
            &desired,
            gpu,
            runtime,
            true,
            localization,
            cancelled,
        )
        .await
        {
            Ok(PsdGalleryImport::FallbackToPhoto(recovered)) => {
                kind = GalleryImportFileKind::Image;
                prefetched = recovered;
            }
            Ok(PsdGalleryImport::Imported(imported)) => {
                let Some(document) = imported.document else {
                    return SingleGalleryImportResult::Failed {
                        reason: localization.text(MessageId::COMMON_ACTION_FAILED).to_string(),
                        access_banner: None,
                    };
                };
                return SingleGalleryImportResult::Psd {
                    saved: imported.saved,
                    document,
                    source_name: imported.source_name,
                    saved_composite: imported.saved_composite,
                    preview_thumb: imported.preview_thumb,
                    canvas_size: imported.canvas_size,
                    has_import_report: imported.has_import_report,
                    has_import_notes: imported.has_import_notes,
                };
            }
            Err(ImportFileError::Storage { reason, access }) => {
                return SingleGalleryImportResult::Failed {
                    reason,
                    access_banner: access,
                };
            }
            Err(ImportFileError::File(reason)) => {
                return SingleGalleryImportResult::Failed {
                    reason,
                    access_banner: None,
                };
            }
            Err(ImportFileError::Cancelled) => return SingleGalleryImportResult::Cancelled,
        }
    }
    match kind {
        GalleryImportFileKind::Unsupported | GalleryImportFileKind::Psd => SingleGalleryImportResult::Failed {
            reason: localization
                .text(MessageId::GALLERY_IMPORT_REASON_UNSUPPORTED)
                .to_string(),
            access_banner: None,
        },
        GalleryImportFileKind::Capy => match import_capy_file_with_prefetched(
            backend,
            file,
            prefetched,
            folder,
            stack,
            &desired,
            runtime,
            localization,
            cancelled,
        )
        .await
        {
            Ok(imported) => {
                let (drawing, preview_thumb) = imported.into_drawing();
                SingleGalleryImportResult::Drawing { drawing, preview_thumb }
            }
            Err(ImportFileError::Storage { reason, access }) => SingleGalleryImportResult::Failed {
                reason,
                access_banner: access,
            },
            Err(ImportFileError::File(reason)) => SingleGalleryImportResult::Failed {
                reason,
                access_banner: None,
            },
            Err(ImportFileError::Cancelled) => SingleGalleryImportResult::Cancelled,
        },
        GalleryImportFileKind::Image => match import_image_as_capy(
            backend,
            file,
            prefetched,
            folder,
            stack,
            &desired,
            device_name,
            decoder,
            policy,
            gpu,
            runtime,
            localization,
            cancelled,
        )
        .await
        {
            Ok(imported) => {
                let (drawing, preview_thumb) = imported.into_drawing();
                SingleGalleryImportResult::Drawing { drawing, preview_thumb }
            }
            Err(ImportFileError::Storage { reason, access }) => SingleGalleryImportResult::Failed {
                reason,
                access_banner: access,
            },
            Err(ImportFileError::File(reason)) => SingleGalleryImportResult::Failed {
                reason,
                access_banner: None,
            },
            Err(ImportFileError::Cancelled) => SingleGalleryImportResult::Cancelled,
        },
    }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
async fn import_batch_gallery_file(
    backend: &dyn GalleryBackend,
    file: &FileHandle,
    folder: &FolderId,
    stack: Option<&str>,
    device_name: &str,
    decoder: super::requests::OpenPhotoDecoder,
    policy: layer_ui::PhotoOpenPolicy,
    gpu: Option<&SnapshotGpu>,
    runtime: &GalleryImportRuntime<'_>,
    localization: &Localizer,
    cancelled: &Arc<AtomicBool>,
) -> BatchFileStep {
    import_batch_gallery_file_classified(
        backend, file, None, folder, stack, device_name, decoder, policy, gpu, runtime, localization, cancelled,
    )
    .await
}

fn gallery_import_outcome(
    target: GalleryRef,
    name: String,
    has_import_report: bool,
    has_import_notes: bool,
    short_summary: Option<String>,
) -> GalleryImportFileOutcome {
    if has_import_report {
        GalleryImportFileOutcome::ImportedWithChanges {
            target,
            name,
            summary: short_summary.unwrap_or_default(),
            has_notes: has_import_notes,
        }
    } else {
        GalleryImportFileOutcome::ImportedClean { target, name }
    }
}

#[allow(clippy::too_many_arguments)]
async fn import_batch_gallery_file_classified(
    backend: &dyn GalleryBackend,
    file: &FileHandle,
    preclassified: Option<GalleryImportFileKind>,
    folder: &FolderId,
    stack: Option<&str>,
    device_name: &str,
    decoder: super::requests::OpenPhotoDecoder,
    policy: layer_ui::PhotoOpenPolicy,
    gpu: Option<&SnapshotGpu>,
    runtime: &GalleryImportRuntime<'_>,
    localization: &Localizer,
    cancelled: &Arc<AtomicBool>,
) -> BatchFileStep {
    let file_name = file.name().to_owned();
    let desired = import_desired_name(&file_name, localization);
    let (mut kind, mut prefetched) = match preclassified {
        Some(kind) => (kind, None),
        None => match classify_gallery_import_file_async(file, runtime.worker, backend, &desired, localization, cancelled).await {
            Ok(classified) => classified,
            Err(ImportFileError::Cancelled) => {
                return BatchFileStep::Done {
                    outcome: GalleryImportFileOutcome::Cancelled { file_name },
                    drawing: None,
                    preview_thumb: None,
                };
            }
            Err(ImportFileError::File(reason)) => {
                return BatchFileStep::Done {
                    outcome: GalleryImportFileOutcome::Failed { file_name, reason },
                    drawing: None,
                    preview_thumb: None,
                };
            }
            Err(ImportFileError::Storage { reason, access }) => return BatchFileStep::StopBatch { file_name, reason, access },
        },
    };
    if kind == GalleryImportFileKind::Psd {
        match import_psd_as_capy_with_prefetched(
            backend,
            file,
            prefetched,
            folder,
            stack,
            &desired,
            gpu,
            runtime,
            false,
            localization,
            cancelled,
        )
        .await
        {
            Ok(PsdGalleryImport::FallbackToPhoto(recovered)) => {
                kind = GalleryImportFileKind::Image;
                prefetched = recovered;
            }
            Ok(PsdGalleryImport::Imported(imported)) => {
                let drawing = gallery_drawing_from_save(
                    &imported.saved,
                    Some(imported.canvas_size),
                    imported.has_import_report,
                    imported.has_import_notes,
                );
                let outcome = gallery_import_outcome(
                    imported.saved.id,
                    imported.saved.name,
                    imported.has_import_report,
                    imported.has_import_notes,
                    imported.short_summary,
                );
                return BatchFileStep::Done {
                    outcome,
                    drawing: Some(Box::new(drawing)),
                    preview_thumb: imported.preview_thumb,
                };
            }
            Err(ImportFileError::Cancelled) => {
                return BatchFileStep::Done {
                    outcome: GalleryImportFileOutcome::Cancelled { file_name },
                    drawing: None,
                    preview_thumb: None,
                };
            }
            Err(ImportFileError::File(reason)) => {
                return BatchFileStep::Done {
                    outcome: GalleryImportFileOutcome::Failed { file_name, reason },
                    drawing: None,
                    preview_thumb: None,
                };
            }
            Err(ImportFileError::Storage { reason, access }) => {
                return BatchFileStep::StopBatch {
                    file_name,
                    reason,
                    access,
                };
            }
        }
    }
    match kind {
        GalleryImportFileKind::Unsupported | GalleryImportFileKind::Psd => BatchFileStep::Done {
            outcome: GalleryImportFileOutcome::Unsupported { file_name },
            drawing: None,
            preview_thumb: None,
        },
        GalleryImportFileKind::Capy => match import_capy_file_with_prefetched(
            backend,
            file,
            prefetched,
            folder,
            stack,
            &desired,
            runtime,
            localization,
            cancelled,
        )
        .await
        {
            Ok(imported) => {
                let outcome = GalleryImportFileOutcome::ImportedClean {
                    target: imported.id.clone(),
                    name: imported.name.clone(),
                };
                let (drawing, preview_thumb) = imported.into_drawing();
                BatchFileStep::Done {
                    outcome,
                    drawing: Some(Box::new(drawing)),
                    preview_thumb,
                }
            }
            Err(ImportFileError::Cancelled) => BatchFileStep::Done {
                outcome: GalleryImportFileOutcome::Cancelled { file_name },
                drawing: None,
                preview_thumb: None,
            },
            Err(ImportFileError::File(reason)) => BatchFileStep::Done {
                outcome: GalleryImportFileOutcome::Failed { file_name, reason },
                drawing: None,
                preview_thumb: None,
            },
            Err(ImportFileError::Storage { reason, access }) => BatchFileStep::StopBatch {
                file_name,
                reason,
                access,
            },
        },
        GalleryImportFileKind::Image => match import_image_as_capy(
            backend,
            file,
            prefetched,
            folder,
            stack,
            &desired,
            device_name,
            decoder,
            policy,
            gpu,
            runtime,
            localization,
            cancelled,
        )
        .await
        {
            Ok(imported) => {
                let outcome = gallery_import_outcome(
                    imported.id.clone(),
                    imported.name.clone(),
                    imported.has_import_report,
                    imported.has_import_notes,
                    imported.short_summary.clone(),
                );
                let (drawing, preview_thumb) = imported.into_drawing();
                BatchFileStep::Done {
                    outcome,
                    drawing: Some(Box::new(drawing)),
                    preview_thumb,
                }
            }
            Err(ImportFileError::Cancelled) => BatchFileStep::Done {
                outcome: GalleryImportFileOutcome::Cancelled { file_name },
                drawing: None,
                preview_thumb: None,
            },
            Err(ImportFileError::File(reason)) => BatchFileStep::Done {
                outcome: GalleryImportFileOutcome::Failed { file_name, reason },
                drawing: None,
                preview_thumb: None,
            },
            Err(ImportFileError::Storage { reason, access }) => BatchFileStep::StopBatch {
                file_name,
                reason,
                access,
            },
        },
    }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn import_capy_file(
    backend: &dyn GalleryBackend,
    file: &FileHandle,
    folder: &FolderId,
    stack: Option<&str>,
    desired_name: &str,
    _device_name: &str,
    localization: &Localizer,
    cancelled: &AtomicBool,
) -> Result<ImportedGalleryCapy, ImportFileError> {
    let memory_budget = layer_core::MemoryBudget::process();
    let runtime = GalleryImportRuntime {
        worker: None,
        yielder: TurnYielder::immediate(),
        memory_budget: &memory_budget,
    };
    pollster::block_on(import_capy_file_with_prefetched(
        backend,
        file,
        None,
        folder,
        stack,
        desired_name,
        &runtime,
        localization,
        cancelled,
    ))
}

#[cfg(not(target_arch = "wasm32"))]
fn open_zip_stream(
    file: &FileHandle,
    prefetched: Option<PrefetchedReader>,
    cancelled: &AtomicBool,
    damaged: &impl Fn() -> ImportFileError,
    mut on_known_len: impl FnMut(u64) -> Result<(), ImportFileError>,
) -> Result<(Vec<u8>, Box<dyn Read>), ImportFileError> {
    if let Some((prefix, reader)) = prefetched {
        if !prefix.starts_with(b"PK\x03\x04") { return Err(damaged()); }
        return Ok((prefix, reader));
    }
    if let Some(path) = file.local_path() && let Ok(meta) = std::fs::metadata(path) {
        on_known_len(meta.len())?;
    }
    let mut reader = file.read().map_err(|err| ImportFileError::File(err.to_string()))?;
    if let Ok(len) = reader.seek(SeekFrom::End(0)) {
        on_known_len(len)?;
        let _ = reader.seek(SeekFrom::Start(0));
    }
    let mut head = [0u8; 4];
    let mut got = 0usize;
    while got < head.len() {
        if cancelled.load(Ordering::Acquire) { return Err(ImportFileError::Cancelled); }
        let n = reader.read(&mut head[got..]).map_err(|err| ImportFileError::File(err.to_string()))?;
        if n == 0 { break; }
        got += n;
    }
    if cancelled.load(Ordering::Acquire) { return Err(ImportFileError::Cancelled); }
    if got < 4 || &head != b"PK\x03\x04" { return Err(damaged()); }
    Ok((head.to_vec(), reader))
}

#[allow(clippy::too_many_arguments)]
async fn read_gallery_drawing(
    backend: &dyn GalleryBackend,
    target: GalleryRef,
    worker: Option<&WorkerLane>,
    platform_handle: crate::capy_app::GalleryFileHandle,
    decoder: super::requests::OpenPhotoDecoder,
    policy: layer_ui::PhotoOpenPolicy,
    localization: &Localizer,
    yielder: TurnYielder,
) -> Result<(GalleryRef, layer_core::Document, DocumentLocation, Option<DestinationFingerprint>, u64, u64), String> {
    let mut opened_file = match worker {
        Some(_) => backend.open_import_file(&target).await,
        None => backend.open_file(&target).await,
    }
    .map_err(|e| e.to_string())?;
    if let (Some(worker), Some(file)) = (worker, platform_handle(&mut opened_file)) {
        let location = DocumentLocation { uri: opened_file.uri, name: opened_file.name };
        let request = psd_worker::encode_drawing_open_request();
        let output = match worker.call_file(psd_worker::capy_stage_file_worker_job, request, psd_worker::worker_input_file(&file)).await {
            Outcome::Done(output) => output,
            Outcome::Cancelled => return Err(localization.text(MessageId::COMMON_ACTION_FAILED).to_string()),
            Outcome::Failed(error) => return Err(layer_ui::localize_psd_error(error, localization)),
        };
        let (document, fingerprint) = psd_worker::decode_drawing_open_response_async(output, yielder).await?;
        return Ok((target, document, location, Some(fingerprint), opened_file.modified_ms, opened_file.bytes));
    }
    let bytes = opened_file.bytes;
    let modified_ms = opened_file.modified_ms;
    let fallback_location = opened_file
        .local_path
        .as_deref()
        .map(|path| gallery_file_location(path, &target))
        .unwrap_or_else(|| DocumentLocation {
            uri: opened_file.uri.clone(),
            name: opened_file.name.clone(),
        });
    let local_path = opened_file.local_path.clone();
    let file = opened_gallery_handle(opened_file)
        .ok_or_else(|| localization.text(MessageId::COMMON_ACTION_FAILED).to_string())?;
    let cancelled = AtomicBool::new(false);
    let opened = super::requests::read_open(
        file,
        decoder,
        policy,
        localization,
        &cancelled,
        false,
    )?;
    let super::requests::Opened::Drawing(drawing) = opened else {
        return Err(localization.text(MessageId::COMMON_ACTION_FAILED).to_string());
    };
    let super::requests::OpenedDrawing { project: document, location, fingerprint, .. } = *drawing;
    let fingerprint = fingerprint.or_else(|| {
        local_path
            .as_deref()
            .and_then(|path| DestinationFingerprint::observe_path(path, None))
    });
    let location = location.unwrap_or(fallback_location);
    Ok((target, document, location, fingerprint, modified_ms, bytes))
}

#[allow(clippy::too_many_arguments)]
async fn import_worker_package(
    backend: &dyn GalleryBackend,
    worker: &WorkerLane,
    job: ctk_runtime::platform::WorkerFileJob,
    request: Vec<u8>,
    file: &FileHandle,
    folder: &FolderId,
    validated_stack: Option<String>,
    budget: &WebStageBudget,
    (pre_memory, pre_storage): (Option<layer_core::MemoryReservation>, Option<(u64, layer_core::package::storage_budget::StorageReservation)>),
    desired_name: &str,
    runtime: &GalleryImportRuntime<'_>,
    localization: &Localizer,
    cancelled: &AtomicBool,
) -> Result<ImportedGalleryCapy, ImportFileError> {
    let output = map_worker_call_outcome(
        worker.call_file(job, request, psd_worker::worker_input_file(file)).await,
        desired_name, localization, cancelled,
    )?;
    let decoded = psd_worker::decode_capy_stage_response_async(
        output, budget.package_limit, budget.storage_available, runtime.memory_budget, pre_memory, cancelled, runtime.yielder,
    ).await.map_err(|err| map_worker_stage_error(err, desired_name, localization))?;
    let storage_reservation = match pre_storage {
        Some((reserved, reservation)) if reserved >= decoded.len => Some(reservation),
        other => { drop(other); budget.reserve(decoded.len, desired_name)? }
    };
    let chunks = decoded.chunks;
    let mut staged = StagedGalleryFile::from_stream(
        folder.clone(), validated_stack, decoded.len,
        Arc::new(move |out| psd_worker::write_worker_buffers(&chunks, out)),
    );
    let saved = publish_staged_import(backend, &mut staged, desired_name, decoded.fingerprint, storage_reservation, cancelled).await?;
    Ok(ImportedGalleryCapy::from_save(
        saved, decoded.meta.canvas_size, decoded.meta.preview_thumb, decoded.meta.has_import_report, decoded.meta.has_import_notes, None,
    ))
}

#[allow(clippy::too_many_arguments)]
async fn import_capy_file_with_prefetched(
    backend: &dyn GalleryBackend,
    file: &FileHandle,
    prefetched: Option<PrefetchedReader>,
    folder: &FolderId,
    stack: Option<&str>,
    desired_name: &str,
    runtime: &GalleryImportRuntime<'_>,
    localization: &Localizer,
    cancelled: &AtomicBool,
) -> Result<ImportedGalleryCapy, ImportFileError> {
    if cancelled.load(Ordering::Acquire) {
        return Err(ImportFileError::Cancelled);
    }
    let damaged = || {
        ImportFileError::File(
            localization
                .text(MessageId::DOCUMENTS_IMPORT_ERROR_DAMAGED)
                .to_string(),
        )
    };
    let project_limits = layer_core::ProjectLimits::for_import();

    let layer_host::gallery::GalleryStageTarget {
        dir: stage_dir,
        stack: validated_stack,
    } = backend
        .stage_dir(folder, stack)
        .await
        .map_err(ImportFileError::from_backend)?;

    if stage_dir.is_none() {
        let too_large = || {
            ImportFileError::File(layer_ui::localize_psd_error(
                layer_ui::PSD_ERROR_TOO_LARGE.into(),
                localization,
            ))
        };
        let budget = web_stage_budget(backend, folder, project_limits, runtime.memory_budget).await;
        if cancelled.load(Ordering::Acquire) {
            return Err(ImportFileError::Cancelled);
        }
        let mut pre_memory = None;
        let mut pre_storage = None;
        if let Some(known_len) = file.byte_len() {
            if budget.storage_limit().is_some_and(|limit| known_len > limit) {
                return Err(stage_disk_full_error(desired_name));
            }
            if known_len > budget.package_limit {
                return Err(too_large());
            }
            if known_len < 4 {
                return Err(damaged());
            }
            pre_memory = Some(
                runtime
                    .memory_budget
                    .admit_import(known_len)
                    .ok_or_else(&too_large)?,
            );
            pre_storage = budget
                .reserve(known_len, desired_name)?
                .map(|reservation| (known_len, reservation));
        }
        if let Some(worker) = runtime.worker {
            let prefix = file
                .read_prefix(4)
                .await
                .map_err(|err| ImportFileError::File(err.to_string()))?;
            if cancelled.load(Ordering::Acquire) {
                return Err(ImportFileError::Cancelled);
            }
            if prefix.len() < 4 || &prefix[..4] != b"PK\x03\x04" {
                return Err(damaged());
            }
            let req = psd_worker::encode_capy_stage_request(budget.package_limit, budget.storage_available);
            return import_worker_package(
                backend, worker, psd_worker::capy_stage_file_worker_job, req, file, folder, validated_stack, &budget,
                (pre_memory, pre_storage), desired_name, runtime, localization, cancelled,
            )
            .await;
        }

        #[cfg(target_arch = "wasm32")]
        {
            let _ = (prefetched, pre_memory, pre_storage);
            return Err(ImportFileError::File(localization.text(MessageId::COMMON_ACTION_FAILED).to_string()));
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            drop(pre_storage);
            let spool_scope = budget.storage_available.and_then(|_| budget.storage_scope.clone());
            let mut spool = layer_core::package::spool::BoundedSpool::in_memory(
                budget.package_limit, 64 * 1024, layer_core::package::storage_budget::StorageBudget::process(), spool_scope.clone(),
            );
            let (prefix, mut reader) = open_zip_stream(file, prefetched, cancelled, &damaged, |len| {
                spool.preflight_len(len).map_err(|err| map_capy_spool_error(err, desired_name, localization, GalleryBackendError::Io))?;
                if pre_memory.is_none() {
                    pre_memory = Some(runtime.memory_budget.admit_import(len).ok_or_else(&too_large)?);
                }
                spool.set_limit(len);
                Ok(())
            })?;
            let mut chunk_writer = psd_worker::ChunkedBufferWriter::new();
            let mut chained = Read::chain(prefix.as_slice(), reader.as_mut());
            let (fp, total) = spool.copy_into(&mut chained, FingerprintWriter::new(&mut chunk_writer), cancelled)
                .map_err(|err| map_capy_spool_error(err, desired_name, localization, GalleryBackendError::Io))?;
            let fingerprint = fp.finish();
            drop(reader);
            let outcome = async {
                let _memory_reservation = match pre_memory {
                    Some(reservation) if reservation.reserved_bytes() >= total => reservation,
                    other => { drop(other); runtime.memory_budget.admit_import(total).ok_or_else(&too_large)? }
                };
                let chunks = chunk_writer.finish();
                let backing = ImmutableBacking::new(Arc::new(psd_worker::WorkerChunkedSource::new(chunks.clone()).map_err(|_| damaged())?))
                    .map_err(|_| damaged())?;
                let meta = psd_worker::validate_capy_backing(backing, project_limits, cancelled)
                    .map_err(|err| map_worker_stage_error(err, desired_name, localization))?;
                let mut staged = StagedGalleryFile::from_stream(
                    folder.clone(), validated_stack, total,
                    Arc::new(move |out| psd_worker::write_worker_buffers(&chunks, out)),
                );
                let saved = publish_staged_import(backend, &mut staged, desired_name, fingerprint, None, cancelled).await?;
                Ok(ImportedGalleryCapy::from_save(saved, meta.canvas_size, meta.preview_thumb, meta.has_import_report, meta.has_import_notes, None))
            }.await;
            if outcome.is_err() && let Some(scope) = &spool_scope {
                layer_core::package::storage_budget::StorageBudget::process().record_removed(scope, total);
            }
            return outcome;
        }
    }

    #[cfg(target_arch = "wasm32")]
    unreachable!();

    #[cfg(not(target_arch = "wasm32"))]
    {
        let max_package_bytes = layer_ui::ImportSource::Master
            .input_bytes_limit(project_limits, layer_ui::photo_decode_limits());
        let dir = stage_dir.expect("native stage directory");

        let mut spool = layer_core::package::spool::BoundedSpool::new(
            layer_core::package::spool::SpoolDestination::Staged {
                directory: &dir,
                prefix: ".capy-import",
            },
            max_package_bytes,
            layer_core::package::spool::SPOOL_CHUNK_BYTES,
            layer_core::package::storage_budget::StorageBudget::process(),
            |path| backend.storage_facts(path),
        )
        .map_err(|err| map_capy_spool_error(err, desired_name, localization, |e| e))?;

        let (prefix, mut reader) = open_zip_stream(file, prefetched, cancelled, &damaged, |len| {
            spool.preflight_len(len).map_err(|err| {
                map_capy_spool_error(err, desired_name, localization, GalleryBackendError::Io)
            })?;
            spool.set_limit(len);
            Ok(())
        })?;

        struct TapReader<R, W> {
            reader: R,
            writer: W,
        }
        impl<R: Read, W: std::io::Write> Read for TapReader<R, W> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = self.reader.read(buf)?;
                if n > 0 {
                    let _ = self.writer.write_all(&buf[..n]);
                }
                Ok(n)
            }
        }

        let mut tap = TapReader {
            reader: Read::chain(prefix.as_slice(), reader.as_mut()),
            writer: FingerprintWriter::new(std::io::sink()),
        };
        let mut spooled = spool.copy(&mut tap, cancelled).map_err(|err| {
            map_capy_spool_error(err, desired_name, localization, GalleryBackendError::Io)
        })?;
        let fingerprint = tap.writer.finish();
        drop(reader);

        let staged_len = spooled.written();
        let staged_file = spooled.take_file().ok_or_else(damaged)?;
        let mut staged = StagedGalleryFile::from_spool(folder.clone(), validated_stack, spooled);
        let backing = backing_from_staged_file(staged_file, staged_len).map_err(|_| damaged())?;

        let meta = psd_worker::validate_capy_backing(backing, project_limits, cancelled)
            .map_err(|err| map_worker_stage_error(err, desired_name, localization))?;
        let saved = publish_staged_import(
            backend,
            &mut staged,
            desired_name,
            fingerprint,
            None,
            cancelled,
        )
        .await?;
        Ok(ImportedGalleryCapy::from_save(
            saved,
            meta.canvas_size,
            meta.preview_thumb,
            meta.has_import_report,
            meta.has_import_notes,
            None,
        ))
    }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn import_psd_as_capy(
    backend: &dyn GalleryBackend,
    file: &FileHandle,
    folder: &FolderId,
    stack: Option<&str>,
    desired_name: &str,
    _device_name: &str,
    gpu: Option<&SnapshotGpu>,
    localization: &Localizer,
    cancelled: &AtomicBool,
) -> Result<ImportedGalleryPsd, ImportFileError> {
    let memory_budget = layer_core::MemoryBudget::process();
    let runtime = GalleryImportRuntime {
        worker: None,
        yielder: TurnYielder::immediate(),
        memory_budget: &memory_budget,
    };
    let cancel_arc = Arc::new(AtomicBool::new(cancelled.load(Ordering::Acquire)));
    match pollster::block_on(import_psd_as_capy_with_prefetched(
        backend,
        file,
        None,
        folder,
        stack,
        desired_name,
        gpu,
        &runtime,
        true,
        localization,
        &cancel_arc,
    ))? {
        PsdGalleryImport::Imported(imported) => Ok(*imported),
        PsdGalleryImport::FallbackToPhoto(_) => Err(ImportFileError::File(
            localization.text(MessageId::COMMON_ACTION_FAILED).to_string(),
        )),
    }
}

#[allow(clippy::too_many_arguments)]
async fn import_psd_as_capy_with_prefetched(
    backend: &dyn GalleryBackend,
    file: &FileHandle,
    prefetched: Option<PrefetchedReader>,
    folder: &FolderId,
    stack: Option<&str>,
    desired_name: &str,
    gpu: Option<&SnapshotGpu>,
    runtime: &GalleryImportRuntime<'_>,
    need_document: bool,
    localization: &Localizer,
    cancelled: &Arc<AtomicBool>,
) -> Result<PsdGalleryImport, ImportFileError> {
    if cancelled.load(Ordering::Acquire) {
        return Err(ImportFileError::Cancelled);
    }
    let source_name = file.name().to_owned();
    let project_limits = layer_core::ProjectLimits::for_import();
    let mut psd_limits = layer_psd::PsdImportLimits {
        project: project_limits,
        memory_budget: Some(runtime.memory_budget.clone()),
        ..layer_psd::PsdImportLimits::default()
    };
    psd_limits.max_file_bytes = layered_input_limit(project_limits);

    if let Some(worker) = runtime.worker {
        if file
            .byte_len()
            .is_some_and(|len| len > psd_limits.max_file_bytes)
        {
            return Err(ImportFileError::File(layer_ui::localize_psd_error(
                layer_ui::PSD_ERROR_TOO_LARGE.into(),
                localization,
            )));
        }
        let layer_host::gallery::GalleryStageTarget {
            dir: stage_dir,
            stack: validated_stack,
        } = backend
            .stage_dir(folder, stack)
            .await
            .map_err(ImportFileError::from_backend)?;
        let budget = web_stage_budget(backend, folder, project_limits, runtime.memory_budget).await;
        if cancelled.load(Ordering::Acquire) {
            return Err(ImportFileError::Cancelled);
        }
        let worker_name = if source_name.is_empty() {
            "Drawing.psd".to_owned()
        } else {
            source_name.clone()
        };
        let req = psd_worker::encode_open_request(&worker_name).map_err(ImportFileError::File)?;
        let worker_outcome = worker
            .call_file(psd_worker::psd_open_file_worker_job, req, psd_worker::worker_input_file(file))
            .await;
        if matches!(&worker_outcome, Outcome::Failed(err) if err == psd_worker::LAYERED_TIFF_FALLBACK) {
            return Ok(PsdGalleryImport::FallbackToPhoto(prefetched));
        }
        let output = map_worker_call_outcome(worker_outcome, desired_name, localization, cancelled)?;
        let decoded = psd_worker::decode_gallery_psd_response_async(
            output, need_document, budget.package_limit, budget.storage_available, runtime.memory_budget, localization, cancelled, runtime.yielder,
        ).await.map_err(|err| map_worker_stage_error(err, desired_name, localization))?;
        let (mut staged, storage_reservation) = match stage_dir {
            #[cfg(not(target_arch = "wasm32"))]
            Some(dir) => {
                let (mut staged, mut staged_file) = StagedGalleryFile::create_in_dir(folder.clone(), validated_stack, &dir)
                    .map_err(ImportFileError::from_backend)?;
                psd_worker::write_worker_buffers(&decoded.package_chunks, &mut staged_file)
                    .map_err(|err| ImportFileError::from_backend(GalleryBackendError::Io(err)))?;
                staged.sync(&staged_file).map_err(|err| ImportFileError::from_backend(map_stage_io_error(err, desired_name)))?;
                drop(staged_file);
                (staged, None)
            }
            #[cfg(target_arch = "wasm32")]
            Some(_) => unreachable!(),
            None => {
                let reservation = budget.reserve(decoded.package_len, desired_name)?;
                let chunks = decoded.package_chunks;
                (
                    StagedGalleryFile::from_stream(
                        folder.clone(), validated_stack, decoded.package_len,
                        Arc::new(move |out| psd_worker::write_worker_buffers(&chunks, out)),
                    ),
                    reservation,
                )
            }
        };
        let saved = publish_staged_import(backend, &mut staged, desired_name, decoded.fingerprint, storage_reservation, cancelled).await?;
        return Ok(PsdGalleryImport::Imported(Box::new(ImportedGalleryPsd {
            saved,
            document: decoded.document.map(Box::new),
            source_name,
            saved_composite: decoded.saved_composite,
            preview_thumb: None,
            canvas_size: decoded.canvas_size,
            has_import_report: decoded.has_import_report,
            has_import_notes: decoded.has_import_notes,
            short_summary: decoded.short_summary,
        })));
    }

    #[cfg(target_arch = "wasm32")]
    {
        let _ = (prefetched, gpu, need_document);
        Err(ImportFileError::File(
            localization.text(MessageId::DOCUMENTS_IMPORT_ERROR_WORKER_UNAVAILABLE).to_string(),
        ))
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        let map_psd_err = |err: layer_psd::PsdImportError| {
            if matches!(err, layer_psd::PsdImportError::Cancelled)
                || cancelled.load(Ordering::Acquire)
            {
                ImportFileError::Cancelled
            } else if matches!(err, layer_psd::PsdImportError::StorageUnavailable) {
                stage_disk_full_error(desired_name)
            } else {
                let encoded = layer_ui::encode_psd_import_error(&err, false);
                ImportFileError::File(layer_ui::localize_psd_error(encoded, localization))
            }
        };

        let (psd_result, fallback_reader, prefetched_tiff) = match prefetched {
            Some((prefix, mut reader)) => {
                let is_tiff = layer_psd::sniff_tiff(&prefix);
                if reader.seek(SeekFrom::Start(0)).is_ok() {
                    let res = layer_psd::import_psd_reader(
                        &mut reader,
                        &source_name,
                        &psd_limits,
                        cancelled.as_ref(),
                    );
                    (res, Some((prefix, reader)), Some(is_tiff))
                } else {
                    let res = layer_psd::import_psd_reader(
                        PrefixedReader {
                            prefix,
                            pos: 0,
                            inner: reader,
                        },
                        &source_name,
                        &psd_limits,
                        cancelled.as_ref(),
                    );
                    (res, None, Some(is_tiff))
                }
            }
            None => {
                if let Some(path) = file.local_path() {
                    let source = layer_psd::FileSource::open(path)
                        .map(layer_psd::Source::new)
                        .map_err(|err| ImportFileError::File(err.to_string()))?;
                    let res = layer_psd::import_psd_source(
                        source,
                        &source_name,
                        &psd_limits,
                        cancelled.as_ref(),
                    );
                    (res, None, None)
                } else {
                    let mut reader = file
                        .read()
                        .map_err(|err| ImportFileError::File(err.to_string()))?;
                    if reader.seek(SeekFrom::Start(0)).is_ok() {
                        let res = layer_psd::import_psd_reader(
                            &mut reader,
                            &source_name,
                            &psd_limits,
                            cancelled.as_ref(),
                        );
                        (res, Some((Vec::new(), reader)), None)
                    } else {
                        let res = layer_psd::import_psd_reader(
                            reader,
                            &source_name,
                            &psd_limits,
                            cancelled.as_ref(),
                        );
                        (res, None, None)
                    }
                }
            }
        };
        let outcome = match psd_result {
            Ok(outcome) => outcome,
            Err(layer_psd::PsdImportError::NotPsd) => {
                let mut recovered = fallback_reader;
                let is_tiff = match prefetched_tiff {
                    Some(tiff) => tiff,
                    None => match recovered.as_mut() {
                        Some((prefix, reader)) => {
                            let mut magic = [0u8; 4];
                            let ok = reader.seek(SeekFrom::Start(0)).is_ok()
                                && reader.read_exact(&mut magic).is_ok()
                                && layer_psd::sniff_tiff(&magic);
                            if ok {
                                prefix.clear();
                                prefix.extend_from_slice(&magic);
                            }
                            ok
                        }
                        None => file.read_prefix(4).await.is_ok_and(|p| layer_psd::sniff_tiff(&p)),
                    },
                };
                if is_tiff {
                    let rewound = recovered.and_then(|(prefix, mut reader)| {
                        reader.seek(SeekFrom::Start(0)).ok().map(|_| (prefix, reader))
                    });
                    return Ok(PsdGalleryImport::FallbackToPhoto(rewound));
                }
                return Err(map_psd_err(layer_psd::PsdImportError::NotPsd));
            }
            Err(err) => return Err(map_psd_err(err)),
        };
        let document = outcome.document;
        document
            .admit(project_limits)
            .and_then(|()| layer_color::validate_document_color(&document))
            .map_err(|err| {
                if cancelled.load(Ordering::Acquire) {
                    ImportFileError::Cancelled
                } else {
                    ImportFileError::File(layer_ui::localize_psd_error(err, localization))
                }
            })?;
        if cancelled.load(Ordering::Acquire) {
            return Err(ImportFileError::Cancelled);
        }
        let canvas_size = document.composition().size;
        let has_import_report = document.import_report().is_some();
        let has_import_notes = document.has_import_notes();
        let short_summary = document
            .import_report()
            .map(|report| layer_ui::format_import_report_short_summary(report, localization));
        let capture = document
            .artwork
            .capture(layer_core::CaptureCheckpoint {
                document: document.artwork.id,
                owner: document.owner,
                session_generation: 1,
                artwork_generation: document.revision,
                working_generation: document.working.generation,
                edit_checkpoint: 0,
            })
            .map_err(|err| ImportFileError::File(err.to_string()))?;
        let preview = gpu.and_then(|gpu| gpu.package_preview(&capture, cancelled.as_ref())).or_else(|| {
            outcome.saved_composite.as_ref().and_then(|composite| psd_worker::source_preview(&capture, &composite.image, cancelled.as_ref()))
        });
        if cancelled.load(Ordering::Acquire) {
            return Err(ImportFileError::Cancelled);
        }
        let preview_thumb = preview
            .as_ref()
            .map(|preview| decoded_thumb_from_preview(&preview.preview));
        let prepared =
            PreparedPackage::prepare(&capture, preview, cancelled.as_ref()).map_err(|err| {
                if cancelled.load(Ordering::Acquire) {
                    ImportFileError::Cancelled
                } else {
                    ImportFileError::File(err)
                }
            })?;
        let saved = publish_prepared_package_staged(
            backend,
            folder,
            stack,
            desired_name,
            &prepared,
            runtime.memory_budget,
            localization,
            cancelled.as_ref(),
        )
        .await?;
        Ok(PsdGalleryImport::Imported(Box::new(ImportedGalleryPsd {
            saved,
            document: need_document.then(|| Box::new(document)),
            source_name,
            saved_composite: outcome.saved_composite,
            preview_thumb,
            canvas_size,
            has_import_report,
            has_import_notes,
            short_summary,
        })))
    }
}

#[allow(clippy::too_many_arguments)]
async fn import_image_as_capy(
    backend: &dyn GalleryBackend,
    file: &FileHandle,
    prefetched: Option<PrefetchedReader>,
    folder: &FolderId,
    stack: Option<&str>,
    desired_name: &str,
    _device_name: &str,
    decoder: super::requests::OpenPhotoDecoder,
    policy: layer_ui::PhotoOpenPolicy,
    gpu: Option<&SnapshotGpu>,
    runtime: &GalleryImportRuntime<'_>,
    localization: &Localizer,
    cancelled: &AtomicBool,
) -> Result<ImportedGalleryCapy, ImportFileError> {
    let photo_limits = layer_color::photo::DecodeLimits::from_memory_budget(
        layer_color::photo::PhotoMemoryBudget::from_limit(
            runtime.memory_budget.import_headroom_bytes(),
        ),
    );
    #[cfg(target_arch = "wasm32")]
    {
        let photo_limit = layer_ui::ImportSource::Photo.input_bytes_limit(
            layer_core::ProjectLimits::for_import(),
            photo_limits,
        );
        if file.byte_len().is_some_and(|len| len > photo_limit) {
            return Err(ImportFileError::File(layer_ui::localize_psd_error(
                layer_ui::PSD_ERROR_TOO_LARGE.into(),
                localization,
            )));
        }
    }
    if let Some(worker) = runtime.worker {
        let target = backend.stage_dir(folder, stack).await.map_err(ImportFileError::from_backend)?;
        if target.dir.is_none() {
            let budget = web_stage_budget(backend, folder, layer_core::ProjectLimits::for_import(), runtime.memory_budget).await;
            if cancelled.load(Ordering::Acquire) {
                return Err(ImportFileError::Cancelled);
            }
            let request = psd_worker::encode_picture_request(&super::requests::open_name(file, localization), policy)
                .map_err(ImportFileError::File)?;
            return import_worker_package(
                backend, worker, psd_worker::picture_package_file_worker_job, request, file, folder, target.stack, &budget,
                (None, None), desired_name, runtime, localization, cancelled,
            )
            .await;
        }
    }
    let opened = match prefetched {
        Some((prefix, mut reader)) => {
            let seekable: Box<dyn ctk_runtime::services::ReadSeek> = if reader.seek(SeekFrom::Start(0)).is_ok() {
                reader
            } else {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let temp_dir = layer_core::temp_files::directory()
                        .map_err(|err| ImportFileError::File(err.to_owned()))?;
                    let spool_limit = layer_ui::ImportSource::Master.input_bytes_limit(
                        layer_core::ProjectLimits::for_import(),
                        photo_limits,
                    );
                    let spool = layer_core::package::spool::BoundedSpool::new(
                        layer_core::package::spool::SpoolDestination::Temporary {
                            directory: temp_dir,
                            prefix: ".capy-photo",
                        },
                        spool_limit,
                        layer_core::package::spool::SPOOL_CHUNK_BYTES,
                        layer_core::package::storage_budget::StorageBudget::process(),
                        |dir| backend.storage_facts(dir),
                    )
                    .map_err(|err| map_capy_spool_error(err, desired_name, localization, |e| e))?;
                    let mut chained = Read::chain(prefix.as_slice(), reader.as_mut());
                    let spooled = spool.copy(&mut chained, cancelled).map_err(|err| {
                        map_capy_spool_error(err, desired_name, localization, GalleryBackendError::Io)
                    })?;
                    Box::new(spooled)
                }
                #[cfg(target_arch = "wasm32")]
                {
                    let _ = prefix;
                    return Err(ImportFileError::File(localization.text(MessageId::COMMON_ACTION_FAILED).to_string()));
                }
            };
            super::requests::read_open_from_reader_with_limits(
                file.clone(),
                seekable,
                decoder,
                policy,
                photo_limits,
                localization,
                cancelled,
                false,
            )
        }
        None => {
            if file.local_path().is_none() { let _ = file.ensure_readable().await; }
            let reader = file.read().map_err(|e| ImportFileError::File(e.to_string()))?;
            super::requests::read_open_from_reader_with_limits(
                file.clone(),
                reader,
                decoder,
                policy,
                photo_limits,
                localization,
                cancelled,
                false,
            )
        }
    }
    .map_err(|err| {
        if cancelled.load(Ordering::Acquire) || err == "Image import cancelled" {
            ImportFileError::Cancelled
        } else {
            ImportFileError::File(layer_ui::localize_psd_error(err, localization))
        }
    })?;
    let super::requests::Opened::Drawing(drawing) = opened else {
        return Err(ImportFileError::File(
            localization.text(MessageId::COMMON_ACTION_FAILED).to_string(),
        ));
    };
    let document = drawing.project;
    let canvas_size = document.composition().size;
    let (has_import_report, has_import_notes, short_summary) = match document.import_report() {
        Some(report) if !report.is_clean() => (
            true,
            document.has_import_notes(),
            Some(layer_ui::format_import_report_short_summary(report, localization)),
        ),
        _ => (false, document.has_import_notes(), None),
    };
    let preview_image = {
        let scene = document.scene();
        scene.order().iter().copied()
            .filter(|&occ| scene.visible(occ))
            .chain(scene.order().iter().copied())
            .find_map(|occ| scene.paint_source(occ)?.base.as_ref().map(|base| base.image.clone()))
    };
    let capture = layer_core::Editor::new(document)
        .capture(1, Default::default())
        .map_err(|e| ImportFileError::File(format!("{e:?}")))?;
    let preview = match gpu {
        Some(gpu) => gpu.package_preview_async(&capture, cancelled).await,
        None => None,
    }
    .or_else(|| {
        let image = preview_image.as_ref()?;
        psd_worker::source_preview(&capture, image, cancelled)
    });
    if cancelled.load(Ordering::Acquire) {
        return Err(ImportFileError::Cancelled);
    }
    let preview_thumb = preview
        .as_ref()
        .map(|preview| decoded_thumb_from_preview(&preview.preview));
    let prepared = PreparedPackage::prepare(&capture, preview, cancelled).map_err(|err| {
        if cancelled.load(Ordering::Acquire) {
            ImportFileError::Cancelled
        } else {
            ImportFileError::File(err)
        }
    })?;
    let saved = publish_prepared_package_staged(
        backend,
        folder,
        stack,
        desired_name,
        &prepared,
        runtime.memory_budget,
        localization,
        cancelled,
    )
    .await?;
    Ok(ImportedGalleryCapy::from_save(
        saved,
        Some(canvas_size),
        preview_thumb,
        has_import_report,
        has_import_notes,
        short_summary,
    ))
}

impl OwnerRuntime {
    pub(super) fn gallery_has_pending_flush_writes(&self) -> bool {
        self.gallery.has_pending_flush_writes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::owner::{ContactPhase, Demand, PointerButton, WindowCloseState};
    use crate::owner::fixture::OwnerFixture;
    use layer_core::package::codec::{OpenOutcome, open as open_package};
    use layer_ui::gallery::{GALLERY_TRASH_DIR, GalleryItem, GalleryRoute, LastView, ScreenMode};
    use std::path::PathBuf;
    use std::time::Duration;

    fn temp_roots(label: &str) -> (PathBuf, layer_host::StorageRoots) {
        let dir = std::env::temp_dir().join(format!(
            "capy-owner-gallery-{label}-{}",
            layer_core::PortableId::random()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let roots = layer_host::StorageRoots::within(&dir);
        (dir, roots)
    }

    fn settle_until(owner: &mut OwnerFixture, done: impl Fn(&OwnerFixture) -> bool) -> bool {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while !done(owner) && std::time::Instant::now() < deadline {
            owner.turn();
            std::thread::sleep(Duration::from_millis(2));
        }
        done(owner)
    }

    fn capy_files_in(dir: &std::path::Path) -> Vec<PathBuf> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if path.file_name().and_then(|n| n.to_str()) != Some(".recently-deleted") {
                    out.extend(capy_files_in(&path));
                }
            } else if path.extension().and_then(|e| e.to_str()) == Some("capy") {
                out.push(path);
            }
        }
        out
    }

    #[test]
    fn the_zen_key_and_command_toggle_the_shown_gallery_chrome_instead_of_the_hidden_paint_view() {
        let (dir, roots) = temp_roots("gallery-zen");
        let mut owner = OwnerFixture::with_storage([1200, 800], Some(roots));
        assert!(settle_until(&mut owner, |owner| matches!(owner.runtime().gallery.launch, Launch::Decided)
            && owner.runtime().gallery.state.screen == ScreenMode::Gallery));
        let shown = |owner: &OwnerFixture| (owner.runtime().session.state().settings.gallery_sidebar_hidden, owner.runtime().session.state().workspace.zen_mode);
        owner.key(0xff09, "", true);
        owner.key(0xff09, "", false);
        assert!(settle_until(&mut owner, |owner| shown(owner) == (true, false)), "Tab hides the gallery chrome");
        owner.dispatch(UiAction::Invoke { command: CommandId::ZenMode });
        assert!(settle_until(&mut owner, |owner| shown(owner) == (false, false)), "the Zen mode command shows it again");
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_idle_gallery_lets_speculative_shader_compiles_run() {
        let (dir, roots) = temp_roots("gallery-speculative-compiles");
        let mut owner = OwnerFixture::with_storage([1200, 800], Some(roots));
        rest_in_gallery(&mut owner);
        owner.worker.hold_picture_until(web_time::Instant::now() + Duration::from_secs(600));
        owner.session().sync_shader_idle(owner.session().frame_demand());
        assert_eq!(owner.session().engine().backend().reported_shader_idle(), Some((true, false)), "the hidden canvas still waits on its held picture");
        assert!(settle_until(&mut owner, |owner| owner.session().engine().backend().reported_shader_idle() == Some((true, true))),
            "a gallery that holds the canvas idle must not freeze the warming of drawings it may open");
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn untouched_blank_canvas_left_for_gallery_is_discarded_without_writing_while_ctrl_s_writes() {
        let (dir, roots) = temp_roots("untouched-blank");
        let gallery_dir = roots.fallback_gallery();
        let mut owner = OwnerFixture::with_storage([1200, 800], Some(roots.clone()));
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
                && owner.runtime().gallery.state.listed
        }));
        assert_eq!(owner.runtime().gallery.state.screen, ScreenMode::Gallery);
        assert!(owner.runtime().gallery.is_canvas_idle());
        assert!(
            capy_files_in(&gallery_dir).is_empty(),
            "first launch into empty gallery must write zero files"
        );
        assert!(
            !owner.runtime().snapshot.gallery.can_return_to_canvas,
            "idle startup blank tab does not offer return to canvas"
        );
        assert!(owner.runtime().snapshot.gallery.items.is_empty());
        drop(owner);

        let mut owner2 = OwnerFixture::with_storage_detached([1200, 800], Some(roots));
        assert!(settle_until(&mut owner2, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));
        create_named_drawing(&mut owner2, "Blank", None);
        owner2.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        assert!(settle_until(&mut owner2, |_| !capy_files_in(&gallery_dir).is_empty()));
        assert_eq!(capy_files_in(&gallery_dir).len(), 1, "Ctrl+S on created blank writes a file");
        drop(owner2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_owner_stops_only_after_its_gallery_lanes_finish_an_in_flight_write() {
        let (dir, roots) = temp_roots("shutdown-drains-lanes");
        let gallery_dir = roots.fallback_gallery();
        let mut owner = OwnerFixture::with_storage([1200, 800], Some(roots));
        assert!(settle_until(&mut owner, |owner| matches!(owner.runtime().gallery.launch, Launch::Decided)));
        owner.hold_lane("capy-gallery", true);
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| owner.session().engine().document().artwork.paint.iter().count() >= 2));
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        assert!(settle_until(&mut owner, |owner| !owner.runtime().gallery.in_flight_writes.is_empty()));
        owner.shut_down_releasing(&["capy-gallery"]);
        assert_eq!(capy_files_in(&gallery_dir).len(), 1, "the held write finished before the owner stopped");
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    const COPIED: &[u8] = include_bytes!("../../../layer-core/tests/compat/1.0.15/app-preview.capy");

    struct GalleryCopy {
        dir: PathBuf,
        copy: PathBuf,
        chooser: ctk_headless::HeadlessServices,
        owner: OwnerFixture,
    }

    impl GalleryCopy {
        fn new(stored: &[u8], empties: bool) -> Self {
            let (dir, roots) = temp_roots("gallery-copy");
            let primary = dir.join("documents");
            let copy = dir.join("Copy.capy");
            std::fs::create_dir_all(&primary).unwrap();
            std::fs::write(primary.join("Orca.capy"), stored).unwrap();
            std::fs::write(&copy, b"previous").unwrap();
            let chooser = ctk_headless::HeadlessServices::default();
            chooser.set_capabilities(ctk_runtime::services::ServiceCapabilities { save_picker_empties_file: empties, ..Default::default() });
            let backend = make_recovery_backend(&primary, &roots.fallback_gallery(), &roots.thumbnails(), true);
            let mut owner = OwnerFixture::with_gallery_and_platform([1200, 800], roots, backend, Arc::new(chooser.clone()));
            assert!(settle_until(&mut owner, |owner| {
                matches!(owner.runtime().gallery.launch, Launch::Decided) && owner.runtime().gallery.state.drawings.iter().any(|d| d.name == "Orca")
            }));
            owner.report_launch_presented();
            owner.settle(64);
            Self { dir, copy, chooser, owner }
        }

        fn share(&mut self) {
            let targets = self.owner.runtime().gallery.state.drawings.iter().filter(|d| d.name == "Orca").map(|d| d.id.clone()).collect();
            let seq = self.owner.action_seq();
            self.owner.dispatch(UiAction::Gallery { action: GalleryAction::Share { targets } });
            assert!(settle_until(&mut self.owner, |owner| owner.action_seq() > seq));
        }

        fn copied(&self) -> Vec<u8> { std::fs::read(&self.copy).unwrap() }

        fn prompt(&self) -> Option<layer_ui::gallery::GalleryImportFilePromptView> {
            self.owner.runtime().snapshot.gallery.import_file_prompt.clone()
        }
    }

    impl Drop for GalleryCopy {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.dir); }
    }

    #[test]
    fn a_gallery_copy_reads_the_drawing_before_a_picker_that_empties_the_file() {
        for empties in [false, true] {
            let mut copy = GalleryCopy::new(COPIED, empties);
            copy.chooser.answer(FileChoice::Selected(vec![FileHandle::local(&copy.copy)]));
            copy.owner.hold_lane("capy-gallery", true);
            copy.share();
            assert_eq!(copy.chooser.chooser_requests().len(), usize::from(!empties), "only a picker that empties the file waits for the read");
            copy.owner.hold_lane("capy-gallery", false);
            assert!(settle_until(&mut copy.owner, |_| std::fs::read(&copy.copy).unwrap() == COPIED), "the copy holds the drawing");
            assert_eq!(copy.chooser.chooser_requests().len(), 1);
        }
    }

    #[test]
    fn a_gallery_copy_read_after_the_gesture_expired_asks_before_opening_the_picker() {
        let mut copy = GalleryCopy::new(COPIED, true);
        copy.chooser.set_user_activation(false);
        for choose in [false, true] {
            if choose { copy.chooser.answer(FileChoice::Selected(vec![FileHandle::local(&copy.copy)])); }
            copy.share();
            assert!(settle_until(&mut copy.owner, |owner| owner.runtime().snapshot.gallery.import_file_prompt.is_some()), "the read drawing asks for a location");
            let prompt = copy.prompt().unwrap();
            assert!(matches!(prompt.confirm, GalleryAction::ChooseCopyFile { id } if id > 0));
            assert_eq!(prompt.message, "Orca.capy");
            assert!(copy.chooser.chooser_requests().is_empty(), "no picker opens without a fresh gesture");
            let action = if choose { prompt.confirm } else { prompt.cancel };
            copy.owner.dispatch(UiAction::Gallery { action });
            assert!(settle_until(&mut copy.owner, |owner| owner.runtime().snapshot.gallery.import_file_prompt.is_none()));
            assert!(copy.owner.runtime().gallery.staged_copy.is_none(), "the read drawing is released");
        }
        assert!(settle_until(&mut copy.owner, |_| std::fs::read(&copy.copy).unwrap() == COPIED), "the prompt's button opens the picker and the copy is written");
        assert_eq!(copy.chooser.chooser_requests().len(), 1);
    }

    #[test]
    fn a_refused_gallery_copy_picker_tells_the_painter() {
        let mut copy = GalleryCopy::new(COPIED, true);
        copy.chooser.refuse(ServiceError::Denied);
        let before = copy.owner.session().last_notice_id();
        copy.share();
        assert!(settle_until(&mut copy.owner, |owner| owner.session().last_notice_id() > before), "the refused picker reaches the painter");
        let notice = copy.owner.session().state().notice.as_ref().map(|notice| notice.text.clone());
        assert_eq!(notice.as_deref(), Some("Couldn’t open the file chooser."));
        assert_eq!(copy.chooser.chooser_requests().len(), 1);
        assert_eq!(copy.copied(), b"previous");
    }

    #[test]
    fn an_empty_stored_drawing_is_refused_before_the_gallery_copy_picker() {
        for empties in [false, true] {
            let mut copy = GalleryCopy::new(&[], empties);
            copy.chooser.answer(FileChoice::Selected(vec![FileHandle::local(&copy.copy)]));
            let before = copy.owner.session().last_notice_id();
            copy.share();
            assert!(settle_until(&mut copy.owner, |owner| owner.session().last_notice_id() > before), "the empty drawing is refused with a notice");
            assert_eq!(copy.chooser.chooser_requests().len(), usize::from(!empties), "a picker that empties the file never opens for an empty drawing");
            assert_eq!(copy.copied(), b"previous");
        }
    }

    #[test]
    fn write_in_flight_plus_newer_edit_plus_quit_flushes_final_edit_before_closing() {
        let (dir, roots) = temp_roots("inflight-quit");
        let gallery_dir = roots.fallback_gallery();
        let mut owner = OwnerFixture::with_storage([1200, 800], Some(roots));
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));

        owner.hold_lane("capy-gallery", true);
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().engine().document().artwork.paint.iter().count() >= 2
        }));
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        assert!(settle_until(&mut owner, |owner| {
            !owner.runtime().gallery.in_flight_writes.is_empty()
        }));

        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().engine().document().artwork.paint.iter().count() >= 3
        }));
        let expected_layers = owner.session().engine().document().artwork.paint.iter().count();

        owner.send(OwnerMsg::RequestClose);
        for _ in 0..10 {
            owner.turn();
        }
        assert!(!owner.closing(), "quit must wait while gallery write is in flight");

        owner.hold_lane("capy-gallery", false);
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().close_state == WindowCloseState::Closed
        }));
        let files = capy_files_in(&gallery_dir);
        assert_eq!(files.len(), 1);
        let bytes = std::fs::read(&files[0]).unwrap();
        let backing = layer_core::package::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap();
        let cancelled = AtomicBool::new(false);
        let layer_core::package::codec::OpenOutcome::Candidate { artwork, .. } =
            layer_core::package::codec::open(backing, Default::default(), &cancelled).unwrap()
        else {
            panic!("expected editable capy package");
        };
        assert_eq!(
            artwork.paint.iter().count(),
            expected_layers,
            "final .capy on disk must contain the edit made while the first write was in flight"
        );
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gallery_end_to_end_save_reopen_rename_stack_trash_restore_and_close_last_tab() {
        let (dir, roots) = temp_roots("lifecycle");
        let mut owner = OwnerFixture::with_storage_detached([1200, 800], Some(roots));
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));

        create_named_drawing(&mut owner, "First", None);
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().state().document_file.modified
        }));
        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
                && !owner.runtime().gallery.state.drawings.is_empty()
                && owner.runtime().gallery.in_flight_writes.is_empty()
        }));

        let first_ref = owner.runtime().gallery.state.drawings[0].id.clone();
        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::BeginRename {
                target: RenameTarget::Drawing(first_ref.clone()),
            },
        });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.rename.is_some()));
        let rename_id = owner.runtime().gallery.state.rename.as_ref().unwrap().id;
        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::EditRename { id: rename_id, text: "Sunset".into() },
        });
        owner.dispatch(UiAction::Gallery { action: GalleryAction::CommitRename { id: rename_id } });
        assert!(settle_until(&mut owner, |owner| {
            owner
                .runtime()
                .gallery
                .state
                .drawings
                .iter()
                .any(|d| d.name == "Sunset")
        }));

        let sunset_ref = owner
            .runtime()
            .gallery
            .state
            .drawings
            .iter()
            .find(|d| d.name == "Sunset")
            .unwrap()
            .id
            .clone();
        assert_eq!(owner.session().state().document_file.title(), "Sunset");

        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::Duplicate { targets: vec![sunset_ref.clone()] },
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.drawings.len() == 2
        }));

        let both: Vec<GalleryRef> = owner
            .runtime()
            .gallery
            .state
            .drawings
            .iter()
            .map(|d| d.id.clone())
            .collect();
        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::Stack { targets: both, into_stack: Some("Studies".into()) },
        });
        assert!(settle_until(&mut owner, |owner| {
            owner
                .runtime()
                .gallery
                .state
                .drawings
                .iter()
                .all(|d| d.stack.as_deref() == Some("Studies"))
        }));

        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::EnterStack { name: "Studies".into() },
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.route == GalleryRoute::Stack { name: "Studies".into() }
        }));

        let stacked_sunset = owner
            .runtime()
            .gallery
            .state
            .drawings
            .iter()
            .find(|d| d.name == "Sunset")
            .unwrap()
            .id
            .clone();
        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::OpenDrawing { target: stacked_sunset.clone() },
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Canvas
        }));
        assert!(
            owner.session().command(CommandId::Undo).enabled,
            "reopening an open gallery tab keeps its full undo stack"
        );

        owner.dispatch(UiAction::Invoke { command: CommandId::CloseDocument });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
                && !owner.runtime().snapshot.gallery.can_return_to_canvas
        }));

        let target_to_trash = owner.runtime().gallery.state.drawings[0].id.clone();
        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::Delete { targets: vec![target_to_trash] },
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.trash_count() == 1
        }));

        owner.dispatch(UiAction::Gallery { action: GalleryAction::EnterTrash });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.route == GalleryRoute::Trash
        }));
        let trashed_id = match &owner.runtime().snapshot.gallery.items[0] {
            GalleryItem::Drawing(drawing) => drawing.id.clone(),
            _ => panic!("expected trashed drawing"),
        };
        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::Restore { targets: vec![trashed_id] },
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.trash_count() == 0
                && owner.runtime().gallery.state.drawings.len() == 2
        }));

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn returning_to_the_gallery_from_a_drawing_shows_the_drawing_folder() {
        let (dir, roots) = temp_roots("return-to-folder");
        let mut owner = OwnerFixture::with_storage_detached([1200, 800], Some(roots));
        let a_ref = |owner: &OwnerFixture| owner.runtime().gallery.state.drawings.iter().find(|d| d.name == "A").map(|d| (d.id.clone(), d.stack.clone()));
        create_named_drawing(&mut owner, "A", None);
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.in_flight_writes.is_empty() && a_ref(owner).is_some()));
        let mut parent: Option<String> = None;
        for name in ["Studies", "Faces"] {
            owner.dispatch(UiAction::Gallery {
                action: GalleryAction::CreateFolder { folder: None, name: Some(name.into()), parent: parent.clone() },
            });
            let path = stack_join(parent.as_deref(), name);
            assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.route == GalleryRoute::Stack { name: path.clone() }));
            parent = Some(path);
        }
        let (a, _) = a_ref(&owner).unwrap();
        owner.dispatch(UiAction::Gallery { action: GalleryAction::Stack { targets: vec![a], into_stack: Some("Studies/Faces".into()) } });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.in_flight_writes.is_empty() && a_ref(owner).and_then(|(_, stack)| stack).as_deref() == Some("Studies/Faces")
        }));
        let faces = GalleryRoute::Stack { name: "Studies/Faces".into() };
        let open_a_from_root = |owner: &mut OwnerFixture| {
            owner.dispatch(UiAction::Gallery { action: GalleryAction::SelectLocation { folder: None } });
            let (a, _) = a_ref(owner).unwrap();
            owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenDrawing { target: a.clone() } });
            assert!(settle_until(owner, |owner| {
                owner.runtime().gallery.state.screen == ScreenMode::Canvas
                    && owner.session().state().document_file.origin.gallery_ref().as_ref() == Some(&a)
            }));
            assert_eq!(owner.runtime().gallery.state.route, GalleryRoute::Root);
        };
        let shown_after = |owner: &mut OwnerFixture, path: &str| {
            assert!(settle_until(owner, |owner| owner.runtime().gallery.state.screen == ScreenMode::Gallery), "{path}");
            owner.runtime().gallery.state.route.clone()
        };
        open_a_from_root(&mut owner);
        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        assert_eq!(shown_after(&mut owner, "Gallery button"), faces);
        open_a_from_root(&mut owner);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert_eq!(shown_after(&mut owner, "switch to the gallery"), faces);
        open_a_from_root(&mut owner);
        let tab = owner.runtime().drawing_tabs.selected();
        owner.send(OwnerMsg::CloseDrawingTab(tab.to_string()));
        assert_eq!(shown_after(&mut owner, "close the tab"), faces);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::SelectLocation { folder: None } });
        owner.dispatch(UiAction::Gallery { action: GalleryAction::CreateQuick { preset: None } });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.screen == ScreenMode::Canvas));
        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        assert_eq!(shown_after(&mut owner, "new drawing"), GalleryRoute::Root);
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ungrouping_a_folder_puts_its_drawings_where_it_stood_and_removes_it() {
        use layer_ui::gallery::GalleryItemKey;
        let (dir, roots) = temp_roots("ungroup");
        let gallery_dir = roots.fallback_gallery();
        let seed_doc = layer_core::Document::new(
            PortableId::random(),
            160,
            120,
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        let capture = layer_core::Editor::new(seed_doc).capture(1, Default::default()).unwrap();
        let mut raw = Vec::new();
        PreparedPackage::prepare(&capture, None, &AtomicBool::new(false)).unwrap().write(&mut raw, &AtomicBool::new(false)).unwrap();
        std::fs::create_dir_all(gallery_dir.join("Studies")).unwrap();
        for path in ["A.capy", "Studies/P.capy", "Studies/Q.capy", "B.capy"] {
            std::fs::write(gallery_dir.join(path), &raw).unwrap();
        }
        let mut owner = OwnerFixture::with_storage_detached([1200, 800], Some(roots));
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.drawings.len() == 4));
        let names = |owner: &OwnerFixture| -> Vec<String> {
            owner.runtime().snapshot.gallery.items.iter().map(|item| item.name().to_owned()).collect()
        };
        let drawing = |owner: &OwnerFixture, name: &str| GalleryItemKey::Drawing {
            target: owner.runtime().gallery.state.drawings.iter().find(|d| d.name == name).unwrap().id.clone(),
        };
        let studies = GalleryItemKey::Folder { name: "Studies".into() };
        let (a, b) = (drawing(&owner, "A"), drawing(&owner, "B"));
        owner.dispatch(UiAction::Gallery { action: GalleryAction::Reorder { items: vec![b], before: None } });
        owner.dispatch(UiAction::Gallery { action: GalleryAction::Reorder { items: vec![a], before: Some(studies.clone()) } });
        assert!(settle_until(&mut owner, |owner| names(owner) == ["A", "Studies", "B"]));

        owner.dispatch(UiAction::Gallery { action: GalleryAction::StartSelecting { item: studies } });
        assert!(settle_until(&mut owner, |owner| owner.runtime().snapshot.gallery.selected_count == 1));
        owner.dispatch(UiAction::Gallery { action: GalleryAction::Ungroup { names: vec!["Studies".into()], location: None } });
        assert!(settle_until(&mut owner, |owner| {
            !gallery_dir.join("Studies").exists()
                && owner.runtime().gallery.state.drawings.iter().all(|d| d.stack.is_none())
                && names(owner).len() == 4
        }));
        let order = names(&owner);
        assert_eq!((order[0].as_str(), order[3].as_str()), ("A", "B"), "{order:?}");
        let mut middle = order[1..3].to_vec();
        middle.sort();
        assert_eq!(middle, ["P", "Q"], "the drawings take the folder's place: {order:?}");
        assert!(gallery_dir.join("P.capy").is_file() && gallery_dir.join("Q.capy").is_file());
        assert_eq!(owner.runtime().snapshot.gallery.selected_count, 0);
        let saved = &owner.session().state().settings.gallery_order;
        assert!(
            saved.values().flatten().all(|key| !key.contains("Studies")),
            "the saved order follows the moved drawings: {saved:?}"
        );
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_drawing_three_folders_deep_survives_renaming_the_middle_folder_deleting_and_restoring() {
        let (dir, roots) = temp_roots("nested-folders");
        let gallery_dir = roots.fallback_gallery();
        let seed_doc = layer_core::Document::new(
            PortableId::random(),
            160,
            120,
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        let capture = layer_core::Editor::new(seed_doc).capture(1, Default::default()).unwrap();
        let mut raw = Vec::new();
        PreparedPackage::prepare(&capture, None, &AtomicBool::new(false)).unwrap().write(&mut raw, &AtomicBool::new(false)).unwrap();
        std::fs::create_dir_all(&gallery_dir).unwrap();
        std::fs::write(gallery_dir.join("A.capy"), &raw).unwrap();
        let mut owner = OwnerFixture::with_storage_detached([1200, 800], Some(roots));
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.drawings.len() == 1));
        let shows = |owner: &OwnerFixture, path: &str| owner.runtime().gallery.state.route == GalleryRoute::Stack { name: path.into() };
        let stack_of_a = |owner: &OwnerFixture| owner.runtime().gallery.state.drawings.iter().find(|d| d.name == "A").and_then(|d| d.stack.clone());

        let mut parent: Option<String> = None;
        for name in ["Studies", "Faces", "Eyes"] {
            owner.dispatch(UiAction::Gallery {
                action: GalleryAction::CreateFolder { folder: None, name: Some(name.into()), parent: parent.clone() },
            });
            let path = stack_join(parent.as_deref(), name);
            assert!(settle_until(&mut owner, |owner| gallery_dir.join(&path).is_dir() && shows(owner, &path)), "{path}");
            parent = Some(path);
        }
        let a = owner.runtime().gallery.state.drawings[0].id.clone();
        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::Stack { targets: vec![a], into_stack: Some("Studies/Faces/Eyes".into()) },
        });
        assert!(settle_until(&mut owner, |owner| {
            gallery_dir.join("Studies/Faces/Eyes/A.capy").is_file() && stack_of_a(owner).as_deref() == Some("Studies/Faces/Eyes")
        }));

        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::BeginRename { target: RenameTarget::Stack { name: "Studies/Faces".into(), location: None } },
        });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.rename.is_some()));
        let rename_id = owner.runtime().gallery.state.rename.as_ref().unwrap().id;
        owner.dispatch(UiAction::Gallery { action: GalleryAction::EditRename { id: rename_id, text: "Heads".into() } });
        owner.dispatch(UiAction::Gallery { action: GalleryAction::CommitRename { id: rename_id } });
        assert!(settle_until(&mut owner, |owner| {
            gallery_dir.join("Studies/Heads/Eyes/A.capy").is_file()
                && !gallery_dir.join("Studies/Faces").exists()
                && stack_of_a(owner).as_deref() == Some("Studies/Heads/Eyes")
                && shows(owner, "Studies/Heads/Eyes")
        }));

        owner.dispatch(UiAction::Gallery { action: GalleryAction::DeleteStack { name: "Studies/Heads".into(), location: None } });
        assert!(settle_until(&mut owner, |owner| {
            !gallery_dir.join("Studies/Heads").exists()
                && gallery_dir.join("Studies").is_dir()
                && owner.runtime().gallery.state.trash_count() == 1
                && shows(owner, "Studies")
        }));

        let trashed = owner.runtime().gallery.state.drawings.iter().find(|d| d.deleted_ms.is_some()).unwrap().id.clone();
        owner.dispatch(UiAction::Gallery { action: GalleryAction::Restore { targets: vec![trashed] } });
        assert!(settle_until(&mut owner, |owner| {
            gallery_dir.join("Studies/Heads/Eyes/A.capy").is_file()
                && owner.runtime().gallery.state.trash_count() == 0
                && stack_of_a(owner).as_deref() == Some("Studies/Heads/Eyes")
        }));
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn only_saved_drawing_on_screen(label: &str) -> (PathBuf, OwnerFixture) {
        let (dir, roots) = temp_roots(label);
        let mut owner = OwnerFixture::with_storage_detached([1200, 800], Some(roots));
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));
        create_named_drawing(&mut owner, "Only", None);
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().state().document_file.modified
        }));
        assert!(!owner.session().engine().backend().is_retired());
        (dir, owner)
    }

    fn gallery_presents_through_a_running_canvas_worker(owner: &OwnerFixture) -> bool {
        owner.runtime().gallery.is_canvas_idle()
            && owner.runtime().gallery.state.screen == ScreenMode::Gallery
            && !owner.session().engine().backend().is_retired()
    }

    #[test]
    fn closing_the_last_drawing_keeps_the_canvas_worker_running_to_present_the_gallery() {
        let (dir, mut owner) = only_saved_drawing_on_screen("close-last-presenter");
        owner.dispatch(UiAction::Invoke { command: CommandId::CloseDocument });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.is_canvas_idle()));
        assert!(gallery_presents_through_a_running_canvas_worker(&owner));
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_the_open_drawing_keeps_the_canvas_worker_running_to_present_the_gallery() {
        let (dir, mut owner) = only_saved_drawing_on_screen("delete-open-presenter");
        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
                && !owner.runtime().gallery.state.drawings.is_empty()
                && owner.runtime().gallery.in_flight_writes.is_empty()
        }));
        let open = owner.runtime().gallery.state.drawings[0].id.clone();
        owner.dispatch(UiAction::Gallery { action: GalleryAction::Delete { targets: vec![open] } });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.trash_count() == 1 && owner.runtime().gallery.is_canvas_idle()
        }));
        assert!(gallery_presents_through_a_running_canvas_worker(&owner));
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unavailable_primary_routes_staged_duplicate_and_import_to_device_folder() {
        let (dir, roots) = temp_roots("unavailable-primary");
        let blocked_primary = dir.join("blocked-documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        let native = Arc::new(layer_host::gallery::NativeGalleryBackend::new(
            vec![
                layer_host::gallery::GalleryFolderRoot {
                    id: FolderId::primary(),
                    role: layer_ui::gallery::FolderRole::Primary,
                    kind: layer_ui::gallery::GalleryFolderKind::Documents { folder_name: None },
                    path: blocked_primary.clone(),
                    access_override: Some(layer_ui::gallery::GalleryAccessState::Unreachable),
                },
                layer_host::gallery::GalleryFolderRoot {
                    id: FolderId::fallback(),
                    role: layer_ui::gallery::FolderRole::Fallback,
                    kind: layer_ui::gallery::GalleryFolderKind::OnDevice,
                    path: fallback.clone(),
                    access_override: None,
                },
            ],
            layer_host::gallery::ThumbnailCache::new(cache),
        ));

        let mut owner = OwnerFixture::with_gallery([1200, 800], roots, native.clone());
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
                && owner.runtime().gallery.state.folders.len() == 2
        }));

        create_named_drawing(&mut owner, "FallbackDraft", None);
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().state().document_file.modified
        }));
        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
                && owner.runtime().gallery.state.drawings.len() == 1
                && owner.runtime().gallery.in_flight_writes.is_empty()
        }));
        assert!(!blocked_primary.exists(), "unavailable primary path must never be written");
        assert_eq!(capy_files_in(&fallback).len(), 1);
        assert!(owner.runtime().gallery.state.drawings[0].on_this_device);
        assert_eq!(
            owner.runtime().snapshot.gallery.banner.as_ref().map(|b| b.text.as_str()),
            Some("Can’t reach Documents. New drawings are saved in App storage for now.")
        );
        assert_eq!(owner.runtime().snapshot.gallery.move_to_primary_label, None);

        let first = owner.runtime().gallery.state.drawings[0].id.clone();
        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::Duplicate { targets: vec![first] },
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.drawings.len() == 2
        }));
        assert_eq!(capy_files_in(&fallback).len(), 2);

        let external = dir.join("External.capy");
        std::fs::copy(&capy_files_in(&fallback)[0], &external).unwrap();
        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::local(external)],
            target: layer_ui::FileDropTarget::Gallery,
            position_logical: [400.0, 400.0],
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.drawings.len() == 3
        }));
        assert_eq!(capy_files_in(&fallback).len(), 3);
        assert!(owner.runtime().gallery.state.drawings.iter().all(|d| d.on_this_device));
        assert!(!blocked_primary.exists(), "blocked primary path must stay untouched");

        std::fs::create_dir_all(&blocked_primary).unwrap();
        native.set_roots(vec![
            layer_host::gallery::GalleryFolderRoot {
                id: FolderId::primary(),
                role: layer_ui::gallery::FolderRole::Primary,
                kind: layer_ui::gallery::GalleryFolderKind::Documents { folder_name: None },
                path: blocked_primary,
                access_override: None,
            },
            layer_host::gallery::GalleryFolderRoot {
                id: FolderId::fallback(),
                role: layer_ui::gallery::FolderRole::Fallback,
                kind: layer_ui::gallery::GalleryFolderKind::OnDevice,
                path: fallback,
                access_override: None,
            },
        ]);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::RetryFolder });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().snapshot.gallery.move_to_primary_label.as_deref()
                == Some("Move to Documents")
        }));
        assert!(owner.runtime().snapshot.gallery.banner.is_none());

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn launch_view_is_set_once_and_user_navigation_before_first_listing_wins() {
        let (dir, roots) = temp_roots("launch-once");
        let primary = dir.join("documents");
        let gallery_dir = roots.fallback_gallery();
        std::fs::create_dir_all(&primary).unwrap();
        let cache = roots.thumbnails();
        let backend = || make_recovery_backend(&primary, &gallery_dir, &cache, true);
        let mut seed_owner = OwnerFixture::with_gallery([1200, 800], roots.clone(), backend());
        create_named_drawing(&mut seed_owner, "Seed", None);
        seed_owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        assert!(settle_until(&mut seed_owner, |_| !capy_files_in(&primary).is_empty()));
        drop(seed_owner);

        let _ = std::fs::remove_dir_all(&roots.state);
        let _ = std::fs::remove_file(roots.settings());
        let mut owner = OwnerFixture::with_gallery_holding([1200, 800], roots, backend(), &["capy-gallery"]);
        assert_eq!(owner.runtime().gallery.state.screen, ScreenMode::Gallery);
        create_named_drawing(&mut owner, "Fresh", None);
        assert!(!owner.runtime().gallery.state.listed);

        owner.hold_lane("capy-gallery", false);
        assert!(settle_until(&mut owner, |owner| {
            !owner.runtime().gallery.state.drawings.is_empty()
                && !owner.runtime().gallery.listing_in_flight
        }));
        assert_eq!(
            owner.runtime().gallery.state.screen,
            ScreenMode::Canvas,
            "first listing arriving after the painter opened a drawing must not switch screen to Gallery"
        );

        let active_tab = owner.runtime().drawing_tabs.selected();
        assert!(owner.runtime().gallery.tabs.contains_key(&active_tab));
        owner.dispatch(UiAction::Invoke { command: CommandId::CloseDocument });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
        }));
        assert!(!owner.runtime().gallery.tabs.contains_key(&active_tab));

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn leaving_dirty_unsaved_drawing_holds_real_tile_immediately_without_empty_flash() {
        let (dir, roots) = temp_roots("pending-leave-tile");
        let gallery_dir = roots.fallback_gallery();
        let mut owner = OwnerFixture::with_storage_detached([1200, 800], Some(roots));
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
                && owner.runtime().gallery.state.listed
        }));

        create_named_drawing(&mut owner, "Pending", None);
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().state().document_file.modified
        }));

        owner.hold_lane("capy-gallery", true);
        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().snapshot.gallery.screen == ScreenMode::Gallery
        }));

        let mid = &owner.runtime().snapshot.gallery;
        assert_eq!(mid.items.len(), 1, "leaving drawing must appear as a real tile immediately");
        let pending_ref = mid.active_drawing.clone().expect("active_drawing targets pending tile");
        assert!(pending_ref.is_pending());
        match &mid.items[0] {
            GalleryItem::Drawing(d) => {
                assert_eq!(d.id, pending_ref);
                assert_eq!(d.canvas_size, Some(owner.session().engine().document().composition().size));
                assert!(d.open_tab.is_some());
            }
            _ => panic!("expected pending drawing tile"),
        }

        owner.hold_lane("capy-gallery", false);
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.in_flight_writes.is_empty()
                && !owner.runtime().gallery.state.drawings.is_empty()
                && owner.runtime().gallery.state.pending_drawings.is_empty()
        }));
        assert_eq!(owner.runtime().snapshot.gallery.items.len(), 1);
        assert_eq!(capy_files_in(&gallery_dir).len(), 1);

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_setting_changed_while_a_new_drawings_first_frame_is_pending_reaches_the_next_layout_publish() {
        let (dir, roots) = temp_roots("held-settings");
        let mut owner = OwnerFixture::with_storage_detached([1200, 800], Some(roots));
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided) && owner.runtime().gallery.state.listed
        }));
        owner.set_hold_presented(true);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::CreateNew });
        assert!(settle_until(&mut owner, |owner| owner.session().new_drawing_view().is_some()));
        let id = owner.session().new_drawing_view().unwrap().id;
        owner.dispatch(UiAction::NewDrawing { id, action: layer_ui::NewDrawingAction::Create });
        assert!(settle_until(&mut owner, |owner| owner.runtime().awaiting_document_frame.is_some()));

        let view = LastView::Gallery { location: None, route: GalleryRoute::Trash };
        owner.dispatch(UiAction::SetGalleryLastView { view: view.clone() });
        assert!(settle_until(&mut owner, |owner| owner.session().state().settings.last_view == view));
        let height = owner.session().state().workspace.layout.header_presentation.height + 7.0;
        owner.dispatch(UiAction::MeasureHeader { height, items: Vec::new(), menu: None });
        for _ in 0..8 {
            owner.turn();
        }
        assert!(owner.runtime().awaiting_document_frame.is_some(), "the new drawing's first frame is still pending");
        assert_eq!(owner.runtime().snapshot.settings.settings.last_view, view, "the layout publish carries the setting changed during the wait");

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn swatches_in_flight_when_the_drawing_tab_changes_are_handed_back_to_the_ui() {
        let (dir, roots) = temp_roots("tab-switch-swatches");
        let mut owner = OwnerFixture::with_storage_detached([1200, 800], Some(roots));
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided) && owner.runtime().gallery.state.listed
        }));
        create_named_drawing(&mut owner, "First", None);
        let first_tab = owner.runtime().drawing_tabs.selected();
        create_named_drawing(&mut owner, "Second", None);
        let _ = owner.ui_messages();
        let swatch = layer_core::DefaultBrushPreset::Pencil as u32;
        owner.send(OwnerMsg::RequestBrushSwatches(vec![(swatch, None)]));
        owner.send(OwnerMsg::SelectDrawingTab(first_tab.to_string()));
        assert!(settle_until(&mut owner, |owner| owner.runtime().drawing_tabs.selected() == first_tab));
        let handed_back = |owner: &OwnerFixture| -> HashSet<(u32, u64)> {
            owner.ui_messages().into_iter().flat_map(|msg| match msg {
                UiMsg::App(CapyUiEvent::UploadsCancelled(keys), _) => keys,
                _ => Vec::new(),
            }).map(|key| (key.namespace, key.id))
                .filter(|&(namespace, _)| [TextureNamespace::BrushSwatch.id(), TextureNamespace::TileImage.id()].contains(&namespace)).collect()
        };
        assert_eq!(handed_back(&owner), HashSet::from([(TextureNamespace::BrushSwatch.id(), u64::from(swatch))]));

        let second_tab = owner.runtime().drawing_tabs.order().iter().find(|tab| **tab != first_tab).expect("second tab").to_string();
        let deferred = layer_core::DefaultBrushPreset::Marker as u32;
        let paper = layer_ui_app::TileImageRequest {
            kind: layer_ui_app::TileImage::Paper,
            id: layer_core::paper::built_in_papers()[0].id.clone(),
            side: layer_core::paper::PREVIEW_SIZE as u32,
        };
        owner.hold_lane("capy-pixels", true);
        owner.send(OwnerMsg::RequestBrushSwatches(vec![(deferred, None)]));
        owner.send(OwnerMsg::RequestTileImages(vec![paper.clone()]));
        owner.turn();
        owner.send(OwnerMsg::Pointer { id: 1, phase: layer_ui::ContactPhase::Down, button: layer_ui::PointerButton::Primary, position_physical: [600.0, 400.0], time_ns: 1_000_000 });
        owner.turn();
        assert!(owner.session().engine().has_active_stroke(), "the stroke is under way while the swatch decodes");
        owner.hold_lane("capy-pixels", false);
        let deferred_namespaces = |owner: &OwnerFixture| -> HashSet<u32> {
            owner.runtime().thumbnails.deferred_uploads.iter().filter_map(|msg| match msg {
                CompMsg::UploadTexture { key, .. } => Some(key.namespace),
                _ => None,
            }).collect()
        };
        assert!(
            settle_until(&mut owner, |owner| deferred_namespaces(owner).is_superset(&HashSet::from([TextureNamespace::BrushSwatch.id(), TextureNamespace::TileImage.id()]))),
            "the decoded swatch and paper wait for the stroke",
        );
        let _ = owner.ui_messages();
        owner.send(OwnerMsg::SelectDrawingTab(second_tab.clone()));
        assert!(settle_until(&mut owner, |owner| owner.runtime().drawing_tabs.selected().to_string() == second_tab));
        assert_eq!(
            handed_back(&owner),
            HashSet::from([(TextureNamespace::BrushSwatch.id(), u64::from(deferred)), (TextureNamespace::TileImage.id(), paper.key())]),
            "uploads the tab change drops go back to the UI",
        );
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn switching_drawing_tabs_publishes_selected_tab_while_new_canvas_frame_is_pending() {
        let (dir, roots) = temp_roots("tab-switch-immediate");
        let mut owner = OwnerFixture::with_storage_detached([1200, 800], Some(roots));
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided) && owner.runtime().gallery.state.listed
        }));
        create_named_drawing(&mut owner, "First", None);
        let first_tab = owner.runtime().drawing_tabs.selected();
        create_named_drawing(&mut owner, "Second", None);
        let second_tab = owner.runtime().drawing_tabs.selected();
        assert_ne!(first_tab, second_tab);
        let _ = owner.ui_messages();

        owner.set_hold_presented(true);
        owner.send(OwnerMsg::SelectDrawingTab(first_tab.to_string()));
        assert!(settle_until(&mut owner, |owner| owner.runtime().drawing_tabs.selected() == first_tab));
        assert!(owner.runtime().awaiting_document_frame.is_some());
        let first_id = first_tab.to_string();
        let published_active = owner.ui_messages().into_iter().any(|msg| match msg {
            UiMsg::Snapshot(snap) => snap.document.tabs.iter().any(|tab| tab.id == first_id && tab.active),
            _ => false,
        });
        assert!(published_active);

        owner.set_hold_presented(false);
        assert!(settle_until(&mut owner, |owner| owner.runtime().awaiting_document_frame.is_none()));
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_drawing_dialog_placeholder_matches_saved_filename_across_listing_and_tabs() {
        let (dir, roots) = temp_roots("untitled-name-parity");
        let gallery_dir = roots.fallback_gallery();
        let mut owner = OwnerFixture::with_storage_detached([1200, 800], Some(roots));
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
                && owner.runtime().gallery.state.listed
        }));

        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().snapshot.gallery.screen == ScreenMode::Gallery
                && owner.runtime().snapshot.gallery.items.is_empty()
        }));

        owner.dispatch(UiAction::Gallery { action: GalleryAction::CreateNew });
        assert!(settle_until(&mut owner, |owner| owner.session().new_drawing_view().is_some()));
        let first_id = owner.session().new_drawing_view().unwrap().id;
        let first_hint = owner
            .session()
            .new_drawing_view()
            .unwrap()
            .untitled
            .clone();
        assert_eq!(first_hint, "Untitled 1");

        owner.dispatch(UiAction::NewDrawing { id: first_id, action: layer_ui::NewDrawingAction::Create });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().snapshot.gallery.screen == ScreenMode::Canvas
                && owner.session().new_drawing_view().is_none()
        }));
        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().snapshot.gallery.screen == ScreenMode::Gallery
                && owner.runtime().gallery.in_flight_writes.is_empty()
                && owner.runtime().gallery.state.drawings.len() == 1
        }));
        assert_eq!(owner.runtime().gallery.state.drawings[0].name, first_hint);
        assert!(gallery_dir.join("Untitled 1.capy").exists());

        owner.dispatch(UiAction::Gallery { action: GalleryAction::CreateNew });
        assert!(settle_until(&mut owner, |owner| owner.session().new_drawing_view().is_some()));
        let second_id = owner.session().new_drawing_view().unwrap().id;
        let second_hint = owner
            .session()
            .new_drawing_view()
            .unwrap()
            .untitled
            .clone();
        assert_eq!(second_hint, "Untitled 2");

        owner.dispatch(UiAction::NewDrawing { id: second_id, action: layer_ui::NewDrawingAction::Create });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().snapshot.gallery.screen == ScreenMode::Canvas
                && owner.session().new_drawing_view().is_none()
        }));
        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().snapshot.gallery.screen == ScreenMode::Gallery
                && owner.runtime().gallery.in_flight_writes.is_empty()
                && owner.runtime().gallery.state.drawings.len() == 2
        }));
        assert!(gallery_dir.join("Untitled 2.capy").exists());

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn phone_portrait_document_saves_document_size_in_summary_not_viewport() {
        let (dir, roots) = temp_roots("phone-portrait-summary");
        let gallery_dir = roots.fallback_gallery();
        let mut owner = OwnerFixture::with_storage_detached([412, 891], Some(roots));
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));

        owner.dispatch(UiAction::Gallery { action: GalleryAction::CreateNew });
        assert!(settle_until(&mut owner, |owner| owner.session().new_drawing_view().is_some()));
        let id = owner.session().new_drawing_view().unwrap().id;
        owner.dispatch(UiAction::NewDrawing {
            id,
            action: layer_ui::NewDrawingAction::Unit { unit: layer_ui::LengthUnit::Px },
        });
        owner.dispatch(UiAction::NewDrawing {
            id,
            action: layer_ui::NewDrawingAction::Linked { linked: false },
        });
        owner.dispatch(UiAction::NewDrawing {
            id,
            action: layer_ui::NewDrawingAction::Width { value: 412.0 },
        });
        owner.dispatch(UiAction::NewDrawing {
            id,
            action: layer_ui::NewDrawingAction::Height { value: 549.0 },
        });
        owner.dispatch(UiAction::NewDrawing { id, action: layer_ui::NewDrawingAction::Create });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().engine().document().composition().size == [412, 549]
        }));

        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.in_flight_writes.is_empty()
                && !capy_files_in(&gallery_dir).is_empty()
        }));

        let saved_ref = owner.runtime().gallery.state.drawings[0].id.clone();
        let summary = pollster::block_on(
            owner
                .runtime()
                .gallery
                .backend
                .as_ref()
                .unwrap()
                .read_summary(&saved_ref),
        )
        .unwrap();
        assert_eq!(summary.canvas_size, Some([412, 549]));
        if let Some(preview) = summary.preview {
            let [pw, ph] = preview.size();
            let ratio = pw as f32 / ph as f32;
            let expected = 412.0 / 549.0;
            assert!((ratio - expected).abs() < 0.02, "preview aspect {pw}x{ph} must match document 412x549, not viewport");
        }

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn make_recovery_backend(
        primary: &std::path::Path,
        fallback: &std::path::Path,
        cache: &std::path::Path,
        primary_ready: bool,
    ) -> Arc<layer_host::gallery::NativeGalleryBackend> {
        Arc::new(layer_host::gallery::NativeGalleryBackend::new(
            vec![
                layer_host::gallery::GalleryFolderRoot {
                    id: FolderId::primary(),
                    role: layer_ui::gallery::FolderRole::Primary,
                    kind: layer_ui::gallery::GalleryFolderKind::Documents { folder_name: None },
                    path: primary.to_path_buf(),
                    access_override: (!primary_ready)
                        .then_some(layer_ui::gallery::GalleryAccessState::Unreachable),
                },
                layer_host::gallery::GalleryFolderRoot {
                    id: FolderId::fallback(),
                    role: layer_ui::gallery::FolderRole::Fallback,
                    kind: layer_ui::gallery::GalleryFolderKind::OnDevice,
                    path: fallback.to_path_buf(),
                    access_override: None,
                },
            ],
            layer_host::gallery::ThumbnailCache::new(cache.to_path_buf()),
        ))
    }

    fn wait_recovery_current(owner: &mut OwnerFixture, roots: &layer_host::StorageRoots, min_tabs: usize) {
        assert!(settle_until(owner, |owner| {
            let all_current = owner.runtime().recovery.as_ref().is_some_and(|recovery| {
                recovery.is_idle()
                    && owner.runtime().drawing_tabs.order().len() >= min_tabs
                    && owner.runtime().drawing_tabs.order().iter().all(|&id| {
                        owner
                            .runtime()
                            .drawing_tabs
                            .session_for(owner.session(), id)
                            .is_some_and(|session| recovery.is_current(id, &session.session_stamp()))
                    })
            });
            all_current
                && owner.runtime().recovery_live_keys().len() >= min_tabs
                && std::fs::read_dir(roots.sessions().join("packed"))
                    .ok()
                    .is_some_and(|mut entries| {
                        entries.any(|e| {
                            e.ok().is_some_and(|e| {
                                e.path().extension().and_then(|s| s.to_str()) == Some("json")
                                    && std::fs::read_to_string(e.path())
                                        .ok()
                                        .and_then(|s| serde_json::from_str::<layer_ui::SessionManifest>(&s).ok())
                                        .is_some_and(|m| m.drawings.len() >= min_tabs)
                            })
                        })
                    })
        }));
    }

    fn capy_layer_count(path: &std::path::Path) -> usize {
        let bytes = std::fs::read(path).unwrap();
        let backing = layer_core::package::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap();
        let cancelled = AtomicBool::new(false);
        let layer_core::package::codec::OpenOutcome::Candidate { artwork, .. } =
            layer_core::package::codec::open(backing, Default::default(), &cancelled).unwrap()
        else {
            panic!("expected editable capy package at {}", path.display());
        };
        artwork.paint.iter().count()
    }

    #[test]
    fn recovered_dirty_gallery_tab_saves_in_place_on_quit_without_copy() {
        let (dir, roots) = temp_roots("recover-dirty-in-place");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();

        {
            let mut run1 = OwnerFixture::with_gallery(
                [1200, 800],
                roots.clone(),
                make_recovery_backend(&primary, &fallback, &cache, true),
            );
            assert!(settle_until(&mut run1, |owner| {
                matches!(owner.runtime().gallery.launch, Launch::Decided)
                    && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_ready())
            }));
            run1.dispatch(UiAction::Gallery { action: GalleryAction::CreateNew });
            assert!(settle_until(&mut run1, |owner| owner.session().new_drawing_view().is_some()));
            let id = run1.session().new_drawing_view().unwrap().id;
            run1.dispatch(UiAction::NewDrawing {
                id,
                action: layer_ui::NewDrawingAction::Name { text: "Portrait".into() },
            });
            run1.dispatch(UiAction::NewDrawing { id, action: layer_ui::NewDrawingAction::Create });
            assert!(settle_until(&mut run1, |owner| {
                owner.session().state().document_file.unsaved_name.as_deref() == Some("Portrait")
            }));
            run1.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            run1.dispatch(UiAction::Invoke { command: CommandId::Gallery });
            assert!(settle_until(&mut run1, |owner| {
                owner.runtime().gallery.in_flight_writes.is_empty()
                    && owner.runtime().gallery.state.drawings.len() == 1
            }));
            let saved_path = primary.join("Portrait.capy");
            assert_eq!(capy_layer_count(&saved_path), 2);
            assert!(run1.session().destination_fingerprint().is_some());

            let target = owner_drawing_ref(&run1, "Portrait");
            run1.dispatch(UiAction::Gallery { action: GalleryAction::OpenDrawing { target } });
            assert!(settle_until(&mut run1, |owner| {
                owner.runtime().gallery.state.screen == ScreenMode::Canvas
            }));
            run1.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            assert!(settle_until(&mut run1, |owner| {
                owner.session().engine().document().artwork.paint.iter().count() == 3
            }));
            wait_recovery_current(&mut run1, &roots, 1);
            assert_eq!(capy_layer_count(&saved_path), 2);
            drop(run1);
        }

        {
            let mut run2 = OwnerFixture::with_gallery(
                [1200, 800],
                roots.clone(),
                make_recovery_backend(&primary, &fallback, &cache, true),
            );
            assert!(settle_until(&mut run2, |owner| {
                matches!(owner.runtime().gallery.launch, Launch::Decided)
                    && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_idle())
                    && owner.session().engine().document().artwork.paint.iter().count() == 3
            }));
            assert!(run2.session().destination_fingerprint().is_some());
            run2.send(OwnerMsg::RequestClose);
            assert!(settle_until(&mut run2, |owner| {
                owner.runtime().close_state == WindowCloseState::Closed
            }));
            let files = capy_files_in(&primary);
            assert_eq!(files, vec![primary.join("Portrait.capy")], "must write in place with no copy");
            assert_eq!(capy_layer_count(&primary.join("Portrait.capy")), 3);
            assert!(capy_files_in(&fallback).is_empty());
            drop(run2);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recovered_clean_gallery_tab_writes_nothing_and_makes_no_copy_on_quit() {
        let (dir, roots) = temp_roots("recover-clean-no-write");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();
        let saved_path = primary.join("Still.capy");

        let (original_bytes, original_mtime) = {
            let mut run1 = OwnerFixture::with_gallery(
                [1200, 800],
                roots.clone(),
                make_recovery_backend(&primary, &fallback, &cache, true),
            );
            assert!(settle_until(&mut run1, |owner| {
                matches!(owner.runtime().gallery.launch, Launch::Decided)
                    && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_ready())
            }));
            run1.dispatch(UiAction::Gallery { action: GalleryAction::CreateNew });
            assert!(settle_until(&mut run1, |owner| owner.session().new_drawing_view().is_some()));
            let id = run1.session().new_drawing_view().unwrap().id;
            run1.dispatch(UiAction::NewDrawing {
                id,
                action: layer_ui::NewDrawingAction::Name { text: "Still".into() },
            });
            run1.dispatch(UiAction::NewDrawing { id, action: layer_ui::NewDrawingAction::Create });
            assert!(settle_until(&mut run1, |owner| {
                owner.session().state().document_file.unsaved_name.as_deref() == Some("Still")
            }));
            run1.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            run1.dispatch(UiAction::Invoke { command: CommandId::Gallery });
            assert!(settle_until(&mut run1, |owner| {
                owner.runtime().gallery.in_flight_writes.is_empty()
                    && owner.runtime().gallery.state.drawings.len() == 1
            }));
            wait_recovery_current(&mut run1, &roots, 1);
            let bytes = std::fs::read(&saved_path).unwrap();
            let mtime = std::fs::metadata(&saved_path).unwrap().modified().unwrap();
            drop(run1);
            (bytes, mtime)
        };

        {
            let mut denied_run = OwnerFixture::with_gallery(
                [1200, 800],
                roots.clone(),
                make_recovery_backend(&primary, &fallback, &cache, false),
            );
            assert!(settle_until(&mut denied_run, |owner| {
                matches!(owner.runtime().gallery.launch, Launch::Decided)
                    && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_idle())
                    && !owner.runtime().gallery.tabs.is_empty()
            }));
            assert!(!denied_run.session().state().document_file.modified);
            denied_run.send(OwnerMsg::RequestClose);
            assert!(settle_until(&mut denied_run, |owner| {
                owner.runtime().close_state == WindowCloseState::Closed
            }));
            drop(denied_run);
        }

        {
            let mut restored_run = OwnerFixture::with_gallery(
                [1200, 800],
                roots.clone(),
                make_recovery_backend(&primary, &fallback, &cache, true),
            );
            assert!(settle_until(&mut restored_run, |owner| {
                matches!(owner.runtime().gallery.launch, Launch::Decided)
                    && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_idle())
                    && !owner.runtime().gallery.tabs.is_empty()
            }));
            assert!(!restored_run.session().state().document_file.modified);
            restored_run.send(OwnerMsg::RequestClose);
            assert!(settle_until(&mut restored_run, |owner| {
                owner.runtime().close_state == WindowCloseState::Closed
            }));
            assert_eq!(capy_files_in(&primary), vec![saved_path.clone()]);
            assert!(capy_files_in(&fallback).is_empty());
            assert_eq!(std::fs::read(&saved_path).unwrap(), original_bytes);
            assert_eq!(std::fs::metadata(&saved_path).unwrap().modified().unwrap(), original_mtime);
            drop(restored_run);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recovered_dirty_pending_gallery_tab_writes_one_file_on_quit_and_discards_blank() {
        let (dir, roots) = temp_roots("recover-dirty-pending");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();

        {
            let mut run1 = OwnerFixture::with_gallery(
                [1200, 800],
                roots.clone(),
                make_recovery_backend(&primary, &fallback, &cache, true),
            );
            assert!(settle_until(&mut run1, |owner| {
                matches!(owner.runtime().gallery.launch, Launch::Decided)
                    && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_ready())
            }));
            run1.dispatch(UiAction::Gallery { action: GalleryAction::CreateNew });
            assert!(settle_until(&mut run1, |owner| owner.session().new_drawing_view().is_some()));
            let id = run1.session().new_drawing_view().unwrap().id;
            run1.dispatch(UiAction::NewDrawing {
                id,
                action: layer_ui::NewDrawingAction::Name { text: "Draft".into() },
            });
            run1.dispatch(UiAction::NewDrawing { id, action: layer_ui::NewDrawingAction::Create });
            assert!(settle_until(&mut run1, |owner| {
                owner.session().state().document_file.unsaved_name.as_deref() == Some("Draft")
            }));
            run1.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            assert!(settle_until(&mut run1, |owner| {
                owner.session().engine().document().artwork.paint.iter().count() == 2
            }));

            run1.dispatch(UiAction::Gallery { action: GalleryAction::CreateNew });
            assert!(settle_until(&mut run1, |owner| owner.session().new_drawing_view().is_some()));
            let id = run1.session().new_drawing_view().unwrap().id;
            run1.dispatch(UiAction::NewDrawing {
                id,
                action: layer_ui::NewDrawingAction::Name { text: "Untouched blank".into() },
            });
            run1.dispatch(UiAction::NewDrawing { id, action: layer_ui::NewDrawingAction::Create });
            assert!(settle_until(&mut run1, |owner| {
                owner.session().state().document_file.unsaved_name.as_deref() == Some("Untouched blank")
            }));
            wait_recovery_current(&mut run1, &roots, 2);
            assert!(capy_files_in(&primary).is_empty());
            drop(run1);
        }

        {
            let mut run2 = OwnerFixture::with_gallery(
                [1200, 800],
                roots.clone(),
                make_recovery_backend(&primary, &fallback, &cache, true),
            );
            assert!(settle_until(&mut run2, |owner| {
                matches!(owner.runtime().gallery.launch, Launch::Decided)
                    && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_idle())
                    && owner.runtime().drawing_tabs.order().len() >= 2
            }));
            run2.send(OwnerMsg::RequestClose);
            assert!(settle_until(&mut run2, |owner| {
                owner.runtime().close_state == WindowCloseState::Closed
            }));
            let files = capy_files_in(&primary);
            assert_eq!(
                files,
                vec![primary.join("Draft.capy")],
                "dirty GalleryPending writes one new file while untouched blank is discarded"
            );
            assert_eq!(capy_layer_count(&primary.join("Draft.capy")), 2);
            assert!(capy_files_in(&fallback).is_empty());
            drop(run2);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recovered_dirty_gallery_tab_writes_one_conflict_copy_when_disk_file_changed() {
        let (dir, roots) = temp_roots("recover-dirty-conflict");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();
        let saved_path = primary.join("Landscape.capy");

        {
            let mut run1 = OwnerFixture::with_gallery(
                [1200, 800],
                roots.clone(),
                make_recovery_backend(&primary, &fallback, &cache, true),
            );
            assert!(settle_until(&mut run1, |owner| {
                matches!(owner.runtime().gallery.launch, Launch::Decided)
                    && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_ready())
            }));
            run1.dispatch(UiAction::Gallery { action: GalleryAction::CreateNew });
            assert!(settle_until(&mut run1, |owner| owner.session().new_drawing_view().is_some()));
            let id = run1.session().new_drawing_view().unwrap().id;
            run1.dispatch(UiAction::NewDrawing {
                id,
                action: layer_ui::NewDrawingAction::Name { text: "Landscape".into() },
            });
            run1.dispatch(UiAction::NewDrawing { id, action: layer_ui::NewDrawingAction::Create });
            assert!(settle_until(&mut run1, |owner| {
                owner.session().state().document_file.unsaved_name.as_deref() == Some("Landscape")
            }));
            run1.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            run1.dispatch(UiAction::Invoke { command: CommandId::Gallery });
            assert!(settle_until(&mut run1, |owner| {
                owner.runtime().gallery.in_flight_writes.is_empty()
                    && owner.runtime().gallery.state.drawings.len() == 1
            }));

            let target = owner_drawing_ref(&run1, "Landscape");
            run1.dispatch(UiAction::Gallery { action: GalleryAction::OpenDrawing { target } });
            assert!(settle_until(&mut run1, |owner| {
                owner.runtime().gallery.state.screen == ScreenMode::Canvas
            }));
            run1.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            assert!(settle_until(&mut run1, |owner| {
                owner.session().engine().document().artwork.paint.iter().count() == 3
            }));
            wait_recovery_current(&mut run1, &roots, 1);
            drop(run1);
        }

        let external_doc = layer_core::Document::new(
            layer_core::PortableId::random(),
            64,
            64,
            layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
        );
        let external_editor = layer_core::Editor::new(external_doc);
        let external_capture = external_editor
            .capture_from(0, Default::default(), external_editor.document(), external_editor.checkpoint())
            .unwrap();
        let cancelled = AtomicBool::new(false);
        let prepared = PreparedPackage::prepare(&external_capture, None, &cancelled).unwrap();
        let mut external_bytes = Vec::new();
        prepared.write(&mut external_bytes, &cancelled).unwrap();
        std::fs::write(&saved_path, &external_bytes).unwrap();

        {
            let mut run2 = OwnerFixture::with_gallery(
                [1200, 800],
                roots.clone(),
                make_recovery_backend(&primary, &fallback, &cache, true),
            );
            assert!(settle_until(&mut run2, |owner| {
                matches!(owner.runtime().gallery.launch, Launch::Decided)
                    && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_idle())
                    && owner.session().engine().document().artwork.paint.iter().count() == 3
            }));
            let device_name = run2.runtime().gallery.device_name.clone();
            let expected_copy = layer_ui::gallery::conflict_copy_name(
                "Landscape",
                &device_name,
                &["Landscape"],
            );
            run2.send(OwnerMsg::RequestClose);
            assert!(settle_until(&mut run2, |owner| {
                owner.runtime().close_state == WindowCloseState::Closed
            }));

            let copy_path = primary.join(format!("{expected_copy}.capy"));
            let mut files = capy_files_in(&primary);
            files.sort();
            let mut expected = vec![saved_path.clone(), copy_path.clone()];
            expected.sort();
            assert_eq!(files, expected, "disk change while down produces exactly one conflict copy");
            assert_eq!(std::fs::read(&saved_path).unwrap(), external_bytes);
            assert_eq!(capy_layer_count(&copy_path), 3);
            assert!(capy_files_in(&fallback).is_empty());
            drop(run2);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn owner_drawing_ref(owner: &OwnerFixture, name: &str) -> GalleryRef {
        owner
            .runtime()
            .gallery
            .state
            .drawings
            .iter()
            .find(|d| d.name == name)
            .unwrap()
            .id
            .clone()
    }

    #[test]
    fn leaving_modified_drawing_sends_screen_switch_before_save_or_capture_reply() {
        let (dir, roots) = temp_roots("leave-immediate-switch");
        let mut owner = OwnerFixture::with_storage_detached([1200, 800], Some(roots.clone()));
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));
        create_named_drawing(&mut owner, "Immediate", None);
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().state().document_file.modified
        }));
        let _ = owner.ui_messages();

        owner.hold_lane("capy-gallery", true);
        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        owner.deliver();

        let snapshots: Vec<_> = owner
            .ui_messages()
            .into_iter()
            .filter_map(|msg| match msg {
                UiMsg::Snapshot(snap) => Some(snap),
                _ => None,
            })
            .collect();
        assert!(
            snapshots.iter().any(|snap| snap.gallery.screen == ScreenMode::Gallery),
            "leaving must send the gallery screen switch before any save or capture reply"
        );
        assert!(
            !owner.runtime().gallery.in_flight_writes.is_empty(),
            "gallery save must still be in flight when the screen switch is sent"
        );
        assert!(
            capy_files_in(&roots.fallback_gallery()).is_empty(),
            "screen switch must not wait for the gallery file write"
        );

        owner.hold_lane("capy-gallery", false);
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.in_flight_writes.is_empty()
                && capy_files_in(&roots.fallback_gallery()).len() == 1
        }));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settled_stroke_does_no_document_capture_until_gallery_leave() {
        let (dir, roots) = temp_roots("no-capture-after-stroke");
        let mut owner = OwnerFixture::with_storage_detached([1200, 800], Some(roots.clone()));
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));
        create_named_drawing(&mut owner, "Stroke", None);
        assert!(settle_until(&mut owner, |owner| {
            owner.frame_demand() == Demand::Wait
        }));
        let _ = owner.take_frames();
        let t0 = owner.clock.now_ns();
        owner.send(OwnerMsg::Pointer {
            id: 1,
            phase: ContactPhase::Down,
            button: PointerButton::Primary,
            position_physical: [500.0, 400.0],
            time_ns: t0,
        });
        owner.turn();
        owner.send(OwnerMsg::Pointer {
            id: 1,
            phase: ContactPhase::Move,
            button: PointerButton::Primary,
            position_physical: [620.0, 440.0],
            time_ns: owner.clock.now_ns(),
        });
        owner.turn();
        owner.send(OwnerMsg::Pointer {
            id: 1,
            phase: ContactPhase::Up,
            button: PointerButton::Primary,
            position_physical: [660.0, 460.0],
            time_ns: owner.clock.now_ns(),
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().state().document_file.modified && owner.frame_demand() == Demand::Wait
        }));
        assert!(owner.take_frames() > 0, "stroke must submit canvas frames");
        for _ in 0..4 {
            owner.turn();
        }
        assert_eq!(
            owner.artwork_captures(),
            0,
            "a settled frame after a stroke must do no document capture"
        );

        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
                && owner.runtime().gallery.in_flight_writes.is_empty()
                && owner.artwork_captures() == 1
        }));
        assert_eq!(
            owner.artwork_captures(),
            1,
            "leaving to gallery must request document capture exactly once"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn conflict_leave_targets_leaving_drawings_own_slot_zero_before_and_after_save() {
        let (dir, roots) = temp_roots("conflict-slot-zero");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();
        let mut owner = OwnerFixture::with_gallery(
            [1200, 800],
            roots.clone(),
            make_recovery_backend(&primary, &fallback, &cache, true),
        );
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));

        for name in ["First", "Second", "Third"] {
            owner.dispatch(UiAction::Gallery { action: GalleryAction::CreateNew });
            assert!(settle_until(&mut owner, |owner| owner.session().new_drawing_view().is_some()));
            let id = owner.session().new_drawing_view().unwrap().id;
            owner.dispatch(UiAction::NewDrawing {
                id,
                action: layer_ui::NewDrawingAction::Name { text: name.into() },
            });
            owner.dispatch(UiAction::NewDrawing { id, action: layer_ui::NewDrawingAction::Create });
            assert!(settle_until(&mut owner, |owner| {
                owner.session().state().document_file.unsaved_name.as_deref() == Some(name)
            }));
            owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
            assert!(settle_until(&mut owner, |owner| {
                owner.runtime().gallery.in_flight_writes.is_empty()
                    && owner.runtime().gallery.state.drawings.iter().any(|d| d.name == name)
            }));
            std::thread::sleep(Duration::from_millis(5));
        }

        let first_ref = owner_drawing_ref(&owner, "First");
        let first_path = primary.join("First.capy");
        let third_path = primary.join("Third.capy");
        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::OpenDrawing { target: first_ref.clone() },
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Canvas
                && owner.session().state().document_file.origin.gallery_ref().as_ref()
                    == Some(&first_ref)
        }));

        let external_bytes = std::fs::read(&third_path).unwrap();
        std::fs::write(&first_path, &external_bytes).unwrap();
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().state().document_file.modified
        }));
        let _ = owner.ui_messages();

        owner.hold_lane("capy-gallery", true);
        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        owner.deliver();

        let leave_snap = owner
            .ui_messages()
            .into_iter()
            .filter_map(|msg| match msg {
                UiMsg::Snapshot(snap) if snap.gallery.screen == ScreenMode::Gallery => Some(snap),
                _ => None,
            })
            .last()
            .expect("leave snapshot must be published immediately");
        let first_slot = match leave_snap.gallery.items.first() {
            Some(GalleryItem::Drawing(d)) => d.id.clone(),
            other => panic!("expected leaving drawing at slot 0, got {other:?}"),
        };
        assert_eq!(
            leave_snap.gallery.active_drawing.as_ref(),
            Some(&first_slot),
            "leaving drawing must be at slot 0 before conflict save finishes"
        );

        owner.hold_lane("capy-gallery", false);
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.in_flight_writes.is_empty()
                && owner.runtime().gallery.state.drawings.len() == 4
        }));

        let settled_view = owner.runtime().snapshot.gallery.clone();
        let copy_slot = match settled_view.items.first() {
            Some(GalleryItem::Drawing(d)) => d,
            other => panic!("expected conflict copy at slot 0, got {other:?}"),
        };
        assert_ne!(copy_slot.id, first_ref);
        assert_eq!(settled_view.active_drawing.as_ref(), Some(&copy_slot.id));
        assert!(copy_slot.name.starts_with("First"));
        assert_eq!(std::fs::read(&first_path).unwrap(), external_bytes);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_from_empty_gallery_shows_pending_tile_at_slot_zero_and_clears_empty_state() {
        let (dir, roots) = temp_roots("create-from-empty");
        let mut owner = OwnerFixture::with_storage_detached([1200, 800], Some(roots));
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));
        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
                && owner.runtime().gallery.state.listed
                && owner.runtime().snapshot.gallery.items.is_empty()
        }));

        owner.dispatch(UiAction::Gallery { action: GalleryAction::CreateNew });
        assert!(settle_until(&mut owner, |owner| owner.session().new_drawing_view().is_some()));
        let _ = owner.ui_messages();

        let id = owner.session().new_drawing_view().unwrap().id;
        owner.dispatch(UiAction::NewDrawing {
            id,
            action: layer_ui::NewDrawingAction::Name { text: "Fresh".into() },
        });
        owner.dispatch(UiAction::NewDrawing { id, action: layer_ui::NewDrawingAction::Create });
        owner.deliver();

        let create_snaps: Vec<_> = owner
            .ui_messages()
            .into_iter()
            .filter_map(|msg| match msg {
                UiMsg::Snapshot(snap) => Some(snap),
                _ => None,
            })
            .collect();
        let after_create = create_snaps.last().expect("Create must publish a snapshot");
        assert!(
            matches!(after_create.gallery.items.first(), Some(GalleryItem::Drawing(d)) if d.name == "Fresh"),
            "pending tile must appear at slot 0 on Create, got {:?}",
            after_create.gallery.items
        );

        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Canvas
        }));
        let adopted_snaps: Vec<_> = owner
            .ui_messages()
            .into_iter()
            .filter_map(|msg| match msg {
                UiMsg::Snapshot(snap) => Some(snap),
                _ => None,
            })
            .collect();
        for snap in &adopted_snaps {
            assert!(
                matches!(snap.gallery.items.first(), Some(GalleryItem::Drawing(d)) if d.name == "Fresh"),
                "pending tile must stay at slot 0 through transition, got {:?}",
                snap.gallery.items
            );
        }
        assert!(
            owner.runtime().snapshot.gallery.active_drawing.is_some(),
            "adopted created drawing must have an active pending drawing ref"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quit_after_recovered_upgrade_and_current_checkpoint_publishes_clean_exit() {
        let (dir, roots) = temp_roots("upgrade-clean-exit");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();

        {
            let mut run1 = OwnerFixture::with_storage_detached([412, 891], Some(roots.clone()));
            assert!(settle_until(&mut run1, |owner| {
                owner.runtime().recovery.as_ref().is_some_and(|r| r.is_ready())
            }));
            run1.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            assert!(settle_until(&mut run1, |owner| {
                owner.session().engine().document().artwork.paint.iter().count() == 2
            }));
            wait_recovery_current(&mut run1, &roots, 1);
            run1.send(OwnerMsg::RequestClose);
            assert!(settle_until(&mut run1, |owner| {
                owner.runtime().close_state == WindowCloseState::Closed
            }));
            drop(run1);
        }

        let manifests_clean = |sessions_dir: &std::path::Path| -> bool {
            let packed = sessions_dir.join("packed");
            let Ok(entries) = std::fs::read_dir(&packed) else {
                return false;
            };
            let mut found = false;
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|s| s.to_str()) == Some("json")
                    && let Ok(text) = std::fs::read_to_string(&path)
                    && let Ok(manifest) = serde_json::from_str::<layer_ui::SessionManifest>(&text)
                {
                    found = true;
                    if !manifest.clean_exit {
                        return false;
                    }
                }
            }
            found
        };
        assert!(
            manifests_clean(&roots.sessions()),
            "quit after current recovery checkpoint must publish clean_exit=true"
        );

        {
            let mut run2 = OwnerFixture::with_gallery(
                [412, 891],
                roots.clone(),
                make_recovery_backend(&primary, &fallback, &cache, true),
            );
            assert!(settle_until(&mut run2, |owner| {
                matches!(owner.runtime().gallery.launch, Launch::Decided)
                    && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_idle())
                    && owner.session().engine().document().artwork.paint.iter().count() == 2
            }));
            wait_recovery_current(&mut run2, &roots, 1);
            run2.send(OwnerMsg::RequestClose);
            assert!(settle_until(&mut run2, |owner| {
                owner.runtime().close_state == WindowCloseState::Closed
            }));
            drop(run2);
        }

        assert!(
            manifests_clean(&roots.sessions()),
            "quit after upgraded recovered drawing must publish clean_exit=true"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_opened_project_leaves_the_gallery_for_its_canvas() {
        let (dir, roots) = temp_roots("open-project-canvas");
        let mut owner = OwnerFixture::with_storage_detached([1280, 800], Some(roots));
        assert!(settle_until(&mut owner, |owner| matches!(owner.runtime().gallery.launch, Launch::Decided)));
        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.screen == ScreenMode::Gallery));
        let names = layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() };
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        owner.send(OwnerMsg::OpenProject(Box::new(layer_core::Document::new(PortableId::random(), 400, 300, names)), reply_tx));
        owner.deliver();
        assert_eq!(reply_rx.recv().unwrap(), Ok([400, 300]));
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.screen == ScreenMode::Canvas
            && !owner.runtime().is_canvas_idle()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_tile_textures_are_keyed_by_document_identity_and_dropped_on_tab_replace_or_remove() {
        let (dir, roots) = temp_roots("live-doc-key");
        let mut owner = OwnerFixture::with_storage_detached([1280, 800], Some(roots.clone()));
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));

        let doc_a = owner.session().engine().document().scene().artwork().id;
        let tab_id = owner.runtime().drawing_tabs.selected();
        assert_eq!(
            owner.runtime().gallery.tabs.get(&tab_id).map(GalleryTab::document_id),
            Some(doc_a)
        );

        let doc_b = PortableId::random();
        assert_ne!(doc_a, doc_b);
        let mut g = OwnerGallery::new(
            None,
            None,
            None,
            owner.runtime().gallery.platform.clone(),
            owner.runtime().gallery.owner.clone(),
            None,
        );
        let tex_a1 = g.live_texture_id(doc_a);
        let tex_a2 = g.live_texture_id(doc_a);
        let tex_b = g.live_texture_id(doc_b);
        assert_eq!(tex_a1, tex_a2);
        assert_ne!(tex_a1, tex_b, "distinct documents must never share a live texture id");
        assert_ne!(tex_a1, TextureNamespace::TransitionHero.texture(0));
        assert_ne!(tex_b, TextureNamespace::TransitionHero.texture(0));

        let replacement = layer_core::Document::new(
            doc_b,
            400,
            300,
            layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
        );
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        owner.send(OwnerMsg::OpenProject(Box::new(replacement), reply_tx));
        owner.deliver();
        reply_rx.recv().unwrap().unwrap();
        assert_eq!(owner.runtime().drawing_tabs.selected(), tab_id);
        assert!(
            !owner.runtime().gallery.tabs.contains_key(&tab_id),
            "replacing a tab with another document must remove the previous GalleryTab"
        );
        assert!(!owner.runtime().gallery.live_slots.contains_key(&doc_a));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn owner_disables_gallery_command_when_host_has_no_gallery_backend() {
        let mut owner = OwnerFixture::with_storage_detached([1280, 800], None);
        owner.deliver();

        assert!(!owner.runtime().gallery.is_enabled());
        assert!(!owner.session().state().gallery_available);
        assert!(!owner.session().command(CommandId::Gallery).enabled);
        let file_menu = owner.session().application_menu(layer_ui::ApplicationMenu::File);
        assert!(
            file_menu
                .sections
                .iter()
                .flatten()
                .all(|item| item.action != Some(UiAction::Invoke { command: CommandId::Gallery }))
        );

        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        owner.deliver();
        assert_eq!(owner.runtime().gallery.state.screen, ScreenMode::Canvas);

        let key = ctk::KeyPress {
            keysym: u32::from(b'G'),
            utf8: "G".into(),
            modifiers: ctk::KeyModifiers { ctrl: true, shift: true, ..Default::default() },
        };
        owner.send(OwnerMsg::Key { key, pressed: true, input_ns: 1_000_000, divider: None });
        owner.deliver();
        assert_eq!(owner.runtime().gallery.state.screen, ScreenMode::Canvas);
        assert!(owner.session().state().requests.is_empty());
    }

    struct ControlledWriteState {
        hold_writes: bool,
        held_writes: Vec<std::task::Waker>,
        writes_started: usize,
        writes_finished: usize,
        fail_on_write: Option<(usize, String)>,
        panic_on_write: Option<usize>,
        before_staged_rename: Option<Box<dyn FnMut() + Send>>,
        storage_facts_override: Option<(String, Option<u64>)>,
        storage_facts_by_dir: std::collections::BTreeMap<PathBuf, (String, Option<u64>)>,
        sampled_storage_dirs: Vec<PathBuf>,
    }

    struct ControlledGalleryBackend {
        inner: Arc<layer_host::gallery::NativeGalleryBackend>,
        thumbnail_reads: std::sync::atomic::AtomicUsize,
        state: std::sync::Mutex<ControlledWriteState>,
    }

    impl ControlledGalleryBackend {
        fn new(inner: Arc<layer_host::gallery::NativeGalleryBackend>) -> Arc<Self> {
            Arc::new(Self {
                inner,
                thumbnail_reads: std::sync::atomic::AtomicUsize::new(0),
                state: std::sync::Mutex::new(ControlledWriteState {
                    hold_writes: false,
                    held_writes: Vec::new(),
                    writes_started: 0,
                    writes_finished: 0,
                    fail_on_write: None,
                    panic_on_write: None,
                    before_staged_rename: None,
                    storage_facts_override: None,
                    storage_facts_by_dir: std::collections::BTreeMap::new(),
                    sampled_storage_dirs: Vec::new(),
                }),
            })
        }

        fn set_storage_facts(&self, scope: impl Into<String>, available_bytes: Option<u64>) {
            self.state.lock().unwrap().storage_facts_override =
                Some((scope.into(), available_bytes));
        }

        fn set_storage_facts_for_dir(
            &self,
            dir: impl Into<PathBuf>,
            scope: impl Into<String>,
            available_bytes: Option<u64>,
        ) {
            self.state
                .lock()
                .unwrap()
                .storage_facts_by_dir
                .insert(dir.into(), (scope.into(), available_bytes));
        }

        fn sampled_storage_dirs(&self) -> Vec<PathBuf> {
            self.state.lock().unwrap().sampled_storage_dirs.clone()
        }

        fn set_before_staged_rename(&self, hook: impl FnMut() + Send + 'static) {
            self.state.lock().unwrap().before_staged_rename = Some(Box::new(hook));
        }

        fn set_hold_writes(&self, hold: bool) {
            let mut state = self.state.lock().unwrap();
            state.hold_writes = hold;
            state.held_writes.drain(..).for_each(std::task::Waker::wake);
        }

        fn fail_write_number(&self, write_number: usize, message: impl Into<String>) {
            self.state.lock().unwrap().fail_on_write = Some((write_number, message.into()));
        }

        fn panic_write_number(&self, write_number: usize) {
            self.state.lock().unwrap().panic_on_write = Some(write_number);
        }

        fn writes_started(&self) -> usize {
            self.state.lock().unwrap().writes_started
        }

        fn writes_finished(&self) -> usize {
            self.state.lock().unwrap().writes_finished
        }

        async fn released(&self) {
            std::future::poll_fn(|cx| {
                let mut state = self.state.lock().unwrap();
                if !state.hold_writes {
                    return std::task::Poll::Ready(());
                }
                state.held_writes.push(cx.waker().clone());
                std::task::Poll::Pending
            })
            .await;
        }
    }

    impl GalleryBackend for ControlledGalleryBackend {
        fn initial_folders(&self) -> Vec<layer_ui::gallery::GalleryFolder> {
            self.inner.initial_folders()
        }

        fn list(&self, now_ms: u64) -> layer_host::gallery::GalleryFuture<'_, Result<GalleryListing, GalleryBackendError>> {
            self.inner.list(now_ms)
        }

        fn directory_stamp(&self) -> layer_host::gallery::GalleryFuture<'_, u64> {
            self.inner.directory_stamp()
        }

        fn read_summary<'a>(
            &'a self,
            id: &'a GalleryRef,
        ) -> layer_host::gallery::GalleryFuture<'a, Result<layer_core::package::codec::PackageSummary, GalleryBackendError>> {
            self.inner.read_summary(id)
        }

        fn read_thumbnail<'a>(
            &'a self,
            id: &'a GalleryRef,
            modified_ms: u64,
            bytes: u64,
        ) -> layer_host::gallery::GalleryFuture<'a, layer_host::gallery::ThumbnailRead> {
            self.thumbnail_reads.fetch_add(1, Ordering::Relaxed);
            self.inner.read_thumbnail(id, modified_ms, bytes)
        }

        fn read_image_source<'a>(&'a self, id: &'a GalleryRef, modified_ms: u64, bytes: u64) -> layer_host::gallery::GalleryFuture<'a, Result<ImageThumbSource, GalleryBackendError>> {
            self.thumbnail_reads.fetch_add(1, Ordering::Relaxed);
            self.inner.read_image_source(id, modified_ms, bytes)
        }

        fn put_thumbnail(&self, id: &GalleryRef, modified_ms: u64, bytes: u64, meta: ThumbMeta, image: Option<ThumbImage>) {
            self.inner.put_thumbnail(id, modified_ms, bytes, meta, image)
        }

        fn open_path(&self, id: &GalleryRef) -> Option<PathBuf> {
            self.inner.open_path(id)
        }

        fn open_file<'a>(
            &'a self,
            id: &'a GalleryRef,
        ) -> layer_host::gallery::GalleryFuture<'a, Result<OpenedGalleryFile, GalleryBackendError>> {
            self.inner.open_file(id)
        }

        fn observe_file<'a>(
            &'a self,
            id: &'a GalleryRef,
            expected: Option<&'a DestinationFingerprint>,
        ) -> layer_host::gallery::GalleryFuture<'a, layer_ui::gallery::FileObservation> {
            self.inner.observe_file(id, expected)
        }

        fn write_package<'a>(
            &'a self,
            target: &'a GalleryRef,
            expected: Option<&'a DestinationFingerprint>,
            device_name: &'a str,
            write: layer_host::gallery::PackageWriter,
        ) -> layer_host::gallery::GalleryFuture<'a, Result<GallerySaveResult, GalleryBackendError>> {
            Box::pin(async move {
                let write_number = {
                    let mut state = self.state.lock().unwrap();
                    state.writes_started += 1;
                    state.writes_started
                };
                self.released().await;
                let panics = self.state.lock().unwrap().panic_on_write == Some(write_number);
                assert!(!panics, "simulated save panic");
                let injected_error = {
                    let state = self.state.lock().unwrap();
                    state
                        .fail_on_write
                        .as_ref()
                        .filter(|(n, _)| *n == write_number)
                        .map(|(_, msg)| msg.clone())
                };
                let result = match injected_error {
                    Some(message) => Err(GalleryBackendError::Io(message)),
                    None => self.inner.write_package(target, expected, device_name, write).await,
                };
                self.state.lock().unwrap().writes_finished += 1;
                result
            })
        }

        fn create_unique_entry<'a>(
            &'a self,
            folder: &'a FolderId,
            stack: Option<&'a str>,
            desired_name: &'a str,
        ) -> layer_host::gallery::GalleryFuture<'a, Result<GalleryRef, GalleryBackendError>> {
            self.inner.create_unique_entry(folder, stack, desired_name)
        }

        fn rename_drawing<'a>(
            &'a self,
            id: &'a GalleryRef,
            new_name: &'a str,
        ) -> layer_host::gallery::GalleryFuture<'a, Result<GalleryRef, GalleryBackendError>> {
            self.inner.rename_drawing(id, new_name)
        }

        fn rename_stack<'a>(
            &'a self,
            location: Option<&'a FolderId>,
            old_name: &'a str,
            new_name: &'a str,
        ) -> layer_host::gallery::GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>> {
            self.inner.rename_stack(location, old_name, new_name)
        }

        fn duplicate_drawing<'a>(
            &'a self,
            id: &'a GalleryRef,
            dest_folder: &'a FolderId,
        ) -> layer_host::gallery::GalleryFuture<'a, Result<GalleryRef, GalleryBackendError>> {
            self.inner.duplicate_drawing(id, dest_folder)
        }

        fn move_to_stack<'a>(
            &'a self,
            ids: &'a [GalleryRef],
            stack_name: &'a str,
        ) -> layer_host::gallery::GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>> {
            self.inner.move_to_stack(ids, stack_name)
        }

        fn unstack<'a>(
            &'a self,
            ids: &'a [GalleryRef],
        ) -> layer_host::gallery::GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>> {
            self.inner.unstack(ids)
        }

        fn move_to_trash<'a>(
            &'a self,
            ids: &'a [GalleryRef],
            now_ms: u64,
        ) -> layer_host::gallery::GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>> {
            self.inner.move_to_trash(ids, now_ms)
        }

        fn restore_from_trash<'a>(
            &'a self,
            ids: &'a [GalleryRef],
        ) -> layer_host::gallery::GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>> {
            self.inner.restore_from_trash(ids)
        }

        fn delete_permanently<'a>(&'a self, ids: &'a [GalleryRef]) -> layer_host::gallery::GalleryFuture<'a, Result<(), GalleryBackendError>> {
            self.inner.delete_permanently(ids)
        }

        fn empty_trash(&self) -> layer_host::gallery::GalleryFuture<'_, Result<(), GalleryBackendError>> {
            Box::pin(async move {
                self.released().await;
                self.inner.empty_trash().await
            })
        }

        fn move_to_location<'a>(
            &'a self,
            ids: &'a [GalleryRef],
            dest_folder: &'a FolderId,
            dest_stack: Option<&'a str>,
        ) -> layer_host::gallery::GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>> {
            self.inner.move_to_location(ids, dest_folder, dest_stack)
        }

        fn move_to_primary<'a>(
            &'a self,
            ids: &'a [GalleryRef],
        ) -> layer_host::gallery::GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>> {
            self.inner.move_to_primary(ids)
        }

        fn import_file<'a>(
            &'a self,
            folder: &'a FolderId,
            source_path: &'a std::path::Path,
            desired_name: &'a str,
            stack: Option<&'a str>,
        ) -> layer_host::gallery::GalleryFuture<'a, Result<GalleryRef, GalleryBackendError>> {
            self.inner.import_file(folder, source_path, desired_name, stack)
        }

        fn stage_dir<'a>(
            &'a self,
            folder: &'a FolderId,
            stack: Option<&'a str>,
        ) -> layer_host::gallery::GalleryFuture<'a, Result<layer_host::gallery::GalleryStageTarget, GalleryBackendError>> {
            self.inner.stage_dir(folder, stack)
        }

        fn storage_facts(
            &self,
            dir: &std::path::Path,
        ) -> Result<layer_core::package::storage_budget::StorageFacts, GalleryBackendError> {
            let mut state = self.state.lock().unwrap();
            state.sampled_storage_dirs.push(dir.to_path_buf());
            if let Some((scope, available_bytes)) = state.storage_facts_by_dir.get(dir).cloned() {
                return Ok(layer_core::package::storage_budget::StorageFacts {
                    scope,
                    available_bytes,
                    epoch: layer_core::package::storage_budget::StorageBudget::process()
                        .sample_epoch(),
                });
            }
            if let Some((scope, available_bytes)) = state.storage_facts_override.clone() {
                return Ok(layer_core::package::storage_budget::StorageFacts {
                    scope,
                    available_bytes,
                    epoch: layer_core::package::storage_budget::StorageBudget::process()
                        .sample_epoch(),
                });
            }
            drop(state);
            self.inner.storage_facts(dir)
        }

        fn publish_staged_file<'a>(
            &'a self,
            staged: &'a mut StagedGalleryFile,
            desired_name: &'a str,
            fingerprint: DestinationFingerprint,
            before_publish: layer_host::gallery::BeforePublishFn<'a>,
        ) -> layer_host::gallery::GalleryFuture<'a, Result<GallerySaveResult, GalleryBackendError>> {
            Box::pin(async move {
                self.inner
                    .publish_staged_file(staged, desired_name, fingerprint, &mut || {
                        if let Some(hook) = self.state.lock().unwrap().before_staged_rename.as_mut() {
                            hook();
                        }
                        before_publish()
                    })
                    .await
            })
        }
    }

    fn create_named_drawing(owner: &mut OwnerFixture, name: &str, size: Option<[u32; 2]>) {
        owner.dispatch(UiAction::Gallery { action: GalleryAction::CreateNew });
        assert!(settle_until(owner, |owner| owner.session().new_drawing_view().is_some()));
        let id = owner.session().new_drawing_view().unwrap().id;
        owner.dispatch(UiAction::NewDrawing {
            id,
            action: layer_ui::NewDrawingAction::Name { text: name.into() },
        });
        if let Some([w, h]) = size {
            owner.dispatch(UiAction::NewDrawing {
                id,
                action: layer_ui::NewDrawingAction::Unit { unit: layer_ui::LengthUnit::Px },
            });
            owner.dispatch(UiAction::NewDrawing {
                id,
                action: layer_ui::NewDrawingAction::Linked { linked: false },
            });
            owner.dispatch(UiAction::NewDrawing {
                id,
                action: layer_ui::NewDrawingAction::Width { value: f64::from(w) },
            });
            owner.dispatch(UiAction::NewDrawing {
                id,
                action: layer_ui::NewDrawingAction::Height { value: f64::from(h) },
            });
        }
        owner.dispatch(UiAction::NewDrawing { id, action: layer_ui::NewDrawingAction::Create });
        assert!(settle_until(owner, |owner| {
            owner.session().state().document_file.unsaved_name.as_deref() == Some(name)
                && owner.runtime().gallery.state.screen == ScreenMode::Canvas
                && owner.session().new_drawing_view().is_none()
        }));
    }

    fn create_saved_drawing(owner: &mut OwnerFixture, name: &str) -> GalleryRef {
        create_named_drawing(owner, name, None);
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(owner, |owner| owner.session().engine().document().artwork.paint.iter().count() == 2));
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        assert!(settle_until(owner, |owner| {
            owner.runtime().gallery.in_flight_writes.is_empty()
                && !owner.session().state().document_file.modified
                && owner.runtime().gallery.state.drawings.iter().any(|d| d.name == name)
        }));
        owner_drawing_ref(owner, name)
    }

    #[test]
    fn the_gallery_names_the_drawing_it_reads_until_the_read_answers() {
        let (dir, roots) = temp_roots("opening-named");
        let _ = layer_core::temp_files::set_directory(roots.temp.clone());
        let primary = dir.join("documents");
        std::fs::create_dir_all(&primary).unwrap();
        let backend = make_recovery_backend(&primary, &roots.fallback_gallery(), &roots.thumbnails(), true);
        let mut owner = OwnerFixture::with_gallery([1200, 800], roots.clone(), backend);
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided) && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_ready())
        }));
        create_saved_drawing(&mut owner, "Beta");
        let alpha = create_saved_drawing(&mut owner, "Alpha");
        owner.dispatch(UiAction::Invoke { command: CommandId::CloseDocument });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.tab_for_ref(&alpha).is_none()));

        owner.hold_lane("capy-gallery-open", true);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenDrawing { target: alpha.clone() } });
        assert!(settle_until(&mut owner, |owner| owner.runtime().snapshot.gallery.opening.as_ref() == Some(&alpha)));
        owner.hold_lane("capy-gallery-open", false);
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.tab_for_ref(&alpha) == Some(owner.runtime().drawing_tabs.selected())
                && owner.runtime().snapshot.gallery.opening.is_none()
        }));
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cold_open_skips_a_running_save_of_another_drawing_and_waits_for_its_own() {
        open_beside_running_save("open-beside-save", OwnerFixture::with_gallery);
    }

    #[test]
    fn a_browser_open_of_a_drawing_being_saved_reads_the_save_and_saves_in_place() {
        open_beside_running_save("browser-open-beside-save", OwnerFixture::with_gallery_on_browser_lanes);
    }

    type OwnerStart = fn([u32; 2], layer_host::StorageRoots, Arc<dyn GalleryBackend>) -> OwnerFixture;

    fn controlled_gallery_owner(
        name: &str,
        start: impl FnOnce([u32; 2], layer_host::StorageRoots, Arc<dyn GalleryBackend>) -> OwnerFixture,
    ) -> (PathBuf, Arc<ControlledGalleryBackend>, OwnerFixture) {
        let (dir, roots) = temp_roots(name);
        let _ = layer_core::temp_files::set_directory(roots.temp.clone());
        let primary = dir.join("documents");
        std::fs::create_dir_all(&primary).unwrap();
        std::fs::create_dir_all(roots.fallback_gallery()).unwrap();
        let backend = ControlledGalleryBackend::new(make_recovery_backend(&primary, &roots.fallback_gallery(), &roots.thumbnails(), true));
        let mut owner = start([1200, 800], roots, backend.clone());
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided) && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_ready())
        }));
        (dir, backend, owner)
    }

    #[test]
    fn a_save_that_panics_reports_the_failure_and_lets_the_drawing_and_drawings_save_again() {
        let (dir, backend, mut owner) = controlled_gallery_owner("panicking-save", OwnerFixture::with_gallery);
        let layers = |owner: &OwnerFixture| owner.session().engine().document().artwork.paint.iter().count();
        let beta = create_saved_drawing(&mut owner, "Beta");
        owner.dispatch(UiAction::Invoke { command: CommandId::CloseDocument });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.tab_for_ref(&beta).is_none()));
        let alpha = create_saved_drawing(&mut owner, "Alpha");
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| layers(owner) == 3));
        owner.report_launch_presented();
        owner.settle(64);
        backend.set_hold_writes(true);
        let started = backend.writes_started();
        backend.panic_write_number(started + 1);
        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        assert!(settle_until(&mut owner, |_| backend.writes_started() == started + 1));
        owner.dispatch(UiAction::Gallery { action: GalleryAction::Delete { targets: vec![beta] } });
        backend.set_hold_writes(false);
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.in_flight_writes.is_empty()));
        assert!(owner.notice().is_some_and(|text| text.contains("simulated save panic")), "{:?}", owner.notice());
        assert!(settle_until(&mut owner, |owner| {
            let gallery = &owner.runtime().gallery;
            gallery.mutations_in_flight == 0 && !gallery.listing_in_flight && !gallery.listing_queued
        }));
        assert_eq!(capy_files_named(&dir, "Beta"), [dir.join("documents/.recently-deleted/Beta.capy")]);
        assert_eq!(capy_layer_count(&dir.join("documents/Alpha.capy")), 2);

        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenDrawing { target: alpha } });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.screen != ScreenMode::Gallery && layers(owner) == 3));
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.in_flight_writes.is_empty() && !owner.session().state().document_file.modified
        }));
        assert_eq!(capy_layer_count(&dir.join("documents/Alpha.capy")), 3);
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn capy_files_named(root: &std::path::Path, stem: &str) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut pending = vec![root.to_path_buf()];
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if path.is_dir() {
                    pending.push(path);
                } else if name.starts_with(stem) && name.ends_with(".capy") {
                    found.push(path);
                }
            }
        }
        found
    }

    #[test]
    fn a_browser_move_to_another_location_during_a_save_moves_the_saved_drawing() {
        let (dir, backend, mut owner) = controlled_gallery_owner("browser-move-during-save", OwnerFixture::with_gallery_on_browser_lanes);
        let layers = |owner: &OwnerFixture| owner.session().engine().document().artwork.paint.iter().count();
        let alpha = create_saved_drawing(&mut owner, "Alpha");
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| layers(owner) == 3));
        backend.set_hold_writes(true);
        let started = backend.writes_started();
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        assert!(settle_until(&mut owner, |_| backend.writes_started() == started + 1));
        owner.dispatch(UiAction::Gallery { action: GalleryAction::MoveToLocation { targets: vec![alpha], folder: FolderId::fallback() } });
        for _ in 0..20 {
            owner.turn();
        }
        backend.set_hold_writes(false);
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.in_flight_writes.is_empty() && owner.runtime().gallery.mutations_in_flight == 0
        }));
        assert!(capy_files_named(&dir.join("documents"), "Alpha").is_empty(), "the save must not recreate the moved drawing");
        let moved = capy_files_named(&dir, "Alpha");
        assert_eq!(moved.len(), 1, "{moved:?}");
        assert_eq!(capy_layer_count(&moved[0]), 3, "the move carries the saved layer");
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn leave_while_saving(owner: &mut OwnerFixture, backend: &ControlledGalleryBackend) -> (GalleryRef, GalleryRef) {
        let layers = |owner: &OwnerFixture| owner.session().engine().document().artwork.paint.iter().count();
        let beta = create_saved_drawing(owner, "Beta");
        owner.dispatch(UiAction::Invoke { command: CommandId::CloseDocument });
        assert!(settle_until(owner, |owner| owner.runtime().gallery.tab_for_ref(&beta).is_none()));
        let alpha = create_saved_drawing(owner, "Alpha");
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(owner, |owner| layers(owner) == 3));
        owner.report_launch_presented();
        owner.settle(64);
        backend.set_hold_writes(true);
        let started = backend.writes_started();
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        assert!(settle_until(owner, |_| backend.writes_started() == started + 1));
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(owner, |owner| layers(owner) == 4));
        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        assert!(settle_until(owner, |owner| owner.runtime().gallery.state.screen == ScreenMode::Gallery));
        (alpha, beta)
    }

    #[test]
    fn a_browser_duplicate_of_a_drawing_left_while_saving_copies_its_last_edit() {
        let (dir, backend, mut owner) = controlled_gallery_owner("browser-duplicate-left-while-saving", OwnerFixture::with_gallery_on_browser_lanes);
        let (alpha, beta) = leave_while_saving(&mut owner, &backend);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::Duplicate { targets: vec![alpha] } });
        owner.dispatch(UiAction::Gallery { action: GalleryAction::Duplicate { targets: vec![beta] } });
        for _ in 0..20 {
            owner.turn();
        }
        assert_eq!(owner.runtime().gallery.mutations_in_flight, 1, "only the duplicate of the drawing being saved waits for its saves");
        backend.set_hold_writes(false);
        assert!(settle_until(&mut owner, |owner| {
            let gallery = &owner.runtime().gallery;
            gallery.in_flight_writes.is_empty() && gallery.mutations_in_flight == 0
        }));
        let copies = |stem: &str| capy_files_named(&dir.join("documents"), stem).into_iter()
            .filter(|path| !path.ends_with(format!("{stem}.capy"))).collect::<Vec<_>>();
        assert_eq!(copies("Beta").len(), 1);
        let alpha_copies = copies("Alpha");
        assert_eq!(alpha_copies.len(), 1, "{alpha_copies:?}");
        assert_eq!(capy_layer_count(&alpha_copies[0]), 4, "the copy carries the layer added while the earlier save ran");
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_export_of_a_drawing_left_while_saving_copies_its_last_edit() {
        let chooser = ctk_headless::HeadlessServices::default();
        chooser.set_capabilities(ctk_runtime::services::ServiceCapabilities { save_picker_empties_file: true, ..Default::default() });
        let platform = Arc::new(chooser.clone());
        let (dir, backend, mut owner) = controlled_gallery_owner("export-left-while-saving", |size, roots, gallery| {
            OwnerFixture::with_gallery_and_platform(size, roots, gallery, platform)
        });
        let (alpha, _) = leave_while_saving(&mut owner, &backend);
        let copy = dir.join("Copy.capy");
        chooser.answer(FileChoice::Selected(vec![FileHandle::local(&copy)]));
        owner.dispatch(UiAction::Gallery { action: GalleryAction::Share { targets: vec![alpha] } });
        for _ in 0..20 {
            owner.turn();
        }
        backend.set_hold_writes(false);
        assert!(settle_until(&mut owner, |_| copy.exists()));
        assert_eq!(capy_layer_count(&copy), 4, "the exported copy carries the layer added while the earlier save ran");
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_browser_empty_trash_keeps_a_drawing_deleted_after_it() {
        let (dir, backend, mut owner) = controlled_gallery_owner("browser-empty-trash-then-delete", OwnerFixture::with_gallery_on_browser_lanes);
        for (name, earlier) in [("Old", true), ("Fresh", false)] {
            let target = create_saved_drawing(&mut owner, name);
            owner.dispatch(UiAction::Invoke { command: CommandId::CloseDocument });
            assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.tab_for_ref(&target).is_none()));
            if earlier {
                owner.dispatch(UiAction::Gallery { action: GalleryAction::Delete { targets: vec![target] } });
                assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.drawings.iter().any(|d| d.name == name && d.deleted_ms.is_some())));
                continue;
            }
            backend.set_hold_writes(true);
            owner.dispatch(UiAction::Gallery { action: GalleryAction::EmptyTrash });
            for _ in 0..20 {
                owner.turn();
            }
            owner.dispatch(UiAction::Gallery { action: GalleryAction::Delete { targets: vec![target] } });
            for _ in 0..20 {
                owner.turn();
            }
            backend.set_hold_writes(false);
        }
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.mutations_in_flight == 0));
        assert!(capy_files_named(&dir, "Old").is_empty(), "Empty Trash removes what was deleted before it");
        assert_eq!(capy_files_named(&dir, "Fresh").len(), 1, "a drawing deleted after Empty Trash stays recoverable");
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn open_beside_running_save(name: &str, start: OwnerStart) {
        let (dir, roots) = temp_roots(name);
        let _ = layer_core::temp_files::set_directory(roots.temp.clone());
        let primary = dir.join("documents");
        std::fs::create_dir_all(&primary).unwrap();
        let backend = ControlledGalleryBackend::new(make_recovery_backend(&primary, &roots.fallback_gallery(), &roots.thumbnails(), true));
        let mut owner = start([1200, 800], roots.clone(), backend.clone());
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided) && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_ready())
        }));
        let selected = |owner: &OwnerFixture, target: &GalleryRef| {
            owner.runtime().gallery.tab_for_ref(target) == Some(owner.runtime().drawing_tabs.selected())
        };
        let layers = |owner: &OwnerFixture| owner.session().engine().document().artwork.paint.iter().count();
        create_saved_drawing(&mut owner, "Beta");
        let gamma = create_saved_drawing(&mut owner, "Gamma");
        owner.dispatch(UiAction::Invoke { command: CommandId::CloseDocument });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.tab_for_ref(&gamma).is_none()));
        let alpha = create_saved_drawing(&mut owner, "Alpha");
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| layers(owner) == 3));
        backend.set_hold_writes(true);
        let finished = backend.writes_finished();
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        assert!(settle_until(&mut owner, |_| backend.writes_started() == finished + 1));
        owner.dispatch(UiAction::Invoke { command: CommandId::CloseDocument });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.tab_for_ref(&alpha).is_none()));

        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenDrawing { target: alpha.clone() } });
        for _ in 0..20 {
            owner.turn();
        }
        assert!(owner.runtime().gallery.tab_for_ref(&alpha).is_none(), "the drawing being saved opens only from its saved bytes");

        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenDrawing { target: gamma.clone() } });
        assert!(settle_until(&mut owner, |owner| selected(owner, &gamma)), "a cold open must not wait for a save of another drawing");
        assert_eq!((backend.writes_finished(), layers(&owner)), (finished, 2), "the save is still running when the other drawing opens");

        backend.set_hold_writes(false);
        assert!(settle_until(&mut owner, |owner| selected(owner, &alpha) && owner.runtime().gallery.in_flight_writes.is_empty()));
        assert_eq!(layers(&owner), 3, "the drawing opened after its save sees the saved layer");

        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| layers(owner) == 4));
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.in_flight_writes.is_empty() && !owner.session().state().document_file.modified
        }));
        let alphas: Vec<_> = std::fs::read_dir(&primary).unwrap().filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|file| file.starts_with("Alpha")).collect();
        assert_eq!(alphas, ["Alpha.capy"], "saving the reopened drawing writes it in place");
        assert!(selected(&owner, &alpha));
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn idle_autosave_fires_after_idle_interval_across_repeated_polls() {
        let (dir, roots) = temp_roots("idle-autosave");
        let gallery_dir = roots.fallback_gallery();
        let mut owner = OwnerFixture::with_storage_detached([1200, 800], Some(roots));
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));

        create_named_drawing(&mut owner, "Idle", None);
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().state().document_file.modified
                && owner.session().engine().document().artwork.paint.iter().count() == 2
        }));
        assert!(capy_files_in(&gallery_dir).is_empty());

        for _ in 0..3 {
            owner.clock.advance_ms(35_000);
            for _ in 0..3 {
                owner.turn();
            }
        }
        assert!(
            owner.runtime().gallery.in_flight_writes.is_empty(),
            "idle autosave must not fire before GALLERY_IDLE_SAVE_MS"
        );
        assert!(capy_files_in(&gallery_dir).is_empty());

        owner.clock.advance_ms(20_000);
        owner.turn();
        assert!(
            settle_until(&mut owner, |owner| {
                owner.runtime().gallery.in_flight_writes.is_empty()
                    && capy_files_in(&gallery_dir).len() == 1
            }),
            "idle autosave must start and write after GALLERY_IDLE_SAVE_MS across repeated polls"
        );
        let files = capy_files_in(&gallery_dir);
        assert_eq!(capy_layer_count(&files[0]), 2);
        assert!(!owner.session().state().document_file.modified);

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn closing_tab_during_in_flight_save_writes_newer_edit_to_disk() {
        let (dir, roots) = temp_roots("close-inflight-flush");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();
        let backend = ControlledGalleryBackend::new(make_recovery_backend(&primary, &fallback, &cache, true));

        let mut owner = OwnerFixture::with_gallery([1200, 800], roots.clone(), backend.clone());
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
                && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_ready())
        }));

        create_named_drawing(&mut owner, "Alpha", None);
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().engine().document().artwork.paint.iter().count() == 2
        }));

        backend.set_hold_writes(true);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        assert!(settle_until(&mut owner, |_| backend.writes_started() == 1));

        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().engine().document().artwork.paint.iter().count() == 3
        }));

        owner.dispatch(UiAction::Invoke { command: CommandId::CloseDocument });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
                && owner.runtime().gallery.canvas_idle
        }));
        assert!(
            owner.runtime().gallery_has_pending_flush_writes(),
            "closing a tab while a save is in flight must keep flush pending without blocking UI"
        );

        backend.set_hold_writes(false);
        assert!(settle_until(&mut owner, |owner| {
            backend.writes_finished() == 2
                && owner.runtime().gallery.in_flight_writes.is_empty()
                && owner.runtime().held_recovery_count() == 0
                && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_idle())
        }));
        let files = capy_files_in(&primary);
        assert_eq!(files, vec![primary.join("Alpha.capy")], "follow-up write must update in place");
        assert_eq!(
            capy_layer_count(&primary.join("Alpha.capy")),
            3,
            "newest edit made during in-flight save must be written after close"
        );

        create_named_drawing(&mut owner, "One", None);
        create_named_drawing(&mut owner, "Two", None);
        assert_eq!(owner.runtime().drawing_tabs.order().len(), 2);
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().engine().document().artwork.paint.iter().count() == 2
        }));
        let started_before = backend.writes_started();
        backend.set_hold_writes(true);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        assert!(settle_until(&mut owner, |_| backend.writes_started() == started_before + 1));

        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().engine().document().artwork.paint.iter().count() == 3
        }));
        owner.dispatch(UiAction::Invoke { command: CommandId::CloseDocument });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().drawing_tabs.order().len() == 1
        }));
        backend.set_hold_writes(false);
        assert!(settle_until(&mut owner, |owner| {
            backend.writes_finished() >= started_before + 2
                && owner.runtime().gallery.in_flight_writes.is_empty()
        }));
        assert_eq!(
            capy_layer_count(&primary.join("Two.capy")),
            3,
            "closing one of multiple tabs during an in-flight save must also flush the newest edit"
        );

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn closing_tab_during_in_flight_save_keeps_recovery_when_follow_up_write_fails() {
        let (dir, roots) = temp_roots("close-inflight-fail-recovery");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();

        {
            let backend =
                ControlledGalleryBackend::new(make_recovery_backend(&primary, &fallback, &cache, true));
            let mut run1 = OwnerFixture::with_gallery([1200, 800], roots.clone(), backend.clone());
            assert!(settle_until(&mut run1, |owner| {
                matches!(owner.runtime().gallery.launch, Launch::Decided)
                    && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_ready())
            }));

            create_named_drawing(&mut run1, "Fragile", None);
            run1.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            assert!(settle_until(&mut run1, |owner| {
                owner.session().engine().document().artwork.paint.iter().count() == 2
            }));
            run1.report_launch_presented();
            run1.settle(64);

            backend.set_hold_writes(true);
            run1.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
            assert!(settle_until(&mut run1, |_| backend.writes_started() == 1));

            run1.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            assert!(settle_until(&mut run1, |owner| {
                owner.session().engine().document().artwork.paint.iter().count() == 3
            }));

            run1.dispatch(UiAction::Invoke { command: CommandId::CloseDocument });
            assert!(settle_until(&mut run1, |owner| {
                owner.runtime().gallery.state.screen == ScreenMode::Gallery
                    && owner.runtime().gallery.canvas_idle
            }));

            backend.fail_write_number(2, "simulated disk full");
            backend.set_hold_writes(false);
            assert!(settle_until(&mut run1, |owner| {
                backend.writes_finished() == 2
                    && owner.runtime().gallery.in_flight_writes.is_empty()
                    && owner.runtime().held_recovery_current()
            }));
            assert_eq!(capy_layer_count(&primary.join("Fragile.capy")), 2);
            assert!(
                run1.notice()
                    .as_deref()
                    .is_some_and(|text| text.contains("simulated disk full")),
                "failed follow-up closing write must be reported"
            );
            drop(run1);
        }

        {
            let mut run2 = OwnerFixture::with_gallery(
                [1200, 800],
                roots.clone(),
                make_recovery_backend(&primary, &fallback, &cache, true),
            );
            assert!(
                settle_until(&mut run2, |owner| {
                    matches!(owner.runtime().gallery.launch, Launch::Decided)
                        && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_idle())
                        && owner.session().engine().document().artwork.paint.iter().count() == 3
                }),
                "recovery copy must still exist and restore the newest edit after second write failure"
            );
            run2.send(OwnerMsg::RequestClose);
            assert!(settle_until(&mut run2, |owner| {
                owner.runtime().close_state == WindowCloseState::Closed
            }));
            assert_eq!(capy_files_in(&primary), vec![primary.join("Fragile.capy")]);
            assert_eq!(capy_layer_count(&primary.join("Fragile.capy")), 3);
            drop(run2);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn late_non_closing_save_after_tab_retired_and_reused_does_not_attach_a_to_b() {
        let (dir, roots) = temp_roots("late-save-identity");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();
        let backend = ControlledGalleryBackend::new(make_recovery_backend(&primary, &fallback, &cache, true));

        let mut owner = OwnerFixture::with_gallery([1200, 800], roots, backend.clone());
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));

        create_named_drawing(&mut owner, "Alpha", Some([320, 240]));
        let reused_tab_id = owner.runtime().drawing_tabs.selected();
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().engine().document().artwork.paint.iter().count() == 2
        }));

        backend.set_hold_writes(true);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        assert!(settle_until(&mut owner, |_| backend.writes_started() == 1));

        owner.dispatch(UiAction::Invoke { command: CommandId::CloseDocument });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
                && owner.runtime().gallery.canvas_idle
        }));

        create_named_drawing(&mut owner, "Beta", Some([640, 480]));
        assert_eq!(
            owner.runtime().drawing_tabs.selected(),
            reused_tab_id,
            "drawing B must open in the same tab id after A's last tab was retired"
        );
        let doc_b = owner.session().engine().document().scene().artwork().id;
        for _ in 0..3 {
            owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        }
        assert!(settle_until(&mut owner, |owner| {
            owner.session().engine().document().artwork.paint.iter().count() == 4
        }));
        let thumbs_before = owner.runtime().gallery.uploaded_thumbs.clone();
        let cp_b = owner.session().document_checkpoint();

        backend.set_hold_writes(false);
        assert!(settle_until(&mut owner, |owner| {
            backend.writes_finished() == 1
                && owner.runtime().gallery.in_flight_writes.is_empty()
                && owner
                    .runtime()
                    .gallery
                    .state
                    .drawings
                    .iter()
                    .any(|d| d.name == "Alpha")
        }));

        let tab_b = owner.runtime().gallery.tabs.get(&reused_tab_id).unwrap();
        assert_eq!(tab_b.document_id(), doc_b);
        assert!(
            tab_b.saved_ref().is_none(),
            "stale save reply for A must not attach A's file target to B's tab"
        );
        assert!(tab_b.schedule.is_dirty(cp_b));
        assert!(
            owner
                .runtime()
                .gallery
                .state
                .pending_drawings
                .iter()
                .any(|d| d.open_tab == Some(reused_tab_id)),
            "stale save reply for A must not clear B's pending tile"
        );
        assert_eq!(
            owner.session().state().document_file.origin,
            DocumentOrigin::GalleryPending
        );
        assert_eq!(owner.runtime().gallery.uploaded_thumbs, thumbs_before);

        let alpha = owner
            .runtime()
            .gallery
            .state
            .drawings
            .iter()
            .find(|d| d.name == "Alpha")
            .unwrap();
        assert_eq!(
            alpha.open_tab, None,
            "stale save reply for A must not mark A's tile as open in B's tab"
        );
        assert_eq!(
            alpha.canvas_size,
            Some([320, 240]),
            "stale save reply for A must keep A's canvas size, not read B's"
        );

        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        assert!(settle_until(&mut owner, |owner| {
            backend.writes_finished() == 2 && owner.runtime().gallery.in_flight_writes.is_empty()
        }));
        assert_eq!(
            capy_layer_count(&primary.join("Alpha.capy")),
            2,
            "saving B must never overwrite A's file"
        );
        assert_eq!(
            capy_layer_count(&primary.join("Beta.capy")),
            4,
            "B must save to its own file"
        );

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn returning_to_a_tab_before_its_save_finishes_keeps_the_saved_drawing() {
        let (dir, roots) = temp_roots("return-before-save-finishes");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();
        let backend = ControlledGalleryBackend::new(make_recovery_backend(&primary, &fallback, &cache, true));

        let mut owner = OwnerFixture::with_gallery([1200, 800], roots, backend.clone());
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));

        create_named_drawing(&mut owner, "Beta", None);
        let tab_b = owner.runtime().drawing_tabs.selected();
        create_named_drawing(&mut owner, "Alpha", None);
        let tab_a = owner.runtime().drawing_tabs.selected();
        assert_ne!(tab_a, tab_b);
        let alpha_files = |primary: &std::path::Path| {
            capy_files_in(primary)
                .into_iter()
                .filter(|path| path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("Alpha")))
                .collect::<Vec<_>>()
        };

        for round in 1..=2 {
            owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            assert!(settle_until(&mut owner, |owner| {
                owner.session().engine().document().artwork.paint.iter().count() == 2 * round
            }));
            let started = backend.writes_started();
            backend.set_hold_writes(true);
            owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
            assert!(settle_until(&mut owner, |_| backend.writes_started() == started + 1));

            for tab in [tab_b, tab_a] {
                owner.send(OwnerMsg::SelectDrawingTab(tab.to_string()));
                assert!(settle_until(&mut owner, |owner| owner.runtime().drawing_tabs.selected() == tab));
            }
            backend.set_hold_writes(false);
            assert!(settle_until(&mut owner, |owner| {
                owner.runtime().gallery.in_flight_writes.is_empty()
                    && backend.writes_finished() == backend.writes_started()
            }));

            let alpha = GalleryRef {
                folder: FolderId::primary(),
                entry: layer_ui::gallery::GalleryEntryId::new("Alpha.capy").unwrap(),
            };
            assert_eq!(
                owner.runtime().gallery.tabs.get(&tab_a).and_then(GalleryTab::saved_ref),
                Some(&alpha),
                "round {round}: the returning tab must keep the drawing its save wrote"
            );
            assert_eq!(
                owner.session().state().document_file.origin,
                DocumentOrigin::Gallery { folder: alpha.folder.clone(), entry: alpha.entry.clone() }
            );
            assert!(!owner.session().state().document_file.modified);

            owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            assert!(settle_until(&mut owner, |owner| {
                owner.session().engine().document().artwork.paint.iter().count() == 2 * round + 1
            }));
            owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
            assert!(settle_until(&mut owner, |owner| {
                owner.runtime().gallery.in_flight_writes.is_empty()
                    && backend.writes_finished() == backend.writes_started()
                    && !owner.session().state().document_file.modified
            }));
            assert_eq!(
                alpha_files(&primary),
                vec![primary.join("Alpha.capy")],
                "round {round}: saving again must update the same drawing, without a second drawing or conflict copy"
            );
            assert_eq!(capy_layer_count(&primary.join("Alpha.capy")), 2 * round + 1);
        }

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn leaving_without_a_presented_copy_holds_the_close_until_the_capture_answers() {
        let (dir, roots) = temp_roots("leave-hero-pending");
        let primary = dir.join("documents");
        std::fs::create_dir_all(&primary).unwrap();
        let backend = make_recovery_backend(&primary, &roots.fallback_gallery(), &roots.thumbnails(), true);
        let mut owner = OwnerFixture::with_gallery([1280, 800], roots, backend);
        assert!(settle_until(&mut owner, |owner| matches!(owner.runtime().gallery.launch, Launch::Decided)));
        create_named_drawing(&mut owner, "Inked", None);
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| owner.session().engine().document().artwork.paint.iter().count() == 2));
        while owner.ui.try_recv().is_ok() {}

        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        let mut sequence = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while !sequence.contains(&"released") && std::time::Instant::now() < deadline {
            owner.turn();
            while let Ok(msg) = owner.ui.try_recv() {
                sequence.push(match msg {
                    UiMsg::App(CapyUiEvent::TransitionHeroPending(true), Delivery::Inline) => "pending",
                    UiMsg::App(CapyUiEvent::TransitionHeroPending(false), Delivery::Inline) => "released",
                    UiMsg::Snapshot(snap) if snap.gallery.screen == ScreenMode::Gallery && !sequence.contains(&"gallery") => "gallery",
                    _ => continue,
                });
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(sequence, ["pending", "gallery", "released"]);
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn closing_the_last_drawing_keeps_its_title_until_the_gallery_is_up() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let (dir, roots) = temp_roots("close-last-title");
        let primary = dir.join("documents");
        std::fs::create_dir_all(&primary).unwrap();
        let backend = make_recovery_backend(&primary, &roots.fallback_gallery(), &roots.thumbnails(), true);
        let mut owner = OwnerFixture::with_gallery([1280, 800], roots, backend);
        assert!(settle_until(&mut owner, |owner| matches!(owner.runtime().gallery.launch, Launch::Decided)));
        create_named_drawing(&mut owner, "Alpha", Some([2064, 2752]));

        let mut host = layer_ui_app::WorkspaceHost::with_platform(layer_ui::Platform::Gtk);
        host.set_accessibility_active(true);
        let forward = |owner: &mut OwnerFixture, host: &mut layer_ui_app::WorkspaceHost, now_ns: u64| {
            while let Ok(msg) = owner.ui.try_recv() {
                match msg {
                    UiMsg::Snapshot(snap) => {
                        let mut snap = (*snap).clone();
                        snap.launch = layer_ui::LaunchView::SETTLED;
                        host.update_snapshot(Arc::new(snap), now_ns);
                    }
                    UiMsg::App(CapyUiEvent::TransitionHeroPending(pending), _) => { host.set_transition_hero_pending(pending, now_ns); }
                    UiMsg::App(CapyUiEvent::TransitionHeroPresented(presented), _) => { host.set_transition_hero_presented(presented); }
                    UiMsg::App(CapyUiEvent::TransitionHeroWhole(whole), _) => { host.set_transition_hero_whole(whole); }
                    _ => {}
                }
            }
        };
        let window_title = |host: &layer_ui_app::WorkspaceHost| host.build_accessibility_tree().nodes.iter()
            .find(|(_, node)| node.role() == accesskit::Role::Window).and_then(|(_, node)| node.label().map(str::to_owned));
        let header_titles = |built: &layer_ui_app::BuiltScene| built.scene.display_list.commands.iter().filter_map(|command| match command {
            ctk_scene::DrawCmd::TextRun(run) if run.text.contains(" · ") && run.text.contains(" × ") => Some(run.text.to_string()),
            _ => None,
        }).collect::<Vec<_>>();

        let mut now_ns = 1_000_000_000u64;
        let mut canvas = None;
        while let Ok(msg) = owner.ui.try_recv() {
            if let UiMsg::Snapshot(snap) = msg { canvas = Some(snap); }
        }
        let mut canvas = (*canvas.expect("canvas snapshot")).clone();
        canvas.launch = layer_ui::LaunchView::SETTLED;
        host.update_snapshot(Arc::new(canvas), now_ns);
        let built = host.build_scene([1280.0, 800.0], 1.0, Some(true), now_ns);
        assert_eq!(header_titles(&built), ["Alpha · 2064 × 2752"]);
        assert_eq!(window_title(&host).as_deref(), Some("Alpha — Capy Canvas"));

        owner.dispatch(UiAction::Invoke { command: CommandId::CloseDocument });
        let mut shown = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while std::time::Instant::now() < deadline {
            now_ns += 16_000_000;
            owner.turn();
            forward(&mut owner, &mut host, now_ns);
            let built = host.build_scene([1280.0, 800.0], 1.0, Some(true), now_ns);
            if host.is_gallery_settled() {
                break;
            }
            shown.extend(header_titles(&built));
            shown.extend(window_title(&host));
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(host.is_gallery_settled(), "the close reaches the gallery");
        assert!(owner.runtime().gallery.canvas_idle, "closing the last drawing leaves the startup blank idle");
        shown.sort();
        shown.dedup();
        assert_eq!(shown, ["Alpha · 2064 × 2752", "Alpha — Capy Canvas"], "every title shown during the close is the closing drawing's");
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gallery_zoom_out_publishes_one_authoritative_size_for_hero_card_badge_and_caption() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let vp = [1280.0_f32, 800.0_f32];
        let dark_tokens = layer_ui_kit::CapyTheme::dark_default().gallery_tokens();
        let preview_paper = dark_tokens.preview_paper.0;
        let preview_placeholder = dark_tokens.preview_placeholder.0;

        let world_rect = |built: &layer_ui_app::BuiltScene, r: ctk_scene::Rect, tx: ctk_scene::TransformId| {
            built.scene.transforms.transform_rect(tx, r)
        };
        let drawing_size_by_id = |snap: &layer_ui::UiSnapshot, target: &GalleryRef| {
            snap.gallery.items.iter().find_map(|item| match item {
                layer_ui::gallery::GalleryItem::Drawing(d) if &d.id == target => d.canvas_size,
                _ => None,
            })
        };
        let text_rect = |built: &layer_ui_app::BuiltScene, text: &str| {
            built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
                ctk_scene::DrawCmd::TextRun(run) if run.text.as_ref() == text => {
                    Some(world_rect(built, run.rect, run.transform))
                }
                _ => None,
            })
        };
        let approx_color = |a: [f32; 4], b: [f32; 4]| {
            a.into_iter().zip(b).all(|(x, y)| (x - y).abs() < 0.03)
        };
        let hero_rect_of = |built: &layer_ui_app::BuiltScene, paper_rgba: [f32; 4]| {
            built.scene.display_list.commands.iter().rev().find_map(|cmd| match cmd {
                ctk_scene::DrawCmd::QuadSdf { rect, fill, transform, .. }
                    if approx_color(*fill, paper_rgba) || approx_color(*fill, preview_paper) =>
                {
                    let wr = world_rect(built, *rect, *transform);
                    (wr.width >= 20.0 && wr.height >= 20.0).then_some(wr)
                }
                _ => None,
            })
        };
        let settled_paper_of = |built: &layer_ui_app::BuiltScene, host: &layer_ui_app::WorkspaceHost, slot: usize| {
            let author = format!("gallery-item-{slot}");
            let b = host.build_accessibility_tree().nodes.into_iter().find_map(|(_, n)| {
                (n.author_id() == Some(author.as_str())).then(|| n.bounds()).flatten()
            }).unwrap_or_else(|| panic!("missing gallery a11y item {author}"));
            let hit_rect = ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32);
            let paper = built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
                ctk_scene::DrawCmd::Image { rect, transform, .. } => {
                    let wr = world_rect(built, *rect, *transform);
                    (wr.x >= hit_rect.x - 1.0 && wr.max_x() <= hit_rect.max_x() + 1.0
                        && wr.y >= hit_rect.y - 1.0 && wr.max_y() <= hit_rect.max_y() + 1.0
                        && wr.width >= 20.0 && wr.height >= 20.0).then_some(wr)
                }
                ctk_scene::DrawCmd::QuadSdf { rect, fill, transform, .. }
                    if approx_color(*fill, preview_paper) || approx_color(*fill, preview_placeholder) =>
                {
                    let wr = world_rect(built, *rect, *transform);
                    (wr.x >= hit_rect.x - 1.0 && wr.max_x() <= hit_rect.max_x() + 1.0
                        && wr.y >= hit_rect.y - 1.0 && wr.max_y() <= hit_rect.max_y() + 1.0
                        && wr.width >= 20.0 && wr.height >= 20.0).then_some(wr)
                }
                _ => None,
            }).unwrap_or_else(|| panic!("missing painted paper quad/image in slot {slot} hit {hit_rect:?}"));
            (hit_rect, paper)
        };
        let assert_edges_match = |label: &str, hero: ctk_scene::Rect, paper: ctk_scene::Rect| {
            let tol = 3.0_f32;
            assert!(
                (hero.x - paper.x).abs() <= tol
                    && (hero.y - paper.y).abs() <= tol
                    && (hero.max_x() - paper.max_x()).abs() <= tol
                    && (hero.max_y() - paper.max_y()).abs() <= tol,
                "{label}: last hero {hero:?} edges must match first settled paper {paper:?} within {tol}px",
            );
        };
        let forward_msgs = |owner: &mut OwnerFixture, host: &mut layer_ui_app::WorkspaceHost, now_ns: u64, on_snap: &mut dyn FnMut(&layer_ui::UiSnapshot)| {
            while let Ok(msg) = owner.ui.try_recv() {
                match msg {
                    UiMsg::Snapshot(snap) => {
                        let mut snap = (*snap).clone();
                        snap.launch = layer_ui::LaunchView::SETTLED;
                        on_snap(&snap);
                        host.update_snapshot(Arc::new(snap), now_ns);
                    }
                    UiMsg::App(CapyUiEvent::TransitionHeroPending(pending), _) => { host.set_transition_hero_pending(pending, now_ns); }
                    UiMsg::App(CapyUiEvent::TransitionHeroPresented(presented), _) => { host.set_transition_hero_presented(presented); }
                    UiMsg::App(CapyUiEvent::TransitionHeroWhole(whole), _) => { host.set_transition_hero_whole(whole); }
                    UiMsg::App(CapyUiEvent::GalleryLiveTexture { key, texture }, _) => { host.set_gallery_live_texture(key, texture); }
                    _ => {}
                }
            }
        };

        let (dir1, roots1) = temp_roots("item18-cold-return");
        let primary1 = dir1.join("documents");
        std::fs::create_dir_all(&primary1).unwrap();
        let saved_ref1 = {
            let backend = make_recovery_backend(&primary1, &roots1.fallback_gallery(), &roots1.thumbnails(), true);
            let mut owner = OwnerFixture::with_gallery([1280, 800], roots1.clone(), backend);
            assert!(settle_until(&mut owner, |o| matches!(o.runtime().gallery.launch, Launch::Decided)));
            create_named_drawing(&mut owner, "Tall", Some([709, 2835]));
            owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            assert!(settle_until(&mut owner, |o| o.session().engine().document().artwork.paint.iter().count() == 2));
            owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
            assert!(settle_until(&mut owner, |o| !o.session().state().document_file.modified && o.runtime().gallery.in_flight_writes.is_empty()));
            let r = owner.session().state().document_file.origin.gallery_ref().expect("saved Tall ref");
            drop(owner);
            r
        };
        let (dir1_cold, roots1_cold) = temp_roots("item18-cold-return-state");
        {
            let backend = ControlledGalleryBackend::new(make_recovery_backend(&primary1, &roots1_cold.fallback_gallery(), &roots1_cold.thumbnails(), true));
            let mut owner = OwnerFixture::with_gallery([1280, 800], roots1_cold.clone(), backend.clone());
            assert!(settle_until(&mut owner, |o| {
                matches!(o.runtime().gallery.launch, Launch::Decided)
                    && o.runtime().gallery.state.listed
                    && o.runtime().gallery.state.screen == ScreenMode::Gallery
                    && o.runtime().gallery.state.drawings.iter().any(|d| d.id == saved_ref1)
            }));
            assert_eq!(
                owner.runtime().gallery.state.drawings.iter().find(|d| d.id == saved_ref1).unwrap().canvas_size,
                None,
                "cold cache listing starts with no canvas_size"
            );
            while owner.ui.try_recv().is_ok() {}
            owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenDrawing { target: saved_ref1.clone() } });
            let mut latest_canvas = None;
            let open_deadline = std::time::Instant::now() + Duration::from_secs(20);
            while std::time::Instant::now() < open_deadline {
                owner.turn();
                while let Ok(msg) = owner.ui.try_recv() {
                    if let UiMsg::Snapshot(snap) = msg
                        && snap.gallery.screen == ScreenMode::Canvas
                        && snap.gallery.active_drawing.as_ref() == Some(&saved_ref1)
                        && snap.gallery.active_canvas_size == Some([709, 2835])
                    {
                        latest_canvas = Some(snap);
                    }
                }
                if latest_canvas.is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            let mut canvas = (*latest_canvas.expect("opened 709x2835 canvas snapshot")).clone();
            canvas.launch = layer_ui::LaunchView::SETTLED;
            let paper_rgba = canvas.gallery.active_paper_color.unwrap_or(preview_paper);
            let mut host = layer_ui_app::WorkspaceHost::with_platform(layer_ui::Platform::Gtk);
            host.set_accessibility_active(true);
            let mut now_ns = 1_000_000_000u64;
            host.update_snapshot(Arc::new(canvas), now_ns);
            let _ = host.build_scene(vp, 1.0, Some(true), now_ns);
            let key1 = layer_ui_app::gallery_thumb_key(&saved_ref1);
            host.set_gallery_live_texture(key1, Some(layer_ui_app::TextureNamespace::GalleryLive.texture(1)));

            owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
            let mut seen_gallery = false;
            let mut last_hero = None;
            let mut settled_built = None;
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while std::time::Instant::now() < deadline {
                now_ns += 16_000_000;
                owner.turn();
                forward_msgs(&mut owner, &mut host, now_ns, &mut |snap| {
                    if snap.gallery.screen == ScreenMode::Gallery {
                        seen_gallery = true;
                        assert_eq!(
                            drawing_size_by_id(snap, &saved_ref1),
                            Some([709, 2835]),
                            "cold return must publish 709x2835 by ID from first gallery snapshot"
                        );
                    }
                });
                let built = host.build_scene(vp, 1.0, Some(true), now_ns);
                if host.is_gallery_settled() {
                    settled_built = Some(built);
                    break;
                }
                if let Some(h) = hero_rect_of(&built, paper_rgba) {
                    last_hero = Some(h);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(seen_gallery, "must observe gallery snapshot");
            let settled = settled_built.expect("cold return must settle on gallery");
            let last_hero = last_hero.expect("must capture last hero rect before settle");
            let (hit_rect, paper) = settled_paper_of(&settled, &host, 0);
            assert_edges_match("cold 709x2835 return", last_hero, paper);
            let cap = text_rect(&settled, "709 × 2,835").expect("cold return must paint 709 × 2,835 caption");
            assert!(cap.y >= paper.max_y() - 1.0 && cap.x >= hit_rect.x - 1.0 && cap.max_x() <= hit_rect.max_x() + 1.0, "caption {cap:?} must sit below paper {paper:?} in {hit_rect:?}");
            let badge = text_rect(&settled, "Open").expect("cold return must paint Open badge");
            assert!(badge.x >= paper.x && badge.x <= paper.x + 20.0 && badge.y >= paper.y && badge.y <= paper.y + 20.0, "Open badge {badge:?} must anchor to paper top-left {paper:?}");
            drop(owner);
        }
        let _ = std::fs::remove_dir_all(&dir1_cold);
        let _ = std::fs::remove_dir_all(&dir1);

        let (dir2, roots2) = temp_roots("item18-cold-close");
        let primary2 = dir2.join("documents");
        std::fs::create_dir_all(&primary2).unwrap();
        let saved_ref2 = {
            let backend = make_recovery_backend(&primary2, &roots2.fallback_gallery(), &roots2.thumbnails(), true);
            let mut owner = OwnerFixture::with_gallery([1280, 800], roots2.clone(), backend);
            assert!(settle_until(&mut owner, |o| matches!(o.runtime().gallery.launch, Launch::Decided)));
            create_named_drawing(&mut owner, "TallClose", Some([709, 2835]));
            owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            assert!(settle_until(&mut owner, |o| o.session().engine().document().artwork.paint.iter().count() == 2));
            owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
            assert!(settle_until(&mut owner, |o| !o.session().state().document_file.modified && o.runtime().gallery.in_flight_writes.is_empty()));
            let r = owner.session().state().document_file.origin.gallery_ref().expect("saved TallClose ref");
            drop(owner);
            r
        };
        let (dir2_cold, roots2_cold) = temp_roots("item18-cold-close-state");
        {
            let backend = ControlledGalleryBackend::new(make_recovery_backend(&primary2, &roots2_cold.fallback_gallery(), &roots2_cold.thumbnails(), true));
            let mut owner = OwnerFixture::with_gallery([1280, 800], roots2_cold.clone(), backend.clone());
            assert!(settle_until(&mut owner, |o| {
                matches!(o.runtime().gallery.launch, Launch::Decided)
                    && o.runtime().gallery.state.listed
                    && o.runtime().gallery.state.screen == ScreenMode::Gallery
                    && o.runtime().gallery.state.drawings.iter().any(|d| d.id == saved_ref2)
            }));
            assert_eq!(owner.runtime().gallery.state.drawings.iter().find(|d| d.id == saved_ref2).unwrap().canvas_size, None);
            while owner.ui.try_recv().is_ok() {}
            owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenDrawing { target: saved_ref2.clone() } });
            let mut latest_canvas = None;
            let open_deadline = std::time::Instant::now() + Duration::from_secs(20);
            while std::time::Instant::now() < open_deadline {
                owner.turn();
                while let Ok(msg) = owner.ui.try_recv() {
                    if let UiMsg::Snapshot(snap) = msg
                        && snap.gallery.screen == ScreenMode::Canvas
                        && snap.gallery.active_drawing.as_ref() == Some(&saved_ref2)
                        && snap.gallery.active_canvas_size == Some([709, 2835])
                    {
                        latest_canvas = Some(snap);
                    }
                }
                if latest_canvas.is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            let mut canvas = (*latest_canvas.expect("opened 709x2835 close canvas snapshot")).clone();
            canvas.launch = layer_ui::LaunchView::SETTLED;
            let paper_rgba = canvas.gallery.active_paper_color.unwrap_or(preview_paper);
            let mut host = layer_ui_app::WorkspaceHost::with_platform(layer_ui::Platform::Gtk);
            host.set_accessibility_active(true);
            let mut now_ns = 1_000_000_000u64;
            host.update_snapshot(Arc::new(canvas), now_ns);
            let _ = host.build_scene(vp, 1.0, Some(true), now_ns);

            owner.dispatch(UiAction::Invoke { command: CommandId::CloseDocument });
            let mut requested_mid_flight = false;
            let mut seen_gallery = false;
            let mut last_hero = None;
            let mut settled_built = None;
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while std::time::Instant::now() < deadline {
                now_ns += 16_000_000;
                owner.turn();
                let mut mid_thumb = None;
                forward_msgs(&mut owner, &mut host, now_ns, &mut |snap| {
                    if snap.gallery.screen == ScreenMode::Gallery {
                        seen_gallery = true;
                        assert_eq!(
                            drawing_size_by_id(snap, &saved_ref2),
                            Some([709, 2835]),
                            "cold last-tab close must publish 709x2835 by ID from first gallery snapshot"
                        );
                        if !requested_mid_flight
                            && let Some(layer_ui::gallery::GalleryItem::Drawing(d)) = snap.gallery.items.iter().find(|i| matches!(i, layer_ui::gallery::GalleryItem::Drawing(d) if d.id == saved_ref2))
                        {
                            requested_mid_flight = true;
                            mid_thumb = Some(layer_ui::gallery::GalleryThumb {
                                id: d.id.clone(),
                                modified_ms: d.modified_ms,
                                bytes: d.bytes,
                            });
                        }
                    }
                });
                if let Some(thumb) = mid_thumb {
                    owner.send(OwnerMsg::RequestGalleryThumbs(Arc::from([thumb])));
                }
                let built = host.build_scene(vp, 1.0, Some(true), now_ns);
                if host.is_gallery_settled() {
                    settled_built = Some(built);
                    break;
                }
                if let Some(h) = hero_rect_of(&built, paper_rgba) {
                    last_hero = Some(h);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(seen_gallery, "must observe gallery snapshot on last close");
            let settled = settled_built.expect("cold close must settle on gallery");
            let last_hero = last_hero.expect("must capture last hero rect before settle on close");
            let (hit_rect, paper) = settled_paper_of(&settled, &host, 0);
            assert_edges_match("cold 709x2835 last close", last_hero, paper);
            let cap = text_rect(&settled, "709 × 2,835").expect("cold close must paint 709 × 2,835 caption");
            assert!(cap.y >= paper.max_y() - 1.0 && cap.x >= hit_rect.x - 1.0 && cap.max_x() <= hit_rect.max_x() + 1.0);
            assert!(text_rect(&settled, "Open").is_none(), "closed drawing must not show Open badge");
            drop(owner);
        }
        let _ = std::fs::remove_dir_all(&dir2_cold);
        let _ = std::fs::remove_dir_all(&dir2);

        let (dir3, roots3) = temp_roots("item18-resize-held");
        let primary3 = dir3.join("documents");
        std::fs::create_dir_all(&primary3).unwrap();
        {
            let backend = ControlledGalleryBackend::new(make_recovery_backend(&primary3, &roots3.fallback_gallery(), &roots3.thumbnails(), true));
            let mut owner = OwnerFixture::with_gallery([1280, 800], roots3.clone(), backend.clone());
            assert!(settle_until(&mut owner, |o| matches!(o.runtime().gallery.launch, Launch::Decided)));
            create_named_drawing(&mut owner, "Resized", Some([2732, 1808]));
            owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            assert!(settle_until(&mut owner, |o| o.session().engine().document().artwork.paint.iter().count() == 2));
            owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
            assert!(settle_until(&mut owner, |o| !o.session().state().document_file.modified && o.runtime().gallery.in_flight_writes.is_empty()));
            let saved_ref3 = owner.session().state().document_file.origin.gallery_ref().expect("saved Resized ref");

            backend.set_hold_writes(true);
            owner.dispatch(UiAction::Invoke { command: CommandId::CanvasSize });
            assert!(settle_until(&mut owner, |o| o.session().state().layer_tools.canvas_size.is_some()));
            let dialog_id = owner.session().state().layer_tools.canvas_size.as_ref().unwrap().id;
            owner.dispatch(UiAction::CanvasSize { id: dialog_id, action: layer_ui::CanvasSizeAction::Width { value: 600.0 } });
            owner.dispatch(UiAction::CanvasSize { id: dialog_id, action: layer_ui::CanvasSizeAction::Height { value: 2400.0 } });
            owner.dispatch(UiAction::CanvasSize { id: dialog_id, action: layer_ui::CanvasSizeAction::Apply });
            assert!(settle_until(&mut owner, |o| o.session().engine().document().composition().size == [600, 2400]));

            let mut latest_canvas = None;
            while let Ok(msg) = owner.ui.try_recv() {
                if let UiMsg::Snapshot(snap) = msg { latest_canvas = Some(snap); }
            }
            let mut canvas = (*latest_canvas.expect("resized canvas snapshot")).clone();
            canvas.launch = layer_ui::LaunchView::SETTLED;
            let paper_rgba = canvas.gallery.active_paper_color.unwrap_or(preview_paper);
            let mut host = layer_ui_app::WorkspaceHost::with_platform(layer_ui::Platform::Gtk);
            host.set_accessibility_active(true);
            let mut now_ns = 1_000_000_000u64;
            host.update_snapshot(Arc::new(canvas), now_ns);
            let _ = host.build_scene(vp, 1.0, Some(true), now_ns);

            owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
            let mut relisted = false;
            let mut seen_gallery = false;
            let mut last_hero = None;
            let mut settled_built = None;
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while std::time::Instant::now() < deadline {
                now_ns += 16_000_000;
                owner.turn();
                let mut trigger_relist = false;
                forward_msgs(&mut owner, &mut host, now_ns, &mut |snap| {
                    if snap.gallery.screen == ScreenMode::Gallery {
                        seen_gallery = true;
                        assert_eq!(
                            drawing_size_by_id(snap, &saved_ref3),
                            Some([600, 2400]),
                            "resized drawing must publish 600x2400 while writes are held and across stale relists"
                        );
                        if !relisted {
                            relisted = true;
                            trigger_relist = true;
                        }
                    }
                });
                if trigger_relist {
                    owner.dispatch(UiAction::Gallery { action: GalleryAction::RetryFolder });
                }
                let built = host.build_scene(vp, 1.0, Some(true), now_ns);
                if host.is_gallery_settled() {
                    settled_built = Some(built);
                    break;
                }
                if let Some(h) = hero_rect_of(&built, paper_rgba) {
                    last_hero = Some(h);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(seen_gallery && relisted);
            let settled = settled_built.expect("resized return must settle while writes are held");
            let last_hero = last_hero.expect("must capture last hero rect before settle");
            let (hit_rect, paper) = settled_paper_of(&settled, &host, 0);
            assert_edges_match("2732x1808 -> 600x2400 held write", last_hero, paper);
            let cap = text_rect(&settled, "600 × 2,400").expect("resized return must paint 600 × 2,400 caption");
            assert!(cap.y >= paper.max_y() - 1.0 && cap.x >= hit_rect.x - 1.0 && cap.max_x() <= hit_rect.max_x() + 1.0);
            let badge = text_rect(&settled, "Open").expect("resized return must paint Open badge");
            assert!(badge.x >= paper.x && badge.x <= paper.x + 20.0 && badge.y >= paper.y && badge.y <= paper.y + 20.0);

            backend.set_hold_writes(false);
            assert!(settle_until(&mut owner, |o| o.runtime().gallery.in_flight_writes.is_empty()));
            drop(owner);
        }
        let _ = std::fs::remove_dir_all(&dir3);

        let (dir4, roots4) = temp_roots("item18-pending-closing-and-conflict");
        let primary4 = dir4.join("documents");
        std::fs::create_dir_all(&primary4).unwrap();
        {
            let backend = ControlledGalleryBackend::new(make_recovery_backend(&primary4, &roots4.fallback_gallery(), &roots4.thumbnails(), true));
            let mut owner = OwnerFixture::with_gallery([1280, 800], roots4.clone(), backend.clone());
            assert!(settle_until(&mut owner, |o| matches!(o.runtime().gallery.launch, Launch::Decided)));
            create_named_drawing(&mut owner, "Orig", Some([2732, 1808]));
            owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            assert!(settle_until(&mut owner, |o| o.session().engine().document().artwork.paint.iter().count() == 2));
            owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
            assert!(settle_until(&mut owner, |o| !o.session().state().document_file.modified && o.runtime().gallery.in_flight_writes.is_empty()));
            let orig_ref = owner.session().state().document_file.origin.gallery_ref().expect("saved Orig ref");

            backend.set_hold_writes(true);
            owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            assert!(settle_until(&mut owner, |o| o.session().engine().document().artwork.paint.iter().count() == 3));
            owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
            assert!(settle_until(&mut owner, |o| !o.runtime().gallery.in_flight_writes.is_empty()));

            owner.dispatch(UiAction::Invoke { command: CommandId::CanvasSize });
            assert!(settle_until(&mut owner, |o| o.session().state().layer_tools.canvas_size.is_some()));
            let dialog_id = owner.session().state().layer_tools.canvas_size.as_ref().unwrap().id;
            owner.dispatch(UiAction::CanvasSize { id: dialog_id, action: layer_ui::CanvasSizeAction::Width { value: 600.0 } });
            owner.dispatch(UiAction::CanvasSize { id: dialog_id, action: layer_ui::CanvasSizeAction::Height { value: 2400.0 } });
            owner.dispatch(UiAction::CanvasSize { id: dialog_id, action: layer_ui::CanvasSizeAction::Apply });
            assert!(settle_until(&mut owner, |o| o.session().engine().document().composition().size == [600, 2400]));
            while owner.ui.try_recv().is_ok() {}

            owner.dispatch(UiAction::Invoke { command: CommandId::CloseDocument });
            assert!(settle_until(&mut owner, |o| o.runtime().gallery.state.screen == ScreenMode::Gallery));
            let close_snap = owner.ui_messages().into_iter().filter_map(|m| match m {
                UiMsg::Snapshot(s) if s.gallery.screen == ScreenMode::Gallery => Some(s),
                _ => None,
            }).last().expect("close snapshot with pending_closing");
            assert_eq!(
                drawing_size_by_id(&close_snap, &orig_ref),
                Some([600, 2400]),
                "pending_closing size must beat older in-flight 2732x1808 write on close"
            );

            let external_doc = layer_core::Document::new(
                PortableId::random(),
                2732,
                1808,
                layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
            );
            let external_capture = layer_core::Editor::new(external_doc).capture(1, Default::default()).unwrap();
            let mut external_bytes = Vec::new();
            PreparedPackage::prepare(&external_capture, None, &AtomicBool::new(false))
                .unwrap()
                .write(&mut external_bytes, &AtomicBool::new(false))
                .unwrap();
            std::fs::write(primary4.join("Orig.capy"), &external_bytes).unwrap();
            backend.set_hold_writes(false);
            assert!(settle_until(&mut owner, |o| o.runtime().gallery.in_flight_writes.is_empty() && o.runtime().gallery.state.drawings.len() >= 2));
            let after_conflict = owner.ui_messages().into_iter().filter_map(|m| match m {
                UiMsg::Snapshot(s) if s.gallery.screen == ScreenMode::Gallery => Some(s),
                _ => None,
            }).last().expect("snapshot after conflict copy");
            assert_ne!(
                drawing_size_by_id(&after_conflict, &orig_ref),
                Some([600, 2400]),
                "conflict copy must not stamp resized 600x2400 onto externally edited original"
            );
            let conflict_size = after_conflict.gallery.items.iter().find_map(|item| match item {
                layer_ui::gallery::GalleryItem::Drawing(d) if d.id != orig_ref => d.canvas_size,
                _ => None,
            });
            assert_eq!(conflict_size, Some([600, 2400]), "conflict copy must carry resized 600x2400");
            let orig_thumb = after_conflict.gallery.items.iter().find_map(|item| match item {
                layer_ui::gallery::GalleryItem::Drawing(d) if d.id == orig_ref => Some(layer_ui::gallery::GalleryThumb {
                    id: d.id.clone(),
                    modified_ms: d.modified_ms,
                    bytes: d.bytes,
                }),
                _ => None,
            }).expect("original drawing item");
            owner.send(OwnerMsg::RequestGalleryThumbs(Arc::from([orig_thumb])));
            assert!(settle_until(&mut owner, |o| {
                o.runtime().gallery.state.drawings.iter().find(|d| d.id == orig_ref).and_then(|d| d.canvas_size) == Some([2732, 1808])
            }));
            drop(owner);
        }
        let _ = std::fs::remove_dir_all(&dir4);
    }

    #[test]
    fn closing_last_gallery_tab_paints_artwork_from_capture_and_settles_without_a_copy() {
        use ctk_runtime::platform::HostTextureSource;

        layer_ui_kit::CapyTheme::install_ui_font();
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let vp = [1280.0_f32, 800.0_f32];
        let whole_slot = layer_ui_app::TextureNamespace::TransitionHero.texture(1);

        let rasterizer = layer_render_wgpu::WgpuRasterizer::new_native_headless(Default::default())
            .expect("physical GPU required");
        let ink_rgba: [u8; 4] = [220, 32, 48, 255];
        let tex_size = 64u32;
        let ink_texture = rasterizer.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("item18b-ink-capture"),
            size: wgpu::Extent3d { width: tex_size, height: tex_size, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let pixels: Vec<u8> = (0..(tex_size * tex_size)).flat_map(|_| ink_rgba).collect();
        rasterizer.queue().write_texture(
            ink_texture.as_image_copy(),
            &pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(tex_size * 4),
                rows_per_image: Some(tex_size),
            },
            wgpu::Extent3d { width: tex_size, height: tex_size, depth_or_array_layers: 1 },
        );

        let read_first_pixel = |texture: &wgpu::Texture| -> [u8; 4] {
            let bytes_per_row = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
            let buf = rasterizer.device().create_buffer(&wgpu::BufferDescriptor {
                label: Some("item18b-readback"),
                size: u64::from(bytes_per_row),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut enc = rasterizer.device().create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
            enc.copy_texture_to_buffer(
                texture.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &buf,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(bytes_per_row),
                        rows_per_image: Some(1),
                    },
                },
                wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            );
            rasterizer.queue().submit([enc.finish()]);
            let slice = buf.slice(..4);
            let (tx, rx) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |res| {
                let _ = tx.send(res);
            });
            let _ = rasterizer.device().poll(wgpu::PollType::wait_indefinitely());
            rx.recv().unwrap().unwrap();
            let mapped = slice.get_mapped_range().unwrap();
            let px = [mapped[0], mapped[1], mapped[2], mapped[3]];
            drop(mapped);
            buf.unmap();
            px
        };

        let run_cold_close = |tag: &str, capture: Option<wgpu::Texture>| {
            let (dir, roots) = temp_roots(&format!("item18b-{tag}"));
            let primary = dir.join("documents");
            std::fs::create_dir_all(&primary).unwrap();
            let saved_ref = {
                let backend = make_recovery_backend(&primary, &roots.fallback_gallery(), &roots.thumbnails(), true);
                let mut owner = OwnerFixture::with_gallery([1280, 800], roots.clone(), backend);
                assert!(settle_until(&mut owner, |o| matches!(o.runtime().gallery.launch, Launch::Decided)));
                create_named_drawing(&mut owner, "InkedClose", Some([709, 2835]));
                owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
                assert!(settle_until(&mut owner, |o| o.session().engine().document().artwork.paint.iter().count() == 2));
                owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
                assert!(settle_until(&mut owner, |o| !o.session().state().document_file.modified && o.runtime().gallery.in_flight_writes.is_empty()));
                let r = owner.session().state().document_file.origin.gallery_ref().expect("saved InkedClose ref");
                drop(owner);
                r
            };

            let (dir_cold, roots_cold) = temp_roots(&format!("item18b-{tag}-cold"));
            let backend = ControlledGalleryBackend::new(make_recovery_backend(&primary, &roots_cold.fallback_gallery(), &roots_cold.thumbnails(), true));
            let mut owner = OwnerFixture::with_gallery([1280, 800], roots_cold.clone(), backend);
            assert!(settle_until(&mut owner, |o| {
                matches!(o.runtime().gallery.launch, Launch::Decided)
                    && o.runtime().gallery.state.listed
                    && o.runtime().gallery.state.screen == ScreenMode::Gallery
                    && o.runtime().gallery.state.drawings.iter().any(|d| d.id == saved_ref)
            }));
            while owner.ui.try_recv().is_ok() {}
            owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenDrawing { target: saved_ref.clone() } });
            let mut latest_canvas = None;
            let open_deadline = std::time::Instant::now() + Duration::from_secs(20);
            while std::time::Instant::now() < open_deadline {
                owner.turn();
                while let Ok(msg) = owner.ui.try_recv() {
                    if let UiMsg::Snapshot(snap) = msg
                        && snap.gallery.screen == ScreenMode::Canvas
                        && snap.gallery.active_drawing.as_ref() == Some(&saved_ref)
                        && snap.gallery.active_canvas_size == Some([709, 2835])
                    {
                        latest_canvas = Some(snap);
                    }
                }
                if latest_canvas.is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            let mut canvas = (*latest_canvas.expect("opened 709x2835 canvas snapshot")).clone();
            canvas.launch = layer_ui::LaunchView::SETTLED;
            let mut host = layer_ui_app::WorkspaceHost::with_platform(layer_ui::Platform::Gtk);
            let mut now_ns = 1_000_000_000u64;
            host.update_snapshot(Arc::new(canvas), now_ns);
            let _ = host.build_scene(vp, 1.0, Some(true), now_ns);

            let has_capture = capture.is_some();
            owner.set_artwork_capture_texture(capture);
            let closed_tab = owner.runtime().drawing_tabs.selected();
            let closed_doc = owner.session().engine().document().scene().artwork().id;
            owner.dispatch(UiAction::Invoke { command: CommandId::CloseDocument });

            let mut sequence = Vec::new();
            let mut painted_hero_image = false;
            let mut settled = false;
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while std::time::Instant::now() < deadline {
                now_ns += 16_000_000;
                owner.turn();
                while let Ok(msg) = owner.ui.try_recv() {
                    match msg {
                        UiMsg::Snapshot(snap) => {
                            let mut snap = (*snap).clone();
                            snap.launch = layer_ui::LaunchView::SETTLED;
                            if snap.gallery.screen == ScreenMode::Gallery && !sequence.contains(&"gallery") {
                                sequence.push("gallery");
                            }
                            host.update_snapshot(Arc::new(snap), now_ns);
                        }
                        UiMsg::App(CapyUiEvent::TransitionHeroPending(true), _) => {
                            sequence.push("pending");
                            host.set_transition_hero_pending(true, now_ns);
                        }
                        UiMsg::App(CapyUiEvent::TransitionHeroPending(false), _) => {
                            sequence.push("released");
                            host.set_transition_hero_pending(false, now_ns);
                        }
                        UiMsg::App(CapyUiEvent::TransitionHeroPresented(presented), _) => {
                            host.set_transition_hero_presented(presented);
                        }
                        UiMsg::App(CapyUiEvent::TransitionHeroWhole(whole), _) => {
                            if whole == Some(whole_slot) {
                                sequence.push("whole");
                            }
                            host.set_transition_hero_whole(whole);
                        }
                        _ => {}
                    }
                }
                let built = host.build_scene(vp, 1.0, Some(true), now_ns);
                if host.is_gallery_settled() {
                    settled = true;
                    break;
                }
                if built.scene.display_list.commands.iter().any(|cmd| {
                    matches!(cmd, ctk_scene::DrawCmd::Image { texture_id, .. } if *texture_id == whole_slot)
                }) {
                    painted_hero_image = true;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(settled, "{tag}: last-tab close must settle on gallery without hanging");
            if has_capture {
                assert_eq!(sequence, ["pending", "gallery", "whole", "released"]);
                assert!(painted_hero_image, "{tag}: closing flight must paint captured artwork image in hero");
                let uploaded = owner
                    .runtime()
                    .host_textures
                    .latest()
                    .into_iter()
                    .find(|t| t.id == whole_slot)
                    .expect("TransitionHero whole texture must be published in host_textures");
                assert_eq!(read_first_pixel(&uploaded.texture), ink_rgba, "{tag}: hero texture must carry visible ink");

                owner.dispatch(UiAction::Gallery { action: GalleryAction::CreateQuick { preset: None } });
                assert!(settle_until(&mut owner, |o| {
                    o.runtime().gallery.state.screen == ScreenMode::Canvas
                        && o.session().engine().document().scene().artwork().id != closed_doc
                }));
                while owner.ui.try_recv().is_ok() {}
                owner.send(OwnerMsg::GalleryArtworkCaptured {
                    tab_id: closed_tab,
                    document_id: closed_doc,
                    entry_key: 0,
                    texture: Some(ink_texture.clone()),
                });
                owner.turn();
                assert!(
                    !owner.ui_messages().iter().any(|m| matches!(m, UiMsg::App(CapyUiEvent::TransitionHeroWhole(Some(_)), _))),
                    "{tag}: stale late capture after opening another drawing must not install hero artwork"
                );
            } else {
                assert_eq!(sequence, ["pending", "gallery", "released"]);
                assert!(!painted_hero_image, "{tag}: no-copy fallback settles cleanly with paper backing");
            }
            drop(owner);
            let _ = std::fs::remove_dir_all(&dir_cold);
            let _ = std::fs::remove_dir_all(&dir);
        };

        run_cold_close("with-source", Some(ink_texture.clone()));
        run_cold_close("without-copy", None);
    }

    #[test]
    fn closing_or_leaving_when_save_reorders_cards_in_date_order_lands_hero_on_new_slot_without_snap() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let vp = [1280.0_f32, 800.0_f32];
        let dark_tokens = layer_ui_kit::CapyTheme::dark_default().gallery_tokens();
        let preview_paper = dark_tokens.preview_paper.0;
        let preview_placeholder = dark_tokens.preview_placeholder.0;

        let world_rect = |built: &layer_ui_app::BuiltScene, r: ctk_scene::Rect, tx: ctk_scene::TransformId| {
            built.scene.transforms.transform_rect(tx, r)
        };
        let approx_color = |a: [f32; 4], b: [f32; 4]| {
            a.into_iter().zip(b).all(|(x, y)| (x - y).abs() < 0.03)
        };
        let hero_rect_of = |built: &layer_ui_app::BuiltScene, paper_rgba: [f32; 4]| {
            built.scene.display_list.commands.iter().rev().find_map(|cmd| match cmd {
                ctk_scene::DrawCmd::QuadSdf { rect, fill, transform, .. }
                    if approx_color(*fill, paper_rgba) || approx_color(*fill, preview_paper) =>
                {
                    let wr = world_rect(built, *rect, *transform);
                    (wr.width >= 30.0 || wr.height >= 30.0).then_some(wr)
                }
                _ => None,
            })
        };
        let settled_paper_of = |built: &layer_ui_app::BuiltScene, host: &layer_ui_app::WorkspaceHost, slot: usize| {
            let author = format!("gallery-item-{slot}");
            let b = host.build_accessibility_tree().nodes.into_iter().find_map(|(_, n)| {
                (n.author_id() == Some(author.as_str())).then(|| n.bounds()).flatten()
            }).unwrap_or_else(|| panic!("missing gallery a11y item {author}"));
            let hit_rect = ctk_scene::Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32);
            built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
                ctk_scene::DrawCmd::Image { rect, transform, .. } => {
                    let wr = world_rect(built, *rect, *transform);
                    (wr.x >= hit_rect.x - 1.0 && wr.max_x() <= hit_rect.max_x() + 1.0
                        && wr.y >= hit_rect.y - 1.0 && wr.max_y() <= hit_rect.max_y() + 1.0
                        && wr.width >= 20.0 && wr.height >= 20.0).then_some(wr)
                }
                ctk_scene::DrawCmd::QuadSdf { rect, fill, transform, .. }
                    if approx_color(*fill, preview_paper) || approx_color(*fill, preview_placeholder) =>
                {
                    let wr = world_rect(built, *rect, *transform);
                    (wr.x >= hit_rect.x - 1.0 && wr.max_x() <= hit_rect.max_x() + 1.0
                        && wr.y >= hit_rect.y - 1.0 && wr.max_y() <= hit_rect.max_y() + 1.0
                        && wr.width >= 20.0 && wr.height >= 20.0).then_some(wr)
                }
                _ => None,
            }).unwrap_or_else(|| panic!("missing painted paper quad/image in slot {slot} hit {hit_rect:?}"))
        };
        let slot_of = |snap: &layer_ui::UiSnapshot, target: &GalleryRef| {
            snap.gallery.items.iter().position(|item| {
                matches!(item, layer_ui::gallery::GalleryItem::Drawing(d) if &d.id == target)
            })
        };
        let assert_edges_match = |label: &str, hero: ctk_scene::Rect, paper: ctk_scene::Rect| {
            let tol = 3.0_f32;
            assert!(
                (hero.x - paper.x).abs() <= tol
                    && (hero.y - paper.y).abs() <= tol
                    && (hero.max_x() - paper.max_x()).abs() <= tol
                    && (hero.max_y() - paper.max_y()).abs() <= tol,
                "{label}: last hero {hero:?} edges must match settled paper {paper:?} within {tol}px",
            );
        };

        let (dir, roots) = temp_roots("item18c-date-reorder");
        let primary = dir.join("documents");
        std::fs::create_dir_all(&primary).unwrap();
        let backend = ControlledGalleryBackend::new(make_recovery_backend(&primary, &roots.fallback_gallery(), &roots.thumbnails(), true));
        let mut owner = OwnerFixture::with_gallery([1280, 800], roots.clone(), backend.clone());
        assert!(settle_until(&mut owner, |o| matches!(o.runtime().gallery.launch, Launch::Decided)));

        let mut refs = Vec::new();
        for name in ["Old", "Mid", "New"] {
            create_named_drawing(&mut owner, name, Some([1200, 900]));
            owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            assert!(settle_until(&mut owner, |o| o.session().engine().document().artwork.paint.iter().count() == 2));
            owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
            assert!(settle_until(&mut owner, |o| !o.session().state().document_file.modified && o.runtime().gallery.in_flight_writes.is_empty()));
            refs.push(owner.session().state().document_file.origin.gallery_ref().expect("saved ref"));
            owner.dispatch(UiAction::Invoke { command: CommandId::CloseDocument });
            assert!(settle_until(&mut owner, |o| o.runtime().gallery.state.screen == ScreenMode::Gallery));
            std::thread::sleep(Duration::from_millis(15));
        }
        let (old_ref, _mid_ref, new_ref) = (refs[0].clone(), refs[1].clone(), refs[2].clone());

        while owner.ui.try_recv().is_ok() {}
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenDrawing { target: old_ref.clone() } });
        assert!(settle_until(&mut owner, |o| {
            o.runtime().gallery.state.screen == ScreenMode::Canvas
                && o.session().state().document_file.origin.gallery_ref().as_ref() == Some(&old_ref)
        }));
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |o| o.session().engine().document().artwork.paint.iter().count() == 3));
        let mut latest_canvas = None;
        while let Ok(msg) = owner.ui.try_recv() {
            if let UiMsg::Snapshot(snap) = msg
                && snap.gallery.screen == ScreenMode::Canvas
                && snap.gallery.active_drawing.as_ref() == Some(&old_ref)
            {
                latest_canvas = Some(snap);
            }
        }
        let mut canvas = (*latest_canvas.expect("Old canvas snapshot")).clone();
        canvas.launch = layer_ui::LaunchView::SETTLED;
        assert_eq!(slot_of(&canvas, &old_ref), Some(2), "Old starts at slot 2 before dirty close");
        let paper_rgba = canvas.gallery.active_paper_color.unwrap_or(preview_paper);
        let mut host = layer_ui_app::WorkspaceHost::with_platform(layer_ui::Platform::Gtk);
        host.set_accessibility_active(true);
        let mut now_ns = 1_000_000_000u64;
        host.update_snapshot(Arc::new(canvas), now_ns);
        let _ = host.build_scene(vp, 1.0, Some(true), now_ns);

        backend.set_hold_writes(true);
        owner.dispatch(UiAction::Invoke { command: CommandId::CloseDocument });
        let mut first_close_slot = None;
        let mut released_mid_flight = false;
        let mut last_hero = None;
        let mut settled = None;
        let close_deadline = std::time::Instant::now() + Duration::from_secs(20);
        while std::time::Instant::now() < close_deadline {
            now_ns += 16_000_000;
            owner.turn();
            while let Ok(msg) = owner.ui.try_recv() {
                match msg {
                    UiMsg::Snapshot(snap) => {
                        let mut snap = (*snap).clone();
                        snap.launch = layer_ui::LaunchView::SETTLED;
                        if snap.gallery.screen == ScreenMode::Gallery {
                            first_close_slot.get_or_insert_with(|| slot_of(&snap, &old_ref));
                            assert_eq!(
                                slot_of(&snap, &old_ref),
                                Some(0),
                                "dirty closed Old drawing must occupy slot 0 before and after save"
                            );
                        }
                        host.update_snapshot(Arc::new(snap), now_ns);
                    }
                    UiMsg::App(CapyUiEvent::TransitionHeroPending(p), _) => { host.set_transition_hero_pending(p, now_ns); }
                    UiMsg::App(CapyUiEvent::TransitionHeroPresented(p), _) => { host.set_transition_hero_presented(p); }
                    UiMsg::App(CapyUiEvent::TransitionHeroWhole(w), _) => { host.set_transition_hero_whole(w); }
                    _ => {}
                }
            }
            if !released_mid_flight && now_ns >= 1_160_000_000 {
                released_mid_flight = true;
                backend.set_hold_writes(false);
            }
            let built = host.build_scene(vp, 1.0, Some(true), now_ns);
            if host.is_gallery_settled() {
                settled = Some(built);
                break;
            }
            if let Some(h) = hero_rect_of(&built, paper_rgba) {
                last_hero = Some(h);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(first_close_slot, Some(Some(0)), "dirty closed Old drawing must move to slot 0 on first closing snapshot");
        assert!(settle_until(&mut owner, |o| o.runtime().gallery.in_flight_writes.is_empty()));
        let settled_built = settled.expect("dirty close must settle");
        assert_edges_match(
            "dirty older close to slot 0",
            last_hero.expect("last hero"),
            settled_paper_of(&settled_built, &host, 0),
        );

        let mut host2 = layer_ui_app::WorkspaceHost::with_platform(layer_ui::Platform::Gtk);
        host2.set_accessibility_active(true);
        let mut now2 = 2_000_000_000u64;
        while owner.ui.try_recv().is_ok() {}
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenDrawing { target: new_ref.clone() } });
        let mut new_canvas = None;
        let deadline2 = std::time::Instant::now() + Duration::from_secs(20);
        while std::time::Instant::now() < deadline2 {
            owner.turn();
            while let Ok(msg) = owner.ui.try_recv() {
                if let UiMsg::Snapshot(snap) = msg
                    && snap.gallery.screen == ScreenMode::Canvas
                    && snap.gallery.active_drawing.as_ref() == Some(&new_ref)
                {
                    new_canvas = Some(snap);
                }
            }
            if new_canvas.is_some() { break; }
            std::thread::sleep(Duration::from_millis(1));
        }
        let mut base_canvas = (*new_canvas.expect("New canvas snapshot")).clone();
        base_canvas.launch = layer_ui::LaunchView::SETTLED;
        let paper_rgba2 = base_canvas.gallery.active_paper_color.unwrap_or(preview_paper);
        host2.update_snapshot(Arc::new(base_canvas), now2);
        let _ = host2.build_scene(vp, 1.0, Some(true), now2);

        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        let mut first_gallery_snap = None;
        let mut reordered_sent = false;
        let mut last_hero2 = None;
        let mut settled2 = None;
        let deadline3 = std::time::Instant::now() + Duration::from_secs(20);
        while std::time::Instant::now() < deadline3 {
            now2 += 16_000_000;
            owner.turn();
            while let Ok(msg) = owner.ui.try_recv() {
                match msg {
                    UiMsg::Snapshot(snap) => {
                        let mut snap = (*snap).clone();
                        snap.launch = layer_ui::LaunchView::SETTLED;
                        if snap.gallery.screen == ScreenMode::Gallery && first_gallery_snap.is_none() {
                            first_gallery_snap = Some(snap.clone());
                        }
                        if !reordered_sent {
                            host2.update_snapshot(Arc::new(snap), now2);
                        }
                    }
                    UiMsg::App(CapyUiEvent::TransitionHeroPending(p), _) => { host2.set_transition_hero_pending(p, now2); }
                    UiMsg::App(CapyUiEvent::TransitionHeroPresented(p), _) => { host2.set_transition_hero_presented(p); }
                    UiMsg::App(CapyUiEvent::TransitionHeroWhole(w), _) => { host2.set_transition_hero_whole(w); }
                    _ => {}
                }
            }
            if !reordered_sent && now2 >= 2_380_000_000 && let Some(base_gallery) = &first_gallery_snap {
                reordered_sent = true;
                let mut reordered = base_gallery.clone();
                let gallery = Arc::make_mut(&mut reordered.gallery);
                let pos = gallery.items.iter().position(|item| {
                    matches!(item, layer_ui::gallery::GalleryItem::Drawing(d) if d.id == new_ref)
                }).expect("New item in gallery");
                assert_ne!(pos, 0, "New must start away from slot 0 before mid-flight reorder");
                let moved = gallery.items.remove(pos);
                gallery.items.insert(0, moved);
                host2.update_snapshot(Arc::new(reordered), now2);
            }
            let built = host2.build_scene(vp, 1.0, Some(true), now2);
            if host2.is_gallery_settled() {
                settled2 = Some(built);
                break;
            }
            if let Some(h) = hero_rect_of(&built, paper_rgba2) {
                last_hero2 = Some(h);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(reordered_sent, "late mid-flight reorder snapshot must be delivered before settle");
        let settled2_built = settled2.expect("mid-flight reordered close must settle cleanly");
        assert_edges_match(
            "late mid-flight reorder from slot 1 to slot 0",
            last_hero2.expect("last hero2"),
            settled_paper_of(&settled2_built, &host2, 0),
        );

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn zoomed_400_percent_leave_clears_stale_hero_and_keeps_viewport_frame_zero_bounds() {
        layer_ui_kit::CapyTheme::install_ui_font();
        let (dir, roots) = temp_roots("zoomed-leave-owner");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();
        let backend = make_recovery_backend(&primary, &fallback, &cache, true);

        let mut owner = OwnerFixture::with_gallery([1280, 800], roots, backend);
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));

        create_named_drawing(&mut owner, "Zoomed", None);
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().engine().document().artwork.paint.iter().count() == 2
        }));
        owner.dispatch(UiAction::Invoke { command: CommandId::ActualPixels });
        for _ in 0..4 {
            owner.dispatch(UiAction::Invoke { command: CommandId::ZoomIn });
        }
        assert!(settle_until(&mut owner, |owner| {
            (owner.session().state().camera.zoom - 4.0).abs() < 1e-2
        }));

        let mut last_snapshot = None;
        while let Ok(msg) = owner.ui.try_recv() {
            if let UiMsg::Snapshot(snap) = msg {
                last_snapshot = Some(snap);
            }
        }
        let canvas_snap = last_snapshot.expect("canvas snapshot before leaving");
        assert!((canvas_snap.camera.zoom - 4.0).abs() < 1e-2);

        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
        }));

        let mut cleared_presented = false;
        let mut cleared_whole = false;
        let mut emitted_live_crop = false;
        let mut gallery_snap = None;
        while let Ok(msg) = owner.ui.try_recv() {
            match msg {
                UiMsg::App(CapyUiEvent::TransitionHeroPresented(None), _) => {
                    cleared_presented = true;
                }
                UiMsg::App(CapyUiEvent::TransitionHeroWhole(None), _) => {
                    cleared_whole = true;
                }
                UiMsg::App(CapyUiEvent::GalleryLiveTexture { texture: Some(_), .. }, _) => {
                    emitted_live_crop = true;
                }
                UiMsg::Snapshot(snap) => {
                    gallery_snap = Some(snap);
                }
                _ => {}
            }
        }
        assert!(cleared_presented, "leaving without retained presented copy must clear stale presented hero");
        assert!(cleared_whole, "leaving without whole capture must clear stale whole hero");
        assert!(!emitted_live_crop, "leaving while zoomed must never assign a cropped texture to GalleryLiveTexture");

        let gallery_snap = gallery_snap.expect("gallery snapshot after leaving");
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);

        #[inline(never)]
        fn assert_frame_zero_bounds(
            canvas_snap: Arc<layer_ui::UiSnapshot>,
            gallery_snap: Arc<layer_ui::UiSnapshot>,
        ) {
            let mut canvas_snap = (*canvas_snap).clone();
            canvas_snap.launch = layer_ui::LaunchView::SETTLED;
            let mut gallery_snap = (*gallery_snap).clone();
            gallery_snap.launch = layer_ui::LaunchView::SETTLED;
            let mut host = Box::new(layer_ui_app::WorkspaceHost::with_platform(layer_ui::Platform::Gtk));
            host.update_snapshot(Arc::new(canvas_snap), 0);
            let _ = host.build_scene([1280.0, 800.0], 1.0, Some(true), 1_000_000_000);
            host.set_transition_hero_presented(None);
            host.set_transition_hero_whole(None);

            let paper = gallery_snap.gallery.active_paper_color.expect("active drawing paper colour");
            let expected_extent = ctk_scene::Rect::from_size([1280.0, 800.0]);

            let close_start = 2_000_000_000u64;
            host.update_snapshot(Arc::new(gallery_snap), close_start);
            let frame0 = host.build_scene([1280.0, 800.0], 1.0, Some(true), close_start);
            let hero_bg = frame0
                .scene
                .display_list
                .commands
                .iter()
                .filter_map(|cmd| match cmd {
                    ctk_scene::DrawCmd::QuadSdf { rect, fill, .. } if *fill == paper => Some(*rect),
                    _ => None,
                })
                .max_by(|a, b| (a.width * a.height).total_cmp(&(b.width * b.height)))
                .expect("frame 0 hero card rect");
            assert!(
                (hero_bg.x - expected_extent.x).abs() < 1.0
                    && (hero_bg.y - expected_extent.y).abs() < 1.0
                    && (hero_bg.width - expected_extent.width).abs() < 1.0
                    && (hero_bg.height - expected_extent.height).abs() < 1.0,
                "frame 0 hero at 400% zoom must cover the picture's visible window extent {expected_extent:?}, got {hero_bg:?}"
            );
        }
        assert_frame_zero_bounds(canvas_snap, gallery_snap);
    }

    #[test]
    fn launching_into_gallery_before_startup_finishes_still_completes_launch_cover() {
        let (dir, roots) = temp_roots("gallery-launch-cover");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();
        let backend = make_recovery_backend(&primary, &fallback, &cache, true);
        let seed_doc = layer_core::Document::new(
            PortableId::random(),
            400,
            300,
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        let capture = layer_core::Editor::new(seed_doc).capture(1, Default::default()).unwrap();
        let prepared = PreparedPackage::prepare(&capture, None, &AtomicBool::new(false)).unwrap();
        let target = pollster::block_on(backend.create_unique_entry(&FolderId::primary(), None, "Existing")).unwrap();
        pollster::block_on(backend.write_package(
            &target,
            None,
            "Browser",
            Box::new(move |mut w| prepared.write(&mut w, &AtomicBool::new(false))),
        )).unwrap();

        let mut owner = OwnerFixture::with_gallery([390, 844], roots, backend);
        assert!(
            settle_until(&mut owner, |owner| {
                matches!(owner.runtime().gallery.launch, Launch::Decided)
                    && owner.runtime().gallery.state.screen == ScreenMode::Gallery
                    && owner.runtime().gallery.canvas_idle
            }),
            "decided={} screen={:?} canvas_idle={} drawings={} replaceable={} modified={}",
            matches!(owner.runtime().gallery.launch, Launch::Decided),
            owner.runtime().gallery.state.screen,
            owner.runtime().gallery.canvas_idle,
            owner.runtime().gallery.state.drawings.len(),
            owner.runtime().drawing_tabs.startup_replaceable,
            owner.session().state().document_file.modified,
        );
        assert!(!owner.runtime().snapshot.launch.finished);
        assert!(!owner.runtime().is_canvas_idle());

        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.deliver();
        assert_eq!(owner.frame_demand(), ctk_runtime::model::Demand::Work);
        owner.turn();
        assert!(owner.worker.complete_launch_frame());
        owner.settle(16);

        assert!(owner.runtime().snapshot.launch.finished);
        assert!(!owner.runtime().snapshot.launch.visible);
        assert_eq!(owner.runtime().snapshot.gallery.screen, ScreenMode::Gallery);
        assert!(owner.runtime().is_canvas_idle());
        assert_eq!(owner.frame_demand(), ctk_runtime::model::Demand::Wait);

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn canvas_ready_waits_until_the_whole_drawing_is_presented() {
        let (dir, roots) = temp_roots("canvas-ready-presented");
        let _ = layer_core::temp_files::set_directory(roots.temp.clone());
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();
        let backend = make_recovery_backend(&primary, &fallback, &cache, true);
        let seed_doc = layer_core::Document::new(
            PortableId::random(),
            400,
            300,
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        let capture = layer_core::Editor::new(seed_doc).capture(1, Default::default()).unwrap();
        let prepared = PreparedPackage::prepare(&capture, None, &AtomicBool::new(false)).unwrap();
        let target = pollster::block_on(backend.create_unique_entry(&FolderId::primary(), None, "Existing")).unwrap();
        pollster::block_on(backend.write_package(
            &target,
            None,
            "Android",
            Box::new(move |mut w| prepared.write(&mut w, &AtomicBool::new(false))),
        ))
        .unwrap();

        let mut owner = OwnerFixture::with_gallery([800, 600], roots, backend);
        let glass = |owner: &mut OwnerFixture| -> Vec<bool> {
            owner.turn();
            owner.ui_messages().iter().filter_map(|msg| match msg { UiMsg::App(CapyUiEvent::GlassReady(ready), _) => Some(*ready), _ => None }).collect()
        };
        assert_eq!(glass(&mut owner), [false], "panels wait while their glass compiles");
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        assert_eq!(glass(&mut owner), [true]);
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
                && owner.runtime().gallery.state.screen == ScreenMode::Gallery
        }));
        reveal_launch(&mut owner);
        owner.settle(16);
        let _ = owner.ui_messages();

        owner.set_hold_presented(true);
        owner.set_hold_whole(true);
        owner.dispatch(UiAction::Gallery {
            action: layer_ui::gallery::GalleryAction::OpenDrawing { target: target.clone() },
        });
        assert!(
            settle_until(&mut owner, |owner| {
                owner.runtime().gallery.state.screen == ScreenMode::Canvas
                    && owner.runtime().awaiting_document_frame.is_some()
            }),
            "screen={:?} awaiting={:?} configured={} drawings={} host_error={:?}",
            owner.runtime().gallery.state.screen,
            owner.runtime().awaiting_document_frame,
            owner.runtime().configured_geometry,
            owner.runtime().gallery.state.drawings.len(),
            owner.session().state().host_error,
        );
        for _ in 0..8 {
            owner.turn();
        }
        let before = owner.ui_messages();
        assert!(
            !before.iter().any(|msg| matches!(msg, UiMsg::App(CapyUiEvent::CanvasReady, _))),
            "CanvasReady must wait while drawing_presented is false"
        );
        assert!(owner.runtime().awaiting_document_frame.is_some());

        owner.set_hold_presented(false);
        for _ in 0..4 {
            owner.turn();
        }
        assert!(owner.runtime().awaiting_document_frame.is_none());
        assert!(
            !owner.ui_messages().iter().any(|msg| matches!(msg, UiMsg::App(CapyUiEvent::CanvasReady, _))),
            "CanvasReady must wait while visible tiles are still rendering"
        );

        owner.set_hold_whole(false);
        for _ in 0..4 {
            owner.turn();
        }
        assert!(
            owner.ui_messages().iter().any(|msg| matches!(msg, UiMsg::App(CapyUiEvent::CanvasReady, _))),
            "CanvasReady must fire once every visible tile is presented"
        );

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_drawing_opened_from_the_gallery_lands_on_the_opening_view_the_gallery_published() {
        type Latest = Option<Arc<layer_ui::UiSnapshot>>;
        fn pump(owner: &mut OwnerFixture, latest: &mut Latest, done: impl Fn(&OwnerFixture, &layer_ui::UiSnapshot) -> bool) {
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            loop {
                owner.turn();
                for msg in owner.ui_messages() {
                    if let UiMsg::Snapshot(snap) = msg { *latest = Some(snap); }
                }
                if latest.as_deref().is_some_and(|snap| done(owner, snap) && *snap.camera == owner.session().state().camera) { return; }
                assert!(std::time::Instant::now() < deadline, "the owner never settled; the published camera is {:?}, the session's {:?}",
                    latest.as_ref().map(|snap| snap.camera.clone()), owner.session().state().camera);
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        fn switch_workspace(owner: &mut OwnerFixture, latest: &mut Latest, id: &str) {
            let (tx, rx) = std::sync::mpsc::channel();
            owner.send(OwnerMsg::SwitchWorkspace(id.into(), tx));
            let switched = std::cell::Cell::new(false);
            pump(owner, latest, |_, _| {
                switched.set(switched.get() || rx.try_recv().is_ok_and(|reply| reply.is_ok()));
                switched.get()
            });
        }
        fn show_gallery(owner: &mut OwnerFixture, latest: &mut Latest) {
            owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
            pump(owner, latest, |_, snap| snap.gallery.screen == ScreenMode::Gallery);
        }
        fn open(owner: &mut OwnerFixture, latest: &mut Latest, name: &str, size: [u32; 2]) -> layer_ui::Fit {
            let gallery = latest.clone().unwrap();
            assert_eq!(gallery.gallery.screen, ScreenMode::Gallery);
            let target = owner.runtime().gallery.state.drawings.iter().find(|d| d.name == name).unwrap().id.clone();
            let fit = gallery.layout_input.canvas_fit([1280.0, 800.0]);
            let predicted = gallery.camera.opening(size, fit);
            owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenDrawing { target: target.clone() } });
            pump(owner, latest, |_, snap| snap.gallery.screen == ScreenMode::Canvas
                && snap.gallery.active_drawing.as_ref() == Some(&target) && snap.gallery.active_canvas_size == Some(size));
            let landed = latest.as_ref().unwrap().camera.clone();
            let [p, l] = [&predicted, &*landed].map(|camera| camera.document_to_surface());
            assert!(p.iter().zip(l).all(|(p, l)| (p - l).abs() <= 1.0e-3 * p.abs().max(1.0)),
                "{name}: the gallery flew to {predicted:?} but the drawing opened at {landed:?}");
            fit
        }
        let (dir, roots) = temp_roots("opening-view");
        let _ = layer_core::temp_files::set_directory(roots.temp.clone());
        let primary = dir.join("documents");
        std::fs::create_dir_all(&primary).unwrap();
        let drawings = [("Wide", [1920, 1080]), ("Tall", [1536, 2048]), ("Square", [1200, 1200])];
        for (name, size) in drawings {
            write_capy(&primary.join(format!("{name}.capy")), size, true);
        }
        let backend = make_recovery_backend(&primary, &roots.fallback_gallery(), &roots.thumbnails(), true);
        let mut owner = OwnerFixture::with_gallery([1280, 800], roots, backend);
        let mut latest = None;
        owner.report_launch_presented();
        pump(&mut owner, &mut latest, |owner, snap| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
                && snap.gallery.screen == ScreenMode::Gallery
                && drawings.iter().all(|(name, _)| owner.runtime().gallery.state.drawings.iter().any(|d| d.name == *name))
        });
        let launch = latest.clone().unwrap();
        assert_eq!(launch.camera.viewport, [1280, 800], "a fresh launch publishes the window's camera behind the gallery");
        assert!(launch.camera.work_area[2] > 0.0 && launch.camera.work_area[3] > 0.0, "{:?}", launch.camera);

        let mut fits = vec![open(&mut owner, &mut latest, "Wide", [1920, 1080])];
        switch_workspace(&mut owner, &mut latest, "painter");
        for command in [CommandId::ZoomIn, CommandId::ZoomIn, CommandId::RotateRight, CommandId::FlipHorizontal] {
            owner.dispatch(UiAction::Invoke { command });
        }
        pump(&mut owner, &mut latest, |_, snap| snap.camera.rotation != 0.0 && snap.camera.flipped[0]);
        show_gallery(&mut owner, &mut latest);
        assert!(latest.as_ref().unwrap().camera.rotation != 0.0, "the gallery keeps the open drawing's turned view behind it");
        fits.push(open(&mut owner, &mut latest, "Tall", [1536, 2048]));
        show_gallery(&mut owner, &mut latest);
        switch_workspace(&mut owner, &mut latest, "photo");
        fits.push(open(&mut owner, &mut latest, "Square", [1200, 1200]));
        assert_eq!(fits, [layer_ui::Fit::WorkArea, layer_ui::Fit::Screen, layer_ui::Fit::WorkArea]);
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn owner_fixture_and_gallery_lifecycle_fit_in_one_mib_stack() {
        std::thread::Builder::new()
            .name("owner-stack-budget".into())
            .stack_size(1024 * 1024)
            .spawn(|| {
                let (dir, roots) = temp_roots("stack-budget");
                let mut owner = OwnerFixture::with_storage_detached([1200, 800], Some(roots));
                assert!(settle_until(&mut owner, |owner| {
                    matches!(owner.runtime().gallery.launch, Launch::Decided)
                }));
                create_named_drawing(&mut owner, "First", None);
                owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
                assert!(settle_until(&mut owner, |owner| {
                    owner.session().state().document_file.modified
                }));
                owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
                assert!(settle_until(&mut owner, |owner| {
                    owner.runtime().gallery.state.screen == ScreenMode::Gallery
                        && owner.runtime().gallery.in_flight_writes.is_empty()
                        && owner.runtime().gallery.state.drawings.len() == 1
                }));
                create_named_drawing(&mut owner, "Second", Some([512, 512]));
                owner.dispatch(UiAction::Invoke { command: CommandId::CloseDocument });
                assert!(settle_until(&mut owner, |owner| {
                    owner.runtime().drawing_tabs.order().len() == 1
                }));
                drop(owner);
                let _ = std::fs::remove_dir_all(&dir);
            })
            .unwrap()
            .join()
            .unwrap();
    }

    fn reveal_launch(owner: &mut OwnerFixture) {
        owner.report_launch_presented();
        assert!(settle_until(owner, |owner| owner.runtime().snapshot.launch.finished));
    }

    fn revealed_snapshots(owner: &OwnerFixture) -> Vec<Arc<layer_ui::UiSnapshot>> {
        owner
            .ui_messages()
            .into_iter()
            .filter_map(|message| match message {
                UiMsg::Snapshot(snapshot) if snapshot.launch.finished => Some(snapshot),
                _ => None,
            })
            .collect()
    }

    fn active_tab_title(snapshot: &layer_ui::UiSnapshot) -> Option<&str> {
        snapshot.document.tabs.iter().find(|tab| tab.active).map(|tab| tab.title.as_str())
    }

    fn launch_with_recovery(roots: &layer_host::StorageRoots, primary: &std::path::Path, hold_listing: bool) -> OwnerFixture {
        let held: &[&str] = if hold_listing { &["capy-gallery"] } else { &[] };
        let mut owner = OwnerFixture::with_gallery_holding(
            [1200, 800],
            roots.clone(),
            make_recovery_backend(primary, &roots.fallback_gallery(), &roots.thumbnails(), true),
            held,
        );
        assert!(settle_until(&mut owner, |owner| owner.runtime().recovery.as_ref().is_some_and(|r| r.is_idle())));
        owner
    }

    #[test]
    fn fresh_install_reveals_the_gallery_before_its_first_listing() {
        let (dir, roots) = temp_roots("launch-fresh-gallery");
        let primary = dir.join("documents");
        std::fs::create_dir_all(&primary).unwrap();
        let mut owner = launch_with_recovery(&roots, &primary, true);
        reveal_launch(&mut owner);
        let revealed = revealed_snapshots(&owner);
        assert!(!revealed.is_empty());
        assert!(revealed.iter().all(|snapshot| snapshot.gallery.screen == ScreenMode::Gallery));
        assert!(!owner.runtime().gallery.state.listed);
        assert!(owner.runtime().is_canvas_idle());
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn launch_reveals_the_last_gallery_folder_first_and_falls_back_to_the_root_without_writing() {
        let (dir, roots) = temp_roots("launch-last-gallery-folder");
        let primary = dir.join("documents");
        std::fs::create_dir_all(&primary).unwrap();
        let backend = make_recovery_backend(&primary, &roots.fallback_gallery(), &roots.thumbnails(), true);
        let seed_doc = layer_core::Document::new(
            PortableId::random(),
            400,
            300,
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        let capture = layer_core::Editor::new(seed_doc).capture(1, Default::default()).unwrap();
        let prepared = PreparedPackage::prepare(&capture, None, &AtomicBool::new(false)).unwrap();
        let target = pollster::block_on(backend.create_unique_entry(&FolderId::primary(), Some("Studies"), "Fern")).unwrap();
        pollster::block_on(backend.write_package(
            &target,
            None,
            "Browser",
            Box::new(move |mut w| prepared.write(&mut w, &AtomicBool::new(false))),
        ))
        .unwrap();
        std::fs::create_dir_all(roots.settings().parent().unwrap()).unwrap();
        let studies = GalleryRoute::Stack { name: "Studies".into() };

        for (stack, listed_route) in [("Studies", studies.clone()), ("Gone", GalleryRoute::Root)] {
            let saved = format!(r#"{{"last_view":{{"screen":"gallery","route":{{"kind":"stack","name":"{stack}"}}}}}}"#);
            std::fs::write(roots.settings(), &saved).unwrap();
            let mut owner = launch_with_recovery(&roots, &primary, true);
            reveal_launch(&mut owner);
            let revealed = revealed_snapshots(&owner);
            assert_eq!(
                revealed.first().map(|snapshot| (snapshot.gallery.screen, snapshot.gallery.route.clone())),
                Some((ScreenMode::Gallery, GalleryRoute::Stack { name: stack.into() }))
            );
            assert!(revealed.iter().all(|snapshot| snapshot.gallery.screen == ScreenMode::Gallery));

            owner.hold_lane("capy-gallery", false);
            assert!(settle_until(&mut owner, |owner| {
                owner.runtime().gallery.state.listed && !owner.runtime().gallery.listing_in_flight
            }));
            owner.settle(64);
            assert!(revealed_snapshots(&owner).iter().all(|snapshot| snapshot.gallery.screen == ScreenMode::Gallery));
            assert_eq!(owner.runtime().gallery.state.screen, ScreenMode::Gallery);
            assert_eq!(owner.runtime().gallery.state.route, listed_route);
            assert_eq!(std::fs::read_to_string(roots.settings()).unwrap(), saved, "opening the last view never writes it");
            drop(owner);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn drive_launch(owner: &mut OwnerFixture, turns: usize) {
        owner.report_launch_presented();
        for _ in 0..turns {
            owner.turn();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn canvas_launch_keeps_the_cover_until_recovery_restores_the_painters_drawing() {
        let (dir, roots) = temp_roots("launch-last-drawing");
        let primary = dir.join("documents");
        std::fs::create_dir_all(&primary).unwrap();
        {
            let mut first = launch_with_recovery(&roots, &primary, false);
            create_named_drawing(&mut first, "Other", None);
            create_named_drawing(&mut first, "Fern", None);
            first.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            assert!(settle_until(&mut first, |owner| {
                owner.session().engine().document().artwork.paint.iter().count() == 2
            }));
            assert_eq!(first.session().state().settings.last_view, LastView::Canvas);
            wait_recovery_current(&mut first, &roots, 2);
            first.send(OwnerMsg::RequestClose);
            assert!(settle_until(&mut first, |owner| owner.runtime().close_state == WindowCloseState::Closed));
        }

        let mut owner = OwnerFixture::with_gallery_holding(
            [1200, 800],
            roots.clone(),
            make_recovery_backend(&primary, &roots.fallback_gallery(), &roots.thumbnails(), true),
            &["capy-recovery"],
        );
        drive_launch(&mut owner, 200);
        assert!(revealed_snapshots(&owner).is_empty(), "the cover stays up while the painter's drawing is being restored");
        owner.hold_lane("capy-recovery", false);
        reveal_launch(&mut owner);
        let revealed = revealed_snapshots(&owner);
        let first = revealed.first().expect("a revealed snapshot");
        assert_eq!(first.gallery.screen, ScreenMode::Canvas);
        assert!(
            revealed.iter().all(|snapshot| active_tab_title(snapshot).is_some_and(|title| title.starts_with("Fern"))),
            "{:?}",
            revealed.iter().map(|snapshot| active_tab_title(snapshot)).collect::<Vec<_>>()
        );
        assert!(revealed.iter().all(|snapshot| snapshot.gallery.screen == ScreenMode::Canvas));
        assert_eq!(owner.session().engine().document().artwork.paint.iter().count(), 2);
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn canvas_launch_with_no_drawing_to_restore_reveals_the_gallery_root() {
        let (dir, roots) = temp_roots("launch-canvas-nothing");
        let primary = dir.join("documents");
        std::fs::create_dir_all(&primary).unwrap();
        std::fs::create_dir_all(roots.settings().parent().unwrap()).unwrap();
        let saved = r#"{"last_view":{"screen":"canvas"}}"#;
        std::fs::write(roots.settings(), saved).unwrap();
        let mut owner = launch_with_recovery(&roots, &primary, false);
        reveal_launch(&mut owner);
        let revealed = revealed_snapshots(&owner);
        assert!(!revealed.is_empty());
        assert!(
            revealed.iter().all(|snapshot| (snapshot.gallery.screen, &snapshot.gallery.route) == (ScreenMode::Gallery, &GalleryRoute::Root)),
            "{:?}",
            revealed.iter().map(|snapshot| snapshot.gallery.screen).collect::<Vec<_>>()
        );
        assert!(owner.runtime().is_canvas_idle());
        assert_eq!(std::fs::read_to_string(roots.settings()).unwrap(), saved, "falling back to the gallery never writes the last view");
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recovered_unsaved_work_left_from_the_gallery_reveals_the_gallery_with_its_tab_open() {
        let (dir, roots) = temp_roots("launch-recovered-gallery");
        let primary = dir.join("documents");
        std::fs::create_dir_all(&primary).unwrap();
        {
            let backend = ControlledGalleryBackend::new(make_recovery_backend(&primary, &roots.fallback_gallery(), &roots.thumbnails(), true));
            let mut crashed = OwnerFixture::with_gallery([1200, 800], roots.clone(), backend.clone());
            create_named_drawing(&mut crashed, "ActiveDraft", None);
            crashed.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            assert!(settle_until(&mut crashed, |owner| {
                owner.session().engine().document().artwork.paint.iter().count() == 2
                    && owner.session().state().document_file.modified
            }));
            backend.fail_write_number(backend.writes_started() + 1, "The disk is full");
            crashed.dispatch(UiAction::Invoke { command: CommandId::Gallery });
            assert!(settle_until(&mut crashed, |owner| {
                owner.runtime().gallery.state.screen == ScreenMode::Gallery
                    && backend.writes_finished() > 0
                    && std::fs::read_to_string(roots.settings())
                        .is_ok_and(|saved| layer_ui::Settings::restore(&saved).last_view.is_default())
            }));
            wait_recovery_current(&mut crashed, &roots, 1);
            assert!(crashed.session().state().document_file.modified);
        }

        let mut owner = launch_with_recovery(&roots, &primary, false);
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.listed));
        reveal_launch(&mut owner);
        let revealed = revealed_snapshots(&owner);
        assert!(!revealed.is_empty());
        assert!(revealed.iter().all(|snapshot| snapshot.gallery.screen == ScreenMode::Gallery));
        assert!(owner.session().state().document_file.modified);
        assert_eq!(owner.session().engine().document().artwork.paint.iter().count(), 2);
        assert!(owner.runtime().gallery.can_return_to_canvas(owner.runtime().drawing_tabs.order().len()));
        let view = &owner.runtime().snapshot.gallery;
        assert!(
            view.items.iter().any(|item| matches!(item, GalleryItem::Drawing(d) if d.name == "ActiveDraft" && d.open_tab.is_some())),
            "{:?}",
            view.items
        );
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quitting_while_a_drawing_closes_to_the_gallery_relaunches_to_the_gallery_with_the_saved_drawing() {
        let (dir, roots) = temp_roots("close-then-quit");
        let primary = dir.join("documents");
        std::fs::create_dir_all(&primary).unwrap();
        {
            let mut owner = launch_with_recovery(&roots, &primary, false);
            create_named_drawing(&mut owner, "Alpha", None);
            owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
            assert!(settle_until(&mut owner, |owner| {
                owner.session().engine().document().artwork.paint.iter().count() == 2
                    && !owner.session().state().document_file.modified
                    && owner.runtime().gallery.in_flight_writes.is_empty()
            }));
            wait_recovery_current(&mut owner, &roots, 1);
            owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            assert!(settle_until(&mut owner, |owner| owner.session().engine().document().artwork.paint.iter().count() == 4));
            owner.dispatch(UiAction::Invoke { command: CommandId::CloseDocument });
            owner.send(OwnerMsg::WindowCloseRequested);
            assert!(settle_until(&mut owner, |owner| owner.runtime().close_state == WindowCloseState::Closed));
        }
        assert_eq!(capy_layer_count(&primary.join("Alpha.capy")), 4);

        let mut owner = launch_with_recovery(&roots, &primary, false);
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.listed));
        reveal_launch(&mut owner);
        let reopened: Vec<String> = owner.runtime().drawing_tabs.order().iter()
            .filter_map(|&id| owner.runtime().drawing_tabs.session_for(owner.session(), id))
            .filter(|session| matches!(session.state().document_file.origin, DocumentOrigin::Gallery { .. }))
            .map(|session| session.state().document_file.title().to_owned())
            .collect();
        assert_eq!((owner.runtime().gallery.state.screen, reopened), (ScreenMode::Gallery, Vec::<String>::new()));
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn open_gallery_tabs(owner: &OwnerFixture) -> Vec<(String, bool)> {
        let selected = owner.runtime().drawing_tabs.selected();
        owner.runtime().drawing_tabs.order().iter()
            .filter_map(|&id| Some((id, owner.runtime().drawing_tabs.session_for(owner.session(), id)?)))
            .filter(|(_, session)| matches!(session.state().document_file.origin, DocumentOrigin::Gallery { .. }))
            .map(|(id, session)| (session.state().document_file.title().to_owned(), id == selected))
            .collect()
    }

    fn close_tab_named(owner: &mut OwnerFixture, name: &str) {
        let id = *owner.runtime().drawing_tabs.order().iter()
            .find(|&&id| owner.runtime().drawing_tabs.session_for(owner.session(), id).is_some_and(|session| session.state().document_file.title() == name))
            .unwrap();
        owner.send(OwnerMsg::CloseDrawingTab(id.to_string()));
        assert!(settle_until(owner, |owner| {
            open_gallery_tabs(owner).iter().all(|(title, _)| title != name)
                && owner.runtime().gallery.in_flight_writes.is_empty()
                && owner.runtime().recovery.as_ref().is_some_and(|recovery| recovery.is_idle())
        }));
    }

    fn relaunch_and_quit(roots: &layer_host::StorageRoots, primary: &std::path::Path, tabs: &[(&str, bool)], between: impl FnOnce(&mut OwnerFixture)) {
        let mut owner = launch_with_recovery(roots, primary, false);
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
                && owner.runtime().gallery.state.listed
                && owner.runtime().recovery.as_ref().is_some_and(|recovery| recovery.is_idle())
        }));
        reveal_launch(&mut owner);
        let tabs: Vec<_> = tabs.iter().map(|&(title, active)| (title.to_owned(), active)).collect();
        assert_eq!(open_gallery_tabs(&owner), tabs, "the tabs left open reopen in their order with the same one active, and closed ones stay closed");
        between(&mut owner);
        owner.send(OwnerMsg::WindowCloseRequested);
        assert!(settle_until(&mut owner, |owner| owner.runtime().close_state == WindowCloseState::Closed));
    }

    #[test]
    fn tabs_closed_after_a_restart_stay_closed_after_the_next_restart() {
        let (dir, roots) = temp_roots("closed-restored-tabs");
        let primary = dir.join("documents");
        std::fs::create_dir_all(&primary).unwrap();
        relaunch_and_quit(&roots, &primary, &[], |owner| {
            for name in ["Alpha", "Beta", "Gamma"] {
                create_named_drawing(owner, name, None);
                owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
                assert!(settle_until(owner, |owner| {
                    !owner.session().state().document_file.modified && owner.runtime().gallery.in_flight_writes.is_empty()
                }));
            }
            wait_recovery_current(owner, &roots, 3);
        });
        relaunch_and_quit(&roots, &primary, &[("Alpha", false), ("Beta", false), ("Gamma", true)], |owner| {
            close_tab_named(owner, "Alpha");
            owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
            assert!(settle_until(owner, |owner| {
                owner.session().state().document_file.title() == "Beta"
                    && !owner.session().state().document_file.modified
                    && owner.runtime().gallery.in_flight_writes.is_empty()
            }));
            close_tab_named(owner, "Beta");
        });
        relaunch_and_quit(&roots, &primary, &[("Gamma", true)], |owner| {
            owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
            assert!(settle_until(owner, |owner| owner.runtime().gallery.state.screen == ScreenMode::Gallery));
            close_tab_named(owner, "Gamma");
        });
        let owner = launch_with_recovery(&roots, &primary, false);
        assert_eq!(
            (owner.runtime().gallery.state.screen, open_gallery_tabs(&owner)),
            (ScreenMode::Gallery, Vec::new()),
            "closing every tab relaunches to the gallery"
        );
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn drawings_saved_to_the_gallery_reopen_after_unclean_stops_under_their_gallery_names() {
        let (dir, roots) = temp_roots("saved-tabs-unclean-stop");
        let primary = dir.join("documents");
        std::fs::create_dir_all(&primary).unwrap();
        let launch = |roots: &layer_host::StorageRoots| {
            let mut owner = launch_with_recovery(roots, &primary, false);
            assert!(settle_until(&mut owner, |owner| {
                matches!(owner.runtime().gallery.launch, Launch::Decided) && owner.runtime().gallery.state.listed
            }));
            owner
        };
        {
            let mut stopped = launch(&roots);
            for drawings in 1..=2 {
                stopped.dispatch(UiAction::Gallery { action: GalleryAction::CreateQuick { preset: None } });
                assert!(settle_until(&mut stopped, |owner| {
                    owner.runtime().gallery.state.screen == ScreenMode::Canvas
                        && owner.runtime().drawing_tabs.order().len() == drawings
                }));
                stopped.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
                assert!(settle_until(&mut stopped, |owner| owner.session().engine().document().artwork.paint.iter().count() == 2));
                stopped.dispatch(UiAction::Invoke { command: CommandId::Gallery });
                assert!(settle_until(&mut stopped, |owner| {
                    owner.runtime().gallery.state.screen == ScreenMode::Gallery
                        && owner.runtime().gallery.in_flight_writes.is_empty()
                        && owner.runtime().gallery.state.drawings.len() == drawings
                }));
            }
            wait_recovery_current(&mut stopped, &roots, 2);
            drop(stopped);
        }
        for _ in 0..3 {
            let mut reloaded = launch(&roots);
            wait_recovery_current(&mut reloaded, &roots, 2);
            drop(reloaded);
        }
        let mut owner = launch(&roots);
        let first = owner.runtime().gallery.state.drawings.iter().find(|d| d.name == "Untitled 1").unwrap().id.clone();
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenDrawing { target: first } });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.screen == ScreenMode::Canvas));
        let labels: Vec<(String, bool, bool)> = owner.runtime().drawing_tabs.order().iter().filter_map(|&id| {
            let file = &owner.runtime().drawing_tabs.session_for(owner.session(), id)?.state().document_file;
            Some((file.title().to_owned(), file.modified, file.recovered))
        }).collect();
        assert_eq!(labels, [("Untitled 1".to_owned(), false, false), ("Untitled 2".to_owned(), false, false)]);
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reopened_published_recovery_relaunches_to_the_clean_drawing_after_unclean_stop() {
        let (dir, roots) = temp_roots("published-recovery-relaunch");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();
        let launch = |roots: &layer_host::StorageRoots| {
            let mut owner = OwnerFixture::with_gallery(
                [1200, 800],
                roots.clone(),
                make_recovery_backend(&primary, &fallback, &cache, true),
            );
            assert!(settle_until(&mut owner, |owner| {
                matches!(owner.runtime().gallery.launch, Launch::Decided)
                    && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_idle())
            }));
            owner
        };

        {
            let mut crashed = launch(&roots);
            crashed.dispatch(UiAction::Gallery {
                action: GalleryAction::CreateQuick { preset: None },
            });
            assert!(settle_until(&mut crashed, |owner| {
                owner.runtime().gallery.state.screen == ScreenMode::Canvas
            }));
            crashed.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            assert!(settle_until(&mut crashed, |owner| {
                owner.session().engine().document().artwork.paint.iter().count() == 2
            }));
            wait_recovery_current(&mut crashed, &roots, 1);
            drop(crashed);
        }

        {
            let mut recovered = launch(&roots);
            assert_eq!(recovered.runtime().gallery.state.screen, ScreenMode::Canvas);
            assert!(recovered.session().state().document_file.recovered);
            recovered.dispatch(UiAction::Invoke { command: CommandId::Gallery });
            assert!(settle_until(&mut recovered, |owner| {
                owner.runtime().gallery.state.screen == ScreenMode::Gallery
                    && owner.runtime().gallery.in_flight_writes.is_empty()
                    && owner.runtime().gallery.state.drawings.len() == 1
            }));
            assert_eq!(capy_files_in(&primary).len(), 1);
            let target = recovered.runtime().gallery.state.drawings[0].id.clone();
            recovered.dispatch(UiAction::Gallery { action: GalleryAction::OpenDrawing { target } });
            assert!(settle_until(&mut recovered, |owner| {
                owner.runtime().gallery.state.screen == ScreenMode::Canvas
                    && !owner.session().state().document_file.modified
                    && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_idle())
                    && !owner.runtime().last_unsaved_work
            }));
            drop(recovered);
        }

        {
            let relaunched = launch(&roots);
            assert_eq!(
                relaunched.runtime().gallery.state.screen,
                ScreenMode::Canvas,
                "the painter left from the reopened drawing"
            );
            assert!(
                !relaunched.session().state().document_file.modified,
                "a published and reopened recovered drawing leaves nothing unsaved"
            );
            assert_eq!(capy_files_in(&primary).len(), 1);
            drop(relaunched);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quick_new_creates_without_dialog_in_viewed_folder_and_remembers_last_size() {
        let (dir, roots) = temp_roots("quick-new-gallery");
        let mut owner = OwnerFixture::with_storage_detached([1200, 800], Some(roots.clone()));
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));

        let expected_startup = layer_ui::NewDocumentSettings::default()
            .quick_new_setup(owner.screen())
            .extent();
        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::CreateQuick { preset: None },
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Canvas
                && owner.session().engine().document().composition().size == expected_startup
        }));
        assert!(owner.session().new_drawing_view().is_none(), "+ New must not open the dialog");

        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
                && owner.runtime().gallery.in_flight_writes.is_empty()
                && owner.runtime().gallery.state.drawings.len() == 1
        }));
        let first_ref = owner.runtime().gallery.state.drawings[0].id.clone();
        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::Stack {
                targets: vec![first_ref],
                into_stack: Some("Sketches".into()),
            },
        });
        assert!(settle_until(&mut owner, |owner| {
            owner
                .runtime()
                .gallery
                .state
                .drawings
                .iter()
                .any(|d| d.stack.as_deref() == Some("Sketches"))
        }));

        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::EnterStack { name: "Sketches".into() },
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.route == GalleryRoute::Stack { name: "Sketches".into() }
        }));

        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::CreateQuick {
                preset: Some(layer_ui::PresetKey::BuiltIn("square-post".into())),
            },
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Canvas
                && owner.session().engine().document().composition().size == [2160, 2160]
        }));
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().state().document_file.modified
        }));
        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        assert!(
            settle_until(&mut owner, |owner| {
                owner.runtime().gallery.state.screen == ScreenMode::Gallery
                    && owner.runtime().gallery.in_flight_writes.is_empty()
                    && owner
                        .runtime()
                        .gallery
                        .state
                        .drawings
                        .iter()
                        .filter(|d| d.stack.as_deref() == Some("Sketches"))
                        .count()
                        == 2
            }),
            "screen={:?} writes={} drawings={:?} host_error={:?}",
            owner.runtime().gallery.state.screen,
            owner.runtime().gallery.in_flight_writes.len(),
            owner.runtime().gallery.state.drawings,
            owner.host_error(),
        );

        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::CreateQuick { preset: None },
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Canvas
                && owner.session().engine().document().composition().size == [2160, 2160]
        }));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pending_psd_open_discards_untouched_close_saves_on_leave_and_manual_save_and_keeps_web_fallback() {
        use psd_format::{LayerSpec, PixelData, PsdBuilder, TaggedBlock};

        let make_psd = |path: &std::path::Path| {
            let mut builder = PsdBuilder::new(8, 8);
            let mut styled = LayerSpec::new(
                "Knockout",
                0,
                0,
                8,
                8,
                PixelData::Rgba8([200, 40, 40, 255].repeat(64)),
            );
            styled.extra_blocks.push(TaggedBlock::knockout(1));
            builder.push_layer(styled);
            builder.composite(PixelData::Rgba8([200, 40, 40, 255].repeat(64)));
            std::fs::write(path, builder.to_bytes().unwrap()).unwrap();
        };

        let (dir, roots) = temp_roots("pending-psd-open");
        let primary = dir.join("primary");
        let fallback = dir.join("fallback");
        let cache = dir.join("cache");
        let _ = std::fs::create_dir_all(&primary);
        let _ = std::fs::create_dir_all(&fallback);
        let _ = std::fs::create_dir_all(&cache);
        let psd_path = dir.join("Sketch.psd");
        make_psd(&psd_path);

        let backend = make_recovery_backend(&primary, &fallback, &cache, true);
        let mut owner = OwnerFixture::with_gallery([1280, 800], roots, backend.clone());
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));

        let open_psd = |owner: &mut OwnerFixture, path: &std::path::Path| {
            let (tx, rx) = std::sync::mpsc::channel();
            owner.send(OwnerMsg::OpenPath(path.to_path_buf(), tx));
            let received = std::cell::RefCell::new(None);
            assert!(settle_until(owner, |_| {
                if received.borrow().is_none()
                    && let Ok(res) = rx.try_recv()
                {
                    *received.borrow_mut() = Some(res);
                }
                received.borrow().is_some()
            }));
            received.into_inner().unwrap().expect("PSD open must succeed");
        };
        let capy_count = |folder: &std::path::Path| -> usize {
            std::fs::read_dir(folder)
                .unwrap()
                .flatten()
                .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("capy"))
                .count()
        };

        open_psd(&mut owner, &psd_path);
        assert!(owner.session().import_report_view().is_some());
        assert_eq!(owner.session().state().document_file.origin, DocumentOrigin::GalleryPending);
        assert_eq!(owner.session().state().document_file.unsaved_name.as_deref(), Some("Sketch"));
        assert_eq!(capy_count(&primary), 0, "opening a PSD untouched must not write to Drawings");

        owner.dispatch(UiAction::Invoke { command: CommandId::CloseDocument });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.canvas_idle));
        assert_eq!(capy_count(&primary), 0, "closing an untouched PSD must write nothing to Drawings");

        open_psd(&mut owner, &psd_path);
        assert!(owner.session().import_report_view().is_some());
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
                && !owner.runtime().gallery_has_pending_flush_writes()
                && capy_count(&primary) == 1
        }));

        let saved_capy = std::fs::read_dir(&primary)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().and_then(|s| s.to_str()) == Some("capy"))
            .expect("saved .capy after LeaveToGallery");
        let bytes: Arc<[u8]> = Arc::from(std::fs::read(&saved_capy).unwrap());
        let backing = layer_core::package::ImmutableBacking::new(Arc::new(bytes)).unwrap();
        let summary = layer_core::package::codec::read_summary(
            &backing,
            Default::default(),
            &AtomicBool::new(false),
        )
        .expect("read saved summary");
        let report_summary = summary.import_report.expect("saved .capy carries capy.import-report/1");
        assert_eq!(report_summary.source_name, "Sketch.psd");
        assert_eq!(report_summary.active_note_count, 1);

        open_psd(&mut owner, &psd_path);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        assert!(settle_until(&mut owner, |owner| {
            !owner.runtime().gallery_has_pending_flush_writes() && capy_count(&primary) == 2
        }));

        open_psd(&mut owner, &psd_path);
        let tabs_before_close = owner.runtime().drawing_tabs.order().len();
        let layer_id = owner.session().state().layers[0].id;
        let document_epoch = owner.session().state().document_file.epoch;
        owner.dispatch(UiAction::ImportReport {
            action: layer_ui::ImportReportAction::DismissLayerNote { layer: layer_id, document_epoch },
        });
        owner.deliver();
        owner.dispatch(UiAction::Invoke { command: CommandId::CloseDocument });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().drawing_tabs.order().len() < tabs_before_close
                && !owner.runtime().gallery_has_pending_flush_writes()
                && capy_count(&primary) == 3
        }));

        let mut web_owner = OwnerFixture::with_storage_detached([1280, 800], None);
        web_owner.deliver();
        assert!(!web_owner.runtime().gallery.is_enabled());
        open_psd(&mut web_owner, &psd_path);
        assert!(web_owner.session().import_report_view().is_some());
        assert_eq!(web_owner.session().state().document_file.origin, DocumentOrigin::External);
        assert!(web_owner.session().state().document_file.location.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn file_open_owner(label: &str, saves_download: bool) -> (PathBuf, ctk_headless::HeadlessServices, OwnerFixture) {
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let (dir, roots) = temp_roots(label);
        std::fs::create_dir_all(dir.join("documents")).unwrap();
        std::fs::write(dir.join("Orca.capy"), include_bytes!("../../../layer-core/tests/compat/1.0.15/app-preview.capy")).unwrap();
        let pixels: Vec<u8> = (0..40 * 20).flat_map(|i| [(i % 40 * 6) as u8, 120, 200, 255]).collect();
        std::fs::write(dir.join("Sunset.png"), Preview::from_rgba([40, 20], pixels.into()).unwrap().encoded().as_ref()).unwrap();
        let services = ctk_headless::HeadlessServices::default();
        services.set_capabilities(ctk_runtime::services::ServiceCapabilities { saves_download, ..Default::default() });
        let backend = make_recovery_backend(&dir.join("documents"), &roots.fallback_gallery(), &roots.thumbnails(), true);
        let mut owner = OwnerFixture::with_gallery_and_platform([1280, 800], roots, backend, Arc::new(services.clone()));
        assert!(settle_until(&mut owner, |owner| matches!(owner.runtime().gallery.launch, Launch::Decided)));
        (dir, services, owner)
    }

    fn open_with_file_open(owner: &mut OwnerFixture, services: &ctk_headless::HeadlessServices, path: &Path) {
        services.answer(FileChoice::Selected(vec![FileHandle::local(path)]));
        let replaced = owner.session().engine().document().owner;
        owner.dispatch(UiAction::Invoke { command: CommandId::OpenDocument });
        assert!(settle_until(owner, |owner| {
            owner.session().engine().document().owner != replaced && !owner.host_requests_busy() && owner.pending_requests() == 0
        }), "{} opens: {:?}", path.display(), owner.host_error());
    }

    #[test]
    fn file_open_turns_drawings_and_photos_into_drawings_where_saving_a_file_only_downloads() {
        let (dir, services, mut owner) = file_open_owner("open-saves-download", true);
        for (file, name) in [("Orca.capy", "Orca"), ("Sunset.png", "Sunset")] {
            open_with_file_open(&mut owner, &services, &dir.join(file));
            let opened = &owner.session().state().document_file;
            assert_eq!((&opened.origin, &opened.location, opened.title()), (&DocumentOrigin::GalleryPending, &None, name));
            assert_eq!(&*owner.session().command(CommandId::SaveDocumentAs).label, "Save a Copy…");
            let layers = owner.session().engine().document().artwork.occurrences.len() + 1;
            owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            assert!(settle_until(&mut owner, |owner| owner.session().engine().document().artwork.occurrences.len() == layers));
            owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
            assert!(settle_until(&mut owner, |owner| {
                let saved = &owner.session().state().document_file;
                matches!(saved.origin, DocumentOrigin::Gallery { .. }) && !saved.modified && !owner.runtime().gallery_has_pending_flush_writes()
            }), "{file} saves to Drawings: {:?}", owner.host_error());
            let reopened = crate::owner::requests::read_open(FileHandle::local(dir.join("documents").join(format!("{name}.capy"))),
                layer_host::photo_reader::local_layers, Default::default(), owner.session().localization(), &AtomicBool::new(false), false);
            let Ok(crate::owner::requests::Opened::Drawing(reopened)) = reopened else { panic!("{file} is saved in Drawings") };
            assert_eq!(reopened.project.artwork.occurrences.len(), layers);
        }
        assert!(services.chooser_requests().iter().all(|request| matches!(request.mode, FileChooserMode::Open { .. })), "Save downloads nothing");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_open_keeps_drawings_and_photos_outside_drawings_where_files_can_be_written_back() {
        let (dir, services, mut owner) = file_open_owner("open-writes-back", false);
        for (file, kept_location) in [("Orca.capy", true), ("Sunset.png", false)] {
            open_with_file_open(&mut owner, &services, &dir.join(file));
            let opened = &owner.session().state().document_file;
            assert_eq!((&opened.origin, opened.location.is_some()), (&DocumentOrigin::External, kept_location), "{file}");
            assert_eq!(&*owner.session().command(CommandId::SaveDocumentAs).label, "Save As…");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recovered_untouched_pending_psd_import_saves_on_leave_to_drawings() {
        let (dir, roots) = temp_roots("recover-pending-psd");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();

        let psd_path = dir.join("Poster.psd");
        let mut builder = psd_format::PsdBuilder::new(16, 16);
        builder.push_layer(psd_format::LayerSpec::new(
            "Background",
            0,
            0,
            16,
            16,
            psd_format::PixelData::Rgba8([200, 40, 40, 255].repeat(256)),
        ));
        let mut layer = psd_format::LayerSpec::new(
            "FX",
            0,
            0,
            16,
            16,
            psd_format::PixelData::Rgba8([40, 200, 40, 255].repeat(256)),
        );
        layer.extra_blocks.push(psd_format::TaggedBlock::knockout(1));
        builder.push_layer(layer);
        builder.composite(psd_format::PixelData::Rgba8([10, 200, 200, 255].repeat(256)));
        std::fs::write(&psd_path, builder.to_bytes().unwrap()).unwrap();

        {
            let mut run1 = OwnerFixture::with_gallery(
                [1200, 800],
                roots.clone(),
                make_recovery_backend(&primary, &fallback, &cache, true),
            );
            assert!(settle_until(&mut run1, |owner| {
                matches!(owner.runtime().gallery.launch, Launch::Decided)
                    && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_ready())
            }));
            let (tx, rx) = std::sync::mpsc::channel();
            run1.send(OwnerMsg::OpenPath(psd_path.clone(), tx));
            let received = std::cell::RefCell::new(None);
            assert!(settle_until(&mut run1, |_| {
                if received.borrow().is_none()
                    && let Ok(res) = rx.try_recv()
                {
                    *received.borrow_mut() = Some(res);
                }
                received.borrow().is_some()
            }));
            received.into_inner().unwrap().expect("PSD open must succeed");
            assert_eq!(run1.session().state().document_file.origin, DocumentOrigin::GalleryPending);
            assert!(run1.session().is_pending_import());
            assert!(capy_files_in(&primary).is_empty());
            wait_recovery_current(&mut run1, &roots, 1);
            assert!(capy_files_in(&primary).is_empty());
            drop(run1);
        }

        {
            let mut run2 = OwnerFixture::with_gallery(
                [1200, 800],
                roots.clone(),
                make_recovery_backend(&primary, &fallback, &cache, true),
            );
            assert!(settle_until(&mut run2, |owner| {
                matches!(owner.runtime().gallery.launch, Launch::Decided)
                    && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_idle())
                    && owner.session().is_pending_import()
            }));
            assert!(capy_files_in(&primary).is_empty());
            run2.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
            assert!(settle_until(&mut run2, |owner| {
                owner.runtime().gallery.state.screen == ScreenMode::Gallery
                    && !owner.runtime().gallery_has_pending_flush_writes()
                    && capy_files_in(&primary).len() == 1
            }));
            drop(run2);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn write_test_psd_with_changes(path: &std::path::Path) {
        let mut builder = psd_format::PsdBuilder::new(16, 16);
        builder.push_layer(psd_format::LayerSpec::new(
            "Background",
            0,
            0,
            16,
            16,
            psd_format::PixelData::Rgba8([210, 30, 30, 255].repeat(256)),
        ));
        let mut fx = psd_format::LayerSpec::new(
            "Knockout Layer",
            0,
            0,
            16,
            16,
            psd_format::PixelData::Rgba8([210, 30, 30, 255].repeat(256)),
        );
        fx.extra_blocks.push(psd_format::TaggedBlock::knockout(1));
        builder.push_layer(fx);
        builder.composite(psd_format::PixelData::Rgba8([0, 220, 230, 255].repeat(256)));
        std::fs::write(path, builder.to_bytes().unwrap()).unwrap();
    }

    fn write_test_clean_psb(path: &std::path::Path) {
        let mut builder = psd_format::PsdBuilder::new(16, 16).version(psd_format::Version::Psb);
        builder.push_layer(psd_format::LayerSpec::new(
            "Layer 1",
            0,
            0,
            16,
            16,
            psd_format::PixelData::Rgba8([30, 90, 220, 255].repeat(256)),
        ));
        builder.composite(psd_format::PixelData::Rgba8([30, 90, 220, 255].repeat(256)));
        std::fs::write(path, builder.to_bytes().unwrap()).unwrap();
    }

    fn write_test_untagged_cmyk_psd(path: &std::path::Path) {
        let mut builder = psd_format::PsdBuilder::new(8, 8).color_mode(psd_format::ColorMode::Cmyk);
        builder.push_layer(psd_format::LayerSpec::new(
            "CMYK Layer",
            0,
            0,
            8,
            8,
            psd_format::PixelData::Cmyka8([0, 200, 200, 0, 255].repeat(64)),
        ));
        builder.composite(psd_format::PixelData::Cmyka8([0, 200, 200, 0, 255].repeat(64)));
        std::fs::write(path, builder.to_bytes().unwrap()).unwrap();
    }

    #[test]
    fn web_thumbnail_workers_fit_the_view_and_keep_the_full_preview_for_later() {
        let preview = Preview::from_rgba([512, 256], [128, 56, 14, 255].repeat(512 * 256).into()).unwrap();
        for count in [1, 96, 97, 260, 512, 10_000] {
            let bound = thumb_bound(count);
            let input = std::io::Cursor::new(preview.encoded().as_ref());
            let loaded = worker_thumb(image_thumbnail_worker_job(input, bound).unwrap()).unwrap();
            let pixels = loaded.pixels;
            assert_eq!([pixels.width, pixels.height], [bound, bound / 2]);
            assert!(pixels.rgba.len() * count <= THUMB_TEXTURE_BYTES);
            assert_eq!(pixels.rgba.len(), (bound * bound * 2) as usize);
            assert_eq!(loaded.cache.unwrap().decode().unwrap().width, 512);
        }
        assert!(worker_thumb(vec![0; 8]).is_none());
    }

    fn photo_request(file: &GalleryImportable) -> GalleryThumb {
        GalleryThumb { id: file.id.clone(), modified_ms: file.modified_ms, bytes: file.bytes }
    }

    static HELD_DECODE: (Mutex<(bool, bool)>, std::sync::Condvar) = (Mutex::new((false, false)), std::sync::Condvar::new());

    fn held_decoder(
        input: &mut dyn layer_host::photo_reader::Input,
        limits: layer_color::photo::DecodeLimits,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<layer_color::photo::PhotoPreview, String> {
        let (state, changed) = &HELD_DECODE;
        let mut held = state.lock().unwrap();
        held.0 = true;
        changed.notify_all();
        while !held.1 {
            held = changed.wait(held).unwrap();
        }
        drop(held);
        layer_host::photo_reader::local_preview(input, limits, cancelled)
    }

    #[test]
    fn gallery_listing_completes_while_an_image_thumbnail_decode_is_held() {
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let (dir, roots) = temp_roots("held-image-thumbnail");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        std::fs::create_dir_all(&primary).unwrap();
        let pixels: Vec<u8> = (0..40 * 20).flat_map(|i| [(i % 40 * 6) as u8, 120, 200, 255]).collect();
        let png = Preview::from_rgba([40, 20], pixels.into()).unwrap().encoded().clone();
        std::fs::write(primary.join("Sky.png"), png.as_ref()).unwrap();

        let mut owner = OwnerFixture::with_gallery_and_preview_decoder(
            [1280, 800],
            roots.clone(),
            make_recovery_backend(&primary, &fallback, &roots.thumbnails(), true),
            held_decoder,
        );
        assert!(settle_until(&mut owner, |owner| matches!(owner.runtime().gallery.launch, Launch::Decided)));
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.importables.len() == 1));
        let sky = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("Sky.png").unwrap() };
        let key = layer_ui_app::gallery_thumb_key(&sky);
        owner.send(OwnerMsg::RequestGalleryThumbs(Arc::new([photo_request(&owner.runtime().gallery.state.importables[0])])));
        assert!(settle_until(&mut owner, |_| HELD_DECODE.0.lock().unwrap().0));

        std::fs::write(primary.join("Leaf.png"), png.as_ref()).unwrap();
        owner.send(OwnerMsg::GalleryWatched);
        let listed_while_held = settle_until(&mut owner, |owner| owner.runtime().gallery.state.importables.len() == 2);
        HELD_DECODE.0.lock().unwrap().1 = true;
        HELD_DECODE.1.notify_all();
        assert!(listed_while_held, "a held image decode must not block the gallery lane");
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.uploaded_thumbs.contains_key(&key)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_save_caches_the_preview_it_writes_and_never_a_stale_one() {
        let document = layer_core::Document::new(
            PortableId::random(),
            64,
            48,
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        let capture = layer_core::Editor::new(document).capture(1, Default::default()).unwrap();
        let context = capture.artwork.outputs.get(capture.artwork.default_output).unwrap().context.clone();
        let preview = Preview::from_rgba([4, 3], [30, 90, 150, 255].repeat(12).into()).unwrap();
        let captured = |checkpoint| CapturedPreview { checkpoint, context: context.clone(), preview: preview.clone() };
        let packaged = |preview| pollster::block_on(gallery_package_writer(&capture, preview, AtomicBool::new(false))).unwrap().1;
        assert_eq!(packaged(Some(captured(capture.checkpoint))), Some(ThumbImage::png(preview.encoded().clone())));
        let mut stale = capture.checkpoint;
        stale.artwork_generation += 1;
        assert_eq!(packaged(Some(captured(stale))), None);
        assert_eq!(packaged(None), None);
    }

    #[test]
    fn a_drawing_that_finishes_downloading_rereads_the_picture_and_size_an_older_version_lent_it() {
        let (dir, roots) = temp_roots("downloaded-reread");
        let primary = dir.join("documents");
        std::fs::create_dir_all(&primary).unwrap();
        let path = primary.join("Harbour.capy");
        write_capy(&path, [64, 48], true);
        let evicted = Arc::new(AtomicBool::new(false));
        let flag = evicted.clone();
        let backend = Arc::try_unwrap(make_recovery_backend(&primary, &roots.fallback_gallery(), &roots.thumbnails(), true)).ok().unwrap()
            .with_cloud_probe(Arc::new(move |_, _| if flag.load(Ordering::Acquire) { CloudState::Evicted } else { CloudState::Local }));
        let mut owner = OwnerFixture::with_gallery([1280, 800], roots.clone(), Arc::new(backend));
        assert!(settle_until(&mut owner, |owner| matches!(owner.runtime().gallery.launch, Launch::Decided)));
        let harbour = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("Harbour.capy").unwrap() };
        let listed = |owner: &OwnerFixture| owner.runtime().gallery.state.drawings.iter().find(|d| d.id == harbour).cloned();
        let shown_size = |owner: &mut OwnerFixture, request: bool| {
            owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
            owner.turn();
            assert!(settle_until(owner, |owner| !owner.runtime().gallery.listing_in_flight && listed(owner).is_some()));
            let drawing = listed(owner).unwrap();
            if request {
                owner.send(OwnerMsg::RequestGalleryThumbs(Arc::new([GalleryThumb { id: drawing.id, modified_ms: drawing.modified_ms, bytes: drawing.bytes }])));
                owner.turn();
            }
            assert!(settle_until(owner, |owner| owner.runtime().gallery.in_flight_thumbs.is_empty()));
            listed(owner).map(|drawing| (drawing.cloud, drawing.canvas_size))
        };
        assert_eq!(shown_size(&mut owner, true), Some((CloudState::Local, Some([64, 48]))));

        write_capy(&path, [32, 16], true);
        std::fs::File::options().write(true).open(&path).unwrap()
            .set_modified(std::time::SystemTime::now() + Duration::from_secs(5)).unwrap();
        evicted.store(true, Ordering::Release);
        assert_eq!(shown_size(&mut owner, true), Some((CloudState::Evicted, Some([64, 48]))));
        evicted.store(false, Ordering::Release);
        assert_eq!(shown_size(&mut owner, false), Some((CloudState::Local, Some([32, 16]))));
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_saved_drawing_lists_its_size_after_a_restart_without_being_read() {
        let (dir, roots) = temp_roots("saved-size-restart");
        let _ = layer_core::temp_files::set_directory(roots.temp.clone());
        let primary = dir.join("documents");
        std::fs::create_dir_all(&primary).unwrap();
        let backend = || make_recovery_backend(&primary, &roots.fallback_gallery(), &roots.thumbnails(), true);
        let mut owner = OwnerFixture::with_gallery([1200, 800], roots.clone(), backend());
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided) && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_ready())
        }));
        let saved = create_saved_drawing(&mut owner, "Beta");
        let size = owner.runtime().gallery.state.drawings.iter().find(|d| d.id == saved).and_then(|d| d.canvas_size);
        drop(owner);
        assert!(size.is_some());
        let relisted = pollster::block_on(backend().list(0)).unwrap();
        assert_eq!(relisted.entries.iter().find(|e| e.drawing.id == saved).and_then(|e| e.drawing.canvas_size), size);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_drawing_without_a_preview_is_read_once_until_it_changes() {
        let (dir, roots) = temp_roots("no-preview-thumbnail");
        let primary = dir.join("documents");
        std::fs::create_dir_all(&primary).unwrap();
        write_blank_capy(&primary.join("Plain.capy"));
        let backend = ControlledGalleryBackend::new(make_recovery_backend(&primary, &roots.fallback_gallery(), &roots.thumbnails(), true));
        let mut owner = OwnerFixture::with_gallery([1280, 800], roots.clone(), backend.clone());
        assert!(settle_until(&mut owner, |owner| matches!(owner.runtime().gallery.launch, Launch::Decided)));
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        let plain = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("Plain.capy").unwrap() };
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.drawings.iter().any(|drawing| drawing.id == plain)));
        let drawing = owner.runtime().gallery.state.drawings.iter().find(|drawing| drawing.id == plain).unwrap().clone();
        assert_eq!(drawing.canvas_size, None);
        let reads = || backend.thumbnail_reads.load(Ordering::Relaxed);
        let before = reads();
        for _ in 0..30 {
            owner.send(OwnerMsg::RequestGalleryThumbs(Arc::new([GalleryThumb { id: plain.clone(), modified_ms: drawing.modified_ms, bytes: drawing.bytes }])));
            owner.turn();
            assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.in_flight_thumbs.is_empty()));
        }
        assert_eq!(reads() - before, 1);
        let shown_size = owner.runtime().snapshot.gallery.items.iter().find_map(|item| match item {
            GalleryItem::Drawing(shown) if shown.id == plain => Some(shown.canvas_size),
            _ => None,
        });
        assert_eq!(shown_size, Some(Some([64, 64])));
        assert!(!owner.runtime().gallery.uploaded_thumbs.contains_key(&layer_ui_app::gallery_thumb_key(&plain)));
        owner.send(OwnerMsg::RequestGalleryThumbs(Arc::new([GalleryThumb { id: plain.clone(), modified_ms: drawing.modified_ms + 1, bytes: drawing.bytes }])));
        owner.turn();
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.in_flight_thumbs.is_empty()));
        assert_eq!(reads() - before, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn listed_layered_files_show_their_embedded_picture_and_one_without_keeps_the_glyph_after_one_read() {
        let (dir, roots) = temp_roots("listed-layered-thumbnail");
        let primary = dir.join("documents");
        std::fs::create_dir_all(&primary).unwrap();
        let psd = |with_composite: bool| {
            let (width, height) = (1024u32, 256u32);
            let mut builder = psd_format::PsdBuilder::new(width, height);
            builder.push_layer(psd_format::LayerSpec::new("Paint", 0, 0, width, height, psd_format::PixelData::Rgba8([200, 40, 40, 255].repeat((width * height) as usize))));
            if with_composite {
                builder.composite(psd_format::PixelData::Rgba8([10, 200, 180, 255].repeat((width * height) as usize)));
            }
            builder.to_bytes().unwrap()
        };
        std::fs::write(primary.join("Poster.psd"), psd(true)).unwrap();
        std::fs::write(primary.join("Layers only.psd"), psd(false)).unwrap();
        std::fs::write(primary.join("Comic.clip"), layer_psd::clip::test_clip_sample()).unwrap();

        let backend = ControlledGalleryBackend::new(make_recovery_backend(&primary, &roots.fallback_gallery(), &roots.thumbnails(), true));
        let mut owner = OwnerFixture::with_gallery([1280, 800], roots.clone(), backend.clone());
        assert!(settle_until(&mut owner, |owner| matches!(owner.runtime().gallery.launch, Launch::Decided)));
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.importables.len() == 3));
        let reference = |name: &str| GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new(name).unwrap() };
        let key = |name: &str| layer_ui_app::gallery_thumb_key(&reference(name));
        let requests: Arc<[_]> = owner.runtime().gallery.state.importables.iter().map(photo_request).collect();
        owner.send(OwnerMsg::RequestGalleryThumbs(requests.clone()));
        owner.turn();
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.in_flight_thumbs.is_empty()));
        let gallery = &owner.runtime().gallery;
        assert!(gallery.uploaded_thumbs.contains_key(&key("Poster.psd")) && gallery.uploaded_thumbs.contains_key(&key("Comic.clip")));
        assert!(gallery.state.unavailable_thumbs.contains_key(&reference("Layers only.psd")));
        let preview_size = |owner: &OwnerFixture, name: &str| {
            owner.runtime().gallery.state.importables.iter().find(|file| file.id == reference(name)).and_then(|file| file.preview_size)
        };
        let bound = layer_core::package::preview::MAX_PREVIEW_DIMENSION;
        assert_eq!(preview_size(&owner, "Poster.psd"), Some([bound, bound / 4]));
        assert_eq!(preview_size(&owner, "Comic.clip"), Some([16, 16]));
        assert_eq!(preview_size(&owner, "Layers only.psd"), None);
        assert!(!owner.runtime().gallery.uploaded_thumbs.contains_key(&key("Layers only.psd")));
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        owner.turn();
        assert!(settle_until(&mut owner, |owner| !owner.runtime().gallery.listing_in_flight));
        assert_eq!(preview_size(&owner, "Poster.psd"), Some([bound, bound / 4]));
        assert_eq!(preview_size(&owner, "Comic.clip"), Some([16, 16]));

        owner.send(OwnerMsg::RequestGalleryThumbs(requests.clone()));
        owner.turn();
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.in_flight_thumbs.is_empty()));
        let reads = backend.thumbnail_reads.load(Ordering::Relaxed);
        for _ in 0..10 {
            owner.send(OwnerMsg::RequestGalleryThumbs(requests.clone()));
            owner.turn();
            assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.in_flight_thumbs.is_empty()));
        }
        assert_eq!(backend.thumbnail_reads.load(Ordering::Relaxed), reads);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn starter_drawings_bundled_assets_have_valid_webp_headers_and_names() {
        let localization = Localizer::shared(layer_ui::UiLanguage::English);
        let expected = [
            ("Suspension bridge", [2732u32, 1808]),
            ("Architectonic", [2215, 1789]),
            ("Still life", [2732, 2213]),
        ];
        assert_eq!(layer_ui::gallery::STARTER_DRAWINGS.len(), expected.len());
        let cancel = AtomicBool::new(false);
        let limits = layer_color::photo::DecodeLimits {
            source_bytes: 1 << 20,
            codec_bytes: 3 << 20,
            dimension: 4096,
        };
        for (drawing, (expected_name, expected_extent)) in layer_ui::gallery::STARTER_DRAWINGS.iter().zip(expected) {
            let name = localization.text(drawing.name);
            assert_eq!(name.as_ref(), expected_name);
            assert!(layer_color::photo::has_photo_signature(drawing.webp), "{expected_name}");
            let mut cursor = std::io::Cursor::new(drawing.webp);
            let (_, _) = layer_color::photo::admit_decode(&mut cursor, limits, &layer_core::MemoryBudget::process())
                .unwrap_or_else(|err| panic!("{expected_name}: {err}"));
            let riff_len = u32::from_le_bytes(drawing.webp[4..8].try_into().unwrap()) as usize + 8;
            assert_eq!(riff_len, drawing.webp.len(), "{expected_name}");
            assert_eq!(&drawing.webp[12..16], b"VP8 ", "{expected_name}");
            assert_eq!(&drawing.webp[23..26], &[0x9d, 0x01, 0x2a], "{expected_name}");
            let width = u32::from(u16::from_le_bytes(drawing.webp[26..28].try_into().unwrap()) & 0x3fff);
            let height = u32::from(u16::from_le_bytes(drawing.webp[28..30].try_into().unwrap()) & 0x3fff);
            assert_eq!([width, height], expected_extent, "{expected_name}");
            let err = layer_color::photo::read_photo_detailed_with_cancel(std::io::Cursor::new(drawing.webp), limits, &cancel)
                .err()
                .expect("header-only budget stops before pixel decode");
            assert_eq!(err, "The decoded image exceeds the codec budget", "{expected_name}");
        }
    }

    fn start_starter_gallery(label: &str, fill: impl Fn(&std::path::Path), hold_import: bool) -> (PathBuf, PathBuf, OwnerFixture) {
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let (dir, roots) = temp_roots(label);
        let primary = dir.join("documents");
        std::fs::create_dir_all(&primary).unwrap();
        fill(&primary);
        let backend = make_recovery_backend(&primary, &roots.fallback_gallery(), &roots.thumbnails(), true);
        let mut owner = OwnerFixture::with_starter_gallery(roots, backend);
        owner.hold_lane("capy-gallery-import", hold_import);
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.listed));
        (dir, primary, owner)
    }

    #[test]
    fn starter_drawings_fill_only_an_empty_primary_folder_and_stay_quiet() {
        let cases: [(&str, &[&str]); 5] = [
            ("empty", &["Suspension bridge", "Architectonic", "Still life"]),
            ("drawing", &["Study"]),
            ("deleted", &[]),
            ("folder", &[]),
            ("importable", &[]),
        ];
        for (label, expected) in cases {
            let (dir, primary, mut owner) = start_starter_gallery(&format!("starter-{label}"), |primary| match label {
                "drawing" => std::fs::write(primary.join("Study.capy"), b"drawing").unwrap(),
                "deleted" => {
                    std::fs::create_dir_all(primary.join(GALLERY_TRASH_DIR)).unwrap();
                    std::fs::write(primary.join(GALLERY_TRASH_DIR).join("Study.capy"), b"drawing").unwrap();
                }
                "folder" => std::fs::create_dir_all(primary.join("Studies")).unwrap(),
                "importable" => {
                    let png = Preview::from_rgba([2, 2], vec![90; 16].into()).unwrap();
                    std::fs::write(primary.join("Sky.png"), png.encoded().as_ref()).unwrap();
                }
                _ => {}
            }, false);
            let drawings = |owner: &OwnerFixture| -> Vec<String> {
                owner.runtime().gallery.state.visible_items().iter()
                    .filter(|item| matches!(item, GalleryItem::Drawing(drawing) if !drawing.id.is_pending() && !drawing.importing))
                    .map(|item| item.name().to_owned())
                    .collect()
            };
            assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.active_import.is_none() && drawings(owner).len() == expected.len()), "{label}");
            assert_eq!(drawings(&owner), expected, "{label}");
            assert_eq!(capy_files_in(&primary).len(), expected.len(), "{label}");
            let state = &owner.runtime().gallery.state;
            assert!(state.import_summary.is_none() && state.banner.is_none(), "{label}");
            drop(owner);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn starter_drawings_import_without_showing_progress() {
        let (dir, _, mut owner) = start_starter_gallery("starter-progress", |_| {}, true);
        let gallery = &owner.runtime().gallery;
        let localization = owner.session().localization();
        assert!(gallery.state.import_progress.is_some());
        assert!(gallery.state.view(gallery.capabilities, false, localization).import_progress.is_none());
        assert!(!gallery.state.visible_items().iter().any(|item| matches!(item, GalleryItem::Drawing(drawing) if drawing.importing)));
        owner.hold_lane("capy-gallery-import", false);
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.active_import.is_none() && owner.runtime().gallery.state.drawings.len() == 3
        }));
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn starter_drawings_never_return_after_the_first_listing() {
        let (dir, primary, mut owner) = start_starter_gallery("starter-relist", |_| {}, false);
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.active_import.is_none() && owner.runtime().gallery.state.drawings.len() == 3
        }));
        for drawing in capy_files_in(&primary) {
            std::fs::remove_file(drawing).unwrap();
        }
        owner.send(OwnerMsg::GalleryWatched);
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.drawings.is_empty() && !owner.runtime().gallery.listing_in_flight
        }));
        owner.settle(64);
        assert!(owner.runtime().gallery.active_import.is_none());
        assert_eq!(owner.runtime().gallery.next_import_batch_id, 2);
        assert!(capy_files_in(&primary).is_empty());
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct GalleryWindow {
        app: crate::capy_app::CapyCtkApp,
        sink: crate::capy_app::CapyActionSink,
        textures: HashMap<u64, TextureKey>,
        painted: HashSet<u64>,
        now_ns: u64,
        viewport: [u32; 2],
    }

    impl GalleryWindow {
        fn open(folders: &[(String, usize)], viewport: [u32; 2]) -> (PathBuf, OwnerFixture, Self) {
            let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
            let (dir, roots) = temp_roots("folder-covers");
            let primary = dir.join("documents");
            for (folder, (name, count)) in folders.iter().enumerate() {
                std::fs::create_dir_all(primary.join(name)).unwrap();
                let shade = (folder % 255) as u8;
                let png = Preview::from_rgba([48, 32], [shade, 96, 255 - shade, 255].repeat(48 * 32).into()).unwrap();
                for picture in 0..*count {
                    std::fs::write(primary.join(name).join(format!("Photo {picture:03}.png")), png.encoded().as_ref()).unwrap();
                }
            }
            let backend = make_recovery_backend(&primary, &roots.fallback_gallery(), &roots.thumbnails(), true);
            let mut owner = OwnerFixture::with_gallery(viewport, roots, backend);
            assert!(settle_until(&mut owner, |owner| matches!(owner.runtime().gallery.launch, Launch::Decided)));
            owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
            owner.dispatch(UiAction::Gallery { action: GalleryAction::ShowFiles { files: layer_ui::gallery::GalleryFiles::All } });
            let pictures: usize = folders.iter().map(|(_, count)| count).sum();
            assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.importables.len() == pictures));
            let window = Self {
                app: crate::capy_app::CapyCtkApp::new(
                    Arc::new(std::sync::atomic::AtomicBool::new(false)),
                    owner.sender(),
                    Arc::new(crate::capy_app::CapyChrome::default()),
                ),
                sink: crate::capy_app::CapyActionSink::new(owner.sender()),
                textures: HashMap::new(),
                painted: HashSet::new(),
                now_ns: 0,
                viewport,
            };
            (dir, owner, window)
        }

        fn frame(&mut self, owner: &mut OwnerFixture) -> usize {
            use ctk_runtime::state::ActionSink;
            use ctk_runtime::ui::{AppEvent, CtkApp};
            self.now_ns += 16_000_000;
            for message in owner.ui_messages() {
                if let UiMsg::Snapshot(snapshot) = message {
                    let _ = self.app.notify(AppEvent::Snapshot { snapshot, now_ns: self.now_ns });
                }
            }
            let [width, height] = self.viewport;
            let built = self.app.build_scene([width as f32, height as f32], 1.0, self.now_ns);
            self.painted = built.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
                ctk_scene::DrawCmd::Image { texture_id, .. } => Some(*texture_id),
                _ => None,
            }).collect();
            for action in built.actions {
                self.sink.send_action(action);
            }
            owner.turn();
            let mut uploads = 0;
            for message in owner.compositor_messages() {
                match message {
                    CompMsg::ReleaseTexture { texture_id } => {
                        self.textures.remove(&texture_id);
                        self.app.notify(AppEvent::TextureReleased { texture_id });
                    }
                    CompMsg::UploadTexture { key, pool: TexturePoolSpec::Direct { texture_id }, .. }
                        if key.namespace == TextureNamespace::GalleryThumb.id() => {
                        uploads += 1;
                        self.textures.insert(texture_id, key);
                        self.app.notify(AppEvent::TextureReady { key, texture_id });
                    }
                    _ => {}
                }
            }
            uploads
        }

        fn settle(&mut self, owner: &mut OwnerFixture) -> bool {
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while std::time::Instant::now() < deadline {
                let uploads = self.frame(owner);
                if !settle_until(owner, |owner| owner.runtime().gallery.in_flight_thumbs.is_empty()) {
                    return false;
                }
                if uploads == 0 && self.frame(owner) == 0 && owner.runtime().gallery.in_flight_thumbs.is_empty() {
                    return true;
                }
            }
            false
        }

        fn blank_covers(&self, owner: &OwnerFixture) -> (usize, usize) {
            let covers: Vec<_> = owner.runtime().gallery.state.visible_items().into_iter().filter_map(|item| match item {
                GalleryItem::Stack(stack) => stack.cover,
                _ => None,
            }).collect();
            let blank = covers.iter().filter(|thumb| !self.painted.iter().any(|tex| {
                self.textures.get(tex).is_some_and(|key| (key.id, key.revision) == thumb_key(thumb))
            })).count();
            (blank, covers.len())
        }
    }

    #[test]
    fn every_folder_cover_returns_after_browsing_a_large_subfolder() {
        let mut folders: Vec<(String, usize)> = (0..20).map(|day| (format!("Day {day:02}"), 3)).collect();
        folders.push(("Trip".into(), 1_200));
        let (dir, mut owner, mut window) = GalleryWindow::open(&folders, [2200, 1400]);
        assert!(window.settle(&mut owner), "the folder grid must stop uploading");
        assert_eq!(window.blank_covers(&owner), (0, 21));

        owner.dispatch(UiAction::Gallery { action: GalleryAction::EnterStack { name: "Trip".into() } });
        assert!(window.settle(&mut owner), "the subfolder must stop uploading");
        let gallery = &owner.runtime().gallery;
        assert!(gallery.wanted_thumbs.len() > THUMB_JOBS);
        assert_eq!(window.textures.len(), gallery.wanted_thumbs.len());
        assert!(window.painted.iter().filter(|tex| window.textures.contains_key(tex)).count() >= 40);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::LeaveStack });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.route == GalleryRoute::Root));
        assert!(window.settle(&mut owner), "the folder grid must stop uploading after going back");
        assert_eq!(window.blank_covers(&owner), (0, 21), "(blank covers, folders) after going back");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn returning_from_untouched_new_drawing_keeps_neighbouring_card_thumbnails_painted() {
        use ctk_runtime::lifecycle::{MemoryPressure, PlatformEvent};
        use ctk_runtime::state::ActionSink;
        use ctk_runtime::ui::{AppEvent, CtkApp};

        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let (dir, roots) = temp_roots("return-neighbours-thumbs");
        let primary = dir.join("documents");
        std::fs::create_dir_all(&primary).unwrap();
        let sample = include_bytes!("../../../layer-core/tests/compat/1.0.15/app-preview.capy");
        let names = ["Suspension bridge", "Architectonic", "Still life"];
        for name in names {
            std::fs::write(primary.join(format!("{name}.capy")), sample).unwrap();
        }
        let viewport = [1280u32, 800u32];
        let backend = make_recovery_backend(&primary, &roots.fallback_gallery(), &roots.thumbnails(), true);
        let mut owner = OwnerFixture::with_gallery(viewport, roots, backend);
        assert!(settle_until(&mut owner, |o| matches!(o.runtime().gallery.launch, Launch::Decided)));
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |o| {
            o.runtime().gallery.state.screen == ScreenMode::Gallery
                && o.runtime().gallery.state.drawings.len() == names.len()
        }));

        let mut app = crate::capy_app::CapyCtkApp::new(
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
            owner.sender(),
            Arc::new(crate::capy_app::CapyChrome::default()),
        );
        let mut sink = crate::capy_app::CapyActionSink::new(owner.sender());
        let mut textures: HashMap<u64, TextureKey> = HashMap::new();
        let mut now_ns = 1_000_000_000u64;

        let step = |owner: &mut OwnerFixture,
                    app: &mut crate::capy_app::CapyCtkApp,
                    sink: &mut crate::capy_app::CapyActionSink,
                    textures: &mut HashMap<u64, TextureKey>,
                    now_ns: &mut u64|
         -> (HashSet<u64>, bool, usize, Vec<u64>) {
            *now_ns += 16_000_000;
            for message in owner.ui_messages() {
                if let UiMsg::Snapshot(snapshot) = message {
                    let mut snap = (*snapshot).clone();
                    snap.launch = layer_ui::LaunchView::SETTLED;
                    let _ = app.notify(AppEvent::Snapshot { snapshot: Arc::new(snap), now_ns: *now_ns });
                }
            }
            let built = app.build_scene([viewport[0] as f32, viewport[1] as f32], 1.0, *now_ns);
            let painted: HashSet<u64> = built
                .scene
                .display_list
                .commands
                .iter()
                .filter_map(|cmd| match cmd {
                    ctk_scene::DrawCmd::Image { texture_id, .. } => Some(*texture_id),
                    _ => None,
                })
                .collect();
            let animating = built.animating;
            for action in built.actions {
                sink.send_action(action);
            }
            owner.turn();
            let mut uploads = 0usize;
            let mut released = Vec::new();
            for message in owner.compositor_messages() {
                match message {
                    CompMsg::ReleaseTexture { texture_id } => {
                        textures.remove(&texture_id);
                        released.push(texture_id);
                        let _ = app.notify(AppEvent::TextureReleased { texture_id });
                    }
                    CompMsg::UploadTexture { key, pool: TexturePoolSpec::Direct { texture_id }, .. }
                        if key.namespace == TextureNamespace::GalleryThumb.id() =>
                    {
                        uploads += 1;
                        textures.insert(texture_id, key);
                        let _ = app.notify(AppEvent::TextureReady { key, texture_id });
                    }
                    _ => {}
                }
            }
            (painted, animating, uploads, released)
        };

        let neighbours: Vec<(String, (u64, u64))> = owner
            .runtime()
            .gallery
            .state
            .drawings
            .iter()
            .map(|d| {
                let thumb = GalleryThumb { id: d.id.clone(), modified_ms: d.modified_ms, bytes: d.bytes };
                (d.name.clone(), thumb_key(&thumb))
            })
            .collect();
        assert_eq!(neighbours.len(), 3);

        let missing_in = |painted: &HashSet<u64>, textures: &HashMap<u64, TextureKey>| -> Vec<String> {
            neighbours
                .iter()
                .filter(|(_, wanted_key)| {
                    !painted.iter().any(|tex| {
                        textures.get(tex).is_some_and(|k| (k.id, k.revision) == *wanted_key)
                    })
                })
                .map(|(name, _)| name.clone())
                .collect()
        };

        let mut before_missing = Vec::new();
        for _ in 0..120 {
            let (painted, animating, uploads, _) = step(&mut owner, &mut app, &mut sink, &mut textures, &mut now_ns);
            assert!(settle_until(&mut owner, |o| o.runtime().gallery.in_flight_thumbs.is_empty()));
            before_missing = missing_in(&painted, &textures);
            if before_missing.is_empty() && !animating && uploads == 0 {
                break;
            }
        }
        assert!(before_missing.is_empty(), "all 3 neighbouring cards must paint thumbnails before New drawing: {before_missing:?}");
        let before_ids: HashSet<u64> = textures.keys().copied().collect();
        assert_eq!(before_ids.len(), 3);

        owner.dispatch(UiAction::Gallery { action: GalleryAction::CreateNew });
        assert!(settle_until(&mut owner, |o| o.session().new_drawing_view().is_some()));
        let dialog_id = owner.session().new_drawing_view().unwrap().id;
        owner.dispatch(UiAction::NewDrawing { id: dialog_id, action: layer_ui::NewDrawingAction::Create });
        assert!(settle_until(&mut owner, |o| {
            o.runtime().gallery.state.screen == ScreenMode::Canvas
                && o.runtime().awaiting_document_frame.is_none()
        }));

        let mut released_on_canvas = 0usize;
        let mut quiet_canvas = 0usize;
        for _ in 0..120 {
            let (_, animating, _, released) = step(&mut owner, &mut app, &mut sink, &mut textures, &mut now_ns);
            released_on_canvas += released.iter().filter(|id| before_ids.contains(id)).count();
            if !animating {
                quiet_canvas += 1;
                if quiet_canvas >= 4 {
                    break;
                }
            } else {
                quiet_canvas = 0;
            }
        }
        assert!(owner.runtime().gallery.wanted_thumbs.is_empty() && owner.runtime().gallery.pending_thumbs.is_empty());

        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |o| o.runtime().gallery.state.screen == ScreenMode::Gallery));

        let mut frames_sampled = 0usize;
        let mut missing_frames: Vec<(usize, Vec<String>, bool)> = Vec::new();
        let mut final_missing = Vec::new();
        let mut quiet_gallery = 0usize;
        for frame_idx in 0..160 {
            let (painted, animating, uploads, _) = step(&mut owner, &mut app, &mut sink, &mut textures, &mut now_ns);
            let missing = missing_in(&painted, &textures);
            if !missing.is_empty() {
                missing_frames.push((frame_idx, missing.clone(), animating));
            }
            final_missing = missing;
            frames_sampled = frame_idx + 1;
            if !animating
                && uploads == 0
                && owner.runtime().gallery.in_flight_writes.is_empty()
                && owner.runtime().gallery.in_flight_thumbs.is_empty()
                && !owner.runtime().gallery.listing_in_flight
            {
                quiet_gallery += 1;
                if quiet_gallery >= 4 {
                    break;
                }
            } else {
                quiet_gallery = 0;
            }
        }
        assert!(
            missing_frames.is_empty(),
            "neighbouring cards lost thumbnails during return from untouched New drawing: \
             released_on_canvas={released_on_canvas}/3 frames_sampled={frames_sampled} \
             missing_frame_count={} first_missing={:?} last_missing={:?} final_missing={final_missing:?}",
            missing_frames.len(),
            missing_frames.first(),
            missing_frames.last(),
        );

        owner.dispatch(UiAction::Gallery { action: GalleryAction::ReturnToCanvas });
        assert!(settle_until(&mut owner, |o| o.runtime().gallery.state.screen == ScreenMode::Canvas));
        let mut quiet_canvas = 0usize;
        for _ in 0..120 {
            let (_, animating, _, _) = step(&mut owner, &mut app, &mut sink, &mut textures, &mut now_ns);
            if !animating {
                quiet_canvas += 1;
                if quiet_canvas >= 4 { break; }
            } else {
                quiet_canvas = 0;
            }
        }
        assert_eq!(owner.runtime().gallery.uploaded_thumbs.len(), 3);
        owner.send(OwnerMsg::Platform(PlatformEvent::MemoryPressure(MemoryPressure::Critical)));
        let (_, _, _, pressure_released) = step(&mut owner, &mut app, &mut sink, &mut textures, &mut now_ns);
        assert_eq!(pressure_released.len(), 3, "critical memory pressure while on Canvas must release retained thumbnails");
        assert!(owner.runtime().gallery.uploaded_thumbs.is_empty());

        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |o| o.runtime().gallery.state.screen == ScreenMode::Gallery));
        let mut reloaded_missing = Vec::new();
        for _ in 0..120 {
            let (painted, animating, uploads, _) = step(&mut owner, &mut app, &mut sink, &mut textures, &mut now_ns);
            assert!(settle_until(&mut owner, |o| o.runtime().gallery.in_flight_thumbs.is_empty()));
            reloaded_missing = missing_in(&painted, &textures);
            if reloaded_missing.is_empty() && !animating && uploads == 0 {
                break;
            }
        }
        assert!(reloaded_missing.is_empty(), "thumbnails must reload on return after memory pressure: {reloaded_missing:?}");

        owner.dispatch(UiAction::Gallery { action: GalleryAction::EnterTrash });
        assert!(settle_until(&mut owner, |o| o.runtime().gallery.state.route == GalleryRoute::Trash));
        let mut empty_released = 0usize;
        for _ in 0..16 {
            let (_, _, _, released) = step(&mut owner, &mut app, &mut sink, &mut textures, &mut now_ns);
            empty_released += released.len();
            if owner.runtime().gallery.uploaded_thumbs.is_empty() { break; }
        }
        assert!(
            owner.runtime().gallery.uploaded_thumbs.is_empty() && empty_released >= 3,
            "an empty Gallery route must still release prior thumbnails immediately"
        );

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_grid_with_more_than_96_pictures_paints_every_card() {
        let folders: Vec<(String, usize)> = (0..40).map(|day| (format!("Day {day:02}"), 3)).collect();
        let (dir, mut owner, mut window) = GalleryWindow::open(&folders, [2200, 1400]);
        assert!(window.settle(&mut owner), "the folder grid must stop uploading");
        assert_eq!(window.blank_covers(&owner), (0, 40), "(blank covers, folders)");
        assert_eq!(window.textures.len(), 120);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scrolling_replaces_queued_work_and_late_results_cannot_displace_the_visible_photos() {
        let (dir, mut owner, _) = GalleryWindow::open(&[("Trip".into(), 20)], [1280, 800]);
        let files: Vec<_> = owner.runtime().gallery.state.importables.iter().map(photo_request).collect();
        owner.hold_lane("capy-gallery", true);
        owner.send(OwnerMsg::RequestGalleryThumbs(files[..10].into()));
        owner.turn();
        let started = owner.runtime().gallery.in_flight_thumbs.len();
        owner.send(OwnerMsg::RequestGalleryThumbs(files[10..15].into()));
        owner.send(OwnerMsg::RequestGalleryThumbs(files[15..].into()));
        owner.turn();
        owner.hold_lane("capy-gallery", false);
        assert_eq!(started, THUMB_JOBS);
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.in_flight_thumbs.is_empty()));
        let uploads: HashSet<_> = owner.compositor_messages().into_iter().filter_map(|message| match message {
            CompMsg::UploadTexture { key, .. } if key.namespace == TextureNamespace::GalleryThumb.id() => Some((key.id, key.revision)),
            _ => None,
        }).collect();
        assert_eq!(uploads, files[15..].iter().map(thumb_key).collect());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bad_cover_yields_to_the_next_usable_picture_even_beyond_the_three_cards() {
        let (dir, mut owner, mut window) = GalleryWindow::open(&[("Trip".into(), 4)], [1280, 800]);
        let files = owner.runtime().gallery.state.visible_items();
        let GalleryItem::Stack(stack) = &files[0] else { panic!() };
        for thumb in stack.cover.iter().chain(stack.behind.iter().map(|(thumb, _)| thumb)) {
            std::fs::write(dir.join("documents").join(&thumb.id.entry.0), b"broken").unwrap();
        }
        assert!(window.settle(&mut owner));
        assert_eq!(window.blank_covers(&owner), (0, 1));
        assert_eq!(owner.runtime().gallery.state.unavailable_thumbs.len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn more_than_256_visible_folders_show_every_cover() {
        let folders: Vec<_> = (0..260).map(|day| (format!("Day {day:03}"), 1)).collect();
        let (dir, mut owner, mut window) = GalleryWindow::open(&folders, [2200, 9600]);
        assert!(window.settle(&mut owner), "the folder grid must stop uploading");
        assert_eq!(window.blank_covers(&owner), (0, 260), "(blank covers, folders)");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn listed_image_gets_a_thumbnail_and_a_click_imports_and_opens_it_while_a_corrupt_one_keeps_the_glyph_and_the_gallery() {
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let (dir, roots) = temp_roots("listed-image-thumbnail");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        std::fs::create_dir_all(&primary).unwrap();
        let pixels: Vec<u8> = (0..40 * 20).flat_map(|i| [(i % 40 * 6) as u8, 120, 200, 255]).collect();
        std::fs::write(primary.join("Sky.png"), Preview::from_rgba([40, 20], pixels.into()).unwrap().encoded().as_ref()).unwrap();
        std::fs::write(primary.join("Broken.png"), b"\x89PNG\r\n\x1a\nnot a picture").unwrap();

        let mut owner = OwnerFixture::with_gallery(
            [1280, 800],
            roots.clone(),
            make_recovery_backend(&primary, &fallback, &roots.thumbnails(), true),
        );
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        owner.worker.complete_launch_frame();
        owner.settle(64);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.importables.len() == 2));
        let reference = |name: &str| GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new(name).unwrap() };
        let (sky, broken) = (layer_ui_app::gallery_thumb_key(&reference("Sky.png")), layer_ui_app::gallery_thumb_key(&reference("Broken.png")));
        let requests: Arc<[_]> = owner.runtime().gallery.state.importables.iter().map(photo_request).collect();
        owner.send(OwnerMsg::RequestGalleryThumbs(requests.clone()));
        assert!(settle_until(&mut owner, |owner| {
            let gallery = &owner.runtime().gallery;
            gallery.uploaded_thumbs.contains_key(&sky) && gallery.state.unavailable_thumbs.contains_key(&reference("Broken.png"))
        }));
        let preview_size = |owner: &OwnerFixture, name: &str| {
            owner.runtime().gallery.state.importables.iter().find(|file| file.id == reference(name)).and_then(|file| file.preview_size)
        };
        assert_eq!(preview_size(&owner, "Sky.png"), Some([40, 20]));
        assert_eq!(preview_size(&owner, "Broken.png"), None);
        assert!(!owner.runtime().gallery.uploaded_thumbs.contains_key(&broken));
        owner.send(OwnerMsg::RequestGalleryThumbs(requests));
        owner.turn();
        assert!(owner.runtime().gallery.in_flight_thumbs.is_empty());

        let source_bytes = std::fs::read(primary.join("Sky.png")).unwrap();
        assert!(owner.session().state().notice.is_none());
        owner.dispatch(UiAction::Gallery { action: GalleryAction::ImportFile { target: reference("Broken.png") } });
        assert!(settle_until(&mut owner, |owner| owner.runtime().snapshot.gallery.import_file_prompt.is_some()));
        let broken_confirm = owner.runtime().snapshot.gallery.import_file_prompt.as_ref().unwrap().confirm.clone();
        owner.dispatch(UiAction::Gallery { action: broken_confirm });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.import_progress.is_none() && owner.session().state().notice.is_some()
        }));
        owner.settle(64);
        assert_eq!(owner.runtime().gallery.state.screen, ScreenMode::Gallery, "a failed import stays in the gallery");
        assert!(owner.runtime().snapshot.gallery.opening.is_none());
        assert!(capy_files_in(&primary).is_empty());

        owner.hold_lane("capy-gallery-open", true);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::ImportFile { target: reference("Sky.png") } });
        assert!(settle_until(&mut owner, |owner| owner.runtime().snapshot.gallery.import_file_prompt.is_some()));
        let sky_confirm = owner.runtime().snapshot.gallery.import_file_prompt.as_ref().unwrap().confirm.clone();
        owner.dispatch(UiAction::Gallery { action: sky_confirm });
        assert!(settle_until(&mut owner, |owner| owner.runtime().snapshot.gallery.opening == Some(reference("Sky.png"))), "the clicked picture is opening while it imports");
        let sky = reference("Sky.capy");
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.drawings.iter().any(|d| d.id == sky && !d.importing)));
        owner.settle(16);
        assert_eq!(owner.runtime().gallery.state.screen, ScreenMode::Gallery);
        assert_eq!(owner.runtime().snapshot.gallery.opening, Some(reference("Sky.png")), "the clicked picture stays the opening tile while its drawing is read");
        owner.hold_lane("capy-gallery-open", false);
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Canvas
                && owner.runtime().gallery.tab_for_ref(&sky) == Some(owner.runtime().drawing_tabs.selected())
                && owner.runtime().snapshot.gallery.opening.is_none()
        }), "clicking a picture imports it and opens the new drawing");
        assert_eq!(capy_files_in(&primary), vec![primary.join("Sky.capy")]);
        assert_eq!(std::fs::read(primary.join("Sky.png")).unwrap(), source_bytes);
        let size = |owner: &OwnerFixture| owner.runtime().gallery.state.drawings.iter().find(|d| d.id == sky).and_then(|d| d.canvas_size);
        let imported = size(&owner);
        assert!(imported.is_some());
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        owner.turn();
        assert!(settle_until(&mut owner, |owner| !owner.runtime().gallery.listing_in_flight));
        assert_eq!(size(&owner), imported, "a new listing keeps the size the gallery already knows");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn listed_importable_file_asks_then_imports_beside_its_source_and_opens() {
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let (dir, roots) = temp_roots("listed-importable");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let studies = primary.join("Studies");
        std::fs::create_dir_all(&studies).unwrap();
        let source = studies.join("Harbour.psb");
        write_test_clean_psb(&source);
        let source_bytes = std::fs::read(&source).unwrap();
        std::fs::write(studies.join("notes.txt"), b"plain text").unwrap();

        let mut owner = OwnerFixture::with_gallery(
            [1280, 800],
            roots.clone(),
            make_recovery_backend(&primary, &fallback, &roots.thumbnails(), true),
        );
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        owner.worker.complete_launch_frame();
        owner.settle(64);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        owner.dispatch(UiAction::Gallery { action: GalleryAction::EnterStack { name: "Studies".into() } });
        let target = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("Studies/Harbour.psb").unwrap() };
        let tile = layer_ui::gallery::GalleryItem::Importable(layer_ui::gallery::GalleryImportable {
            id: target.clone(),
            stack: Some("Studies".into()),
            modified_ms: 0,
            bytes: 0,
            cloud: CloudState::Local,
            preview_size: None,
        });
        let visible = |owner: &OwnerFixture| -> Vec<String> {
            owner.runtime().gallery.state.visible_items().iter().map(|item| item.name().to_owned()).collect()
        };
        assert!(settle_until(&mut owner, |owner| visible(owner) == ["Harbour.psb"]));
        let menu = owner.runtime().gallery.state.item_context_menu(&tile, layer_ui::Platform::Gtk, GalleryCapabilities::default(), owner.session().localization());
        assert_eq!(
            menu.sections.iter().flatten().map(|item| item.action.clone()).collect::<Vec<_>>(),
            vec![Some(UiAction::Gallery { action: GalleryAction::ImportFile { target: target.clone() } })]
        );

        owner.dispatch(UiAction::Gallery { action: GalleryAction::ImportFile { target: target.clone() } });
        owner.settle(16);
        assert_eq!(owner.runtime().snapshot.gallery.import_file_prompt.as_ref().map(|prompt| prompt.title.as_str()), Some("Import “Harbour.psb”?"), "clicking a file asks before importing it");
        let cancel = owner.runtime().snapshot.gallery.import_file_prompt.as_ref().unwrap().cancel.clone();
        owner.dispatch(UiAction::Gallery { action: cancel });
        owner.settle(64);
        assert!(owner.runtime().snapshot.gallery.import_file_prompt.is_none());
        assert!(capy_files_in(&studies).is_empty(), "cancelling imports nothing");
        assert_eq!(owner.runtime().gallery.state.screen, ScreenMode::Gallery);

        owner.dispatch(UiAction::Gallery { action: GalleryAction::ImportFile { target: target.clone() } });
        assert!(settle_until(&mut owner, |owner| owner.runtime().snapshot.gallery.import_file_prompt.is_some()));
        let confirm = owner.runtime().snapshot.gallery.import_file_prompt.as_ref().unwrap().confirm.clone();
        owner.dispatch(UiAction::Gallery { action: confirm });
        let harbour = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId::new("Studies/Harbour.capy").unwrap() };
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.import_progress.is_none()
                && owner.runtime().gallery.state.screen == ScreenMode::Canvas
                && owner.runtime().gallery.tab_for_ref(&harbour) == Some(owner.runtime().drawing_tabs.selected())
                && owner.runtime().gallery.state.drawings.iter().any(|d| d.id == harbour && d.stack.as_deref() == Some("Studies") && !d.importing)
        }));
        assert_eq!(capy_files_in(&studies), vec![studies.join("Harbour.capy")]);
        assert_eq!(std::fs::read(&source).unwrap(), source_bytes);
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.importables.iter().any(|file| file.id == target)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gallery_batch_import_groups_skips_system_files_handles_cancel_and_canvas_background_progress() {
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let (dir, roots) = temp_roots("m4-batch-import");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();

        let src = dir.join("drop");
        std::fs::create_dir_all(&src).unwrap();
        let changed_psd = src.join("Changed.psd");
        let clean_psb = src.join("Clean.psb");
        let damaged_psd = src.join("Damaged.psd");
        let cmyk_psd = src.join("UntaggedCmyk.psd");
        let notes_txt = src.join("notes.txt");
        let ds_store = src.join(".DS_Store");
        let thumbs_db = src.join("Thumbs.db");
        let apple_double = src.join("._Changed.psd");

        write_test_psd_with_changes(&changed_psd);
        write_test_clean_psb(&clean_psb);
        std::fs::write(&damaged_psd, b"8BPS\x00\x01corrupted-psd-payload").unwrap();
        write_test_untagged_cmyk_psd(&cmyk_psd);
        std::fs::write(&notes_txt, b"plain text").unwrap();
        std::fs::write(&ds_store, b"finder").unwrap();
        std::fs::write(&thumbs_db, b"windows").unwrap();
        std::fs::write(&apple_double, b"macos resource").unwrap();

        let mut owner = OwnerFixture::with_gallery(
            [1280, 800],
            roots.clone(),
            make_recovery_backend(&primary, &fallback, &cache, true),
        );
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        owner.worker.complete_launch_frame();
        owner.settle(64);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
        }));

        let files = [
            &ds_store,
            &changed_psd,
            &thumbs_db,
            &clean_psb,
            &damaged_psd,
            &cmyk_psd,
            &notes_txt,
            &apple_double,
        ]
        .into_iter()
        .map(FileHandle::local)
        .collect();
        owner.send(OwnerMsg::FileDrop {
            files,
            target: layer_ui::FileDropTarget::Gallery,
            position_logical: [400.0, 400.0],
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.import_summary.is_some()
                && owner.runtime().gallery.state.import_progress.is_none()
                && owner.runtime().gallery.state.drawings.len() == 2
        }));

        let summary_view = owner
            .runtime()
            .gallery
            .state
            .import_summary
            .as_ref()
            .unwrap()
            .view(owner.session().localization());
        assert_eq!(summary_view.title, "Imported 2 drawings");
        assert_eq!(summary_view.subtitle, "From 5 files");
        assert_eq!(summary_view.groups.iter().map(|g| g.count).sum::<usize>(), 5);
        let with_changes = summary_view
            .groups
            .iter()
            .find(|g| g.kind == layer_ui::gallery::GalleryImportGroupKind::WithChanges)
            .expect("Partly converted group");
        assert_eq!(with_changes.count, 1);
        assert_eq!(with_changes.items[0].label, "Changed");
        assert!(with_changes.items[0].open_report);
        let with_all = summary_view
            .groups
            .iter()
            .find(|g| g.kind == layer_ui::gallery::GalleryImportGroupKind::WithAllLayers)
            .expect("Fully converted group");
        assert_eq!(with_all.count, 1);
        assert_eq!(with_all.items[0].label, "Clean");
        let failed = summary_view
            .groups
            .iter()
            .find(|g| g.kind == layer_ui::gallery::GalleryImportGroupKind::CouldNotImport)
            .expect("Could not import group");
        assert_eq!(failed.count, 2);
        assert!(failed.items.iter().any(|i| i.label == "Damaged.psd" && i.detail == "The file is damaged"));
        assert!(failed.items.iter().any(|i| i.label == "UntaggedCmyk.psd" && i.detail == "CMYK file without a color profile"));
        let unsupported = summary_view
            .groups
            .iter()
            .find(|g| g.kind == layer_ui::gallery::GalleryImportGroupKind::NotDrawingsOrImages)
            .expect("Not drawings or images group");
        assert_eq!(unsupported.count, 1);
        assert_eq!(unsupported.items[0].label, "notes.txt");

        let changed_entry = owner
            .runtime()
            .gallery
            .state
            .drawings
            .iter()
            .find(|d| d.name == "Changed")
            .expect("Changed tile")
            .clone();
        let clean_entry = owner
            .runtime()
            .gallery
            .state
            .drawings
            .iter()
            .find(|d| d.name == "Clean")
            .expect("Clean tile")
            .clone();
        assert!(changed_entry.has_import_notes);
        assert!(changed_entry.has_import_report);
        assert!(!clean_entry.has_import_notes);

        owner.dispatch(UiAction::Gallery { action: GalleryAction::ImportSummaryClose });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.import_summary.is_none()
        }));

        let changed_capy = primary.join(&changed_entry.id.entry.0);
        let bytes_before = std::fs::read(&changed_capy).unwrap();
        let mtime_before = std::fs::metadata(&changed_capy).unwrap().modified().unwrap();
        let backing = layer_core::package::ImmutableBacking::new(Arc::new(Arc::from(bytes_before.clone()))).unwrap();
        let pkg_summary = layer_core::package::codec::read_summary(
            &backing,
            Default::default(),
            &AtomicBool::new(false),
        )
        .unwrap();
        let preview = pkg_summary.preview.expect("without SnapshotGpu, batch import keeps the PSD saved composite as the preview");
        assert_eq!(preview.size(), [16, 16]);
        assert_eq!(&preview.pixels()[..4], &[0, 220, 230, 255]);
        assert!(owner.runtime().gallery.uploaded_thumbs.contains_key(&layer_ui_app::gallery_thumb_key(&changed_entry.id)));

        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::OpenDrawing { target: changed_entry.id.clone() },
        });
        assert!(
            settle_until(&mut owner, |owner| {
                owner.runtime().gallery.state.screen == ScreenMode::Canvas
                    && owner.session().import_report_view().is_some()
            }),
            "screen={:?} report={:?} doc_report={:?} err={:?} seen={:?}",
            owner.runtime().gallery.state.screen,
            owner.session().import_report_view().is_some(),
            owner.session().engine().document().import_report().map(|r| (r.is_clean(), r.items.len())),
            owner.session().state().host_error,
            owner.runtime().gallery.seen_import_reports.seen,
        );
        let report = owner.session().import_report_view().unwrap();
        assert!(!report.has_saved_image_actions, "gallery drawing first open omits Compare and Use Flattened Image");
        assert_eq!(std::fs::read(&changed_capy).unwrap(), bytes_before, "first open must not write the .capy");
        assert_eq!(std::fs::metadata(&changed_capy).unwrap().modified().unwrap(), mtime_before);

        owner.dispatch(UiAction::ImportReport { action: layer_ui::ImportReportAction::Close { id: report.id } });
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
        }));

        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::OpenDrawing { target: changed_entry.id.clone() },
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Canvas
        }));
        assert!(owner.session().import_report_view().is_none(), "second open must not auto-show the import report again");

        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
        }));
        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::OpenImportReport { target: changed_entry.id.clone() },
        });
        assert!(
            settle_until(&mut owner, |owner| {
                owner.runtime().gallery.state.screen == ScreenMode::Canvas
                    && owner.session().import_report_view().is_some()
            }),
            "screen={:?} report={:?} doc_report={:?} err={:?} seen={:?}",
            owner.runtime().gallery.state.screen,
            owner.session().import_report_view().is_some(),
            owner.session().engine().document().import_report().map(|r| (r.is_clean(), r.items.len())),
            owner.session().state().host_error,
            owner.runtime().gallery.seen_import_reports.seen,
        );

        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
        }));
        owner.hold_lane("capy-gallery-import", true);
        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::local(&changed_psd), FileHandle::local(&clean_psb)],
            target: layer_ui::FileDropTarget::Gallery,
            position_logical: [400.0, 400.0],
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.import_progress.is_some()
        }));
        owner.dispatch(UiAction::Gallery { action: GalleryAction::CancelImport });
        owner.hold_lane("capy-gallery-import", false);
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.import_summary.is_some()
                && owner.runtime().gallery.state.import_progress.is_none()
        }));
        assert!(owner.runtime().gallery.state.import_summary.as_ref().unwrap().result.cancelled);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::ImportSummaryClose });

        owner.hold_lane("capy-gallery-import", true);
        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::local(&changed_psd), FileHandle::local(&clean_psb)],
            target: layer_ui::FileDropTarget::Gallery,
            position_logical: [400.0, 400.0],
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.import_progress.is_some()
        }));
        owner.dispatch(UiAction::Gallery { action: GalleryAction::ReturnToCanvas });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Canvas
                && owner.runtime().gallery.state.import_progress.is_some()
        }));
        owner.hold_lane("capy-gallery-import", false);
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.import_progress.is_none()
                && owner.runtime().gallery.state.import_summary.is_some()
        }));
        assert_eq!(owner.runtime().gallery.state.screen, ScreenMode::Canvas);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
                && owner.runtime().gallery.state.import_summary.is_some()
        }));

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gallery_single_psd_import_opens_with_compare_and_opened_psd_first_save_offers_export_psd() {
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let (dir, roots) = temp_roots("m4-single-and-first-save");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();

        let imported_psd = dir.join("FromDrawings.psd");
        let opened_psd = dir.join("OpenedDirectly.psd");
        write_test_psd_with_changes(&imported_psd);
        write_test_psd_with_changes(&opened_psd);
        let original_opened_bytes = std::fs::read(&opened_psd).unwrap();

        let mut owner = OwnerFixture::with_gallery(
            [1280, 800],
            roots.clone(),
            make_recovery_backend(&primary, &fallback, &cache, true),
        );
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        owner.worker.complete_launch_frame();
        owner.settle(64);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
        }));

        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::local(&imported_psd)],
            target: layer_ui::FileDropTarget::Gallery,
            position_logical: [400.0, 400.0],
        });
        assert!(
            settle_until(&mut owner, |owner| {
                owner.runtime().gallery.state.screen == ScreenMode::Canvas
                    && owner.session().import_report_view().is_some()
            }),
            "screen={:?} report={:?} doc_report={:?} err={:?} seen={:?}",
            owner.runtime().gallery.state.screen,
            owner.session().import_report_view().is_some(),
            owner.session().engine().document().import_report().map(|r| (r.is_clean(), r.items.len())),
            owner.session().state().host_error,
            owner.runtime().gallery.seen_import_reports.seen,
        );
        assert!(
            owner.session().import_report_view().unwrap().has_saved_image_actions,
            "single PSD imported via Drawings opens with Compare and Use Flattened Image"
        );
        assert_eq!(capy_files_in(&primary).len(), 1);

        let (tx, rx) = std::sync::mpsc::channel();
        owner.send(OwnerMsg::OpenPath(opened_psd.clone(), tx));
        let received = std::cell::RefCell::new(None);
        assert!(settle_until(&mut owner, |_| {
            if received.borrow().is_none()
                && let Ok(res) = rx.try_recv()
            {
                *received.borrow_mut() = Some(res);
            }
            received.borrow().is_some()
        }));
        received.into_inner().unwrap().expect("OpenPath PSD");
        let report_id = owner.session().import_report_view().unwrap().id;
        owner.dispatch(UiAction::ImportReport { action: layer_ui::ImportReportAction::Close { id: report_id } });

        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        assert!(
            settle_until(&mut owner, |owner| {
                owner
                    .session()
                    .state()
                    .notice
                    .as_ref()
                    .is_some_and(|n| n.actions.iter().any(|a| a.id == layer_ui::NoticeActionId::ExportPsd))
            }),
            "origin={:?} notice={:?} tab={:?} err={:?} capy_count={}",
            owner.session().state().document_file.origin,
            owner.session().state().notice,
            owner.runtime().gallery.tabs.get(&owner.runtime().drawing_tabs.selected()).map(|t| (t.saved_ref(), &t.psd_first_save_source, t.pending_psd_first_save_notice)),
            owner.session().state().host_error,
            capy_files_in(&primary).len(),
        );
        assert_eq!(
            std::fs::read(&opened_psd).unwrap(),
            original_opened_bytes,
            "source PSD must never be modified"
        );
        let notice_id = owner.session().state().notice.as_ref().unwrap().id;
        owner.dispatch(UiAction::Notice {
            id: notice_id,
            accept: true,
            action: Some(layer_ui::NoticeActionId::ExportPsd),
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().state().requests.iter().any(|r| {
                owner.session().export_dialog_view(r.id).is_ok()
            })
        }));
        let export_req_name = owner
            .session()
            .state()
            .requests
            .iter()
            .find_map(|r| match owner.session().document_request(r.id).ok()? {
                layer_ui::DocumentRequest::Export { name, initial_format, .. } => {
                    Some((name.clone(), *initial_format))
                }
                _ => None,
            })
            .expect("Export PSD request");
        assert_eq!(export_req_name.1, Some(layer_ui::ExportFormat::Psd));
        assert_ne!(export_req_name.0, "OpenedDirectly.psd", "Export PSD must suggest a new filename");
        assert!(export_req_name.0.ends_with(".psd"));

        if let Some(notice) = owner.session().state().notice.as_ref() {
            let id = notice.id;
            owner.dispatch(UiAction::Notice { id, accept: false, action: None });
        }
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().state().layers.len() >= 3
        }));
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        assert!(settle_until(&mut owner, |owner| {
            !owner.runtime().gallery_has_pending_flush_writes()
        }));
        assert!(
            owner
                .session()
                .state()
                .notice
                .as_ref()
                .is_none_or(|n| !n.actions.iter().any(|a| a.id == layer_ui::NoticeActionId::ExportPsd)),
            "second Save must not repeat the First Save PSD notice"
        );

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn m4_fixes_outside_rename_does_not_reshow_seen_import_report() {
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let (dir, roots) = temp_roots("m4-outside-rename-seen-report");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();

        let source_psd = dir.join("Original.psd");
        let dummy_txt = dir.join("Notes.txt");
        write_test_psd_with_changes(&source_psd);
        std::fs::write(&dummy_txt, b"ignore").unwrap();

        let mut owner = OwnerFixture::with_gallery(
            [1280, 800],
            roots.clone(),
            make_recovery_backend(&primary, &fallback, &cache, true),
        );
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        owner.worker.complete_launch_frame();
        owner.settle(64);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
        }));

        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::local(&source_psd), FileHandle::local(&dummy_txt)],
            target: layer_ui::FileDropTarget::Gallery,
            position_logical: [400.0, 400.0],
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.import_summary.is_some()
                && owner.runtime().gallery.state.import_progress.is_none()
        }));
        owner.dispatch(UiAction::Gallery { action: GalleryAction::ImportSummaryClose });

        let first_ref = owner
            .runtime()
            .gallery
            .state
            .drawings
            .iter()
            .find(|d| d.name == "Original")
            .unwrap()
            .id
            .clone();

        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::OpenDrawing { target: first_ref },
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Canvas
                && owner.session().import_report_view().is_some()
        }));
        let doc_id = owner.session().engine().document().scene().artwork().id;
        let report_id = owner.session().import_report_view().unwrap().id;
        owner.dispatch(UiAction::ImportReport { action: layer_ui::ImportReportAction::Close { id: report_id } });
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
        }));

        let original_capy = capy_files_in(&primary).into_iter().next().expect("imported capy");
        let renamed_capy = primary.join("RenamedOutside.capy");
        std::fs::rename(&original_capy, &renamed_capy).unwrap();
        owner.send(OwnerMsg::GalleryWatched);
        assert!(settle_until(&mut owner, |owner| {
            owner
                .runtime()
                .gallery
                .state
                .drawings
                .iter()
                .any(|d| d.name == "RenamedOutside")
        }));

        let renamed_ref = owner
            .runtime()
            .gallery
            .state
            .drawings
            .iter()
            .find(|d| d.name == "RenamedOutside")
            .unwrap()
            .id
            .clone();
        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::OpenDrawing { target: renamed_ref },
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Canvas
                && owner.session().engine().document().scene().artwork().id == doc_id
        }));
        assert!(
            owner.session().import_report_view().is_none(),
            "outside rename must not re-show an already-seen import report"
        );

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn m4_fixes_damaged_capy_invalid_manifest_fails_import_and_cancelled_capy_never_publishes() {
        use ctk_runtime::services::{PlatformFile, ReadSeek};
        use std::io::{Cursor, Write};

        let (dir, roots) = temp_roots("m4-capy-damaged-and-cancel");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();
        let backend = make_recovery_backend(&primary, &fallback, &cache, true);
        let en = Localizer::shared(layer_ui::UiLanguage::English);

        let damaged_path = dir.join("BrokenManifest.capy");
        let broken_manifest = b"{not valid json";
        let crc32 = broken_manifest.iter().fold(0xffff_ffffu32, |mut crc, &byte| {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb8_8320u32 & 0u32.wrapping_sub(crc & 1));
            }
            crc
        }) ^ 0xffff_ffffu32;
        let mut zip_bytes = Vec::new();
        let mut cursor = Cursor::new(broken_manifest.as_slice());
        let mut members = [layer_core::package::archive::InputMember {
            name: "manifest.json",
            length: broken_manifest.len() as u64,
            crc32,
            input: &mut cursor,
        }];
        layer_core::package::archive::write_archive(&mut zip_bytes, &mut members, 64 * 1024 * 1024)
            .unwrap();
        std::fs::write(&damaged_path, &zip_bytes).unwrap();
        let damaged_err = import_capy_file(
            backend.as_ref(),
            &FileHandle::local(&damaged_path),
            &FolderId::primary(),
            None,
            "BrokenManifest",
            "TestDevice",
            &en,
            &AtomicBool::new(false),
        );
        assert!(matches!(damaged_err, Err(ImportFileError::File(_))));
        assert!(capy_files_in(&primary).is_empty());

        let valid_doc = layer_core::Document::new(
            PortableId::random(),
            64,
            64,
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        let capture = layer_core::Editor::new(valid_doc).capture(1, Default::default()).unwrap();
        let prepared = PreparedPackage::prepare(&capture, None, &AtomicBool::new(false)).unwrap();
        let mut valid_bytes = Vec::new();
        prepared.write(&mut valid_bytes, &AtomicBool::new(false)).unwrap();

        struct CancellingCopyFile {
            bytes: Vec<u8>,
            cancel: Arc<AtomicBool>,
            opens: Arc<std::sync::atomic::AtomicUsize>,
        }
        struct CancellingCopyReader {
            cursor: Cursor<Vec<u8>>,
            cancel: Arc<AtomicBool>,
            reads: usize,
        }
        impl Read for CancellingCopyReader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                self.reads += 1;
                if self.reads >= 2 {
                    self.cancel.store(true, Ordering::Release);
                }
                self.cursor.read(buf)
            }
        }
        impl Seek for CancellingCopyReader {
            fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
                self.cursor.seek(pos)
            }
        }
        impl PlatformFile for CancellingCopyFile {
            fn name(&self) -> &str { "CancelledCopy.capy" }
            fn uri(&self) -> &str { "mem:CancelledCopy.capy" }
            fn local_path(&self) -> Option<&Path> { None }
            fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> {
                self.opens.fetch_add(1, Ordering::Relaxed);
                Ok(Box::new(CancellingCopyReader {
                    cursor: Cursor::new(self.bytes.clone()),
                    cancel: Arc::clone(&self.cancel),
                    reads: 0,
                }))
            }
            fn write(&self) -> std::io::Result<Box<dyn Write + Send>> {
                Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "read-only"))
            }
        }

        let cancel = Arc::new(AtomicBool::new(false));
        let opens = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let handle = FileHandle::new(CancellingCopyFile {
            bytes: valid_bytes,
            cancel: Arc::clone(&cancel),
            opens: Arc::clone(&opens),
        });
        let cancelled_res = import_capy_file(
            backend.as_ref(),
            &handle,
            &FolderId::primary(),
            None,
            "CancelledCopy",
            "TestDevice",
            &en,
            &cancel,
        );
        assert!(matches!(cancelled_res, Err(ImportFileError::Cancelled)));
        assert_eq!(opens.load(Ordering::Relaxed), 1);
        assert!(
            std::fs::read_dir(&primary).unwrap().next().is_none(),
            "cancelled .capy copy must publish nothing and leave no staged file"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn m4_recheck_collision_during_publication_publishes_full_validated_drawing_under_next_name() {
        use ctk_runtime::services::{PlatformFile, ReadSeek};
        use std::io::{Cursor, Write};
        use std::sync::atomic::AtomicUsize;

        let (dir, roots) = temp_roots("m4-recheck-collision");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();
        let backend =
            ControlledGalleryBackend::new(make_recovery_backend(&primary, &fallback, &cache, true));
        let en = Localizer::shared(layer_ui::UiLanguage::English);

        let valid_doc = layer_core::Document::new(
            PortableId::random(),
            96,
            64,
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        let capture = layer_core::Editor::new(valid_doc).capture(1, Default::default()).unwrap();
        let prepared = PreparedPackage::prepare(&capture, None, &AtomicBool::new(false)).unwrap();
        let mut valid_bytes = Vec::new();
        prepared.write(&mut valid_bytes, &AtomicBool::new(false)).unwrap();

        struct SingleReadFile {
            bytes: Mutex<Option<Vec<u8>>>,
            opens: Arc<AtomicUsize>,
        }
        impl PlatformFile for SingleReadFile {
            fn name(&self) -> &str { "Collision.capy" }
            fn uri(&self) -> &str { "mem:Collision.capy" }
            fn local_path(&self) -> Option<&Path> { None }
            fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> {
                self.opens.fetch_add(1, Ordering::Relaxed);
                let data = self
                    .bytes
                    .lock()
                    .unwrap()
                    .take()
                    .ok_or_else(|| std::io::Error::other("source must never be reopened"))?;
                Ok(Box::new(Cursor::new(data)))
            }
            fn write(&self) -> std::io::Result<Box<dyn Write + Send>> {
                Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "read-only"))
            }
        }

        let primary_for_hook = primary.clone();
        let mut raced = false;
        backend.set_before_staged_rename(move || {
            if !raced {
                raced = true;
                std::fs::write(primary_for_hook.join("Collision.capy"), b"other-writer").unwrap();
            }
        });

        let opens = Arc::new(AtomicUsize::new(0));
        let handle = FileHandle::new(SingleReadFile {
            bytes: Mutex::new(Some(valid_bytes.clone())),
            opens: Arc::clone(&opens),
        });
        let imported = import_capy_file(
            backend.as_ref(),
            &handle,
            &FolderId::primary(),
            None,
            "Collision",
            "TestDevice",
            &en,
            &AtomicBool::new(false),
        )
        .expect("collision retry must reuse the validated staged file");

        assert_eq!(opens.load(Ordering::Relaxed), 1);
        assert_eq!(imported.name, "Collision 2");
        assert_eq!(std::fs::read(primary.join("Collision.capy")).unwrap(), b"other-writer");
        let published_bytes = std::fs::read(primary.join("Collision 2.capy")).unwrap();
        assert_eq!(published_bytes, valid_bytes);
        let backing = ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(published_bytes))).unwrap();
        assert!(matches!(
            open_package(backing, layer_core::ProjectLimits::default(), &AtomicBool::new(false))
                .unwrap(),
            OpenOutcome::Candidate { .. }
        ));
        let entries: Vec<_> = std::fs::read_dir(&primary)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            entries.iter().all(|name| !name.starts_with('.')),
            "no hidden staged files may remain: {entries:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn m4_recheck_cancel_between_sync_and_rename_publishes_nothing_and_leaves_no_staged_file() {
        let (dir, roots) = temp_roots("m4-recheck-cancel-before-rename");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();
        let backend =
            ControlledGalleryBackend::new(make_recovery_backend(&primary, &fallback, &cache, true));
        let en = Localizer::shared(layer_ui::UiLanguage::English);

        let valid_doc = layer_core::Document::new(
            PortableId::random(),
            64,
            64,
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        let capture = layer_core::Editor::new(valid_doc).capture(1, Default::default()).unwrap();
        let prepared = PreparedPackage::prepare(&capture, None, &AtomicBool::new(false)).unwrap();
        let capy_src = dir.join("SyncedThenCancelled.capy");
        let mut out = std::fs::File::create(&capy_src).unwrap();
        prepared.write(&mut out, &AtomicBool::new(false)).unwrap();
        drop(out);

        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_hook = Arc::clone(&cancel);
        backend.set_before_staged_rename(move || {
            cancel_hook.store(true, Ordering::Release);
        });

        let res = import_capy_file(
            backend.as_ref(),
            &FileHandle::local(&capy_src),
            &FolderId::primary(),
            None,
            "SyncedThenCancelled",
            "TestDevice",
            &en,
            &cancel,
        );
        assert!(matches!(res, Err(ImportFileError::Cancelled)));
        let remaining: Vec<_> = std::fs::read_dir(&primary)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            remaining.is_empty(),
            "cancel between sync and rename must publish nothing and leave no staged file: {remaining:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn low_storage_while_checking_a_streamed_drawing_stops_the_batch_before_the_next_file() {
        use ctk_runtime::services::{PlatformFile, ReadSeek};
        use std::sync::atomic::AtomicUsize;

        struct Pipe(std::io::Cursor<Vec<u8>>);
        impl Read for Pipe {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> { self.0.read(buf) }
        }
        impl Seek for Pipe {
            fn seek(&mut self, _: SeekFrom) -> std::io::Result<u64> { Err(std::io::ErrorKind::Unsupported.into()) }
        }
        struct ProviderPipe {
            name: &'static str,
            opens: Arc<AtomicUsize>,
        }
        impl PlatformFile for ProviderPipe {
            fn name(&self) -> &str { self.name }
            fn uri(&self) -> &str { self.name }
            fn local_path(&self) -> Option<&Path> { None }
            fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> {
                self.opens.fetch_add(1, Ordering::Relaxed);
                Ok(Box::new(Pipe(std::io::Cursor::new(layer_psd::procreate::test_support::test_procreate_sample()))))
            }
            fn write(&self) -> std::io::Result<Box<dyn std::io::Write + Send>> { Err(std::io::ErrorKind::Unsupported.into()) }
        }

        let (dir, roots) = temp_roots("pipe-batch-low-storage");
        let primary = dir.join("documents");
        std::fs::create_dir_all(&primary).unwrap();
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let backend = ControlledGalleryBackend::new(make_recovery_backend(&primary, &roots.fallback_gallery(), &roots.thumbnails(), true));
        let mut owner = OwnerFixture::with_gallery([1280, 800], roots.clone(), backend.clone());
        assert!(settle_until(&mut owner, |owner| matches!(owner.runtime().gallery.launch, Launch::Decided)));
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.screen == ScreenMode::Gallery));
        backend.set_storage_facts("pipe-batch-low-storage", Some(1024));

        let (first_opens, second_opens) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let files = vec![
            FileHandle::new(ProviderPipe { name: "frame.bin", opens: Arc::clone(&first_opens) }),
            FileHandle::new(ProviderPipe { name: "sketch.bin", opens: Arc::clone(&second_opens) }),
        ];
        owner.send(OwnerMsg::Gallery(GalleryReply(GalleryDone::ImportChosen(Ok(FileChoice::Selected(files)), MessageId::GALLERY_ERROR_IMPORT))));
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.import_summary.is_some()));

        let summary = owner.runtime().gallery.state.import_summary.as_ref().unwrap();
        let failed: Vec<_> = summary.result.files.iter().map(|outcome| match outcome {
            GalleryImportFileOutcome::Failed { file_name, reason } => (file_name.as_str(), reason.clone()),
            other => panic!("expected the batch to stop, got {other:?}"),
        }).collect();
        assert_eq!(failed.iter().map(|(name, _)| *name).collect::<Vec<_>>(), ["frame.bin", "sketch.bin"]);
        assert_eq!(failed[0].1, failed[1].1);
        assert_eq!((first_opens.load(Ordering::Relaxed), second_opens.load(Ordering::Relaxed)), (1, 0));

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn m4_recheck_pipe_backed_non_seekable_reader_imports_capy_and_psd() {
        use ctk_runtime::services::{PlatformFile, ReadSeek};
        use std::io::Write;
        use std::sync::atomic::AtomicUsize;

        let (dir, roots) = temp_roots("m4-recheck-pipe-provider");
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();
        let backend = make_recovery_backend(&primary, &fallback, &cache, true);
        let en = Localizer::shared(layer_ui::UiLanguage::English);

        struct NonSeekablePipeReader {
            data: Vec<u8>,
            pos: usize,
        }
        impl Read for NonSeekablePipeReader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let avail = (self.data.len() - self.pos).min(buf.len());
                buf[..avail].copy_from_slice(&self.data[self.pos..self.pos + avail]);
                self.pos += avail;
                Ok(avail)
            }
        }
        impl Seek for NonSeekablePipeReader {
            fn seek(&mut self, _pos: SeekFrom) -> std::io::Result<u64> {
                Err(std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "Illegal seek",
                ))
            }
        }
        struct PipePlatformFile {
            name: String,
            bytes: Mutex<Option<Vec<u8>>>,
            opens: Arc<AtomicUsize>,
        }
        impl PlatformFile for PipePlatformFile {
            fn name(&self) -> &str { &self.name }
            fn uri(&self) -> &str { &self.name }
            fn local_path(&self) -> Option<&Path> { None }
            fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> {
                self.opens.fetch_add(1, Ordering::Relaxed);
                let data = self
                    .bytes
                    .lock()
                    .unwrap()
                    .take()
                    .ok_or_else(|| std::io::Error::other("pipe stream can only be opened once"))?;
                Ok(Box::new(NonSeekablePipeReader { data, pos: 0 }))
            }
            fn write(&self) -> std::io::Result<Box<dyn Write + Send>> {
                Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "read-only"))
            }
        }

        let valid_doc = layer_core::Document::new(
            PortableId::random(),
            80,
            60,
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        let capture = layer_core::Editor::new(valid_doc).capture(1, Default::default()).unwrap();
        let prepared = PreparedPackage::prepare(&capture, None, &AtomicBool::new(false)).unwrap();
        let mut capy_bytes = Vec::new();
        prepared.write(&mut capy_bytes, &AtomicBool::new(false)).unwrap();

        let capy_opens = Arc::new(AtomicUsize::new(0));
        let capy_pipe = FileHandle::new(PipePlatformFile {
            name: "ProviderPipe.capy".into(),
            bytes: Mutex::new(Some(capy_bytes.clone())),
            opens: Arc::clone(&capy_opens),
        });
        let memory_budget = layer_core::MemoryBudget::process();
        let runtime = GalleryImportRuntime {
            worker: None,
            yielder: TurnYielder::immediate(),
            memory_budget: &memory_budget,
        };
        let cancel_capy = Arc::new(AtomicBool::new(false));
        let capy_result = pollster::block_on(import_single_gallery_file(
            backend.as_ref(),
            &capy_pipe,
            &FolderId::primary(),
            None,
            "Android",
            layer_host::photo_reader::local_layers,
            layer_ui::PhotoOpenPolicy::default(),
            None,
            &runtime,
            &en,
            &cancel_capy,
        ));
        match capy_result {
            SingleGalleryImportResult::Drawing { drawing, .. } => {
                assert_eq!(drawing.name, "ProviderPipe");
                assert_eq!(drawing.canvas_size, Some([80, 60]));
            }
            SingleGalleryImportResult::Failed { reason, .. } => {
                panic!("expected capy pipe import to succeed, failed: {reason}")
            }
            SingleGalleryImportResult::Cancelled => panic!("unexpected cancel on capy pipe import"),
            SingleGalleryImportResult::Psd { .. } => {
                panic!("expected Drawing result for capy pipe import, got Psd")
            }
        }
        assert_eq!(capy_opens.load(Ordering::Relaxed), 1);
        assert_eq!(std::fs::read(primary.join("ProviderPipe.capy")).unwrap(), capy_bytes);

        let psd_path = dir.join("ProviderPipe.psd");
        write_test_psd_with_changes(&psd_path);
        let psd_bytes = std::fs::read(&psd_path).unwrap();
        let psd_opens = Arc::new(AtomicUsize::new(0));
        let psd_pipe = FileHandle::new(PipePlatformFile {
            name: "ProviderPipe.psd".into(),
            bytes: Mutex::new(Some(psd_bytes)),
            opens: Arc::clone(&psd_opens),
        });
        let cancel_psd = Arc::new(AtomicBool::new(false));
        let psd_result = pollster::block_on(import_single_gallery_file(
            backend.as_ref(),
            &psd_pipe,
            &FolderId::primary(),
            None,
            "Android",
            layer_host::photo_reader::local_layers,
            layer_ui::PhotoOpenPolicy::default(),
            None,
            &runtime,
            &en,
            &cancel_psd,
        ));
        match psd_result {
            SingleGalleryImportResult::Psd {
                saved,
                has_import_report,
                ..
            } => {
                assert_eq!(saved.name, "ProviderPipe 2");
                assert!(has_import_report);
            }
            SingleGalleryImportResult::Failed { reason, .. } => {
                panic!("expected psd pipe import to succeed, failed: {reason}")
            }
            SingleGalleryImportResult::Cancelled => panic!("unexpected cancel on psd pipe import"),
            SingleGalleryImportResult::Drawing { .. } => {
                panic!("expected Psd result for psd pipe import, got Drawing")
            }
        }
        assert_eq!(psd_opens.load(Ordering::Relaxed), 1);

        for batch in [false, true] {
            let opens = Arc::new(AtomicUsize::new(0));
            let procreate_pipe = FileHandle::new(PipePlatformFile {
                name: "frame.bin".into(),
                bytes: Mutex::new(Some(layer_psd::procreate::test_support::test_procreate_sample())),
                opens: Arc::clone(&opens),
            });
            let cancel = Arc::new(AtomicBool::new(false));
            if batch {
                let step = pollster::block_on(import_batch_gallery_file(
                    backend.as_ref(), &procreate_pipe, &FolderId::primary(), None, "Android", layer_host::photo_reader::local_layers,
                    layer_ui::PhotoOpenPolicy::default(), None, &runtime, &en, &cancel,
                ));
                let BatchFileStep::Done { outcome, drawing: Some(drawing), .. } = step else { panic!("batch pipe import stopped") };
                assert!(matches!(outcome, GalleryImportFileOutcome::ImportedClean { .. } | GalleryImportFileOutcome::ImportedWithChanges { .. }), "{outcome:?}");
                assert_eq!(drawing.canvas_size, Some([16, 16]));
                assert_eq!(capy_layer_count(&primary.join(format!("{}.capy", drawing.name))), 2);
            } else {
                let result = pollster::block_on(import_single_gallery_file(
                    backend.as_ref(), &procreate_pipe, &FolderId::primary(), None, "Android", layer_host::photo_reader::local_layers,
                    layer_ui::PhotoOpenPolicy::default(), None, &runtime, &en, &cancel,
                ));
                let SingleGalleryImportResult::Psd { saved, canvas_size, .. } = result else { panic!("expected an editable Procreate drawing") };
                assert_eq!(canvas_size, [16, 16]);
                assert_eq!(capy_layer_count(&primary.join(format!("{}.capy", saved.name))), 2);
            }
            assert_eq!(opens.load(Ordering::Relaxed), 1, "batch {batch}");
        }

        const TINY_PNG: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x02, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x72, 0xb6, 0x0d, 0x24, 0x00, 0x00, 0x00, 0x11, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0, 0x1f, 0x84, 0x19, 0x60, 0x0c, 0x00, 0x47, 0xca,
            0x07, 0xf9, 0x67, 0x59, 0x6e, 0xb7, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44,
            0xae, 0x42, 0x60, 0x82,
        ];
        let png_single_opens = Arc::new(AtomicUsize::new(0));
        let png_single_pipe = FileHandle::new(PipePlatformFile {
            name: "ProviderPhoto.png".into(),
            bytes: Mutex::new(Some(TINY_PNG.to_vec())),
            opens: Arc::clone(&png_single_opens),
        });
        let png_single = pollster::block_on(import_single_gallery_file(
            backend.as_ref(),
            &png_single_pipe,
            &FolderId::primary(),
            None,
            "Android",
            layer_host::photo_reader::local_layers,
            layer_ui::PhotoOpenPolicy::default(),
            None,
            &runtime,
            &en,
            &Arc::new(AtomicBool::new(false)),
        ));
        assert!(matches!(png_single, SingleGalleryImportResult::Drawing { ref drawing, .. } if drawing.canvas_size == Some([2, 2])));
        assert_eq!(png_single_opens.load(Ordering::Relaxed), 1);

        let png_batch_opens = Arc::new(AtomicUsize::new(0));
        let png_batch_pipe = FileHandle::new(PipePlatformFile {
            name: "ProviderPhotoBatch.png".into(),
            bytes: Mutex::new(Some(TINY_PNG.to_vec())),
            opens: Arc::clone(&png_batch_opens),
        });
        let png_batch = pollster::block_on(import_batch_gallery_file(
            backend.as_ref(),
            &png_batch_pipe,
            &FolderId::primary(),
            None,
            "Android",
            layer_host::photo_reader::local_layers,
            layer_ui::PhotoOpenPolicy::default(),
            None,
            &runtime,
            &en,
            &Arc::new(AtomicBool::new(false)),
        ));
        assert!(matches!(png_batch, BatchFileStep::Done { outcome: GalleryImportFileOutcome::ImportedClean { .. }, .. }));
        assert_eq!(png_batch_opens.load(Ordering::Relaxed), 1);

        let entries: Vec<_> = std::fs::read_dir(&primary)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            entries.iter().all(|name| !name.starts_with('.')),
            "pipe imports must leave no staged files behind: {entries:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn m4_fixes_non_local_capy_over_limit_and_oversized_psb_refused_before_full_read() {
        use ctk_runtime::services::{PlatformFile, ReadSeek};
        use std::io::Write;
        use std::sync::atomic::AtomicUsize;

        let (dir, roots) = temp_roots("m4-memory-before-admission");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();
        let backend = make_recovery_backend(&primary, &fallback, &cache, true);
        let en = Localizer::shared(layer_ui::UiLanguage::English);

        struct HugeSeekReader {
            reported_len: u64,
            pos: u64,
            reads: Arc<AtomicUsize>,
        }
        impl Read for HugeSeekReader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let remaining = self.reported_len.saturating_sub(self.pos);
                let n = (buf.len() as u64).min(remaining) as usize;
                for (i, byte) in buf[..n].iter_mut().enumerate() {
                    let at = self.pos + i as u64;
                    *byte = match at {
                        0 => b'P',
                        1 => b'K',
                        2 => 0x03,
                        3 => 0x04,
                        _ => 0xAA,
                    };
                }
                self.pos += n as u64;
                self.reads.fetch_add(n, Ordering::Relaxed);
                Ok(n)
            }
        }
        impl Seek for HugeSeekReader {
            fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
                let next = match pos {
                    SeekFrom::Start(offset) => Some(offset),
                    SeekFrom::End(delta) => self.reported_len.checked_add_signed(delta),
                    SeekFrom::Current(delta) => self.pos.checked_add_signed(delta),
                }
                .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "seek"))?;
                self.pos = next;
                Ok(next)
            }
        }
        struct HugeNonLocalCapy {
            reads: Arc<AtomicUsize>,
        }
        impl PlatformFile for HugeNonLocalCapy {
            fn name(&self) -> &str { "Giant.capy" }
            fn uri(&self) -> &str { "mem:Giant.capy" }
            fn local_path(&self) -> Option<&Path> { None }
            fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> {
                Ok(Box::new(HugeSeekReader {
                    reported_len: u64::MAX / 2,
                    pos: 0,
                    reads: Arc::clone(&self.reads),
                }))
            }
            fn write(&self) -> std::io::Result<Box<dyn Write + Send>> {
                Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "read-only"))
            }
        }

        let capy_reads = Arc::new(AtomicUsize::new(0));
        let giant_capy = FileHandle::new(HugeNonLocalCapy { reads: Arc::clone(&capy_reads) });
        let capy_res = import_capy_file(
            backend.as_ref(),
            &giant_capy,
            &FolderId::primary(),
            None,
            "Giant",
            "TestDevice",
            &en,
            &AtomicBool::new(false),
        );
        match capy_res {
            Err(ImportFileError::Storage { reason, .. }) => {
                assert_eq!(reason, layer_core::package::storage_budget::STORAGE_UNAVAILABLE);
            }
            Err(other) => panic!("expected storage budget refusal for oversized seekable capy, got {other:?}"),
            Ok(_) => panic!("oversized seekable capy must not import"),
        }
        assert_eq!(capy_reads.load(Ordering::Relaxed), 0);

        struct NonSeekableZipStream {
            total_len: usize,
            pos: usize,
            bytes_read: Arc<AtomicUsize>,
        }
        impl Read for NonSeekableZipStream {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = (self.total_len - self.pos).min(buf.len());
                for (i, byte) in buf[..n].iter_mut().enumerate() {
                    let at = self.pos + i;
                    *byte = match at {
                        0 => b'P',
                        1 => b'K',
                        2 => 0x03,
                        3 => 0x04,
                        _ => 0x55,
                    };
                }
                self.pos += n;
                self.bytes_read.fetch_add(n, Ordering::Relaxed);
                Ok(n)
            }
        }
        impl Seek for NonSeekableZipStream {
            fn seek(&mut self, _pos: SeekFrom) -> std::io::Result<u64> {
                Err(std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "Illegal seek",
                ))
            }
        }
        struct StreamingZipFile {
            total_len: usize,
            bytes_read: Arc<AtomicUsize>,
        }
        impl PlatformFile for StreamingZipFile {
            fn name(&self) -> &str { "EndlessPipe.capy" }
            fn uri(&self) -> &str { "content://provider/endless" }
            fn local_path(&self) -> Option<&Path> { None }
            fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> {
                Ok(Box::new(NonSeekableZipStream {
                    total_len: self.total_len,
                    pos: 0,
                    bytes_read: Arc::clone(&self.bytes_read),
                }))
            }
            fn write(&self) -> std::io::Result<Box<dyn Write + Send>> {
                Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "read-only"))
            }
        }

        let tight_backend = ControlledGalleryBackend::new(Arc::clone(&backend));
        let tight_scope = format!("test-capy-stage-{}", PortableId::random());
        tight_backend.set_storage_facts(
            tight_scope,
            Some(layer_core::package::storage_budget::RESERVE_HEADROOM + 256 * 1024),
        );
        let pipe_reads = Arc::new(AtomicUsize::new(0));
        let pipe_capy = FileHandle::new(StreamingZipFile {
            total_len: 2 * 1024 * 1024,
            bytes_read: Arc::clone(&pipe_reads),
        });
        let pipe_res = import_capy_file(
            tight_backend.as_ref(),
            &pipe_capy,
            &FolderId::primary(),
            None,
            "EndlessPipe",
            "TestDevice",
            &en,
            &AtomicBool::new(false),
        );
        match pipe_res {
            Err(ImportFileError::Storage { reason, .. }) => {
                assert_eq!(reason, layer_core::package::storage_budget::STORAGE_UNAVAILABLE);
            }
            Err(other) => panic!("expected storage budget refusal for streaming capy over reserved space, got {other:?}"),
            Ok(_) => panic!("streaming capy over reserved space must not import"),
        }
        assert!(
            pipe_reads.load(Ordering::Relaxed) <= 384 * 1024,
            "streaming capy must stop at storage budget, read {} bytes",
            pipe_reads.load(Ordering::Relaxed)
        );
        let remaining: Vec<_> = std::fs::read_dir(&primary)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            remaining.is_empty(),
            "refused streaming capy must remove its staged file and publish nothing: {remaining:?}"
        );

        let mut fake_psb = vec![0u8; 4 * 1024 * 1024];
        fake_psb[0..4].copy_from_slice(b"8BPS");
        fake_psb[4..6].copy_from_slice(&2u16.to_be_bytes());
        fake_psb[12..14].copy_from_slice(&4u16.to_be_bytes());
        let oversized = layer_core::MAX_EXTENT + 1;
        fake_psb[14..18].copy_from_slice(&oversized.to_be_bytes());
        fake_psb[18..22].copy_from_slice(&oversized.to_be_bytes());
        fake_psb[22..24].copy_from_slice(&8u16.to_be_bytes());
        fake_psb[24..26].copy_from_slice(&3u16.to_be_bytes());

        struct CountingPsbReader {
            data: Vec<u8>,
            pos: u64,
            bytes_read: Arc<AtomicUsize>,
        }
        impl Read for CountingPsbReader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let start = usize::try_from(self.pos).unwrap_or(self.data.len()).min(self.data.len());
                let avail = (self.data.len() - start).min(buf.len());
                buf[..avail].copy_from_slice(&self.data[start..start + avail]);
                self.pos += avail as u64;
                self.bytes_read.fetch_add(avail, Ordering::Relaxed);
                Ok(avail)
            }
        }
        impl Seek for CountingPsbReader {
            fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
                let next = match pos {
                    SeekFrom::Start(offset) => Some(offset),
                    SeekFrom::End(delta) => (self.data.len() as u64).checked_add_signed(delta),
                    SeekFrom::Current(delta) => self.pos.checked_add_signed(delta),
                }
                .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "seek"))?;
                self.pos = next;
                Ok(next)
            }
        }
        struct CountingPsbFile {
            data: Vec<u8>,
            bytes_read: Arc<AtomicUsize>,
        }
        impl PlatformFile for CountingPsbFile {
            fn name(&self) -> &str { "Huge.psb" }
            fn uri(&self) -> &str { "mem:Huge.psb" }
            fn local_path(&self) -> Option<&Path> { None }
            fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> {
                Ok(Box::new(CountingPsbReader {
                    data: self.data.clone(),
                    pos: 0,
                    bytes_read: Arc::clone(&self.bytes_read),
                }))
            }
            fn write(&self) -> std::io::Result<Box<dyn Write + Send>> {
                Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "read-only"))
            }
        }

        let psb_reads = Arc::new(AtomicUsize::new(0));
        let giant_psb = FileHandle::new(CountingPsbFile {
            data: fake_psb,
            bytes_read: Arc::clone(&psb_reads),
        });
        let psb_res = import_psd_as_capy(
            backend.as_ref(),
            &giant_psb,
            &FolderId::primary(),
            None,
            "Huge",
            "TestDevice",
            None,
            &en,
            &AtomicBool::new(false),
        );
        assert!(matches!(psb_res, Err(ImportFileError::File(_))));
        assert!(
            psb_reads.load(Ordering::Relaxed) < 64 * 1024,
            "oversized PSB should be rejected before buffering 4 MiB, read {}",
            psb_reads.load(Ordering::Relaxed)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn m4_fixes_second_drop_queues_separate_batch_and_finished_drawing_opens_during_batch() {
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let (dir, roots) = temp_roots("m4-queue-and-open-during-batch");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();

        let existing_doc = layer_core::Document::new(
            PortableId::random(),
            32,
            32,
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        let capture = layer_core::Editor::new(existing_doc).capture(1, Default::default()).unwrap();
        let prepared = PreparedPackage::prepare(&capture, None, &AtomicBool::new(false)).unwrap();
        let mut existing_bytes = Vec::new();
        prepared.write(&mut existing_bytes, &AtomicBool::new(false)).unwrap();
        std::fs::write(primary.join("Existing.capy"), &existing_bytes).unwrap();

        let batch1_a = dir.join("Batch1A.psd");
        let batch1_b = dir.join("Batch1B.psd");
        let batch2_a = dir.join("Batch2A.psd");
        let batch2_b = dir.join("Batch2B.psd");
        write_test_psd_with_changes(&batch1_a);
        write_test_psd_with_changes(&batch1_b);
        write_test_psd_with_changes(&batch2_a);
        write_test_psd_with_changes(&batch2_b);

        let mut owner = OwnerFixture::with_gallery(
            [1280, 800],
            roots.clone(),
            make_recovery_backend(&primary, &fallback, &cache, true),
        );
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
                && owner.runtime().gallery.state.drawings.len() == 1
        }));
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        owner.worker.complete_launch_frame();
        owner.settle(64);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
        }));

        let existing_ref = owner.runtime().gallery.state.drawings[0].id.clone();

        owner.hold_lane("capy-gallery-import", true);
        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::local(&batch1_a), FileHandle::local(&batch1_b)],
            target: layer_ui::FileDropTarget::Gallery,
            position_logical: [400.0, 400.0],
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.import_progress.is_some()
        }));
        let first_batch_id = owner
            .runtime()
            .gallery
            .state
            .import_progress
            .as_ref()
            .unwrap()
            .batch_id;

        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::OpenDrawing { target: existing_ref },
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Canvas
        }));

        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
        }));
        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::EnterStack { name: "Studies".into() },
        });
        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::local(&batch2_a), FileHandle::local(&batch2_b)],
            target: layer_ui::FileDropTarget::Gallery,
            position_logical: [400.0, 400.0],
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.queued_imports.len() == 1
        }));
        assert_eq!(
            owner.runtime().gallery.state.import_progress.as_ref().unwrap().batch_id,
            first_batch_id,
            "second drop must queue instead of overwriting the active batch"
        );
        assert_eq!(owner.runtime().gallery.queued_imports.len(), 1);

        owner.hold_lane("capy-gallery-import", false);
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.active_import.is_none()
                && owner.runtime().gallery.queued_imports.is_empty()
                && owner.runtime().gallery.state.import_progress.is_none()
                && owner.runtime().gallery.state.import_summary.is_some()
                && !owner.runtime().gallery.queued_import_summaries.is_empty()
        }));
        let first_summary = owner.runtime().gallery.state.import_summary.as_ref().unwrap();
        assert_eq!(first_summary.result.imported_count(), 2);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::ImportSummaryClose });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.import_summary.is_some()
                && owner.runtime().gallery.queued_import_summaries.is_empty()
        }));
        let second_summary = owner.runtime().gallery.state.import_summary.as_ref().unwrap();
        assert_eq!(second_summary.result.imported_count(), 2);
        assert!(primary.join("Studies/Batch2A.capy").exists());
        assert!(primary.join("Studies/Batch2B.capy").exists());
        assert!(primary.join("Batch1A.capy").exists());
        assert!(primary.join("Batch1B.capy").exists());

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn m4_fixes_single_psd_exposes_progress_and_cancel_and_cancels_cleanly() {
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let (dir, roots) = temp_roots("m4-single-psd-cancel");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();

        let single_psd = dir.join("LargeSingle.psd");
        write_test_psd_with_changes(&single_psd);

        let mut owner = OwnerFixture::with_gallery(
            [1280, 800],
            roots.clone(),
            make_recovery_backend(&primary, &fallback, &cache, true),
        );
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        owner.worker.complete_launch_frame();
        owner.settle(64);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
        }));

        owner.hold_lane("capy-gallery-import", true);
        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::local(&single_psd)],
            target: layer_ui::FileDropTarget::Gallery,
            position_logical: [400.0, 400.0],
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.import_progress.as_ref().is_some_and(|p| p.total == 1)
                && owner.runtime().gallery.state.pending_drawings.iter().any(|d| d.importing)
        }));
        owner.dispatch(UiAction::Gallery { action: GalleryAction::CancelImport });
        owner.hold_lane("capy-gallery-import", false);
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.active_import.is_none()
                && owner.runtime().gallery.state.import_progress.is_none()
                && owner.runtime().gallery.state.pending_drawings.iter().all(|d| !d.importing)
        }));
        assert_eq!(owner.runtime().gallery.state.screen, ScreenMode::Gallery);
        assert!(capy_files_in(&primary).is_empty());

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn m4_fixes_storage_failure_carries_reason_to_remaining_rows() {
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let (dir, roots) = temp_roots("m4-storage-failure-reason");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();

        let psd_a = dir.join("A.psd");
        let psd_b = dir.join("B.psd");
        let psd_c = dir.join("C.psd");
        write_test_psd_with_changes(&psd_a);
        write_test_psd_with_changes(&psd_b);
        write_test_psd_with_changes(&psd_c);

        let ro_backend: Arc<dyn GalleryBackend> = Arc::new(
            layer_host::gallery::NativeGalleryBackend::new(
                vec![
                    layer_host::gallery::GalleryFolderRoot {
                        id: FolderId::primary(),
                        role: layer_ui::gallery::FolderRole::Primary,
                        kind: layer_ui::gallery::GalleryFolderKind::Documents { folder_name: None },
                        path: primary.clone(),
                        access_override: Some(GalleryAccessState::ReadOnly),
                    },
                    layer_host::gallery::GalleryFolderRoot {
                        id: FolderId::fallback(),
                        role: layer_ui::gallery::FolderRole::Fallback,
                        kind: layer_ui::gallery::GalleryFolderKind::OnDevice,
                        path: fallback.clone(),
                        access_override: Some(GalleryAccessState::ReadOnly),
                    },
                ],
                layer_host::gallery::ThumbnailCache::new(cache.clone()),
            ),
        );

        let mut owner = OwnerFixture::with_gallery([1280, 800], roots.clone(), ro_backend);
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        owner.worker.complete_launch_frame();
        owner.settle(64);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
        }));

        owner.send(OwnerMsg::FileDrop {
            files: vec![
                FileHandle::local(&psd_a),
                FileHandle::local(&psd_b),
                FileHandle::local(&psd_c),
            ],
            target: layer_ui::FileDropTarget::Gallery,
            position_logical: [400.0, 400.0],
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.import_summary.is_some()
        }));
        let result = &owner.runtime().gallery.state.import_summary.as_ref().unwrap().result;
        assert!(!result.cancelled);
        assert_eq!(result.files.len(), 3);
        for (expected, outcome) in ["A.psd", "B.psd", "C.psd"].iter().zip(&result.files) {
            match outcome {
                GalleryImportFileOutcome::Failed { file_name, reason } => {
                    assert_eq!(file_name, expected);
                    assert!(!reason.is_empty());
                }
                other => panic!("expected storage failure row for {expected}, got {other:?}"),
            }
        }

        let completed_ref = GalleryRef {
            folder: FolderId::primary(),
            entry: GalleryEntryId::new("A.capy").unwrap(),
        };
        let recorded = Mutex::new(vec![GalleryImportFileOutcome::ImportedClean {
            target: completed_ref.clone(),
            name: "A".into(),
        }]);
        let names = vec!["A.psd".into(), "B.psd".into(), "C.psd".into()];
        let (worker_failed, _) = settle_batch_import_outcome(
            Outcome::Failed("Worker crashed".into()),
            &recorded,
            &names,
        );
        assert_eq!(worker_failed.files.len(), 3);
        assert_eq!(
            worker_failed.files[0],
            GalleryImportFileOutcome::ImportedClean {
                target: completed_ref,
                name: "A".into(),
            }
        );
        assert_eq!(
            worker_failed.files[1],
            GalleryImportFileOutcome::Failed {
                file_name: "B.psd".into(),
                reason: "Worker crashed".into(),
            }
        );
        assert_eq!(
            worker_failed.files[2],
            GalleryImportFileOutcome::Failed {
                file_name: "C.psd".into(),
                reason: "Worker crashed".into(),
            }
        );

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn m4_fixes_first_save_notice_survives_restart_before_first_save() {
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let (dir, roots) = temp_roots("m4-first-save-survives-restart");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();

        let psd_path = dir.join("RestartPoster.psd");
        write_test_psd_with_changes(&psd_path);

        {
            let mut run1 = OwnerFixture::with_gallery(
                [1200, 800],
                roots.clone(),
                make_recovery_backend(&primary, &fallback, &cache, true),
            );
            assert!(settle_until(&mut run1, |owner| {
                matches!(owner.runtime().gallery.launch, Launch::Decided)
                    && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_ready())
            }));
            let (tx, rx) = std::sync::mpsc::channel();
            run1.send(OwnerMsg::OpenPath(psd_path.clone(), tx));
            let received = std::cell::RefCell::new(None);
            assert!(settle_until(&mut run1, |_| {
                if received.borrow().is_none()
                    && let Ok(res) = rx.try_recv()
                {
                    *received.borrow_mut() = Some(res);
                }
                received.borrow().is_some()
            }));
            received.into_inner().unwrap().expect("PSD open must succeed");
            let report_id = run1.session().import_report_view().unwrap().id;
            run1.dispatch(UiAction::ImportReport { action: layer_ui::ImportReportAction::Close { id: report_id } });
            assert_eq!(run1.session().pending_import_source(), Some("RestartPoster.psd"));
            assert!(run1.session().pending_import_mark_seen());
            wait_recovery_current(&mut run1, &roots, 1);
            drop(run1);
        }

        {
            let mut run2 = OwnerFixture::with_gallery(
                [1200, 800],
                roots.clone(),
                make_recovery_backend(&primary, &fallback, &cache, true),
            );
            assert!(settle_until(&mut run2, |owner| {
                matches!(owner.runtime().gallery.launch, Launch::Decided)
                    && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_idle())
                    && owner.session().is_pending_import()
            }));
            run2.report_launch_presented();
            run2.settle(64);
            assert_eq!(run2.session().pending_import_source(), Some("RestartPoster.psd"));
            run2.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
            assert!(
                settle_until(&mut run2, |owner| {
                    owner
                        .session()
                        .state()
                        .notice
                        .as_ref()
                        .is_some_and(|n| n.actions.iter().any(|a| a.id == layer_ui::NoticeActionId::ExportPsd))
                }),
                "origin={:?} notice={:?} tab={:?} err={:?} capy_count={} screen={:?} pending_src={:?}",
                run2.session().state().document_file.origin,
                run2.session().state().notice,
                run2.runtime().gallery.tabs.get(&run2.runtime().drawing_tabs.selected()).map(|t| (t.saved_ref(), &t.psd_first_save_source, t.pending_psd_first_save_notice)),
                run2.session().state().host_error,
                capy_files_in(&primary).len(),
                run2.runtime().gallery.state.screen,
                run2.session().pending_import_source(),
            );
            assert_eq!(capy_files_in(&primary).len(), 1);
            assert!(!run2.runtime().gallery.seen_import_reports.seen.is_empty());
            drop(run2);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pending_psd_returning_to_tab_before_first_save_finishes_keeps_drawing_and_raises_notice() {
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let (dir, roots) = temp_roots("pending-psd-return-before-first-save");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();
        let backend = ControlledGalleryBackend::new(make_recovery_backend(&primary, &fallback, &cache, true));

        let psd_path = dir.join("SwitchPoster.psd");
        write_test_psd_with_changes(&psd_path);

        let mut owner = OwnerFixture::with_gallery([1200, 800], roots, backend.clone());
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));
        owner.report_launch_presented();
        owner.settle(64);

        create_named_drawing(&mut owner, "Other", None);
        let tab_other = owner.runtime().drawing_tabs.selected();

        let (tx, rx) = std::sync::mpsc::channel();
        owner.send(OwnerMsg::OpenPath(psd_path.clone(), tx));
        let received = std::cell::RefCell::new(None);
        assert!(settle_until(&mut owner, |_| {
            if received.borrow().is_none()
                && let Ok(res) = rx.try_recv()
            {
                *received.borrow_mut() = Some(res);
            }
            received.borrow().is_some()
        }));
        received.into_inner().unwrap().expect("PSD open must succeed");
        let report_id = owner.session().import_report_view().unwrap().id;
        owner.dispatch(UiAction::ImportReport { action: layer_ui::ImportReportAction::Close { id: report_id } });
        owner.settle(64);
        owner.report_launch_presented();
        owner.settle(64);

        let tab_psd = owner.runtime().drawing_tabs.selected();
        assert_ne!(tab_psd, tab_other);
        let epoch_before = owner.session().state().document_file.epoch;

        let started = backend.writes_started();
        backend.set_hold_writes(true);
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        assert!(settle_until(&mut owner, |_| backend.writes_started() == started + 1));

        for tab in [tab_other, tab_psd] {
            owner.send(OwnerMsg::SelectDrawingTab(tab.to_string()));
            assert!(settle_until(&mut owner, |owner| owner.runtime().drawing_tabs.selected() == tab));
        }
        assert!(owner.session().state().document_file.epoch > epoch_before);

        backend.set_hold_writes(false);
        assert!(
            settle_until(&mut owner, |owner| {
                owner.runtime().gallery.in_flight_writes.is_empty()
                    && backend.writes_finished() == backend.writes_started()
                    && owner
                        .session()
                        .state()
                        .notice
                        .as_ref()
                        .is_some_and(|n| n.actions.iter().any(|a| a.id == layer_ui::NoticeActionId::ExportPsd))
            }),
            "in_flight={} started={} finished={} notice={:?} origin={:?} tab={:?}",
            owner.runtime().gallery.in_flight_writes.len(),
            backend.writes_started(),
            backend.writes_finished(),
            owner.session().state().notice,
            owner.session().state().document_file.origin,
            owner.runtime().gallery.tabs.get(&tab_psd).map(|t| (t.saved_ref(), &t.psd_first_save_source, t.pending_psd_first_save_notice)),
        );

        let expected = GalleryRef {
            folder: FolderId::primary(),
            entry: layer_ui::gallery::GalleryEntryId::new("SwitchPoster.capy").unwrap(),
        };
        assert_eq!(
            owner.runtime().gallery.tabs.get(&tab_psd).and_then(GalleryTab::saved_ref),
            Some(&expected)
        );
        assert_eq!(
            owner.session().state().document_file.origin,
            DocumentOrigin::Gallery {
                folder: expected.folder.clone(),
                entry: expected.entry.clone(),
            }
        );
        assert!(!owner.session().state().document_file.modified);
        let switch_poster_files: Vec<_> = capy_files_in(&primary)
            .into_iter()
            .filter(|path| {
                path.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("SwitchPoster"))
            })
            .collect();
        assert_eq!(switch_poster_files, vec![primary.join("SwitchPoster.capy")]);

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn capy_staging_admission_samples_stack_directory_not_gallery_root() {
        let (dir, roots) = temp_roots("m4-stage-dir-facts");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();
        let inner = make_recovery_backend(&primary, &fallback, &cache, true);
        let controlled = ControlledGalleryBackend::new(inner);
        let en = Localizer::shared(layer_ui::UiLanguage::English);

        let doc = layer_core::Document::new(
            PortableId::random(),
            32,
            32,
            layer_core::DocumentNames {
                paint: "Layer 1".into(),
                paper: "Paper".into(),
            },
        );
        let capture = layer_core::Editor::new(doc)
            .capture(1, Default::default())
            .unwrap();
        let prepared =
            PreparedPackage::prepare(&capture, None, &AtomicBool::new(false)).unwrap();
        let mut capy_bytes = Vec::new();
        prepared
            .write(&mut capy_bytes, &AtomicBool::new(false))
            .unwrap();
        let capy_path = dir.join("Stacked.capy");
        std::fs::write(&capy_path, &capy_bytes).unwrap();
        let capy_handle = FileHandle::local(capy_path.clone());

        let tight_stack_dir = primary.join("TightStack");
        controlled.set_storage_facts_for_dir(
            &primary,
            format!("root-plenty-{}", PortableId::random()),
            Some(layer_core::package::storage_budget::RESERVE_HEADROOM + 16 * 1024 * 1024),
        );
        controlled.set_storage_facts_for_dir(
            &tight_stack_dir,
            format!("stack-tight-{}", PortableId::random()),
            Some(layer_core::package::storage_budget::RESERVE_HEADROOM + 16),
        );

        let refused = import_capy_file(
            controlled.as_ref(),
            &capy_handle,
            &FolderId::primary(),
            Some("TightStack"),
            "Stacked",
            "TestDevice",
            &en,
            &AtomicBool::new(false),
        );
        match refused {
            Err(ImportFileError::Storage { reason, .. }) => {
                assert_eq!(reason, layer_core::package::storage_budget::STORAGE_UNAVAILABLE);
            }
            Err(other) => panic!("expected storage refusal for tight stack dir, got {other:?}"),
            Ok(_) => panic!("expected storage refusal for tight stack dir, got Ok"),
        }
        assert_eq!(controlled.sampled_storage_dirs(), vec![tight_stack_dir.clone()]);
        assert_eq!(std::fs::read_dir(&tight_stack_dir).unwrap().count(), 0);

        let roomy_stack_dir = primary.join("RoomyStack");
        controlled.set_storage_facts_for_dir(
            &primary,
            format!("root-tight-{}", PortableId::random()),
            Some(layer_core::package::storage_budget::RESERVE_HEADROOM + 16),
        );
        controlled.set_storage_facts_for_dir(
            &roomy_stack_dir,
            format!("stack-roomy-{}", PortableId::random()),
            Some(layer_core::package::storage_budget::RESERVE_HEADROOM + 16 * 1024 * 1024),
        );

        let imported = match import_capy_file(
            controlled.as_ref(),
            &capy_handle,
            &FolderId::primary(),
            Some("RoomyStack"),
            "Stacked",
            "TestDevice",
            &en,
            &AtomicBool::new(false),
        ) {
            Ok(imported) => imported,
            Err(err) => {
                panic!("roomy stack dir must succeed even when gallery root volume is full: {err:?}")
            }
        };
        assert_eq!(imported.name, "Stacked");
        assert!(roomy_stack_dir.join("Stacked.capy").exists());
        assert_eq!(
            controlled.sampled_storage_dirs(),
            vec![tight_stack_dir, roomy_stack_dir]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    struct MockWebOpfsBackend {
        published: Mutex<std::collections::BTreeMap<String, Vec<u8>>>,
        estimate: Option<layer_core::package::storage_budget::StorageFacts>,
        on_estimate: Option<Arc<dyn Fn() + Send + Sync>>,
    }

    impl MockWebOpfsBackend {
        fn new(estimate: Option<layer_core::package::storage_budget::StorageFacts>) -> Self {
            Self { published: Mutex::new(std::collections::BTreeMap::new()), estimate, on_estimate: None }
        }

        fn with_on_estimate(mut self, hook: impl Fn() + Send + Sync + 'static) -> Self {
            self.on_estimate = Some(Arc::new(hook));
            self
        }

        fn published_bytes(&self, name: &str) -> Option<Vec<u8>> {
            self.published.lock().unwrap().get(name).cloned()
        }

        fn published_count(&self) -> usize {
            self.published.lock().unwrap().len()
        }
    }

    impl GalleryBackend for MockWebOpfsBackend {
        fn list(&self, _: u64) -> layer_host::gallery::GalleryFuture<'_, Result<GalleryListing, GalleryBackendError>> { Box::pin(std::future::ready(Ok(GalleryListing::default()))) }
        fn directory_stamp(&self) -> layer_host::gallery::GalleryFuture<'_, u64> { Box::pin(std::future::ready(0)) }
        fn read_summary<'a>(&'a self, _: &'a GalleryRef) -> layer_host::gallery::GalleryFuture<'a, Result<layer_core::package::codec::PackageSummary, GalleryBackendError>> { Box::pin(std::future::ready(Err(GalleryBackendError::NotFound("unused".into())))) }
        fn read_thumbnail<'a>(&'a self, _: &'a GalleryRef, _: u64, _: u64) -> layer_host::gallery::GalleryFuture<'a, layer_host::gallery::ThumbnailRead> { Box::pin(std::future::ready(Ok(None))) }
        fn open_path(&self, _: &GalleryRef) -> Option<PathBuf> { None }
        fn open_file<'a>(&'a self, id: &'a GalleryRef) -> layer_host::gallery::GalleryFuture<'a, Result<OpenedGalleryFile, GalleryBackendError>> {
            let opened = self.published_bytes(&id.entry.0).map(|bytes| OpenedGalleryFile {
                name: id.entry.0.clone(), uri: format!("opfs://capy-gallery/{}", id.entry.0), local_path: None,
                bytes: bytes.len() as u64, bytes_data: Some(bytes), open_native: None, modified_ms: 1,
            });
            Box::pin(std::future::ready(opened.ok_or_else(|| GalleryBackendError::NotFound(id.entry.0.clone()))))
        }
        fn observe_file<'a>(&'a self, _: &'a GalleryRef, _: Option<&'a DestinationFingerprint>) -> layer_host::gallery::GalleryFuture<'a, layer_ui::gallery::FileObservation> { Box::pin(std::future::ready(layer_ui::gallery::FileObservation::Missing)) }
        fn write_package<'a>(&'a self, _: &'a GalleryRef, _: Option<&'a DestinationFingerprint>, _: &'a str, _: layer_host::gallery::PackageWriter) -> layer_host::gallery::GalleryFuture<'a, Result<GallerySaveResult, GalleryBackendError>> { Box::pin(std::future::ready(Err(GalleryBackendError::Invalid("unused".into())))) }
        fn create_unique_entry<'a>(&'a self, _: &'a FolderId, _: Option<&'a str>, _: &'a str) -> layer_host::gallery::GalleryFuture<'a, Result<GalleryRef, GalleryBackendError>> { Box::pin(std::future::ready(Err(GalleryBackendError::Invalid("unused".into())))) }
        fn rename_drawing<'a>(&'a self, _: &'a GalleryRef, _: &'a str) -> layer_host::gallery::GalleryFuture<'a, Result<GalleryRef, GalleryBackendError>> { Box::pin(std::future::ready(Err(GalleryBackendError::Invalid("unused".into())))) }
        fn rename_stack<'a>(&'a self, _: Option<&'a FolderId>, _: &'a str, _: &'a str) -> layer_host::gallery::GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>> { Box::pin(std::future::ready(Err(GalleryBackendError::Invalid("unused".into())))) }
        fn duplicate_drawing<'a>(&'a self, _: &'a GalleryRef, _: &'a FolderId) -> layer_host::gallery::GalleryFuture<'a, Result<GalleryRef, GalleryBackendError>> { Box::pin(std::future::ready(Err(GalleryBackendError::Invalid("unused".into())))) }
        fn move_to_stack<'a>(&'a self, _: &'a [GalleryRef], _: &'a str) -> layer_host::gallery::GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>> { Box::pin(std::future::ready(Err(GalleryBackendError::Invalid("unused".into())))) }
        fn unstack<'a>(&'a self, _: &'a [GalleryRef]) -> layer_host::gallery::GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>> { Box::pin(std::future::ready(Err(GalleryBackendError::Invalid("unused".into())))) }
        fn move_to_trash<'a>(&'a self, _: &'a [GalleryRef], _: u64) -> layer_host::gallery::GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>> { Box::pin(std::future::ready(Err(GalleryBackendError::Invalid("unused".into())))) }
        fn restore_from_trash<'a>(&'a self, _: &'a [GalleryRef]) -> layer_host::gallery::GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>> { Box::pin(std::future::ready(Err(GalleryBackendError::Invalid("unused".into())))) }
        fn delete_permanently<'a>(&'a self, _: &'a [GalleryRef]) -> layer_host::gallery::GalleryFuture<'a, Result<(), GalleryBackendError>> { Box::pin(std::future::ready(Err(GalleryBackendError::Invalid("unused".into())))) }
        fn empty_trash(&self) -> layer_host::gallery::GalleryFuture<'_, Result<(), GalleryBackendError>> { Box::pin(std::future::ready(Err(GalleryBackendError::Invalid("unused".into())))) }
        fn move_to_primary<'a>(&'a self, _: &'a [GalleryRef]) -> layer_host::gallery::GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>> { Box::pin(std::future::ready(Err(GalleryBackendError::Invalid("unused".into())))) }
        fn import_file<'a>(&'a self, _: &'a FolderId, _: &'a Path, _: &'a str, _: Option<&'a str>) -> layer_host::gallery::GalleryFuture<'a, Result<GalleryRef, GalleryBackendError>> { Box::pin(std::future::ready(Err(GalleryBackendError::Invalid("unused".into())))) }
        fn stage_dir<'a>(&'a self, _: &'a FolderId, stack: Option<&'a str>) -> layer_host::gallery::GalleryFuture<'a, Result<layer_host::gallery::GalleryStageTarget, GalleryBackendError>> {
            Box::pin(std::future::ready(Ok(layer_host::gallery::GalleryStageTarget { dir: None, stack: stack.map(str::to_owned) })))
        }
        fn storage_estimate<'a>(&'a self, _: &'a FolderId) -> layer_host::gallery::GalleryFuture<'a, Option<layer_core::package::storage_budget::StorageFacts>> {
            if let Some(hook) = &self.on_estimate { hook(); }
            Box::pin(std::future::ready(self.estimate.clone()))
        }
        fn publish_staged_file<'a>(
            &'a self,
            staged: &'a mut StagedGalleryFile,
            desired_name: &'a str,
            fingerprint: DestinationFingerprint,
            before_publish: layer_host::gallery::BeforePublishFn<'a>,
        ) -> layer_host::gallery::GalleryFuture<'a, Result<GallerySaveResult, GalleryBackendError>> {
            let res = (|| {
                before_publish()?;
                let writer = staged
                    .stream_writer()
                    .ok_or_else(|| GalleryBackendError::Invalid("expected streamed staged file".into()))?;
                let mut bytes = Vec::new();
                writer(&mut bytes).map_err(GalleryBackendError::Io)?;
                let mut map = self.published.lock().unwrap();
                let mut suffix = 1u32;
                let (name, entry_name) = loop {
                    let candidate = if suffix == 1 { desired_name.to_owned() } else { format!("{desired_name} {suffix}") };
                    let key = format!("{candidate}.capy");
                    if !map.contains_key(&key) { break (candidate, key); }
                    suffix += 1;
                };
                let len = bytes.len() as u64;
                map.insert(entry_name.clone(), bytes);
                staged.mark_committed();
                Ok(GallerySaveResult {
                    id: GalleryRef { folder: staged.folder().clone(), entry: GalleryEntryId::new(entry_name).unwrap() },
                    name,
                    local_path: None,
                    fingerprint,
                    modified_ms: 1,
                    bytes: len,
                    conflict_copy: None,
                })
            })();
            Box::pin(std::future::ready(res))
        }
    }

    #[derive(Clone)]
    enum GuardedWebSource {
        Bytes(Arc<[u8]>),
        SyntheticZip(usize),
    }

    #[derive(Default)]
    struct GuardedWebMetrics {
        opens: std::sync::atomic::AtomicUsize,
        prefix_reads: std::sync::atomic::AtomicUsize,
        bytes_read: std::sync::atomic::AtomicUsize,
        ensure_calls: std::sync::atomic::AtomicUsize,
        hit_eof: AtomicBool,
    }

    struct GuardedWebReader {
        source: GuardedWebSource,
        pos: usize,
        metrics: Arc<GuardedWebMetrics>,
    }

    impl Read for GuardedWebReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let total = match &self.source {
                GuardedWebSource::Bytes(bytes) => bytes.len(),
                GuardedWebSource::SyntheticZip(len) => *len,
            };
            if self.pos >= total {
                self.metrics.hit_eof.store(true, Ordering::Relaxed);
                return Ok(0);
            }
            let take = (total - self.pos).min(buf.len());
            match &self.source {
                GuardedWebSource::Bytes(bytes) => buf[..take].copy_from_slice(&bytes[self.pos..self.pos + take]),
                GuardedWebSource::SyntheticZip(_) => {
                    buf[..take].fill(0x55);
                    if self.pos < 4 {
                        let n = (4 - self.pos).min(take);
                        buf[..n].copy_from_slice(&b"PK\x03\x04"[self.pos..self.pos + n]);
                    }
                }
            }
            self.pos += take;
            self.metrics.bytes_read.fetch_add(take, Ordering::Relaxed);
            Ok(take)
        }
    }

    impl Seek for GuardedWebReader {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            let GuardedWebSource::Bytes(bytes) = &self.source else {
                return Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "streaming"));
            };
            let next = match pos {
                SeekFrom::Start(offset) => Some(offset),
                SeekFrom::End(delta) => (bytes.len() as u64).checked_add_signed(delta),
                SeekFrom::Current(delta) => (self.pos as u64).checked_add_signed(delta),
            }
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "seek"))?;
            self.pos = usize::try_from(next).unwrap_or(bytes.len()).min(bytes.len());
            Ok(self.pos as u64)
        }
    }

    struct GuardedWebFile {
        name: String,
        source: GuardedWebSource,
        reported_len: Option<u64>,
        forbid_thread: Option<std::thread::ThreadId>,
        metrics: Arc<GuardedWebMetrics>,
        on_open: Option<Arc<dyn Fn() + Send + Sync>>,
    }

    impl GuardedWebFile {
        fn handle(
            name: &str,
            source: GuardedWebSource,
            reported_len: Option<u64>,
            forbid_thread: Option<std::thread::ThreadId>,
            on_open: Option<Arc<dyn Fn() + Send + Sync>>,
        ) -> (FileHandle, Arc<GuardedWebMetrics>) {
            let metrics = Arc::new(GuardedWebMetrics::default());
            let handle = FileHandle::new(Self {
                name: name.into(), source, reported_len, forbid_thread,
                metrics: Arc::clone(&metrics), on_open,
            });
            (handle, metrics)
        }
    }

    impl PlatformFile for GuardedWebFile {
        fn name(&self) -> &str { &self.name }
        fn uri(&self) -> &str { &self.name }
        fn local_path(&self) -> Option<&Path> { None }
        fn byte_len(&self) -> Option<u64> { self.reported_len }
        fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> {
            if let Some(forbidden) = self.forbid_thread {
                assert_ne!(std::thread::current().id(), forbidden, "frame lane must never decode {}", self.name);
            }
            if let Some(hook) = &self.on_open { hook(); }
            self.metrics.opens.fetch_add(1, Ordering::Relaxed);
            Ok(Box::new(GuardedWebReader { source: self.source.clone(), pos: 0, metrics: Arc::clone(&self.metrics) }))
        }
        fn read_prefix(&self, max_bytes: usize, done: ctk_runtime::services::Completion<Vec<u8>>) {
            self.metrics.prefix_reads.fetch_add(1, Ordering::Relaxed);
            let prefix = match &self.source {
                GuardedWebSource::Bytes(bytes) => bytes[..max_bytes.min(bytes.len())].to_vec(),
                GuardedWebSource::SyntheticZip(_) => b"PK\x03\x04"[..max_bytes.min(4)].to_vec(),
            };
            done(Ok(prefix));
        }
        fn ensure_readable(&self, done: ctk_runtime::services::Completion<()>) {
            self.metrics.ensure_calls.fetch_add(1, Ordering::Relaxed);
            done(Ok(()));
        }
        fn write(&self) -> std::io::Result<Box<dyn std::io::Write + Send>> {
            Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "read-only"))
        }
    }

    fn web_storage_estimate(above_headroom: u64) -> layer_core::package::storage_budget::StorageFacts {
        layer_core::package::storage_budget::StorageFacts {
            scope: format!("opfs-test-{}", PortableId::random()),
            available_bytes: Some(layer_core::package::storage_budget::RESERVE_HEADROOM + above_headroom),
            epoch: layer_core::package::storage_budget::StorageBudget::process().sample_epoch(),
        }
    }

    fn run_web_single(
        backend: &MockWebOpfsBackend,
        file: &FileHandle,
        runtime: &GalleryImportRuntime<'_>,
        en: &Localizer,
    ) -> SingleGalleryImportResult {
        pollster::block_on(import_single_gallery_file(
            backend, file, &FolderId::primary(), None, "Browser", layer_host::photo_reader::local_layers,
            layer_ui::PhotoOpenPolicy::default(), None, runtime, en, &Arc::new(AtomicBool::new(false)),
        ))
    }

    #[test]
    fn imported_picture_package_carries_the_preview_its_tile_shows() {
        let gpu = layer_render_wgpu::WgpuRasterizer::new_native_headless(Default::default()).expect("physical GPU required").snapshot_gpu();
        let pixels: Vec<u8> = (0..40 * 20).flat_map(|i| [(i % 40 * 6) as u8, 120, 200, 255]).collect();
        let png = Preview::from_rgba([40, 20], pixels.into()).unwrap().encoded().to_vec();
        let file = FileHandle::new(MemoryGalleryFile { name: "Sky.png".into(), uri: "opfs://capy-gallery/Sky.png".into(), bytes: Arc::from(png) });
        let backend = MockWebOpfsBackend::new(Some(web_storage_estimate(64 * 1024 * 1024)));
        let memory_budget = layer_core::MemoryBudget::process();
        let runtime = GalleryImportRuntime { worker: None, yielder: TurnYielder::immediate(), memory_budget: &memory_budget };
        let en = Localizer::shared(layer_ui::UiLanguage::English);
        let result = pollster::block_on(import_single_gallery_file(
            &backend, &file, &FolderId::primary(), None, "Browser", layer_host::photo_reader::local_layers,
            layer_ui::PhotoOpenPolicy::default(), Some(&gpu), &runtime, &en, &Arc::new(AtomicBool::new(false)),
        ));
        let SingleGalleryImportResult::Drawing { preview_thumb: Some(thumb), .. } = result else { panic!("an imported drawing with a tile thumbnail") };
        assert_eq!([thumb.width, thumb.height], [40, 20]);
        let backing = layer_core::package::ImmutableBacking::new(Arc::new(Arc::from(backend.published_bytes("Sky.capy").unwrap()))).unwrap();
        let summary = layer_core::package::codec::read_summary(&backing, Default::default(), &AtomicBool::new(false)).unwrap();
        assert_eq!(summary.preview.map(|preview| preview.size()), Some([40, 20]));
    }

    #[test]
    fn imported_picture_without_a_gpu_preview_keeps_a_preview_of_the_picture() {
        let pixels: Vec<u8> = (0..40 * 20).flat_map(|i| [(i % 40 * 6) as u8, 120, 200, 255]).collect();
        let png = Preview::from_rgba([40, 20], pixels.into()).unwrap().encoded().to_vec();
        let file = FileHandle::new(MemoryGalleryFile { name: "Sky.png".into(), uri: "opfs://capy-gallery/Sky.png".into(), bytes: Arc::from(png) });
        let backend = MockWebOpfsBackend::new(Some(web_storage_estimate(64 * 1024 * 1024)));
        let memory_budget = layer_core::MemoryBudget::process();
        let runtime = GalleryImportRuntime { worker: None, yielder: TurnYielder::immediate(), memory_budget: &memory_budget };
        let en = Localizer::shared(layer_ui::UiLanguage::English);
        let result = pollster::block_on(import_single_gallery_file(
            &backend, &file, &FolderId::primary(), None, "Browser", layer_host::photo_reader::local_layers,
            layer_ui::PhotoOpenPolicy::default(), None, &runtime, &en, &Arc::new(AtomicBool::new(false)),
        ));
        let SingleGalleryImportResult::Drawing { preview_thumb: Some(thumb), .. } = result else { panic!("an imported drawing with a tile thumbnail") };
        assert_eq!([thumb.width, thumb.height], [40, 20]);
        let backing = layer_core::package::ImmutableBacking::new(Arc::new(Arc::from(backend.published_bytes("Sky.capy").unwrap()))).unwrap();
        let summary = layer_core::package::codec::read_summary(&backing, Default::default(), &AtomicBool::new(false)).unwrap();
        let preview = summary.preview.expect("the picture becomes the preview");
        assert_eq!(preview.size(), [40, 20]);
        let expected = [[0, 120, 200, 255], [6 * 39, 120, 200, 255]];
        for (pixel, want) in [&preview.pixels()[..4], &preview.pixels()[39 * 4..40 * 4]].into_iter().zip(expected) {
            assert!(pixel.iter().zip(want).all(|(got, want)| got.abs_diff(want) <= 1), "{pixel:?} vs {want:?}");
        }
    }

    #[test]
    fn web_picture_import_and_open_decode_on_the_worker() {
        use ctk_runtime::platform::{LoopHost, ThreadLoopHost};

        let pixels: Vec<u8> = (0..40 * 20).flat_map(|i| [(i % 40 * 6) as u8, 120, 200, 255]).collect();
        let png: Arc<[u8]> = Arc::from(Preview::from_rgba([40, 20], pixels.into()).unwrap().encoded().to_vec());
        let frame = Some(std::thread::current().id());
        let worker = ThreadLoopHost::default().worker_lane("test-web-picture").unwrap();
        let en = Localizer::shared(layer_ui::UiLanguage::English);

        let (import, import_m) = GuardedWebFile::handle("Sky.png", GuardedWebSource::Bytes(Arc::clone(&png)), Some(png.len() as u64), frame, None);
        let backend = MockWebOpfsBackend::new(Some(web_storage_estimate(64 * 1024 * 1024)));
        let memory_budget = layer_core::MemoryBudget::process();
        let runtime = GalleryImportRuntime { worker: Some(&worker), yielder: TurnYielder::immediate(), memory_budget: &memory_budget };
        let SingleGalleryImportResult::Drawing { drawing, preview_thumb: Some(thumb) } = run_web_single(&backend, &import, &runtime, &en) else {
            panic!("the picture imports with a tile thumbnail");
        };
        assert_eq!((drawing.canvas_size, [thumb.width, thumb.height]), (Some([40, 20]), [40, 20]));
        assert!(import_m.opens.load(Ordering::Relaxed) >= 1);
        assert!(backend.published_bytes("Sky.capy").is_some());

        let srgb = png.windows(4).position(|kind| kind == b"sRGB").unwrap() - 4;
        let untagged: Arc<[u8]> = [&png[..srgb], &png[srgb + 13..]].concat().into();
        let (open, open_m) = GuardedWebFile::handle("Sky.png", GuardedWebSource::Bytes(untagged), None, frame, None);
        let ask = layer_ui::PhotoOpenPolicy { missing_profile: layer_ui::MissingProfilePolicy::Ask, ..Default::default() };
        let opened = pollster::block_on(super::super::requests::open_file_async(
            open, layer_host::photo_reader::local_layers, ask, &en, Default::default(), true, Some(worker), true, TurnYielder::immediate(),
        ));
        let Ok(super::super::requests::Opened::Interpret(imported, None)) = opened else {
            panic!("Open… of a picture without a profile asks how to read it");
        };
        assert_eq!(imported.project.composition().size, [40, 20]);
        assert_eq!(open_m.opens.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_renamed_procreate_drawing_imports_as_a_layered_drawing_with_or_without_a_worker() {
        use ctk_runtime::platform::{LoopHost, ThreadLoopHost, WorkerFileDone, WorkerFileJob, WorkerInputFile, WorkerJob, WorkerRunner};

        let sample: Arc<[u8]> = layer_psd::procreate::test_support::test_procreate_sample().into();
        let worker = ThreadLoopHost::default().worker_lane("test-gallery-zip-probe").unwrap();
        let file = || GuardedWebFile::handle("frame.bin", GuardedWebSource::Bytes(Arc::clone(&sample)), Some(sample.len() as u64), None, None).0;
        for lane in [None, Some(&worker)] {
            let (kind, _) = pollster::block_on(classify_gallery_import_file_async(&file(), lane, &MockWebOpfsBackend::new(None), "frame", &Localizer::shared(layer_ui::UiLanguage::English), &AtomicBool::new(false))).unwrap();
            assert_eq!(kind, GalleryImportFileKind::Psd, "worker {}", lane.is_some());
        }

        struct CancelledLane;
        impl WorkerRunner for CancelledLane {
            fn submit(&self, _: WorkerJob, _: Vec<u8>, done: Box<dyn FnOnce(Outcome<Vec<u8>>) + Send>) {
                done(Outcome::Cancelled);
            }
            fn submit_file(&self, _: WorkerFileJob, _: Vec<u8>, _: WorkerInputFile, done: WorkerFileDone) {
                done(Outcome::Cancelled);
            }
            fn cancel(&self) {}
        }
        let cancelled: WorkerLane = Arc::new(CancelledLane);
        let classified = pollster::block_on(classify_gallery_import_file_async(&file(), Some(&cancelled), &MockWebOpfsBackend::new(None), "frame", &Localizer::shared(layer_ui::UiLanguage::English), &AtomicBool::new(false)));
        assert!(matches!(classified, Err(ImportFileError::Cancelled)), "{:?}", classified.map(|(kind, _)| kind));
    }

    #[test]
    fn web_gallery_open_decodes_the_drawing_on_the_worker() {
        use ctk_runtime::platform::{LoopHost, ThreadLoopHost};

        fn guarded(file: &mut OpenedGalleryFile) -> Option<FileHandle> {
            let bytes: Arc<[u8]> = file.bytes_data.take()?.into();
            let len = Some(bytes.len() as u64);
            Some(GuardedWebFile::handle(&file.name, GuardedWebSource::Bytes(bytes), len, Some(std::thread::current().id()), None).0)
        }
        let document = layer_core::Document::new(PortableId::random(), 64, 48, layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() });
        let capture = layer_core::Editor::new(document).capture(1, Default::default()).unwrap();
        let mut bytes = Vec::new();
        PreparedPackage::prepare(&capture, None, &AtomicBool::new(false)).unwrap().write(&mut bytes, &AtomicBool::new(false)).unwrap();
        let backend = MockWebOpfsBackend::new(None);
        backend.published.lock().unwrap().insert("Seed.capy".into(), bytes.clone());
        let worker = ThreadLoopHost::default().worker_lane("test-web-gallery-open").unwrap();
        let target = GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId("Seed.capy".into()) };
        let en = Localizer::shared(layer_ui::UiLanguage::English);
        let (_, opened, location, fingerprint, _, len) = pollster::block_on(read_gallery_drawing(
            &backend, target, Some(&worker), guarded, layer_host::photo_reader::local_layers, Default::default(), &en, TurnYielder::immediate(),
        ))
        .unwrap();
        assert_eq!(opened.composition().size, [64, 48]);
        assert_eq!((location.name.as_str(), len), ("Seed.capy", bytes.len() as u64));
        assert_eq!(fingerprint, Some(DestinationFingerprint::read(bytes.as_slice()).unwrap()));
    }

    #[test]
    fn web_gallery_psd_import_uses_worker_for_psd_and_misnamed_png() {
        use ctk_runtime::platform::{LoopHost, ThreadLoopHost};

        let dir = std::env::temp_dir().join(format!("capy-web-gallery-psd-{}", PortableId::random()));
        std::fs::create_dir_all(&dir).unwrap();
        let psd_path = dir.join("Poster.psd");
        write_test_psd_with_changes(&psd_path);
        let psd_bytes: Arc<[u8]> = Arc::from(std::fs::read(&psd_path).unwrap());
        let _ = std::fs::remove_dir_all(&dir);

        let frame = Some(std::thread::current().id());
        let (misnamed_png, misnamed_png_m) = GuardedWebFile::handle("Poster.png", GuardedWebSource::Bytes(Arc::clone(&psd_bytes)), Some(psd_bytes.len() as u64), frame, None);
        let (misnamed_abr, misnamed_abr_m) = GuardedWebFile::handle("Poster.abr", GuardedWebSource::Bytes(Arc::clone(&psd_bytes)), Some(psd_bytes.len() as u64), frame, None);
        let mut unsupported_ver = psd_bytes.to_vec();
        unsupported_ver[4..6].copy_from_slice(&9u16.to_be_bytes());
        let (bad_ver_png, bad_ver_m) = GuardedWebFile::handle("Future.png", GuardedWebSource::Bytes(Arc::from(unsupported_ver)), Some(psd_bytes.len() as u64), frame, None);
        let (psd, psd_m) = GuardedWebFile::handle("Poster.psd", GuardedWebSource::Bytes(Arc::clone(&psd_bytes)), Some(psd_bytes.len() as u64), frame, None);

        assert_eq!(
            layer_host::brush_files::classify_prefix(&psd_bytes[..psd_bytes.len().min(256)], "Poster.abr"),
            layer_host::brush_files::PrefixClass::LayeredDrawing
        );

        let backend = MockWebOpfsBackend::new(Some(web_storage_estimate(64 * 1024 * 1024)));
        let worker = ThreadLoopHost::default().worker_lane("test-web-gallery-psd").unwrap();
        let memory_budget = layer_core::MemoryBudget::process();
        let runtime = GalleryImportRuntime { worker: Some(&worker), yielder: TurnYielder::immediate(), memory_budget: &memory_budget };
        let en = Localizer::shared(layer_ui::UiLanguage::English);

        assert!(matches!(run_web_single(&backend, &misnamed_png, &runtime, &en), SingleGalleryImportResult::Psd { .. }));
        assert_eq!(misnamed_png_m.ensure_calls.load(Ordering::Relaxed), 0);
        assert!(misnamed_png_m.opens.load(Ordering::Relaxed) >= 1);
        assert!(backend.published_bytes("Poster.capy").is_some());

        assert!(matches!(run_web_single(&backend, &misnamed_abr, &runtime, &en), SingleGalleryImportResult::Psd { .. }));
        assert_eq!(misnamed_abr_m.ensure_calls.load(Ordering::Relaxed), 0);
        assert!(misnamed_abr_m.opens.load(Ordering::Relaxed) >= 1);
        assert!(backend.published_bytes("Poster 2.capy").is_some());

        assert!(matches!(run_web_single(&backend, &bad_ver_png, &runtime, &en), SingleGalleryImportResult::Failed { .. }));
        assert_eq!(bad_ver_m.ensure_calls.load(Ordering::Relaxed), 0);
        assert!(bad_ver_m.opens.load(Ordering::Relaxed) >= 1);

        let batch = pollster::block_on(import_batch_gallery_file(
            &backend, &psd, &FolderId::primary(), None, "Browser", layer_host::photo_reader::local_layers,
            layer_ui::PhotoOpenPolicy::default(), None, &runtime, &en, &Arc::new(AtomicBool::new(false)),
        ));
        assert!(matches!(batch, BatchFileStep::Done { outcome: GalleryImportFileOutcome::ImportedWithChanges { .. }, .. }));
        assert_eq!(psd_m.ensure_calls.load(Ordering::Relaxed), 0);
        assert!(psd_m.opens.load(Ordering::Relaxed) >= 1);
        assert!(backend.published_bytes("Poster 3.capy").is_some());

        let cancel_on_est = Arc::new(AtomicBool::new(false));
        let flag_hook = Arc::clone(&cancel_on_est);
        let cancelling_backend = MockWebOpfsBackend::new(Some(web_storage_estimate(64 * 1024 * 1024)))
            .with_on_estimate(move || flag_hook.store(true, Ordering::Release));
        let (cancelled_psd, cancelled_m) = GuardedWebFile::handle("Cancelled.psd", GuardedWebSource::Bytes(psd_bytes), None, frame, None);
        let cancelled_res = pollster::block_on(import_single_gallery_file(
            &cancelling_backend, &cancelled_psd, &FolderId::primary(), None, "Browser", layer_host::photo_reader::local_layers,
            layer_ui::PhotoOpenPolicy::default(), None, &runtime, &en, &cancel_on_est,
        ));
        assert!(matches!(cancelled_res, SingleGalleryImportResult::Cancelled));
        assert_eq!(cancelled_m.opens.load(Ordering::Relaxed), 0);
        assert_eq!(cancelling_backend.published_count(), 0);
    }

    #[test]
    fn web_gallery_psd_import_over_8_mib_uses_stepped_chunked_source() {
        use layer_core::color::{ColorProfile, RgbSpace, SampleDepth, source::{SourceBuilder, SourceChannels, SourceInterpretation}};
        let extent = [1536u32, 1536u32];
        let mut builder = SourceBuilder::new(
            extent,
            SourceInterpretation { channels: SourceChannels::Rgba, depth: SampleDepth::U8, profile: ColorProfile::Builtin(RgbSpace::Srgb), profile_assumed: false },
            32 * 1024 * 1024,
        ).unwrap();
        let mut state = 0x1234_5678u32;
        let mut row = vec![0u8; (extent[0] * 4) as usize];
        for _ in 0..extent[1] {
            for px in row.as_chunks_mut::<4>().0 {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                *px = [(state >> 24) as u8, (state >> 16) as u8, (state >> 8) as u8, 255];
            }
            builder.push_row(&row).unwrap();
        }
        let doc = layer_color::photo_project(builder.finish().unwrap(), layer_core::PhotoMetadata::default(), "Layer 1".into(), SampleDepth::U8).unwrap();
        let capture = layer_core::Editor::new(doc).capture(1, Default::default()).unwrap();
        let prepared = PreparedPackage::prepare(&capture, None, &AtomicBool::new(false)).unwrap();
        let mut writer = psd_worker::ChunkedBufferWriter::new();
        let fp = {
            let mut fp_writer = FingerprintWriter::new(&mut writer);
            prepared.write(&mut fp_writer, &AtomicBool::new(false)).unwrap();
            fp_writer.finish()
        };
        let chunks = writer.finish();
        let total_len: u64 = chunks.iter().map(ctk_runtime::platform::WorkerBuffer::byte_len).sum();
        assert!(chunks.len() >= 2 && total_len > layer_core::package::MAX_RANGE_BYTES as u64);

        let mut meta = (chunks.len() as u32).to_le_bytes().to_vec();
        meta.extend_from_slice(&fp.bytes.to_le_bytes());
        meta.extend_from_slice(&(fp.sha256.len() as u32).to_le_bytes());
        meta.extend_from_slice(fp.sha256.as_bytes());
        meta.push(0);
        let output = ctk_runtime::platform::WorkerFileOutput { meta, buffers: chunks };
        let memory_budget = layer_core::MemoryBudget::process();
        let en = Localizer::shared(layer_ui::UiLanguage::English);
        let decoded = pollster::block_on(psd_worker::decode_gallery_psd_response_async(
            output, true, total_len + 1024 * 1024,
            Some(layer_core::package::storage_budget::RESERVE_HEADROOM + total_len + 1024 * 1024),
            &memory_budget, &en, &Arc::new(AtomicBool::new(false)), TurnYielder::immediate(),
        )).unwrap_or_else(|_| panic!("expected >8 MiB package to open via stepped chunked source"));
        assert_eq!(decoded.package_len, total_len);
        assert_eq!(decoded.canvas_size, extent);
        assert!(decoded.document.is_some());

        let backend = MockWebOpfsBackend::new(Some(web_storage_estimate(total_len + 1024 * 1024)));
        let chunks = decoded.package_chunks;
        let mut staged = StagedGalleryFile::from_stream(
            FolderId::primary(), None, decoded.package_len,
            Arc::new(move |out| psd_worker::write_worker_buffers(&chunks, out)),
        );
        let saved = pollster::block_on(backend.publish_staged_file(&mut staged, "LargePsd", decoded.fingerprint, &mut || Ok(()))).unwrap();
        assert_eq!(saved.bytes, total_len);
        assert_eq!(backend.published_bytes("LargePsd.capy").unwrap().len() as u64, total_len);
    }

    #[test]
    fn web_gallery_oversized_capy_refused_before_full_read_and_reserves_before_body() {
        use ctk_runtime::platform::{LoopHost, ThreadLoopHost};

        let en = Localizer::shared(layer_ui::UiLanguage::English);
        let worker = ThreadLoopHost::default().worker_lane("test-web-gallery-capy").unwrap();
        let total_len = 4 * 1024 * 1024usize;
        let process_budget = layer_core::MemoryBudget::process();
        let worker_rt = GalleryImportRuntime { worker: Some(&worker), yielder: TurnYielder::immediate(), memory_budget: &process_budget };

        let (sized, sized_m) = GuardedWebFile::handle("Huge.capy", GuardedWebSource::SyntheticZip(total_len), Some(total_len as u64), None, None);
        let tight_backend = MockWebOpfsBackend::new(Some(web_storage_estimate(128 * 1024)));
        assert!(matches!(run_web_single(&tight_backend, &sized, &worker_rt, &en), SingleGalleryImportResult::Failed { ref reason, .. } if reason == layer_core::package::storage_budget::STORAGE_UNAVAILABLE));
        assert_eq!((sized_m.bytes_read.load(Ordering::Relaxed), sized_m.ensure_calls.load(Ordering::Relaxed), tight_backend.published_count()), (0, 0, 0));

        let (mem_file, mem_m) = GuardedWebFile::handle("HugeNoEstimate.capy", GuardedWebSource::SyntheticZip(total_len), Some(total_len as u64), None, None);
        let no_est = MockWebOpfsBackend::new(None);
        let tight_mem = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts::default());
        let _hold = tight_mem.admit_import(tight_mem.import_headroom_bytes().saturating_sub(256 * 1024)).unwrap();
        let tight_rt = GalleryImportRuntime { worker: Some(&worker), yielder: TurnYielder::immediate(), memory_budget: &tight_mem };
        assert!(matches!(run_web_single(&no_est, &mem_file, &tight_rt, &en), SingleGalleryImportResult::Failed { ref reason, .. } if reason == en.text(MessageId::DOCUMENTS_IMPORT_ERROR_TOO_LARGE).as_ref()));
        assert_eq!((mem_m.bytes_read.load(Ordering::Relaxed), mem_m.ensure_calls.load(Ordering::Relaxed)), (0, 0));

        let (stream_file, stream_m) = GuardedWebFile::handle("UnsizedHuge.capy", GuardedWebSource::SyntheticZip(total_len), None, None, None);
        let stream_rt = GalleryImportRuntime { worker: None, yielder: TurnYielder::immediate(), memory_budget: &process_budget };
        assert!(matches!(run_web_single(&tight_backend, &stream_file, &stream_rt, &en), SingleGalleryImportResult::Failed { ref reason, .. } if reason == layer_core::package::storage_budget::STORAGE_UNAVAILABLE));
        assert!(!stream_m.hit_eof.load(Ordering::Relaxed));
        assert!(stream_m.bytes_read.load(Ordering::Relaxed) < 512 * 1024);
        assert_eq!(stream_m.ensure_calls.load(Ordering::Relaxed), 0);

        let valid_doc = layer_core::Document::new(PortableId::random(), 64, 48, layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() });
        let capture = layer_core::Editor::new(valid_doc).capture(1, Default::default()).unwrap();
        let mut valid_bytes = Vec::new();
        PreparedPackage::prepare(&capture, None, &AtomicBool::new(false)).unwrap().write(&mut valid_bytes, &AtomicBool::new(false)).unwrap();

        let local_budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts::default());
        let headroom_before = local_budget.import_headroom_bytes();
        let observed_reserved = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let (budget_hook, observed_hook) = (local_budget.clone(), Arc::clone(&observed_reserved));
        let (valid_handle, valid_m) = GuardedWebFile::handle(
            "ValidWeb.capy", GuardedWebSource::Bytes(Arc::from(valid_bytes.clone())), Some(valid_bytes.len() as u64),
            Some(std::thread::current().id()),
            Some(Arc::new(move || { observed_hook.store(headroom_before.saturating_sub(budget_hook.import_headroom_bytes()), Ordering::Relaxed); })),
        );
        let roomy = MockWebOpfsBackend::new(Some(web_storage_estimate(64 * 1024 * 1024)));
        let local_rt = GalleryImportRuntime { worker: Some(&worker), yielder: TurnYielder::immediate(), memory_budget: &local_budget };
        assert!(matches!(run_web_single(&roomy, &valid_handle, &local_rt, &en), SingleGalleryImportResult::Drawing { ref drawing, .. } if drawing.name == "ValidWeb" && drawing.canvas_size == Some([64, 48])));
        assert!(observed_reserved.load(Ordering::Relaxed) >= valid_bytes.len() as u64);
        assert_eq!(valid_m.ensure_calls.load(Ordering::Relaxed), 0);
        assert!(valid_m.opens.load(Ordering::Relaxed) >= 1);
        assert_eq!(roomy.published_bytes("ValidWeb.capy").unwrap(), valid_bytes);
    }

    #[test]
    fn m4_non_seekable_photo_over_free_headroom_imports_through_temp_spool() {
        use ctk_runtime::services::{PlatformFile, ReadSeek};
        use std::io::Write;
        use std::sync::atomic::AtomicUsize;

        let (dir, roots) = temp_roots("m4-non-seekable-photo-temp-spool");
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let temp_dir = layer_core::temp_files::directory().unwrap().to_path_buf();
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();
        let inner = make_recovery_backend(&primary, &fallback, &cache, true);
        let controlled = ControlledGalleryBackend::new(inner);
        let en = Localizer::shared(layer_ui::UiLanguage::English);

        struct NonSeekableReader {
            data: Vec<u8>,
            pos: usize,
        }
        impl Read for NonSeekableReader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let avail = (self.data.len() - self.pos).min(buf.len());
                buf[..avail].copy_from_slice(&self.data[self.pos..self.pos + avail]);
                self.pos += avail;
                Ok(avail)
            }
        }
        impl Seek for NonSeekableReader {
            fn seek(&mut self, _pos: SeekFrom) -> std::io::Result<u64> {
                Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "Illegal seek"))
            }
        }
        struct OneShotPipeFile {
            name: String,
            bytes: Mutex<Option<Vec<u8>>>,
            opens: Arc<AtomicUsize>,
        }
        impl PlatformFile for OneShotPipeFile {
            fn name(&self) -> &str { &self.name }
            fn uri(&self) -> &str { &self.name }
            fn local_path(&self) -> Option<&Path> { None }
            fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> {
                self.opens.fetch_add(1, Ordering::Relaxed);
                let data = self
                    .bytes
                    .lock()
                    .unwrap()
                    .take()
                    .ok_or_else(|| std::io::Error::other("pipe stream can only be opened once"))?;
                Ok(Box::new(NonSeekableReader { data, pos: 0 }))
            }
            fn write(&self) -> std::io::Result<Box<dyn Write + Send>> {
                Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "read-only"))
            }
        }

        const TINY_PNG: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x02, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x72, 0xb6, 0x0d, 0x24, 0x00, 0x00, 0x00, 0x11, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0, 0x1f, 0x84, 0x19, 0x60, 0x0c, 0x00, 0x47, 0xca,
            0x07, 0xf9, 0x67, 0x59, 0x6e, 0xb7, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44,
            0xae, 0x42, 0x60, 0x82,
        ];
        let pad_len = 512 * 1024usize;
        let pad_type = *b"pAdD";
        let pad_body = vec![0u8; pad_len];
        let mut crc = 0xffff_ffffu32;
        for &byte in pad_type.iter().chain(pad_body.iter()) {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
            }
        }
        crc ^= 0xffff_ffff;
        let iend_offset = TINY_PNG.len() - 12;
        let mut padded_png = Vec::with_capacity(TINY_PNG.len() + 12 + pad_len);
        padded_png.extend_from_slice(&TINY_PNG[..iend_offset]);
        padded_png.extend_from_slice(&(pad_len as u32).to_be_bytes());
        padded_png.extend_from_slice(&pad_type);
        padded_png.extend_from_slice(&pad_body);
        padded_png.extend_from_slice(&crc.to_be_bytes());
        padded_png.extend_from_slice(&TINY_PNG[iend_offset..]);

        let tight_headroom = 256 * 1024u64;
        assert!(padded_png.len() as u64 > tight_headroom);
        let tight_mem = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts::default());
        let _hold = tight_mem
            .admit_import(tight_mem.import_headroom_bytes().saturating_sub(tight_headroom))
            .unwrap();
        assert_eq!(tight_mem.import_headroom_bytes(), tight_headroom);

        thread_local! {
            static PHOTO_TEST_BUDGET: std::cell::RefCell<Option<layer_core::MemoryBudget>> =
                const { std::cell::RefCell::new(None) };
        }
        fn decode_against_tight_budget(
            input: &mut dyn layer_host::photo_reader::Input,
            limits: layer_color::photo::DecodeLimits,
            cancelled: &AtomicBool,
        ) -> Result<layer_color::photo::DecodedLayeredPhoto, String> {
            assert_eq!(limits.codec_bytes, 256 * 1024);
            let budget = PHOTO_TEST_BUDGET.with(|slot| slot.borrow().clone().unwrap());
            let mut decoded = layer_color::photo::read_photo_reserved(
                std::io::BufReader::new(input),
                limits,
                cancelled,
                &budget,
            )?;
            decoded.reservation = None;
            Ok(decoded.into_layered())
        }

        PHOTO_TEST_BUDGET.with(|slot| *slot.borrow_mut() = Some(tight_mem.clone()));
        let runtime = GalleryImportRuntime {
            worker: None,
            yielder: TurnYielder::immediate(),
            memory_budget: &tight_mem,
        };
        let opens = Arc::new(AtomicUsize::new(0));
        let pipe = FileHandle::new(OneShotPipeFile {
            name: "LargeMetaPhoto.png".into(),
            bytes: Mutex::new(Some(padded_png.clone())),
            opens: Arc::clone(&opens),
        });
        let result = pollster::block_on(import_single_gallery_file(
            controlled.as_ref(),
            &pipe,
            &FolderId::primary(),
            None,
            "Android",
            decode_against_tight_budget,
            layer_ui::PhotoOpenPolicy::default(),
            None,
            &runtime,
            &en,
            &Arc::new(AtomicBool::new(false)),
        ));
        PHOTO_TEST_BUDGET.with(|slot| *slot.borrow_mut() = None);

        match result {
            SingleGalleryImportResult::Drawing { drawing, .. } => {
                assert_eq!(drawing.name, "LargeMetaPhoto");
                assert_eq!(drawing.canvas_size, Some([2, 2]));
            }
            SingleGalleryImportResult::Failed { reason, .. } => {
                panic!("expected non-seekable photo over free headroom to import via temp spool, failed: {reason}")
            }
            SingleGalleryImportResult::Cancelled => panic!("unexpected cancel"),
            SingleGalleryImportResult::Psd { .. } => panic!("expected Drawing, got Psd"),
        }
        assert_eq!(opens.load(Ordering::Relaxed), 1);
        assert!(
            controlled.sampled_storage_dirs().contains(&temp_dir),
            "expected non-seekable photo import to spool in temp_dir {temp_dir:?}, sampled: {:?}",
            controlled.sampled_storage_dirs()
        );
        assert_eq!(
            std::fs::read_dir(&temp_dir)
                .unwrap()
                .filter_map(Result::ok)
                .filter(|e| e.file_name().to_string_lossy().starts_with(&format!(".capy-photo-{}-", std::process::id())))
                .filter(|e| std::fs::read(e.path()).is_ok_and(|spooled| spooled == padded_png))
                .count(),
            0
        );

        let full_scope = format!("test-photo-temp-full-{}", PortableId::random());
        controlled.set_storage_facts_for_dir(&temp_dir, &full_scope, Some(0));
        let opens_full = Arc::new(AtomicUsize::new(0));
        let pipe_full = FileHandle::new(OneShotPipeFile {
            name: "NoTempSpace.png".into(),
            bytes: Mutex::new(Some(padded_png)),
            opens: Arc::clone(&opens_full),
        });
        let full_result = pollster::block_on(import_single_gallery_file(
            controlled.as_ref(),
            &pipe_full,
            &FolderId::primary(),
            None,
            "Android",
            layer_host::photo_reader::local_layers,
            layer_ui::PhotoOpenPolicy::default(),
            None,
            &runtime,
            &en,
            &Arc::new(AtomicBool::new(false)),
        ));
        assert!(matches!(
            full_result,
            SingleGalleryImportResult::Failed { ref reason, .. }
                if reason == layer_core::package::storage_budget::STORAGE_UNAVAILABLE
        ));
        assert_eq!(opens_full.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn m4_sidebar_selected_location_receives_gallery_imports() {
        let (dir, roots) = temp_roots("m4-sidebar-location-import");
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let primary = dir.join("documents");
        let added = dir.join("client-work");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();
        std::fs::create_dir_all(&added).unwrap();

        let added_id = FolderId("added-client".into());
        let backend = Arc::new(layer_host::gallery::NativeGalleryBackend::new(
            vec![
                layer_host::gallery::GalleryFolderRoot {
                    id: FolderId::primary(),
                    role: layer_ui::gallery::FolderRole::Primary,
                    kind: layer_ui::gallery::GalleryFolderKind::Documents { folder_name: None },
                    path: primary.clone(),
                    access_override: None,
                },
                layer_host::gallery::GalleryFolderRoot {
                    id: added_id.clone(),
                    role: layer_ui::gallery::FolderRole::Custom,
                    kind: layer_ui::gallery::GalleryFolderKind::Added {
                        label: "Client Work".into(),
                        place: None,
                    },
                    path: added.clone(),
                    access_override: None,
                },
                layer_host::gallery::GalleryFolderRoot {
                    id: FolderId::fallback(),
                    role: layer_ui::gallery::FolderRole::Fallback,
                    kind: layer_ui::gallery::GalleryFolderKind::OnDevice,
                    path: fallback,
                    access_override: None,
                },
            ],
            layer_host::gallery::ThumbnailCache::new(cache),
        ));

        let psd_path = dir.join("ClientPoster.psd");
        write_test_psd_with_changes(&psd_path);

        let mut owner = OwnerFixture::with_gallery([1200, 800], roots, backend);
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |o| {
            o.runtime().gallery.state.screen == ScreenMode::Gallery
        }));

        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::SelectLocation { folder: Some(added_id.clone()) },
        });
        assert!(settle_until(&mut owner, |o| {
            o.runtime().gallery.state.active_location.as_ref() == Some(&added_id)
        }));

        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::local(&psd_path)],
            target: layer_ui::FileDropTarget::Gallery,
            position_logical: [400.0, 400.0],
        });
        assert!(settle_until(&mut owner, |o| {
            o.runtime().gallery.state.import_progress.is_none()
                && o.runtime().gallery.state.drawings.iter().any(|d| {
                    d.name == "ClientPoster" && d.id.folder == added_id
                })
        }));

        assert!(added.join("ClientPoster.capy").is_file());
        assert!(!primary.join("ClientPoster.capy").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct HeldFolderPicker {
        settings: ctk_runtime::services::SystemSettingsSource,
        open: std::sync::Mutex<Vec<ctk_runtime::services::Completion<FileChoice>>>,
        photos: std::sync::Mutex<Vec<ctk_runtime::services::Completion<FileChoice>>>,
    }

    impl HeldFolderPicker {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                settings: ctk_runtime::services::SystemSettingsSource::new(Default::default()),
                open: std::sync::Mutex::new(Vec::new()),
                photos: std::sync::Mutex::new(Vec::new()),
            })
        }
    }

    impl PlatformServices for HeldFolderPicker {
        fn choose_files(&self, _: FileChooserRequest, done: ctk_runtime::services::Completion<FileChoice>) -> ctk_runtime::services::Pending {
            self.open.lock().unwrap().push(done);
            ctk_runtime::services::Pending::done()
        }
        fn choose_photos(
            &self,
            _: ctk_runtime::services::PhotoRepresentationPicker,
            done: ctk_runtime::services::Completion<FileChoice>,
        ) -> ctk_runtime::services::Pending {
            self.photos.lock().unwrap().push(done);
            ctk_runtime::services::Pending::done()
        }
        fn clipboard_kinds(&self, _: ctk_runtime::services::ClipboardSource) -> ctk_runtime::services::DataKinds {
            ctk_runtime::services::DataKinds::empty()
        }
        fn read_clipboard(
            &self,
            _: ctk_runtime::services::ClipboardSource,
            _: ctk_runtime::services::DataKinds,
            done: ctk_runtime::services::Completion<Option<ctk_runtime::services::DataPayload>>,
        ) -> ctk_runtime::services::Pending {
            done(Ok(None));
            ctk_runtime::services::Pending::done()
        }
        fn write_clipboard(&self, _: ctk_runtime::services::ClipboardSource, _: ctk_runtime::services::DataPayload, done: ctk_runtime::services::Completion<()>) {
            done(Ok(()));
        }
        fn capabilities(&self) -> ctk_runtime::services::ServiceCapabilities {
            ctk_runtime::services::ServiceCapabilities { show_in_files: true, share_files: false, folder_picker: true, photo_picker: true, save_picker_empties_file: false, saves_download: false }
        }
        fn system_settings(&self) -> &ctk_runtime::services::SystemSettingsSource { &self.settings }
    }

    fn held_folder_picker_owner(label: &str) -> (PathBuf, Arc<HeldFolderPicker>, OwnerFixture) {
        let (dir, roots) = temp_roots(label);
        let picker = HeldFolderPicker::new();
        let mut owner = OwnerFixture::with_platform([1200, 800], Some(roots), Arc::clone(&picker) as Arc<dyn PlatformServices>);
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.listed));
        (dir, picker, owner)
    }

    #[test]
    fn photos_from_the_photo_picker_import_into_the_open_location_like_chosen_files() {
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let (dir, roots) = temp_roots("owner-photo-picker-import");
        let primary = dir.join("documents");
        let picked = dir.join("picked").join("IMG_0042.png");
        std::fs::create_dir_all(&primary).unwrap();
        std::fs::create_dir_all(picked.parent().unwrap()).unwrap();
        let pixels: Vec<u8> = (0..40 * 20).flat_map(|i| [(i % 40 * 6) as u8, 120, 200, 255]).collect();
        std::fs::write(&picked, Preview::from_rgba([40, 20], pixels.into()).unwrap().encoded().as_ref()).unwrap();
        let picker = HeldFolderPicker::new();
        let backend = make_recovery_backend(&primary, &roots.fallback_gallery(), &roots.thumbnails(), true);
        let mut owner = OwnerFixture::with_gallery_and_platform([1280, 800], roots, backend, Arc::clone(&picker) as Arc<dyn PlatformServices>);
        assert!(settle_until(&mut owner, |owner| matches!(owner.runtime().gallery.launch, Launch::Decided)));
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.deliver();
        owner.turn();
        assert!(owner.worker.complete_launch_frame());
        owner.settle(16);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.screen == ScreenMode::Gallery));
        assert!(owner.runtime().gallery.capabilities.photo_picker);

        owner.dispatch(UiAction::Gallery { action: GalleryAction::ImportPhotos });
        assert!(settle_until(&mut owner, |_| picker.photos.lock().unwrap().len() == 1), "Photos opens the photo picker");
        assert!(picker.open.lock().unwrap().is_empty(), "Photos does not open the file picker");
        let done = picker.photos.lock().unwrap().pop().unwrap();
        done(Ok(FileChoice::Selected(vec![FileHandle::local(&picked)])));
        assert!(settle_until(&mut owner, |owner| {
            let state = &owner.runtime().gallery.state;
            state.import_progress.is_none()
                && state.drawings.iter().any(|d| d.name == "IMG_0042" && d.id.folder == FolderId::primary() && !d.importing)
        }));
        assert_eq!(capy_files_in(&primary), vec![primary.join("IMG_0042.capy")]);

        let failed = Localizer::shared(layer_ui::UiLanguage::English).text(MessageId::GALLERY_ERROR_IMPORT);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::ImportPhotos });
        assert!(settle_until(&mut owner, |_| picker.photos.lock().unwrap().len() == 1));
        let done = picker.photos.lock().unwrap().pop().unwrap();
        done(Err(ctk_runtime::services::ServiceError::Failed("The photos could not be loaded".into())));
        assert!(
            settle_until(&mut owner, |owner| owner.notice().as_deref() == Some(&*failed)),
            "photos that all fail to load say the file couldn't open, not the chooser: {:?}",
            owner.notice()
        );

        owner.dispatch(UiAction::Gallery { action: GalleryAction::Import });
        assert!(settle_until(&mut owner, |_| picker.open.lock().unwrap().len() == 1), "Files opens the file picker");
        assert!(picker.photos.lock().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn add_folder_clicks_while_the_folder_picker_is_open_do_not_queue_more_pickers() {
        let (dir, picker, mut owner) = held_folder_picker_owner("owner-one-folder-picker");
        for _ in 0..3 {
            owner.dispatch(UiAction::Gallery { action: GalleryAction::AddFolder });
        }
        owner.dispatch(UiAction::Gallery { action: GalleryAction::ReconnectFolder });
        for _ in 0..100 {
            owner.turn();
        }
        assert_eq!(picker.open.lock().unwrap().len(), 1, "one folder picker at a time");
        let done = picker.open.lock().unwrap().pop().unwrap();
        done(Ok(FileChoice::Cancelled));
        for _ in 0..100 {
            owner.turn();
        }
        owner.dispatch(UiAction::Gallery { action: GalleryAction::AddFolder });
        assert!(settle_until(&mut owner, |_| picker.open.lock().unwrap().len() == 1), "the next click opens a picker once the last one closed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn owner_add_create_move_remove_folder_persists_settings_and_keeps_files_on_disk() {
        use ctk_runtime::lifecycle::{Lifecycle, PlatformEvent};
        use std::sync::Mutex;
        struct FolderPickerServices {
            settings: ctk_runtime::services::SystemSettingsSource,
            chosen: Mutex<Vec<std::path::PathBuf>>,
            released: Arc<Mutex<Vec<String>>>,
        }
        impl PlatformServices for FolderPickerServices {
            fn choose_files(
                &self,
                request: FileChooserRequest,
                done: ctk_runtime::services::Completion<FileChoice>,
            ) -> ctk_runtime::services::Pending {
                assert_eq!(request.mode, FileChooserMode::OpenFolder);
                let choice = match self.chosen.lock().unwrap().pop() {
                    Some(path) => FileChoice::Selected(vec![FileHandle::local(path)]),
                    None => FileChoice::Cancelled,
                };
                done(Ok(choice));
                ctk_runtime::services::Pending::done()
            }
            fn clipboard_kinds(&self, _: ctk_runtime::services::ClipboardSource) -> ctk_runtime::services::DataKinds {
                ctk_runtime::services::DataKinds::empty()
            }
            fn read_clipboard(
                &self,
                _: ctk_runtime::services::ClipboardSource,
                _: ctk_runtime::services::DataKinds,
                done: ctk_runtime::services::Completion<Option<ctk_runtime::services::DataPayload>>,
            ) -> ctk_runtime::services::Pending {
                done(Ok(None));
                ctk_runtime::services::Pending::done()
            }
            fn write_clipboard(
                &self,
                _: ctk_runtime::services::ClipboardSource,
                _: ctk_runtime::services::DataPayload,
                done: ctk_runtime::services::Completion<()>,
            ) {
                done(Ok(()));
            }
            fn capabilities(&self) -> ctk_runtime::services::ServiceCapabilities {
                ctk_runtime::services::ServiceCapabilities {
                    show_in_files: true,
                    share_files: false,
                    folder_picker: true,
                    photo_picker: false,
                    save_picker_empties_file: false,
                    saves_download: false,
                }
            }
            fn release_folder_access(&self, token: &str) {
                self.released.lock().unwrap().push(token.to_owned());
            }
            fn system_settings(&self) -> &ctk_runtime::services::SystemSettingsSource {
                &self.settings
            }
        }

        let (dir, roots) = temp_roots("owner-add-folder");
        let extra = dir.join("Projects").join("Comics");
        std::fs::create_dir_all(&extra).unwrap();
        let released = Arc::new(Mutex::new(Vec::new()));
        let platform: Arc<dyn PlatformServices> = Arc::new(FolderPickerServices {
            settings: ctk_runtime::services::SystemSettingsSource::new(Default::default()),
            chosen: Mutex::new(vec![extra.clone()]),
            released: Arc::clone(&released),
        });
        let mut owner = OwnerFixture::with_platform([1200, 800], Some(roots), platform);
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.listed
                && owner.runtime().gallery.state.screen == ScreenMode::Gallery
        }));

        owner.dispatch(UiAction::Gallery { action: GalleryAction::AddFolder });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().state().settings.gallery_added_folders.len() == 1
                && owner.runtime().gallery.state.active_location.is_some()
                && owner
                    .runtime()
                    .gallery
                    .state
                    .folders
                    .iter()
                    .any(|f| f.role == layer_ui::gallery::FolderRole::Custom)
        }));
        let added_id = owner.runtime().gallery.state.active_location.clone().unwrap();
        assert_eq!(owner.session().state().settings.gallery_added_folders[0].label, "Comics");
        assert_eq!(owner.session().state().settings.gallery_added_folders[0].place.as_deref(), Some("Projects"));

        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::CreateFolder { folder: Some(added_id.clone()), name: Some("Chapter 1".into()), parent: None },
        });
        assert!(settle_until(&mut owner, |_| extra.join("Chapter 1").is_dir()));

        let seed_doc = layer_core::Document::new(
            PortableId::random(),
            160,
            120,
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        let capture = layer_core::Editor::new(seed_doc).capture(1, Default::default()).unwrap();
        let prepared = PreparedPackage::prepare(&capture, None, &AtomicBool::new(false)).unwrap();
        let mut raw = Vec::new();
        prepared.write(&mut raw, &AtomicBool::new(false)).unwrap();
        std::fs::write(extra.join("Chapter 1").join("External.capy"), &raw).unwrap();

        owner.send(OwnerMsg::Platform(PlatformEvent::Lifecycle(Lifecycle::Active)));
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.drawings.iter().any(|d| {
                d.id.folder == added_id && d.name == "External" && d.stack.as_deref() == Some("Chapter 1")
            })
        }));

        let external_ref = owner
            .runtime()
            .gallery
            .state
            .drawings
            .iter()
            .find(|d| d.id.folder == added_id && d.name == "External")
            .unwrap()
            .id
            .clone();
        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::MoveToLocation {
                targets: vec![external_ref],
                folder: FolderId::primary(),
            },
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.drawings.iter().any(|d| {
                d.id.folder == FolderId::primary() && d.name == "External"
            })
        }));

        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::RemoveAddedFolder { folder: added_id.clone() },
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().state().settings.gallery_added_folders.is_empty()
                && owner.runtime().gallery.state.active_location.is_none()
        }));
        assert!(extra.exists(), "Remove from sidebar must never delete files on disk");
        assert_eq!(released.lock().unwrap().as_slice(), &[extra.to_string_lossy().into_owned()]);

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_folder_opens_to_its_empty_state_and_stays_through_list_refreshes() {
        let (dir, roots) = temp_roots("owner-empty-folder");
        let gallery_dir = roots.fallback_gallery();
        std::fs::create_dir_all(gallery_dir.join("Studies")).unwrap();
        let mut owner = OwnerFixture::with_storage([1200, 800], Some(roots));
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.subdirectories.iter().any(|(_, name)| name == "Studies")
        }));

        owner.dispatch(UiAction::Gallery { action: GalleryAction::EnterStack { name: "Studies".into() } });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.route == GalleryRoute::Stack { name: "Studies".into() }
        }));
        std::fs::create_dir_all(gallery_dir.join("Sketches")).unwrap();
        owner.dispatch(UiAction::Gallery { action: GalleryAction::RetryFolder });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.subdirectories.iter().any(|(_, name)| name == "Sketches")
        }));

        let runtime = owner.runtime();
        assert_eq!(runtime.gallery.state.route, GalleryRoute::Stack { name: "Studies".into() });
        assert!(runtime.gallery.state.visible_items().is_empty());

        owner.dispatch(UiAction::Gallery { action: GalleryAction::LeaveStack });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.route == GalleryRoute::Root));
        let runtime = owner.runtime();
        let listed: Vec<String> = runtime
            .gallery
            .state
            .visible_items()
            .iter()
            .map(|item| item.name().to_owned())
            .collect();
        assert_eq!(listed, vec!["Sketches".to_owned(), "Studies".to_owned()]);

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_recently_deleted_stays_open_across_a_listing() {
        let (dir, roots) = temp_roots("owner-empty-trash-route");
        let mut owner = OwnerFixture::with_storage([1200, 800], Some(roots));
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.listed));
        assert_eq!(owner.runtime().gallery.state.trash_count(), 0);

        owner.dispatch(UiAction::Gallery { action: GalleryAction::EnterTrash });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.route == GalleryRoute::Trash));
        owner.hold_lane("capy-gallery", true);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::RetryFolder });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.listing_in_flight));
        owner.hold_lane("capy-gallery", false);
        assert!(settle_until(&mut owner, |owner| !owner.runtime().gallery.listing_in_flight));

        assert_eq!(owner.runtime().gallery.state.route, GalleryRoute::Trash);
        assert!(owner.runtime().snapshot.gallery.empty);

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_folder_stays_open_when_a_listing_that_predates_it_arrives() {
        let (dir, roots) = temp_roots("owner-new-folder-race");
        let mut owner = OwnerFixture::with_storage([1200, 800], Some(roots.clone()));
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.listed));

        owner.hold_lane("capy-gallery", true);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::RetryFolder });
        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::CreateFolder { folder: None, name: Some("Studies".into()), parent: None },
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.listing_in_flight && owner.runtime().gallery.mutations_in_flight == 1
        }));
        owner.hold_lane("capy-gallery", false);
        assert!(settle_until(&mut owner, |owner| {
            let gallery = &owner.runtime().gallery;
            gallery.mutations_in_flight == 0
                && !gallery.listing_in_flight
                && gallery.state.subdirectories.iter().any(|(_, name)| name == "Studies")
        }));

        assert_eq!(owner.runtime().gallery.state.route, GalleryRoute::Stack { name: "Studies".into() });

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn write_blank_capy(path: &std::path::Path) {
        write_capy(path, [64, 64], false);
    }

    fn write_capy(path: &std::path::Path, [width, height]: [u32; 2], with_preview: bool) {
        let document = layer_core::Document::new(
            PortableId::random(),
            width,
            height,
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        let capture = layer_core::Editor::new(document).capture(1, Default::default()).unwrap();
        let cancelled = AtomicBool::new(false);
        let preview = with_preview.then(|| CapturedPreview {
            checkpoint: capture.checkpoint,
            context: capture.artwork.outputs.get(capture.artwork.default_output).unwrap().context.clone(),
            preview: Preview::from_rgba([4, 3], [30, 90, 150, 255].repeat(12).into()).unwrap(),
        });
        let prepared = PreparedPackage::prepare(&capture, preview, &cancelled).unwrap();
        let mut bytes = Vec::new();
        prepared.write(&mut bytes, &cancelled).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn folder_names(owner: &OwnerFixture) -> Vec<String> {
        let mut names: Vec<String> = owner.runtime().gallery.state.subdirectories.iter().map(|(_, name)| name.clone()).collect();
        names.sort();
        names
    }

    #[test]
    fn deleting_a_folder_removes_an_empty_one_and_one_with_drawings_but_keeps_one_holding_other_files() {
        let (dir, roots) = temp_roots("owner-delete-folder");
        let gallery_dir = roots.fallback_gallery();
        std::fs::create_dir_all(gallery_dir.join("Empty")).unwrap();
        std::fs::create_dir_all(gallery_dir.join("Full")).unwrap();
        std::fs::create_dir_all(gallery_dir.join("Holds")).unwrap();
        write_blank_capy(&gallery_dir.join("Full").join("Page.capy"));
        std::fs::write(gallery_dir.join("Holds").join("notes.txt"), b"keep").unwrap();
        let mut owner = OwnerFixture::with_storage([1200, 800], Some(roots));
        assert!(settle_until(&mut owner, |owner| folder_names(owner) == ["Empty", "Full", "Holds"]));

        owner.dispatch(UiAction::Gallery { action: GalleryAction::DeleteStack { name: "Empty".into(), location: None } });
        assert!(settle_until(&mut owner, |owner| folder_names(owner) == ["Full", "Holds"]));
        assert!(!gallery_dir.join("Empty").exists());

        owner.dispatch(UiAction::Gallery { action: GalleryAction::DeleteStack { name: "Full".into(), location: None } });
        assert!(settle_until(&mut owner, |owner| folder_names(owner) == ["Holds"]));
        assert!(!gallery_dir.join("Full").exists());
        assert_eq!(owner.runtime().gallery.state.trash_count(), 1);

        owner.dispatch(UiAction::Gallery { action: GalleryAction::DeleteStack { name: "Holds".into(), location: None } });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.mutations_in_flight == 0));
        owner.settle(64);
        assert_eq!(folder_names(&owner), ["Holds"]);
        assert_eq!(std::fs::read(gallery_dir.join("Holds").join("notes.txt")).unwrap(), b"keep");

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_stays_listed_after_its_last_drawing_is_trashed() {
        let (dir, roots) = temp_roots("owner-emptied-folder");
        let gallery_dir = roots.fallback_gallery();
        std::fs::create_dir_all(gallery_dir.join("Studies")).unwrap();
        write_blank_capy(&gallery_dir.join("Studies").join("Page.capy"));
        let mut owner = OwnerFixture::with_storage([1200, 800], Some(roots));
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.drawings.len() == 1));

        let target = owner.runtime().gallery.state.drawings[0].id.clone();
        owner.dispatch(UiAction::Gallery { action: GalleryAction::Delete { targets: vec![target] } });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.trash_count() == 1));
        owner.settle(64);

        assert_eq!(folder_names(&owner), ["Studies"]);
        assert!(gallery_dir.join("Studies").is_dir());

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_saves_when_focus_leaves_and_reverts_with_a_notice_when_the_name_is_taken() {
        let (dir, roots) = temp_roots("owner-rename-blur");
        let gallery_dir = roots.fallback_gallery();
        std::fs::create_dir_all(&gallery_dir).unwrap();
        write_blank_capy(&gallery_dir.join("Alpha.capy"));
        write_blank_capy(&gallery_dir.join("Beta.capy"));
        let mut owner = OwnerFixture::with_gallery([1200, 800], roots.clone(), crate::capy_app::default_gallery_backend(&roots).unwrap());
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided) && owner.runtime().gallery.state.drawings.len() == 2
        }));
        owner.settle(64);
        owner.report_launch_presented();
        owner.settle(64);
        owner.report_launch_presented();
        owner.settle(64);
        let drawing = |owner: &OwnerFixture, name: &str| {
            owner.runtime().gallery.state.drawings.iter().find(|d| d.name == name).map(|d| d.id.clone())
        };
        let rename_with = |owner: &mut OwnerFixture, from: &str, text: &str, finish: fn(u64) -> GalleryAction| {
            let target = RenameTarget::Drawing(drawing(owner, from).unwrap());
            owner.dispatch(UiAction::Gallery { action: GalleryAction::BeginRename { target } });
            assert!(settle_until(owner, |owner| owner.runtime().gallery.state.rename.is_some()));
            let id = owner.runtime().gallery.state.rename.as_ref().unwrap().id;
            owner.dispatch(UiAction::Gallery { action: GalleryAction::EditRename { id, text: text.into() } });
            assert!(settle_until(owner, |owner| {
                owner.runtime().gallery.state.rename.as_ref().is_some_and(|draft| draft.text == text)
            }));
            owner.dispatch(UiAction::Gallery { action: finish(id) });
            assert!(settle_until(owner, |owner| {
                owner.runtime().gallery.state.rename.is_none() && owner.runtime().gallery.mutations_in_flight == 0
            }));
        };

        rename_with(&mut owner, "Alpha", "Gamma", |id| GalleryAction::CommitRenameOnBlur { id });
        assert!(settle_until(&mut owner, |owner| drawing(owner, "Gamma").is_some()));
        assert!(gallery_dir.join("Gamma.capy").is_file() && !gallery_dir.join("Alpha.capy").exists());

        rename_with(&mut owner, "Gamma", "Beta", |id| GalleryAction::CommitRenameOnBlur { id });
        assert!(gallery_dir.join("Gamma.capy").is_file());
        let notice = owner.session().state().notice.as_ref().map(|notice| notice.text.clone());
        assert!(notice.is_some_and(|text| !text.is_empty()), "the taken name is reported as a notice");

        let notice_id = owner.session().state().notice.as_ref().map(|notice| notice.id);
        rename_with(&mut owner, "Gamma", "Gamma", |id| GalleryAction::CommitRenameOnBlur { id });
        assert_eq!(owner.session().state().notice.as_ref().map(|notice| notice.id), notice_id, "an unchanged name does nothing");

        rename_with(&mut owner, "Gamma", "Delta", |id| GalleryAction::CancelRename { id });
        assert!(gallery_dir.join("Gamma.capy").is_file() && !gallery_dir.join("Delta.capy").exists());

        let target = RenameTarget::Drawing(drawing(&owner, "Gamma").unwrap());
        owner.dispatch(UiAction::Gallery { action: GalleryAction::BeginRename { target } });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.rename.is_some()));
        let id = owner.runtime().gallery.state.rename.as_ref().unwrap().id;
        owner.dispatch(UiAction::Gallery { action: GalleryAction::EditRename { id, text: "Beta".into() } });
        owner.dispatch(UiAction::Gallery { action: GalleryAction::CommitRename { id } });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.rename.as_ref().is_some_and(|draft| draft.error.is_some())
        }));

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn added_folder_resolution_runs_off_owner_thread_and_persists_refreshed_tokens() {
        let (dir, roots) = temp_roots("owner-bookmark-off-thread");
        let primary = dir.join("primary");
        let extra = dir.join("Projects").join("Comics");
        std::fs::create_dir_all(&primary).unwrap();
        std::fs::create_dir_all(&extra).unwrap();

        let added_id = FolderId("added-apple-comics".into());
        let initial_settings = layer_ui::Settings {
            gallery_added_folders: vec![
                layer_ui::SavedAddedFolder::new(
                    added_id.clone(),
                    "Comics".into(),
                    Some("Projects".into()),
                    "bookmark:stale".into(),
                )
                .unwrap(),
            ],
            ..layer_ui::Settings::default()
        };
        let settings_path = roots.settings();
        if let Some(parent) = settings_path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&settings_path, serde_json::to_string(&initial_settings).unwrap()).unwrap();

        let owner_thread = std::thread::current().id();
        let resolve_threads = Arc::new(std::sync::Mutex::new(Vec::new()));
        let threads_probe = Arc::clone(&resolve_threads);
        let extra_path = extra.clone();
        let backend = Arc::new(
            layer_host::gallery::NativeGalleryBackend::new(
                vec![layer_host::gallery::GalleryFolderRoot {
                    id: FolderId::primary(),
                    role: layer_ui::gallery::FolderRole::Primary,
                    kind: layer_ui::gallery::GalleryFolderKind::OnDevice,
                    path: primary,
                    access_override: None,
                }],
                layer_host::gallery::ThumbnailCache::new(roots.thumbnails()),
            )
            .with_added_resolver(Arc::new(move |token| {
                threads_probe.lock().unwrap().push(std::thread::current().id());
                let refreshed_token = (token == "bookmark:stale").then(|| "bookmark:fresh".to_owned());
                Ok(layer_host::gallery::ResolvedAddedFolder {
                    path: extra_path.clone(),
                    guard: None,
                    refreshed_token,
                })
            })),
        );

        let mut owner = OwnerFixture::with_gallery([1200, 800], roots, backend);
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.listed
                && owner
                    .runtime()
                    .gallery
                    .state
                    .folders
                    .iter()
                    .any(|f| f.id == added_id && f.access == layer_ui::gallery::GalleryAccessState::Ready)
                && owner
                    .session()
                    .state()
                    .settings
                    .gallery_added_folders
                    .first()
                    .is_some_and(|entry| entry.token == "bookmark:fresh")
        }));

        let threads = resolve_threads.lock().unwrap();
        assert_eq!(threads.len(), 1);
        assert_ne!(threads[0], owner_thread);

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn primary_saf_tree_cannot_be_added_and_removing_matching_added_folder_preserves_grant() {
        use ctk_runtime::services::{FileChoice, FileChooserRequest, FileHandle, PersistedFolder};
        use layer_host::gallery::{
            AndroidGalleryBackend, AndroidGalleryBridge, AndroidRawEntry, AndroidWriteReply,
            GalleryBackendError,
        };
        use std::sync::Mutex;

        struct PrimarySafBridge {
            dir: PathBuf,
            released: Arc<Mutex<Vec<String>>>,
        }
        impl AndroidGalleryBridge for PrimarySafBridge {
            fn list(&self, _: &str, _: Option<&str>) -> Result<Vec<AndroidRawEntry>, GalleryBackendError> {
                Ok(Vec::new())
            }
            fn has_saf_tree(&self, uri: &str) -> bool {
                !self.released.lock().unwrap().iter().any(|r| r == uri)
                    && (uri == "content://saf/main" || uri == "content://saf/other")
            }
            fn initial_tree_uri(&self, _: &str) -> Option<String> { None }
            fn open_read(&self, uri: &str) -> Result<std::fs::File, GalleryBackendError> {
                std::fs::File::open(self.dir.join(uri)).map_err(|e| GalleryBackendError::NotFound(e.to_string()))
            }
            fn write_from_file(&self, _: &str, _: Option<&str>, _: &str, _: &std::path::Path, _: bool) -> Result<AndroidWriteReply, GalleryBackendError> {
                Err(GalleryBackendError::Io("unused".into()))
            }
            fn rename(&self, _: &str, _: Option<&str>, _: &str, _: &str, _: bool) -> Result<(), GalleryBackendError> {
                Ok(())
            }
            fn remove(&self, _: &str, _: Option<&str>, _: &str, _: bool) -> Result<(), GalleryBackendError> {
                Ok(())
            }
            fn mkdir(&self, _: &str, _: Option<&str>, _: &str) -> Result<(), GalleryBackendError> {
                Ok(())
            }
        }

        struct SafFolderPlatform {
            settings: ctk_runtime::services::SystemSettingsSource,
            persisted: PersistedFolder,
            persist_calls: Arc<std::sync::atomic::AtomicUsize>,
            released: Arc<Mutex<Vec<String>>>,
        }
        impl PlatformServices for SafFolderPlatform {
            fn choose_files(
                &self,
                _: FileChooserRequest,
                done: ctk_runtime::services::Completion<FileChoice>,
            ) -> ctk_runtime::services::Pending {
                done(Ok(FileChoice::Selected(vec![FileHandle::local("/virtual/main")])));
                ctk_runtime::services::Pending::done()
            }
            fn clipboard_kinds(&self, _: ctk_runtime::services::ClipboardSource) -> ctk_runtime::services::DataKinds {
                ctk_runtime::services::DataKinds::empty()
            }
            fn read_clipboard(
                &self,
                _: ctk_runtime::services::ClipboardSource,
                _: ctk_runtime::services::DataKinds,
                done: ctk_runtime::services::Completion<Option<ctk_runtime::services::DataPayload>>,
            ) -> ctk_runtime::services::Pending {
                done(Ok(None));
                ctk_runtime::services::Pending::done()
            }
            fn write_clipboard(
                &self,
                _: ctk_runtime::services::ClipboardSource,
                _: ctk_runtime::services::DataPayload,
                done: ctk_runtime::services::Completion<()>,
            ) {
                done(Ok(()));
            }
            fn capabilities(&self) -> ctk_runtime::services::ServiceCapabilities {
                ctk_runtime::services::ServiceCapabilities {
                    show_in_files: false,
                    share_files: false,
                    folder_picker: true,
                    photo_picker: false,
                    save_picker_empties_file: false,
                    saves_download: false,
                }
            }
            fn persist_folder_access(
                &self,
                _: &FileHandle,
                done: ctk_runtime::services::Completion<PersistedFolder>,
            ) {
                self.persist_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                done(Ok(self.persisted.clone()));
            }
            fn release_folder_access(&self, token: &str) {
                self.released.lock().unwrap().push(token.to_owned());
            }
            fn system_settings(&self) -> &ctk_runtime::services::SystemSettingsSource {
                &self.settings
            }
        }

        let (dir, roots) = temp_roots("owner-saf-shared-grant");
        let released = Arc::new(Mutex::new(Vec::new()));
        let bridge = Arc::new(PrimarySafBridge {
            dir: dir.clone(),
            released: Arc::clone(&released),
        });
        let backend = Arc::new(AndroidGalleryBackend::new(
            Arc::clone(&bridge),
            "Capy Canvas Test".into(),
            &roots,
        ));
        pollster::block_on(backend.reconnect_folder("content://saf/main", "Capy Canvas")).unwrap();
        assert!(backend.is_primary_folder_token("content://saf/main"));
        assert!(!backend.is_primary_folder_token("content://saf/other"));

        let pre_existing_primary = FolderId("added-same-as-main".into());
        let pre_existing_other = FolderId("added-other".into());
        let initial_settings = layer_ui::Settings {
            gallery_added_folders: vec![
                layer_ui::SavedAddedFolder::new(
                    pre_existing_primary.clone(),
                    "Capy Canvas".into(),
                    None,
                    "content://saf/main".into(),
                )
                .unwrap(),
                layer_ui::SavedAddedFolder::new(
                    pre_existing_other.clone(),
                    "Comics".into(),
                    None,
                    "content://saf/other".into(),
                )
                .unwrap(),
            ],
            ..layer_ui::Settings::default()
        };
        let settings_path = roots.settings();
        if let Some(parent) = settings_path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&settings_path, serde_json::to_string(&initial_settings).unwrap()).unwrap();

        let persist_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let platform: Arc<dyn PlatformServices> = Arc::new(SafFolderPlatform {
            settings: ctk_runtime::services::SystemSettingsSource::new(Default::default()),
            persisted: PersistedFolder {
                label: "Capy Canvas".into(),
                place: None,
                token: "content://saf/main".into(),
            },
            persist_calls: Arc::clone(&persist_calls),
            released: Arc::clone(&released),
        });
        let mut owner = OwnerFixture::with_gallery_and_platform(
            [1200, 800],
            roots,
            Arc::clone(&backend) as Arc<dyn GalleryBackend>,
            platform,
        );
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.listed
                && owner.runtime().gallery.state.screen == ScreenMode::Gallery
        }));

        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::RemoveAddedFolder { folder: pre_existing_primary.clone() },
        });
        assert!(settle_until(&mut owner, |owner| {
            !owner
                .session()
                .state()
                .settings
                .gallery_added_folders
                .iter()
                .any(|entry| entry.id == pre_existing_primary)
        }));
        assert!(
            released.lock().unwrap().is_empty(),
            "removing an added folder that shares the main SAF tree must not release its grant"
        );
        assert!(backend.is_primary_folder_token("content://saf/main"));

        let before_add = owner.session().state().settings.gallery_added_folders.len();
        let before_notice = owner.session().last_notice_id();
        owner.dispatch(UiAction::Gallery { action: GalleryAction::AddFolder });
        assert!(
            settle_until(&mut owner, |owner| {
                persist_calls.load(std::sync::atomic::Ordering::SeqCst) == 1
                    && owner.session().last_notice_id() > before_notice
            }),
            "refusing the main SAF tree must notify the painter"
        );
        assert_eq!(
            owner.session().state().settings.gallery_added_folders.len(),
            before_add,
            "adding the main SAF tree as an added folder must be refused"
        );
        assert!(released.lock().unwrap().is_empty());

        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::RemoveAddedFolder { folder: pre_existing_other.clone() },
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().state().settings.gallery_added_folders.is_empty()
        }));
        assert_eq!(released.lock().unwrap().as_slice(), &["content://saf/other"]);

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn conflict_copy_on_return_to_gallery_publishes_notice_naming_original_and_copy() {
        let (dir, roots) = temp_roots("conflict-notice-gallery");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();
        let saved_path = primary.join("Harbour.capy");

        let mut owner = OwnerFixture::with_gallery(
            [1200, 800],
            roots.clone(),
            make_recovery_backend(&primary, &fallback, &cache, true),
        );
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.deliver();
        owner.turn();
        assert!(owner.worker.complete_launch_frame());
        owner.settle(16);
        assert!(owner.runtime().snapshot.launch.finished);

        owner.dispatch(UiAction::Gallery { action: GalleryAction::CreateNew });
        assert!(settle_until(&mut owner, |owner| owner.session().new_drawing_view().is_some()));
        let id = owner.session().new_drawing_view().unwrap().id;
        owner.dispatch(UiAction::NewDrawing {
            id,
            action: layer_ui::NewDrawingAction::Name { text: "Harbour".into() },
        });
        owner.dispatch(UiAction::NewDrawing { id, action: layer_ui::NewDrawingAction::Create });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().state().document_file.unsaved_name.as_deref() == Some("Harbour")
        }));
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
                && owner.runtime().gallery.in_flight_writes.is_empty()
                && owner.runtime().gallery.state.drawings.len() == 1
        }));

        let target = owner_drawing_ref(&owner, "Harbour");
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenDrawing { target } });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Canvas
        }));
        let same_doc_id = owner.session().engine().document().artwork.id;
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().engine().document().artwork.paint.iter().count() == 3
        }));

        let external_doc = layer_core::Document::new(
            same_doc_id,
            64,
            64,
            layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
        );
        let external_editor = layer_core::Editor::new(external_doc);
        let external_capture = external_editor
            .capture_from(0, Default::default(), external_editor.document(), external_editor.checkpoint())
            .unwrap();
        let cancelled = AtomicBool::new(false);
        let prepared = PreparedPackage::prepare(&external_capture, None, &cancelled).unwrap();
        let mut external_bytes = Vec::new();
        prepared.write(&mut external_bytes, &cancelled).unwrap();
        std::fs::write(&saved_path, &external_bytes).unwrap();

        let device_name = owner.runtime().gallery.device_name.clone();
        let expected_copy = layer_ui::gallery::conflict_copy_name("Harbour", &device_name, &["Harbour"]);
        let mut args = FluentArgs::new();
        args.set("name", "Harbour");
        args.set("copy", expected_copy.as_str());
        let expected_message = owner
            .runtime()
            .localization
            .format(MessageId::GALLERY_NOTICE_CONFLICT, &args);

        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
                && owner.runtime().gallery.in_flight_writes.is_empty()
                && owner
                    .runtime()
                    .shared
                    .model
                    .snapshot
                    .load_full()
                    .as_ref()
                    .as_ref()
                    .is_some_and(|s| s.host.notice.is_some())
        }));

        let copy_path = primary.join(format!("{expected_copy}.capy"));
        assert!(saved_path.exists() && copy_path.exists());
        let snap = owner
            .runtime()
            .shared
            .model
            .snapshot
            .load_full()
            .as_ref()
            .as_ref()
            .expect("published snapshot")
            .clone();
        assert_eq!(snap.gallery.screen, ScreenMode::Gallery);
        let notice = snap.host.notice.as_ref().expect("published conflict notice");
        assert_eq!(notice.text, expected_message);

        let mut host = layer_ui_app::WorkspaceHost::new();
        host.set_accessibility_active(true);
        host.update_snapshot(snap, 0);
        let built = host.build_scene([1200.0, 800.0], 1.0, Some(false), 1_000);
        assert!(built.scene.display_list.commands.iter().any(|c| {
            matches!(c, ctk_scene::DrawCmd::TextRun(run) if run.text.as_ref() == expected_message)
        }));
        let tree = host.build_accessibility_tree();
        let (_, node) = tree
            .nodes
            .iter()
            .find(|(_, n)| n.author_id() == Some("canvas-notice-text"))
            .expect("canvas-notice-text in gallery AX tree");
        assert_eq!(node.label(), Some(expected_message.as_str()));

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clip_studio_gallery_drop_chooser_and_magic_routing() {
        let localization = Localizer::shared(layer_ui::UiLanguage::English);
        let chooser = gallery_import_chooser(&localization);
        assert!(chooser.filters[0].extensions.contains(&"clip"));
        let csf = b"CSFCHUNK\0\0\0\0\0\0\0\0";
        assert_eq!(
            gallery_import_kind(layer_host::brush_files::classify_prefix(csf, "brushes.sut"), "brushes.sut", csf),
            GalleryImportFileKind::Psd,
        );

        let (dir, roots) = temp_roots("m5-clip-gallery-import");
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let primary = dir.join("documents");
        std::fs::create_dir_all(&primary).unwrap();
        let backend = Arc::new(layer_host::gallery::NativeGalleryBackend::new(
            vec![
                layer_host::gallery::GalleryFolderRoot {
                    id: FolderId::primary(),
                    role: layer_ui::gallery::FolderRole::Primary,
                    kind: layer_ui::gallery::GalleryFolderKind::Documents { folder_name: None },
                    path: primary.clone(),
                    access_override: None,
                },
                layer_host::gallery::GalleryFolderRoot {
                    id: FolderId::fallback(),
                    role: layer_ui::gallery::FolderRole::Fallback,
                    kind: layer_ui::gallery::GalleryFolderKind::OnDevice,
                    path: roots.fallback_gallery(),
                    access_override: None,
                },
            ],
            layer_host::gallery::ThumbnailCache::new(roots.thumbnails()),
        ));

        let clip_path = dir.join("PageOne.clip");
        std::fs::write(&clip_path, layer_psd::clip::test_clip_sample()).unwrap();

        let mut owner = OwnerFixture::with_gallery([1200, 800], roots, backend);
        assert!(settle_until(&mut owner, |o| matches!(o.runtime().gallery.launch, Launch::Decided)));
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |o| o.runtime().gallery.state.screen == ScreenMode::Gallery));

        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::local(&clip_path)],
            target: layer_ui::FileDropTarget::Gallery,
            position_logical: [400.0, 400.0],
        });
        assert!(settle_until(&mut owner, |o| {
            o.runtime().gallery.state.import_progress.is_none()
                && o.runtime().gallery.state.drawings.iter().any(|d| d.name == "PageOne")
        }));
        assert!(primary.join("PageOne.capy").is_file());
    }

    #[test]
    fn clip_studio_content_kind_routes_through_canvas_and_gallery_dispatch() {
        let (dir, roots) = temp_roots("m5-content-kind-dispatch");
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let primary = dir.join("documents");
        std::fs::create_dir_all(&primary).unwrap();
        let backend = Arc::new(layer_host::gallery::NativeGalleryBackend::new(
            vec![
                layer_host::gallery::GalleryFolderRoot {
                    id: FolderId::primary(),
                    role: layer_ui::gallery::FolderRole::Primary,
                    kind: layer_ui::gallery::GalleryFolderKind::Documents { folder_name: None },
                    path: primary.clone(),
                    access_override: None,
                },
                layer_host::gallery::GalleryFolderRoot {
                    id: FolderId::fallback(),
                    role: layer_ui::gallery::FolderRole::Fallback,
                    kind: layer_ui::gallery::GalleryFolderKind::OnDevice,
                    path: roots.fallback_gallery(),
                    access_override: None,
                },
            ],
            layer_host::gallery::ThumbnailCache::new(roots.thumbnails()),
        ));

        let clip_bytes = layer_psd::clip::test_clip_sample();
        let clip_as_sut = dir.join("Poster.sut");
        let clip_as_png = dir.join("Illustration.png");
        std::fs::write(&clip_as_sut, &clip_bytes).unwrap();
        std::fs::write(&clip_as_png, &clip_bytes).unwrap();

        let sut_bytes = layer_psd::sqlite::test_database(&[
            ("Manager", "CREATE TABLE Manager(RootUuid BLOB)", vec![vec![layer_psd::sqlite::Value::Blob(vec![1, 1, 1, 1])]]),
            ("Node", "CREATE TABLE Node(NodeUuid BLOB, NodeName TEXT, NodeVariantID INTEGER, NodeFirstChildUuid BLOB, NodeNextUuid BLOB)", vec![
                vec![layer_psd::sqlite::Value::Blob(vec![1, 1, 1, 1]), layer_psd::sqlite::Value::Text("Root".into()), layer_psd::sqlite::Value::Int(0), layer_psd::sqlite::Value::Blob(vec![2, 2, 2, 2]), layer_psd::sqlite::Value::Blob(vec![0])],
                vec![layer_psd::sqlite::Value::Blob(vec![2, 2, 2, 2]), layer_psd::sqlite::Value::Text("Ink".into()), layer_psd::sqlite::Value::Int(1), layer_psd::sqlite::Value::Blob(vec![0]), layer_psd::sqlite::Value::Blob(vec![0])],
            ]),
            ("Variant", "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL)", vec![
                vec![layer_psd::sqlite::Value::Int(1), layer_psd::sqlite::Value::Real(24.0)],
            ]),
        ]);
        let sut_as_clip = dir.join("Brush.clip");
        std::fs::write(&sut_as_clip, &sut_bytes).unwrap();

        let page_size = 16_384usize;
        let mut multipage_sut = sut_bytes.clone();
        let leaf_page_num = (multipage_sut.len() / page_size + 1) as u32;
        let mut moved_schema = vec![0u8; page_size];
        moved_schema[0] = 0x0D;
        let cell_count = u16::from_be_bytes([multipage_sut[103], multipage_sut[104]]) as usize;
        let cell_start = u16::from_be_bytes([multipage_sut[105], multipage_sut[106]]) as usize;
        moved_schema[3..5].copy_from_slice(&(cell_count as u16).to_be_bytes());
        moved_schema[5..7].copy_from_slice(&(cell_start as u16).to_be_bytes());
        moved_schema[8..8 + 2 * cell_count].copy_from_slice(&multipage_sut[108..108 + 2 * cell_count]);
        moved_schema[cell_start..page_size].copy_from_slice(&multipage_sut[cell_start..page_size]);
        multipage_sut[100..page_size].fill(0);
        multipage_sut[100] = 0x05;
        multipage_sut[108..112].copy_from_slice(&leaf_page_num.to_be_bytes());
        multipage_sut.extend_from_slice(&moved_schema);
        assert!(!layer_psd::sqlite::has_csp_schema(&multipage_sut[..page_size]));
        assert!(layer_psd::sqlite::has_csp_schema(&multipage_sut));

        let web_file = |name: &str, bytes: &[u8]| {
            let source: Arc<[u8]> = Arc::from(bytes);
            let len = source.len() as u64;
            GuardedWebFile::handle(name, GuardedWebSource::Bytes(source), Some(len), None, None)
        };
        let (brush_file, brush_m) = web_file("MultiPageBrush.clip", &multipage_sut);
        let (notes_file, notes_m) = web_file("Notes.txt", b"plain text notes");
        let (notes_a_file, notes_a_m) = web_file("Notes A.txt", b"plain text notes");
        let (notes_b_file, notes_b_m) = web_file("Notes B.txt", b"plain text notes");

        let (kind, _) = pollster::block_on(classify_gallery_import_file_async(&FileHandle::local(&sut_as_clip), None, backend.as_ref(), "Stamp", &Localizer::shared(layer_ui::UiLanguage::English), &AtomicBool::new(false))).unwrap();
        assert_eq!(kind, GalleryImportFileKind::Unsupported);

        let mut owner = OwnerFixture::with_gallery([1200, 800], roots, backend);
        assert!(settle_until(&mut owner, |o| matches!(o.runtime().gallery.launch, Launch::Decided)));
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |o| o.runtime().gallery.state.screen == ScreenMode::Gallery));

        owner.send(OwnerMsg::FileDrop {
            files: vec![notes_a_file, notes_b_file],
            target: layer_ui::FileDropTarget::Gallery,
            position_logical: [400.0, 400.0],
        });
        assert!(settle_until(&mut owner, |o| {
            o.runtime().gallery.state.import_progress.is_none() && o.runtime().gallery.state.import_summary.is_some()
        }));
        for metrics in [&notes_a_m, &notes_b_m] {
            assert_eq!(metrics.prefix_reads.load(Ordering::Relaxed), 1, "Drawings must reuse the drop classification");
            assert_eq!(metrics.opens.load(Ordering::Relaxed), 0, "Drawings must not open an unsupported file");
        }
        owner.dispatch(UiAction::Gallery { action: GalleryAction::ImportSummaryClose });
        assert!(settle_until(&mut owner, |o| o.runtime().gallery.state.import_summary.is_none()));

        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::local(&clip_as_sut)],
            target: layer_ui::FileDropTarget::Gallery,
            position_logical: [400.0, 400.0],
        });
        assert!(settle_until(&mut owner, |o| {
            o.runtime().gallery.state.import_progress.is_none()
                && o.runtime().gallery.state.drawings.iter().any(|d| d.name == "Poster")
        }));
        assert!(primary.join("Poster.capy").is_file());

        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::local(&clip_as_png)],
            target: layer_ui::FileDropTarget::Canvas,
            position_logical: [400.0, 400.0],
        });
        assert!(settle_until(&mut owner, |o| {
            o.session().import_report_view().is_some_and(|v| v.subtitle.contains("Illustration.png"))
        }));
        assert_eq!(owner.session().engine().document().composition().size, [16, 16]);

        owner.send(OwnerMsg::FileDrop {
            files: vec![FileHandle::local(&clip_as_sut)],
            target: layer_ui::FileDropTarget::Canvas,
            position_logical: [400.0, 400.0],
        });
        assert!(settle_until(&mut owner, |o| {
            o.session().import_report_view().is_some_and(|v| v.subtitle.contains("Poster.sut"))
        }));

        let notice_before = owner.session().last_notice_id();
        owner.send(OwnerMsg::FileDrop {
            files: vec![brush_file, notes_file],
            target: layer_ui::FileDropTarget::Gallery,
            position_logical: [400.0, 400.0],
        });
        assert!(settle_until(&mut owner, |o| {
            let tools = &o.session().editing_state().tools;
            let resolved = layer_ui::ResolvedLibrary::of(tools);
            o.runtime().gallery.state.import_progress.is_none()
                && o.session().last_notice_id() > notice_before
                && resolved.all_sets().iter().any(|&s| s.is_own() && resolved.set_label(tools, s, o.session().localization()).as_ref() == "MultiPageBrush")
        }), "a multi-page SQLite MultiPageBrush.clip dropped on Drawings must reach Brushes");
        assert_eq!(brush_m.prefix_reads.load(Ordering::Relaxed), 1);
        assert_eq!(brush_m.opens.load(Ordering::Relaxed), 1, "only the brush import reads the brush");
        assert_eq!(notes_m.prefix_reads.load(Ordering::Relaxed), 1, "Drawings must reuse the drop classification");
        assert_eq!(notes_m.opens.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_canvas_stroke_held_into_the_gallery_leaves_new_working() {
        let (dir, roots) = temp_roots("held-stroke-gallery");
        let mut owner = OwnerFixture::with_storage_detached([1200, 800], Some(roots));
        assert!(settle_until(&mut owner, |owner| matches!(owner.runtime().gallery.launch, Launch::Decided) && owner.runtime().gallery.state.listed));
        create_named_drawing(&mut owner, "Held", None);
        assert!(settle_until(&mut owner, |owner| owner.frame_demand() == Demand::Wait));
        for (phase, at) in [(ContactPhase::Down, [500.0, 400.0]), (ContactPhase::Move, [620.0, 440.0])] {
            let time_ns = owner.clock.now_ns();
            owner.send(OwnerMsg::Pointer { id: 1, phase, button: PointerButton::Primary, position_physical: at, time_ns });
            owner.turn();
        }
        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.screen == ScreenMode::Gallery && owner.runtime().gallery.in_flight_writes.is_empty()));
        owner.dispatch(UiAction::Gallery { action: GalleryAction::CreateNew });
        assert!(settle_until(&mut owner, |owner| owner.session().new_drawing_view().is_some()),
            "New must open after a stroke held into the gallery, refused with {:?}", owner.session().command_disabled_reason(CommandId::NewDocument));
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resigning_active_ends_a_held_canvas_stroke_so_new_opens() {
        use crate::capy_app::CapyContentSink;
        use ctk_runtime::lifecycle::{Lifecycle, PlatformEvent};
        use ctk_runtime::router::{ContentEventSink, InputRouter, InputTimestamp, RouterInput, dispatch_content_action};
        use ctk_runtime::state::{CompSender, SharedState, ShellUiSender};
        struct Quiet;
        impl ctk_runtime::platform::LoopWaker for Quiet { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }
        let (dir, roots) = temp_roots("held-stroke-lifecycle");
        let mut owner = OwnerFixture::with_storage_detached([1200, 800], Some(roots));
        assert!(settle_until(&mut owner, |owner| matches!(owner.runtime().gallery.launch, Launch::Decided) && owner.runtime().gallery.state.listed));
        create_named_drawing(&mut owner, "Held", None);
        assert!(settle_until(&mut owner, |owner| owner.frame_demand() == Demand::Wait));
        let shared = Arc::new(SharedState::<layer_ui::UiSnapshot>::with_clock(owner.clock.clone()));
        let (_ui_slot, ui_tx, _ui_rx) = crate::capy_app::test_ui_channel();
        let mut router = InputRouter::new(
            shared.runtime_core(),
            CompSender::new(std::sync::mpsc::channel().0, Arc::new(Quiet)),
            ShellUiSender::from_ui_tx(ui_tx),
        );
        let sink: Arc<dyn ContentEventSink> = Arc::new(CapyContentSink::new(
            owner.sender(),
            Arc::new(crate::capy_app::wayland_pen_device_info),
        ));
        let route = |router: &mut InputRouter, input: RouterInput| {
            router.handle(input, |action| dispatch_content_action(Some(&sink), action));
        };
        let t0 = InputTimestamp::same(owner.clock.now_ns());
        route(&mut router, RouterInput::PointerMove {
            buttons: None,
            position_logical: [500.0, 400.0],
            scale: 1.0,
            modifiers: ctk::KeyModifiers::default(),
            time: t0,
        });
        route(&mut router, RouterInput::PointerButton {
            button: ctk::MouseButton::Primary,
            pressed: true,
            scale: 1.0,
            modifiers: ctk::KeyModifiers::default(),
            press_grant: None,
            time: t0,
        });
        owner.turn();
        route(&mut router, RouterInput::PointerMove {
            buttons: None,
            position_logical: [620.0, 440.0],
            scale: 1.0,
            modifiers: ctk::KeyModifiers::default(),
            time: InputTimestamp::same(owner.clock.now_ns()),
        });
        owner.turn();
        for state in [Lifecycle::Inactive, Lifecycle::Active] {
            route(&mut router, RouterInput::Lifecycle {
                state,
                scale: 1.0,
                time: InputTimestamp::same(owner.clock.now_ns()),
            });
            owner.send(OwnerMsg::Platform(PlatformEvent::Lifecycle(state)));
            owner.turn();
        }
        owner.dispatch(UiAction::Invoke { command: CommandId::NewDocument });
        assert!(settle_until(&mut owner, |owner| owner.session().new_drawing_view().is_some()),
            "New must open after the app resigned active during a stroke, refused with {:?}", owner.session().command_disabled_reason(CommandId::NewDocument));
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn opened_files_fixture(label: &str, names: &[&str]) -> (PathBuf, PathBuf, Vec<FileHandle>, OwnerFixture) {
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let (dir, roots) = temp_roots(label);
        let (primary, shared) = (dir.join("documents"), dir.join("shared"));
        std::fs::create_dir_all(&primary).unwrap();
        std::fs::create_dir_all(&shared).unwrap();
        let pixels: Vec<u8> = (0..40 * 20).flat_map(|i| [(i % 40 * 6) as u8, 120, 200, 255]).collect();
        let png = Preview::from_rgba([40, 20], pixels.into()).unwrap();
        let files = names.iter().map(|name| {
            let bytes: &[u8] = if name.ends_with(".capy") { include_bytes!("../../../layer-core/tests/compat/1.0.15/app-preview.capy") } else { png.encoded() };
            std::fs::write(shared.join(name), bytes).unwrap();
            FileHandle::local(shared.join(name))
        }).collect();
        let backend = make_recovery_backend(&primary, &roots.fallback_gallery(), &roots.thumbnails(), true);
        (dir, primary, files, OwnerFixture::with_gallery([1280, 800], roots, backend))
    }

    fn rest_in_gallery(owner: &mut OwnerFixture) {
        assert!(settle_until(owner, |owner| matches!(owner.runtime().gallery.launch, Launch::Decided)
            && owner.runtime().gallery.state.listed && owner.runtime().snapshot.gallery.screen == ScreenMode::Gallery));
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        owner.settle(64);
        owner.worker.complete_launch_frame();
        owner.settle(64);
        assert!(owner.runtime().is_canvas_idle());
    }

    fn shows_opened_canvas(owner: &OwnerFixture) -> bool {
        let runtime = owner.runtime();
        runtime.snapshot.gallery.screen == ScreenMode::Canvas && runtime.snapshot.progress.is_none() && runtime.awaiting_document_frame.is_none()
    }

    #[test]
    fn a_drawing_opened_from_another_app_while_the_gallery_rests_shows_and_its_progress_ends() {
        let (dir, primary, files, mut owner) = opened_files_fixture("opened-drawing", &["Harbor.capy"]);
        rest_in_gallery(&mut owner);
        owner.send(OwnerMsg::OpenFiles(files));
        assert!(settle_until(&mut owner, |owner| shows_opened_canvas(owner) && owner.session().state().document_file.location.is_some()),
            "progress {:?}, awaiting {:?}", owner.runtime().snapshot.progress, owner.runtime().awaiting_document_frame);
        assert_eq!(owner.runtime().snapshot.document.tabs.len(), 1);
        assert!(capy_files_in(&primary).is_empty(), "a drawing opens where it is");
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn shows_imported_picture(owner: &OwnerFixture, primary: &std::path::Path) -> bool {
        shows_opened_canvas(owner)
            && owner.session().state().document_file.origin.gallery_ref().is_some_and(|r| r.entry.0 == "Sky.capy")
            && owner.session().engine().document().composition().size == [40, 20]
            && owner.runtime().gallery.state.drawings.iter().any(|d| d.id.entry.0 == "Sky.capy" && d.open_tab.is_some())
            && capy_files_in(primary) == [primary.join("Sky.capy")]
    }

    #[test]
    fn a_picture_opened_from_another_app_while_the_gallery_rests_lands_in_drawings_and_opens() {
        let (dir, primary, files, mut owner) = opened_files_fixture("opened-warm", &["Sky.png"]);
        rest_in_gallery(&mut owner);
        owner.send(OwnerMsg::OpenFiles(files));
        assert!(settle_until(&mut owner, |owner| shows_imported_picture(owner, &primary)),
            "screen {:?}, progress {:?}, files {:?}", owner.runtime().snapshot.gallery.screen, owner.runtime().snapshot.progress, capy_files_in(&primary));
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_picture_opened_at_launch_before_the_gallery_lists_lands_in_drawings_and_opens() {
        let (dir, primary, files, mut owner) = opened_files_fixture("opened-cold", &["Sky.png"]);
        owner.send(OwnerMsg::OpenFiles(files));
        assert!(settle_until(&mut owner, |owner| shows_imported_picture(owner, &primary)),
            "screen {:?}, progress {:?}, files {:?}", owner.runtime().snapshot.gallery.screen, owner.runtime().snapshot.progress, capy_files_in(&primary));
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pictures_shared_into_a_drawing_land_in_drawings_and_the_gallery_shows_them() {
        let (dir, primary, files, mut owner) = opened_files_fixture("opened-several", &["Sky.png", "Leaf.png"]);
        rest_in_gallery(&mut owner);
        create_named_drawing(&mut owner, "Study", None);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::CreateFolder { folder: None, name: Some("Inks".into()), parent: None } });
        owner.send(OwnerMsg::OpenFiles(files));
        assert!(settle_until(&mut owner, |owner| {
            let state = &owner.runtime().gallery.state;
            state.screen == ScreenMode::Gallery && state.route == GalleryRoute::Root && state.import_summary.is_some()
                && ["Sky.capy", "Leaf.capy"].iter().all(|name| state.drawings.iter().any(|d| d.id.entry.0 == *name && d.stack.is_none()))
        }), "screen {:?}, route {:?}, files {:?}", owner.runtime().gallery.state.screen, owner.runtime().gallery.state.route, capy_files_in(&primary));
        assert!(capy_files_in(&primary).contains(&primary.join("Sky.capy")) && capy_files_in(&primary).contains(&primary.join("Leaf.capy")));
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn photo_picker_prefers_first_supported_non_raw_representation_in_provider_order() {
        let rep = |id: &str, ext: Option<&str>, raw: bool| ctk_runtime::services::PhotoRepresentation {
            identifier: id.into(),
            extension: ext.map(str::to_owned),
            is_camera_raw: raw,
        };
        assert_eq!(
            pick_photo_representation(&[rep("public.heic", Some("heic"), false), rep("com.adobe.raw-image", Some("dng"), true)]),
            Some(0),
            "edited ProRAW"
        );
        assert_eq!(
            pick_photo_representation(&[
                rep("com.adobe.raw-image", Some("dng"), true),
                rep("public.jpeg", Some("jpeg"), false),
                rep("public.heic", Some("heic"), false),
            ]),
            Some(1),
            "unedited ProRAW keeps provider order"
        );
        assert_eq!(
            pick_photo_representation(&[rep("public.png", Some("png"), false), rep("public.jpeg", Some("jpeg"), false)]),
            Some(0),
            "ordinary PNG"
        );
        assert_eq!(
            pick_photo_representation(&[rep("com.adobe.raw-image", Some("dng"), true)]),
            None,
            "raw only falls back to public.image for refusal"
        );
    }

    #[test]
    fn gallery_import_layered_tiff_and_fallback() {
        use layer_psd::tiff_layered::test_support::{
            test_corrupt_layered_tiff_sample, test_layered_tiff_sample, test_plain_tiff_sample,
        };

        let dir = std::env::temp_dir().join(format!("capy-gallery-layered-tiff-{}", PortableId::random()));
        let primary = dir.join("documents");
        let fallback = dir.join("fallback");
        let thumbs = dir.join("thumbs");
        let src = dir.join("src");
        for d in [&primary, &fallback, &thumbs, &src] {
            std::fs::create_dir_all(d).unwrap();
        }
        let layered_path = src.join("Layered.tiff");
        let corrupt_path = src.join("Corrupt.tiff");
        let plain_path = src.join("Plain.tiff");
        std::fs::write(&layered_path, test_layered_tiff_sample()).unwrap();
        std::fs::write(&corrupt_path, test_corrupt_layered_tiff_sample()).unwrap();
        std::fs::write(&plain_path, test_plain_tiff_sample()).unwrap();

        let backend = make_recovery_backend(&primary, &fallback, &thumbs, true);
        let loc = Localizer::shared(layer_ui::UiLanguage::English);
        let budget = layer_core::MemoryBudget::process();
        let cancel = Arc::new(AtomicBool::new(false));
        use ctk_runtime::platform::{LoopHost, ThreadLoopHost};
        let lane = ThreadLoopHost::default().worker_lane("gallery-layered-tiff").unwrap();

        for worker in [None, Some(&lane)] {
            let runtime = GalleryImportRuntime {
                worker,
                yielder: TurnYielder::immediate(),
                memory_budget: &budget,
            };
            let single_layered = pollster::block_on(import_single_gallery_file(
                backend.as_ref(),
                &FileHandle::local(layered_path.clone()),
                &FolderId::primary(),
                None,
                "Test",
                layer_host::photo_reader::local_layers,
                layer_ui::PhotoOpenPolicy::default(),
                None,
                &runtime,
                &loc,
                &cancel,
            ));
            match single_layered {
                SingleGalleryImportResult::Psd { document, has_import_report, .. } => {
                    assert_eq!(document.scene().order().len(), 2);
                    assert!(has_import_report);
                }
                _ => panic!("expected layered PSD import for worker={}", worker.is_some()),
            }

            let single_corrupt = pollster::block_on(import_single_gallery_file(
                backend.as_ref(),
                &FileHandle::local(corrupt_path.clone()),
                &FolderId::primary(),
                None,
                "Test",
                layer_host::photo_reader::local_layers,
                layer_ui::PhotoOpenPolicy::default(),
                None,
                &runtime,
                &loc,
                &cancel,
            ));
            assert!(
                matches!(single_corrupt, SingleGalleryImportResult::Drawing { .. }),
                "corrupt 37724 must fall back to flat photo import for worker={}",
                worker.is_some()
            );

            let batch_layered = pollster::block_on(import_batch_gallery_file(
                backend.as_ref(),
                &FileHandle::local(layered_path.clone()),
                &FolderId::primary(),
                None,
                "Test",
                layer_host::photo_reader::local_layers,
                layer_ui::PhotoOpenPolicy::default(),
                None,
                &runtime,
                &loc,
                &cancel,
            ));
            assert!(matches!(
                batch_layered,
                BatchFileStep::Done { outcome: GalleryImportFileOutcome::ImportedWithChanges { .. }, .. }
            ));

            let batch_corrupt = pollster::block_on(import_batch_gallery_file(
                backend.as_ref(),
                &FileHandle::local(corrupt_path.clone()),
                &FolderId::primary(),
                None,
                "Test",
                layer_host::photo_reader::local_layers,
                layer_ui::PhotoOpenPolicy::default(),
                None,
                &runtime,
                &loc,
                &cancel,
            ));
            assert!(matches!(
                batch_corrupt,
                BatchFileStep::Done { outcome: GalleryImportFileOutcome::ImportedClean { .. }, .. }
            ));

            let batch_plain = pollster::block_on(import_batch_gallery_file(
                backend.as_ref(),
                &FileHandle::local(plain_path.clone()),
                &FolderId::primary(),
                None,
                "Test",
                layer_host::photo_reader::local_layers,
                layer_ui::PhotoOpenPolicy::default(),
                None,
                &runtime,
                &loc,
                &cancel,
            ));
            assert!(matches!(
                batch_plain,
                BatchFileStep::Done { outcome: GalleryImportFileOutcome::ImportedClean { .. }, .. }
            ));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gallery_single_read_tiff_fallback_and_probe_cancel() {
        use layer_psd::tiff_layered::test_support::{
            test_corrupt_layered_tiff_sample, test_damaged_channel_layered_tiff_sample,
            test_multipage_probe_tiff,
        };
        use std::io::{Cursor, Write};
        use std::sync::atomic::AtomicUsize;

        struct SingleReadTiff {
            name: String,
            bytes: Mutex<Option<Vec<u8>>>,
            opens: Arc<AtomicUsize>,
        }
        impl PlatformFile for SingleReadTiff {
            fn name(&self) -> &str { &self.name }
            fn uri(&self) -> &str { &self.name }
            fn local_path(&self) -> Option<&Path> { None }
            fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> {
                self.opens.fetch_add(1, Ordering::Relaxed);
                let data = self
                    .bytes
                    .lock()
                    .unwrap()
                    .take()
                    .ok_or_else(|| std::io::Error::other("source must never be reopened"))?;
                Ok(Box::new(Cursor::new(data)))
            }
            fn write(&self) -> std::io::Result<Box<dyn Write + Send>> {
                Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "read-only"))
            }
        }

        let dir = std::env::temp_dir().join(format!("capy-gallery-single-read-tiff-{}", PortableId::random()));
        let primary = dir.join("documents");
        let fallback = dir.join("fallback");
        let thumbs = dir.join("thumbs");
        for d in [&primary, &fallback, &thumbs] {
            std::fs::create_dir_all(d).unwrap();
        }
        let backend = make_recovery_backend(&primary, &fallback, &thumbs, true);
        let loc = Localizer::shared(layer_ui::UiLanguage::English);
        let budget = layer_core::MemoryBudget::process();
        let runtime = GalleryImportRuntime {
            worker: None,
            yielder: TurnYielder::immediate(),
            memory_budget: &budget,
        };
        let cancel = Arc::new(AtomicBool::new(false));

        for (label, bytes) in [
            ("Stream.tiff", test_corrupt_layered_tiff_sample()),
            ("Damaged.tiff", test_damaged_channel_layered_tiff_sample(true)),
        ] {
            let opens = Arc::new(AtomicUsize::new(0));
            let single_file = FileHandle::new(SingleReadTiff {
                name: label.into(),
                bytes: Mutex::new(Some(bytes.clone())),
                opens: Arc::clone(&opens),
            });
            let single = pollster::block_on(import_single_gallery_file(
                backend.as_ref(),
                &single_file,
                &FolderId::primary(),
                None,
                "Test",
                layer_host::photo_reader::local_layers,
                layer_ui::PhotoOpenPolicy::default(),
                None,
                &runtime,
                &loc,
                &cancel,
            ));
            assert_eq!(opens.load(Ordering::Relaxed), 1, "{label} single open count");
            assert!(
                matches!(single, SingleGalleryImportResult::Drawing { .. }),
                "{label} single fallback must save composite"
            );

            let batch_opens = Arc::new(AtomicUsize::new(0));
            let batch_file = FileHandle::new(SingleReadTiff {
                name: format!("Batch-{label}"),
                bytes: Mutex::new(Some(bytes)),
                opens: Arc::clone(&batch_opens),
            });
            let batch = pollster::block_on(import_batch_gallery_file(
                backend.as_ref(),
                &batch_file,
                &FolderId::primary(),
                None,
                "Test",
                layer_host::photo_reader::local_layers,
                layer_ui::PhotoOpenPolicy::default(),
                None,
                &runtime,
                &loc,
                &cancel,
            ));
            assert_eq!(batch_opens.load(Ordering::Relaxed), 1, "{label} batch open count");
            assert!(matches!(
                batch,
                BatchFileStep::Done {
                    outcome: GalleryImportFileOutcome::ImportedClean { .. },
                    drawing: Some(_),
                    ..
                }
            ));
        }

        struct CancelProbeReader {
            inner: Cursor<Vec<u8>>,
            cancel: Arc<AtomicBool>,
            reads_after_cancel: Arc<AtomicUsize>,
        }
        impl Read for CancelProbeReader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.cancel.load(Ordering::Acquire) {
                    self.reads_after_cancel.fetch_add(1, Ordering::Relaxed);
                }
                let n = self.inner.read(buf)?;
                if n >= 4096 {
                    self.cancel.store(true, Ordering::Release);
                }
                Ok(n)
            }
        }
        impl Seek for CancelProbeReader {
            fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
                self.inner.seek(pos)
            }
        }
        struct CancelProbeFile {
            bytes: Vec<u8>,
            cancel: Arc<AtomicBool>,
            reads_after_cancel: Arc<AtomicUsize>,
        }
        impl PlatformFile for CancelProbeFile {
            fn name(&self) -> &str { "Pages.tiff" }
            fn uri(&self) -> &str { "mem:Pages.tiff" }
            fn local_path(&self) -> Option<&Path> { None }
            fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> {
                Ok(Box::new(CancelProbeReader {
                    inner: Cursor::new(self.bytes.clone()),
                    cancel: Arc::clone(&self.cancel),
                    reads_after_cancel: Arc::clone(&self.reads_after_cancel),
                }))
            }
            fn write(&self) -> std::io::Result<Box<dyn Write + Send>> {
                Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "read-only"))
            }
        }

        let probe_cancel = Arc::new(AtomicBool::new(false));
        let reads_after = Arc::new(AtomicUsize::new(0));
        let probe_file = FileHandle::new(CancelProbeFile {
            bytes: test_multipage_probe_tiff(64),
            cancel: Arc::clone(&probe_cancel),
            reads_after_cancel: Arc::clone(&reads_after),
        });
        let classified = pollster::block_on(classify_gallery_import_file_async(
            &probe_file,
            None,
            backend.as_ref(),
            "Pages",
            &loc,
            &probe_cancel,
        ));
        assert!(matches!(classified, Err(ImportFileError::Cancelled)));
        assert_eq!(reads_after.load(Ordering::Relaxed), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn relaunch_with_non_default_brush_restores_brush_and_fills_settings_bar_on_phone_and_desktop() {
        use layer_core::DefaultBrushPreset;
        for (label, size) in [("phone", [390u32, 844]), ("desktop", [1200, 800])] {
            let (dir, roots) = temp_roots(&format!("relaunch-pen-bar-{label}"));
            let primary = dir.join("documents");
            std::fs::create_dir_all(&primary).unwrap();
            let make_backend = || make_recovery_backend(&primary, &roots.fallback_gallery(), &roots.thumbnails(), true);
            {
                let mut first = OwnerFixture::with_gallery_workspaces_holding(size, layer_ui::Platform::Gtk, roots.clone(), make_backend(), &[]);
                first.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
                assert!(settle_until(&mut first, |o| {
                    o.runtime().workspaces.as_ref().is_some_and(|w| w.view.ready)
                        && o.runtime().recovery.as_ref().is_some_and(|r| r.is_idle())
                        && o.runtime().gallery.state.listed
                }));
                let workspace_id = if size[0].min(size[1]) < 480 {
                    "builtin:workspace:illustrator"
                } else {
                    "builtin:workspace:painter"
                };
                let sketch_id = first.runtime().workspaces.as_ref().unwrap().manager.items().into_iter()
                    .find(|item| item.id == workspace_id)
                    .map(|item| item.id)
                    .expect("target workspace");
                first.dispatch(UiAction::WorkspaceManager {
                    command: layer_ui::WorkspaceCommand::Switch { id: sketch_id.clone() },
                });
                assert!(settle_until(&mut first, |o| {
                    o.runtime().workspaces.as_ref().and_then(|w| w.manager.active_id()).as_deref() == Some(sketch_id.as_str())
                        && !o.runtime().session.workspace_read_only()
                }));
                let _ = create_saved_drawing(&mut first, "Sketch");
                first.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::GPen as u32 });
                assert!(settle_until(&mut first, |o| {
                    o.session().state().brush.preset == DefaultBrushPreset::GPen as u32
                }));
                wait_recovery_current(&mut first, &roots, 1);
                first.send(OwnerMsg::WindowCloseRequested);
                assert!(settle_until(&mut first, |o| o.runtime().close_state == WindowCloseState::Closed));
                drop(first);
            }

            let mut relaunched = OwnerFixture::with_gallery_workspaces_holding(
                size,
                layer_ui::Platform::Gtk,
                roots.clone(),
                make_backend(),
                &["capy-recovery"],
            );
            assert!(settle_until(&mut relaunched, |o| {
                o.runtime().workspaces.as_ref().is_some_and(|w| w.view.ready)
                    && o.session().state().settings_bar.is_some()
            }));
            let vp = size.map(|v| v as f32);
            let mut host = layer_ui_app::WorkspaceHost::with_platform(layer_ui::Platform::Gtk);
            host.set_accessibility_active(true);
            let mut tick = 1u64;
            let pump_host = |owner: &mut OwnerFixture, host: &mut layer_ui_app::WorkspaceHost, tick: &mut u64| {
                for _ in 0..6 {
                    owner.turn();
                    let snap = owner.runtime().shared.model.snapshot.load().as_ref().as_ref().expect("snapshot").clone();
                    *tick += 1;
                    host.update_snapshot(snap, *tick);
                    let built = host.build_scene(vp, 1.0, Some(true), *tick);
                    if built.actions.is_empty() { break; }
                    for action in built.actions {
                        owner.dispatch(action);
                    }
                    let _ = settle_until(owner, |_| true);
                }
            };
            pump_host(&mut relaunched, &mut host, &mut tick);

            relaunched.hold_lane("capy-recovery", false);
            assert!(settle_until(&mut relaunched, |o| {
                o.runtime().recovery.as_ref().is_some_and(|r| r.is_idle())
                    && !o.runtime().drawing_tabs.startup_replaceable
            }));
            pump_host(&mut relaunched, &mut host, &mut tick);

            assert_eq!(
                relaunched.session().state().brush.preset,
                DefaultBrushPreset::GPen as u32,
                "{label}: relaunch must keep selected Pen brush",
            );
            let snap = relaunched.runtime().shared.model.snapshot.load().as_ref().as_ref().expect("post-recovery snapshot").clone();
            let bar = snap.bar_view(layer_ui::CanvasBarSlot::Settings).expect("settings bar");
            assert!(
                bar.items.iter().any(|i| i.setting_id() == Some("smoothing_strength")),
                "{label}: Pen bar must have smoothing item",
            );
            let fit = snap.settings_bar_fit.as_ref().as_ref().unwrap_or_else(|| panic!("{label}: post-recovery snapshot must have settings_bar_fit"));
            assert!(
                fit.items.iter().any(|entry| entry.id == "smoothing_strength"),
                "{label}: settings_bar_fit must lay out smoothing, got {:?}",
                fit.items,
            );
            let tree = host.build_accessibility_tree();
            let painted_smoothing = tree.nodes.iter().any(|(_, node)| {
                node.role() == accesskit::Role::Slider && node.label().is_some_and(|s| s.contains("Smoothing"))
            });
            assert!(painted_smoothing, "{label}: Pen smoothing slider must render inside settings bar after relaunch");
            drop(relaunched);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn stale_gallery_rename_actions_do_not_rename_another_drawing_or_reopened_rename_on_disk() {
        let (dir, roots) = temp_roots("steer23-g5-rename");
        let gallery_dir = roots.fallback_gallery();
        std::fs::create_dir_all(&gallery_dir).unwrap();
        write_blank_capy(&gallery_dir.join("Alpha.capy"));
        write_blank_capy(&gallery_dir.join("Beta.capy"));
        let mut owner = OwnerFixture::with_gallery(
            [1200, 800],
            roots.clone(),
            crate::capy_app::default_gallery_backend(&roots).unwrap(),
        );
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
                && owner.runtime().gallery.state.drawings.len() == 2
        }));
        owner.settle(32);
        let drawing = |owner: &OwnerFixture, name: &str| {
            owner.runtime().gallery.state.drawings.iter().find(|d| d.name == name).map(|d| d.id.clone())
        };
        let alpha = drawing(&owner, "Alpha").unwrap();
        let beta = drawing(&owner, "Beta").unwrap();

        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::BeginRename { target: RenameTarget::Drawing(alpha.clone()) },
        });
        assert!(settle_until(&mut owner, |o| {
            o.runtime().snapshot.gallery.rename.as_ref().is_some_and(|r| r.target == RenameTarget::Drawing(alpha.clone()))
        }));
        let mut host = layer_ui_app::WorkspaceHost::with_platform(layer_ui::Platform::Gtk);
        host.set_accessibility_active(true);
        let snap1 = owner.runtime().shared.model.snapshot.load().as_ref().as_ref().unwrap().clone();
        host.update_snapshot(snap1, 1);
        let _ = host.build_scene([1200.0, 800.0], 1.0, Some(false), 1);

        let key = |keysym: u32, utf8: &str| ctk::KeyPress {
            keysym,
            utf8: utf8.into(),
            modifiers: ctk::KeyModifiers::default(),
        };
        let ui_actions = |out: layer_ui_app::UiEventOutcome| -> Vec<UiAction> {
            out.ops
                .into_iter()
                .filter_map(|op| match op {
                    layer_ui_app::AppOutputOp::Action(layer_ui_app::SessionCommand::Ui(action)) => Some(action),
                    _ => None,
                })
                .collect()
        };
        let stale_edit = ui_actions(host.key_event(&key(0x0041, "FromAlpha"), 2));
        let stale_commit = ui_actions(host.key_event(&key(ctk::text_edit::KEYSYM_RETURN, ""), 3));
        let stale_cancel = ui_actions(host.key_event(&key(ctk::text_edit::KEYSYM_ESCAPE, ""), 4));
        let stale_blur = ui_actions(host.dispatch_pointer(ctk::PointerEvent::mouse(
            ctk::MouseButton::Primary,
            ctk::PointerPhase::Down,
            [1160.0, 760.0],
            [1200.0, 800.0],
            5,
        )));
        assert!(!stale_edit.is_empty() && !stale_blur.is_empty() && !stale_commit.is_empty() && !stale_cancel.is_empty());

        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::BeginRename { target: RenameTarget::Drawing(beta.clone()) },
        });
        assert!(settle_until(&mut owner, |o| {
            o.runtime().gallery.state.rename.as_ref().is_some_and(|r| r.target == RenameTarget::Drawing(beta.clone()))
        }));

        for action in stale_edit.iter().chain(&stale_blur).chain(&stale_commit).chain(&stale_cancel) {
            owner.dispatch(action.clone());
        }
        owner.settle(32);

        let beta_exists = gallery_dir.join("Beta.capy").is_file();
        let wrong_exists = gallery_dir.join("FromAlpha.capy").is_file();
        let beta_draft = owner.runtime().gallery.state.rename.clone();
        assert!(
            beta_exists && !wrong_exists,
            "stale Alpha rename actions renamed Beta on disk: beta_exists={beta_exists}, wrong_exists={wrong_exists}"
        );
        assert_eq!(beta_draft.as_ref().map(|d| &d.target), Some(&RenameTarget::Drawing(beta)));
        assert_eq!(beta_draft.as_ref().map(|d| d.text.as_str()), Some("Beta"));

        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::BeginRename { target: RenameTarget::Drawing(alpha.clone()) },
        });
        assert!(settle_until(&mut owner, |o| {
            o.runtime().gallery.state.rename.as_ref().is_some_and(|r| r.target == RenameTarget::Drawing(alpha.clone()))
        }));
        for action in stale_edit.iter().chain(&stale_commit) {
            owner.dispatch(action.clone());
        }
        owner.settle(32);

        let alpha_exists = gallery_dir.join("Alpha.capy").is_file();
        let reopened_wrong = gallery_dir.join("FromAlpha.capy").is_file();
        let alpha_draft = owner.runtime().gallery.state.rename.clone();
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            alpha_exists && !reopened_wrong,
            "stale rename #1 actions renamed reopened Alpha #2: alpha_exists={alpha_exists}, wrong_exists={reopened_wrong}"
        );
        assert_eq!(alpha_draft.as_ref().map(|d| d.text.as_str()), Some("Alpha"));
    }

    #[test]
    fn stale_stack_actions_after_location_switch_do_not_delete_or_ungroup_wrong_location_on_disk() {
        let (dir, roots) = temp_roots("steer23-g5-stack-location");
        let primary = dir.join("documents");
        let added = dir.join("client-work");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(primary.join("Studies")).unwrap();
        std::fs::create_dir_all(added.join("Studies")).unwrap();
        write_blank_capy(&primary.join("Studies").join("PrimaryPiece.capy"));
        write_blank_capy(&added.join("Studies").join("ClientPiece.capy"));

        let added_id = FolderId("added-client".into());
        let backend = Arc::new(layer_host::gallery::NativeGalleryBackend::new(
            vec![
                layer_host::gallery::GalleryFolderRoot {
                    id: FolderId::primary(),
                    role: layer_ui::gallery::FolderRole::Primary,
                    kind: layer_ui::gallery::GalleryFolderKind::Documents { folder_name: None },
                    path: primary.clone(),
                    access_override: None,
                },
                layer_host::gallery::GalleryFolderRoot {
                    id: added_id.clone(),
                    role: layer_ui::gallery::FolderRole::Custom,
                    kind: layer_ui::gallery::GalleryFolderKind::Added {
                        label: "Client Work".into(),
                        place: None,
                    },
                    path: added.clone(),
                    access_override: None,
                },
                layer_host::gallery::GalleryFolderRoot {
                    id: FolderId::fallback(),
                    role: layer_ui::gallery::FolderRole::Fallback,
                    kind: layer_ui::gallery::GalleryFolderKind::OnDevice,
                    path: fallback,
                    access_override: None,
                },
            ],
            layer_host::gallery::ThumbnailCache::new(cache),
        ));

        let mut owner = OwnerFixture::with_gallery([1200, 800], roots, backend);
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
                && owner.runtime().gallery.state.drawings.len() == 2
        }));
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |o| {
            o.runtime().gallery.state.screen == ScreenMode::Gallery
                && o.runtime().snapshot.gallery.active_location.is_none()
        }));

        let primary_menu = {
            let gallery = &owner.runtime().snapshot.gallery;
            let stack_idx = gallery
                .items
                .iter()
                .position(|item| matches!(item, layer_ui::gallery::GalleryItem::Stack(s) if s.path == "Studies"))
                .unwrap();
            gallery
                .item_context_menu(stack_idx, layer_ui::Platform::Gtk, owner.session().localization())
                .unwrap()
        };
        let stale_delete_stack = primary_menu
            .sections
            .iter()
            .flatten()
            .filter_map(|item| item.action.clone())
            .find(|a| matches!(a, UiAction::Gallery { action: GalleryAction::DeleteStack { .. } }))
            .unwrap();
        let stale_rename_stack = primary_menu
            .sections
            .iter()
            .flatten()
            .filter_map(|item| item.action.clone())
            .find(|a| matches!(a, UiAction::Gallery { action: GalleryAction::BeginRename { target: RenameTarget::Stack { .. } } }))
            .unwrap();

        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::SelectLocation { folder: Some(added_id.clone()) },
        });
        assert!(settle_until(&mut owner, |o| {
            o.runtime().gallery.state.active_location.as_ref() == Some(&added_id)
        }));

        owner.dispatch(stale_rename_stack);
        owner.settle(16);
        let opened_wrong_rename = owner.runtime().gallery.state.rename.is_some();

        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::Ungroup { names: vec!["Studies".into()], location: None },
        });
        owner.dispatch(stale_delete_stack);
        owner.settle(48);
        let client_piece_exists = added.join("Studies").join("ClientPiece.capy").is_file();
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!opened_wrong_rename, "stale Primary BeginRename(Studies) opened rename in Client Work");
        assert!(client_piece_exists, "stale Primary DeleteStack/Ungroup(Studies) mutated Client Work/Studies/ClientPiece.capy on disk");
    }

    #[test]
    fn stale_gallery_import_and_copy_prompts_do_not_double_import_or_close_newer_prompt() {
        let _ = layer_core::temp_files::set_directory(std::env::temp_dir());
        let (dir, roots) = temp_roots("steer23-g5-prompts");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        std::fs::create_dir_all(&primary).unwrap();
        let pixels: Vec<u8> = (0..16 * 16).flat_map(|_| [40u8, 120, 200, 255]).collect();
        let preview = Preview::from_rgba([16, 16], pixels.into()).unwrap();
        let png = preview.encoded();
        std::fs::write(primary.join("One.png"), png.as_ref()).unwrap();
        std::fs::write(primary.join("Two.png"), png.as_ref()).unwrap();

        let mut owner = OwnerFixture::with_gallery(
            [1280, 800],
            roots.clone(),
            make_recovery_backend(&primary, &fallback, &roots.thumbnails(), true),
        );
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |owner| owner.runtime().gallery.state.importables.len() == 2));

        let ref_for = |name: &str| GalleryRef {
            folder: FolderId::primary(),
            entry: GalleryEntryId::new(name).unwrap(),
        };
        owner.dispatch(UiAction::Gallery { action: GalleryAction::ImportFile { target: ref_for("One.png") } });
        assert!(settle_until(&mut owner, |o| o.runtime().snapshot.gallery.import_file_prompt.is_some()));
        let prompt1 = owner.runtime().snapshot.gallery.import_file_prompt.clone().unwrap();

        owner.dispatch(UiAction::Gallery { action: GalleryAction::ImportFile { target: ref_for("Two.png") } });
        assert!(settle_until(&mut owner, |o| {
            o.runtime().gallery.state.import_file_prompt.as_ref() == Some(&ref_for("Two.png"))
        }));
        let prompt2 = owner.runtime().snapshot.gallery.import_file_prompt.clone().unwrap();

        owner.dispatch(UiAction::Gallery { action: prompt1.cancel });
        owner.settle(16);
        assert_eq!(
            owner.runtime().gallery.state.import_file_prompt.as_ref(),
            Some(&ref_for("Two.png")),
            "stale CancelImportFile from One.png closed Two.png prompt"
        );

        owner.dispatch(UiAction::Gallery { action: prompt2.confirm.clone() });
        owner.dispatch(UiAction::Gallery { action: prompt2.confirm });
        assert!(settle_until(&mut owner, |o| {
            o.runtime().gallery.state.import_progress.is_none()
                && o.runtime().gallery.state.screen == ScreenMode::Canvas
        }));
        owner.settle(48);
        let imported = capy_files_in(&primary);
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            imported,
            vec![primary.join("Two.capy")],
            "double-tapped ConfirmImportFile imported duplicate files on disk: {imported:?}"
        );

        let mut copy = GalleryCopy::new(b"CAPY-COPY", true);
        copy.chooser.set_user_activation(false);
        copy.chooser.answer(FileChoice::Selected(vec![FileHandle::local(&copy.copy)]));
        copy.share();
        assert!(settle_until(&mut copy.owner, |o| o.runtime().snapshot.gallery.import_file_prompt.is_some()));
        let copy_prompt_1 = copy.prompt().unwrap();

        copy.share();
        assert!(settle_until(&mut copy.owner, |o| {
            o.runtime().snapshot.gallery.import_file_prompt.as_ref().is_some_and(|p| p.confirm != copy_prompt_1.confirm)
        }));
        let copy_prompt_2 = copy.prompt().unwrap();

        copy.owner.dispatch(UiAction::Gallery { action: copy_prompt_1.cancel });
        copy.owner.dispatch(UiAction::Gallery { action: copy_prompt_1.confirm });
        copy.owner.settle(24);
        assert!(copy.owner.runtime().snapshot.gallery.import_file_prompt.is_some());
        assert!(copy.chooser.chooser_requests().is_empty());

        copy.owner.dispatch(UiAction::Gallery { action: copy_prompt_2.confirm });
        assert!(settle_until(&mut copy.owner, |_| std::fs::read(&copy.copy).is_ok_and(|bytes| bytes == b"CAPY-COPY")));
        assert_eq!(copy.chooser.chooser_requests().len(), 1);
    }

    #[test]
    fn a_drawing_edited_as_its_launch_is_presented_still_finishes_the_launch() {
        let (dir, roots) = temp_roots("launch-edited-as-presented");
        let mut owner = OwnerFixture::with_storage_detached([1280, 800], Some(roots));
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));
        create_named_drawing(&mut owner, "Harbour", None);
        owner.report_launch_presented();
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        owner.settle(64);
        assert!(owner.runtime().snapshot.launch.finished);
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn closing_last_gallery_drawing_keeps_gallery_unsuspended_for_sidebar_and_folder_clicks() {
        let (dir, roots) = temp_roots("steer34-gallery-close-sidebar");
        let mut owner = OwnerFixture::with_storage_detached([1280, 800], Some(roots));
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));

        create_named_drawing(&mut owner, "Harbour", None);
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| {
            owner.session().state().document_file.modified
        }));
        owner.report_launch_presented();
        owner.settle(64);
        assert!(owner.runtime().snapshot.launch.finished);
        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
                && !owner.runtime().gallery.state.drawings.is_empty()
                && owner.runtime().gallery.in_flight_writes.is_empty()
        }));

        let harbour = owner.runtime().gallery.state.drawings[0].id.clone();
        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::Stack { targets: vec![harbour], into_stack: Some("Studies".into()) },
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.in_flight_writes.is_empty()
                && owner.runtime().gallery.state.drawings.iter().all(|d| d.stack.as_deref() == Some("Studies"))
        }));

        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::EnterStack { name: "Studies".into() },
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.route == GalleryRoute::Stack { name: "Studies".into() }
        }));

        let stacked = owner
            .runtime()
            .gallery
            .state
            .drawings
            .iter()
            .find(|d| d.name == "Harbour")
            .unwrap()
            .id
            .clone();
        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::OpenDrawing { target: stacked },
        });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Canvas
        }));

        owner.dispatch(UiAction::Invoke { command: CommandId::CloseDocument });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.screen == ScreenMode::Gallery
                && !owner.runtime().snapshot.gallery.can_return_to_canvas
                && owner.runtime().gallery.state.route == GalleryRoute::Stack { name: "Studies".into() }
        }));

        let mut host = layer_ui_app::WorkspaceHost::with_platform(layer_ui::Platform::Gtk);
        host.set_accessibility_active(true);
        let snap = owner.runtime().shared.model.snapshot.load().as_ref().as_ref().unwrap().clone();
        host.update_snapshot(snap, 1);
        let _ = host.build_scene([1280.0, 800.0], 1.0, Some(false), 1);

        let tree = host.build_accessibility_tree();
        let studies_button = tree
            .nodes
            .iter()
            .find(|(_, node)| node.role() == accesskit::Role::Button && node.label() == Some("Studies"))
            .map(|(id, _)| *id)
            .expect("Studies button in gallery accessibility tree");
        let out = host.apply_accessibility_action(
            accesskit::ActionRequest {
                action: accesskit::Action::Click,
                target_tree: accesskit::TreeId::ROOT,
                target_node: studies_button,
                data: None,
            },
            2,
        );
        let actions: Vec<UiAction> = out
            .ops
            .into_iter()
            .filter_map(|op| match op {
                layer_ui_app::AppOutputOp::Action(layer_ui_app::SessionCommand::Ui(action)) => Some(action),
                _ => None,
            })
            .collect();
        assert!(!actions.is_empty());
        for action in actions {
            owner.dispatch(action);
        }
        owner.settle(16);

        let suspended = owner.canvas_stopped();
        let launch_failed = owner.runtime().launch_readiness().failed;
        let notice = owner.notice();
        let host_error = owner.host_error();
        let sidebar_hidden = owner.session().state().settings.gallery_sidebar_hidden;

        owner.dispatch(UiAction::GallerySidebar { open: true });
        owner.dispatch(UiAction::GallerySidebarWidth { width: 280.0 });
        owner.dispatch(UiAction::Gallery { action: GalleryAction::SelectLocation { folder: None } });
        assert!(settle_until(&mut owner, |owner| {
            owner.runtime().gallery.state.route == GalleryRoute::Root
        }));
        let reopen_notice = owner.notice();
        let sidebar_width = owner.session().state().settings.gallery_sidebar_width;
        let sidebar_reopened = !owner.session().state().settings.gallery_sidebar_hidden;

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(notice, None, "reclicking open folder must not show painting-unavailable notice");
        assert_eq!(reopen_notice, None);
        assert_eq!(host_error, None);
        assert!(!suspended, "closing the last gallery drawing must not leave rendering_suspended set");
        assert!(!launch_failed, "closing the last gallery drawing must not mark launch readiness failed");
        assert!(sidebar_hidden);
        assert!(sidebar_reopened);
        assert_eq!(sidebar_width, Some(280.0));
    }

    #[test]
    fn owner_switch_intent_distinguishes_canvas_switches_from_gallery_discard_blank_tab_and_idle() {
        use layer_canvas_host::render_thread::CanvasSwitchIntent;
        let (dir, roots) = temp_roots("owner-switch-intent");
        let _ = layer_core::temp_files::set_directory(roots.temp.clone());
        let primary = dir.join("primary");
        let fallback = dir.join("fallback");
        std::fs::create_dir_all(&primary).unwrap();
        std::fs::create_dir_all(&fallback).unwrap();
        let backend = make_recovery_backend(&primary, &fallback, &roots.thumbnails(), true);
        let mut owner = OwnerFixture::with_gallery([1280, 800], roots, backend);
        assert!(settle_until(&mut owner, |o| matches!(o.runtime().gallery.launch, Launch::Decided)));

        create_named_drawing(&mut owner, "Doc A", Some([512, 512]));
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |o| o.session().engine().document().artwork.paint.iter().count() == 2));
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        assert!(settle_until(&mut owner, |o| !o.session().state().document_file.modified && o.runtime().gallery.in_flight_writes.is_empty()));
        let tab_a = owner.runtime().drawing_tabs.selected();

        let _ = owner.take_switch_intents();
        owner.dispatch(UiAction::Gallery { action: GalleryAction::CreateQuick { preset: None } });
        assert!(settle_until(&mut owner, |o| o.runtime().drawing_tabs.order().len() == 2));
        let tab_b = owner.runtime().drawing_tabs.selected();
        assert_ne!(tab_a, tab_b);
        assert_eq!(owner.take_switch_intents(), vec![Some(CanvasSwitchIntent::TabSwitch)]);

        let cp = owner.session().document_checkpoint();
        owner.app_mut().rt.gallery.tabs.get_mut(&tab_b).unwrap().schedule =
            layer_ui::gallery::GallerySaveSchedule::for_staged_blank(cp);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |o| o.runtime().gallery.state.screen == ScreenMode::Gallery));
        assert_eq!(
            owner.take_switch_intents(),
            vec![Some(CanvasSwitchIntent::SurfaceOnly)],
            "DiscardBlankTab leaving to Gallery must pass SurfaceOnly even before show_screen(Gallery)"
        );

        owner.app_mut().rt.restart_canvas().unwrap();
        assert_eq!(
            owner.take_switch_intents(),
            vec![Some(CanvasSwitchIntent::SurfaceOnly)],
            "restart_canvas on Gallery must pass SurfaceOnly"
        );

        let doc_a_ref = owner.runtime().gallery.state.drawings.iter().find(|d| d.name == "Doc A").expect("Doc A listed").id.clone();
        owner.dispatch(UiAction::Gallery { action: GalleryAction::CreateQuick { preset: None } });
        assert!(settle_until(&mut owner, |o| o.runtime().gallery.state.screen == ScreenMode::Canvas));
        assert_eq!(
            owner.take_switch_intents(),
            vec![Some(CanvasSwitchIntent::SurfaceOnly)],
            "opening from Gallery must pass SurfaceOnly"
        );
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |o| o.session().engine().document().artwork.paint.iter().count() == 2));
        let tab_c = owner.runtime().drawing_tabs.selected();
        assert_ne!(tab_c, tab_a);

        owner.send(OwnerMsg::SelectDrawingTab(tab_a.to_string()));
        assert!(settle_until(&mut owner, |o| o.runtime().drawing_tabs.selected() == tab_a));
        assert_eq!(owner.take_switch_intents(), vec![Some(CanvasSwitchIntent::TabSwitch)]);

        owner.send(OwnerMsg::CloseDrawingTab(tab_a.to_string()));
        assert!(settle_until(&mut owner, |o| o.runtime().drawing_tabs.selected() == tab_c));
        assert_eq!(
            owner.take_switch_intents(),
            vec![Some(CanvasSwitchIntent::TabSwitch)],
            "closing active tab to next tab on Canvas must pass TabSwitch"
        );

        owner.app_mut().rt.restart_canvas().unwrap();
        assert_eq!(
            owner.take_switch_intents(),
            vec![Some(CanvasSwitchIntent::SameDocument)],
            "restart_canvas on Canvas must pass SameDocument"
        );

        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |o| o.runtime().gallery.state.screen == ScreenMode::Gallery));
        let _ = owner.take_switch_intents();
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenDrawing { target: doc_a_ref.clone() } });
        assert!(
            settle_until(&mut owner, |o| o.runtime().gallery.state.screen == ScreenMode::Canvas),
            "OpenDrawing({doc_a_ref:?}) failed: screen={:?} opening={:?} writes={} host_error={:?}",
            owner.runtime().gallery.state.screen,
            owner.runtime().gallery.opening,
            owner.runtime().gallery.in_flight_writes.len(),
            owner.session().state().host_error,
        );
        assert_eq!(
            owner.take_switch_intents(),
            vec![Some(CanvasSwitchIntent::SurfaceOnly)],
            "opening saved drawing from Gallery must pass SurfaceOnly"
        );
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delayed_active_tab_delete_resolves_switch_intent_from_current_screen() {
        use layer_canvas_host::render_thread::CanvasSwitchIntent;
        let (dir, roots) = temp_roots("delayed-delete-switch-intent");
        let _ = layer_core::temp_files::set_directory(roots.temp.clone());
        let primary = dir.join("primary");
        let fallback = dir.join("fallback");
        std::fs::create_dir_all(&primary).unwrap();
        std::fs::create_dir_all(&fallback).unwrap();
        let backend = make_recovery_backend(&primary, &fallback, &roots.thumbnails(), true);
        let mut owner = OwnerFixture::with_gallery_holding([1280, 800], roots, backend, &[]);
        assert!(settle_until(&mut owner, |o| matches!(o.runtime().gallery.launch, Launch::Decided)));

        create_named_drawing(&mut owner, "Doc A", Some([512, 512]));
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |o| o.session().engine().document().artwork.paint.iter().count() == 2));
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        assert!(settle_until(&mut owner, |o| !o.session().state().document_file.modified && o.runtime().gallery.in_flight_writes.is_empty()));
        let tab_a = owner.runtime().drawing_tabs.selected();

        create_named_drawing(&mut owner, "Doc B", Some([512, 512]));
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |o| o.session().engine().document().artwork.paint.iter().count() == 2));
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        assert!(settle_until(&mut owner, |o| !o.session().state().document_file.modified && o.runtime().gallery.in_flight_writes.is_empty()));
        let tab_b = owner.runtime().drawing_tabs.selected();
        assert_ne!(tab_a, tab_b);

        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |o| {
            o.runtime().gallery.state.screen == ScreenMode::Gallery
                && o.runtime().gallery.state.drawings.iter().any(|d| d.name == "Doc B")
        }));
        let doc_b_ref = owner.runtime().gallery.state.drawings.iter().find(|d| d.name == "Doc B").unwrap().id.clone();

        owner.hold_lane("capy-gallery", true);
        owner.dispatch(UiAction::Gallery { action: GalleryAction::Delete { targets: vec![doc_b_ref] } });
        assert!(settle_until(&mut owner, |o| o.runtime().gallery.mutations_in_flight == 1));

        owner.dispatch(UiAction::Gallery { action: GalleryAction::ReturnToCanvas });
        assert!(settle_until(&mut owner, |o| o.runtime().gallery.state.screen == ScreenMode::Canvas));
        assert_eq!(owner.runtime().drawing_tabs.selected(), tab_b);
        let _ = owner.take_switch_intents();

        owner.hold_lane("capy-gallery", false);
        assert!(settle_until(&mut owner, |o| {
            o.runtime().gallery.mutations_in_flight == 0 && o.runtime().drawing_tabs.selected() == tab_a
        }));
        assert_eq!(
            owner.take_switch_intents(),
            vec![Some(CanvasSwitchIntent::TabSwitch)],
            "a delayed delete completing after returning to Canvas must use TabSwitch handoff"
        );

        create_named_drawing(&mut owner, "Doc C", Some([512, 512]));
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |o| o.session().engine().document().artwork.paint.iter().count() == 2));
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        assert!(settle_until(&mut owner, |o| !o.session().state().document_file.modified && o.runtime().gallery.in_flight_writes.is_empty()));

        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |o| {
            o.runtime().gallery.state.screen == ScreenMode::Gallery
                && o.runtime().gallery.state.drawings.iter().any(|d| d.name == "Doc C")
        }));
        let doc_c_ref = owner.runtime().gallery.state.drawings.iter().find(|d| d.name == "Doc C").unwrap().id.clone();
        let _ = owner.take_switch_intents();
        owner.dispatch(UiAction::Gallery { action: GalleryAction::Delete { targets: vec![doc_c_ref] } });
        assert!(settle_until(&mut owner, |o| {
            o.runtime().gallery.mutations_in_flight == 0 && o.runtime().drawing_tabs.selected() == tab_a
        }));
        assert_eq!(
            owner.take_switch_intents(),
            vec![Some(CanvasSwitchIntent::SurfaceOnly)],
            "a delete completing while still on Gallery must stay SurfaceOnly"
        );

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hand_transfer_and_open_gallery_retires_both_members_for_next_pan_cancel() {
        use ctk_runtime::router::{ContactRoute, InputTimestamp};
        use layer_ui::{ContactPhase, FingerDrawing, PreferenceAction, PreferenceId, PreferenceValue};

        let (dir, roots) = temp_roots("hand-transfer-gallery");
        let _ = layer_core::temp_files::set_directory(roots.temp.clone());
        let primary = dir.join("primary");
        let fallback = dir.join("fallback");
        std::fs::create_dir_all(&primary).unwrap();
        std::fs::create_dir_all(&fallback).unwrap();
        let backend = make_recovery_backend(&primary, &fallback, &roots.thumbnails(), true);
        let mut owner = OwnerFixture::with_gallery([1200, 800], roots, backend);
        assert!(settle_until(&mut owner, |o| matches!(o.runtime().gallery.launch, Launch::Decided)));

        create_named_drawing(&mut owner, "Doc Hand", Some([512, 512]));
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |o| o.session().engine().document().artwork.paint.iter().count() == 2));
        owner.dispatch(UiAction::Preferences {
            action: PreferenceAction::Edit {
                id: PreferenceId::FingerDrawing,
                value: PreferenceValue::Choice(FingerDrawing::ALL.iter().position(|m| *m == FingerDrawing::On).unwrap() as u32),
            },
        });
        owner.dispatch(UiAction::Invoke { command: CommandId::Hand });
        owner.settle(32);

        let touch = |owner: &mut OwnerFixture, id: u64, phase: ContactPhase, pos: [f32; 2]| {
            owner.clock.advance_ms(20);
            let ns = owner.clock.now_ns();
            owner.send(OwnerMsg::Touch(vec![crate::owner_state::CanvasTouch {
                id,
                phase,
                position_physical: pos,
                time: InputTimestamp::same(ns),
                route: ContactRoute::Direct,
                gestures_only: false,
                cancel_reason: layer_ui::TouchCancelReason::Rollback,
                navigation_only: false,
            }]));
            owner.turn();
        };

        let cam0 = owner.session().state().camera.clone();
        touch(&mut owner, 71, ContactPhase::Down, [400.0, 400.0]);
        touch(&mut owner, 71, ContactPhase::Move, [460.0, 420.0]);
        let after_71 = owner.session().state().camera.clone();
        assert_ne!(after_71.view(), cam0.view());
        touch(&mut owner, 72, ContactPhase::Down, [650.0, 450.0]);
        touch(&mut owner, 72, ContactPhase::Move, [720.0, 490.0]);
        assert_ne!(owner.session().state().camera.view(), after_71.view());

        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenScreen });
        assert!(settle_until(&mut owner, |o| o.runtime().gallery.state.screen == ScreenMode::Gallery));
        assert_eq!(owner.session().state().camera.view(), cam0.view(),
            "opening Gallery with transferred Hand contacts 71 and 72 down must cancel both and restore view");
        assert!(!owner.session().has_live_content_touch());

        owner.dispatch(UiAction::Gallery { action: GalleryAction::ReturnToCanvas });
        assert!(settle_until(&mut owner, |o| o.runtime().gallery.state.screen == ScreenMode::Canvas));
        let before_73 = owner.session().state().camera.clone();
        touch(&mut owner, 73, ContactPhase::Down, [400.0, 400.0]);
        touch(&mut owner, 73, ContactPhase::Move, [470.0, 430.0]);
        assert_ne!(owner.session().state().camera.view(), before_73.view());
        touch(&mut owner, 73, ContactPhase::Cancel, [470.0, 430.0]);
        assert_eq!(owner.session().state().camera.view(), before_73.view(),
            "fresh-ID pan and Cancel after returning from Gallery must restore cleanly");

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn move_canvas_stationary_finger_on_parked_tab_retires_before_blur_for_later_pan_cancel() {
        use ctk_runtime::router::{ContactRoute, InputTimestamp};
        use layer_ui::{ContactPhase, FingerDrawing, PreferenceAction, PreferenceId, PreferenceValue};

        let (dir, roots) = temp_roots("move-canvas-parked-tab");
        let _ = layer_core::temp_files::set_directory(roots.temp.clone());
        let primary = dir.join("primary");
        let fallback = dir.join("fallback");
        std::fs::create_dir_all(&primary).unwrap();
        std::fs::create_dir_all(&fallback).unwrap();
        let backend = make_recovery_backend(&primary, &fallback, &roots.thumbnails(), true);
        let mut owner = OwnerFixture::with_gallery([1200, 800], roots, backend);
        assert!(settle_until(&mut owner, |o| matches!(o.runtime().gallery.launch, Launch::Decided)));

        create_named_drawing(&mut owner, "Tab A", Some([512, 512]));
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |o| o.session().engine().document().artwork.paint.iter().count() == 2));
        let tab_a = owner.runtime().drawing_tabs.selected();

        create_named_drawing(&mut owner, "Tab B", Some([512, 512]));
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |o| o.session().engine().document().artwork.paint.iter().count() == 2));
        let tab_b = owner.runtime().drawing_tabs.selected();
        assert_ne!(tab_a, tab_b);

        owner.send(OwnerMsg::SelectDrawingTab(tab_a.to_string()));
        assert!(settle_until(&mut owner, |o| o.runtime().drawing_tabs.selected() == tab_a));
        owner.dispatch(UiAction::Preferences {
            action: PreferenceAction::Edit {
                id: PreferenceId::FingerDrawing,
                value: PreferenceValue::Choice(FingerDrawing::ALL.iter().position(|m| *m == FingerDrawing::MoveCanvas).unwrap() as u32),
            },
        });
        owner.settle(32);

        let touch = |owner: &mut OwnerFixture, id: u64, phase: ContactPhase, pos: [f32; 2]| {
            owner.clock.advance_ms(20);
            let ns = owner.clock.now_ns();
            owner.send(OwnerMsg::Touch(vec![crate::owner_state::CanvasTouch {
                id,
                phase,
                position_physical: pos,
                time: InputTimestamp::same(ns),
                route: ContactRoute::Direct,
                gestures_only: false,
                cancel_reason: layer_ui::TouchCancelReason::Rollback,
                navigation_only: false,
            }]));
            owner.turn();
        };

        let cam0 = owner.session().state().camera.clone();
        touch(&mut owner, 1, ContactPhase::Down, [400.0, 400.0]);
        assert!(owner.session().has_live_content_touch());

        owner.send(OwnerMsg::SelectDrawingTab(tab_b.to_string()));
        assert!(settle_until(&mut owner, |o| o.runtime().drawing_tabs.selected() == tab_b));
        touch(&mut owner, 1, ContactPhase::Up, [400.0, 400.0]);

        owner.send(OwnerMsg::SelectDrawingTab(tab_a.to_string()));
        assert!(settle_until(&mut owner, |o| o.runtime().drawing_tabs.selected() == tab_a));
        assert!(!owner.session().has_live_content_touch());
        assert_eq!(owner.session().state().camera.view(), cam0.view());

        touch(&mut owner, 2, ContactPhase::Down, [400.0, 400.0]);
        touch(&mut owner, 2, ContactPhase::Move, [470.0, 440.0]);
        assert_ne!(owner.session().state().camera.view(), cam0.view());
        touch(&mut owner, 2, ContactPhase::Cancel, [470.0, 440.0]);
        assert_eq!(
            owner.session().state().camera.view(),
            cam0.view(),
            "Move Canvas pan and Cancel after returning to tab parked with stationary finger 1 must restore original camera",
        );

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn remote_reload_aborts_when_tab_switch_is_refused_during_outside_save() {
        let (dir, roots) = temp_roots("remote-reload-refused-switch");
        let _ = layer_core::temp_files::set_directory(roots.temp.clone());
        let (primary, shared) = (dir.join("documents"), dir.join("shared"));
        std::fs::create_dir_all(&primary).unwrap();
        std::fs::create_dir_all(&shared).unwrap();
        let outside_path = shared.join("Outside.capy");
        write_capy(&outside_path, [600, 400], true);

        let backend = make_recovery_backend(&primary, &roots.fallback_gallery(), &roots.thumbnails(), true);
        let mut owner = OwnerFixture::with_gallery([1200, 800], roots, backend);
        assert!(settle_until(&mut owner, |o| matches!(o.runtime().gallery.launch, Launch::Decided)));

        create_named_drawing(&mut owner, "Alpha", Some([400, 300]));
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        let alpha_path = primary.join("Alpha.capy");
        assert!(settle_until(&mut owner, |o| {
            o.runtime().gallery.state.screen == ScreenMode::Gallery
                && o.runtime().gallery.in_flight_writes.is_empty()
                && alpha_path.exists()
        }));
        let alpha_ref = owner_drawing_ref(&owner, "Alpha");
        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenDrawing { target: alpha_ref.clone() } });
        assert!(settle_until(&mut owner, |o| {
            o.runtime().gallery.state.screen == ScreenMode::Canvas
                && o.session().state().document_file.origin.is_gallery()
                && !o.session().state().document_file.modified
        }));
        let tab_alpha = owner.runtime().drawing_tabs.selected();

        owner.send(OwnerMsg::OpenFiles(vec![FileHandle::local(outside_path)]));
        assert!(settle_until(&mut owner, |o| {
            o.runtime().gallery.state.screen == ScreenMode::Canvas
                && !o.session().state().document_file.origin.is_gallery()
                && o.runtime().awaiting_document_frame.is_none()
        }));
        let tab_outside = owner.runtime().drawing_tabs.selected();
        let outside_identity = DocumentIdentity::of_session(owner.session());
        assert_ne!(tab_outside, tab_alpha);

        owner.hold_lane("capy-file-requests", true);
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |o| o.session().engine().document().artwork.paint.iter().count() == 2));
        owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        assert!(settle_until(&mut owner, |o| o.session().state().document_file.busy), "outside save is in flight");
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |o| o.session().engine().document().artwork.paint.iter().count() == 3));

        write_capy(&alpha_path, [720, 480], true);
        std::fs::File::options().write(true).open(&alpha_path).unwrap()
            .set_modified(std::time::SystemTime::now() + Duration::from_secs(5)).unwrap();

        owner.dispatch(UiAction::Invoke { command: CommandId::Gallery });
        assert!(settle_until(&mut owner, |o| o.runtime().gallery.state.screen == ScreenMode::Gallery));
        owner.dispatch(UiAction::Gallery { action: GalleryAction::RetryFolder });
        assert!(settle_until(&mut owner, |o| !o.runtime().gallery.listing_in_flight));

        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenDrawing { target: alpha_ref.clone() } });
        assert!(settle_until(&mut owner, |o| o.runtime().gallery.opening.as_ref() == Some(&alpha_ref)));
        assert!(settle_until(&mut owner, |o| o.runtime().gallery.opening.is_none()));
        owner.settle(32);

        assert_eq!(owner.runtime().drawing_tabs.selected(), tab_outside, "refused reload must keep outside tab selected");
        assert_eq!(
            DocumentIdentity::of_session(owner.session()),
            outside_identity,
            "refused remote reload must never replace the still-selected outside document"
        );
        assert!(
            !owner.session().state().document_file.origin.is_gallery(),
            "outside document origin must remain intact after refused remote reload"
        );
        assert_eq!(
            owner.session().engine().document().artwork.paint.iter().count(),
            3,
            "unsaved edit made during outside save must survive refused remote reload"
        );
        assert!(owner.session().state().document_file.busy, "in-flight outside save must stay busy");
        assert!(owner.session().state().document_file.modified, "unsaved outside document must stay modified while save is held");
        assert_eq!(owner.runtime().gallery.state.screen, ScreenMode::Gallery, "refused reload must stay in Gallery");
        assert_eq!(
            owner.runtime().drawing_tabs.session_for(owner.session(), tab_alpha).unwrap().engine().document().composition().size,
            [400, 300],
            "parked tab must stay untouched while reload is refused"
        );

        owner.hold_lane("capy-file-requests", false);
        assert!(settle_until(&mut owner, |o| !o.session().state().document_file.busy));
        assert_eq!(DocumentIdentity::of_session(owner.session()), outside_identity);
        assert_eq!(owner.session().engine().document().artwork.paint.iter().count(), 3);

        owner.dispatch(UiAction::Gallery { action: GalleryAction::OpenDrawing { target: alpha_ref } });
        assert!(settle_until(&mut owner, |o| {
            o.runtime().gallery.state.screen == ScreenMode::Canvas
                && o.runtime().drawing_tabs.selected() == tab_alpha
                && o.session().engine().document().composition().size == [720, 480]
        }));
        owner.send(OwnerMsg::SelectDrawingTab(tab_outside.to_string()));
        assert!(settle_until(&mut owner, |o| o.runtime().drawing_tabs.selected() == tab_outside));
        assert_eq!(DocumentIdentity::of_session(owner.session()), outside_identity);
        assert_eq!(owner.session().engine().document().artwork.paint.iter().count(), 3);

        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
