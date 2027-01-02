//! Document lifecycle policy. Hosts provide dialogs and asynchronous transport;
//! checkpoints, cancellation and close-after-save decisions remain shared.
use super::*;
use layer_core::{Document, authored::{ArtworkCapture, CaptureCheckpoint, PortableId}};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FileFailure { InvalidLocation, Busy, UnknownRequest, SaveNotCaptured, NotExportRequest, InvalidSaveRequest, RespondClose, NoSavedSnapshot, NotCloseRequest, SelectionCapture, CanvasOperation }
impl FileFailure {
    pub(super) fn message(self, localization: &Localizer) -> String {
        localization.text(match self {
            Self::InvalidLocation => MessageId::DOCUMENTS_ERROR_INVALID_LOCATION,
            Self::Busy => MessageId::DOCUMENTS_ERROR_BUSY,
            Self::UnknownRequest => MessageId::DOCUMENTS_ERROR_UNKNOWN_REQUEST,
            Self::SaveNotCaptured => MessageId::DOCUMENTS_ERROR_SAVE_NOT_CAPTURED,
            Self::NotExportRequest => MessageId::DOCUMENTS_ERROR_NOT_EXPORT_REQUEST,
            Self::InvalidSaveRequest => MessageId::DOCUMENTS_ERROR_INVALID_SAVE_REQUEST,
            Self::RespondClose => MessageId::DOCUMENTS_ERROR_RESPOND_CLOSE,
            Self::NoSavedSnapshot => MessageId::DOCUMENTS_ERROR_NO_SAVED_SNAPSHOT,
            Self::NotCloseRequest => MessageId::DOCUMENTS_ERROR_NOT_CLOSE_REQUEST,
            Self::SelectionCapture => MessageId::DOCUMENTS_ERROR_SELECTION_CAPTURE,
            Self::CanvasOperation => MessageId::DOCUMENTS_ERROR_CANVAS_OPERATION,
        }).to_string()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ActiveDraft {
    Place, ObjectDrag, ObjectMotion, EffectGesture, BalloonPreview, SdrGesture, MoveLayer, FillPreview,
    MaskMove, VisibilitySweep, VectorErase, BalloonDrag, VectorMove, TextPinch, ProvisionalAnchor,
}
impl ActiveDraft {
    pub(crate) const ALL: [Self; 15] = [
        Self::Place, Self::ObjectDrag, Self::ObjectMotion, Self::EffectGesture, Self::BalloonPreview,
        Self::SdrGesture, Self::MoveLayer, Self::FillPreview, Self::MaskMove, Self::VisibilitySweep,
        Self::VectorErase, Self::BalloonDrag, Self::VectorMove, Self::TextPinch, Self::ProvisionalAnchor,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentIdleReason { CanvasInteraction, WaitTransform, ApplyCrop, ApplyRefineEdge, ApplyTransform, CanvasOperation }
impl DocumentIdleReason {
    pub fn message(self, localizer: &Localizer) -> std::sync::Arc<str> {
        localizer.text(match self {
            Self::CanvasInteraction => MessageId::COLOR_PROOF_FINISH_CANVAS_INTERACTION,
            Self::WaitTransform => MessageId::COMMANDS_WAIT_FOR_TRANSFORM,
            Self::ApplyCrop => MessageId::COMMANDS_APPLY_OR_CANCEL_THE_CROP_FIRST,
            Self::ApplyRefineEdge => MessageId::COMMANDS_APPLY_OR_CANCEL_REFINE_EDGE_FIRST,
            Self::ApplyTransform => MessageId::COMMANDS_APPLY_OR_CANCEL_THE_TRANSFORM_FIRST,
            Self::CanvasOperation => MessageId::DOCUMENTS_ERROR_CANVAS_OPERATION,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostRequestFailure { ActionFailed, KeymapTooLarge }
impl HostRequestFailure {
    pub fn message_id(self) -> MessageId {
        match self {
            Self::ActionFailed => MessageId::COMMON_ACTION_FAILED,
            Self::KeymapTooLarge => MessageId::DOCUMENTS_DELIVERY_KEYMAP_TOO_LARGE,
        }
    }
    pub fn message(self, localization: &Localizer) -> String {
        localization.text(self.message_id()).to_string()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "reason", rename_all = "snake_case")]
pub enum DocumentHostErrorCopy { Document(DocumentHostError), Delivery(crate::DocumentDeliveryMessage), Transport(crate::DocumentTransportRefusal), Color(crate::ColorFeatureError), Proof(crate::ColorFeatureError), Profile(crate::ColorFeatureError), Preset(crate::ColorFeatureError), ExportPreferences(crate::ColorFeatureError) }
impl DocumentHostErrorCopy {
    pub fn message(&self, localization: &Localizer) -> String {
        match self {
            Self::Document(reason) => reason.message(localization),
            Self::Proof(reason) => reason.proof_message(localization),
            Self::Delivery(reason) => reason.message(localization),
            Self::Transport(reason) => reason.message(localization).to_string(),
            Self::ExportPreferences(reason) => crate::DocumentDeliveryMessage::ExportPreferences { detail: reason.preset_message(localization) }.message(localization),
            Self::Color(crate::ColorFeatureError::Diagnostic(detail)) | Self::Profile(crate::ColorFeatureError::Diagnostic(detail)) | Self::Preset(crate::ColorFeatureError::Diagnostic(detail)) => detail.clone(),
            Self::Color(reason) => reason.message(localization),
            Self::Profile(reason) => reason.profile_message(localization),
            Self::Preset(reason) => reason.preset_message(localization),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentHostError {
    NewWindowUnavailable, DrawingTabsUnavailable, ChooseDeviceFile, ChooseFilename, ProjectWriterFailed, NoDrawingToOpen, LookupImportFailed, CanvasStopped,
}
impl DocumentHostError {
    pub fn message(self, localization: &Localizer) -> String {
        localization.text(match self {
            Self::NewWindowUnavailable => MessageId::DOCUMENTS_ERROR_NEW_WINDOW_UNAVAILABLE,
            Self::DrawingTabsUnavailable => MessageId::DOCUMENTS_ERROR_TABS_UNAVAILABLE,
            Self::ChooseDeviceFile => MessageId::DOCUMENTS_ERROR_DEVICE_FILE,
            Self::ChooseFilename => MessageId::DOCUMENTS_ERROR_FILENAME,
            Self::ProjectWriterFailed => MessageId::DOCUMENTS_ERROR_PROJECT_WRITER,
            Self::NoDrawingToOpen => MessageId::DOCUMENTS_ERROR_NO_DRAWING,
            Self::LookupImportFailed => MessageId::RESOURCES_LOOKUP_FAILED,
            Self::CanvasStopped => MessageId::COMMON_CANVAS_STOPPED,
        }).to_string()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentLocation {
    /// Opaque host handle/URI. Never serialized into the project itself.
    pub uri: String,
    pub name: String,
}
impl DocumentLocation {
    pub fn local_path(&self) -> Option<std::path::PathBuf> {
        let uri = self.uri.as_str();
        let local = uri.starts_with("file://") || uri.starts_with("\\\\") || std::path::Path::new(uri).is_absolute()
            || uri.split_once(':').is_some_and(|(s, _)| s.len() == 1 && s.as_bytes()[0].is_ascii_alphabetic());
        local.then(|| std::path::PathBuf::from(uri.strip_prefix("file://").unwrap_or(uri)))
    }
    pub(super) fn validate(&self) -> Result<(), FileFailure> {
        if self.uri.is_empty()
            || self.uri.len() > 16_384
            || self.uri.contains('\0')
            || self.name.is_empty()
            || self.name.len() > 1024
            || self.name.chars().any(char::is_control)
        {
            Err(FileFailure::InvalidLocation)
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct DocumentFileState {
    pub epoch: u64,
    #[serde(skip)]
    pub drawing: u64,
    pub revision: u64,
    pub location: Option<DocumentLocation>,
    #[serde(default)]
    pub origin: DocumentOrigin,
    pub export_uri: Option<String>,
    pub unsaved_name: Option<String>,
    pub modified: bool,
    pub recovered: bool,
    pub busy: bool,
    pub close_ready: bool,
    #[serde(skip)]
    pub status: crate::SaveStatus,
    #[serde(skip)]
    untitled: std::sync::Arc<str>,
}
impl Default for DocumentFileState {
    fn default() -> Self { Self::localized(&Localizer::shared(UiLanguage::English)) }
}
impl DocumentFileState {
    pub fn localized(localization: &Localizer) -> Self {
        static NEXT_DRAWING: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self { epoch: 0, drawing: NEXT_DRAWING.fetch_add(1, std::sync::atomic::Ordering::Relaxed), revision: 0, location: None, origin: DocumentOrigin::External, export_uri: None, unsaved_name: None, modified: false, recovered: false,
            busy: false, close_ready: false, status: crate::SaveStatus::CleanNew, untitled: localization.text(MessageId::DOCUMENTS_UNTITLED) }
    }
    pub fn set_localization(&mut self, localization: &Localizer) {
        self.untitled = localization.text(MessageId::DOCUMENTS_UNTITLED);
    }

    pub fn title(&self) -> &str { self.name().unwrap_or(&self.untitled) }

    pub fn name(&self) -> Option<&str> {
        document_name(Some(&self.origin), self.location.as_ref(), self.unsaved_name.as_deref())
    }
}

pub fn document_name<'a>(
    origin: Option<&'a DocumentOrigin>,
    location: Option<&'a DocumentLocation>,
    unsaved_name: Option<&'a str>,
) -> Option<&'a str> {
    match origin {
        Some(DocumentOrigin::Gallery { entry, .. }) => Some(crate::gallery::capy_file_stem(entry.file_name())),
        _ => location.map(|location| location.name.as_str()).or(unsaved_name),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentColorOperation { Assign, Convert, Depth }

#[derive(Clone, Debug, Serialize)]
pub struct LookupTarget {
    pub document: PortableId,
    pub activation: u64,
    pub layer: u64,
    pub epoch: u64,
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial_serial: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportRepeat<P = ExportProfile> {
    pub recipe: ExportRecipe<P>,
    pub location: DocumentLocation,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::lenient::or_default"
    )]
    pub psd_report: Option<layer_psd::ExportReport>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DocumentRequest {
    ImportLookup {target: LookupTarget},
    ChangeColor { operation: DocumentColorOperation },
    ColorHistory { redo: bool },
    Place,
    Paste { mode: PasteMode },
    /// Copy selected layers, pixels, images or the focused mask. `merged` copies
    /// the visible image; `pixels` copies the active layer's source pixels.
    /// `cut` erases the copied content after successful clipboard publication.
    Copy { merged: bool, cut: bool, pixels: bool },
    Properties,
    RepairSourceProfile { layer: u64 },
    RasterizeSource { layer: u64 },
    New,
    Open,
    Save {
        location: Option<DocumentLocation>,
        name: String,
        #[serde(default)]
        save_as: bool,
    },
    Export {
        name: String,
        owner: u64,
        epoch: u64,
        repeat: Option<ExportRepeat>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        initial_format: Option<ExportFormat>,
    },
    ConfirmClose {
        title: String,
    },
}
impl DocumentRequest {
    pub fn title(&self, localization: &Localizer) -> std::sync::Arc<str> {
        let id = match self {
            Self::ImportLookup {..} => MessageId::RESOURCES_LOOKUP_IMPORT,
            Self::ChangeColor { operation: DocumentColorOperation::Assign } => MessageId::DOCUMENTS_ASSIGN_PROFILE,
            Self::ChangeColor { operation: DocumentColorOperation::Convert } => MessageId::DOCUMENTS_CONVERT_COLOR,
            Self::ChangeColor { operation: DocumentColorOperation::Depth } => MessageId::DOCUMENTS_CHANGE_DEPTH,
            Self::ColorHistory { redo: false } => MessageId::DOCUMENTS_UNDO_COLOR,
            Self::ColorHistory { redo: true } => MessageId::DOCUMENTS_REDO_COLOR,
            Self::Place => MessageId::DOCUMENTS_PLACE,
            Self::Paste { mode: PasteMode::Paste } => MessageId::COMMAND_PASTE_IMAGE,
            Self::Paste { mode: PasteMode::InPlace } => MessageId::COMMAND_PASTE_IN_PLACE,
            Self::Paste { mode: PasteMode::AtView } => MessageId::COMMAND_PASTE_AT_VIEW,
            Self::Paste { mode: PasteMode::AtCursor } => MessageId::COMMAND_PASTE_AT_CURSOR,
            Self::Paste { mode: PasteMode::NewImage } => MessageId::COMMAND_PASTE_AS_NEW_IMAGE,
            Self::Paste { mode: PasteMode::Into } => MessageId::COMMAND_PASTE_INTO,
            Self::Copy { cut: true, .. } => MessageId::COMMAND_CUT,
            Self::Copy { merged: true, .. } => MessageId::COMMAND_COPY_MERGED,
            Self::Copy { pixels: true, .. } => MessageId::COMMAND_COPY_PIXELS,
            Self::Copy { .. } => MessageId::COMMAND_COPY,
            Self::Properties => MessageId::DOCUMENTS_PROPERTIES,
            Self::RepairSourceProfile { .. } => MessageId::DOCUMENTS_REPAIR_SOURCE,
            Self::RasterizeSource { .. } => MessageId::DOCUMENTS_RASTERIZE_SOURCE,
            Self::New => MessageId::DOCUMENTS_NEW,
            Self::Open => MessageId::DOCUMENTS_OPEN,
            Self::Save { .. } => MessageId::DOCUMENTS_SAVE,
            Self::Export { .. } => MessageId::DOCUMENTS_EXPORT,
            Self::ConfirmClose { title } => return title.as_str().into(),
        };
        localization.text(id)
    }
    pub fn progress_title(&self, localization: &Localizer) -> std::sync::Arc<str> {
        match self {
            Self::Open => localization.text(MessageId::COMMON_OPENING_FILES),
            Self::Export { .. } => localization.text(MessageId::COLOR_FEATURES_EXPORT_EXPORTING),
            _ => self.title(localization),
        }
    }
    pub fn accept_label(&self, localization: &Localizer) -> std::sync::Arc<str> {
        localization.text(match self {
            Self::ChangeColor { .. } | Self::ColorHistory { .. } | Self::RepairSourceProfile { .. } => MessageId::COMMON_APPLY,
            Self::Place | Self::ImportLookup {..} => MessageId::DOCUMENTS_IMPORT_ACCEPT,
            Self::Paste { .. } => MessageId::COMMAND_PASTE_IMAGE,
            Self::Copy { .. } => MessageId::COMMAND_COPY,
            Self::Properties => MessageId::COMMON_DONE,
            Self::RasterizeSource { .. } => MessageId::DOCUMENTS_RASTERIZE,
            Self::New => MessageId::DOCUMENTS_CREATE,
            Self::Open => MessageId::DOCUMENTS_OPEN_ACCEPT,
            Self::Export { .. } => MessageId::DOCUMENTS_EXPORT_ACCEPT,
            _ => MessageId::COMMON_SAVE,
        })
    }
    pub fn filter(&self, localization: &Localizer) -> (std::sync::Arc<str>, &'static str) {
        match self {
            Self::Export { .. } => (localization.text(MessageId::DOCUMENTS_PNG), "png"),
            Self::ImportLookup {..} => (localization.text(MessageId::RESOURCES_LOOKUP_FILES), "cube"),
            _ => (localization.text(MessageId::DOCUMENTS_CAPY), "capy"),
        }
    }
    pub fn file_types(&self, localization: &Localizer) -> (std::sync::Arc<str>, Vec<&'static str>) {
        match self {
            Self::Open => (localization.text(MessageId::DOCUMENTS_OPEN_PHOTOS_FILTER),
                ["capy", "psd", "psb", "clip", "procreate", "svg", "svgz"].into_iter().chain(layer_color::photo::extensions()).collect()),
            Self::Place => (localization.text(MessageId::DOCUMENTS_DELIVERY_IMAGES),
                layer_color::photo::extensions().chain(["psd", "psb", "clip", "procreate", "svg", "svgz"]).collect()),
            _ => {
                let (name, extension) = self.filter(localization);
                (name, vec![extension])
            }
        }
    }
    pub fn chooser_folder(&self) -> Option<ChooserFolder> {
        match self {
            Self::Open | Self::Place => Some(ChooserFolder::Artwork),
            Self::ImportLookup { .. } => Some(ChooserFolder::Lookup),
            Self::Save { .. } => Some(ChooserFolder::Save),
            Self::Export { .. } => Some(ChooserFolder::Export),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChooserFolder {
    Artwork,
    Profiles,
    Lookup,
    Save,
    Export,
}
impl ChooserFolder {
    pub fn starts_in_downloads(self) -> bool { self == Self::Lookup }
    pub fn key(self) -> &'static str {
        match self {
            Self::Artwork => "artwork",
            Self::Profiles => "profiles",
            Self::Lookup => "lookup",
            Self::Save => "save",
            Self::Export => "export",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseDecision {
    Save,
    Discard,
    Cancel,
}

pub fn pending_close_confirm(requests: &[HostRequest]) -> Option<(u32, &str)> {
    requests.iter().find_map(|req| match &req.kind {
        HostRequestKind::Document {
            request: DocumentRequest::ConfirmClose { title },
        } => Some((req.id, title.as_str())),
        _ => None,
    })
}

pub const DEFAULT_DOCUMENT_EXTENT: [u32; 2] = [2048, 1536];
pub const MAX_NEW_DOCUMENT_DIMENSION: u32 = 8192;

#[derive(Clone, Debug, Serialize)]
pub struct NewDocumentSpec {
    pub dialog: crate::DialogIntent,
    pub cancel: std::sync::Arc<str>,
    pub discard: std::sync::Arc<str>,
    pub unsaved_description: std::sync::Arc<str>,
}
pub fn new_document_spec(localization: &Localizer) -> NewDocumentSpec {
    NewDocumentSpec {
        dialog: crate::DialogIntent::alert(),
        cancel: localization.text(MessageId::COMMON_CANCEL),
        discard: localization.text(MessageId::DOCUMENTS_DISCARD),
        unsaved_description: localization.text(MessageId::DOCUMENTS_UNSAVED_DESCRIPTION),
    }
}

/// Shared new-document constraints; creation is a host operation so native
/// windows and future tabbed/mobile hosts can use different presentation.
pub fn new_drawing(width: u32, height: u32, localization: &Localizer) -> Result<Document, String> {
    NewDocumentOptions {
        extent: [width, height],
        ..Default::default()
    }
    .project(localization)
}

#[derive(Clone)]
pub struct DocumentExport {
    pub capture: ArtworkCapture,
}
impl DocumentExport {
    pub fn composition(&self) -> &layer_core::Composition { self.capture.artwork.compositions.get(self.capture.artwork.root).expect("captured composition") }
    pub fn output(&self) -> &layer_core::Output { self.capture.artwork.outputs.get(self.capture.artwork.default_output).expect("captured output") }
    pub fn metadata(&self) -> &layer_core::PhotoMetadata { &self.capture.artwork.metadata }
}

enum DocumentRequestCopy {
    Filename(&'static str),
    Close(Option<String>),
}

pub(super) const EXACT_JSON_INTEGER: u64 = (1 << 53) - 1;

fn rasters_content<'a>(rasters: impl Iterator<Item = (PortableId, &'a layer_core::raster::RasterRevision)>) -> Option<u64> {
    let mut rasters: Vec<_> = rasters.map(|(id, raster)| Some((id, raster.content_fingerprint()?))).collect::<Option<_>>()?;
    rasters.sort_unstable();
    let hash = rasters.iter().flat_map(|(id, content)| id.bytes().into_iter().chain(content.to_le_bytes()))
        .fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3));
    Some((hash & EXACT_JSON_INTEGER).max(1))
}

#[derive(Clone, Default)]
enum SavedState {
    #[default]
    Legacy,
    Unknown,
    Content(u64),
    Roots(Vec<(PortableId, layer_core::raster::RasterRevision)>),
}

#[derive(Clone, Default)]
pub(crate) struct SavedRasters {
    state: SavedState,
    checked: Option<(u64, bool)>,
}
impl SavedRasters {
    pub(crate) fn content_of(artwork: &layer_core::authored::Artwork) -> Option<u64> {
        rasters_content(artwork.paint.iter().map(|(_, id, source)| (id, &source.raster)))
    }
    pub(crate) fn of(artwork: &layer_core::authored::Artwork) -> Self {
        let state = match Self::content_of(artwork) {
            Some(content) => SavedState::Content(content),
            None => SavedState::Roots(artwork.paint.iter().map(|(_, id, source)| (id, source.raster.clone())).collect()),
        };
        Self { state, checked: None }
    }
    pub(crate) fn restored(persisted: Option<u64>, document: &Document, saved_checkpoint: u64, checkpoint: u64) -> Self {
        match persisted {
            None if checkpoint == saved_checkpoint => Self::of(&document.artwork),
            None | Some(0) => Self { state: SavedState::Unknown, ..Default::default() },
            Some(content) => Self { state: SavedState::Content(content), ..Default::default() },
        }
    }
    pub(crate) fn persisted(&self) -> Option<u64> {
        match &self.state {
            SavedState::Legacy => None,
            SavedState::Unknown => Some(0),
            SavedState::Content(content) => Some(*content),
            SavedState::Roots(roots) => Some(rasters_content(roots.iter().map(|(id, raster)| (*id, raster))).unwrap_or(0)),
        }
    }
    fn settle(&mut self) {
        let SavedState::Roots(roots) = &self.state else { return };
        if let Some(content) = rasters_content(roots.iter().map(|(id, raster)| (*id, raster))) {
            self.state = SavedState::Content(content);
            self.checked = None;
        }
    }
    pub(crate) fn changed(&mut self, document: &Document) -> bool {
        self.settle();
        if let Some((revision, changed)) = self.checked && revision == document.revision { return changed; }
        let paint = || document.artwork.paint.iter();
        let (changed, cacheable) = match &self.state {
            SavedState::Legacy => (false, true),
            SavedState::Unknown => (true, true),
            SavedState::Roots(roots) => (!paint().map(|(_, id, source)| (id, source.raster.identity())).eq(roots.iter().map(|(id, raster)| (*id, raster.identity()))), true),
            SavedState::Content(content) => match Self::content_of(&document.artwork) {
                Some(current) => (current != *content, true),
                None => (true, false),
            },
        };
        if cacheable { self.checked = Some((document.revision, changed)); }
        changed
    }
}

struct FileBoundary {
    id: u32,
    request: DocumentRequest,
    capture: layer_engine::WetCapture,
}

#[derive(Default, PartialEq)]
pub(super) enum Closing {
    #[default]
    No,
    Waits,
    Asked(crate::EditorStamp),
    Ready(crate::EditorStamp),
}

#[derive(Default)]
pub(super) struct DocumentFiles {
    pub(super) startup: bool,
    pub(super) saving: super::saving::Saving,
    pub(super) recovered: bool,
    boundary: Option<FileBoundary>,
    pinned: Option<(u32, ArtworkCapture)>,
    pub(super) pending_modified_change: bool,
    pub(super) pending: Option<u32>,
    closing: Closing,
    pending_copy: Option<DocumentRequestCopy>,
    pub(super) cut: Option<clipboard::PendingCut>,
    pub(super) paste_center: Option<[f64; 2]>,
    host_error_copy: Option<DocumentHostErrorCopy>,
    pub(super) last_export: Option<ExportRepeat>,
    pending_export: Option<(u64, u64, ExportRepeat)>,
    export_dialog: Option<(u32, ExportDialogState)>,
    properties: Option<(u32, crate::InspectedDocumentInfo)>,
    import_prompt: Option<crate::import_prompt::ImportPrompt>,
    source_dialog: Option<crate::source_dialog::SourceDialog>,
    color_dialog: Option<crate::color_change_dialog::ColorChangeDialog>,
    pub(super) saved_composite: Option<layer_psd::SavedComposite>,
    pub(super) psd_source_name: Option<String>,
    pub(super) import_report: crate::import_report::ImportReportState,
}
impl DocumentFiles {
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some() || self.saving.is_saving()
    }

    pub(super) fn session_state(&self,file:&DocumentFileState,camera:super::session_recovery::SessionCamera,[guides_hidden,guides_unsnapped]:[bool;2],active_guide:Option<super::session_recovery::SavedGuideChoice>)->super::session_recovery::SessionDocumentState {
        let Self {startup:_,saving,recovered,boundary:_,pinned:_,last_export,pending_export:_,export_dialog:_,properties:_,import_prompt:_,source_dialog:_,color_dialog:_,saved_composite:_,psd_source_name:_,import_report:_,pending_modified_change:_,pending:_,closing:_,pending_copy:_,cut:_,paste_center:_,host_error_copy:_}=self;
        let DocumentFileState {epoch:_,drawing:_,revision:_,location:_,origin:_,export_uri:_,unsaved_name,modified:_,recovered:_,busy:_,close_ready:_,status:_,untitled:_}=file;
        super::session_recovery::SessionDocumentState {camera,location:saving.location(),unsaved_name:unsaved_name.clone(),saved_checkpoint:saving.saved_checkpoint(),
            unpublished:saving.unpublished(),recovered:*recovered,destination:saving.fingerprint().cloned(),doubt:saving.saved_doubt(),last_export:last_export.as_ref().map(super::session_recovery::detach_export),
            saved_rasters:saving.saved_rasters_persisted(),gallery:saving.gallery_for_save(),
            pending_import:false,
            pending_import_source:None,
            pending_import_mark_seen:false,
            guides_hidden,guides_unsnapped,active_guide}
    }
}

pub(crate) fn opened_working_state(document: &Document) -> layer_core::WorkingState {
    let scene = document.scene();
    let occurrence = scene.order().iter().copied()
        .find(|handle| scene.visible(*handle) && matches!(scene.source_target(*handle), Some(SourceTarget::Paint(_))))
        .or_else(|| scene.order().iter().copied().find(|handle| matches!(scene.source_target(*handle), Some(SourceTarget::Paint(_)))))
        .or_else(|| scene.order().first().copied());
    let target = occurrence.and_then(|handle| scene.source_target(handle));
    layer_core::WorkingState {
        occurrence,
        target,
        layer_selection: occurrence.into_iter().collect(),
        layer_anchor: occurrence,
        ..layer_core::WorkingState::default()
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn retire_host_request(&mut self, id: u32) -> Result<(), String> {
        let index = self.state.requests.iter().position(|request| request.id == id).ok_or("Unknown host request")?;
        if matches!(self.state.requests[index].kind, HostRequestKind::Document { .. }) {
            return Err("Complete document requests through the document service".into());
        }
        self.state.requests.remove(index);
        Ok(())
    }
    pub fn set_host_error(&mut self, error: Option<String>) {
        self.files.host_error_copy=None;
        if let Some(message)=error.as_deref().and_then(super::refusal_message) {
            self.state.host_error=None;self.raise_message_notice(message);
        }else {self.state.host_error=error;}
    }
    pub fn set_host_error_copy(&mut self, reason: Option<DocumentHostErrorCopy>) {
        self.set_host_error(reason.as_ref().map(|reason| reason.message(self.localization())));
        self.files.host_error_copy=reason;
    }
    pub fn complete_document_request_failed(&mut self, id: u32, reason: DocumentHostErrorCopy) -> Result<UiChange, String> {
        let change=self.complete_document_request(id, Err(reason.message(self.localization())))?;
        self.files.host_error_copy=Some(reason);
        Ok(change)
    }
    pub(super) fn refresh_document_file_localization(&mut self) {
        if let Some(reason)=&self.files.host_error_copy { self.state.host_error=Some(reason.message(self.localization())); }
        self.state.document_file.set_localization(&self.state.localization);
        let Some(id) = self.files.pending else { return; };
        let Some(copy) = &self.files.pending_copy else { return; };
        let text = match copy {
            DocumentRequestCopy::Filename(extension) => {
                format!("{}.{}", self.state.localization.text(MessageId::DOCUMENTS_UNTITLED), extension)
            }
            DocumentRequestCopy::Close(name) => {
                let mut args = FluentArgs::new();
                let untitled = self.state.localization.text(MessageId::DOCUMENTS_UNTITLED);
                args.set("name", name.as_deref().unwrap_or(&untitled));
                self.state.localization.format(MessageId::DOCUMENTS_CLOSE_CONFIRM, &args)
            }
        };
        if let Some(request) = self.state.requests.iter_mut().find(|request| request.id == id) {
            match &mut request.kind {
                HostRequestKind::Document { request: DocumentRequest::Save { name, .. } | DocumentRequest::Export { name, .. } } => *name = text,
                HostRequestKind::Document { request: DocumentRequest::ConfirmClose { title } } => *title = text,
                _ => {},
            }
        }
    }

    pub(super) fn numbered_document_name(&self, id: MessageId, number: u64) -> String {
        let mut args = FluentArgs::new();
        args.set("number", number);
        self.localization().format(id, &args)
    }
    pub fn from_project(
        renderer: R,
        document: Document,
        source: crate::BeginSource,
        viewport: [u32; 2],
        platform: Platform,
    ) -> Result<Self, String> {
        Self::from_project_localized(renderer, document, source, viewport, platform, Localizer::shared(UiLanguage::English))
    }

    pub fn from_project_localized(
        renderer: R,
        document: Document,
        source: crate::BeginSource,
        viewport: [u32; 2],
        platform: Platform,
        localization: std::sync::Arc<Localizer>,
    ) -> Result<Self, String> {
        Self::from_project_localized_boxed(renderer, document, source, false, viewport, platform, localization)
            .map(|session| *session)
    }

    pub fn from_project_localized_boxed(
        renderer: R,
        mut document: Document,
        source: crate::BeginSource,
        gallery: bool,
        viewport: [u32; 2],
        platform: Platform,
        localization: std::sync::Arc<Localizer>,
    ) -> Result<Box<Self>, String> {
        if let crate::BeginSource::Bound { place, .. } | crate::BeginSource::BoundDoubt { place } = &source
            && let Some(loc) = place.location()
        {
            loc.validate().map_err(|error| error.message(&localization))?;
        }
        if document.working.occurrence.is_none() && document.working.target.is_none() && document.working.generation == 0 {
            let opened = opened_working_state(&document);
            document.working.occurrence = opened.occurrence;
            document.working.target = opened.target;
            document.working.layer_selection = opened.layer_selection;
            document.working.layer_anchor = opened.layer_anchor;
        }
        let mut session = Self::new_localized_boxed(renderer, document, viewport, platform, localization)?;
        let work = session.saving_work();
        session.files.saving = super::saving::Saving::begin(&work, source, gallery);
        session.refresh_file_state();
        session.refresh_document();
        session.refresh_commands();
        Ok(session)
    }

    pub fn name_new_drawing(&mut self, name: &str) {
        let name = name.trim();
        if self.files.saving.has_file() || name.is_empty() { return; }
        self.state.document_file.unsaved_name = Some(name.into());
        self.refresh_document();
    }

    fn is_active_save(&self, id: u32) -> bool { self.files.saving.active_save_for(id).is_some() }
    fn active_save_for(&self, id: u32) -> Result<(crate::SaveKey, Option<CaptureCheckpoint>), String> {
        self.files.saving.active_save_for(id).ok_or_else(|| FileFailure::InvalidSaveRequest.message(self.localization()))
    }
    pub fn document_busy(&self) -> bool { self.files.busy() }
    pub fn has_pending_document_request(&self) -> bool { self.files.pending.is_some() }
    pub fn has_pending_non_save_document_request(&self) -> bool { self.files.pending.is_some_and(|id| !self.is_active_save(id)) }
    pub fn has_pending_new_request(&self) -> bool { self.files.pending.is_some_and(|id| matches!(self.document_request(id), Ok(DocumentRequest::New))) }
    pub fn is_closing_document(&self) -> bool { self.files.closing != Closing::No }
    pub fn ready_to_close(&self) -> Option<&crate::EditorStamp> {
        if let Closing::Ready(stamp) = &self.files.closing { Some(stamp) } else { None }
    }
    pub(super) fn set_closing(&mut self, closing: Closing) {
        self.state.document_file.close_ready = matches!(closing, Closing::Ready(_));
        self.files.closing = closing;
    }
    fn stop_waiting_to_close(&mut self) { if self.files.closing == Closing::Waits { self.set_closing(Closing::No); } }

    pub fn save_status(&self) -> crate::SaveStatus {
        self.state.document_file.status
    }

    pub fn active_save_key(&self) -> Option<crate::SaveKey> {
        self.files.saving.active_save_key()
    }
    pub fn active_save_purpose(&self) -> Option<crate::SavePurpose> { self.files.saving.active_save_purpose() }

    pub fn is_startup_drawing(&self) -> bool {
        self.files.startup
            && self.state.document_file.status == crate::SaveStatus::CleanNew
            && !self.engine.can_undo()
            && !self.engine.can_redo()
    }
    pub fn editor_stamp(&self) -> crate::EditorStamp {
        let (undo, redo) = self.engine.history_checkpoints();
        crate::EditorStamp {
            editor: self.engine.document().owner,
            checkpoint: self.engine.checkpoint(),
            paint: SavedRasters::content_of(&self.engine.document().artwork),
            undo,
            redo,
        }
    }

    pub fn leave(&mut self, proof: crate::LeaveProof) -> Result<(), String> {
        let now = self.editor_stamp();
        let unsettled = self.unsettled();
        let work = super::saving::Work { checkpoint: self.engine.checkpoint(), document: self.engine.document(), unsettled };
        self.files.saving.leave(&work, &now, proof)
    }

    pub fn saved_for_away(&mut self) -> Option<DestinationFingerprint> {
        self.refresh_file_state();
        if self.files.pending.is_some() {
            return None;
        }
        let now = self.editor_stamp();
        let unsettled = self.unsettled();
        let work = super::saving::Work { checkpoint: self.engine.checkpoint(), document: self.engine.document(), unsettled };
        self.files.saving.can_put_away(&work, &now).cloned()
    }

    fn unsettled(&self) -> bool {
        self.input_pending
            || self.engine.has_stroke_outside_history()
            || !self.deferred_edits.is_empty()
            || self.has_changed_drawing_preview()
    }

    pub(super) fn saving_work(&self) -> super::saving::Work<'_> {
        super::saving::Work {
            checkpoint: self.engine.checkpoint(),
            document: self.engine.document(),
            unsettled: self.unsettled(),
        }
    }

    pub(super) fn finish_file_state(&mut self) -> UiChange {
        self.refresh_file_state();
        self.refresh_document();
        self.refresh_commands();
        self.changed(regions::DOCUMENT | regions::COMMANDS | regions::HOST, false)
    }

    pub fn live_save_status(&mut self) -> crate::SaveStatus {
        let unsettled = self.unsettled();
        let work = super::saving::Work {
            checkpoint: self.engine.checkpoint(),
            document: self.engine.document(),
            unsettled,
        };
        self.files.saving.status(&work)
    }

    pub(super) fn refresh_file_state(&mut self) {
        let status = self.live_save_status();
        self.state.document_file.revision = self.engine.document().revision;
        self.state.document_file.status = status;
        self.state.document_file.modified = status.unsaved();
        self.state.document_file.busy = self.files.pending.is_some();
        self.state.document_file.location = self.files.saving.location();
        self.state.document_file.origin = self.files.saving.origin();
        self.state.document_file.recovered = self.files.recovered;
        if self.files.saving.has_file() {
            self.state.document_file.unsaved_name = None;
        }
        if let Some(tab) = self.state.tabs.iter_mut().find(|tab| tab.active) {
            tab.modified = self.state.document_file.modified;
        }
    }
    pub(super) fn refresh_file_modified(&mut self) -> bool {
        let before = self.state.document_file.modified;
        self.refresh_file_state();
        self.state.document_file.modified != before
    }
    fn has_changed_drawing_preview(&self) -> bool {
        let doc = self.engine.document();
        self.vector_moves.color_scrub.as_ref().is_some_and(|s| s.has_changes(doc))
            || self.vector_moves.width_scrub.as_ref().is_some_and(|s| s.has_changes(doc))
            || self.has_changed_ruler_preview()
    }
    pub(super) fn refresh_flowing_wet(&mut self) -> Result<(), String> {
        let held = self.state.document_file.close_ready || self.files.pending.is_some() || !self.deferred_edits.is_empty()
            || self.region_tools.busy() || self.content_bounds.busy() || self.conversion_busy() || self.auto_levels.is_some() || self.targeted_curve_busy();
        self.engine.hold_wet_refreshes(held);
        if !held && !self.rendering_suspended && self.canvas_idle() && self.deferred_edits.is_empty() {
            self.engine.refresh_flowing_wet(std::time::Duration::from_millis(crate::CHECKPOINT_INTERVAL_MS)).map_err(error)?;
        }
        Ok(())
    }
    pub(super) fn poll_file_boundary(&mut self) -> u32 {
        let Some(result) = self.files.boundary.as_ref().and_then(|boundary| self.engine.take_wet_capture(boundary.capture)) else { return 0 };
        let boundary = self.files.boundary.take().unwrap();
        match result {
            Ok(Some(capture)) => {
                self.files.pinned = Some((boundary.id, capture));
                self.queue_host_request(boundary.id, HostRequestKind::Document { request: boundary.request });
                self.refresh_file_state();
                self.refresh_commands();
            }
            failed => {
                if matches!(boundary.request, DocumentRequest::Save { .. })
                    && let Some((key, _)) = self.files.saving.active_save_for(boundary.id)
                {
                    let _ = self.finish_save_answer(key, boundary.id, None, crate::FileOutcome::Untouched, true, None);
                } else {
                    if self.files.pending == Some(boundary.id) {
                        self.files.pending = None;
                        self.files.pending_copy = None;
                    }
                    self.stop_waiting_to_close();
                    self.refresh_file_state();
                    self.refresh_commands();
                }
                match failed {
                    Err(cause) => self.report_wet_capture_failure(cause),
                    Ok(_) => self.set_host_error(Some(FileFailure::SaveNotCaptured.message(self.localization()))),
                }
            }
        }
        regions::DOCUMENT | regions::COMMANDS | regions::HOST
    }
    pub(super) fn file_boundary_pending(&self) -> bool {
        self.files.boundary.is_some()
    }

    pub fn request_file_drop(&mut self, intent: ImportIntent) -> Result<(u32, UiChange), String> {
        if let Some(reason) = self.command_disabled_reason(intent.command()) { return Err(reason); }
        let id = self.reserve_request_id()?;
        self.dispatch(UiAction::FileDrop { id, intent }).map(|change| (id, change))
    }
    pub(super) fn request_document(&mut self, request: DocumentRequest) -> Result<(), String> {
        let id = self.reserve_request_id()?;
        self.request_document_with_id(id, request)
    }
    pub(super) fn request_document_with_id(&mut self, id: u32, request: DocumentRequest) -> Result<(), String> {
        if !matches!(request, DocumentRequest::ImportLookup { .. }) {
            let _ = self.discard_trial_internal();
            self.settle_pending_text_edit()?;
        }
        if matches!(request, DocumentRequest::Save { .. } | DocumentRequest::Export { .. }) {
            self.require_raster_snapshot()?;
        } else if matches!(request, DocumentRequest::ConfirmClose { .. }) {
            self.require_document_snapshot_idle()?;
        } else {
            self.require_document_idle()?;
        }
        let busy = if matches!(request, DocumentRequest::Save { .. } | DocumentRequest::Export { .. }) {
            self.files.busy()
        } else {
            self.files.pending.is_some()
        };
        if busy {
            return Err(FileFailure::Busy.message(self.localization()));
        }
        let save_reservation = if let DocumentRequest::Save { location, save_as, .. } = &request {
            let (purpose, target) = if self.state.document_file.origin.is_gallery() {
                if *save_as {
                    (crate::SavePurpose::Copy, None)
                } else {
                    let place = self.state.document_file.origin.gallery_ref().map(|reference| crate::Place::Gallery {
                        reference,
                        path: self.state.document_file.location.clone(),
                    });
                    (crate::SavePurpose::Plain, place)
                }
            } else if *save_as && self.files.saving.has_file() {
                (crate::SavePurpose::SaveAs, None)
            } else {
                (crate::SavePurpose::Plain, location.clone().map(crate::Place::Outside))
            };
            self.refresh_file_state();
            if purpose == crate::SavePurpose::Plain && self.state.document_file.status == crate::SaveStatus::CleanSaved {
                return Ok(());
            }
            Some((purpose, target))
        } else {
            None
        };
        let capture = if !self.rendering_suspended && matches!(request, DocumentRequest::Save { .. } | DocumentRequest::Export { .. }) {
            self.engine.request_wet_capture(None, Some(self.state.document_file.epoch)).map_err(error)?
        } else { None };
        if let Some((purpose, target)) = save_reservation {
            let key = self.files.saving.alloc_key(self.engine.document().owner, self.state.document_file.epoch);
            self.files.saving.reserve_request(key, id, purpose, target)?;
        }
        let pending_copy = if self.state.document_file.name().is_none() {
            match &request {
                DocumentRequest::Save { .. } => Some(DocumentRequestCopy::Filename("capy")),
                DocumentRequest::Export { repeat: None, initial_format: None, .. } => Some(DocumentRequestCopy::Filename("png")),
                _ => None,
            }
        } else { None };
        match capture {
            Some(capture) => self.files.boundary = Some(FileBoundary { id, request, capture }),
            None => self.queue_host_request(id, HostRequestKind::Document { request }),
        }
        self.files.pending_copy = pending_copy;
        self.set_host_error(None);
        self.files.pending = Some(id);
        self.refresh_file_state();
        Ok(())
    }

    pub fn document_request(&self, id: u32) -> Result<&DocumentRequest, String> {
        if self.files.pending != Some(id) && !self.is_active_save(id) {
            return Err(FileFailure::UnknownRequest.message(self.localization()));
        }
        self.state
            .requests
            .iter()
            .find_map(|r| match &r.kind {
                HostRequestKind::Document { request } if r.id == id => Some(request),
                _ => None,
            })
            .ok_or_else(|| FileFailure::UnknownRequest.message(self.localization()))
    }

    /// A cancelled application termination can keep an already approved window.
    pub fn reset_document_close(&mut self) -> UiChange {
        self.finish_closing_capture();
        self.set_closing(Closing::No);
        self.refresh_commands();
        self.changed(regions::DOCUMENT | regions::COMMANDS, false)
    }
    pub(super) fn request_save(&mut self, save_as: bool) -> Result<(), String> {
        self.refresh_file_state();
        if !save_as && self.state.document_file.status == crate::SaveStatus::CleanSaved {
            return Ok(());
        }
        let location = (!save_as && !self.state.document_file.origin.is_gallery())
            .then(|| self.state.document_file.location.clone())
            .flatten();
        self.request_document(DocumentRequest::Save {
            location,
            name: self.document_filename("capy"),
            save_as,
        })
    }

    pub(super) fn document_filename(&self, extension: &str) -> String {
        let name = self.state.document_file.title();
        format!(
            "{}.{}",
            name.strip_suffix(".capy").unwrap_or(name),
            extension
        )
    }

    /// Capture committed artwork without private history or a save acknowledgement.
    pub fn capture_artwork(&self) -> Result<ArtworkCapture, String> {
        self.require_raster_snapshot()?;
        self.engine.capture_artwork(self.state.document_file.epoch).map_err(error)
    }

    pub fn document_snapshot(&self) -> Result<Document, String> {
        self.require_raster_snapshot()?;
        Ok(self.engine.document().clone())
    }

    /// Freeze the committed master and its rendering coordinates for an output
    /// worker. This never reserves or acknowledges a saved-project checkpoint.
    pub fn capture_project_export(&self, id: u32) -> Result<DocumentExport, String> {
        if !matches!(self.document_request(id)?, DocumentRequest::Export { owner, epoch, .. } if *owner == self.engine.document().owner && *epoch == self.state.document_file.epoch) {
            return Err(FileFailure::NotExportRequest.message(self.localization()));
        }
        let capture = match self.files.pinned.as_ref().filter(|(pinned, _)| *pinned == id) {
            Some((_, capture)) => capture.clone(),
            None => {
                self.require_settled_capture()?;
                self.engine.capture_artwork(self.state.document_file.epoch).map_err(error)?
            }
        };
        Ok(DocumentExport { capture })
    }

    pub fn begin_export_dialog_for(&mut self, id: u32, capabilities: crate::ExportDialogCapabilities, presets: &[u8]) -> Result<ExportDialogView, String> {
        let source = self.capture_project_export(id)?;
        let profiles = crate::ExportForm::new_localized(self.engine().document(),self.localization()).profiles;
        self.begin_export_dialog(id,ExportDialogContext::new(source,capabilities,profiles),ExportPresets::restore(presets))
    }
    pub fn begin_export_dialog(&mut self, id: u32, context: ExportDialogContext, library: ExportPresets) -> Result<ExportDialogView, String> {
        let initial_format = match self.document_request(id)? {
            DocumentRequest::Export { owner, epoch, initial_format, .. }
                if *owner == context.source.capture.checkpoint.owner
                    && *owner == self.engine.document().owner
                    && *epoch == self.state.document_file.epoch => *initial_format,
            _ => return Err(FileFailure::NotExportRequest.message(self.localization())),
        };
        let state = ExportDialogState::new_with_format(context, library, initial_format)
            .map_err(|error| error.message(self.localization()))?;
        let view = state.view(self.localization());
        self.files.export_dialog = Some((id, state));
        Ok(view)
    }
    fn export_dialog_state(&self,id:u32)->Result<&ExportDialogState,String> {
        self.document_request(id)?;
        self.files.export_dialog.as_ref().filter(|(request,_)|*request==id).map(|(_,state)|state)
            .ok_or_else(||FileFailure::NotExportRequest.message(self.localization()))
    }
    pub fn export_dialog_view(&self,id:u32)->Result<ExportDialogView,String> {Ok(self.export_dialog_state(id)?.view(self.localization()))}
    pub fn export_dialog_action(&mut self,id:u32,action:ExportDialogAction)->Result<ExportDialogView,String> {
        self.document_request(id)?;
        let localization=self.localization().clone();
        let state=self.files.export_dialog.as_mut().filter(|(request,_)|*request==id).map(|(_,state)|state)
            .ok_or_else(||FileFailure::NotExportRequest.message(&localization))?;
        state.apply(action).map_err(|error|error.message(&localization))?;Ok(state.view(&localization))
    }
    pub fn begin_psd_repeat_dialog(
        &mut self,
        id: u32,
        context: ExportDialogContext,
        library: ExportPresets,
        recipe: ExportRecipe,
        new_losses: Vec<layer_psd::ExportChangeItem>,
        repeat_location: Option<DocumentLocation>,
    ) -> Result<ExportDialogView, String> {
        if !matches!(self.document_request(id)?, DocumentRequest::Export { .. }) {
            return Err(FileFailure::NotExportRequest.message(self.localization()));
        }
        let state = ExportDialogState::new_psd_repeat(
            context,
            library,
            recipe,
            new_losses,
            repeat_location,
        )
        .map_err(|error| error.message(self.localization()))?;
        let view = state.view(self.localization());
        self.files.export_dialog = Some((id, state));
        Ok(view)
    }
    pub fn export_dialog_psd_report(&self, id: u32) -> Result<Option<layer_psd::ExportReport>, String> {
        Ok(self.export_dialog_state(id)?.psd_report().cloned())
    }
    pub fn export_dialog_psd_repeat_location(&self, id: u32) -> Result<Option<DocumentLocation>, String> {
        Ok(self.export_dialog_state(id)?.psd_repeat_location().cloned())
    }
    pub fn export_dialog_recipe(&self,id:u32)->Result<ExportRecipe,ColorFeatureError> {
        self.files.export_dialog.as_ref().filter(|(request,_)|*request==id).ok_or(ColorFeatureError::ExportCombination)?.1.recipe()
    }
    pub fn export_dialog_profile(&self,id:u32,index:usize)->Result<ExportProfile,String> {
        self.export_dialog_state(id)?.profile(index).cloned().ok_or_else(||ColorFeatureError::ProfileMissing.message(self.localization()))
    }
    pub fn export_dialog_profiles(&self,id:u32)->Result<Vec<ExportProfile>,String> {
        let state=self.export_dialog_state(id)?;
        Ok((0..).map_while(|index|state.profile(index).cloned()).collect())
    }
    pub fn export_dialog_print_profile(&self,id:u32)->Result<Option<(layer_core::color::ColorProfile,String,layer_core::color::RenderingIntent)>,String> {
        Ok(self.export_dialog_state(id)?.print_profile())
    }
    pub fn export_dialog(&self) -> Option<crate::ExportDialogPublished> {
        let (id, state) = self.files.export_dialog.as_ref().filter(|(_, state)| !state.confirmed())?;
        Some(crate::ExportDialogPublished { id: *id, view: state.view(self.localization()) })
    }
    pub fn show_document_properties(&mut self, id: u32, info: crate::InspectedDocumentInfo) -> Result<UiChange, String> {
        if !matches!(self.document_request(id)?, DocumentRequest::Properties) { return Err(FileFailure::UnknownRequest.message(self.localization())); }
        self.files.properties = Some((id, info));
        Ok(UiChange { revision: self.state.revision, regions: regions::HOST, ..Default::default() })
    }
    pub fn prompt_interpretation(&mut self, id: u32, source: &layer_core::color::source::SourceImage) -> Result<UiChange, String> {
        self.document_request(id)?;
        self.files.import_prompt = Some(crate::import_prompt::ImportPrompt::interpret(id, source, self.localization()));
        Ok(UiChange { revision: self.state.revision, regions: regions::HOST, ..Default::default() })
    }
    pub fn prompt_package(&mut self, id: u32, view: crate::PackageView) -> Result<UiChange, String> {
        self.document_request(id)?;
        self.files.import_prompt = Some(crate::import_prompt::ImportPrompt::Package { request: id, view, decision: None });
        Ok(UiChange { revision: self.state.revision, regions: regions::HOST, ..Default::default() })
    }
    pub fn prompt_choose_file(&mut self, id: u32, name: String) -> Result<UiChange, String> {
        let title = self.document_request(id)?.title(self.localization());
        self.files.import_prompt = Some(crate::import_prompt::ImportPrompt::ChooseFile { request: id, title, name, decision: None });
        Ok(UiChange { revision: self.state.revision, regions: regions::HOST, ..Default::default() })
    }
    pub fn begin_source_dialog(&mut self, id: u32, baked: bool, source: &layer_core::color::source::SourceInterpretation, description: Option<String>,
    ) -> Result<UiChange, String> {
        let rasterize = match self.document_request(id)? {
            DocumentRequest::RasterizeSource { .. } => true,
            DocumentRequest::RepairSourceProfile { .. } => false,
            _ => return Err(FileFailure::UnknownRequest.message(self.localization())),
        };
        let composition = self.engine.document().composition();
        let shape = (composition.color, composition.size);
        self.files.source_dialog = Some(crate::source_dialog::SourceDialog::new(id, rasterize, baked, shape, source, description, self.localization()));
        Ok(UiChange { revision: self.state.revision, regions: regions::HOST, ..Default::default() })
    }
    pub fn source_dialog_prepared(&mut self, id: u32, clipped: Option<bool>, error: Option<String>) -> Result<UiChange, String> {
        self.files.source_dialog.as_mut().filter(|dialog| dialog.request() == id).ok_or("No source dialog is open")?.prepared(clipped, error);
        Ok(UiChange { revision: self.state.revision, regions: regions::HOST, ..Default::default() })
    }
    pub fn source_dialog(&self) -> Option<crate::SourceDialogView> {
        self.files.source_dialog.as_ref().filter(|dialog| !dialog.decided()).map(|dialog| dialog.view(self.localization()))
    }
    pub fn take_source_decision(&mut self, id: u32) -> Option<crate::SourceDecision> {
        self.files.source_dialog.as_mut().filter(|dialog| dialog.request() == id)?.take_decision()
    }
    pub(super) fn source_dialog_action(&mut self, id: u32, action: crate::SourceDialogAction) -> Result<u32, String> {
        self.files.source_dialog.as_mut().filter(|dialog| dialog.request() == id).ok_or("No source dialog is open")?.act(action)?;
        Ok(regions::HOST)
    }
    pub fn begin_color_change_dialog(&mut self, id: u32) -> Result<UiChange, String> {
        let DocumentRequest::ChangeColor { operation } = *self.document_request(id)? else { return Err(FileFailure::UnknownRequest.message(self.localization())) };
        let composition = self.engine.document().composition();
        self.files.color_dialog = Some(crate::color_change_dialog::ColorChangeDialog::new(id, operation, composition.color, composition.size));
        Ok(UiChange { revision: self.state.revision, regions: regions::HOST, ..Default::default() })
    }
    pub fn color_change_prepared(&mut self, id: u32, revision: u64, result: Result<bool, String>) -> Result<UiChange, String> {
        self.files.color_dialog.as_mut().filter(|dialog| dialog.request() == id).ok_or("No color dialog is open")?.prepared(revision, result);
        Ok(UiChange { revision: self.state.revision, regions: regions::HOST, ..Default::default() })
    }
    pub fn color_change_dialog(&self) -> Option<crate::ColorChangeDialogView> {
        self.files.color_dialog.as_ref().filter(|dialog| !dialog.decided()).map(|dialog| dialog.view(self.localization()))
    }
    pub fn take_color_change_decision(&mut self, id: u32) -> Option<crate::ColorChangeDecision> {
        self.files.color_dialog.as_mut().filter(|dialog| dialog.request() == id)?.take_decision()
    }
    pub(super) fn color_change_dialog_action(&mut self, id: u32, action: crate::ColorChangeDialogAction) -> Result<u32, String> {
        self.files.color_dialog.as_mut().filter(|dialog| dialog.request() == id).ok_or("No color dialog is open")?.act(action)?;
        Ok(regions::HOST)
    }
    pub fn import_prompt(&self) -> Option<crate::ImportPromptView> {
        self.files.import_prompt.as_ref().filter(|prompt| !prompt.decided()).map(|prompt| prompt.view(self.localization()))
    }
    pub fn clear_import_prompt(&mut self) -> UiChange {
        UiChange { revision: self.state.revision, regions: if self.files.import_prompt.take().is_some() { regions::HOST } else { 0 }, ..Default::default() }
    }
    pub fn take_import_decision(&mut self, id: u32) -> Option<crate::ImportDecision> {
        let decision = self.files.import_prompt.as_mut().filter(|prompt| prompt.request() == id)?.take_decision()?;
        self.files.import_prompt = None;
        Some(decision)
    }
    pub(crate) fn interpreted_source(&self, id: u32) -> Option<layer_core::color::source::SourceInterpretation> {
        self.files.import_prompt.as_ref().filter(|prompt| prompt.request() == id)?.source().cloned()
    }
    pub(crate) fn interpret_with(&mut self, id: u32, profile: crate::ExportProfile) -> Result<u32, String> {
        self.files.import_prompt.as_mut().filter(|prompt| prompt.request() == id).ok_or("No import choice is open")?.choose(profile)?;
        Ok(regions::HOST)
    }
    pub(super) fn import_prompt_action(&mut self, id: u32, action: crate::ImportPromptAction) -> Result<u32, String> {
        self.files.import_prompt.as_mut().filter(|prompt| prompt.request() == id).ok_or("No import choice is open")?.act(action)?;
        Ok(regions::HOST)
    }
    pub fn document_properties(&self) -> Option<crate::DocumentPropertiesPublished> {
        let (id, info) = self.files.properties.as_ref()?;
        Some(crate::DocumentPropertiesPublished { id: *id, view: crate::document_properties(info, self.localization()) })
    }
    pub fn saved_composite(&self) -> Option<&layer_psd::SavedComposite> {
        self.files.saved_composite.as_ref()
    }
    pub fn import_report_view(&self) -> Option<crate::ImportReportView> {
        if !self.files.import_report.open {
            return None;
        }
        let doc = self.engine.document();
        if let Some(report) = doc.import_report() {
            return Some(crate::import_report::build_import_report_view(
                doc,
                report,
                &self.files.import_report,
                self.files.saved_composite.is_some(),
                self.localization(),
            ));
        }
        if self.files.saved_composite.is_some() {
            let source_name = self
                .files
                .psd_source_name
                .as_deref()
                .unwrap_or_else(|| self.state.document_file.title());
            let clean = layer_core::authored::ImportReportRecord {
                composition: doc.artwork.root,
                source_name: source_name.into(),
                items: Vec::new(),
                extras: layer_core::authored::ImportDocumentExtras::default(),
                has_saved_composite: true,
            };
            return Some(crate::import_report::build_import_report_view(
                doc,
                &clean,
                &self.files.import_report,
                true,
                self.localization(),
            ));
        }
        None
    }
    pub fn import_compare_bar(&self) -> Option<crate::ImportCompareBarView> {
        crate::import_report::build_import_compare_bar(&self.files.import_report, self.localization())
    }
    pub(super) fn clear_import_compare_preview(&mut self) -> bool {
        let was_comparing = std::mem::replace(&mut self.files.import_report.comparing, false);
        if was_comparing {
            self.release_scene_preview(super::filter_trial::ScenePreviewOwner::ImportCompare);
        }
        was_comparing
    }
    fn show_import_compare_preview(&mut self) -> Result<(), String> {
        let composite = self
            .files
            .saved_composite
            .as_ref()
            .ok_or_else(|| {
                self.localization()
                    .text(MessageId::DOCUMENTS_IMPORT_REPORT_NO_SAVED_IMAGE)
                    .to_string()
            })?;
        let remapped = layer_core::Image::import_foreign(&[layer_core::Image::from(
            composite.image.clone(),
        )])
        .map_err(|err| error(layer_core::DocumentError::InvalidArtwork(err)))?
        .into_iter()
        .next()
        .ok_or_else(|| {
            self.localization()
                .text(MessageId::DOCUMENTS_IMPORT_REPORT_NO_SAVED_IMAGE)
                .to_string()
        })?;
        let doc = self.engine.document();
        let mut artwork = doc.artwork.clone();
        let existing_handles: Vec<_> = artwork.occurrences.iter().map(|(h, _, _)| h).collect();
        for handle in existing_handles {
            if let Some(occ) = artwork.occurrences.get_mut(handle) {
                occ.visible = false;
            }
        }
        let paint_handle = artwork
            .paint
            .insert(
                PortableId::random(),
                layer_core::authored::PaintSource {
                    domain: remapped.extent,
                    raster: layer_core::raster::RasterRevision::default(),
                    base: Some(layer_core::authored::PaintBase::new(remapped)),
                    operations: std::sync::Arc::default(),
                },
            )
            .map_err(error)?;
        let layer_name = self
            .localization()
            .text(MessageId::DOCUMENTS_IMPORT_REPORT_SAVED_IMAGE);
        let occ_handle = artwork
            .occurrences
            .insert(
                PortableId::random(),
                layer_core::authored::Occurrence::new(
                    layer_core::authored::OccurrenceContent::Paint(paint_handle),
                    layer_name,
                ),
            )
            .map_err(error)?;
        let root_stack = doc.composition().result;
        artwork
            .stacks
            .get_mut(root_stack)
            .ok_or_else(|| "Missing root stack".to_string())?
            .entries
            .insert(0, occ_handle);
        let mut preview = Document::from_artwork(artwork)
            .map_err(error)?
            .with_memory(doc.memory().clone());
        preview.owner = doc.owner;
        preview.revision = doc.revision;
        self.claim_scene_preview(super::filter_trial::ScenePreviewOwner::ImportCompare, occ_handle, preview.scene().snapshot());
        Ok(())
    }
    pub(super) fn request_psd_export(&mut self, suggested_name: String) -> Result<(), String> {
        self.request_document(DocumentRequest::Export {
            name: suggested_name,
            owner: self.engine.document().owner,
            epoch: self.state.document_file.epoch,
            repeat: None,
            initial_format: Some(ExportFormat::Psd),
        })
    }
    pub fn open_import_report(&mut self) -> UiChange {
        if let Some(report) = self.engine.document().import_report().cloned() {
            self.files.import_report.open_sheet(&report);
        }
        self.refresh_document();
        self.refresh_commands();
        self.changed(regions::DOCUMENT | regions::COMMANDS | regions::HOST, false)
    }
    pub fn finish_psd_open(
        &mut self,
        source_name: String,
        saved_composite: Option<layer_psd::SavedComposite>,
    ) -> UiChange {
        let _ = self.clear_import_compare_preview();
        self.files.saved_composite = saved_composite;
        self.files.psd_source_name = Some(source_name.clone());
        self.files.import_report.reset();
        if let Some(report) = self.engine.document().import_report().cloned()
            && !report.is_clean()
        {
            self.files.import_report.open_sheet(&report);
        } else {
            let stem = source_name
                .rsplit_once('.')
                .map_or(source_name.as_str(), |(stem, _)| stem);
            self.raise_psd_imported_clean_notice(stem.to_string());
        }
        self.refresh_document();
        self.refresh_commands();
        self.changed(
            regions::DOCUMENT | regions::COMMANDS | regions::HOST,
            false,
        )
    }
    pub(super) fn import_report_action(
        &mut self,
        action: crate::ImportReportAction,
    ) -> Result<(u32, bool), String> {
        use crate::ImportReportAction as A;
        match action {
            A::Open => {
                let was_comparing = self.clear_import_compare_preview();
                if let Some(report) = self.engine.document().import_report().cloned() {
                    self.files.import_report.open_sheet(&report);
                } else if self.files.saved_composite.is_some() {
                    self.files.import_report.id = crate::next_dialog_id();
                    self.files.import_report.open = true;
                } else {
                    return Err(self.localization().text(MessageId::COMMON_ACTION_FAILED).to_string());
                }
                Ok((regions::HOST, was_comparing))
            }
            A::Close { .. } => {
                self.files.import_report.open = false;
                self.files.import_report.id = 0;
                let was_comparing = self.clear_import_compare_preview();
                Ok((regions::HOST, was_comparing))
            }
            A::ToggleRow { group, index, .. } => {
                self.files.import_report.toggle_row(group, index);
                Ok((regions::HOST, false))
            }
            A::SelectLayer { layer, .. } => {
                let handle = occurrence_handle(layer)?;
                let mut cur = self.engine.document().scene().parent(handle);
                while let Some(parent) = cur {
                    self.layer_interaction.collapsed.remove(&parent);
                    cur = self.engine.document().scene().parent(parent);
                }
                self.layer_action(LayerAction::Select { id: layer, mask: false })?;
                self.files.import_report.open = false;
                self.files.import_report.id = 0;
                let was_comparing = self.clear_import_compare_preview();
                self.refresh_document();
                self.refresh_commands();
                Ok((regions::DOCUMENT | regions::COMMANDS | regions::HOST, was_comparing))
            }
            A::StartCompare { .. } => {
                self.show_import_compare_preview()?;
                self.files.import_report.id = crate::next_dialog_id();
                self.files.import_report.open = false;
                self.files.import_report.comparing = true;
                Ok((regions::HOST, true))
            }
            A::StopCompare { .. } => {
                let was_comparing = self.clear_import_compare_preview();
                if let Some(report) = self.engine.document().import_report().cloned() {
                    self.files.import_report.open_sheet(&report);
                } else if self.files.saved_composite.is_some() {
                    self.files.import_report.id = crate::next_dialog_id();
                    self.files.import_report.open = true;
                } else {
                    self.files.import_report.id = 0;
                }
                Ok((regions::HOST, was_comparing))
            }
            A::UseFlattenedImage { .. } => {
                let composite = self
                    .files
                    .saved_composite
                    .clone()
                    .ok_or_else(|| self.localization().text(MessageId::DOCUMENTS_IMPORT_REPORT_NO_SAVED_IMAGE).to_string())?;
                let layer_name = self.localization().text(MessageId::DOCUMENTS_IMPORT_REPORT_SAVED_IMAGE);
                let edit = self
                    .engine
                    .document()
                    .use_flattened_image_edit(
                        layer_core::Image::from(composite.image),
                        composite.color,
                        composite.blend,
                        layer_name,
                    )
                    .map_err(error)?;
                let _ = self.clear_import_compare_preview();
                self.engine.apply_edit(edit).map_err(error)?;
                self.files.import_report.open = false;
                self.files.import_report.id = 0;
                self.refresh_document();
                self.refresh_commands();
                Ok((regions::DOCUMENT | regions::COMMANDS | regions::HOST, true))
            }
            A::DismissLayerNote { layer, .. } => {
                let handle = occurrence_handle(layer)?;
                let edit = self
                    .engine
                    .document()
                    .dismiss_import_note_edit(handle)
                    .map_err(error)?;
                self.engine.apply_edit(edit).map_err(error)?;
                self.refresh_document();
                self.refresh_commands();
                Ok((regions::DOCUMENT | regions::COMMANDS | regions::HOST, false))
            }
            A::ClearNotes { .. } => {
                let edit = self
                    .engine
                    .document()
                    .clear_import_notes_edit()
                    .map_err(error)?;
                self.engine.apply_edit(edit).map_err(error)?;
                self.refresh_document();
                self.refresh_commands();
                Ok((regions::DOCUMENT | regions::COMMANDS | regions::HOST, false))
            }
        }
    }
    pub fn export_dialog_confirmed(&self, id: u32) -> bool {
        self.files.export_dialog.as_ref().is_some_and(|(request, state)| *request == id && state.confirmed())
    }
    pub fn take_export_preset_request(&mut self, id: u32) -> Option<Result<ExportDialogPresetWrite, ColorFeatureError>> {
        self.files.export_dialog.as_mut().filter(|(request, _)| *request == id)?.1.take_preset_request()
    }
    pub(super) fn respond_export_dialog(&mut self, id: u32, export: bool) -> Result<u32, String> {
        if !export { return Ok(self.complete_document_request(id, Ok(false))?.regions); }
        self.document_request(id)?;
        let localization = self.localization().clone();
        let state = self.files.export_dialog.as_mut().filter(|(request, _)| *request == id).map(|(_, state)| state)
            .ok_or_else(|| FileFailure::NotExportRequest.message(&localization))?;
        state.confirm().map_err(|error| error.message(&localization))?;
        Ok(regions::HOST)
    }
    pub fn export_dialog_source(&self,id:u32)->Result<DocumentExport,String> {Ok(self.export_dialog_state(id)?.context.source.clone())}
    pub fn export_dialog_library(&self,id:u32)->Result<ExportPresets,String> {Ok(self.export_dialog_state(id)?.library.clone())}
    pub fn export_dialog_remember_write(&self,id:u32)->Result<(ExportPresets,ExportPresets),ColorFeatureError> {
        let state=self.export_dialog_state(id).map_err(|_|ColorFeatureError::ExportCombination)?;
        let expected=state.library.clone();let mut next=expected.clone();
        next.remember(state.view(self.localization()).destination.min(3),state.recipe()?)?;
        Ok((expected,next))
    }
    pub fn export_dialog_preset_write(&self,id:u32,operation:ExportDialogPresetOperation)->Result<ExportDialogPresetWrite,ColorFeatureError> {
        self.files.export_dialog.as_ref().filter(|(request,_)|*request==id).ok_or(ColorFeatureError::ExportCombination)?.1.preset_write(operation)
    }

    pub fn capture_project_save(&mut self, id: u32) -> Result<ArtworkCapture, String> {
        let pinned = self.files.pinned.as_ref().is_some_and(|(pinned, _)| *pinned == id);
        if !matches!(self.document_request(id)?, DocumentRequest::Save { .. })
            || !matches!(self.active_save_for(id)?, (_, None))
        {
            return Err(FileFailure::InvalidSaveRequest.message(self.localization()));
        }
        if !pinned { self.require_settled_capture()?; }
        let capture = match self.files.pinned.take_if(|(pinned, _)| *pinned == id) {
            Some((_, capture)) => capture,
            None => self.engine.capture_artwork(self.state.document_file.epoch).map_err(error)?,
        };
        let point = super::saving::Point::of(capture.checkpoint.edit_checkpoint, &capture.artwork);
        self.files.saving.freeze_capture(id, point, capture.checkpoint)?;
        if self.files.pending == Some(id) { self.files.pending = None; self.files.pending_copy = None; }
        self.refresh_file_state();
        self.refresh_commands();
        let change = self.changed(regions::DOCUMENT | regions::COMMANDS, !self.deferred_edits.is_empty() || self.engine.has_pending_document_edits());
        self.defer_publication(change);
        Ok(capture)
    }

    pub fn apply_lookup(&mut self, request:u32, resource: std::sync::Arc<layer_core::Lut3d>) -> Result<bool,String> {
        self.require_painting()?;
        let DocumentRequest::ImportLookup {target} = self.document_request(request)?.clone() else {return Err("Invalid lookup request".into());};
        let trial_matches = match target.trial_serial {
            Some(serial) => self.filter_trial_serial_for(target.layer) == Some(serial),
            None => !self.is_filter_trial_target(target.layer),
        };
        if !trial_matches
            || self.engine.document().artwork.id != target.document
            || self.state.document_file.epoch != target.activation
            || !self.property_editor_for(target.layer).accepts(target.layer, target.epoch)
            || self.property_view_for(target.layer).layer != Some(target.layer)
        {
            return Ok(false);
        }
        self.effect_action_ungated(EffectAction::Set {layer:target.layer,key:target.key,value:layer_core::EffectValue::Lut3d(Some(resource))})?;
        Ok(true)
    }

    pub fn prepare_export(&mut self, id: u32, owner: u64, recipe: ExportRecipe, location: DocumentLocation) -> Result<(), String> {
        self.prepare_export_with_psd_report(id, owner, recipe, location, None)
    }

    pub fn prepare_export_with_psd_report(
        &mut self,
        id: u32,
        owner: u64,
        recipe: ExportRecipe,
        location: DocumentLocation,
        psd_report: Option<layer_psd::ExportReport>,
    ) -> Result<(), String> {
        if !matches!(self.document_request(id)?, DocumentRequest::Export { owner: expected, epoch, .. } if *expected == owner && *epoch == self.state.document_file.epoch)
            || self.engine.document().owner != owner {
            return Err(FileFailure::UnknownRequest.message(self.localization()));
        }
        location.validate().map_err(|reason| reason.message(self.localization()))?;
        recipe.validate_for_document(self.engine.document()).map_err(|reason| reason.message(self.localization()))?;
        if self.state.document_file.location.as_ref().is_some_and(|master| master.uri == location.uri) {
            return Err(crate::color_feature_copy::DocumentColorCopy::new(self.localization()).choose_different.to_string());
        }
        self.files.pending_export = Some((
            owner,
            self.state.document_file.epoch,
            ExportRepeat {
                recipe,
                location,
                psd_report,
            },
        ));
        Ok(())
    }

    fn finish_save_answer(
        &mut self,
        key: crate::SaveKey,
        request_id: u32,
        file: Option<crate::Place>,
        outcome: crate::FileOutcome,
        last: bool,
        error: Option<String>,
    ) -> Result<(crate::AnswerEffect, UiChange), String> {
        let effect = self.files.saving.answer(Some(key), file, outcome, last)?;
        if !effect.accepted {
            return Ok((effect, UiChange::default()));
        }
        if effect.verified {
            self.files.recovered = false;
        }
        if last {
            if self.files.pending == Some(request_id) {
                self.files.pending = None;
                self.files.pending_copy = None;
            }
            self.files.pinned.take_if(|(pinned, _)| *pinned == request_id);
            self.state.requests.retain(|r| r.id != request_id);
            self.set_host_error(error);
            if !effect.verified { self.stop_waiting_to_close(); }
        }
        self.refresh_file_state();
        self.refresh_document();
        self.refresh_commands();
        let wake = last && (self.engine.has_pending_document_edits() || !self.deferred_edits.is_empty());
        Ok((effect, self.changed(regions::DOCUMENT | regions::COMMANDS | regions::HOST, wake)))
    }

    pub fn complete_save(
        &mut self,
        id: u32,
        file: Option<crate::Place>,
        outcome: crate::FileOutcome,
        error: Option<String>,
    ) -> Result<UiChange, String> {
        if !matches!(self.document_request(id)?, DocumentRequest::Save { .. }) {
            return Err(FileFailure::InvalidSaveRequest.message(self.localization()));
        }
        let (key, captured) = self.active_save_for(id)?;
        if matches!(outcome, crate::FileOutcome::Verified(_)) {
            let Some(cp) = captured.filter(|_| self.files.saving.has_frozen()) else {
                return Err(FileFailure::NoSavedSnapshot.message(self.localization()));
            };
            if cp.document != self.engine.document().artwork.id || cp.owner != self.engine.document().owner {
                return Err(FileFailure::UnknownRequest.message(self.localization()));
            }
        }
        self.finish_save_answer(key, id, file, outcome, true, error).map(|(_, c)| c)
    }

    pub fn complete_document_request(
        &mut self,
        id: u32,
        result: Result<bool, String>,
    ) -> Result<UiChange, String> {
        let request = self.document_request(id)?;
        if matches!(request, DocumentRequest::ConfirmClose { .. }) {
            return Err(FileFailure::RespondClose.message(self.localization()));
        }
        if matches!(request, DocumentRequest::Save { .. }) {
            if result == Ok(true) {
                return Err(FileFailure::NoSavedSnapshot.message(self.localization()));
            }
            let (key, _) = self.active_save_for(id)?;
            return self.finish_save_answer(key, id, None, crate::FileOutcome::Untouched, true, result.err()).map(|(_, c)| c);
        }
        let export = matches!(request, DocumentRequest::Export { .. });
        let lookup = matches!(request, DocumentRequest::ImportLookup { .. });
        let cutting = matches!(request, DocumentRequest::Copy { cut: true, .. });
        let creating = matches!(request, DocumentRequest::New);
        if export && result == Ok(true) && self.files.pending_export.as_ref().is_some_and(|(owner, epoch, _)| {
            *owner != self.engine.document().owner || *epoch != self.state.document_file.epoch
        }) {
            return Err(FileFailure::UnknownRequest.message(self.localization()));
        }
        if self.files.pending == Some(id) {
            self.files.pending = None;
            self.files.pending_copy = None;
        }
        self.files.pinned.take_if(|(pinned, _)| *pinned == id);
        self.files.export_dialog.take_if(|(request, _)| *request == id);
        self.files.properties.take_if(|(request, _)| *request == id);
        self.files.import_prompt.take_if(|prompt| prompt.request() == id);
        self.files.source_dialog.take_if(|dialog| dialog.request() == id);
        self.files.color_dialog.take_if(|dialog| dialog.request() == id);
        self.state.requests.retain(|r| r.id != id);
        let success = result == Ok(true);
        if let Some((_, _, last)) = self.files.pending_export.take().filter(|_| export && success) {
            self.state.document_file.export_uri = Some(last.location.uri.clone());
            self.files.last_export = Some(last);
        }
        let cut = self.files.cut.take().filter(|_| cutting && success);
        if creating { self.close_new_drawing(); }
        if let Err(diagnostic) = result {
            if lookup {
                eprintln!("Lookup import: {diagnostic}");
                self.set_host_error_copy(Some(DocumentHostErrorCopy::Document(DocumentHostError::LookupImportFailed)));
            } else if export { self.set_host_error(None); self.notify(diagnostic); }
            else { self.set_host_error(Some(diagnostic)); }
        } else { self.set_host_error(None); }
        self.refresh_file_state();
        if !success { self.stop_waiting_to_close(); }
        if let Some(cut) = cut {
            self.finish_cut(cut);
        }
        self.refresh_document();
        self.refresh_commands();
        Ok(self.changed(
            regions::DOCUMENT | regions::COMMANDS | regions::HOST,
            self.engine.has_pending_document_edits(),
        ))
    }

    pub(super) fn opening_drawing(&self) -> bool {
        self.files.pending.is_some_and(|id| matches!(self.document_request(id), Ok(DocumentRequest::New | DocumentRequest::Open | DocumentRequest::Paste { mode: PasteMode::NewImage })))
    }

    pub fn document_checkpoint(&self) -> u64 {
        self.engine.checkpoint()
    }

    pub fn saved_checkpoint(&self) -> u64 {
        self.files.saving.saved_checkpoint()
    }

    pub fn destination_fingerprint(&self) -> Option<&DestinationFingerprint> {
        self.files.saving.fingerprint()
    }

    pub fn answer_save(&mut self, id: u32, file: Option<crate::Place>, outcome: crate::FileOutcome) -> Result<(crate::AnswerEffect, UiChange), String> {
        let (key, _) = self.active_save_for(id)?;
        self.finish_save_answer(key, id, file, outcome, false, None)
    }

    pub fn answer_file(
        &mut self,
        file: Option<crate::Place>,
        outcome: crate::FileOutcome,
    ) -> Result<(crate::AnswerEffect, UiChange), String> {
        let stem = matches!(outcome, crate::FileOutcome::Removed).then(|| {
            self.state.document_file.location.as_ref()
                .map(|loc| crate::gallery::capy_file_stem(&loc.name).to_owned())
                .or_else(|| {
                    self.state.document_file.origin.gallery_ref()
                        .map(|r| crate::gallery::capy_file_stem(r.entry.file_name()).to_owned())
                })
        }).flatten();
        let effect = self.files.saving.answer(None, file, outcome, true)?;
        if !effect.accepted {
            return Ok((effect, UiChange::default()));
        }
        if effect.detached_gallery
            && let Some(stem) = stem.filter(|s| !s.is_empty())
        {
            self.state.document_file.unsaved_name.get_or_insert(stem);
        }
        Ok((effect, self.finish_file_state()))
    }

    pub fn discard_closed_document(&mut self, document: Document, source: crate::BeginSource, gallery: bool) -> UiChange {
        self.retire_controls_teardown();
        if let Ok(abandoned) = self.abandon_touch_contacts() {
            self.defer_publication(abandoned.change);
        }
        if let Ok(blurred) = self.input(UiInput::Blur) {
            self.defer_publication(blurred.change);
        }
        self.abandon_region();
        self.clear_look();
        self.painted_selections.clear_marks();
        if self.painted_selections.busy() {
            self.painted_selections.renderer_replaced();
            self.clear_selection_live_stroke();
            self.engine.backend_mut().cancel_selection_paint();
        }
        self.end_color_contact();
        let _ = self.return_to_artwork();
        self.finish_document_retirement();
        self.finish_closing_capture();
        self.drawing_switch_pending = false;
        *self.asset_writer.lock().unwrap() = Default::default();
        let _ = self.close_quick_menu_internal(true);
        self.let_go_of_finger_object(false);
        self.engine.replace_document_idle(document);
        self.rulers.choice = Default::default();
        self.rulers.selected = None;
        self.rulers.recent_symmetry = None;
        let next_epoch = self.state.document_file.epoch.wrapping_add(1);
        self.files = DocumentFiles::default();
        self.files.startup = true;
        let work = self.saving_work();
        self.files.saving = super::saving::Saving::begin(&work, source, gallery);
        self.state.document_file = DocumentFileState::localized(&self.state.localization);
        self.state.document_file.epoch = next_epoch;
        self.finish_file_state()
    }

    pub fn request_document_close(&mut self) -> Result<UiChange, String> {
        let _ = self.discard_trial_internal();
        self.let_go_of_finger_object(true);
        self.require_document_snapshot_idle()?;
        if self.opening_drawing() {
            return Err(FileFailure::Busy.message(self.localization()));
        }
        if self.files.closing == Closing::No { self.set_closing(Closing::Waits); }
        self.refresh_commands();
        Ok(self.changed(regions::DOCUMENT | regions::COMMANDS | regions::HOST, false))
    }

    pub fn poll_document_close(&mut self) -> UiChange {
        if self.files.closing != Closing::Waits || self.files.busy() || self.finishing_paint() || self.require_document_snapshot_idle().is_err() {
            return UiChange::default();
        }
        let _ = self.discard_trial_internal();
        self.let_go_of_finger_object(true);
        self.refresh_file_state();
        let stamp = self.editor_stamp();
        let closing = if !self.state.document_file.modified {
            Closing::Ready(stamp)
        } else if let Err(error) = self.ask_about_closing() {
            self.set_host_error(Some(error));
            Closing::No
        } else {
            Closing::Asked(stamp)
        };
        self.set_closing(closing);
        self.refresh_commands();
        self.changed(regions::DOCUMENT | regions::COMMANDS | regions::HOST, false)
    }

    fn ask_about_closing(&mut self) -> Result<(), String> {
        let mut args = FluentArgs::new();
        args.set("name", self.state.document_file.title());
        let title = self.localization().format(MessageId::DOCUMENTS_CLOSE_CONFIRM, &args);
        self.request_document(DocumentRequest::ConfirmClose { title })?;
        self.files.pending_copy = Some(DocumentRequestCopy::Close(self.state.document_file.name().map(str::to_owned)));
        Ok(())
    }

    pub fn respond_document_close(
        &mut self,
        id: u32,
        decision: CloseDecision,
    ) -> Result<UiChange, String> {
        if !matches!(
            self.document_request(id)?,
            DocumentRequest::ConfirmClose { .. }
        ) {
            return Err(FileFailure::NotCloseRequest.message(self.localization()));
        }
        self.files.pending = None;
        self.files.pending_copy = None;
        self.state.requests.retain(|r| r.id != id);
        let (asked, now) = (std::mem::take(&mut self.files.closing), self.editor_stamp());
        match decision {
            CloseDecision::Cancel => {}
            CloseDecision::Discard if matches!(&asked, Closing::Asked(stamp) if now.same_steps(stamp)) => self.set_closing(Closing::Ready(now)),
            CloseDecision::Discard => self.set_host_error(Some(crate::DocumentTransportRefusal::SnapshotChanged.message(self.localization()).to_string())),
            CloseDecision::Save => {
                self.request_save(false)?;
                self.set_closing(Closing::Waits);
            }
        }
        self.refresh_file_state();
        self.refresh_commands();
        Ok(self.changed(regions::DOCUMENT | regions::COMMANDS | regions::HOST, false))
    }

    fn draft_active(&self, draft: ActiveDraft) -> bool {
        match draft {
            ActiveDraft::Place => self.objects.placing(),
            ActiveDraft::ObjectDrag => self.objects.dragging() || self.objects.nudging(),
            ActiveDraft::ObjectMotion => self.object_motion.is_some(),
            ActiveDraft::EffectGesture => self.effect_gesture.is_some(),
            ActiveDraft::BalloonPreview => self.balloons.prop_preview.is_some(),
            ActiveDraft::SdrGesture => self.sdr_gesture.is_some(),
            ActiveDraft::MoveLayer => self.operation.moving_layer(),
            ActiveDraft::FillPreview => self.region_tools.has_fill_preview(),
            ActiveDraft::MaskMove => self.layer_interaction.moving_mask(),
            ActiveDraft::VisibilitySweep => self.layer_interaction.sweeping_visibility(),
            ActiveDraft::VectorErase => self.vector_lines.erasing(),
            ActiveDraft::BalloonDrag => self.balloons.dragging(),
            ActiveDraft::VectorMove => self.vector_moves.gesturing(),
            ActiveDraft::TextPinch => self.typing.pinching(),
            ActiveDraft::ProvisionalAnchor => self.vector_taps.provisional_anchor.is_some(),
        }
    }

    pub(crate) fn active_drafts(&self) -> impl Iterator<Item = ActiveDraft> + '_ {
        ActiveDraft::ALL.into_iter().filter(|&draft| self.draft_active(draft))
    }

    fn cancel_draft(&mut self, draft: ActiveDraft) -> Result<(), String> {
        match draft {
            ActiveDraft::Place => self.cancel_object_interaction().map(|_| ()),
            ActiveDraft::ObjectDrag => self.finish_object_gesture(false).map(|_| ()),
            ActiveDraft::ObjectMotion => { let change = self.cancel_object_motion()?; self.defer_publication(change); Ok(()) }
            ActiveDraft::EffectGesture => self.cancel_effect_gesture().map(|_| ()),
            ActiveDraft::BalloonPreview => { self.cancel_balloon_prop_preview(); Ok(()) }
            ActiveDraft::SdrGesture => self.finish_sdr_gesture(true, None).map(|_| ()),
            ActiveDraft::MoveLayer => self.cancel_transform().map(|_| ()),
            ActiveDraft::FillPreview => { self.abandon_region(); self.restore_fill_cancel(); Ok(()) }
            ActiveDraft::MaskMove => self.cancel_mask_move().map(|_| ()),
            ActiveDraft::VisibilitySweep => self.cancel_visibility_sweep().map(|_| ()),
            ActiveDraft::VectorErase => { self.cancel_vector_erase(); self.clear_vector_live_stroke(); Ok(()) }
            ActiveDraft::BalloonDrag => { self.cancel_balloon_handle_drag(); Ok(()) }
            ActiveDraft::VectorMove => { self.cancel_vector_move(); Ok(()) }
            ActiveDraft::TextPinch => if let Some(id) = self.typing.visit_id() { self.text_pinch_end(id, false).map(|_| ()) } else { Ok(()) },
            ActiveDraft::ProvisionalAnchor => self.cancel_provisional_vector_anchor(),
        }
    }

    fn copy_without(&self, draft: ActiveDraft) -> Option<std::borrow::Cow<'_, layer_core::Edit>> {
        match draft {
            ActiveDraft::Place => self.objects.placement_inverse().map(std::borrow::Cow::Borrowed),
            ActiveDraft::ObjectDrag | ActiveDraft::ObjectMotion | ActiveDraft::EffectGesture
            | ActiveDraft::BalloonPreview | ActiveDraft::SdrGesture | ActiveDraft::MoveLayer
            | ActiveDraft::FillPreview | ActiveDraft::MaskMove | ActiveDraft::VisibilitySweep
            | ActiveDraft::VectorErase | ActiveDraft::BalloonDrag | ActiveDraft::VectorMove
            | ActiveDraft::TextPinch | ActiveDraft::ProvisionalAnchor => None,
        }
    }

    pub(super) fn copy_document(&self) -> Result<std::borrow::Cow<'_, Document>, String> {
        let mut clean: Option<Document> = None;
        for draft in self.active_drafts() {
            let inverse = self.copy_without(draft).ok_or_else(|| FileFailure::CanvasOperation.message(self.localization()))?;
            clean.get_or_insert_with(|| self.engine.document().clone()).apply(inverse.into_owned()).map_err(error)?;
        }
        Ok(clean.map_or(std::borrow::Cow::Borrowed(self.engine.document()), std::borrow::Cow::Owned))
    }

    pub(crate) fn require_raster_snapshot(&self) -> Result<(), String> {
        if self.holding_input() {
            return Err(FileFailure::CanvasOperation.message(self.localization()));
        }
        self.require_settled_capture()
    }

    pub(crate) fn require_settled_capture(&self) -> Result<(), String> {
        if self.active_drafts().next().is_some() {
            return Err(FileFailure::CanvasOperation.message(self.localization()));
        }
        self.require_session_capture()
    }

    pub(crate) fn require_session_capture(&self) -> Result<(), String> {
        if self.painted_selections.busy() { return Err(FileFailure::SelectionCapture.message(self.localization())); }
        if self.active_drafts().any(|draft| self.copy_without(draft).is_none())
            || self.targeted_curve_busy() || self.auto_levels.is_some()
            || self.eyedropper.calibration.as_ref().is_some_and(|calibration| calibration.request.is_some())
            || self.content_bounds.baking()
            || self.operation.dragging() || self.operation.nudging()
            || (self.region_tools.busy() && !self.refine_previewing())
            || self.region_tools.publishing_edit()
            || self.selection_tools.contact
            || !self.path_allows_navigation()
        {
            Err(FileFailure::CanvasOperation.message(self.localization()))
        } else {
            Ok(())
        }
    }

    fn document_interaction_idle_reason(&self,allow_mode:bool)->Option<DocumentIdleReason> {self.document_interaction_idle_reason_for_switch(allow_mode,false)}
    pub(super) fn document_interaction_idle_reason_for_switch(&self,allow_mode:bool,released_input:bool)->Option<DocumentIdleReason> {
        let canvas_idle=if released_input {!self.pen_contact && self.canvas_contact_idle()}else {self.canvas_idle()};
        if !canvas_idle { Some(DocumentIdleReason::CanvasInteraction) }
        else if self.content_bounds.baking() && !allow_mode { Some(DocumentIdleReason::WaitTransform) }
        else if self.conversion_busy() { Some(DocumentIdleReason::CanvasOperation) }
        else if let Some(reason) = self.open_operation().filter(|_| !allow_mode) { Some(reason) }
        else if (self.region_tools.busy() && !self.refine_previewing() && !(allow_mode && (self.region_tools.applying_transform() || self.refining_edge())))
            || self.targeted_curve_busy() || self.auto_levels.is_some()
            || self.eyedropper.calibration.as_ref().is_some_and(|calibration| calibration.request.is_some()) {
            Some(DocumentIdleReason::CanvasOperation)
        } else { None }
    }
    fn open_operation(&self) -> Option<DocumentIdleReason> {
        (self.operation.active() || self.objects.placing()).then(|| {
            if self.cropping() { DocumentIdleReason::ApplyCrop } else if self.refining_edge() { DocumentIdleReason::ApplyRefineEdge } else { DocumentIdleReason::ApplyTransform }
        })
    }
    pub fn waits_for_painter(&self) -> Option<String> {
        if self.owes_edit() { return None; }
        let half_placed = !self.layer_interaction.path.is_empty() && self.path_allows_navigation();
        let reason = self.open_operation().or(half_placed.then_some(DocumentIdleReason::CanvasOperation))?;
        Some(reason.message(self.localization()).to_string())
    }
    pub fn cancel_close_question(&mut self) {
        if let Some((id, _)) = pending_close_confirm(&self.state.requests) && let Ok(change) = self.respond_document_close(id, CloseDecision::Cancel) {
            self.defer_publication(change);
        }
    }
    pub fn cancel_unfinished(&mut self) -> Result<(), String> {
        self.cancel_close_question();
        let _ = self.discard_trial_internal();
        self.cancel_vector_points();
        if self.painted_selections.has_contact() { self.cancel_selection_contact(); }
        self.cancel_targeted_contact()?;
        if self.region_tools.has_live_contact() { self.abandon_region(); self.restore_fill_cancel(); }
        if self.waits_for_painter().is_some() || self.selection_tools.contact || !self.path_allows_navigation() {
            self.cancel_layer_gesture()?;
            self.refresh_tools();
            let change = self.changed(regions::DOCUMENT | regions::BRUSH | regions::COMMANDS, true);
            self.defer_publication(change);
        }
        for draft in ActiveDraft::ALL {
            if self.draft_active(draft) { self.cancel_draft(draft)?; }
        }
        self.prepare_document_action()
    }
    fn require_document_interaction_idle(&self) -> Result<(), String> {
        self.document_interaction_idle_reason(false).map_or(Ok(()), |reason| Err(reason.message(self.localization()).to_string()))
    }
    pub fn document_idle_reason(&self) -> Option<DocumentIdleReason> {
        self.document_interaction_idle_reason(false)
    }
    pub(crate) fn require_proof_idle(&self) -> Result<(), crate::ColorFeatureError> {
        self.document_idle_reason().map_or(Ok(()), |reason| Err(reason.into()))
    }

    pub fn require_document_snapshot_idle(&self) -> Result<(), String> {
        if self.painted_selections.busy() { return Err(FileFailure::SelectionCapture.message(self.localization())); }
        self.require_document_interaction_idle()?;
        Ok(())
    }

    pub(super) fn can_snapshot_after_mode(&self) -> bool {
        (self.operation.active() || self.objects.placing()) && self.require_action_idle().is_ok()
    }
    pub(super) fn require_action_idle(&self) -> Result<(), String> {
        self.document_interaction_idle_reason(true)
            .map_or(Ok(()), |reason| Err(reason.message(self.localization()).to_string()))
    }

    pub fn require_document_idle(&self) -> Result<(), String> {
        self.document_idle_reason().map_or(Ok(()), |reason| Err(reason.message(self.localization()).to_string()))
    }
}

#[cfg(test)]
mod localization_tests {
    use super::*;
    use crate::session::test_support::{Recorder, layer};

    #[test]
    fn progress_titles_use_the_opening_copy_and_preserve_other_operations() {
        for language in UiLanguage::ALL {
            let localization=Localizer::shared(language);
            assert_eq!(DocumentRequest::Open.progress_title(&localization), crate::bootstrap_view(&localization).opening_files);
            for request in [DocumentRequest::Place,DocumentRequest::New,DocumentRequest::Copy{merged:true,cut:false,pixels:false}] {
                assert_eq!(request.progress_title(&localization),request.title(&localization));
            }
        }
    }

    #[test]
    fn retired_typed_host_request_failures_follow_language_without_changing_document_or_literal_errors() {
        let mut session = UiSession::blank_localized(Recorder::default(), [256,256], Platform::Windows, Localizer::shared(UiLanguage::English)).unwrap();
        layer(&mut session, LayerAction::New { group:false, clipped:false });
        session.dispatch(UiAction::OpenSettings { page:SettingsPage::Shortcuts }).unwrap();
        let document = session.engine.document().clone();
        let checkpoint = session.engine.checkpoint();
        let files = serde_json::to_value(&session.state.document_file).unwrap();
        let rendering = (session.engine.backend().composites, session.engine.backend().dabs, session.engine.backend().snapshot_requests.len());
        for reason in [HostRequestFailure::ActionFailed, HostRequestFailure::KeymapTooLarge] {
            session.dispatch(UiAction::Preferences { action:PreferenceAction::ChooseKeymapFile }).unwrap();
            let id = session.state.requests.last().unwrap().id;
            let action: UiAction = serde_json::from_value(serde_json::json!({"type":"complete_request_failure","id":id,"reason":reason})).unwrap();
            assert!(action.is_host_report());
            session.dispatch(action.clone()).unwrap();
            assert!(!session.state.requests.iter().any(|request| request.id == id));
            let requests = serde_json::to_value(&session.state.requests).unwrap();
            assert!(session.dispatch(action).is_err());
            for language in UiLanguage::ALL {
                session.set_localization(Localizer::shared(language));
                assert_eq!(session.state.notice.as_ref().map(|notice| notice.text.clone()), Some(reason.message(session.localization())));
                assert_eq!(session.state.host_error, None);
                assert_eq!(session.engine.document(), &document);
                assert_eq!(session.engine.checkpoint(), checkpoint);
                assert_eq!(serde_json::to_value(&session.state.document_file).unwrap(), files);
                assert_eq!(serde_json::to_value(&session.state.requests).unwrap(), requests);
                assert_eq!((session.engine.backend().composites, session.engine.backend().dabs, session.engine.backend().snapshot_requests.len()), rendering);
            }
        }
        session.request_document(DocumentRequest::Open).unwrap();
        let id = session.files.pending.unwrap();
        let error = session.state.host_error.clone();
        assert!(session.dispatch(UiAction::CompleteRequestFailure { id, reason:HostRequestFailure::ActionFailed }).is_err());
        assert_eq!(session.state.host_error, error);
        assert!(session.state.requests.iter().any(|request| request.id == id));
        session.complete_document_request(id, Ok(false)).unwrap();
        session.dispatch(UiAction::Preferences { action:PreferenceAction::ChooseKeymapFile }).unwrap();
        let id = session.state.requests.last().unwrap().id;
        let literal = "literal İı ไทย { $name }\n{\"type\":\"complete_request_failure\",\"reason\":\"keymap_too_large\"}";
        session.dispatch(UiAction::CompleteRequest { id, error:Some(literal.into()) }).unwrap();
        for language in UiLanguage::ALL {
            session.set_localization(Localizer::shared(language));
            assert_eq!(session.state.notice.as_ref().map(|notice| notice.text.as_str()), Some(literal));
            assert_eq!(session.state.host_error, None);
            assert_eq!(session.engine.document(), &document);
            assert_eq!(session.engine.checkpoint(), checkpoint);
        }
        session.dispatch(UiAction::CloseSettings).unwrap();
        session.dispatch(UiAction::Invoke { command:CommandId::Undo }).unwrap();
        assert_eq!(session.engine.document().scene().order().len() + 1, document.scene().order().len());
        session.dispatch(UiAction::Invoke { command:CommandId::Redo }).unwrap();
        assert_eq!(session.engine.document().scene().order(), document.scene().order());
    }

    #[test]
    fn retained_export_preferences_warning_refreshes_after_task_retirement_without_document_changes() {
        let mut session = UiSession::blank_localized(Recorder::default(), [256,256], Platform::Windows, Localizer::shared(UiLanguage::English)).unwrap();
        session.state.document_file.unsaved_name = Some("Untitled { $name } 🖌".into());
        layer(&mut session, LayerAction::New { group: false, clipped: false });
        session.request_document(DocumentRequest::Export { name: "literal 🖌.png".into(), owner: session.engine.document().owner, epoch:session.state.document_file.epoch, repeat: None, initial_format: None }).unwrap();
        let id = session.files.pending.unwrap();
        session.complete_document_request(id, Ok(true)).unwrap();
        assert!(session.files.pending.is_none());
        assert!(!session.state.requests.iter().any(|request| request.id == id));
        let document = session.engine.document().clone();
        let checkpoint = session.engine.checkpoint();
        let files = serde_json::to_value(&session.state.document_file).unwrap();
        let requests = serde_json::to_value(&session.state.requests).unwrap();
        let rendering = (session.engine.backend().composites, session.engine.backend().dabs, session.engine.backend().snapshot_requests.len());
        for reason in [crate::ColorFeatureError::PresetNameInvalid, crate::ColorFeatureError::PresetChanged,
            crate::ColorFeatureError::Diagnostic("literal { $name } 🖌\n{\"color_feature_error\":\"PresetChanged\"}".into())] {
            session.set_host_error_copy(Some(DocumentHostErrorCopy::ExportPreferences(reason.clone())));
            for language in UiLanguage::ALL.into_iter().chain([UiLanguage::English]) {
                session.set_localization(Localizer::shared(language));
                let expected = crate::DocumentDeliveryMessage::ExportPreferences { detail: reason.preset_message(session.localization()) }.message(session.localization());
                assert_eq!(session.state.host_error.as_deref(), Some(expected.as_str()), "{}", language.tag());
                if let crate::ColorFeatureError::Diagnostic(detail) = &reason { assert!(session.state.host_error.as_ref().unwrap().contains(detail)); }
                assert_eq!(session.files.host_error_copy, Some(DocumentHostErrorCopy::ExportPreferences(reason.clone())));
                assert_eq!(session.engine.document(), &document);
                assert_eq!(session.engine.checkpoint(), checkpoint);
                assert_eq!(serde_json::to_value(&session.state.document_file).unwrap(), files);
                assert_eq!(serde_json::to_value(&session.state.requests).unwrap(), requests);
                assert!(session.files.pending.is_none());
                assert_eq!((session.engine.backend().composites, session.engine.backend().dabs, session.engine.backend().snapshot_requests.len()), rendering);
            }
        }
        let literal = "literal { $name } 🖌 {\"color_feature_error\":\"PresetChanged\"}";
        session.set_host_error(Some(literal.into()));
        for language in UiLanguage::ALL {
            session.set_localization(Localizer::shared(language));
            assert_eq!(session.state.host_error.as_deref(), Some(literal));
            assert!(session.files.host_error_copy.is_none());
        }
        session.set_host_error_copy(None);
        session.set_localization(Localizer::shared(UiLanguage::English));
        assert!(session.state.host_error.is_none());
        assert!(session.files.host_error_copy.is_none());
    }

    #[test]
    fn typed_host_failures_retain_semantic_reasons_and_literal_arguments_in_every_language() {
        use crate::{DocumentDeliveryMessage as Delivery, DocumentTransportRefusal as Transport};
        let literal="Éİı ไทย Tiếng Việt 雪 { $name }";
        let mut cases=vec![
            (DocumentHostErrorCopy::Delivery(Delivery::ClipboardUnavailable),MessageId::DOCUMENTS_DELIVERY_CLIPBOARD_UNAVAILABLE,None),
            (DocumentHostErrorCopy::Delivery(Delivery::ClipboardTooLarge),MessageId::DOCUMENTS_DELIVERY_CLIPBOARD_TOO_LARGE,None),
            (DocumentHostErrorCopy::Delivery(Delivery::ClipboardEmpty),MessageId::DOCUMENTS_DELIVERY_CLIPBOARD_EMPTY,None),
            (DocumentHostErrorCopy::Delivery(Delivery::ConvertedFilenameInvalid),MessageId::DOCUMENTS_DELIVERY_CONVERTED_FILENAME_INVALID,None),
            (DocumentHostErrorCopy::Delivery(Delivery::ChooseDifferent),MessageId::COLOR_FEATURES_COLOR_CHOOSE_DIFFERENT,None),
            (DocumentHostErrorCopy::Delivery(Delivery::ClipboardFormats {formats:literal.into()}),MessageId::DOCUMENTS_DELIVERY_CLIPBOARD_FORMATS,Some("formats")),
            (DocumentHostErrorCopy::Delivery(Delivery::ExportExtension {extension:literal.into()}),MessageId::DOCUMENTS_DELIVERY_EXPORT_EXTENSION,Some("extension")),
            (DocumentHostErrorCopy::Delivery(Delivery::ClipboardShared {detail:literal.into()}),MessageId::DOCUMENTS_DELIVERY_CLIPBOARD_SHARED,Some("detail")),
            (DocumentHostErrorCopy::Delivery(Delivery::OutputCleanup {detail:literal.into()}),MessageId::DOCUMENTS_DELIVERY_OUTPUT_CLEANUP,Some("detail")),
            (DocumentHostErrorCopy::Delivery(Delivery::ExportPreferences {detail:literal.into()}),MessageId::DOCUMENTS_DELIVERY_EXPORT_PREFERENCES,Some("detail")),
        ];
        for (reason,id) in [
            (DocumentHostError::NewWindowUnavailable,MessageId::DOCUMENTS_ERROR_NEW_WINDOW_UNAVAILABLE),
            (DocumentHostError::DrawingTabsUnavailable,MessageId::DOCUMENTS_ERROR_TABS_UNAVAILABLE),
            (DocumentHostError::ChooseDeviceFile,MessageId::DOCUMENTS_ERROR_DEVICE_FILE),
            (DocumentHostError::ChooseFilename,MessageId::DOCUMENTS_ERROR_FILENAME),
            (DocumentHostError::ProjectWriterFailed,MessageId::DOCUMENTS_ERROR_PROJECT_WRITER),
            (DocumentHostError::NoDrawingToOpen,MessageId::DOCUMENTS_ERROR_NO_DRAWING),
            (DocumentHostError::LookupImportFailed,MessageId::RESOURCES_LOOKUP_FAILED),
        ] { cases.push((DocumentHostErrorCopy::Document(reason),id,None)); }
        for (reason,id) in [
            (Transport::SnapshotChanged,MessageId::DOCUMENTS_REFUSAL_SNAPSHOT_CHANGED),
            (Transport::OpenSnapshotChanged,MessageId::DOCUMENTS_REFUSAL_OPEN_SNAPSHOT_CHANGED),
            (Transport::RestoreOperation,MessageId::DOCUMENTS_REFUSAL_RESTORE_OPERATION),
            (Transport::RecoveryGpuChanged,MessageId::DOCUMENTS_REFUSAL_RECOVERY_GPU_CHANGED),
            (Transport::SwitchGpuChanged,MessageId::DOCUMENTS_REFUSAL_SWITCH_GPU_CHANGED),
            (Transport::PaintingUnavailable,MessageId::DOCUMENTS_REFUSAL_PAINTING_UNAVAILABLE),
            (Transport::RecoveryServiceUnavailable,MessageId::DOCUMENTS_REFUSAL_RECOVERY_SERVICE_UNAVAILABLE),
            (Transport::RecoveryInProgress,MessageId::DOCUMENTS_REFUSAL_RECOVERY_IN_PROGRESS),
            (Transport::SwitchOperation,MessageId::DOCUMENTS_REFUSAL_SWITCH_OPERATION),
            (Transport::ChangeInProgress,MessageId::DOCUMENTS_REFUSAL_CHANGE_IN_PROGRESS),
            (Transport::SwitchDialog,MessageId::DOCUMENTS_REFUSAL_SWITCH_DIALOG),
            (Transport::CloseOperation,MessageId::DOCUMENTS_REFUSAL_CLOSE_OPERATION),
            (Transport::SelectedChanged,MessageId::DOCUMENTS_REFUSAL_SELECTED_CHANGED),
            (Transport::OpenOperation,MessageId::DOCUMENTS_REFUSAL_OPEN_OPERATION),
            (Transport::BatchOpening,MessageId::DOCUMENTS_REFUSAL_BATCH_OPENING),
            (Transport::OpenDrawingsOperation,MessageId::DOCUMENTS_REFUSAL_OPEN_DRAWINGS_OPERATION),
        ] { cases.push((DocumentHostErrorCopy::Transport(reason),id,None)); }
        let mut session=UiSession::blank_localized(Recorder::default(),[96,96],Platform::Web,Localizer::shared(UiLanguage::English)).unwrap();
        let checkpoint=session.engine.checkpoint();let document=session.engine.document().clone();
        let rendering=(session.engine.backend().composites,session.engine.backend().dabs,session.engine.backend().snapshot_requests.len());
        for (reason,id,argument) in cases {
            let encoded=serde_json::to_value(&reason).unwrap();
            assert_eq!(serde_json::from_value::<DocumentHostErrorCopy>(encoded).unwrap(),reason);
            session.request_document(DocumentRequest::Open).unwrap();let request=session.files.pending.unwrap();
            session.complete_document_request_failed(request,reason.clone()).unwrap();
            assert!(session.complete_document_request_failed(request,reason.clone()).is_err());
            assert_eq!(session.files.host_error_copy,Some(reason.clone()));
            for language in UiLanguage::ALL {
                session.set_localization(Localizer::shared(language));
                let expected=if let Some(argument)=argument {let mut args=FluentArgs::new();args.set(argument,literal);session.localization().format(id,&args)}else{session.localization().text(id).to_string()};
                assert_eq!(session.state.host_error.as_deref(),Some(expected.as_str()));
                assert_eq!(session.files.host_error_copy,Some(reason.clone()));
                assert_eq!(session.engine.checkpoint(),checkpoint);assert_eq!(session.engine.document(),&document);
                assert_eq!((session.engine.backend().composites,session.engine.backend().dabs,session.engine.backend().snapshot_requests.len()),rendering);
                assert!(!session.state.requests.iter().any(|pending|pending.id==request));
            }
        }
        let diagnostic="{\"document_host_error\":{\"type\":\"transport\",\"reason\":\"switch_dialog\"}} literal 雪";
        session.set_host_error(Some(diagnostic.into()));
        for language in UiLanguage::ALL {session.set_localization(Localizer::shared(language));assert_eq!(session.state.host_error.as_deref(),Some(diagnostic));assert!(session.files.host_error_copy.is_none());}
    }

    #[test]
    fn completed_typed_host_failure_refreshes_and_literal_replacement_clears_its_source() {
        let english=Localizer::shared(UiLanguage::English);
        let japanese=Localizer::shared(UiLanguage::Japanese);
        let mut session=UiSession::blank_localized(Recorder::default(), [256,256], Platform::Windows, english.clone()).unwrap();
        session.request_document(DocumentRequest::Open).unwrap();
        let id=session.files.pending.unwrap();
        let checkpoint=session.engine.checkpoint();let epoch=session.state.document_file.epoch;
        let reason=DocumentHostErrorCopy::Profile(crate::ColorFeatureError::SelectImportedProfile);
        session.complete_document_request_failed(id,reason.clone()).unwrap();
        session.set_localization(japanese.clone());
        assert_eq!(session.state.host_error,Some(reason.message(&japanese)));
        assert_eq!(session.engine.checkpoint(),checkpoint);assert_eq!(session.state.document_file.epoch,epoch);
        assert!(!session.state.requests.iter().any(|request| request.id==id));
        session.set_host_error(Some("literal diagnostic { $name }".into()));
        session.set_localization(english);
        assert_eq!(session.state.host_error.as_deref(),Some("literal diagnostic { $name }"));
    }
    #[test]
    fn document_language_refresh_retains_request_and_saved_name_provenance() {
        let japanese = Localizer::shared(UiLanguage::Japanese);
        let english = Localizer::shared(UiLanguage::English);
        let mut session = UiSession::blank_localized(Recorder::default(), [256, 256], Platform::Gtk, english.clone()).unwrap();
        session.request_save(false).unwrap();
        let id = session.files.pending.unwrap();
        let epoch = session.state.document_file.epoch;
        let checkpoint = session.engine.checkpoint();
        assert!(session.set_localization(japanese.clone()));
        assert_eq!(session.state.document_file.title(), "無題");
        assert_eq!(session.state.document_file.epoch, epoch);
        assert_eq!(session.engine.checkpoint(), checkpoint);
        assert!(matches!(session.document_request(id).unwrap(), DocumentRequest::Save { name, .. } if name == "無題.capy"));
        session.complete_document_request(id, Ok(false)).unwrap();
        session.state.document_file.unsaved_name = Some("Untitled".into());
        layer(&mut session, LayerAction::New { group: false, clipped: false });
        session.request_document_close().unwrap(); session.poll_document_close();
        let id = session.files.pending.unwrap();
        assert!(session.set_localization(english.clone()));
        let mut args = FluentArgs::new(); args.set("name", "Untitled");
        let expected = english.format(MessageId::DOCUMENTS_CLOSE_CONFIRM, &args);
        assert!(matches!(session.document_request(id).unwrap(), DocumentRequest::ConfirmClose { title } if title == &expected));
        assert_eq!(session.state.document_file.title(), "Untitled");
        session.respond_document_close(id, CloseDecision::Cancel).unwrap();
        session.request_save(false).unwrap();
        let id = session.files.pending.unwrap();
        assert!(session.set_localization(japanese));
        assert!(matches!(session.document_request(id).unwrap(), DocumentRequest::Save { name, .. } if name == "Untitled.capy"));
    }

    #[test]
    fn untitled_is_presentation_and_literal_close_names_are_whole_message_arguments() {
        let japanese = Localizer::shared(UiLanguage::Japanese);
        let session = UiSession::blank_localized(Recorder::default(), [256, 256], Platform::Gtk, japanese.clone()).unwrap();
        assert_eq!(session.state().document_file.title(), "無題");
        assert!(session.state().document_file.unsaved_name.is_none());
        assert!(!session.state().document_file.modified);
        let name = "Untitled { $name }「絵」🖌️\u{2068}literal\u{2069}.capy";
        let loc = DocumentLocation { uri: "private:literal".into(), name: name.into() };
        let mut session = UiSession::from_project_localized(Recorder::default(), session.engine.document().clone(), crate::BeginSource::Bound { place: crate::Place::Outside(loc), fingerprint: DestinationFingerprint::read(&b"literal"[..]).unwrap() }, [256, 256], Platform::Gtk, japanese).unwrap();
        layer(&mut session, LayerAction::New { group: false, clipped: false });
        session.request_document_close().unwrap(); session.poll_document_close();
        let HostRequestKind::Document { request: DocumentRequest::ConfirmClose { title } } = &session.state().requests.last().unwrap().kind else { panic!("close request"); };
        assert_eq!(title, &format!("「{name}」の変更を保存しますか？"));
        assert_eq!(session.state().document_file.title(), name);
        let snapshot = serde_json::to_value(&session.state().document_file).unwrap();
        assert!(snapshot.get("untitled").is_none());
        assert_eq!(snapshot["location"]["name"], name);
    }
}


#[cfg(test)]
mod capture_tests {
    use super::*;
    use crate::session::test_support::{session, invoke, Recorder};

    #[test]
    fn saving_during_a_wet_contact_saves_the_refreshed_wash_and_reads_modified_until_undo_returns_to_it() {
        use crate::session::test_support::pen_at;
        let mut s = session(Platform::Gtk);
        s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::WatercolorWash as u32 }).unwrap();
        let target = s.engine.document().working.target.unwrap();
        let root = |s: &UiSession<Recorder>| s.engine.document().target_raster(target).unwrap().identity();
        let request = |s: &UiSession<Recorder>| s.state.requests.iter().find(|r| matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::Save { .. } })).map(|r| r.id);
        let mut now = 0;
        let mut frame = |s: &mut UiSession<Recorder>| { now += 16_000_000; s.frame(now, now).unwrap(); };
        for (sequence, phase, point) in [(1, PenPhase::Down, [100., 100.]), (2, PenPhase::Move, [200., 200.])] {
            pen_at(&mut s, sequence, phase, point);
            frame(&mut s);
        }
        assert!(s.engine.is_wet() && s.engine.has_active_stroke());
        let before = root(&s);
        invoke(&mut s, CommandId::SaveDocument);
        for _ in 0..4 { frame(&mut s); }
        assert!(s.state.document_file.busy && request(&s).is_none(), "Save waits for the accepted Watercolor contact");
        pen_at(&mut s, 3, PenPhase::Up, [200., 200.]);
        pen_at(&mut s, 4, PenPhase::Down, [300., 300.]);
        let mut stroke = before;
        for _ in 0..60 {
            if request(&s).is_some() { break; }
            if root(&s) != before && stroke == before { stroke = root(&s); }
            assert!(stroke == before || !s.engine.has_active_stroke(), "a contact on the wet layer after the request waits for its capture");
            frame(&mut s);
        }
        let id = request(&s).expect("the save reaches the host after its capture");
        let refreshed = root(&s);
        assert!(refreshed != before && refreshed != stroke, "Save captures the wash after the contact's own capture");
        let project = s.capture_project_save(id).unwrap();
        let SourceTarget::Paint(paint) = target else { panic!("paint target") };
        assert_eq!(project.artwork.paint.get(paint).unwrap().raster.identity(), refreshed, "the file holds the pinned refresh");
        frame(&mut s);
        assert!(s.engine.has_active_stroke(), "the waiting contact starts once the capture is pinned");
        pen_at(&mut s, 5, PenPhase::Up, [300., 300.]);
        for _ in 0..30 { frame(&mut s); }
        let fp = DestinationFingerprint::read(&b"wet"[..]).unwrap();
        let loc = DocumentLocation { uri: "file:///wet.capy".into(), name: "wet.capy".into() };
        s.complete_save(id, Some(crate::Place::Outside(loc)), crate::FileOutcome::Verified(fp), None).unwrap();
        assert!(s.state.document_file.modified, "the later contact is newer than the saved capture");
        invoke(&mut s, CommandId::Undo);
        for _ in 0..6 { frame(&mut s); }
        assert_eq!((root(&s), s.engine.checkpoint()), (refreshed, s.saved_checkpoint()), "Undo of the later contact returns to the saved capture");
        assert!(!s.engine.is_wet() && !s.state.document_file.modified, "the handed-over layer shows exactly the saved capture");
        invoke(&mut s, CommandId::Redo);
        for _ in 0..3 { frame(&mut s); }
        assert!(s.engine.checkpoint() != s.saved_checkpoint() && s.state.document_file.modified, "Redo of the later contact reads as modified");
    }

    #[test]
    fn saving_waits_for_watercolor_input_queued_before_it() {
        use crate::session::test_support::pen_at;
        let mut s = session(Platform::Gtk);
        s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::WatercolorWash as u32 }).unwrap();
        let target = s.engine.document().working.target.unwrap();
        let root = |s: &UiSession<Recorder>| s.engine.document().target_raster(target).unwrap().identity();
        let request = |s: &UiSession<Recorder>| s.state.requests.iter().find(|r| matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::Save { .. } })).map(|r| r.id);
        let mut now = 0;
        let mut frame = |s: &mut UiSession<Recorder>| { now += 16_000_000; s.frame(now, now).unwrap(); };
        frame(&mut s);
        let empty = root(&s);
        pen_at(&mut s, 1, PenPhase::Down, [100., 100.]);
        pen_at(&mut s, 2, PenPhase::Move, [200., 200.]);
        invoke(&mut s, CommandId::SaveDocument);
        assert!(request(&s).is_none(), "Save waits for the Watercolor input queued before it");
        pen_at(&mut s, 3, PenPhase::Up, [200., 200.]);
        for _ in 0..60 { if request(&s).is_some() { break; } frame(&mut s); }
        let id = request(&s).expect("the save reaches the host after its capture");
        let project = s.capture_project_save(id).unwrap();
        let SourceTarget::Paint(paint) = target else { panic!("paint target") };
        let saved = project.artwork.paint.get(paint).unwrap().raster.identity();
        assert!(saved != empty && saved == root(&s), "the file holds the queued wash");
        assert_eq!(project.checkpoint.edit_checkpoint, s.engine.checkpoint());
        let fp = DestinationFingerprint::read(&b"queued"[..]).unwrap();
        let loc = DocumentLocation { uri: "file:///queued.capy".into(), name: "queued.capy".into() };
        s.complete_save(id, Some(crate::Place::Outside(loc)), crate::FileOutcome::Verified(fp), None).unwrap();
        assert_eq!(s.saved_checkpoint(), s.engine.checkpoint());
    }

    #[test]
    fn a_saved_wash_reads_modified_once_its_layer_changes_after_the_save() {
        use crate::session::test_support::pen_at;
        for frozen in [false, true] {
            let mut s = session(Platform::Gtk);
            s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::WatercolorWash as u32 }).unwrap();
            let target = s.engine.document().working.target.unwrap();
            let request = |s: &UiSession<Recorder>| s.state.requests.iter().find(|r| matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::Save { .. } })).map(|r| r.id);
            let mut now = 0;
            let mut frame = |s: &mut UiSession<Recorder>| { now += 16_000_000; s.frame(now, now).unwrap(); };
            for (sequence, phase, point) in [(1, PenPhase::Down, [100., 100.]), (2, PenPhase::Move, [200., 200.]), (3, PenPhase::Up, [200., 200.])] {
                pen_at(&mut s, sequence, phase, point);
                frame(&mut s);
            }
            for _ in 0..30 { frame(&mut s); }
            if frozen { s.renderer_mut().wet.quiet.push((target, 1)); }
            for _ in 0..3 { frame(&mut s); }
            let save = |s: &mut UiSession<Recorder>, frame: &mut dyn FnMut(&mut UiSession<Recorder>)| {
                invoke(s, CommandId::SaveDocument);
                for _ in 0..30 { if request(s).is_some() { break; } frame(s); }
                let id = request(s).expect("the save reaches the host after its capture");
                s.capture_project_save(id).unwrap();
                let fp = DestinationFingerprint::read(&b"flow"[..]).unwrap();
                let loc = DocumentLocation { uri: "file:///flow.capy".into(), name: "flow.capy".into() };
                s.complete_save(id, Some(crate::Place::Outside(loc)), crate::FileOutcome::Verified(fp), None).unwrap();
            };
            save(&mut s, &mut frame);
            assert!(!s.state.document_file.modified, "a saved wash with no paint accepted after its capture is not modified");
            if frozen { continue; }
            s.renderer_mut().wet.quiet.push((target, 1));
            for _ in 0..3 { frame(&mut s); }
            assert!(!s.engine.is_wet() && s.state.document_file.modified, "the ended wash differs from the saved capture");
            save(&mut s, &mut frame);
            assert!(!s.state.document_file.modified, "a save after the wash ended holds what the layer shows");
        }
    }

    #[test]
    fn displaced_unsubmitted_refresh_settles_and_unblocks_drawing_switch() {
        use crate::session::test_support::pen_at;
        let mut s = session(Platform::Gtk);
        s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::WatercolorWash as u32 }).unwrap();
        let a_target = s.engine.document().working.target.unwrap();
        let mut now = 0;
        let mut frame = |s: &mut UiSession<Recorder>| { now += 16_000_000; s.frame(now, now).unwrap(); };
        frame(&mut s);

        s.renderer_mut().hold_captures = true;
        for (seq, phase, pt) in [(1, PenPhase::Down, [100., 100.]), (2, PenPhase::Move, [180., 180.]), (3, PenPhase::Up, [180., 180.])] {
            pen_at(&mut s, seq, phase, pt);
            frame(&mut s);
        }
        for _ in 0..8 { frame(&mut s); }
        let a_wash = s.engine.document().target_raster(a_target).unwrap().clone();
        assert!(a_wash.try_data().is_none());

        invoke(&mut s, CommandId::AddLayer);
        let b_target = s.engine.document().working.target.unwrap();
        assert_ne!(b_target, a_target);
        for (seq, phase, pt) in [(10, PenPhase::Down, [120., 120.]), (11, PenPhase::Move, [200., 200.]), (12, PenPhase::Up, [200., 200.])] {
            pen_at(&mut s, seq, phase, pt);
            frame(&mut s);
        }
        for _ in 0..8 { frame(&mut s); }
        let b_wash = s.engine.document().target_raster(b_target).unwrap().clone();
        let _ = b_wash.publish(Ok(Default::default()));
        assert!(a_wash.try_data().is_none() && b_wash.host_backed());

        invoke(&mut s, CommandId::ClearLayer);
        assert!(s.engine.wet_refresh_pending());
        assert!(s.engine.document().target_raster(b_target).unwrap().try_data().is_none());

        s.renderer_mut().wet.unowned.push(a_target);
        s.renderer_mut().hold_captures = false;
        for _ in 0..4 { frame(&mut s); }
        assert!(!s.engine.wet_refresh_pending(), "displaced unsubmitted refresh must settle");
        assert!(s.deferred_edits.is_empty(), "deferred ClearLayer settles instead of hanging");
        assert!(s.painted_for_switch(true), "drawing switch is not blocked after displaced refresh fails");
    }

    #[test]
    fn failed_renderer_source_only_save_acknowledges_the_durable_capture() {
        let mut session = session(Platform::Gtk);
        invoke(&mut session, CommandId::AddLayer);
        session.frame(0, 0).unwrap();
        session.suspend_renderer().unwrap();
        invoke(&mut session, CommandId::SaveDocument);
        let request = session.files.pending.unwrap();
        let location = DocumentLocation { uri: "private:source-only".into(), name: "source-only.capy".into() };
        let capture = session.capture_project_save(request).unwrap();
        assert_eq!(capture.checkpoint.owner, session.engine.document().owner);
        assert_eq!(capture.checkpoint.edit_checkpoint, session.engine.checkpoint());
        let cancelled = std::sync::atomic::AtomicBool::new(false);
        let package = layer_core::package::codec::PreparedPackage::prepare(&capture, None, &cancelled).unwrap();
        assert_eq!(package.preview_status, layer_core::package::codec::PreviewStatus::Unavailable);
        assert!(session.state.document_file.modified);
        let mut bytes = Vec::new(); package.write(&mut bytes, &cancelled).unwrap();
        assert!(!bytes.is_empty());
        let fp = DestinationFingerprint::read(&bytes[..]).unwrap();
        session.complete_save(request, Some(crate::Place::Outside(location.clone())), crate::FileOutcome::Verified(fp), None).unwrap();
        assert!(!session.state.document_file.modified);
        assert_eq!(session.state.document_file.location, Some(location));
    }

    #[test]
    fn export_and_workflow_capture_actual_phases_without_authoring_them() {
        let mut session = session(Platform::Gtk);
        crate::session::test_support::insert_effect(&mut session, "domain_warp");
        let occurrence = session.engine.document().working.occurrence.unwrap();
        let effect = session.engine.document().scene().effect_handle(occurrence).unwrap();
        let layer = occurrence_token(occurrence);
        session.dispatch(UiAction::Effect { action: EffectAction::Set { layer, key: "animate".into(), value: layer_core::EffectValue::Toggle(true) } }).unwrap();
        session.dispatch(UiAction::Effect { action: EffectAction::Set { layer, key: "speed".into(), value: layer_core::EffectValue::Number(1.) } }).unwrap();
        session.engine.render_frame_at(1_000_000_000).unwrap();
        session.engine.render_frame_at(2_000_000_000).unwrap();
        session.dispatch(UiAction::Effect { action: EffectAction::Set { layer, key: "speed".into(), value: layer_core::EffectValue::Number(0.5) } }).unwrap();
        session.engine.render_frame_at(2_000_000_000).unwrap();
        let authored = session.engine.document().output().context.clone();
        let checkpoint = session.engine.checkpoint();
        let context = layer_core::EvaluationContext { elapsed: 3.5, phases: vec![(effect, 2.25)].into() };
        session.engine.render_frame_at(4_500_000_000).unwrap();
        invoke(&mut session, CommandId::ExportDocument);
        let request = session.files.pending.unwrap();
        let export = session.capture_project_export(request).unwrap();
        assert_eq!(export.output().context, context);
        assert_eq!(export.output().context.elapsed, 3.5);
        assert_eq!(session.engine.document().output().context, authored);
        assert_eq!(session.engine.checkpoint(), checkpoint);
        session.complete_document_request(request, Ok(false)).unwrap();
        invoke(&mut session, CommandId::AssignProfile);
        let request = session.files.pending.unwrap();
        let workflow = crate::ColorWorkflow::begin(&session, request).unwrap();
        assert_eq!(workflow.context, context);
        assert_eq!(workflow.original.output().context, authored);
        session.engine.render_frame_at(10_000_000_000).unwrap();
        assert_eq!(workflow.context, context);
        assert_eq!(session.engine.document().output().context, authored);
        assert_eq!(session.engine.checkpoint(), checkpoint);
    }

    #[test]
    fn fresh_editable_open_initializes_working_target_without_resetting_parked_state() {
        let initial = layer_core::Document::new(layer_core::PortableId::random(), 32, 24, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let neutral = layer_core::Document::from_artwork(initial.artwork.clone()).unwrap();
        assert!(neutral.working.occurrence.is_none());
        let opened = UiSession::from_project(Recorder::default(), neutral.clone(), crate::BeginSource::Clean, [128, 128], Platform::Gtk).unwrap();
        assert_eq!(opened.engine.document().working.occurrence, initial.working.occurrence);
        assert_eq!(opened.engine.document().working.target, initial.working.target);
        assert_eq!(opened.engine.document().working.layer_selection, initial.working.layer_selection);
        assert_eq!(opened.engine.document().working.layer_anchor, initial.working.layer_anchor);
        assert_eq!(opened.state.layers.iter().filter(|row| row.selected).count(), 1);
        assert_eq!(opened.engine.document().working.generation, 0);
        assert_eq!(opened.engine.checkpoint(), 0);
        crate::session::test_support::assert_live_artwork_eq(opened.engine.document(), &neutral);
        let mut parked = initial;
        parked.working.generation = 1;
        parked.working.occurrence = None;
        parked.working.target = None;
        parked.working.selection = Some(crate::session::test_support::rectangle([1., 2., 6., 8.]));
        let working = parked.working.clone();
        let restored = UiSession::from_project(Recorder::default(), parked.clone(), crate::BeginSource::Clean, [128, 128], Platform::Gtk).unwrap();
        assert_eq!(restored.engine.document().working, working);
        assert_eq!(restored.engine.checkpoint(), 0);
        crate::session::test_support::assert_live_artwork_eq(restored.engine.document(), &parked);
        let mut unchecked = opened.engine.document().clone();
        unchecked.working.layer_selection.clear();
        unchecked.working.generation = 1;
        let working = unchecked.working.clone();
        let restored = UiSession::from_project(Recorder::default(), unchecked, crate::BeginSource::Clean, [128, 128], Platform::Gtk).unwrap();
        assert_eq!(restored.engine.document().working, working);
        assert!(restored.state.layers.iter().all(|row| !row.selected));
    }

    #[test]
    fn foreign_capture_completion_cannot_acknowledge_a_save() {
        let mut session = session(Platform::Gtk);
        invoke(&mut session, CommandId::AddLayer);
        invoke(&mut session, CommandId::SaveDocument);
        let request = session.files.pending.unwrap();
        session.capture_project_save(request).unwrap();
        let saved = session.saved_checkpoint();
        session.files.saving.save.as_mut().unwrap().capture.as_mut().unwrap().owner += 1;
        let fp = DestinationFingerprint::read(&b"foreign"[..]).unwrap();
        let loc = DocumentLocation { uri: "private:foreign".into(), name: "foreign.capy".into() };
        assert!(session.complete_save(request, Some(crate::Place::Outside(loc)), crate::FileOutcome::Verified(fp), None).is_err());
        assert_eq!(session.saved_checkpoint(), saved);
        assert!(session.state.document_file.modified);
        assert!(session.state.document_file.location.is_none());
        assert!(session.files.saving.active_save_for(request).is_some());
        session.complete_document_request(request, Ok(false)).unwrap();
    }
}

#[cfg(test)]
mod export_again_tests {
    use super::*;
    use crate::session::test_support::{Recorder, layer};

    fn session() -> UiSession<Recorder> {
        UiSession::blank(Recorder::default(), [256,256], Platform::Gtk).unwrap()
    }
    fn location(name: &str) -> DocumentLocation {
        DocumentLocation { uri: format!("private:export:{name}"), name: name.into() }
    }
    fn request(session: &mut UiSession<Recorder>, again: bool) -> (u32,u64) {
        session.dispatch(UiAction::Invoke { command: if again { CommandId::ExportAgain } else { CommandId::ExportDocument } }).unwrap();
        let id=session.files.pending.unwrap();
        let DocumentRequest::Export {owner,..}=session.document_request(id).unwrap() else {panic!("export request")};
        (id,*owner)
    }
    fn prepare(session: &mut UiSession<Recorder>, id:u32, owner:u64, destination:DocumentLocation) {
        session.dispatch(UiAction::PrepareExport {id,owner,recipe:ExportRecipe::web_share(),location:destination}).unwrap();
    }
    fn publish(session:&mut UiSession<Recorder>, destination:DocumentLocation) {
        let (id,owner)=request(session,false);
        prepare(session,id,owner,destination);
        session.complete_document_request(id,Ok(true)).unwrap();
    }

    #[test]
    fn a_gallery_drawing_is_titled_by_its_name_and_an_opened_file_keeps_its_file_name() {
        let app = session();
        let mut file = app.state.document_file.clone();
        let titles = |file: &DocumentFileState| [file.title().to_owned(), crate::DocumentTabLabel::new(7, file, app.localization()).title];
        file.location = Some(location("Harbour.CAPY"));
        assert_eq!(titles(&file), ["Harbour.CAPY"; 2]);
        for (name, title) in [("Untitled 1.capy", "Untitled 1"), ("Sea/Harbour.CAPY", "Harbour")] {
            file.origin = DocumentOrigin::Gallery { folder: crate::gallery::FolderId::primary(), entry: crate::gallery::GalleryEntryId(name.into()) };
            for path in [Some(location(name.rsplit('/').next().unwrap())), None] {
                file.location = path;
                assert_eq!(titles(&file), [title; 2], "{:?}", file.location);
            }
        }
    }

    #[test]
    fn export_again_remembers_only_success_and_never_acknowledges_saved_artwork() {
        let mut app=session();
        layer(&mut app,LayerAction::New {group:false,clipped:false});
        let checkpoint=app.engine.checkpoint();let saved=app.saved_checkpoint();
        let (id,owner)=request(&mut app,false);
        prepare(&mut app,id,owner,location("first.png"));
        assert!(app.files.last_export.is_none());assert!(app.state.document_file.export_uri.is_none());
        app.complete_document_request(id,Ok(true)).unwrap();
        let remembered=app.files.last_export.clone().unwrap();
        assert_eq!(remembered.location,location("first.png"));
        for result in [Ok(false),Err("private write failed".into())] {
            let (id,owner)=request(&mut app,false);
            prepare(&mut app,id,owner,location("cancelled.png"));
            app.complete_document_request(id,result).unwrap();
            assert_eq!(app.files.last_export.as_ref(),Some(&remembered));
            assert_eq!(app.state.document_file.export_uri.as_deref(),Some("private:export:first.png"));
        }
        assert_eq!(app.engine.checkpoint(),checkpoint);assert_eq!(app.saved_checkpoint(),saved);
        assert!(app.state.document_file.modified);
    }

    #[test]
    fn export_again_captures_fresh_artwork_with_the_concrete_recipe_and_target() {
        let mut app=session();
        let (id,owner)=request(&mut app,false);
        let original=app.capture_project_export(id).unwrap();
        prepare(&mut app,id,owner,location("drawing.png"));app.complete_document_request(id,Ok(true)).unwrap();
        layer(&mut app,LayerAction::New {group:false,clipped:false});
        let (id,_)=request(&mut app,true);
        let DocumentRequest::Export {repeat:Some(repeat),name,..}=app.document_request(id).unwrap() else {panic!("repeat")};
        assert_eq!(repeat.recipe,ExportRecipe::web_share());assert_eq!(repeat.location,location("drawing.png"));assert_eq!(name,"drawing.png");
        let fresh=app.capture_project_export(id).unwrap();
        assert_ne!(fresh.capture.checkpoint.edit_checkpoint,original.capture.checkpoint.edit_checkpoint);
        assert_ne!(fresh.capture.artwork.occurrences.len(),original.capture.artwork.occurrences.len());
        app.complete_document_request(id,Ok(false)).unwrap();
        assert_eq!(app.files.last_export.as_ref().unwrap().location,location("drawing.png"));
    }

    #[test]
    fn psd_export_again_remembers_report_and_detects_new_losses_and_psb_switch() {
        let mut app = session();
        let (id, owner) = request(&mut app, false);
        let psd_recipe = ExportRecipe::web_share()
            .draft_canonical(ExportDraftAction::Format(ExportFormat::Psd))
            .recipe;
        let first_report = layer_psd::ExportReport {
            items: vec![layer_psd::ExportChangeItem {
                kind: layer_psd::ExportChangeKind::LinearBlendSpace,
                layer_id: None,
                layer_name: None,
            }],
            use_psb: false,
            estimated_bytes: 1024,
        };
        app.prepare_export_with_psd_report(
            id,
            owner,
            psd_recipe.clone(),
            location("art.psd"),
            Some(first_report.clone()),
        )
        .unwrap();
        app.complete_document_request(id, Err("disk full".into())).unwrap();
        assert!(app.files.last_export.is_none());

        let (id, owner) = request(&mut app, false);
        app.prepare_export_with_psd_report(
            id,
            owner,
            psd_recipe.clone(),
            location("art.psd"),
            Some(first_report.clone()),
        )
        .unwrap();
        app.complete_document_request(id, Ok(true)).unwrap();
        let remembered = app.files.last_export.as_ref().unwrap();
        assert_eq!(remembered.psd_report.as_ref(), Some(&first_report));

        let same_check = check_psd_export_repeat(remembered.psd_report.as_ref(), &first_report);
        assert!(!same_check.needs_confirmation());

        let with_new_vector = layer_psd::ExportReport {
            items: vec![
                first_report.items[0].clone(),
                layer_psd::ExportChangeItem {
                    kind: layer_psd::ExportChangeKind::VectorAsPixels,
                    layer_id: Some(PortableId::random()),
                    layer_name: Some("Lines".into()),
                },
            ],
            use_psb: false,
            estimated_bytes: 2048,
        };
        let new_loss_check =
            check_psd_export_repeat(remembered.psd_report.as_ref(), &with_new_vector);
        assert!(new_loss_check.needs_confirmation());
        assert_eq!(new_loss_check.new_losses.len(), 1);
        assert!(!new_loss_check.extension_changed);

        let psb_report = layer_psd::ExportReport {
            items: first_report.items.clone(),
            use_psb: true,
            estimated_bytes: layer_psd::PSD_MAX_FILE_BYTES + 1,
        };
        let psb_check = check_psd_export_repeat(remembered.psd_report.as_ref(), &psb_report);
        assert!(psb_check.needs_confirmation());
        assert!(psb_check.extension_changed);
    }

    #[test]
    fn export_repeat_ignores_unknown_future_psd_report_change_kind() {
        let repeat = ExportRepeat {
            recipe: ExportRecipe::web_share()
                .draft_canonical(ExportDraftAction::Format(ExportFormat::Psd))
                .recipe,
            location: location("art.psd"),
            psd_report: None,
        };
        let mut value = serde_json::to_value(&repeat).unwrap();
        value["psd_report"] = serde_json::json!({
            "items": [{ "kind": { "type": "future_change_kind_v99" } }],
            "use_psb": false,
            "estimated_bytes": 512
        });
        let decoded: ExportRepeat = serde_json::from_value(value).unwrap();
        assert_eq!(decoded.recipe, repeat.recipe);
        assert_eq!(decoded.location, repeat.location);
        assert!(decoded.psd_report.is_none());
    }

    #[test]
    fn export_again_rejects_stale_owner_and_activation_without_replacing_success() {
        for prepared in [false,true] {
            let mut app=session();publish(&mut app,location("accepted.png"));
            let remembered=app.files.last_export.clone();
            let (id,owner)=request(&mut app,false);
            assert!(app.prepare_export(id,owner.wrapping_add(1),ExportRecipe::web_share(),location("wrong.png")).is_err());
            if prepared {prepare(&mut app,id,owner,location("stale.png"));}
            let other=session();app.inherit_window_state(&other).unwrap();
            if prepared {assert!(app.complete_document_request(id,Ok(true)).is_err());}
            else {assert!(app.prepare_export(id,owner,ExportRecipe::web_share(),location("stale.png")).is_err());}
            assert_eq!(app.files.last_export,remembered);assert_eq!(app.files.pending,Some(id));
        }
    }

    #[test]
    fn export_again_memory_belongs_to_the_drawing_across_parking_and_renderer_replacement() {
        let mut first=session();let mut second=session();
        publish(&mut first,location("first.png"));publish(&mut second,location("second.png"));
        first.frame(0,0).unwrap();first.park_document().unwrap();
        first.inherit_window_state(&second).unwrap();first.replace_renderer(Recorder::default()).unwrap();
        assert_eq!(first.files.last_export.as_ref().unwrap().location,location("first.png"));
        assert_eq!(second.files.last_export.as_ref().unwrap().location,location("second.png"));
        let fresh=UiSession::new(Recorder::default(),first.engine.document().clone(),[256,256],Platform::Gtk).unwrap();
        assert!(fresh.files.last_export.is_none());assert!(fresh.state.document_file.export_uri.is_none());
    }

    #[test]
    fn export_again_cannot_publish_over_the_editable_master() {
        let master=location("master.capy");
        let mut app=UiSession::from_project(Recorder::default(), session().engine.document().clone(), crate::BeginSource::Bound { place: crate::Place::Outside(master.clone()), fingerprint: DestinationFingerprint::read(&b"master"[..]).unwrap() }, [256,256], Platform::Gtk).unwrap();
        let (id,owner)=request(&mut app,false);
        assert!(app.prepare_export(id,owner,ExportRecipe::web_share(),master).is_err());
        assert!(app.files.pending_export.is_none());assert!(app.files.last_export.is_none());
        app.complete_document_request(id,Ok(false)).unwrap();
    }
}

#[cfg(test)]
mod close_tests {
    use super::*;
    use crate::session::test_support::{Recorder, layer};

    fn session() -> UiSession<Recorder> {
        let mut session = UiSession::blank_localized(Recorder::default(), [256, 256], Platform::Gtk, Localizer::shared(UiLanguage::English)).unwrap();
        layer(&mut session, LayerAction::New { group: false, clipped: false });
        session
    }

    fn prompt(session: &UiSession<Recorder>) -> Option<u32> { pending_close_confirm(&session.state.requests).map(|(id, _)| id) }

    #[test]
    fn rec_6_a_discard_answered_after_a_later_edit_keeps_the_drawing() {
        let mut session = session();
        session.request_document_close().unwrap(); session.poll_document_close();
        let asked = prompt(&session).unwrap();
        layer(&mut session, LayerAction::New { group: false, clipped: false });
        session.respond_document_close(asked, CloseDecision::Discard).unwrap();
        let file = &session.state.document_file;
        assert!(!file.close_ready && file.modified, "the later edit is kept");
        assert_eq!(session.state.host_error.as_deref(), Some(DocumentTransportRefusal::SnapshotChanged.message(session.localization()).as_ref()));
        session.request_document_close().unwrap(); session.poll_document_close();
        session.respond_document_close(prompt(&session).unwrap(), CloseDecision::Discard).unwrap();
        assert!(session.state.document_file.close_ready, "a Discard answered for the current drawing closes it");
    }

    #[test]
    fn rec_6_closing_while_an_older_checkpoint_saves_asks_again_about_later_edits() {
        let mut session = session();
        session.dispatch(UiAction::Invoke { command: CommandId::SaveDocument }).unwrap();
        let saving = session.state.requests.iter().find(|r| matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::Save { .. } })).unwrap().id;
        session.capture_project_save(saving).unwrap();
        layer(&mut session, LayerAction::New { group: false, clipped: false });
        session.request_document_close().unwrap(); session.poll_document_close();
        assert!(!session.state.document_file.close_ready && prompt(&session).is_none(), "the close waits for the save");
        let fp = DestinationFingerprint::read(&b"older"[..]).unwrap();
        let loc = DocumentLocation { uri: "file:///older.capy".into(), name: "older.capy".into() };
        session.complete_save(saving, Some(crate::Place::Outside(loc)), crate::FileOutcome::Verified(fp), None).unwrap();
        session.poll_document_close();
        let file = &session.state.document_file;
        assert!(file.modified && !file.close_ready, "the save covers only its own checkpoint");
        assert_eq!(file.location.as_ref().map(|location| location.name.as_str()), Some("older.capy"));
        assert!(prompt(&session).is_some(), "the close asks about the later edit");
    }

    #[test]
    fn plain_and_mode_saves_keep_changed_previews_dirty_and_match_lost_then_apply() {
        use crate::{ColorAction, ColorContactKind, ColorContactScope, ColorWheelPart, ContactId, ContactPhase, ControlInput, ControlSurface, FigurePaint, FigureShape, LayerCanvasTool};
        let loc = DocumentLocation { uri: "file:///preview-save.capy".into(), name: "preview-save.capy".into() };
        let verified = |s: &mut UiSession<Recorder>, id| {
            let written = DestinationFingerprint::read(&b"preview-save"[..]).unwrap();
            s.complete_save(id, Some(crate::Place::Outside(loc.clone())), crate::FileOutcome::Verified(written), None).unwrap();
        };
        let cid = |stream, n| ContactId::new(stream, std::num::NonZeroU64::new(n).unwrap());
        let pen_at = |s: &UiSession<Recorder>, phase, x, y, seq| layer_engine::PenEvent {
            surface_position: layer_core::Point { x, y },
            ..crate::session::test_support::event(s, seq, phase, 0.8)
        };

        let mark_clean = |s: &mut UiSession<Recorder>| {
            s.dispatch(UiAction::Invoke { command: CommandId::SaveDocument }).unwrap();
            let id = s.state.requests.last().unwrap().id;
            s.capture_project_save(id).unwrap();
            verified(s, id);
            assert!(!s.state.document_file.modified);
        };
        let mut rs = UiSession::blank_localized(Recorder::default(), [256, 256], Platform::Gtk, Localizer::shared(UiLanguage::English)).unwrap();
        rs.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
        rs.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Ruler { kind: crate::RulerKind::Symmetry } } }).unwrap();
        mark_clean(&mut rs);
        let original_angle = rs.selected_ruler().unwrap().geometry;
        let original_artwork = rs.engine.document().artwork.clone();

        let down = rs.dispatch(UiAction::ToolSettingContact { id: "ruler_angle".into(), phase: ContactPhase::Down, value: Some(0.5), gesture_id: 0 }).unwrap();
        assert!(rs.state.document_file.modified, "changed ruler preview marks document modified");
        assert_ne!(down.regions & regions::DOCUMENT, 0);
        rs.dispatch(UiAction::Invoke { command: CommandId::SaveDocument }).unwrap();
        let save_id = rs.state.requests.last().unwrap().id;
        let captured = rs.capture_project_save(save_id).unwrap();
        assert_eq!(*captured.artwork, original_artwork, "plain Save captures committed ruler");
        verified(&mut rs, save_id);
        assert!(rs.state.document_file.modified, "completing plain Save keeps changed ruler preview dirty");
        let cancel = rs.dispatch(UiAction::ToolSettingContact { id: "ruler_angle".into(), phase: ContactPhase::Cancel, value: None, gesture_id: 0 }).unwrap();
        assert_ne!(cancel.regions & regions::DOCUMENT, 0);
        assert!(!rs.state.document_file.modified, "Cancel restores prior cleanliness");
        rs.dispatch(UiAction::ToolSettingContact { id: "ruler_angle".into(), phase: ContactPhase::Down, value: Some(0.5), gesture_id: 0 }).unwrap();
        rs.dispatch(UiAction::ToolSettingContact { id: "ruler_angle".into(), phase: ContactPhase::Up, value: Some(0.5), gesture_id: 0 }).unwrap();
        assert!(rs.state.document_file.modified, "Up commits ruler edit and keeps document modified");
        assert_ne!(rs.selected_ruler().unwrap().geometry, original_angle);

        let setup_vector = || {
            let mut s = UiSession::blank_localized(Recorder::default(), [256, 256], Platform::Gtk, Localizer::shared(UiLanguage::English)).unwrap();
            s.dispatch(UiAction::Layer { action: LayerAction::NewVector }).unwrap();
            s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Rectangle, paint: FigurePaint::Outline } } }).unwrap();
            s.pen(pen_at(&s, layer_engine::PenPhase::Down, 40., 40., 1));
            s.pen(pen_at(&s, layer_engine::PenPhase::Move, 140., 140., 2));
            s.pen(pen_at(&s, layer_engine::PenPhase::Up, 140., 140., 3));
            s.frame(16_000_000, 16_000_000).unwrap();
            s.dispatch(UiAction::Invoke { command: CommandId::Move }).unwrap();
            s.pen(pen_at(&s, layer_engine::PenPhase::Down, 40., 40., 4));
            s.pen(pen_at(&s, layer_engine::PenPhase::Up, 40., 40., 5));
            s.frame(32_000_000, 32_000_000).unwrap();
            mark_clean(&mut s);
            s
        };
        let mut vs = setup_vector();
        let before_width_rev = vs.engine.document().revision;
        let wd = vs.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(24.0), gesture_id: 0 }).unwrap();
        assert!(vs.state.document_file.modified, "vector outline width scrub marks document modified");
        assert_ne!(wd.regions & regions::DOCUMENT, 0);
        vs.dispatch(UiAction::Invoke { command: CommandId::SaveDocument }).unwrap();
        let vs_id = vs.state.requests.last().unwrap().id;
        let vs_cap = vs.capture_project_save(vs_id).unwrap();
        assert_eq!(vs_cap.checkpoint.edit_checkpoint, vs.saved_checkpoint());
        assert_eq!(vs.engine.document().revision, before_width_rev);
        verified(&mut vs, vs_id);
        assert!(vs.state.document_file.modified, "plain Save keeps vector width preview dirty");
        vs.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Cancel, value: None, gesture_id: 0 }).unwrap();
        assert!(!vs.state.document_file.modified, "Cancel restores vector document cleanliness");

        let scope = ColorContactScope::new(1, vs.color_edit_context(), ColorContactKind::Wheel).with_contact(Some(cid(88, 1)));
        let cd = vs.dispatch(UiAction::ScopedColorContact {
            scope, phase: ContactPhase::Down,
            action: Some(ColorAction::PickWheel { part: ColorWheelPart::Field, point: [92., 62.], size: 160. }),
        }).unwrap();
        assert!(vs.state.document_file.modified, "vector color restyle scrub marks document modified");
        assert_ne!(cd.regions & regions::DOCUMENT, 0);
        vs.dispatch(UiAction::Invoke { command: CommandId::SaveDocument }).unwrap();
        let vc_id = vs.state.requests.last().unwrap().id;
        vs.capture_project_save(vc_id).unwrap();
        verified(&mut vs, vc_id);
        assert!(vs.state.document_file.modified, "plain Save keeps vector color preview dirty");
        let cc = vs.dispatch(UiAction::ScopedColorContact { scope, phase: ContactPhase::Cancel, action: None }).unwrap();
        assert_ne!(cc.regions & regions::DOCUMENT, 0);
        assert!(!vs.state.document_file.modified, "Cancel restores cleanliness after vector color scrub");

        let setup_mode = || {
            let mut s = UiSession::blank_localized(Recorder::default(), [256, 256], Platform::Gtk, Localizer::shared(UiLanguage::English)).unwrap();
            s.dispatch(UiAction::Invoke { command: CommandId::Crop }).unwrap();
            s.frame(16_000_000, 16_000_000).unwrap();
            let color_id = cid(90, 1);
            let scope = ColorContactScope::new(9, s.color_edit_context(), ColorContactKind::Wheel).with_contact(Some(color_id));
            s.dispatch(UiAction::ScopedColorContact {
                scope, phase: ContactPhase::Down,
                action: Some(ColorAction::PickWheel { part: ColorWheelPart::Field, point: [90., 60.], size: 160. }),
            }).unwrap();
            let crop_ref = s.test_controls().find_action(ControlSurface::ToolPanel, &UiAction::ToolSettingContact {
                id: "crop_width".into(), phase: ContactPhase::Down, value: None, gesture_id: 0,
            }).unwrap();
            let crop_id = cid(91, 1);
            assert!(s.dispatch(ControlInput::down(crop_ref, crop_id, 0, UiAction::ToolSettingContact {
                id: "crop_width".into(), phase: ContactPhase::Down, value: Some(600.0), gesture_id: 0,
            })).unwrap().control_admitted);
            (s, color_id, crop_id)
        };
        for (cmd, succeed) in [
            (CommandId::SaveDocument, true),
            (CommandId::SaveDocument, false),
            (CommandId::SaveDocumentAs, true),
            (CommandId::SaveDocumentAs, false),
        ] {
            let (mut direct, color_a, crop_a) = setup_mode();
            let (mut baseline, color_b, crop_b) = setup_mode();

            direct.dispatch(UiAction::Invoke { command: cmd }).unwrap();
            assert!(!direct.has_active_contact(crop_a), "{cmd:?} finished DRAWING crop_width");
            assert!(direct.has_active_contact(color_a), "{cmd:?} preserved held COLOR contact");

            baseline.dispatch(ControlInput::lost(crop_b)).unwrap();
            baseline.dispatch(UiAction::Invoke { command: CommandId::ApplyTransform }).unwrap();
            baseline.dispatch(UiAction::Invoke { command: cmd }).unwrap();
            assert!(baseline.has_active_contact(color_b));

            let id_a = direct.state.requests.last().unwrap().id;
            let id_b = baseline.state.requests.last().unwrap().id;
            let cap_a = direct.capture_project_save(id_a).unwrap();
            let cap_b = baseline.capture_project_save(id_b).unwrap();
            let shape = |art: &layer_core::Artwork| (
                art.compositions.iter().map(|(_, _, c)| c.size).collect::<Vec<_>>(),
                art.occurrences.iter().map(|(_, _, o)| o.offset).collect::<Vec<_>>(),
            );
            assert_eq!(direct.engine.document().composition().size[0], 600);
            assert_eq!(shape(&cap_a.artwork), shape(&cap_b.artwork), "{cmd:?} matches Lost then Apply");

            for (s, id) in [(&mut direct, id_a), (&mut baseline, id_b)] {
                if succeed { verified(s, id); } else { s.complete_document_request(id, Err("disk full".into())).unwrap(); }
            }
            assert_eq!(direct.state.document_file.modified, baseline.state.document_file.modified, "{cmd:?} succeed={succeed}");
            assert_eq!(direct.state.document_file.modified, !succeed, "{cmd:?} succeed={succeed}");
        }
    }
}
