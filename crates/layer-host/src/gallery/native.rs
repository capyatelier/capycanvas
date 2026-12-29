use super::folder::FolderGallery;
use super::thumb_cache::ThumbnailCache;
use super::{
    GalleryBackendError, GalleryFuture, GalleryStore, LocalFiles, OpenedGalleryFile, Over, SaveStore,
    StagedStoreWrite, StoreEntry, StoreFolder, StoreRead, StoreWriteMeta, WriteFn, ready, stem_from_name,
};
use layer_core::atomic_file::{
    AtomicPublishError, StagedFile, atomic_publish_no_replace, can_write_dir, rename_no_replace,
};
use layer_ui::gallery::{
    CloudState, FileObservation, FolderId, FolderRole, GALLERY_TRASH_DIR, GalleryAccessState, GalleryFolderKind,
};
use layer_ui::{DestinationFingerprint, FingerprintWriter, icloud_placeholder_path};
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::UNIX_EPOCH;

pub type CloudStateProbe = Arc<dyn Fn(&Path, Option<&fs::Metadata>) -> CloudState + Send + Sync>;
pub type DownloadStarter = Arc<dyn Fn(&Path) -> Result<(), GalleryBackendError> + Send + Sync>;
pub type AddedFolderGuard = Box<dyn Send + Sync>;
pub struct ResolvedAddedFolder {
    pub path: PathBuf,
    pub guard: Option<AddedFolderGuard>,
    pub refreshed_token: Option<String>,
}

pub type AddedFolderResolver =
    Arc<dyn Fn(&str) -> Result<ResolvedAddedFolder, GalleryBackendError> + Send + Sync>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GalleryFolderRoot {
    pub id: FolderId,
    pub role: FolderRole,
    pub kind: GalleryFolderKind,
    pub path: PathBuf,
    pub access_override: Option<GalleryAccessState>,
}

struct MountedAddedRoot {
    root: GalleryFolderRoot,
    _guard: Option<AddedFolderGuard>,
}

const TRASH_FOLDER_PREFIX: &str = "recently-deleted:";

pub struct FsStore {
    roots: RwLock<Vec<GalleryFolderRoot>>,
    trash_root: Option<PathBuf>,
    added_roots: RwLock<Vec<MountedAddedRoot>>,
    added_resolver: Option<AddedFolderResolver>,
    cloud_probe: Option<CloudStateProbe>,
    download_starter: Option<DownloadStarter>,
}

impl FsStore {
    pub fn new(roots: Vec<GalleryFolderRoot>) -> Self {
        Self {
            roots: RwLock::new(roots),
            trash_root: None,
            added_roots: RwLock::new(Vec::new()),
            added_resolver: None,
            cloud_probe: None,
            download_starter: None,
        }
    }

    pub fn for_local_dir(dir: PathBuf, probe: Option<CloudStateProbe>, starter: Option<DownloadStarter>) -> Self {
        let mut store = Self::new(vec![GalleryFolderRoot {
            id: FolderId::primary(), role: FolderRole::Primary, kind: GalleryFolderKind::OnDevice, path: dir, access_override: None,
        }]);
        (store.cloud_probe, store.download_starter) = (probe, starter);
        store
    }

    pub fn set_roots(&self, roots: Vec<GalleryFolderRoot>) {
        if let Ok(mut guard) = self.roots.write() { *guard = roots; }
    }

    pub fn with_trash_root(mut self, root: PathBuf) -> Self {
        self.trash_root = Some(root);
        self
    }

    pub(crate) fn is_trash_id(folder: &FolderId) -> bool {
        folder.0.starts_with(TRASH_FOLDER_PREFIX)
    }

    pub(crate) fn trash_id(&self, home: &FolderId) -> Option<FolderId> {
        self.trash_root.as_ref().filter(|_| !Self::is_trash_id(home)).map(|_| FolderId(format!("{TRASH_FOLDER_PREFIX}{}", home.0)))
    }

    pub fn roots(&self) -> Vec<GalleryFolderRoot> {
        let mut out = self.roots.read().map(|guard| guard.clone()).unwrap_or_default();
        if let Ok(added) = self.added_roots.read() {
            out.extend(added.iter().map(|entry| entry.root.clone()));
        }
        out
    }

    fn resolve_added_token(&self, token: &str) -> Result<ResolvedAddedFolder, GalleryBackendError> {
        if let Some(resolver) = &self.added_resolver {
            return resolver(token);
        }
        if token.is_empty() {
            return Err(GalleryBackendError::Unreachable("Added folder is unavailable".into()));
        }
        Ok(ResolvedAddedFolder {
            path: PathBuf::from(token),
            guard: None,
            refreshed_token: None,
        })
    }

    fn root_for(&self, folder: &FolderId) -> Result<GalleryFolderRoot, GalleryBackendError> {
        if let (Some(home), Some(trash_root)) = (folder.0.strip_prefix(TRASH_FOLDER_PREFIX), &self.trash_root) {
            let role = if FolderId(home.to_owned()) == FolderId::fallback() { FolderRole::Fallback } else { FolderRole::Primary };
            return Ok(GalleryFolderRoot {
                id: folder.clone(),
                role,
                kind: GalleryFolderKind::OnDevice,
                path: trash_root.join(home),
                access_override: None,
            });
        }
        self.roots().into_iter().find(|r| &r.id == folder)
            .ok_or_else(|| GalleryBackendError::Unreachable("Drawings folder is unavailable".into()))
    }

    fn move_path(src: &Path, dst: &Path, to_rel: &str) -> Result<(), GalleryBackendError> {
        if src == dst { return Ok(()); }
        if let Some(parent) = dst.parent() { fs::create_dir_all(parent).map_err(|e| map_io_error(e, to_rel))?; }
        if src.is_dir() { return rename_no_replace(src, dst).map_err(|e| map_io_error(e, to_rel)); }
        match rename_no_replace(src, dst) {
            Ok(()) => Ok(()),
            Err(err) if is_cross_device(&err) => {
                Self::copy_path_no_replace(src, dst, to_rel)?;
                fs::remove_file(src).map_err(|e| map_io_error(e, to_rel))
            }
            Err(err) => Err(map_io_error(err, to_rel)),
        }
    }

    fn resolve_path(&self, folder: &FolderId, rel: &str) -> Result<PathBuf, GalleryBackendError> {
        let root = self.root_for(folder)?;
        if matches!(root.access_override, Some(GalleryAccessState::Unreachable)) {
            return Err(GalleryBackendError::Unreachable("Drawings folder is unavailable".into()));
        }
        let mut path = root.path;
        if !rel.is_empty() {
            for segment in rel.split('/') { path.push(segment); }
        }
        Ok(path)
    }

    fn probe_cloud_path(&self, path: &Path, listed: Option<&fs::Metadata>) -> CloudState {
        let state = self.cloud_probe.as_ref().map_or(CloudState::Local, |probe| probe(path, listed));
        if state == CloudState::Local
            && listed.is_none()
            && fs::symlink_metadata(path).is_err()
            && icloud_placeholder_path(path).is_some_and(|p| fs::symlink_metadata(p).is_ok())
        {
            return CloudState::Evicted;
        }
        state
    }

    fn probe_readable_sync(&self, folder: &FolderId) -> bool {
        let Ok(root) = self.root_for(folder) else { return false };
        if matches!(root.access_override, Some(GalleryAccessState::Unreachable)) {
            return false;
        }
        match fs::metadata(&root.path) {
            Ok(meta) => meta.is_dir(),
            Err(err) if err.kind() == ErrorKind::NotFound => {
                root.role != FolderRole::Custom && nearest_existing_ancestor_dir(&root.path).is_some()
            }
            Err(_) => false,
        }
    }

    fn probe_access_sync(&self, folder: &FolderId) -> GalleryAccessState {
        let Ok(root) = self.root_for(folder) else { return GalleryAccessState::Unreachable };
        if matches!(root.access_override, Some(GalleryAccessState::Unreachable)) {
            return GalleryAccessState::Unreachable;
        }
        let forced_ro = matches!(root.access_override, Some(GalleryAccessState::ReadOnly));
        match fs::metadata(&root.path) {
            Ok(meta) if !meta.is_dir() => GalleryAccessState::Unreachable,
            Ok(_) if forced_ro || !can_write_dir(&root.path) => GalleryAccessState::ReadOnly,
            Ok(_) => GalleryAccessState::Ready,
            Err(err) if err.kind() == ErrorKind::NotFound => {
                if root.role == FolderRole::Custom {
                    return GalleryAccessState::Unreachable;
                }
                let Some(ancestor) = nearest_existing_ancestor_dir(&root.path) else {
                    return GalleryAccessState::Unreachable;
                };
                if forced_ro || !can_write_dir(ancestor) {
                    GalleryAccessState::ReadOnly
                } else {
                    GalleryAccessState::Ready
                }
            }
            Err(_) => GalleryAccessState::Unreachable,
        }
    }

    fn list_sync(&self, folder: &FolderId, rel_dir: &str) -> Result<Vec<StoreEntry>, GalleryBackendError> {
        let dir_path = self.resolve_path(folder, rel_dir)?;
        let read_dir = match fs::read_dir(&dir_path) {
            Ok(dir) => dir,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) if err.kind() == ErrorKind::PermissionDenied => return Err(GalleryBackendError::Unreachable(err.to_string())),
            Err(err) => return Err(map_io_error(err, rel_dir)),
        };
        let mut out = Vec::new();
        for entry in read_dir.flatten() {
            let name = entry.file_name();
            let (Some(name), Ok(ft)) = (name.to_str(), entry.file_type()) else { continue };
            if !ft.is_dir() && !ft.is_file() { continue; }
            let path = entry.path();
            let meta = if ft.is_dir() { fs::metadata(&path).ok() } else { entry.metadata().ok() };
            let (modified_ms, len, dir_stamp_ns) = meta.as_ref()
                .map_or((0, 0, 0), |m| (metadata_modified_ms(m), m.len(), metadata_modified_ns(m)));
            let cloud = if ft.is_file() { self.probe_cloud_path(&path, meta.as_ref()) } else { CloudState::Local };
            out.push(StoreEntry {
                name: name.to_owned(), is_dir: ft.is_dir(), modified_ms, len, cloud,
                local_path: ft.is_file().then_some(path), dir_stamp_ns,
            });
        }
        Ok(out)
    }

    fn stage_in_dir(dir: &Path, name: &str, create_dir: bool, write: WriteFn<'_>) -> Result<StagedStoreWrite, GalleryBackendError> {
        if create_dir {
            fs::create_dir_all(dir).map_err(|err| map_io_error(err, name))?;
        }
        let mut produced = None;
        let staged = StagedFile::write(dir, |buf| {
            let mut w = FingerprintWriter::new(buf);
            write(&mut w)?;
            w.flush().map_err(|e| e.to_string())?;
            produced = Some(w.finish());
            Ok(())
        })
        .map_err(|err| map_publish_error(err, name, None))?;
        let fingerprint = produced.ok_or_else(|| GalleryBackendError::Io("Package writer produced no output".into()))?;
        Ok(StagedStoreWrite::File(staged, fingerprint))
    }

    fn write_meta_for(path: &Path, name: &str, fingerprint: DestinationFingerprint) -> Result<StoreWriteMeta, GalleryBackendError> {
        let meta = fs::metadata(path).map_err(|e| map_io_error(e, name))?;
        Ok(StoreWriteMeta {
            fingerprint,
            modified_ms: metadata_modified_ms(&meta),
            bytes: meta.len(),
            local_path: Some(path.to_path_buf()),
            actual_rel_path: None,
        })
    }

    fn has_icloud_placeholder(path: &Path) -> bool {
        icloud_placeholder_path(path).is_some_and(|p| fs::symlink_metadata(p).is_ok())
    }

    fn commit_staged_sync(&self, path: &Path, rel_path: &str, no_replace: bool, staged: &mut StagedStoreWrite) -> Result<StoreWriteMeta, GalleryBackendError> {
        if no_replace && Self::has_icloud_placeholder(path) {
            return Err(GalleryBackendError::AlreadyExists(rel_path.to_owned()));
        }
        let StagedStoreWrite::File(file, fp) = staged else {
            return Err(GalleryBackendError::Io("Staged file unavailable".into()));
        };
        file.publish(path, no_replace).map_err(|e| map_publish_error(e, rel_path, Some(fp)))?;
        Self::write_meta_for(path, rel_path, fp.clone())
    }

    pub(crate) fn observe_sync(&self, folder: &FolderId, rel_path: &str, limit: Option<u64>) -> FileObservation {
        self.resolve_path(folder, rel_path).map_or(FileObservation::Unreadable, |path| {
            let cloud = self.probe_cloud_path(&path, None);
            DestinationFingerprint::observe_path_with_cloud(&path, limit, cloud)
        })
    }

    fn copy_path_no_replace(source: &Path, dest: &Path, name: &str) -> Result<(), GalleryBackendError> {
        if fs::symlink_metadata(dest).is_ok() {
            return Err(GalleryBackendError::AlreadyExists(name.to_owned()));
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| map_io_error(e, name))?;
        }
        let mut src = File::open(source).map_err(|e| map_io_error(e, name))?;
        atomic_publish_no_replace(
            dest,
            |buf| std::io::copy(&mut src, buf).map(drop).map_err(|e| e.to_string()),
            || {
                if fs::symlink_metadata(dest).is_ok() {
                    Err("ALREADY_EXISTS".into())
                } else {
                    Ok(())
                }
            },
        )
        .map_err(|e| match e {
            AtomicPublishError::Other(ref msg) if msg == "ALREADY_EXISTS" => {
                GalleryBackendError::AlreadyExists(name.to_owned())
            }
            other => map_publish_error(other, name, None),
        })
    }
}

pub(crate) fn is_flatpak_single_file_dir(dir: &Path) -> bool {
    use std::path::Component::{Normal, RootDir};
    let parts: Vec<_> = dir.components().collect();
    matches!(
        parts.as_slice(),
        [RootDir, Normal(r), Normal(u), Normal(uid), Normal(d), Normal(id)]
            if *r == "run" && *u == "user" && *d == "doc" && !id.is_empty()
            && uid.to_str().is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
    )
}

impl SaveStore for FsStore {
    fn existing_stems<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<Vec<String>, GalleryBackendError>> {
        ready(self.resolve_path(folder, rel_dir).and_then(|dir_path| {
            if is_flatpak_single_file_dir(&dir_path) {
                return Err(GalleryBackendError::CannotCreateBeside("Cannot create a second file here".into()));
            }
            let read_dir = match fs::read_dir(&dir_path) {
                Ok(dir) => dir,
                Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
                Err(err) if err.kind() == ErrorKind::PermissionDenied => return Err(GalleryBackendError::CannotCreateBeside(err.to_string())),
                Err(err) => return Err(map_io_error(err, rel_dir)),
            };
            Ok(read_dir
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|ft| ft.is_file()))
                .filter_map(|e| e.file_name().into_string().ok())
                .filter_map(|name| stem_from_name(&name))
                .collect())
        }))
    }

    fn commit_staged<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, over: Over<'a>, staged: &'a mut StagedStoreWrite) -> GalleryFuture<'a, Result<StoreWriteMeta, GalleryBackendError>> {
        ready(self.resolve_path(folder, rel_path).and_then(|path| self.commit_staged_sync(&path, rel_path, matches!(over, Over::Nothing), staged)))
    }

    fn observe_file<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, limit: Option<u64>) -> GalleryFuture<'a, FileObservation> {
        ready(self.observe_sync(folder, rel_path, limit))
    }
}

impl GalleryStore for FsStore {
    fn stage_write<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str, create_dir: bool, write: WriteFn<'a>) -> GalleryFuture<'a, Result<StagedStoreWrite, GalleryBackendError>> {
        ready(self.resolve_path(folder, rel_dir).and_then(|dir| Self::stage_in_dir(&dir, rel_dir, create_dir, write)))
    }
    fn folders(&self) -> Vec<StoreFolder> {
        self.roots().into_iter().map(|r| StoreFolder {
            id: r.id, role: r.role, kind: r.kind,
            initial_access: r.access_override.unwrap_or(GalleryAccessState::Ready),
        }).collect()
    }

    fn case_insensitive(&self) -> bool { cfg!(any(target_os = "windows", target_os = "macos", target_os = "ios")) }
    fn probe_access<'a>(&'a self, folder: &'a FolderId) -> GalleryFuture<'a, GalleryAccessState> { ready(self.probe_access_sync(folder)) }
    fn probe_readable<'a>(&'a self, folder: &'a FolderId) -> GalleryFuture<'a, bool> { ready(self.probe_readable_sync(folder)) }
    fn list<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<Vec<StoreEntry>, GalleryBackendError>> { ready(self.list_sync(folder, rel_dir)) }

    fn open_read<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str) -> GalleryFuture<'a, Result<StoreRead, GalleryBackendError>> {
        ready(self.resolve_path(folder, rel_path).and_then(|path| {
            let meta = fs::metadata(&path).map_err(|e| map_io_error(e, rel_path))?;
            if !meta.is_file() { return Err(GalleryBackendError::Io("Not a regular file".into())); }
            Ok(StoreRead::File { file: File::open(&path).map_err(|e| map_io_error(e, rel_path))?, len: meta.len() })
        }))
    }

    fn open_gallery_file<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str) -> GalleryFuture<'a, Result<OpenedGalleryFile, GalleryBackendError>> {
        ready(self.resolve_path(folder, rel_path).and_then(|path| {
            let meta = fs::metadata(&path).map_err(|e| map_io_error(e, rel_path))?;
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or(rel_path).to_owned();
            let uri = path.to_string_lossy().into_owned();
            Ok(OpenedGalleryFile {
                name, uri, local_path: Some(path), bytes_data: None, open_native: None,
                modified_ms: metadata_modified_ms(&meta), bytes: meta.len(),
            })
        }))
    }

    fn rename_no_replace<'a>(&'a self, folder: &'a FolderId, from_rel: &'a str, to_rel: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
        ready(self.resolve_path(folder, from_rel).and_then(|src| Self::move_path(&src, &self.resolve_path(folder, to_rel)?, to_rel)))
    }

    fn remove<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str, recursive: bool) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
        ready(self.resolve_path(folder, rel_path).and_then(|path| {
            let res = if path.is_dir() {
                if recursive { fs::remove_dir_all(&path) } else { fs::remove_dir(&path) }
            } else {
                fs::remove_file(&path)
            };
            res.map_err(|e| map_io_error(e, rel_path))
        }))
    }

    fn mkdir<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
        ready(self.resolve_path(folder, rel_dir).and_then(|p| {
            fs::create_dir_all(&p).map_err(|e| map_io_error(e, rel_dir))?;
            if rel_dir == GALLERY_TRASH_DIR {
                hide_folder(&p);
            }
            Ok(())
        }))
    }

    fn trash_folder(&self, folder: &FolderId) -> Option<FolderId> {
        self.root_for(folder).ok().filter(|root| root.role != FolderRole::Custom).and_then(|_| self.trash_id(folder))
    }

    fn move_between<'a>(&'a self, from: &'a FolderId, from_rel: &'a str, to: &'a FolderId, to_rel: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
        ready(self.resolve_path(from, from_rel).and_then(|src| Self::move_path(&src, &self.resolve_path(to, to_rel)?, to_rel)))
    }

    fn probe_cloud<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str) -> GalleryFuture<'a, CloudState> {
        ready(self.resolve_path(folder, rel_path).map_or(CloudState::Local, |p| self.probe_cloud_path(&p, None)))
    }

    fn local_files(&self) -> LocalFiles {
        LocalFiles::new(self.cloud_probe.clone(), self.download_starter.clone())
    }

    fn local_path(&self, folder: &FolderId, rel_path: &str) -> Option<PathBuf> {
        self.resolve_path(folder, rel_path).ok()
    }

    fn start_download<'a>(&'a self, folder: &'a FolderId, rel_path: &'a str) -> GalleryFuture<'a, Result<(), GalleryBackendError>> {
        let Some(starter) = &self.download_starter else { return ready(Ok(())) };
        ready(self.resolve_path(folder, rel_path).and_then(|p| starter(&p)))
    }

    fn local_watch_roots(&self) -> Vec<PathBuf> {
        self.roots().into_iter()
            .filter(|r| !matches!(r.access_override, Some(GalleryAccessState::Unreachable)) && !r.path.as_os_str().is_empty())
            .map(|r| r.path)
            .collect()
    }

    fn stage_dir<'a>(&'a self, folder: &'a FolderId, rel_dir: &'a str) -> GalleryFuture<'a, Result<Option<PathBuf>, GalleryBackendError>> {
        ready((|| {
            let dir = self.resolve_path(folder, rel_dir)?;
            fs::create_dir_all(&dir).map_err(|e| map_io_error(e, rel_dir))?;
            Ok(Some(dir))
        })())
    }

    fn publish_staged_path<'a>(
        &'a self,
        folder: &'a FolderId,
        staged_path: &'a Path,
        rel_path: &'a str,
        fingerprint: DestinationFingerprint,
    ) -> GalleryFuture<'a, Result<(StoreWriteMeta, bool), GalleryBackendError>> {
        ready((|| {
            let dst = self.resolve_path(folder, rel_path)?;
            if Self::has_icloud_placeholder(&dst) {
                return Err(GalleryBackendError::AlreadyExists(rel_path.to_owned()));
            }
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent).map_err(|e| map_io_error(e, rel_path))?;
            }
            match rename_no_replace(staged_path, &dst) {
                Ok(()) => {
                    if let Some(parent) = dst.parent() {
                        layer_core::atomic_file::sync_dir(parent)
                            .map_err(|msg| map_string_error(msg, rel_path))?;
                    }
                }
                Err(err) if is_cross_device(&err) => {
                    Self::copy_path_no_replace(staged_path, &dst, rel_path)?;
                    fs::remove_file(staged_path).map_err(|e| map_io_error(e, rel_path))?;
                }
                Err(err) => return Err(map_io_error(err, rel_path)),
            }
            let meta = fs::metadata(&dst).map_err(|e| map_io_error(e, rel_path))?;
            Ok((
                StoreWriteMeta {
                    fingerprint,
                    modified_ms: metadata_modified_ms(&meta),
                    bytes: meta.len(),
                    local_path: Some(dst),
                    actual_rel_path: None,
                },
                true,
            ))
        })())
    }

    fn set_added_folders(&self, folders: &[layer_ui::SavedAddedFolder]) -> Vec<(FolderId, String)> {
        let mut mounted = Vec::with_capacity(folders.len());
        let mut refreshed = Vec::new();
        for saved in folders {
            let kind = GalleryFolderKind::Added {
                label: saved.label.clone(),
                place: saved.place.clone(),
            };
            let entry = match self.resolve_added_token(&saved.token) {
                Ok(resolved) => {
                    if let Some(next_token) = resolved.refreshed_token
                        && !next_token.is_empty()
                        && next_token != saved.token
                    {
                        refreshed.push((saved.id.clone(), next_token));
                    }
                    MountedAddedRoot {
                        root: GalleryFolderRoot {
                            id: saved.id.clone(),
                            role: FolderRole::Custom,
                            kind,
                            path: resolved.path,
                            access_override: None,
                        },
                        _guard: resolved.guard,
                    }
                }
                Err(_) => MountedAddedRoot {
                    root: GalleryFolderRoot {
                        id: saved.id.clone(),
                        role: FolderRole::Custom,
                        kind,
                        path: PathBuf::new(),
                        access_override: Some(GalleryAccessState::Unreachable),
                    },
                    _guard: None,
                },
            };
            mounted.push(entry);
        }
        if let Ok(mut guard) = self.added_roots.write() {
            *guard = mounted;
        }
        refreshed
    }

    fn is_primary_folder_token(&self, token: &str) -> bool {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return false;
        }
        let candidate = Path::new(trimmed);
        self.roots.read().ok().is_some_and(|roots| {
            roots
                .iter()
                .any(|root| root.role != FolderRole::Custom && !root.path.as_os_str().is_empty() && root.path == candidate)
        })
    }
}

#[cfg(windows)]
fn hide_folder(path: &Path) {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileAttributesW(path: *const u16) -> u32;
        fn SetFileAttributesW(path: *const u16, attrs: u32) -> i32;
    }
    const INVALID_FILE_ATTRIBUTES: u32 = u32::MAX;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x0000_0002;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let attrs = unsafe { GetFileAttributesW(wide.as_ptr()) };
    if attrs != INVALID_FILE_ATTRIBUTES && attrs & FILE_ATTRIBUTE_HIDDEN == 0 {
        unsafe { SetFileAttributesW(wide.as_ptr(), attrs | FILE_ATTRIBUTE_HIDDEN) };
    }
}

#[cfg(not(windows))]
fn hide_folder(_path: &Path) {}

pub type NativeGalleryBackend = FolderGallery<FsStore>;

impl NativeGalleryBackend {
    pub fn new(roots: Vec<GalleryFolderRoot>, thumbnails: ThumbnailCache) -> Self {
        FolderGallery::with_cache(FsStore::new(roots), thumbnails)
    }
    pub fn with_added_resolver(mut self, resolver: AddedFolderResolver) -> Self {
        self.store_mut().added_resolver = Some(resolver);
        self
    }
    pub fn with_cloud_probe(mut self, probe: CloudStateProbe) -> Self { self.store_mut().cloud_probe = Some(probe); self }
    pub fn with_download_starter(mut self, starter: DownloadStarter) -> Self { self.store_mut().download_starter = Some(starter); self }
    pub fn with_trash_root(mut self, root: PathBuf) -> Self { self.store_mut().trash_root = Some(root); self }
    pub fn set_roots(&self, roots: Vec<GalleryFolderRoot>) { self.store().set_roots(roots); }
    pub fn roots(&self) -> Vec<GalleryFolderRoot> { self.store().roots() }
}

fn metadata_modified_ms(meta: &fs::Metadata) -> u64 {
    meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis().min(u64::MAX as u128) as u64)
}

fn metadata_modified_ns(meta: &fs::Metadata) -> u64 {
    meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos() as u64)
}

fn map_publish_error(
    error: AtomicPublishError,
    name: &str,
    attempted: Option<&DestinationFingerprint>,
) -> GalleryBackendError {
    match error {
        AtomicPublishError::AlreadyExists => GalleryBackendError::AlreadyExists(name.to_owned()),
        AtomicPublishError::Io(err) => map_io_error(err, name),
        AtomicPublishError::SyncDir(detail) => match attempted {
            Some(fp) => GalleryBackendError::Unverified { attempted: fp.clone(), detail },
            None => map_string_error(detail, name),
        },
        AtomicPublishError::Other(msg) => map_string_error(msg, name),
    }
}

fn map_io_error(error: std::io::Error, name: &str) -> GalleryBackendError {
    if error.kind() == ErrorKind::StorageFull || matches!(error.raw_os_error(), Some(28 | 112 | 122)) {
        return GalleryBackendError::DiskFull { name: name.to_owned(), detail: error.to_string() };
    }
    match error.kind() {
        ErrorKind::NotFound => GalleryBackendError::NotFound(error.to_string()),
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => GalleryBackendError::ReadOnly(error.to_string()),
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

pub(crate) fn is_cross_device(error: &std::io::Error) -> bool {
    if error.kind() == ErrorKind::AlreadyExists {
        return false;
    }
    #[cfg(unix)]
    {
        const UNIX_EXDEV: i32 = 18;
        error.kind() == ErrorKind::CrossesDevices
            || error.raw_os_error() == Some(UNIX_EXDEV)
    }
    #[cfg(windows)]
    {
        const ERROR_NOT_SAME_DEVICE: i32 = 17;
        error.kind() == ErrorKind::CrossesDevices
            || error.raw_os_error() == Some(ERROR_NOT_SAME_DEVICE)
    }
    #[cfg(not(any(unix, windows)))]
    {
        error.kind() == ErrorKind::CrossesDevices
    }
}

fn nearest_existing_ancestor_dir(path: &Path) -> Option<&Path> {
    let mut cursor = path.parent();
    while let Some(ancestor) = cursor {
        let candidate = if ancestor.as_os_str().is_empty() {
            Path::new(".")
        } else {
            ancestor
        };
        match fs::metadata(candidate) {
            Ok(meta) if meta.is_dir() => return Some(candidate),
            Ok(_) => return None,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                if fs::symlink_metadata(candidate).is_ok() {
                    return None;
                }
            }
            Err(_) => return None,
        }
        if ancestor.as_os_str().is_empty() {
            break;
        }
        cursor = ancestor.parent();
    }
    None
}
