use super::write_turn::{WriteTo, begin_replacing, go_on, take_turn};
use super::thumb_cache::{MemoryThumbStore, ThumbCacheWrite, ThumbnailCache};
use super::{
    BeforePublishFn, CachedThumbnail, FileChange, GalleryBackend, GalleryBackendError, GalleryChange, GalleryDecodedThumb, GalleryFuture,
    GalleryListing, GalleryListingEntry, GallerySaveResult, GalleryStageTarget, GalleryStore,
    ImageThumbSource, Listing, LocalFiles, OpenedGalleryFile, Over, PackageWriter, SaveStore, StagedGalleryFile, StagedStoreWrite, StoreEntry, StoreFolder, StoreRead, StoreWriteMeta,
    ThumbImage, ThumbMeta, ThumbRead, ThumbnailRead, WriteFn, capy_stem, cloud_state_allows_read, join_rel, premultiply_rgba, split_rel,
};
use layer_core::{PortableId, ProjectLimits};
use layer_core::package::codec::{PackageSummary, read_summary};
use layer_ui::{
    DestinationFingerprint, SaveTargetDecision, before_write,
    observe_limit, verified_write,
};
use layer_ui::gallery::{
    CloudState, FileObservation, FolderId, FolderRole, GALLERY_TRASH_DIR, GALLERY_TRASH_META_FILE,
    GalleryAccessState, GalleryDrawing, GalleryEntryId, GalleryFolder, GalleryImportable, GalleryRef, NameError,
    TrashIndex, TrashRecord, conflict_copy_name, expired_trash_files,
    MAX_FOLDER_DEPTH, MAX_LISTED_FOLDERS, is_listed_folder, listed_import_kind,
    restore_target, sanitize_name, stack_join, stack_leaf, stack_parent, stack_within, unique_name,
    validate_drawing_name, validate_stack_name, validate_stack_path,
};
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

const CAPY_EXT: &str = "capy";
const MAX_TRASH_META_BYTES: u64 = 4 * 1024 * 1024;
const MAX_UNIQUE_RETRIES: usize = 256;
const MAX_MEMORY_THUMB_BYTES: u64 = 16 << 20;

enum EntryPlacement {
    Root,
    Stack(String),
    Trashed {
        deleted_ms: u64,
        original_stack: Option<String>,
    },
}

pub(super) async fn save_checked<S: GalleryStore + ?Sized>(
    store: &S,
    folder: &FolderId,
    rel_path: &str,
    write_to: WriteTo<'_>,
    device_name: &str,
    cancelled: &AtomicBool,
    write: WriteFn<'_>,
) -> Result<(String, StoreWriteMeta, Option<String>), GalleryBackendError> {
    let staged = store.stage_write(folder, split_rel(rel_path).0, matches!(write_to, WriteTo::New), write).await;
    save_staged(store, folder, rel_path, write_to, device_name, cancelled, staged).await
}

pub async fn save_staged<S: SaveStore + ?Sized>(
    store: &S,
    folder: &FolderId,
    rel_path: &str,
    write_to: WriteTo<'_>,
    device_name: &str,
    cancelled: &AtomicBool,
    staged: Result<StagedStoreWrite, GalleryBackendError>,
) -> Result<(String, StoreWriteMeta, Option<String>), GalleryBackendError> {
    let staged = match staged {
        Err(err) if !matches!(err, GalleryBackendError::ReadOnly(_)) => return Err(err),
        staged => staged,
    };
    let (parent_dir, file_name) = split_rel(rel_path);
    let stem = Some(layer_ui::gallery::capy_file_stem(file_name)).filter(|s| !s.is_empty()).unwrap_or("Drawing");
    let (known, replacing) = match write_to {
        WriteTo::New => (&[][..], None),
        WriteTo::Over { known, guard } => {
            (known, Some(begin_replacing(staged.as_ref(), guard, cancelled).await?))
        }
    };
    let observed;
    let over = match &replacing {
        None => Some(Over::Nothing),
        Some(replacing) => {
            observed = store.observe_file(folder, rel_path, Some(observe_limit(known))).await;
            match before_write(known, &observed) {
                SaveTargetDecision::Replace(seen) => {
                    Some(Over::Exactly(seen, replacing.permit().map_err(Clone::clone)?))
                }
                SaveTargetDecision::Beside => None,
                SaveTargetDecision::Gone => return Err(GalleryBackendError::NotFound(rel_path.to_owned())),
                SaveTargetDecision::Keep => return Err(GalleryBackendError::Unreachable("Drawings folder can't be reached".into())),
            }
        }
    };
    let mut staged = match staged {
        Err(err) if over.is_none() => return Err(GalleryBackendError::CannotCreateBeside(err.to_string())),
        staged => staged?,
    };
    go_on(cancelled)?;
    let intended = staged.fingerprint().clone();
    let committed = match over {
        Some(over) => match store.commit_staged(folder, rel_path, over, &mut staged).await {
            Err(GalleryBackendError::AlreadyExists(_)) => None,
            Err(error) => return Err(failed_commit(store, folder, rel_path, known, &staged, error).await),
            Ok(meta) => Some(meta),
        },
        None => None,
    };
    let (final_rel, conflict_copy, mut meta) = match committed {
        Some(meta) => (meta.actual_rel_path.clone().unwrap_or_else(|| rel_path.to_owned()), None, meta),
        None => commit_staged_beside(store, folder, parent_dir, stem, device_name, &mut staged).await?,
    };
    drop(staged);
    if !verified_write(&intended, &store.observe_file(folder, &final_rel, Some(intended.bytes.saturating_add(1))).await) {
        return Err(GalleryBackendError::Unverified { target: final_rel, written: vec![intended], cause: Box::new(GalleryBackendError::Io("Saved drawing could not be verified".into())) });
    }
    meta.fingerprint = intended;
    Ok((final_rel, meta, conflict_copy))
}

async fn failed_commit<S: SaveStore + ?Sized>(
    store: &S, folder: &FolderId, rel_path: &str, known: &[DestinationFingerprint], staged: &StagedStoreWrite, error: GalleryBackendError,
) -> GalleryBackendError {
    let intended = staged.fingerprint();
    let left = store.observe_file(folder, rel_path, Some(observe_limit(known).max(intended.bytes.saturating_add(1)))).await;
    match (before_write(known, &left), error) {
        (SaveTargetDecision::Replace(_), GalleryBackendError::NotFound(detail)) => GalleryBackendError::Unreachable(detail),
        (SaveTargetDecision::Replace(_), error) => error,
        (SaveTargetDecision::Gone | SaveTargetDecision::Keep, error) if known.is_empty() => error,
        (SaveTargetDecision::Gone, _) => GalleryBackendError::NotFound(rel_path.to_owned()),
        (SaveTargetDecision::Beside | SaveTargetDecision::Keep, error) => {
            let mut written = vec![intended.clone()];
            if let FileObservation::Present(start) = left && staged.begins_with(&start) { written.push(start); }
            GalleryBackendError::Unverified { target: rel_path.to_owned(), written, cause: Box::new(error) }
        }
    }
}

async fn commit_staged_beside<S: SaveStore + ?Sized>(
    store: &S, folder: &FolderId, dir: &str, stem: &str, device_name: &str, staged: &mut StagedStoreWrite,
) -> Result<(String, Option<String>, StoreWriteMeta), GalleryBackendError> {
    commit_staged_unique(store, folder, dir, staged, |e| conflict_copy_name(stem, device_name, e))
        .await
        .map(|(name, rel, meta)| (rel, Some(name), meta))
        .map_err(|err| match err { GalleryBackendError::ReadOnly(msg) => GalleryBackendError::CannotCreateBeside(msg), other => other })
}

async fn commit_staged_unique<S: SaveStore + ?Sized>(
    store: &S,
    folder: &FolderId,
    dir: &str,
    staged: &mut StagedStoreWrite,
    mut pick: impl FnMut(&[&str]) -> String,
) -> Result<(String, String, StoreWriteMeta), GalleryBackendError> {
    let mut tried = Vec::new();
    for _ in 0..MAX_UNIQUE_RETRIES {
        let mut existing = store.existing_stems(folder, dir).await?;
        existing.extend(tried.iter().cloned());
        let refs: Vec<&str> = existing.iter().map(String::as_str).collect();
        let chosen = pick(&refs);
        let rel = join_rel(dir, &format!("{chosen}.{CAPY_EXT}"));
        match store.commit_staged(folder, &rel, Over::Nothing, staged).await {
            Ok(meta) => {
                let final_rel = meta.actual_rel_path.clone().unwrap_or(rel);
                let final_name = capy_stem(split_rel(&final_rel).1).map(str::to_owned).unwrap_or(chosen);
                return Ok((final_name, final_rel, meta));
            }
            Err(GalleryBackendError::AlreadyExists(_)) => tried.push(chosen),
            Err(err) => return Err(err),
        }
    }
    Err(GalleryBackendError::AlreadyExists("Could not choose a unique file name".into()))
}

type ReadFolder = fn(Result<Listing<StoreEntry>, GalleryBackendError>) -> Result<Option<Vec<StoreEntry>>, GalleryBackendError>;

pub struct FolderGallery<S: GalleryStore> {
    store: S,
    thumbs: ThumbnailCache,
}

impl<S: GalleryStore> FolderGallery<S> {
    pub fn with_memory_cache(store: S) -> Self {
        Self::with_cache(
            store,
            ThumbnailCache::with_store_limit(Arc::new(MemoryThumbStore::new()), MAX_MEMORY_THUMB_BYTES),
        )
    }

    pub fn with_cache(store: S, cache: ThumbnailCache) -> Self {
        Self { store, thumbs: cache }
    }

    pub fn store(&self) -> &S { &self.store }
    pub(crate) fn store_mut(&mut self) -> &mut S { &mut self.store }

    async fn put_thumb(&self, id: &GalleryRef, modified_ms: u64, bytes: u64, meta: ThumbMeta, image: Option<ThumbImage>) {
        if self.thumbs.put(id, modified_ms, bytes, meta, image.as_ref()).await.is_err() {
            self.thumbs.invalidate(id).await;
        }
    }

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
        let Ok(children) = self.store.list(folder, GALLERY_TRASH_DIR).await.and_then(Listing::whole) else { return false };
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

    async fn ensure_entry_writable(&self, id: &GalleryRef) -> Result<(), GalleryBackendError> {
        id.validate().map_err(GalleryBackendError::Invalid)?;
        self.ensure_writable(&id.folder).await.map(drop)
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
        self.store.existing_stems(folder, rel_dir).await.unwrap_or_default()
    }

    async fn existing_stacks(&self, folder: &FolderId, parent: &str) -> Vec<String> {
        self.store.list(folder, parent).await.map(Listing::so_far).unwrap_or_default().into_iter()
            .filter(|e| e.is_dir && is_listed_folder(&e.name))
            .map(|e| e.name)
            .collect()
    }

    async fn walk_folders(
        &self,
        folder: &FolderId,
        top: &str,
        children: &[StoreEntry],
        limit: usize,
        read: ReadFolder,
    ) -> Result<Vec<(String, Vec<StoreEntry>)>, GalleryBackendError> {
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
            let Some(entries) = read(self.store.list(folder, &path).await)? else { continue };
            if depth_of(&path) < MAX_FOLDER_DEPTH {
                queue.extend(entries.iter().filter(|e| e.is_dir && is_listed_folder(&e.name)).map(|e| join_rel(&path, &e.name)));
            }
            walked.push((path, entries));
        }
        Ok(walked)
    }

    async fn directory_tree(&self, folder: &FolderId, stamp: &mut u64) -> Result<Vec<(String, Vec<StoreEntry>)>, GalleryBackendError> {
        let root = self.store.list(folder, "").await?.so_far();
        let mut tree = self.walk_folders(folder, "", &root, MAX_LISTED_FOLDERS, |listing| Ok(listing.ok().map(Listing::so_far))).await?;
        if root.iter().any(|e| e.is_dir && e.name == GALLERY_TRASH_DIR) {
            tree.push((GALLERY_TRASH_DIR.to_owned(), self.store.list(folder, GALLERY_TRASH_DIR).await.map(Listing::so_far).unwrap_or_default()));
        }
        tree.insert(0, (String::new(), root));
        for (path, children) in &tree {
            *stamp ^= directory_fingerprint(folder, path, children);
        }
        Ok(tree)
    }

    async fn private_trash_entries(&self, folder: &FolderId, stamp: &mut u64) -> Vec<StoreEntry> {
        let children = self.store.list(folder, GALLERY_TRASH_DIR).await.map(Listing::so_far).unwrap_or_default();
        *stamp ^= directory_fingerprint(folder, GALLERY_TRASH_DIR, &children);
        children
    }

    pub(super) async fn delete_empty_folder(&self, folder: &FolderId, name: &str) -> Result<(), GalleryBackendError> {
        self.ensure_writable(folder).await?;
        let validated = validate_stack_path(name).map_err(map_name_error)?;
        let children = match self.store.list(folder, &validated).await.and_then(Listing::whole) {
            Ok(children) if children.iter().all(|e| !e.is_dir && matches!(e.name.as_str(), ".DS_Store" | "Thumbs.db")) => children,
            Ok(_) => return Err(GalleryBackendError::HoldsOtherFiles(stack_leaf(&validated).to_owned())),
            Err(GalleryBackendError::NotFound(_)) => return Ok(()),
            Err(err) => return Err(err),
        };
        for child in &children {
            match self.store.remove(folder, &join_rel(&validated, &child.name), false).await {
                Ok(()) | Err(GalleryBackendError::NotFound(_)) => {}
                Err(err) => return Err(err),
            }
        }
        match self.store.remove(folder, &validated, false).await {
            Err(GalleryBackendError::NotFound(_)) => Ok(()),
            other => other,
        }
    }

    async fn move_subtree(&self, change: &mut GalleryChange, folder: &FolderId, from: &str, to: &str) -> Result<(), GalleryBackendError> {
        let named = |rel| Ok(GalleryRef { folder: folder.clone(), entry: GalleryEntryId::new(rel).map_err(GalleryBackendError::Invalid)? });
        let mut pairs = Vec::new();
        for rel in self.subtree_drawings(folder, from).await? {
            let new_rel = format!("{to}{}", &rel[from.len()..]);
            pairs.push((named(rel)?, named(new_rel)?));
        }
        if let Some(parent) = stack_parent(to).filter(|parent| stack_parent(from) != Some(parent)) { self.store.mkdir(folder, parent).await?; }
        let _turn = take_turn().await?;
        let renamed = if from == to { Ok(()) } else { self.store.rename_no_replace(folder, from, to).await };
        for (old, new) in pairs {
            let done = self.settle(&old, new, renamed.clone()).await;
            self.record(change, &old, Ok(done)).await;
        }
        renamed
    }

    fn same_path(&self, a: &str, b: &str) -> bool {
        a == b || (self.store.case_insensitive() && layer_ui::gallery::naming::names_collide(a, b))
    }

    async fn sees(&self, id: &GalleryRef) -> Option<bool> {
        match self.store.observe_file(&id.folder, &id.entry.0, Some(0)).await {
            FileObservation::Missing => Some(false),
            FileObservation::Present(_) => Some(true),
            FileObservation::Unreadable => None,
        }
    }

    async fn settle(&self, from: &GalleryRef, to: GalleryRef, done: Result<(), GalleryBackendError>) -> FileChange {
        let Err(error) = done else { return FileChange::Moved(to) };
        if matches!(error, GalleryBackendError::AlreadyExists(_)) || (from.folder == to.folder && self.same_path(&from.entry.0, &to.entry.0)) {
            return FileChange::Failed(error);
        }
        match (self.sees(from).await, self.sees(&to).await) {
            (_, Some(false)) => FileChange::Failed(error),
            (Some(false), Some(true)) => FileChange::Moved(to),
            (old, _) => FileChange::Doubled { to, old_seen: old == Some(true), error },
        }
    }

    async fn record(&self, change: &mut GalleryChange, id: &GalleryRef, done: Result<FileChange, GalleryBackendError>) {
        let done = done.unwrap_or_else(FileChange::Failed);
        match &done {
            FileChange::Moved(to) => self.thumbs.carry(id, to, false).await,
            FileChange::Removed => self.thumbs.invalidate(id).await,
            FileChange::Doubled { .. } | FileChange::Failed(_) => {}
        }
        change.files.push((id.clone(), done));
    }

    async fn has_sibling(&self, folder: &FolderId, path: &str, dirs_only: bool) -> Result<bool, GalleryBackendError> {
        let (parent, leaf) = (stack_parent(path).unwrap_or(""), stack_leaf(path));
        let entries = match self.store.list(folder, parent).await {
            Ok(listing) => listing.whole()?,
            Err(GalleryBackendError::NotFound(_)) => return Ok(false),
            Err(err) => return Err(err),
        };
        Ok(entries.iter().any(|e| (!dirs_only || e.is_dir) && self.same_path(&e.name, leaf)))
    }

    async fn walk_subtree(&self, folder: &FolderId, path: &str) -> Result<Vec<(String, Vec<StoreEntry>)>, GalleryBackendError> {
        let top = self.store.list(folder, path).await?.whole()?;
        let mut walked = self.walk_folders(folder, path, &top, usize::MAX, |listing| listing?.whole().map(Some)).await?;
        walked.insert(0, (path.to_owned(), top));
        Ok(walked)
    }

    async fn subtree_drawings(&self, folder: &FolderId, path: &str) -> Result<Vec<String>, GalleryBackendError> {
        Ok(self
            .walk_subtree(folder, path)
            .await?
            .into_iter()
            .flat_map(|(dir, entries)| {
                entries.into_iter().filter(|e| !e.is_dir && capy_stem(&e.name).is_some()).map(move |e| join_rel(&dir, &e.name))
            })
            .collect())
    }

    async fn copy_drawing_to(&self, id: &GalleryRef, dest_folder: &FolderId, target_dir: &str) -> Result<GalleryRef, GalleryBackendError> {
        id.validate().map_err(GalleryBackendError::Invalid)?;
        self.ensure_readable(&id.folder).await?;
        self.ensure_writable(dest_folder).await?;
        let stem = capy_stem(split_rel(&id.entry.0).1).ok_or_else(|| GalleryBackendError::Invalid("Invalid gallery entry".into()))?;
        let mut source = self.store.open_read(&id.folder, &id.entry.0).await?;
        if !target_dir.is_empty() { self.store.mkdir(dest_folder, target_dir).await?; }
        let new_document = PortableId::random();
        let mut writer = |out: &mut dyn std::io::Write| source.copy_as_new_document(out, new_document);
        let (_, dst_rel, _) = self.write_unique_new(dest_folder, target_dir, |existing| unique_name(stem, existing), &mut writer).await?;
        let copy = GalleryRef { folder: dest_folder.clone(), entry: GalleryEntryId::new(dst_rel).map_err(GalleryBackendError::Invalid)? };
        self.thumbs.carry(id, &copy, true).await;
        Ok(copy)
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

    fn reads_for_thumbnail(&self, folder: &FolderId, cloud: CloudState) -> bool {
        cloud_state_allows_read(cloud) && !self.store.fetches_whole_file_on_open(folder)
    }

    async fn read_entry_summary(&self, folder: &FolderId, rel_path: &str) -> Result<PackageSummary, GalleryBackendError> {
        summary_of(self.store.open_read(folder, rel_path).await?)
    }

    fn summary_meta(summary: &PackageSummary) -> ThumbMeta {
        let has_import_report = summary.import_report.is_some();
        let has_import_notes = summary.import_report.as_ref().is_some_and(|r| r.active_note_count > 0);
        ThumbMeta { canvas_size: summary.canvas_size, has_import_report, has_import_notes }
    }

    async fn cache_summary(&self, id: &GalleryRef, modified_ms: u64, bytes: u64, summary: &PackageSummary) -> ThumbMeta {
        let meta = Self::summary_meta(summary);
        self.put_thumb(id, modified_ms, bytes, meta, summary.preview.as_ref().map(|preview| ThumbImage::png(preview.encoded().clone()))).await;
        meta
    }

    fn listed_importable(&self, folder: &StoreFolder, rel: String, stack: Option<&str>, child: &StoreEntry) -> Option<GalleryImportable> {
        listed_import_kind(&child.name)?;
        let entry = GalleryEntryId::new(rel).ok()?;
        let id = GalleryRef { folder: folder.id.clone(), entry };
        let preview_size = self.thumbs.meta_exact(&id, child.modified_ms, child.len).and_then(|meta| meta.canvas_size);
        Some(GalleryImportable {
            id,
            stack: stack.map(str::to_owned),
            modified_ms: child.modified_ms,
            bytes: child.len,
            cloud: child.cloud,
            preview_size,
        })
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
        self.store.write_metadata(folder, &meta_rel, &bytes).await
    }

    fn build_listing_entry(
        &self,
        folder: &StoreFolder,
        rel: String,
        stem: &str,
        child: StoreEntry,
        placement: EntryPlacement,
    ) -> Option<GalleryListingEntry> {
        let entry_id = GalleryEntryId::new(rel).ok()?;
        let id = GalleryRef { folder: folder.id.clone(), entry: entry_id };
        let exact = self.thumbs.meta_exact(&id, child.modified_ms, child.len);
        let known = if self.reads_for_thumbnail(&id.folder, child.cloud) { exact } else { exact.or_else(|| self.thumbs.meta_latest(&id)) };
        let ThumbMeta { canvas_size, has_import_report, has_import_notes } = known.unwrap_or_default();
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

    async fn scan_trash_dir(&self, folder: &StoreFolder, now_ms: u64, raw_children: Vec<StoreEntry>, entries: &mut Vec<GalleryListingEntry>) {
        if raw_children.is_empty() { return; }
        let loaded = self.load_trash_index(&folder.id).await;
        let index_readable = loaded.is_some();
        let mut index = loaded.unwrap_or_default();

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
            if let Some(item) = self.build_listing_entry(folder, rel, &stem, child, EntryPlacement::Trashed { deleted_ms, original_stack: orig }) {
                entries.push(item);
            }
        }
    }

    fn scan_directory(&self, folder: &StoreFolder, path: &str, children: Vec<StoreEntry>, entries: &mut Vec<GalleryListingEntry>, importables: &mut Vec<GalleryImportable>) {
        let stack = (!path.is_empty()).then_some(path);
        for child in children {
            if child.is_dir || child.name.starts_with('.') { continue; }
            let rel = join_rel(path, &child.name);
            let Some(stem) = capy_stem(&child.name).map(str::to_owned) else {
                importables.extend(self.listed_importable(folder, rel, stack, &child));
                continue;
            };
            let placement = stack.map_or(EntryPlacement::Root, |name| EntryPlacement::Stack(name.to_owned()));
            if let Some(item) = self.build_listing_entry(folder, rel, &stem, child, placement) {
                entries.push(item);
            }
        }
    }

    async fn write_unique_new(
        &self,
        folder: &FolderId,
        target_dir: &str,
        pick: impl FnMut(&[&str]) -> String,
        write: WriteFn<'_>,
    ) -> Result<(String, String, StoreWriteMeta), GalleryBackendError> {
        let mut staged = self.store.stage_write(folder, target_dir, true, write).await?;
        commit_staged_unique(&self.store, folder, target_dir, &mut staged, pick).await
    }

    async fn shift(&self, from: &GalleryRef, folder: &FolderId, rel: String) -> Result<FileChange, GalleryBackendError> {
        let to = GalleryRef { folder: folder.clone(), entry: GalleryEntryId::new(rel).map_err(GalleryBackendError::Invalid)? };
        let _turn = take_turn().await?;
        match self.store.move_between(&from.folder, &from.entry.0, folder, &to.entry.0).await {
            Err(taken @ GalleryBackendError::AlreadyExists(_)) => Err(taken),
            done => Ok(self.settle(from, to, done).await),
        }
    }

    async fn move_entry(&self, id: &GalleryRef, folder: &FolderId, dir: &str) -> Result<FileChange, GalleryBackendError> {
        self.ensure_entry_writable(id).await?;
        let (old_dir, file_name) = split_rel(&id.entry.0);
        if &id.folder == folder && self.same_path(old_dir, dir) { return Ok(FileChange::Moved(id.clone())); }
        let stem = capy_stem(file_name).ok_or_else(|| GalleryBackendError::Invalid("Invalid gallery entry".into()))?;
        if !dir.is_empty() { self.store.mkdir(folder, dir).await?; }
        self.commit_unique(folder, dir, |existing| unique_name(stem, existing), |_, rel| self.shift(id, folder, rel))
            .await.map(|(_, _, change)| change)
    }

    async fn remove_entry(&self, id: &GalleryRef) -> Result<FileChange, GalleryBackendError> {
        let _turn = take_turn().await?;
        match self.store.remove(&id.folder, &id.entry.0, false).await {
            Ok(()) | Err(GalleryBackendError::NotFound(_)) => Ok(FileChange::Removed),
            Err(_) if self.sees(id).await == Some(false) => Ok(FileChange::Removed),
            Err(error) => Err(error),
        }
    }

    async fn rename_entry(&self, id: &GalleryRef, new_name: &str) -> Result<FileChange, GalleryBackendError> {
        self.ensure_entry_writable(id).await?;
        let (parent_dir, file_name) = split_rel(&id.entry.0);
        let current_stem = capy_stem(file_name).ok_or_else(|| GalleryBackendError::Invalid("Invalid gallery entry".into()))?;
        let existing = self.existing_stems(&id.folder, parent_dir).await;
        let refs: Vec<&str> = existing.iter().map(String::as_str).collect();
        let validated = validate_drawing_name(new_name, &refs, Some(current_stem)).map_err(map_name_error)?;
        let new_rel = join_rel(parent_dir, &format!("{validated}.{CAPY_EXT}"));
        if id.entry.0 == new_rel { return Ok(FileChange::Moved(id.clone())); }
        if !self.store.case_insensitive() && existing.contains(&validated) {
            return Err(GalleryBackendError::AlreadyExists(validated));
        }
        self.shift(id, &id.folder, new_rel).await
    }

    async fn rename_folders(&self, change: &mut GalleryChange, location: Option<&FolderId>, old_path: &str, new_name: &str) -> Result<(), GalleryBackendError> {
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

        let (mut moved, mut kept) = (false, false);
        for folder in &folders {
            if self.ensure_writable(&folder.id).await.is_err() { continue; }
            let stacks = self.existing_stacks(&folder.id, parent).await;
            if !stacks.iter().any(|s| s == stack_leaf(&old_path)) { continue; }
            let taken = old_path != new_path && !self.store.case_insensitive() && stacks.contains(&validated);
            let renamed = if taken { Err(GalleryBackendError::AlreadyExists(validated.clone())) }
                else { self.move_subtree(change, &folder.id, &old_path, &new_path).await };
            match renamed {
                Ok(()) => moved = true,
                Err(error) => { change.error.get_or_insert(error); kept = true; }
            }
        }
        if moved && !kept { change.folders.push((old_path, new_path)); }
        Ok(())
    }

    async fn plan_folder_moves(&self, folders: &[(FolderId, String, String)]) -> Result<Vec<(FolderId, String, String)>, GalleryBackendError> {
        let mut requested = Vec::new();
        let mut planned: Vec<(FolderId, String, String)> = Vec::with_capacity(folders.len());
        for (folder, from, to) in folders {
            let from = validate_stack_path(from).map_err(map_name_error)?;
            let to = validate_stack_path(to).map_err(map_name_error)?;
            if stack_within(&to, &from) { return Err(GalleryBackendError::Invalid("Cannot move a folder into itself".into())); }
            if !requested.contains(&from) { requested.push(from.clone()); }
            self.ensure_writable(folder).await?;
            if !self.has_sibling(folder, &from, true).await? { continue; }
            let base = from.split('/').count();
            let max_rel = self.walk_subtree(folder, &from).await?.iter().map(|(d, es)| {
                d.split('/').count() - base + usize::from(es.iter().any(|e| e.is_dir && is_listed_folder(&e.name)))
            }).max().unwrap_or(0);
            if to.split('/').count() + max_rel > MAX_FOLDER_DEPTH {
                return Err(GalleryBackendError::Invalid("Folder depth limit exceeded".into()));
            }
            if self.has_sibling(folder, &to, false).await? || planned.iter().any(|(pf, _, pt)| pf == folder && self.same_path(pt, &to)) {
                return Err(GalleryBackendError::AlreadyExists(stack_leaf(&to).to_owned()));
            }
            planned.push((folder.clone(), from, to));
        }
        if let Some(missing) = requested.into_iter().find(|from| !planned.iter().any(|(_, found, _)| found == from)) {
            return Err(GalleryBackendError::NotFound(missing));
        }
        Ok(planned)
    }

    async fn copy_folders(&self, change: &mut GalleryChange, sources: &[(FolderId, String)], dest_folder: &FolderId, dest_path: &str) -> Result<(), GalleryBackendError> {
        if sources.is_empty() { return Err(GalleryBackendError::Invalid("Missing source folder".into())); }
        let dest_path = validate_stack_path(dest_path).map_err(map_name_error)?;
        self.ensure_writable(dest_folder).await?;
        if self.has_sibling(dest_folder, &dest_path, false).await? {
            return Err(GalleryBackendError::AlreadyExists(stack_leaf(&dest_path).to_owned()));
        }
        let mut dirs = Vec::new();
        for (folder, src) in sources {
            let src = validate_stack_path(src).map_err(map_name_error)?;
            self.ensure_readable(folder).await?;
            if !self.has_sibling(folder, &src, true).await? { continue; }
            for (dir, entries) in self.walk_subtree(folder, &src).await? {
                let mut refs = Vec::new();
                for e in entries.into_iter().filter(|e| !e.is_dir) {
                    if layer_ui::icloud_placeholder_stem(&e.name).is_some() {
                        return Err(GalleryBackendError::Unreachable("Drawing is not downloaded".into()));
                    }
                    if !e.name.starts_with('.') && capy_stem(&e.name).is_some() {
                        let id = GalleryRef { folder: folder.clone(), entry: GalleryEntryId::new(join_rel(&dir, &e.name)).map_err(GalleryBackendError::Invalid)? };
                        self.ensure_entry_readable(&id).await?;
                        refs.push(id);
                    }
                }
                dirs.push((format!("{dest_path}{}", &dir[src.len()..]), refs));
            }
        }
        if dirs.is_empty() { return Err(GalleryBackendError::NotFound(sources[0].1.clone())); }
        for (rel_dest, refs) in dirs {
            self.store.mkdir(dest_folder, &rel_dest).await?;
            for id in refs {
                change.copies.push(self.copy_drawing_to(&id, dest_folder, &rel_dest).await?);
            }
        }
        Ok(())
    }

    async fn ungroup(&self, change: &mut GalleryChange, folder: &FolderId, path: &str) -> Result<(), GalleryBackendError> {
        let path = validate_stack_path(path).map_err(map_name_error)?;
        self.ensure_writable(folder).await?;
        let parent = stack_parent(&path).unwrap_or("").to_owned();
        self.subtree_drawings(folder, &path).await?;
        let children = self.store.list(folder, &path).await?.whole()?;
        for child in children.iter().filter(|e| !e.is_dir && capy_stem(&e.name).is_some()) {
            let Ok(entry) = GalleryEntryId::new(join_rel(&path, &child.name)) else { continue };
            let id = GalleryRef { folder: folder.clone(), entry };
            let done = self.move_entry(&id, folder, &parent).await;
            self.record(change, &id, done).await;
        }
        for child in children.iter().filter(|e| e.is_dir && is_listed_folder(&e.name)) {
            let taken = self.existing_stacks(folder, &parent).await;
            let refs: Vec<&str> = taken.iter().map(String::as_str).collect();
            let from = join_rel(&path, &child.name);
            let to = stack_join(Some(&parent), &unique_name(&child.name, &refs));
            if let Err(error) = self.move_subtree(change, folder, &from, &to).await { change.error.get_or_insert(error); }
        }
        let _ = self.delete_empty_folder(folder, &path).await;
        Ok(())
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
        from: &GalleryRef,
        trash: &FolderId,
        record: Option<TrashRecord>,
    ) -> Result<FileChange, GalleryBackendError> {
        let stem = capy_stem(from.entry.file_name()).ok_or_else(|| GalleryBackendError::Invalid("Invalid gallery entry".into()))?;
        self.commit_unique(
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
                    let done = self.shift(from, trash, rel).await;
                    if matches!(done, Err(_) | Ok(FileChange::Failed(_))) {
                        restore_index_entry(&mut index.borrow_mut(), dest_file, previous);
                        let rollback = index.borrow().clone();
                        let _ = self.save_trash_index(trash, &rollback).await;
                    }
                    done
                }
            },
        ).await.map(|(_, _, change)| change)
    }

    async fn trash_entry(&self, indices: &mut BTreeMap<FolderId, TrashIndex>, id: &GalleryRef, now_ms: u64) -> Result<FileChange, GalleryBackendError> {
        self.ensure_entry_writable(id).await?;
        let trash = self.store.trash_folder(&id.folder).unwrap_or_else(|| id.folder.clone());
        self.store.mkdir(&trash, GALLERY_TRASH_DIR).await?;
        let old_dir = split_rel(&id.entry.0).0;
        let original_stack = (!old_dir.is_empty() && old_dir != GALLERY_TRASH_DIR).then(|| old_dir.to_owned());
        let index = match indices.remove(&trash) {
            Some(index) => index,
            None => self.load_trash_index(&trash).await.ok_or_else(|| GalleryBackendError::Io("Trash metadata is unreadable".into()))?,
        };
        let index = std::cell::RefCell::new(index);
        let done = self.move_into_trash(&index, id, &trash, Some(TrashRecord { deleted_ms: now_ms, original_stack })).await;
        indices.insert(trash, index.into_inner());
        done
    }

    async fn restore_entry(&self, indices: &mut BTreeMap<FolderId, (TrashIndex, bool)>, id: &GalleryRef) -> Result<FileChange, GalleryBackendError> {
        id.validate().map_err(GalleryBackendError::Invalid)?;
        let home = self
            .store
            .folders()
            .into_iter()
            .find(|folder| self.store.trash_folder(&folder.id).as_ref() == Some(&id.folder))
            .map_or_else(|| id.folder.clone(), |folder| folder.id);
        self.ensure_writable(&home).await?;
        let (index, readable) = self.get_trash_index(indices, &id.folder).await;
        let file_name = id.entry.file_name();
        let stem = capy_stem(file_name).ok_or_else(|| GalleryBackendError::Invalid("Invalid gallery entry".into()))?;
        let original_stack = (*readable).then(|| index.original_stack(file_name).map(str::to_owned)).flatten();
        let target_dir = original_stack.as_deref().unwrap_or("");
        if !target_dir.is_empty() { self.store.mkdir(&home, target_dir).await?; }
        let (_, _, done) = self.commit_unique(
            &home,
            target_dir,
            |existing| restore_target(stem, original_stack.as_deref(), existing).1,
            |_, rel| self.shift(id, &home, rel),
        ).await?;
        if matches!(done, FileChange::Moved(_)) && *readable { index.entries.remove(file_name); }
        Ok(done)
    }

    async fn retire_home_folder_trash(&self) {
        for home in self.store.folders() {
            let Some(trash) = self.store.trash_folder(&home.id) else { continue };
            let Ok(children) = self.store.list(&home.id, GALLERY_TRASH_DIR).await.and_then(Listing::whole) else { continue };
            if children.is_empty() { continue; }
            let Some(index) = self.load_trash_index(&trash).await else { continue };
            let earlier = self.load_trash_index(&home.id).await.unwrap_or_default();
            if self.store.mkdir(&trash, GALLERY_TRASH_DIR).await.is_err() { continue; }
            let index = std::cell::RefCell::new(index);
            for child in children.iter().filter(|child| !child.is_dir && !child.name.starts_with('.') && capy_stem(&child.name).is_some()) {
                let Ok(entry) = GalleryEntryId::new(join_rel(GALLERY_TRASH_DIR, &child.name)) else { continue };
                let from = GalleryRef { folder: home.id.clone(), entry };
                if !matches!(self.move_into_trash(&index, &from, &trash, earlier.entries.get(&child.name).cloned()).await, Ok(FileChange::Moved(_))) { break; }
                self.thumbs.invalidate(&from).await;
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
            self.thumbs.ensure_loaded().await;
            let specs = self.store.folders();
            let mut folders = Vec::with_capacity(specs.len());
            let mut subfolders = Vec::new();
            let mut entries = Vec::new();
            let mut importables = Vec::new();
            let mut stamp = 0;
            let counted_changes = self.store.directory_stamp_override();

            for trash in self.private_trash_folders() {
                let children = self.private_trash_entries(&trash.id, &mut stamp).await;
                self.scan_trash_dir(&trash, now_ms, children, &mut entries).await;
            }
            for folder in &specs {
                let access = self.store.probe_access(&folder.id).await;
                let listed = |access| GalleryFolder { id: folder.id.clone(), role: folder.role, kind: folder.kind.clone(), access };
                if access == GalleryAccessState::Unreachable {
                    folders.push(listed(access));
                    continue;
                }
                if let Err(err) = self.store.begin_list(&folder.id).await {
                    folders.push(listed(err.access_state().unwrap_or(GalleryAccessState::Unreachable)));
                    continue;
                }
                match self.directory_tree(&folder.id, &mut stamp).await {
                    Err(err) => folders.push(listed(err.access_state().unwrap_or(GalleryAccessState::Unreachable))),
                    Ok(tree) => {
                        folders.push(listed(access));
                        for (path, children) in tree {
                            if path == GALLERY_TRASH_DIR {
                                self.scan_trash_dir(folder, now_ms, children, &mut entries).await;
                                continue;
                            }
                            if !path.is_empty() {
                                subfolders.push((folder.id.clone(), path.clone()));
                            }
                            self.scan_directory(folder, &path, children, &mut entries, &mut importables);
                        }
                    }
                }
                self.store.end_list(&folder.id);
            }

            Ok(GalleryListing { folders, subfolders, entries, importables, dir_stamp: counted_changes.unwrap_or(stamp) })
        })
    }

    fn directory_stamp(&self) -> GalleryFuture<'_, u64> {
        Box::pin(async move {
            if let Some(override_stamp) = self.store.directory_stamp_override() {
                return override_stamp;
            }
            let mut stamp = 0;
            for trash in self.private_trash_folders() {
                self.private_trash_entries(&trash.id, &mut stamp).await;
            }
            for folder in self.store.folders() {
                if self.store.probe_readable(&folder.id).await && self.store.begin_list(&folder.id).await.is_ok() {
                    let _ = self.directory_tree(&folder.id, &mut stamp).await;
                    self.store.end_list(&folder.id);
                }
            }
            stamp
        })
    }

    fn notify_external_change(&self) { self.store.notify_external_change(); }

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

    fn read_thumbnail<'a>(&'a self, id: &'a GalleryRef, modified_ms: u64, bytes: u64, opts: ThumbRead) -> GalleryFuture<'a, ThumbnailRead> {
        Box::pin(async move {
            if let Some(CachedThumbnail { meta, image }) = self.thumbs.get_exact(id, modified_ms, bytes).await {
                if !opts.decode { return Ok(Some((meta, None, None))); }
                match image.map(|image| image.decode()) {
                    None => return Ok(Some((meta, None, None))),
                    Some(Ok(decoded)) => return Ok(Some((meta, Some(decoded), None))),
                    Some(Err(_)) => {}
                }
            }
            id.validate().map_err(GalleryBackendError::Invalid)?;
            let fallback = |c: CachedThumbnail| (c.meta, c.image.and_then(|image| image.decode().ok()), None);
            if self.store.fetches_whole_file_on_open(&id.folder) {
                return Ok(if opts.evict { self.thumbs.get_any(id).await.map(fallback) } else { None });
            }
            self.ensure_readable(&id.folder).await?;
            if !self.reads_for_thumbnail(&id.folder, self.store.probe_cloud(&id.folder, &id.entry.0).await) {
                return Ok(if opts.evict { self.thumbs.get_any(id).await.map(fallback) } else { None });
            }
            let read = match self.store.open_read(&id.folder, &id.entry.0).await {
                Ok(read) => read,
                Err(GalleryBackendError::NotFound(_)) if opts.evict => return Ok(self.thumbs.get_any(id).await.map(fallback)),
                Err(_) => return Ok(None),
            };
            if !opts.evict && read.len() != bytes { return Ok(None); }
            let Ok(summary) = summary_of(read) else { return Ok(None) };
            let meta = Self::summary_meta(&summary);
            let write = if opts.write_disk {
                let image = summary.preview.as_ref().map(|p| ThumbImage::png(p.encoded().clone()));
                if opts.evict { self.put_thumb(id, modified_ms, bytes, meta, image).await; None }
                else { Some(self.thumbs.put_if_fits(id, modified_ms, bytes, meta, image.as_ref()).await) }
            } else { None };
            let decoded = opts.decode.then_some(summary.preview).flatten().map(|preview| {
                let [width, height] = preview.size();
                GalleryDecodedThumb { width, height, rgba: premultiply_rgba(preview.pixels()) }
            });
            Ok(Some((meta, decoded, write)))
        })
    }

    fn read_image_source<'a>(&'a self, id: &'a GalleryRef, modified_ms: u64, bytes: u64) -> GalleryFuture<'a, Result<ImageThumbSource, GalleryBackendError>> {
        Box::pin(async move {
            if let Some(CachedThumbnail { image: Some(image), .. }) = self.thumbs.get_exact(id, modified_ms, bytes).await
                && let Ok(decoded) = image.decode()
            {
                return Ok(ImageThumbSource::Cached(decoded));
            }
            id.validate().map_err(GalleryBackendError::Invalid)?;
            if self.store.fetches_whole_file_on_open(&id.folder) {
                return Ok(ImageThumbSource::Unavailable);
            }
            self.ensure_readable(&id.folder).await?;
            if !self.reads_for_thumbnail(&id.folder, self.store.probe_cloud(&id.folder, &id.entry.0).await) {
                return Ok(ImageThumbSource::Unavailable);
            }
            #[cfg(target_arch = "wasm32")]
            let read = self.store.open_import_file(&id.folder, &id.entry.0).await?;
            #[cfg(not(target_arch = "wasm32"))]
            let read = self.store.open_read(&id.folder, &id.entry.0).await?;
            Ok(ImageThumbSource::Encoded(read))
        })
    }

    fn put_thumbnail<'a>(&'a self, id: &'a GalleryRef, modified_ms: u64, bytes: u64, meta: ThumbMeta, image: Option<ThumbImage>, evict: bool) -> GalleryFuture<'a, ThumbCacheWrite> {
        Box::pin(async move {
            if evict { self.put_thumb(id, modified_ms, bytes, meta, image).await; ThumbCacheWrite::Stored }
            else { self.thumbs.put_if_fits(id, modified_ms, bytes, meta, image.as_ref()).await }
        })
    }
    fn thumbnail_cache_has(&self, id: &GalleryRef, modified_ms: u64, bytes: u64) -> bool { self.thumbs.has_exact(id, modified_ms, bytes) }
    fn thumbnail_cache_bytes(&self) -> Option<(u64, u64)> { Some(self.thumbs.usage_bytes()) }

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

    fn observe_file<'a>(&'a self, id: &'a GalleryRef, limit: Option<u64>) -> GalleryFuture<'a, FileObservation> {
        Box::pin(async move {
            if id.validate().is_err() || self.ensure_readable(&id.folder).await.is_err() {
                return FileObservation::Unreadable;
            }
            self.store.observe_file(&id.folder, &id.entry.0, limit).await
        })
    }

    fn local_files(&self) -> LocalFiles { self.store.local_files() }

    fn write_package<'a>(&'a self, target: &'a GalleryRef, write_to: WriteTo<'a>, device_name: &'a str, cancelled: &'a AtomicBool, mut write: PackageWriter) -> GalleryFuture<'a, Result<GallerySaveResult, GalleryBackendError>> {
        Box::pin(async move {
            target.validate().map_err(GalleryBackendError::Invalid)?;
            self.ensure_writable(&target.folder).await?;
            let stem = capy_stem(split_rel(&target.entry.0).1)
                .ok_or_else(|| GalleryBackendError::Invalid("Gallery files must use .capy".into()))?;
            let (final_rel, meta, conflict_copy) = match save_checked(&self.store, &target.folder, &target.entry.0, write_to, device_name, cancelled, &mut *write).await {
                Ok(saved) => saved,
                Err(err @ GalleryBackendError::Unreachable(_)) => {
                    if matches!(self.store.probe_cloud(&target.folder, &target.entry.0).await, CloudState::Evicted) {
                        let _ = self.store.start_download(&target.folder, &target.entry.0).await;
                    }
                    return Err(err);
                }
                Err(GalleryBackendError::NotFound(detail)) => {
                    self.ensure_writable(&target.folder).await?;
                    let gone = self.store.observe_file(&target.folder, &target.entry.0, Some(1)).await == FileObservation::Missing;
                    return Err(if gone { GalleryBackendError::NotFound(detail) } else { GalleryBackendError::Unreachable("Drawings folder can't be reached".into()) });
                }
                Err(err) => return Err(err),
            };
            let name = capy_stem(split_rel(&final_rel).1).unwrap_or(stem).to_owned();
            let final_id = GalleryRef { folder: target.folder.clone(), entry: GalleryEntryId::new(final_rel).map_err(GalleryBackendError::Invalid)? };
            self.thumbs.invalidate(target).await;
            if final_id != *target {
                self.thumbs.invalidate(&final_id).await;
            }
            Ok(GallerySaveResult {
                id: final_id, name, local_path: meta.local_path, fingerprint: meta.fingerprint,
                modified_ms: meta.modified_ms, bytes: meta.bytes, conflict_copy,
            })
        })
    }

    fn has_folder<'a>(&'a self, folder: &'a FolderId, path: &'a str) -> GalleryFuture<'a, bool> {
        let (parent, name) = split_rel(path);
        Box::pin(async move { self.existing_stacks(folder, parent).await.iter().any(|found| found == name) })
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

    fn rename_drawing<'a>(&'a self, id: &'a GalleryRef, new_name: &'a str) -> GalleryFuture<'a, GalleryChange> {
        Box::pin(async move {
            let mut change = GalleryChange::default();
            let done = self.rename_entry(id, new_name).await;
            self.record(&mut change, id, done).await;
            change
        })
    }

    fn rename_stack<'a>(&'a self, location: Option<&'a FolderId>, old_path: &'a str, new_name: &'a str) -> GalleryFuture<'a, GalleryChange> {
        Box::pin(collect_change(async move |change| self.rename_folders(change, location, old_path, new_name).await))
    }

    fn duplicate_drawing<'a>(&'a self, id: &'a GalleryRef, dest_folder: &'a FolderId) -> GalleryFuture<'a, Result<GalleryRef, GalleryBackendError>> {
        Box::pin(async move {
            let parent = split_rel(&id.entry.0).0;
            self.copy_drawing_to(id, dest_folder, if parent == GALLERY_TRASH_DIR { "" } else { parent }).await
        })
    }

    fn duplicate_folder<'a>(&'a self, sources: &'a [(FolderId, String)], dest_folder: &'a FolderId, dest_path: &'a str) -> GalleryFuture<'a, GalleryChange> {
        Box::pin(collect_change(async move |change| self.copy_folders(change, sources, dest_folder, dest_path).await))
    }

    fn move_to_stack<'a>(&'a self, ids: &'a [GalleryRef], folders: &'a [(FolderId, String, String)], stack_name: &'a str) -> GalleryFuture<'a, GalleryChange> {
        Box::pin(async move {
            let plan = async {
                let dir = stack_dir(stack_name)?;
                if dir.split('/').count() > MAX_FOLDER_DEPTH { return Err(GalleryBackendError::Invalid("Folder depth limit exceeded".into())); }
                Ok((dir, self.plan_folder_moves(folders).await?))
            };
            let (dir, planned) = match plan.await {
                Ok(plan) => plan,
                Err(error) => return GalleryChange::refused(ids, error),
            };
            let mut change = GalleryChange::default();
            for id in ids {
                let done = self.move_entry(id, &id.folder, &dir).await;
                self.record(&mut change, id, done).await;
            }
            let mut kept = BTreeSet::new();
            for (folder, from, to) in &planned {
                if let Err(error) = self.move_subtree(&mut change, folder, from, to).await { change.error.get_or_insert(error); kept.insert(from); }
            }
            for (_, from, to) in &planned {
                let moved = (from.clone(), to.clone());
                if !kept.contains(from) && !change.folders.contains(&moved) { change.folders.push(moved); }
            }
            change
        })
    }

    fn unstack<'a>(&'a self, ids: &'a [GalleryRef]) -> GalleryFuture<'a, GalleryChange> {
        Box::pin(async move {
            let mut change = GalleryChange::default();
            for id in ids {
                let up = stack_parent(split_rel(&id.entry.0).0).unwrap_or("");
                let done = self.move_entry(id, &id.folder, up).await;
                self.record(&mut change, id, done).await;
            }
            change
        })
    }

    fn ungroup_folder<'a>(&'a self, folder: &'a FolderId, path: &'a str) -> GalleryFuture<'a, GalleryChange> {
        Box::pin(collect_change(async move |change| self.ungroup(change, folder, path).await))
    }

    fn move_to_trash<'a>(&'a self, ids: &'a [GalleryRef], now_ms: u64) -> GalleryFuture<'a, GalleryChange> {
        Box::pin(async move {
            let (mut change, mut indices) = (GalleryChange::default(), BTreeMap::new());
            for id in ids {
                let done = self.trash_entry(&mut indices, id, now_ms).await;
                self.record(&mut change, id, done).await;
            }
            self.retire_home_folder_trash().await;
            change
        })
    }

    fn restore_from_trash<'a>(&'a self, ids: &'a [GalleryRef]) -> GalleryFuture<'a, GalleryChange> {
        Box::pin(async move {
            let (mut change, mut indices) = (GalleryChange::default(), BTreeMap::new());
            for id in ids {
                let done = self.restore_entry(&mut indices, id).await;
                self.record(&mut change, id, done).await;
            }
            self.flush_trash_indices(indices).await;
            self.retire_home_folder_trash().await;
            change
        })
    }

    fn delete_permanently<'a>(&'a self, ids: &'a [GalleryRef]) -> GalleryFuture<'a, GalleryChange> {
        Box::pin(async move {
            let (mut change, mut indices) = (GalleryChange::default(), BTreeMap::new());
            for id in ids {
                let done = match self.ensure_entry_writable(id).await { Ok(()) => self.remove_entry(id).await, Err(error) => Err(error) };
                let (old_dir, file_name) = split_rel(&id.entry.0);
                if done.is_ok() && old_dir == GALLERY_TRASH_DIR {
                    let (index, readable) = self.get_trash_index(&mut indices, &id.folder).await;
                    if *readable { index.entries.remove(file_name); }
                }
                self.record(&mut change, id, done).await;
            }
            self.flush_trash_indices(indices).await;
            self.retire_home_folder_trash().await;
            change
        })
    }

    fn empty_trash(&self) -> GalleryFuture<'_, GalleryChange> {
        Box::pin(async move {
            let mut change = GalleryChange::default();
            for folder in self.store.folders().into_iter().chain(self.private_trash_folders()) {
                if self.ensure_writable(&folder.id).await.is_err() { continue; }
                let children = match self.store.list(&folder.id, GALLERY_TRASH_DIR).await.and_then(Listing::settled) {
                    Ok(list) => list,
                    Err(GalleryBackendError::NotFound(_)) => continue,
                    Err(err) => { change.error.get_or_insert(err); continue; }
                };
                let earlier = change.files.len();
                for child in children.into_iter().filter(|c| !c.is_dir && c.name != GALLERY_TRASH_META_FILE) {
                    let rel = join_rel(GALLERY_TRASH_DIR, &child.name);
                    let Ok(entry) = GalleryEntryId::new(rel.clone()) else { let _ = self.store.remove(&folder.id, &rel, false).await; continue };
                    let id = GalleryRef { folder: folder.id.clone(), entry };
                    let done = self.remove_entry(&id).await;
                    self.record(&mut change, &id, done).await;
                }
                if change.files[earlier..].iter().all(|(_, done)| matches!(done, FileChange::Removed)) {
                    let _ = self.store.remove(&folder.id, &join_rel(GALLERY_TRASH_DIR, GALLERY_TRASH_META_FILE), false).await;
                    let _ = self.store.remove(&folder.id, GALLERY_TRASH_DIR, folder.role != FolderRole::Custom).await;
                }
            }
            change
        })
    }

    fn move_to_primary<'a>(&'a self, ids: &'a [GalleryRef]) -> GalleryFuture<'a, GalleryChange> {
        Box::pin(async move {
            match self.primary_folder() {
                Ok(primary) => self.move_to_location(ids, &primary.id, None).await,
                Err(error) => GalleryChange::refused(ids, error),
            }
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

    fn delete_folders<'a>(&'a self, dirs: &'a [(FolderId, String)], drawings: &'a [GalleryRef], now_ms: u64) -> GalleryFuture<'a, GalleryChange> {
        Box::pin(async move {
            for (folder, path) in dirs {
                match self.subtree_drawings(folder, path).await {
                    Ok(_) | Err(GalleryBackendError::NotFound(_)) => {}
                    Err(err) => return GalleryChange::refused(drawings, err),
                }
            }
            let mut change = if drawings.is_empty() { GalleryChange::default() } else { self.move_to_trash(drawings, now_ms).await };
            for (folder, path) in dirs {
                if let Err(error) = self.delete_empty_folder(folder, path).await && change.first_error().is_none() { change.error = Some(error); }
            }
            change
        })
    }

    fn move_to_location<'a>(&'a self, ids: &'a [GalleryRef], dest_folder: &'a FolderId, dest_stack: Option<&'a str>) -> GalleryFuture<'a, GalleryChange> {
        Box::pin(async move {
            let explicit_dir = match self.ensure_writable(dest_folder).await.and_then(|_| dest_stack.map(stack_dir).transpose()) {
                Ok(dir) => dir,
                Err(error) => return GalleryChange::refused(ids, error),
            };
            let mut change = GalleryChange::default();
            for id in ids {
                let old_dir = split_rel(&id.entry.0).0;
                let dir = explicit_dir.as_deref().unwrap_or(if old_dir == GALLERY_TRASH_DIR { "" } else { old_dir });
                let done = self.move_entry(id, dest_folder, dir).await;
                self.record(&mut change, id, done).await;
            }
            change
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

    fn local_watch_roots(&self) -> Vec<PathBuf> { self.store.local_watch_roots() }
    fn set_added_folders(&self, folders: &[layer_ui::SavedAddedFolder]) -> Vec<(FolderId, String)> { self.store.set_added_folders(folders) }
    fn is_primary_folder_token(&self, token: &str) -> bool { self.store.is_primary_folder_token(token) }
    fn in_recently_deleted<'a>(&'a self, uri: &'a str) -> GalleryFuture<'a, bool> { self.store.in_recently_deleted(uri) }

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
            #[cfg(not(target_arch = "wasm32"))]
            let staged_summary = staged_path.as_deref()
                .and_then(|path| std::fs::File::open(path).ok())
                .and_then(|file| Some(StoreRead::File { len: file.metadata().ok()?.len(), file }))
                .and_then(|read| summary_of(read).ok());
            #[cfg(target_arch = "wasm32")]
            let staged_summary: Option<PackageSummary> = None;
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
            match &staged_summary {
                Some(summary) => { self.cache_summary(&id, meta.modified_ms, meta.bytes, summary).await; }
                None => self.thumbs.invalidate(&id).await,
            }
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

async fn collect_change(body: impl AsyncFnOnce(&mut GalleryChange) -> Result<(), GalleryBackendError>) -> GalleryChange {
    let mut change = GalleryChange::default();
    if let Err(error) = body(&mut change).await { change.error.get_or_insert(error); }
    change
}

fn summary_of(read: StoreRead) -> Result<PackageSummary, GalleryBackendError> {
    read_summary(&read.into_backing()?, ProjectLimits::for_import(), &AtomicBool::new(false)).map_err(GalleryBackendError::Invalid)
}

fn stack_dir(stack: &str) -> Result<String, GalleryBackendError> {
    if stack.is_empty() { Ok(String::new()) } else { validate_stack_path(stack).map_err(map_name_error) }
}

fn restore_index_entry(index: &mut TrashIndex, key: String, previous: Option<TrashRecord>) {
    match previous {
        Some(prev) => { index.entries.insert(key, prev); }
        None => { index.entries.remove(&key); }
    }
}

fn map_name_error(error: NameError) -> GalleryBackendError {
    match error {
        NameError::AlreadyExists { name } | NameError::StackExists { name } => GalleryBackendError::AlreadyExists(name),
        other => GalleryBackendError::Invalid(format!("{other:?}")),
    }
}

fn directory_fingerprint(folder: &FolderId, path: &str, entries: &[StoreEntry]) -> u64 {
    let hash = BuildHasherDefault::<DefaultHasher>::default();
    let contents = entries.iter().fold(0u64, |sum, entry| {
        sum.wrapping_add(hash.hash_one((
            &entry.name, entry.is_dir, entry.modified_ms, entry.len, entry.dir_stamp_ns, cloud_state_allows_read(entry.cloud),
        )))
    });
    hash.hash_one((folder, path, entries.len(), contents))
}
