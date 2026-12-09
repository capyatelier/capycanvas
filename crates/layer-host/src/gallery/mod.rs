#[cfg(not(target_arch = "wasm32"))]
pub mod android;
pub mod folder;
#[cfg(not(target_arch = "wasm32"))]
pub mod native;
pub mod opfs;
#[cfg(not(target_arch = "wasm32"))]
pub mod thumb_cache;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

#[cfg(not(target_arch = "wasm32"))]
pub use android::{
    AndroidGalleryBackend, AndroidGalleryBridge, AndroidRawEntry, AndroidWriteReply, SafStore,
    android_shared_folder_name,
};
pub use folder::FolderGallery;
#[cfg(not(target_arch = "wasm32"))]
pub use native::{CloudStateProbe, DownloadStarter, FsStore, GalleryFolderRoot, NativeGalleryBackend};
#[cfg(target_arch = "wasm32")]
pub use opfs::{OpfsGalleryBackend, OpfsStore};
#[cfg(not(target_arch = "wasm32"))]
pub use thumb_cache::{
    CachedThumbnail, MAX_THUMBNAIL_CACHE_BYTES, MAX_THUMBNAIL_CACHE_ENTRIES, ThumbnailCache,
};

use layer_core::package::ImmutableBacking;
use layer_core::package::codec::PackageSummary;
use layer_ui::gallery::{
    CloudState, FileObservation, FolderId, FolderRole, GalleryAccessState, GalleryDrawing,
    GalleryFolder, GalleryFolderKind, GalleryRef,
};
use layer_ui::{DestinationFingerprint, FingerprintWriter};
use std::future::Future;
#[cfg(not(target_arch = "wasm32"))]
use std::io::{Read, Seek, SeekFrom};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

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
pub type NativeFileOpener = Arc<dyn Fn() -> std::io::Result<std::fs::File> + Send + Sync>;

#[derive(Clone)]
pub struct OpenedGalleryFile {
    pub name: String,
    pub uri: String,
    pub local_path: Option<PathBuf>,
    pub bytes_data: Option<Vec<u8>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub open_native: Option<NativeFileOpener>,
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
    Invalid(String),
    Io(String),
}

impl GalleryBackendError {
    pub fn access_state(&self) -> Option<GalleryAccessState> {
        match self {
            Self::Unreachable(_) => Some(GalleryAccessState::Unreachable),
            Self::ReadOnly(_) => Some(GalleryAccessState::ReadOnly),
            Self::DiskFull { name, .. } => Some(GalleryAccessState::DiskFull { name: name.clone() }),
            _ => None,
        }
    }
}

impl std::fmt::Display for GalleryBackendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreachable(m) | Self::ReadOnly(m) | Self::NotFound(m)
            | Self::AlreadyExists(m) | Self::Invalid(m) | Self::Io(m) => f.write_str(m),
            Self::DiskFull { detail, .. } => f.write_str(detail),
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
    pub entries: Vec<GalleryListingEntry>,
    pub dir_stamp: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GalleryDecodedThumb {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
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

    pub fn fingerprint(self) -> Result<DestinationFingerprint, GalleryBackendError> {
        let mut writer = FingerprintWriter::new(std::io::sink());
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::File { mut file, .. } => {
                std::io::copy(&mut file, &mut writer)
                    .map_err(|err| GalleryBackendError::Io(err.to_string()))?;
            }
            Self::Bytes(bytes) => {
                writer.write_all(&bytes)
                    .map_err(|err| GalleryBackendError::Io(err.to_string()))?;
            }
        }
        Ok(writer.finish())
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

pub trait GalleryStore: GalleryThread {
    fn folders(&self) -> Vec<StoreFolder>;
    fn case_insensitive(&self) -> bool;
    fn probe_access<'a>(&'a self, folder: &'a FolderId) -> GalleryFuture<'a, GalleryAccessState>;
    fn probe_readable<'a>(&'a self, folder: &'a FolderId) -> GalleryFuture<'a, bool> {
        Box::pin(async move { self.probe_access(folder).await != GalleryAccessState::Unreachable })
    }
    fn list<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<Vec<StoreEntry>, GalleryBackendError>>;
    fn open_read<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str) -> GalleryFuture<'a, Result<StoreRead, GalleryBackendError>>;
    fn open_gallery_file<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str) -> GalleryFuture<'a, Result<OpenedGalleryFile, GalleryBackendError>>;
    fn write_new<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, write: WriteFn<'a>) -> GalleryFuture<'a, Result<StoreWriteMeta, GalleryBackendError>>;
    fn replace_checked<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, expected: Option<&'a DestinationFingerprint>, write: WriteFn<'a>) -> GalleryFuture<'a, Result<StoreWriteMeta, GalleryBackendError>>;
    fn rename_no_replace<'a>(&'a self, folder: &'a FolderId, from_rel: &'a str, to_rel: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>>;
    fn remove<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, recursive: bool) -> GalleryFuture<'a, Result<(), GalleryBackendError>>;
    fn mkdir<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>>;

    fn begin_list<'a>(&'a self, _folder: &'a FolderId) -> GalleryFuture<'a, Result<(), GalleryBackendError>> { ready(Ok(())) }
    fn end_list(&self, _folder: &FolderId) {}
    fn access_after_list(&self, _folder: &FolderId, base: GalleryAccessState, _drawing_count: usize) -> GalleryAccessState { base }
    fn root_stamp_ns(&self, _folder: &FolderId) -> u64 { 0 }
    fn directory_stamp_override(&self) -> Option<u64> { None }
    fn probe_cloud<'a>(&'a self, _folder: &'a FolderId, _rel_path: &'a str) -> GalleryFuture<'a, CloudState> { ready(CloudState::Local) }
    fn local_path(&self, _folder: &FolderId, _rel_path: &str) -> Option<PathBuf> { None }
    fn start_download<'a>(&'a self, _folder: &'a FolderId, _rel_path: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> { ready(Ok(())) }
    fn reconnect_folder<'a>(&'a self, _uri: &'a str, _name: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> { ready(Ok(())) }
    fn reconnect_initial_uri(&self) -> Option<String> { None }
    fn local_watch_roots(&self) -> Vec<PathBuf> { Vec::new() }

    fn observe_file<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, _expected: Option<&'a DestinationFingerprint>) -> GalleryFuture<'a, FileObservation> {
        Box::pin(async move {
            match self.open_read(folder, rel_path).await {
                Ok(read) => read.fingerprint().map_or(FileObservation::Unreadable, FileObservation::Present),
                Err(GalleryBackendError::NotFound(_)) => FileObservation::Missing,
                Err(_) => FileObservation::Unreadable,
            }
        })
    }
}

pub trait GalleryBackend: GalleryThread {
    fn initial_folders(&self) -> Vec<GalleryFolder> { Vec::new() }
    fn list(&self, now_ms: u64) -> GalleryFuture<'_, Result<GalleryListing, GalleryBackendError>>;
    fn directory_stamp(&self) -> GalleryFuture<'_, u64>;
    fn read_summary<'a>(&'a self, id: &'a GalleryRef) -> GalleryFuture<'a, Result<PackageSummary, GalleryBackendError>>;
    fn read_thumbnail<'a>(&'a self, id: &'a GalleryRef, modified_ms: u64, bytes: u64) -> GalleryFuture<'a, Result<Option<GalleryDecodedThumb>, GalleryBackendError>>;
    fn open_path(&self, id: &GalleryRef) -> Option<PathBuf>;
    fn open_file<'a>(&'a self, id: &'a GalleryRef) -> GalleryFuture<'a, Result<OpenedGalleryFile, GalleryBackendError>>;
    fn observe_file<'a>(&'a self, id: &'a GalleryRef, expected: Option<&'a DestinationFingerprint>) -> GalleryFuture<'a, FileObservation>;
    fn write_package<'a>(&'a self, target: &'a GalleryRef, expected: Option<&'a DestinationFingerprint>, device_name: &'a str, write: PackageWriter) -> GalleryFuture<'a, Result<GallerySaveResult, GalleryBackendError>>;
    fn create_unique_entry<'a>(&'a self, folder: &'a FolderId, stack: Option<&'a str>, desired_name: &'a str) -> GalleryFuture<'a, Result<GalleryRef, GalleryBackendError>>;
    fn rename_drawing<'a>(&'a self, id: &'a GalleryRef, new_name: &'a str) -> GalleryFuture<'a, Result<GalleryRef, GalleryBackendError>>;
    fn rename_stack<'a>(&'a self, old_name: &'a str, new_name: &'a str) -> GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>>;
    fn duplicate_drawing<'a>(&'a self, id: &'a GalleryRef, dest_folder: &'a FolderId) -> GalleryFuture<'a, Result<GalleryRef, GalleryBackendError>>;
    fn move_to_stack<'a>(&'a self, ids: &'a [GalleryRef], stack_name: &'a str) -> GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>>;
    fn unstack<'a>(&'a self, ids: &'a [GalleryRef]) -> GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>>;
    fn move_to_trash<'a>(&'a self, ids: &'a [GalleryRef], now_ms: u64) -> GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>>;
    fn restore_from_trash<'a>(&'a self, ids: &'a [GalleryRef]) -> GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>>;
    fn delete_permanently<'a>(&'a self, ids: &'a [GalleryRef]) -> GalleryFuture<'a, Result<(), GalleryBackendError>>;
    fn empty_trash(&self) -> GalleryFuture<'_, Result<(), GalleryBackendError>>;
    fn move_to_primary<'a>(&'a self, ids: &'a [GalleryRef]) -> GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>>;
    fn import_file<'a>(&'a self, folder: &'a FolderId, source_path: &'a Path, desired_name: &'a str, stack: Option<&'a str>) -> GalleryFuture<'a, Result<GalleryRef, GalleryBackendError>>;
    fn start_download<'a>(&'a self, _id: &'a GalleryRef) -> GalleryFuture<'a, Result<(), GalleryBackendError>> { ready(Ok(())) }
    fn reconnect_folder<'a>(&'a self, _uri: &'a str, _name: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> { ready(Ok(())) }
    fn reconnect_initial_uri(&self) -> Option<String> { None }
    fn local_watch_roots(&self) -> Vec<PathBuf> { Vec::new() }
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

pub(crate) fn flat_entries_in_dir(flat: &[(&str, bool, u64, u64)], rel_dir: &str) -> Vec<StoreEntry> {
    let mut out = Vec::new();
    let entry = |name: String, is_dir: bool, modified_ms: u64, len: u64| StoreEntry {
        name, is_dir, modified_ms, len, cloud: CloudState::Local, local_path: None, dir_stamp_ns: 0,
    };
    if rel_dir.is_empty() {
        let mut seen_dirs = std::collections::BTreeSet::new();
        for &(path, is_dir, modified_ms, len) in flat {
            if let Some((parent, _)) = path.split_once('/') {
                if seen_dirs.insert(parent.to_owned()) {
                    out.push(entry(parent.to_owned(), true, 0, 0));
                }
            } else if is_dir {
                if seen_dirs.insert(path.to_owned()) {
                    out.push(entry(path.to_owned(), true, modified_ms, 0));
                }
            } else {
                out.push(entry(path.to_owned(), false, modified_ms, len));
            }
        }
    } else {
        let prefix = format!("{rel_dir}/");
        for &(path, is_dir, modified_ms, len) in flat {
            if let Some(rest) = path.strip_prefix(&prefix)
                && !rest.is_empty()
                && !rest.contains('/')
            {
                out.push(entry(rest.to_owned(), is_dir, modified_ms, len));
            }
        }
    }
    out
}
