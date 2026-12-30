use super::GalleryBackendError;
#[cfg(any(target_arch = "wasm32", test))]
use std::cell::{Cell, RefCell};
#[cfg(any(target_arch = "wasm32", test))]
use std::future::Future;

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) struct ScanCache<T> {
    entries: RefCell<Option<Vec<T>>>,
    active_scans: Cell<usize>,
}

#[cfg(any(target_arch = "wasm32", test))]
impl<T> Default for ScanCache<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(any(target_arch = "wasm32", test))]
impl<T> ScanCache<T> {
    pub(crate) const fn new() -> Self {
        Self {
            entries: RefCell::new(None),
            active_scans: Cell::new(0),
        }
    }

    pub(crate) async fn begin_with<E, F, Fut>(&self, fetch: F) -> Result<(), E>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<Vec<T>, E>>,
    {
        let entries = fetch().await?;
        self.active_scans.set(self.active_scans.get() + 1);
        *self.entries.borrow_mut() = Some(entries);
        Ok(())
    }

    pub(crate) fn end(&self) {
        let remaining = self.active_scans.get().saturating_sub(1);
        self.active_scans.set(remaining);
        if remaining == 0 {
            *self.entries.borrow_mut() = None;
        }
    }

    pub(crate) fn invalidate(&self) {
        *self.entries.borrow_mut() = None;
    }

    pub(crate) async fn get_or_fetch<E, F, Fut>(&self, fetch: F) -> Result<Vec<T>, E>
    where
        T: Clone,
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<Vec<T>, E>>,
    {
        let cached = self.entries.borrow().clone();
        match cached {
            Some(entries) => Ok(entries),
            None => fetch().await,
        }
    }
}

pub fn safari_eviction_risk(user_agent: &str, standalone: bool, persisted: bool) -> bool {
    if persisted || standalone { return false; }
    let ua = user_agent.to_ascii_lowercase();
    ua.contains("safari")
        && !ua.contains("chrome") && !ua.contains("chromium") && !ua.contains("crios")
        && !ua.contains("fxios") && !ua.contains("firefox") && !ua.contains("edg")
}

pub fn map_opfs_error(error_name: Option<&str>, detail: String, name: &str) -> GalleryBackendError {
    match error_name {
        Some("QuotaExceededError") => GalleryBackendError::DiskFull { name: name.to_owned(), detail },
        Some("AlreadyExistsError" | "ConflictError") => GalleryBackendError::AlreadyExists(detail),
        Some("NotFoundError") => GalleryBackendError::NotFound(detail),
        Some("NotAllowedError" | "SecurityError") => GalleryBackendError::ReadOnly(detail),
        Some("TypeMismatchError" | "DataError") => GalleryBackendError::Invalid(detail),
        Some("NoModificationAllowedError" | "InvalidStateError") => GalleryBackendError::Io(detail),
        _ if detail == layer_core::package::storage_budget::STORAGE_UNAVAILABLE => {
            GalleryBackendError::DiskFull { name: name.to_owned(), detail }
        }
        _ => GalleryBackendError::Io(detail),
    }
}

#[cfg(target_arch = "wasm32")]
pub use wasm::{OpfsFileHasher, OpfsGalleryBackend, OpfsStore, OpfsThumbStore};

#[cfg(target_arch = "wasm32")]
mod wasm {
    use super::{ScanCache, map_opfs_error, safari_eviction_risk};
    use crate::gallery::folder::FolderGallery;
    use crate::gallery::thumb_cache::{
        MAX_CACHE_FILE_BYTES, StoredThumbEntry, ThumbCacheStore, ThumbnailCache,
    };
    use crate::gallery::{
        GalleryBackendError, GalleryFuture, GalleryStore, Listing, OpenedGalleryFile, Over, SaveStore, StagedStoreWrite, StoreEntry,
        StoreFolder, StoreRead, StoreWriteMeta, WriteFn, flat_entries_in_dir, ready, split_rel, stems_from_entries,
    };
    use layer_ui::gallery::{
        FileObservation, FolderId, FolderRole, GalleryAccessState, GalleryFolderKind,
    };
    use layer_ui::{DestinationFingerprint, FingerprintWriter};
    use serde::Deserialize;
    use serde_json::json;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::io::Write;
    use std::rc::Rc;
    use std::sync::Arc;
    use wasm_bindgen::{JsCast, JsValue};

    const BROWSER_FOLDER_NAME: &str = "Browser storage";

    pub type OpfsFileHasher = Rc<dyn Fn(web_sys::File, Option<u64>) -> GalleryFuture<'static, FileObservation>>;

    #[derive(Deserialize)]
    struct RawListReply { entries: Vec<RawEntry> }

    #[derive(Deserialize, Clone)]
    struct RawEntry { path: String, directory: bool, size: u64, modified_ms: u64 }

    #[derive(Deserialize)]
    struct RawWriteReply { size: u64, modified_ms: u64 }

    #[derive(Deserialize)]
    struct RawProbeReply { access: String }

    pub struct OpfsStore {
        scan_cache: Rc<ScanCache<RawEntry>>,
        added: RefCell<Vec<layer_ui::SavedAddedFolder>>,
        added_caches: RefCell<HashMap<FolderId, Rc<ScanCache<RawEntry>>>>,
        file_hasher: Option<OpfsFileHasher>,
    }

    impl Default for OpfsStore {
        fn default() -> Self { Self::new() }
    }

    impl OpfsStore {
        pub fn new() -> Self {
            Self {
                scan_cache: Rc::new(ScanCache::new()),
                added: RefCell::new(Vec::new()),
                added_caches: RefCell::new(HashMap::new()),
                file_hasher: None,
            }
        }

        fn access_state(&self) -> GalleryAccessState {
            let (ua, standalone) = browser_environment();
            if safari_eviction_risk(&ua, standalone, crate::browser_recovery::storage_kept().unwrap_or(true)) {
                GalleryAccessState::SafariEvictionRisk
            } else {
                GalleryAccessState::Ready
            }
        }

        fn resolve_dir_key(&self, folder: &FolderId) -> Result<Option<String>, GalleryBackendError> {
            if folder == &FolderId::primary() {
                return Ok(None);
            }
            self.added
                .borrow()
                .iter()
                .find(|f| &f.id == folder)
                .map(|f| Some(f.token.clone()))
                .ok_or_else(|| GalleryBackendError::Unreachable("Drawings folder is unavailable".into()))
        }

        fn cache_for(&self, folder: &FolderId) -> Rc<ScanCache<RawEntry>> {
            if folder == &FolderId::primary() {
                return Rc::clone(&self.scan_cache);
            }
            let mut caches = self.added_caches.borrow_mut();
            Rc::clone(caches.entry(folder.clone()).or_insert_with(|| Rc::new(ScanCache::new())))
        }

        async fn list_raw(&self, dir_key: Option<&str>) -> Result<Vec<RawEntry>, GalleryBackendError> {
            let mut meta = json!({});
            if let Some(key) = dir_key {
                meta["dir_key"] = json!(key);
            }
            let value = layer_web_store::call("gallery-list", meta, None).await
                .map_err(|e| map_opfs_error(e.name.as_deref(), e.message, BROWSER_FOLDER_NAME))?;
            let reply: RawListReply = serde_wasm_bindgen::from_value(value).map_err(|e| GalleryBackendError::Io(e.to_string()))?;
            Ok(reply.entries)
        }

        async fn read_raw(&self, dir_key: Option<&str>, path: &str) -> Result<(Vec<u8>, u64), GalleryBackendError> {
            let mut meta = json!({ "path": path });
            if let Some(key) = dir_key {
                meta["dir_key"] = json!(key);
            }
            let value = layer_web_store::call("gallery-read", meta, None).await
                .map_err(|e| map_opfs_error(e.name.as_deref(), e.message, path))?;
            let buffers = js_sys::Reflect::get(&value, &JsValue::from_str("buffers")).ok()
                .map(|b| js_sys::Array::from(&b)).unwrap_or_default();
            let array: js_sys::Uint8Array = buffers.get(0).dyn_into()
                .map_err(|_| GalleryBackendError::Io("Missing gallery read buffer".into()))?;
            let modified_ms = js_sys::Reflect::get(&value, &JsValue::from_str("modified_ms")).ok()
                .and_then(|v| v.as_f64()).map_or(0, |v| v.max(0.0) as u64);
            Ok((array.to_vec(), modified_ms))
        }

        async fn write_raw(&self, folder: &FolderId, dir_key: Option<&str>, path: &str, bytes: &[u8], over: Over<'_>) -> Result<RawWriteReply, GalleryBackendError> {
            let mut meta = json!({ "path": path, "no_replace": matches!(over, Over::Nothing) });
            if let Over::Exactly(seen) = over {
                meta["expected"] = json!(seen);
            }
            if let Some(key) = dir_key {
                meta["dir_key"] = json!(key);
            }
            let cache = self.cache_for(folder);
            let result = layer_web_store::call("gallery-write", meta, Some(bytes))
                .await
                .map_err(|e| map_opfs_error(e.name.as_deref(), e.message, path));
            cache.invalidate();
            let value = result?;
            serde_wasm_bindgen::from_value(value).map_err(|e| GalleryBackendError::Io(e.to_string()))
        }

        async fn rpc_mut(&self, folder: &FolderId, dir_key: Option<&str>, op: &str, mut meta: serde_json::Value, name: &str) -> Result<(), GalleryBackendError> {
            if let Some(key) = dir_key {
                meta["dir_key"] = json!(key);
            }
            let cache = self.cache_for(folder);
            let result = layer_web_store::call(op, meta, None)
                .await
                .map(|_| ())
                .map_err(|e| map_opfs_error(e.name.as_deref(), e.message, name));
            cache.invalidate();
            result
        }
    }

    impl SaveStore for OpfsStore {
        fn existing_stems<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<Vec<String>, GalleryBackendError>> {
            Box::pin(async move { Ok(stems_from_entries(self.list(folder, rel_dir).await?.so_far())) })
        }

        fn commit_staged<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, over: Over<'a>, staged: &'a mut StagedStoreWrite) -> GalleryFuture<'a, Result<StoreWriteMeta, GalleryBackendError>> {
            Box::pin(async move {
                let (bytes, fp) = staged.as_bytes_mut()?;
                let dir_key = self.resolve_dir_key(folder)?;
                let reply = self.write_raw(folder, dir_key.as_deref(), rel_path, bytes, over).await?;
                Ok(StoreWriteMeta { fingerprint: fp.clone(), modified_ms: reply.modified_ms, bytes: reply.size, local_path: None, actual_rel_path: None })
            })
        }

        fn observe_file<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, limit: Option<u64>) -> GalleryFuture<'a, FileObservation> {
            Box::pin(async move {
                let Ok(dir_key) = self.resolve_dir_key(folder) else { return FileObservation::Unreadable };
                let Some(hasher) = self.file_hasher.clone() else { return FileObservation::Unreadable };
                let mut meta = json!({ "path": rel_path });
                if let Some(key) = &dir_key {
                    meta["dir_key"] = json!(key);
                }
                let value = match layer_web_store::call("gallery-file", meta, None).await {
                    Ok(value) => value,
                    Err(err) if err.name.as_deref() == Some("NotFoundError") => return FileObservation::Missing,
                    Err(_) => return FileObservation::Unreadable,
                };
                let Ok(file) = js_sys::Reflect::get(&value, &JsValue::from_str("file")).and_then(|v| v.dyn_into::<web_sys::File>()) else {
                    return FileObservation::Unreadable;
                };
                hasher(file, limit).await
            })
        }
    }

    impl GalleryStore for OpfsStore {
        fn stage_write<'a>(&'a self, _folder: &'a FolderId, _rel_dir: &'a str, _create_dir: bool, write: WriteFn<'a>) -> GalleryFuture<'a, Result<StagedStoreWrite, GalleryBackendError>> {
            ready(serialize_write(write).map(|(bytes, fp)| StagedStoreWrite::Bytes(bytes, fp)))
        }
        fn folders(&self) -> Vec<StoreFolder> {
            let mut out = vec![StoreFolder {
                id: FolderId::primary(), role: FolderRole::Primary,
                kind: GalleryFolderKind::Browser, initial_access: self.access_state(),
            }];
            for saved in self.added.borrow().iter() {
                out.push(StoreFolder {
                    id: saved.id.clone(),
                    role: FolderRole::Custom,
                    kind: GalleryFolderKind::Added {
                        label: saved.label.clone(),
                        place: saved.place.clone(),
                    },
                    initial_access: GalleryAccessState::Ready,
                });
            }
            out
        }

        fn set_added_folders(&self, folders: &[layer_ui::SavedAddedFolder]) -> Vec<(FolderId, String)> {
            *self.added.borrow_mut() = folders.to_vec();
            self.added_caches.borrow_mut().clear();
            Vec::new()
        }

        fn case_insensitive(&self) -> bool { false }
        fn end_list(&self, folder: &FolderId) { self.cache_for(folder).end(); }

        fn probe_access<'a>(&'a self, folder: &'a FolderId) -> GalleryFuture<'a, GalleryAccessState> {
            if folder == &FolderId::primary() {
                return ready(self.access_state());
            }
            let dir_key = self.resolve_dir_key(folder).ok().flatten();
            Box::pin(async move {
                let Some(key) = dir_key else {
                    return GalleryAccessState::Unreachable;
                };
                match layer_web_store::call("gallery-probe-dir", json!({ "dir_key": key }), None).await {
                    Ok(value) => match serde_wasm_bindgen::from_value::<RawProbeReply>(value) {
                        Ok(reply) if reply.access == "ready" => GalleryAccessState::Ready,
                        Ok(reply) if reply.access == "readonly" => GalleryAccessState::ReadOnly,
                        _ => GalleryAccessState::Unreachable,
                    },
                    Err(_) => GalleryAccessState::Unreachable,
                }
            })
        }

        fn begin_list<'a>(&'a self, folder: &'a FolderId) -> GalleryFuture<'a, Result<Option<GalleryFolderKind>, GalleryBackendError>> {
            Box::pin(async move {
                let dir_key = self.resolve_dir_key(folder)?;
                let cache = self.cache_for(folder);
                cache.begin_with(|| self.list_raw(dir_key.as_deref())).await.map(|()| None)
            })
        }

        fn list<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<Listing<StoreEntry>, GalleryBackendError>> {
            Box::pin(async move {
                let dir_key = self.resolve_dir_key(folder)?;
                let cache = self.cache_for(folder);
                let raw = cache.get_or_fetch(|| self.list_raw(dir_key.as_deref())).await?;
                let flat: Vec<(&str, bool, u64, u64)> = raw.iter().map(|e| (e.path.as_str(), e.directory, e.modified_ms, e.size)).collect();
                Ok(flat_entries_in_dir(&flat, rel_dir).into())
            })
        }

        fn open_read<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str) -> GalleryFuture<'a, Result<StoreRead, GalleryBackendError>> {
            Box::pin(async move {
                let dir_key = self.resolve_dir_key(folder)?;
                Ok(StoreRead::Bytes(self.read_raw(dir_key.as_deref(), rel_path).await?.0))
            })
        }

        fn open_gallery_file<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str) -> GalleryFuture<'a, Result<OpenedGalleryFile, GalleryBackendError>> {
            Box::pin(async move {
                let dir_key = self.resolve_dir_key(folder)?;
                let (bytes, modified_ms) = self.read_raw(dir_key.as_deref(), rel_path).await?;
                let len = bytes.len() as u64;
                let uri = match dir_key {
                    Some(key) => format!("{key}/{rel_path}"),
                    None => format!("opfs://capy-gallery/{rel_path}"),
                };
                Ok(OpenedGalleryFile {
                    name: split_rel(rel_path).1.to_owned(),
                    uri,
                    local_path: None, bytes_data: Some(bytes), blob: None, modified_ms, bytes: len,
                })
            })
        }

        fn open_import_file<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str) -> GalleryFuture<'a, Result<OpenedGalleryFile, GalleryBackendError>> {
            Box::pin(async move {
                let dir_key = self.resolve_dir_key(folder)?;
                let mut meta = json!({ "path": rel_path });
                if let Some(key) = &dir_key {
                    meta["dir_key"] = json!(key);
                }
                let value = layer_web_store::call("gallery-file", meta, None).await
                    .map_err(|e| map_opfs_error(e.name.as_deref(), e.message, rel_path))?;
                let file: web_sys::File = js_sys::Reflect::get(&value, &JsValue::from_str("file")).ok()
                    .and_then(|file| file.dyn_into().ok())
                    .ok_or_else(|| GalleryBackendError::Io("Missing gallery file".into()))?;
                let modified_ms = js_sys::Reflect::get(&value, &JsValue::from_str("modified_ms")).ok()
                    .and_then(|v| v.as_f64()).map_or(0, |v| v.max(0.0) as u64);
                let bytes = file.size().max(0.0) as u64;
                let uri = match dir_key {
                    Some(key) => format!("{key}/{rel_path}"),
                    None => format!("opfs://capy-gallery/{rel_path}"),
                };
                Ok(OpenedGalleryFile {
                    name: split_rel(rel_path).1.to_owned(),
                    uri,
                    local_path: None, bytes_data: None, blob: Some(file), modified_ms, bytes,
                })
            })
        }

        fn rename_no_replace<'a>(&'a self, folder: &'a FolderId, from_rel: &'a str, to_rel: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
            Box::pin(async move {
                let dir_key = self.resolve_dir_key(folder)?;
                self.rpc_mut(folder, dir_key.as_deref(), "gallery-rename", json!({ "from": from_rel, "to": to_rel, "no_replace": true }), to_rel).await
            })
        }

        fn remove<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, recursive: bool) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
            Box::pin(async move {
                let dir_key = self.resolve_dir_key(folder)?;
                self.rpc_mut(folder, dir_key.as_deref(), "gallery-remove", json!({ "path": rel_path, "recursive": recursive }), rel_path).await
            })
        }

        fn mkdir<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
            Box::pin(async move {
                let dir_key = self.resolve_dir_key(folder)?;
                self.rpc_mut(folder, dir_key.as_deref(), "gallery-mkdir", json!({ "path": rel_dir }), rel_dir).await
            })
        }
    }

    #[derive(Deserialize)]
    struct RawThumbListReply { entries: Vec<RawThumbEntry> }

    #[derive(Deserialize)]
    struct RawThumbEntry { name: String, size: u64, modified_ms: u64, header: Vec<u8> }

    #[derive(Deserialize)]
    struct RawThumbWriteReply { modified_ms: u64 }

    #[derive(Default)]
    pub struct OpfsThumbStore;

    impl OpfsThumbStore {
        pub fn new() -> Self { Self }
    }

    impl ThumbCacheStore for OpfsThumbStore {
        fn list(&self) -> GalleryFuture<'_, Result<Vec<StoredThumbEntry>, String>> {
            Box::pin(async move {
                let value = layer_web_store::call("thumb-list", json!({}), None)
                    .await
                    .map_err(|error| error.message)?;
                let reply: RawThumbListReply = serde_wasm_bindgen::from_value(value)
                    .map_err(|error| error.to_string())?;
                Ok(reply
                    .entries
                    .into_iter()
                    .map(|entry| StoredThumbEntry {
                        name: entry.name,
                        len: entry.size,
                        modified_ms: entry.modified_ms,
                        header: entry.header,
                    })
                    .collect())
            })
        }

        fn read<'a>(&'a self, name: &'a str) -> GalleryFuture<'a, Result<Option<Vec<u8>>, String>> {
            Box::pin(async move {
                let value = layer_web_store::call(
                    "thumb-read",
                    json!({ "name": name, "max_bytes": MAX_CACHE_FILE_BYTES }),
                    None,
                )
                .await
                .map_err(|error| error.message)?;
                let found = js_sys::Reflect::get(&value, &JsValue::from_str("found"))
                    .ok()
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if !found {
                    return Ok(None);
                }
                let oversized = js_sys::Reflect::get(&value, &JsValue::from_str("oversized"))
                    .ok()
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if oversized {
                    return Ok(Some(Vec::new()));
                }
                let buffers = js_sys::Reflect::get(&value, &JsValue::from_str("buffers"))
                    .ok()
                    .map(|b| js_sys::Array::from(&b))
                    .unwrap_or_default();
                let array: js_sys::Uint8Array = buffers
                    .get(0)
                    .dyn_into()
                    .map_err(|_| "Missing thumbnail cache read buffer".to_owned())?;
                Ok(Some(array.to_vec()))
            })
        }

        fn write<'a>(&'a self, name: &'a str, bytes: &'a [u8]) -> GalleryFuture<'a, Result<u64, String>> {
            Box::pin(async move {
                let value = layer_web_store::call("thumb-write", json!({ "name": name }), Some(bytes))
                    .await
                    .map_err(|error| error.message)?;
                let reply: RawThumbWriteReply = serde_wasm_bindgen::from_value(value)
                    .map_err(|error| error.to_string())?;
                Ok(reply.modified_ms)
            })
        }

        fn remove<'a>(&'a self, name: &'a str) -> GalleryFuture<'a, Result<(), String>> {
            Box::pin(async move {
                layer_web_store::call("thumb-remove", json!({ "name": name }), None)
                    .await
                    .map(|_| ())
                    .map_err(|error| error.message)
            })
        }

        fn touch<'a>(&'a self, name: &'a str) -> GalleryFuture<'a, Result<(), String>> {
            Box::pin(async move {
                layer_web_store::call("thumb-touch", json!({ "name": name }), None)
                    .await
                    .map(|_| ())
                    .map_err(|error| error.message)
            })
        }
    }

    pub type OpfsGalleryBackend = FolderGallery<OpfsStore>;

    impl OpfsGalleryBackend {
        pub fn new() -> Self {
            FolderGallery::with_cache(
                OpfsStore::new(),
                ThumbnailCache::with_store(Arc::new(OpfsThumbStore::new())),
            )
        }

        pub fn with_file_hasher(mut self, hasher: OpfsFileHasher) -> Self {
            self.store_mut().file_hasher = Some(hasher);
            self
        }
    }

    impl Default for OpfsGalleryBackend {
        fn default() -> Self { Self::new() }
    }

    fn serialize_write(write: WriteFn<'_>) -> Result<(Vec<u8>, DestinationFingerprint), GalleryBackendError> {
        let mut buf = Vec::new();
        let mut fp = FingerprintWriter::new(&mut buf);
        write(&mut fp).map_err(GalleryBackendError::Io)?;
        fp.flush().map_err(|e| GalleryBackendError::Io(e.to_string()))?;
        let fingerprint = fp.finish();
        Ok((buf, fingerprint))
    }

    fn browser_environment() -> (String, bool) {
        let Some(window) = web_sys::window() else { return (String::new(), false) };
        let nav = window.navigator();
        let ua = js_sys::Reflect::get(&nav, &JsValue::from_str("userAgent")).ok().and_then(|v| v.as_string()).unwrap_or_default();
        let nav_sa = js_sys::Reflect::get(&nav, &JsValue::from_str("standalone")).ok().and_then(|v| v.as_bool()).unwrap_or(false);
        let media_sa = js_sys::Reflect::get(&window, &JsValue::from_str("matchMedia")).ok()
            .and_then(|f| f.dyn_into::<js_sys::Function>().ok())
            .and_then(|f| f.call1(&window, &JsValue::from_str("(display-mode: standalone)")).ok())
            .and_then(|mql| js_sys::Reflect::get(&mql, &JsValue::from_str("matches")).ok())
            .and_then(|v| v.as_bool()).unwrap_or(false);
        (ua, nav_sa || media_sa)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gallery::folder::FolderGallery;
    use crate::gallery::tests::check_over;
    use crate::gallery::{
        GalleryBackend, GalleryFuture, GalleryStore, Listing, OpenedGalleryFile, Over, SaveStore, StagedStoreWrite, StoreEntry, StoreFolder,
        StoreRead, StoreWriteMeta, WriteFn, default_observe_file, flat_entries_in_dir, ready, split_rel, stems_from_entries,
    };
    use layer_ui::gallery::{
        FileObservation, FolderId, FolderRole, GalleryAccessState, GalleryEntryId, GalleryFolderKind, GalleryRef,
    };
    use layer_ui::{DestinationFingerprint, FingerprintWriter};
    use std::collections::{BTreeMap, BTreeSet};
    use std::io::Write;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll, Waker};

    struct YieldOnce(bool);
    impl Future for YieldOnce {
        type Output = ();
        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            if self.0 {
                Poll::Ready(())
            } else {
                self.0 = true;
                cx.waker().wake_by_ref();
                Poll::Pending
            }
        }
    }

    async fn yield_once() {
        YieldOnce(false).await;
    }

    struct ManualGate<T> {
        value: Mutex<Option<T>>,
    }

    impl<T> ManualGate<T> {
        fn new() -> Arc<Self> {
            Arc::new(Self { value: Mutex::new(None) })
        }

        fn release(&self, value: T) {
            *self.value.lock().unwrap() = Some(value);
        }

        fn wait(self: &Arc<Self>) -> GateFuture<T> {
            GateFuture(Arc::clone(self))
        }
    }

    struct GateFuture<T>(Arc<ManualGate<T>>);
    impl<T: Unpin> Future for GateFuture<T> {
        type Output = T;
        fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<T> {
            match self.0.value.lock().unwrap().take() {
                Some(v) => Poll::Ready(v),
                None => Poll::Pending,
            }
        }
    }

    #[derive(Clone)]
    struct MockOpfsRawEntry {
        path: String,
        directory: bool,
        size: u64,
        modified_ms: u64,
    }

    #[derive(Default)]
    struct MockOpfsState {
        files: BTreeMap<String, (Vec<u8>, u64)>,
        dirs: BTreeSet<String>,
        scan_cache: Option<Vec<MockOpfsRawEntry>>,
        active_scans: usize,
        next_ms: u64,
    }

    impl MockOpfsState {
        fn snapshot(&self) -> Vec<MockOpfsRawEntry> {
            let mut out = Vec::new();
            for dir in &self.dirs {
                out.push(MockOpfsRawEntry { path: dir.clone(), directory: true, size: 0, modified_ms: 0 });
            }
            for (path, (bytes, modified_ms)) in &self.files {
                out.push(MockOpfsRawEntry {
                    path: path.clone(),
                    directory: false,
                    size: bytes.len() as u64,
                    modified_ms: *modified_ms,
                });
            }
            out.sort_by(|a, b| a.path.cmp(&b.path));
            out
        }
    }

    struct AsyncMockOpfsStore {
        state: Arc<Mutex<MockOpfsState>>,
    }

    impl AsyncMockOpfsStore {
        fn new() -> Self {
            Self { state: Arc::new(Mutex::new(MockOpfsState { next_ms: 1_000, ..Default::default() })) }
        }

        async fn list_raw(&self) -> Result<Vec<MockOpfsRawEntry>, GalleryBackendError> {
            yield_once().await;
            Ok(self.state.lock().unwrap().snapshot())
        }

        fn serialize(write: WriteFn<'_>) -> Result<(Vec<u8>, DestinationFingerprint), GalleryBackendError> {
            let mut buf = Vec::new();
            let mut fp = FingerprintWriter::new(&mut buf);
            write(&mut fp).map_err(GalleryBackendError::Io)?;
            fp.flush().map_err(|e| GalleryBackendError::Io(e.to_string()))?;
            let fingerprint = fp.finish();
            Ok((buf, fingerprint))
        }
    }

    impl SaveStore for AsyncMockOpfsStore {
        fn existing_stems<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<Vec<String>, GalleryBackendError>> {
            Box::pin(async move { Ok(stems_from_entries(self.list(folder, rel_dir).await?.so_far())) })
        }

        fn commit_staged<'a>(&'a self, _folder: &'a FolderId, rel_path: &'a str, over: Over<'a>, staged: &'a mut StagedStoreWrite) -> GalleryFuture<'a, Result<StoreWriteMeta, GalleryBackendError>> {
            Box::pin(async move {
                let StagedStoreWrite::Bytes(bytes, fp) = staged else {
                    return Err(GalleryBackendError::Io("Staged bytes unavailable".into()));
                };
                let (bytes, fingerprint) = (bytes.clone(), fp.clone());
                yield_once().await;
                let mut guard = self.state.lock().unwrap();
                if let Err(refused) = check_over(over, guard.files.get(rel_path).map(|(bytes, _)| bytes.as_slice()), rel_path) {
                    guard.scan_cache = None;
                    return Err(refused);
                }
                guard.next_ms += 10;
                let modified_ms = guard.next_ms;
                let len = bytes.len() as u64;
                guard.files.insert(rel_path.to_owned(), (bytes, modified_ms));
                guard.scan_cache = None;
                Ok(StoreWriteMeta { fingerprint, modified_ms, bytes: len, local_path: None, actual_rel_path: None })
            })
        }

        fn observe_file<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, limit: Option<u64>) -> GalleryFuture<'a, FileObservation> {
            Box::pin(default_observe_file(self, folder, rel_path, limit))
        }
    }

    impl GalleryStore for AsyncMockOpfsStore {
        fn stage_write<'a>(&'a self, _folder: &'a FolderId, _rel_dir: &'a str, _create_dir: bool, write: WriteFn<'a>) -> GalleryFuture<'a, Result<StagedStoreWrite, GalleryBackendError>> {
            ready(Self::serialize(write).map(|(bytes, fp)| StagedStoreWrite::Bytes(bytes, fp)))
        }
        fn folders(&self) -> Vec<StoreFolder> {
            vec![StoreFolder {
                id: FolderId::primary(),
                role: FolderRole::Primary,
                kind: GalleryFolderKind::Browser,
                initial_access: GalleryAccessState::Ready,
            }]
        }

        fn case_insensitive(&self) -> bool { false }

        fn probe_access<'a>(&'a self, folder: &'a FolderId) -> GalleryFuture<'a, GalleryAccessState> {
            ready(if folder == &FolderId::primary() { GalleryAccessState::Ready } else { GalleryAccessState::Unreachable })
        }

        fn begin_list<'a>(&'a self, _folder: &'a FolderId) -> GalleryFuture<'a, Result<Option<GalleryFolderKind>, GalleryBackendError>> {
            Box::pin(async move {
                let entries = self.list_raw().await?;
                let mut guard = self.state.lock().unwrap();
                guard.active_scans += 1;
                guard.scan_cache = Some(entries);
                Ok(None)
            })
        }

        fn end_list(&self, _folder: &FolderId) {
            let mut guard = self.state.lock().unwrap();
            guard.active_scans = guard.active_scans.saturating_sub(1);
            if guard.active_scans == 0 {
                guard.scan_cache = None;
            }
        }

        fn list<'a>(&'a self, _folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<Listing<StoreEntry>, GalleryBackendError>> {
            Box::pin(async move {
                let cached = self.state.lock().unwrap().scan_cache.clone();
                let raw = match cached {
                    Some(list) => list,
                    None => self.list_raw().await?,
                };
                let flat: Vec<(&str, bool, u64, u64)> = raw.iter().map(|e| (e.path.as_str(), e.directory, e.modified_ms, e.size)).collect();
                Ok(flat_entries_in_dir(&flat, rel_dir).into())
            })
        }

        fn open_read<'a>(&'a self, _folder: &'a FolderId, rel_path: &'a str) -> GalleryFuture<'a, Result<StoreRead, GalleryBackendError>> {
            Box::pin(async move {
                yield_once().await;
                let guard = self.state.lock().unwrap();
                let (bytes, _) = guard.files.get(rel_path).ok_or_else(|| GalleryBackendError::NotFound(rel_path.to_owned()))?;
                Ok(StoreRead::Bytes(bytes.clone()))
            })
        }

        fn open_gallery_file<'a>(&'a self, _folder: &'a FolderId, rel_path: &'a str) -> GalleryFuture<'a, Result<OpenedGalleryFile, GalleryBackendError>> {
            Box::pin(async move {
                yield_once().await;
                let guard = self.state.lock().unwrap();
                let (bytes, modified_ms) = guard.files.get(rel_path).ok_or_else(|| GalleryBackendError::NotFound(rel_path.to_owned()))?;
                Ok(OpenedGalleryFile {
                    name: split_rel(rel_path).1.to_owned(),
                    uri: format!("opfs://capy-gallery/{rel_path}"),
                    local_path: None,
                    bytes_data: Some(bytes.clone()),
                    #[cfg(not(target_arch = "wasm32"))]
                    open_native: None,
                    modified_ms: *modified_ms,
                    bytes: bytes.len() as u64,
                })
            })
        }

        fn rename_no_replace<'a>(&'a self, _folder: &'a FolderId, from_rel: &'a str, to_rel: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
            Box::pin(async move {
                yield_once().await;
                let mut guard = self.state.lock().unwrap();
                if guard.files.contains_key(to_rel) {
                    guard.scan_cache = None;
                    return Err(map_opfs_error(Some("AlreadyExistsError"), "Gallery entry already exists".into(), to_rel));
                }
                let entry = guard.files.remove(from_rel).ok_or_else(|| GalleryBackendError::NotFound(from_rel.to_owned()))?;
                guard.files.insert(to_rel.to_owned(), entry);
                guard.scan_cache = None;
                Ok(())
            })
        }

        fn remove<'a>(&'a self, _folder: &'a FolderId, rel_path: &'a str, _recursive: bool) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
            Box::pin(async move {
                yield_once().await;
                let mut guard = self.state.lock().unwrap();
                guard.files.remove(rel_path);
                guard.dirs.remove(rel_path);
                guard.scan_cache = None;
                Ok(())
            })
        }

        fn mkdir<'a>(&'a self, _folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
            Box::pin(async move {
                yield_once().await;
                let mut guard = self.state.lock().unwrap();
                guard.dirs.insert(rel_dir.to_owned());
                guard.scan_cache = None;
                Ok(())
            })
        }
    }

    fn drive_pair<A, B, FA: Future<Output = A>, FB: Future<Output = B>>(fa: FA, fb: FB) -> (A, B) {
        let mut cx = Context::from_waker(Waker::noop());
        let mut fa = std::pin::pin!(fa);
        let mut fb = std::pin::pin!(fb);
        let mut out_a = None;
        let mut out_b = None;
        for _ in 0..256 {
            if out_a.is_none()
                && let Poll::Ready(v) = fa.as_mut().poll(&mut cx)
            {
                out_a = Some(v);
            }
            if out_b.is_none()
                && let Poll::Ready(v) = fb.as_mut().poll(&mut cx)
            {
                out_b = Some(v);
            }
            match (out_a, out_b) {
                (Some(a), Some(b)) => return (a, b),
                (a, b) => {
                    out_a = a;
                    out_b = b;
                }
            }
        }
        panic!("interleaved futures did not settle");
    }

    fn drive_triple<A, B, C, FA: Future<Output = A>, FB: Future<Output = B>, FC: Future<Output = C>>(
        fa: FA,
        fb: FB,
        fc: FC,
    ) -> (A, B, C) {
        let mut cx = Context::from_waker(Waker::noop());
        let mut fa = std::pin::pin!(fa);
        let mut fb = std::pin::pin!(fb);
        let mut fc = std::pin::pin!(fc);
        let mut out_a = None;
        let mut out_b = None;
        let mut out_c = None;
        for _ in 0..512 {
            if out_a.is_none()
                && let Poll::Ready(v) = fa.as_mut().poll(&mut cx)
            {
                out_a = Some(v);
            }
            if out_b.is_none()
                && let Poll::Ready(v) = fb.as_mut().poll(&mut cx)
            {
                out_b = Some(v);
            }
            if out_c.is_none()
                && let Poll::Ready(v) = fc.as_mut().poll(&mut cx)
            {
                out_c = Some(v);
            }
            match (out_a, out_b, out_c) {
                (Some(a), Some(b), Some(c)) => return (a, b, c),
                (a, b, c) => {
                    out_a = a;
                    out_b = b;
                    out_c = c;
                }
            }
        }
        panic!("interleaved triple futures did not settle");
    }

    #[test]
    fn safari_eviction_risk_only_flags_unpersisted_non_standalone_safari() {
        let safari = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15";
        let chrome = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36";
        assert!(safari_eviction_risk(safari, false, false));
        assert!(!safari_eviction_risk(safari, true, false));
        assert!(!safari_eviction_risk(safari, false, true));
        assert!(!safari_eviction_risk(chrome, false, false));
    }

    #[test]
    fn opfs_error_classifies_by_dom_exception_name_not_message_substrings() {
        assert!(matches!(
            map_opfs_error(
                Some("NotFoundError"),
                "A requested file or directory could not be found at the time an operation was processed.".into(),
                "Untitled 1.capy",
            ),
            GalleryBackendError::NotFound(_)
        ));
        assert!(matches!(map_opfs_error(Some("QuotaExceededError"), String::new(), "Art"), GalleryBackendError::DiskFull { .. }));
        assert!(matches!(map_opfs_error(Some("AlreadyExistsError"), "exists".into(), "Art"), GalleryBackendError::AlreadyExists(_)));
        assert!(matches!(map_opfs_error(Some("ConflictError"), "changed".into(), "Art"), GalleryBackendError::AlreadyExists(_)));
        assert!(matches!(map_opfs_error(Some("NotAllowedError"), "denied".into(), "Art"), GalleryBackendError::ReadOnly(_)));
        assert!(matches!(map_opfs_error(Some("SecurityError"), "blocked".into(), "Art"), GalleryBackendError::ReadOnly(_)));
        assert!(matches!(map_opfs_error(Some("TypeMismatchError"), "is dir".into(), "Art"), GalleryBackendError::Invalid(_)));
        assert!(matches!(map_opfs_error(Some("DataError"), "bad".into(), "Art"), GalleryBackendError::Invalid(_)));
        assert!(matches!(map_opfs_error(Some("NoModificationAllowedError"), "busy".into(), "Art"), GalleryBackendError::Io(_)));
        assert!(matches!(map_opfs_error(Some("InvalidStateError"), "closed".into(), "Art"), GalleryBackendError::Io(_)));
        assert!(matches!(
            map_opfs_error(None, layer_core::package::storage_budget::STORAGE_UNAVAILABLE.into(), "Art"),
            GalleryBackendError::DiskFull { .. }
        ));
        assert!(matches!(map_opfs_error(None, "file not found".into(), "Art"), GalleryBackendError::Io(_)));
        assert!(matches!(map_opfs_error(None, "entry already exists".into(), "Art"), GalleryBackendError::Io(_)));
    }

    #[test]
    fn scan_cache_never_holds_refcell_borrow_across_await_when_list_and_begin_overlap() {
        let cache = ScanCache::<String>::new();
        let mut cx = Context::from_waker(Waker::noop());

        let list_gate = ManualGate::<Result<Vec<String>, ()>>::new();
        let begin_gate = ManualGate::<Result<Vec<String>, ()>>::new();
        let mut list_fut = std::pin::pin!(cache.get_or_fetch(|| list_gate.wait()));
        let mut begin_fut = std::pin::pin!(cache.begin_with(|| begin_gate.wait()));

        assert!(matches!(list_fut.as_mut().poll(&mut cx), Poll::Pending));
        assert!(matches!(begin_fut.as_mut().poll(&mut cx), Poll::Pending));

        begin_gate.release(Ok(vec!["Seed A.capy".into()]));
        assert!(matches!(begin_fut.as_mut().poll(&mut cx), Poll::Ready(Ok(()))));

        let second_begin_gate = ManualGate::<Result<Vec<String>, ()>>::new();
        let mut second_begin_fut = std::pin::pin!(cache.begin_with(|| second_begin_gate.wait()));
        assert!(matches!(second_begin_fut.as_mut().poll(&mut cx), Poll::Pending));

        let mut hit_fut = std::pin::pin!(cache.get_or_fetch(|| async { panic!("cached scan must not refetch") }));
        assert_eq!(hit_fut.as_mut().poll(&mut cx), Poll::Ready(Ok::<_, ()>(vec!["Seed A.capy".into()])));

        second_begin_gate.release(Ok(vec!["Seed A.capy".into(), "Seed A (Web).capy".into()]));
        assert!(matches!(second_begin_fut.as_mut().poll(&mut cx), Poll::Ready(Ok(()))));

        cache.end();
        let mut still_cached = std::pin::pin!(cache.get_or_fetch(|| async { panic!("overlapping sibling scan must stay cached") }));
        assert_eq!(
            still_cached.as_mut().poll(&mut cx),
            Poll::Ready(Ok::<_, ()>(vec!["Seed A.capy".into(), "Seed A (Web).capy".into()]))
        );

        cache.invalidate();
        let fresh_gate = ManualGate::<Result<Vec<String>, ()>>::new();
        let mut after_invalidate = std::pin::pin!(cache.get_or_fetch(|| fresh_gate.wait()));
        assert!(matches!(after_invalidate.as_mut().poll(&mut cx), Poll::Pending));
        fresh_gate.release(Ok(vec!["Fresh.capy".into()]));
        assert_eq!(after_invalidate.as_mut().poll(&mut cx), Poll::Ready(Ok(vec!["Fresh.capy".into()])));

        cache.end();
        list_gate.release(Ok(vec!["FromList.capy".into()]));
        assert_eq!(list_fut.as_mut().poll(&mut cx), Poll::Ready(Ok(vec!["FromList.capy".into()])));
    }

    #[test]
    fn concurrent_two_tab_save_keeps_both_edits_and_trash_restore_survives_overlapping_refresh() {
        let backend = FolderGallery::with_memory_cache(AsyncMockOpfsStore::new());
        let seed_ref = GalleryRef {
            folder: FolderId::primary(),
            entry: GalleryEntryId::new("Seed A.capy").unwrap(),
        };
        let initial = pollster::block_on(backend.write_package(
            &seed_ref,
            &layer_ui::Expected::New,
            "Web",
            Box::new(|w| w.write_all(b"initial-v1").map_err(|e| e.to_string())),
        ))
        .unwrap();

        let existing = layer_ui::Expected::Known(vec![initial.fingerprint.clone()]);
        let (refresh_res, tab_a_res, tab_b_res) = drive_triple(
            backend.list(2_000),
            backend.write_package(
                &seed_ref,
                &existing,
                "Web",
                Box::new(|w| w.write_all(b"tab-a-stroke").map_err(|e| e.to_string())),
            ),
            backend.write_package(
                &seed_ref,
                &existing,
                "Web",
                Box::new(|w| w.write_all(b"tab-b-stroke").map_err(|e| e.to_string())),
            ),
        );
        refresh_res.unwrap();
        let saved_a = tab_a_res.unwrap();
        let saved_b = tab_b_res.unwrap();
        assert_eq!(saved_a.id, seed_ref);
        assert_eq!(saved_a.conflict_copy, None);
        assert_eq!(saved_b.conflict_copy.as_deref(), Some("Seed A (Web)"));
        assert_eq!(saved_b.id.entry.0, "Seed A (Web).capy");

        let listing = pollster::block_on(backend.list(3_000)).unwrap();
        assert_eq!(listing.entries.len(), 2);
        let state = backend.store().state.lock().unwrap();
        assert_eq!(state.files.get("Seed A.capy").unwrap().0, b"tab-a-stroke");
        assert_eq!(state.files.get("Seed A (Web).capy").unwrap().0, b"tab-b-stroke");
        drop(state);

        let (trash_res, list_during_trash) = drive_pair(
            backend.move_to_trash(std::slice::from_ref(&seed_ref), 4_000),
            backend.list(4_000),
        );
        list_during_trash.unwrap();
        let trashed = trash_res.unwrap();
        assert_eq!(trashed.len(), 1);
        let trashed_ref = trashed[0].1.clone();

        let (restore_res, list_during_restore) = drive_pair(
            backend.restore_from_trash(std::slice::from_ref(&trashed_ref)),
            backend.list(5_000),
        );
        list_during_restore.unwrap();
        let restored = restore_res.unwrap();
        assert_eq!(restored[0].1, seed_ref);

        let after_restore = pollster::block_on(backend.list(6_000)).unwrap();
        assert_eq!(after_restore.entries.len(), 2);
        assert!(after_restore.entries.iter().all(|e| e.drawing.deleted_ms.is_none()));
        let state = backend.store().state.lock().unwrap();
        assert_eq!(state.files.get("Seed A.capy").unwrap().0, b"tab-a-stroke");
        assert_eq!(state.files.get("Seed A (Web).capy").unwrap().0, b"tab-b-stroke");
    }

    #[test]
    fn opfs_lists_an_empty_folder_on_every_listing() {
        let backend = FolderGallery::with_memory_cache(AsyncMockOpfsStore::new());
        let primary = FolderId::primary();

        pollster::block_on(backend.create_folder(&primary, None, "Studies")).unwrap();
        let listing = pollster::block_on(backend.list(1_000)).unwrap();
        assert_eq!(listing.subfolders, vec![(primary.clone(), "Studies".to_owned())]);
        assert!(listing.entries.is_empty());

        let again = pollster::block_on(backend.list(2_000)).unwrap();
        assert_eq!(again.subfolders, listing.subfolders);
    }

    #[test]
    fn opfs_delete_empty_folder_drops_it_from_the_listing_and_refuses_a_folder_with_a_file() {
        let backend = FolderGallery::with_memory_cache(AsyncMockOpfsStore::new());
        let primary = FolderId::primary();
        pollster::block_on(backend.create_folder(&primary, None, "Empty")).unwrap();
        pollster::block_on(backend.create_folder(&primary, None, "Holds")).unwrap();
        backend.store().state.lock().unwrap().files.insert("Holds/notes.txt".to_owned(), (b"keep".to_vec(), 9));

        pollster::block_on(backend.delete_empty_folder(&primary, "Empty")).unwrap();
        assert!(pollster::block_on(backend.delete_empty_folder(&primary, "Holds")).is_err());

        let listing = pollster::block_on(backend.list(1_000)).unwrap();
        assert_eq!(listing.subfolders, vec![(primary, "Holds".to_owned())]);
        assert!(backend.store().state.lock().unwrap().files.contains_key("Holds/notes.txt"));
    }

    #[test]
    fn opfs_staged_publish_reuses_staged_bytes_on_collision_and_cancels_before_write() {
        use super::super::{GalleryBackend, StagedGalleryFile};
        use layer_core::authored::{
            ImportDocumentExtras, ImportNoteRecord, ImportReportItem, ImportReportKind,
            ImportReportRecord, ImportStyleKind,
        };
        use layer_core::package::codec::PreparedPackage;
        use layer_core::{Document, DocumentNames, Editor, PortableId};
        use layer_ui::FingerprintWriter;
        use std::sync::atomic::AtomicBool;

        let backend = FolderGallery::with_memory_cache(AsyncMockOpfsStore::new());
        let mut doc = Document::new(
            PortableId::random(),
            320,
            240,
            DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        let layer_handle = doc.working.occurrence.unwrap();
        let layer_id = doc.artwork.occurrences.id(layer_handle).unwrap();
        doc.artwork
            .import_reports
            .insert(
                PortableId::random(),
                ImportReportRecord {
                    composition: doc.artwork.root,
                    source_name: "Poster.psd".into(),
                    items: vec![ImportReportItem {
                        kind: ImportReportKind::LayerStyle { style: ImportStyleKind::DropShadow },
                        layer_name: Some("Layer 1".into()),
                        occurrence_id: Some(layer_id),
                        hidden: false,
                        fonts: Vec::new(),
                    }],
                    extras: ImportDocumentExtras::default(),
                    has_saved_composite: false,
                },
            )
            .unwrap();
        doc.artwork
            .import_notes
            .insert(
                PortableId::random(),
                ImportNoteRecord {
                    occurrence: layer_handle,
                    items: vec![ImportReportKind::LayerStyle { style: ImportStyleKind::DropShadow }],
                },
            )
            .unwrap();
        let capture = Editor::new(doc).capture(1, Default::default()).unwrap();
        let cancel = AtomicBool::new(false);
        let prepared = PreparedPackage::prepare(&capture, None, &cancel).unwrap();
        let mut payload = Vec::new();
        prepared.write(&mut payload, &cancel).unwrap();

        let super::super::GalleryStageTarget { dir: stage_dir, stack } =
            pollster::block_on(backend.stage_dir(&FolderId::primary(), Some("WebStack"))).unwrap();
        assert!(stage_dir.is_none());
        let mut fp_writer = FingerprintWriter::new(std::io::sink());
        fp_writer.write_all(&payload).unwrap();
        let fp = fp_writer.finish();

        let mut staged = StagedGalleryFile::from_bytes(FolderId::primary(), stack, payload.clone());
        let mut raced = false;
        let saved = pollster::block_on(backend.publish_staged_file(&mut staged, "Poster", fp.clone(), &mut || {
            if !raced {
                raced = true;
                backend
                    .store()
                    .state
                    .lock()
                    .unwrap()
                    .files
                    .insert("WebStack/Poster.capy".into(), (b"occupant".to_vec(), 50));
            }
            Ok(())
        }))
        .unwrap();
        assert_eq!(saved.name, "Poster 2");
        assert_eq!(saved.id.entry.0, "WebStack/Poster 2.capy");

        let listing = pollster::block_on(backend.list(1_000)).unwrap();
        let published = listing
            .entries
            .iter()
            .find(|e| e.drawing.id == saved.id)
            .expect("published OPFS drawing listed");
        let (meta, _, _) = pollster::block_on(backend.read_thumbnail(&saved.id, published.drawing.modified_ms, published.drawing.bytes, crate::gallery::ThumbRead::WANTED)).unwrap().unwrap();
        assert_eq!((meta.canvas_size, meta.has_import_report, meta.has_import_notes), (Some([320, 240]), true, true));

        let mut cancelled_staged = StagedGalleryFile::from_bytes(FolderId::primary(), None, payload);
        let err = pollster::block_on(backend.publish_staged_file(
            &mut cancelled_staged,
            "NeverWritten",
            fp,
            &mut || Err(GalleryBackendError::Io("Cancelled".into())),
        ))
        .unwrap_err();
        assert!(matches!(err, GalleryBackendError::Io(_)));
        assert!(!backend.store().state.lock().unwrap().files.contains_key("NeverWritten.capy"));
    }

    #[test]
    fn opfs_listing_reports_importable_files_and_hides_others() {
        let backend = FolderGallery::with_memory_cache(AsyncMockOpfsStore::new());
        {
            let mut state = backend.store().state.lock().unwrap();
            for (path, bytes) in [
                ("Harbour.psd", b"8BPS".as_slice()),
                ("Poster.clip", b"CSFCHUNK"),
                ("WebStack/Leaf.png", b"\x89PNG"),
                ("notes.txt", b"words"),
                ("Workspace.zip", b"PK\x03\x04"),
            ] {
                state.files.insert(path.into(), (bytes.to_vec(), 50));
            }
        }
        let listing = pollster::block_on(backend.list(1_000)).unwrap();
        let mut names: Vec<_> = listing.importables.iter().map(|file| (file.id.entry.0.as_str(), file.stack.as_deref())).collect();
        names.sort();
        assert_eq!(names, vec![("Harbour.psd", None), ("Poster.clip", None), ("WebStack/Leaf.png", Some("WebStack"))]);
        assert!(listing.entries.is_empty());
        assert_eq!(listing.subfolders, vec![(FolderId::primary(), "WebStack".to_owned())]);
    }
}
