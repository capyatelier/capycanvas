use super::thumb_cache::{ThumbnailCache, premultiply_rgba};
use super::{
    GalleryBackend, GalleryBackendError, GalleryDecodedThumb, GalleryListing, GalleryListingEntry,
    GallerySaveResult, cloud_state_allows_read,
};
use layer_core::atomic_file::{
    AtomicPublishError, atomic_publish_no_replace, can_write_dir, move_no_replace,
    rename_no_replace,
};
use layer_core::package::ImmutableBacking;
use layer_core::package::codec::{PackageSummary, copy_as_new_document, read_summary};
use layer_core::package::session_store::{atomic_publish, atomic_replace, read_bounded};
use layer_core::{PortableId, ProjectLimits};
use layer_ui::gallery::{
    CloudState, FileObservation, FolderId, FolderRole, GALLERY_TRASH_DIR, GALLERY_TRASH_META_FILE,
    GalleryAccessState, GalleryDrawing, GalleryEntryId, GalleryFolder, GalleryFolderKind,
    GalleryRef, NameError, SaveConflictAction, TrashIndex, TrashRecord, conflict_copy_name,
    expired_trash_files, resolve_save_conflict, restore_target, sanitize_name, unique_name,
    validate_drawing_name, validate_stack_name,
};
use layer_ui::{DestinationFingerprint, FingerprintWriter};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufWriter, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, RwLock};
use std::time::UNIX_EPOCH;

const MAX_TRASH_META_BYTES: u64 = 4 * 1024 * 1024;
const CAPY_EXT: &str = "capy";

pub type CloudStateProbe = Arc<dyn Fn(&Path) -> CloudState + Send + Sync>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GalleryFolderRoot {
    pub id: FolderId,
    pub role: FolderRole,
    pub kind: GalleryFolderKind,
    pub path: PathBuf,
    pub access_override: Option<GalleryAccessState>,
}

pub struct NativeGalleryBackend {
    roots: RwLock<Vec<GalleryFolderRoot>>,
    thumbnails: ThumbnailCache,
    cloud_probe: Option<CloudStateProbe>,
}

impl NativeGalleryBackend {
    pub fn new(roots: Vec<GalleryFolderRoot>, thumbnails: ThumbnailCache) -> Self {
        Self {
            roots: RwLock::new(roots),
            thumbnails,
            cloud_probe: None,
        }
    }

    pub fn with_cloud_probe(mut self, probe: CloudStateProbe) -> Self {
        self.cloud_probe = Some(probe);
        self
    }

    pub fn set_roots(&self, roots: Vec<GalleryFolderRoot>) {
        if let Ok(mut guard) = self.roots.write() {
            *guard = roots;
        }
    }

    pub fn roots(&self) -> Vec<GalleryFolderRoot> {
        self.roots.read().map(|guard| guard.clone()).unwrap_or_default()
    }

    pub fn thumbnail_cache(&self) -> &ThumbnailCache {
        &self.thumbnails
    }

    fn root_for(&self, folder: &FolderId) -> Result<GalleryFolderRoot, GalleryBackendError> {
        self.roots()
            .into_iter()
            .find(|root| &root.id == folder)
            .ok_or_else(|| GalleryBackendError::Unreachable("Drawings folder is unavailable".into()))
    }

    fn primary_root(&self) -> Result<GalleryFolderRoot, GalleryBackendError> {
        let roots = self.roots();
        roots
            .iter()
            .find(|root| root.role == FolderRole::Primary)
            .or_else(|| roots.first())
            .cloned()
            .ok_or_else(|| GalleryBackendError::Unreachable("Drawings folder is unavailable".into()))
    }

    fn ensure_root_readable(root: &GalleryFolderRoot) -> Result<(), GalleryBackendError> {
        if matches!(root.access_override, Some(GalleryAccessState::Unreachable)) {
            return Err(GalleryBackendError::Unreachable("Drawings folder is unavailable".into()));
        }
        Ok(())
    }

    fn ensure_root_writable(root: &GalleryFolderRoot) -> Result<(), GalleryBackendError> {
        match root.access_override {
            Some(GalleryAccessState::Unreachable) => {
                Err(GalleryBackendError::Unreachable("Drawings folder is unavailable".into()))
            }
            Some(GalleryAccessState::ReadOnly) => {
                Err(GalleryBackendError::ReadOnly("Drawings folder is read-only".into()))
            }
            _ => Ok(()),
        }
    }

    fn resolve_path(&self, id: &GalleryRef) -> Result<PathBuf, GalleryBackendError> {
        id.validate().map_err(GalleryBackendError::Invalid)?;
        let root = self.root_for(&id.folder)?;
        Self::ensure_root_readable(&root)?;
        let mut path = root.path;
        for segment in id.entry.0.split('/') {
            path.push(segment);
        }
        Ok(path)
    }

    fn probe_cloud(&self, path: &Path) -> CloudState {
        self.cloud_probe
            .as_ref()
            .map_or(CloudState::Local, |probe| probe(path))
    }

    fn read_file_canvas_size(&self, id: &GalleryRef, path: &Path, modified_ms: u64, bytes: u64, cloud: CloudState) -> Option<[u32; 2]> {
        if !cloud_state_allows_read(cloud) {
            return self.thumbnails.get_any(id).and_then(|cached| cached.canvas_size);
        }
        if let Some(cached) = self.thumbnails.get_exact(id, modified_ms, bytes) {
            return cached.canvas_size;
        }
        let summary = read_file_summary(path).ok()?;
        if let Some(preview) = summary.preview.as_ref() {
            let _ = self.thumbnails.put(id, modified_ms, bytes, summary.canvas_size, preview.encoded());
        }
        summary.canvas_size
    }

    fn scan_folder(
        &self,
        root: &GalleryFolderRoot,
        now_ms: u64,
        stamp: &mut u64,
    ) -> (GalleryAccessState, Vec<GalleryListingEntry>) {
        let mut entries = Vec::new();
        if matches!(root.access_override, Some(GalleryAccessState::Unreachable)) {
            return (GalleryAccessState::Unreachable, entries);
        }
        let forced_ro = matches!(root.access_override, Some(GalleryAccessState::ReadOnly));
        let meta = match fs::metadata(&root.path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let access = if forced_ro {
                    GalleryAccessState::ReadOnly
                } else {
                    nearest_ancestor_access(&root.path)
                };
                return (access, entries);
            }
            Err(error) if error.kind() == ErrorKind::PermissionDenied => {
                return (GalleryAccessState::Unreachable, entries);
            }
            Err(_) => return (GalleryAccessState::Unreachable, entries),
        };
        if !meta.is_dir() {
            return (GalleryAccessState::Unreachable, entries);
        }
        let access = if forced_ro || !can_write_dir(&root.path) {
            GalleryAccessState::ReadOnly
        } else {
            GalleryAccessState::Ready
        };
        mix_stamp(stamp, &root.path, &meta);

        let read_dir = match fs::read_dir(&root.path) {
            Ok(dir) => dir,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return (access, entries);
            }
            Err(error) if error.kind() == ErrorKind::PermissionDenied => {
                return (GalleryAccessState::Unreachable, entries);
            }
            Err(_) => return (GalleryAccessState::Unreachable, entries),
        };

        let on_this_device = root.role == FolderRole::Fallback;
        let mut root_items = 0u64;
        for dir_entry in read_dir.flatten() {
            root_items += 1;
            let file_name = dir_entry.file_name();
            let Some(name_str) = file_name.to_str() else { continue };
            let path = dir_entry.path();
            let Ok(file_type) = dir_entry.file_type() else { continue };
            if name_str == GALLERY_TRASH_DIR && file_type.is_dir() {
                self.scan_trash_dir(root, &path, now_ms, stamp, &mut entries);
                continue;
            }
            if name_str.starts_with('.') {
                continue;
            }
            if file_type.is_dir() {
                if let Ok(sub_meta) = fs::metadata(&path) {
                    mix_stamp(stamp, &path, &sub_meta);
                }
                self.scan_stack_dir(root, name_str, &path, on_this_device, stamp, &mut entries);
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            let Some(stem) = capy_stem(name_str) else { continue };
            let Ok(entry_meta) = dir_entry.metadata() else { continue };
            let modified_ms = metadata_modified_ms(&entry_meta);
            let bytes = entry_meta.len();
            let Ok(entry_id) = GalleryEntryId::new(name_str) else { continue };
            let id = GalleryRef { folder: root.id.clone(), entry: entry_id };
            let cloud = self.probe_cloud(&path);
            let canvas_size = self.read_file_canvas_size(&id, &path, modified_ms, bytes, cloud);
            mix_entry_stamp(stamp, name_str, modified_ms, bytes);
            entries.push(GalleryListingEntry {
                drawing: GalleryDrawing {
                    id,
                    name: stem.to_owned(),
                    stack: None,
                    canvas_size,
                    modified_ms,
                    bytes,
                    cloud,
                    on_this_device,
                    open_tab: None,
                    deleted_ms: None,
                    original_stack: None,
                },
                local_path: Some(path),
            });
        }
        mix_u64(stamp, root_items);
        (access, entries)
    }

    fn scan_stack_dir(
        &self,
        root: &GalleryFolderRoot,
        stack_name: &str,
        dir_path: &Path,
        on_this_device: bool,
        stamp: &mut u64,
        entries: &mut Vec<GalleryListingEntry>,
    ) {
        let Ok(read_dir) = fs::read_dir(dir_path) else { return };
        let mut count = 0u64;
        for dir_entry in read_dir.flatten() {
            count += 1;
            let file_name = dir_entry.file_name();
            let Some(name_str) = file_name.to_str() else { continue };
            if name_str.starts_with('.') {
                continue;
            }
            let Ok(file_type) = dir_entry.file_type() else { continue };
            if !file_type.is_file() {
                continue;
            }
            let Some(stem) = capy_stem(name_str) else { continue };
            let path = dir_entry.path();
            let Ok(entry_meta) = dir_entry.metadata() else { continue };
            let modified_ms = metadata_modified_ms(&entry_meta);
            let bytes = entry_meta.len();
            let rel = format!("{stack_name}/{name_str}");
            let Ok(entry_id) = GalleryEntryId::new(rel) else { continue };
            let id = GalleryRef { folder: root.id.clone(), entry: entry_id };
            let cloud = self.probe_cloud(&path);
            let canvas_size = self.read_file_canvas_size(&id, &path, modified_ms, bytes, cloud);
            mix_entry_stamp(stamp, &id.entry.0, modified_ms, bytes);
            entries.push(GalleryListingEntry {
                drawing: GalleryDrawing {
                    id,
                    name: stem.to_owned(),
                    stack: Some(stack_name.to_owned()),
                    canvas_size,
                    modified_ms,
                    bytes,
                    cloud,
                    on_this_device,
                    open_tab: None,
                    deleted_ms: None,
                    original_stack: None,
                },
                local_path: Some(path),
            });
        }
        mix_u64(stamp, count);
    }

    fn scan_trash_dir(
        &self,
        root: &GalleryFolderRoot,
        trash_dir: &Path,
        now_ms: u64,
        stamp: &mut u64,
        entries: &mut Vec<GalleryListingEntry>,
    ) {
        if let Ok(meta) = fs::metadata(trash_dir) {
            mix_stamp(stamp, trash_dir, &meta);
        }
        let meta_path = trash_dir.join(GALLERY_TRASH_META_FILE);
        let (mut index, index_readable) = match load_trash_index(&meta_path) {
            TrashIndexLoad::Loaded(index) => (index, true),
            TrashIndexLoad::Unreadable => (TrashIndex::default(), false),
        };

        let Ok(read_dir) = fs::read_dir(trash_dir) else { return };
        let mut found: Vec<(String, PathBuf, u64, u64, u64, bool)> = Vec::new();
        let mut index_dirty = false;
        for dir_entry in read_dir.flatten() {
            let file_name = dir_entry.file_name();
            let Some(name_str) = file_name.to_str() else { continue };
            if name_str.starts_with('.') {
                continue;
            }
            let Ok(file_type) = dir_entry.file_type() else { continue };
            if !file_type.is_file() {
                continue;
            }
            if capy_stem(name_str).is_none() {
                continue;
            }
            let path = dir_entry.path();
            let Ok(entry_meta) = dir_entry.metadata() else { continue };
            let modified_ms = metadata_modified_ms(&entry_meta);
            let (deleted_ms, had_record) = if index_readable {
                let (recorded_ms, inserted) = index.record_if_missing(name_str, now_ms);
                index_dirty |= inserted;
                (recorded_ms, !inserted)
            } else {
                (now_ms, false)
            };
            found.push((
                name_str.to_owned(),
                path,
                modified_ms,
                entry_meta.len(),
                deleted_ms,
                had_record,
            ));
        }

        if index_readable && index_dirty {
            let _ = write_trash_index(&meta_path, &index);
        }

        if index_readable {
            let expired: Vec<String> = expired_trash_files(
                found
                    .iter()
                    .filter(|(_, _, _, _, _, had_record)| *had_record)
                    .map(|(name, _, _, _, deleted_ms, _)| (name.as_str(), *deleted_ms)),
                now_ms,
            )
            .into_iter()
            .map(str::to_owned)
            .collect();
            if !expired.is_empty() {
                let mut removed_any = false;
                for name in &expired {
                    if fs::remove_file(trash_dir.join(name)).is_ok() {
                        index.entries.remove(name.as_str());
                        removed_any = true;
                    }
                }
                if removed_any {
                    let _ = write_trash_index(&meta_path, &index);
                    found.retain(|(name, ..)| !expired.contains(name));
                }
            }
        }

        for (name_str, path, modified_ms, bytes, deleted_ms, _) in found {
            let Some(stem) = capy_stem(&name_str) else { continue };
            let rel = format!("{GALLERY_TRASH_DIR}/{name_str}");
            let Ok(entry_id) = GalleryEntryId::new(rel) else { continue };
            let id = GalleryRef { folder: root.id.clone(), entry: entry_id };
            let cloud = self.probe_cloud(&path);
            let canvas_size = self.read_file_canvas_size(&id, &path, modified_ms, bytes, cloud);
            mix_entry_stamp(stamp, &id.entry.0, modified_ms, bytes);
            entries.push(GalleryListingEntry {
                drawing: GalleryDrawing {
                    id,
                    name: stem.to_owned(),
                    stack: None,
                    canvas_size,
                    modified_ms,
                    bytes,
                    cloud,
                    on_this_device: root.role == FolderRole::Fallback,
                    open_tab: None,
                    deleted_ms: Some(deleted_ms),
                    original_stack: index_readable
                        .then(|| index.original_stack(&name_str).map(str::to_owned))
                        .flatten(),
                },
                local_path: Some(path),
            });
        }
    }

    fn existing_stems_in_dir(dir: &Path) -> Vec<String> {
        let Ok(read_dir) = fs::read_dir(dir) else { return Vec::new() };
        read_dir
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name();
                let name_str = name.to_str()?;
                if name_str.starts_with('.') {
                    return None;
                }
                capy_stem(name_str).map(str::to_owned)
            })
            .collect()
    }

    fn existing_stack_names_in_root(root: &Path) -> Vec<String> {
        let Ok(read_dir) = fs::read_dir(root) else { return Vec::new() };
        read_dir
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name();
                let name_str = name.to_str()?;
                if name_str.starts_with('.') || !entry.file_type().ok()?.is_dir() {
                    return None;
                }
                Some(name_str.to_owned())
            })
            .collect()
    }

    fn write_atomic_to_path(
        path: &Path,
        display_name: &str,
        expected: Option<&DestinationFingerprint>,
        write: &mut dyn FnMut(&mut dyn Write) -> Result<(), String>,
    ) -> Result<(DestinationFingerprint, u64, u64), GalleryBackendError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|err| map_io_error(err, display_name))?;
        }
        let mut produced: Option<DestinationFingerprint> = None;
        let publish_result = if let Some(expected_fp) = expected {
            atomic_publish(
                path,
                |buf| {
                    let mut writer = FingerprintWriter::new(buf);
                    write(&mut writer)?;
                    writer.flush().map_err(|err| err.to_string())?;
                    produced = Some(writer.finish());
                    Ok(())
                },
                || match observe_local_path(path, Some(expected_fp)) {
                    FileObservation::Present(actual) if actual == *expected_fp => Ok(()),
                    FileObservation::Missing => Ok(()),
                    FileObservation::Present(_) => Err("CONFLICT".into()),
                    FileObservation::Unreadable => Err("UNREACHABLE".into()),
                },
            )
            .map_err(|message| {
                if message == "CONFLICT" {
                    GalleryBackendError::AlreadyExists("Conflict".into())
                } else if message == "UNREACHABLE" {
                    GalleryBackendError::Unreachable("Drawings folder can't be reached".into())
                } else {
                    map_string_error(message, display_name)
                }
            })
        } else {
            atomic_publish_no_replace(
                path,
                |buf| {
                    let mut writer = FingerprintWriter::new(buf);
                    write(&mut writer)?;
                    writer.flush().map_err(|err| err.to_string())?;
                    produced = Some(writer.finish());
                    Ok(())
                },
                || Ok(()),
            )
            .map_err(|err| map_publish_error(err, display_name))
        };
        publish_result?;
        let fingerprint = produced.ok_or_else(|| {
            GalleryBackendError::Io("Package writer produced no output".into())
        })?;
        let meta = fs::metadata(path).map_err(|err| map_io_error(err, display_name))?;
        Ok((fingerprint, metadata_modified_ms(&meta), meta.len()))
    }

    fn copy_file_atomic(
        source: &Path,
        dest: &Path,
        display_name: &str,
        copy: impl FnOnce(&mut File, &mut BufWriter<File>) -> Result<(), String>,
    ) -> Result<(), GalleryBackendError> {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|err| map_io_error(err, display_name))?;
        }
        let mut src = File::open(source).map_err(|err| map_io_error(err, display_name))?;
        atomic_publish_no_replace(dest, |buf| copy(&mut src, buf), || Ok(()))
            .map_err(|err| map_publish_error(err, display_name))
    }

    fn move_file_safe(source: &Path, dest: &Path, display_name: &str) -> Result<(), GalleryBackendError> {
        if source == dest {
            return Ok(());
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|err| map_io_error(err, display_name))?;
        }
        match move_no_replace(source, dest) {
            Ok(()) => Ok(()),
            Err(error) if is_cross_device(&error) => {
                Self::copy_file_atomic(source, dest, display_name, copy_bytes)?;
                fs::remove_file(source).map_err(|err| map_io_error(err, display_name))
            }
            Err(error) => Err(map_io_error(error, display_name)),
        }
    }

    fn commit_unique_in_dir<T>(
        dir: &Path,
        mut seed_existing: Option<Vec<String>>,
        mut pick: impl FnMut(&[&str]) -> String,
        mut commit: impl FnMut(&str, &Path) -> Result<T, GalleryBackendError>,
    ) -> Result<(String, T), GalleryBackendError> {
        const MAX_UNIQUE_RETRIES: usize = 256;
        let mut tried: Vec<String> = Vec::new();
        for _ in 0..MAX_UNIQUE_RETRIES {
            let mut existing = match seed_existing.take() {
                Some(seeded) => seeded,
                None => Self::existing_stems_in_dir(dir),
            };
            existing.extend(tried.iter().cloned());
            let existing_refs: Vec<&str> = existing.iter().map(String::as_str).collect();
            let chosen = pick(&existing_refs);
            let dest = dir.join(format!("{chosen}.{CAPY_EXT}"));
            match commit(&chosen, &dest) {
                Ok(value) => return Ok((chosen, value)),
                Err(GalleryBackendError::AlreadyExists(_)) => {
                    tried.push(chosen);
                }
                Err(error) => return Err(error),
            }
        }
        Err(GalleryBackendError::AlreadyExists("Could not choose a unique file name".into()))
    }

    fn prune_empty_stack_dir(root_path: &Path, file_path: &Path) {
        let Some(parent) = file_path.parent() else { return };
        if parent == root_path {
            return;
        }
        if parent.file_name().and_then(|n| n.to_str()) == Some(GALLERY_TRASH_DIR) {
            return;
        }
        if fs::read_dir(parent).ok().is_some_and(|mut iter| iter.next().is_none()) {
            let _ = fs::remove_dir(parent);
        }
    }
}

impl GalleryBackend for NativeGalleryBackend {
    fn initial_folders(&self) -> Vec<GalleryFolder> {
        self.roots()
            .into_iter()
            .map(|root| GalleryFolder {
                id: root.id,
                role: root.role,
                kind: root.kind,
                access: root.access_override.unwrap_or(GalleryAccessState::Ready),
            })
            .collect()
    }

    fn list(&self, now_ms: u64) -> Result<GalleryListing, GalleryBackendError> {
        let roots = self.roots();
        let mut folders = Vec::new();
        let mut entries = Vec::new();
        let mut stamp = 0xcbf2_9ce4_8422_2325_u64;
        for root in &roots {
            let (access, folder_entries) = self.scan_folder(root, now_ms, &mut stamp);
            folders.push(GalleryFolder {
                id: root.id.clone(),
                role: root.role,
                kind: root.kind.clone(),
                access,
            });
            entries.extend(folder_entries);
        }
        Ok(GalleryListing { folders, entries, dir_stamp: stamp })
    }

    fn directory_stamp(&self) -> u64 {
        let mut stamp = 0xcbf2_9ce4_8422_2325_u64;
        for root in self.roots() {
            if matches!(root.access_override, Some(GalleryAccessState::Unreachable)) {
                mix_u64(&mut stamp, 0);
                continue;
            }
            let Ok(meta) = fs::metadata(&root.path) else {
                mix_u64(&mut stamp, 0);
                continue;
            };
            mix_stamp(&mut stamp, &root.path, &meta);
            let Ok(read_dir) = fs::read_dir(&root.path) else { continue };
            let mut count = 0u64;
            for entry in read_dir.flatten() {
                count += 1;
                let file_name = entry.file_name();
                let Some(name_str) = file_name.to_str() else { continue };
                let Ok(file_type) = entry.file_type() else { continue };
                if file_type.is_dir() && (name_str == GALLERY_TRASH_DIR || !name_str.starts_with('.')) {
                    let sub_path = entry.path();
                    if let Ok(sub_meta) = fs::metadata(&sub_path) {
                        mix_stamp(&mut stamp, &sub_path, &sub_meta);
                    }
                    if let Ok(sub_read) = fs::read_dir(&sub_path) {
                        let mut sub_count = 0u64;
                        for child in sub_read.flatten() {
                            sub_count += 1;
                            if let (Some(cn), Ok(cm)) = (child.file_name().to_str(), child.metadata()) {
                                mix_entry_stamp(&mut stamp, cn, metadata_modified_ms(&cm), cm.len());
                            }
                        }
                        mix_u64(&mut stamp, sub_count);
                    }
                } else if file_type.is_file()
                    && !name_str.starts_with('.')
                    && capy_stem(name_str).is_some()
                    && let Ok(cm) = entry.metadata()
                {
                    mix_entry_stamp(&mut stamp, name_str, metadata_modified_ms(&cm), cm.len());
                }
            }
            mix_u64(&mut stamp, count);
        }
        stamp
    }

    fn read_summary(&self, id: &GalleryRef) -> Result<PackageSummary, GalleryBackendError> {
        let path = self.resolve_path(id)?;
        let cloud = self.probe_cloud(&path);
        if !cloud_state_allows_read(cloud) {
            return Err(GalleryBackendError::Unreachable("Drawing is not downloaded".into()));
        }
        read_file_summary(&path)
    }

    fn read_thumbnail(
        &self,
        id: &GalleryRef,
        modified_ms: u64,
        bytes: u64,
    ) -> Result<Option<GalleryDecodedThumb>, GalleryBackendError> {
        if let Some(cached) = self.thumbnails.get_exact(id, modified_ms, bytes)
            && let Ok(decoded) = cached.decode_rgba()
        {
            return Ok(Some(decoded));
        }
        let path = self.resolve_path(id)?;
        let cloud = self.probe_cloud(&path);
        if !cloud_state_allows_read(cloud) {
            return Ok(self.thumbnails.get_any(id).and_then(|cached| cached.decode_rgba().ok()));
        }
        let summary = match read_file_summary(&path) {
            Ok(summary) => summary,
            Err(GalleryBackendError::NotFound(_)) => {
                return Ok(self.thumbnails.get_any(id).and_then(|cached| cached.decode_rgba().ok()));
            }
            Err(_) => return Ok(None),
        };
        let Some(preview) = summary.preview else {
            return Ok(None);
        };
        let _ = self.thumbnails.put(
            id,
            modified_ms,
            bytes,
            summary.canvas_size,
            preview.encoded(),
        );
        let [width, height] = preview.size();
        Ok(Some(GalleryDecodedThumb {
            width,
            height,
            rgba: premultiply_rgba(preview.pixels()),
        }))
    }

    fn open_path(&self, id: &GalleryRef) -> Option<PathBuf> {
        self.resolve_path(id).ok()
    }

    fn observe_file(&self, id: &GalleryRef, expected: Option<&DestinationFingerprint>) -> FileObservation {
        let Ok(path) = self.resolve_path(id) else {
            return FileObservation::Unreadable;
        };
        observe_local_path(&path, expected)
    }

    fn write_package(
        &self,
        target: &GalleryRef,
        expected: Option<&DestinationFingerprint>,
        device_name: &str,
        write: &mut dyn FnMut(&mut dyn Write) -> Result<(), String>,
    ) -> Result<GallerySaveResult, GalleryBackendError> {
        let root = self.root_for(&target.folder)?;
        Self::ensure_root_writable(&root)?;
        let path = self.resolve_path(target)?;
        let parent = path
            .parent()
            .ok_or_else(|| GalleryBackendError::Invalid("Invalid gallery destination".into()))?;
        let stem = capy_stem(target.entry.file_name())
            .ok_or_else(|| GalleryBackendError::Invalid("Gallery files must use .capy".into()))?
            .to_owned();
        let observed = observe_local_path(&path, expected);
        let existing = Self::existing_stems_in_dir(parent);
        let existing_refs: Vec<&str> = existing.iter().map(String::as_str).collect();
        match resolve_save_conflict(&stem, device_name, &existing_refs, expected, &observed) {
            SaveConflictAction::DeferOffline => {
                Err(GalleryBackendError::Unreachable("Drawings folder can't be reached".into()))
            }
            SaveConflictAction::WriteInPlace => {
                match Self::write_atomic_to_path(&path, &stem, expected, write) {
                    Ok((fingerprint, modified_ms, bytes)) => {
                        self.thumbnails.invalidate(target);
                        Ok(GallerySaveResult {
                            id: target.clone(),
                            name: stem,
                            local_path: Some(path),
                            fingerprint,
                            modified_ms,
                            bytes,
                            conflict_copy: None,
                        })
                    }
                    Err(GalleryBackendError::AlreadyExists(_)) => {
                        self.write_conflict_copy(target, parent, &stem, device_name, None, write)
                    }
                    Err(error) => Err(error),
                }
            }
            SaveConflictAction::WriteConflictCopy { .. } => {
                self.write_conflict_copy(target, parent, &stem, device_name, None, write)
            }
        }
    }

    fn create_unique_entry(
        &self,
        folder: &FolderId,
        stack: Option<&str>,
        desired_name: &str,
    ) -> Result<GalleryRef, GalleryBackendError> {
        let root = self.root_for(folder)?;
        Self::ensure_root_writable(&root)?;
        let clean = sanitize_name(desired_name, "Untitled");
        let dir = match stack {
            Some(stack_name) => {
                validate_stack_name(stack_name, &[], Some(stack_name))
                    .map_err(|err| GalleryBackendError::Invalid(format!("{err:?}")))?;
                root.path.join(stack_name)
            }
            None => root.path.clone(),
        };
        let existing = Self::existing_stems_in_dir(&dir);
        let existing_refs: Vec<&str> = existing.iter().map(String::as_str).collect();
        let chosen = unique_name(&clean, &existing_refs);
        let rel = match stack {
            Some(stack_name) => format!("{stack_name}/{chosen}.{CAPY_EXT}"),
            None => format!("{chosen}.{CAPY_EXT}"),
        };
        let entry = GalleryEntryId::new(rel).map_err(GalleryBackendError::Invalid)?;
        Ok(GalleryRef { folder: folder.clone(), entry })
    }

    fn rename_drawing(&self, id: &GalleryRef, new_name: &str) -> Result<GalleryRef, GalleryBackendError> {
        let root = self.root_for(&id.folder)?;
        Self::ensure_root_writable(&root)?;
        let old_path = self.resolve_path(id)?;
        let parent = old_path
            .parent()
            .ok_or_else(|| GalleryBackendError::Invalid("Invalid gallery entry".into()))?;
        let current_stem = capy_stem(id.entry.file_name())
            .ok_or_else(|| GalleryBackendError::Invalid("Invalid gallery entry".into()))?;
        let existing = Self::existing_stems_in_dir(parent);
        let existing_refs: Vec<&str> = existing.iter().map(String::as_str).collect();
        let validated = validate_drawing_name(new_name, &existing_refs, Some(current_stem))
            .map_err(map_name_error)?;
        let new_file = format!("{validated}.{CAPY_EXT}");
        let new_rel = match id.entry.0.rsplit_once('/') {
            Some((dir, _)) => format!("{dir}/{new_file}"),
            None => new_file.clone(),
        };
        let new_ref = GalleryRef {
            folder: id.folder.clone(),
            entry: GalleryEntryId::new(new_rel).map_err(GalleryBackendError::Invalid)?,
        };
        let new_path = parent.join(&new_file);
        if old_path != new_path {
            rename_no_replace(&old_path, &new_path).map_err(|err| map_io_error(err, &validated))?;
        }
        self.thumbnails.invalidate(id);
        Ok(new_ref)
    }

    fn rename_stack(
        &self,
        old_name: &str,
        new_name: &str,
    ) -> Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError> {
        let roots = self.roots();
        let mut all_stacks = Vec::new();
        for root in &roots {
            if Self::ensure_root_readable(root).is_ok() {
                all_stacks.extend(Self::existing_stack_names_in_root(&root.path));
            }
        }
        let existing_refs: Vec<&str> = all_stacks.iter().map(String::as_str).collect();
        let validated = validate_stack_name(new_name, &existing_refs, Some(old_name))
            .map_err(map_name_error)?;

        let mut renamed = Vec::new();
        for root in &roots {
            if Self::ensure_root_writable(root).is_err() {
                continue;
            }
            let old_dir = root.path.join(old_name);
            if !old_dir.is_dir() {
                continue;
            }
            let new_dir = root.path.join(&validated);
            if old_dir != new_dir {
                rename_no_replace(&old_dir, &new_dir)
                    .map_err(|err| map_io_error(err, &validated))?;
            }
            if let Ok(entries) = fs::read_dir(&new_dir) {
                for entry in entries.flatten() {
                    let name = entry.file_name();
                    let Some(name_str) = name.to_str() else { continue };
                    if capy_stem(name_str).is_none() {
                        continue;
                    }
                    if let (Ok(old_id), Ok(new_id)) = (
                        GalleryEntryId::new(format!("{old_name}/{name_str}")),
                        GalleryEntryId::new(format!("{validated}/{name_str}")),
                    ) {
                        let old_ref = GalleryRef { folder: root.id.clone(), entry: old_id };
                        let new_ref = GalleryRef { folder: root.id.clone(), entry: new_id };
                        self.thumbnails.invalidate(&old_ref);
                        renamed.push((old_ref, new_ref));
                    }
                }
            }
        }
        Ok(renamed)
    }

    fn duplicate_drawing(
        &self,
        id: &GalleryRef,
        dest_folder: &FolderId,
    ) -> Result<GalleryRef, GalleryBackendError> {
        self.duplicate_drawing_with_seed(id, dest_folder, None)
    }

    fn move_to_stack(
        &self,
        ids: &[GalleryRef],
        stack_name: &str,
    ) -> Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError> {
        self.move_to_stack_with_seed(ids, stack_name, None)
    }

    fn unstack(&self, ids: &[GalleryRef]) -> Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError> {
        self.unstack_with_seed(ids, None)
    }

    fn move_to_trash(
        &self,
        ids: &[GalleryRef],
        now_ms: u64,
    ) -> Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError> {
        let mut moved = Vec::with_capacity(ids.len());
        let mut indices: BTreeMap<FolderId, (PathBuf, TrashIndex)> = BTreeMap::new();
        for id in ids {
            let root = self.root_for(&id.folder)?;
            Self::ensure_root_writable(&root)?;
            let source = self.resolve_path(id)?;
            let trash_dir = root.path.join(GALLERY_TRASH_DIR);
            fs::create_dir_all(&trash_dir).map_err(|err| map_io_error(err, GALLERY_TRASH_DIR))?;
            let stem = capy_stem(id.entry.file_name())
                .ok_or_else(|| GalleryBackendError::Invalid("Invalid gallery entry".into()))?;
            let original_stack = id.entry.0.rsplit_once('/').and_then(|(dir, _)| {
                (dir != GALLERY_TRASH_DIR).then(|| dir.to_owned())
            });
            let meta_path = trash_dir.join(GALLERY_TRASH_META_FILE);
            if !indices.contains_key(&id.folder) {
                let loaded = match load_trash_index(&meta_path) {
                    TrashIndexLoad::Loaded(index) => index,
                    TrashIndexLoad::Unreadable => {
                        return Err(GalleryBackendError::Io("Trash metadata is unreadable".into()));
                    }
                };
                indices.insert(id.folder.clone(), (meta_path.clone(), loaded));
            }
            let (_, index) = indices.get_mut(&id.folder).expect("loaded trash index");
            let (chosen, ()) = Self::commit_unique_in_dir(
                &trash_dir,
                None,
                |existing| unique_name(stem, existing),
                |chosen, dest| {
                    let dest_file = format!("{chosen}.{CAPY_EXT}");
                    let previous_record = index.entries.insert(
                        dest_file.clone(),
                        TrashRecord { deleted_ms: now_ms, original_stack: original_stack.clone() },
                    );
                    if let Err(error) = write_trash_index(&meta_path, index) {
                        match previous_record {
                            Some(prev) => {
                                index.entries.insert(dest_file, prev);
                            }
                            None => {
                                index.entries.remove(&dest_file);
                            }
                        }
                        return Err(map_string_error(error, chosen));
                    }
                    if let Err(error) = Self::move_file_safe(&source, dest, chosen) {
                        match previous_record {
                            Some(prev) => {
                                index.entries.insert(dest_file, prev);
                            }
                            None => {
                                index.entries.remove(&dest_file);
                            }
                        }
                        let _ = write_trash_index(&meta_path, index);
                        return Err(error);
                    }
                    Ok(())
                },
            )?;
            let dest_file = format!("{chosen}.{CAPY_EXT}");
            Self::prune_empty_stack_dir(&root.path, &source);
            self.thumbnails.invalidate(id);

            let new_ref = GalleryRef {
                folder: id.folder.clone(),
                entry: GalleryEntryId::new(format!("{GALLERY_TRASH_DIR}/{dest_file}"))
                    .map_err(GalleryBackendError::Invalid)?,
            };
            moved.push((id.clone(), new_ref));
        }
        Ok(moved)
    }

    fn restore_from_trash(
        &self,
        ids: &[GalleryRef],
    ) -> Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError> {
        self.restore_from_trash_with_seed(ids, None)
    }

    fn delete_permanently(&self, ids: &[GalleryRef]) -> Result<(), GalleryBackendError> {
        let mut indices: BTreeMap<FolderId, (PathBuf, TrashIndex, bool)> = BTreeMap::new();
        for id in ids {
            let root = self.root_for(&id.folder)?;
            Self::ensure_root_writable(&root)?;
            let path = self.resolve_path(id)?;
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(map_io_error(error, id.entry.file_name())),
            }
            Self::prune_empty_stack_dir(&root.path, &path);
            self.thumbnails.invalidate(id);
            if id.entry.0.starts_with(&format!("{GALLERY_TRASH_DIR}/")) {
                let meta_path = root.path.join(GALLERY_TRASH_DIR).join(GALLERY_TRASH_META_FILE);
                let (_, index, readable) = indices.entry(id.folder.clone()).or_insert_with(|| {
                    match load_trash_index(&meta_path) {
                        TrashIndexLoad::Loaded(index) => (meta_path, index, true),
                        TrashIndexLoad::Unreadable => (meta_path, TrashIndex::default(), false),
                    }
                });
                if *readable {
                    index.entries.remove(id.entry.file_name());
                }
            }
        }
        for (_, (meta_path, index, readable)) in indices {
            if readable {
                let _ = write_trash_index(&meta_path, &index);
            }
        }
        Ok(())
    }

    fn empty_trash(&self) -> Result<(), GalleryBackendError> {
        for root in self.roots() {
            if Self::ensure_root_writable(&root).is_err() {
                continue;
            }
            let trash_dir = root.path.join(GALLERY_TRASH_DIR);
            if !trash_dir.is_dir() {
                continue;
            }
            let entries = fs::read_dir(&trash_dir)
                .map_err(|err| map_io_error(err, GALLERY_TRASH_DIR))?;
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file() {
                    if let Some(name) = entry.file_name().to_str()
                        && let Ok(entry_id) = GalleryEntryId::new(format!("{GALLERY_TRASH_DIR}/{name}"))
                    {
                        self.thumbnails.invalidate(&GalleryRef { folder: root.id.clone(), entry: entry_id });
                    }
                    fs::remove_file(&path).map_err(|err| map_io_error(err, GALLERY_TRASH_DIR))?;
                }
            }
            let _ = fs::remove_dir(&trash_dir);
        }
        Ok(())
    }

    fn move_to_primary(
        &self,
        ids: &[GalleryRef],
    ) -> Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError> {
        let primary = self.primary_root()?;
        Self::ensure_root_writable(&primary)?;
        let mut moved = Vec::with_capacity(ids.len());
        for id in ids {
            if id.folder == primary.id {
                moved.push((id.clone(), id.clone()));
                continue;
            }
            let source_root = self.root_for(&id.folder)?;
            let source = self.resolve_path(id)?;
            let stem = capy_stem(id.entry.file_name())
                .ok_or_else(|| GalleryBackendError::Invalid("Invalid gallery entry".into()))?;
            let stack = id.entry.0.rsplit_once('/').and_then(|(dir, _)| {
                (dir != GALLERY_TRASH_DIR).then(|| dir.to_owned())
            });
            let target_dir = match &stack {
                Some(stack_name) => primary.path.join(stack_name),
                None => primary.path.clone(),
            };
            let (chosen, ()) = Self::commit_unique_in_dir(
                &target_dir,
                None,
                |existing| unique_name(stem, existing),
                |chosen, dest| Self::copy_file_atomic(&source, dest, chosen, copy_bytes),
            )?;
            fs::remove_file(&source).map_err(|err| map_io_error(err, &chosen))?;
            let dest_file = format!("{chosen}.{CAPY_EXT}");
            let rel = match stack {
                Some(stack_name) => format!("{stack_name}/{dest_file}"),
                None => dest_file,
            };
            Self::prune_empty_stack_dir(&source_root.path, &source);
            self.thumbnails.invalidate(id);
            let new_ref = GalleryRef {
                folder: primary.id.clone(),
                entry: GalleryEntryId::new(rel).map_err(GalleryBackendError::Invalid)?,
            };
            moved.push((id.clone(), new_ref));
        }
        Ok(moved)
    }

    fn import_file(
        &self,
        folder: &FolderId,
        source_path: &Path,
        desired_name: &str,
        stack: Option<&str>,
    ) -> Result<GalleryRef, GalleryBackendError> {
        self.import_file_with_seed(folder, source_path, desired_name, stack, None)
    }

    fn local_watch_roots(&self) -> Vec<PathBuf> {
        self.roots()
            .into_iter()
            .filter(|root| !matches!(root.access_override, Some(GalleryAccessState::Unreachable)))
            .map(|root| root.path)
            .collect()
    }
}

impl NativeGalleryBackend {
    pub(super) fn duplicate_drawing_with_seed(
        &self,
        id: &GalleryRef,
        dest_folder: &FolderId,
        seed_existing: Option<Vec<String>>,
    ) -> Result<GalleryRef, GalleryBackendError> {
        let source = self.resolve_path(id)?;
        let dest_root = self.root_for(dest_folder)?;
        Self::ensure_root_writable(&dest_root)?;
        let stem = capy_stem(id.entry.file_name())
            .ok_or_else(|| GalleryBackendError::Invalid("Invalid gallery entry".into()))?;
        let stack = id.entry.0.rsplit_once('/').and_then(|(dir, _)| {
            (dir != GALLERY_TRASH_DIR).then(|| dir.to_owned())
        });
        let target_dir = match &stack {
            Some(dir) => dest_root.path.join(dir),
            None => dest_root.path.clone(),
        };
        let (copy_stem, ()) = Self::commit_unique_in_dir(
            &target_dir,
            seed_existing,
            |existing| unique_name(stem, existing),
            |chosen, dest| {
                Self::copy_file_atomic(&source, dest, chosen, |src, buf| {
                    copy_as_new_document(src, buf, PortableId::random())
                })
            },
        )?;
        let copy_file = format!("{copy_stem}.{CAPY_EXT}");
        let rel = match stack {
            Some(dir) => format!("{dir}/{copy_file}"),
            None => copy_file,
        };
        Ok(GalleryRef {
            folder: dest_folder.clone(),
            entry: GalleryEntryId::new(rel).map_err(GalleryBackendError::Invalid)?,
        })
    }

    pub(super) fn move_to_stack_with_seed(
        &self,
        ids: &[GalleryRef],
        stack_name: &str,
        mut seed_existing: Option<Vec<String>>,
    ) -> Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError> {
        let validated_stack = validate_stack_name(stack_name, &[], Some(stack_name))
            .map_err(map_name_error)?;
        let mut moved = Vec::with_capacity(ids.len());
        for id in ids {
            let root = self.root_for(&id.folder)?;
            Self::ensure_root_writable(&root)?;
            let source = self.resolve_path(id)?;
            let stem = capy_stem(id.entry.file_name())
                .ok_or_else(|| GalleryBackendError::Invalid("Invalid gallery entry".into()))?;
            let target_dir = root.path.join(&validated_stack);
            fs::create_dir_all(&target_dir).map_err(|err| map_io_error(err, &validated_stack))?;
            if source.parent() == Some(target_dir.as_path()) {
                moved.push((id.clone(), id.clone()));
                continue;
            }
            let (chosen, ()) = Self::commit_unique_in_dir(
                &target_dir,
                seed_existing.take(),
                |existing| unique_name(stem, existing),
                |chosen, dest| Self::move_file_safe(&source, dest, chosen),
            )?;
            let dest_file = format!("{chosen}.{CAPY_EXT}");
            Self::prune_empty_stack_dir(&root.path, &source);
            self.thumbnails.invalidate(id);
            let new_ref = GalleryRef {
                folder: id.folder.clone(),
                entry: GalleryEntryId::new(format!("{validated_stack}/{dest_file}"))
                    .map_err(GalleryBackendError::Invalid)?,
            };
            moved.push((id.clone(), new_ref));
        }
        Ok(moved)
    }

    pub(super) fn unstack_with_seed(
        &self,
        ids: &[GalleryRef],
        mut seed_existing: Option<Vec<String>>,
    ) -> Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError> {
        let mut moved = Vec::with_capacity(ids.len());
        for id in ids {
            let root = self.root_for(&id.folder)?;
            Self::ensure_root_writable(&root)?;
            let source = self.resolve_path(id)?;
            if source.parent() == Some(root.path.as_path()) {
                moved.push((id.clone(), id.clone()));
                continue;
            }
            let stem = capy_stem(id.entry.file_name())
                .ok_or_else(|| GalleryBackendError::Invalid("Invalid gallery entry".into()))?;
            let (chosen, ()) = Self::commit_unique_in_dir(
                &root.path,
                seed_existing.take(),
                |existing| unique_name(stem, existing),
                |chosen, dest| Self::move_file_safe(&source, dest, chosen),
            )?;
            let dest_file = format!("{chosen}.{CAPY_EXT}");
            Self::prune_empty_stack_dir(&root.path, &source);
            self.thumbnails.invalidate(id);
            let new_ref = GalleryRef {
                folder: id.folder.clone(),
                entry: GalleryEntryId::new(dest_file).map_err(GalleryBackendError::Invalid)?,
            };
            moved.push((id.clone(), new_ref));
        }
        Ok(moved)
    }

    pub(super) fn restore_from_trash_with_seed(
        &self,
        ids: &[GalleryRef],
        mut seed_existing: Option<Vec<String>>,
    ) -> Result<Vec<(GalleryRef, GalleryRef)>, GalleryBackendError> {
        let mut restored = Vec::with_capacity(ids.len());
        let mut indices: BTreeMap<FolderId, (PathBuf, TrashIndex, bool)> = BTreeMap::new();
        for id in ids {
            let root = self.root_for(&id.folder)?;
            Self::ensure_root_writable(&root)?;
            let source = self.resolve_path(id)?;
            let trash_dir = root.path.join(GALLERY_TRASH_DIR);
            let meta_path = trash_dir.join(GALLERY_TRASH_META_FILE);
            let (_, index, readable) = indices.entry(id.folder.clone()).or_insert_with(|| {
                match load_trash_index(&meta_path) {
                    TrashIndexLoad::Loaded(index) => (meta_path, index, true),
                    TrashIndexLoad::Unreadable => (meta_path, TrashIndex::default(), false),
                }
            });
            let file_name = id.entry.file_name().to_owned();
            let stem = capy_stem(&file_name)
                .ok_or_else(|| GalleryBackendError::Invalid("Invalid gallery entry".into()))?;
            let original_stack = (*readable)
                .then(|| index.original_stack(&file_name).map(str::to_owned))
                .flatten();
            let target_dir = match &original_stack {
                Some(stack) => root.path.join(stack),
                None => root.path.clone(),
            };
            let (chosen, ()) = Self::commit_unique_in_dir(
                &target_dir,
                seed_existing.take(),
                |existing| restore_target(stem, original_stack.as_deref(), existing).1,
                |chosen, dest| Self::move_file_safe(&source, dest, chosen),
            )?;
            let dest_file = format!("{chosen}.{CAPY_EXT}");
            let rel = match original_stack {
                Some(stack) => format!("{stack}/{dest_file}"),
                None => dest_file,
            };
            if *readable {
                index.entries.remove(&file_name);
            }
            self.thumbnails.invalidate(id);
            let new_ref = GalleryRef {
                folder: id.folder.clone(),
                entry: GalleryEntryId::new(rel).map_err(GalleryBackendError::Invalid)?,
            };
            restored.push((id.clone(), new_ref));
        }
        for (_, (meta_path, index, readable)) in indices {
            if readable {
                let _ = write_trash_index(&meta_path, &index);
            }
        }
        Ok(restored)
    }

    pub(super) fn import_file_with_seed(
        &self,
        folder: &FolderId,
        source_path: &Path,
        desired_name: &str,
        stack: Option<&str>,
        seed_existing: Option<Vec<String>>,
    ) -> Result<GalleryRef, GalleryBackendError> {
        let dest_root = self.root_for(folder)?;
        Self::ensure_root_writable(&dest_root)?;
        let clean = sanitize_name(desired_name, "Untitled");
        let dir = match stack {
            Some(stack_name) => {
                validate_stack_name(stack_name, &[], Some(stack_name))
                    .map_err(map_name_error)?;
                dest_root.path.join(stack_name)
            }
            None => dest_root.path.clone(),
        };
        let (chosen, ()) = Self::commit_unique_in_dir(
            &dir,
            seed_existing,
            |existing| unique_name(&clean, existing),
            |chosen, dest| Self::copy_file_atomic(source_path, dest, chosen, copy_bytes),
        )?;
        let rel = match stack {
            Some(stack_name) => format!("{stack_name}/{chosen}.{CAPY_EXT}"),
            None => format!("{chosen}.{CAPY_EXT}"),
        };
        Ok(GalleryRef {
            folder: dest_root.id,
            entry: GalleryEntryId::new(rel).map_err(GalleryBackendError::Invalid)?,
        })
    }

    fn write_conflict_copy(
        &self,
        original: &GalleryRef,
        parent: &Path,
        stem: &str,
        device_name: &str,
        seed_existing: Option<Vec<String>>,
        write: &mut dyn FnMut(&mut dyn Write) -> Result<(), String>,
    ) -> Result<GallerySaveResult, GalleryBackendError> {
        let (copy_name, (fingerprint, modified_ms, bytes)) = Self::commit_unique_in_dir(
            parent,
            seed_existing,
            |existing| conflict_copy_name(stem, device_name, existing),
            |chosen, copy_path| Self::write_atomic_to_path(copy_path, chosen, None, write),
        )?;
        let copy_file = format!("{copy_name}.{CAPY_EXT}");
        let copy_path = parent.join(&copy_file);
        let rel = match original.entry.0.rsplit_once('/') {
            Some((dir, _)) => format!("{dir}/{copy_file}"),
            None => copy_file,
        };
        let copy_ref = GalleryRef {
            folder: original.folder.clone(),
            entry: GalleryEntryId::new(rel).map_err(GalleryBackendError::Invalid)?,
        };
        self.thumbnails.invalidate(&copy_ref);
        Ok(GallerySaveResult {
            id: copy_ref,
            name: copy_name.clone(),
            local_path: Some(copy_path),
            fingerprint,
            modified_ms,
            bytes,
            conflict_copy: Some(copy_name),
        })
    }
}

fn copy_bytes(source: &mut File, dest: &mut BufWriter<File>) -> Result<(), String> {
    std::io::copy(source, dest).map(drop).map_err(|err| err.to_string())
}

fn read_file_summary(path: &Path) -> Result<PackageSummary, GalleryBackendError> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("drawing");
    let file = File::open(path).map_err(|err| map_io_error(err, name))?;
    let length = file.metadata().map_err(|err| map_io_error(err, name))?.len();
    let backing = ImmutableBacking::new(Arc::new(layer_core::tile_io::ReadSource::file(
        Arc::new(file),
        length,
    )))
    .map_err(|err| GalleryBackendError::Invalid(err.to_string()))?;
    let cancel = AtomicBool::new(false);
    read_summary(&backing, ProjectLimits::for_import(), &cancel).map_err(GalleryBackendError::Invalid)
}

fn capy_stem(file_name: &str) -> Option<&str> {
    let dot = file_name.rfind('.')?;
    let ext = &file_name[dot + 1..];
    if !ext.eq_ignore_ascii_case(CAPY_EXT) {
        return None;
    }
    let stem = &file_name[..dot];
    (!stem.is_empty()).then_some(stem)
}

fn metadata_modified_ms(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |dur| dur.as_millis().min(u64::MAX as u128) as u64)
}

fn observe_local_path(path: &Path, expected: Option<&DestinationFingerprint>) -> FileObservation {
    match fs::metadata(path) {
        Ok(meta) if meta.is_file() => {
            if let Some(expected_fp) = expected
                && let Some(matched) = DestinationFingerprint::observe_path(path, Some(expected_fp))
            {
                return FileObservation::Present(matched);
            }
            match DestinationFingerprint::read_path(path) {
                Ok(actual) => FileObservation::Present(actual),
                Err(_) => FileObservation::Unreadable,
            }
        }
        Ok(_) => FileObservation::Unreadable,
        Err(error) if error.kind() == ErrorKind::NotFound => FileObservation::Missing,
        Err(_) => FileObservation::Unreadable,
    }
}

enum TrashIndexLoad {
    Loaded(TrashIndex),
    Unreadable,
}

fn load_trash_index(meta_path: &Path) -> TrashIndexLoad {
    match fs::metadata(meta_path) {
        Ok(meta) if !meta.is_file() || meta.len() > MAX_TRASH_META_BYTES => {
            return TrashIndexLoad::Unreadable;
        }
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return TrashIndexLoad::Loaded(TrashIndex::default());
        }
        Err(_) => return TrashIndexLoad::Unreadable,
    }
    match read_bounded(meta_path, MAX_TRASH_META_BYTES) {
        Ok(raw) => match TrashIndex::parse_lenient(&raw) {
            Some(index) => TrashIndexLoad::Loaded(index),
            None => TrashIndexLoad::Unreadable,
        },
        Err(_) => TrashIndexLoad::Unreadable,
    }
}

fn write_trash_index(meta_path: &Path, index: &TrashIndex) -> Result<(), String> {
    if index.entries.is_empty() {
        let _ = fs::remove_file(meta_path);
        return Ok(());
    }
    let bytes = serde_json::to_vec(index).map_err(|err| err.to_string())?;
    atomic_replace(meta_path, &bytes)
}

fn map_name_error(error: NameError) -> GalleryBackendError {
    match error {
        NameError::AlreadyExists { name } | NameError::StackExists { name } => {
            GalleryBackendError::AlreadyExists(name)
        }
        other => GalleryBackendError::Invalid(format!("{other:?}")),
    }
}

fn map_publish_error(error: AtomicPublishError, name: &str) -> GalleryBackendError {
    match error {
        AtomicPublishError::AlreadyExists => GalleryBackendError::AlreadyExists(name.to_owned()),
        AtomicPublishError::Io(io_err) => map_io_error(io_err, name),
        AtomicPublishError::Other(msg) => map_string_error(msg, name),
    }
}

fn map_io_error(error: std::io::Error, name: &str) -> GalleryBackendError {
    if is_disk_full(&error) {
        return GalleryBackendError::DiskFull {
            name: name.to_owned(),
            detail: error.to_string(),
        };
    }
    match error.kind() {
        ErrorKind::NotFound => GalleryBackendError::NotFound(error.to_string()),
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => {
            GalleryBackendError::ReadOnly(error.to_string())
        }
        ErrorKind::AlreadyExists => GalleryBackendError::AlreadyExists(error.to_string()),
        _ => GalleryBackendError::Io(error.to_string()),
    }
}

fn map_string_error(message: String, name: &str) -> GalleryBackendError {
    let lower = message.to_ascii_lowercase();
    if lower.contains("no space") || lower.contains("disk full") || lower.contains("quota") {
        GalleryBackendError::DiskFull { name: name.to_owned(), detail: message }
    } else if lower.contains("read-only") || lower.contains("permission denied") {
        GalleryBackendError::ReadOnly(message)
    } else {
        GalleryBackendError::Io(message)
    }
}

fn is_disk_full(error: &std::io::Error) -> bool {
    error.kind() == ErrorKind::StorageFull || matches!(error.raw_os_error(), Some(28 | 112 | 122))
}

fn is_cross_device(error: &std::io::Error) -> bool {
    error.kind() == ErrorKind::CrossesDevices || matches!(error.raw_os_error(), Some(17 | 18))
}

fn nearest_ancestor_access(path: &Path) -> GalleryAccessState {
    let mut cursor = path.parent();
    while let Some(ancestor) = cursor {
        let candidate = if ancestor.as_os_str().is_empty() {
            Path::new(".")
        } else {
            ancestor
        };
        match fs::metadata(candidate) {
            Ok(meta) if meta.is_dir() => {
                return if can_write_dir(candidate) {
                    GalleryAccessState::Ready
                } else {
                    GalleryAccessState::ReadOnly
                };
            }
            Ok(_) => return GalleryAccessState::Unreachable,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                if fs::symlink_metadata(candidate).is_ok() {
                    return GalleryAccessState::Unreachable;
                }
            }
            Err(_) => return GalleryAccessState::Unreachable,
        }
        if ancestor.as_os_str().is_empty() {
            break;
        }
        cursor = ancestor.parent();
    }
    GalleryAccessState::Unreachable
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

fn mix_stamp(hash: &mut u64, path: &Path, meta: &fs::Metadata) {
    mix_str(hash, &path.to_string_lossy());
    let nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos() as u64);
    mix_u64(hash, nanos);
}

fn mix_entry_stamp(hash: &mut u64, name: &str, modified_ms: u64, bytes: u64) {
    mix_str(hash, name);
    mix_u64(hash, modified_ms);
    mix_u64(hash, bytes);
}
