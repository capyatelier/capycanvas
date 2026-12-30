use super::folder::FolderGallery;
use super::native::{FsStore, GalleryFolderRoot};
use super::thumb_cache::ThumbnailCache;
use super::{
    GalleryBackendError, GalleryFuture, GalleryStore, Listing, OpenedGalleryFile, Over, SaveStore, StagedStoreWrite, StoreEntry, StoreFolder,
    StoreRead, StoreWriteMeta, WriteFn, capy_stem, flat_entries_in_dir, join_rel, ready, split_rel, stems_from_entries,
};
use layer_core::atomic_file::StagedFile;
use layer_core::package::session_store::atomic_replace;
use layer_ui::gallery::naming::names_collide;
use layer_ui::gallery::{
    FileObservation, FolderId, FolderRole, GALLERY_TRASH_DIR, GALLERY_TRASH_META_FILE,
    GalleryAccessState, GalleryFolderKind, sanitize_name,
};
use layer_ui::{DestinationFingerprint, FingerprintWriter};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

const DEFAULT_FOLDER_NAME: &str = "Capy Canvas";
const RELEASE_PACKAGE_NAMES: [&str; 2] = ["art.capycanvas", "art.capycanvas.editor"];
const SAF_TREE_FILE: &str = "gallery-saf-tree.txt";
const LOCAL_TRASH_META_FILE: &str = "gallery-trash-meta.json";
const SAF_TEMP_PREFIX: &str = ".tmp-";
const MEDIASTORE_FOLDERS_FILE: &str = "gallery-mediastore-folders.json";
const MEDIASTORE_TRASH_DIR: &str = "_.recently-deleted";

fn is_valid_mediastore_folder_name(path: &str) -> bool {
    path.split('/').all(|name| {
        !name.is_empty()
            && name.trim() == name
            && !name.starts_with('.')
            && !name.contains('\\')
            && name != GALLERY_TRASH_DIR
            && name != MEDIASTORE_TRASH_DIR
            && capy_stem(name).is_none()
    })
}

fn mediastore_rebase(path: &str, from: &str, to: &str) -> Option<String> {
    if names_collide(path, from) {
        return Some(to.to_owned());
    }
    let rest = path.get(from.len()..)?.strip_prefix('/')?;
    names_collide(&path[..from.len()], from).then(|| format!("{to}/{rest}"))
}

fn load_mediastore_folders(path: &Path) -> Vec<String> {
    let Ok(bytes) = fs::read(path) else { return Vec::new() };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else { return Vec::new() };
    let Some(items) = value.get("folders").and_then(serde_json::Value::as_array) else { return Vec::new() };
    let mut out: Vec<String> = Vec::new();
    for item in items {
        let Some(name) = item.as_str() else { continue };
        if is_valid_mediastore_folder_name(name) && !out.iter().any(|existing| names_collide(existing, name)) {
            out.push(name.to_owned());
        }
    }
    out
}

fn save_mediastore_folders(path: &Path, folders: &[String]) -> Result<(), GalleryBackendError> {
    if folders.is_empty() {
        let _ = fs::remove_file(path);
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| GalleryBackendError::Io(e.to_string()))?;
    }
    let payload = serde_json::json!({ "folders": folders });
    let bytes = serde_json::to_vec(&payload).map_err(|e| GalleryBackendError::Io(e.to_string()))?;
    atomic_replace(path, &bytes).map_err(GalleryBackendError::Io)
}

const ON_DEVICE_PROVIDERS: [&str; 3] = [
    "com.android.externalstorage.documents",
    "com.android.providers.downloads.documents",
    "com.android.providers.media.documents",
];

fn on_device_provider(tree_uri: &str) -> bool {
    let authority = tree_uri.strip_prefix("content://").and_then(|rest| rest.split('/').next());
    authority.is_some_and(|authority| ON_DEVICE_PROVIDERS.contains(&authority))
}

fn to_bridge_rel(rel_path: &str, tree_uri: Option<&str>) -> String {
    if tree_uri.is_some() {
        return rel_path.to_owned();
    }
    if rel_path == GALLERY_TRASH_DIR {
        return MEDIASTORE_TRASH_DIR.to_owned();
    }
    if let Some(rest) = rel_path.strip_prefix(GALLERY_TRASH_DIR).and_then(|s| s.strip_prefix('/')) {
        return format!("{MEDIASTORE_TRASH_DIR}/{rest}");
    }
    rel_path.to_owned()
}

fn from_bridge_rel(rel_path: &str) -> String {
    if rel_path == MEDIASTORE_TRASH_DIR {
        return GALLERY_TRASH_DIR.to_owned();
    }
    if let Some(rest) = rel_path.strip_prefix(MEDIASTORE_TRASH_DIR).and_then(|s| s.strip_prefix('/')) {
        return format!("{GALLERY_TRASH_DIR}/{rest}");
    }
    rel_path.to_owned()
}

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
    pub actual_name: Option<String>,
}

pub trait AndroidGalleryBridge: Send + Sync {
    fn list(&self, folder_name: &str, tree_uri: Option<&str>) -> Result<Listing<AndroidRawEntry>, GalleryBackendError>;
    fn has_saf_tree(&self, tree_uri: &str) -> bool;
    fn initial_tree_uri(&self, folder_name: &str) -> Option<String>;
    fn tree_kind(&self, _tree_uri: &str, _default_folder: &str) -> GalleryFolderKind {
        GalleryFolderKind::Chosen { name: None, provider: None }
    }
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
    bridge_rel: String,
    modified_ms: u64,
    size: u64,
}

struct TempFileGuard(PathBuf);
impl Drop for TempFileGuard {
    fn drop(&mut self) { let _ = fs::remove_file(&self.0); }
}

#[derive(Clone, Debug)]
struct AddedSafFolder {
    id: FolderId,
    label: String,
    place: Option<String>,
    tree_uri: String,
}

pub struct SafStore<B: AndroidGalleryBridge + 'static> {
    bridge: Arc<B>,
    folder_name: String,
    state_dir: PathBuf,
    saf_tree_file: PathBuf,
    saved_tree_uri: RwLock<Option<String>>,
    trash_meta_file: PathBuf,
    mediastore_folders_file: PathBuf,
    temp_dir: PathBuf,
    fallback: FsStore,
    added: RwLock<Vec<AddedSafFolder>>,
    mediastore_folders: Mutex<Option<Vec<String>>>,
    index: Mutex<HashMap<FolderId, HashMap<String, IndexedEntry>>>,
    scan_cache: Mutex<HashMap<FolderId, Listing<AndroidRawEntry>>>,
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
        let saf_tree_file = roots.state.join(SAF_TREE_FILE);
        let initial_saved_tree = fs::read_to_string(&saf_tree_file)
            .ok()
            .map(|raw| raw.trim().to_owned())
            .filter(|uri| !uri.is_empty());
        Self {
            bridge, folder_name,
            state_dir: roots.state.clone(),
            saf_tree_file,
            saved_tree_uri: RwLock::new(initial_saved_tree),
            trash_meta_file: roots.state.join(LOCAL_TRASH_META_FILE),
            mediastore_folders_file: roots.state.join(MEDIASTORE_FOLDERS_FILE),
            temp_dir: roots.temp.join("gallery-stage"),
            fallback: FsStore::new(vec![fallback_root]).with_trash_root(roots.gallery_trash()),
            added: RwLock::new(Vec::new()),
            mediastore_folders: Mutex::new(None),
            index: Mutex::new(HashMap::new()),
            scan_cache: Mutex::new(HashMap::new()),
            write_lock: Mutex::new(()),
            stamp: AtomicU64::new(1),
            temp_seq: AtomicU64::new(1),
        }
    }

    fn persisted_mediastore_folders(&self) -> Vec<String> {
        let mut guard = self.mediastore_folders.lock().unwrap();
        guard.get_or_insert_with(|| load_mediastore_folders(&self.mediastore_folders_file)).clone()
    }

    fn record_mediastore_folder(&self, name: &str) -> Result<(), GalleryBackendError> {
        if !is_valid_mediastore_folder_name(name) {
            return Ok(());
        }
        let mut guard = self.mediastore_folders.lock().unwrap();
        let list = guard.get_or_insert_with(|| load_mediastore_folders(&self.mediastore_folders_file));
        if list.iter().any(|existing| names_collide(existing, name)) {
            return Ok(());
        }
        list.push(name.to_owned());
        save_mediastore_folders(&self.mediastore_folders_file, list)
    }

    fn rename_mediastore_folder(&self, from: &str, to: &str) -> Result<(), GalleryBackendError> {
        if !is_valid_mediastore_folder_name(from) || !is_valid_mediastore_folder_name(to) {
            return Ok(());
        }
        let mut guard = self.mediastore_folders.lock().unwrap();
        let list = guard.get_or_insert_with(|| load_mediastore_folders(&self.mediastore_folders_file));
        let mut changed = false;
        for slot in list.iter_mut() {
            if let Some(rebased) = mediastore_rebase(slot, from, to) {
                *slot = rebased;
                changed = true;
            }
        }
        if changed {
            save_mediastore_folders(&self.mediastore_folders_file, list)?;
        }
        Ok(())
    }

    fn forget_mediastore_folder(&self, name: &str) -> Result<(), GalleryBackendError> {
        if !is_valid_mediastore_folder_name(name) {
            return Ok(());
        }
        let mut guard = self.mediastore_folders.lock().unwrap();
        let list = guard.get_or_insert_with(|| load_mediastore_folders(&self.mediastore_folders_file));
        let before = list.len();
        list.retain(|existing| mediastore_rebase(existing, name, name).is_none());
        if list.len() != before {
            save_mediastore_folders(&self.mediastore_folders_file, list)?;
        }
        Ok(())
    }

    fn take_mediastore_folders(&self) -> Vec<String> {
        let mut guard = self.mediastore_folders.lock().unwrap();
        let list = guard.get_or_insert_with(|| load_mediastore_folders(&self.mediastore_folders_file));
        let taken = std::mem::take(list);
        let _ = fs::remove_file(&self.mediastore_folders_file);
        taken
    }

    fn is_fallback(folder: &FolderId) -> bool { folder == &FolderId::fallback() || FsStore::is_trash_id(folder) }

    fn listed_tree_uri(&self, folder: &FolderId) -> Option<String> {
        if folder == &FolderId::primary() {
            return self.saved_tree_uri.read().unwrap().clone();
        }
        self.added.read().unwrap().iter().find(|f| &f.id == folder).map(|f| f.tree_uri.clone())
    }
    fn is_trash_meta(rel_path: &str) -> bool {
        let (dir, name) = split_rel(rel_path);
        dir == GALLERY_TRASH_DIR && name == GALLERY_TRASH_META_FILE
    }

    fn trash_meta_path(&self, folder: &FolderId) -> PathBuf {
        if folder == &FolderId::primary() {
            self.trash_meta_file.clone()
        } else {
            let mut hash = 0xcbf2_9ce4_8422_2325_u64;
            for byte in folder.0.as_bytes() {
                hash ^= u64::from(*byte);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
            self.state_dir.join(format!("gallery-trash-meta-{hash:016x}.json"))
        }
    }

    fn resolve_target(&self, folder: &FolderId) -> Result<(String, Option<String>), GalleryBackendError> {
        if folder == &FolderId::primary() {
            return Ok((self.folder_name.clone(), self.active_tree_uri()));
        }
        let added = self.added.read().unwrap().iter().find(|f| &f.id == folder).cloned()
            .ok_or_else(|| GalleryBackendError::Unreachable("Drawings folder is unavailable".into()))?;
        if added.tree_uri.is_empty() || !self.bridge.has_saf_tree(&added.tree_uri) {
            return Err(GalleryBackendError::Unreachable("Drawings folder is unavailable".into()));
        }
        Ok((added.label, Some(added.tree_uri)))
    }

    fn active_tree_uri(&self) -> Option<String> {
        let raw = fs::read_to_string(&self.saf_tree_file).ok()?;
        let uri = raw.trim();
        if uri.is_empty() {
            *self.saved_tree_uri.write().unwrap() = None;
            return None;
        }
        if self.bridge.has_saf_tree(uri) {
            *self.saved_tree_uri.write().unwrap() = Some(uri.to_owned());
            Some(uri.to_owned())
        } else {
            let _ = fs::remove_file(&self.saf_tree_file);
            *self.saved_tree_uri.write().unwrap() = None;
            None
        }
    }

    fn next_temp_path(&self, ext: &str) -> Result<PathBuf, GalleryBackendError> {
        fs::create_dir_all(&self.temp_dir).map_err(|e| GalleryBackendError::Io(e.to_string()))?;
        let seq = self.temp_seq.fetch_add(1, Ordering::Relaxed);
        Ok(self.temp_dir.join(format!("stage-{}-{seq}.{ext}", std::process::id())))
    }

    fn list_bridge_entries(&self, folder: &FolderId, folder_name: &str, tree_uri: Option<&str>) -> Result<Listing<AndroidRawEntry>, GalleryBackendError> {
        Ok(self.bridge.list(folder_name, tree_uri)?.map(|raw| self.index_entries(folder, tree_uri, raw)))
    }

    fn index_entries(&self, folder: &FolderId, tree_uri: Option<&str>, raw: Vec<AndroidRawEntry>) -> Vec<AndroidRawEntry> {
        let mut guard = self.index.lock().unwrap();
        let map = guard.entry(folder.clone()).or_default();
        map.clear();
        let mut seen_dirs = std::collections::HashSet::new();
        let mut out = Vec::with_capacity(raw.len());
        for entry in raw {
            let logical_rel = from_bridge_rel(&entry.rel_path);
            if !entry.directory && split_rel(&logical_rel).1.starts_with(SAF_TEMP_PREFIX) {
                continue;
            }
            if entry.directory {
                if seen_dirs.insert(logical_rel.clone()) {
                    out.push(AndroidRawEntry { rel_path: logical_rel, ..entry });
                }
            } else {
                map.insert(
                    logical_rel.clone(),
                    IndexedEntry {
                        uri: entry.uri.clone(),
                        bridge_rel: entry.rel_path,
                        modified_ms: entry.modified_ms,
                        size: entry.size,
                    },
                );
                out.push(AndroidRawEntry { rel_path: logical_rel, ..entry });
            }
        }
        drop(guard);
        if folder == &FolderId::primary() && tree_uri.is_none() {
            for name in self.persisted_mediastore_folders() {
                if !out.iter().any(|e| e.directory && names_collide(&e.rel_path, &name)) {
                    out.push(AndroidRawEntry {
                        rel_path: name,
                        directory: true,
                        size: 0,
                        modified_ms: 0,
                        uri: String::new(),
                    });
                }
            }
        }
        out
    }

    fn resolve_existing_bridge_rel(&self, folder: &FolderId, folder_name: &str, tree_uri: Option<&str>, rel_path: &str) -> String {
        if let Some(found) = self.index.lock().unwrap().get(folder).and_then(|m| m.get(rel_path)).map(|e| e.bridge_rel.clone()) {
            return found;
        }
        if tree_uri.is_some()
            && rel_path.starts_with(GALLERY_TRASH_DIR)
            && self.list_bridge_entries(folder, folder_name, tree_uri).is_ok()
            && let Some(found) = self.index.lock().unwrap().get(folder).and_then(|m| m.get(rel_path)).map(|e| e.bridge_rel.clone())
        {
            return found;
        }
        to_bridge_rel(rel_path, tree_uri)
    }

    fn lookup_entry(&self, folder: &FolderId, folder_name: &str, tree_uri: Option<&str>, rel_path: &str) -> Result<IndexedEntry, GalleryBackendError> {
        if let Some(found) = self.index.lock().unwrap().get(folder).and_then(|m| m.get(rel_path)).cloned() {
            return Ok(found);
        }
        self.list_bridge_entries(folder, folder_name, tree_uri)?.find(|e| !e.directory && e.rel_path == rel_path)?;
        self.index.lock().unwrap().get(folder).and_then(|m| m.get(rel_path)).cloned()
            .ok_or_else(|| GalleryBackendError::NotFound(rel_path.to_owned()))
    }

    fn open_read_target(&self, folder: &FolderId, rel_path: &str) -> Result<StoreRead, GalleryBackendError> {
        let (folder_name, tree_uri) = self.resolve_target(folder)?;
        if Self::is_trash_meta(rel_path) {
            if tree_uri.is_some() {
                match self.lookup_entry(folder, &folder_name, tree_uri.as_deref(), rel_path) {
                    Ok(entry) => {
                        let file = self.bridge.open_read(&entry.uri)?;
                        let len = file.metadata().map_or(entry.size, |m| m.len());
                        return Ok(StoreRead::File { file, len });
                    }
                    Err(GalleryBackendError::NotFound(_)) => {}
                    Err(_) => { self.list_bridge_entries(folder, &folder_name, tree_uri.as_deref())?.settled()?; }
                }
            }
            let meta_path = self.trash_meta_path(folder);
            let meta = fs::metadata(&meta_path).map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound { GalleryBackendError::NotFound(e.to_string()) } else { GalleryBackendError::Io(e.to_string()) }
            })?;
            return Ok(StoreRead::File { file: File::open(&meta_path).map_err(|e| GalleryBackendError::Io(e.to_string()))?, len: meta.len() });
        }
        let entry = self.lookup_entry(folder, &folder_name, tree_uri.as_deref(), rel_path)?;
        let file = self.bridge.open_read(&entry.uri)?;
        let len = file.metadata().map_err(|e| GalleryBackendError::Io(e.to_string()))?.len();
        Ok(StoreRead::File { file, len })
    }

    fn stage_temp(&self, write: WriteFn<'_>) -> Result<StagedStoreWrite, GalleryBackendError> {
        fs::create_dir_all(&self.temp_dir).map_err(|e| GalleryBackendError::Io(e.to_string()))?;
        let mut produced = None;
        let staged = StagedFile::write(&self.temp_dir, |buf| {
            let mut fp = FingerprintWriter::new(buf);
            write(&mut fp)?;
            fp.flush().map_err(|e| e.to_string())?;
            produced = Some(fp.finish());
            Ok(())
        })
        .map_err(|e| GalleryBackendError::Io(e.to_string()))?;
        let fingerprint = produced.ok_or_else(|| GalleryBackendError::Io("Package writer produced no output".into()))?;
        Ok(StagedStoreWrite::File(staged, fingerprint))
    }

    fn commit_temp_file(
        &self,
        folder: &FolderId,
        rel_path: &str,
        temp_path: &Path,
        no_replace: bool,
        fingerprint: DestinationFingerprint,
    ) -> Result<StoreWriteMeta, GalleryBackendError> {
        let (folder_name, tree_uri) = self.resolve_target(folder)?;
        let _guard = self.write_lock.lock().unwrap();
        let bridge_rel = to_bridge_rel(rel_path, tree_uri.as_deref());
        let reply = self.bridge.write_from_file(&folder_name, tree_uri.as_deref(), &bridge_rel, temp_path, no_replace)?;
        let (parent_dir, requested_leaf) = split_rel(rel_path);
        let actual_rel_path = reply
            .actual_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty() && !name.contains('/') && !name.contains('\\') && *name != requested_leaf)
            .map(|name| join_rel(parent_dir, name));
        let indexed_rel = actual_rel_path.as_deref().unwrap_or(rel_path).to_owned();
        let indexed_bridge_rel = to_bridge_rel(&indexed_rel, tree_uri.as_deref());
        self.index.lock().unwrap().entry(folder.clone()).or_default().insert(
            indexed_rel,
            IndexedEntry { uri: reply.uri, bridge_rel: indexed_bridge_rel, modified_ms: reply.modified_ms, size: reply.size },
        );
        self.scan_cache.lock().unwrap().remove(folder);
        self.notify_external_change();
        Ok(StoreWriteMeta { fingerprint, modified_ms: reply.modified_ms, bytes: reply.size, local_path: None, actual_rel_path })
    }

    fn write_trash_metadata(&self, folder: &FolderId, rel_path: &str, bytes: &[u8]) -> Result<(), GalleryBackendError> {
        let (folder_name, tree_uri) = self.resolve_target(folder)?;
        let meta_path = self.trash_meta_path(folder);
        if let Some(p) = meta_path.parent() { fs::create_dir_all(p).map_err(|e| GalleryBackendError::Io(e.to_string()))?; }
        atomic_replace(&meta_path, bytes).map_err(GalleryBackendError::Io)?;
        if tree_uri.is_some() {
            let temp = self.next_temp_path("json")?;
            let _g = TempFileGuard(temp.clone());
            fs::write(&temp, bytes).map_err(|e| GalleryBackendError::Io(e.to_string()))?;
            let _ = self.bridge.write_from_file(&folder_name, tree_uri.as_deref(), rel_path, &temp, false);
        }
        self.notify_external_change();
        Ok(())
    }

    fn observe_target(&self, folder: &FolderId, folder_name: &str, rel_path: &str, tree_uri: Option<&str>, limit: Option<u64>) -> FileObservation {
        let listed = self.list_bridge_entries(folder, folder_name, tree_uri)
            .and_then(|listing| listing.find(|e| !e.directory && e.rel_path == rel_path));
        let Ok(listed) = listed else { return FileObservation::Unreadable };
        let Some(entry) = listed else { return FileObservation::Missing };
        let Ok(file) = self.bridge.open_read(&entry.uri) else { return FileObservation::Unreadable };
        DestinationFingerprint::observe_reader(file, limit)
    }
}

impl<B: AndroidGalleryBridge + 'static> SaveStore for SafStore<B> {
    fn existing_stems<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<Vec<String>, GalleryBackendError>> {
        if Self::is_fallback(folder) { return self.fallback.existing_stems(folder, rel_dir); }
        Box::pin(async move { Ok(stems_from_entries(self.list(folder, rel_dir).await?.so_far())) })
    }

    fn commit_staged<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, over: Over<'a>, staged: &'a mut StagedStoreWrite) -> GalleryFuture<'a, Result<StoreWriteMeta, GalleryBackendError>> {
        if Self::is_fallback(folder) { self.notify_external_change(); return self.fallback.commit_staged(folder, rel_path, over, staged); }
        ready((|| {
            let StagedStoreWrite::File(file, fp) = staged else {
                return Err(GalleryBackendError::Io("Staged file unavailable".into()));
            };
            self.commit_temp_file(folder, rel_path, file.path(), matches!(over, Over::Nothing), fp.clone())
        })())
    }

    fn observe_file<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, limit: Option<u64>) -> GalleryFuture<'a, FileObservation> {
        if Self::is_fallback(folder) { return self.fallback.observe_file(folder, rel_path, limit); }
        let Ok((folder_name, tree_uri)) = self.resolve_target(folder) else { return ready(FileObservation::Unreadable) };
        ready(self.observe_target(folder, &folder_name, rel_path, tree_uri.as_deref(), limit))
    }
}

impl<B: AndroidGalleryBridge + 'static> GalleryStore for SafStore<B> {
    fn stage_write<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str, create_dir: bool, write: WriteFn<'a>) -> GalleryFuture<'a, Result<StagedStoreWrite, GalleryBackendError>> {
        if Self::is_fallback(folder) { return self.fallback.stage_write(folder, rel_dir, create_dir, write); }
        ready(self.stage_temp(write))
    }
    fn folders(&self) -> Vec<StoreFolder> {
        let mut out = vec![StoreFolder {
            id: FolderId::primary(), role: FolderRole::Primary,
            kind: if self.saved_tree_uri.read().unwrap().is_some() {
                GalleryFolderKind::Chosen { name: None, provider: None }
            } else {
                GalleryFolderKind::LocalDocuments
            },
            initial_access: GalleryAccessState::Ready,
        }];
        out.extend(self.fallback.folders());
        for added in self.added.read().unwrap().iter() {
            let access = if !added.tree_uri.is_empty() && self.bridge.has_saf_tree(&added.tree_uri) {
                GalleryAccessState::Ready
            } else {
                GalleryAccessState::Unreachable
            };
            out.push(StoreFolder {
                id: added.id.clone(),
                role: FolderRole::Custom,
                kind: GalleryFolderKind::Added { label: added.label.clone(), place: added.place.clone() },
                initial_access: access,
            });
        }
        out
    }

    fn case_insensitive(&self) -> bool { true }
    fn trash_folder(&self, folder: &FolderId) -> Option<FolderId> {
        (folder == &FolderId::primary() || folder == &FolderId::fallback()).then(|| self.fallback.trash_id(folder)).flatten()
    }
    fn move_between<'a>(&'a self, from: &'a FolderId, from_rel: &'a str, to: &'a FolderId, to_rel: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
        if Self::is_fallback(from) && Self::is_fallback(to) {
            self.notify_external_change();
            return self.fallback.move_between(from, from_rel, to, to_rel);
        }
        Box::pin(super::copy_then_remove(self, from, from_rel, to, to_rel))
    }
    fn directory_stamp_override(&self) -> Option<u64> { Some(self.stamp.load(Ordering::Relaxed)) }
    fn notify_external_change(&self) { self.stamp.fetch_add(1, Ordering::Relaxed); }
    fn fetches_whole_file_on_open(&self, folder: &FolderId) -> bool {
        !Self::is_fallback(folder) && self.listed_tree_uri(folder).is_some_and(|uri| !on_device_provider(&uri))
    }
    fn reconnect_initial_uri(&self) -> Option<String> { self.bridge.initial_tree_uri(&self.folder_name) }
    fn local_watch_roots(&self) -> Vec<PathBuf> { self.fallback.local_watch_roots() }
    fn local_path(&self, folder: &FolderId, rel_path: &str) -> Option<PathBuf> {
        Self::is_fallback(folder).then(|| self.fallback.local_path(folder, rel_path)).flatten()
    }

    fn set_added_folders(&self, folders: &[layer_ui::SavedAddedFolder]) -> Vec<(FolderId, String)> {
        let next = folders
            .iter()
            .map(|saved| AddedSafFolder {
                id: saved.id.clone(),
                label: saved.label.clone(),
                place: saved.place.clone(),
                tree_uri: saved.token.trim().to_owned(),
            })
            .collect();
        *self.added.write().unwrap() = next;
        self.index.lock().unwrap().clear();
        self.scan_cache.lock().unwrap().clear();
        self.notify_external_change();
        Vec::new()
    }

    fn is_primary_folder_token(&self, token: &str) -> bool {
        let trimmed = token.trim();
        !trimmed.is_empty() && self.saved_tree_uri.read().unwrap().as_deref() == Some(trimmed)
    }

    fn probe_access<'a>(&'a self, folder: &'a FolderId) -> GalleryFuture<'a, GalleryAccessState> {
        if Self::is_fallback(folder) { return self.fallback.probe_access(folder); }
        ready(if self.resolve_target(folder).is_ok() { GalleryAccessState::Ready } else { GalleryAccessState::Unreachable })
    }

    fn begin_list<'a>(&'a self, folder: &'a FolderId) -> GalleryFuture<'a, Result<Option<GalleryFolderKind>, GalleryBackendError>> {
        if Self::is_fallback(folder) { return ready(Ok(None)); }
        ready(self.resolve_target(folder).and_then(|(folder_name, tree_uri)| {
            let listed = self.list_bridge_entries(folder, &folder_name, tree_uri.as_deref())?;
            self.scan_cache.lock().unwrap().insert(folder.clone(), listed);
            Ok((folder == &FolderId::primary()).then(|| tree_uri.as_deref().map_or(
                GalleryFolderKind::LocalDocuments,
                |uri| self.bridge.tree_kind(uri, &folder_name),
            )))
        }))
    }

    fn end_list(&self, folder: &FolderId) {
        if !Self::is_fallback(folder) { self.scan_cache.lock().unwrap().remove(folder); }
    }

    fn list<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<Listing<StoreEntry>, GalleryBackendError>> {
        if Self::is_fallback(folder) { return self.fallback.list(folder, rel_dir); }
        ready(self.resolve_target(folder).and_then(|(folder_name, tree_uri)| {
            let scanned = self.scan_cache.lock().unwrap().get(folder).cloned();
            let listing = scanned.map_or_else(|| self.list_bridge_entries(folder, &folder_name, tree_uri.as_deref()), Ok)?;
            Ok(listing.map(|raw| {
                let flat: Vec<(&str, bool, u64, u64)> = raw.iter().map(|e| (e.rel_path.as_str(), e.directory, e.modified_ms, e.size)).collect();
                flat_entries_in_dir(&flat, rel_dir)
            }))
        }))
    }

    fn open_read<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str) -> GalleryFuture<'a, Result<StoreRead, GalleryBackendError>> {
        if Self::is_fallback(folder) { return self.fallback.open_read(folder, rel_path); }
        ready(self.open_read_target(folder, rel_path))
    }

    fn open_gallery_file<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str) -> GalleryFuture<'a, Result<OpenedGalleryFile, GalleryBackendError>> {
        if Self::is_fallback(folder) { return self.fallback.open_gallery_file(folder, rel_path); }
        ready(self.resolve_target(folder).and_then(|(folder_name, tree_uri)| {
            let entry = self.lookup_entry(folder, &folder_name, tree_uri.as_deref(), rel_path)?;
            let (bridge, uri) = (Arc::clone(&self.bridge), entry.uri.clone());
            Ok(OpenedGalleryFile {
                name: split_rel(rel_path).1.to_owned(), uri: entry.uri, local_path: None, bytes_data: None,
                open_native: Some(Arc::new(move || bridge.open_read(&uri).map_err(|e| std::io::Error::other(e.to_string())))),
                modified_ms: entry.modified_ms, bytes: entry.size,
            })
        }))
    }

    fn write_metadata<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, bytes: &'a [u8]) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
        if Self::is_fallback(folder) { self.notify_external_change(); return self.fallback.write_metadata(folder, rel_path, bytes); }
        ready(self.write_trash_metadata(folder, rel_path, bytes))
    }

    fn rename_no_replace<'a>(&'a self, folder: &'a FolderId, from_rel: &'a str, to_rel: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
        if Self::is_fallback(folder) { self.notify_external_change(); return self.fallback.rename_no_replace(folder, from_rel, to_rel); }
        ready(self.resolve_target(folder).and_then(|(folder_name, tree_uri)| {
            let mediastore_folder_rename = folder == &FolderId::primary()
                && tree_uri.is_none()
                && is_valid_mediastore_folder_name(from_rel)
                && is_valid_mediastore_folder_name(to_rel);
            if mediastore_folder_rename && !names_collide(from_rel, to_rel) {
                let existing = self.list_bridge_entries(folder, &folder_name, None)?.whole()?;
                if existing.iter().any(|e| e.directory && names_collide(&e.rel_path, to_rel)) {
                    return Err(GalleryBackendError::AlreadyExists(to_rel.to_owned()));
                }
            }
            let bridge_from = self.resolve_existing_bridge_rel(folder, &folder_name, tree_uri.as_deref(), from_rel);
            let bridge_to = to_bridge_rel(to_rel, tree_uri.as_deref());
            self.bridge.rename(&folder_name, tree_uri.as_deref(), &bridge_from, &bridge_to, true)?;
            if mediastore_folder_rename {
                self.rename_mediastore_folder(from_rel, to_rel)?;
            } else if folder == &FolderId::primary() && tree_uri.is_none() && split_rel(from_rel).0 != split_rel(to_rel).0 {
                self.record_mediastore_folder(split_rel(from_rel).0)?;
            }
            if let Some(map) = self.index.lock().unwrap().get_mut(folder) { map.clear(); }
            self.scan_cache.lock().unwrap().remove(folder);
            self.notify_external_change();
            Ok(())
        }))
    }

    fn remove<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, recursive: bool) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
        if Self::is_fallback(folder) { self.notify_external_change(); return self.fallback.remove(folder, rel_path, recursive); }
        ready(self.resolve_target(folder).and_then(|(folder_name, tree_uri)| {
            if Self::is_trash_meta(rel_path) {
                let _ = fs::remove_file(self.trash_meta_path(folder));
                if tree_uri.is_some() { let _ = self.bridge.remove(&folder_name, tree_uri.as_deref(), rel_path, false); }
                self.scan_cache.lock().unwrap().remove(folder);
                self.notify_external_change();
                return Ok(());
            }
            if rel_path == GALLERY_TRASH_DIR && recursive {
                let primary_trash = to_bridge_rel(rel_path, tree_uri.as_deref());
                self.bridge.remove(&folder_name, tree_uri.as_deref(), &primary_trash, true)?;
                if tree_uri.is_some() {
                    let _ = self.bridge.remove(&folder_name, tree_uri.as_deref(), MEDIASTORE_TRASH_DIR, true);
                }
            } else {
                if !recursive && tree_uri.is_some() {
                    let prefix = format!("{rel_path}/");
                    let listing = self.list_bridge_entries(folder, &folder_name, tree_uri.as_deref())?;
                    if !listing.has(|e| !e.directory && e.rel_path == rel_path)
                        && listing.whole()?.iter().any(|e| e.rel_path.starts_with(&prefix))
                    {
                        return Err(GalleryBackendError::Io(format!("Directory is not empty: {rel_path}")));
                    }
                }
                let bridge_rel = self.resolve_existing_bridge_rel(folder, &folder_name, tree_uri.as_deref(), rel_path);
                self.bridge.remove(&folder_name, tree_uri.as_deref(), &bridge_rel, recursive)?;
                if folder == &FolderId::primary() && tree_uri.is_none() {
                    if is_valid_mediastore_folder_name(rel_path) {
                        self.forget_mediastore_folder(rel_path)?;
                    } else {
                        self.record_mediastore_folder(split_rel(rel_path).0)?;
                    }
                }
            }
            if let Some(map) = self.index.lock().unwrap().get_mut(folder) { map.remove(rel_path); }
            self.scan_cache.lock().unwrap().remove(folder);
            self.notify_external_change();
            Ok(())
        }))
    }

    fn mkdir<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
        if Self::is_fallback(folder) { return self.fallback.mkdir(folder, rel_dir); }
        ready(self.resolve_target(folder).and_then(|(folder_name, tree_uri)| {
            let bridge_dir = to_bridge_rel(rel_dir, tree_uri.as_deref());
            self.bridge.mkdir(&folder_name, tree_uri.as_deref(), &bridge_dir)?;
            if folder == &FolderId::primary() && tree_uri.is_none() {
                let clean = rel_dir.trim().trim_matches('/');
                self.record_mediastore_folder(clean)?;
            }
            self.scan_cache.lock().unwrap().remove(folder);
            self.notify_external_change();
            Ok(())
        }))
    }

    fn reconnect_folder<'a>(&'a self, uri: &'a str, _name: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
        ready((|| {
            let trimmed = uri.trim();
            if trimmed.is_empty() || !self.bridge.has_saf_tree(trimmed) {
                return Err(GalleryBackendError::Unreachable("Folder permission is no longer available".into()));
            }
            if let Some(p) = self.saf_tree_file.parent() { fs::create_dir_all(p).map_err(|e| GalleryBackendError::Io(e.to_string()))?; }
            atomic_replace(&self.saf_tree_file, trimmed.as_bytes()).map_err(GalleryBackendError::Io)?;
            *self.saved_tree_uri.write().unwrap() = Some(trimmed.to_owned());
            for dir in self.take_mediastore_folders() {
                let _ = self.bridge.mkdir(&self.folder_name, Some(trimmed), &dir);
            }
            self.index.lock().unwrap().clear();
            self.scan_cache.lock().unwrap().clear();
            self.notify_external_change();
            Ok(())
        })())
    }

    fn stage_dir<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<Option<PathBuf>, GalleryBackendError>> {
        if Self::is_fallback(folder) {
            return self.fallback.stage_dir(folder, rel_dir);
        }
        ready(self.resolve_target(folder).and_then(|_| {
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
        ready(self.commit_temp_file(folder, rel_path, staged_path, true, fingerprint).map(|meta| (meta, false)))
    }
}

pub type AndroidGalleryBackend<B> = FolderGallery<SafStore<B>>;

impl<B: AndroidGalleryBridge + 'static> AndroidGalleryBackend<B> {
    pub fn new(bridge: Arc<B>, folder_name: String, roots: &crate::storage::StorageRoots) -> Self {
        FolderGallery::with_cache(SafStore::new(bridge, folder_name, roots), ThumbnailCache::new(roots.thumbnails()))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::gallery::{GalleryBackend, ImageThumbSource};
    use layer_ui::gallery::{GalleryEntryId, GalleryRef};
    use crate::storage::StorageRoots;
    use layer_core::PortableId;
    use layer_ui::{Expected, gallery::GALLERY_TRASH_RETENTION_MS};
    use std::sync::atomic::AtomicBool;

    pub(in crate::gallery) struct MockAndroidBridge {
        pub(in crate::gallery) mediastore_dir: PathBuf,
        pub(in crate::gallery) saf_dir: PathBuf,
        pub(in crate::gallery) saf_granted: AtomicBool,
        opens: std::sync::atomic::AtomicUsize,
        break_next_write: Mutex<Option<(usize, GalleryBackendError)>>,
        offline: AtomicBool,
        still_loading: Mutex<Option<&'static str>>,
        remarks: AtomicBool,
        while_listing: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    }

    impl MockAndroidBridge {
        pub(in crate::gallery) fn new(root: &Path) -> Self {
            let (mediastore_dir, saf_dir) = (root.join("mediastore"), root.join("saf"));
            fs::create_dir_all(&mediastore_dir).unwrap();
            fs::create_dir_all(&saf_dir).unwrap();
            Self { mediastore_dir, saf_dir, saf_granted: AtomicBool::new(false), opens: Default::default(), break_next_write: Mutex::new(None), offline: AtomicBool::new(false), still_loading: Mutex::new(None), remarks: AtomicBool::new(false), while_listing: Mutex::new(None) }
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
        fn list(&self, _: &str, tree: Option<&str>) -> Result<Listing<AndroidRawEntry>, GalleryBackendError> {
            if self.offline.load(Ordering::Acquire) { return Err(GalleryBackendError::Unreachable("offline".into())); }
            let mut entries = Vec::new();
            Self::collect(self.dir(tree), "", &mut entries);
            if let Some(happens) = self.while_listing.lock().unwrap().take() { happens(); }
            if self.remarks.load(Ordering::Acquire) { return Ok(Listing::remarked(entries)); }
            let Some(unlisted) = *self.still_loading.lock().unwrap() else { return Ok(entries.into()) };
            entries.retain(|entry| entry.rel_path != unlisted);
            Ok(Listing::unfinished(entries))
        }
        fn has_saf_tree(&self, uri: &str) -> bool { uri == "content://saf/tree" && self.saf_granted.load(Ordering::Acquire) }
        fn initial_tree_uri(&self, folder: &str) -> Option<String> { Some(format!("content://documents/primary%3ADocuments%2F{folder}")) }
        fn tree_kind(&self, uri: &str, _: &str) -> GalleryFolderKind {
            assert_eq!(uri, "content://saf/tree");
            GalleryFolderKind::Chosen { name: Some("Sketches".into()), provider: Some("Drive".into()) }
        }
        fn open_read(&self, uri: &str) -> Result<File, GalleryBackendError> {
            self.opens.fetch_add(1, Ordering::Relaxed);
            if self.offline.load(Ordering::Acquire) { return Err(GalleryBackendError::Io("offline".into())); }
            File::open(uri.strip_prefix("mock://").unwrap_or(uri)).map_err(|e| GalleryBackendError::NotFound(e.to_string()))
        }
        fn write_from_file(&self, _: &str, tree: Option<&str>, rel: &str, temp: &Path, no_replace: bool) -> Result<AndroidWriteReply, GalleryBackendError> {
            let dst = self.dir(tree).join(rel);
            if no_replace && dst.exists() { return Err(GalleryBackendError::AlreadyExists(rel.to_owned())); }
            if let Some(p) = dst.parent() { fs::create_dir_all(p).map_err(|e| GalleryBackendError::Io(e.to_string()))?; }
            if let Some((kept, error)) = self.break_next_write.lock().unwrap().take() {
                if kept > 0 { fs::write(&dst, &fs::read(temp).unwrap()[..kept]).unwrap(); }
                return Err(error);
            }
            fs::copy(temp, &dst).map_err(|e| GalleryBackendError::Io(e.to_string()))?;
            let m = fs::metadata(&dst).map_err(|e| GalleryBackendError::Io(e.to_string()))?;
            Ok(AndroidWriteReply { size: m.len(), modified_ms: 1_000, uri: format!("mock://{}", dst.display()), actual_name: None })
        }
        fn rename(&self, _: &str, tree: Option<&str>, from: &str, to: &str, no_replace: bool) -> Result<(), GalleryBackendError> {
            let (src, dst) = (self.dir(tree).join(from), self.dir(tree).join(to));
            if !src.exists() { return Err(GalleryBackendError::NotFound(from.to_owned())); }
            if no_replace && dst.exists() && !from.eq_ignore_ascii_case(to) { return Err(GalleryBackendError::AlreadyExists(to.to_owned())); }
            if let Some(p) = dst.parent() { fs::create_dir_all(p).map_err(|e| GalleryBackendError::Io(e.to_string()))?; }
            fs::rename(&src, &dst).map_err(|e| GalleryBackendError::Io(e.to_string()))
        }
        fn remove(&self, name: &str, tree: Option<&str>, rel: &str, recursive: bool) -> Result<(), GalleryBackendError> {
            let target = self.dir(tree).join(rel);
            if !target.exists() { return Ok(()); }
            if target.is_dir() {
                let holds = |entry: &AndroidRawEntry| entry.rel_path.starts_with(&format!("{rel}/"));
                if !recursive && self.list(name, tree)?.so_far().iter().any(holds) { return Err(GalleryBackendError::Io("Directory is not empty".into())); }
                fs::remove_dir_all(&target)
            } else {
                fs::remove_file(&target)
            }.map_err(|e| GalleryBackendError::Io(e.to_string()))
        }
        fn mkdir(&self, _: &str, tree: Option<&str>, rel: &str) -> Result<(), GalleryBackendError> {
            fs::create_dir_all(self.dir(tree).join(rel)).map_err(|e| GalleryBackendError::Io(e.to_string()))
        }
    }

    fn an_added_folder(name: &str) -> (PathBuf, Arc<MockAndroidBridge>, SafStore<MockAndroidBridge>, FolderId) {
        let root = std::env::temp_dir().join(format!("capy-android-{name}-{}", PortableId::random()));
        let bridge = Arc::new(MockAndroidBridge::new(&root));
        bridge.saf_granted.store(true, Ordering::Release);
        let store = SafStore::new(Arc::clone(&bridge), "Capy Canvas Test".into(), &StorageRoots::within(&root.join("app")));
        let folder = FolderId("added-1".into());
        store.set_added_folders(&[layer_ui::SavedAddedFolder::new(folder.clone(), "Sketches".into(), None, "content://saf/tree".into()).unwrap()]);
        (root, bridge, store, folder)
    }

    #[test]
    fn a_change_from_outside_makes_the_last_list_out_of_date_even_while_it_is_read() {
        let root = std::env::temp_dir().join(format!("capy-android-outside-change-{}", PortableId::random()));
        let bridge = Arc::new(MockAndroidBridge::new(&root));
        let gallery = Arc::new(AndroidGalleryBackend::new(Arc::clone(&bridge), "Capy Canvas Test".into(), &StorageRoots::within(&root.join("app"))));
        let list = || pollster::block_on(gallery.list(1_000)).unwrap().dir_stamp;
        let now = || pollster::block_on(gallery.directory_stamp());
        let listed = list();
        assert_eq!(listed, now());
        gallery.notify_external_change();
        assert_ne!(listed, now());
        assert_eq!(list(), now());

        let changed = Arc::clone(&gallery);
        *bridge.while_listing.lock().unwrap() = Some(Box::new(move || changed.notify_external_change()));
        assert_ne!(list(), now());
        assert_eq!(list(), now());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_folder_is_only_deleted_or_ungrouped_once_all_of_it_is_listed() {
        type Remove = fn(&FolderGallery<SafStore<MockAndroidBridge>>, &FolderId) -> Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>;
        let delete: Remove = |gallery, folder| {
            let listed = pollster::block_on(gallery.list(1_000)).unwrap();
            let drawings: Vec<_> = listed.entries.into_iter().map(|entry| entry.drawing).filter(|d| d.deleted_ms.is_none()).map(|d| d.id).collect();
            pollster::block_on(gallery.delete_folders(&[(folder.clone(), "Studies".into())], &drawings, 1_000))
        };
        let ungroup: Remove = |gallery, folder| pollster::block_on(gallery.ungroup_folder(folder, "Studies"));
        for (name, remove, moved_to) in [("delete", delete, ".recently-deleted"), ("ungroup", ungroup, "")] {
            let (root, bridge, store, folder) = an_added_folder(name);
            let gallery = FolderGallery::with_memory_cache(store);
            let studies = bridge.saf_dir.join("Studies");
            fs::create_dir_all(&studies).unwrap();
            fs::write(studies.join("Harbour.capy"), b"listed").unwrap();
            fs::write(studies.join("Sea.capy"), b"not listed yet").unwrap();

            *bridge.still_loading.lock().unwrap() = Some("Studies/Sea.capy");
            let refused = remove(&gallery, &folder);
            assert_eq!(fs::read(studies.join("Sea.capy")).ok().as_deref(), Some(&b"not listed yet"[..]), "{name}: the drawing that wasn't listed is still there");
            assert!(studies.join("Harbour.capy").exists(), "{name}: nothing moves before the whole folder is listed");
            assert!(matches!(refused, Err(GalleryBackendError::Unreachable(_))), "{name}: {refused:?}");

            *bridge.still_loading.lock().unwrap() = None;
            assert_eq!(remove(&gallery, &folder).unwrap().len(), 2, "{name}");
            assert!(!studies.exists(), "{name}");
            for (file, bytes) in [("Harbour.capy", &b"listed"[..]), ("Sea.capy", b"not listed yet")] {
                assert_eq!(fs::read(bridge.saf_dir.join(moved_to).join(file)).unwrap(), bytes, "{name}");
            }
            let _ = fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn a_folder_keeps_its_name_until_all_of_it_is_listed() {
        let (root, bridge, store, folder) = an_added_folder("rename");
        let gallery = FolderGallery::with_memory_cache(store);
        fs::create_dir_all(bridge.saf_dir.join("Studies")).unwrap();
        fs::write(bridge.saf_dir.join("Studies/Sea.capy"), b"not listed yet").unwrap();
        let rename = || pollster::block_on(gallery.rename_stack(Some(&folder), "Studies", "Seaside"));
        *bridge.still_loading.lock().unwrap() = Some("Studies/Sea.capy");
        assert!(matches!(rename(), Err(GalleryBackendError::Unreachable(_))));
        assert!(bridge.saf_dir.join("Studies/Sea.capy").exists());
        *bridge.still_loading.lock().unwrap() = None;
        let moved: Vec<_> = rename().unwrap().into_iter().map(|(from, to)| (from.entry.0, to.entry.0)).collect();
        assert_eq!(moved, [("Studies/Sea.capy".to_owned(), "Seaside/Sea.capy".to_owned())]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_folder_with_a_remark_works_like_any_other_but_is_never_deleted_ungrouped_or_renamed() {
        let (root, bridge, store, folder) = an_added_folder("remark");
        let gallery = FolderGallery::with_memory_cache(store);
        fs::create_dir_all(bridge.saf_dir.join("Studies")).unwrap();
        for file in ["Studies/Harbour.capy", "Sea.capy", "Page.capy"] { fs::write(bridge.saf_dir.join(file), b"drawing").unwrap(); }
        bridge.remarks.store(true, Ordering::Release);
        let drawing = |rel: &str| GalleryRef { folder: folder.clone(), entry: GalleryEntryId::new(rel).unwrap() };
        let trash = |file: &str| bridge.saf_dir.join(GALLERY_TRASH_DIR).join(file).exists();

        let trashed = pollster::block_on(gallery.move_to_trash(&[drawing("Sea.capy"), drawing("Page.capy")], 1_000)).unwrap();
        assert!(trash("Sea.capy") && trash("Page.capy"));
        pollster::block_on(gallery.delete_permanently(&[trashed[0].1.clone()])).unwrap();
        assert!(!trash("Sea.capy") && trash("Page.capy"));
        pollster::block_on(gallery.empty_trash()).unwrap();
        assert!(!trash("Page.capy"));

        for refused in [
            pollster::block_on(gallery.delete_folders(&[(folder.clone(), "Studies".into())], &[drawing("Studies/Harbour.capy")], 1_000)),
            pollster::block_on(gallery.ungroup_folder(&folder, "Studies")),
            pollster::block_on(gallery.rename_stack(Some(&folder), "Studies", "Seaside")),
        ] {
            assert!(matches!(refused, Err(GalleryBackendError::Unreachable(_))), "{refused:?}");
            assert!(bridge.saf_dir.join("Studies/Harbour.capy").exists());
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn recently_deleted_keeps_its_dates_while_its_list_is_not_there_yet() {
        let (root, bridge, store, folder) = an_added_folder("trash-dates");
        let gallery = FolderGallery::with_memory_cache(store);
        fs::create_dir_all(bridge.saf_dir.join("Studies")).unwrap();
        for file in ["Studies/Harbour.capy", "Sea.capy"] { fs::write(bridge.saf_dir.join(file), b"drawing").unwrap(); }
        let drawing = |rel: &str| GalleryRef { folder: folder.clone(), entry: GalleryEntryId::new(rel).unwrap() };
        pollster::block_on(gallery.move_to_trash(&[drawing("Studies/Harbour.capy")], 1_000)).unwrap();
        for meta in fs::read_dir(root.join("app")).into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("gallery-trash-meta")) {
            fs::remove_file(meta.path()).unwrap();
        }
        gallery.store().index.lock().unwrap().clear();

        *bridge.still_loading.lock().unwrap() = Some(".recently-deleted/.meta.json");
        assert!(pollster::block_on(gallery.move_to_trash(&[drawing("Sea.capy")], 2_000)).is_err());
        *bridge.still_loading.lock().unwrap() = None;
        let listed = pollster::block_on(gallery.list(3_000)).unwrap();
        let deleted: Vec<_> = listed.entries.iter().filter_map(|e| Some((e.drawing.id.entry.0.as_str(), e.drawing.deleted_ms?, e.drawing.original_stack.as_deref()))).collect();
        assert_eq!(deleted, [(".recently-deleted/Harbour.capy", 1_000, Some("Studies"))]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_drawing_missing_from_an_incomplete_listing_is_not_gone() {
        let (root, bridge, store, folder) = an_added_folder("incomplete");
        let save = || {
            let staged = store.stage_temp(&mut |out| out.write_all(b"the next version").map_err(|e| e.to_string()));
            let known = Expected::Known(vec![DestinationFingerprint::read(&b"as it was"[..]).unwrap()]);
            pollster::block_on(super::super::save_staged(&store, &folder, "Harbour.capy", &known, "Tablet", staged))
        };
        for (still_loading, remarks) in [(true, false), (false, true), (false, false)] {
            *bridge.still_loading.lock().unwrap() = still_loading.then_some("");
            bridge.remarks.store(remarks, Ordering::Release);
            let (saved, read) = (save().unwrap_err(), pollster::block_on(store.open_read(&folder, "Harbour.capy")).err().unwrap());
            let whole = !still_loading && !remarks;
            for error in [saved, read] {
                assert_eq!((matches!(error, GalleryBackendError::Unreachable(_)), matches!(error, GalleryBackendError::NotFound(_))), (!whole, whole), "{error}");
            }
            assert_eq!(fs::read_dir(&bridge.saf_dir).unwrap().count(), 0);
        }
        *bridge.still_loading.lock().unwrap() = Some("");
        fs::write(bridge.saf_dir.join("Harbour.capy"), b"as it was").unwrap();
        save().unwrap();
        assert_eq!(fs::read(bridge.saf_dir.join("Harbour.capy")).unwrap(), b"the next version", "a listed drawing is saved while the rest still loads");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_offline_folder_keeps_its_trash_list() {
        let (root, bridge, store, folder) = an_added_folder("offline-trash");
        let list = join_rel(GALLERY_TRASH_DIR, GALLERY_TRASH_META_FILE);
        let read = || pollster::block_on(store.open_read(&folder, &list)).map(|read| read.read_bounded(1_000).unwrap());
        fs::create_dir_all(bridge.saf_dir.join(GALLERY_TRASH_DIR)).unwrap();
        pollster::block_on(store.write_metadata(&folder, &list, b"this device's list")).unwrap();
        fs::write(bridge.saf_dir.join(&list), b"another device's list").unwrap();
        assert_eq!(read().unwrap(), b"another device's list");

        bridge.offline.store(true, Ordering::Release);
        assert!(read().is_err(), "an offline folder's list is unknown");
        store.index.lock().unwrap().clear();
        assert!(matches!(read(), Err(GalleryBackendError::Unreachable(_))));

        bridge.offline.store(false, Ordering::Release);
        fs::remove_file(bridge.saf_dir.join(&list)).unwrap();
        store.index.lock().unwrap().clear();
        assert_eq!(read().unwrap(), b"this device's list");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_replacement_that_breaks_off_is_unconfirmed_and_the_next_save_repairs_the_same_file() {
        let root = std::env::temp_dir().join(format!("capy-android-broken-write-{}", PortableId::random()));
        let bridge = Arc::new(MockAndroidBridge::new(&root));
        let store = SafStore::new(Arc::clone(&bridge), "Capy Canvas Test".into(), &StorageRoots::within(&root.join("app")));
        let (file, folder) = (bridge.mediastore_dir.join("Harbour.capy"), FolderId::primary());
        let print = |bytes: &[u8]| DestinationFingerprint::read(bytes).unwrap();
        let save = |known: &[DestinationFingerprint], bytes: &'static [u8]| {
            let staged = store.stage_temp(&mut |out| out.write_all(bytes).map_err(|e| e.to_string()));
            pollster::block_on(super::super::save_staged(&store, &folder, "Harbour.capy", &Expected::Known(known.to_vec()), "Tablet", staged))
        };
        let full = GalleryBackendError::DiskFull { name: "Harbour.capy".into(), detail: "No space left".into() };

        fs::write(&file, b"the first version").unwrap();
        *bridge.break_next_write.lock().unwrap() = Some((7, full.clone()));
        let broken = save(&[print(b"the first version")], b"the second version").unwrap_err();
        assert_eq!(broken, GalleryBackendError::Unverified { written: vec![print(b"the second version"), print(b"the sec")], cause: Box::new(full.clone()) });
        assert_eq!((broken.access_state(), broken.to_string()), (full.access_state(), full.to_string()));
        let GalleryBackendError::Unverified { written, .. } = broken else { unreachable!() };
        assert_eq!(save(&written, b"the third version").unwrap().0, "Harbour.capy");
        assert_eq!(fs::read(&file).unwrap(), b"the third version");
        assert_eq!(fs::read_dir(&bridge.mediastore_dir).unwrap().count(), 1);

        for (error, reported) in [(full.clone(), full), (GalleryBackendError::NotFound("offline".into()), GalleryBackendError::Unreachable("offline".into()))] {
            *bridge.break_next_write.lock().unwrap() = Some((0, error));
            assert_eq!(save(&[print(b"the third version")], b"the fourth version").unwrap_err(), reported, "the file still holds its last saved bytes");
        }
        let _ = fs::remove_dir_all(&root);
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
    fn primary_folder_is_local_documents_whatever_the_shared_folder_is_named() {
        let root = std::env::temp_dir().join(format!("capy-android-primary-kind-{}", PortableId::random()));
        fs::create_dir_all(&root).unwrap();
        let roots = StorageRoots::within(&root.join("app"));
        let bridge = Arc::new(MockAndroidBridge::new(&root));
        let store = SafStore::new(bridge, "Capy Canvas Test".into(), &roots);
        let primary = store.folders().into_iter().find(|folder| folder.id == FolderId::primary()).unwrap();
        assert_eq!(primary.kind, GalleryFolderKind::LocalDocuments);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn only_on_device_document_providers_are_read_for_thumbnails() {
        assert!(on_device_provider("content://com.android.externalstorage.documents/tree/primary%3ADocuments"));
        assert!(on_device_provider("content://com.android.providers.downloads.documents/tree/downloads"));
        assert!(!on_device_provider("content://org.nextcloud.documents/tree/12"));
        assert!(!on_device_provider("content://com.android.externalstorage.documents.evil/tree/x"));
        assert!(!on_device_provider("not a uri"));

        let root = std::env::temp_dir().join(format!("capy-android-remote-thumbs-{}", PortableId::random()));
        let roots = StorageRoots::within(&root.join("app"));
        let bridge = Arc::new(MockAndroidBridge::new(&root));
        for dir in [&bridge.mediastore_dir, &bridge.saf_dir] {
            fs::write(dir.join("Sketch.capy"), b"not yet read").unwrap();
            fs::write(dir.join("Leaf.png"), b"\x89PNG").unwrap();
        }
        let backend = AndroidGalleryBackend::new(Arc::clone(&bridge), "Capy Canvas Test".into(), &roots);
        let thumbnails = |backend: &AndroidGalleryBackend<MockAndroidBridge>| {
            let listing = pollster::block_on(backend.list(1_000)).unwrap();
            let drawing = &listing.entries.iter().find(|e| e.drawing.id.folder == FolderId::primary()).unwrap().drawing;
            let image = listing.importables.iter().find(|f| f.id.folder == FolderId::primary()).unwrap();
            let _ = pollster::block_on(backend.read_thumbnail(&drawing.id, drawing.modified_ms, drawing.bytes, crate::gallery::ThumbRead::WANTED));
            let source = pollster::block_on(backend.read_image_source(&image.id, image.modified_ms, image.bytes)).unwrap();
            (bridge.opens.swap(0, Ordering::Relaxed), matches!(source, ImageThumbSource::Encoded(_)))
        };
        assert_eq!(thumbnails(&backend), (2, true));

        bridge.saf_granted.store(true, Ordering::Release);
        pollster::block_on(backend.reconnect_folder("content://saf/tree", "Capy Canvas Test")).unwrap();
        bridge.opens.store(0, Ordering::Relaxed);
        assert_eq!(thumbnails(&backend), (0, false));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn saf_and_mediastore_listings_report_importable_files_and_hide_others() {
        let root = std::env::temp_dir().join(format!("capy-android-importables-{}", PortableId::random()));
        fs::create_dir_all(&root).unwrap();
        let roots = StorageRoots::within(&root.join("app"));
        let bridge = Arc::new(MockAndroidBridge::new(&root));
        for dir in [&bridge.mediastore_dir, &bridge.saf_dir] {
            fs::create_dir_all(dir.join("Studies")).unwrap();
            fs::write(dir.join("Harbour.psd"), b"8BPS").unwrap();
            fs::write(dir.join("Camera.jfif"), b"not a jpeg").unwrap();
            fs::write(dir.join("Studies/Leaf.png"), b"\x89PNG").unwrap();
            fs::write(dir.join("Disguised.abr"), b"\x89PNG\r\n\x1a\n").unwrap();
            fs::write(dir.join("notes.txt"), b"words").unwrap();
            fs::write(dir.join(".tmp-1-2.png"), b"staged").unwrap();
        }
        let backend = AndroidGalleryBackend::new(Arc::clone(&bridge), "Capy Canvas Test".into(), &roots);
        let listed = |backend: &AndroidGalleryBackend<MockAndroidBridge>| {
            let listing = pollster::block_on(backend.list(1_000)).unwrap();
            let mut names: Vec<(String, Option<String>)> = listing.importables.iter()
                .filter(|file| file.id.folder == FolderId::primary())
                .map(|file| (file.id.entry.0.clone(), file.stack.clone()))
                .collect();
            names.sort();
            names
        };
        let expected = vec![
            ("Camera.jfif".to_owned(), None),
            ("Harbour.psd".to_owned(), None),
            ("Studies/Leaf.png".to_owned(), Some("Studies".to_owned())),
        ];
        bridge.opens.store(0, Ordering::Relaxed);
        assert_eq!(listed(&backend), expected);
        assert_eq!(bridge.opens.load(Ordering::Relaxed), 0, "cold MediaStore listing opens nothing");
        assert_eq!(listed(&backend), expected);
        assert_eq!(bridge.opens.load(Ordering::Relaxed), 0, "warm MediaStore listing opens nothing");

        bridge.saf_granted.store(true, Ordering::Release);
        pollster::block_on(backend.reconnect_folder("content://saf/tree", "Capy Canvas Test")).unwrap();
        bridge.opens.store(0, Ordering::Relaxed);
        assert_eq!(listed(&backend), expected);
        assert_eq!(bridge.opens.load(Ordering::Relaxed), 0, "cold SAF listing opens nothing");
        assert_eq!(listed(&backend), expected);
        assert_eq!(bridge.opens.load(Ordering::Relaxed), 0, "warm SAF listing opens nothing");
        let harbour = layer_ui::gallery::GalleryRef { folder: FolderId::primary(), entry: layer_ui::gallery::GalleryEntryId::new("Harbour.psd").unwrap() };
        let opened = pollster::block_on(backend.open_file(&harbour)).unwrap();
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut (opened.open_native.expect("SAF importable opens natively"))().unwrap(), &mut bytes).unwrap();
        assert_eq!(bytes, b"8BPS");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn saf_store_smoke_mediastore_reconnect_saf_persistence_and_fallback_move() {
        let root = std::env::temp_dir().join(format!("capy-android-smoke-{}", PortableId::random()));
        fs::create_dir_all(&root).unwrap();
        let roots = StorageRoots::within(&root.join("app"));
        let bridge = Arc::new(MockAndroidBridge::new(&root));
        fs::write(bridge.saf_dir.join("PriorInstall.capy"), b"prior-bytes").unwrap();

        let backend = AndroidGalleryBackend::new(Arc::clone(&bridge), "Capy Canvas Test".into(), &roots);
        assert_eq!(pollster::block_on(backend.list(1_000)).unwrap().folders[0].access, GalleryAccessState::Ready, "a fresh install lists its empty primary folder as ready, with no banner");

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
        pollster::block_on(backend.write_package(&created, &layer_ui::Expected::New, "Tablet", Box::new(move |w| w.write_all(&pkg_copy).map_err(|e| e.to_string())))).unwrap();
        assert_eq!(pollster::block_on(backend.list(2_000)).unwrap().folders[0].access, GalleryAccessState::Ready);

        let duplicated = pollster::block_on(backend.duplicate_drawing(&created, &FolderId::primary())).unwrap();
        let orig_summary = pollster::block_on(backend.read_summary(&created)).unwrap();
        let dup_summary = pollster::block_on(backend.read_summary(&duplicated)).unwrap();
        assert_eq!(dup_summary.canvas_size, Some([160, 120]));
        assert_ne!(dup_summary.document_id, orig_summary.document_id);
        assert_ne!(fs::read(bridge.mediastore_dir.join(&duplicated.entry.0)).unwrap(), pkg_bytes);

        let fb_id = pollster::block_on(backend.create_unique_entry(&FolderId::fallback(), None, "Offline")).unwrap();
        pollster::block_on(backend.write_package(&fb_id, &layer_ui::Expected::New, "Tablet", Box::new(|w| w.write_all(b"fb").map_err(|e| e.to_string())))).unwrap();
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
        let listing = pollster::block_on(reloaded.list(21_000)).unwrap();
        assert!(listing.entries.iter().any(|e| e.drawing.name == "PriorInstall"));
        assert_eq!(listing.folders[0].kind, GalleryFolderKind::Chosen { name: Some("Sketches".into()), provider: Some("Drive".into()) });

        bridge.saf_granted.store(false, Ordering::Release);
        let listing = pollster::block_on(reloaded.list(22_000)).unwrap();
        assert!(listing.entries.iter().all(|e| e.drawing.name != "PriorInstall"));
        assert_eq!(listing.folders[0].kind, GalleryFolderKind::LocalDocuments);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn saf_delete_empty_folder_removes_an_empty_folder_and_refuses_one_that_holds_a_file() {
        let root = std::env::temp_dir().join(format!("capy-android-delete-folder-{}", PortableId::random()));
        let roots = StorageRoots::within(&root.join("app"));
        let bridge = Arc::new(MockAndroidBridge::new(&root));
        bridge.saf_granted.store(true, Ordering::Release);
        let backend = AndroidGalleryBackend::new(Arc::clone(&bridge), "Capy Canvas Test".into(), &roots);
        pollster::block_on(backend.reconnect_folder("content://saf/tree", "Capy")).unwrap();
        pollster::block_on(backend.create_folder(&FolderId::primary(), None, "Empty")).unwrap();
        pollster::block_on(backend.create_folder(&FolderId::primary(), None, "Holds")).unwrap();
        fs::write(bridge.saf_dir.join("Holds").join("notes.txt"), b"keep").unwrap();

        pollster::block_on(backend.delete_empty_folder(&FolderId::primary(), "Empty")).unwrap();
        assert!(!bridge.saf_dir.join("Empty").exists());
        assert!(pollster::block_on(backend.delete_empty_folder(&FolderId::primary(), "Holds")).is_err());
        assert_eq!(fs::read(bridge.saf_dir.join("Holds").join("notes.txt")).unwrap(), b"keep");
        let listed = pollster::block_on(backend.list(1_000)).unwrap();
        assert_eq!(listed.subfolders, vec![(FolderId::primary(), "Holds".to_owned())]);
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
            &layer_ui::Expected::New,
            "Tablet",
            Box::new(|w| w.write_all(b"v1-original").map_err(|e| e.to_string())),
        )).unwrap();

        let raced_path = bridge.mediastore_dir.join(&id.entry.0);
        let injected = Arc::new(AtomicBool::new(false));
        let injected_flag = Arc::clone(&injected);
        let result = pollster::block_on(backend.write_package(
            &id,
            &layer_ui::Expected::Known(vec![saved.fingerprint.clone()]),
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

    #[test]
    fn saf_store_added_folder_lists_writes_creates_folder_and_marks_revoked_tree_unreachable() {
        let root = std::env::temp_dir().join(format!("capy-android-added-{}", PortableId::random()));
        fs::create_dir_all(&root).unwrap();
        let roots = StorageRoots::within(&root.join("app"));
        let bridge = Arc::new(MockAndroidBridge::new(&root));
        bridge.saf_granted.store(true, Ordering::Release);
        let backend = AndroidGalleryBackend::new(Arc::clone(&bridge), "Capy Canvas Test".into(), &roots);

        let added_id = FolderId("added-sd".into());
        backend.set_added_folders(&[layer_ui::SavedAddedFolder {
            id: added_id.clone(),
            label: "Sketchbook".into(),
            place: Some("SD card".into()),
            token: "content://saf/tree".into(),
        }]);

        let folder_name = pollster::block_on(backend.create_folder(&added_id, None, "Portraits")).unwrap();
        assert_eq!(folder_name, "Portraits");
        let entry = pollster::block_on(backend.create_unique_entry(&added_id, Some("Portraits"), "Head")).unwrap();
        pollster::block_on(backend.write_package(
            &entry,
            &layer_ui::Expected::New,
            "Tablet",
            Box::new(|w| w.write_all(b"saf-added-bytes").map_err(|e| e.to_string())),
        )).unwrap();

        let listed = pollster::block_on(backend.list(1_000)).unwrap();
        assert!(listed.folders.iter().any(|f| f.id == added_id && f.access == GalleryAccessState::Ready));
        assert!(listed.subfolders.contains(&(added_id.clone(), "Portraits".into())));
        assert!(listed.entries.iter().any(|e| e.drawing.id == entry));

        bridge.saf_granted.store(false, Ordering::Release);
        let revoked = pollster::block_on(backend.list(2_000)).unwrap();
        assert!(revoked.folders.iter().any(|f| f.id == added_id && f.access == GalleryAccessState::Unreachable));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn saf_added_folder_never_recursively_deletes_user_subfolders_when_pruning_stack() {
        struct RecursiveDeleteBridge {
            root: PathBuf,
        }
        impl AndroidGalleryBridge for RecursiveDeleteBridge {
            fn list(&self, _: &str, tree: Option<&str>) -> Result<Listing<AndroidRawEntry>, GalleryBackendError> {
                if tree != Some("content://saf/comics") {
                    return Ok(Vec::new().into());
                }
                let mut out = Vec::new();
                for child in fs::read_dir(&self.root).into_iter().flatten().flatten() {
                    let name = child.file_name().to_string_lossy().into_owned();
                    let path = child.path();
                    if path.is_dir() {
                        out.push(AndroidRawEntry { rel_path: name.clone(), directory: true, size: 0, modified_ms: 0, uri: format!("mock://{}", path.display()) });
                        for grand in fs::read_dir(&path).into_iter().flatten().flatten() {
                            let gname = grand.file_name().to_string_lossy().into_owned();
                            let gpath = grand.path();
                            let rel = format!("{name}/{gname}");
                            if gpath.is_dir() {
                                out.push(AndroidRawEntry { rel_path: rel, directory: true, size: 0, modified_ms: 0, uri: format!("mock://{}", gpath.display()) });
                            } else if let Ok(meta) = grand.metadata() {
                                out.push(AndroidRawEntry { rel_path: rel, directory: false, size: meta.len(), modified_ms: 1_000, uri: format!("mock://{}", gpath.display()) });
                            }
                        }
                    } else if let Ok(meta) = child.metadata() {
                        out.push(AndroidRawEntry { rel_path: name, directory: false, size: meta.len(), modified_ms: 1_000, uri: format!("mock://{}", path.display()) });
                    }
                }
                Ok(out.into())
            }
            fn has_saf_tree(&self, uri: &str) -> bool { uri == "content://saf/comics" }
            fn initial_tree_uri(&self, _: &str) -> Option<String> { None }
            fn open_read(&self, uri: &str) -> Result<File, GalleryBackendError> {
                File::open(uri.strip_prefix("mock://").unwrap_or(uri))
                    .map_err(|e| GalleryBackendError::NotFound(e.to_string()))
            }
            fn write_from_file(&self, _: &str, _: Option<&str>, rel: &str, temp: &Path, no_replace: bool) -> Result<AndroidWriteReply, GalleryBackendError> {
                let dst = self.root.join(rel);
                if no_replace && dst.exists() { return Err(GalleryBackendError::AlreadyExists(rel.to_owned())); }
                if let Some(p) = dst.parent() { fs::create_dir_all(p).unwrap(); }
                fs::copy(temp, &dst).unwrap();
                let m = fs::metadata(&dst).unwrap();
                Ok(AndroidWriteReply { size: m.len(), modified_ms: 2_000, uri: format!("mock://{}", dst.display()), actual_name: None })
            }
            fn rename(&self, _: &str, _: Option<&str>, from: &str, to: &str, no_replace: bool) -> Result<(), GalleryBackendError> {
                let (src, dst) = (self.root.join(from), self.root.join(to));
                if !src.exists() { return Err(GalleryBackendError::NotFound(from.to_owned())); }
                if no_replace && dst.exists() { return Err(GalleryBackendError::AlreadyExists(to.to_owned())); }
                if let Some(p) = dst.parent() { fs::create_dir_all(p).unwrap(); }
                fs::rename(&src, &dst).map_err(|e| GalleryBackendError::Io(e.to_string()))
            }
            fn remove(&self, _: &str, _: Option<&str>, rel: &str, _recursive: bool) -> Result<(), GalleryBackendError> {
                let target = self.root.join(rel);
                if !target.exists() { return Ok(()); }
                if target.is_dir() { fs::remove_dir_all(&target) } else { fs::remove_file(&target) }
                    .map_err(|e| GalleryBackendError::Io(e.to_string()))
            }
            fn mkdir(&self, _: &str, _: Option<&str>, rel: &str) -> Result<(), GalleryBackendError> {
                fs::create_dir_all(self.root.join(rel)).map_err(|e| GalleryBackendError::Io(e.to_string()))
            }
        }

        let root = std::env::temp_dir().join(format!("capy-android-saf-nodelete-{}", PortableId::random()));
        let comics = root.join("comics");
        let refs_dir = comics.join("Chapter 1").join("refs");
        fs::create_dir_all(&refs_dir).unwrap();
        let ref_jpg = refs_dir.join("ref.jpg");
        fs::write(&ref_jpg, b"precious-user-reference-image").unwrap();
        let roots = StorageRoots::within(&root.join("app"));
        let bridge = Arc::new(RecursiveDeleteBridge { root: comics.clone() });
        let backend = AndroidGalleryBackend::new(bridge, "Capy Canvas Test".into(), &roots);
        let added = FolderId("added-comics".into());
        backend.set_added_folders(&[layer_ui::SavedAddedFolder {
            id: added.clone(),
            label: "Comics".into(),
            place: None,
            token: "content://saf/comics".into(),
        }]);

        let page = pollster::block_on(backend.create_unique_entry(&added, Some("Chapter 1"), "Page")).unwrap();
        pollster::block_on(backend.write_package(
            &page,
            &layer_ui::Expected::New,
            "Tablet",
            Box::new(|w| w.write_all(b"page-bytes").map_err(|e| e.to_string())),
        )).unwrap();

        let err = pollster::block_on(backend.store().remove(&added, "Chapter 1", false)).unwrap_err();
        assert!(matches!(err, GalleryBackendError::Io(_)));
        assert_eq!(fs::read(&ref_jpg).unwrap(), b"precious-user-reference-image");

        let moved = pollster::block_on(backend.unstack(std::slice::from_ref(&page))).unwrap();
        assert_eq!(moved[0].1.entry.0, "Page.capy");
        assert_eq!(fs::read(&ref_jpg).unwrap(), b"precious-user-reference-image");

        let restacked = pollster::block_on(backend.move_to_stack(&[moved[0].1.clone()], "Chapter 1")).unwrap();
        let _ = pollster::block_on(backend.move_to_trash(&[restacked[0].1.clone()], 5_000)).unwrap();
        assert_eq!(fs::read(&ref_jpg).unwrap(), b"precious-user-reference-image");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn saf_store_reads_back_provider_collision_suffix_and_checked_write_does_not_deadlock_on_backups() {
        struct SuffixBridge {
            dir: PathBuf,
            provider_suffix: Option<String>,
        }
        impl AndroidGalleryBridge for SuffixBridge {
            fn list(&self, _: &str, _: Option<&str>) -> Result<Listing<AndroidRawEntry>, GalleryBackendError> {
                let mut out = Vec::new();
                MockAndroidBridge::collect(&self.dir, "", &mut out);
                Ok(out.into())
            }
            fn has_saf_tree(&self, uri: &str) -> bool { uri == "content://saf/tree" }
            fn initial_tree_uri(&self, _: &str) -> Option<String> { None }
            fn open_read(&self, uri: &str) -> Result<File, GalleryBackendError> {
                File::open(uri.strip_prefix("mock://").unwrap_or(uri))
                    .map_err(|e| GalleryBackendError::NotFound(e.to_string()))
            }
            fn write_from_file(
                &self,
                _: &str,
                _: Option<&str>,
                rel_path: &str,
                temp_path: &Path,
                _: bool,
            ) -> Result<AndroidWriteReply, GalleryBackendError> {
                let (parent, leaf) = split_rel(rel_path);
                let actual_leaf = self.provider_suffix.as_deref().unwrap_or(leaf);
                let actual_rel = join_rel(parent, actual_leaf);
                let dst = self.dir.join(&actual_rel);
                if let Some(p) = dst.parent() { fs::create_dir_all(p).unwrap(); }
                fs::copy(temp_path, &dst).unwrap();
                let size = fs::metadata(&dst).unwrap().len();
                Ok(AndroidWriteReply {
                    size,
                    modified_ms: 5_000,
                    uri: format!("mock://{}", dst.display()),
                    actual_name: Some(actual_leaf.to_owned()),
                })
            }
            fn rename(&self, _: &str, _: Option<&str>, from: &str, to: &str, no_replace: bool) -> Result<(), GalleryBackendError> {
                let (src, dst) = (self.dir.join(from), self.dir.join(to));
                if !src.exists() { return Err(GalleryBackendError::NotFound(from.to_owned())); }
                if no_replace && dst.exists() { return Err(GalleryBackendError::AlreadyExists(to.to_owned())); }
                if let Some(p) = dst.parent() { fs::create_dir_all(p).unwrap(); }
                fs::rename(&src, &dst).map_err(|e| GalleryBackendError::Io(e.to_string()))
            }
            fn remove(&self, _: &str, _: Option<&str>, rel: &str, recursive: bool) -> Result<(), GalleryBackendError> {
                let target = self.dir.join(rel);
                if !target.exists() { return Ok(()); }
                if target.is_dir() {
                    if recursive { fs::remove_dir_all(&target) } else { fs::remove_dir(&target) }
                } else {
                    fs::remove_file(&target)
                }.map_err(|e| GalleryBackendError::Io(e.to_string()))
            }
            fn mkdir(&self, _: &str, _: Option<&str>, rel: &str) -> Result<(), GalleryBackendError> {
                fs::create_dir_all(self.dir.join(rel)).map_err(|e| GalleryBackendError::Io(e.to_string()))
            }
        }

        let root = std::env::temp_dir().join(format!("capy-android-suffix-recover-{}", PortableId::random()));
        let saf_dir = root.join("saf");
        fs::create_dir_all(&saf_dir).unwrap();
        let roots = StorageRoots::within(&root.join("app"));

        let suffix_bridge = Arc::new(SuffixBridge {
            dir: saf_dir.clone(),
            provider_suffix: Some("Sketch (1).capy".into()),
        });
        let suffix_backend = AndroidGalleryBackend::new(Arc::clone(&suffix_bridge), "Capy Canvas Test".into(), &roots);
        pollster::block_on(suffix_backend.reconnect_folder("content://saf/tree", "Capy")).unwrap();
        let req_target = pollster::block_on(suffix_backend.create_unique_entry(&FolderId::primary(), Some("Studies"), "Sketch")).unwrap();
        let saved = pollster::block_on(suffix_backend.write_package(
            &req_target,
            &layer_ui::Expected::New,
            "Tablet",
            Box::new(|w| w.write_all(b"real-suffixed-bytes").map_err(|e| e.to_string())),
        )).unwrap();
        assert_eq!(saved.id.entry.0, "Studies/Sketch (1).capy");
        assert_eq!(saved.name, "Sketch (1)");
        let opened = pollster::block_on(suffix_backend.open_file(&saved.id)).unwrap();
        assert_eq!(opened.name, "Sketch (1).capy");
        let mut read_back = Vec::new();
        std::io::Read::read_to_end(&mut (opened.open_native.unwrap())().unwrap(), &mut read_back).unwrap();
        assert_eq!(read_back, b"real-suffixed-bytes");

        fs::write(saf_dir.join(".tmp-bak-Harbour.capy"), b"backup-visible-to-mock").unwrap();
        fs::write(saf_dir.join(".tmp-999-1.capy"), b"staged-replacement").unwrap();
        let checked_update = pollster::block_on(suffix_backend.write_package(
            &saved.id,
            &layer_ui::Expected::Known(vec![saved.fingerprint.clone()]),
            "Tablet",
            Box::new(|w| w.write_all(b"updated-suffixed-bytes").map_err(|e| e.to_string())),
        )).unwrap();
        assert_eq!(checked_update.id, saved.id);
        let listed = pollster::block_on(suffix_backend.list(6_000)).unwrap();
        assert!(listed.entries.iter().all(|e| !e.drawing.id.entry.0.contains(".tmp-")));
        assert_eq!(fs::read(saf_dir.join("Studies/Sketch (1).capy")).unwrap(), b"updated-suffixed-bytes");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn mediastore_delete_routes_through_trash_and_restores_without_exposing_sanitized_folder() {
        struct MediaStoreSanitizingBridge {
            dir: PathBuf,
            saf_granted: AtomicBool,
        }
        impl MediaStoreSanitizingBridge {
            fn sanitize_mediastore_rel(rel: &str) -> String {
                let mut parts = rel.splitn(2, '/');
                let first = parts.next().unwrap_or("");
                match parts.next() {
                    Some(rest) if first.starts_with('.') => format!("_{first}/{rest}"),
                    None if first.starts_with('.') => format!("_{first}"),
                    _ => rel.to_owned(),
                }
            }
        }
        impl AndroidGalleryBridge for MediaStoreSanitizingBridge {
            fn list(&self, _: &str, _: Option<&str>) -> Result<Listing<AndroidRawEntry>, GalleryBackendError> {
                let mut out = Vec::new();
                MockAndroidBridge::collect(&self.dir, "", &mut out);
                Ok(out.into())
            }
            fn has_saf_tree(&self, uri: &str) -> bool { uri == "content://saf/tree" && self.saf_granted.load(Ordering::Acquire) }
            fn initial_tree_uri(&self, _: &str) -> Option<String> { None }
            fn open_read(&self, uri: &str) -> Result<File, GalleryBackendError> {
                File::open(uri.strip_prefix("mock://").unwrap_or(uri))
                    .map_err(|e| GalleryBackendError::NotFound(e.to_string()))
            }
            fn write_from_file(&self, _: &str, tree: Option<&str>, rel: &str, temp: &Path, no_replace: bool) -> Result<AndroidWriteReply, GalleryBackendError> {
                let stored = if tree.is_none() { Self::sanitize_mediastore_rel(rel) } else { rel.to_owned() };
                let dst = self.dir.join(&stored);
                if no_replace && dst.exists() { return Err(GalleryBackendError::AlreadyExists(rel.to_owned())); }
                if let Some(p) = dst.parent() { fs::create_dir_all(p).map_err(|e| GalleryBackendError::Io(e.to_string()))?; }
                fs::copy(temp, &dst).map_err(|e| GalleryBackendError::Io(e.to_string()))?;
                let m = fs::metadata(&dst).map_err(|e| GalleryBackendError::Io(e.to_string()))?;
                Ok(AndroidWriteReply { size: m.len(), modified_ms: 1_000, uri: format!("mock://{}", dst.display()), actual_name: None })
            }
            fn rename(&self, _: &str, tree: Option<&str>, from: &str, to: &str, no_replace: bool) -> Result<(), GalleryBackendError> {
                let dst_rel = if tree.is_none() { Self::sanitize_mediastore_rel(to) } else { to.to_owned() };
                let (src, dst) = (self.dir.join(from), self.dir.join(&dst_rel));
                if !src.exists() { return Err(GalleryBackendError::NotFound(from.to_owned())); }
                if no_replace && dst.exists() { return Err(GalleryBackendError::AlreadyExists(to.to_owned())); }
                if let Some(p) = dst.parent() { fs::create_dir_all(p).map_err(|e| GalleryBackendError::Io(e.to_string()))?; }
                fs::rename(&src, &dst).map_err(|e| GalleryBackendError::Io(e.to_string()))
            }
            fn remove(&self, _: &str, _: Option<&str>, rel: &str, recursive: bool) -> Result<(), GalleryBackendError> {
                let target = self.dir.join(rel);
                if !target.exists() { return Ok(()); }
                if target.is_dir() {
                    if recursive { fs::remove_dir_all(&target) } else { fs::remove_dir(&target) }
                } else {
                    fs::remove_file(&target)
                }.map_err(|e| GalleryBackendError::Io(e.to_string()))
            }
            fn mkdir(&self, _: &str, tree: Option<&str>, rel: &str) -> Result<(), GalleryBackendError> {
                if tree.is_some() {
                    fs::create_dir_all(self.dir.join(rel)).map_err(|e| GalleryBackendError::Io(e.to_string()))?;
                }
                Ok(())
            }
        }

        let root = std::env::temp_dir().join(format!("capy-android-trash-sanitize-{}", PortableId::random()));
        let shared = root.join("Documents");
        fs::create_dir_all(&shared).unwrap();
        let roots = StorageRoots::within(&root.join("app"));
        let bridge = Arc::new(MediaStoreSanitizingBridge { dir: shared.clone(), saf_granted: AtomicBool::new(false) });
        let backend = AndroidGalleryBackend::new(Arc::clone(&bridge), "Capy Canvas Test".into(), &roots);

        let pkg_bytes = {
            let doc = layer_core::Document::new(
                PortableId::random(),
                128,
                96,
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
        let original = pollster::block_on(backend.create_unique_entry(&FolderId::primary(), None, "Untitled 1")).unwrap();
        let bytes_copy = pkg_bytes.clone();
        pollster::block_on(backend.write_package(&original, &layer_ui::Expected::New, "Tablet", Box::new(move |w| w.write_all(&bytes_copy).map_err(|e| e.to_string())))).unwrap();
        let duplicate = pollster::block_on(backend.duplicate_drawing(&original, &FolderId::primary())).unwrap();
        let dup_bytes = fs::read(shared.join(&duplicate.entry.0)).unwrap();

        let trashed = pollster::block_on(backend.move_to_trash(std::slice::from_ref(&duplicate), 10_000)).unwrap();
        assert_eq!(trashed[0].1.entry.0, format!("{GALLERY_TRASH_DIR}/{}", duplicate.entry.0));

        let listed = pollster::block_on(backend.list(10_500)).unwrap();
        assert!(listed.subfolders.is_empty());
        let trash_entries: Vec<_> = listed.entries.iter().filter(|e| e.drawing.deleted_ms.is_some()).collect();
        assert_eq!(trash_entries.len(), 1);
        assert_eq!(trash_entries[0].drawing.id, trashed[0].1);

        let restored = pollster::block_on(backend.restore_from_trash(&[trashed[0].1.clone()])).unwrap();
        assert_eq!(restored[0].1.entry.0, duplicate.entry.0);
        assert_eq!(fs::read(shared.join(&restored[0].1.entry.0)).unwrap(), dup_bytes);
        let after_restore = pollster::block_on(backend.list(11_000)).unwrap();
        assert!(after_restore.entries.iter().all(|e| e.drawing.deleted_ms.is_none()));
        assert_eq!(after_restore.entries.len(), 2);

        let trashed_again = pollster::block_on(backend.move_to_trash(std::slice::from_ref(&restored[0].1), 12_000)).unwrap();
        bridge.saf_granted.store(true, Ordering::Release);
        pollster::block_on(backend.reconnect_folder("content://saf/tree", "Capy")).unwrap();
        let after_reconnect = pollster::block_on(backend.list(12_500)).unwrap();
        assert!(after_reconnect.subfolders.is_empty());
        assert_eq!(after_reconnect.entries.iter().filter(|e| e.drawing.deleted_ms.is_some()).count(), 1);
        pollster::block_on(backend.restore_from_trash(&[trashed_again[0].1.clone()])).unwrap();
        assert_eq!(fs::read(shared.join(&duplicate.entry.0)).unwrap(), dup_bytes);

        pollster::block_on(backend.move_to_trash(std::slice::from_ref(&duplicate), 13_000)).unwrap();
        pollster::block_on(backend.empty_trash()).unwrap();
        let after_empty = pollster::block_on(backend.list(13_500)).unwrap();
        assert!(after_empty.entries.iter().all(|e| e.drawing.deleted_ms.is_none()));
        assert_eq!(after_empty.entries.len(), 1);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn mediastore_empty_folder_stays_visible_across_refresh_restart_rename_and_saf_reconnect() {
        struct MediaStoreFileOnlyBridge {
            mediastore_dir: PathBuf,
            saf_dir: PathBuf,
            saf_granted: AtomicBool,
        }
        impl MediaStoreFileOnlyBridge {
            fn collect_files_only(base: &Path, prefix: &str, out: &mut Vec<AndroidRawEntry>) {
                for entry in fs::read_dir(base).into_iter().flatten().flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let rel = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
                    let path = entry.path();
                    if path.is_dir() {
                        let before = out.len();
                        Self::collect_files_only(&path, &rel, out);
                        if out.len() > before {
                            out.insert(before, AndroidRawEntry { rel_path: rel, directory: true, size: 0, modified_ms: 0, uri: String::new() });
                        }
                    } else if let Ok(meta) = entry.metadata() {
                        out.push(AndroidRawEntry { rel_path: rel, directory: false, size: meta.len(), modified_ms: 1_000, uri: format!("mock://{}", path.display()) });
                    }
                }
            }
        }
        impl AndroidGalleryBridge for MediaStoreFileOnlyBridge {
            fn list(&self, _: &str, tree: Option<&str>) -> Result<Listing<AndroidRawEntry>, GalleryBackendError> {
                let mut out = Vec::new();
                if tree.is_some() {
                    MockAndroidBridge::collect(&self.saf_dir, "", &mut out);
                } else {
                    Self::collect_files_only(&self.mediastore_dir, "", &mut out);
                }
                Ok(out.into())
            }
            fn has_saf_tree(&self, uri: &str) -> bool { uri == "content://saf/tree" && self.saf_granted.load(Ordering::Acquire) }
            fn initial_tree_uri(&self, _: &str) -> Option<String> { None }
            fn open_read(&self, uri: &str) -> Result<File, GalleryBackendError> {
                File::open(uri.strip_prefix("mock://").unwrap_or(uri))
                    .map_err(|e| GalleryBackendError::NotFound(e.to_string()))
            }
            fn write_from_file(&self, _: &str, tree: Option<&str>, rel: &str, temp: &Path, no_replace: bool) -> Result<AndroidWriteReply, GalleryBackendError> {
                let base = if tree.is_some() { &self.saf_dir } else { &self.mediastore_dir };
                let dst = base.join(rel);
                if no_replace && dst.exists() { return Err(GalleryBackendError::AlreadyExists(rel.to_owned())); }
                if let Some(p) = dst.parent() { fs::create_dir_all(p).map_err(|e| GalleryBackendError::Io(e.to_string()))?; }
                fs::copy(temp, &dst).map_err(|e| GalleryBackendError::Io(e.to_string()))?;
                let m = fs::metadata(&dst).map_err(|e| GalleryBackendError::Io(e.to_string()))?;
                Ok(AndroidWriteReply { size: m.len(), modified_ms: 2_000, uri: format!("mock://{}", dst.display()), actual_name: None })
            }
            fn rename(&self, _: &str, tree: Option<&str>, from: &str, to: &str, no_replace: bool) -> Result<(), GalleryBackendError> {
                let base = if tree.is_some() { &self.saf_dir } else { &self.mediastore_dir };
                let (src, dst) = (base.join(from), base.join(to));
                if !src.exists() {
                    return if tree.is_none() && capy_stem(from).is_none() { Ok(()) } else { Err(GalleryBackendError::NotFound(from.to_owned())) };
                }
                if no_replace && dst.exists() { return Err(GalleryBackendError::AlreadyExists(to.to_owned())); }
                if let Some(p) = dst.parent() { fs::create_dir_all(p).map_err(|e| GalleryBackendError::Io(e.to_string()))?; }
                fs::rename(&src, &dst).map_err(|e| GalleryBackendError::Io(e.to_string()))
            }
            fn remove(&self, _: &str, tree: Option<&str>, rel: &str, recursive: bool) -> Result<(), GalleryBackendError> {
                let base = if tree.is_some() { &self.saf_dir } else { &self.mediastore_dir };
                let target = base.join(rel);
                if !target.exists() { return Ok(()); }
                if target.is_dir() {
                    if recursive { fs::remove_dir_all(&target) } else { fs::remove_dir(&target) }
                } else {
                    fs::remove_file(&target)
                }.map_err(|e| GalleryBackendError::Io(e.to_string()))
            }
            fn mkdir(&self, _: &str, tree: Option<&str>, rel: &str) -> Result<(), GalleryBackendError> {
                if tree.is_some() {
                    fs::create_dir_all(self.saf_dir.join(rel)).map_err(|e| GalleryBackendError::Io(e.to_string()))?;
                }
                Ok(())
            }
        }

        let root = std::env::temp_dir().join(format!("capy-android-empty-folder-{}", PortableId::random()));
        let mediastore_dir = root.join("mediastore");
        let saf_dir = root.join("saf");
        fs::create_dir_all(&mediastore_dir).unwrap();
        fs::create_dir_all(&saf_dir).unwrap();
        let roots = StorageRoots::within(&root.join("app"));
        let bridge = Arc::new(MediaStoreFileOnlyBridge {
            mediastore_dir: mediastore_dir.clone(),
            saf_dir: saf_dir.clone(),
            saf_granted: AtomicBool::new(false),
        });
        let backend = AndroidGalleryBackend::new(Arc::clone(&bridge), "Capy Canvas Test".into(), &roots);

        let created = pollster::block_on(backend.create_folder(&FolderId::primary(), None, "New folder")).unwrap();
        assert_eq!(created, "New folder");
        let listed = pollster::block_on(backend.list(1_000)).unwrap();
        assert_eq!(listed.subfolders, vec![(FolderId::primary(), "New folder".to_owned())]);

        let dup_err = pollster::block_on(backend.create_folder(&FolderId::primary(), None, "new folder")).unwrap_err();
        assert!(matches!(dup_err, GalleryBackendError::AlreadyExists(_)));

        let restarted = AndroidGalleryBackend::new(Arc::clone(&bridge), "Capy Canvas Test".into(), &roots);
        let after_restart = pollster::block_on(restarted.list(2_000)).unwrap();
        assert_eq!(after_restart.subfolders, vec![(FolderId::primary(), "New folder".to_owned())]);

        pollster::block_on(restarted.rename_stack(None, "New folder", "Studies")).unwrap();
        let after_rename = pollster::block_on(restarted.list(3_000)).unwrap();
        assert_eq!(after_rename.subfolders, vec![(FolderId::primary(), "Studies".to_owned())]);

        let drawing = pollster::block_on(restarted.create_unique_entry(&FolderId::primary(), Some("Studies"), "Page 1")).unwrap();
        pollster::block_on(restarted.write_package(&drawing, &layer_ui::Expected::New, "Tablet", Box::new(|w| w.write_all(b"page-1").map_err(|e| e.to_string())))).unwrap();
        let populated = pollster::block_on(restarted.list(4_000)).unwrap();
        assert_eq!(populated.subfolders, vec![(FolderId::primary(), "Studies".to_owned())]);
        assert_eq!(populated.entries.len(), 1);

        pollster::block_on(restarted.move_to_trash(std::slice::from_ref(&drawing), 5_000)).unwrap();
        let after_trash = pollster::block_on(restarted.list(5_500)).unwrap();
        assert_eq!(after_trash.subfolders, vec![(FolderId::primary(), "Studies".to_owned())]);
        let restarted_after_trash = AndroidGalleryBackend::new(Arc::clone(&bridge), "Capy Canvas Test".into(), &roots);
        let persisted = pollster::block_on(restarted_after_trash.list(5_600)).unwrap();
        assert_eq!(persisted.subfolders, vec![(FolderId::primary(), "Studies".to_owned())]);

        pollster::block_on(restarted_after_trash.delete_empty_folder(&FolderId::primary(), "Studies")).unwrap();
        let after_delete = pollster::block_on(restarted_after_trash.list(5_700)).unwrap();
        assert!(after_delete.subfolders.is_empty());
        assert!(!roots.state.join(MEDIASTORE_FOLDERS_FILE).exists());

        fs::create_dir_all(mediastore_dir.join("Legacy")).unwrap();
        fs::write(mediastore_dir.join("Legacy").join("Old.capy"), b"old").unwrap();
        let legacy = layer_ui::gallery::GalleryRef { folder: FolderId::primary(), entry: layer_ui::gallery::GalleryEntryId::new("Legacy/Old.capy").unwrap() };
        let before_trash = pollster::block_on(restarted_after_trash.list(5_800)).unwrap();
        assert_eq!(before_trash.subfolders, vec![(FolderId::primary(), "Legacy".to_owned())]);
        pollster::block_on(restarted_after_trash.move_to_trash(std::slice::from_ref(&legacy), 5_900)).unwrap();
        let after_legacy = AndroidGalleryBackend::new(Arc::clone(&bridge), "Capy Canvas Test".into(), &roots);
        assert_eq!(pollster::block_on(after_legacy.list(5_950)).unwrap().subfolders, vec![(FolderId::primary(), "Legacy".to_owned())]);

        let state_file = roots.state.join(MEDIASTORE_FOLDERS_FILE);
        let raw_fixture = br#"{"extra_future_key":true,"folders":["Ideas",42,"../escape",".hidden","_.recently-deleted","ideas"]}"#;
        fs::create_dir_all(&roots.state).unwrap();
        fs::write(&state_file, raw_fixture).unwrap();
        let tolerant = AndroidGalleryBackend::new(Arc::clone(&bridge), "Capy Canvas Test".into(), &roots);
        let loaded = pollster::block_on(tolerant.list(6_000)).unwrap();
        assert_eq!(loaded.subfolders, vec![(FolderId::primary(), "Ideas".to_owned())]);
        assert_eq!(fs::read(&state_file).unwrap(), raw_fixture);

        bridge.saf_granted.store(true, Ordering::Release);
        pollster::block_on(tolerant.reconnect_folder("content://saf/tree", "Capy")).unwrap();
        assert!(saf_dir.join("Ideas").is_dir());
        let after_saf = pollster::block_on(tolerant.list(7_000)).unwrap();
        assert_eq!(after_saf.subfolders, vec![(FolderId::primary(), "Ideas".to_owned())]);

        let _ = fs::remove_dir_all(&root);
    }
}
