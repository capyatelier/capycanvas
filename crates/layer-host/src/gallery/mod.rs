#[cfg(not(target_arch = "wasm32"))]
pub mod android;
pub mod folder;
mod listing;
#[cfg(not(target_arch = "wasm32"))]
pub mod native;
pub mod opfs;
pub mod thumb_cache;
mod write_turn;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

#[cfg(not(target_arch = "wasm32"))]
pub use android::{
    AndroidGalleryBackend, AndroidGalleryBridge, AndroidRawEntry, AndroidWriteReply, SafStore,
    android_shared_folder_name,
};
pub use folder::{FolderGallery, save_staged};
pub use write_turn::{OwnFile, ReadyGuard, Replacing, SaveGuard, WritePermit, WriteTo, begin_replacing, look_at_own_file};
pub use listing::Listing;
#[cfg(not(target_arch = "wasm32"))]
use folder::save_checked;
#[cfg(not(target_arch = "wasm32"))]
pub use native::{
    AddedFolderGuard, AddedFolderResolver, CloudStateProbe, DownloadStarter, FsStore,
    GalleryFolderRoot, NativeGalleryBackend, ResolvedAddedFolder,
};
#[cfg(target_arch = "wasm32")]
pub use opfs::{OpfsFileHasher, OpfsGalleryBackend, OpfsStore, OpfsThumbStore};
pub use thumb_cache::{
    MAX_THUMBNAIL_CACHE_BYTES, MemoryThumbStore, StoredThumbEntry, ThumbCacheStore,
    ThumbCacheWrite, ThumbnailCache,
};

use layer_core::package::ImmutableBacking;
use layer_core::package::preview::{MAX_PREVIEW_BYTES, MAX_PREVIEW_DIMENSION, Preview};
use layer_core::package::codec::PackageSummary;
use layer_ui::gallery::{
    CloudState, FileObservation, FolderId, FolderRole, GalleryAccessState, GalleryDrawing, GalleryImportable,
    GalleryFolder, GalleryFolderKind, GalleryRef,
};
use layer_ui::{DestinationFingerprint, icloud_placeholder_stem};
use std::future::Future;
#[cfg(not(target_arch = "wasm32"))]
use std::io::{Read, Seek, SeekFrom};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, atomic::AtomicBool};

pub type GalleryFuture<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

#[cfg(not(target_arch = "wasm32"))]
pub trait GalleryThread: Send + Sync {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send + Sync> GalleryThread for T {}
#[cfg(target_arch = "wasm32")]
pub trait GalleryThread {}
#[cfg(target_arch = "wasm32")]
impl<T> GalleryThread for T {}

#[cfg(not(target_arch = "wasm32"))]
pub type PackageWriter = Box<dyn FnMut(&mut dyn Write) -> Result<(), String> + Send>;
#[cfg(target_arch = "wasm32")]
pub type PackageWriter = Box<dyn FnMut(&mut dyn Write) -> Result<(), String>>;

#[cfg(not(target_arch = "wasm32"))]
pub type WriteFn<'a> = &'a mut (dyn FnMut(&mut dyn Write) -> Result<(), String> + Send);
#[cfg(target_arch = "wasm32")]
pub type WriteFn<'a> = &'a mut dyn FnMut(&mut dyn Write) -> Result<(), String>;

#[cfg(not(target_arch = "wasm32"))]
pub type BeforePublishFn<'a> = &'a mut (dyn FnMut() -> Result<(), GalleryBackendError> + Send);
#[cfg(target_arch = "wasm32")]
pub type BeforePublishFn<'a> = &'a mut dyn FnMut() -> Result<(), GalleryBackendError>;

#[cfg(not(target_arch = "wasm32"))]
pub type StagedStreamWriter = Arc<dyn Fn(&mut dyn Write) -> Result<(), String> + Send + Sync>;
#[cfg(target_arch = "wasm32")]
pub type StagedStreamWriter = Arc<dyn Fn(&mut dyn Write) -> Result<(), String>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThumbRead { pub decode: bool, pub write_disk: bool, pub evict: bool }
impl ThumbRead { pub const WANTED: Self = Self { decode: true, write_disk: true, evict: true }; }

pub type ThumbnailRead = Result<Option<(ThumbMeta, Option<GalleryDecodedThumb>, Option<ThumbCacheWrite>)>, GalleryBackendError>;

#[cfg(not(target_arch = "wasm32"))]
pub type NativeFileOpener = Arc<dyn Fn() -> std::io::Result<std::fs::File> + Send + Sync>;

#[derive(Clone)]
pub struct OpenedGalleryFile {
    pub name: String,
    pub uri: String,
    pub local_path: Option<PathBuf>,
    pub bytes_data: Option<Vec<u8>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub open_native: Option<NativeFileOpener>,
    #[cfg(target_arch = "wasm32")]
    pub blob: Option<web_sys::File>,
    pub modified_ms: u64,
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GalleryBackendError {
    Unreachable(String),
    ReadOnly(String),
    DiskFull { name: String, detail: String },
    NotFound(String),
    AlreadyExists(String),
    CannotCreateBeside(String),
    Unverified { target: String, written: Vec<DestinationFingerprint>, cause: Box<GalleryBackendError> },
    HoldsOtherFiles(String),
    Invalid(String),
    Io(String),
}

impl GalleryBackendError {
    pub fn access_state(&self) -> Option<GalleryAccessState> {
        match self {
            Self::Unreachable(_) => Some(GalleryAccessState::Unreachable),
            Self::ReadOnly(_) => Some(GalleryAccessState::ReadOnly),
            Self::DiskFull { name, .. } => Some(GalleryAccessState::DiskFull { name: name.clone() }),
            Self::Unverified { cause, .. } => cause.access_state(),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileChange {
    Moved(GalleryRef),
    Removed,
    Doubled { to: GalleryRef, old_seen: bool, error: GalleryBackendError },
    Failed(GalleryBackendError),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GalleryChange {
    pub files: Vec<(GalleryRef, FileChange)>,
    pub folders: Vec<(String, String)>,
    pub copies: Vec<GalleryRef>,
    pub error: Option<GalleryBackendError>,
}

impl GalleryChange {
    pub fn refused(files: &[GalleryRef], error: GalleryBackendError) -> Self {
        Self { files: files.iter().map(|id| (id.clone(), FileChange::Failed(error.clone()))).collect(), error: Some(error), ..Self::default() }
    }
    pub fn absorb(&mut self, other: Self) {
        self.files.extend(other.files);
        self.folders.extend(other.folders);
        self.copies.extend(other.copies);
        self.error = self.error.take().or(other.error);
    }
    pub fn moved(&self) -> Vec<(GalleryRef, GalleryRef)> {
        self.files.iter().filter_map(|(id, change)| match change {
            FileChange::Moved(to) => Some((id.clone(), to.clone())),
            _ => None,
        }).collect()
    }
    pub fn first_error(&self) -> Option<&GalleryBackendError> {
        self.error.as_ref().or_else(|| self.files.iter().find_map(|(_, change)| match change {
            FileChange::Failed(error) | FileChange::Doubled { error, .. } => Some(error),
            FileChange::Moved(_) | FileChange::Removed => None,
        }))
    }
}

impl From<GalleryBackendError> for GalleryChange {
    fn from(error: GalleryBackendError) -> Self { Self { error: Some(error), ..Self::default() } }
}

impl std::fmt::Display for GalleryBackendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreachable(m) | Self::ReadOnly(m) | Self::NotFound(m)
            | Self::AlreadyExists(m) | Self::CannotCreateBeside(m)
            | Self::Invalid(m) | Self::Io(m) => f.write_str(m),
            Self::DiskFull { detail, .. } => f.write_str(detail),
            Self::HoldsOtherFiles(name) => write!(f, "{name} still has files in it"),
            Self::Unverified { cause, .. } => cause.fmt(f),
        }
    }
}

impl From<GalleryBackendError> for String {
    fn from(error: GalleryBackendError) -> Self { error.to_string() }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GalleryListingEntry {
    pub drawing: GalleryDrawing,
    pub local_path: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GalleryListing {
    pub folders: Vec<GalleryFolder>,
    pub subfolders: Vec<(FolderId, String)>,
    pub entries: Vec<GalleryListingEntry>,
    pub importables: Vec<GalleryImportable>,
    pub dir_stamp: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GalleryStageTarget {
    pub dir: Option<PathBuf>,
    pub stack: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GalleryDecodedThumb {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

const THUMB_JPEG_QUALITY: u8 = 90;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbImage {
    bytes: Arc<[u8]>,
    jpeg: bool,
}

impl ThumbImage {
    pub fn png(bytes: Arc<[u8]>) -> Self {
        Self { bytes, jpeg: false }
    }

    pub fn compact(preview: &Preview) -> Self {
        let [width, height] = preview.size();
        let pixels = preview.pixels();
        let opaque = pixels.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == u8::MAX);
        opaque
            .then(|| {
                libjpeg_turbo_rs::Encoder::new(pixels, width as usize, height as usize, libjpeg_turbo_rs::PixelFormat::Rgbx)
                    .quality(THUMB_JPEG_QUALITY)
                    .subsampling(libjpeg_turbo_rs::Subsampling::S420)
                    .encode()
                    .ok()
            })
            .flatten()
            .filter(|jpeg| jpeg.len() * 3 < preview.encoded().len())
            .map_or_else(|| Self::png(preview.encoded().clone()), |jpeg| Self { bytes: jpeg.into(), jpeg: true })
    }

    pub fn decode(&self) -> Result<GalleryDecodedThumb, String> {
        if self.jpeg {
            let bound = MAX_PREVIEW_DIMENSION as usize;
            let limits = libjpeg_turbo_rs::DecodeLimits { max_width: bound, max_height: bound, max_scans: 1, max_memory: Some(MAX_PREVIEW_BYTES as u64), ..Default::default() };
            let mut decoder = libjpeg_turbo_rs::Decoder::new_with_limits(&self.bytes, limits).map_err(|error| error.to_string())?;
            decoder.set_stop_on_warning(true);
            decoder.set_output_format(libjpeg_turbo_rs::PixelFormat::Rgba);
            let image = decoder.decode_image().map_err(|error| error.to_string())?;
            return Ok(GalleryDecodedThumb { width: image.width as u32, height: image.height as u32, rgba: image.data });
        }
        let preview = Preview::decode(self.bytes.clone())?;
        let [width, height] = preview.size();
        Ok(GalleryDecodedThumb { width, height, rgba: premultiply_rgba(preview.pixels()) })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ThumbMeta {
    pub canvas_size: Option<[u32; 2]>,
    pub has_import_report: bool,
    pub has_import_notes: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedThumbnail {
    pub meta: ThumbMeta,
    pub image: Option<ThumbImage>,
}

enum StagedPayload {
    #[cfg(not(target_arch = "wasm32"))]
    Path {
        path: PathBuf,
        spool: Option<layer_core::package::spool::SpooledFile>,
    },
    Stream {
        writer: StagedStreamWriter,
        len: u64,
    },
}

pub struct StagedGalleryFile {
    folder: FolderId,
    stack: Option<String>,
    payload: StagedPayload,
    synced: bool,
    committed: bool,
}

impl std::fmt::Debug for StagedGalleryFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut s = f.debug_struct("StagedGalleryFile");
        s.field("folder", &self.folder)
            .field("stack", &self.stack)
            .field("synced", &self.synced)
            .field("committed", &self.committed);
        match &self.payload {
            #[cfg(not(target_arch = "wasm32"))]
            StagedPayload::Path { path, .. } => { s.field("path", path); }
            StagedPayload::Stream { len, .. } => { s.field("stream_len", len); }
        }
        s.finish()
    }
}

impl StagedGalleryFile {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(folder: FolderId, stack: Option<String>, path: PathBuf) -> Self {
        Self {
            folder,
            stack,
            payload: StagedPayload::Path { path, spool: None },
            synced: false,
            committed: false,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn create_in_dir(
        folder: FolderId,
        stack: Option<String>,
        dir: &Path,
    ) -> Result<(Self, std::fs::File), GalleryBackendError> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        std::fs::create_dir_all(dir).map_err(|err| GalleryBackendError::Io(err.to_string()))?;
        let pid = std::process::id();
        loop {
            let candidate = dir.join(format!(
                ".capy-import-{pid}-{}",
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            let mut opts = std::fs::OpenOptions::new();
            opts.read(true).write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            match opts.open(&candidate) {
                Ok(file) => return Ok((Self::new(folder, stack, candidate), file)),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) if err.kind() == std::io::ErrorKind::StorageFull
                    || matches!(err.raw_os_error(), Some(28 | 112 | 122)) =>
                {
                    return Err(GalleryBackendError::DiskFull {
                        name: candidate.to_string_lossy().into_owned(),
                        detail: err.to_string(),
                    });
                }
                Err(err) if matches!(err.kind(), std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem) => {
                    return Err(GalleryBackendError::ReadOnly(err.to_string()));
                }
                Err(err) => return Err(GalleryBackendError::Io(err.to_string())),
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_spool(
        folder: FolderId,
        stack: Option<String>,
        spool: layer_core::package::spool::SpooledFile,
    ) -> Self {
        let path = spool
            .path()
            .expect("staged gallery spool must have a path")
            .to_path_buf();
        Self {
            folder,
            stack,
            payload: StagedPayload::Path { path, spool: Some(spool) },
            synced: true,
            committed: false,
        }
    }

    pub fn from_bytes(folder: FolderId, stack: Option<String>, bytes: Vec<u8>) -> Self {
        let len = bytes.len() as u64;
        let bytes = Arc::new(bytes);
        Self::from_stream(
            folder,
            stack,
            len,
            Arc::new(move |out: &mut dyn Write| out.write_all(&bytes).map_err(|err| err.to_string())),
        )
    }

    pub fn from_stream(
        folder: FolderId,
        stack: Option<String>,
        len: u64,
        writer: StagedStreamWriter,
    ) -> Self {
        Self {
            folder,
            stack,
            payload: StagedPayload::Stream { writer, len },
            synced: true,
            committed: false,
        }
    }

    pub fn folder(&self) -> &FolderId { &self.folder }
    pub fn stack(&self) -> Option<&str> { self.stack.as_deref() }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn path(&self) -> Option<&Path> {
        match &self.payload {
            StagedPayload::Path { path, .. } => Some(path.as_path()),
            StagedPayload::Stream { .. } => None,
        }
    }

    pub fn stream_writer(&self) -> Option<StagedStreamWriter> {
        match &self.payload {
            StagedPayload::Stream { writer, .. } => Some(Arc::clone(writer)),
            #[cfg(not(target_arch = "wasm32"))]
            StagedPayload::Path { .. } => None,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn sync(&mut self, file: &std::fs::File) -> std::io::Result<()> {
        layer_core::atomic_file::sync_file(file)?;
        self.synced = true;
        Ok(())
    }

    pub fn is_synced(&self) -> bool { self.synced }

    pub fn mark_committed(&mut self) {
        self.committed = true;
        #[cfg(not(target_arch = "wasm32"))]
        if let StagedPayload::Path { spool: Some(spool), .. } = &mut self.payload {
            spool.mark_committed();
        }
    }
}

impl Drop for StagedGalleryFile {
    fn drop(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let StagedPayload::Path { path, spool } = &self.payload
            && spool.is_none()
            && !self.committed
        {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GallerySaveResult {
    pub id: GalleryRef,
    pub name: String,
    pub local_path: Option<PathBuf>,
    pub fingerprint: DestinationFingerprint,
    pub modified_ms: u64,
    pub bytes: u64,
    pub conflict_copy: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreFolder {
    pub id: FolderId,
    pub role: FolderRole,
    pub kind: GalleryFolderKind,
    pub initial_access: GalleryAccessState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreEntry {
    pub name: String,
    pub is_dir: bool,
    pub modified_ms: u64,
    pub len: u64,
    pub cloud: CloudState,
    pub local_path: Option<PathBuf>,
    pub dir_stamp_ns: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreWriteMeta {
    pub fingerprint: DestinationFingerprint,
    pub modified_ms: u64,
    pub bytes: u64,
    pub local_path: Option<PathBuf>,
    pub actual_rel_path: Option<String>,
}

pub enum ImageThumbSource {
    Cached(GalleryDecodedThumb),
    #[cfg(not(target_arch = "wasm32"))]
    Encoded(StoreRead),
    #[cfg(target_arch = "wasm32")]
    Encoded(OpenedGalleryFile),
    Unavailable,
}

#[cfg(not(target_arch = "wasm32"))]
impl ImageThumbSource {
    pub fn decode(
        self,
        decode: crate::photo_reader::PreviewDecoder,
        fonts: Option<&dyn layer_text::FontSource>,
    ) -> Option<layer_core::package::preview::Preview> {
        let (limits, cancelled) = (layer_ui::photo_decode_limits(), AtomicBool::new(false));
        match self {
            Self::Encoded(StoreRead::File { mut file, .. }) => crate::photo_reader::thumbnail(&mut file, decode, limits, &cancelled, fonts).ok(),
            Self::Encoded(StoreRead::Bytes(encoded)) => crate::photo_reader::thumbnail(&mut std::io::Cursor::new(encoded), decode, limits, &cancelled, fonts).ok(),
            Self::Cached(_) | Self::Unavailable => None,
        }
    }
}

async fn copy_then_remove<S: GalleryStore + ?Sized>(store: &S, from: &FolderId, from_rel: &str, to: &FolderId, to_rel: &str) -> Result<(), GalleryBackendError> {
    if from == to {
        return store.rename_no_replace(from, from_rel, to_rel).await;
    }
    let mut source = store.open_read(from, from_rel).await?;
    let mut writer = |out: &mut dyn Write| source.copy_bytes(out);
    store.write_new(to, to_rel, &mut writer).await?;
    store.remove(from, from_rel, false).await
}

pub enum StoreRead {
    #[cfg(not(target_arch = "wasm32"))]
    File { file: std::fs::File, len: u64 },
    Bytes(Vec<u8>),
}

impl StoreRead {
    pub fn len(&self) -> u64 {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::File { len, .. } => *len,
            Self::Bytes(bytes) => bytes.len() as u64,
        }
    }

    pub fn is_empty(&self) -> bool { self.len() == 0 }

    pub fn into_backing(self) -> Result<ImmutableBacking, GalleryBackendError> {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::File { file, len } => ImmutableBacking::new(Arc::new(
                layer_core::tile_io::ReadSource::file(Arc::new(file), len),
            )).map_err(|e| GalleryBackendError::Invalid(e.to_string())),
            Self::Bytes(bytes) => ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes)))
                .map_err(|e| GalleryBackendError::Invalid(e.to_string())),
        }
    }

    pub fn read_bounded(self, max_bytes: u64) -> Result<Vec<u8>, GalleryBackendError> {
        if self.len() > max_bytes {
            return Err(GalleryBackendError::Invalid("File exceeds size limit".into()));
        }
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::File { file, .. } => {
                let mut out = Vec::new();
                file.take(max_bytes + 1).read_to_end(&mut out)
                    .map_err(|err| GalleryBackendError::Io(err.to_string()))?;
                if out.len() as u64 > max_bytes {
                    return Err(GalleryBackendError::Invalid("File exceeds size limit".into()));
                }
                Ok(out)
            }
            Self::Bytes(bytes) => Ok(bytes),
        }
    }

    pub fn copy_bytes(&mut self, output: &mut dyn Write) -> Result<(), String> {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::File { file, .. } => {
                file.seek(SeekFrom::Start(0)).map_err(|err| err.to_string())?;
                std::io::copy(file, output).map(drop).map_err(|err| err.to_string())
            }
            Self::Bytes(bytes) => output.write_all(bytes).map_err(|err| err.to_string()),
        }
    }

    pub fn copy_as_new_document(
        &mut self,
        mut output: &mut dyn Write,
        document: layer_core::PortableId,
    ) -> Result<(), String> {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::File { file, .. } => {
                file.seek(SeekFrom::Start(0)).map_err(|err| err.to_string())?;
                layer_core::package::codec::copy_as_new_document(file, &mut output, document)
            }
            Self::Bytes(bytes) => {
                let mut cursor = std::io::Cursor::new(bytes.as_slice());
                layer_core::package::codec::copy_as_new_document(&mut cursor, &mut output, document)
            }
        }
    }
}

#[derive(Clone, Default)]
pub struct LocalFiles {
    #[cfg(not(target_arch = "wasm32"))]
    probe: Option<CloudStateProbe>,
    #[cfg(not(target_arch = "wasm32"))]
    starter: Option<DownloadStarter>,
}

#[cfg(not(target_arch = "wasm32"))]
impl LocalFiles {
    pub(crate) fn new(probe: Option<CloudStateProbe>, starter: Option<DownloadStarter>) -> Self { Self { probe, starter } }

    pub fn observe(&self, path: &Path, limit: Option<u64>) -> FileObservation {
        let (Some(parent), Some(name)) = (
            path.parent().filter(|p| !p.as_os_str().is_empty()),
            path.file_name().and_then(|n| n.to_str()).filter(|n| !n.is_empty()),
        ) else {
            return FileObservation::Unreadable;
        };
        FsStore::for_local_dir(parent.to_path_buf(), self.probe.clone(), None)
            .observe_sync(&FolderId::primary(), name, limit)
    }

    pub async fn save(&self, path: &Path, write_to: WriteTo<'_>, device_name: &str, cancelled: &AtomicBool, write: WriteFn<'_>) -> Result<(String, StoreWriteMeta, Option<String>), GalleryBackendError> {
        let parent = path.parent().filter(|p| path.is_absolute() && !p.as_os_str().is_empty())
            .ok_or_else(|| GalleryBackendError::Invalid("Choose a destination folder".into()))?;
        let name = path.file_name().and_then(|n| n.to_str()).filter(|n| !n.is_empty())
            .ok_or_else(|| GalleryBackendError::Invalid("Invalid destination file name".into()))?;
        let store = FsStore::for_local_dir(parent.to_path_buf(), self.probe.clone(), self.starter.clone());
        let folder = FolderId::primary();
        let res = save_checked(&store, &folder, name, write_to, device_name, cancelled, write).await;
        if matches!(res, Err(GalleryBackendError::Unreachable(_))) && matches!(store.probe_cloud(&folder, name).await, CloudState::Evicted) {
            let _ = store.start_download(&folder, name).await;
        }
        res
    }
}

#[cfg(target_arch = "wasm32")]
impl LocalFiles {
    pub fn observe(&self, _: &Path, _: Option<u64>) -> FileObservation { FileObservation::Unreadable }
    pub async fn save(&self, _: &Path, _: WriteTo<'_>, _: &str, _: &AtomicBool, _: WriteFn<'_>) -> Result<(String, StoreWriteMeta, Option<String>), GalleryBackendError> {
        Err(GalleryBackendError::Unreachable("Local files are unavailable on Web".into()))
    }
}

pub enum StagedStoreWrite {
    #[cfg(not(target_arch = "wasm32"))]
    File(layer_core::atomic_file::StagedFile, DestinationFingerprint),
    Bytes(Vec<u8>, DestinationFingerprint),
}

impl StagedStoreWrite {
    pub fn fingerprint(&self) -> &DestinationFingerprint {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::File(_, fp) => fp,
            Self::Bytes(_, fp) => fp,
        }
    }

    fn begins_with(&self, start: &DestinationFingerprint) -> bool {
        start.bytes == 0 || match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::File(file, _) => std::fs::File::open(file.path())
                .is_ok_and(|file| layer_ui::verified_write(start, &DestinationFingerprint::observe_reader(file, Some(start.bytes)))),
            Self::Bytes(..) => false,
        }
    }

    pub fn as_bytes_mut(&mut self) -> Result<(&mut Vec<u8>, &DestinationFingerprint), GalleryBackendError> {
        match self {
            Self::Bytes(bytes, fp) => Ok((bytes, fp)),
            #[cfg(not(target_arch = "wasm32"))]
            Self::File(..) => Err(GalleryBackendError::Io("Staged bytes unavailable".into())),
        }
    }

    pub fn path(&self) -> Option<&Path> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Self::File(file, _) = self { return Some(file.path()); }
        None
    }

    pub fn stage(name: Option<&str>, write: impl FnOnce(&mut dyn Write) -> Result<(), String>) -> Result<Self, String> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(name) = name {
            let mut fp = None;
            let file = layer_core::atomic_file::StagedFile::write_named_in_temp(name, |buf| {
                let mut w = layer_ui::FingerprintWriter::new(buf);
                write(&mut w)?;
                w.flush().map_err(|e| e.to_string())?;
                fp = Some(w.finish());
                Ok(())
            }).map_err(|e| e.to_string())?;
            return Ok(Self::File(file, fp.unwrap()));
        }
        let _ = name;
        let mut bytes = Vec::new();
        let mut w = layer_ui::FingerprintWriter::new(&mut bytes);
        write(&mut w)?;
        let fp = w.finish();
        Ok(Self::Bytes(bytes, fp))
    }

    pub fn stage_bytes(name: Option<&str>, bytes: &[u8]) -> Result<Self, String> {
        Self::stage(name, |w| w.write_all(bytes).map_err(|e| e.to_string()))
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn stage_seek(name: &str, write: impl FnOnce(&mut std::io::BufWriter<std::fs::File>) -> Result<(), String>) -> Result<Self, String> {
        let file = layer_core::atomic_file::StagedFile::write_named_in_temp(name, write).map_err(|e| e.to_string())?;
        let fp = DestinationFingerprint::read(std::fs::File::open(file.path()).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        Ok(Self::File(file, fp))
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Over<'a> {
    Nothing,
    Exactly(&'a DestinationFingerprint, &'a WritePermit),
    Anything,
}

pub trait SaveStore: GalleryThread {
    fn existing_stems<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<Vec<String>, GalleryBackendError>>;
    fn commit_staged<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, over: Over<'a>, staged: &'a mut StagedStoreWrite) -> GalleryFuture<'a, Result<StoreWriteMeta, GalleryBackendError>>;
    fn observe_file<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, limit: Option<u64>) -> GalleryFuture<'a, FileObservation>;
}

pub trait GalleryStore: SaveStore {
    fn stage_write<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str, create_dir: bool, write: WriteFn<'a>) -> GalleryFuture<'a, Result<StagedStoreWrite, GalleryBackendError>>;
    fn folders(&self) -> Vec<StoreFolder>;
    fn case_insensitive(&self) -> bool;
    fn probe_access<'a>(&'a self, folder: &'a FolderId) -> GalleryFuture<'a, GalleryAccessState>;
    fn probe_readable<'a>(&'a self, folder: &'a FolderId) -> GalleryFuture<'a, bool> {
        Box::pin(async move { self.probe_access(folder).await != GalleryAccessState::Unreachable })
    }
    fn list<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<Listing<StoreEntry>, GalleryBackendError>>;
    fn open_read<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str) -> GalleryFuture<'a, Result<StoreRead, GalleryBackendError>>;
    fn open_gallery_file<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str) -> GalleryFuture<'a, Result<OpenedGalleryFile, GalleryBackendError>>;
    fn open_import_file<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str) -> GalleryFuture<'a, Result<OpenedGalleryFile, GalleryBackendError>> {
        self.open_gallery_file(folder, rel_path)
    }
    fn write_new<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, write: WriteFn<'a>) -> GalleryFuture<'a, Result<StoreWriteMeta, GalleryBackendError>> {
        Box::pin(async move {
            let mut staged = self.stage_write(folder, split_rel(rel_path).0, true, write).await?;
            self.commit_staged(folder, rel_path, Over::Nothing, &mut staged).await
        })
    }
    fn write_metadata<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, bytes: &'a [u8]) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
        Box::pin(async move {
            let mut writer = |out: &mut dyn Write| out.write_all(bytes).map_err(|e| e.to_string());
            let mut staged = self.stage_write(folder, split_rel(rel_path).0, true, &mut writer).await?;
            self.commit_staged(folder, rel_path, Over::Anything, &mut staged).await.map(|_| ())
        })
    }
    fn rename_no_replace<'a>(&'a self, folder: &'a FolderId, from_rel: &'a str, to_rel: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>>;
    fn remove<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, recursive: bool) -> GalleryFuture<'a, Result<(), GalleryBackendError>>;
    fn mkdir<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>>;
    fn trash_folder(&self, _folder: &FolderId) -> Option<FolderId> { None }
    fn move_between<'a>(&'a self, from: &'a FolderId, from_rel: &'a str, to: &'a FolderId, to_rel: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
        Box::pin(copy_then_remove(self, from, from_rel, to, to_rel))
    }

    fn begin_list<'a>(&'a self, _folder: &'a FolderId) -> GalleryFuture<'a, Result<(), GalleryBackendError>> { ready(Ok(())) }
    fn end_list(&self, _folder: &FolderId) {}
    fn directory_stamp_override(&self) -> Option<u64> { None }
    fn notify_external_change(&self) {}
    fn probe_cloud<'a>(&'a self, _folder: &'a FolderId, _rel_path: &'a str) -> GalleryFuture<'a, CloudState> { ready(CloudState::Local) }
    fn fetches_whole_file_on_open(&self, _folder: &FolderId) -> bool { false }
    fn in_recently_deleted<'a>(&'a self, _uri: &'a str) -> GalleryFuture<'a, bool> { ready(false) }
    fn local_path(&self, _folder: &FolderId, _rel_path: &str) -> Option<PathBuf> { None }
    fn start_download<'a>(&'a self, _folder: &'a FolderId, _rel_path: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> { ready(Ok(())) }
    fn local_watch_roots(&self) -> Vec<PathBuf> { Vec::new() }
    fn set_added_folders(&self, _folders: &[layer_ui::SavedAddedFolder]) -> Vec<(FolderId, String)> { Vec::new() }
    fn is_primary_folder_token(&self, _token: &str) -> bool { false }

    fn local_files(&self) -> LocalFiles { LocalFiles::default() }

    #[cfg(not(target_arch = "wasm32"))]
    fn stage_dir<'a>(&'a self, _folder: &'a FolderId, _rel_dir: &'a str) -> GalleryFuture<'a, Result<Option<PathBuf>, GalleryBackendError>> {
        ready(Ok(None))
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn publish_staged_path<'a>(
        &'a self,
        folder: &'a FolderId,
        staged_path: &'a Path,
        rel_path: &'a str,
        fingerprint: DestinationFingerprint,
    ) -> GalleryFuture<'a, Result<(StoreWriteMeta, bool), GalleryBackendError>> {
        Box::pin(async move {
            let mut writer = |out: &mut dyn Write| {
                let mut file = std::fs::File::open(staged_path).map_err(|err| err.to_string())?;
                std::io::copy(&mut file, out).map(drop).map_err(|err| err.to_string())
            };
            let mut meta = self.write_new(folder, rel_path, &mut writer).await?;
            meta.fingerprint = fingerprint;
            Ok((meta, false))
        })
    }
}

pub trait GalleryBackend: GalleryThread {
    fn initial_folders(&self) -> Vec<GalleryFolder> { Vec::new() }
    fn list(&self, now_ms: u64) -> GalleryFuture<'_, Result<GalleryListing, GalleryBackendError>>;
    fn directory_stamp(&self) -> GalleryFuture<'_, u64>;
    fn notify_external_change(&self) {}
    fn read_summary<'a>(&'a self, id: &'a GalleryRef) -> GalleryFuture<'a, Result<PackageSummary, GalleryBackendError>>;
    fn read_thumbnail<'a>(&'a self, id: &'a GalleryRef, modified_ms: u64, bytes: u64, opts: ThumbRead) -> GalleryFuture<'a, ThumbnailRead>;
    fn read_image_source<'a>(&'a self, _id: &'a GalleryRef, _modified_ms: u64, _bytes: u64) -> GalleryFuture<'a, Result<ImageThumbSource, GalleryBackendError>> {
        ready(Ok(ImageThumbSource::Unavailable))
    }
    fn put_thumbnail<'a>(&'a self, _id: &'a GalleryRef, _modified_ms: u64, _bytes: u64, _meta: ThumbMeta, _image: Option<ThumbImage>, _evict: bool) -> GalleryFuture<'a, ThumbCacheWrite> {
        ready(ThumbCacheWrite::Stored)
    }
    fn thumbnail_cache_has(&self, _id: &GalleryRef, _modified_ms: u64, _bytes: u64) -> bool { false }
    fn thumbnail_cache_bytes(&self) -> Option<(u64, u64)> { None }
    fn open_path(&self, id: &GalleryRef) -> Option<PathBuf>;
    fn folder_path(&self, _folder: &FolderId, _stack: Option<&str>) -> Option<PathBuf> { None }
    fn open_file<'a>(&'a self, id: &'a GalleryRef) -> GalleryFuture<'a, Result<OpenedGalleryFile, GalleryBackendError>>;
    fn open_import_file<'a>(&'a self, id: &'a GalleryRef) -> GalleryFuture<'a, Result<OpenedGalleryFile, GalleryBackendError>> {
        self.open_file(id)
    }
    fn observe_file<'a>(&'a self, id: &'a GalleryRef, limit: Option<u64>) -> GalleryFuture<'a, FileObservation>;
    fn write_package<'a>(&'a self, target: &'a GalleryRef, write_to: WriteTo<'a>, device_name: &'a str, cancelled: &'a AtomicBool, write: PackageWriter) -> GalleryFuture<'a, Result<GallerySaveResult, GalleryBackendError>>;
    fn local_files(&self) -> LocalFiles { LocalFiles::default() }
    fn has_folder<'a>(&'a self, _folder: &'a FolderId, _path: &'a str) -> GalleryFuture<'a, bool> { ready(true) }
    fn create_unique_entry<'a>(&'a self, folder: &'a FolderId, stack: Option<&'a str>, desired_name: &'a str) -> GalleryFuture<'a, Result<GalleryRef, GalleryBackendError>>;
    fn rename_drawing<'a>(&'a self, id: &'a GalleryRef, new_name: &'a str) -> GalleryFuture<'a, GalleryChange>;
    fn rename_stack<'a>(&'a self, location: Option<&'a FolderId>, old_name: &'a str, new_name: &'a str) -> GalleryFuture<'a, GalleryChange>;
    fn duplicate_drawing<'a>(&'a self, id: &'a GalleryRef, dest_folder: &'a FolderId) -> GalleryFuture<'a, Result<GalleryRef, GalleryBackendError>>;
    fn duplicate_folder<'a>(&'a self, _sources: &'a [(FolderId, String)], _dest_folder: &'a FolderId, _dest_path: &'a str) -> GalleryFuture<'a, GalleryChange> {
        ready(GalleryBackendError::Invalid("Folder duplication is unavailable".into()).into())
    }
    fn move_to_stack<'a>(&'a self, ids: &'a [GalleryRef], folders: &'a [(FolderId, String, String)], stack_name: &'a str) -> GalleryFuture<'a, GalleryChange>;
    fn unstack<'a>(&'a self, ids: &'a [GalleryRef]) -> GalleryFuture<'a, GalleryChange>;
    fn move_to_trash<'a>(&'a self, ids: &'a [GalleryRef], now_ms: u64) -> GalleryFuture<'a, GalleryChange>;
    fn restore_from_trash<'a>(&'a self, ids: &'a [GalleryRef]) -> GalleryFuture<'a, GalleryChange>;
    fn delete_permanently<'a>(&'a self, ids: &'a [GalleryRef]) -> GalleryFuture<'a, GalleryChange>;
    fn empty_trash(&self) -> GalleryFuture<'_, GalleryChange>;
    fn move_to_primary<'a>(&'a self, ids: &'a [GalleryRef]) -> GalleryFuture<'a, GalleryChange>;
    fn create_folder<'a>(&'a self, _folder: &'a FolderId, _parent: Option<&'a str>, _name: &'a str) -> GalleryFuture<'a, Result<String, GalleryBackendError>> {
        ready(Err(GalleryBackendError::Invalid("Folder creation is unavailable".into())))
    }
    fn delete_folders<'a>(&'a self, dirs: &'a [(FolderId, String)], drawings: &'a [GalleryRef], now_ms: u64) -> GalleryFuture<'a, GalleryChange> {
        if dirs.is_empty() {
            return self.move_to_trash(drawings, now_ms);
        }
        ready(GalleryChange::refused(drawings, GalleryBackendError::Invalid("Folder removal is unavailable".into())))
    }
    fn ungroup_folder<'a>(&'a self, _folder: &'a FolderId, _path: &'a str) -> GalleryFuture<'a, GalleryChange> {
        ready(GalleryBackendError::Invalid("Ungroup is unavailable".into()).into())
    }
    fn move_to_location<'a>(&'a self, ids: &'a [GalleryRef], _dest_folder: &'a FolderId, _dest_stack: Option<&'a str>) -> GalleryFuture<'a, GalleryChange> {
        ready(GalleryChange::refused(ids, GalleryBackendError::Invalid("Folder move is unavailable".into())))
    }
    fn import_file<'a>(&'a self, folder: &'a FolderId, source_path: &'a Path, desired_name: &'a str, stack: Option<&'a str>) -> GalleryFuture<'a, Result<GalleryRef, GalleryBackendError>>;
    fn start_download<'a>(&'a self, _id: &'a GalleryRef) -> GalleryFuture<'a, Result<(), GalleryBackendError>> { ready(Ok(())) }
    fn local_watch_roots(&self) -> Vec<PathBuf> { Vec::new() }
    fn set_added_folders(&self, _folders: &[layer_ui::SavedAddedFolder]) -> Vec<(FolderId, String)> { Vec::new() }
    fn is_primary_folder_token(&self, _token: &str) -> bool { false }
    fn in_recently_deleted<'a>(&'a self, _uri: &'a str) -> GalleryFuture<'a, bool> { ready(false) }

    fn stage_dir<'a>(
        &'a self,
        _folder: &'a FolderId,
        _stack: Option<&'a str>,
    ) -> GalleryFuture<'a, Result<GalleryStageTarget, GalleryBackendError>> {
        ready(Err(GalleryBackendError::Invalid(
            "Staged import is unsupported by this backend".into(),
        )))
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn storage_facts(
        &self,
        dir: &Path,
    ) -> Result<layer_core::package::storage_budget::StorageFacts, GalleryBackendError> {
        layer_core::package::storage_budget::storage_facts_for_path(dir)
            .map_err(|err| GalleryBackendError::Io(err.to_string()))
    }

    fn storage_estimate<'a>(
        &'a self,
        _folder: &'a FolderId,
    ) -> GalleryFuture<'a, Option<layer_core::package::storage_budget::StorageFacts>> {
        #[cfg(target_arch = "wasm32")]
        {
            Box::pin(async move {
                use layer_core::package::session_store::StoreOpener;
                if !layer_web_store::configured() {
                    return None;
                }
                layer_web_store::BrowserStoreOpener
                    .storage_facts(Path::new(""))
                    .await
                    .ok()
            })
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            ready(None)
        }
    }

    fn publish_staged_file<'a>(
        &'a self,
        _staged: &'a mut StagedGalleryFile,
        _desired_name: &'a str,
        _fingerprint: DestinationFingerprint,
        _before_publish: BeforePublishFn<'a>,
    ) -> GalleryFuture<'a, Result<GallerySaveResult, GalleryBackendError>> {
        ready(Err(GalleryBackendError::Invalid(
            "Staged import is unsupported by this backend".into(),
        )))
    }
}

pub(crate) fn ready<'a, T: 'a>(value: T) -> GalleryFuture<'a, T> {
    Box::pin(std::future::ready(value))
}

pub fn premultiply_rgba(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len());
    for pixel in rgba.as_chunks::<4>().0 {
        let a = u16::from(pixel[3]);
        if a == 255 {
            out.extend_from_slice(pixel);
        } else if a == 0 {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            out.extend_from_slice(&[
                ((u16::from(pixel[0]) * a + 127) / 255) as u8,
                ((u16::from(pixel[1]) * a + 127) / 255) as u8,
                ((u16::from(pixel[2]) * a + 127) / 255) as u8,
                pixel[3],
            ]);
        }
    }
    out
}

pub fn entry_cache_hash(id: &GalleryRef) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in id.folder.0.as_bytes().iter().chain([&b'/']).chain(id.entry.0.as_bytes()) {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

pub fn cloud_state_allows_read(state: CloudState) -> bool {
    !matches!(state, CloudState::Evicted | CloudState::Downloading { .. })
}

pub(crate) fn join_rel(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_owned() } else { format!("{dir}/{name}") }
}

pub(crate) fn split_rel(rel: &str) -> (&str, &str) {
    rel.rsplit_once('/').unwrap_or(("", rel))
}

pub(crate) fn capy_stem(file_name: &str) -> Option<&str> {
    let (stem, ext) = file_name.rsplit_once('.')?;
    (!stem.is_empty() && ext.eq_ignore_ascii_case("capy")).then_some(stem)
}

pub(crate) fn stem_from_name(name: &str) -> Option<String> {
    icloud_placeholder_stem(name)
        .or_else(|| (!name.starts_with('.')).then(|| capy_stem(name)).flatten())
        .map(str::to_owned)
}

pub(crate) fn stems_from_entries(entries: Vec<StoreEntry>) -> Vec<String> {
    entries.into_iter().filter(|e| !e.is_dir).filter_map(|e| stem_from_name(&e.name)).collect()
}

#[cfg(test)]
pub(crate) async fn default_observe_file<S: GalleryStore + ?Sized>(store: &S, folder: &FolderId, rel_path: &str, limit: Option<u64>) -> FileObservation {
    if !store.probe_cloud(folder, rel_path).await.allows_read() {
        return FileObservation::Unreadable;
    }
    match store.open_read(folder, rel_path).await {
        #[cfg(not(target_arch = "wasm32"))]
        Ok(StoreRead::File { file, .. }) => DestinationFingerprint::observe_reader(file, limit),
        Ok(StoreRead::Bytes(bytes)) => DestinationFingerprint::observe_reader(bytes.as_slice(), limit),
        Err(GalleryBackendError::NotFound(_)) => FileObservation::Missing,
        Err(_) => FileObservation::Unreadable,
    }
}

pub(crate) fn flat_entries_in_dir(flat: &[(&str, bool, u64, u64)], rel_dir: &str) -> Vec<StoreEntry> {
    let mut out = Vec::new();
    let entry = |name: &str, is_dir: bool, modified_ms: u64, len: u64| StoreEntry {
        name: name.to_owned(), is_dir, modified_ms, len, cloud: CloudState::Local, local_path: None, dir_stamp_ns: 0,
    };
    let mut seen_dirs = std::collections::BTreeSet::new();
    for &(path, is_dir, modified_ms, len) in flat {
        let rest = if rel_dir.is_empty() { Some(path) } else { path.strip_prefix(rel_dir).and_then(|rest| rest.strip_prefix('/')) };
        let Some(rest) = rest.filter(|rest| !rest.is_empty()) else { continue };
        if let Some((child, _)) = rest.split_once('/') {
            if seen_dirs.insert(child) {
                out.push(entry(child, true, 0, 0));
            }
        } else if !is_dir {
            out.push(entry(rest, false, modified_ms, len));
        } else if seen_dirs.insert(rest) {
            out.push(entry(rest, true, modified_ms, 0));
        }
    }
    out
}
