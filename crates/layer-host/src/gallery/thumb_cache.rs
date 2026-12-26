use super::{
    CachedThumbnail, GalleryFuture, GalleryThread, ThumbImage, ThumbMeta, entry_cache_hash, ready,
};
use layer_core::package::preview::MAX_PREVIEW_BYTES;
#[cfg(not(target_arch = "wasm32"))]
use layer_core::package::session_store::{atomic_replace, read_bounded};
use layer_ui::gallery::GalleryRef;
use std::collections::BTreeMap;
#[cfg(not(target_arch = "wasm32"))]
use std::fs;
#[cfg(not(target_arch = "wasm32"))]
use std::io::Read;
use std::ops::RangeInclusive;
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
#[cfg(not(target_arch = "wasm32"))]
use std::time::SystemTime;

pub const MAX_THUMBNAIL_CACHE_BYTES: u64 = 512 * 1024 * 1024;
pub(crate) const THUMB_HEADER_BYTES: usize = 13;
pub(crate) const MAX_CACHE_FILE_BYTES: u64 = (THUMB_HEADER_BYTES + MAX_PREVIEW_BYTES) as u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThumbCacheWrite { Stored, Full, Failed }

const PNG_MAGIC: &[u8; 4] = b"CTH2";
const JPEG_MAGIC: &[u8; 4] = b"CTJ1";
const THUMB_FLAG_IMPORT_REPORT: u8 = 1 << 0;
const THUMB_FLAG_IMPORT_NOTES: u8 = 1 << 1;
const RECENCY_SAVE_INTERVAL_MS: u64 = 60 * 60 * 1000;

fn now_ms() -> u64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_millis() as u64)
    }
    #[cfg(target_arch = "wasm32")]
    {
        js_sys::Date::now().max(0.0) as u64
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct EntryKey {
    id: u64,
    modified_ms: u64,
    bytes: u64,
}

impl EntryKey {
    fn new(id: &GalleryRef, modified_ms: u64, bytes: u64) -> Self {
        Self { id: entry_cache_hash(id), modified_ms, bytes }
    }

    fn versions(id: u64) -> RangeInclusive<Self> {
        Self { id, modified_ms: 0, bytes: 0 }..=Self { id, modified_ms: u64::MAX, bytes: u64::MAX }
    }

    fn parse(name: &str) -> Option<Self> {
        let mut parts = name.strip_suffix(".thumb")?.splitn(3, '_');
        Some(Self {
            id: u64::from_str_radix(parts.next()?, 16).ok()?,
            modified_ms: parts.next()?.parse().ok()?,
            bytes: parts.next()?.parse().ok()?,
        })
    }

    fn file_name(&self) -> String {
        format!("{:016x}_{}_{}.thumb", self.id, self.modified_ms, self.bytes)
    }
}

#[derive(Debug)]
struct Entry {
    len: u64,
    meta: ThumbMeta,
    used: u64,
    saved_use_ms: u64,
}

#[derive(Debug, Default)]
struct Index {
    entries: BTreeMap<EntryKey, Entry>,
    by_use: BTreeMap<u64, EntryKey>,
    bytes: u64,
    clock: u64,
}

impl Index {
    fn from_stored(entries: Vec<StoredThumbEntry>) -> (Self, Vec<String>) {
        let mut found = Vec::new();
        let mut corrupt = Vec::new();
        for entry in entries {
            let Some(key) = EntryKey::parse(&entry.name) else { continue };
            if entry.len <= MAX_CACHE_FILE_BYTES
                && let Some((meta, _)) = parse_header(&entry.header)
            {
                found.push((entry.modified_ms, key, entry.len, meta));
            } else {
                corrupt.push(entry.name);
            }
        }
        found.sort_by_key(|&(saved_use_ms, key, ..)| (saved_use_ms, key));
        let mut index = Self::default();
        for (saved_use_ms, key, len, meta) in found {
            index.insert(key, len, meta, saved_use_ms);
        }
        (index, corrupt)
    }

    fn insert(&mut self, key: EntryKey, len: u64, meta: ThumbMeta, saved_use_ms: u64) {
        self.remove(&key);
        self.clock += 1;
        self.by_use.insert(self.clock, key);
        self.bytes += len;
        self.entries.insert(key, Entry { len, meta, used: self.clock, saved_use_ms });
    }

    fn remove(&mut self, key: &EntryKey) {
        if let Some(entry) = self.entries.remove(key) {
            self.by_use.remove(&entry.used);
            self.bytes -= entry.len;
        }
    }

    fn use_entry(&mut self, key: &EntryKey, now: u64) -> bool {
        let Some(entry) = self.entries.get_mut(key) else { return false };
        self.by_use.remove(&entry.used);
        self.clock += 1;
        entry.used = self.clock;
        self.by_use.insert(self.clock, *key);
        let save = now.saturating_sub(entry.saved_use_ms) >= RECENCY_SAVE_INTERVAL_MS;
        if save {
            entry.saved_use_ms = now;
        }
        save
    }

    fn latest_key(&self, id: &GalleryRef) -> Option<EntryKey> {
        self.entries
            .range(EntryKey::versions(entry_cache_hash(id)))
            .max_by_key(|(_, entry)| entry.used)
            .map(|(key, _)| *key)
    }

    fn versions(&self, id: u64) -> Vec<EntryKey> {
        self.entries.range(EntryKey::versions(id)).map(|(key, _)| *key).collect()
    }

    fn fits_without_eviction(&self, key: EntryKey, len: u64, max_bytes: u64) -> bool {
        let replaced: u64 = self.entries.range(EntryKey::versions(key.id)).map(|(_, e)| e.len).sum();
        self.bytes.saturating_sub(replaced).saturating_add(len) <= max_bytes
    }

    fn record_put(&mut self, key: EntryKey, len: u64, meta: ThumbMeta, saved_use_ms: u64, max_bytes: u64, evict: bool) -> Option<Vec<EntryKey>> {
        if !evict && !self.fits_without_eviction(key, len, max_bytes) { return None; }
        let mut removed: Vec<EntryKey> = self.versions(key.id).into_iter().filter(|other| *other != key).collect();
        for other in &removed { self.remove(other); }
        self.insert(key, len, meta, saved_use_ms);
        while evict && self.bytes > max_bytes && let Some(&victim) = self.by_use.values().find(|&&victim| victim != key) {
            self.remove(&victim);
            removed.push(victim);
        }
        Some(removed)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredThumbEntry {
    pub name: String,
    pub len: u64,
    pub modified_ms: u64,
    pub header: Vec<u8>,
}

pub trait ThumbCacheStore: GalleryThread {
    fn list(&self) -> GalleryFuture<'_, Result<Vec<StoredThumbEntry>, String>>;
    fn read<'a>(&'a self, name: &'a str) -> GalleryFuture<'a, Result<Option<Vec<u8>>, String>>;
    fn write<'a>(&'a self, name: &'a str, bytes: &'a [u8]) -> GalleryFuture<'a, Result<u64, String>>;
    fn remove<'a>(&'a self, name: &'a str) -> GalleryFuture<'a, Result<(), String>>;
    fn touch<'a>(&'a self, name: &'a str) -> GalleryFuture<'a, Result<(), String>>;
}

#[cfg(not(target_arch = "wasm32"))]
struct FsThumbStore {
    root: PathBuf,
}

#[cfg(not(target_arch = "wasm32"))]
impl FsThumbStore {
    fn new(root: PathBuf) -> Self {
        Self { root }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl ThumbCacheStore for FsThumbStore {
    fn list(&self) -> GalleryFuture<'_, Result<Vec<StoredThumbEntry>, String>> {
        let mut out = Vec::new();
        if let Ok(entries) = fs::read_dir(&self.root) {
            for entry in entries.flatten() {
                let Some(name) = entry.file_name().to_str().map(str::to_owned) else { continue };
                if !name.ends_with(".thumb") {
                    continue;
                }
                let (len, modified_ms, header) = match entry.metadata() {
                    Ok(info) if info.is_file() => {
                        let mut buf = [0u8; THUMB_HEADER_BYTES];
                        let ok = fs::File::open(entry.path())
                            .and_then(|mut file| file.read_exact(&mut buf))
                            .is_ok();
                        let modified_ms = info
                            .modified()
                            .ok()
                            .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
                            .map_or(0, |duration| duration.as_millis() as u64);
                        (info.len(), modified_ms, if ok { buf.to_vec() } else { Vec::new() })
                    }
                    _ => (u64::MAX, 0, Vec::new()),
                };
                out.push(StoredThumbEntry { name, len, modified_ms, header });
            }
        }
        ready(Ok(out))
    }

    fn read<'a>(&'a self, name: &'a str) -> GalleryFuture<'a, Result<Option<Vec<u8>>, String>> {
        let path = self.root.join(name);
        let result = match read_bounded(&path, MAX_CACHE_FILE_BYTES) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(_) if !path.exists() => Ok(None),
            Err(error) => Err(error),
        };
        ready(result)
    }

    fn write<'a>(&'a self, name: &'a str, bytes: &'a [u8]) -> GalleryFuture<'a, Result<u64, String>> {
        let result = atomic_replace(&self.root.join(name), bytes).map(|()| now_ms());
        ready(result)
    }

    fn remove<'a>(&'a self, name: &'a str) -> GalleryFuture<'a, Result<(), String>> {
        let _ = fs::remove_file(self.root.join(name));
        ready(Ok(()))
    }

    fn touch<'a>(&'a self, name: &'a str) -> GalleryFuture<'a, Result<(), String>> {
        let _ = fs::File::options()
            .write(true)
            .open(self.root.join(name))
            .and_then(|file| file.set_modified(SystemTime::now()));
        ready(Ok(()))
    }
}

#[derive(Default)]
pub struct MemoryThumbStore {
    files: Mutex<BTreeMap<String, (Vec<u8>, u64)>>,
    clock: Mutex<u64>,
}

impl MemoryThumbStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn next_ms(&self) -> u64 {
        let mut clock = self.clock.lock().unwrap();
        *clock += 1;
        *clock
    }
}

impl ThumbCacheStore for MemoryThumbStore {
    fn list(&self) -> GalleryFuture<'_, Result<Vec<StoredThumbEntry>, String>> {
        let entries = self
            .files
            .lock()
            .unwrap()
            .iter()
            .map(|(name, (bytes, modified_ms))| StoredThumbEntry {
                name: name.clone(),
                len: bytes.len() as u64,
                modified_ms: *modified_ms,
                header: bytes[..bytes.len().min(THUMB_HEADER_BYTES)].to_vec(),
            })
            .collect();
        ready(Ok(entries))
    }

    fn read<'a>(&'a self, name: &'a str) -> GalleryFuture<'a, Result<Option<Vec<u8>>, String>> {
        let bytes = self.files.lock().unwrap().get(name).map(|(bytes, _)| bytes.clone());
        ready(Ok(bytes))
    }

    fn write<'a>(&'a self, name: &'a str, bytes: &'a [u8]) -> GalleryFuture<'a, Result<u64, String>> {
        let modified_ms = self.next_ms();
        self.files.lock().unwrap().insert(name.to_owned(), (bytes.to_vec(), modified_ms));
        ready(Ok(modified_ms))
    }

    fn remove<'a>(&'a self, name: &'a str) -> GalleryFuture<'a, Result<(), String>> {
        self.files.lock().unwrap().remove(name);
        ready(Ok(()))
    }

    fn touch<'a>(&'a self, name: &'a str) -> GalleryFuture<'a, Result<(), String>> {
        let modified_ms = self.next_ms();
        if let Some(entry) = self.files.lock().unwrap().get_mut(name) {
            entry.1 = modified_ms;
        }
        ready(Ok(()))
    }
}

#[derive(Clone)]
pub struct ThumbnailCache {
    store: Arc<dyn ThumbCacheStore>,
    max_bytes: u64,
    index: Arc<Mutex<Option<Index>>>,
}

impl std::fmt::Debug for ThumbnailCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThumbnailCache").field("max_bytes", &self.max_bytes).finish()
    }
}

impl ThumbnailCache {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(root: PathBuf) -> Self {
        Self::with_limit(root, MAX_THUMBNAIL_CACHE_BYTES)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_limit(root: PathBuf, max_bytes: u64) -> Self {
        Self::with_store_limit(Arc::new(FsThumbStore::new(root)), max_bytes)
    }

    pub fn with_store(store: Arc<dyn ThumbCacheStore>) -> Self {
        Self::with_store_limit(store, MAX_THUMBNAIL_CACHE_BYTES)
    }

    pub fn with_store_limit(store: Arc<dyn ThumbCacheStore>, max_bytes: u64) -> Self {
        Self { store, max_bytes, index: Arc::default() }
    }

    pub async fn ensure_loaded(&self) {
        if self.index.lock().unwrap().is_some() {
            return;
        }
        let Ok(entries) = self.store.list().await else { return };
        let (loaded, corrupt) = Index::from_stored(entries);
        {
            let mut guard = self.index.lock().unwrap();
            if guard.is_none() {
                *guard = Some(loaded);
            }
        }
        for name in corrupt {
            let _ = self.store.remove(&name).await;
        }
    }

    pub fn meta_exact(&self, id: &GalleryRef, modified_ms: u64, bytes: u64) -> Option<ThumbMeta> {
        let key = EntryKey::new(id, modified_ms, bytes);
        self.index.lock().unwrap().as_ref()?.entries.get(&key).map(|entry| entry.meta)
    }

    pub fn has_exact(&self, id: &GalleryRef, modified_ms: u64, bytes: u64) -> bool {
        self.meta_exact(id, modified_ms, bytes).is_some()
    }
    pub fn usage_bytes(&self) -> (u64, u64) {
        (self.index.lock().unwrap().as_ref().map_or(0, |index| index.bytes), self.max_bytes)
    }

    pub fn meta_latest(&self, id: &GalleryRef) -> Option<ThumbMeta> {
        let guard = self.index.lock().unwrap();
        let index = guard.as_ref()?;
        let key = index.latest_key(id)?;
        index.entries.get(&key).map(|entry| entry.meta)
    }

    pub async fn get_exact(&self, id: &GalleryRef, modified_ms: u64, bytes: u64) -> Option<CachedThumbnail> {
        self.ensure_loaded().await;
        let key = EntryKey::new(id, modified_ms, bytes);
        let present = self.index.lock().unwrap().as_ref().is_some_and(|index| index.entries.contains_key(&key));
        if !present {
            return None;
        }
        self.read(key).await
    }

    pub async fn get_any(&self, id: &GalleryRef) -> Option<CachedThumbnail> {
        self.ensure_loaded().await;
        let key = self.index.lock().unwrap().as_ref().and_then(|index| index.latest_key(id))?;
        self.read(key).await
    }

    async fn read(&self, key: EntryKey) -> Option<CachedThumbnail> {
        let name = key.file_name();
        let raw = match self.store.read(&name).await {
            Ok(Some(raw)) => raw,
            Ok(None) | Err(_) => {
                if let Some(index) = self.index.lock().unwrap().as_mut() {
                    index.remove(&key);
                }
                return None;
            }
        };
        let cached = (raw.len() as u64 <= MAX_CACHE_FILE_BYTES)
            .then(|| decode_payload(&raw))
            .flatten();
        let now = now_ms();
        let save = {
            let mut guard = self.index.lock().unwrap();
            match guard.as_mut() {
                Some(index) if cached.is_some() => index.use_entry(&key, now),
                Some(index) => {
                    index.remove(&key);
                    false
                }
                None => false,
            }
        };
        if cached.is_none() {
            let _ = self.store.remove(&name).await;
        } else if save {
            let _ = self.store.touch(&name).await;
        }
        cached
    }

    async fn put_with(&self, id: &GalleryRef, modified_ms: u64, bytes: u64, meta: ThumbMeta, image: Option<&ThumbImage>, evict: bool) -> Result<ThumbCacheWrite, String> {
        let Some(payload) = encode_payload(meta, image) else { return Ok(ThumbCacheWrite::Stored); };
        self.ensure_loaded().await;
        let (key, len) = (EntryKey::new(id, modified_ms, bytes), payload.len() as u64);
        if !evict && self.index.lock().unwrap().as_ref().is_some_and(|i| !i.fits_without_eviction(key, len, self.max_bytes)) {
            return Ok(ThumbCacheWrite::Full);
        }
        let name = key.file_name();
        let saved_use_ms = self.store.write(&name, &payload).await?;
        let removed = self.index.lock().unwrap().get_or_insert_with(Index::default)
            .record_put(key, len, meta, saved_use_ms, self.max_bytes, evict);
        match removed {
            Some(removed) => { self.remove_files(removed).await; Ok(ThumbCacheWrite::Stored) }
            None => { let _ = self.store.remove(&name).await; Ok(ThumbCacheWrite::Full) }
        }
    }

    pub async fn put(&self, id: &GalleryRef, modified_ms: u64, bytes: u64, meta: ThumbMeta, image: Option<&ThumbImage>) -> Result<(), String> {
        self.put_with(id, modified_ms, bytes, meta, image, true).await.map(drop)
    }

    pub async fn put_if_fits(&self, id: &GalleryRef, modified_ms: u64, bytes: u64, meta: ThumbMeta, image: Option<&ThumbImage>) -> ThumbCacheWrite {
        self.put_with(id, modified_ms, bytes, meta, image, false).await.unwrap_or(ThumbCacheWrite::Failed)
    }

    pub async fn carry(&self, from: &GalleryRef, to: &GalleryRef, keep_source: bool) {
        if from == to {
            return;
        }
        self.ensure_loaded().await;
        let latest = self.index.lock().unwrap().as_ref().and_then(|index| index.latest_key(from));
        let carried = match latest {
            Some(key) => self.read(key).await.map(|cached| (key, cached)),
            None => None,
        };
        if !keep_source {
            self.invalidate(from).await;
        }
        match carried {
            Some((key, cached)) => {
                if self.put(to, key.modified_ms, key.bytes, cached.meta, cached.image.as_ref()).await.is_err() {
                    self.invalidate(to).await;
                }
            }
            None => self.invalidate(to).await,
        }
    }

    pub async fn invalidate(&self, id: &GalleryRef) {
        self.ensure_loaded().await;
        let removed = {
            let mut guard = self.index.lock().unwrap();
            guard.as_mut().map_or_else(Vec::new, |index| {
                let removed = index.versions(entry_cache_hash(id));
                for key in &removed {
                    index.remove(key);
                }
                removed
            })
        };
        self.remove_files(removed).await;
    }

    async fn remove_files(&self, keys: Vec<EntryKey>) {
        for key in keys {
            let _ = self.store.remove(&key.file_name()).await;
        }
    }
}

fn encode_payload(meta: ThumbMeta, image: Option<&ThumbImage>) -> Option<Vec<u8>> {
    if image.is_some_and(|image| image.bytes.len() > MAX_PREVIEW_BYTES) {
        return None;
    }
    let mut payload = Vec::with_capacity(THUMB_HEADER_BYTES + image.map_or(0, |image| image.bytes.len()));
    payload.extend_from_slice(if image.is_some_and(|image| image.jpeg) { JPEG_MAGIC } else { PNG_MAGIC });
    let [width, height] = meta.canvas_size.unwrap_or([0, 0]);
    payload.extend_from_slice(&width.to_le_bytes());
    payload.extend_from_slice(&height.to_le_bytes());
    payload.push(
        if meta.has_import_report { THUMB_FLAG_IMPORT_REPORT } else { 0 }
            | if meta.has_import_notes { THUMB_FLAG_IMPORT_NOTES } else { 0 },
    );
    payload.extend_from_slice(image.map_or(&[][..], |image| &image.bytes));
    Some(payload)
}

fn parse_header(raw: &[u8]) -> Option<(ThumbMeta, bool)> {
    let jpeg = match raw.get(..4)? {
        magic if magic == PNG_MAGIC => false,
        magic if magic == JPEG_MAGIC => true,
        _ => return None,
    };
    let width = u32::from_le_bytes(raw.get(4..8)?.try_into().ok()?);
    let height = u32::from_le_bytes(raw.get(8..12)?.try_into().ok()?);
    let flags = *raw.get(12)?;
    let meta = ThumbMeta {
        canvas_size: (width > 0 && height > 0).then_some([width, height]),
        has_import_report: flags & THUMB_FLAG_IMPORT_REPORT != 0,
        has_import_notes: flags & THUMB_FLAG_IMPORT_NOTES != 0,
    };
    Some((meta, jpeg))
}

fn decode_payload(raw: &[u8]) -> Option<CachedThumbnail> {
    let (meta, jpeg) = parse_header(raw)?;
    let bytes = &raw[THUMB_HEADER_BYTES..];
    Some(CachedThumbnail { meta, image: (!bytes.is_empty()).then(|| ThumbImage { bytes: Arc::from(bytes), jpeg }) })
}
