pub mod conflicts;
pub mod import_batch;
pub mod naming;
pub mod starter;
pub mod trash;

#[cfg(test)]
mod tests;

pub use conflicts::{FileObservation, OpenConflictAction, resolve_open_conflict};
pub use import_batch::{
    GALLERY_IMPORT_SUMMARY_COLLAPSED_LIMIT, GALLERY_IMPORT_SUMMARY_DIALOG_SIZE,
    GalleryImportBatchResult, GalleryImportFileKind, GalleryImportFileOutcome,
    GalleryImportGroupKind, GalleryImportProgressState, GalleryImportProgressView,
    GalleryImportSummaryGroupView, GalleryImportSummaryItemView, GalleryImportSummaryState,
    GalleryImportSummaryView, MAX_SEEN_IMPORT_REPORTS, MAX_SEEN_IMPORT_REPORTS_BYTES,
    SeenImportReports, classify_import_file_kind, is_system_import_file, listed_import_kind,
};
pub use naming::{
    MAX_FOLDER_DEPTH, MAX_LISTED_FOLDERS, MAX_NAME_BYTES, NameError, capy_file_stem, conflict_copy_name,
    default_stack_name, is_forbidden_char, is_listed_folder, is_reserved_windows_name, next_untitled_name,
    next_untitled_number, sanitize_name, stack_join, stack_leaf, stack_parent, stack_rebase, stack_within,
    unique_name, validate_drawing_name, validate_name, validate_stack_name, validate_stack_path,
};
pub use starter::{STARTER_DRAWINGS, StarterDrawing};
pub use trash::{
    GALLERY_TRASH_DIR, GALLERY_TRASH_META_FILE, GALLERY_TRASH_RETENTION_DAYS,
    GALLERY_TRASH_RETENTION_MS, TrashIndex, TrashRecord, expired_trash_files, restore_target,
};

use crate::{ContextMenu, ContextMenuItem, FluentArgs, Localizer, MessageId, Platform, UiAction};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU64;
use std::sync::Arc;

pub const GALLERY_FOLDER_NAME: &str = "Capy Canvas";
pub const SIDEBAR_WIDTH: f32 = 248.0;
pub const SIDEBAR_MIN_WIDTH: f32 = 224.0;
pub const SIDEBAR_MAX_WIDTH: f32 = 400.0;
pub const STACK_CARDS: usize = 3;
pub const THUMB_PREFETCH_LIMIT: usize = 96;

pub fn sidebar_width(saved: Option<f32>) -> f32 {
    saved.filter(|width| width.is_finite()).map_or(SIDEBAR_WIDTH, |width| width.clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH))
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct FolderId(pub String);

impl FolderId {
    pub fn primary() -> Self {
        Self("primary".into())
    }

    pub fn fallback() -> Self {
        Self("fallback".into())
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.0.is_empty()
            || self.0.len() > 128
            || self.0.chars().any(char::is_control)
            || self.0.contains('/')
            || self.0.contains('\\')
        {
            return Err("Invalid gallery folder identity".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderRole {
    Primary,
    Fallback,
    Custom,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct GalleryEntryId(pub String);

impl GalleryEntryId {
    pub fn new(relative: impl Into<String>) -> Result<Self, String> {
        let id = Self(relative.into());
        id.validate()?;
        Ok(id)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.0.is_empty()
            || self.0.len() > 1024
            || self.0.starts_with('/')
            || self.0.ends_with('/')
            || self.0.contains('\\')
            || self.0.contains('\0')
            || self.0.chars().any(char::is_control)
            || self.0.split('/').any(|part| part.is_empty() || part == "." || part == "..")
        {
            return Err("Invalid gallery entry identity".into());
        }
        Ok(())
    }

    pub fn file_name(&self) -> &str {
        self.0.rsplit('/').next().unwrap_or(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct GalleryRef {
    pub folder: FolderId,
    pub entry: GalleryEntryId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DrawingKey(NonZeroU64);
impl DrawingKey {
    pub const fn new(raw: u64) -> Option<Self> { match NonZeroU64::new(raw) { Some(v) => Some(Self(v)), None => None } }
    pub const fn get(self) -> u64 { self.0.get() }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GalleryFlightDirection { Open, Close }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GalleryFlightPhase { Pending, Adopted, Refused, Failed }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GalleryFlightTarget { Card(DrawingKey), FirstSlot(DrawingKey), Missing, LiveCanvas }
impl GalleryFlightTarget {
    pub const fn key(self) -> Option<DrawingKey> {
        match self { Self::Card(k) | Self::FirstSlot(k) => Some(k), Self::Missing | Self::LiveCanvas => None }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GalleryFlight {
    pub serial: u64, pub dispatch_seq: Option<u64>, pub direction: GalleryFlightDirection,
    pub target: GalleryFlightTarget, pub phase: GalleryFlightPhase,
    pub whole: Option<u64>, pub capture_pending: bool,
    pub canvas_size: Option<[u32; 2]>, pub paper_color: Option<[f32; 4]>, pub instance: Option<u64>,
    pub ready: bool, pub interrupted: bool,
}

impl GalleryFlight {
    pub const fn new(serial: u64, dispatch_seq: Option<u64>, direction: GalleryFlightDirection, target: GalleryFlightTarget, phase: GalleryFlightPhase) -> Self {
        Self { serial, dispatch_seq, direction, target, phase, whole: None, capture_pending: false, canvas_size: None, paper_color: None, instance: None, ready: false, interrupted: false }
    }
    pub const fn is_adopted_open_for(&self, instance: u64) -> bool {
        matches!(self.direction, GalleryFlightDirection::Open) && matches!(self.phase, GalleryFlightPhase::Adopted) && matches!(self.instance, Some(id) if id == instance)
    }
}

impl GalleryRef {
    pub fn pending(folder: FolderId, key: DrawingKey) -> Self {
        Self { folder, entry: GalleryEntryId(format!(".pending-{}.capy", key.get())) }
    }

    pub fn is_pending(&self) -> bool {
        self.entry.0.starts_with(".pending-")
    }

    pub fn discarded(key: &str, at_ms: u64) -> Self {
        Self { folder: FolderId::primary(), entry: GalleryEntryId(format!(".discarded-{at_ms}-{key}")) }
    }

    pub fn is_discarded(&self) -> bool {
        self.entry.0.starts_with(".discarded-")
    }

    pub fn has_file(&self) -> bool {
        !self.is_pending() && !self.is_discarded()
    }

    pub fn validate(&self) -> Result<(), String> {
        self.folder.validate()?;
        self.entry.validate()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudState {
    #[default]
    Local,
    Evicted,
    Downloading { progress_permille: u16 },
    Uploading,
    Conflict,
}

impl CloudState {
    pub fn allows_read(self) -> bool {
        !matches!(self, Self::Evicted | Self::Downloading { .. })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GalleryAccessState {
    #[default]
    Ready,
    Unreachable,
    ReadOnly,
    DiskFull { name: String },
    SafariEvictionRisk,
}

impl GalleryAccessState {
    pub fn is_writable(&self) -> bool {
        matches!(
            self,
            Self::Ready | Self::SafariEvictionRisk
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GalleryFolderKind {
    Documents { folder_name: Option<String> },
    #[default]
    OnDevice,
    ICloudDrive,
    Browser,
    OnMyIPad,
    OnMyIPhone,
    Added {
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        place: Option<String>,
    },
    LocalDocuments,
}

impl GalleryFolderKind {
    pub fn label(&self, localization: &Localizer) -> String {
        match self {
            Self::Documents { folder_name: Some(name) } if !name.trim().is_empty() => name.clone(),
            Self::Documents { .. } | Self::LocalDocuments => localization.text(MessageId::GALLERY_FOLDER_DOCUMENTS).to_string(),
            Self::OnDevice => localization.text(MessageId::GALLERY_FOLDER_ON_DEVICE).to_string(),
            Self::ICloudDrive => localization.text(MessageId::GALLERY_FOLDER_ICLOUD).to_string(),
            Self::Browser => localization.text(MessageId::GALLERY_FOLDER_BROWSER).to_string(),
            Self::OnMyIPad => localization.text(MessageId::GALLERY_FOLDER_ON_MY_IPAD).to_string(),
            Self::OnMyIPhone => localization.text(MessageId::GALLERY_FOLDER_ON_MY_IPHONE).to_string(),
            Self::Added { label, .. } => label.clone(),
        }
    }

    fn default_storage_subtitle(&self, localization: &Localizer) -> String {
        let message = match self {
            Self::OnDevice => MessageId::GALLERY_SIDEBAR_APP_STORAGE_ON_DEVICE,
            Self::Browser => MessageId::GALLERY_SIDEBAR_IN_BROWSER,
            Self::LocalDocuments => MessageId::GALLERY_SIDEBAR_DEVICE_DOCUMENTS,
            _ => return self.place_subtitle(localization),
        };
        localization.text(message).to_string()
    }

    pub fn place_subtitle(&self, localization: &Localizer) -> String {
        match self {
            Self::Added { place: Some(place), .. } if !place.trim().is_empty() => place.clone(),
            Self::Added { .. } => localization.text(MessageId::GALLERY_FOLDER_THIS_DEVICE).to_string(),
            _ => self.label(localization),
        }
    }

    pub fn root_path(&self, localization: &Localizer) -> Vec<GalleryPathSegment> {
        match self {
            Self::Added { label, place: Some(place) } if !place.trim().is_empty() => vec![
                GalleryPathSegment { label: place.clone(), link: None },
                GalleryPathSegment { label: label.clone(), link: Some(GalleryRoute::Root) },
            ],
            Self::Added { label, .. } => vec![
                GalleryPathSegment { label: label.clone(), link: Some(GalleryRoute::Root) },
            ],
            _ => vec![
                GalleryPathSegment { label: self.label(localization), link: None },
                GalleryPathSegment { label: GALLERY_FOLDER_NAME.to_owned(), link: Some(GalleryRoute::Root) },
            ],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GalleryPathSegment {
    pub label: String,
    pub link: Option<GalleryRoute>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GalleryPathAction {
    Navigate { folder: Option<FolderId>, route: GalleryRoute },
    OpenFolderMenu,
    OpenSidebar,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GalleryDropTarget<'a> {
    Location(Option<&'a FolderId>),
    Folder { folder: Option<&'a FolderId>, name: &'a str },
    Back,
    Card(&'a GalleryItem),
}

impl<'a> GalleryDropTarget<'a> {
    pub fn from_sidebar(entry: &'a GallerySidebarEntry) -> Option<Self> {
        if entry.unavailable {
            return None;
        }
        match &entry.kind {
            GallerySidebarKind::Location { folder, .. } => Some(Self::Location(folder.as_ref())),
            GallerySidebarKind::Folder { folder, name } => Some(Self::Folder { folder: folder.as_ref(), name }),
            GallerySidebarKind::AddFolder | GallerySidebarKind::Unsaved | GallerySidebarKind::Trash => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GallerySidebarKind {
    Location { folder: Option<FolderId>, removable: bool },
    Folder { folder: Option<FolderId>, name: String },
    AddFolder,
    Unsaved,
    Trash,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GallerySidebarEntry {
    pub label: String,
    pub subtitle: Option<String>,
    pub count: Option<usize>,
    pub active: bool,
    pub unavailable: bool,
    pub depth: usize,
    pub kind: GallerySidebarKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GalleryFolder {
    pub id: FolderId,
    pub role: FolderRole,
    pub kind: GalleryFolderKind,
    pub access: GalleryAccessState,
}

impl GalleryFolder {
    pub fn label(&self, localization: &Localizer) -> String {
        self.kind.label(localization)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenMode {
    #[default]
    Canvas,
    Gallery,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DocumentOrigin {
    #[default]
    External,
    GalleryPending,
    Gallery { folder: FolderId, entry: GalleryEntryId },
}

impl DocumentOrigin {
    pub fn is_gallery(&self) -> bool {
        !matches!(self, Self::External)
    }

    pub fn gallery_ref(&self) -> Option<GalleryRef> {
        match self {
            Self::Gallery { folder, entry } => Some(GalleryRef {
                folder: folder.clone(),
                entry: entry.clone(),
            }),
            _ => None,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::External | Self::GalleryPending => Ok(()),
            Self::Gallery { folder, entry } => {
                folder.validate()?;
                entry.validate()
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GalleryRoute {
    #[default]
    Root,
    Stack { name: String },
    Unsaved { back: Box<GalleryRoute> },
    Trash,
}

impl GalleryRoute {
    pub fn is_unsaved(&self) -> bool {
        matches!(self, Self::Unsaved { .. })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GalleryFiles {
    #[default]
    All,
    Drawings,
}

impl GalleryFiles {
    pub fn is_default(&self) -> bool {
        *self == Self::All
    }

    pub fn label(self, localization: &Localizer) -> String {
        localization
            .text(match self {
                Self::All => MessageId::GALLERY_FILES_ALL,
                Self::Drawings => MessageId::GALLERY_FILES_DRAWINGS,
            })
            .to_string()
    }

    pub fn folder_count(self, folder: &GalleryStack, localization: &Localizer) -> String {
        let mut args = FluentArgs::new();
        args.set("count", folder.count);
        let message = if self == Self::All { MessageId::GALLERY_STACK_ITEM_COUNT } else { MessageId::GALLERY_STACK_COUNT };
        localization.format(message, &args).to_string()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "screen", rename_all = "snake_case")]
pub enum LastView {
    Gallery {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        location: Option<FolderId>,
        #[serde(default)]
        route: GalleryRoute,
    },
    Canvas,
}

impl Default for LastView {
    fn default() -> Self {
        Self::Gallery { location: None, route: GalleryRoute::Root }
    }
}

impl LastView {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn validate(&self) -> Result<(), String> {
        let Self::Gallery { location, route } = self else { return Ok(()) };
        if let Some(folder) = location {
            folder.validate()?;
        }
        match route {
            GalleryRoute::Stack { name } if validate_stack_path(name).ok().as_ref() != Some(name) => {
                Err("Invalid gallery folder name".into())
            }
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum GalleryStatus {
    Open,
    Unsaved,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GalleryDrawing {
    pub id: GalleryRef,
    pub name: String,
    pub stack: Option<String>,
    pub canvas_size: Option<[u32; 2]>,
    pub modified_ms: u64,
    pub bytes: u64,
    pub cloud: CloudState,
    pub on_this_device: bool,
    pub open_tab: Option<u64>,
    pub deleted_ms: Option<u64>,
    pub original_stack: Option<String>,
    #[serde(default)]
    pub has_import_report: bool,
    #[serde(default)]
    pub has_import_notes: bool,
    #[serde(default)]
    pub importing: bool,
}

impl GalleryDrawing {
    pub fn discarded(key: &str, at_ms: u64, name: String, canvas_size: Option<[u32; 2]>, bytes: u64) -> Self {
        Self {
            id: GalleryRef::discarded(key, at_ms), name, canvas_size, bytes,
            modified_ms: at_ms, deleted_ms: Some(at_ms), on_this_device: true,
            stack: None, cloud: CloudState::Local, open_tab: None, original_stack: None,
            has_import_report: false, has_import_notes: false, importing: false,
        }
    }

    pub fn tab_ref(tab: u64) -> GalleryRef {
        GalleryRef { folder: FolderId::primary(), entry: GalleryEntryId(format!(".pending-tab-{tab}.capy")) }
    }

    pub fn in_tab(tab: u64, file: &crate::DocumentFileState, canvas_size: [u32; 2], localization: &Localizer) -> Self {
        let label = crate::DocumentTabLabel::new(tab, file, localization);
        let place = file.location.as_ref().map_or(label.location, |at| {
            at.local_path().and_then(|path| Some(path.parent()?.file_name()?.to_string_lossy().into_owned())).unwrap_or_else(|| at.name.clone())
        });
        Self {
            id: Self::tab_ref(tab),
            name: label.title,
            stack: Some(place),
            canvas_size: Some(canvas_size),
            modified_ms: 0,
            bytes: 0,
            cloud: CloudState::Local,
            on_this_device: false,
            open_tab: Some(tab),
            deleted_ms: None,
            original_stack: None,
            has_import_report: false,
            has_import_notes: false,
            importing: false,
        }
    }

    fn status(&self, unsaved_tabs: &[UnsavedTab]) -> Option<GalleryStatus> {
        self.open_tab.map(|_| if self.unsaved_version(unsaved_tabs).is_some() { GalleryStatus::Unsaved } else { GalleryStatus::Open })
    }

    fn unsaved_version(&self, unsaved_tabs: &[UnsavedTab]) -> Option<PictureVersion> {
        self.open_tab.and_then(|open| unsaved_tabs.iter().find(|tab| tab.card.open_tab == Some(open))).map(|tab| tab.version)
    }

    pub fn picture_version(&self, unsaved_tabs: &[UnsavedTab]) -> Option<PictureVersion> {
        let file = || (!self.id.is_pending() && !self.importing).then_some(PictureVersion::File { modified_ms: self.modified_ms, bytes: self.bytes });
        self.unsaved_version(unsaved_tabs).or_else(file)
    }

    pub fn thumb(&self, unsaved_tabs: &[UnsavedTab]) -> Option<GalleryThumb> { TileMember::Drawing(self).thumb(unsaved_tabs) }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnsavedTab {
    pub card: GalleryDrawing,
    pub saving: bool,
    pub version: PictureVersion,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PictureVersion {
    File { modified_ms: u64, bytes: u64 },
    Tab { drawing: u64, revision: u64 },
}

impl PictureVersion {
    pub fn of_tab(file: &crate::DocumentFileState) -> Self { Self::Tab { drawing: file.drawing, revision: file.revision } }
    pub fn file(self) -> Option<(u64, u64)> { if let Self::File { modified_ms, bytes } = self { Some((modified_ms, bytes)) } else { None } }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GalleryThumb {
    #[serde(flatten)]
    pub id: GalleryRef,
    pub version: PictureVersion,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GalleryStack {
    pub name: String,
    #[serde(default)]
    pub path: String,
    pub count: usize,
    pub cover: Option<GalleryThumb>,
    pub cover_size: Option<[u32; 2]>,
    #[serde(default)]
    pub behind: Vec<(GalleryThumb, Option<[u32; 2]>)>,
    pub modified_ms: u64,
    pub status: Option<GalleryStatus>,
    pub has_on_this_device: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GalleryImportable {
    pub id: GalleryRef,
    pub stack: Option<String>,
    pub modified_ms: u64,
    pub bytes: u64,
    pub cloud: CloudState,
    #[serde(default)]
    pub preview_size: Option<[u32; 2]>,
}

#[derive(Clone, Copy)]
enum TileMember<'a> {
    Drawing(&'a GalleryDrawing),
    File(&'a GalleryImportable),
}

impl<'a> TileMember<'a> {
    fn stack(self) -> Option<&'a str> {
        match self {
            Self::Drawing(drawing) => drawing.stack.as_deref(),
            Self::File(file) => file.stack.as_deref(),
        }
    }

    fn modified_ms(self) -> u64 {
        match self {
            Self::Drawing(drawing) => drawing.modified_ms,
            Self::File(file) => file.modified_ms,
        }
    }

    fn picture_version(self, unsaved_tabs: &[UnsavedTab]) -> Option<PictureVersion> {
        match self {
            Self::Drawing(drawing) => drawing.picture_version(unsaved_tabs),
            Self::File(file) => Some(PictureVersion::File { modified_ms: file.modified_ms, bytes: file.bytes }),
        }
    }

    fn thumb(self, unsaved_tabs: &[UnsavedTab]) -> Option<GalleryThumb> {
        Some(GalleryThumb { id: self.id().clone(), version: self.picture_version(unsaved_tabs)? })
    }

    fn name(self) -> &'a str {
        match self {
            Self::Drawing(drawing) => &drawing.name,
            Self::File(file) => file.file_name(),
        }
    }

    fn id(self) -> &'a GalleryRef {
        match self {
            Self::Drawing(drawing) => &drawing.id,
            Self::File(file) => &file.id,
        }
    }

    fn size(self) -> Option<[u32; 2]> {
        match self {
            Self::Drawing(drawing) => drawing.canvas_size,
            Self::File(file) => file.preview_size,
        }
    }

    fn drawing(self) -> Option<&'a GalleryDrawing> {
        match self {
            Self::Drawing(drawing) => Some(drawing),
            Self::File(_) => None,
        }
    }
}

impl GalleryImportable {
    pub fn thumb(&self) -> Option<GalleryThumb> { TileMember::File(self).thumb(&[]) }

    pub fn file_name(&self) -> &str {
        self.id.entry.file_name()
    }

    pub fn badge(&self) -> String {
        self.file_name()
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_uppercase())
            .unwrap_or_default()
    }

    pub fn layered(&self) -> bool {
        matches!(
            listed_import_kind(self.file_name()),
            Some(GalleryImportFileKind::Psd | GalleryImportFileKind::Svg)
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GalleryItem {
    Drawing(GalleryDrawing),
    Stack(GalleryStack),
    Importable(GalleryImportable),
}

impl GalleryItem {
    pub fn key(&self) -> Option<GalleryItemKey> {
        match self {
            Self::Drawing(drawing) => Some(GalleryItemKey::Drawing { target: drawing.id.clone() }),
            Self::Stack(stack) => Some(GalleryItemKey::Folder { name: stack.path.clone() }),
            Self::Importable(_) => None,
        }
    }

    pub fn modified_ms(&self) -> u64 {
        match self {
            Self::Drawing(drawing) => drawing.modified_ms,
            Self::Stack(stack) => stack.modified_ms,
            Self::Importable(file) => file.modified_ms,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Drawing(drawing) => &drawing.name,
            Self::Stack(stack) => &stack.name,
            Self::Importable(file) => file.file_name(),
        }
    }

    pub fn picture(&self) -> Option<(&GalleryRef, Option<[u32; 2]>)> {
        match self {
            Self::Drawing(drawing) => Some((&drawing.id, drawing.canvas_size)),
            Self::Importable(file) => Some((&file.id, file.preview_size)),
            Self::Stack(_) => None,
        }
    }

    pub fn thumb(&self, unsaved_tabs: &[UnsavedTab]) -> Option<GalleryThumb> {
        match self {
            Self::Drawing(drawing) => drawing.thumb(unsaved_tabs),
            Self::Importable(file) => file.thumb(),
            Self::Stack(_) => None,
        }
    }
}

pub fn new_folder_action(route: &GalleryRoute, location: Option<FolderId>) -> Option<GalleryAction> {
    let parent = match route {
        GalleryRoute::Stack { name } => Some(name.clone()),
        GalleryRoute::Root => None,
        GalleryRoute::Unsaved { .. } | GalleryRoute::Trash => return None,
    };
    parent
        .as_deref()
        .is_none_or(|parent| parent.split('/').count() < MAX_FOLDER_DEPTH)
        .then_some(GalleryAction::CreateFolder { folder: location, name: None, parent })
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GalleryImportFilePromptView {
    pub dialog: crate::DialogIntent,
    pub confirm: GalleryAction,
    pub cancel: GalleryAction,
    pub title: String,
    pub message: String,
    pub confirm_label: String,
    pub cancel_label: String,
    pub destructive: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GalleryDiscardPrompt {
    pub id: u64,
    pub tabs: Vec<(u64, crate::EditorStamp)>,
    pub name: String,
    pub kept: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GalleryCapabilities {
    pub show_in_files: bool,
    pub share_files: bool,
    pub folder_picker: bool,
    pub photo_picker: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GalleryBulkActionKind {
    Share,
    Duplicate,
    Stack,
    MoveToPrimary,
    Delete,
    Restore,
    DeletePermanently,
    Ungroup,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GalleryBulkAction {
    pub kind: GalleryBulkActionKind,
    pub label: String,
    pub enabled: bool,
    pub destructive: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RenameTarget {
    Drawing(GalleryRef),
    Stack {
        name: String,
        #[serde(default)]
        location: Option<FolderId>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GalleryRenameDraft {
    #[serde(default)]
    pub id: u64,
    pub target: RenameTarget,
    pub text: String,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GalleryBannerActionKind {
    Retry,
    SaveCopy,
    Dismiss,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GalleryBannerAction {
    pub kind: GalleryBannerActionKind,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GalleryBannerView {
    pub text: String,
    pub actions: Vec<GalleryBannerAction>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GalleryItemKey {
    Drawing { target: GalleryRef },
    Folder { name: String },
}

impl GalleryItemKey {
    pub fn order_key(&self) -> String {
        match self {
            Self::Drawing { target } => format!("{}/{}", target.folder.0, target.entry.0),
            Self::Folder { name } => format!("/{}", stack_leaf(name)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GalleryAction {
    OpenScreen,
    ReturnToCanvas,
    OpenDrawing { target: GalleryRef },
    OpenDrawingInNewTab { target: GalleryRef },
    EnterStack { name: String },
    EnterUnsaved,
    EnterTrash,
    LeaveStack,
    SelectLocation { folder: Option<FolderId> },
    CreateFolder {
        folder: Option<FolderId>,
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<String>,
    },
    AddFolder,
    ReconnectAddedFolder { folder: FolderId },
    RemoveAddedFolder { folder: FolderId },
    RevealCurrentFolder,
    RevealStack { name: String },
    MoveToLocation { targets: Vec<GalleryRef>, folder: FolderId },
    CreateNew,
    CreateQuick {
        #[serde(default)]
        preset: Option<crate::PresetKey>,
    },
    Import,
    ImportPhotos,
    ImportFile { target: GalleryRef },
    ConfirmImportFile {
        #[serde(default)]
        id: u64,
        target: GalleryRef,
    },
    CancelImportFile {
        #[serde(default)]
        id: u64,
    },
    ChooseCopyFile {
        #[serde(default)]
        id: u64,
    },
    CancelCopyFile {
        #[serde(default)]
        id: u64,
    },
    CancelImport,
    OpenImportReport { target: GalleryRef },
    ImportSummaryToggleGroup { group: GalleryImportGroupKind },
    ImportSummaryShowAll { group: GalleryImportGroupKind },
    ImportSummaryOpenDrawing { target: GalleryRef, open_report: bool },
    ImportSummaryClose,
    BeginRename { target: RenameTarget },
    EditRename {
        #[serde(default)]
        id: u64,
        text: String,
    },
    CommitRename {
        #[serde(default)]
        id: u64,
    },
    CommitRenameOnBlur {
        #[serde(default)]
        id: u64,
    },
    CancelRename {
        #[serde(default)]
        id: u64,
    },
    Save { targets: Vec<GalleryRef> },
    SaveAll,
    CancelSaves,
    DiscardChanges { targets: Vec<GalleryRef> },
    ConfirmDiscard { id: u64 },
    CancelDiscard { id: u64 },
    Duplicate { targets: Vec<GalleryRef> },
    DuplicateSelected,
    Stack { targets: Vec<GalleryRef>, into_stack: Option<String> },
    MoveSelected { into_stack: Option<String> },
    Unstack { targets: Vec<GalleryRef> },
    Delete { targets: Vec<GalleryRef> },
    DeleteSelected,
    DeleteStack {
        name: String,
        #[serde(default)]
        location: Option<FolderId>,
    },
    Restore { targets: Vec<GalleryRef> },
    DeletePermanently { targets: Vec<GalleryRef> },
    EmptyTrash,
    MoveToPrimary { targets: Vec<GalleryRef> },
    MoveSelectedToPrimary,
    MoveStackToPrimary {
        name: String,
        #[serde(default)]
        location: Option<FolderId>,
    },
    Share { targets: Vec<GalleryRef> },
    ShareSelected,
    RevealInFiles { target: GalleryRef },
    ToggleSelectMode,
    ShowFiles { files: GalleryFiles },
    StartSelecting { item: GalleryItemKey },
    ToggleSelectFolder { name: String },
    Ungroup {
        names: Vec<String>,
        #[serde(default)]
        location: Option<FolderId>,
    },
    Reorder { items: Vec<GalleryItemKey>, before: Option<GalleryItemKey> },
    ToggleSelect { target: GalleryRef },
    SelectAll,
    ClearSelection,
    RetryFolder,
    DismissNotice,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GalleryState {
    pub screen: ScreenMode,
    pub route: GalleryRoute,
    #[serde(default)]
    pub active_location: Option<FolderId>,
    pub folders: Vec<GalleryFolder>,
    #[serde(default)]
    pub subdirectories: Vec<(FolderId, String)>,
    pub drawings: Vec<GalleryDrawing>,
    #[serde(skip)]
    pub discarded: Option<Result<Vec<GalleryDrawing>, String>>,
    #[serde(default)]
    pub importables: Vec<GalleryImportable>,
    #[serde(default)]
    pub pending_drawings: Vec<GalleryDrawing>,
    #[serde(skip)]
    pub unsaved_tabs: Vec<UnsavedTab>,
    #[serde(default)]
    pub listed: bool,
    #[serde(default)]
    pub creating_new: bool,
    pub select_mode: bool,
    pub selected: BTreeSet<GalleryRef>,
    #[serde(default)]
    pub selected_folders: BTreeSet<String>,
    pub rename: Option<GalleryRenameDraft>,
    pub safari_notice_dismissed: bool,
    pub banner: Option<GalleryAccessState>,
    #[serde(skip)]
    pub save_progress: Option<[usize; 2]>,
    #[serde(skip)]
    pub import_progress: Option<GalleryImportProgressState>,
    #[serde(skip)]
    pub import_summary: Option<GalleryImportSummaryState>,
    #[serde(skip)]
    pub import_file_prompt: Option<GalleryRef>,
    #[serde(skip)]
    pub copy_file_prompt: Option<String>,
    #[serde(skip)]
    pub discard_prompt: Option<GalleryDiscardPrompt>,
    #[serde(skip)]
    pub next_rename_id: u64,
    #[serde(skip)]
    pub next_prompt_id: u64,
    #[serde(skip)]
    pub import_file_prompt_id: u64,
    #[serde(skip)]
    pub copy_file_prompt_id: u64,
    #[serde(skip)]
    pub order: BTreeMap<String, Vec<String>>,
    #[serde(skip)]
    pub unavailable_thumbs: BTreeMap<GalleryRef, PictureVersion>,
    pub files: GalleryFiles,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct GalleryView {
    pub screen: ScreenMode,
    pub route: GalleryRoute,
    pub active_location: Option<FolderId>,
    pub path: Vec<GalleryPathSegment>,
    pub sidebar: Vec<GallerySidebarEntry>,
    pub items: Vec<GalleryItem>,
    pub places: BTreeMap<GalleryRef, String>,
    pub unsaved_tabs: Vec<UnsavedTab>,
    pub empty: bool,
    pub select_mode: bool,
    pub selected: BTreeSet<GalleryRef>,
    pub selected_folders: BTreeSet<String>,
    pub selected_count: usize,
    pub selected_unsaved: Vec<GalleryRef>,
    pub saving: Vec<GalleryRef>,
    pub saving_several: bool,
    pub bulk_actions: Vec<GalleryBulkAction>,
    pub rename: Option<GalleryRenameDraft>,
    pub banner: Option<GalleryBannerView>,
    pub import_progress: Option<GalleryImportProgressView>,
    pub import_summary: Option<GalleryImportSummaryView>,
    pub import_file_prompt: Option<GalleryImportFilePromptView>,
    pub can_return_to_canvas: bool,
    pub trash_note: Option<String>,
    pub trash_complete: bool,
    pub capabilities: GalleryCapabilities,
    pub move_to_primary_label: Option<String>,
    pub active_drawing: Option<GalleryRef>,
    pub active_canvas_size: Option<[u32; 2]>,
    pub active_paper_color: Option<[f32; 4]>,
    pub opening: Option<GalleryRef>,
    #[serde(skip)] pub ref_keys: Arc<BTreeMap<GalleryRef, DrawingKey>>,
    #[serde(skip)] pub left_picture: Option<(DrawingKey, u64)>,
    #[serde(skip)] pub paper_colors: BTreeMap<DrawingKey, [f32; 4]>,
    #[serde(skip)] pub parked_views: BTreeMap<DrawingKey, crate::SessionCamera>,
    #[serde(skip)] pub flight: Option<GalleryFlight>,
    #[serde(skip)] pub texture_gen: u64,
    pub files: GalleryFiles,
}

impl GalleryView {
    pub fn key_for(&self, id: &GalleryRef) -> Option<DrawingKey> { self.ref_keys.get(id).copied() }
    pub fn active_key(&self) -> Option<DrawingKey> { self.active_drawing.as_ref().and_then(|id| self.key_for(id)) }
    pub fn item_key(&self, item: &GalleryItem) -> Option<DrawingKey> {
        match item {
            GalleryItem::Drawing(d) => self.key_for(&d.id),
            GalleryItem::Importable(f) => self.key_for(&f.id),
            GalleryItem::Stack(_) => None,
        }
    }
    pub fn status(&self, item: &GalleryItem) -> Option<GalleryStatus> {
        match item {
            GalleryItem::Drawing(drawing) => drawing.status(&self.unsaved_tabs),
            GalleryItem::Stack(folder) => folder.status,
            GalleryItem::Importable(_) => None,
        }
    }
    pub fn left_picture(&self, key: DrawingKey) -> Option<u64> { self.left_picture.filter(|&(left, _)| left == key).map(|(_, texture)| texture) }
    pub fn paper_color(&self, key: DrawingKey) -> Option<[f32; 4]> { self.paper_colors.get(&key).copied() }
    pub fn opening_camera(&self, key: DrawingKey, window: &crate::Camera, document: [u32; 2], fit: crate::Fit) -> crate::Camera {
        self.parked_views.get(&key).and_then(|view| view.restore(window).ok()).unwrap_or_else(|| window.opening(document, fit))
    }

    pub fn title(&self) -> &str {
        self.path.last().map_or("", |segment| segment.label.as_str())
    }

    pub fn more_menu(&self, localization: &Localizer) -> ContextMenu {
        if self.route.is_unsaved() {
            return self.unsaved_menu(localization);
        }
        let unsaved = gallery_command(unsaved_title(self.unsaved_tabs.len(), localization), true, GalleryAction::EnterUnsaved);
        ContextMenu {
            title: localization.text(MessageId::COMMON_MORE).to_string(),
            sections: vec![vec![unsaved, self.save_all_item(localization)], vec![self.import_item(localization)], self.files_items(localization)],
        }
    }

    pub fn unsaved_menu(&self, localization: &Localizer) -> ContextMenu {
        ContextMenu { title: localization.text(MessageId::GALLERY_UNSAVED).to_string(), sections: vec![vec![self.save_all_item(localization)]] }
    }

    pub fn can_save_all(&self) -> bool { !self.saving_several && self.saving.len() < self.unsaved_tabs.len() }

    fn save_all_item(&self, localization: &Localizer) -> ContextMenuItem {
        gallery_command(localization.text(MessageId::GALLERY_SAVE_ALL), self.can_save_all(), GalleryAction::SaveAll)
    }

    fn save_items(&self, unsaved: &[GalleryRef], localization: &Localizer) -> Vec<ContextMenuItem> {
        let saving = unsaved.iter().filter(|drawing| self.saving.contains(drawing)).count();
        vec![
            gallery_command(localization.text(MessageId::COMMAND_SAVE_DOCUMENT), saving < unsaved.len() && (unsaved.len() == 1 || !self.saving_several), GalleryAction::Save { targets: unsaved.to_vec() }),
            gallery_command(localization.text(MessageId::DOCUMENTS_DISCARD), saving == 0 && !unsaved.is_empty(), GalleryAction::DiscardChanges { targets: unsaved.to_vec() }),
        ]
    }

    pub fn import_menu(&self, localization: &Localizer) -> ContextMenu {
        ContextMenu { title: String::new(), sections: vec![self.import_sources(localization)] }
    }

    fn import_item(&self, localization: &Localizer) -> ContextMenuItem {
        if self.capabilities.photo_picker {
            ContextMenuItem::submenu(&localization.text(MessageId::GALLERY_IMPORT), vec![self.import_sources(localization)])
        } else {
            ContextMenuItem::command(
                localization.text(MessageId::GALLERY_ACTION_IMPORT).to_string(),
                UiAction::Gallery { action: GalleryAction::Import },
            )
        }
    }

    fn import_sources(&self, localization: &Localizer) -> Vec<ContextMenuItem> {
        [
            (MessageId::GALLERY_IMPORT_FROM_PHOTOS, GalleryAction::ImportPhotos),
            (MessageId::GALLERY_IMPORT_FROM_FILES, GalleryAction::Import),
        ]
        .into_iter()
        .map(|(label, action)| ContextMenuItem::command(localization.text(label).to_string(), UiAction::Gallery { action }))
        .collect()
    }

    pub fn files_menu(&self, localization: &Localizer) -> ContextMenu {
        ContextMenu { title: String::new(), sections: vec![self.files_items(localization)] }
    }

    fn files_items(&self, localization: &Localizer) -> Vec<ContextMenuItem> {
        [GalleryFiles::Drawings, GalleryFiles::All]
            .into_iter()
            .map(|files| {
                ContextMenuItem::command(
                    files.label(localization),
                    UiAction::Gallery { action: GalleryAction::ShowFiles { files } },
                )
                .radio(self.files == files)
            })
            .collect()
    }

    pub fn bulk_overflow_menu(&self, wide: bool, localization: &Localizer) -> ContextMenu {
        let save = self.save_items(&self.selected_unsaved, localization);
        let primary: Vec<_> = self.bulk_actions.iter().filter_map(|bulk| {
            let action = match bulk.kind {
                GalleryBulkActionKind::Duplicate => GalleryAction::DuplicateSelected,
                GalleryBulkActionKind::MoveToPrimary => GalleryAction::MoveSelectedToPrimary,
                GalleryBulkActionKind::Ungroup => GalleryAction::Ungroup {
                    names: self.selected_folders.iter().cloned().collect(),
                    location: self.active_location.clone(),
                },
                _ => return None,
            };
            Some(ContextMenuItem { enabled: bulk.enabled, ..ContextMenuItem::command(bulk.label.clone(), UiAction::Gallery { action }) })
        }).collect();
        let select_all = vec![ContextMenuItem {
            enabled: !self.items.is_empty(),
            ..ContextMenuItem::command(
                localization.text(MessageId::GALLERY_SELECT_ALL).to_string(),
                UiAction::Gallery { action: GalleryAction::SelectAll },
            )
        }];
        ContextMenu {
            title: localization.text(MessageId::COMMON_MORE).to_string(),
            sections: if wide { vec![save] } else { [save, primary, select_all].into_iter().filter(|items| !items.is_empty()).collect() },
        }
    }

    pub fn path_action(&self, index: usize, desktop: bool) -> Option<GalleryPathAction> {
        let len = self.path.len();
        if index >= len {
            return None;
        }
        if index + 1 == len {
            return Some(GalleryPathAction::OpenFolderMenu);
        }
        if let Some(route) = self.path[index].link.clone() {
            return Some(GalleryPathAction::Navigate {
                folder: self.active_location.clone(),
                route,
            });
        }
        if desktop && self.capabilities.show_in_files {
            None
        } else {
            Some(GalleryPathAction::OpenSidebar)
        }
    }

    pub fn drop_action(&self, items: &[GalleryItemKey], target: GalleryDropTarget<'_>) -> Option<GalleryAction> {
        if matches!(self.route, GalleryRoute::Unsaved { .. } | GalleryRoute::Trash) || items.is_empty() {
            return None;
        }
        let targets: Vec<GalleryRef> = items
            .iter()
            .map(|item| match item {
                GalleryItemKey::Drawing { target } => Some(target.clone()),
                GalleryItemKey::Folder { .. } => None,
            })
            .collect::<Option<_>>()?;
        match target {
            GalleryDropTarget::Location(None) => match (&self.active_location, &self.route) {
                (Some(_), _) => Some(GalleryAction::MoveToLocation { targets, folder: FolderId::primary() }),
                (None, GalleryRoute::Stack { .. }) => Some(GalleryAction::Stack { targets, into_stack: Some(String::new()) }),
                (None, _) => None,
            },
            GalleryDropTarget::Location(Some(folder)) => {
                (self.active_location.as_ref() != Some(folder) || !matches!(self.route, GalleryRoute::Root))
                    .then(|| GalleryAction::MoveToLocation { targets, folder: folder.clone() })
            }
            GalleryDropTarget::Folder { folder, name } => {
                (self.active_location.as_ref() == folder
                    && !matches!(&self.route, GalleryRoute::Stack { name: current } if current == name))
                    .then(|| GalleryAction::Stack { targets, into_stack: Some(name.to_owned()) })
            }
            GalleryDropTarget::Back => matches!(self.route, GalleryRoute::Stack { .. })
                .then_some(GalleryAction::Unstack { targets }),
            GalleryDropTarget::Card(item) => match item {
                GalleryItem::Drawing(other) if !targets.contains(&other.id) => Some(GalleryAction::Stack {
                    targets: std::iter::once(other.id.clone()).chain(targets).collect(),
                    into_stack: None,
                }),
                GalleryItem::Stack(stack) => Some(GalleryAction::Stack {
                    targets,
                    into_stack: Some(stack.path.clone()),
                }),
                _ => None,
            },
        }
    }

    pub fn empty_space_menu(&self, platform: Platform, localization: &Localizer) -> ContextMenu {
        if matches!(self.route, GalleryRoute::Trash) {
            return self.trash_context_menu(localization);
        }
        if self.route.is_unsaved() {
            return self.unsaved_menu(localization);
        }
        let cmd = |label: String, action: GalleryAction| {
            ContextMenuItem::command(label, UiAction::Gallery { action })
        };
        let mut primary = vec![cmd(
            localization.text(MessageId::GALLERY_ACTION_NEW_DRAWING).to_string(),
            GalleryAction::CreateNew,
        )];
        if let Some(action) = new_folder_action(&self.route, self.active_location.clone()) {
            primary.push(cmd(localization.text(MessageId::GALLERY_ACTION_NEW_FOLDER).to_string(), action));
        }
        primary.push(self.import_item(localization));
        if self.capabilities.show_in_files {
            primary.push(cmd(
                show_in_files_label(platform, localization).to_string(),
                GalleryAction::RevealCurrentFolder,
            ));
        }
        ContextMenu {
            title: self.title().to_owned(),
            sections: vec![primary],
        }
    }

    pub fn current_folder_menu(&self, platform: Platform, localization: &Localizer) -> Option<ContextMenu> {
        match &self.route {
            GalleryRoute::Stack { name } => self.folder_menu(name, platform, localization),
            GalleryRoute::Unsaved { .. } => Some(self.unsaved_menu(localization)),
            GalleryRoute::Trash => Some(self.trash_context_menu(localization)),
            GalleryRoute::Root => Some(self.location_context_menu(
                self.title().to_owned(),
                self.active_location.clone(),
                self.active_location.is_some(),
                platform,
                localization,
            )),
        }
    }

    pub fn folder_menu(&self, name: &str, platform: Platform, localization: &Localizer) -> Option<ContextMenu> {
        let mut items = Vec::new();
        if name.split('/').count() < MAX_FOLDER_DEPTH {
            items.push(ContextMenuItem::command(
                localization.text(MessageId::GALLERY_ACTION_NEW_FOLDER).to_string(),
                UiAction::Gallery {
                    action: GalleryAction::CreateFolder {
                        folder: self.active_location.clone(),
                        name: None,
                        parent: Some(name.to_owned()),
                    },
                },
            ));
        }
        if self.capabilities.show_in_files {
            items.push(ContextMenuItem::command(
                show_in_files_label(platform, localization).to_string(),
                UiAction::Gallery { action: GalleryAction::RevealStack { name: name.to_owned() } },
            ));
        }
        (!items.is_empty()).then(|| ContextMenu { title: stack_leaf(name).to_owned(), sections: vec![items] })
    }

    pub fn location_context_menu(
        &self,
        title: String,
        folder: Option<FolderId>,
        removable: bool,
        platform: Platform,
        localization: &Localizer,
    ) -> ContextMenu {
        let cmd = |label: String, action: GalleryAction| {
            ContextMenuItem::command(label, UiAction::Gallery { action })
        };
        let mut primary = vec![cmd(
            localization.text(MessageId::GALLERY_ACTION_NEW_FOLDER).to_string(),
            GalleryAction::CreateFolder { folder: folder.clone(), name: None, parent: None },
        )];
        if self.capabilities.show_in_files {
            primary.push(cmd(
                show_in_files_label(platform, localization).to_string(),
                GalleryAction::RevealCurrentFolder,
            ));
        }
        let mut sections = vec![primary];
        if removable && let Some(folder_id) = folder {
            sections.push(vec![cmd(
                localization.text(MessageId::GALLERY_SIDEBAR_REMOVE).to_string(),
                GalleryAction::RemoveAddedFolder { folder: folder_id },
            )]);
        }
        ContextMenu { title, sections }
    }

    pub fn bulk_enabled(&self, kind: GalleryBulkActionKind) -> bool {
        self.bulk_actions.iter().any(|a| a.kind == kind && a.enabled)
    }

    pub fn selection_context_menu(&self, platform: Platform, localization: &Localizer) -> Option<ContextMenu> {
        if self.selected_count == 0 {
            return None;
        }
        let _ = platform;
        let cmd = |label: String, action: GalleryAction, enabled: bool| {
            ContextMenuItem { enabled, ..ContextMenuItem::command(label, UiAction::Gallery { action }) }
        };
        let trash = matches!(self.route, GalleryRoute::Trash);
        let existing_folders = self.available_folder_names();
        let max_h = max_folder_height(existing_folders.iter().map(String::as_str), &self.selected_folders);
        let shown_depth = match &self.route { GalleryRoute::Stack { name } => name.split('/').count(), _ => 0 };
        let valid_folders: Vec<String> = existing_folders
            .into_iter()
            .filter(|dest| dest.split('/').count() + max_h <= MAX_FOLDER_DEPTH && !self.selected_folders.iter().any(|sel| stack_within(dest, sel)))
            .collect();
        let move_item = move_to_folder_menu_item(
            if trash { &[] } else { &valid_folders },
            !trash && shown_depth + 1 + max_h <= MAX_FOLDER_DEPTH,
            localization,
            |into_stack| GalleryAction::MoveSelected { into_stack },
        );
        let share_label = localization.text(if self.capabilities.share_files { MessageId::GALLERY_ACTION_SHARE } else { MessageId::GALLERY_ACTION_EXPORT });
        let delete_label = localization.text(if trash { MessageId::GALLERY_ACTION_DELETE_PERMANENTLY } else { MessageId::GALLERY_ACTION_DELETE });
        let delete_kind = if trash { GalleryBulkActionKind::DeletePermanently } else { GalleryBulkActionKind::Delete };
        Some(ContextMenu {
            title: self.title().to_owned(),
            sections: vec![
                self.save_items(&self.selected_unsaved, localization),
                vec![
                    move_item,
                    cmd(localization.text(MessageId::GALLERY_ACTION_DUPLICATE).to_string(), GalleryAction::DuplicateSelected, self.bulk_enabled(GalleryBulkActionKind::Duplicate)),
                    cmd(share_label.to_string(), GalleryAction::ShareSelected, self.bulk_enabled(GalleryBulkActionKind::Share)),
                ],
                vec![cmd(delete_label.to_string(), GalleryAction::DeleteSelected, self.bulk_enabled(delete_kind))],
            ],
        })
    }

    pub fn trash_context_menu(&self, localization: &Localizer) -> ContextMenu {
        let has_items = self.sidebar.iter().any(|e| matches!(e.kind, GallerySidebarKind::Trash) && e.count.unwrap_or(0) > 0)
            || !self.items.is_empty();
        ContextMenu {
            title: localization.text(MessageId::GALLERY_RECENTLY_DELETED).to_string(),
            sections: vec![vec![ContextMenuItem {
                enabled: has_items && self.trash_complete,
                ..ContextMenuItem::command(
                    localization.text(MessageId::GALLERY_ACTION_EMPTY_DELETED).to_string(),
                    UiAction::Gallery { action: GalleryAction::EmptyTrash },
                )
            }]],
        }
    }

    fn available_folder_names(&self) -> Vec<String> {
        self.sidebar
            .iter()
            .filter_map(|entry| match &entry.kind {
                GallerySidebarKind::Folder { folder, name } if *folder == self.active_location => Some(name.clone()),
                _ => None,
            })
            .collect()
    }

    pub fn item_context_menu(
        &self,
        index: usize,
        platform: Platform,
        localization: &Localizer,
    ) -> Option<ContextMenu> {
        if self.select_mode && self.selected_count > 1 {
            return if self.route.is_unsaved() { Some(self.bulk_overflow_menu(false, localization)) } else { self.selection_context_menu(platform, localization) };
        }
        let item = self.items.get(index)?;
        let folders = self.available_folder_names();
        let mut menu = build_item_context_menu(
            item,
            platform,
            self.capabilities,
            self.move_to_primary_label.as_deref(),
            &folders,
            self.active_location.as_ref(),
            localization,
        );
        if let GalleryItem::Drawing(drawing) = item && drawing.deleted_ms.is_none() {
            let unsaved = (self.status(item) == Some(GalleryStatus::Unsaved)).then(|| drawing.id.clone());
            menu.sections[0].extend(self.save_items(unsaved.as_slice(), localization));
            if drawing.open_tab.is_none() {
                menu.sections[0].push(gallery_command(
                    localization.text(MessageId::GALLERY_ACTION_OPEN_IN_NEW_TAB),
                    true,
                    GalleryAction::OpenDrawingInNewTab { target: drawing.id.clone() },
                ));
            }
        }
        if self.select_mode
            && let GalleryItem::Stack(stack) = item
            && self.selected_folders.contains(&stack.path)
            && let Some(selection) = self.selection_context_menu(platform, localization)
            && let Some(bulk) = selection.sections.into_iter().nth(1)
        {
            menu.sections.insert(1, bulk);
        }
        if self.route.is_unsaved() {
            menu.sections.truncate(1);
        }
        Some(menu)
    }
}

pub fn new_drawing_menu(
    settings: &crate::NewDocumentSettings,
    screen: Option<crate::ScreenInfo>,
    imported: &[crate::NamedPaper],
    localization: &Localizer,
) -> ContextMenu {
    let catalog = crate::PresetCatalog { settings, screen, imported, localization };
    let mut sections = Vec::new();
    let mut seen = Vec::new();
    let recent: Vec<ContextMenuItem> = catalog
        .recent()
        .into_iter()
        .filter(|view| {
            if seen.contains(&view.key) {
                false
            } else {
                seen.push(view.key.clone());
                true
            }
        })
        .map(|view| {
            ContextMenuItem::command(
                format!("{} — {}", view.name, view.dimensions),
                UiAction::Gallery {
                    action: GalleryAction::CreateQuick { preset: Some(view.key) },
                },
            )
        })
        .collect();
    if !recent.is_empty() {
        sections.push(recent);
    }
    let saved: Vec<ContextMenuItem> = settings
        .setups
        .iter()
        .filter_map(|saved| {
            let key = crate::PresetKey::Saved(saved.name.clone());
            if seen.contains(&key) {
                return None;
            }
            seen.push(key.clone());
            let view = catalog.get(&key)?;
            Some(ContextMenuItem::command(
                format!("{} — {}", view.name, view.dimensions),
                UiAction::Gallery {
                    action: GalleryAction::CreateQuick { preset: Some(key) },
                },
            ))
        })
        .collect();
    if !saved.is_empty() {
        sections.push(saved);
    }
    ContextMenu {
        title: localization.text(MessageId::GALLERY_EMPTY_NEW).to_string(),
        sections,
    }
}

fn gallery_command(label: impl AsRef<str>, enabled: bool, action: GalleryAction) -> ContextMenuItem {
    ContextMenuItem { enabled, ..ContextMenuItem::command(label.as_ref().to_owned(), UiAction::Gallery { action }) }
}

fn unsaved_title(count: usize, localization: &Localizer) -> String {
    let mut args = FluentArgs::new();
    args.set("count", count);
    localization.format(MessageId::GALLERY_UNSAVED_COUNT, &args)
}

pub fn show_in_files_label(platform: Platform, localization: &Localizer) -> std::sync::Arc<str> {
    localization.text(match platform {
        Platform::Mac => MessageId::GALLERY_ACTION_SHOW_IN_FINDER,
        Platform::Windows => MessageId::GALLERY_ACTION_SHOW_IN_EXPLORER,
        _ => MessageId::GALLERY_ACTION_SHOW_IN_FILES,
    })
}

pub fn format_dimensions(size: [u32; 2]) -> String {
    format!("{} × {}", format_grouped_u32(size[0]), format_grouped_u32(size[1]))
}

fn format_grouped_u32(value: u32) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, ch) in digits.chars().enumerate() {
        let remaining = digits.len() - idx;
        if idx > 0 && remaining.is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub fn gallery_item_a11y_label(item: &GalleryItem, localization: &Localizer) -> String {
    match item {
        GalleryItem::Drawing(drawing) => match drawing.canvas_size {
            Some([width, height]) => {
                let mut args = FluentArgs::new();
                args.set("name", drawing.name.as_str());
                args.set("width", width);
                args.set("height", height);
                let id = if drawing.open_tab.is_some() {
                    MessageId::GALLERY_A11Y_DRAWING_OPEN
                } else {
                    MessageId::GALLERY_A11Y_DRAWING
                };
                localization.format(id, &args)
            }
            None if drawing.open_tab.is_some() => {
                format!("{}, {}", drawing.name, localization.text(MessageId::GALLERY_BADGE_OPEN))
            }
            None => drawing.name.clone(),
        },
        GalleryItem::Stack(stack) => {
            let mut args = FluentArgs::new();
            args.set("name", stack.name.as_str());
            args.set("count", stack.count);
            localization.format(MessageId::GALLERY_A11Y_STACK, &args)
        }
        GalleryItem::Importable(file) => {
            let mut args = FluentArgs::new();
            args.set("name", file.file_name());
            localization.format(MessageId::GALLERY_A11Y_IMPORTABLE, &args)
        }
    }
}

impl GalleryState {
    pub fn last_view(&self) -> LastView {
        match self.screen {
            ScreenMode::Canvas => LastView::Canvas,
            ScreenMode::Gallery => LastView::Gallery {
                location: self.active_location.clone(),
                route: self.folder_route().clone(),
            },
        }
    }

    fn folder_route(&self) -> &GalleryRoute {
        if let GalleryRoute::Unsaved { back } = &self.route { back } else { &self.route }
    }

    pub fn open_last_view(&mut self, view: &LastView) {
        match view {
            LastView::Canvas => self.screen = ScreenMode::Canvas,
            LastView::Gallery { location, route } => {
                self.screen = ScreenMode::Gallery;
                self.active_location = location.clone();
                self.route = route.clone();
            }
        }
    }

    pub fn primary_folder(&self) -> Option<&GalleryFolder> {
        self.folders.iter().find(|folder| folder.role == FolderRole::Primary).or_else(|| self.folders.first())
    }

    pub fn fallback_folder(&self) -> Option<&GalleryFolder> {
        self.folders.iter().find(|folder| folder.role == FolderRole::Fallback)
    }

    pub fn primary_folder_id(&self) -> FolderId {
        self.primary_folder().map_or_else(FolderId::primary, |folder| folder.id.clone())
    }

    pub fn primary_is_empty(&self) -> bool {
        self.primary_folder().is_some_and(|primary| {
            primary.access == GalleryAccessState::Ready
                && self.drawings.iter().all(|drawing| drawing.deleted_ms.is_none() && drawing.id.folder != primary.id)
                && self.subdirectories.iter().all(|(folder, _)| *folder != primary.id)
                && self.importables.iter().all(|file| file.id.folder != primary.id)
        })
    }

    fn folder_in(&self, location: Option<&FolderId>) -> Option<&GalleryFolder> {
        location
            .and_then(|id| self.folders.iter().find(|folder| &folder.id == id))
            .or_else(|| self.save_folder())
    }

    pub fn active_folder(&self) -> Option<&GalleryFolder> {
        self.folder_in(self.active_location.as_ref())
    }

    pub fn save_folder_in(&self, location: Option<&FolderId>) -> FolderId {
        self.folder_in(location).map_or_else(FolderId::primary, |folder| folder.id.clone())
    }

    pub fn save_folder_id(&self) -> FolderId {
        self.save_folder_in(self.active_location.as_ref())
    }

    fn save_folder(&self) -> Option<&GalleryFolder> {
        self.primary_folder()
            .filter(|primary| primary.access.is_writable())
            .or_else(|| self.fallback_folder())
            .or_else(|| self.primary_folder())
    }

    fn root_path(&self, localization: &Localizer) -> Vec<GalleryPathSegment> {
        self.active_folder().map(|folder| folder.kind.clone()).unwrap_or_default().root_path(localization)
    }

    pub fn path(&self, localization: &Localizer) -> Vec<GalleryPathSegment> {
        let mut path = match self.route {
            GalleryRoute::Unsaved { .. } | GalleryRoute::Trash => Vec::new(),
            _ => self.root_path(localization),
        };
        match &self.route {
            GalleryRoute::Root => {}
            GalleryRoute::Stack { name } => {
                let mut prefix = String::new();
                for segment in name.split('/') {
                    prefix = stack_join(Some(&prefix), segment);
                    path.push(GalleryPathSegment {
                        label: segment.to_owned(),
                        link: Some(GalleryRoute::Stack { name: prefix.clone() }),
                    });
                }
            }
            GalleryRoute::Unsaved { .. } => path.push(GalleryPathSegment { label: unsaved_title(self.unsaved_tabs.len(), localization), link: None }),
            GalleryRoute::Trash => path.push(GalleryPathSegment {
                label: localization.text(MessageId::GALLERY_RECENTLY_DELETED).to_string(),
                link: None,
            }),
        }
        if let Some(last) = path.last_mut() {
            last.link = None;
        }
        path
    }

    pub fn folder_in_location(&self, folder_id: &FolderId, location: Option<&FolderId>) -> bool {
        match location {
            None => !self
                .folders
                .iter()
                .any(|folder| folder.role == FolderRole::Custom && &folder.id == folder_id),
            Some(target) => folder_id == target,
        }
    }

    fn drawing_in_location(&self, drawing: &GalleryDrawing, location: Option<&FolderId>) -> bool {
        self.folder_in_location(&drawing.id.folder, location)
    }

    pub fn sidebar(&self, capabilities: GalleryCapabilities, localization: &Localizer) -> Vec<GallerySidebarEntry> {
        let mut entries = Vec::new();
        let home_folder = self.save_folder();
        let home_kind = home_folder.map(|f| f.kind.clone()).unwrap_or_default();
        let home_label = home_kind
            .root_path(localization)
            .pop()
            .map_or_else(|| GALLERY_FOLDER_NAME.to_owned(), |s| s.label);
        let home_subtitle = home_kind.default_storage_subtitle(localization);
        let home_count = self.tile_members(None).count();
        entries.push(GallerySidebarEntry {
            label: home_label,
            subtitle: Some(home_subtitle),
            count: Some(home_count),
            active: self.active_location.is_none() && matches!(self.route, GalleryRoute::Root),
            unavailable: false,
            depth: 0,
            kind: GallerySidebarKind::Location { folder: None, removable: false },
        });
        entries.extend(self.folder_rows(None));
        for folder in self.folders.iter().filter(|folder| folder.role == FolderRole::Custom) {
            let unavailable = folder.access == GalleryAccessState::Unreachable;
            let subtitle = if unavailable {
                localization.text(MessageId::GALLERY_SIDEBAR_NOT_CONNECTED).to_string()
            } else {
                folder.kind.place_subtitle(localization)
            };
            let count = (!unavailable).then(|| self.tile_members(Some(&folder.id)).count());
            entries.push(GallerySidebarEntry {
                label: folder.label(localization),
                subtitle: Some(subtitle),
                count,
                active: self.active_location.as_ref() == Some(&folder.id) && matches!(self.route, GalleryRoute::Root),
                unavailable,
                depth: 0,
                kind: GallerySidebarKind::Location { folder: Some(folder.id.clone()), removable: true },
            });
            if !unavailable {
                entries.extend(self.folder_rows(Some(&folder.id)));
            }
        }
        if capabilities.folder_picker {
            entries.push(GallerySidebarEntry {
                label: localization.text(MessageId::GALLERY_SIDEBAR_ADD_FOLDER).to_string(),
                subtitle: None,
                count: None,
                active: false,
                unavailable: false,
                depth: 0,
                kind: GallerySidebarKind::AddFolder,
            });
        }
        entries.push(GallerySidebarEntry {
            label: localization.text(MessageId::GALLERY_UNSAVED).to_string(),
            subtitle: None,
            count: Some(self.unsaved_tabs.len()),
            active: self.route.is_unsaved(),
            unavailable: false,
            depth: 0,
            kind: GallerySidebarKind::Unsaved,
        });
        entries.push(GallerySidebarEntry {
            label: localization.text(MessageId::GALLERY_RECENTLY_DELETED).to_string(),
            subtitle: None,
            count: Some(self.trash_count()),
            active: matches!(self.route, GalleryRoute::Trash),
            unavailable: false,
            depth: 0,
            kind: GallerySidebarKind::Trash,
        });
        entries
    }

    fn folder_rows(&self, location: Option<&FolderId>) -> Vec<GallerySidebarEntry> {
        let members = self.folder_members(location);
        self.folder_paths_in(location)
            .into_iter()
            .map(|path| GallerySidebarEntry {
                label: stack_leaf(&path).to_owned(),
                subtitle: None,
                count: Some(members.get(path.as_str()).map_or(0, Vec::len)),
                active: self.active_location.as_ref() == location
                    && matches!(&self.route, GalleryRoute::Stack { name } if *name == path),
                unavailable: false,
                depth: path.split('/').count(),
                kind: GallerySidebarKind::Folder { folder: location.cloned(), name: path },
            })
            .collect()
    }

    fn folder_paths_in(&self, location: Option<&FolderId>) -> Vec<String> {
        let listed = self
            .subdirectories
            .iter()
            .filter(|(folder_id, _)| self.folder_in_location(folder_id, location))
            .map(|(_, path)| path.as_str());
        let holding = self.tile_members(location).filter_map(TileMember::stack);
        let mut paths: BTreeSet<String> = BTreeSet::new();
        for path in listed.chain(holding) {
            let mut current = Some(path);
            while let Some(at) = current.filter(|at| paths.insert((*at).to_owned())) {
                current = stack_parent(at);
            }
        }
        let mut paths: Vec<String> = paths.into_iter().collect();
        paths.sort_by(|a, b| a.split('/').cmp(b.split('/')));
        paths
    }

    fn tile_drawings<'a>(&'a self, location: Option<&'a FolderId>) -> impl Iterator<Item = &'a GalleryDrawing> {
        self.effective_drawings().filter(move |d| d.deleted_ms.is_none() && self.drawing_in_location(d, location))
    }

    fn tile_files<'a>(&'a self, location: Option<&'a FolderId>) -> impl Iterator<Item = &'a GalleryImportable> {
        self.importables
            .iter()
            .filter(move |file| self.files == GalleryFiles::All && self.folder_in_location(&file.id.folder, location))
    }

    fn tile_members<'a>(&'a self, location: Option<&'a FolderId>) -> impl Iterator<Item = TileMember<'a>> {
        self.tile_drawings(location).map(TileMember::Drawing).chain(self.tile_files(location).map(TileMember::File))
    }

    fn folder_members<'a>(&'a self, location: Option<&'a FolderId>) -> BTreeMap<&'a str, Vec<TileMember<'a>>> {
        let mut members: BTreeMap<&str, Vec<TileMember<'a>>> = BTreeMap::new();
        for member in self.tile_members(location) {
            let mut current = member.stack();
            while let Some(path) = current {
                members.entry(path).or_default().push(member);
                current = stack_parent(path);
            }
        }
        members
    }

    pub fn drawings_within<'a>(&'a self, path: &'a str) -> Vec<&'a GalleryDrawing> {
        self.tile_drawings(self.active_location.as_ref())
            .filter(|d| d.stack.as_deref().is_some_and(|stack| stack_within(stack, path)))
            .collect()
    }

    fn effective_drawings(&self) -> impl Iterator<Item = &GalleryDrawing> {
        self.drawings.iter().chain(self.pending_drawings.iter().filter(|pending| {
            pending.open_tab.is_none_or(|tab_id| {
                !self
                    .drawings
                    .iter()
                    .any(|saved| saved.deleted_ms.is_none() && saved.open_tab == Some(tab_id))
            }) && !self.drawings.iter().any(|saved| saved.id == pending.id)
        })).chain(self.discarded.iter().flatten().flatten())
    }

    pub fn trash_complete(&self) -> bool {
        self.listed && matches!(self.discarded, Some(Ok(_)))
    }

    pub fn unsaved_drawings(&self) -> impl Iterator<Item = &GalleryDrawing> {
        self.unsaved_tabs.iter().map(|tab| {
            self.effective_drawings().find(|card| card.deleted_ms.is_none() && card.open_tab == tab.card.open_tab).unwrap_or(&tab.card)
        })
    }

    fn place(&self, drawing: &GalleryDrawing, localization: &Localizer) -> Option<String> {
        drawing.stack.as_deref().map(|path| path.replace('/', " / ")).or_else(|| {
            let folder = self.folders.iter().find(|folder| folder.id == drawing.id.folder)?;
            folder.kind.root_path(localization).pop().map(|segment| segment.label)
        })
    }

    pub fn has_non_trashed_drawings(&self) -> bool {
        self.effective_drawings().any(|drawing| drawing.deleted_ms.is_none())
    }

    pub fn trash_count(&self) -> usize {
        self.effective_drawings().filter(|drawing| drawing.deleted_ms.is_some()).count()
    }

    fn importables_in(&self, stack: Option<&str>) -> Vec<GalleryItem> {
        let mut files: Vec<&GalleryImportable> =
            self.tile_files(self.active_location.as_ref()).filter(|file| file.stack.as_deref() == stack).collect();
        files.sort_by(|a, b| {
            b.modified_ms
                .cmp(&a.modified_ms)
                .then_with(|| a.file_name().cmp(b.file_name()))
                .then_with(|| a.id.cmp(&b.id))
        });
        files.into_iter().cloned().map(GalleryItem::Importable).collect()
    }

    pub fn open_import_file_prompt(&mut self, target: GalleryRef) -> u64 {
        self.next_prompt_id = self.next_prompt_id.wrapping_add(1).max(1);
        self.import_file_prompt = Some(target);
        self.import_file_prompt_id = self.next_prompt_id;
        self.import_file_prompt_id
    }

    pub fn take_import_file_prompt(&mut self, id: u64, target: Option<&GalleryRef>) -> Option<GalleryRef> {
        if self.import_file_prompt_id != id {
            return None;
        }
        if let Some(expected) = target
            && self.import_file_prompt.as_ref() != Some(expected)
        {
            return None;
        }
        self.import_file_prompt_id = 0;
        self.import_file_prompt.take()
    }

    pub fn open_copy_file_prompt(&mut self, name: String) -> u64 {
        self.next_prompt_id = self.next_prompt_id.wrapping_add(1).max(1);
        self.copy_file_prompt = Some(name);
        self.copy_file_prompt_id = self.next_prompt_id;
        self.copy_file_prompt_id
    }

    pub fn take_copy_file_prompt(&mut self, id: u64) -> Option<String> {
        if self.copy_file_prompt_id != id {
            return None;
        }
        self.copy_file_prompt_id = 0;
        self.copy_file_prompt.take()
    }

    pub fn open_discard_prompt(&mut self, tabs: Vec<(u64, crate::EditorStamp)>, name: String, kept: bool) {
        self.next_prompt_id = self.next_prompt_id.wrapping_add(1).max(1);
        self.discard_prompt = Some(GalleryDiscardPrompt { id: self.next_prompt_id, tabs, name, kept });
    }

    pub fn take_discard_prompt(&mut self, id: u64) -> Option<Vec<(u64, crate::EditorStamp)>> {
        self.discard_prompt.take_if(|prompt| prompt.id == id).map(|prompt| prompt.tabs)
    }

    pub fn import_file_prompt_view(&self, localization: &Localizer) -> Option<GalleryImportFilePromptView> {
        let cancel_label = localization.text(MessageId::COMMON_CANCEL).to_string();
        if let Some(name) = &self.copy_file_prompt {
            return Some(GalleryImportFilePromptView {
                dialog: crate::DialogIntent::alert(),
                confirm: GalleryAction::ChooseCopyFile { id: self.copy_file_prompt_id },
                cancel: GalleryAction::CancelCopyFile { id: self.copy_file_prompt_id },
                title: localization.text(MessageId::GALLERY_ACTION_SAVE_COPY).to_string(),
                message: name.clone(),
                confirm_label: localization.text(MessageId::COMMON_CHOOSE_FILE).to_string(),
                cancel_label,
                destructive: false,
            });
        }
        if let Some(prompt) = &self.discard_prompt {
            let mut args = FluentArgs::new();
            args.set("name", prompt.name.as_str());
            args.set("count", prompt.tabs.len());
            let title = if prompt.tabs.len() == 1 { MessageId::GALLERY_CONFIRM_DISCARD } else { MessageId::GALLERY_CONFIRM_DISCARD_COUNT };
            return Some(GalleryImportFilePromptView {
                dialog: crate::DialogIntent::alert(),
                confirm: GalleryAction::ConfirmDiscard { id: prompt.id },
                cancel: GalleryAction::CancelDiscard { id: prompt.id },
                title: localization.format(title, &args),
                message: localization.text(if prompt.kept { MessageId::DOCUMENTS_DISCARDED_DESCRIPTION } else { MessageId::DOCUMENTS_UNSAVED_DESCRIPTION }).to_string(),
                confirm_label: localization.text(MessageId::DOCUMENTS_DISCARD).to_string(),
                cancel_label,
                destructive: true,
            });
        }
        let target = self.import_file_prompt.as_ref()?;
        let file = self.importables.iter().find(|file| &file.id == target)?;
        let mut args = FluentArgs::new();
        args.set("name", file.file_name());
        Some(GalleryImportFilePromptView {
            dialog: crate::DialogIntent::alert(),
            confirm: GalleryAction::ConfirmImportFile {
                id: self.import_file_prompt_id,
                target: target.clone(),
            },
            cancel: GalleryAction::CancelImportFile { id: self.import_file_prompt_id },
            title: localization.format(MessageId::GALLERY_IMPORT_FILE_TITLE, &args),
            message: localization.text(MessageId::GALLERY_IMPORT_FILE_BODY).to_string(),
            confirm_label: localization.text(MessageId::COMMON_IMPORT).to_string(),
            cancel_label,
            destructive: false,
        })
    }

    pub fn existing_names_in_scope(&self, location: Option<&FolderId>, stack: Option<&str>) -> Vec<&str> {
        self.effective_drawings()
            .filter(|d| {
                d.deleted_ms.is_none()
                    && self.drawing_in_location(d, location)
                    && d.stack.as_deref() == stack
            })
            .map(|d| d.name.as_str())
            .collect()
    }

    pub fn stack_folders(&self, name: &str) -> Vec<FolderId> {
        self.subdirectories
            .iter()
            .filter(|(folder_id, stack)| stack == name && self.folder_in_location(folder_id, self.active_location.as_ref()))
            .map(|(folder_id, _)| folder_id.clone())
            .collect()
    }

    pub fn folder_roots(&self, path: &str) -> Vec<FolderId> {
        let mut roots = self.stack_folders(path);
        let save = self.save_folder_id();
        let case_clash = self.subdirectories.iter().any(|(folder_id, dir)| {
            folder_id == &save && dir != path && naming::names_collide(dir, path)
        });
        if !case_clash && !roots.contains(&save) {
            roots.push(save);
        }
        roots
    }

    pub fn existing_stack_names(&self) -> Vec<String> {
        self.folder_paths_in(self.active_location.as_ref())
    }

    pub fn child_stack_names(&self, parent: Option<&str>) -> Vec<String> {
        self.existing_stack_names()
            .into_iter()
            .filter(|path| stack_parent(path) == parent)
            .map(|path| stack_leaf(&path).to_owned())
            .collect()
    }

    pub fn shown_stack(&self) -> Option<&str> {
        match &self.route {
            GalleryRoute::Stack { name } => Some(name),
            GalleryRoute::Root | GalleryRoute::Unsaved { .. } | GalleryRoute::Trash => None,
        }
    }

    fn order_scope(&self) -> Option<String> {
        (!matches!(self.route, GalleryRoute::Unsaved { .. } | GalleryRoute::Trash)).then(|| self.order_scope_at(self.shown_stack()))
    }

    fn order_scope_at(&self, at: Option<&str>) -> String {
        let location = self.active_location.as_ref().map_or("", |folder| folder.0.as_str());
        format!("{location}/{}", at.unwrap_or(""))
    }

    fn arrange_in(&self, scope: Option<&str>, items: Vec<GalleryItem>) -> Vec<GalleryItem> {
        let Some(saved) = scope.and_then(|scope| self.order.get(scope)) else { return items };
        let rank: BTreeMap<&str, usize> = saved.iter().enumerate().map(|(rank, key)| (key.as_str(), rank)).collect();
        let (mut placed, unplaced): (Vec<_>, Vec<_>) = items.into_iter().partition(|item| {
            item.key().is_some_and(|key| rank.contains_key(key.order_key().as_str()))
        });
        placed.sort_by_key(|item| item.key().map(|key| rank[key.order_key().as_str()]));
        unplaced.into_iter().chain(placed).collect()
    }

    pub fn reorder(&mut self, items: &[GalleryItemKey], before: Option<&GalleryItemKey>) -> bool {
        let Some(scope) = self.order_scope() else { return false };
        let current: Vec<GalleryItemKey> = self.visible_items().iter().filter_map(GalleryItem::key).collect();
        let mut next: Vec<GalleryItemKey> = current.iter().filter(|key| !items.contains(key)).cloned().collect();
        let at = before.and_then(|before| next.iter().position(|key| key == before)).unwrap_or(next.len());
        let moved = current.iter().filter(|key| items.contains(key)).cloned();
        next.splice(at..at, moved);
        if next == current {
            return false;
        }
        self.order.insert(scope, next.iter().map(GalleryItemKey::order_key).collect());
        true
    }

    pub fn remap_order(&mut self, remaps: &[(GalleryRef, GalleryRef)], location: Option<&FolderId>, renamed_folders: &[(String, String)]) -> bool {
        let drawing_key = |target: &GalleryRef| GalleryItemKey::Drawing { target: target.clone() }.order_key();
        let renamed: Vec<(String, String)> = remaps.iter().map(|(old, new)| (drawing_key(old), drawing_key(new))).collect();
        let before = self.order.clone();
        let loc = location.map_or("", |folder| folder.0.as_str());
        let folder_scopes: Vec<_> = renamed_folders.iter().map(|(old, new)| {
            let old_parent = stack_parent(old).unwrap_or("");
            let renamed_key = (old_parent == stack_parent(new).unwrap_or("")).then(|| format!("/{}", stack_leaf(new)));
            (format!("{loc}/{old_parent}"), format!("/{}", stack_leaf(old)), renamed_key, format!("{loc}/{old}"), format!("{loc}/{new}"))
        }).collect();
        for (scope, keys) in self.order.iter_mut() {
            keys.retain_mut(|key| {
                if let Some((_, new)) = renamed.iter().find(|(old, _)| old == key) {
                    *key = new.clone();
                } else if let Some((_, _, new, _, _)) = folder_scopes.iter().find(|(parent, old, ..)| scope == parent && key == old) {
                    match new { Some(new) => *key = new.clone(), None => return false }
                }
                true
            });
        }
        if !folder_scopes.is_empty() {
            self.order = std::mem::take(&mut self.order)
                .into_iter()
                .map(|(scope, keys)| {
                    let next = folder_scopes.iter().find_map(|(_, _, _, old_scope, new_scope)| stack_rebase(&scope, old_scope, new_scope)).unwrap_or(scope);
                    (next, keys)
                })
                .collect();
        }
        self.order != before
    }

    pub fn visible_items(&self) -> Vec<GalleryItem> {
        match &self.route {
            GalleryRoute::Root => self.items_at(None),
            GalleryRoute::Stack { name } => self.items_at(Some(name)),
            GalleryRoute::Unsaved { .. } => self.unsaved_drawings().cloned().map(GalleryItem::Drawing).collect(),
            GalleryRoute::Trash => {
                let mut trashed: Vec<_> = self
                    .effective_drawings()
                    .filter(|d| d.deleted_ms.is_some())
                    .cloned()
                    .collect();
                trashed.sort_by(|a, b| {
                    b.deleted_ms
                        .unwrap_or(b.modified_ms)
                        .cmp(&a.deleted_ms.unwrap_or(a.modified_ms))
                        .then_with(|| a.name.cmp(&b.name))
                        .then_with(|| a.id.cmp(&b.id))
                });
                trashed.into_iter().map(GalleryItem::Drawing).collect()
            }
        }
    }

    fn items_at(&self, at: Option<&str>) -> Vec<GalleryItem> {
        let location = self.active_location.as_ref();
        let mut members = self.folder_members(location);
        let mut items: Vec<GalleryItem> =
            self.tile_drawings(location).filter(|d| d.stack.as_deref() == at).cloned().map(GalleryItem::Drawing).collect();
        items.extend(self.folder_paths_in(location).into_iter().filter(|path| stack_parent(path) == at).map(|path| {
            let inside = members.remove(path.as_str()).unwrap_or_default();
            GalleryItem::Stack(self.folder_tile(path, inside))
        }));
        items.sort_by(|a, b| b.modified_ms().cmp(&a.modified_ms()).then_with(|| a.name().cmp(b.name())).then_with(|| a.key().cmp(&b.key())));
        let mut items = self.arrange_in(Some(&self.order_scope_at(at)), items);
        items.extend(self.importables_in(at));
        items
    }

    fn folder_tile(&self, path: String, mut members: Vec<TileMember<'_>>) -> GalleryStack {
        members.sort_by(|a, b| b.modified_ms().cmp(&a.modified_ms()).then_with(|| a.name().cmp(b.name())).then_with(|| a.id().cmp(b.id())));
        let pictures = members.iter().copied().filter(|member| {
            member.picture_version(&self.unsaved_tabs).is_some_and(|version| self.unavailable_thumbs.get(member.id()) != Some(&version))
        });
        let cover = pictures.clone().find(|member| member.stack() == Some(path.as_str())).or_else(|| pictures.clone().next());
        let drawings = || members.iter().filter_map(|member| member.drawing());
        GalleryStack {
            name: stack_leaf(&path).to_owned(),
            count: members.len(),
            cover: cover.and_then(|cover| cover.thumb(&self.unsaved_tabs)),
            cover_size: cover.and_then(TileMember::size),
            behind: pictures
                .filter(|member| cover.is_none_or(|cover| cover.id() != member.id()))
                .take(STACK_CARDS - 1)
                .filter_map(|member| Some((member.thumb(&self.unsaved_tabs)?, member.size())))
                .collect(),
            modified_ms: members.first().map_or(0, |member| member.modified_ms()),
            status: drawings().filter_map(|drawing| drawing.status(&self.unsaved_tabs)).max(),
            has_on_this_device: drawings().any(|d| d.on_this_device),
            path,
        }
    }

    pub fn move_to_primary_label(&self, localization: &Localizer) -> Option<String> {
        let primary = self.primary_folder()?;
        if primary.role != FolderRole::Primary || !primary.access.is_writable() {
            return None;
        }
        let folder = primary.label(localization);
        let mut args = FluentArgs::new();
        args.set("folder", folder.as_str());
        Some(localization.format(MessageId::GALLERY_ACTION_MOVE_TO_FOLDER, &args))
    }

    pub fn validate_rename(&self, target: &RenameTarget, text: &str, localization: &Localizer) -> Result<String, String> {
        match target {
            RenameTarget::Drawing(id) => {
                let current = self.effective_drawings().find(|d| &d.id == id);
                let stack = current.and_then(|d| d.stack.as_deref());
                let current_name = current.map(|d| d.name.as_str());
                let existing = self.existing_names_in_scope(self.active_location.as_ref(), stack);
                validate_drawing_name(text, &existing, current_name).map_err(|error| error.message(localization))
            }
            RenameTarget::Stack { name, .. } => {
                let siblings = self.child_stack_names(stack_parent(name));
                let existing: Vec<&str> = siblings.iter().map(String::as_str).collect();
                validate_stack_name(text, &existing, Some(stack_leaf(name))).map_err(|error| error.message(localization))
            }
        }
    }

    pub fn current_name(&self, target: &RenameTarget) -> String {
        match target {
            RenameTarget::Drawing(id) => self
                .effective_drawings()
                .find(|d| &d.id == id)
                .map(|d| d.name.clone())
                .unwrap_or_default(),
            RenameTarget::Stack { name, .. } => stack_leaf(name).to_owned(),
        }
    }

    pub fn begin_rename(&mut self, target: RenameTarget) -> bool {
        if let RenameTarget::Stack { location, .. } = &target
            && *location != self.active_location
        {
            return false;
        }
        let text = self.current_name(&target);
        self.next_rename_id = self.next_rename_id.wrapping_add(1).max(1);
        self.rename = Some(GalleryRenameDraft {
            id: self.next_rename_id,
            target,
            text,
            error: None,
        });
        true
    }

    pub fn edit_rename(&mut self, id: u64, text: String, localization: &Localizer) -> bool {
        let Some(target) = self
            .rename
            .as_ref()
            .filter(|draft| draft.id == id)
            .map(|draft| draft.target.clone())
        else {
            return false;
        };
        let error = self.validate_rename(&target, &text, localization).err();
        if let Some(draft) = self.rename.as_mut() {
            draft.text = text;
            draft.error = error;
        }
        true
    }

    pub fn cancel_rename(&mut self, id: u64) -> bool {
        if self.rename.as_ref().is_none_or(|draft| draft.id != id) {
            return false;
        }
        self.rename = None;
        true
    }

    pub fn toggle_select_mode(&mut self) {
        self.select_mode = !self.select_mode;
        if !self.select_mode {
            self.clear_selection();
        }
        self.rename = None;
    }

    pub fn start_selecting(&mut self, item: GalleryItemKey) {
        self.select_mode = true;
        self.clear_selection();
        self.rename = None;
        match item {
            GalleryItemKey::Drawing { target } => {
                self.selected.insert(target);
            }
            GalleryItemKey::Folder { name } => {
                self.selected_folders.insert(name);
            }
        }
    }

    pub fn toggle_select_folder(&mut self, name: String) {
        if !self.selected_folders.remove(&name) {
            self.selected_folders.insert(name);
        }
    }

    pub fn selected_refs(&self) -> BTreeSet<GalleryRef> {
        let mut refs = self.selected.clone();
        for name in &self.selected_folders {
            refs.extend(self.drawings_within(name).into_iter().map(|drawing| drawing.id.clone()));
        }
        refs
    }

    fn selected_tiles(&self) -> usize {
        self.selected.len() + self.selected_folders.len()
    }

    pub fn ungroup_order(&mut self, name: &str) -> bool {
        let Some(scope) = self.order_scope().filter(|_| stack_parent(name) == self.shown_stack()) else { return false };
        let folder = GalleryItemKey::Folder { name: name.to_owned() };
        let mut next: Vec<GalleryItemKey> = self.visible_items().iter().filter_map(GalleryItem::key).collect();
        let Some(at) = next.iter().position(|key| *key == folder) else { return false };
        let contents = self.order_scope_at(Some(name));
        let members: Vec<GalleryItemKey> = self.items_at(Some(name)).iter().filter_map(GalleryItem::key).collect();
        next.splice(at..=at, members);
        self.order.remove(&contents);
        self.order = std::mem::take(&mut self.order)
            .into_iter()
            .map(|(key, keys)| (stack_rebase(&key, &contents, scope.trim_end_matches('/')).unwrap_or(key), keys))
            .collect();
        self.order.insert(scope, next.iter().map(GalleryItemKey::order_key).collect());
        true
    }

    pub fn toggle_select(&mut self, target: GalleryRef) {
        if !self.selected.remove(&target) {
            self.selected.insert(target);
        }
    }

    pub fn select_all_visible(&mut self) {
        self.clear_selection();
        for item in self.visible_items() {
            match item {
                GalleryItem::Drawing(drawing) => {
                    self.selected.insert(drawing.id);
                }
                GalleryItem::Stack(stack) => {
                    self.selected_folders.insert(stack.path);
                }
                GalleryItem::Importable(_) => {}
            }
        }
    }

    pub fn clear_selection(&mut self) {
        self.selected.clear();
        self.selected_folders.clear();
    }

    pub fn keep_selected(&mut self, tabs: &[u64]) {
        let kept: BTreeSet<GalleryRef> = self.unsaved_drawings().filter(|drawing| drawing.open_tab.is_some_and(|tab| tabs.contains(&tab))).map(|drawing| drawing.id.clone()).collect();
        self.selected.retain(|id| kept.contains(id));
        if tabs.is_empty() { self.selected_folders.clear(); self.select_mode = false; }
    }

    pub fn show_location(&mut self, location: Option<FolderId>) {
        self.active_location = location;
        self.route = GalleryRoute::Root;
        self.rename = None;
        self.select_mode = false;
        self.clear_selection();
    }

    pub fn prune_selected_drawings(&mut self) {
        let live: BTreeSet<GalleryRef> = self.effective_drawings().filter(|_| !self.route.is_unsaved()).chain(self.unsaved_drawings()).map(|d| d.id.clone()).collect();
        self.selected.retain(|id| live.contains(id));
    }

    pub fn prune_selection(&mut self) {
        self.prune_selected_drawings();
        let folders: BTreeSet<String> = self.existing_stack_names().into_iter().collect();
        self.selected_folders.retain(|name| folders.contains(name));
        if self.active_location.as_ref().is_some_and(|id| !self.folders.iter().any(|folder| &folder.id == id)) {
            self.active_location = None;
            self.route = GalleryRoute::Root;
        }
    }

    pub fn return_to_drawing_folder(&mut self, drawing: &GalleryRef) {
        let stays = self.route.is_unsaved() && self.unsaved_drawings().any(|unsaved| unsaved.id == *drawing);
        if stays || self.screen != ScreenMode::Canvas || !self.folders.iter().any(|folder| folder.id == drawing.folder) {
            return;
        }
        if !self.folder_in_location(&drawing.folder, self.active_location.as_ref()) {
            self.active_location = (!self.folder_in_location(&drawing.folder, None)).then(|| drawing.folder.clone());
        }
        self.route = stack_parent(&drawing.entry.0).map_or(GalleryRoute::Root, |stack| GalleryRoute::Stack { name: stack.to_owned() });
        self.leave_missing_stack();
    }

    pub fn enter_unsaved(&mut self) {
        if !self.route.is_unsaved() {
            self.route = GalleryRoute::Unsaved { back: Box::new(std::mem::take(&mut self.route)) };
        }
    }

    pub fn leave_route(&mut self) {
        let parent = || self.shown_stack().and_then(stack_parent).map_or(GalleryRoute::Root, |parent| GalleryRoute::Stack { name: parent.to_owned() });
        self.route = if self.route.is_unsaved() { self.folder_route().clone() } else { parent() };
        self.leave_missing_stack();
    }

    pub fn lacks_folder(&self, location: Option<&FolderId>, path: &str) -> bool {
        let mut roots = self.folders.iter().filter(|folder| self.folder_in_location(&folder.id, location)).peekable();
        roots.peek().is_some()
            && roots.all(|root| root.access == GalleryAccessState::Ready)
            && !self.subdirectories.iter().any(|(root, listed)| listed == path && self.folder_in_location(root, location))
    }

    pub fn leave_missing_stack(&mut self) {
        let GalleryRoute::Stack { name } = &self.route else { return };
        let existing = self.existing_stack_names();
        let mut kept = Some(name.as_str());
        while let Some(path) = kept.filter(|path| !existing.iter().any(|known| known == path)) {
            kept = stack_parent(path);
        }
        self.route = kept.map_or(GalleryRoute::Root, |path| GalleryRoute::Stack { name: path.to_owned() });
    }

    pub fn selection_actions(
        &self,
        capabilities: GalleryCapabilities,
        localization: &Localizer,
    ) -> Vec<GalleryBulkAction> {
        let count = self.selected_tiles();
        let any = count > 0;
        if matches!(self.route, GalleryRoute::Trash) {
            return vec![
                GalleryBulkAction {
                    kind: GalleryBulkActionKind::Restore,
                    label: localization.text(MessageId::GALLERY_ACTION_RESTORE).to_string(),
                    enabled: any,
                    destructive: false,
                },
                GalleryBulkAction {
                    kind: GalleryBulkActionKind::DeletePermanently,
                    label: localization.text(MessageId::GALLERY_ACTION_DELETE_PERMANENTLY).to_string(),
                    enabled: any,
                    destructive: true,
                },
            ];
        }
        let selected = self.selected_refs();
        let saved_count = selected.iter().filter(|id| !id.is_pending()).count();
        let can_share = if capabilities.share_files { saved_count > 0 } else { selected.len() == 1 && saved_count == 1 };
        let can_duplicate = saved_count > 0 || !self.selected_folders.is_empty();
        let mut actions = vec![
            GalleryBulkAction {
                kind: GalleryBulkActionKind::Share,
                label: localization
                    .text(if capabilities.share_files {
                        MessageId::GALLERY_ACTION_SHARE
                    } else {
                        MessageId::GALLERY_ACTION_EXPORT
                    })
                    .to_string(),
                enabled: can_share,
                destructive: false,
            },
            GalleryBulkAction {
                kind: GalleryBulkActionKind::Duplicate,
                label: localization.text(MessageId::GALLERY_ACTION_DUPLICATE).to_string(),
                enabled: can_duplicate,
                destructive: false,
            },
        ];
        if matches!(self.route, GalleryRoute::Root) {
            let max_h = if self.selected_folders.is_empty() { 0 } else {
                max_folder_height(self.existing_stack_names().iter().map(String::as_str), &self.selected_folders)
            };
            actions.push(GalleryBulkAction {
                kind: GalleryBulkActionKind::Stack,
                label: localization.text(MessageId::GALLERY_ACTION_STACK).to_string(),
                enabled: count >= 2 && max_h < MAX_FOLDER_DEPTH,
                destructive: false,
            });
        }
        let any_on_device = self.effective_drawings().any(|d| !d.id.is_pending() && selected.contains(&d.id) && d.on_this_device);
        if any_on_device && let Some(label) = self.move_to_primary_label(localization) {
            actions.push(GalleryBulkAction {
                kind: GalleryBulkActionKind::MoveToPrimary,
                label,
                enabled: true,
                destructive: false,
            });
        }
        if !matches!(self.route, GalleryRoute::Trash) && !self.selected_folders.is_empty() {
            actions.push(GalleryBulkAction {
                kind: GalleryBulkActionKind::Ungroup,
                label: localization.text(MessageId::GALLERY_ACTION_UNGROUP).to_string(),
                enabled: true,
                destructive: false,
            });
        }
        actions.push(GalleryBulkAction {
            kind: GalleryBulkActionKind::Delete,
            label: localization.text(MessageId::GALLERY_ACTION_DELETE).to_string(),
            enabled: any,
            destructive: true,
        });
        actions
    }

    pub fn item_context_menu(
        &self,
        item: &GalleryItem,
        platform: Platform,
        capabilities: GalleryCapabilities,
        localization: &Localizer,
    ) -> ContextMenu {
        let move_label = self.move_to_primary_label(localization);
        let folders = self.existing_stack_names();
        build_item_context_menu(
            item,
            platform,
            capabilities,
            move_label.as_deref(),
            &folders,
            self.active_location.as_ref(),
            localization,
        )
    }

    pub fn banner_view(&self, localization: &Localizer) -> Option<GalleryBannerView> {
        let state = self
            .banner
            .as_ref()
            .or_else(|| self.primary_folder().map(|folder| &folder.access))?;
        match state {
            GalleryAccessState::Ready => None,
            GalleryAccessState::Unreachable => {
                let primary = self.primary_folder();
                let private = matches!(
                    primary.map(|folder| &folder.kind),
                    Some(GalleryFolderKind::OnDevice | GalleryFolderKind::Browser)
                );
                let text = if let Some(fallback) = self.fallback_folder().filter(|_| !private) {
                    let folder = primary
                        .map(|folder| folder.label(localization))
                        .unwrap_or_else(|| localization.text(MessageId::GALLERY_FOLDER_DOCUMENTS).to_string());
                    let place = fallback.label(localization);
                    let mut args = FluentArgs::new();
                    args.set("folder", folder.as_str());
                    args.set("place", place.as_str());
                    localization.format(MessageId::GALLERY_BANNER_UNREACHABLE, &args)
                } else {
                    localization.text(MessageId::GALLERY_BANNER_UNREACHABLE_NO_FALLBACK).to_string()
                };
                Some(GalleryBannerView {
                    text,
                    actions: vec![GalleryBannerAction {
                        kind: GalleryBannerActionKind::Retry,
                        label: localization.text(MessageId::GALLERY_ACTION_RETRY).to_string(),
                    }],
                })
            }
            GalleryAccessState::ReadOnly => Some(GalleryBannerView {
                text: localization.text(MessageId::GALLERY_BANNER_READ_ONLY).to_string(),
                actions: vec![GalleryBannerAction {
                    kind: GalleryBannerActionKind::SaveCopy,
                    label: localization.text(MessageId::GALLERY_ACTION_SAVE_COPY).to_string(),
                }],
            }),
            GalleryAccessState::DiskFull { name } => {
                let mut args = FluentArgs::new();
                args.set("name", name.as_str());
                Some(GalleryBannerView {
                    text: localization.format(MessageId::GALLERY_BANNER_DISK_FULL, &args),
                    actions: vec![GalleryBannerAction {
                        kind: GalleryBannerActionKind::SaveCopy,
                        label: localization.text(MessageId::GALLERY_ACTION_SAVE_COPY).to_string(),
                    }],
                })
            }
            GalleryAccessState::SafariEvictionRisk if !self.safari_notice_dismissed => Some(GalleryBannerView {
                text: localization.text(MessageId::GALLERY_NOTICE_SAFARI_STORAGE).to_string(),
                actions: vec![GalleryBannerAction {
                    kind: GalleryBannerActionKind::Dismiss,
                    label: localization.text(MessageId::COMMON_CLOSE).to_string(),
                }],
            }),
            GalleryAccessState::SafariEvictionRisk => None,
        }
    }

    pub fn view(&self, capabilities: GalleryCapabilities, can_return_to_canvas: bool, localization: &Localizer) -> GalleryView {
        let items = self.visible_items();
        let trash_note = matches!(self.route, GalleryRoute::Trash)
            .then(|| localization.text(if matches!(self.discarded, Some(Err(_))) {
                MessageId::GALLERY_RECENTLY_DELETED_UNAVAILABLE
            } else {
                MessageId::GALLERY_RECENTLY_DELETED_NOTE
            }).to_string());
        let empty = items.is_empty() && match self.route {
            GalleryRoute::Unsaved { .. } => self.listed,
            GalleryRoute::Trash => self.trash_complete(),
            _ => false,
        };
        let selected = self.selected_refs();
        let selected_unsaved = self.unsaved_drawings().map(|drawing| drawing.id.clone()).filter(|id| selected.contains(id)).collect();
        let places = self.unsaved_drawings()
            .filter(|drawing| self.route.is_unsaved() && self.unsaved_drawings().filter(|other| other.name == drawing.name).count() > 1)
            .filter_map(|drawing| Some((drawing.id.clone(), self.place(drawing, localization)?)))
            .collect();
        let saving = self.unsaved_tabs.iter().zip(self.unsaved_drawings()).filter(|(tab, _)| tab.saving).map(|(_, drawing)| drawing.id.clone()).collect();
        let save_progress = self.save_progress.map(|progress| GalleryImportProgressView::of_saves(progress, localization));
        let import_progress = save_progress.or_else(|| Some(self.import_progress.as_ref().filter(|progress| !progress.quiet)?.view(localization)));
        let import_summary = self
            .import_summary
            .as_ref()
            .map(|summary| summary.view(localization));
        GalleryView {
            screen: self.screen,
            route: self.route.clone(),
            active_location: self.active_location.clone(),
            path: self.path(localization),
            sidebar: self.sidebar(capabilities, localization),
            items,
            places,
            unsaved_tabs: self.unsaved_tabs.clone(),
            empty,
            select_mode: self.select_mode,
            selected,
            selected_folders: self.selected_folders.clone(),
            selected_count: self.selected_tiles(),
            selected_unsaved,
            saving,
            saving_several: self.save_progress.is_some(),
            bulk_actions: if self.route.is_unsaved() { Vec::new() } else { self.selection_actions(capabilities, localization) },
            rename: self.rename.clone(),
            banner: self.banner_view(localization),
            import_progress,
            import_summary,
            import_file_prompt: self.import_file_prompt_view(localization),
            can_return_to_canvas,
            trash_note,
            trash_complete: self.trash_complete(),
            capabilities,
            move_to_primary_label: self.move_to_primary_label(localization),
            active_drawing: None,
            active_canvas_size: None,
            active_paper_color: None,
            opening: None,
            ref_keys: Arc::new(BTreeMap::new()),
            left_picture: None,
            paper_colors: BTreeMap::new(),
            parked_views: BTreeMap::new(),
            flight: None,
            texture_gen: 0,
            files: self.files,
        }
    }
}

fn max_folder_height<'a>(all_folders: impl IntoIterator<Item = &'a str>, selected: &BTreeSet<String>) -> usize {
    if selected.is_empty() { return 0; }
    all_folders.into_iter()
        .flat_map(|path| std::iter::successors(Some(path), |p| stack_parent(p)).enumerate())
        .filter(|(_, p)| selected.contains(*p))
        .map(|(i, _)| i + 1)
        .max()
        .unwrap_or(1)
}

fn move_to_folder_menu_item(
    existing_folders: &[String],
    allow_new: bool,
    localization: &Localizer,
    mut action: impl FnMut(Option<String>) -> GalleryAction,
) -> ContextMenuItem {
    let label = localization.text(MessageId::GALLERY_ACTION_STACK).to_string();
    if existing_folders.is_empty() {
        return ContextMenuItem {
            enabled: allow_new,
            ..ContextMenuItem::command(label, UiAction::Gallery { action: action(None) })
        };
    }
    let existing: Vec<ContextMenuItem> = existing_folders
        .iter()
        .map(|name| ContextMenuItem::command(name.replace('/', " / "), UiAction::Gallery { action: action(Some(name.clone())) }))
        .collect();
    let mut sections = vec![existing];
    if allow_new {
        sections.push(vec![ContextMenuItem::command(
            localization.text(MessageId::GALLERY_ACTION_NEW_FOLDER_PROMPT).to_string(),
            UiAction::Gallery { action: action(None) },
        )]);
    }
    ContextMenuItem::submenu(&label, sections)
}

fn build_item_context_menu(
    item: &GalleryItem,
    platform: Platform,
    capabilities: GalleryCapabilities,
    move_to_primary_label: Option<&str>,
    existing_folders: &[String],
    active_location: Option<&FolderId>,
    localization: &Localizer,
) -> ContextMenu {
    let cmd = |label: String, action: GalleryAction| {
        ContextMenuItem::command(label, UiAction::Gallery { action })
    };
    match item {
        GalleryItem::Importable(file) => ContextMenu {
            title: file.file_name().to_owned(),
            sections: vec![vec![cmd(
                localization.text(MessageId::COMMON_IMPORT).to_string(),
                GalleryAction::ImportFile { target: file.id.clone() },
            )]],
        },
        GalleryItem::Drawing(drawing) if drawing.deleted_ms.is_some() => ContextMenu {
            title: drawing.name.clone(),
            sections: vec![
                vec![cmd(
                    localization.text(MessageId::GALLERY_ACTION_RESTORE).to_string(),
                    GalleryAction::Restore { targets: vec![drawing.id.clone()] },
                )],
                vec![cmd(
                    localization.text(MessageId::GALLERY_ACTION_DELETE_PERMANENTLY).to_string(),
                    GalleryAction::DeletePermanently { targets: vec![drawing.id.clone()] },
                )],
            ],
        },
        GalleryItem::Drawing(drawing) => {
            let mut primary = vec![
                cmd(
                    localization.text(MessageId::GALLERY_ACTION_OPEN).to_string(),
                    GalleryAction::OpenDrawing { target: drawing.id.clone() },
                ),
                cmd(
                    localization.text(MessageId::GALLERY_ACTION_RENAME).to_string(),
                    GalleryAction::BeginRename { target: RenameTarget::Drawing(drawing.id.clone()) },
                ),
                cmd(
                    localization.text(MessageId::GALLERY_ACTION_DUPLICATE).to_string(),
                    GalleryAction::Duplicate { targets: vec![drawing.id.clone()] },
                ),
                move_to_folder_menu_item(
                    existing_folders,
                    drawing.stack.as_deref().is_none_or(|name| name.split('/').count() < MAX_FOLDER_DEPTH),
                    localization,
                    |into_stack| GalleryAction::Stack { targets: vec![drawing.id.clone()], into_stack },
                ),
            ];
            if drawing.stack.is_some() {
                primary.push(cmd(
                    localization.text(MessageId::GALLERY_ACTION_UNSTACK).to_string(),
                    GalleryAction::Unstack { targets: vec![drawing.id.clone()] },
                ));
            }
            if drawing.on_this_device && let Some(label) = move_to_primary_label {
                primary.push(cmd(
                    label.to_owned(),
                    GalleryAction::MoveToPrimary { targets: vec![drawing.id.clone()] },
                ));
            }
            if drawing.has_import_report {
                primary.push(cmd(
                    localization.text(MessageId::COMMAND_IMPORT_REPORT).to_string(),
                    GalleryAction::OpenImportReport { target: drawing.id.clone() },
                ));
            }
            let organize = primary.split_off(1);
            let mut delivery = vec![cmd(
                localization
                    .text(if capabilities.share_files {
                        MessageId::GALLERY_ACTION_SHARE
                    } else {
                        MessageId::GALLERY_ACTION_EXPORT
                    })
                    .to_string(),
                GalleryAction::Share { targets: vec![drawing.id.clone()] },
            )];
            if capabilities.show_in_files {
                delivery.push(cmd(
                    show_in_files_label(platform, localization).to_string(),
                    GalleryAction::RevealInFiles { target: drawing.id.clone() },
                ));
            }
            ContextMenu {
                title: drawing.name.clone(),
                sections: vec![
                    primary,
                    organize,
                    delivery,
                    vec![cmd(
                        localization.text(MessageId::GALLERY_ACTION_DELETE).to_string(),
                        GalleryAction::Delete { targets: vec![drawing.id.clone()] },
                    )],
                ],
            }
        }
        GalleryItem::Stack(stack) => {
            let mut actions = vec![
                cmd(
                    localization.text(MessageId::GALLERY_ACTION_OPEN).to_string(),
                    GalleryAction::EnterStack { name: stack.path.clone() },
                ),
                cmd(
                    localization.text(MessageId::GALLERY_ACTION_RENAME).to_string(),
                    GalleryAction::BeginRename {
                        target: RenameTarget::Stack {
                            name: stack.path.clone(),
                            location: active_location.cloned(),
                        },
                    },
                ),
            ];
            if capabilities.show_in_files {
                actions.push(cmd(
                    show_in_files_label(platform, localization).to_string(),
                    GalleryAction::RevealStack { name: stack.path.clone() },
                ));
            }
            if stack.has_on_this_device && let Some(label) = move_to_primary_label {
                actions.push(cmd(
                    label.to_owned(),
                    GalleryAction::MoveStackToPrimary {
                        name: stack.path.clone(),
                        location: active_location.cloned(),
                    },
                ));
            }
            ContextMenu {
                title: stack.name.clone(),
                sections: vec![
                    actions,
                    vec![cmd(
                        localization.text(MessageId::GALLERY_ACTION_DELETE).to_string(),
                        GalleryAction::DeleteStack {
                            name: stack.path.clone(),
                            location: active_location.cloned(),
                        },
                    )],
                ],
            }
        }
    }
}
