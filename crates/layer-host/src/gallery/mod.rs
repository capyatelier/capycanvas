#[cfg(not(target_arch = "wasm32"))]
pub mod native;
#[cfg(not(target_arch = "wasm32"))]
pub mod thumb_cache;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

#[cfg(not(target_arch = "wasm32"))]
pub use native::{GalleryFolderRoot, NativeGalleryBackend};
#[cfg(not(target_arch = "wasm32"))]
pub use thumb_cache::{
    CachedThumbnail, MAX_THUMBNAIL_CACHE_BYTES, MAX_THUMBNAIL_CACHE_ENTRIES, ThumbnailCache,
};

pub fn premultiply_rgba(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len());
    for pixel in rgba.as_chunks::<4>().0 {
        let alpha = u16::from(pixel[3]);
        if alpha == 255 {
            out.extend_from_slice(pixel);
        } else if alpha == 0 {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            out.push(((u16::from(pixel[0]) * alpha + 127) / 255) as u8);
            out.push(((u16::from(pixel[1]) * alpha + 127) / 255) as u8);
            out.push(((u16::from(pixel[2]) * alpha + 127) / 255) as u8);
            out.push(pixel[3]);
        }
    }
    out
}

use layer_core::package::codec::PackageSummary;
use layer_ui::gallery::{
    CloudState, FileObservation, FolderId, GalleryAccessState, GalleryDrawing, GalleryFolder,
    GalleryRef,
};
use layer_ui::DestinationFingerprint;
use std::io::Write;
use std::path::{Path, PathBuf};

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
            Self::Unreachable(msg)
            | Self::ReadOnly(msg)
            | Self::NotFound(msg)
            | Self::AlreadyExists(msg)
            | Self::Invalid(msg)
            | Self::Io(msg) => f.write_str(msg),
            Self::DiskFull { detail, .. } => f.write_str(detail),
        }
    }
}

impl From<GalleryBackendError> for String {
    fn from(error: GalleryBackendError) -> Self {
        error.to_string()
    }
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

pub trait GalleryBackend: Send + Sync {
    fn initial_folders(&self) -> Vec<GalleryFolder> {
        Vec::new()
    }
    fn list(&self, now_ms: u64) -> Result<GalleryListing, GalleryBackendError>;
    fn directory_stamp(&self) -> u64;
    fn read_summary(&self, id: &GalleryRef) -> Result<PackageSummary, GalleryBackendError>;
    fn read_thumbnail(
        &self,
        id: &GalleryRef,
        modified_ms: u64,
        bytes: u64,
    ) -> Result<Option<GalleryDecodedThumb>, GalleryBackendError>;
    fn open_path(&self, id: &GalleryRef) -> Option<PathBuf>;
    fn observe_file(&self, id: &GalleryRef, expected: Option<&DestinationFingerprint>) -> FileObservation;
    fn write_package(
        &self,
        target: &GalleryRef,
        expected: Option<&DestinationFingerprint>,
        device_name: &str,
        write: &mut dyn FnMut(&mut dyn Write) -> Result<(), String>,
    ) -> Result<GallerySaveResult, GalleryBackendError>;
    fn create_unique_entry(
        &self,
        folder: &FolderId,
        stack: Option<&str>,
        desired_name: &str,
    ) -> Result<GalleryRef, GalleryBackendError>;
    fn rename_drawing(&self, id: &GalleryRef, new_name: &str) -> Result<GalleryRef, GalleryBackendError>;
    fn rename_stack(
        &self,
        old_name: &str,
        new_name: &str,
    ) -> Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>;
    fn duplicate_drawing(
        &self,
        id: &GalleryRef,
        dest_folder: &FolderId,
    ) -> Result<GalleryRef, GalleryBackendError>;
    fn move_to_stack(
        &self,
        ids: &[GalleryRef],
        stack_name: &str,
    ) -> Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>;
    fn unstack(&self, ids: &[GalleryRef]) -> Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>;
    fn move_to_trash(
        &self,
        ids: &[GalleryRef],
        now_ms: u64,
    ) -> Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>;
    fn restore_from_trash(
        &self,
        ids: &[GalleryRef],
    ) -> Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>;
    fn delete_permanently(&self, ids: &[GalleryRef]) -> Result<(), GalleryBackendError>;
    fn empty_trash(&self) -> Result<(), GalleryBackendError>;
    fn move_to_primary(
        &self,
        ids: &[GalleryRef],
    ) -> Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>;
    fn import_file(
        &self,
        folder: &FolderId,
        source_path: &Path,
        desired_name: &str,
        stack: Option<&str>,
    ) -> Result<GalleryRef, GalleryBackendError>;
    fn start_download(&self, _id: &GalleryRef) -> Result<(), GalleryBackendError> {
        Ok(())
    }
    fn local_watch_roots(&self) -> Vec<PathBuf> {
        Vec::new()
    }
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
