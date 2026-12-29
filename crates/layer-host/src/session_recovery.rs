use crate::recovery::{Capture, Notice, OpenFailure, Opened, Opening, Pending, RecoverySession, Restored, SessionLayout};
use crate::session_stores::{SessionStores, StoreResult, WindowLease};
use layer_core::{ProjectLimits, authored::PortableId};
use layer_core::package::{session_store::{AtomicReplaceError, OwnerLock, check_store_key, collect_unreferenced_stores, create_directory, holds_checkpoint,
    import_session_directories_waiting, restore_error, set_restore_error, sync_directory}, store_io::NativeTransport};
use layer_ui::session_recovery::{ClaimedManifest, MAX_SESSION_DRAWINGS, MAX_SESSION_DRAWING_ID, RecoveryStep, RestoreChoice, RestoreTicket, SessionDrawing, SessionManifest,
    SessionReadError, SessionRecovery, away::{AWAY_FOLDER, AwayList}};
use std::{collections::{BTreeMap, BTreeSet}, ffi::OsStr, path::{Component, Path, PathBuf}, sync::{Arc, atomic::AtomicBool}, time::UNIX_EPOCH};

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
    fn collect(&self, lease: &Self::Lease, live: &BTreeSet<String>, cancel: &AtomicBool) -> Result<usize, String>;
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

    fn put_away(&self, window: &str) -> Result<BTreeSet<String>, String> {
        let _reading = self.layout.per_window.then(|| self.gate()).transpose()?;
        let list = AwayList::storage(Arc::new(NativeTransport::new(self.outside()?.join(AWAY_FOLDER))));
        pollster::block_on(AwayList::read(&list)).and_then(|list| list.names(self.layout.per_window.then_some(window)))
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

struct NativeWindow<O> { root: Arc<NativeRoot>, key: String, manifest: PathBuf, stores: PathBuf, _owner: O }

struct Deletion { _gate: Option<OwnerLock>, roots: BTreeSet<String> }

impl Deletion {
    fn allows(&self, drawing: &str) -> Result<(), String> {
        if self.roots.contains(drawing) { Err("A saved drawing list still names this drawing".into()) } else { Ok(()) }
    }
}

impl<O> NativeWindow<O> {
    fn admit_deletion(&self) -> Result<Deletion, String> {
        let gate = self.root.shared_gate()?;
        let roots = self.root.saved_names(&self.key, &self.stores, &self.manifest, true)?;
        Ok(Deletion { _gate: gate, roots })
    }
}

impl NativeRoot {
    fn saved_names(&self, window: &str, stores: &Path, manifest: &Path, set_aside_refuses: bool) -> Result<BTreeSet<String>, String> {
        let NativeRoot { packed, registry, layout } = self;
        let unknown = |path: &Path, cause: &str| format!("Drawings that {} may name are kept: {cause}", path.display());
        let unconfirmed = unconfirmed_lists();
        let mut roots = unconfirmed.iter()
            .filter(|((root, key), _)| root == registry && (!layout.per_window || key == window))
            .flat_map(|(_, named)| named.iter().cloned()).collect::<BTreeSet<_>>();
        let mut lists = Vec::new();
        let folders = if layout.per_window { vec![stores] } else { packed.parent().into_iter().chain([packed.as_path()]).collect() };
        for folder in folders {
            for entry in std::fs::read_dir(folder).map_err(|error| unknown(folder, &error.to_string()))? {
                let entry = entry.map_err(|error| unknown(folder, &error.to_string()))?;
                let (path, name) = (entry.path(), entry.file_name());
                let label = name.to_string_lossy();
                if set_aside_refuses && folder == packed.as_path() && label.starts_with(SET_ASIDE) && !label.ends_with(".lock") { return Err(unknown(&path, "the list was set aside")); }
                if layout.per_window || Path::new(&name).extension() != Some(OsStr::new("json")) || label.starts_with(SET_ASIDE) { continue; }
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
            if listed_file(manifest).map_err(|error| unknown(manifest, &error))? { lists.push(manifest.to_path_buf()); }
        }
        for list in lists {
            let saved = SessionManifest::read(&list).map_err(|error| unknown(&list, &error.to_string()))?;
            roots.extend(saved.into_iter().flat_map(|saved| saved.drawings).map(|drawing| drawing.key));
        }
        drop(unconfirmed);
        roots.extend(self.put_away(window)?);
        Ok(roots)
    }
}

impl<O: Send + Sync> WindowLease for NativeWindow<O> {
    fn admit_retirement(&self, drawing: &str) -> Result<Box<dyn Send>, String> {
        let deletion = self.admit_deletion()?;
        deletion.allows(drawing)?;
        Ok(Box::new(deletion._gate))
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

    fn lease(&self, key: &str, owner: O) -> NativeLease<O> {
        let NativeRoot { packed, layout, .. } = &*self.root;
        NativeLease(Arc::new(NativeWindow {
            root: self.root.clone(), key: key.to_owned(), manifest: layout.manifest_path(packed, key), stores: layout.stores_path(packed, key), _owner: owner,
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
            return self.offer(checkpoints(packed)?.into_iter().filter(|drawing| !named.contains(drawing)).collect(), None);
        }
        for (folder, lists) in released_set_asides(packed, layout) {
            let Ok(Some(_owner)) = (self.claim)(&folder.join(layout.lock)) else { continue };
            if lists.is_empty() { self.offer(checkpoints(&folder)?, Some(&folder))?; }
            for list in &lists { set_aside_window(&self.root, &folder, list, &BTreeSet::new())?; }
        }
        for folder in set_aside_folders(self.root.outside()?, layout) {
            self.offer(checkpoints(&folder)?, Some(&folder))?;
        }
        Ok(())
    }

    fn offer(&self, drawings: Vec<String>, from: Option<&Path>) -> Result<(), String> {
        for keys in drawings.chunks(MAX_SESSION_DRAWINGS) {
            let lease = self.create(&PortableId::random().to_string())?;
            let window = &lease.0;
            let drawings = keys.iter().zip(1..).map(|(key, id)| SessionDrawing { id, key: key.clone() }).collect::<Vec<_>>();
            let mut list = SessionManifest::default().reconcile(drawings, 1, false)?;
            list.blocked = list.drawings.iter().map(|drawing| drawing.id).collect();
            list.publish_checked(&window.manifest).map_err(|failure| failure.error)?;
            let Some(folder) = from else { continue };
            for drawing in list.drawings.clone() {
                if std::fs::rename(folder.join(&drawing.key), window.stores.join(&drawing.key)).is_err() { list = list.remove(drawing.id)?; }
            }
            sync_directory(folder)?;
            sync_directory(&window.stores)?;
            list.publish_checked(&window.manifest).map_err(|failure| failure.error)?;
        }
        Ok(())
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
    let keep = keep | &root.put_away(&window.file_name().ok_or("A saved window has no name")?.to_string_lossy())?;
    let folder = outside.join(format!("{SET_ASIDE}{}", PortableId::random()));
    create_directory(&folder)?;
    for entry in std::fs::read_dir(window).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.file_type().map_err(|e| e.to_string())?.is_dir() { continue; }
        if entry.file_name().to_str().is_some_and(|name| keep.contains(name)) {
            match std::fs::remove_file(entry.path().join(".retiring")) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.to_string()),
                _ => sync_directory(&entry.path())?,
            }
            continue;
        }
        std::fs::rename(entry.path(), folder.join(entry.file_name())).map_err(|e| e.to_string())?;
    }
    let kept = folder.join(format!("{SET_ASIDE}{}", list.file_name().and_then(OsStr::to_str).ok_or("A saved window list has no name")?));
    std::fs::rename(list, &kept).map_err(|e| e.to_string())?;
    sync_directory(&folder)?;
    sync_directory(window)?;
    sync_directory(outside)?;
    Ok(kept)
}

fn checkpoints(folder: &Path) -> Result<Vec<String>, String> {
    let mut drawings = Vec::new();
    for entry in std::fs::read_dir(folder).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        let Some(key) = path.file_name().and_then(OsStr::to_str) else { continue };
        if !key.starts_with(SET_ASIDE) && check_store_key(key).is_ok() && holds_checkpoint(&path)? { drawings.push(key.to_owned()); }
    }
    drawings.sort();
    Ok(drawings)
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

impl<O: Send + Sync + 'static> SessionStorage for NativeSessionStorage<O> {
    type Lease = NativeLease<O>;
    type Scan = NativeScan;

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
        let owner = (self.claim)(&lock).map_err(|error| format!("{}: {error}", lock.display()))?;
        Ok(owner.map(|owner| self.lease(key, owner)))
    }

    fn create(&self, key: &str) -> Result<Self::Lease, String> {
        check_window_name(key)?;
        let NativeRoot { packed, layout, .. } = &*self.root;
        if layout.per_window { create_directory(&layout.stores_path(packed, key))?; }
        let owner = (self.claim)(&layout.lock_path(packed, key))?.ok_or("Session storage is already open")?;
        Ok(self.lease(key, owner))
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
        self.rebuild_set_aside().ok();
        let folder = list.parent().ok_or("A set-aside list has no folder")?;
        std::fs::remove_file(list).map_err(|e| e.to_string())?;
        if !folder.file_name().and_then(OsStr::to_str).is_some_and(|name| name.starts_with(SET_ASIDE)) { return sync_directory(folder); }
        for entry in std::fs::read_dir(folder).map_err(|e| e.to_string())? {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.is_dir() && !holds_checkpoint(&path)? { std::fs::remove_dir_all(&path).map_err(|e| e.to_string())?; }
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

    fn collect(&self, lease: &Self::Lease, live: &BTreeSet<String>, cancel: &AtomicBool) -> Result<usize, String> {
        let window = self.owns(lease)?;
        let deletion = window.admit_deletion()?;
        let roots = deletion.roots.iter().chain(live).cloned().collect();
        Ok(pollster::block_on(collect_unreferenced_stores(&window.stores, &roots, cancel)))
    }

    fn restore_cause(&self, lease: &Self::Lease, drawing: &str) -> Result<Option<String>, String> {
        restore_error(&self.store(lease, drawing)?)
    }

    fn record_restore_cause(&self, lease: &Self::Lease, drawing: &str, cause: Option<&str>) -> Result<(), String> {
        set_restore_error(&self.store(lease, drawing)?, cause)
    }
}

pub struct RecoveryWindow<S: SessionStorage> {
    storage: S,
    lease: S::Lease,
    stores: SessionStores,
    recovery: SessionRecovery,
    unclean: bool,
    durable: bool,
    held: Vec<String>,
    warnings: Vec<String>,
    cancel: AtomicBool,
}

impl<S: SessionStorage> RecoveryWindow<S> {
    pub fn open(storage: S, placeholder: Option<u64>) -> Result<(Self, Opening), OpenFailure> {
        let mut opening = Opening { set_aside: Vec::new(), unreadable: storage.skipped_at_import(), ..Opening::default() };
        match Self::start(storage, placeholder, &mut opening) {
            Ok(window) => Ok((window, opening)),
            Err(error) => Err(OpenFailure { error, opening }),
        }
    }

    fn start(storage: S, placeholder: Option<u64>, opening: &mut Opening) -> Result<Self, String> {
        let claimed = Self::claim(&storage, opening);
        opening.set_aside = storage.set_aside_lists();
        let (lease, saved) = claimed?;
        let causes = saved.drawings.iter().filter_map(|drawing| match storage.restore_cause(&lease, &drawing.key) {
            Ok(Some(cause)) | Err(cause) => Some((drawing.key.clone(), cause)),
            Ok(None) => None,
        }).collect::<BTreeMap<_, _>>();
        let unclean = !saved.clean_exit;
        let recovery = SessionRecovery::claim(saved, causes, placeholder)?;
        let stores = storage.stores(&lease)?;
        let mut window = Self { storage, lease, stores, recovery, unclean, durable: true, held: Vec::new(), warnings: Vec::new(), cancel: AtomicBool::new(false) };
        window.collect();
        Ok(window)
    }

    fn claim(storage: &S, opening: &mut Opening) -> Result<(S::Lease, SessionManifest), String> {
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
                    ClaimedManifest::SetAside { .. } => set_aside = true,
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

    pub fn key(&self) -> &str { self.storage.key(&self.lease) }
    pub fn manifest(&self) -> &SessionManifest { self.recovery.manifest() }
    pub fn stores(&self) -> &SessionStores { &self.stores }
    pub fn next(&self, live: &[&str]) -> RecoveryStep { self.recovery.next(live) }
    pub fn take_warnings(&mut self) -> Vec<String> { std::mem::take(&mut self.warnings) }
    pub fn discard_set_aside(&self, list: &Path) -> Result<(), String> { self.storage.discard_set_aside(list) }

    fn member(&self, key: &str) -> bool { self.recovery.manifest().drawings.iter().any(|drawing| drawing.key == key) }

    fn commit(&mut self, candidate: SessionRecovery) -> Result<Option<String>, String> {
        match self.storage.publish(&self.lease, candidate.manifest()) {
            Ok(()) => {
                self.recovery = candidate;
                self.durable = true;
                for key in std::mem::take(&mut self.held) { self.retire(&key); }
                Ok(None)
            }
            Err(failure) if failure.published => { self.recovery = candidate; self.durable = false; Ok(Some(failure.error)) }
            Err(failure) => Err(failure.error),
        }
    }

    fn accept(&mut self, candidate: SessionRecovery) -> Result<bool, String> {
        let unconfirmed = self.commit(candidate)?;
        let durable = unconfirmed.is_none();
        self.warnings.extend(unconfirmed);
        Ok(durable)
    }

    fn confirm(&mut self, candidate: SessionRecovery) -> Result<(), String> {
        self.commit(candidate)?.map_or(Ok(()), Err)
    }

    fn retire(&mut self, key: &str) {
        if let Err(error) = self.stores.retire_copy(key).and_then(|reply| reply.wait_on_worker()) { self.warnings.push(error); }
    }

    fn collect(&mut self) {
        let live = self.recovery.manifest().drawings.iter().map(|drawing| drawing.key.clone())
            .chain(self.stores.bindings().into_iter().map(|(_, store)| store.key().to_owned())).collect();
        if let Err(error) = self.storage.collect(&self.lease, &live, &self.cancel) { self.warnings.push(error); }
    }

    fn binding(ticket: &RestoreTicket) -> u64 { MAX_SESSION_DRAWING_ID + ticket.generation() }

    pub fn begin(&mut self, key: &str) -> Result<RestoreTicket, String> {
        let mut candidate = self.recovery.clone();
        let (ticket, _) = candidate.begin(key)?;
        if let Err(error) = self.accept(candidate) {
            self.recovery.fail(key, error.clone())?;
            return Err(error);
        }
        Ok(ticket)
    }

    pub fn restore(&mut self, ticket: &RestoreTicket) -> Result<Option<Restored>, String> {
        let drawing = self.recovery.arm(ticket)?;
        let binding = Self::binding(ticket);
        self.stores.adopt_listed(binding, &drawing.key)?;
        match self.stores.restore(binding, ProjectLimits::for_import())?.wait_on_worker()? {
            StoreResult::Restored { session: Some(restore), recovered_previous } => Ok(Some(Restored { drawing, restore, recovered: self.unclean || recovered_previous })),
            StoreResult::Restored { session: None, .. } => Ok(None),
            _ => Err("Unexpected drawing storage reply".into()),
        }
    }

    pub fn end(&mut self, ticket: &RestoreTicket, result: Result<u64, String>) -> Result<(), String> {
        let mut candidate = self.recovery.clone();
        candidate.end(ticket, result.clone())?;
        if let Err(cause) = &result && let Err(error) = self.storage.record_restore_cause(&self.lease, ticket.key(), Some(cause)) {
            self.warnings.push(format!("{cause}\n{error}"));
        }
        self.accept(candidate)?;
        let binding = Self::binding(ticket);
        match result {
            Ok(live) => {
                self.stores.transfer_binding(binding, live);
                if let Err(error) = self.storage.record_restore_cause(&self.lease, ticket.key(), None) { self.warnings.push(error); }
            }
            Err(_) => self.stores.release_binding(binding),
        }
        Ok(())
    }

    pub fn end_unsaved(&mut self, ticket: &RestoreTicket) -> Result<(), String> {
        let mut candidate = self.recovery.clone();
        candidate.end_unsaved(ticket)?;
        self.accept(candidate)?;
        self.stores.release_binding(Self::binding(ticket));
        Ok(())
    }

    pub fn choose(&mut self, key: &str, choice: RestoreChoice) -> Result<(), String> {
        let mut candidate = self.recovery.clone();
        if candidate.choose(key, choice)?.is_none() {
            self.recovery = candidate;
            return Ok(());
        }
        self.remove(candidate, key)
    }

    pub fn checkpoint(&mut self, live: Vec<SessionDrawing>, active: u64, clean_exit: bool, captures: Vec<Capture>) -> Result<(), String> {
        let mut captured = BTreeSet::new();
        if captures.iter().any(|capture| !live.contains(&capture.drawing) || !captured.insert(capture.drawing.key.as_str())) {
            return Err("Each capture must be of a different live drawing".into());
        }
        let bound = self.stores.bindings();
        let store_of = |drawing: &SessionDrawing| bound.iter().find(|(id, store)| *id == drawing.id && store.key() == drawing.key).map(|(_, store)| store);
        if live.iter().any(|drawing| store_of(drawing).is_none()) {
            return Err("A drawing is saved only into the store this window gave it".into());
        }
        if !self.durable || live.iter().any(|drawing| !self.member(&drawing.key)) {
            let mut staged = self.recovery.clone();
            staged.stage(live.clone(), active)?;
            self.confirm(staged)?;
        }
        let mut saved = BTreeSet::new();
        for Capture { drawing, capture, stamp, prepare } in captures {
            if !self.member(&drawing.key) { return Err("A drawing is captured only after its window lists it".into()); }
            let binding = store_of(&drawing).ok_or("A drawing is saved only into the store this window gave it")?;
            let current = self.stores.is_current(drawing.id, &stamp)
                || matches!(self.stores.checkpoint_bound(binding, capture, stamp, true, prepare)?.wait_on_worker()?, StoreResult::Checkpoint(_));
            if current { saved.insert(drawing.key); }
        }
        if clean_exit && live.iter().any(|drawing| !saved.contains(&drawing.key)) {
            return Err("The latest drawing changes were not saved before closing".into());
        }
        let mut checkpoint = self.recovery.clone();
        checkpoint.checkpoint(live, active, clean_exit)?;
        if clean_exit { self.confirm(checkpoint)?; } else { self.accept(checkpoint)?; }
        self.collect();
        Ok(())
    }

    pub fn close(&mut self, key: &str) -> Result<(), String> {
        if !self.member(key) { return Ok(()); }
        let mut candidate = self.recovery.clone();
        candidate.close(key)?;
        self.remove(candidate, key)
    }

    fn remove(&mut self, candidate: SessionRecovery, key: &str) -> Result<(), String> {
        if !matches!(self.stores.withdraw_retirement(key)?.wait_on_worker()?, StoreResult::RetirementWithdrawn) {
            return Err("The drawing's copy is still being written; close it again".into());
        }
        if self.accept(candidate)? {
            self.retire(key);
            self.collect();
        } else {
            self.held.push(key.to_owned());
        }
        Ok(())
    }
}

impl<S: SessionStorage + Send> RecoverySession for RecoveryWindow<S> where S::Lease: Send {
    fn stores(&self) -> &SessionStores { RecoveryWindow::stores(self) }
    fn active_key(&self) -> Option<String> { self.recovery.active_key().map(str::to_owned) }
    fn saved_keys(&self) -> Vec<String> { self.recovery.manifest().drawings.iter().map(|drawing| drawing.key.clone()).collect() }
    fn next(&self, live: &[&str]) -> RecoveryStep { RecoveryWindow::next(self, live) }
    fn begin<'a>(&'a mut self, key: &'a str) -> Pending<'a, Result<RestoreTicket, String>> { ready(RecoveryWindow::begin(self, key)) }
    fn restore<'a>(&'a mut self, ticket: &'a RestoreTicket) -> Pending<'a, Result<Option<Restored>, String>> { ready(RecoveryWindow::restore(self, ticket)) }
    fn end<'a>(&'a mut self, ticket: &'a RestoreTicket, result: Result<u64, String>) -> Pending<'a, Result<(), String>> { ready(RecoveryWindow::end(self, ticket, result)) }
    fn end_unsaved<'a>(&'a mut self, ticket: &'a RestoreTicket) -> Pending<'a, Result<(), String>> { ready(RecoveryWindow::end_unsaved(self, ticket)) }
    fn choose<'a>(&'a mut self, key: &'a str, choice: RestoreChoice) -> Pending<'a, Result<(), String>> { ready(RecoveryWindow::choose(self, key, choice)) }
    fn checkpoint<'a>(&'a mut self, live: Vec<SessionDrawing>, active: u64, clean_exit: bool, captures: Vec<Capture>) -> Pending<'a, Result<(), String>> {
        ready(RecoveryWindow::checkpoint(self, live, active, clean_exit, captures))
    }
    fn close<'a>(&'a mut self, key: &'a str) -> Pending<'a, Result<(), String>> { ready(RecoveryWindow::close(self, key)) }
    fn discard_set_aside<'a>(&'a self, list: &'a Path) -> Pending<'a, Result<(), String>> { ready(RecoveryWindow::discard_set_aside(self, list)) }
    fn take_warnings(&mut self) -> Vec<String> { RecoveryWindow::take_warnings(self) }
}

fn ready<'a, T: 'a>(value: T) -> Pending<'a, T> { Box::pin(std::future::ready(value)) }

pub(crate) fn open_native(sessions: &Path, layout: SessionLayout) -> Opened {
    let storage = NativeSessionStorage::open(sessions, layout).map_err(|error| OpenFailure { error, opening: Opening::default() })?;
    RecoveryWindow::open(storage, None).map(|(window, opening)| (Box::new(window) as Box<dyn RecoverySession>, opening))
}

impl<S: SessionStorage> Drop for RecoveryWindow<S> {
    fn drop(&mut self) {
        if !self.durable { let _ = self.confirm(self.recovery.clone()); }
    }
}

#[cfg(test)]
#[path = "session_recovery_tests.rs"]
mod tests;
