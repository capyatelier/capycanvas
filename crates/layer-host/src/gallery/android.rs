use super::folder::FolderGallery;
use super::native::{FsStore, GalleryFolderRoot};
use super::thumb_cache::ThumbnailCache;
use super::{
    GalleryBackendError, GalleryFuture, GalleryStore, OpenedGalleryFile, StoreEntry, StoreFolder,
    StoreRead, StoreWriteMeta, WriteFn, flat_entries_in_dir, ready, split_rel,
};
use layer_core::package::session_store::atomic_replace;
use layer_ui::gallery::{
    FileObservation, FolderId, FolderRole, GALLERY_TRASH_DIR, GALLERY_TRASH_META_FILE,
    GalleryAccessState, GalleryFolderKind, sanitize_name,
};
use layer_ui::{DestinationFingerprint, FingerprintWriter};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const DEFAULT_FOLDER_NAME: &str = "Capy Canvas";
const RELEASE_PACKAGE_NAMES: [&str; 2] = ["art.capycanvas", "art.capycanvas.editor"];
const SAF_TREE_FILE: &str = "gallery-saf-tree.txt";
const LOCAL_TRASH_META_FILE: &str = "gallery-trash-meta.json";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AndroidRawEntry {
    pub rel_path: String,
    pub directory: bool,
    pub size: u64,
    pub modified_ms: u64,
    pub uri: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AndroidWriteReply {
    pub size: u64,
    pub modified_ms: u64,
    pub uri: String,
}

pub trait AndroidGalleryBridge: Send + Sync {
    fn list(&self, folder_name: &str, tree_uri: Option<&str>) -> Result<Vec<AndroidRawEntry>, GalleryBackendError>;
    fn has_saf_tree(&self, tree_uri: &str) -> bool;
    fn initial_tree_uri(&self, folder_name: &str) -> Option<String>;
    fn open_read(&self, uri: &str) -> Result<File, GalleryBackendError>;
    fn write_from_file(&self, folder_name: &str, tree_uri: Option<&str>, rel_path: &str, temp_path: &Path, no_replace: bool) -> Result<AndroidWriteReply, GalleryBackendError>;
    fn rename(&self, folder_name: &str, tree_uri: Option<&str>, from_rel: &str, to_rel: &str, no_replace: bool) -> Result<(), GalleryBackendError>;
    fn remove(&self, folder_name: &str, tree_uri: Option<&str>, rel_path: &str, recursive: bool) -> Result<(), GalleryBackendError>;
    fn mkdir(&self, folder_name: &str, tree_uri: Option<&str>, rel_dir: &str) -> Result<(), GalleryBackendError>;
}

pub fn android_shared_folder_name(package_name: &str, debuggable: bool, override_name: Option<&str>) -> String {
    if debuggable && let Some(raw) = override_name.map(str::trim).filter(|s| !s.is_empty()) {
        let clean = sanitize_name(raw, DEFAULT_FOLDER_NAME);
        if !clean.is_empty() && !clean.contains('/') && !clean.contains('\\') {
            return clean;
        }
    }
    if RELEASE_PACKAGE_NAMES.contains(&package_name) {
        return DEFAULT_FOLDER_NAME.to_owned();
    }
    let suffix = package_name.rsplit('.').next()
        .map(|part| sanitize_name(part, "dev"))
        .unwrap_or_else(|| "dev".to_owned());
    format!("{DEFAULT_FOLDER_NAME} {suffix}")
}

#[derive(Clone, Debug)]
struct IndexedEntry {
    uri: String,
    modified_ms: u64,
    size: u64,
}

struct TempFileGuard(PathBuf);
impl Drop for TempFileGuard {
    fn drop(&mut self) { let _ = fs::remove_file(&self.0); }
}

pub struct SafStore<B: AndroidGalleryBridge + 'static> {
    bridge: Arc<B>,
    folder_name: String,
    saf_tree_file: PathBuf,
    trash_meta_file: PathBuf,
    temp_dir: PathBuf,
    fallback: FsStore,
    index: Mutex<HashMap<String, IndexedEntry>>,
    scan_cache: Mutex<Option<Vec<AndroidRawEntry>>>,
    write_lock: Mutex<()>,
    stamp: AtomicU64,
    temp_seq: AtomicU64,
}

impl<B: AndroidGalleryBridge + 'static> SafStore<B> {
    pub fn new(bridge: Arc<B>, folder_name: String, roots: &crate::storage::StorageRoots) -> Self {
        let fallback_root = GalleryFolderRoot {
            id: FolderId::fallback(), role: FolderRole::Fallback,
            kind: GalleryFolderKind::OnDevice, path: roots.fallback_gallery(), access_override: None,
        };
        Self {
            bridge, folder_name,
            saf_tree_file: roots.state.join(SAF_TREE_FILE),
            trash_meta_file: roots.state.join(LOCAL_TRASH_META_FILE),
            temp_dir: roots.temp.join("gallery-stage"),
            fallback: FsStore::new(vec![fallback_root]),
            index: Mutex::new(HashMap::new()),
            scan_cache: Mutex::new(None),
            write_lock: Mutex::new(()),
            stamp: AtomicU64::new(1),
            temp_seq: AtomicU64::new(1),
        }
    }

    pub fn notify_external_change(&self) { self.stamp.fetch_add(1, Ordering::Relaxed); }
    fn is_fallback(folder: &FolderId) -> bool { folder == &FolderId::fallback() }
    fn ensure_primary(folder: &FolderId) -> Result<(), GalleryBackendError> {
        if folder == &FolderId::primary() { Ok(()) } else { Err(GalleryBackendError::Unreachable("Drawings folder is unavailable".into())) }
    }
    fn is_trash_meta(rel_path: &str) -> bool {
        let (dir, name) = split_rel(rel_path);
        dir == GALLERY_TRASH_DIR && name == GALLERY_TRASH_META_FILE
    }

    fn active_tree_uri(&self) -> Option<String> {
        let raw = fs::read_to_string(&self.saf_tree_file).ok()?;
        let uri = raw.trim();
        if uri.is_empty() { return None; }
        if self.bridge.has_saf_tree(uri) { Some(uri.to_owned()) } else { let _ = fs::remove_file(&self.saf_tree_file); None }
    }

    fn next_temp_path(&self, ext: &str) -> Result<PathBuf, GalleryBackendError> {
        fs::create_dir_all(&self.temp_dir).map_err(|e| GalleryBackendError::Io(e.to_string()))?;
        let seq = self.temp_seq.fetch_add(1, Ordering::Relaxed);
        Ok(self.temp_dir.join(format!("stage-{}-{seq}.{ext}", std::process::id())))
    }

    fn refresh_index(&self, entries: &[AndroidRawEntry]) {
        let mut guard = self.index.lock().unwrap();
        guard.clear();
        for e in entries.iter().filter(|e| !e.directory) {
            guard.insert(e.rel_path.clone(), IndexedEntry { uri: e.uri.clone(), modified_ms: e.modified_ms, size: e.size });
        }
    }

    fn lookup_entry(&self, rel_path: &str, tree_uri: Option<&str>) -> Result<IndexedEntry, GalleryBackendError> {
        if let Some(found) = self.index.lock().unwrap().get(rel_path).cloned() { return Ok(found); }
        let listed = self.bridge.list(&self.folder_name, tree_uri)?;
        self.refresh_index(&listed);
        self.index.lock().unwrap().get(rel_path).cloned().ok_or_else(|| GalleryBackendError::NotFound(rel_path.to_owned()))
    }

    fn open_read_primary(&self, rel_path: &str) -> Result<StoreRead, GalleryBackendError> {
        let tree_uri = self.active_tree_uri();
        if Self::is_trash_meta(rel_path) {
            if tree_uri.is_some()
                && let Ok(entry) = self.lookup_entry(rel_path, tree_uri.as_deref())
                && let Ok(file) = self.bridge.open_read(&entry.uri)
            {
                let len = file.metadata().map_or(entry.size, |m| m.len());
                return Ok(StoreRead::File { file, len });
            }
            let meta = fs::metadata(&self.trash_meta_file).map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound { GalleryBackendError::NotFound(e.to_string()) } else { GalleryBackendError::Io(e.to_string()) }
            })?;
            return Ok(StoreRead::File { file: File::open(&self.trash_meta_file).map_err(|e| GalleryBackendError::Io(e.to_string()))?, len: meta.len() });
        }
        let entry = self.lookup_entry(rel_path, tree_uri.as_deref())?;
        let file = self.bridge.open_read(&entry.uri)?;
        let len = file.metadata().map_err(|e| GalleryBackendError::Io(e.to_string()))?.len();
        Ok(StoreRead::File { file, len })
    }

    fn write_primary(&self, rel_path: &str, no_replace: bool, expected: Option<&DestinationFingerprint>, write: WriteFn<'_>) -> Result<StoreWriteMeta, GalleryBackendError> {
        let tree_uri = self.active_tree_uri();
        if Self::is_trash_meta(rel_path) && expected.is_none() {
            let mut bytes = Vec::new();
            let mut fp = FingerprintWriter::new(&mut bytes);
            write(&mut fp).map_err(GalleryBackendError::Io)?;
            let fingerprint = fp.finish();
            if let Some(p) = self.trash_meta_file.parent() { fs::create_dir_all(p).map_err(|e| GalleryBackendError::Io(e.to_string()))?; }
            atomic_replace(&self.trash_meta_file, &bytes).map_err(GalleryBackendError::Io)?;
            if tree_uri.is_some() {
                let temp = self.next_temp_path("json")?;
                let _g = TempFileGuard(temp.clone());
                fs::write(&temp, &bytes).map_err(|e| GalleryBackendError::Io(e.to_string()))?;
                let _ = self.bridge.write_from_file(&self.folder_name, tree_uri.as_deref(), rel_path, &temp, false);
            }
            self.notify_external_change();
            return Ok(StoreWriteMeta { fingerprint, modified_ms: 0, bytes: bytes.len() as u64, local_path: None });
        }
        let temp = self.next_temp_path("capy")?;
        let _g = TempFileGuard(temp.clone());
        let mut buf = BufWriter::new(File::create(&temp).map_err(|e| GalleryBackendError::Io(e.to_string()))?);
        let fingerprint = {
            let mut fp = FingerprintWriter::new(&mut buf);
            write(&mut fp).map_err(GalleryBackendError::Io)?;
            fp.flush().map_err(|e| GalleryBackendError::Io(e.to_string()))?;
            fp.finish()
        };
        drop(buf);
        let _guard = self.write_lock.lock().unwrap();
        if let Some(expected_fp) = expected {
            match self.observe_primary(rel_path, tree_uri.as_deref()) {
                FileObservation::Present(actual) if actual == *expected_fp => {}
                FileObservation::Missing => {}
                FileObservation::Present(_) => return Err(GalleryBackendError::AlreadyExists("Conflict".into())),
                FileObservation::Unreadable => return Err(GalleryBackendError::Unreachable("Drawings folder can't be reached".into())),
            }
        }
        let reply = self.bridge.write_from_file(&self.folder_name, tree_uri.as_deref(), rel_path, &temp, no_replace)?;
        self.index.lock().unwrap().insert(rel_path.to_owned(), IndexedEntry { uri: reply.uri, modified_ms: reply.modified_ms, size: reply.size });
        self.notify_external_change();
        Ok(StoreWriteMeta { fingerprint, modified_ms: reply.modified_ms, bytes: reply.size, local_path: None })
    }

    fn observe_primary(&self, rel_path: &str, tree_uri: Option<&str>) -> FileObservation {
        let Ok(listed) = self.bridge.list(&self.folder_name, tree_uri) else { return FileObservation::Unreadable };
        self.refresh_index(&listed);
        let Some(entry) = listed.iter().find(|e| !e.directory && e.rel_path == rel_path) else { return FileObservation::Missing };
        let Ok(mut file) = self.bridge.open_read(&entry.uri) else { return FileObservation::Unreadable };
        let mut w = FingerprintWriter::new(std::io::sink());
        if std::io::copy(&mut file, &mut w).is_err() { return FileObservation::Unreadable; }
        FileObservation::Present(w.finish())
    }
}

impl<B: AndroidGalleryBridge + 'static> GalleryStore for SafStore<B> {
    fn folders(&self) -> Vec<StoreFolder> {
        let name = (self.folder_name != DEFAULT_FOLDER_NAME).then(|| self.folder_name.clone());
        let mut out = vec![StoreFolder {
            id: FolderId::primary(), role: FolderRole::Primary,
            kind: GalleryFolderKind::Documents { folder_name: name }, initial_access: GalleryAccessState::Ready,
        }];
        out.extend(self.fallback.folders());
        out
    }

    fn case_insensitive(&self) -> bool { true }
    fn directory_stamp_override(&self) -> Option<u64> { Some(self.stamp.load(Ordering::Relaxed)) }
    fn reconnect_initial_uri(&self) -> Option<String> { self.bridge.initial_tree_uri(&self.folder_name) }
    fn local_watch_roots(&self) -> Vec<PathBuf> { self.fallback.local_watch_roots() }
    fn local_path(&self, folder: &FolderId, rel_path: &str) -> Option<PathBuf> {
        Self::is_fallback(folder).then(|| self.fallback.local_path(folder, rel_path)).flatten()
    }

    fn probe_access<'a>(&'a self, folder: &'a FolderId) -> GalleryFuture<'a, GalleryAccessState> {
        if Self::is_fallback(folder) { return self.fallback.probe_access(folder); }
        ready(if Self::ensure_primary(folder).is_ok() { GalleryAccessState::Ready } else { GalleryAccessState::Unreachable })
    }

    fn begin_list<'a>(&'a self, folder: &'a FolderId) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
        if Self::is_fallback(folder) { return ready(Ok(())); }
        ready(Self::ensure_primary(folder).and_then(|()| {
            let tree_uri = self.active_tree_uri();
            let listed = self.bridge.list(&self.folder_name, tree_uri.as_deref())?;
            self.refresh_index(&listed);
            *self.scan_cache.lock().unwrap() = Some(listed);
            Ok(())
        }))
    }

    fn end_list(&self, folder: &FolderId) {
        if !Self::is_fallback(folder) { *self.scan_cache.lock().unwrap() = None; }
    }

    fn access_after_list(&self, folder: &FolderId, base: GalleryAccessState, drawing_count: usize) -> GalleryAccessState {
        if !Self::is_fallback(folder) && base == GalleryAccessState::Ready && self.active_tree_uri().is_none() && drawing_count == 0 {
            GalleryAccessState::ReconnectAvailable
        } else {
            base
        }
    }

    fn list<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<Vec<StoreEntry>, GalleryBackendError>> {
        if Self::is_fallback(folder) { return self.fallback.list(folder, rel_dir); }
        ready(Self::ensure_primary(folder).and_then(|()| {
            let raw = match self.scan_cache.lock().unwrap().clone() {
                Some(list) => list,
                None => {
                    let tree_uri = self.active_tree_uri();
                    let listed = self.bridge.list(&self.folder_name, tree_uri.as_deref())?;
                    self.refresh_index(&listed);
                    listed
                }
            };
            let flat: Vec<(&str, bool, u64, u64)> = raw.iter().map(|e| (e.rel_path.as_str(), e.directory, e.modified_ms, e.size)).collect();
            Ok(flat_entries_in_dir(&flat, rel_dir))
        }))
    }

    fn open_read<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str) -> GalleryFuture<'a, Result<StoreRead, GalleryBackendError>> {
        if Self::is_fallback(folder) { return self.fallback.open_read(folder, rel_path); }
        ready(Self::ensure_primary(folder).and_then(|()| self.open_read_primary(rel_path)))
    }

    fn open_gallery_file<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str) -> GalleryFuture<'a, Result<OpenedGalleryFile, GalleryBackendError>> {
        if Self::is_fallback(folder) { return self.fallback.open_gallery_file(folder, rel_path); }
        ready(Self::ensure_primary(folder).and_then(|()| {
            let tree_uri = self.active_tree_uri();
            let entry = self.lookup_entry(rel_path, tree_uri.as_deref())?;
            let (bridge, uri) = (Arc::clone(&self.bridge), entry.uri.clone());
            Ok(OpenedGalleryFile {
                name: split_rel(rel_path).1.to_owned(), uri: entry.uri, local_path: None, bytes_data: None,
                open_native: Some(Arc::new(move || bridge.open_read(&uri).map_err(|e| std::io::Error::other(e.to_string())))),
                modified_ms: entry.modified_ms, bytes: entry.size,
            })
        }))
    }

    fn write_new<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, write: WriteFn<'a>) -> GalleryFuture<'a, Result<StoreWriteMeta, GalleryBackendError>> {
        if Self::is_fallback(folder) { self.notify_external_change(); return self.fallback.write_new(folder, rel_path, write); }
        ready(Self::ensure_primary(folder).and_then(|()| self.write_primary(rel_path, true, None, write)))
    }

    fn replace_checked<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, expected: Option<&'a DestinationFingerprint>, write: WriteFn<'a>) -> GalleryFuture<'a, Result<StoreWriteMeta, GalleryBackendError>> {
        if Self::is_fallback(folder) { self.notify_external_change(); return self.fallback.replace_checked(folder, rel_path, expected, write); }
        ready(Self::ensure_primary(folder).and_then(|()| self.write_primary(rel_path, false, expected, write)))
    }

    fn rename_no_replace<'a>(&'a self, folder: &'a FolderId, from_rel: &'a str, to_rel: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
        if Self::is_fallback(folder) { self.notify_external_change(); return self.fallback.rename_no_replace(folder, from_rel, to_rel); }
        ready(Self::ensure_primary(folder).and_then(|()| {
            let tree_uri = self.active_tree_uri();
            self.bridge.rename(&self.folder_name, tree_uri.as_deref(), from_rel, to_rel, true)?;
            self.index.lock().unwrap().clear();
            self.notify_external_change();
            Ok(())
        }))
    }

    fn remove<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, recursive: bool) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
        if Self::is_fallback(folder) { self.notify_external_change(); return self.fallback.remove(folder, rel_path, recursive); }
        ready(Self::ensure_primary(folder).and_then(|()| {
            let tree_uri = self.active_tree_uri();
            if Self::is_trash_meta(rel_path) {
                let _ = fs::remove_file(&self.trash_meta_file);
                if tree_uri.is_some() { let _ = self.bridge.remove(&self.folder_name, tree_uri.as_deref(), rel_path, false); }
                self.notify_external_change();
                return Ok(());
            }
            self.bridge.remove(&self.folder_name, tree_uri.as_deref(), rel_path, recursive)?;
            self.index.lock().unwrap().remove(rel_path);
            self.notify_external_change();
            Ok(())
        }))
    }

    fn mkdir<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
        if Self::is_fallback(folder) { return self.fallback.mkdir(folder, rel_dir); }
        ready(Self::ensure_primary(folder).and_then(|()| {
            let tree_uri = self.active_tree_uri();
            self.bridge.mkdir(&self.folder_name, tree_uri.as_deref(), rel_dir)
        }))
    }

    fn observe_file<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, expected: Option<&'a DestinationFingerprint>) -> GalleryFuture<'a, FileObservation> {
        if Self::is_fallback(folder) { return self.fallback.observe_file(folder, rel_path, expected); }
        if Self::ensure_primary(folder).is_err() { return ready(FileObservation::Unreadable); }
        let tree_uri = self.active_tree_uri();
        ready(self.observe_primary(rel_path, tree_uri.as_deref()))
    }

    fn reconnect_folder<'a>(&'a self, uri: &'a str, _name: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
        ready((|| {
            let trimmed = uri.trim();
            if trimmed.is_empty() || !self.bridge.has_saf_tree(trimmed) {
                return Err(GalleryBackendError::Unreachable("Folder permission is no longer available".into()));
            }
            if let Some(p) = self.saf_tree_file.parent() { fs::create_dir_all(p).map_err(|e| GalleryBackendError::Io(e.to_string()))?; }
            atomic_replace(&self.saf_tree_file, trimmed.as_bytes()).map_err(GalleryBackendError::Io)?;
            self.index.lock().unwrap().clear();
            self.notify_external_change();
            Ok(())
        })())
    }

    fn stage_dir<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<Option<PathBuf>, GalleryBackendError>> {
        if Self::is_fallback(folder) {
            return self.fallback.stage_dir(folder, rel_dir);
        }
        ready(Self::ensure_primary(folder).and_then(|()| {
            fs::create_dir_all(&self.temp_dir).map_err(|e| GalleryBackendError::Io(e.to_string()))?;
            Ok(Some(self.temp_dir.clone()))
        }))
    }

    fn publish_staged_path<'a>(
        &'a self,
        folder: &'a FolderId,
        staged_path: &'a Path,
        rel_path: &'a str,
        fingerprint: DestinationFingerprint,
    ) -> GalleryFuture<'a, Result<(StoreWriteMeta, bool), GalleryBackendError>> {
        if Self::is_fallback(folder) {
            self.notify_external_change();
            return self.fallback.publish_staged_path(folder, staged_path, rel_path, fingerprint);
        }
        ready(Self::ensure_primary(folder).and_then(|()| {
            let tree_uri = self.active_tree_uri();
            let _guard = self.write_lock.lock().unwrap();
            let reply = self.bridge.write_from_file(
                &self.folder_name,
                tree_uri.as_deref(),
                rel_path,
                staged_path,
                true,
            )?;
            self.index.lock().unwrap().insert(
                rel_path.to_owned(),
                IndexedEntry {
                    uri: reply.uri,
                    modified_ms: reply.modified_ms,
                    size: reply.size,
                },
            );
            self.notify_external_change();
            Ok((
                StoreWriteMeta {
                    fingerprint,
                    modified_ms: reply.modified_ms,
                    bytes: reply.size,
                    local_path: None,
                },
                false,
            ))
        }))
    }
}

pub type AndroidGalleryBackend<B> = FolderGallery<SafStore<B>>;

impl<B: AndroidGalleryBridge + 'static> AndroidGalleryBackend<B> {
    pub fn new(bridge: Arc<B>, folder_name: String, roots: &crate::storage::StorageRoots) -> Self {
        FolderGallery::with_disk_cache(SafStore::new(bridge, folder_name, roots), ThumbnailCache::new(roots.thumbnails()))
    }
    pub fn notify_external_change(&self) { self.store().notify_external_change(); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gallery::GalleryBackend;
    use crate::storage::StorageRoots;
    use layer_core::PortableId;
    use layer_ui::gallery::GALLERY_TRASH_RETENTION_MS;
    use std::sync::atomic::AtomicBool;

    struct MockAndroidBridge {
        mediastore_dir: PathBuf,
        saf_dir: PathBuf,
        saf_granted: AtomicBool,
    }

    impl MockAndroidBridge {
        fn new(root: &Path) -> Self {
            let (mediastore_dir, saf_dir) = (root.join("mediastore"), root.join("saf"));
            fs::create_dir_all(&mediastore_dir).unwrap();
            fs::create_dir_all(&saf_dir).unwrap();
            Self { mediastore_dir, saf_dir, saf_granted: AtomicBool::new(false) }
        }
        fn dir(&self, tree: Option<&str>) -> &Path { if tree.is_some() { &self.saf_dir } else { &self.mediastore_dir } }
        fn collect(base: &Path, prefix: &str, out: &mut Vec<AndroidRawEntry>) {
            for e in fs::read_dir(base).into_iter().flatten().flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let rel = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
                let path = e.path();
                if path.is_dir() {
                    out.push(AndroidRawEntry { rel_path: rel.clone(), directory: true, size: 0, modified_ms: 0, uri: format!("mock://{}", path.display()) });
                    Self::collect(&path, &rel, out);
                } else if let Ok(m) = e.metadata() {
                    let ms = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64);
                    out.push(AndroidRawEntry { rel_path: rel, directory: false, size: m.len(), modified_ms: ms, uri: format!("mock://{}", path.display()) });
                }
            }
        }
    }

    impl AndroidGalleryBridge for MockAndroidBridge {
        fn list(&self, _: &str, tree: Option<&str>) -> Result<Vec<AndroidRawEntry>, GalleryBackendError> {
            let mut out = Vec::new();
            Self::collect(self.dir(tree), "", &mut out);
            Ok(out)
        }
        fn has_saf_tree(&self, uri: &str) -> bool { uri == "content://saf/tree" && self.saf_granted.load(Ordering::Acquire) }
        fn initial_tree_uri(&self, folder: &str) -> Option<String> { Some(format!("content://documents/primary%3ADocuments%2F{folder}")) }
        fn open_read(&self, uri: &str) -> Result<File, GalleryBackendError> {
            File::open(uri.strip_prefix("mock://").unwrap_or(uri)).map_err(|e| GalleryBackendError::NotFound(e.to_string()))
        }
        fn write_from_file(&self, _: &str, tree: Option<&str>, rel: &str, temp: &Path, no_replace: bool) -> Result<AndroidWriteReply, GalleryBackendError> {
            let dst = self.dir(tree).join(rel);
            if no_replace && dst.exists() { return Err(GalleryBackendError::AlreadyExists(rel.to_owned())); }
            if let Some(p) = dst.parent() { fs::create_dir_all(p).map_err(|e| GalleryBackendError::Io(e.to_string()))?; }
            fs::copy(temp, &dst).map_err(|e| GalleryBackendError::Io(e.to_string()))?;
            let m = fs::metadata(&dst).map_err(|e| GalleryBackendError::Io(e.to_string()))?;
            Ok(AndroidWriteReply { size: m.len(), modified_ms: 1_000, uri: format!("mock://{}", dst.display()) })
        }
        fn rename(&self, _: &str, tree: Option<&str>, from: &str, to: &str, no_replace: bool) -> Result<(), GalleryBackendError> {
            let (src, dst) = (self.dir(tree).join(from), self.dir(tree).join(to));
            if !src.exists() { return Err(GalleryBackendError::NotFound(from.to_owned())); }
            if no_replace && dst.exists() && !from.eq_ignore_ascii_case(to) { return Err(GalleryBackendError::AlreadyExists(to.to_owned())); }
            if let Some(p) = dst.parent() { fs::create_dir_all(p).map_err(|e| GalleryBackendError::Io(e.to_string()))?; }
            fs::rename(&src, &dst).map_err(|e| GalleryBackendError::Io(e.to_string()))
        }
        fn remove(&self, _: &str, tree: Option<&str>, rel: &str, recursive: bool) -> Result<(), GalleryBackendError> {
            let target = self.dir(tree).join(rel);
            if !target.exists() { return Ok(()); }
            if target.is_dir() {
                if recursive { fs::remove_dir_all(&target) } else { fs::remove_dir(&target) }
            } else {
                fs::remove_file(&target)
            }.map_err(|e| GalleryBackendError::Io(e.to_string()))
        }
        fn mkdir(&self, _: &str, tree: Option<&str>, rel: &str) -> Result<(), GalleryBackendError> {
            fs::create_dir_all(self.dir(tree).join(rel)).map_err(|e| GalleryBackendError::Io(e.to_string()))
        }
    }

    #[test]
    fn shared_folder_name_isolates_dev_identities_and_sanitizes_override() {
        assert_eq!(android_shared_folder_name("art.capycanvas", false, None), "Capy Canvas");
        assert_eq!(android_shared_folder_name("art.capycanvas.editor", false, None), "Capy Canvas");
        assert_eq!(android_shared_folder_name("art.capycanvas.gpu", false, None), "Capy Canvas gpu");
        assert_eq!(android_shared_folder_name("art.capycanvas.dev", true, Some("Capy Test 42")), "Capy Test 42");
        assert_eq!(android_shared_folder_name("art.capycanvas.dev", false, Some("Capy Test 42")), "Capy Canvas dev");
        assert_eq!(android_shared_folder_name("art.capycanvas.dev", false, Some("../escape")), "Capy Canvas dev");
    }

    #[test]
    fn saf_store_smoke_mediastore_reconnect_saf_persistence_and_fallback_move() {
        let root = std::env::temp_dir().join(format!("capy-android-smoke-{}", PortableId::random()));
        fs::create_dir_all(&root).unwrap();
        let roots = StorageRoots::within(&root.join("app"));
        let bridge = Arc::new(MockAndroidBridge::new(&root));
        fs::write(bridge.saf_dir.join("PriorInstall.capy"), b"prior-bytes").unwrap();

        let backend = AndroidGalleryBackend::new(Arc::clone(&bridge), "Capy Canvas Test".into(), &roots);
        assert_eq!(pollster::block_on(backend.list(1_000)).unwrap().folders[0].access, GalleryAccessState::ReconnectAvailable);

        let created = pollster::block_on(backend.create_unique_entry(&FolderId::primary(), None, "Sketch")).unwrap();
        let pkg_bytes = {
            let doc = layer_core::Document::new(
                PortableId::random(),
                160,
                120,
                layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
            );
            let capture = layer_core::Editor::new(doc).capture(1, Default::default()).unwrap();
            let cancel = AtomicBool::new(false);
            let mut out = Vec::new();
            layer_core::package::codec::PreparedPackage::prepare(&capture, None, &cancel)
                .unwrap()
                .write(&mut out, &cancel)
                .unwrap();
            out
        };
        let pkg_copy = pkg_bytes.clone();
        pollster::block_on(backend.write_package(&created, None, "Tablet", Box::new(move |w| w.write_all(&pkg_copy).map_err(|e| e.to_string())))).unwrap();
        assert_eq!(pollster::block_on(backend.list(2_000)).unwrap().folders[0].access, GalleryAccessState::Ready);

        let duplicated = pollster::block_on(backend.duplicate_drawing(&created, &FolderId::primary())).unwrap();
        let orig_summary = pollster::block_on(backend.read_summary(&created)).unwrap();
        let dup_summary = pollster::block_on(backend.read_summary(&duplicated)).unwrap();
        assert_eq!(dup_summary.canvas_size, Some([160, 120]));
        assert_ne!(dup_summary.document_id, orig_summary.document_id);
        assert_ne!(fs::read(bridge.mediastore_dir.join(&duplicated.entry.0)).unwrap(), pkg_bytes);

        let fb_id = pollster::block_on(backend.create_unique_entry(&FolderId::fallback(), None, "Offline")).unwrap();
        pollster::block_on(backend.write_package(&fb_id, None, "Tablet", Box::new(|w| w.write_all(b"fb").map_err(|e| e.to_string())))).unwrap();
        let moved = pollster::block_on(backend.move_to_primary(std::slice::from_ref(&fb_id))).unwrap();
        assert_eq!(moved[0].1.folder, FolderId::primary());
        assert_eq!(fs::read(bridge.mediastore_dir.join("Offline.capy")).unwrap(), b"fb");

        pollster::block_on(backend.move_to_trash(std::slice::from_ref(&created), 10_000)).unwrap();
        assert!(pollster::block_on(backend.list(10_000 + GALLERY_TRASH_RETENTION_MS + 1)).unwrap().entries.iter().all(|e| e.drawing.deleted_ms.is_none()));

        assert!(pollster::block_on(backend.reconnect_folder("content://saf/tree", "Capy")).is_err());
        bridge.saf_granted.store(true, Ordering::Release);
        pollster::block_on(backend.reconnect_folder("content://saf/tree", "Capy")).unwrap();
        assert!(pollster::block_on(backend.list(20_000)).unwrap().entries.iter().any(|e| e.drawing.name == "PriorInstall"));

        let reloaded = AndroidGalleryBackend::new(Arc::clone(&bridge), "Capy Canvas Test".into(), &roots);
        assert!(pollster::block_on(reloaded.list(21_000)).unwrap().entries.iter().any(|e| e.drawing.name == "PriorInstall"));

        bridge.saf_granted.store(false, Ordering::Release);
        assert!(pollster::block_on(reloaded.list(22_000)).unwrap().entries.iter().all(|e| e.drawing.name != "PriorInstall"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn saf_store_checks_expected_fingerprint_after_staging_so_mid_save_race_creates_conflict_copy() {
        let root = std::env::temp_dir().join(format!("capy-android-race-{}", PortableId::random()));
        fs::create_dir_all(&root).unwrap();
        let roots = StorageRoots::within(&root.join("app"));
        let bridge = Arc::new(MockAndroidBridge::new(&root));
        let backend = AndroidGalleryBackend::new(Arc::clone(&bridge), "Capy Canvas Race".into(), &roots);

        let id = pollster::block_on(backend.create_unique_entry(&FolderId::primary(), None, "Sketch")).unwrap();
        let saved = pollster::block_on(backend.write_package(
            &id,
            None,
            "Tablet",
            Box::new(|w| w.write_all(b"v1-original").map_err(|e| e.to_string())),
        )).unwrap();

        let raced_path = bridge.mediastore_dir.join(&id.entry.0);
        let injected = Arc::new(AtomicBool::new(false));
        let injected_flag = Arc::clone(&injected);
        let result = pollster::block_on(backend.write_package(
            &id,
            Some(&saved.fingerprint),
            "Tablet",
            Box::new(move |w| {
                if !injected_flag.swap(true, Ordering::AcqRel) {
                    fs::write(&raced_path, b"v2-concurrent-writer").unwrap();
                }
                w.write_all(b"v3-this-writer").map_err(|e| e.to_string())
            }),
        )).unwrap();

        assert_eq!(result.conflict_copy.as_deref(), Some("Sketch (Tablet)"));
        assert_eq!(fs::read(bridge.mediastore_dir.join(&id.entry.0)).unwrap(), b"v2-concurrent-writer");
        assert_eq!(fs::read(bridge.mediastore_dir.join(&result.id.entry.0)).unwrap(), b"v3-this-writer");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn saf_store_staged_publish_reuses_same_file_on_collision_and_cleans_up_on_success_and_cancel() {
        use super::super::StagedGalleryFile;
        use layer_core::package::spool::{BoundedSpool, SPOOL_CHUNK_BYTES, SpoolDestination};
        use layer_core::package::storage_budget::{RESERVE_HEADROOM, StorageBudget, StorageFacts};
        use std::io::Cursor;

        let root = std::env::temp_dir().join(format!("capy-android-staged-{}", PortableId::random()));
        fs::create_dir_all(&root).unwrap();
        let roots = StorageRoots::within(&root.join("app"));
        let bridge = Arc::new(MockAndroidBridge::new(&root));
        let backend = AndroidGalleryBackend::new(Arc::clone(&bridge), "Capy Canvas Staged".into(), &roots);

        let super::super::GalleryStageTarget { dir: stage_dir, stack } =
            pollster::block_on(backend.stage_dir(&FolderId::primary(), Some("Imports"))).unwrap();
        let stage_dir = stage_dir.expect("SAF primary stages into temp_dir");
        let budget = StorageBudget::default();
        let payload = b"staged-android-capy-payload".to_vec();
        let spool = BoundedSpool::new(
            SpoolDestination::Staged { directory: &stage_dir, prefix: ".capy-import" },
            payload.len() as u64,
            SPOOL_CHUNK_BYTES,
            budget.clone(),
            |_| Ok::<_, String>(StorageFacts {
                epoch: 1,
                scope: "android-temp".into(),
                available_bytes: Some(RESERVE_HEADROOM + 4096),
            }),
        )
        .unwrap();
        let cancel = AtomicBool::new(false);
        let spooled = spool.copy(&mut Cursor::new(payload.as_slice()), &cancel).unwrap();
        let mut staged = StagedGalleryFile::from_spool(FolderId::primary(), stack, spooled);
        let staged_path = staged.path().unwrap().to_path_buf();
        assert!(staged_path.exists());

        let mut fp_writer = FingerprintWriter::new(std::io::sink());
        fp_writer.write_all(&payload).unwrap();
        let fp = fp_writer.finish();

        let mut raced = false;
        let saved = pollster::block_on(backend.publish_staged_file(&mut staged, "Hero", fp.clone(), &mut || {
            if !raced {
                raced = true;
                let existing_dir = bridge.mediastore_dir.join("Imports");
                fs::create_dir_all(&existing_dir).unwrap();
                fs::write(existing_dir.join("Hero.capy"), b"occupant").unwrap();
            }
            Ok(())
        }))
        .unwrap();
        drop(staged);
        assert_eq!(saved.name, "Hero 2");
        assert_eq!(saved.id.entry.0, "Imports/Hero 2.capy");
        assert_eq!(fs::read(bridge.mediastore_dir.join("Imports/Hero.capy")).unwrap(), b"occupant");
        assert_eq!(fs::read(bridge.mediastore_dir.join("Imports/Hero 2.capy")).unwrap(), payload);
        assert!(!staged_path.exists());

        let spooled2 = spool.copy(&mut Cursor::new(payload.as_slice()), &cancel).unwrap();
        let mut cancelled_staged = StagedGalleryFile::from_spool(FolderId::primary(), None, spooled2);
        let cancelled_path = cancelled_staged.path().unwrap().to_path_buf();
        let err = pollster::block_on(backend.publish_staged_file(
            &mut cancelled_staged,
            "Aborted",
            fp,
            &mut || Err(GalleryBackendError::Io("Cancelled".into())),
        ))
        .unwrap_err();
        drop(cancelled_staged);
        assert!(matches!(err, GalleryBackendError::Io(_)));
        assert!(!bridge.mediastore_dir.join("Aborted.capy").exists());
        assert!(!cancelled_path.exists());
        assert_eq!(budget.removal("android-temp").0, payload.len() as u64 * 2);

        let _ = fs::remove_dir_all(&root);
    }
}
