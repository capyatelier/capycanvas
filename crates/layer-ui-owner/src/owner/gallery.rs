use super::{OwnerRuntime, OwnerSender, SnapshotSource, wall_now_ms};
use crate::capy_app::{CapyUiEvent, GalleryWatchGuard, gallery_thumb_key, gallery_thumb_pool};
use crate::owner_state::OwnerMsg;
use ctk_runtime::platform::{JobLane, Outcome};
use ctk_runtime::services::{
    FileChoice, FileChooserMode, FileChooserRequest, FileFilter, FileHandle, PlatformFile,
    PlatformServices, ReadSeek, ServiceError,
};
use ctk_runtime::state::{CompMsg, Delivery, UiMsg};
use layer_core::PortableId;
use layer_core::package::codec::{CapturedPreview, PreparedPackage};
use layer_core::package::preview::Preview;
use layer_host::gallery::{
    GalleryBackend, GalleryBackendError, GalleryDecodedThumb, GalleryListing, GallerySaveResult,
    OpenedGalleryFile, PackageWriter, premultiply_rgba,
};
use layer_ui::gallery::{
    CloudState, DocumentOrigin, FolderId, GalleryAction, GalleryCapabilities, GalleryDrawing,
    GalleryLeaveAction, GalleryRef, GalleryRoute, GallerySaveSchedule, GallerySaveTrigger,
    GalleryState, GalleryView, GalleryWriteDisposition, OpenConflictAction, RenameTarget,
    ScreenMode, default_stack_name, launch_screen, next_untitled_number, resolve_open_conflict,
};
use layer_ui::{
    CommandId, DestinationFingerprint, DocumentLocation, FluentArgs, GallerySaveToken, Localizer,
    MessageId, UiAction, UiChange,
};
use layer_ui_app::TextureNamespace;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

const GALLERY_POLL_INTERVAL_NS: u64 = 2_000_000_000;
const MS_TO_NS: u64 = 1_000_000;

pub(crate) struct OpenedGalleryDrawing {
    pub(crate) document: layer_core::Document,
    pub(crate) location: DocumentLocation,
    pub(crate) fingerprint: Option<DestinationFingerprint>,
    pub(crate) modified_ms: u64,
    pub(crate) bytes: u64,
}

pub(crate) enum GalleryDone {
    Listed(Result<GalleryListing, GalleryBackendError>),
    StampChecked(u64),
    ThumbnailDecoded {
        key: u64,
        stamp: u64,
        result: Option<GalleryDecodedThumb>,
    },
    Saved {
        write_id: u64,
        tab_id: u64,
        token: GallerySaveToken,
        canvas_size: [u32; 2],
        result: Result<GallerySaveResult, GalleryBackendError>,
        preview_png: Option<Vec<u8>>,
    },
    Opened {
        target: GalleryRef,
        reload_tab: Option<u64>,
        result: Result<Box<OpenedGalleryDrawing>, String>,
    },
    OpenChecked {
        target: GalleryRef,
        tab_id: u64,
        action: OpenConflictAction,
    },
    Mutated {
        result: Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>,
        close_tabs: Vec<GalleryRef>,
        renamed_stack: Option<(String, String)>,
        clear_selection: bool,
    },
    ImportChosen(Result<FileChoice, ServiceError>),
    Imported {
        imported: usize,
        error: Option<String>,
    },
    ExportCopyChosen {
        source: GalleryRef,
        result: Result<FileChoice, ServiceError>,
    },
    SharePrepared(Vec<FileHandle>),
    ReconnectChosen(Result<FileChoice, ServiceError>),
    PlatformOp(Result<(), String>),
}

enum GalleryMutation {
    RenameDrawing { id: GalleryRef, new_name: String },
    RenameStack { old_name: String, new_name: String },
    Duplicate { targets: Vec<GalleryRef>, dest_folder: FolderId },
    MoveToStack { targets: Vec<GalleryRef>, stack_name: String },
    Unstack { targets: Vec<GalleryRef> },
    MoveToTrash { targets: Vec<GalleryRef>, now_ms: u64 },
    RestoreFromTrash { targets: Vec<GalleryRef> },
    DeletePermanently { targets: Vec<GalleryRef> },
    EmptyTrash,
    MoveToPrimary { targets: Vec<GalleryRef> },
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

#[cfg(not(target_arch = "wasm32"))]
async fn gallery_package_writer(
    capture: &layer_core::ArtworkCapture,
    preview: Option<CapturedPreview>,
    cancelled: AtomicBool,
) -> Result<PackageWriter, String> {
    let prepared = PreparedPackage::prepare(capture, preview, &cancelled)?;
    Ok(Box::new(move |mut writer| {
        prepared.write(&mut writer, &cancelled)
    }))
}

#[cfg(target_arch = "wasm32")]
async fn gallery_package_writer(
    capture: &layer_core::ArtworkCapture,
    preview: Option<CapturedPreview>,
    cancelled: AtomicBool,
) -> Result<PackageWriter, String> {
    let prepared = PreparedPackage::prepare_async(capture, preview, &cancelled).await?;
    let mut bytes = Vec::new();
    prepared.write_async(&mut bytes, &cancelled).await?;
    Ok(Box::new(move |writer| {
        std::io::Write::write_all(writer, &bytes).map_err(|error| error.to_string())
    }))
}

pub struct GalleryReply(pub(crate) GalleryDone);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct DocumentIdentity {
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

    fn of_token(token: &GallerySaveToken) -> Self {
        Self {
            document_id: token.document_id(),
            owner: token.document_owner(),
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

struct InFlightWrite {
    identity: DocumentIdentity,
    checkpoint: u64,
    revision: u64,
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
    Waiting {
        recovery: Option<bool>,
        listed: bool,
    },
    Decided,
}

pub(super) struct OwnerGallery {
    lane: Option<JobLane>,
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
    in_flight_thumbs: HashSet<(u64, u64)>,
    uploaded_thumbs: HashMap<u64, u64>,
    listing_in_flight: bool,
    listing_queued: bool,
    stamp_check_in_flight: bool,
    last_dir_stamp: u64,
    next_poll_ns: u64,
    launch: Launch,
    canvas_idle: bool,
    pub(super) pending_new_stack: Option<Option<String>>,
    device_name: String,
}

impl OwnerGallery {
    pub(super) fn new(
        lane: Option<JobLane>,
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
        };
        let mut state = GalleryState::default();
        if let Some(backend) = &backend {
            state.folders = backend.initial_folders();
        }
        Self {
            lane,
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
            in_flight_thumbs: HashSet::new(),
            uploaded_thumbs: HashMap::new(),
            listing_in_flight: false,
            listing_queued: false,
            stamp_check_in_flight: false,
            last_dir_stamp: 0,
            next_poll_ns: 0,
            launch: Launch::Waiting { recovery: None, listed: false },
            canvas_idle: false,
            pending_new_stack: None,
            device_name: resolve_device_name(),
        }
    }

    pub(super) fn is_enabled(&self) -> bool {
        self.backend.is_some() && self.lane.is_some()
    }

    pub(super) fn is_gallery_screen(&self) -> bool {
        self.is_enabled() && self.state.screen == ScreenMode::Gallery
    }

    pub(super) fn is_canvas_idle(&self) -> bool {
        self.is_enabled() && self.canvas_idle && self.state.screen == ScreenMode::Gallery
    }

    pub(super) fn launch_pending(&self) -> bool {
        matches!(self.launch, Launch::Waiting { .. })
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

    fn sync_open_tab_markers(&mut self, live_tabs: &[u64]) {
        let live: HashSet<u64> = live_tabs.iter().copied().collect();
        self.tabs.retain(|tab_id, _| live.contains(tab_id));
        let tabs = &self.tabs;
        let creating_new = self.state.creating_new;
        self.state.pending_drawings.retain(|pending| match pending.open_tab {
            Some(tab_id) => {
                live.contains(&tab_id)
                    && tabs.get(&tab_id).is_some_and(|tab| tab.saved_ref().is_none())
            }
            None => creating_new,
        });
        for drawing in &mut self.state.drawings {
            drawing.open_tab = tabs
                .iter()
                .find_map(|(&tab_id, tab)| (tab.saved_ref() == Some(&drawing.id)).then_some(tab_id));
        }
        self.state.saving_count = self.in_flight_writes.len();
    }

    pub(super) fn view(
        &mut self,
        live_tabs: &[u64],
        active_tab: u64,
        active_canvas_size: [u32; 2],
        active_paper_color: Option<[f32; 4]>,
        localization: &Localizer,
    ) -> GalleryView {
        if !self.is_enabled() {
            return GalleryView::default();
        }
        self.sync_open_tab_markers(live_tabs);
        let can_return = self.can_return_to_canvas(live_tabs.len());
        let mut view = self.state.view(self.capabilities, can_return, localization);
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

fn gallery_import_chooser(localization: &Localizer) -> FileChooserRequest {
    let mut extensions = vec!["capy"];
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
        let watch_roots = backend.local_watch_roots();
        let watch_owner = owner_tx.clone();
        let watcher = self.services.watch_gallery(
            &watch_roots,
            Arc::new(move || watch_owner.send(OwnerMsg::GalleryWatched)),
        );
        let platform = self.requests.platform();
        self.gallery = OwnerGallery::new(Some(lane), Some(backend), platform, owner_tx, watcher);
        if self.recovery.is_none()
            && let Launch::Waiting { recovery, .. } = &mut self.gallery.launch
        {
            *recovery = Some(false);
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
        self.gallery.canvas_idle = false;
        self.gallery.refresh_list();
    }

    pub(super) fn on_gallery_recovery_finished(&mut self, recovered_unsaved: bool) {
        if !self.gallery.is_enabled() {
            return;
        }
        if let Launch::Waiting { recovery, .. } = &mut self.gallery.launch {
            *recovery = Some(recovered_unsaved);
        }
        self.decide_launch_screen(None);
    }

    fn decide_launch_screen(&mut self, user_choice: Option<ScreenMode>) {
        if !self.gallery.is_enabled() {
            return;
        }
        let next_screen = match user_choice {
            Some(screen) => {
                self.gallery.launch = Launch::Decided;
                screen
            }
            None => {
                let Launch::Waiting {
                    recovery: Some(recovered_unsaved),
                    listed: true,
                } = self.gallery.launch
                else {
                    return;
                };
                self.gallery.launch = Launch::Decided;
                let screen = launch_screen(recovered_unsaved);
                if screen == ScreenMode::Gallery
                    && self.drawing_tabs.startup_replaceable
                    && !self.session.state().document_file.modified
                {
                    self.gallery.canvas_idle = true;
                }
                screen
            }
        };
        if self.gallery.state.screen != next_screen {
            self.gallery.state.screen = next_screen;
            if user_choice.is_none() {
                self.publish_gallery_snapshot();
            }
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
                    let stem = loc
                        .name
                        .strip_suffix(".capy")
                        .or_else(|| loc.name.strip_suffix(".CAPY"))
                        .unwrap_or(&loc.name);
                    taken.push(stem.to_owned());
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
        match origin {
            DocumentOrigin::Gallery { folder, entry } => {
                let schedule = if has_unsaved {
                    GallerySaveSchedule::for_recovered_dirty(Some(saved_cp), cp, now_ms)
                } else {
                    GallerySaveSchedule::for_opened(cp)
                };
                self.set_gallery_tab(
                    tab_id,
                    GalleryTab::saved(identity, rev, GalleryRef { folder, entry }, None, schedule),
                );
            }
            DocumentOrigin::GalleryPending => {
                let schedule = if has_unsaved {
                    GallerySaveSchedule::for_recovered_dirty(None, cp, now_ms)
                } else if session.is_pending_import() {
                    GallerySaveSchedule::for_pending_import(cp)
                } else {
                    GallerySaveSchedule::for_staged_blank(cp)
                };
                self.set_gallery_tab(
                    tab_id,
                    GalleryTab::pending(identity, rev, None, schedule),
                );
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
            .retain(|d| d.open_tab.is_some());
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
            .retain(|d| d.open_tab.is_some());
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
        self.gallery.canvas_idle = false;
        self.clear_gallery_hero_textures();
        self.ensure_pending_gallery_tile(tab_id, leaving_ms);
        self.gallery.state.select_mode = false;
        self.gallery.state.selected.clear();
        self.gallery.state.rename = None;
        self.decide_launch_screen(Some(ScreenMode::Canvas));
        self.publish_gallery_transition_now();
    }

    pub(super) fn on_pending_import_adopted_gallery(&mut self) {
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
            .retain(|d| d.open_tab.is_some());
        let identity = DocumentIdentity::of_session(&self.session);
        let rev = self.session.engine().document().revision;
        let cp = self.session.document_checkpoint();
        self.set_gallery_tab(
            tab_id,
            GalleryTab::pending(
                identity,
                rev,
                None,
                GallerySaveSchedule::for_pending_import(cp),
            ),
        );
        self.gallery.canvas_idle = false;
        self.gallery.state.select_mode = false;
        self.gallery.state.selected.clear();
        self.gallery.state.rename = None;
        self.decide_launch_screen(Some(ScreenMode::Canvas));
        self.publish_gallery_transition_now();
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
            self.decide_launch_screen(Some(ScreenMode::Canvas));
        }
    }

    pub(super) fn note_gallery_canvas_frame_ready(&mut self) {
        if self.gallery.is_enabled() && self.gallery.state.screen == ScreenMode::Canvas {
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
        for action in actions {
            self.handle_gallery_action(action);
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
                    self.gallery.state.selected.clear();
                    self.decide_launch_screen(Some(ScreenMode::Canvas));
                    self.publish_gallery_snapshot();
                    let _ = self.ui_tx.send(UiMsg::App(CapyUiEvent::CanvasReady, Delivery::Inline));
                }
            }
            GalleryAction::SaveActive => {
                let tab_id = self.drawing_tabs.selected();
                self.request_gallery_save_tab(tab_id, GallerySaveTrigger::ManualSave);
            }
            GalleryAction::OpenDrawing { target } => self.open_gallery_drawing(target),
            GalleryAction::EnterStack { name } => {
                self.gallery.state.route = GalleryRoute::Stack { name };
                self.gallery.state.rename = None;
                self.gallery.state.select_mode = false;
                self.gallery.state.selected.clear();
                self.publish_gallery_snapshot();
            }
            GalleryAction::EnterTrash => {
                self.gallery.state.route = GalleryRoute::Trash;
                self.gallery.state.rename = None;
                self.gallery.state.select_mode = false;
                self.gallery.state.selected.clear();
                self.publish_gallery_snapshot();
            }
            GalleryAction::LeaveStack => {
                self.gallery.state.route = GalleryRoute::Root;
                self.gallery.state.rename = None;
                self.gallery.state.select_mode = false;
                self.gallery.state.selected.clear();
                self.publish_gallery_snapshot();
            }
            GalleryAction::SelectLocation { folder } => {
                self.gallery.state.active_location = folder;
                self.gallery.state.route = GalleryRoute::Root;
                self.gallery.state.rename = None;
                self.gallery.state.select_mode = false;
                self.gallery.state.selected.clear();
                self.publish_gallery_snapshot();
            }
            GalleryAction::CreateFolder { folder, name } => {
                if folder.is_some() {
                    self.gallery.state.active_location = folder;
                }
                let existing: Vec<String> = self
                    .gallery
                    .state
                    .existing_stack_names()
                    .into_iter()
                    .map(str::to_owned)
                    .collect();
                let refs: Vec<&str> = existing.iter().map(String::as_str).collect();
                let stack_name = name.unwrap_or_else(|| {
                    layer_ui::gallery::default_stack_name(&refs, &self.localization)
                });
                self.gallery.state.route = GalleryRoute::Stack { name: stack_name };
                self.gallery.state.rename = None;
                self.gallery.state.select_mode = false;
                self.gallery.state.selected.clear();
                self.publish_gallery_snapshot();
            }
            GalleryAction::RemoveAddedFolder { folder } => {
                self.gallery.state.folders.retain(|f| f.id != folder);
                if self.gallery.state.active_location.as_ref() == Some(&folder) {
                    self.gallery.state.active_location = None;
                    self.gallery.state.route = GalleryRoute::Root;
                }
                self.gallery.state.rename = None;
                self.gallery.state.select_mode = false;
                self.gallery.state.selected.clear();
                self.publish_gallery_snapshot();
            }
            GalleryAction::AddFolder | GalleryAction::ReconnectAddedFolder { .. } => {
                self.handle_gallery_action(GalleryAction::ReconnectFolder);
            }
            GalleryAction::RevealCurrentFolder => {
                if let Some(first) = self
                    .gallery
                    .state
                    .visible_items(&self.localization)
                    .into_iter()
                    .find_map(|item| match item {
                        layer_ui::gallery::GalleryItem::Drawing(d) => Some(d.id),
                        layer_ui::gallery::GalleryItem::Stack(s) => s.cover,
                    })
                {
                    self.reveal_gallery_target(first);
                }
            }
            GalleryAction::RevealStack { name } => {
                if let Some(first) = self.gallery.state.drawings_in_stack(&name).first().map(|d| d.id.clone()) {
                    self.reveal_gallery_target(first);
                }
            }
            GalleryAction::MoveToLocation { targets, .. } => {
                self.move_gallery_targets_to_primary(targets);
            }
            GalleryAction::CreateNew => {
                let stack = match &self.gallery.state.route {
                    GalleryRoute::Stack { name } => Some(name.clone()),
                    _ => None,
                };
                self.gallery.pending_new_stack = Some(stack);
                self.gallery.state.rename = None;
                self.gallery.state.select_mode = false;
                self.gallery.state.selected.clear();
                let (seq, now_ns) = (self.action_seq.get(), self.now_ns());
                self.handle_dispatch_async(
                    UiAction::Invoke { command: CommandId::NewDocument },
                    seq,
                    now_ns,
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
                self.gallery.state.selected.clear();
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
                let owner = self.gallery.owner.clone();
                let request = gallery_import_chooser(&self.localization);
                let _ = self.gallery.platform.choose_files(
                    request,
                    Box::new(move |result| {
                        owner.send(OwnerMsg::Gallery(GalleryReply(GalleryDone::ImportChosen(result))));
                    }),
                );
            }
            GalleryAction::BeginRename { target } => {
                self.gallery.state.begin_rename(target);
                self.publish_gallery_snapshot();
            }
            GalleryAction::EditRename { text } => {
                self.gallery.state.edit_rename(text, &self.localization);
                self.publish_gallery_snapshot();
            }
            GalleryAction::CancelRename => {
                self.gallery.state.cancel_rename();
                self.publish_gallery_snapshot();
            }
            GalleryAction::CommitRename => self.commit_gallery_rename(),
            GalleryAction::Duplicate { targets } => self.duplicate_gallery_targets(targets),
            GalleryAction::Stack { targets, into_stack } => {
                self.stack_gallery_targets(targets, into_stack);
            }
            GalleryAction::Unstack { targets } => self.unstack_gallery_targets(targets),
            GalleryAction::Delete { targets } => self.delete_gallery_targets(targets),
            GalleryAction::DeleteStack { name } => {
                let targets: Vec<GalleryRef> = self
                    .gallery
                    .state
                    .drawings_in_stack(&name)
                    .into_iter()
                    .map(|drawing| drawing.id.clone())
                    .collect();
                if !targets.is_empty() {
                    self.delete_gallery_targets(targets);
                }
            }
            GalleryAction::Restore { targets } => self.restore_gallery_targets(targets),
            GalleryAction::DeletePermanently { targets } => {
                self.delete_permanently_gallery_targets(targets);
            }
            GalleryAction::EmptyTrash => self.empty_gallery_trash(),
            GalleryAction::MoveToPrimary { targets } => self.move_gallery_targets_to_primary(targets),
            GalleryAction::MoveStackToPrimary { name } => {
                let targets: Vec<GalleryRef> = self
                    .gallery
                    .state
                    .drawings_in_stack(&name)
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
            GalleryAction::ToggleSelect { target } => {
                self.gallery.state.toggle_select(target);
                self.publish_gallery_snapshot();
            }
            GalleryAction::SelectAll => {
                self.gallery.state.select_all_visible(&self.localization);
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
                    let owner = self.gallery.owner.clone();
                    let _ = self.gallery.platform.choose_files(
                        request,
                        Box::new(move |result| {
                            owner.send(OwnerMsg::Gallery(GalleryReply(
                                GalleryDone::ReconnectChosen(result),
                            )));
                        }),
                    );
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
        let Some(copy) = self.session.engine().backend().copy_presented_paper(document) else {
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

    fn open_gallery_screen(&mut self) {
        self.gallery.state.rename = None;
        self.gallery.state.select_mode = false;
        self.gallery.state.selected.clear();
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
                        let _ = self.close_active_tab();
                        self.clear_gallery_tab_state(tab_id);
                    } else {
                        self.gallery.canvas_idle = true;
                        self.clear_gallery_tab_state(tab_id);
                        self.drawing_tabs.startup_replaceable = true;
                    }
                    self.clear_gallery_hero_textures();
                    self.decide_launch_screen(Some(ScreenMode::Gallery));
                    self.publish_gallery_transition_now();
                    self.gallery.refresh_list();
                    self.checkpoint_recovery_soon();
                    return;
                }
                GalleryLeaveAction::KeepTabAndSave => {
                    let leaving_ms = self.next_leaving_modified_ms(wall_ms);
                    let leaving_tile = self.prepare_leaving_gallery_tile(tab_id, leaving_ms);
                    self.install_presented_gallery_hero(tab_id);
                    self.clear_gallery_hero_textures();
                    self.decide_launch_screen(Some(ScreenMode::Gallery));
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
                    self.clear_gallery_hero_textures();
                    self.decide_launch_screen(Some(ScreenMode::Gallery));
                    self.publish_gallery_transition_now();
                    self.capture_gallery_live_artwork(tab_id);
                }
                GalleryLeaveAction::KeepTabClean => {
                    self.ensure_pending_gallery_tile(tab_id, wall_ms);
                    self.install_presented_gallery_hero(tab_id);
                    self.clear_gallery_hero_textures();
                    self.decide_launch_screen(Some(ScreenMode::Gallery));
                    self.publish_gallery_transition_now();
                    self.capture_gallery_live_artwork(tab_id);
                }
            }
        } else {
            self.clear_gallery_hero_textures();
            self.decide_launch_screen(Some(ScreenMode::Gallery));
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
        let canvas_size = self
            .drawing_tabs
            .session_for(&self.session, tab_id)
            .map(|s| s.engine().document().composition().size);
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
        let Some(texture) = texture else {
            return;
        };
        self.apply_gallery_whole_texture(tab_id, document_id, entry_key, texture);
    }

    fn apply_gallery_whole_texture(
        &mut self,
        tab_id: u64,
        document_id: PortableId,
        entry_key: u64,
        texture: wgpu::Texture,
    ) {
        let mut updated = false;
        if self.drawing_tabs.selected() == tab_id
            && self.session.engine().document().scene().artwork().id == document_id
        {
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
        let revision = session.engine().document().revision;
        let canvas_size = session.engine().document().composition().size;
        let context = is_active
            .then(|| session.engine().backend().capture_context())
            .transpose()?;
        let gpu = is_active
            .then(|| session.engine().backend().snapshot_gpu().ok())
            .flatten();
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
                checkpoint: cp,
                revision,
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
                let preview = gpu.and_then(|gpu| gpu.package_preview(&capture, &cancelled));
                let preview_png = preview
                    .as_ref()
                    .map(|preview| preview.preview.encoded().to_vec());
                let write = match gallery_package_writer(&capture, preview, cancelled).await {
                    Ok(write) => write,
                    Err(error) => {
                        return (
                            token,
                            Err(GalleryBackendError::Io(error)),
                            preview_png,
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
                            return (token, Err(error), preview_png);
                        }
                    },
                };
                let result = backend
                    .write_package(&target, expected_fp.as_ref(), &device_name, write)
                    .await;
                (token, result, preview_png)
            },
            move |outcome| {
                if let Outcome::Done((token, result, preview_png)) = outcome {
                    owner.send(OwnerMsg::Gallery(GalleryReply(GalleryDone::Saved {
                        write_id,
                        tab_id,
                        token,
                        canvas_size,
                        result,
                        preview_png,
                    })));
                }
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

    fn start_closing_gallery_write(&mut self, closing_tab: u64) -> bool {
        let held = self.hold_closing_recovery(closing_tab);
        match self.capture_gallery_write_for_tab(closing_tab) {
            Ok(captured) => {
                if !self.spawn_captured_gallery_write(captured, true, None, held) {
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
            GalleryWriteDisposition::WriteNow => self.start_closing_gallery_write(closing_tab),
            GalleryWriteDisposition::DeferUntilInFlightFinishes { .. } => {
                let Some(in_flight_id) = self.gallery.active_write_for_document(identity) else {
                    return self.start_closing_gallery_write(closing_tab);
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
                }
                held.is_some()
            }
        }
    }

    pub(super) fn handle_closing_last_gallery_tab(&mut self, closing_tab: u64) -> bool {
        if !self.gallery.is_enabled() || !self.session.state().document_file.origin.is_gallery() {
            return false;
        }
        let keep_recovery = self.begin_closing_gallery_tab(closing_tab);
        self.clear_gallery_tab_state(closing_tab);
        self.retire_last_gallery_tab_to_idle(closing_tab, keep_recovery);
        true
    }

    fn retire_last_gallery_tab_to_idle(&mut self, closing_tab: u64, keep_recovery: bool) {
        match layer_ui::startup_drawing(self.screen, &self.localization) {
            Ok(doc) => {
                if let Err(error) = self.session.discard_closed_document(doc) {
                    self.publish_document_close_reset();
                    self.surface_host_error(error);
                    return;
                }
                self.drawing_tabs.startup_replaceable = true;
                self.gallery.canvas_idle = true;
                self.decide_launch_screen(Some(ScreenMode::Gallery));
                if !keep_recovery {
                    self.take_recovered_tab(closing_tab, false);
                }
                self.gallery.refresh_list();
                self.publish_gallery_snapshot();
                self.checkpoint_recovery_soon();
            }
            Err(error) => {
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
        self.clear_gallery_tab_state(closing_tab);
        keep_recovery
    }

    pub(super) fn request_gallery_thumbs(&mut self, requests: Vec<(GalleryRef, u64, u64)>) {
        let (Some(lane), Some(backend)) = (&self.gallery.lane, &self.gallery.backend) else {
            return;
        };
        for (reference, modified_ms, bytes) in requests {
            let key = layer_ui_app::gallery_thumb_key(&reference);
            let stamp = ctk::hash_key((modified_ms, bytes));
            if self.gallery.uploaded_thumbs.get(&key) == Some(&stamp)
                || !self.gallery.in_flight_thumbs.insert((key, stamp))
            {
                continue;
            }
            let backend = Arc::clone(backend);
            let owner = self.gallery.owner.clone();
            lane.request_async(
                || false,
                move || async move {
                    backend
                        .read_thumbnail(&reference, modified_ms, bytes)
                        .await
                        .ok()
                        .flatten()
                },
                move |outcome| {
                    let result = match outcome {
                        Outcome::Done(result) => result,
                        Outcome::Cancelled | Outcome::Failed(_) => None,
                    };
                    owner.send(OwnerMsg::Gallery(GalleryReply(
                        GalleryDone::ThumbnailDecoded { key, stamp, result },
                    )));
                },
            );
        }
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

    pub(super) fn import_gallery_files(&mut self, files: Vec<FileHandle>) {
        let (Some(lane), Some(backend)) = (&self.gallery.lane, &self.gallery.backend) else {
            return;
        };
        if files.is_empty() {
            return;
        }
        let stack = match &self.gallery.state.route {
            GalleryRoute::Stack { name } => Some(name.clone()),
            _ => None,
        };
        let save_folder = self.gallery.state.save_folder_id();
        let backend = Arc::clone(backend);
        let owner = self.gallery.owner.clone();
        let decoder = self.services.photo_decoder();
        let policy = self.session.state().settings.photo_open;
        let localization = self.localization.clone();
        let device_name = self.gallery.device_name.clone();
        lane.request_async(
            || false,
            move || async move {
                let mut imported = 0usize;
                let mut first_error = None;
                let cancelled = AtomicBool::new(false);
                for file in files {
                    if file.local_path().is_none() { let _ = file.ensure_readable().await; }
                    let file_name = file.name().to_owned();
                    let stem = file_name
                        .rsplit_once('.')
                        .map_or(file_name.as_str(), |(s, _)| s)
                        .to_owned();
                    let desired = if stem.trim().is_empty() {
                        localization.text(MessageId::DOCUMENTS_UNTITLED).to_string()
                    } else {
                        stem
                    };
                    let is_capy = file_name
                        .rsplit_once('.')
                        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("capy"));
                    let outcome = if is_capy {
                        if let Some(path) = file.local_path() {
                            backend
                                .import_file(&save_folder, path, &desired, stack.as_deref())
                                .await
                                .map(|_| ())
                                .map_err(|e| e.to_string())
                        } else {
                            import_stream_capy(
                                backend.as_ref(),
                                &file,
                                &save_folder,
                                stack.as_deref(),
                                &desired,
                                &device_name,
                            )
                            .await
                        }
                    } else {
                        import_image_as_capy(
                            backend.as_ref(),
                            &file,
                            &save_folder,
                            stack.as_deref(),
                            &desired,
                            &device_name,
                            decoder,
                            policy,
                            &localization,
                            &cancelled,
                        )
                        .await
                    };
                    match outcome {
                        Ok(()) => imported += 1,
                        Err(error) => {
                            first_error.get_or_insert(error);
                        }
                    }
                }
                (imported, first_error)
            },
            move |outcome| {
                let (imported, error) = match outcome {
                    Outcome::Done(pair) => pair,
                    Outcome::Cancelled => return,
                    Outcome::Failed(error) => (0, Some(error)),
                };
                owner.send(OwnerMsg::Gallery(GalleryReply(GalleryDone::Imported {
                    imported,
                    error,
                })));
            },
        );
    }

    fn open_gallery_drawing(&mut self, target: GalleryRef) {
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
                self.decide_launch_screen(Some(ScreenMode::Canvas));
                self.publish_gallery_transition_now();
                self.publish_gallery_snapshot();
                if self.awaiting_document_frame.is_none() {
                    let _ = self.ui_tx.send(UiMsg::App(CapyUiEvent::CanvasReady, Delivery::Inline));
                }
            }
            return;
        }
        if let Some(drawing) = self.gallery.state.drawings.iter().find(|d| d.id == target) {
            if drawing.deleted_ms.is_some() {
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
        if let Some(tab_id) = self.gallery.tab_for_ref(&target) {
            let (dirty, expected_fp) = self
                .drawing_tabs
                .session_for(&self.session, tab_id)
                .map_or((false, None), |session| {
                    let cp = session.document_checkpoint();
                    let is_dirty = session.state().document_file.modified
                        || self
                            .gallery
                            .tabs
                            .get(&tab_id)
                            .is_some_and(|tab| tab.schedule.is_dirty(cp));
                    (is_dirty, session.destination_fingerprint().cloned())
                });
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
                self.gallery.canvas_idle = false;
                if tab_id != self.drawing_tabs.selected()
                    && let Err(error) = self.select_drawing_tab(&tab_id.to_string())
                {
                    self.report_tab_switch_failure(error);
                    return;
                }
                self.decide_launch_screen(Some(ScreenMode::Canvas));
                self.publish_gallery_transition_now();
                self.publish_gallery_snapshot();
                if self.awaiting_document_frame.is_none() {
                    let _ = self.ui_tx.send(UiMsg::App(CapyUiEvent::CanvasReady, Delivery::Inline));
                }
                return;
            }
            if let (Some(lane), Some(backend)) = (&self.gallery.lane, &self.gallery.backend) {
                let backend = Arc::clone(backend);
                let owner = self.gallery.owner.clone();
                let target_clone = target.clone();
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
                                action,
                            })));
                        }
                    },
                );
                return;
            }
        }
        self.spawn_gallery_open(target, None);
    }

    fn spawn_gallery_open(&mut self, target: GalleryRef, reload_tab: Option<u64>) {
        let (Some(lane), Some(backend)) = (&self.gallery.lane, &self.gallery.backend) else {
            return;
        };
        let backend = Arc::clone(backend);
        let owner = self.gallery.owner.clone();
        let decoder = self.services.photo_decoder();
        let policy = self.session.state().settings.photo_open;
        let localization = self.localization.clone();
        lane.request_async(
            || false,
            move || async move {
                let opened_file = backend.open_file(&target).await.map_err(|e| e.to_string())?;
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
                    &localization,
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
            },
            move |outcome| {
                match outcome {
                    Outcome::Done(Ok((target, document, location, fingerprint, modified_ms, bytes))) => {
                        owner.send(OwnerMsg::Gallery(GalleryReply(GalleryDone::Opened {
                            target,
                            reload_tab,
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
                                entry: layer_ui::gallery::GalleryEntryId("unknown".into()),
                            },
                            reload_tab,
                            result: Err(error),
                        })));
                    }
                    Outcome::Failed(error) => {
                        owner.send(OwnerMsg::Gallery(GalleryReply(GalleryDone::Opened {
                            target: GalleryRef {
                                folder: FolderId::primary(),
                                entry: layer_ui::gallery::GalleryEntryId("unknown".into()),
                            },
                            reload_tab,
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
        renamed_stack: Option<(String, String)>,
        clear_selection: bool,
        mutation: GalleryMutation,
    ) {
        let (Some(lane), Some(backend)) = (&self.gallery.lane, &self.gallery.backend) else {
            return;
        };
        let backend = Arc::clone(backend);
        let owner = self.gallery.owner.clone();
        lane.request_async(
            || false,
            move || async move {
                match mutation {
                    GalleryMutation::RenameDrawing { id, new_name } => {
                        backend.rename_drawing(&id, &new_name).await.map(|next| vec![(id, next)])
                    }
                    GalleryMutation::RenameStack { old_name, new_name } => {
                        backend.rename_stack(&old_name, &new_name).await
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

    fn commit_gallery_rename(&mut self) {
        let Some(draft) = self.gallery.state.rename.clone() else {
            return;
        };
        let valid = match self
            .gallery
            .state
            .validate_rename(&draft.target, &draft.text, &self.localization)
        {
            Ok(name) => name,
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
            RenameTarget::Stack { name: old_name } => {
                let renamed_stack = Some((old_name.clone(), valid.clone()));
                self.run_gallery_mutation(
                    Vec::new(),
                    renamed_stack,
                    false,
                    GalleryMutation::RenameStack { old_name, new_name: valid },
                );
            }
        }
    }

    fn duplicate_gallery_targets(&mut self, targets: Vec<GalleryRef>) {
        let dest_folder = self.gallery.state.save_folder_id();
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
            let existing = self.gallery.state.existing_stack_names();
            default_stack_name(&existing, &self.localization)
        });
        self.run_gallery_mutation(
            Vec::new(),
            None,
            true,
            GalleryMutation::MoveToStack { targets, stack_name },
        );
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

    fn reveal_gallery_target(&mut self, target: GalleryRef) {
        let Some(backend) = &self.gallery.backend else {
            return;
        };
        let Some(path) = backend.open_path(&target) else {
            return;
        };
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
                    let _ = self.close_active_tab_inner(false);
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
    }

    pub(super) fn on_gallery(&mut self, GalleryReply(done): GalleryReply) {
        match done {
            GalleryDone::Listed(Ok(listing)) => {
                self.gallery.listing_in_flight = false;
                self.gallery.state.listed = true;
                self.gallery.last_dir_stamp = listing.dir_stamp;
                self.gallery.state.folders = listing.folders;
                self.gallery.state.drawings = listing
                    .entries
                    .into_iter()
                    .map(|entry| entry.drawing)
                    .collect();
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
                if let Launch::Waiting { listed, .. } = &mut self.gallery.launch {
                    *listed = true;
                }
                self.decide_launch_screen(None);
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
                if let Launch::Waiting { listed, .. } = &mut self.gallery.launch {
                    *listed = true;
                }
                self.decide_launch_screen(None);
                self.publish_gallery_snapshot();
            }
            GalleryDone::StampChecked(stamp) => {
                self.gallery.stamp_check_in_flight = false;
                if stamp != self.gallery.last_dir_stamp {
                    self.gallery.refresh_list();
                }
            }
            GalleryDone::ThumbnailDecoded { key, stamp, result } => {
                self.gallery.in_flight_thumbs.remove(&(key, stamp));
                if let Some(decoded) = result {
                    self.gallery.uploaded_thumbs.insert(key, stamp);
                    let _ = self.comp_tx.send(CompMsg::UploadTexture {
                        key: gallery_thumb_key(key, stamp),
                        pool: gallery_thumb_pool(),
                        width: decoded.width,
                        height: decoded.height,
                        rgba: decoded.rgba,
                    });
                }
            }
            GalleryDone::Saved {
                write_id,
                tab_id,
                token,
                canvas_size,
                result,
                preview_png,
            } => {
                let in_flight = self.gallery.in_flight_writes.remove(&write_id);
                let (leaving_tile, held_recovery, mut pending_closing) = match in_flight {
                    Some(w) => (w.leaving_tile, w.held_recovery, w.pending_closing),
                    None => (None, None, None),
                };
                let saved_cp = token.edit_checkpoint();
                let succeeded = result.is_ok();
                let matches_live_tab = self.drawing_tabs.order().contains(&tab_id)
                    && self
                        .drawing_tabs
                        .session_for(&self.session, tab_id)
                        .is_some_and(|session| session.matches_gallery_save_token(&token));
                let mut follow_up_target: Option<(
                    GalleryRef,
                    DestinationFingerprint,
                    Option<DocumentLocation>,
                )> = None;
                match result {
                    Ok(mut saved) => {
                        if let Some(lt) = leaving_tile {
                            saved.modified_ms = saved.modified_ms.max(lt.modified_ms);
                            if let Some((orig_id, orig_ms)) = lt.original_saved
                                && orig_id != saved.id
                                && let Some(orig) = self
                                    .gallery
                                    .state
                                    .drawings
                                    .iter_mut()
                                    .find(|d| d.id == orig_id && d.deleted_ms.is_none())
                            {
                                orig.modified_ms = orig_ms.min(saved.modified_ms.saturating_sub(1));
                                if matches_live_tab && orig.open_tab == Some(tab_id) {
                                    orig.open_tab = None;
                                }
                            }
                        }
                        let key = layer_ui_app::gallery_thumb_key(&saved.id);
                        let stamp = ctk::hash_key((saved.modified_ms, saved.bytes));
                        let saved_stack = saved
                            .id
                            .entry
                            .0
                            .split_once('/')
                            .map(|(dir, _)| dir.to_owned());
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
                            });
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
                            if let Some(png) = preview_png
                                && let Ok(preview) = Preview::decode(Arc::from(png.as_slice()))
                            {
                                let [width, height] = preview.size();
                                let rgba = premultiply_rgba(preview.pixels());
                                self.gallery.uploaded_thumbs.insert(key, stamp);
                                let _ = self.comp_tx.send(CompMsg::UploadTexture {
                                    key: gallery_thumb_key(key, stamp),
                                    pool: gallery_thumb_pool(),
                                    width,
                                    height,
                                    rgba,
                                });
                            }
                            self.gallery
                                .state
                                .pending_drawings
                                .retain(|d| d.open_tab != Some(tab_id));
                            let token_identity = DocumentIdentity::of_token(&token);
                            let session_rev = self
                                .drawing_tabs
                                .session_for(&self.session, tab_id)
                                .map_or(0, |s| s.engine().document().revision);
                            let existing_live = self
                                .gallery
                                .tabs
                                .get_mut(&tab_id)
                                .filter(|tab| tab.identity == token_identity)
                                .and_then(GalleryTab::take_live_key);
                            if let Some(tab) = self
                                .gallery
                                .tabs
                                .get_mut(&tab_id)
                                .filter(|tab| tab.identity == token_identity)
                            {
                                tab.target = GalleryTabTarget::Saved {
                                    id: saved.id.clone(),
                                    saved_meta: Some((saved.modified_ms, saved.bytes)),
                                };
                            } else {
                                self.set_gallery_tab(
                                    tab_id,
                                    GalleryTab::saved(
                                        token_identity,
                                        session_rev,
                                        saved.id.clone(),
                                        Some((saved.modified_ms, saved.bytes)),
                                        GallerySaveSchedule::for_opened(saved_cp),
                                    ),
                                );
                            }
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
                            args.set("name", saved.name.as_str());
                            args.set("copy", copy_name.as_str());
                            let message = self
                                .localization
                                .format(MessageId::GALLERY_NOTICE_CONFLICT, &args);
                            self.session.notify_window(message);
                        }
                        self.gallery.refresh_list();
                    }
                    Err(error) => {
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
                    if !self.spawn_captured_gallery_write(*follow_up, true, None, held_recovery)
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
                self.publish_gallery_snapshot();
                self.drain_queued_requests();
                self.settle_background();
            }
            GalleryDone::Opened { target, reload_tab, result } => match result {
                Ok(opened) => {
                    let OpenedGalleryDrawing {
                        document,
                        location,
                        fingerprint,
                        modified_ms,
                        bytes,
                    } = *opened;
                    let adopted = if let Some(tab_id) = reload_tab
                        && self.drawing_tabs.order().contains(&tab_id)
                    {
                        if tab_id != self.drawing_tabs.selected() {
                            let _ = self.select_drawing_tab(&tab_id.to_string());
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
                                    target,
                                    Some((modified_ms, bytes)),
                                    GallerySaveSchedule::for_opened(cp),
                                ),
                            );
                            self.gallery.canvas_idle = false;
                            self.gallery.state.rename = None;
                            self.gallery.state.select_mode = false;
                            self.gallery.state.selected.clear();
                            self.decide_launch_screen(Some(ScreenMode::Canvas));
                            self.publish_gallery_transition_now();
                            self.publish_gallery_snapshot();
                            self.checkpoint_recovery_soon();
                            if self.awaiting_document_frame.is_none() {
                                let _ = self
                                    .ui_tx
                                    .send(UiMsg::App(CapyUiEvent::CanvasReady, Delivery::Inline));
                            }
                        }
                        Err(error) => self.surface_host_error(error),
                    }
                }
                Err(error) => self.surface_host_error(error),
            },
            GalleryDone::OpenChecked { target, tab_id, action } => match action {
                OpenConflictAction::UseOpenTab | OpenConflictAction::KeepLocalDirty => {
                    self.gallery.canvas_idle = false;
                    if tab_id != self.drawing_tabs.selected()
                        && let Err(error) = self.select_drawing_tab(&tab_id.to_string())
                    {
                        self.report_tab_switch_failure(error);
                        return;
                    }
                    self.decide_launch_screen(Some(ScreenMode::Canvas));
                    self.publish_gallery_transition_now();
                    self.publish_gallery_snapshot();
                    if self.awaiting_document_frame.is_none() {
                        let _ = self.ui_tx.send(UiMsg::App(CapyUiEvent::CanvasReady, Delivery::Inline));
                    }
                }
                OpenConflictAction::ReloadRemoteDropUndo => {
                    self.spawn_gallery_open(target, Some(tab_id));
                }
                OpenConflictAction::DeferOffline => {
                    self.gallery.state.banner = Some(layer_ui::gallery::GalleryAccessState::Unreachable);
                    self.publish_gallery_snapshot();
                }
            },
            GalleryDone::Mutated {
                result,
                close_tabs,
                renamed_stack,
                clear_selection,
            } => {
                match result {
                    Ok(remaps) => {
                        self.close_tabs_for_deleted_refs(&close_tabs);
                        self.apply_gallery_remaps(&remaps);
                        if let Some((old_name, new_name)) = renamed_stack {
                            if matches!(&self.gallery.state.route, GalleryRoute::Stack { name } if *name == old_name) {
                                self.gallery.state.route = GalleryRoute::Stack { name: new_name.clone() };
                            }
                            for tab in self.gallery.tabs.values_mut() {
                                if let GalleryTabTarget::Pending { stack: Some(stack) } = &mut tab.target
                                    && *stack == old_name
                                {
                                    *stack = new_name.clone();
                                }
                            }
                        }
                        if clear_selection {
                            self.gallery.state.select_mode = false;
                            self.gallery.state.selected.clear();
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
            GalleryDone::ImportChosen(choice) => match choice {
                Ok(FileChoice::Selected(files)) => self.import_gallery_files(files),
                Ok(FileChoice::Cancelled) => {}
                Err(error) => self.session.notify_window(String::from(error)),
            },
            GalleryDone::Imported { imported, error } => {
                if let Some(error) = error {
                    self.session.notify_window(error);
                }
                if imported > 0 {
                    self.gallery.refresh_list();
                }
                self.publish_gallery_snapshot();
            }
            GalleryDone::ExportCopyChosen { source, result } => {
                let Ok(FileChoice::Selected(files)) = result else {
                    return;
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
                        let opened = backend.open_file(&source).await.map_err(|e| e.to_string())?;
                        let bytes = match opened.bytes_data {
                            Some(bytes) => bytes,
                            None => match opened.local_path {
                                Some(path) => std::fs::read(&path).map_err(|e| e.to_string())?,
                                None => return Err("Drawing file is unavailable".into()),
                            },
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
            GalleryDone::ReconnectChosen(result) => match result {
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
                Err(error) => {
                    self.session.notify_window(String::from(error));
                    self.publish_gallery_snapshot();
                }
            },
            GalleryDone::PlatformOp(Err(error)) => {
                self.session.notify_window(error);
                self.publish_gallery_snapshot();
            }
            GalleryDone::PlatformOp(Ok(())) => {}
        }
    }
}

async fn import_stream_capy(
    backend: &dyn GalleryBackend,
    file: &FileHandle,
    folder: &FolderId,
    stack: Option<&str>,
    desired_name: &str,
    device_name: &str,
) -> Result<(), String> {
    let mut bytes = Vec::new();
    file.read()
        .and_then(|mut reader| reader.read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    let target = backend
        .create_unique_entry(folder, stack, desired_name)
        .await
        .map_err(|e| e.to_string())?;
    backend
        .write_package(
            &target,
            None,
            device_name,
            Box::new(move |writer| writer.write_all(&bytes).map_err(|e| e.to_string())),
        )
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[allow(clippy::too_many_arguments)]
async fn import_image_as_capy(
    backend: &dyn GalleryBackend,
    file: &FileHandle,
    folder: &FolderId,
    stack: Option<&str>,
    desired_name: &str,
    device_name: &str,
    decoder: Option<layer_host::photo_reader::Decoder>,
    policy: layer_ui::PhotoOpenPolicy,
    localization: &Localizer,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    let opened = super::requests::read_open(
        file.clone(),
        decoder,
        policy,
        localization,
        cancelled,
        false,
    )?;
    let super::requests::Opened::Drawing(drawing) = opened else {
        return Err(localization.text(MessageId::COMMON_ACTION_FAILED).to_string());
    };
    let document = drawing.project;
    let capture = layer_core::Editor::new(document)
        .capture(1, Default::default())
        .map_err(|e| format!("{e:?}"))?;
    let prepared = PreparedPackage::prepare(&capture, None, cancelled)?;
    let target = backend
        .create_unique_entry(folder, stack, desired_name)
        .await
        .map_err(|e| e.to_string())?;
    let cancel_copy = Arc::new(AtomicBool::new(cancelled.load(std::sync::atomic::Ordering::Relaxed)));
    backend
        .write_package(
            &target,
            None,
            device_name,
            Box::new(move |mut writer| prepared.write(&mut writer, &cancel_copy)),
        )
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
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
    use layer_ui::gallery::{GalleryItem, GalleryRoute, ScreenMode};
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
        assert!(owner.runtime().snapshot.gallery.empty);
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
        owner.dispatch(UiAction::Gallery {
            action: GalleryAction::EditRename { text: "Sunset".into() },
        });
        owner.dispatch(UiAction::Gallery { action: GalleryAction::CommitRename });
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
        assert_eq!(owner.session().state().document_file.title(), "Sunset.capy");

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
    fn launch_decision_changes_once_and_user_navigation_before_first_listing_wins() {
        let (dir, roots) = temp_roots("launch-once");
        let gallery_dir = roots.fallback_gallery();
        let mut seed_owner = OwnerFixture::with_storage([1200, 800], Some(roots.clone()));
        assert!(settle_until(&mut seed_owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
        }));
        seed_owner.dispatch(UiAction::Invoke { command: CommandId::SaveDocument });
        assert!(settle_until(&mut seed_owner, |_| !capy_files_in(&gallery_dir).is_empty()));
        drop(seed_owner);

        let _ = std::fs::remove_dir_all(&roots.state);
        let mut owner = OwnerFixture::with_storage([1200, 800], Some(roots));
        owner.hold_lane("capy-gallery", true);
        owner.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
                && owner.session().state().document_file.modified
        }));
        assert_eq!(owner.runtime().gallery.state.screen, ScreenMode::Canvas);

        owner.hold_lane("capy-gallery", false);
        assert!(settle_until(&mut owner, |owner| {
            !owner.runtime().gallery.state.drawings.is_empty()
                && !owner.runtime().gallery.listing_in_flight
        }));
        assert_eq!(
            owner.runtime().gallery.state.screen,
            ScreenMode::Canvas,
            "first listing arriving after user edit must not switch screen to Gallery"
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
        assert!(!mid.empty, "leaving a dirty drawing must never flash empty state");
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
        assert!(!owner.runtime().snapshot.gallery.empty);
        assert_eq!(capy_files_in(&gallery_dir).len(), 1);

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
                && owner.runtime().snapshot.gallery.empty
        }));

        owner.dispatch(UiAction::Gallery { action: GalleryAction::CreateNew });
        assert!(settle_until(&mut owner, |owner| owner.session().new_drawing_view().is_some()));
        let first_hint = owner
            .session()
            .new_drawing_view()
            .unwrap()
            .untitled
            .clone();
        assert_eq!(first_hint, "Untitled 1");

        owner.dispatch(UiAction::NewDrawing { action: layer_ui::NewDrawingAction::Create });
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
        let second_hint = owner
            .session()
            .new_drawing_view()
            .unwrap()
            .untitled
            .clone();
        assert_eq!(second_hint, "Untitled 2");

        owner.dispatch(UiAction::NewDrawing { action: layer_ui::NewDrawingAction::Create });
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
        owner.dispatch(UiAction::NewDrawing {
            action: layer_ui::NewDrawingAction::Unit { unit: layer_ui::LengthUnit::Px },
        });
        owner.dispatch(UiAction::NewDrawing {
            action: layer_ui::NewDrawingAction::Linked { linked: false },
        });
        owner.dispatch(UiAction::NewDrawing {
            action: layer_ui::NewDrawingAction::Width { value: 412.0 },
        });
        owner.dispatch(UiAction::NewDrawing {
            action: layer_ui::NewDrawingAction::Height { value: 549.0 },
        });
        owner.dispatch(UiAction::NewDrawing { action: layer_ui::NewDrawingAction::Create });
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
            run1.dispatch(UiAction::NewDrawing {
                action: layer_ui::NewDrawingAction::Name { text: "Portrait".into() },
            });
            run1.dispatch(UiAction::NewDrawing { action: layer_ui::NewDrawingAction::Create });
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
            run1.dispatch(UiAction::NewDrawing {
                action: layer_ui::NewDrawingAction::Name { text: "Still".into() },
            });
            run1.dispatch(UiAction::NewDrawing { action: layer_ui::NewDrawingAction::Create });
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
            run1.dispatch(UiAction::NewDrawing {
                action: layer_ui::NewDrawingAction::Name { text: "Draft".into() },
            });
            run1.dispatch(UiAction::NewDrawing { action: layer_ui::NewDrawingAction::Create });
            assert!(settle_until(&mut run1, |owner| {
                owner.session().state().document_file.unsaved_name.as_deref() == Some("Draft")
            }));
            run1.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            assert!(settle_until(&mut run1, |owner| {
                owner.session().engine().document().artwork.paint.iter().count() == 2
            }));

            run1.dispatch(UiAction::Gallery { action: GalleryAction::CreateNew });
            assert!(settle_until(&mut run1, |owner| owner.session().new_drawing_view().is_some()));
            run1.dispatch(UiAction::NewDrawing {
                action: layer_ui::NewDrawingAction::Name { text: "Untouched blank".into() },
            });
            run1.dispatch(UiAction::NewDrawing { action: layer_ui::NewDrawingAction::Create });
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
            run1.dispatch(UiAction::NewDrawing {
                action: layer_ui::NewDrawingAction::Name { text: "Landscape".into() },
            });
            run1.dispatch(UiAction::NewDrawing { action: layer_ui::NewDrawingAction::Create });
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
            owner.dispatch(UiAction::NewDrawing {
                action: layer_ui::NewDrawingAction::Name { text: name.into() },
            });
            owner.dispatch(UiAction::NewDrawing { action: layer_ui::NewDrawingAction::Create });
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
                && owner.runtime().snapshot.gallery.empty
        }));

        owner.dispatch(UiAction::Gallery { action: GalleryAction::CreateNew });
        assert!(settle_until(&mut owner, |owner| owner.session().new_drawing_view().is_some()));
        let _ = owner.ui_messages();

        owner.dispatch(UiAction::NewDrawing {
            action: layer_ui::NewDrawingAction::Name { text: "Fresh".into() },
        });
        owner.dispatch(UiAction::NewDrawing { action: layer_ui::NewDrawingAction::Create });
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
            !after_create.gallery.empty,
            "empty state must be gone on the same frame as Create"
        );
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
                !snap.gallery.empty,
                "empty state must stay gone while transitioning from Create to Canvas"
            );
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
        writes_started: usize,
        writes_finished: usize,
        fail_on_write: Option<(usize, String)>,
    }

    struct ControlledGalleryBackend {
        inner: Arc<layer_host::gallery::NativeGalleryBackend>,
        state: std::sync::Mutex<ControlledWriteState>,
        released: std::sync::Condvar,
    }

    impl ControlledGalleryBackend {
        fn new(inner: Arc<layer_host::gallery::NativeGalleryBackend>) -> Arc<Self> {
            Arc::new(Self {
                inner,
                state: std::sync::Mutex::new(ControlledWriteState {
                    hold_writes: false,
                    writes_started: 0,
                    writes_finished: 0,
                    fail_on_write: None,
                }),
                released: std::sync::Condvar::new(),
            })
        }

        fn set_hold_writes(&self, hold: bool) {
            self.state.lock().unwrap().hold_writes = hold;
            self.released.notify_all();
        }

        fn fail_write_number(&self, write_number: usize, message: impl Into<String>) {
            self.state.lock().unwrap().fail_on_write = Some((write_number, message.into()));
        }

        fn writes_started(&self) -> usize {
            self.state.lock().unwrap().writes_started
        }

        fn writes_finished(&self) -> usize {
            self.state.lock().unwrap().writes_finished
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
        ) -> layer_host::gallery::GalleryFuture<'a, Result<Option<GalleryDecodedThumb>, GalleryBackendError>> {
            self.inner.read_thumbnail(id, modified_ms, bytes)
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
                    let number = state.writes_started;
                    while state.hold_writes {
                        state = self.released.wait(state).unwrap();
                    }
                    number
                };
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
            old_name: &'a str,
            new_name: &'a str,
        ) -> layer_host::gallery::GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>> {
            self.inner.rename_stack(old_name, new_name)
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
            self.inner.empty_trash()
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
    }

    fn create_named_drawing(owner: &mut OwnerFixture, name: &str, size: Option<[u32; 2]>) {
        owner.dispatch(UiAction::Gallery { action: GalleryAction::CreateNew });
        assert!(settle_until(owner, |owner| owner.session().new_drawing_view().is_some()));
        owner.dispatch(UiAction::NewDrawing {
            action: layer_ui::NewDrawingAction::Name { text: name.into() },
        });
        if let Some([w, h]) = size {
            owner.dispatch(UiAction::NewDrawing {
                action: layer_ui::NewDrawingAction::Unit { unit: layer_ui::LengthUnit::Px },
            });
            owner.dispatch(UiAction::NewDrawing {
                action: layer_ui::NewDrawingAction::Linked { linked: false },
            });
            owner.dispatch(UiAction::NewDrawing {
                action: layer_ui::NewDrawingAction::Width { value: f64::from(w) },
            });
            owner.dispatch(UiAction::NewDrawing {
                action: layer_ui::NewDrawingAction::Height { value: f64::from(h) },
            });
        }
        owner.dispatch(UiAction::NewDrawing { action: layer_ui::NewDrawingAction::Create });
        assert!(settle_until(owner, |owner| {
            owner.session().state().document_file.unsaved_name.as_deref() == Some(name)
                && owner.runtime().gallery.state.screen == ScreenMode::Canvas
                && owner.session().new_drawing_view().is_none()
        }));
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

            let resolved = host.resolved_layout().expect("resolved canvas layout");
            let work = layer_ui_kit::bounds_to_rect(resolved.work_area);
            let status = layer_ui_kit::bounds_to_rect(resolved.status);
            let expected_opening = if !status.is_empty() { work.union(status) } else { work };

            let close_start = 2_000_000_000u64;
            host.update_snapshot(Arc::new(gallery_snap), close_start);
            let frame0 = host.build_scene([1280.0, 800.0], 1.0, Some(true), close_start);
            let hero_bg = frame0
                .scene
                .display_list
                .commands
                .iter()
                .rev()
                .find_map(|cmd| match cmd {
                    ctk_scene::DrawCmd::QuadSdf { rect, .. } => Some(*rect),
                    _ => None,
                })
                .expect("frame 0 hero card rect");
            assert!(
                (hero_bg.x - expected_opening.x).abs() < 1.0
                    && (hero_bg.y - expected_opening.y).abs() < 1.0
                    && (hero_bg.width - expected_opening.width).abs() < 1.0
                    && (hero_bg.height - expected_opening.height).abs() < 1.0,
                "frame 0 hero at 400% zoom must match visible canvas opening {expected_opening:?}, got {hero_bg:?}"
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
    fn canvas_ready_waits_until_drawing_is_presented() {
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
        owner.worker.report_startup(layer_render_wgpu::StartupProgress::COMPLETE);
        owner.worker.show_drawing();
        assert!(settle_until(&mut owner, |owner| {
            matches!(owner.runtime().gallery.launch, Launch::Decided)
                && owner.runtime().gallery.state.screen == ScreenMode::Gallery
        }));
        owner.worker.complete_launch_frame();
        owner.settle(16);
        let _ = owner.ui_messages();

        owner.set_hold_presented(true);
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
        let after = owner.ui_messages();
        assert!(
            after.iter().any(|msg| matches!(msg, UiMsg::App(CapyUiEvent::CanvasReady, _))),
            "CanvasReady must fire once drawing_presented becomes true"
        );
        assert!(owner.runtime().awaiting_document_frame.is_none());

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

    #[test]
    fn launch_screen_opens_gallery_after_clean_close_or_saved_stop_and_canvas_on_recovered_unsaved_work() {
        let (dir, roots) = temp_roots("launch-screen-rule");
        let primary = dir.join("documents");
        let fallback = roots.fallback_gallery();
        let cache = roots.thumbnails();
        std::fs::create_dir_all(&primary).unwrap();

        {
            let mut clean_run = OwnerFixture::with_gallery(
                [1200, 800],
                roots.clone(),
                make_recovery_backend(&primary, &fallback, &cache, true),
            );
            assert!(settle_until(&mut clean_run, |owner| {
                matches!(owner.runtime().gallery.launch, Launch::Decided)
                    && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_ready())
            }));
            assert_eq!(clean_run.runtime().gallery.state.screen, ScreenMode::Gallery);
            assert!(clean_run.runtime().gallery.is_canvas_idle());
            create_named_drawing(&mut clean_run, "SavedPiece", None);
            clean_run.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            assert!(settle_until(&mut clean_run, |owner| {
                owner.session().engine().document().artwork.paint.iter().count() == 2
            }));
            clean_run.send(OwnerMsg::RequestClose);
            assert!(settle_until(&mut clean_run, |owner| {
                owner.runtime().close_state == WindowCloseState::Closed
            }));
            drop(clean_run);
        }

        {
            let mut after_clean = OwnerFixture::with_gallery(
                [1200, 800],
                roots.clone(),
                make_recovery_backend(&primary, &fallback, &cache, true),
            );
            assert!(settle_until(&mut after_clean, |owner| {
                matches!(owner.runtime().gallery.launch, Launch::Decided)
                    && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_idle())
            }));
            assert_eq!(
                after_clean.runtime().gallery.state.screen,
                ScreenMode::Gallery,
                "relaunch after clean close must start in Gallery"
            );
            let saved_ref = owner_drawing_ref(&after_clean, "SavedPiece");
            after_clean.dispatch(UiAction::Gallery {
                action: GalleryAction::OpenDrawing { target: saved_ref },
            });
            assert!(settle_until(&mut after_clean, |owner| {
                owner.runtime().gallery.state.screen == ScreenMode::Canvas
                    && !owner.session().state().document_file.modified
            }));
            wait_recovery_current(&mut after_clean, &roots, 1);
            drop(after_clean);
        }

        {
            let mut after_saved_unclean = OwnerFixture::with_gallery(
                [1200, 800],
                roots.clone(),
                make_recovery_backend(&primary, &fallback, &cache, true),
            );
            assert!(settle_until(&mut after_saved_unclean, |owner| {
                matches!(owner.runtime().gallery.launch, Launch::Decided)
                    && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_idle())
            }));
            assert_eq!(
                after_saved_unclean.runtime().gallery.state.screen,
                ScreenMode::Gallery,
                "unclean stop with everything already saved must start in Gallery"
            );

            create_named_drawing(&mut after_saved_unclean, "ActiveDraft", None);
            after_saved_unclean.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            assert!(settle_until(&mut after_saved_unclean, |owner| {
                owner.session().state().document_file.unsaved_name.as_deref() == Some("ActiveDraft")
                    && owner.session().engine().document().artwork.paint.iter().count() == 2
            }));
            let active_tab_id = after_saved_unclean.runtime().drawing_tabs.selected();

            create_named_drawing(&mut after_saved_unclean, "OtherDraft", None);
            after_saved_unclean.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            assert!(settle_until(&mut after_saved_unclean, |owner| {
                owner.session().state().document_file.unsaved_name.as_deref() == Some("OtherDraft")
                    && owner.session().engine().document().artwork.paint.iter().count() == 2
            }));

            after_saved_unclean.send(OwnerMsg::SelectDrawingTab(active_tab_id.to_string()));
            assert!(settle_until(&mut after_saved_unclean, |owner| {
                owner.runtime().drawing_tabs.selected() == active_tab_id
            }));
            after_saved_unclean.dispatch(UiAction::Invoke { command: CommandId::AddLayer });
            assert!(settle_until(&mut after_saved_unclean, |owner| {
                owner.session().engine().document().artwork.paint.iter().count() == 3
                    && owner.session().state().document_file.modified
            }));
            wait_recovery_current(&mut after_saved_unclean, &roots, 3);
            drop(after_saved_unclean);
        }

        {
            let mut recovered = OwnerFixture::with_gallery(
                [1200, 800],
                roots.clone(),
                make_recovery_backend(&primary, &fallback, &cache, true),
            );
            assert!(settle_until(&mut recovered, |owner| {
                matches!(owner.runtime().gallery.launch, Launch::Decided)
                    && owner.runtime().recovery.as_ref().is_some_and(|r| r.is_idle())
            }));
            assert_eq!(
                recovered.runtime().gallery.state.screen,
                ScreenMode::Canvas,
                "relaunch with recovered unsaved work must open straight to Canvas"
            );
            assert_eq!(
                recovered.session().state().document_file.unsaved_name.as_deref(),
                Some("ActiveDraft"),
                "relaunch with several recovered drawings must select the previously active drawing"
            );
            assert_eq!(recovered.session().engine().document().artwork.paint.iter().count(), 3);
            drop(recovered);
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
        owner.dispatch(UiAction::ImportReport {
            action: layer_ui::ImportReportAction::DismissLayerNote { layer: layer_id },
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
}
