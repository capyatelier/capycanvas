use crate::recovery::{ClaimedWindow, ListCheck, Notice, OpenFailure, Opened, Opening, Pending, RecoverySession, RecoveryWindow, SessionLayout, SweepHost, SweepOutcome, UnclaimedHeads, WindowHost, claim_marked, sweep_copy};
use crate::session_stores::SessionStores;
use layer_core::authored::PortableId;
use layer_core::package::{session_store::{AtomicReplaceError, OwnerLock, SessionStore, StoreHint, SweepClaim, check_store_key, claim_sweep_path, create_directory, holds_checkpoint,
    import_session_directories_waiting, restore_error, set_restore_error, store_hint, sync_directory}, store_io::NativeTransport};
use layer_ui::session_recovery::{ClaimedManifest, MAX_SESSION_DRAWINGS, SessionDrawing, SessionManifest, SessionReadError, away::{AWAY_FOLDER, AwayList}};
use std::{collections::{BTreeMap, BTreeSet}, ffi::OsStr, path::{Component, Path, PathBuf}, sync::Arc, time::UNIX_EPOCH};

const SET_ASIDE: &str = "preserved-";

fn window_key(layout: SessionLayout, entry: &std::fs::DirEntry) -> Option<String> {
    let name = entry.file_name().into_string().ok().filter(|name| !name.starts_with(SET_ASIDE))?;
    if !layout.per_window { return name.strip_suffix(layout.manifest).filter(|key| !key.is_empty()).map(str::to_owned); }
    let listed = entry.file_type().is_ok_and(|kind| kind.is_dir())
        && std::fs::symlink_metadata(entry.path().join(layout.manifest)).map_or_else(|error| error.kind() != std::io::ErrorKind::NotFound, |_| true);
    listed.then_some(name)
}

fn listed_file(path: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(true),
        Ok(_) => Err(format!("{} is not a regular file", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

fn store_heads(folder: &Path, skip: &BTreeSet<String>) -> Result<Vec<(String, StoreHint)>, String> {
    let mut heads = Vec::new();
    for entry in std::fs::read_dir(folder).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.file_type().map_err(|e| e.to_string())?.is_dir() { continue; }
        let Some(key) = entry.file_name().to_str().map(str::to_owned) else { continue };
        if check_store_key(&key).is_err() || skip.contains(&key) { continue; }
        heads.push((key, store_hint(&entry.path()).unwrap_or(StoreHint::Keep)));
    }
    heads.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(heads)
}

fn check_window_name(key: &str) -> Result<(), String> {
    let mut parts = Path::new(key).components();
    match (parts.next(), parts.next()) {
        (Some(Component::Normal(part)), None) if part == OsStr::new(key) => Ok(()),
        _ => Err(format!("{key:?} is not a saved window name")),
    }
}

pub trait SessionStorage {
    type Lease;
    type Scan;
    type ListGate;
    fn scan(&self) -> Result<Self::Scan, String>;
    fn windows(&self, scan: &Self::Scan) -> Result<Vec<String>, String>;
    fn claim(&self, scan: &Self::Scan, key: &str) -> Result<Option<Self::Lease>, String>;
    fn create(&self, key: &str) -> Result<Self::Lease, String>;
    fn key<'a>(&self, lease: &'a Self::Lease) -> &'a str;
    fn location(&self, key: &str) -> PathBuf;
    fn skipped_at_import(&self) -> Vec<Notice>;
    fn set_aside_lists(&self) -> Vec<Notice>;
    fn discard_set_aside(&self, list: &Path) -> Result<(), String>;
    fn read_claimed(&self, lease: &Self::Lease) -> Result<ClaimedManifest, String>;
    fn publish(&self, lease: &Self::Lease, manifest: &SessionManifest) -> Result<(), AtomicReplaceError>;
    fn stores(&self, lease: &Self::Lease) -> Result<SessionStores, String>;
    fn unlisted_heads(&self, lease: &Self::Lease, skip: &BTreeSet<String>) -> Result<Vec<(String, StoreHint)>, String>;
    fn claim_for_sweep(&self, lease: &Self::Lease, key: &str) -> Result<SweepClaim, String>;
    fn acquire_list_gate(&self, lease: &Self::Lease) -> Result<Option<Self::ListGate>, String>;
    fn confirmed_list_names(&self, lease: &Self::Lease, gate: &Self::ListGate, strict: bool) -> Result<ListCheck, String>;
    fn unclaimed_heads(&self, _own: &Self::Lease) -> Result<UnclaimedHeads, String> { Ok(Vec::new()) }
    fn claim_unclaimed(&self, _window: &str) -> Result<Option<Self::Lease>, String> { Ok(None) }
    fn restore_cause(&self, lease: &Self::Lease, drawing: &str) -> Result<Option<String>, String>;
    fn record_restore_cause(&self, lease: &Self::Lease, drawing: &str, cause: Option<&str>) -> Result<(), String>;
}

pub type Claim<O> = Arc<dyn Fn(&Path) -> Result<Option<O>, String> + Send + Sync>;

struct NativeRoot { packed: PathBuf, registry: PathBuf, layout: SessionLayout }

impl NativeRoot {
    fn gate(&self) -> Result<OwnerLock, String> {
        OwnerLock::wait(&self.packed.join(".gc.lock"))
    }

    fn shared_gate(&self) -> Result<Option<OwnerLock>, String> {
        (!self.layout.per_window).then(|| self.gate()).transpose()
    }

    fn outside(&self) -> Result<&Path, String> { self.packed.parent().ok_or_else(|| "Saved sessions have no folder".into()) }

    fn put_away(&self, window: &str, gate_held: bool) -> Result<BTreeSet<String>, String> {
        let _reading = (!gate_held && self.layout.per_window).then(|| self.gate()).transpose()?;
        let list = AwayList::storage(Arc::new(NativeTransport::new(self.outside()?.join(AWAY_FOLDER))));
        pollster::block_on(async { list.confirm().await?; AwayList::read(&list).await })
            .and_then(|list| list.names(self.layout.per_window.then_some(window)))
            .map_err(|error| format!("Drawings that were put away are kept: {error}"))
    }
}

static UNCONFIRMED: std::sync::Mutex<BTreeMap<(PathBuf, String), BTreeSet<String>>> = std::sync::Mutex::new(BTreeMap::new());

fn unconfirmed_lists() -> std::sync::MutexGuard<'static, BTreeMap<(PathBuf, String), BTreeSet<String>>> {
    UNCONFIRMED.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn confirm_list(registry: &Path, key: &str, unconfirmed: Option<BTreeSet<String>>) {
    let mut lists = unconfirmed_lists();
    let list = (registry.to_path_buf(), key.to_owned());
    match unconfirmed {
        Some(named) => lists.entry(list).or_default().extend(named),
        None => { lists.remove(&list); }
    }
}

fn named(manifest: Option<&SessionManifest>) -> BTreeSet<String> {
    manifest.into_iter().flat_map(|manifest| manifest.drawings.iter().map(|drawing| drawing.key.clone())).collect()
}

struct NativeWindow<O> { root: Arc<NativeRoot>, key: String, manifest: PathBuf, stores: PathBuf, _owner: O, unclaimed: Option<OwnerLock> }

impl NativeRoot {
    fn saved_names(&self, window: &str, stores: &Path, manifest: &Path, set_aside_refuses: bool) -> Result<BTreeSet<String>, String> {
        let NativeRoot { packed, registry, layout } = self;
        let unknown = |path: &Path, cause: &str| format!("Drawings that {} may name are kept: {cause}", path.display());
        let unconfirmed = unconfirmed_lists();
        let mut roots = unconfirmed.iter()
            .filter(|((root, key), _)| root == registry && !layout.per_window && key != window)
            .flat_map(|(_, named)| named.iter().cloned()).collect::<BTreeSet<_>>();
        let mut lists = Vec::new();
        let folders = if layout.per_window { vec![stores] } else { packed.parent().into_iter().chain([packed.as_path()]).collect() };
        for folder in folders {
            for entry in std::fs::read_dir(folder).map_err(|error| unknown(folder, &error.to_string()))? {
                let entry = entry.map_err(|error| unknown(folder, &error.to_string()))?;
                let (path, name) = (entry.path(), entry.file_name());
                let label = name.to_string_lossy();
                if set_aside_refuses && folder == packed.as_path() && label.starts_with(SET_ASIDE) && !label.ends_with(".lock") { return Err(unknown(&path, "the list was set aside")); }
                if layout.per_window || Path::new(&name).extension() != Some(OsStr::new("json")) || label.starts_with(SET_ASIDE) || path == manifest { continue; }
                if !entry.file_type().map_err(|error| unknown(&path, &error.to_string()))?.is_file() { return Err(unknown(&path, "the list is not a file")); }
                lists.push(path);
            }
        }
        if layout.per_window {
            for entry in std::fs::read_dir(stores).map_err(|error| unknown(stores, &error.to_string()))? {
                let path = entry.map_err(|error| unknown(stores, &error.to_string()))?.path();
                let label = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                if set_aside_refuses && label.starts_with(SET_ASIDE) && !label.ends_with(".lock") { return Err(unknown(&path, "the list was set aside")); }
            }
        }
        for list in lists {
            let saved = SessionManifest::read(&list).map_err(|error| unknown(&list, &error.to_string()))?;
            roots.extend(saved.into_iter().flat_map(|saved| saved.drawings).map(|drawing| drawing.key));
        }
        drop(unconfirmed);
        roots.extend(self.put_away(window, true)?);
        Ok(roots)
    }
}

pub struct NativeLease<O>(Arc<NativeWindow<O>>);

pub struct NativeScan { root: Arc<NativeRoot>, _gate: Option<OwnerLock> }

pub struct NativeSessionStorage<O = OwnerLock> { root: Arc<NativeRoot>, claim: Claim<O>, skipped: Vec<(PathBuf, String)> }

impl NativeSessionStorage<OwnerLock> {
    pub fn open(sessions: &Path, layout: SessionLayout) -> Result<Self, String> {
        Self::with_claim(sessions, layout, Arc::new(|path: &Path| OwnerLock::claim(path)))
    }
}

impl<O: Send + Sync + 'static> NativeSessionStorage<O> {
    pub fn with_claim(sessions: &Path, layout: SessionLayout, claim: Claim<O>) -> Result<Self, String> {
        let (packed, skipped) = import_session_directories_waiting(sessions, layout.manifest, layout.lock, |path| claim(path))?;
        create_directory(&packed)?;
        let registry = std::fs::canonicalize(&packed).map_err(|error| error.to_string())?;
        Ok(Self { root: Arc::new(NativeRoot { packed, registry, layout }), claim, skipped })
    }

    pub fn packed(&self) -> &Path { &self.root.packed }
    pub fn layout(&self) -> SessionLayout { self.root.layout }

    fn owns<'a>(&self, lease: &'a NativeLease<O>) -> Result<&'a NativeWindow<O>, String> {
        if Arc::ptr_eq(&self.root, &lease.0.root) { Ok(&lease.0) } else { Err("This window belongs to another session storage".into()) }
    }

    fn scanned(&self, scan: &NativeScan) -> Result<(), String> {
        if Arc::ptr_eq(&self.root, &scan.root) { Ok(()) } else { Err("This scan belongs to another session storage".into()) }
    }

    fn lease(&self, key: &str, owner: O, unclaimed: Option<OwnerLock>) -> NativeLease<O> {
        let NativeRoot { packed, layout, .. } = &*self.root;
        NativeLease(Arc::new(NativeWindow {
            root: self.root.clone(), key: key.to_owned(), manifest: layout.manifest_path(packed, key), stores: layout.stores_path(packed, key), _owner: owner, unclaimed,
        }))
    }

    fn quarantine(&self, window: &NativeWindow<O>, keep: &BTreeSet<String>) -> Result<PathBuf, String> {
        let kept = if self.root.layout.per_window {
            set_aside_window(&self.root, &window.stores, &window.manifest, keep)?
        } else {
            set_aside_listed(&window.manifest)?
        };
        self.rebuild_set_aside().ok();
        Ok(kept)
    }

    fn take_released_set_aside(&self, window: &NativeWindow<O>, saved: Option<&SessionManifest>) -> Result<(), String> {
        let lists = std::fs::read_dir(&window.stores).map_err(|e| e.to_string())?.flatten().map(|entry| entry.path())
            .filter(|path| path.is_file() && path.file_name().and_then(OsStr::to_str).is_some_and(|name| name.starts_with(SET_ASIDE) && !name.ends_with(".lock")))
            .collect::<Vec<_>>();
        for list in &lists { set_aside_window(&self.root, &window.stores, list, &named(saved))?; }
        if !lists.is_empty() { self.rebuild_set_aside()?; }
        Ok(())
    }

    fn rebuild_set_aside(&self) -> Result<(), String> {
        let NativeRoot { packed, layout, .. } = &*self.root;
        if !layout.per_window {
            if self.set_aside_lists().is_empty() { return Ok(()); }
            let named = self.root.saved_names("", packed, packed, false)?;
            let (found, error) = checkpoints(packed)?;
            self.offer(found.into_iter().filter(|drawing| !named.contains(drawing)).collect(), None)?;
            return error.map_or(Ok(()), Err);
        }
        let mut first_error = None;
        for (folder, lists) in released_set_asides(packed, layout) {
            let Ok(Some(_owner)) = (self.claim)(&folder.join(layout.lock)) else { continue };
            if lists.is_empty() {
                let (found, error) = checkpoints(&folder)?;
                if let Some(error) = error { first_error.get_or_insert(error); }
                if let Err(error) = self.offer(found, Some(&folder)) { first_error.get_or_insert(error); }
            }
            for list in &lists { set_aside_window(&self.root, &folder, list, &BTreeSet::new())?; }
        }
        for folder in set_aside_folders(self.root.outside()?, layout) {
            let (found, error) = checkpoints(&folder)?;
            if let Some(error) = error { first_error.get_or_insert(error); }
            if let Err(error) = self.offer(found, Some(&folder)) { first_error.get_or_insert(error); }
        }
        first_error.map_or(Ok(()), Err)
    }

    fn offer(&self, drawings: Vec<String>, from: Option<&Path>) -> Result<(), String> {
        let mut first_error = None;
        for keys in drawings.chunks(MAX_SESSION_DRAWINGS) {
            let lease = self.create(&PortableId::random().to_string())?;
            let window = &lease.0;
            let drawings = keys.iter().zip(1..).map(|(key, id)| SessionDrawing { id, key: key.clone() }).collect::<Vec<_>>();
            let mut list = SessionManifest::default().reconcile(drawings, 1, false)?;
            list.blocked = list.drawings.iter().map(|drawing| drawing.id).collect();
            list.publish_checked(&window.manifest).map_err(|failure| failure.error)?;
            let Some(folder) = from else { continue };
            for drawing in list.drawings.clone() {
                if let Err(error) = std::fs::rename(folder.join(&drawing.key), window.stores.join(&drawing.key)) {
                    first_error.get_or_insert_with(|| error.to_string());
                    list = list.remove(drawing.id)?;
                }
            }
            sync_directory(folder)?;
            sync_directory(&window.stores)?;
            list.publish_checked(&window.manifest).map_err(|failure| failure.error)?;
        }
        first_error.map_or(Ok(()), Err)
    }

    fn publish_with(&self, lease: &NativeLease<O>, manifest: &SessionManifest, replace: impl FnOnce(&SessionManifest, &Path) -> Result<(), AtomicReplaceError>) -> Result<(), AtomicReplaceError> {
        let window = self.owns(lease)?;
        let _gate = self.root.shared_gate()?;
        let previous = if listed_file(&window.manifest)? { SessionManifest::read(&window.manifest) } else { Ok(None) };
        if let Err(SessionReadError::Invalid(error)) = &previous {
            confirm_list(&self.root.registry, &window.key, Some(named(Some(manifest))));
            let kept = self.quarantine(window, &named(Some(manifest)))?;
            return Err(format!("{error}\nThe saved drawing list was set aside at {}", kept.display()).into());
        }
        let unconfirmed = named(previous.as_ref().ok().and_then(Option::as_ref)).into_iter().chain(named(Some(manifest))).collect();
        confirm_list(&self.root.registry, &window.key, Some(unconfirmed));
        let published = replace(manifest, &window.manifest);
        if published.is_ok() { confirm_list(&self.root.registry, &window.key, None); }
        published
    }

    fn store(&self, lease: &NativeLease<O>, drawing: &str) -> Result<PathBuf, String> {
        check_store_key(drawing)?;
        Ok(self.owns(lease)?.stores.join(drawing))
    }
}

fn set_aside_window(root: &NativeRoot, window: &Path, list: &Path, keep: &BTreeSet<String>) -> Result<PathBuf, String> {
    let outside = root.outside()?;
    let keep = keep | &root.put_away(&window.file_name().ok_or("A saved window has no name")?.to_string_lossy(), false)?;
    let (mut to_move, mut to_unretire) = (Vec::new(), Vec::new());
    for entry in std::fs::read_dir(window).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.file_type().map_err(|e| e.to_string())?.is_dir() { continue; }
        if entry.file_name().to_str().is_some_and(|name| keep.contains(name)) {
            to_unretire.push(entry.path());
            continue;
        }
        if listed_file(&entry.path().join(".retired"))? || matches!(store_hint(&entry.path())?, StoreHint::Saved { .. } | StoreHint::Discarded { .. } | StoreHint::Unneeded) { continue; }
        to_move.push(entry.path());
    }
    for path in to_unretire {
        match std::fs::remove_file(path.join(".retiring")) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.to_string()),
            _ => sync_directory(&path)?,
        }
    }
    let folder = outside.join(format!("{SET_ASIDE}{}", PortableId::random()));
    create_directory(&folder)?;
    for path in to_move {
        std::fs::rename(&path, folder.join(path.file_name().unwrap())).map_err(|e| e.to_string())?;
    }
    let kept = folder.join(format!("{SET_ASIDE}{}", list.file_name().and_then(OsStr::to_str).ok_or("A saved window list has no name")?));
    std::fs::rename(list, &kept).map_err(|e| e.to_string())?;
    sync_directory(&folder)?;
    sync_directory(window)?;
    sync_directory(outside)?;
    Ok(kept)
}

fn checkpoints(folder: &Path) -> Result<(Vec<String>, Option<String>), String> {
    let (mut drawings, mut first_error) = (Vec::new(), None);
    for entry in std::fs::read_dir(folder).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        let Some(key) = path.file_name().and_then(OsStr::to_str) else { continue };
        if key.starts_with(SET_ASIDE) || check_store_key(key).is_err() { continue; }
        match holds_checkpoint(&path) {
            Ok(true) => drawings.push(key.to_owned()),
            Ok(false) => {}
            Err(error) => { first_error.get_or_insert(error); }
        }
    }
    drawings.sort();
    Ok((drawings, first_error))
}

fn set_aside_name(path: &Path) -> bool {
    path.file_name().and_then(OsStr::to_str).is_some_and(|name| name.starts_with(SET_ASIDE) && !name.ends_with(".lock"))
}

fn released_set_asides(packed: &Path, layout: &SessionLayout) -> Vec<(PathBuf, Vec<PathBuf>)> {
    std::fs::read_dir(packed).into_iter().flatten().flatten().map(|entry| entry.path()).filter(|path| path.is_dir()).filter_map(|folder| {
        if set_aside_name(&folder) { return Some((folder, Vec::new())); }
        let lists = std::fs::read_dir(&folder).into_iter().flatten().flatten().map(|entry| entry.path())
            .filter(|path| path.is_file() && set_aside_name(path)).collect::<Vec<_>>();
        (!lists.is_empty() && !folder.join(layout.manifest).exists()).then_some((folder, lists))
    }).collect()
}

fn set_aside_folders(folder: &Path, layout: &SessionLayout) -> Vec<PathBuf> {
    std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path())
        .filter(|path| path.is_dir() && path.file_name().and_then(OsStr::to_str).is_some_and(|name| name.starts_with(SET_ASIDE))
            && (layout.per_window || path.extension() == Some(OsStr::new("json"))))
        .collect()
}

fn set_aside_listed(list: &Path) -> Result<PathBuf, String> {
    let parent = list.parent().ok_or("A saved window list has no folder")?;
    let folder = parent.join(format!("{SET_ASIDE}{}.json", PortableId::random()));
    create_directory(&folder)?;
    let kept = folder.join(format!("{SET_ASIDE}{}", list.file_name().and_then(OsStr::to_str).ok_or("A saved window list has no name")?));
    std::fs::rename(list, &kept).map_err(|e| e.to_string())?;
    sync_directory(&folder)?;
    sync_directory(parent)?;
    Ok(kept)
}

fn remove_retired_shell(path: &Path) {
    let entries = std::fs::read_dir(path).into_iter().flatten().flatten().collect::<Vec<_>>();
    if entries.iter().all(|entry| entry.file_name().to_str().is_some_and(|name| matches!(name, ".retired" | ".lock"))) {
        for name in [".retired", ".lock"] { let _ = std::fs::remove_file(path.join(name)); }
        let _ = std::fs::remove_dir(path);
    }
}

impl<O: Send + Sync + 'static> SessionStorage for NativeSessionStorage<O> {
    type Lease = NativeLease<O>;
    type Scan = NativeScan;
    type ListGate = Option<OwnerLock>;

    fn scan(&self) -> Result<NativeScan, String> {
        let scan = NativeScan { root: self.root.clone(), _gate: self.root.shared_gate()? };
        self.rebuild_set_aside().ok();
        Ok(scan)
    }

    fn windows(&self, scan: &NativeScan) -> Result<Vec<String>, String> {
        self.scanned(scan)?;
        let NativeRoot { packed, layout, .. } = &*self.root;
        let mut windows = Vec::new();
        for entry in std::fs::read_dir(packed).map_err(|e| e.to_string())? {
            let Some(key) = window_key(*layout, &entry.map_err(|e| e.to_string())?) else { continue };
            let modified = std::fs::metadata(layout.manifest_path(packed, &key)).and_then(|metadata| metadata.modified()).unwrap_or(UNIX_EPOCH);
            windows.push((std::cmp::Reverse(modified), key));
        }
        windows.sort();
        Ok(windows.into_iter().map(|(_, key)| key).collect())
    }

    fn claim(&self, scan: &NativeScan, key: &str) -> Result<Option<Self::Lease>, String> {
        self.scanned(scan)?;
        check_window_name(key)?;
        let lock = self.root.layout.lock_path(&self.root.packed, key);
        let _sweeping = self.root.layout.per_window.then(|| self.root.gate()).transpose()?;
        let owner = (self.claim)(&lock).map_err(|error| format!("{}: {error}", lock.display()))?;
        Ok(owner.map(|owner| self.lease(key, owner, None)))
    }

    fn create(&self, key: &str) -> Result<Self::Lease, String> {
        check_window_name(key)?;
        let NativeRoot { packed, layout, .. } = &*self.root;
        if layout.per_window { create_directory(&layout.stores_path(packed, key))?; }
        let owner = (self.claim)(&layout.lock_path(packed, key))?.ok_or("Session storage is already open")?;
        Ok(self.lease(key, owner, None))
    }

    fn key<'a>(&self, lease: &'a Self::Lease) -> &'a str { &lease.0.key }

    fn location(&self, key: &str) -> PathBuf { self.root.layout.manifest_path(&self.root.packed, key) }

    fn skipped_at_import(&self) -> Vec<Notice> {
        self.skipped.iter().map(|(path, error)| Notice { path: path.clone(), error: error.clone() }).collect()
    }

    fn set_aside_lists(&self) -> Vec<Notice> {
        let NativeRoot { packed, layout, .. } = &*self.root;
        let Some(folder) = (if layout.per_window { packed.parent() } else { Some(packed.as_path()) }) else { return Vec::new() };
        let released = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()).filter(|path| !layout.per_window && set_aside_name(path) && path.is_file());
        let mut lists = set_aside_folders(folder, layout).into_iter()
            .flat_map(|aside| std::fs::read_dir(aside).into_iter().flatten().flatten().map(|entry| entry.path()).filter(|path| set_aside_name(path) && path.is_file()))
            .chain(released)
            .map(|path| Notice { error: SessionManifest::read(&path).err().map(|error| error.to_string()).unwrap_or_default(), path })
            .collect::<Vec<_>>();
        lists.sort_by(|a, b| a.path.cmp(&b.path));
        lists
    }

    fn discard_set_aside(&self, list: &Path) -> Result<(), String> {
        let _gate = self.root.shared_gate()?;
        if !self.set_aside_lists().iter().any(|notice| notice.path == list) { return Err(format!("{} is not a set-aside list", list.display())); }
        self.rebuild_set_aside()?;
        let folder = list.parent().ok_or("A set-aside list has no folder")?;
        std::fs::remove_file(list).map_err(|e| e.to_string())?;
        sync_directory(folder)?;
        if !folder.file_name().and_then(OsStr::to_str).is_some_and(|name| name.starts_with(SET_ASIDE)) { return Ok(()); }
        let other_list = std::fs::read_dir(folder).map_err(|e| e.to_string())?.flatten()
            .any(|entry| entry.path().is_file() && set_aside_name(&entry.path()));
        if other_list { return Ok(()); }
        for entry in std::fs::read_dir(folder).map_err(|e| e.to_string())? {
            let path = entry.map_err(|e| e.to_string())?.path();
            if !path.is_dir() { continue; }
            let deleted = match claim_sweep_path(&path)? {
                SweepClaim::Claimed(store) if pollster::block_on(store.is_deletable())? => { pollster::block_on(store.destroy())?; true }
                _ => false,
            };
            if deleted || path.join(".retired").is_file() { remove_retired_shell(&path); }
        }
        if std::fs::read_dir(folder).map_err(|e| e.to_string())?.next().is_none() { std::fs::remove_dir(folder).map_err(|e| e.to_string())?; }
        sync_directory(folder.parent().ok_or("A set-aside folder has no parent")?)
    }

    fn read_claimed(&self, lease: &Self::Lease) -> Result<ClaimedManifest, String> {
        let window = self.owns(lease)?;
        if !listed_file(&window.manifest)? { return Ok(ClaimedManifest::Missing); }
        match SessionManifest::read(&window.manifest) {
            Ok(saved) => {
                if self.root.layout.per_window { self.take_released_set_aside(window, saved.as_ref()).ok(); }
                if saved.is_some() { sync_directory(if self.root.layout.per_window { &window.stores } else { &self.root.packed })?; }
                Ok(saved.map_or(ClaimedManifest::Missing, ClaimedManifest::Ready))
            }
            Err(SessionReadError::Invalid(error)) => Ok(ClaimedManifest::SetAside { error, preserved: self.quarantine(window, &BTreeSet::new())? }),
            Err(error) => Err(format!("{}: {error}", window.manifest.display())),
        }
    }

    fn publish(&self, lease: &Self::Lease, manifest: &SessionManifest) -> Result<(), AtomicReplaceError> {
        self.publish_with(lease, manifest, |manifest, path| manifest.publish_checked(path))
    }

    fn stores(&self, lease: &Self::Lease) -> Result<SessionStores, String> {
        let window = self.owns(lease)?;
        SessionStores::native(window.stores.clone(), Arc::new(|| {})).holding(lease.0.clone())
    }

    fn unlisted_heads(&self, lease: &Self::Lease, skip: &BTreeSet<String>) -> Result<Vec<(String, StoreHint)>, String> {
        store_heads(&self.owns(lease)?.stores, skip)
    }

    fn unclaimed_heads(&self, own: &Self::Lease) -> Result<UnclaimedHeads, String> {
        let NativeRoot { packed, layout, .. } = &*self.root;
        let mut heads = Vec::new();
        if !layout.per_window { return Ok(heads); }
        for entry in std::fs::read_dir(packed).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let Some(window) = entry.file_name().into_string().ok().filter(|name| *name != own.0.key && !name.starts_with(SET_ASIDE)) else { continue };
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) { continue; }
            heads.extend(store_heads(&entry.path(), &BTreeSet::new()).unwrap_or_default().into_iter().map(|(key, hint)| (window.clone(), key, hint)));
        }
        Ok(heads)
    }

    fn claim_unclaimed(&self, window: &str) -> Result<Option<Self::Lease>, String> {
        check_window_name(window)?;
        let gate = self.root.gate()?;
        let owner = (self.claim)(&self.root.layout.lock_path(&self.root.packed, window))?;
        Ok(owner.map(|owner| self.lease(window, owner, Some(gate))))
    }

    fn claim_for_sweep(&self, lease: &Self::Lease, key: &str) -> Result<SweepClaim, String> {
        claim_sweep_path(&self.owns(lease)?.stores.join(key))
    }

    fn acquire_list_gate(&self, lease: &Self::Lease) -> Result<Option<Self::ListGate>, String> {
        let window = self.owns(lease)?;
        window.unclaimed.is_none().then(|| window.root.gate()).transpose().map(Some)
    }

    fn confirmed_list_names(&self, lease: &Self::Lease, _gate: &Self::ListGate, strict: bool) -> Result<ListCheck, String> {
        let window = self.owns(lease)?;
        sync_directory(if window.root.layout.per_window { &window.stores } else { &window.root.packed })?;
        let mut names = window.root.saved_names(&window.key, &window.stores, &window.manifest, strict)?;
        if window.unclaimed.is_some() && listed_file(&window.manifest)? {
            names.extend(named(SessionManifest::read(&window.manifest).map_err(|error| format!("{}: {error}", window.manifest.display()))?.as_ref()));
        }
        Ok(ListCheck::Names(names))
    }

    fn restore_cause(&self, lease: &Self::Lease, drawing: &str) -> Result<Option<String>, String> {
        restore_error(&self.store(lease, drawing)?)
    }

    fn record_restore_cause(&self, lease: &Self::Lease, drawing: &str, cause: Option<&str>) -> Result<(), String> {
        set_restore_error(&self.store(lease, drawing)?, cause)
    }
}

pub struct NativeHost<S: SessionStorage> { storage: S, lease: S::Lease, stores: SessionStores }
fn ready<'a, T: 'a>(value: T) -> Pending<'a, T> { Box::pin(std::future::ready(value)) }

struct LeasedWindow<'a, S: SessionStorage>(&'a S, &'a S::Lease);

impl<S: SessionStorage> SweepHost for LeasedWindow<'_, S> where S::ListGate: Send {
    type SweepClaim = SessionStore;
    type ListGate = S::ListGate;
    fn claim_for_sweep<'a>(&'a self, key: &'a str) -> Pending<'a, Result<SweepClaim, String>> { ready(self.0.claim_for_sweep(self.1, key)) }
    fn acquire_list_gate<'a>(&'a self) -> Pending<'a, Result<Option<S::ListGate>, String>> { ready(self.0.acquire_list_gate(self.1)) }
    fn confirmed_list_names<'a>(&'a self, gate: &'a S::ListGate, strict: bool) -> Pending<'a, Result<ListCheck, String>> {
        ready(self.0.confirmed_list_names(self.1, gate, strict))
    }
}

impl<S: SessionStorage> SweepHost for NativeHost<S> where S::ListGate: Send {
    type SweepClaim = SessionStore;
    type ListGate = S::ListGate;
    fn claim_for_sweep<'a>(&'a self, key: &'a str) -> Pending<'a, Result<SweepClaim, String>> { ready(self.storage.claim_for_sweep(&self.lease, key)) }
    fn acquire_list_gate<'a>(&'a self) -> Pending<'a, Result<Option<S::ListGate>, String>> { ready(self.storage.acquire_list_gate(&self.lease)) }
    fn confirmed_list_names<'a>(&'a self, gate: &'a S::ListGate, strict: bool) -> Pending<'a, Result<ListCheck, String>> {
        ready(self.storage.confirmed_list_names(&self.lease, gate, strict))
    }
}

impl<S: SessionStorage + Send> WindowHost for NativeHost<S> where S::Lease: Send, S::ListGate: Send {
    type Guard = ();
    type Copies = SessionStores;
    fn copies(&self) -> &SessionStores { &self.stores }
    fn acquire_guard<'a>(&'a self, _key: &'a str) -> Pending<'a, Result<Option<()>, String>> { ready(Ok(Some(()))) }
    fn write_list<'a>(&'a self, manifest: &'a SessionManifest) -> Pending<'a, Result<(), String>> { ready(self.storage.publish(&self.lease, manifest).map_err(|f| f.error)) }
    fn set_restore_cause(&self, key: &str, cause: Option<&str>) -> Result<(), String> { self.storage.record_restore_cause(&self.lease, key, cause) }
    fn unlisted_heads<'a>(&'a self, skip: &'a BTreeSet<String>) -> Pending<'a, Result<Vec<(String, StoreHint)>, String>> {
        ready(self.storage.unlisted_heads(&self.lease, skip))
    }
    fn unclaimed_heads(&self) -> Pending<'_, Result<UnclaimedHeads, String>> { ready(self.storage.unclaimed_heads(&self.lease)) }
    fn sweep_unclaimed<'a>(&'a self, window: &'a str, key: &'a str) -> Pending<'a, Result<SweepOutcome, String>> {
        Box::pin(async move {
            let Some(lease) = self.storage.claim_unclaimed(window)? else { return Ok(SweepOutcome::Busy) };
            sweep_copy(&LeasedWindow(&self.storage, &lease), key, &BTreeSet::new()).await
        })
    }
    fn claim_unclaimed<'a>(&'a self, window: &'a str, key: &'a str, mark: &'a StoreHint) -> Pending<'a, Result<Option<SessionStore>, String>> {
        Box::pin(async move {
            let Some(lease) = self.storage.claim_unclaimed(window)? else { return Ok(None) };
            claim_marked(&LeasedWindow(&self.storage, &lease), key, mark).await
        })
    }
    fn discard_set_aside<'a>(&'a self, list: &'a Path) -> Pending<'a, Result<(), String>> { ready(self.storage.discard_set_aside(list)) }
}

fn claim_native<S: SessionStorage>(storage: &S, opening: &mut Opening) -> Result<(S::Lease, SessionManifest), String> {
    let (mut claimed, mut spare, mut seen) = (None, None, BTreeSet::new());
    loop {
        let scan = storage.scan()?;
        let mut set_aside = false;
        for key in storage.windows(&scan)? {
            if !seen.insert(key.clone()) { continue; }
            let read = storage.claim(&scan, &key).and_then(|lease| lease.map(|lease| storage.read_claimed(&lease).map(|saved| (lease, saved))).transpose());
            let (lease, saved) = match read {
                Ok(Some(window)) => window,
                Ok(None) => continue,
                Err(error) => { opening.unreadable.push(Notice { path: storage.location(&key), error }); continue; }
            };
            match saved {
                ClaimedManifest::SetAside { .. } => { set_aside = true; spare.get_or_insert((lease, SessionManifest::default())); }
                ClaimedManifest::Ready(saved) if !saved.drawings.is_empty() => {
                    if claimed.is_none() { claimed = Some((lease, saved)); } else { opening.others += 1; }
                }
                ClaimedManifest::Ready(saved) => { spare.get_or_insert((lease, saved)); }
                ClaimedManifest::Missing => { spare.get_or_insert((lease, SessionManifest::default())); }
            }
        }
        if claimed.is_some() || !set_aside { break; }
    }
    match claimed.or(spare) {
        Some(window) => Ok(window),
        None => Ok((storage.create(&PortableId::random().to_string())?, SessionManifest::default())),
    }
}

pub async fn open_with<S: SessionStorage + Send>(storage: S, placeholder: Option<u64>) -> Result<(RecoveryWindow<NativeHost<S>>, Opening), OpenFailure> where S::Lease: Send, S::ListGate: Send {
    let mut opening = Opening { unreadable: storage.skipped_at_import(), ..Opening::default() };
    let claimed = claim_native(&storage, &mut opening);
    opening.set_aside = storage.set_aside_lists();
    let result = async {
        let (lease, saved) = claimed?;
        let causes = saved.drawings.iter().filter_map(|drawing| match storage.restore_cause(&lease, &drawing.key) {
            Ok(Some(cause)) | Err(cause) => Some((drawing.key.clone(), cause)),
            Ok(None) => None,
        }).collect();
        let guards = saved.drawings.iter().map(|drawing| (drawing.key.clone(), ())).collect();
        let unclean = if saved.clean_exit { BTreeSet::new() } else { saved.drawings.iter().map(|drawing| drawing.key.clone()).collect() };
        let (key, stores) = (storage.key(&lease).to_owned(), storage.stores(&lease)?);
        RecoveryWindow::start(ClaimedWindow { host: NativeHost { storage, lease, stores }, key, manifest: saved, confirmed: true, guards, unclean, causes, warnings: Vec::new() }, placeholder).await
    }.await;
    match result { Ok(window) => Ok((window, opening)), Err(error) => Err(OpenFailure { error, opening }) }
}

pub(crate) async fn open_native(sessions: &Path, layout: SessionLayout) -> Opened {
    let storage = NativeSessionStorage::open(sessions, layout).map_err(|error| OpenFailure { error, opening: Opening::default() })?;
    open_with(storage, None).await.map(|(window, opening)| (Box::new(window) as Box<dyn RecoverySession>, opening))
}

#[cfg(test)]
#[path = "session_recovery_tests.rs"]
mod tests;
