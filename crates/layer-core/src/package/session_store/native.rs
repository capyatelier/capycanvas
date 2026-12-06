use super::*;
use crate::package::storage_budget::storage_error;
use std::{fs::{self,File,OpenOptions},io::{BufWriter,Read,Write}};

#[derive(Debug)]
pub struct AtomicReplaceError { pub published: bool, pub error: String }
impl From<String> for AtomicReplaceError {
    fn from(error: String) -> Self { Self { published: false, error } }
}
impl From<&str> for AtomicReplaceError {
    fn from(error: &str) -> Self { error.to_string().into() }
}

pub struct OwnerLock { pub(super) _file:File }
impl OwnerLock {
    pub fn claim(path: &Path) -> Result<Option<Self>, String> {
        let mut options = OpenOptions::new();
        options.create(true).truncate(false).read(true).write(true);
        #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; options.mode(0o600); }
        let file = options.open(path).map_err(storage_error)?;
        #[cfg(target_os = "android")]
        let owned = {
            use std::os::fd::AsRawFd;
            unsafe extern "C" { fn flock(fd: i32, operation: i32) -> i32; }
            loop {
                if unsafe { flock(file.as_raw_fd(), 2 | 4) } == 0 { break true; }
                let error = std::io::Error::last_os_error();
                match error.kind() {
                    std::io::ErrorKind::Interrupted => continue,
                    std::io::ErrorKind::WouldBlock => break false,
                    _ => return Err(error.to_string()),
                }
            }
        };
        #[cfg(not(target_os = "android"))]
        let owned = match file.try_lock() {
            Ok(()) => true,
            Err(fs::TryLockError::WouldBlock) => false,
            Err(fs::TryLockError::Error(error)) => return Err(error.to_string()),
        };
        if !owned {return Ok(None);}
        Ok(Some(Self { _file:file }))
    }
}
impl Drop for OwnerLock {
    fn drop(&mut self) {
        #[cfg(target_os="android")]
        {
            use std::os::fd::AsRawFd;
            unsafe extern "C" {fn flock(fd:i32,operation:i32)->i32;}
            loop {
                if unsafe {flock(self._file.as_raw_fd(),8)}==0 || std::io::Error::last_os_error().kind()!=std::io::ErrorKind::Interrupted {break;}
            }
        }
        #[cfg(not(target_os="android"))]
        loop {match self._file.unlock() {Err(error) if error.kind()==std::io::ErrorKind::Interrupted=>continue,_=>break}}
    }
}

pub struct SessionLease { _owner: OwnerLock }
pub fn packed_sessions(root: &Path) -> Result<PathBuf, String> {
    let packed = root.join("packed");
    create_directory(&packed)?;
    Ok(packed)
}
pub(super) fn relocate_session<Owner>(source: &Path, destination: &Path, _owner: Owner) -> Result<(), String> {
    let parent = source.parent().ok_or("Session has no parent directory")?;
    let target = destination.parent().ok_or("Session has no destination directory")?;
    if metadata_optional(destination)?.is_some() { return Err("The saved session exists in both versions; both copies were kept".into()); }
    if !metadata_optional(source)?.is_some_and(|metadata| metadata.is_dir()) { return Err("Invalid session source directory".into()); }
    let mut stores = Vec::new();
    for entry in fs::read_dir(source).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.file_type().map_err(|e| e.to_string())?.is_dir() { continue; }
        let lock = entry.path().join(".lock");
        if !metadata_optional(&lock)?.is_some_and(|metadata| metadata.is_file()) { continue; }
        let Some(owner) = OwnerLock::claim(&lock)? else { return Ok(()) };
        stores.push(owner);
    }
    #[cfg(windows)] drop((stores, _owner));
    fs::rename(source, destination).map_err(|e| e.to_string())?;
    sync_directory(target)?;
    sync_directory(parent)
}
#[derive(Debug, PartialEq, Eq)]
pub enum SessionImportError { Busy, Failed(String) }
impl From<String> for SessionImportError {
    fn from(error: String) -> Self { Self::Failed(error) }
}
impl From<&str> for SessionImportError {
    fn from(error: &str) -> Self { Self::Failed(error.into()) }
}
impl std::fmt::Display for SessionImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self { Self::Busy => f.write_str("Session cleanup is already running"), Self::Failed(error) => f.write_str(error) }
    }
}
impl From<SessionImportError> for String {
    fn from(error: SessionImportError) -> Self { error.to_string() }
}
pub type SkippedSessions = Vec<(PathBuf, String)>;
fn first_skipped((packed, skipped): (PathBuf, SkippedSessions)) -> Result<PathBuf, SessionImportError> {
    match skipped.into_iter().next() {
        Some((source, error)) => Err(SessionImportError::Failed(format!("{}: {error}", source.display()))),
        None => Ok(packed),
    }
}
pub fn import_session_directories(root: &Path, manifest: &str, lock: &str) -> Result<PathBuf, SessionImportError> {
    import_session_directories_with_owner(root, manifest, lock, OwnerLock::claim)
}
pub fn import_session_directories_with_owner<Owner>(root: &Path, manifest: &str, lock: &str, claim: impl FnMut(&Path) -> Result<Option<Owner>, String>) -> Result<PathBuf, SessionImportError> {
    first_skipped(import_with_owner_using(root, manifest, lock, claim, false, |_| Ok(()))?)
}
pub fn import_session_directories_waiting<Owner>(root: &Path, manifest: &str, lock: &str, claim: impl FnMut(&Path) -> Result<Option<Owner>, String>) -> Result<(PathBuf, SkippedSessions), String> {
    import_with_owner_using(root, manifest, lock, claim, true, |_| Ok(())).map_err(String::from)
}
#[cfg(test)]
pub(super) fn import_sessions_using(root: &Path, manifest: &str, lock: &str, boundary: impl FnMut(&str) -> Result<(), String>) -> Result<PathBuf, String> {
    first_skipped(import_with_owner_using(root, manifest, lock, OwnerLock::claim, false, boundary)?).map_err(String::from)
}
enum Move { Window(String), Interrupted(String) }
impl From<String> for Move {
    fn from(error: String) -> Self { Self::Window(error) }
}
impl From<&str> for Move {
    fn from(error: &str) -> Self { Self::Window(error.into()) }
}
fn cleanup_gate(path: &Path, wait: bool) -> Result<OwnerLock, SessionImportError> {
    loop {
        if let Some(gate) = OwnerLock::claim(path)? { return Ok(gate); }
        if !wait { return Err(SessionImportError::Busy); }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}
pub(super) fn import_with_owner_using<Owner>(root: &Path, manifest: &str, lock: &str, mut claim: impl FnMut(&Path) -> Result<Option<Owner>, String>, wait: bool, mut boundary: impl FnMut(&str) -> Result<(), String>) -> Result<(PathBuf, SkippedSessions), SessionImportError> {
    if !matches!((manifest, lock), ("session.json", "owner.lock") | ("window.json", ".lock") | (".json", ".lock")) {
        return Err("Invalid native session layout".into());
    }
    let packed = packed_sessions(root)?;
    if manifest == ".json" {
        let _source_gate = cleanup_gate(&root.join(".gc.lock"), wait)?;
        let _packed_gate = cleanup_gate(&packed.join(".gc.lock"), wait)?;
        let skipped = relocate_flat_sessions(root, &packed, &mut boundary)?;
        return Ok((packed, skipped));
    }
    let mut skipped = Vec::new();
    for entry in fs::read_dir(root).map_err(|e| e.to_string())? {
        let source = entry.map_err(|e| e.to_string())?.path();
        let mut relocate = || -> Result<(), String> {
            if !metadata_optional(&source)?.is_some_and(|metadata| metadata.is_dir())
                || !metadata_optional(&source.join(manifest))?.is_some_and(|metadata| metadata.is_file()) { return Ok(()); }
            let Some(owner) = claim(&source.join(lock))? else { return Ok(()); };
            relocate_session(&source, &unused(packed.join(source.file_name().ok_or("Invalid session source directory")?), "")?, owner)
        };
        if let Err(error) = relocate() { skipped.push((source, error)); }
    }
    Ok((packed, skipped))
}
pub(super) fn relocate_flat_sessions(root: &Path, packed: &Path, boundary: &mut impl FnMut(&str) -> Result<(), String>) -> Result<SkippedSessions, String> {
    let mut skipped = Vec::new();
    for entry in fs::read_dir(root).map_err(|e| e.to_string())? {
        let source = entry.map_err(|e| e.to_string())?.path();
        match relocate_flat_window(root, packed, &source, boundary) {
            Ok(()) => {}
            Err(Move::Window(error)) => skipped.push((source, error)),
            Err(Move::Interrupted(error)) => return Err(error),
        }
    }
    for entry in fs::read_dir(packed).map_err(|e| e.to_string())? {
        let destination = entry.map_err(|e| e.to_string())?.path();
        match relocate_flat_lock(root, &destination, boundary) {
            Ok(()) => {}
            Err(Move::Window(error)) => skipped.push((destination, error)),
            Err(Move::Interrupted(error)) => return Err(error),
        }
    }
    Ok(skipped)
}
fn relocate_flat_window(root: &Path, packed: &Path, source: &Path, boundary: &mut impl FnMut(&str) -> Result<(), String>) -> Result<(), Move> {
    if source.extension().is_none_or(|extension| extension != "json") || !metadata_optional(source)?.is_some_and(|metadata| metadata.is_file()) { return Ok(()); }
    let Some(_owner) = OwnerLock::claim(&source.with_extension("lock"))? else { return Ok(()); };
    let destination = unused(packed.join(source.file_name().ok_or("Invalid session source")?), ".json")?;
    let value = super::super::parse_json(&read_bounded(source, 1024 * 1024)?, 1024 * 1024).unwrap_or_default();
    let drawings = value["drawings"].as_array().filter(|drawings| drawings.len() <= 1024).cloned().unwrap_or_default();
    let mut keys = BTreeSet::new(); let mut moves = Vec::new(); let mut kept = Vec::new(); let mut owners = Vec::new(); let mut busy = false;
    for key in drawings.iter().filter_map(|drawing| drawing["key"].as_str()).filter(|key| check_store_key(key).is_ok()) {
        if !keys.insert(key) { continue; }
        let from = root.join(key); let to = packed.join(key);
        let original = metadata_optional(&from)?; let moved = metadata_optional(&to)?;
        if original.as_ref().is_some_and(|metadata| !metadata.is_dir()) || moved.as_ref().is_some_and(|metadata| !metadata.is_dir()) { continue; }
        if original.is_some() && moved.is_some() && metadata_optional(&from.join("head.json"))?.is_some() { kept.push(from.clone()); }
        for path in [original.as_ref().map(|_| &from), moved.as_ref().map(|_| &to)].into_iter().flatten() {
            let Some(owner) = OwnerLock::claim(&path.join(".lock"))? else { busy = true; break; };
            owners.push(owner);
        }
        if busy { break; }
        if original.is_some() && moved.is_none() { moves.push((from, to)); }
    }
    if busy { return Ok(()); }
    #[cfg(windows)] drop(owners);
    for from in kept { preserve(&from)?; }
    for (from, to) in moves { relocate_session(&from, &to, ())?; boundary("store").map_err(Move::Interrupted)?; }
    relocate_entry(source, &destination)?; boundary("manifest").map_err(Move::Interrupted)?;
    relocate_entry(&source.with_extension("lock"), &destination.with_extension("lock"))?; boundary("lock").map_err(Move::Interrupted)
}
fn relocate_flat_lock(root: &Path, destination: &Path, boundary: &mut impl FnMut(&str) -> Result<(), String>) -> Result<(), Move> {
    if destination.extension().is_none_or(|extension| extension != "json") || !metadata_optional(destination)?.is_some_and(|metadata| metadata.is_file()) { return Ok(()); }
    let source = root.join(destination.file_name().ok_or("Invalid session destination")?); let lock = source.with_extension("lock");
    if metadata_optional(&source)?.is_some() || metadata_optional(&lock)?.is_none() { return Ok(()); }
    let Some(_owner) = OwnerLock::claim(&lock)? else { return Ok(()); };
    let target = destination.with_extension("lock");
    let _target = if metadata_optional(&target)?.is_some() { OwnerLock::claim(&target)? } else { None };
    if metadata_optional(&target)?.is_some() && _target.is_none() { return Ok(()); }
    relocate_entry(&lock, &target)?;
    boundary("lock").map_err(Move::Interrupted)
}
fn unused(path: PathBuf, extension: &str) -> Result<PathBuf, String> {
    if metadata_optional(&path)?.is_none() { return Ok(path); }
    Ok(path.with_file_name(format!("{}{extension}", PortableId::random())))
}
pub(super) fn relocate_entry(source: &Path, destination: &Path) -> Result<(), String> {
    fs::rename(source, destination).map_err(|e| e.to_string())?;
    sync_directory(destination.parent().ok_or("Session has no destination directory")?)?;
    sync_directory(source.parent().ok_or("Session has no parent directory")?)
}
pub fn preserve(path: &Path) -> Result<PathBuf, String> {
    let parent = path.parent().ok_or("Session has no parent directory")?;
    let preserved = parent.join(format!("preserved-{}", PortableId::random()));
    fs::rename(path, &preserved).map_err(|e| e.to_string())?;
    sync_directory(parent)?;
    Ok(preserved)
}
pub fn restore_error(root: &Path) -> Result<Option<String>, String> {
    let file = match File::open(root.join("restore-error.txt")) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(storage_error(error)),
    };
    let mut text = String::new();
    file.take(65_536).read_to_string(&mut text).map_err(|e| e.to_string())?;
    Ok(Some(text))
}
pub fn set_restore_error(root: &Path, error: Option<&str>) -> Result<(), String> {
    let path = root.join("restore-error.txt");
    match error {
        Some(error) => atomic_replace(&path, error.as_bytes()),
        None => remove_file(&path),
    }
}
impl SessionLease {
    pub fn claim(root: &Path) -> Result<Option<Self>, String> {
        create_directory(root)?;
        let owner = OwnerLock::claim(&root.join(".lock"))?;
        sync_directory(root)?;
        Ok(owner.map(|owner| Self { _owner: owner }))
    }
}


pub(super) fn claim_store(path:&Path)->Result<Option<StoreClaim>,String> {
    claim_store_with(path,||match OwnerLock::claim(&path.join(".lock"))? {
        Some(owner)=>Ok(Some((Arc::new(super::super::store_io::NativeTransport::new(path.into())),Arc::new(owner)))),
        None=>Ok(None),
    })
}

impl SessionStore {
    pub async fn open(path: &Path) -> Result<Self, String> {
        Self::try_open(path).await?.ok_or_else(|| "Recovery drawing is already open".into())
    }
    pub async fn open_with_cache(path: &Path, reads:crate::tile_io::ReadCache) -> Result<Self,String> {
        Self::try_open_with_cache(path,reads).await?.ok_or_else(||"Recovery drawing is already open".into())
    }
    pub async fn try_open(path: &Path) -> Result<Option<Self>, String> {
        Self::try_open_with_cache(path,crate::tile_io::ReadCache::process()).await
    }
    async fn try_open_with_cache(path:&Path,reads:crate::tile_io::ReadCache)->Result<Option<Self>,String> {
        create_directory(path)?;
        let path = &fs::canonicalize(path).map_err(|e| e.to_string())?;
        let Some((owner, writer)) = claim_store(path)? else { return Ok(None) };
        if retired_store(path)? { return Err("This drawing's session copy was retired".into()); }
        sync_directory(path)?;
        create_directory(&path.join("resources"))?;
        create_directory(&path.join("generations"))?;
        create_directory(&path.join("packs"))?;
        Self::initialize(path.into(),owner,writer,reads).await.map(Some)
    }
}

pub(super) fn store_layout(path: &Path) -> Result<bool, String> {
    store_layout_with(path, false)
}
pub(super) fn store_layout_with(path: &Path, terminal: bool) -> Result<bool, String> {
    Ok(metadata_optional(path)?.is_some_and(|metadata| metadata.is_dir())
        && metadata_optional(&path.join(".lock"))?.is_some_and(|metadata| metadata.is_file())
        && metadata_optional(&path.join("resources"))?.map_or(terminal, |metadata| metadata.is_dir())
        && metadata_optional(&path.join("packs"))?.is_none_or(|metadata| metadata.is_dir())
        && metadata_optional(&path.join("generations"))?.map_or(terminal, |metadata| metadata.is_dir()))
}
pub async fn collect_unreferenced_stores(root: &Path, reachable: &BTreeSet<String>, cancelled: &AtomicBool) -> usize {
    let mut retired = 0;
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        if cancelled.load(Ordering::Acquire) { break; }
        if entry.file_name().to_str().is_some_and(|key| !reachable.contains(key)) && collect_unreferenced_store(&entry.path()).await.unwrap_or(false) { retired += 1; }
    }
    retired
}
async fn collect_unreferenced_store(path: &Path) -> Result<bool, String> {
    if !store_layout_with(path, retired_store(path)?)? { return Ok(false); }
    let path = fs::canonicalize(path).map_err(|error| error.to_string())?;
    let Some((owner, writer)) = claim_store(&path)? else { return Ok(false) };
    SessionStore::collect_unreferenced_claim(path, owner, writer).await
}
pub fn holds_checkpoint(path: &Path) -> Result<bool, String> {
    if !metadata_optional(path)?.is_some_and(|metadata| metadata.is_dir()) || retired_store(path)? || metadata_optional(&path.join(".retiring"))?.is_some() { return Ok(false); }
    for head in ["head.0", "head.1", "head.json"] {
        if metadata_optional(&path.join(head))?.is_some() { return Ok(true); }
    }
    Ok(false)
}
pub(super) fn retired_store(path: &Path) -> Result<bool, String> {
    Ok(metadata_optional(&path.join(".retired"))?.is_some())
}

pub(crate) fn sync_file(file: &File) -> std::io::Result<()> {
    #[cfg(target_vendor = "apple")]
    {
        use std::os::fd::AsRawFd;
        unsafe extern "C" { fn fcntl(fd: i32, command: i32, ...) -> i32; }
        const F_FULLFSYNC: i32 = 51;
        if unsafe { fcntl(file.as_raw_fd(), F_FULLFSYNC) } == -1 { return Err(std::io::Error::last_os_error()); }
        Ok(())
    }
    #[cfg(all(unix, not(target_vendor = "apple")))]
    { file.sync_data() }
    #[cfg(windows)]
    { file.sync_all() }
}


pub fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    read_file_bounded(file, limit)
}
pub(super) fn metadata_optional(path: &Path) -> Result<Option<fs::Metadata>, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}
pub(super) fn read_file_bounded(file: File, limit: u64) -> Result<Vec<u8>, String> {
    let length = file.metadata().map_err(|e| e.to_string())?.len();
    if length > limit || length > usize::MAX as u64 { return Err("Recovery metadata exceeds admission limit".into()); }
    let mut bytes = Vec::with_capacity(length as usize);
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit { return Err("Recovery metadata exceeds admission limit".into()); }
    Ok(bytes)
}

pub fn create_directory(path: &Path) -> Result<(), String> {
    if metadata_optional(path)?.is_some_and(|metadata| metadata.is_dir()) { return Ok(()); }
    let parent = path.parent().filter(|parent| !parent.as_os_str().is_empty()).ok_or("Invalid recovery directory")?;
    create_directory(parent)?;
    #[cfg(unix)]
    let mut builder = fs::DirBuilder::new();
    #[cfg(windows)]
    let builder = fs::DirBuilder::new();
    #[cfg(unix)] { use std::os::unix::fs::DirBuilderExt; builder.mode(0o700); }
    match builder.create(path) {
        Ok(()) => {},
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && metadata_optional(path)?.is_some_and(|metadata| metadata.is_dir()) => {},
        Err(error) => return Err(storage_error(error)),
    }
    sync_directory(parent)
}
pub fn sync_directory(path: &Path) -> Result<(), String> {
    #[cfg(unix)] { File::open(path).and_then(|file| file.sync_all()).map_err(storage_error) }
    #[cfg(windows)] { let _ = path; Ok(()) }
}
pub fn atomic_publish(path: &Path, write: impl FnOnce(&mut BufWriter<File>) -> Result<(), String>, ready: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    atomic_publish_checked(path, write, ready).map_err(|error| error.error)
}
pub(super) fn atomic_publish_checked(path: &Path, write: impl FnOnce(&mut BufWriter<File>) -> Result<(), String>, ready: impl FnOnce() -> Result<(), String>) -> Result<(), AtomicReplaceError> {
    #[cfg(unix)] { crate::atomic_file::atomic_write_outcome(path, write, ready) }
    #[cfg(windows)] {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        unsafe extern "system" { fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32; }
        let parent = path.parent().ok_or("Invalid recovery destination")?;
        let parent = fs::canonicalize(if parent.as_os_str().is_empty() { Path::new(".") } else { parent }).map_err(|error| error.to_string())?;
        let destination = parent.join(path.file_name().ok_or("Invalid recovery destination")?);
        let temporary = parent.join(format!(".capy-save-{}", PortableId::random()));
        struct Cleanup(PathBuf);
        impl Drop for Cleanup { fn drop(&mut self) { let _ = fs::remove_file(&self.0); } }
        let cleanup = Cleanup(temporary);
        let mut file = BufWriter::new(OpenOptions::new().create_new(true).write(true).open(&cleanup.0).map_err(|e| e.to_string())?);
        write(&mut file)?;
        file.flush().and_then(|_| file.get_ref().sync_all()).map_err(|e| e.to_string())?;
        drop(file);
        ready()?;
        let from: Vec<u16> = cleanup.0.as_os_str().encode_wide().chain(Some(0)).collect();
        let to: Vec<u16> = destination.as_os_str().encode_wide().chain(Some(0)).collect();
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 1 | 8) } == 0 { return Err(std::io::Error::last_os_error().to_string().into()); }
        Ok(())
    }
}
pub fn atomic_replace(path: &Path, bytes: &[u8]) -> Result<(), String> {
    atomic_replace_checked(path, bytes).map_err(|error| error.error)
}
pub fn atomic_replace_checked(path: &Path, bytes: &[u8]) -> Result<(), AtomicReplaceError> {
    let parent = path.parent().ok_or("Invalid recovery destination")?;
    create_directory(parent)?;
    if let Some(ancestor) = parent.parent().filter(|path| !path.as_os_str().is_empty()) { sync_directory(ancestor)?; }
    atomic_publish_checked(path, |file| file.write_all(bytes).map_err(|e| e.to_string()), || Ok(()))
}
pub(super) fn remove_file(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) { Ok(()) => Ok(()), Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()), Err(error) => Err(error.to_string()) }
}

pub struct NativeStoreOpener;
impl StoreOpener for NativeStoreOpener {
    fn storage_facts<'a>(&'a self,path:&'a Path)->super::super::store_io::FileFuture<'a,super::super::storage_budget::StorageFacts> {
        Box::pin(async move {
            let transport=super::super::store_io::NativeTransport::new(path.into());
            super::super::store_io::FileTransport::storage_facts(&transport).await
        })
    }
    fn open<'a>(&'a self,path:&'a Path,retirement:bool)->super::super::store_io::FileFuture<'a,Option<SessionStore>> {
        Box::pin(async move {
            if !retirement {return SessionStore::open(path).await.map(Some);}
            if retired_store(path)? || !store_layout(path)? {return Ok(None);}
            let path=fs::canonicalize(path).map_err(|error|error.to_string())?;
            let Some((owner,claim))=claim_store(&path)? else {return Err("Recovery drawing is already open".into())};
            Ok(Some(SessionStore::for_retirement(path,owner,claim)))
        })
    }
}
