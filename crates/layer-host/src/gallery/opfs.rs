use super::GalleryBackendError;

pub fn safari_eviction_risk(user_agent: &str, standalone: bool, persisted: bool) -> bool {
    if persisted || standalone { return false; }
    let ua = user_agent.to_ascii_lowercase();
    ua.contains("safari")
        && !ua.contains("chrome") && !ua.contains("chromium") && !ua.contains("crios")
        && !ua.contains("fxios") && !ua.contains("firefox") && !ua.contains("edg")
}

pub fn map_opfs_error(detail: String, name: &str) -> GalleryBackendError {
    let lower = detail.to_ascii_lowercase();
    if lower.contains("quota") || lower.contains("no space") || lower.contains("disk full")
        || detail == layer_core::package::storage_budget::STORAGE_UNAVAILABLE
    {
        GalleryBackendError::DiskFull { name: name.to_owned(), detail }
    } else if lower.contains("already exists") || lower.contains("alreadyexists") {
        GalleryBackendError::AlreadyExists(detail)
    } else if lower.contains("not found") || lower.contains("notfound") {
        GalleryBackendError::NotFound(detail)
    } else {
        GalleryBackendError::Io(detail)
    }
}

#[cfg(target_arch = "wasm32")]
pub use wasm::{OpfsGalleryBackend, OpfsStore};

#[cfg(target_arch = "wasm32")]
mod wasm {
    use super::{map_opfs_error, safari_eviction_risk};
    use crate::gallery::folder::FolderGallery;
    use crate::gallery::{
        GalleryBackendError, GalleryFuture, GalleryStore, OpenedGalleryFile, StoreEntry,
        StoreFolder, StoreRead, StoreWriteMeta, WriteFn, flat_entries_in_dir, ready, split_rel,
    };
    use layer_ui::gallery::{
        FileObservation, FolderId, FolderRole, GalleryAccessState, GalleryFolderKind,
    };
    use layer_ui::{DestinationFingerprint, FingerprintWriter};
    use serde::Deserialize;
    use serde_json::json;
    use std::cell::{Cell, RefCell};
    use std::io::Write;
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::JsFuture;

    const BROWSER_FOLDER_NAME: &str = "Browser storage";

    #[derive(Deserialize)]
    struct RawListReply { entries: Vec<RawEntry> }

    #[derive(Deserialize, Clone)]
    struct RawEntry { path: String, directory: bool, size: u64, modified_ms: u64 }

    #[derive(Deserialize)]
    struct RawWriteReply { size: u64, modified_ms: u64 }

    pub struct OpfsStore {
        persisted: Cell<Option<bool>>,
        scan_cache: RefCell<Option<Vec<RawEntry>>>,
    }

    impl Default for OpfsStore {
        fn default() -> Self { Self::new() }
    }

    impl OpfsStore {
        pub fn new() -> Self { Self { persisted: Cell::new(None), scan_cache: RefCell::new(None) } }

        async fn ensure_persisted(&self) {
            if self.persisted.get().is_none() {
                self.persisted.set(Some(request_storage_persist().await));
            }
        }

        fn access_state(&self) -> GalleryAccessState {
            let (ua, standalone) = browser_environment();
            if safari_eviction_risk(&ua, standalone, self.persisted.get().unwrap_or(true)) {
                GalleryAccessState::SafariEvictionRisk
            } else {
                GalleryAccessState::Ready
            }
        }

        fn ensure_primary(folder: &FolderId) -> Result<(), GalleryBackendError> {
            if folder == &FolderId::primary() { Ok(()) } else { Err(GalleryBackendError::Unreachable("Drawings folder is unavailable".into())) }
        }

        async fn list_raw(&self) -> Result<Vec<RawEntry>, GalleryBackendError> {
            let value = layer_web_store::call("gallery-list", json!({}), None).await
                .map_err(|e| map_opfs_error(e, BROWSER_FOLDER_NAME))?;
            let reply: RawListReply = serde_wasm_bindgen::from_value(value).map_err(|e| GalleryBackendError::Io(e.to_string()))?;
            Ok(reply.entries)
        }

        async fn read_raw(&self, path: &str) -> Result<(Vec<u8>, u64), GalleryBackendError> {
            let value = layer_web_store::call("gallery-read", json!({ "path": path }), None).await
                .map_err(|e| map_opfs_error(e, path))?;
            let buffers = js_sys::Reflect::get(&value, &JsValue::from_str("buffers")).ok()
                .map(|b| js_sys::Array::from(&b)).unwrap_or_default();
            let array: js_sys::Uint8Array = buffers.get(0).dyn_into()
                .map_err(|_| GalleryBackendError::Io("Missing gallery read buffer".into()))?;
            let modified_ms = js_sys::Reflect::get(&value, &JsValue::from_str("modified_ms")).ok()
                .and_then(|v| v.as_f64()).map_or(0, |v| v.max(0.0) as u64);
            Ok((array.to_vec(), modified_ms))
        }

        async fn write_raw(&self, path: &str, bytes: &[u8], no_replace: bool) -> Result<RawWriteReply, GalleryBackendError> {
            self.ensure_persisted().await;
            let value = layer_web_store::call("gallery-write", json!({ "path": path, "no_replace": no_replace }), Some(bytes))
                .await.map_err(|e| map_opfs_error(e, path))?;
            serde_wasm_bindgen::from_value(value).map_err(|e| GalleryBackendError::Io(e.to_string()))
        }

        async fn rpc_mut(&self, op: &str, meta: serde_json::Value, name: &str) -> Result<(), GalleryBackendError> {
            self.ensure_persisted().await;
            layer_web_store::call(op, meta, None).await.map(|_| ()).map_err(|e| map_opfs_error(e, name))
        }
    }

    impl GalleryStore for OpfsStore {
        fn folders(&self) -> Vec<StoreFolder> {
            vec![StoreFolder {
                id: FolderId::primary(), role: FolderRole::Primary,
                kind: GalleryFolderKind::Browser, initial_access: self.access_state(),
            }]
        }

        fn case_insensitive(&self) -> bool { false }
        fn end_list(&self, _folder: &FolderId) { *self.scan_cache.borrow_mut() = None; }

        fn probe_access<'a>(&'a self, folder: &'a FolderId) -> GalleryFuture<'a, GalleryAccessState> {
            ready(if Self::ensure_primary(folder).is_ok() { self.access_state() } else { GalleryAccessState::Unreachable })
        }

        fn begin_list<'a>(&'a self, folder: &'a FolderId) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
            Box::pin(async move {
                Self::ensure_primary(folder)?;
                *self.scan_cache.borrow_mut() = Some(self.list_raw().await?);
                Ok(())
            })
        }

        fn list<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<Vec<StoreEntry>, GalleryBackendError>> {
            Box::pin(async move {
                Self::ensure_primary(folder)?;
                let raw = match self.scan_cache.borrow().clone() {
                    Some(list) => list,
                    None => self.list_raw().await?,
                };
                let flat: Vec<(&str, bool, u64, u64)> = raw.iter().map(|e| (e.path.as_str(), e.directory, e.modified_ms, e.size)).collect();
                Ok(flat_entries_in_dir(&flat, rel_dir))
            })
        }

        fn open_read<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str) -> GalleryFuture<'a, Result<StoreRead, GalleryBackendError>> {
            Box::pin(async move {
                Self::ensure_primary(folder)?;
                Ok(StoreRead::Bytes(self.read_raw(rel_path).await?.0))
            })
        }

        fn open_gallery_file<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str) -> GalleryFuture<'a, Result<OpenedGalleryFile, GalleryBackendError>> {
            Box::pin(async move {
                Self::ensure_primary(folder)?;
                let (bytes, modified_ms) = self.read_raw(rel_path).await?;
                let len = bytes.len() as u64;
                Ok(OpenedGalleryFile {
                    name: split_rel(rel_path).1.to_owned(),
                    uri: format!("opfs://capy-gallery/{rel_path}"),
                    local_path: None, bytes_data: Some(bytes), modified_ms, bytes: len,
                })
            })
        }

        fn write_new<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, write: WriteFn<'a>) -> GalleryFuture<'a, Result<StoreWriteMeta, GalleryBackendError>> {
            let encoded = serialize_write(write);
            Box::pin(async move {
                Self::ensure_primary(folder)?;
                let (bytes, fingerprint) = encoded?;
                let reply = self.write_raw(rel_path, &bytes, true).await?;
                Ok(StoreWriteMeta { fingerprint, modified_ms: reply.modified_ms, bytes: reply.size, local_path: None })
            })
        }

        fn replace_checked<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, expected: Option<&'a DestinationFingerprint>, write: WriteFn<'a>) -> GalleryFuture<'a, Result<StoreWriteMeta, GalleryBackendError>> {
            let encoded = serialize_write(write);
            Box::pin(async move {
                Self::ensure_primary(folder)?;
                if let Some(expected_fp) = expected {
                    match self.observe_file(folder, rel_path, Some(expected_fp)).await {
                        FileObservation::Present(actual) if actual == *expected_fp => {}
                        FileObservation::Missing => {}
                        FileObservation::Present(_) => return Err(GalleryBackendError::AlreadyExists("Conflict".into())),
                        FileObservation::Unreadable => return Err(GalleryBackendError::Unreachable("Drawings folder can't be reached".into())),
                    }
                }
                let (bytes, fingerprint) = encoded?;
                let reply = self.write_raw(rel_path, &bytes, false).await?;
                Ok(StoreWriteMeta { fingerprint, modified_ms: reply.modified_ms, bytes: reply.size, local_path: None })
            })
        }

        fn rename_no_replace<'a>(&'a self, folder: &'a FolderId, from_rel: &'a str, to_rel: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
            Box::pin(async move {
                Self::ensure_primary(folder)?;
                self.rpc_mut("gallery-rename", json!({ "from": from_rel, "to": to_rel, "no_replace": true }), to_rel).await
            })
        }

        fn remove<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, recursive: bool) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
            Box::pin(async move {
                Self::ensure_primary(folder)?;
                layer_web_store::call("gallery-remove", json!({ "path": rel_path, "recursive": recursive }), None)
                    .await.map(|_| ()).map_err(|e| map_opfs_error(e, rel_path))
            })
        }

        fn mkdir<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
            Box::pin(async move {
                Self::ensure_primary(folder)?;
                self.rpc_mut("gallery-mkdir", json!({ "path": rel_dir }), rel_dir).await
            })
        }
    }

    pub type OpfsGalleryBackend = FolderGallery<OpfsStore>;

    impl OpfsGalleryBackend {
        pub fn new() -> Self { FolderGallery::with_memory_cache(OpfsStore::new()) }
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

    async fn request_storage_persist() -> bool {
        let Some(window) = web_sys::window() else { return false };
        let Ok(storage) = js_sys::Reflect::get(&window.navigator(), &JsValue::from_str("storage")) else { return false };
        let Ok(func) = js_sys::Reflect::get(&storage, &JsValue::from_str("persist")).and_then(|v| v.dyn_into::<js_sys::Function>()) else { return false };
        let Ok(promise) = func.call0(&storage).and_then(|v| v.dyn_into::<js_sys::Promise>()) else { return false };
        JsFuture::from(promise).await.ok().and_then(|v| v.as_bool()).unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn opfs_error_maps_quota_and_collisions() {
        assert!(matches!(map_opfs_error("QuotaExceededError: Storage full".into(), "Art"), GalleryBackendError::DiskFull { .. }));
        assert!(matches!(map_opfs_error("Gallery entry already exists".into(), "Art"), GalleryBackendError::AlreadyExists(_)));
        assert!(matches!(map_opfs_error("NotFoundError".into(), "Art"), GalleryBackendError::NotFound(_)));
    }
}
