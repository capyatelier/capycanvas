use super::{CachedThumbnail, ThumbImage, ThumbMeta, entry_cache_hash};
use layer_core::package::preview::MAX_PREVIEW_BYTES;
use layer_core::package::session_store::{atomic_replace, read_bounded};
use layer_ui::gallery::GalleryRef;
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

pub const MAX_THUMBNAIL_CACHE_BYTES: u64 = 512 * 1024 * 1024;

const PNG_MAGIC: &[u8; 4] = b"CTH2";
const JPEG_MAGIC: &[u8; 4] = b"CTJ1";
const THUMB_HEADER_BYTES: usize = 13;
const THUMB_FLAG_IMPORT_REPORT: u8 = 1 << 0;
const THUMB_FLAG_IMPORT_NOTES: u8 = 1 << 1;
const MAX_CACHE_FILE_BYTES: u64 = (THUMB_HEADER_BYTES + MAX_PREVIEW_BYTES) as u64;
const RECENCY_SAVE_INTERVAL: Duration = Duration::from_secs(60 * 60);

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
    saved_use: SystemTime,
}

#[derive(Debug, Default)]
struct Index {
    entries: BTreeMap<EntryKey, Entry>,
    by_use: BTreeMap<u64, EntryKey>,
    bytes: u64,
    clock: u64,
}

impl Index {
    fn load(root: &Path) -> Self {
        let mut found = Vec::new();
        for entry in fs::read_dir(root).into_iter().flatten().flatten() {
            let Some(key) = entry.file_name().to_str().and_then(EntryKey::parse) else { continue };
            let path = entry.path();
            match (entry.metadata(), read_header(&path)) {
                (Ok(info), Some((meta, _))) if info.is_file() => {
                    found.push((info.modified().unwrap_or(SystemTime::UNIX_EPOCH), key, info.len(), meta));
                }
                _ => {
                    let _ = fs::remove_file(path);
                }
            }
        }
        found.sort_by_key(|&(saved_use, key, ..)| (saved_use, key));
        let mut index = Self::default();
        for (saved_use, key, len, meta) in found {
            index.insert(key, len, meta, saved_use);
        }
        index
    }

    fn insert(&mut self, key: EntryKey, len: u64, meta: ThumbMeta, saved_use: SystemTime) {
        self.remove(&key);
        self.clock += 1;
        self.by_use.insert(self.clock, key);
        self.bytes += len;
        self.entries.insert(key, Entry { len, meta, used: self.clock, saved_use });
    }

    fn remove(&mut self, key: &EntryKey) {
        if let Some(entry) = self.entries.remove(key) {
            self.by_use.remove(&entry.used);
            self.bytes -= entry.len;
        }
    }

    fn use_entry(&mut self, key: &EntryKey, now: SystemTime) -> bool {
        let Some(entry) = self.entries.get_mut(key) else { return false };
        self.by_use.remove(&entry.used);
        self.clock += 1;
        entry.used = self.clock;
        self.by_use.insert(self.clock, *key);
        let save = now.duration_since(entry.saved_use).is_ok_and(|age| age >= RECENCY_SAVE_INTERVAL);
        if save {
            entry.saved_use = now;
        }
        save
    }

    fn versions(&self, id: u64) -> Vec<EntryKey> {
        self.entries.range(EntryKey::versions(id)).map(|(key, _)| *key).collect()
    }

    fn evict_over(&mut self, max_bytes: u64, keep: EntryKey) -> Vec<EntryKey> {
        let mut evicted = Vec::new();
        while self.bytes > max_bytes
            && let Some(&key) = self.by_use.values().find(|&&key| key != keep)
        {
            self.remove(&key);
            evicted.push(key);
        }
        evicted
    }
}

#[derive(Clone, Debug)]
pub struct ThumbnailCache {
    root: PathBuf,
    max_bytes: u64,
    index: Arc<Mutex<Option<Index>>>,
}

impl ThumbnailCache {
    pub fn new(root: PathBuf) -> Self {
        Self::with_limit(root, MAX_THUMBNAIL_CACHE_BYTES)
    }

    pub fn with_limit(root: PathBuf, max_bytes: u64) -> Self {
        Self { root, max_bytes, index: Arc::default() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn with_index<T>(&self, change: impl FnOnce(&mut Index) -> T) -> T {
        let mut index = self.index.lock().unwrap();
        change(index.get_or_insert_with(|| Index::load(&self.root)))
    }

    pub fn meta_exact(&self, id: &GalleryRef, modified_ms: u64, bytes: u64) -> Option<ThumbMeta> {
        let key = EntryKey::new(id, modified_ms, bytes);
        self.with_index(|index| index.entries.get(&key).map(|entry| entry.meta))
    }

    pub fn meta_latest(&self, id: &GalleryRef) -> Option<ThumbMeta> {
        let key = self.latest_key(id)?;
        self.with_index(|index| index.entries.get(&key).map(|entry| entry.meta))
    }

    pub fn get_exact(&self, id: &GalleryRef, modified_ms: u64, bytes: u64) -> Option<CachedThumbnail> {
        let key = EntryKey::new(id, modified_ms, bytes);
        self.with_index(|index| index.entries.contains_key(&key)).then(|| self.read(key))?
    }

    pub fn get_any(&self, id: &GalleryRef) -> Option<CachedThumbnail> {
        self.read(self.latest_key(id)?)
    }

    fn latest_key(&self, id: &GalleryRef) -> Option<EntryKey> {
        self.with_index(|index| {
            index.entries.range(EntryKey::versions(entry_cache_hash(id))).max_by_key(|(_, entry)| entry.used).map(|(key, _)| *key)
        })
    }

    fn read(&self, key: EntryKey) -> Option<CachedThumbnail> {
        let path = self.root.join(key.file_name());
        let cached = read_cache_file(&path);
        let now = SystemTime::now();
        let found = cached.is_some();
        let save = self.with_index(|index| {
            if !found {
                index.remove(&key);
            }
            found && index.use_entry(&key, now)
        });
        if save {
            let _ = fs::File::options().write(true).open(&path).and_then(|file| file.set_modified(now));
        }
        cached
    }

    pub fn put(&self, id: &GalleryRef, modified_ms: u64, bytes: u64, meta: ThumbMeta, image: Option<&ThumbImage>) -> Result<(), String> {
        if image.is_some_and(|image| image.bytes.len() > MAX_PREVIEW_BYTES) {
            return Ok(());
        }
        let key = EntryKey::new(id, modified_ms, bytes);
        let mut payload = Vec::with_capacity(THUMB_HEADER_BYTES + image.map_or(0, |image| image.bytes.len()));
        payload.extend_from_slice(if image.is_some_and(|image| image.jpeg) { JPEG_MAGIC } else { PNG_MAGIC });
        let [width, height] = meta.canvas_size.unwrap_or([0, 0]);
        payload.extend_from_slice(&width.to_le_bytes());
        payload.extend_from_slice(&height.to_le_bytes());
        payload.push(
            if meta.has_import_report { THUMB_FLAG_IMPORT_REPORT } else { 0 } | if meta.has_import_notes { THUMB_FLAG_IMPORT_NOTES } else { 0 },
        );
        payload.extend_from_slice(image.map_or(&[][..], |image| &image.bytes));
        atomic_replace(&self.root.join(key.file_name()), &payload)?;
        let removed = self.with_index(|index| {
            let mut removed: Vec<EntryKey> = index.versions(key.id).into_iter().filter(|other| *other != key).collect();
            for other in &removed {
                index.remove(other);
            }
            index.insert(key, payload.len() as u64, meta, SystemTime::now());
            removed.extend(index.evict_over(self.max_bytes, key));
            removed
        });
        self.remove_files(removed);
        Ok(())
    }

    pub fn carry(&self, from: &GalleryRef, to: &GalleryRef, keep_source: bool) {
        let carried = self.latest_key(from).and_then(|key| Some((key, self.read(key)?)));
        if !keep_source {
            self.invalidate(from);
        }
        match carried {
            Some((key, cached)) => {
                let _ = self.put(to, key.modified_ms, key.bytes, cached.meta, cached.image.as_ref());
            }
            None => self.invalidate(to),
        }
    }

    pub fn invalidate(&self, id: &GalleryRef) {
        let removed = self.with_index(|index| {
            let removed = index.versions(entry_cache_hash(id));
            for key in &removed {
                index.remove(key);
            }
            removed
        });
        self.remove_files(removed);
    }

    fn remove_files(&self, keys: Vec<EntryKey>) {
        for key in keys {
            let _ = fs::remove_file(self.root.join(key.file_name()));
        }
    }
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

fn read_header(path: &Path) -> Option<(ThumbMeta, bool)> {
    let mut header = [0u8; THUMB_HEADER_BYTES];
    fs::File::open(path).ok()?.read_exact(&mut header).ok()?;
    parse_header(&header)
}

fn read_cache_file(path: &Path) -> Option<CachedThumbnail> {
    let raw = read_bounded(path, MAX_CACHE_FILE_BYTES).ok()?;
    let (meta, jpeg) = parse_header(&raw)?;
    let bytes = &raw[THUMB_HEADER_BYTES..];
    Some(CachedThumbnail { meta, image: (!bytes.is_empty()).then(|| ThumbImage { bytes: Arc::from(bytes), jpeg }) })
}
