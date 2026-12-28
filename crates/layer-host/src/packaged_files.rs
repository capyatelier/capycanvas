use layer_ui::paper_library::sha256_hex;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, Weak};

pub const PACKAGED_MANIFEST_NAME: &str = "packaged-files.json";
pub const PACKAGED_MANIFEST_SCHEMA: u32 = 1;
pub const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackagedFileError {
    Unavailable,
    Missing,
    Corrupt,
}

impl std::fmt::Display for PackagedFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable => f.write_str("Packaged files are unavailable"),
            Self::Missing => f.write_str("Packaged file is missing"),
            Self::Corrupt => f.write_str("Packaged file failed verification"),
        }
    }
}

impl std::error::Error for PackagedFileError {}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct PackagedEntry {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct PackagedManifest {
    pub schema: u32,
    pub files: BTreeMap<String, PackagedEntry>,
}

pub fn validate_name(name: &str) -> Result<(), PackagedFileError> {
    if name.is_empty()
        || name.starts_with('/')
        || name.ends_with('/')
        || name.contains('\\')
        || name.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return Err(PackagedFileError::Missing);
    }
    if name.split('/').any(|seg| seg.is_empty() || seg == "." || seg == "..") {
        return Err(PackagedFileError::Missing);
    }
    Ok(())
}

fn is_lower_sha256(hex: &str) -> bool {
    hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn parse_manifest(bytes: &[u8]) -> Result<PackagedManifest, PackagedFileError> {
    let manifest: PackagedManifest =
        serde_json::from_slice(bytes).map_err(|_| PackagedFileError::Corrupt)?;
    if manifest.schema != PACKAGED_MANIFEST_SCHEMA {
        return Err(PackagedFileError::Corrupt);
    }
    for (name, entry) in &manifest.files {
        validate_name(name).map_err(|_| PackagedFileError::Corrupt)?;
        validate_name(&entry.path).map_err(|_| PackagedFileError::Corrupt)?;
        if !is_lower_sha256(&entry.sha256) {
            return Err(PackagedFileError::Corrupt);
        }
    }
    Ok(manifest)
}

pub fn verify_bytes(
    bytes: &[u8],
    expected_size: u64,
    expected_sha256: &str,
) -> Result<(), PackagedFileError> {
    if bytes.len() as u64 != expected_size {
        return Err(PackagedFileError::Corrupt);
    }
    if !is_lower_sha256(expected_sha256) || sha256_hex(bytes) != expected_sha256 {
        return Err(PackagedFileError::Corrupt);
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
pub trait PackagedSource: Send + Sync + 'static {
    fn read_manifest(&self) -> Result<Vec<u8>, PackagedFileError>;
    fn read_path(&self, path: &str, max_bytes: u64) -> Result<Vec<u8>, PackagedFileError>;
}

#[cfg(not(target_arch = "wasm32"))]
pub struct DirectoryPackagedSource {
    root: std::path::PathBuf,
}

#[cfg(not(target_arch = "wasm32"))]
impl DirectoryPackagedSource {
    pub fn new(root: std::path::PathBuf) -> Self {
        Self { root }
    }

    fn join_safe(&self, rel: &str) -> Result<std::path::PathBuf, PackagedFileError> {
        validate_name(rel)?;
        let mut path = self.root.clone();
        for segment in rel.split('/') {
            path.push(segment);
        }
        Ok(path)
    }

    fn read_file(
        path: &std::path::Path,
        max_bytes: u64,
        missing_error: PackagedFileError,
    ) -> Result<Vec<u8>, PackagedFileError> {
        use std::io::Read;
        let file = std::fs::File::open(path).map_err(|err| match err.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => missing_error,
            _ => PackagedFileError::Unavailable,
        })?;
        let meta = file.metadata().map_err(|_| PackagedFileError::Unavailable)?;
        if !meta.is_file() {
            return Err(PackagedFileError::Corrupt);
        }
        if meta.len() > max_bytes {
            return Err(PackagedFileError::Corrupt);
        }
        let mut buf = Vec::with_capacity(meta.len().min(max_bytes) as usize);
        file.take(max_bytes.saturating_add(1))
            .read_to_end(&mut buf)
            .map_err(|_| PackagedFileError::Unavailable)?;
        if buf.len() as u64 > max_bytes {
            return Err(PackagedFileError::Corrupt);
        }
        Ok(buf)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl PackagedSource for DirectoryPackagedSource {
    fn read_manifest(&self) -> Result<Vec<u8>, PackagedFileError> {
        let path = self.root.join(PACKAGED_MANIFEST_NAME);
        Self::read_file(&path, MAX_MANIFEST_BYTES, PackagedFileError::Unavailable)
    }

    fn read_path(&self, rel: &str, max_bytes: u64) -> Result<Vec<u8>, PackagedFileError> {
        let path = self.join_safe(rel)?;
        Self::read_file(&path, max_bytes, PackagedFileError::Missing)
    }
}

#[cfg(target_arch = "wasm32")]
mod web {
    use super::PackagedFileError;
    use wasm_bindgen::JsCast;
    use wasm_bindgen::prelude::*;

    pub struct WebPackagedClient(JsValue);

    unsafe impl Send for WebPackagedClient {}
    unsafe impl Sync for WebPackagedClient {}

    impl WebPackagedClient {
        pub fn new(client: JsValue) -> Option<Self> {
            (!client.is_undefined() && !client.is_null()).then_some(Self(client))
        }

        fn map_error(error: JsValue) -> PackagedFileError {
            let code = js_sys::Reflect::get(&error, &"code".into())
                .ok()
                .and_then(|v| v.as_string());
            match code.as_deref() {
                Some("missing") => PackagedFileError::Missing,
                Some("corrupt") => PackagedFileError::Corrupt,
                _ => PackagedFileError::Unavailable,
            }
        }

        async fn call_bytes(
            &self,
            method: &str,
            args: &js_sys::Array,
        ) -> Result<Vec<u8>, PackagedFileError> {
            let func: js_sys::Function = js_sys::Reflect::get(&self.0, &method.into())
                .and_then(JsCast::dyn_into)
                .map_err(|_| PackagedFileError::Unavailable)?;
            let promise: js_sys::Promise = func
                .apply(&self.0, args)
                .and_then(JsCast::dyn_into)
                .map_err(Self::map_error)?;
            let value = wasm_bindgen_futures::JsFuture::from(promise)
                .await
                .map_err(Self::map_error)?;
            let array = js_sys::Uint8Array::new(&value);
            Ok(array.to_vec())
        }

        pub async fn read_manifest(&self) -> Result<Vec<u8>, PackagedFileError> {
            self.call_bytes("readManifestBytes", &js_sys::Array::new())
                .await
        }

        pub fn call(&self, method: &str, args: &js_sys::Array) -> Option<JsValue> {
            let func: js_sys::Function = js_sys::Reflect::get(&self.0, &method.into()).and_then(JsCast::dyn_into).ok()?;
            func.apply(&self.0, args).ok()
        }

        pub async fn wait_before_retry(&self) {
            let Some(pause) = self.call("waitBeforeRetry", &js_sys::Array::new()).and_then(|pause| pause.dyn_into::<js_sys::Promise>().ok()) else { return };
            let _ = wasm_bindgen_futures::JsFuture::from(pause).await;
        }

        pub async fn read_path(
            &self,
            path: &str,
            size: u64,
            sha256: &str,
        ) -> Result<Vec<u8>, PackagedFileError> {
            let args = js_sys::Array::of3(
                &JsValue::from_str(path),
                &JsValue::from_f64(size as f64),
                &JsValue::from_str(sha256),
            );
            self.call_bytes("readPath", &args).await
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct NativePackagedClient(Arc<dyn PackagedSource>);

#[cfg(not(target_arch = "wasm32"))]
impl NativePackagedClient {
    async fn read_manifest(&self) -> Result<Vec<u8>, PackagedFileError> {
        self.0.read_manifest()
    }

    async fn read_path(
        &self,
        path: &str,
        size: u64,
        _sha256: &str,
    ) -> Result<Vec<u8>, PackagedFileError> {
        self.0.read_path(path, size)
    }
}

struct PackagedFilesInner {
    #[cfg(not(target_arch = "wasm32"))]
    source: NativePackagedClient,
    #[cfg(target_arch = "wasm32")]
    source: web::WebPackagedClient,
    manifest: Mutex<Option<Arc<PackagedManifest>>>,
    live: Mutex<HashMap<String, Weak<[u8]>>>,
}

#[derive(Clone)]
pub struct PackagedFiles {
    inner: Arc<PackagedFilesInner>,
}

impl PackagedFiles {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_directory(root: std::path::PathBuf) -> Self {
        Self::from_source(Arc::new(DirectoryPackagedSource::new(root)))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_source(source: Arc<dyn PackagedSource>) -> Self {
        Self {
            inner: Arc::new(PackagedFilesInner {
                source: NativePackagedClient(source),
                manifest: Mutex::new(None),
                live: Mutex::new(HashMap::new()),
            }),
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub fn browser(client: wasm_bindgen::JsValue) -> Option<Self> {
        let source = web::WebPackagedClient::new(client)?;
        Some(Self {
            inner: Arc::new(PackagedFilesInner {
                source,
                manifest: Mutex::new(None),
                live: Mutex::new(HashMap::new()),
            }),
        })
    }

    fn cached_bytes(&self, name: &str) -> Option<Arc<[u8]>> {
        let guard = self.inner.live.lock().ok()?;
        guard.get(name).and_then(Weak::upgrade)
    }

    fn remember_bytes(&self, name: &str, bytes: &Arc<[u8]>) {
        if let Ok(mut guard) = self.inner.live.lock() {
            guard.retain(|_, weak| weak.strong_count() > 0);
            guard.insert(name.to_owned(), Arc::downgrade(bytes));
        }
    }

    fn cached_manifest(&self) -> Option<Arc<PackagedManifest>> {
        self.inner.manifest.lock().ok()?.clone()
    }

    fn store_manifest(&self, manifest: Arc<PackagedManifest>) {
        if let Ok(mut guard) = self.inner.manifest.lock() {
            *guard = Some(manifest);
        }
    }

    pub async fn read_late(&self, name: &str) -> Option<Arc<[u8]>> {
        let read = self.read(name).await.ok();
        #[cfg(target_arch = "wasm32")]
        if read.is_none() { self.inner.source.wait_before_retry().await; }
        read
    }

    #[cfg(target_arch = "wasm32")]
    pub fn retry_now(&self) { self.inner.source.call("retryNow", &js_sys::Array::new()); }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn retry_now(&self) {}

    #[cfg(target_arch = "wasm32")]
    pub fn start_background(&self, first: Vec<String>) {
        let first: js_sys::Array = first.into_iter().map(wasm_bindgen::JsValue::from).collect();
        self.inner.source.call("startBackground", &js_sys::Array::of1(&first));
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_background(&self, _first: Vec<String>) {}

    pub async fn read(&self, name: &str) -> Result<Arc<[u8]>, PackagedFileError> {
        validate_name(name)?;
        if let Some(bytes) = self.cached_bytes(name) {
            return Ok(bytes);
        }
        let manifest = match self.cached_manifest() {
            Some(manifest) => manifest,
            None => {
                let raw = self.inner.source.read_manifest().await?;
                let parsed = Arc::new(parse_manifest(&raw)?);
                self.store_manifest(Arc::clone(&parsed));
                parsed
            }
        };
        let entry = manifest.files.get(name).ok_or(PackagedFileError::Missing)?;
        let raw = self
            .inner
            .source
            .read_path(&entry.path, entry.size, &entry.sha256)
            .await?;
        verify_bytes(&raw, entry.size, &entry.sha256)?;
        let bytes: Arc<[u8]> = Arc::from(raw);
        self.remember_bytes(name, &bytes);
        Ok(bytes)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "capy-packaged-files-{label}-{}-{unique}",
                std::process::id()
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn write_manifest(dir: &std::path::Path, entries: &[(&str, &str, &[u8])]) {
        let mut map = serde_json::Map::new();
        for &(name, rel, bytes) in entries {
            let mut obj = serde_json::Map::new();
            obj.insert("path".into(), serde_json::Value::String(rel.into()));
            obj.insert("size".into(), serde_json::Value::from(bytes.len() as u64));
            obj.insert("sha256".into(), serde_json::Value::String(sha256_hex(bytes)));
            map.insert(name.into(), serde_json::Value::Object(obj));
        }
        let doc = serde_json::json!({
            "schema": 1,
            "files": map,
        });
        std::fs::write(dir.join(PACKAGED_MANIFEST_NAME), serde_json::to_vec(&doc).unwrap())
            .unwrap();
    }

    struct CountingSource {
        inner: DirectoryPackagedSource,
        manifest_reads: AtomicUsize,
        file_reads: AtomicUsize,
    }

    impl PackagedSource for CountingSource {
        fn read_manifest(&self) -> Result<Vec<u8>, PackagedFileError> {
            self.manifest_reads.fetch_add(1, Ordering::SeqCst);
            self.inner.read_manifest()
        }

        fn read_path(&self, path: &str, max_bytes: u64) -> Result<Vec<u8>, PackagedFileError> {
            self.file_reads.fetch_add(1, Ordering::SeqCst);
            self.inner.read_path(path, max_bytes)
        }
    }

    #[test]
    fn packaged_files_does_no_io_at_startup_and_drops_bytes_when_unused() {
        let dir = TempDir::new("lazy-weak");
        let payload = b"hello packaged bytes";
        std::fs::create_dir_all(dir.0.join("fonts")).unwrap();
        std::fs::write(dir.0.join("fonts/sample.woff2"), payload).unwrap();
        write_manifest(&dir.0, &[("fonts/sample.woff2", "fonts/sample.woff2", payload)]);

        let source = Arc::new(CountingSource {
            inner: DirectoryPackagedSource::new(dir.0.clone()),
            manifest_reads: AtomicUsize::new(0),
            file_reads: AtomicUsize::new(0),
        });
        let files = PackagedFiles::from_source(source.clone());

        assert_eq!(source.manifest_reads.load(Ordering::SeqCst), 0);
        assert_eq!(source.file_reads.load(Ordering::SeqCst), 0);

        let first = pollster::block_on(files.read("fonts/sample.woff2")).unwrap();
        assert_eq!(&*first, payload);
        assert_eq!(source.manifest_reads.load(Ordering::SeqCst), 1);
        assert_eq!(source.file_reads.load(Ordering::SeqCst), 1);

        let second = pollster::block_on(files.read("fonts/sample.woff2")).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(source.file_reads.load(Ordering::SeqCst), 1);

        let weak = Arc::downgrade(&first);
        drop(first);
        drop(second);
        assert!(weak.upgrade().is_none());

        let reloaded = pollster::block_on(files.read("fonts/sample.woff2")).unwrap();
        assert_eq!(&*reloaded, payload);
        assert_eq!(source.manifest_reads.load(Ordering::SeqCst), 1);
        assert_eq!(source.file_reads.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn missing_damaged_and_invalid_packaged_files_return_ordinary_errors() {
        let empty = TempDir::new("empty");
        let absent = PackagedFiles::from_directory(empty.0.clone());
        assert_eq!(pollster::block_on(absent.read("credits.json")), Err(PackagedFileError::Unavailable));

        let dir = TempDir::new("errors");
        let good = b"{\"schema\":1}";
        let wrong_bytes = b"{\"schema\":2}";
        let extra_bytes = b"{\"schema\":1}extra";
        std::fs::write(dir.0.join("good.json"), good).unwrap();
        std::fs::write(dir.0.join("corrupt-hash.json"), wrong_bytes).unwrap();
        std::fs::write(dir.0.join("corrupt-size.json"), extra_bytes).unwrap();
        write_manifest(
            &dir.0,
            &[
                ("good.json", "good.json", good),
                ("missing.json", "missing.json", good),
                ("corrupt-hash.json", "corrupt-hash.json", good),
                ("corrupt-size.json", "corrupt-size.json", good),
            ],
        );

        let files = PackagedFiles::from_directory(dir.0.clone());
        assert_eq!(pollster::block_on(files.read("good.json")).unwrap().as_ref(), good);
        assert_eq!(pollster::block_on(files.read("unknown.json")), Err(PackagedFileError::Missing));
        assert_eq!(pollster::block_on(files.read("missing.json")), Err(PackagedFileError::Missing));
        assert_eq!(pollster::block_on(files.read("corrupt-hash.json")), Err(PackagedFileError::Corrupt));
        assert_eq!(pollster::block_on(files.read("corrupt-size.json")), Err(PackagedFileError::Corrupt));
        for bad_name in ["", "/abs", "../escape", "a/../b", "a\\b", "dir/"] {
            assert_eq!(pollster::block_on(files.read(bad_name)), Err(PackagedFileError::Missing));
        }
    }

    #[test]
    fn corrupt_or_traversal_manifest_is_rejected() {
        assert_eq!(parse_manifest(b"not json"), Err(PackagedFileError::Corrupt));
        assert_eq!(
            parse_manifest(br#"{"schema":2,"files":{}}"#),
            Err(PackagedFileError::Corrupt)
        );
        let bad_path = serde_json::json!({
            "schema": 1,
            "files": {
                "credits.json": {
                    "path": "../secret",
                    "size": 4,
                    "sha256": sha256_hex(b"abcd"),
                }
            }
        });
        assert_eq!(
            parse_manifest(&serde_json::to_vec(&bad_path).unwrap()),
            Err(PackagedFileError::Corrupt)
        );
    }
}
