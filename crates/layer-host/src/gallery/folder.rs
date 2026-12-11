#[cfg(not(target_arch = "wasm32"))]
use super::thumb_cache::ThumbnailCache;
use super::{
    BeforePublishFn, GalleryBackend, GalleryBackendError, GalleryDecodedThumb, GalleryFuture,
    GalleryListing, GalleryListingEntry, GallerySaveResult, GalleryStageTarget, GalleryStore,
    ImageThumbSource, OpenedGalleryFile, PackageWriter, StagedGalleryFile, StoreEntry, StoreFolder, StoreWriteMeta,
    WriteFn, capy_stem, cloud_state_allows_read, join_rel, premultiply_rgba, split_rel,
};
use layer_core::{PortableId, ProjectLimits};
use layer_core::package::codec::{PackageSummary, read_summary};
use layer_core::package::preview::Preview;
use layer_ui::DestinationFingerprint;
use layer_ui::gallery::{
    CloudState, FileObservation, FolderId, FolderRole, GALLERY_TRASH_DIR, GALLERY_TRASH_META_FILE,
    GalleryAccessState, GalleryDrawing, GalleryEntryId, GalleryFolder, GalleryImportable, GalleryRef, NameError,
    SaveConflictAction, TrashIndex, TrashRecord, conflict_copy_name, expired_trash_files,
    MAX_FOLDER_DEPTH, MAX_LISTED_FOLDERS, is_listed_folder, listed_import_kind, resolve_save_conflict,
    restore_target, sanitize_name, stack_join, stack_leaf, stack_parent, unique_name, validate_drawing_name,
    validate_stack_name, validate_stack_path,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

const CAPY_EXT: &str = "capy";
const MAX_TRASH_META_BYTES: u64 = 4 * 1024 * 1024;
const MAX_UNIQUE_RETRIES: usize = 256;
const MAX_MEMORY_THUMBS: usize = 256;

struct MemThumbEntry {
    modified_ms: u64,
    bytes: u64,
    canvas_size: Option<[u32; 2]>,
    has_import_report: bool,
    has_import_notes: bool,
    png: Option<Vec<u8>>,
}

enum EntryPlacement {
    Root,
    Stack(String),
    Trashed {
        deleted_ms: u64,
        original_stack: Option<String>,
    },
}

struct CachedThumbData {
    canvas_size: Option<[u32; 2]>,
    has_import_report: bool,
    has_import_notes: bool,
    png: Option<Vec<u8>>,
}

enum GalleryThumbs {
    #[cfg(not(target_arch = "wasm32"))]
    Disk(ThumbnailCache),
    Memory(Mutex<HashMap<GalleryRef, MemThumbEntry>>),
}

impl GalleryThumbs {
    fn memory() -> Self { Self::Memory(Mutex::new(HashMap::new())) }

    #[cfg(not(target_arch = "wasm32"))]
    fn as_disk(&self) -> Option<&ThumbnailCache> {
        match self { Self::Disk(c) => Some(c), Self::Memory(_) => None }
    }

    fn get_exact(&self, id: &GalleryRef, modified_ms: u64, bytes: u64) -> Option<CachedThumbData> {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::Disk(c) => c.get_exact(id, modified_ms, bytes).map(|v| CachedThumbData {
                canvas_size: v.canvas_size,
                has_import_report: v.has_import_report,
                has_import_notes: v.has_import_notes,
                png: v.has_png().then_some(v.png),
            }),
            Self::Memory(m) => m.lock().unwrap().get(id)
                .filter(|e| e.modified_ms == modified_ms && e.bytes == bytes)
                .map(|e| CachedThumbData {
                    canvas_size: e.canvas_size,
                    has_import_report: e.has_import_report,
                    has_import_notes: e.has_import_notes,
                    png: e.png.clone(),
                }),
        }
    }

    fn get_any(&self, id: &GalleryRef) -> Option<CachedThumbData> {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::Disk(c) => c.get_any(id).map(|v| CachedThumbData {
                canvas_size: v.canvas_size,
                has_import_report: v.has_import_report,
                has_import_notes: v.has_import_notes,
                png: v.has_png().then_some(v.png),
            }),
            Self::Memory(m) => m.lock().unwrap().get(id)
                .map(|e| CachedThumbData {
                    canvas_size: e.canvas_size,
                    has_import_report: e.has_import_report,
                    has_import_notes: e.has_import_notes,
                    png: e.png.clone(),
                }),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn put(
        &self,
        id: &GalleryRef,
        modified_ms: u64,
        bytes: u64,
        canvas_size: Option<[u32; 2]>,
        has_import_report: bool,
        has_import_notes: bool,
        png: Option<&[u8]>,
    ) {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::Disk(c) => {
                let _ = c.put_with_import_flags(
                    id,
                    modified_ms,
                    bytes,
                    canvas_size,
                    has_import_report,
                    has_import_notes,
                    png.unwrap_or(&[]),
                );
            }
            Self::Memory(m) => {
                let mut guard = m.lock().unwrap();
                if guard.len() >= MAX_MEMORY_THUMBS && !guard.contains_key(id)
                    && let Some(first) = guard.keys().next().cloned()
                {
                    guard.remove(&first);
                }
                guard.insert(id.clone(), MemThumbEntry {
                    modified_ms,
                    bytes,
                    canvas_size,
                    has_import_report,
                    has_import_notes,
                    png: png.map(ToOwned::to_owned),
                });
            }
        }
    }

    fn invalidate(&self, id: &GalleryRef) {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::Disk(c) => c.invalidate(id),
            Self::Memory(m) => { m.lock().unwrap().remove(id); }
        }
    }
}

pub struct FolderGallery<S: GalleryStore> {
    store: S,
    thumbs: GalleryThumbs,
}

impl<S: GalleryStore> FolderGallery<S> {
    pub fn with_memory_cache(store: S) -> Self {
        Self { store, thumbs: GalleryThumbs::memory() }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_disk_cache(store: S, cache: ThumbnailCache) -> Self {
        Self { store, thumbs: GalleryThumbs::Disk(cache) }
    }

    pub fn store(&self) -> &S { &self.store }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn store_mut(&mut self) -> &mut S { &mut self.store }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn thumbnail_cache(&self) -> Option<&ThumbnailCache> { self.thumbs.as_disk() }

    fn find_folder(&self, folder: &FolderId) -> Result<StoreFolder, GalleryBackendError> {
        self.store.folders().into_iter().find_map(|f| match self.store.trash_folder(&f.id) {
            _ if &f.id == folder => Some(f),
            Some(id) if &id == folder => Some(StoreFolder { id, ..f }),
            _ => None,
        })
            .ok_or_else(|| GalleryBackendError::Unreachable("Drawings folder is unavailable".into()))
    }

    fn private_trash_folders(&self) -> Vec<StoreFolder> {
        self.store.folders().into_iter().filter_map(|f| self.store.trash_folder(&f.id).map(|id| StoreFolder { id, ..f })).collect()
    }

    async fn remove_emptied_trash(&self, folder: &FolderId) -> bool {
        let Ok(children) = self.store.list(folder, GALLERY_TRASH_DIR).await else { return false };
        children.iter().all(|child| child.name == GALLERY_TRASH_META_FILE)
            && self.store.remove(folder, GALLERY_TRASH_DIR, true).await.is_ok()
    }

    fn primary_folder(&self) -> Result<StoreFolder, GalleryBackendError> {
        let folders = self.store.folders();
        folders.iter().find(|f| f.role == FolderRole::Primary).or_else(|| folders.first()).cloned()
            .ok_or_else(|| GalleryBackendError::Unreachable("Drawings folder is unavailable".into()))
    }

    async fn ensure_entry_readable(&self, id: &GalleryRef) -> Result<(), GalleryBackendError> {
        id.validate().map_err(GalleryBackendError::Invalid)?;
        self.ensure_readable(&id.folder).await?;
        if !cloud_state_allows_read(self.store.probe_cloud(&id.folder, &id.entry.0).await) {
            return Err(GalleryBackendError::Unreachable("Drawing is not downloaded".into()));
        }
        Ok(())
    }

    async fn ensure_readable(&self, folder: &FolderId) -> Result<StoreFolder, GalleryBackendError> {
        let info = self.find_folder(folder)?;
        if !self.store.probe_readable(folder).await {
            return Err(GalleryBackendError::Unreachable("Drawings folder is unavailable".into()));
        }
        Ok(info)
    }

    async fn ensure_writable(&self, folder: &FolderId) -> Result<StoreFolder, GalleryBackendError> {
        let info = self.find_folder(folder)?;
        match self.store.probe_access(folder).await {
            GalleryAccessState::Unreachable => Err(GalleryBackendError::Unreachable("Drawings folder is unavailable".into())),
            GalleryAccessState::ReadOnly => Err(GalleryBackendError::ReadOnly("Drawings folder is read-only".into())),
            GalleryAccessState::DiskFull { name } => Err(GalleryBackendError::DiskFull { name, detail: "Storage is full".into() }),
            GalleryAccessState::Ready | GalleryAccessState::SafariEvictionRisk => Ok(info),
        }
    }

    async fn existing_stems(&self, folder: &FolderId, rel_dir: &str) -> Vec<String> {
        self.store.list(folder, rel_dir).await.unwrap_or_default().into_iter()
            .filter(|e| !e.is_dir && !e.name.starts_with('.'))
            .filter_map(|e| capy_stem(&e.name).map(str::to_owned))
            .collect()
    }

    async fn existing_stacks(&self, folder: &FolderId, parent: &str) -> Vec<String> {
        self.store.list(folder, parent).await.unwrap_or_default().into_iter()
            .filter(|e| e.is_dir && is_listed_folder(&e.name))
            .map(|e| e.name)
            .collect()
    }

    async fn walk_folders(&self, folder: &FolderId, top: &str, children: &[StoreEntry], limit: usize) -> Vec<(String, Vec<StoreEntry>)> {
        let depth_of = |path: &str| if path.is_empty() { 0 } else { path.split('/').count() };
        let mut queue: std::collections::VecDeque<String> = children
            .iter()
            .filter(|e| e.is_dir && is_listed_folder(&e.name))
            .map(|e| join_rel(top, &e.name))
            .collect();
        let mut walked = Vec::new();
        while let Some(path) = queue.pop_front() {
            if walked.len() >= limit {
                break;
            }
            let Ok(entries) = self.store.list(folder, &path).await else { continue };
            if depth_of(&path) < MAX_FOLDER_DEPTH {
                queue.extend(entries.iter().filter(|e| e.is_dir && is_listed_folder(&e.name)).map(|e| join_rel(&path, &e.name)));
            }
            walked.push((path, entries));
        }
        walked
    }

    async fn moved_subtree(&self, folder: &FolderId, from: &str, to: &str) -> Vec<(GalleryRef, GalleryRef)> {
        let mut moved = Vec::new();
        for rel in self.subtree_drawings(folder, to).await {
            let old_rel = format!("{from}{}", &rel[to.len()..]);
            if let (Ok(old_id), Ok(new_id)) = (GalleryEntryId::new(old_rel), GalleryEntryId::new(rel)) {
                let old_ref = GalleryRef { folder: folder.clone(), entry: old_id };
                self.thumbs.invalidate(&old_ref);
                moved.push((old_ref, GalleryRef { folder: folder.clone(), entry: new_id }));
            }
        }
        moved
    }

    async fn subtree_drawings(&self, folder: &FolderId, path: &str) -> Vec<String> {
        let top = self.store.list(folder, path).await.unwrap_or_default();
        std::iter::once((path.to_owned(), top.clone()))
            .chain(self.walk_folders(folder, path, &top, usize::MAX).await)
            .flat_map(|(dir, entries)| {
                entries.into_iter().filter(|e| !e.is_dir && capy_stem(&e.name).is_some()).map(move |e| join_rel(&dir, &e.name))
            })
            .collect()
    }

    async fn commit_unique<T, F, Fut>(
        &self,
        folder: &FolderId,
        target_dir: &str,
        mut pick: impl FnMut(&[&str]) -> String,
        mut commit: F,
    ) -> Result<(String, String, T), GalleryBackendError>
    where
        F: FnMut(String, String) -> Fut,
        Fut: Future<Output = Result<T, GalleryBackendError>>,
    {
        let mut tried = Vec::new();
        for _ in 0..MAX_UNIQUE_RETRIES {
            let mut existing = self.existing_stems(folder, target_dir).await;
            existing.extend(tried.iter().cloned());
            let refs: Vec<&str> = existing.iter().map(String::as_str).collect();
            let chosen = pick(&refs);
            let rel = join_rel(target_dir, &format!("{chosen}.{CAPY_EXT}"));
            match commit(chosen.clone(), rel.clone()).await {
                Ok(val) => return Ok((chosen, rel, val)),
                Err(GalleryBackendError::AlreadyExists(_)) => tried.push(chosen),
                Err(err) => return Err(err),
            }
        }
        Err(GalleryBackendError::AlreadyExists("Could not choose a unique file name".into()))
    }

    async fn read_entry_summary(&self, folder: &FolderId, rel_path: &str) -> Result<PackageSummary, GalleryBackendError> {
        let backing = self.store.open_read(folder, rel_path).await?.into_backing()?;
        read_summary(&backing, ProjectLimits::for_import(), &AtomicBool::new(false))
            .map_err(GalleryBackendError::Invalid)
    }

    fn listed_importable(&self, folder: &StoreFolder, rel: String, stack: Option<&str>, child: &StoreEntry, stamp: &mut u64) -> Option<GalleryImportable> {
        listed_import_kind(&child.name)?;
        let entry = GalleryEntryId::new(rel).ok()?;
        mix_entry_stamp(stamp, &entry.0, child.modified_ms, child.len);
        let id = GalleryRef { folder: folder.id.clone(), entry };
        let preview_size = self.thumbs.get_exact(&id, child.modified_ms, child.len).and_then(|cached| cached.canvas_size);
        Some(GalleryImportable {
            id,
            stack: stack.map(str::to_owned),
            modified_ms: child.modified_ms,
            bytes: child.len,
            cloud: child.cloud,
            preview_size,
        })
    }

    async fn resolve_entry_meta(&self, id: &GalleryRef, modified_ms: u64, bytes: u64, cloud: CloudState) -> (Option<[u32; 2]>, bool, bool) {
        if !cloud_state_allows_read(cloud) {
            return self.thumbs.get_any(id).map_or((None, false, false), |c| (c.canvas_size, c.has_import_report, c.has_import_notes));
        }
        if let Some(cached) = self.thumbs.get_exact(id, modified_ms, bytes) {
            return (cached.canvas_size, cached.has_import_report, cached.has_import_notes);
        }
        let Ok(summary) = self.read_entry_summary(&id.folder, &id.entry.0).await else {
            return (None, false, false);
        };
        let encoded = summary.preview.as_ref().map(|p| p.encoded().as_ref());
        let has_import_report = summary.import_report.is_some();
        let has_import_notes = summary.import_report.as_ref().is_some_and(|r| r.active_note_count > 0);
        self.thumbs.put(
            id,
            modified_ms,
            bytes,
            summary.canvas_size,
            has_import_report,
            has_import_notes,
            encoded,
        );
        (summary.canvas_size, has_import_report, has_import_notes)
    }

    async fn load_trash_index(&self, folder: &FolderId) -> Option<TrashIndex> {
        let meta_rel = join_rel(GALLERY_TRASH_DIR, GALLERY_TRASH_META_FILE);
        match self.store.open_read(folder, &meta_rel).await {
            Ok(read) => read.read_bounded(MAX_TRASH_META_BYTES).ok().and_then(|raw| TrashIndex::parse_lenient(&raw)),
            Err(GalleryBackendError::NotFound(_)) => Some(TrashIndex::default()),
            Err(_) => None,
        }
    }

    async fn save_trash_index(&self, folder: &FolderId, index: &TrashIndex) -> Result<(), GalleryBackendError> {
        let meta_rel = join_rel(GALLERY_TRASH_DIR, GALLERY_TRASH_META_FILE);
        if index.entries.is_empty() {
            let _ = self.store.remove(folder, &meta_rel, false).await;
            return Ok(());
        }
        let bytes = serde_json::to_vec(index).map_err(|err| GalleryBackendError::Io(err.to_string()))?;
        let mut writer = |w: &mut dyn std::io::Write| w.write_all(&bytes).map_err(|e| e.to_string());
        self.store.replace_checked(folder, &meta_rel, None, &mut writer).await.map(|_| ())
    }

    async fn build_listing_entry(
        &self,
        folder: &StoreFolder,
        rel: String,
        stem: &str,
        child: StoreEntry,
        placement: EntryPlacement,
        stamp: &mut u64,
    ) -> Option<GalleryListingEntry> {
        let entry_id = GalleryEntryId::new(rel).ok()?;
        let id = GalleryRef { folder: folder.id.clone(), entry: entry_id };
        let (canvas_size, has_import_report, has_import_notes) = self.resolve_entry_meta(&id, child.modified_ms, child.len, child.cloud).await;
        mix_entry_stamp(stamp, &id.entry.0, child.modified_ms, child.len);
        let (stack, deleted_ms, original_stack) = match placement {
            EntryPlacement::Root => (None, None, None),
            EntryPlacement::Stack(name) => (Some(name), None, None),
            EntryPlacement::Trashed { deleted_ms, original_stack } => (None, Some(deleted_ms), original_stack),
        };
        Some(GalleryListingEntry {
            drawing: GalleryDrawing {
                id,
                name: stem.to_owned(),
                stack,
                canvas_size,
                modified_ms: child.modified_ms,
                bytes: child.len,
                cloud: child.cloud,
                on_this_device: folder.role == FolderRole::Fallback,
                open_tab: None,
                deleted_ms,
                original_stack,
                has_import_report,
                has_import_notes,
                importing: false,
            },
            local_path: child.local_path,
        })
    }

    async fn scan_trash_dir(&self, folder: &StoreFolder, now_ms: u64, stamp: &mut u64, entries: &mut Vec<GalleryListingEntry>) {
        let loaded = self.load_trash_index(&folder.id).await;
        let index_readable = loaded.is_some();
        let mut index = loaded.unwrap_or_default();
        let Ok(raw_children) = self.store.list(&folder.id, GALLERY_TRASH_DIR).await else { return };

        let mut found = Vec::new();
        let mut dirty = false;
        for child in raw_children {
            if child.is_dir || child.name.starts_with('.') || capy_stem(&child.name).is_none() {
                continue;
            }
            let (deleted_ms, had_record) = if index_readable {
                let (recorded_ms, inserted) = index.record_if_missing(&child.name, now_ms);
                dirty |= inserted;
                (recorded_ms, !inserted)
            } else {
                (now_ms, false)
            };
            found.push((child, deleted_ms, had_record));
        }
        if index_readable && dirty {
            let _ = self.save_trash_index(&folder.id, &index).await;
        }
        if index_readable {
            let expired: Vec<String> = expired_trash_files(
                found.iter().filter(|(_, _, had)| *had).map(|(e, d, _)| (e.name.as_str(), *d)),
                now_ms,
            ).into_iter().map(str::to_owned).collect();
            let mut removed = BTreeSet::new();
            for name in &expired {
                if self.store.remove(&folder.id, &join_rel(GALLERY_TRASH_DIR, name), false).await.is_ok() {
                    index.entries.remove(name.as_str());
                    removed.insert(name.clone());
                }
            }
            if !removed.is_empty() {
                let _ = self.save_trash_index(&folder.id, &index).await;
                found.retain(|(e, ..)| !removed.contains(&e.name));
            }
        }
        for (child, deleted_ms, _) in found {
            let Some(stem) = capy_stem(&child.name).map(str::to_owned) else { continue };
            let orig = index_readable.then(|| index.original_stack(&child.name).map(str::to_owned)).flatten();
            let rel = join_rel(GALLERY_TRASH_DIR, &child.name);
            if let Some(item) = self.build_listing_entry(folder, rel, &stem, child, EntryPlacement::Trashed { deleted_ms, original_stack: orig }, stamp).await {
                entries.push(item);
            }
        }
    }

    async fn scan_stack_dir(&self, folder: &StoreFolder, stack_name: &str, children: Vec<StoreEntry>, stamp: &mut u64, entries: &mut Vec<GalleryListingEntry>, importables: &mut Vec<GalleryImportable>) {
        let mut count = 0u64;
        for child in children {
            count += 1;
            if child.is_dir || child.name.starts_with('.') { continue; }
            let Some(stem) = capy_stem(&child.name).map(str::to_owned) else {
                importables.extend(self.listed_importable(folder, join_rel(stack_name, &child.name), Some(stack_name), &child, stamp));
                continue;
            };
            let rel = join_rel(stack_name, &child.name);
            if let Some(item) = self.build_listing_entry(folder, rel, &stem, child, EntryPlacement::Stack(stack_name.to_owned()), stamp).await {
                entries.push(item);
            }
        }
        mix_u64(stamp, count);
    }

    async fn write_unique_new(
        &self,
        folder: &FolderId,
        target_dir: &str,
        mut pick: impl FnMut(&[&str]) -> String,
        write: WriteFn<'_>,
    ) -> Result<(String, String, StoreWriteMeta), GalleryBackendError> {
        let mut tried = Vec::new();
        for _ in 0..MAX_UNIQUE_RETRIES {
            let mut existing = self.existing_stems(folder, target_dir).await;
            existing.extend(tried.iter().cloned());
            let refs: Vec<&str> = existing.iter().map(String::as_str).collect();
            let chosen = pick(&refs);
            let rel = join_rel(target_dir, &format!("{chosen}.{CAPY_EXT}"));
            match self.store.write_new(folder, &rel, &mut *write).await {
                Ok(meta) => {
                    let final_rel = meta.actual_rel_path.clone().unwrap_or(rel);
                    let final_name = capy_stem(split_rel(&final_rel).1)
                        .map(str::to_owned)
                        .unwrap_or(chosen);
                    return Ok((final_name, final_rel, meta));
                }
                Err(GalleryBackendError::AlreadyExists(_)) => tried.push(chosen),
                Err(err) => return Err(err),
            }
        }
        Err(GalleryBackendError::AlreadyExists("Could not choose a unique file name".into()))
    }

    async fn write_conflict_copy(
        &self,
        original: &GalleryRef,
        parent_dir: &str,
        stem: &str,
        device_name: &str,
        write: WriteFn<'_>,
    ) -> Result<GallerySaveResult, GalleryBackendError> {
        let (chosen, rel, meta) = self.write_unique_new(
            &original.folder,
            parent_dir,
            |existing| conflict_copy_name(stem, device_name, existing),
            write,
        ).await?;
        let copy_ref = GalleryRef { folder: original.folder.clone(), entry: GalleryEntryId::new(rel).map_err(GalleryBackendError::Invalid)? };
        self.thumbs.invalidate(&copy_ref);
        Ok(GallerySaveResult {
            id: copy_ref, name: chosen.clone(), local_path: meta.local_path,
            fingerprint: meta.fingerprint, modified_ms: meta.modified_ms, bytes: meta.bytes,
            conflict_copy: Some(chosen),
        })
    }

    async fn move_entries_to_dir(&self, ids: &[GalleryRef], target_dir: &str) -> Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError> {
        let mut moved = Vec::with_capacity(ids.len());
        for id in ids {
            id.validate().map_err(GalleryBackendError::Invalid)?;
            self.ensure_writable(&id.folder).await?;
            let (old_dir, file_name) = split_rel(&id.entry.0);
            if !target_dir.is_empty() {
                self.store.mkdir(&id.folder, target_dir).await?;
            }
            if old_dir == target_dir
                || (self.store.case_insensitive()
                    && !old_dir.is_empty()
                    && !target_dir.is_empty()
                    && layer_ui::gallery::naming::names_collide(old_dir, target_dir))
            {
                moved.push((id.clone(), id.clone()));
                continue;
            }
            let stem = capy_stem(file_name).ok_or_else(|| GalleryBackendError::Invalid("Invalid gallery entry".into()))?;
            let (_, dst_rel, ()) = self.commit_unique(
                &id.folder,
                target_dir,
                |existing| unique_name(stem, existing),
                |_, rel| async move { self.store.rename_no_replace(&id.folder, &id.entry.0, &rel).await },
            ).await?;
            self.thumbs.invalidate(id);
            moved.push((id.clone(), GalleryRef { folder: id.folder.clone(), entry: GalleryEntryId::new(dst_rel).map_err(GalleryBackendError::Invalid)? }));
        }
        Ok(moved)
    }

    async fn get_trash_index<'m>(
        &self,
        map: &'m mut BTreeMap<FolderId, (TrashIndex, bool)>,
        folder: &FolderId,
    ) -> &'m mut (TrashIndex, bool) {
        if !map.contains_key(folder) {
            let loaded = self.load_trash_index(folder).await;
            map.insert(folder.clone(), (loaded.clone().unwrap_or_default(), loaded.is_some()));
        }
        map.get_mut(folder).expect("loaded trash index")
    }

    async fn move_into_trash(
        &self,
        index: &std::cell::RefCell<TrashIndex>,
        from: &FolderId,
        from_rel: &str,
        trash: &FolderId,
        record: Option<TrashRecord>,
    ) -> Result<String, GalleryBackendError> {
        let stem = capy_stem(split_rel(from_rel).1).ok_or_else(|| GalleryBackendError::Invalid("Invalid gallery entry".into()))?;
        let (_, dst_rel, ()) = self.commit_unique(
            trash,
            GALLERY_TRASH_DIR,
            |existing| unique_name(stem, existing),
            |chosen, rel| {
                let record = record.clone();
                async move {
                    let dest_file = format!("{chosen}.{CAPY_EXT}");
                    let previous = match record {
                        Some(record) => index.borrow_mut().entries.insert(dest_file.clone(), record),
                        None => index.borrow_mut().entries.remove(&dest_file),
                    };
                    let snapshot = index.borrow().clone();
                    if let Err(err) = self.save_trash_index(trash, &snapshot).await {
                        restore_index_entry(&mut index.borrow_mut(), dest_file, previous);
                        return Err(err);
                    }
                    if let Err(err) = self.store.move_between(from, from_rel, trash, &rel).await {
                        restore_index_entry(&mut index.borrow_mut(), dest_file, previous);
                        let rollback = index.borrow().clone();
                        let _ = self.save_trash_index(trash, &rollback).await;
                        return Err(err);
                    }
                    Ok(())
                }
            },
        ).await?;
        Ok(dst_rel)
    }

    async fn retire_home_folder_trash(&self) {
        for home in self.store.folders() {
            let Some(trash) = self.store.trash_folder(&home.id) else { continue };
            let Ok(children) = self.store.list(&home.id, GALLERY_TRASH_DIR).await else { continue };
            if children.is_empty() { continue; }
            let Some(index) = self.load_trash_index(&trash).await else { continue };
            let earlier = self.load_trash_index(&home.id).await.unwrap_or_default();
            if self.store.mkdir(&trash, GALLERY_TRASH_DIR).await.is_err() { continue; }
            let index = std::cell::RefCell::new(index);
            for child in children.iter().filter(|child| !child.is_dir && !child.name.starts_with('.') && capy_stem(&child.name).is_some()) {
                let rel = join_rel(GALLERY_TRASH_DIR, &child.name);
                if self.move_into_trash(&index, &home.id, &rel, &trash, earlier.entries.get(&child.name).cloned()).await.is_err() { break; }
                if let Ok(entry) = GalleryEntryId::new(rel) {
                    self.thumbs.invalidate(&GalleryRef { folder: home.id.clone(), entry });
                }
            }
            self.remove_emptied_trash(&home.id).await;
        }
    }

    async fn flush_trash_indices(&self, map: BTreeMap<FolderId, (TrashIndex, bool)>) {
        for (folder_id, (index, readable)) in map {
            if self.store.trash_folder(&folder_id).is_some() && self.remove_emptied_trash(&folder_id).await {
                continue;
            }
            if readable {
                let _ = self.save_trash_index(&folder_id, &index).await;
            }
        }
    }
}

impl<S: GalleryStore> GalleryBackend for FolderGallery<S> {
    fn initial_folders(&self) -> Vec<GalleryFolder> {
        self.store.folders().into_iter().map(|f| GalleryFolder {
            id: f.id, role: f.role, kind: f.kind, access: f.initial_access,
        }).collect()
    }

    fn list(&self, now_ms: u64) -> GalleryFuture<'_, Result<GalleryListing, GalleryBackendError>> {
        Box::pin(async move {
            let specs = self.store.folders();
            let mut folders = Vec::with_capacity(specs.len());
            let mut subfolders = Vec::new();
            let mut entries = Vec::new();
            let mut importables = Vec::new();
            let mut stamp = 0xcbf2_9ce4_8422_2325_u64;

            for trash in self.private_trash_folders() {
                mix_str(&mut stamp, &trash.id.0);
                self.scan_trash_dir(&trash, now_ms, &mut stamp, &mut entries).await;
            }
            for folder in &specs {
                let base_access = self.store.probe_access(&folder.id).await;
                if base_access == GalleryAccessState::Unreachable {
                    mix_u64(&mut stamp, 0);
                    folders.push(GalleryFolder { id: folder.id.clone(), role: folder.role, kind: folder.kind.clone(), access: GalleryAccessState::Unreachable });
                    continue;
                }
                if let Err(err) = self.store.begin_list(&folder.id).await {
                    folders.push(GalleryFolder { id: folder.id.clone(), role: folder.role, kind: folder.kind.clone(), access: err.access_state().unwrap_or(GalleryAccessState::Unreachable) });
                    continue;
                }
                let root_entries = match self.store.list(&folder.id, "").await {
                    Ok(list) => list,
                    Err(err) => {
                        self.store.end_list(&folder.id);
                        folders.push(GalleryFolder { id: folder.id.clone(), role: folder.role, kind: folder.kind.clone(), access: err.access_state().unwrap_or(GalleryAccessState::Unreachable) });
                        continue;
                    }
                };
                mix_str(&mut stamp, &folder.id.0);
                mix_u64(&mut stamp, self.store.root_stamp_ns(&folder.id));

                let mut root_items = 0u64;
                let walked = self.walk_folders(&folder.id, "", &root_entries, MAX_LISTED_FOLDERS).await;
                for item in root_entries {
                    root_items += 1;
                    if item.name == GALLERY_TRASH_DIR && item.is_dir {
                        mix_str(&mut stamp, GALLERY_TRASH_DIR);
                        mix_u64(&mut stamp, item.dir_stamp_ns);
                        self.scan_trash_dir(folder, now_ms, &mut stamp, &mut entries).await;
                    } else if item.name.starts_with('.') {
                        continue;
                    } else if item.is_dir {
                        mix_str(&mut stamp, &item.name);
                        mix_u64(&mut stamp, item.dir_stamp_ns);
                    } else if let Some(stem) = capy_stem(&item.name).map(str::to_owned) {
                        let rel = item.name.clone();
                        if let Some(entry) = self.build_listing_entry(folder, rel, &stem, item, EntryPlacement::Root, &mut stamp).await {
                            entries.push(entry);
                        }
                    } else {
                        importables.extend(self.listed_importable(folder, item.name.clone(), None, &item, &mut stamp));
                    }
                }
                for (path, children) in walked {
                    mix_str(&mut stamp, &path);
                    subfolders.push((folder.id.clone(), path.clone()));
                    self.scan_stack_dir(folder, &path, children, &mut stamp, &mut entries, &mut importables).await;
                }
                mix_u64(&mut stamp, root_items);
                self.store.end_list(&folder.id);
                folders.push(GalleryFolder { id: folder.id.clone(), role: folder.role, kind: folder.kind.clone(), access: base_access });
            }

            let dir_stamp = self.store.directory_stamp_override().unwrap_or(stamp);
            Ok(GalleryListing { folders, subfolders, entries, importables, dir_stamp })
        })
    }

    fn directory_stamp(&self) -> GalleryFuture<'_, u64> {
        Box::pin(async move {
            if let Some(override_stamp) = self.store.directory_stamp_override() {
                return override_stamp;
            }
            let mut stamp = 0xcbf2_9ce4_8422_2325_u64;
            for trash in self.private_trash_folders() {
                mix_str(&mut stamp, &trash.id.0);
                for child in self.store.list(&trash.id, GALLERY_TRASH_DIR).await.unwrap_or_default() {
                    mix_entry_stamp(&mut stamp, &child.name, child.modified_ms, child.len);
                }
            }
            for folder in self.store.folders() {
                if !self.store.probe_readable(&folder.id).await
                    || self.store.begin_list(&folder.id).await.is_err()
                {
                    mix_u64(&mut stamp, 0);
                    continue;
                }
                if let Ok(root_entries) = self.store.list(&folder.id, "").await {
                    mix_str(&mut stamp, &folder.id.0);
                    mix_u64(&mut stamp, self.store.root_stamp_ns(&folder.id));
                    let mut count = 0u64;
                    let trash = self.store.list(&folder.id, GALLERY_TRASH_DIR).await.ok().filter(|_| root_entries.iter().any(|e| e.is_dir && e.name == GALLERY_TRASH_DIR));
                    let walked = self.walk_folders(&folder.id, "", &root_entries, MAX_LISTED_FOLDERS).await;
                    for item in root_entries {
                        count += 1;
                        if item.is_dir && (item.name == GALLERY_TRASH_DIR || is_listed_folder(&item.name)) {
                            mix_str(&mut stamp, &item.name);
                            mix_u64(&mut stamp, item.dir_stamp_ns);
                        } else if !item.is_dir && !item.name.starts_with('.') && (capy_stem(&item.name).is_some() || listed_import_kind(&item.name).is_some()) {
                            mix_entry_stamp(&mut stamp, &item.name, item.modified_ms, item.len);
                        }
                    }
                    for (path, children) in trash.map(|trash| (GALLERY_TRASH_DIR.to_owned(), trash)).into_iter().chain(walked) {
                        mix_str(&mut stamp, &path);
                        let sub_count = children.len() as u64;
                        for child in children {
                            mix_entry_stamp(&mut stamp, &child.name, child.modified_ms, child.len);
                        }
                        mix_u64(&mut stamp, sub_count);
                    }
                    mix_u64(&mut stamp, count);
                } else {
                    mix_u64(&mut stamp, 0);
                }
                self.store.end_list(&folder.id);
            }
            stamp
        })
    }

    fn read_summary<'a>(&'a self, id: &'a GalleryRef) -> GalleryFuture<'a, Result<PackageSummary, GalleryBackendError>> {
        Box::pin(async move {
            id.validate().map_err(GalleryBackendError::Invalid)?;
            self.ensure_readable(&id.folder).await?;
            if !cloud_state_allows_read(self.store.probe_cloud(&id.folder, &id.entry.0).await) {
                return Err(GalleryBackendError::Unreachable("Drawing is not downloaded".into()));
            }
            self.read_entry_summary(&id.folder, &id.entry.0).await
        })
    }

    fn read_thumbnail<'a>(&'a self, id: &'a GalleryRef, modified_ms: u64, bytes: u64) -> GalleryFuture<'a, Result<Option<GalleryDecodedThumb>, GalleryBackendError>> {
        Box::pin(async move {
            if let Some(CachedThumbData { png: Some(png), .. }) = self.thumbs.get_exact(id, modified_ms, bytes)
                && let Ok(decoded) = decode_png_rgba(&png)
            {
                return Ok(Some(decoded));
            }
            id.validate().map_err(GalleryBackendError::Invalid)?;
            self.ensure_readable(&id.folder).await?;
            let cached_any = || self.thumbs.get_any(id).and_then(|c| c.png).and_then(|p| decode_png_rgba(&p).ok());
            if !cloud_state_allows_read(self.store.probe_cloud(&id.folder, &id.entry.0).await) {
                return Ok(cached_any());
            }
            let summary = match self.read_entry_summary(&id.folder, &id.entry.0).await {
                Ok(summary) => summary,
                Err(GalleryBackendError::NotFound(_)) => return Ok(cached_any()),
                Err(_) => return Ok(None),
            };
            let Some(preview) = summary.preview else { return Ok(None) };
            let has_import_report = summary.import_report.is_some();
            let has_import_notes = summary.import_report.as_ref().is_some_and(|r| r.active_note_count > 0);
            self.thumbs.put(
                id,
                modified_ms,
                bytes,
                summary.canvas_size,
                has_import_report,
                has_import_notes,
                Some(preview.encoded()),
            );
            let [width, height] = preview.size();
            Ok(Some(GalleryDecodedThumb { width, height, rgba: premultiply_rgba(preview.pixels()) }))
        })
    }

    fn read_image_source<'a>(&'a self, id: &'a GalleryRef, modified_ms: u64, bytes: u64) -> GalleryFuture<'a, Result<ImageThumbSource, GalleryBackendError>> {
        Box::pin(async move {
            if let Some(CachedThumbData { png: Some(png), .. }) = self.thumbs.get_exact(id, modified_ms, bytes)
                && let Ok(decoded) = decode_png_rgba(&png)
            {
                return Ok(ImageThumbSource::Cached(decoded));
            }
            id.validate().map_err(GalleryBackendError::Invalid)?;
            self.ensure_readable(&id.folder).await?;
            let too_large = |len: u64| len > crate::photo_reader::THUMBNAIL_MAX_FILE_BYTES && crate::photo_reader::thumbnail_reads_whole_file(&id.entry.0);
            if too_large(bytes) || !cloud_state_allows_read(self.store.probe_cloud(&id.folder, &id.entry.0).await) {
                return Ok(ImageThumbSource::Unavailable);
            }
            let read = self.store.open_read(&id.folder, &id.entry.0).await?;
            Ok(if too_large(read.len()) { ImageThumbSource::Unavailable } else { ImageThumbSource::Encoded(read) })
        })
    }

    fn put_image_thumbnail(&self, id: &GalleryRef, modified_ms: u64, bytes: u64, preview: &Preview) {
        self.thumbs.put(id, modified_ms, bytes, Some(preview.size()), false, false, Some(preview.encoded()));
    }

    fn open_path(&self, id: &GalleryRef) -> Option<PathBuf> {
        id.validate().ok()?;
        self.store.local_path(&id.folder, &id.entry.0)
    }

    fn folder_path(&self, folder: &FolderId, stack: Option<&str>) -> Option<PathBuf> {
        folder.validate().ok()?;
        self.store.local_path(folder, stack.unwrap_or(""))
    }

    fn open_file<'a>(&'a self, id: &'a GalleryRef) -> GalleryFuture<'a, Result<OpenedGalleryFile, GalleryBackendError>> {
        Box::pin(async move {
            self.ensure_entry_readable(id).await?;
            self.store.open_gallery_file(&id.folder, &id.entry.0).await
        })
    }

    fn open_import_file<'a>(&'a self, id: &'a GalleryRef) -> GalleryFuture<'a, Result<OpenedGalleryFile, GalleryBackendError>> {
        Box::pin(async move {
            self.ensure_entry_readable(id).await?;
            self.store.open_import_file(&id.folder, &id.entry.0).await
        })
    }

    fn observe_file<'a>(&'a self, id: &'a GalleryRef, expected: Option<&'a DestinationFingerprint>) -> GalleryFuture<'a, FileObservation> {
        Box::pin(async move {
            if id.validate().is_err() || self.ensure_readable(&id.folder).await.is_err() {
                return FileObservation::Unreadable;
            }
            self.store.observe_file(&id.folder, &id.entry.0, expected).await
        })
    }

    fn write_package<'a>(&'a self, target: &'a GalleryRef, expected: Option<&'a DestinationFingerprint>, device_name: &'a str, mut write: PackageWriter) -> GalleryFuture<'a, Result<GallerySaveResult, GalleryBackendError>> {
        Box::pin(async move {
            target.validate().map_err(GalleryBackendError::Invalid)?;
            self.ensure_writable(&target.folder).await?;
            let (parent_dir, file_name) = split_rel(&target.entry.0);
            let stem = capy_stem(file_name)
                .ok_or_else(|| GalleryBackendError::Invalid("Gallery files must use .capy".into()))?
                .to_owned();
            let observed = self.store.observe_file(&target.folder, &target.entry.0, expected).await;
            let existing = self.existing_stems(&target.folder, parent_dir).await;
            let refs: Vec<&str> = existing.iter().map(String::as_str).collect();
            match resolve_save_conflict(&stem, device_name, &refs, expected, &observed) {
                SaveConflictAction::DeferOffline => Err(GalleryBackendError::Unreachable("Drawings folder can't be reached".into())),
                SaveConflictAction::WriteInPlace => {
                    let result = if expected.is_some() {
                        self.store.replace_checked(&target.folder, &target.entry.0, expected, &mut *write).await
                    } else {
                        self.store.write_new(&target.folder, &target.entry.0, &mut *write).await
                    };
                    match result {
                        Ok(meta) => {
                            let (final_id, final_name) = match meta.actual_rel_path {
                                Some(actual_rel) if actual_rel != target.entry.0 => {
                                    let entry = GalleryEntryId::new(actual_rel.clone())
                                        .map_err(GalleryBackendError::Invalid)?;
                                    let real_name = capy_stem(split_rel(&actual_rel).1)
                                        .map(str::to_owned)
                                        .unwrap_or(stem);
                                    (GalleryRef { folder: target.folder.clone(), entry }, real_name)
                                }
                                _ => (target.clone(), stem),
                            };
                            self.thumbs.invalidate(target);
                            if final_id != *target {
                                self.thumbs.invalidate(&final_id);
                            }
                            Ok(GallerySaveResult {
                                id: final_id, name: final_name, local_path: meta.local_path,
                                fingerprint: meta.fingerprint, modified_ms: meta.modified_ms, bytes: meta.bytes,
                                conflict_copy: None,
                            })
                        }
                        Err(GalleryBackendError::AlreadyExists(_)) => {
                            self.write_conflict_copy(target, parent_dir, &stem, device_name, &mut *write).await
                        }
                        Err(err) => Err(err),
                    }
                }
                SaveConflictAction::WriteConflictCopy { .. } => {
                    self.write_conflict_copy(target, parent_dir, &stem, device_name, &mut *write).await
                }
            }
        })
    }

    fn create_unique_entry<'a>(&'a self, folder: &'a FolderId, stack: Option<&'a str>, desired_name: &'a str) -> GalleryFuture<'a, Result<GalleryRef, GalleryBackendError>> {
        Box::pin(async move {
            self.ensure_writable(folder).await?;
            let clean = sanitize_name(desired_name, "Untitled");
            let dir = match stack {
                Some(s) => { validate_stack_path(s).map_err(map_name_error)?; s }
                None => "",
            };
            let existing = self.existing_stems(folder, dir).await;
            let refs: Vec<&str> = existing.iter().map(String::as_str).collect();
            let chosen = unique_name(&clean, &refs);
            let rel = join_rel(dir, &format!("{chosen}.{CAPY_EXT}"));
            Ok(GalleryRef { folder: folder.clone(), entry: GalleryEntryId::new(rel).map_err(GalleryBackendError::Invalid)? })
        })
    }

    fn rename_drawing<'a>(&'a self, id: &'a GalleryRef, new_name: &'a str) -> GalleryFuture<'a, Result<GalleryRef, GalleryBackendError>> {
        Box::pin(async move {
            id.validate().map_err(GalleryBackendError::Invalid)?;
            self.ensure_writable(&id.folder).await?;
            let (parent_dir, file_name) = split_rel(&id.entry.0);
            let current_stem = capy_stem(file_name).ok_or_else(|| GalleryBackendError::Invalid("Invalid gallery entry".into()))?;
            let existing = self.existing_stems(&id.folder, parent_dir).await;
            let refs: Vec<&str> = existing.iter().map(String::as_str).collect();
            let validated = validate_drawing_name(new_name, &refs, Some(current_stem)).map_err(map_name_error)?;
            let new_rel = join_rel(parent_dir, &format!("{validated}.{CAPY_EXT}"));
            let new_ref = GalleryRef { folder: id.folder.clone(), entry: GalleryEntryId::new(new_rel.clone()).map_err(GalleryBackendError::Invalid)? };
            if id.entry.0 != new_rel {
                if !self.store.case_insensitive() && existing.iter().any(|s| s == &validated) {
                    return Err(GalleryBackendError::AlreadyExists(validated));
                }
                self.store.rename_no_replace(&id.folder, &id.entry.0, &new_rel).await?;
            }
            self.thumbs.invalidate(id);
            Ok(new_ref)
        })
    }

    fn rename_stack<'a>(&'a self, location: Option<&'a FolderId>, old_path: &'a str, new_name: &'a str) -> GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>> {
        Box::pin(async move {
            let old_path = validate_stack_path(old_path).map_err(map_name_error)?;
            let parent = stack_parent(&old_path).unwrap_or("");
            let folders: Vec<StoreFolder> = self
                .store
                .folders()
                .into_iter()
                .filter(|folder| match location {
                    Some(id) => &folder.id == id,
                    None => folder.role != FolderRole::Custom,
                })
                .collect();
            let mut siblings = Vec::new();
            for folder in &folders {
                if self.ensure_readable(&folder.id).await.is_ok() {
                    siblings.extend(self.existing_stacks(&folder.id, parent).await);
                }
            }
            let refs: Vec<&str> = siblings.iter().map(String::as_str).collect();
            let validated = validate_stack_name(new_name, &refs, Some(stack_leaf(&old_path))).map_err(map_name_error)?;
            let new_path = stack_join(Some(parent), &validated);

            let mut renamed = Vec::new();
            for folder in &folders {
                if self.ensure_writable(&folder.id).await.is_err() { continue; }
                let stacks = self.existing_stacks(&folder.id, parent).await;
                if !stacks.iter().any(|s| s == stack_leaf(&old_path)) { continue; }
                if old_path != new_path {
                    if !self.store.case_insensitive() && stacks.iter().any(|s| s == &validated) {
                        return Err(GalleryBackendError::AlreadyExists(validated));
                    }
                    self.store.rename_no_replace(&folder.id, &old_path, &new_path).await?;
                }
                renamed.extend(self.moved_subtree(&folder.id, &old_path, &new_path).await);
            }
            Ok(renamed)
        })
    }

    fn duplicate_drawing<'a>(&'a self, id: &'a GalleryRef, dest_folder: &'a FolderId) -> GalleryFuture<'a, Result<GalleryRef, GalleryBackendError>> {
        Box::pin(async move {
            id.validate().map_err(GalleryBackendError::Invalid)?;
            self.ensure_readable(&id.folder).await?;
            self.ensure_writable(dest_folder).await?;
            let (parent_dir, file_name) = split_rel(&id.entry.0);
            let stem = capy_stem(file_name).ok_or_else(|| GalleryBackendError::Invalid("Invalid gallery entry".into()))?;
            let target_dir = if parent_dir == GALLERY_TRASH_DIR { "" } else { parent_dir };
            let mut source = self.store.open_read(&id.folder, &id.entry.0).await?;
            if !target_dir.is_empty() { self.store.mkdir(dest_folder, target_dir).await?; }
            let new_document = PortableId::random();
            let mut writer = |out: &mut dyn std::io::Write| source.copy_as_new_document(out, new_document);
            let (_, dst_rel, _) = self.write_unique_new(
                dest_folder,
                target_dir,
                |existing| unique_name(stem, existing),
                &mut writer,
            ).await?;
            Ok(GalleryRef { folder: dest_folder.clone(), entry: GalleryEntryId::new(dst_rel).map_err(GalleryBackendError::Invalid)? })
        })
    }

    fn move_to_stack<'a>(&'a self, ids: &'a [GalleryRef], stack_name: &'a str) -> GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>> {
        Box::pin(async move {
            let validated = if stack_name.is_empty() { String::new() } else { validate_stack_path(stack_name).map_err(map_name_error)? };
            self.move_entries_to_dir(ids, &validated).await
        })
    }

    fn unstack<'a>(&'a self, ids: &'a [GalleryRef]) -> GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>> {
        Box::pin(async move {
            let mut moved = Vec::with_capacity(ids.len());
            for id in ids {
                let up = stack_parent(split_rel(&id.entry.0).0).unwrap_or("").to_owned();
                moved.extend(self.move_entries_to_dir(std::slice::from_ref(id), &up).await?);
            }
            Ok(moved)
        })
    }

    fn ungroup_folder<'a>(&'a self, folder: &'a FolderId, path: &'a str) -> GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>> {
        Box::pin(async move {
            let path = validate_stack_path(path).map_err(map_name_error)?;
            self.ensure_writable(folder).await?;
            let parent = stack_parent(&path).unwrap_or("").to_owned();
            let children = self.store.list(folder, &path).await?;
            let drawings: Vec<GalleryRef> = children
                .iter()
                .filter(|e| !e.is_dir && capy_stem(&e.name).is_some())
                .filter_map(|e| GalleryEntryId::new(join_rel(&path, &e.name)).ok())
                .map(|entry| GalleryRef { folder: folder.clone(), entry })
                .collect();
            let mut moved = self.move_entries_to_dir(&drawings, &parent).await?;
            for child in children.iter().filter(|e| e.is_dir && is_listed_folder(&e.name)) {
                let taken = self.existing_stacks(folder, &parent).await;
                let refs: Vec<&str> = taken.iter().map(String::as_str).collect();
                let from = join_rel(&path, &child.name);
                let to = stack_join(Some(&parent), &unique_name(&child.name, &refs));
                self.store.rename_no_replace(folder, &from, &to).await?;
                moved.extend(self.moved_subtree(folder, &from, &to).await);
            }
            let _ = self.store.remove(folder, &path, false).await;
            Ok(moved)
        })
    }

    fn move_to_trash<'a>(&'a self, ids: &'a [GalleryRef], now_ms: u64) -> GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>> {
        Box::pin(async move {
            let mut moved = Vec::with_capacity(ids.len());
            let mut indices: BTreeMap<FolderId, TrashIndex> = BTreeMap::new();
            for id in ids {
                id.validate().map_err(GalleryBackendError::Invalid)?;
                self.ensure_writable(&id.folder).await?;
                let trash = self.store.trash_folder(&id.folder).unwrap_or_else(|| id.folder.clone());
                self.store.mkdir(&trash, GALLERY_TRASH_DIR).await?;
                let old_dir = split_rel(&id.entry.0).0;
                let original_stack = (!old_dir.is_empty() && old_dir != GALLERY_TRASH_DIR).then(|| old_dir.to_owned());
                if !indices.contains_key(&trash) {
                    let loaded = self.load_trash_index(&trash).await
                        .ok_or_else(|| GalleryBackendError::Io("Trash metadata is unreadable".into()))?;
                    indices.insert(trash.clone(), loaded);
                }
                let index = std::cell::RefCell::new(indices.remove(&trash).expect("loaded trash index"));
                let res = self.move_into_trash(&index, &id.folder, &id.entry.0, &trash, Some(TrashRecord { deleted_ms: now_ms, original_stack })).await;
                indices.insert(trash.clone(), index.into_inner());
                let dst_rel = res?;
                self.thumbs.invalidate(id);
                moved.push((id.clone(), GalleryRef { folder: trash, entry: GalleryEntryId::new(dst_rel).map_err(GalleryBackendError::Invalid)? }));
            }
            self.retire_home_folder_trash().await;
            Ok(moved)
        })
    }

    fn restore_from_trash<'a>(&'a self, ids: &'a [GalleryRef]) -> GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>> {
        Box::pin(async move {
            let mut restored = Vec::with_capacity(ids.len());
            let mut indices = BTreeMap::new();
            for id in ids {
                id.validate().map_err(GalleryBackendError::Invalid)?;
                let home = self
                    .store
                    .folders()
                    .into_iter()
                    .find(|folder| self.store.trash_folder(&folder.id).as_ref() == Some(&id.folder))
                    .map_or_else(|| id.folder.clone(), |folder| folder.id);
                self.ensure_writable(&home).await?;
                let (index, readable) = self.get_trash_index(&mut indices, &id.folder).await;
                let file_name = id.entry.file_name().to_owned();
                let stem = capy_stem(&file_name).ok_or_else(|| GalleryBackendError::Invalid("Invalid gallery entry".into()))?;
                let original_stack = (*readable).then(|| index.original_stack(&file_name).map(str::to_owned)).flatten();
                let target_dir = original_stack.as_deref().unwrap_or("");
                if !target_dir.is_empty() { self.store.mkdir(&home, target_dir).await?; }
                let (_, dst_rel, ()) = self.commit_unique(
                    &home,
                    target_dir,
                    |existing| restore_target(stem, original_stack.as_deref(), existing).1,
                    |_, rel| {
                        let home = &home;
                        async move { self.store.move_between(&id.folder, &id.entry.0, home, &rel).await }
                    },
                ).await?;
                if let Some((idx, true)) = indices.get_mut(&id.folder) {
                    idx.entries.remove(&file_name);
                }
                self.thumbs.invalidate(id);
                restored.push((id.clone(), GalleryRef { folder: home, entry: GalleryEntryId::new(dst_rel).map_err(GalleryBackendError::Invalid)? }));
            }
            self.flush_trash_indices(indices).await;
            self.retire_home_folder_trash().await;
            Ok(restored)
        })
    }

    fn delete_permanently<'a>(&'a self, ids: &'a [GalleryRef]) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
        Box::pin(async move {
            let mut indices = BTreeMap::new();
            for id in ids {
                id.validate().map_err(GalleryBackendError::Invalid)?;
                self.ensure_writable(&id.folder).await?;
                let (old_dir, file_name) = split_rel(&id.entry.0);
                match self.store.remove(&id.folder, &id.entry.0, false).await {
                    Ok(()) | Err(GalleryBackendError::NotFound(_)) => {}
                    Err(err) => return Err(err),
                }
                    self.thumbs.invalidate(id);
                if old_dir == GALLERY_TRASH_DIR {
                    let (index, readable) = self.get_trash_index(&mut indices, &id.folder).await;
                    if *readable { index.entries.remove(file_name); }
                }
            }
            self.flush_trash_indices(indices).await;
            self.retire_home_folder_trash().await;
            Ok(())
        })
    }

    fn empty_trash(&self) -> GalleryFuture<'_, Result<(), GalleryBackendError>> {
        Box::pin(async move {
            for folder in self.store.folders().into_iter().chain(self.private_trash_folders()) {
                if self.ensure_writable(&folder.id).await.is_err() { continue; }
                let children = match self.store.list(&folder.id, GALLERY_TRASH_DIR).await {
                    Ok(list) => list,
                    Err(GalleryBackendError::NotFound(_)) => continue,
                    Err(err) => return Err(err),
                };
                for child in children.into_iter().filter(|c| !c.is_dir) {
                    let rel = join_rel(GALLERY_TRASH_DIR, &child.name);
                    if let Ok(entry) = GalleryEntryId::new(rel.clone()) {
                        self.thumbs.invalidate(&GalleryRef { folder: folder.id.clone(), entry });
                    }
                    match self.store.remove(&folder.id, &rel, false).await {
                        Ok(()) | Err(GalleryBackendError::NotFound(_)) => {}
                        Err(err) => return Err(err),
                    }
                }
                let _ = self.store.remove(&folder.id, GALLERY_TRASH_DIR, folder.role != FolderRole::Custom).await;
            }
            Ok(())
        })
    }

    fn move_to_primary<'a>(&'a self, ids: &'a [GalleryRef]) -> GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>> {
        Box::pin(async move {
            let primary = self.primary_folder()?;
            self.move_to_location(ids, &primary.id, None).await
        })
    }

    fn create_folder<'a>(&'a self, folder: &'a FolderId, parent: Option<&'a str>, name: &'a str) -> GalleryFuture<'a, Result<String, GalleryBackendError>> {
        Box::pin(async move {
            self.ensure_writable(folder).await?;
            let parent = match parent.filter(|parent| !parent.is_empty()) {
                Some(parent) => validate_stack_path(parent).map_err(map_name_error)?,
                None => String::new(),
            };
            let existing = self.existing_stacks(folder, &parent).await;
            let refs: Vec<&str> = existing.iter().map(String::as_str).collect();
            let validated = validate_stack_name(name, &refs, None).map_err(map_name_error)?;
            let path = stack_join(Some(&parent), &validated);
            self.store.mkdir(folder, &path).await?;
            Ok(path)
        })
    }

    fn delete_empty_folder<'a>(&'a self, folder: &'a FolderId, name: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
        Box::pin(async move {
            self.ensure_writable(folder).await?;
            let validated = validate_stack_path(name).map_err(map_name_error)?;
            match self.store.list(folder, &validated).await {
                Ok(children) if children.is_empty() => {}
                Ok(_) => return Err(GalleryBackendError::Invalid(format!("{validated} still has files in it"))),
                Err(GalleryBackendError::NotFound(_)) => return Ok(()),
                Err(err) => return Err(err),
            }
            match self.store.remove(folder, &validated, false).await {
                Err(GalleryBackendError::NotFound(_)) => Ok(()),
                other => other,
            }
        })
    }

    fn move_to_location<'a>(&'a self, ids: &'a [GalleryRef], dest_folder: &'a FolderId, dest_stack: Option<&'a str>) -> GalleryFuture<'a, Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError>> {
        Box::pin(async move {
            self.ensure_writable(dest_folder).await?;
            let explicit_dir = match dest_stack {
                Some(s) if !s.is_empty() => {
                    let validated = validate_stack_path(s).map_err(map_name_error)?;
                    self.store.mkdir(dest_folder, &validated).await?;
                    Some(validated)
                }
                Some(_) => Some(String::new()),
                None => None,
            };
            let mut moved = Vec::with_capacity(ids.len());
            for id in ids {
                id.validate().map_err(GalleryBackendError::Invalid)?;
                let (old_dir, file_name) = split_rel(&id.entry.0);
                let target_dir = explicit_dir
                    .as_deref()
                    .unwrap_or_else(|| if old_dir == GALLERY_TRASH_DIR { "" } else { old_dir });
                if &id.folder == dest_folder {
                    if old_dir == target_dir
                        || (self.store.case_insensitive()
                            && !old_dir.is_empty()
                            && !target_dir.is_empty()
                            && layer_ui::gallery::naming::names_collide(old_dir, target_dir))
                    {
                        moved.push((id.clone(), id.clone()));
                        continue;
                    }
                    let mut single = self.move_entries_to_dir(std::slice::from_ref(id), target_dir).await?;
                    moved.append(&mut single);
                    continue;
                }
                self.ensure_readable(&id.folder).await?;
                let stem = capy_stem(file_name).ok_or_else(|| GalleryBackendError::Invalid("Invalid gallery entry".into()))?;
                let mut source = self.store.open_read(&id.folder, &id.entry.0).await?;
                if !target_dir.is_empty() { self.store.mkdir(dest_folder, target_dir).await?; }
                let mut writer = |out: &mut dyn std::io::Write| source.copy_bytes(out);
                let (_, dst_rel, _) = self.write_unique_new(
                    dest_folder,
                    target_dir,
                    |existing| unique_name(stem, existing),
                    &mut writer,
                ).await?;
                self.store.remove(&id.folder, &id.entry.0, false).await?;
                    self.thumbs.invalidate(id);
                moved.push((id.clone(), GalleryRef { folder: dest_folder.clone(), entry: GalleryEntryId::new(dst_rel).map_err(GalleryBackendError::Invalid)? }));
            }
            Ok(moved)
        })
    }

    fn import_file<'a>(&'a self, folder: &'a FolderId, source_path: &'a Path, desired_name: &'a str, stack: Option<&'a str>) -> GalleryFuture<'a, Result<GalleryRef, GalleryBackendError>> {
        Box::pin(async move {
            #[cfg(target_arch = "wasm32")]
            {
                let _ = (folder, source_path, desired_name, stack);
                Err(GalleryBackendError::Invalid("File path import is unsupported on Web".into()))
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                self.ensure_writable(folder).await?;
                let clean = sanitize_name(desired_name, "Untitled");
                let target_dir = match stack {
                    Some(s) => {
                        validate_stack_path(s).map_err(map_name_error)?;
                        self.store.mkdir(folder, s).await?;
                        s
                    }
                    None => "",
                };
                let mut writer = |out: &mut dyn std::io::Write| {
                    let mut src = std::fs::File::open(source_path).map_err(|e| e.to_string())?;
                    std::io::copy(&mut src, out).map(drop).map_err(|e| e.to_string())
                };
                let (_, rel, _) = self.write_unique_new(
                    folder,
                    target_dir,
                    |existing| unique_name(&clean, existing),
                    &mut writer,
                ).await?;
                Ok(GalleryRef { folder: folder.clone(), entry: GalleryEntryId::new(rel).map_err(GalleryBackendError::Invalid)? })
            }
        })
    }

    fn start_download<'a>(&'a self, id: &'a GalleryRef) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
        Box::pin(async move {
            id.validate().map_err(GalleryBackendError::Invalid)?;
            self.store.start_download(&id.folder, &id.entry.0).await
        })
    }

    fn reconnect_folder<'a>(&'a self, uri: &'a str, name: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
        self.store.reconnect_folder(uri, name)
    }

    fn reconnect_initial_uri(&self) -> Option<String> { self.store.reconnect_initial_uri() }
    fn local_watch_roots(&self) -> Vec<PathBuf> { self.store.local_watch_roots() }
    fn set_added_folders(&self, folders: &[layer_ui::SavedAddedFolder]) -> Vec<(FolderId, String)> { self.store.set_added_folders(folders) }
    fn is_primary_folder_token(&self, token: &str) -> bool { self.store.is_primary_folder_token(token) }

    fn stage_dir<'a>(
        &'a self,
        folder: &'a FolderId,
        stack: Option<&'a str>,
    ) -> GalleryFuture<'a, Result<GalleryStageTarget, GalleryBackendError>> {
        Box::pin(async move {
            self.ensure_writable(folder).await?;
            let validated_stack = match stack {
                Some(s) => {
                    validate_stack_path(s).map_err(map_name_error)?;
                    self.store.mkdir(folder, s).await?;
                    Some(s.to_owned())
                }
                None => None,
            };
            #[cfg(not(target_arch = "wasm32"))]
            let dir = self.store.stage_dir(folder, validated_stack.as_deref().unwrap_or("")).await?;
            #[cfg(target_arch = "wasm32")]
            let dir = None;
            Ok(GalleryStageTarget { dir, stack: validated_stack })
        })
    }

    fn publish_staged_file<'a>(
        &'a self,
        staged: &'a mut StagedGalleryFile,
        desired_name: &'a str,
        fingerprint: DestinationFingerprint,
        before_publish: BeforePublishFn<'a>,
    ) -> GalleryFuture<'a, Result<GallerySaveResult, GalleryBackendError>> {
        Box::pin(async move {
            if !staged.is_synced() {
                return Err(GalleryBackendError::Invalid(
                    "Staged gallery file must be synced before publication".into(),
                ));
            }
            let folder = staged.folder().clone();
            self.ensure_writable(&folder).await?;
            let target_dir = match staged.stack() {
                Some(s) => {
                    validate_stack_path(s).map_err(map_name_error)?;
                    self.store.mkdir(&folder, s).await?;
                    s.to_owned()
                }
                None => String::new(),
            };
            let clean = sanitize_name(desired_name, "Untitled");
            #[cfg(not(target_arch = "wasm32"))]
            let staged_path = staged.path().map(Path::to_path_buf);
            let staged_writer = staged.stream_writer();
            let (chosen, rel, (meta, moved)) = self
                .commit_unique(
                    &folder,
                    &target_dir,
                    |existing| unique_name(&clean, existing),
                    |_chosen, rel| {
                        let gate = before_publish();
                        let folder = folder.clone();
                        let fingerprint = fingerprint.clone();
                        #[cfg(not(target_arch = "wasm32"))]
                        let staged_path = staged_path.clone();
                        let staged_writer = staged_writer.clone();
                        async move {
                            gate?;
                            #[cfg(not(target_arch = "wasm32"))]
                            if let Some(path) = staged_path.as_deref() {
                                return self
                                    .store
                                    .publish_staged_path(&folder, path, &rel, fingerprint)
                                    .await;
                            }
                            let stream = staged_writer.ok_or_else(|| {
                                GalleryBackendError::Invalid("Staged gallery payload is missing".into())
                            })?;
                            let mut writer = |out: &mut dyn std::io::Write| stream(out);
                            let mut meta = self.store.write_new(&folder, &rel, &mut writer).await?;
                            meta.fingerprint = fingerprint;
                            Ok((meta, false))
                        }
                    },
                )
                .await?;
            if moved {
                staged.mark_committed();
            }
            let final_rel = meta.actual_rel_path.unwrap_or(rel);
            let final_name = capy_stem(split_rel(&final_rel).1)
                .map_or(chosen, str::to_owned);
            let id = GalleryRef {
                folder,
                entry: GalleryEntryId::new(final_rel).map_err(GalleryBackendError::Invalid)?,
            };
            self.thumbs.invalidate(&id);
            Ok(GallerySaveResult {
                id,
                name: final_name,
                local_path: meta.local_path,
                fingerprint: meta.fingerprint,
                modified_ms: meta.modified_ms,
                bytes: meta.bytes,
                conflict_copy: None,
            })
        })
    }
}

fn restore_index_entry(index: &mut TrashIndex, key: String, previous: Option<TrashRecord>) {
    match previous {
        Some(prev) => { index.entries.insert(key, prev); }
        None => { index.entries.remove(&key); }
    }
}

fn decode_png_rgba(png: &[u8]) -> Result<GalleryDecodedThumb, String> {
    let preview = Preview::decode(Arc::from(png))?;
    let [width, height] = preview.size();
    Ok(GalleryDecodedThumb { width, height, rgba: premultiply_rgba(preview.pixels()) })
}

fn map_name_error(error: NameError) -> GalleryBackendError {
    match error {
        NameError::AlreadyExists { name } | NameError::StackExists { name } => GalleryBackendError::AlreadyExists(name),
        other => GalleryBackendError::Invalid(format!("{other:?}")),
    }
}

fn mix_u64(hash: &mut u64, value: u64) {
    for byte in value.to_le_bytes() {
        *hash ^= u64::from(byte);
        *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
}

fn mix_str(hash: &mut u64, text: &str) {
    for byte in text.as_bytes() {
        *hash ^= u64::from(*byte);
        *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
}


fn mix_entry_stamp(hash: &mut u64, name: &str, modified_ms: u64, bytes: u64) {
    mix_str(hash, name);
    mix_u64(hash, modified_ms);
    mix_u64(hash, bytes);
}
