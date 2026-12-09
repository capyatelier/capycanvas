use super::{GalleryDecodedThumb, entry_cache_hash, premultiply_rgba};
use layer_core::package::preview::{MAX_PREVIEW_BYTES, Preview};
use layer_core::package::session_store::{atomic_replace, read_bounded};
use layer_ui::gallery::GalleryRef;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

pub const MAX_THUMBNAIL_CACHE_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_THUMBNAIL_CACHE_ENTRIES: usize = 2_000;

const THUMB_MAGIC: &[u8; 4] = b"CTH2";
const THUMB_HEADER_BYTES: usize = 13;
const THUMB_FLAG_IMPORT_REPORT: u8 = 1 << 0;
const THUMB_FLAG_IMPORT_NOTES: u8 = 1 << 1;
const MAX_CACHE_FILE_BYTES: u64 = (THUMB_HEADER_BYTES + MAX_PREVIEW_BYTES) as u64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedThumbnail {
    pub canvas_size: Option<[u32; 2]>,
    pub has_import_report: bool,
    pub has_import_notes: bool,
    pub png: Vec<u8>,
}

impl CachedThumbnail {
    pub fn has_png(&self) -> bool {
        !self.png.is_empty()
    }

    pub fn decode_rgba(&self) -> Result<GalleryDecodedThumb, String> {
        if self.png.is_empty() {
            return Err("No cached preview image".into());
        }
        let preview = Preview::decode(Arc::from(self.png.as_slice()))?;
        let [width, height] = preview.size();
        Ok(GalleryDecodedThumb {
            width,
            height,
            rgba: premultiply_rgba(preview.pixels()),
        })
    }
}

#[derive(Clone, Debug)]
pub struct ThumbnailCache {
    root: PathBuf,
    max_bytes: u64,
    max_entries: usize,
}

impl ThumbnailCache {
    pub fn new(root: PathBuf) -> Self {
        Self::with_limits(root, MAX_THUMBNAIL_CACHE_BYTES, MAX_THUMBNAIL_CACHE_ENTRIES)
    }

    pub fn with_limits(root: PathBuf, max_bytes: u64, max_entries: usize) -> Self {
        Self { root, max_bytes, max_entries }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn key_prefix(id: &GalleryRef) -> String {
        format!("{:016x}_", entry_cache_hash(id))
    }

    fn entry_path(&self, id: &GalleryRef, modified_ms: u64, bytes: u64) -> PathBuf {
        self.root.join(format!("{:016x}_{modified_ms}_{bytes}.thumb", entry_cache_hash(id)))
    }

    pub fn get_exact(&self, id: &GalleryRef, modified_ms: u64, bytes: u64) -> Option<CachedThumbnail> {
        let path = self.entry_path(id, modified_ms, bytes);
        read_cache_file(&path)
    }

    pub fn get_any(&self, id: &GalleryRef) -> Option<CachedThumbnail> {
        let prefix = Self::key_prefix(id);
        let mut newest: Option<(u128, PathBuf)> = None;
        for entry in fs::read_dir(&self.root).ok()?.flatten() {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else { continue };
            if !name_str.starts_with(&prefix) || !name_str.ends_with(".thumb") {
                continue;
            }
            let modified = entry
                .metadata()
                .ok()
                .and_then(|meta| meta.modified().ok())
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |dur| dur.as_nanos());
            if newest.as_ref().is_none_or(|(best, _)| modified >= *best) {
                newest = Some((modified, entry.path()));
            }
        }
        newest.and_then(|(_, path)| read_cache_file(&path))
    }

    pub fn put(
        &self,
        id: &GalleryRef,
        modified_ms: u64,
        bytes: u64,
        canvas_size: Option<[u32; 2]>,
        png: &[u8],
    ) -> Result<(), String> {
        self.put_with_import_flags(id, modified_ms, bytes, canvas_size, false, false, png)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn put_with_import_flags(
        &self,
        id: &GalleryRef,
        modified_ms: u64,
        bytes: u64,
        canvas_size: Option<[u32; 2]>,
        has_import_report: bool,
        has_import_notes: bool,
        png: &[u8],
    ) -> Result<(), String> {
        if png.len() > MAX_PREVIEW_BYTES {
            return Ok(());
        }
        self.invalidate_except(id, Some((modified_ms, bytes)));
        let path = self.entry_path(id, modified_ms, bytes);
        let mut payload = Vec::with_capacity(THUMB_HEADER_BYTES + png.len());
        payload.extend_from_slice(THUMB_MAGIC);
        let [w, h] = canvas_size.unwrap_or([0, 0]);
        payload.extend_from_slice(&w.to_le_bytes());
        payload.extend_from_slice(&h.to_le_bytes());
        let mut flags = 0u8;
        if has_import_report {
            flags |= THUMB_FLAG_IMPORT_REPORT;
        }
        if has_import_notes {
            flags |= THUMB_FLAG_IMPORT_NOTES;
        }
        payload.push(flags);
        payload.extend_from_slice(png);
        atomic_replace(&path, &payload)?;
        self.evict_over_budget(&path);
        Ok(())
    }

    pub fn invalidate(&self, id: &GalleryRef) {
        self.invalidate_except(id, None);
    }

    fn invalidate_except(&self, id: &GalleryRef, keep: Option<(u64, u64)>) {
        let prefix = Self::key_prefix(id);
        let keep_name = keep.map(|(m, b)| format!("{prefix}{m}_{b}.thumb"));
        let Ok(entries) = fs::read_dir(&self.root) else { return };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else { continue };
            if name_str.starts_with(&prefix)
                && name_str.ends_with(".thumb")
                && keep_name.as_deref() != Some(name_str)
            {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    fn evict_over_budget(&self, protect: &Path) {
        let Ok(entries) = fs::read_dir(&self.root) else { return };
        let mut files: Vec<(u128, u64, PathBuf)> = Vec::new();
        let mut total_bytes = 0u64;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("thumb") {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            let len = meta.len();
            let modified = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |dur| dur.as_nanos());
            total_bytes = total_bytes.saturating_add(len);
            files.push((modified, len, path));
        }
        if files.len() <= self.max_entries && total_bytes <= self.max_bytes {
            return;
        }
        files.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.2.cmp(&b.2)));
        let mut count = files.len();
        for (_, len, path) in files {
            if count <= self.max_entries && total_bytes <= self.max_bytes {
                break;
            }
            if path == protect {
                continue;
            }
            if fs::remove_file(&path).is_ok() {
                count = count.saturating_sub(1);
                total_bytes = total_bytes.saturating_sub(len);
            }
        }
    }
}

fn read_cache_file(path: &Path) -> Option<CachedThumbnail> {
    let raw = read_bounded(path, MAX_CACHE_FILE_BYTES).ok()?;
    if raw.len() < THUMB_HEADER_BYTES || &raw[..4] != THUMB_MAGIC {
        return None;
    }
    let width = u32::from_le_bytes(raw[4..8].try_into().ok()?);
    let height = u32::from_le_bytes(raw[8..12].try_into().ok()?);
    let flags = raw[12];
    let canvas_size = (width > 0 && height > 0).then_some([width, height]);
    Some(CachedThumbnail {
        canvas_size,
        has_import_report: (flags & THUMB_FLAG_IMPORT_REPORT) != 0,
        has_import_notes: (flags & THUMB_FLAG_IMPORT_NOTES) != 0,
        png: raw[THUMB_HEADER_BYTES..].to_vec(),
    })
}
