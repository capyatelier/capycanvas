use crate::session_stores::{SessionStores, WindowLease};
use layer_core::authored::PortableId;
use layer_core::package::session_store::{AtomicReplaceError, OwnerLock, check_store_key, collect_unreferenced_stores, create_directory,
    import_session_directories_waiting, restore_error, set_restore_error, sync_directory};
use layer_ui::session_recovery::{ClaimedManifest, SessionManifest, SessionReadError};
use std::{collections::BTreeSet, ffi::OsStr, path::{Component, Path, PathBuf}, sync::{Arc, atomic::{AtomicBool, Ordering}}, time::{Duration, UNIX_EPOCH}};

const SET_ASIDE: &str = "preserved-";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionLayout { pub manifest: &'static str, pub lock: &'static str, pub per_window: bool }

impl SessionLayout {
    pub const GTK: Self = Self { manifest: ".json", lock: ".lock", per_window: false };
    pub const WINDOWS: Self = Self { manifest: "session.json", lock: "owner.lock", per_window: true };
    pub const APPLE: Self = Self { manifest: "window.json", lock: ".lock", per_window: true };
    pub const ANDROID: Self = Self { manifest: "session.json", lock: "owner.lock", per_window: true };

    pub fn manifest_path(self, packed: &Path, key: &str) -> PathBuf {
        if self.per_window { packed.join(key).join(self.manifest) } else { packed.join(format!("{key}{}", self.manifest)) }
    }
    pub fn lock_path(self, packed: &Path, key: &str) -> PathBuf {
        if self.per_window { packed.join(key).join(self.lock) } else { packed.join(format!("{key}{}", self.lock)) }
    }
    pub fn stores_path(self, packed: &Path, key: &str) -> PathBuf {
        if self.per_window { packed.join(key) } else { packed.to_path_buf() }
    }
    fn window_key(self, entry: &std::fs::DirEntry) -> Option<String> {
        let name = entry.file_name().into_string().ok().filter(|name| !name.starts_with(SET_ASIDE))?;
        if !self.per_window { return name.strip_suffix(self.manifest).filter(|key| !key.is_empty()).map(str::to_owned); }
        let listed = entry.file_type().is_ok_and(|kind| kind.is_dir())
            && std::fs::symlink_metadata(entry.path().join(self.manifest)).map_or_else(|error| error.kind() != std::io::ErrorKind::NotFound, |_| true);
        listed.then_some(name)
    }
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

#[derive(Debug)]
pub struct Notice { pub path: PathBuf, pub error: String }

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
    fn read_claimed(&self, lease: &Self::Lease) -> Result<ClaimedManifest, String>;
    fn publish(&self, lease: &Self::Lease, manifest: &SessionManifest) -> Result<(), AtomicReplaceError>;
    fn stores(&self, lease: &Self::Lease) -> Result<SessionStores, String>;
    fn collect(&self, lease: &Self::Lease, live: &BTreeSet<String>, cancel: &AtomicBool) -> Result<usize, String>;
    fn restore_cause(&self, lease: &Self::Lease, drawing: &str) -> Result<Option<String>, String>;
    fn record_restore_cause(&self, lease: &Self::Lease, drawing: &str, cause: Option<&str>) -> Result<(), String>;
}

pub type Claim<O> = Arc<dyn Fn(&Path) -> Result<Option<O>, String> + Send + Sync>;

struct NativeRoot { packed: PathBuf, layout: SessionLayout }

impl NativeRoot {
    fn gate(&self) -> Result<OwnerLock, String> {
        loop {
            if let Some(gate) = OwnerLock::claim(&self.packed.join(".gc.lock"))? { return Ok(gate); }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn shared_gate(&self) -> Result<Option<OwnerLock>, String> {
        (!self.layout.per_window).then(|| self.gate()).transpose()
    }
}

struct NativeWindow<O> { root: Arc<NativeRoot>, key: String, manifest: PathBuf, stores: PathBuf, unflushed: AtomicBool, _owner: O }

impl<O> NativeWindow<O> {
    fn roots(&self) -> Result<(Option<OwnerLock>, BTreeSet<String>), String> {
        if self.unflushed.load(Ordering::Acquire) { return Err("The window's saved list is not flushed yet, so its drawings are kept".into()); }
        let gate = self.root.shared_gate()?;
        let unknown = |path: &Path, cause: &str| format!("Drawings that {} may name are kept: {cause}", path.display());
        let mut lists = Vec::new();
        for entry in std::fs::read_dir(&self.stores).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let (path, name) = (entry.path(), entry.file_name());
            let label = name.to_string_lossy();
            if label.starts_with(SET_ASIDE) && !label.ends_with(".lock") { return Err(unknown(&path, "the list was set aside")); }
            if self.root.layout.per_window || Path::new(&name).extension() != Some(OsStr::new("json")) { continue; }
            if !entry.file_type().map_err(|error| unknown(&path, &error.to_string()))?.is_file() { return Err(unknown(&path, "the list is not a file")); }
            lists.push(path);
        }
        if self.root.layout.per_window && listed_file(&self.manifest).map_err(|error| unknown(&self.manifest, &error))? { lists.push(self.manifest.clone()); }
        let mut roots = BTreeSet::new();
        for list in lists {
            let saved = SessionManifest::read(&list).map_err(|error| unknown(&list, &error.to_string()))?;
            roots.extend(saved.into_iter().flat_map(|saved| saved.drawings).map(|drawing| drawing.key));
        }
        Ok((gate, roots))
    }
}

impl<O: Send + Sync> WindowLease for NativeWindow<O> {
    fn admit_retirement(&self, drawing: &str) -> Result<Box<dyn Send>, String> {
        let (gate, roots) = self.roots()?;
        if roots.contains(drawing) { return Err("A saved drawing list still names this drawing".into()); }
        Ok(Box::new(gate))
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

impl<O> NativeSessionStorage<O> {
    pub fn with_claim(sessions: &Path, layout: SessionLayout, claim: Claim<O>) -> Result<Self, String> {
        let (packed, skipped) = import_session_directories_waiting(sessions, layout.manifest, layout.lock, |path| claim(path))?;
        create_directory(&packed)?;
        Ok(Self { root: Arc::new(NativeRoot { packed, layout }), claim, skipped })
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
        let NativeRoot { packed, layout } = &*self.root;
        NativeLease(Arc::new(NativeWindow {
            root: self.root.clone(), key: key.to_owned(), manifest: layout.manifest_path(packed, key), stores: layout.stores_path(packed, key), unflushed: AtomicBool::new(false), _owner: owner,
        }))
    }

    fn quarantine(&self, window: &NativeWindow<O>, keep: &BTreeSet<String>) -> Result<PathBuf, String> {
        if !self.root.layout.per_window { return set_aside_listed(&window.manifest); }
        set_aside_window(&window.stores, &window.manifest, self.root.packed.parent().ok_or("Saved sessions have no folder")?, keep)
    }

    fn store(&self, lease: &NativeLease<O>, drawing: &str) -> Result<PathBuf, String> {
        check_store_key(drawing)?;
        Ok(self.owns(lease)?.stores.join(drawing))
    }
}

fn set_aside_window(window: &Path, list: &Path, outside: &Path, keep: &BTreeSet<String>) -> Result<PathBuf, String> {
    let folder = outside.join(format!("{SET_ASIDE}{}", PortableId::random()));
    create_directory(&folder)?;
    for entry in std::fs::read_dir(window).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.file_type().map_err(|e| e.to_string())?.is_dir() || entry.file_name().to_str().is_some_and(|name| keep.contains(name)) { continue; }
        std::fs::rename(entry.path(), folder.join(entry.file_name())).map_err(|e| e.to_string())?;
    }
    let kept = folder.join(format!("{SET_ASIDE}{}", list.file_name().and_then(OsStr::to_str).ok_or("A saved window list has no name")?));
    std::fs::rename(list, &kept).map_err(|e| e.to_string())?;
    sync_directory(&folder)?;
    sync_directory(window)?;
    sync_directory(outside)?;
    Ok(kept)
}

fn set_aside_listed(list: &Path) -> Result<PathBuf, String> {
    let parent = list.parent().ok_or("A saved window list has no folder")?;
    let folder = parent.join(format!("{SET_ASIDE}{}.json", PortableId::random()));
    create_directory(&folder)?;
    let kept = folder.join(list.file_name().ok_or("A saved window list has no name")?);
    std::fs::rename(list, &kept).map_err(|e| e.to_string())?;
    sync_directory(&folder)?;
    sync_directory(parent)?;
    Ok(kept)
}

impl<O: Send + Sync + 'static> SessionStorage for NativeSessionStorage<O> {
    type Lease = NativeLease<O>;
    type Scan = NativeScan;

    fn scan(&self) -> Result<NativeScan, String> { Ok(NativeScan { root: self.root.clone(), _gate: self.root.shared_gate()? }) }

    fn windows(&self, scan: &NativeScan) -> Result<Vec<String>, String> {
        self.scanned(scan)?;
        let NativeRoot { packed, layout } = &*self.root;
        let mut windows = Vec::new();
        for entry in std::fs::read_dir(packed).map_err(|e| e.to_string())? {
            let Some(key) = layout.window_key(&entry.map_err(|e| e.to_string())?) else { continue };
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
        let NativeRoot { packed, layout } = &*self.root;
        if layout.per_window { create_directory(&layout.stores_path(packed, key))?; }
        let owner = (self.claim)(&layout.lock_path(packed, key))?.ok_or("Session storage is already open")?;
        Ok(self.lease(key, owner))
    }

    fn key<'a>(&self, lease: &'a Self::Lease) -> &'a str { &lease.0.key }

    fn location(&self, key: &str) -> PathBuf { self.root.layout.manifest_path(&self.root.packed, key) }

    fn skipped_at_import(&self) -> Vec<Notice> {
        self.skipped.iter().map(|(path, error)| Notice { path: path.clone(), error: error.clone() }).collect()
    }

    fn read_claimed(&self, lease: &Self::Lease) -> Result<ClaimedManifest, String> {
        let window = self.owns(lease)?;
        if !listed_file(&window.manifest)? { return Ok(ClaimedManifest::Missing); }
        match SessionManifest::read(&window.manifest) {
            Ok(saved) => Ok(saved.map_or(ClaimedManifest::Missing, ClaimedManifest::Ready)),
            Err(SessionReadError::Invalid(error)) => Ok(ClaimedManifest::SetAside { error, preserved: self.quarantine(window, &BTreeSet::new())? }),
            Err(error) => Err(format!("{}: {error}", window.manifest.display())),
        }
    }

    fn publish(&self, lease: &Self::Lease, manifest: &SessionManifest) -> Result<(), AtomicReplaceError> {
        let window = self.owns(lease)?;
        let _gate = self.root.shared_gate()?;
        if listed_file(&window.manifest)? && let Err(SessionReadError::Invalid(error)) = SessionManifest::read(&window.manifest) {
            let kept = self.quarantine(window, &manifest.drawings.iter().map(|drawing| drawing.key.clone()).collect())?;
            return Err(format!("{error}\nThe saved drawing list was set aside at {}", kept.display()).into());
        }
        let published = manifest.publish_checked(&window.manifest);
        match &published {
            Ok(()) => window.unflushed.store(false, Ordering::Release),
            Err(failure) if failure.published => window.unflushed.store(true, Ordering::Release),
            Err(_) => {}
        }
        published
    }

    fn stores(&self, lease: &Self::Lease) -> Result<SessionStores, String> {
        let window = self.owns(lease)?;
        SessionStores::native(window.stores.clone(), Arc::new(|| {})).holding(lease.0.clone())
    }

    fn collect(&self, lease: &Self::Lease, live: &BTreeSet<String>, cancel: &AtomicBool) -> Result<usize, String> {
        let window = self.owns(lease)?;
        let (_gate, mut roots) = window.roots()?;
        roots.extend(live.iter().cloned());
        Ok(pollster::block_on(collect_unreferenced_stores(&window.stores, &roots, cancel)))
    }

    fn restore_cause(&self, lease: &Self::Lease, drawing: &str) -> Result<Option<String>, String> {
        restore_error(&self.store(lease, drawing)?)
    }

    fn record_restore_cause(&self, lease: &Self::Lease, drawing: &str, cause: Option<&str>) -> Result<(), String> {
        set_restore_error(&self.store(lease, drawing)?, cause)
    }
}

#[cfg(test)]
#[path = "session_recovery_tests.rs"]
mod tests;
