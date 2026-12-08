use super::*;
use layer_core::package::session_store::{AtomicReplaceError, DrawingStore, SessionLease, collect_unreferenced_stores, preserve, restore_error, set_restore_error, sync_directory};
use layer_host::{Renderer, open::OpenEnvironment, session_stores::{SessionStores, StoreResult}};
use layer_ui::{UiSession, session_recovery::{ClaimedManifest, RecoveryStep, RestoreCause, RestoreChoice, RestoreTicket, SessionCapture, SessionDrawing, SessionManifest, SessionReadError, SessionRecovery}};
use std::{collections::BTreeMap, path::{Component, Path, PathBuf}, sync::{Arc, Mutex, MutexGuard, atomic::AtomicBool}};

const PREPARING: u64 = layer_ui::MAX_SESSION_DRAWING_ID + 1;
const INTERRUPTED: &str = "Restore was interrupted.";

pub(crate) struct WindowDisk {
    path: PathBuf,
    _owner: SessionLease,
    stores: SessionStores,
    startup: Mutex<Option<layer_ui::SessionStamp>>,
    recovered: bool,
    recovery: Mutex<SessionRecovery>,
    attempt: Mutex<Option<RestoreTicket>>,
    published_sequence: Mutex<u64>,
}
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> { mutex.lock().unwrap_or_else(|e| e.into_inner()) }
impl WindowDisk {
    fn recovery(&self) -> MutexGuard<'_, SessionRecovery> { lock(&self.recovery) }
    fn publisher(&self) -> MutexGuard<'_, u64> { lock(&self.published_sequence) }
    fn startup(&self, a: &CapyApple) -> Option<layer_ui::SessionStamp> {
        let selected = a.window.documents.selected();
        let stamp = lock(&self.startup).clone()?;
        (a.window.documents.order() == [selected] && self.recovery().replaceable(selected) && a.host.session.can_replace_startup_session(&stamp)).then_some(stamp)
    }
    fn end(&self, ticket: Option<&RestoreTicket>, result: Result<u64, String>) -> Result<bool, String> {
        let mut open = lock(&self.attempt);
        let Some(current) = open.as_ref().filter(|current| ticket.is_none_or(|ticket| ticket == *current)) else { return Ok(false) };
        self.recovery().end(current, result)?;
        *open = None;
        Ok(true)
    }
    fn publish(&self, _publisher: &MutexGuard<'_, u64>) -> Result<SessionManifest, AtomicReplaceError> {
        let manifest = self.recovery().manifest().clone();
        manifest.publish_checked(&self.path.join("window.json")).map(|()| manifest)
    }
    fn live_keys(&self, ids: &[u64]) -> Vec<String> {
        self.stores.bindings().into_iter().filter(|(id, _)| ids.contains(id)).map(|(_, binding)| binding.key().to_owned()).collect()
    }
    fn member_ids(&self) -> Vec<u64> { self.recovery().manifest().drawings.iter().map(|drawing| drawing.id).collect() }
}
pub struct CapySessionTask(Mutex<SessionJob>);
pub struct CapySessionDestination(layer_ui::DestinationFingerprint);
pub type SessionDestinationObserver = unsafe extern "C" fn(*const c_char, *mut std::ffi::c_void) -> u64;
struct SessionOpen {
    sessions: PathBuf,
    scene: String,
    adopt: bool,
}
fn has_drawings(directory: &Path) -> Result<bool, SessionReadError> {
    Ok(SessionManifest::read(&directory.join("window.json"))?.is_some_and(|manifest| !manifest.drawings.is_empty()))
}
/// The scene's own session or, when it has no drawings and `adopt` is set, the
/// newest unlocked session that has drawings, renamed to the scene.
fn claim(mut open: SessionOpen) -> Result<(PathBuf, SessionLease, Option<String>), String> {
    let mut parts = Path::new(&open.scene).components();
    if !matches!((parts.next(), parts.next()), (Some(Component::Normal(_)), None)) {
        return Err("Invalid editing session".into());
    }
    open.sessions = layer_core::package::session_store::import_session_directories(&open.sessions, "window.json", ".lock")?;
    let own = open.sessions.join(&open.scene);
    let lease = SessionLease::claim(&own)?.ok_or("This editing session is already open")?;
    match SessionManifest::read_claimed(&own.join("window.json"))? {
        ClaimedManifest::SetAside { error, preserved } => return Ok((own, lease, Some(format!("Could not read the saved drawing list: {error}\nOriginal files preserved at {}", preserved.display())))),
        ClaimedManifest::Ready(manifest) if !manifest.drawings.is_empty() => return Ok((own, lease, None)),
        _ if !open.adopt => return Ok((own, lease, None)),
        _ => {}
    }
    let mut candidates = Vec::new();
    for entry in std::fs::read_dir(&open.sessions).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path != own && !entry_name_is_preserved(&path) && let Ok(modified) = std::fs::metadata(path.join("window.json")).and_then(|metadata| metadata.modified()) {
            candidates.push((modified, path));
        }
    }
    candidates.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
    for (_, candidate) in candidates {
        if !has_drawings(&candidate).unwrap_or(false) { continue; }
        let Ok(Some(adopted)) = SessionLease::claim(&candidate) else { continue };
        preserve(&own)?;
        std::fs::rename(&candidate, &own).map_err(|e| e.to_string())?;
        sync_directory(&open.sessions)?;
        return Ok((own, adopted, None));
    }
    Ok((own, lease, None))
}
fn entry_name_is_preserved(path: &Path) -> bool { path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("preserved-")) }
fn record_failure(path: &Path, error: String) -> String {
    match set_restore_error(path, Some(&error)) {
        Ok(()) => error,
        Err(diagnostic) => format!("{error}\nCould not record the restore failure: {diagnostic}"),
    }
}
fn cause_text(cause: RestoreCause) -> String {
    match cause {
        RestoreCause::Failed(error) => error,
        RestoreCause::Interrupted { previous: Some(error) } => format!("{INTERRUPTED} Previous failure: {error}"),
        RestoreCause::Interrupted { previous: None } => "A drawing interrupted the previous restart. Its saved session has been preserved.".into(),
    }
}
struct Claim {
    open: Option<SessionOpen>,
    placeholder: Option<u64>,
    startup: Option<layer_ui::SessionStamp>,
    writer: layer_ui::AssetWriter,
    disk: Option<Arc<WindowDisk>>,
    warning: Option<String>,
    adopted: bool,
}
impl Claim {
    fn work(&mut self) -> Result<(), String> {
        let (path, owner, warning) = claim(self.open.take().ok_or("Session storage is unavailable")?)?;
        let saved = SessionManifest::read(&path.join("window.json"))?;
        let causes: BTreeMap<_, _> = saved.iter().flat_map(|manifest| &manifest.drawings).filter_map(|drawing| {
            match restore_error(&path.join(&drawing.key)) {
                Ok(cause) => cause.map(|cause| (drawing.key.clone(), cause)),
                Err(error) => Some((drawing.key.clone(), format!("Could not read the saved failure: {error}"))),
            }
        }).collect();
        let recovery = SessionRecovery::claim(saved.clone().unwrap_or_default(), causes, self.placeholder)?;
        let disk = WindowDisk { stores: SessionStores::native(path.clone(), Arc::new(|| {})), path, _owner: owner, startup: Mutex::new(self.startup.take()),
            recovered: saved.as_ref().is_some_and(|manifest| !manifest.clean_exit), recovery: Mutex::new(recovery), attempt: Mutex::new(None), published_sequence: Mutex::new(0) };
        let published = if saved.is_some() { disk.publish(&disk.publisher()).err().map(|failure| failure.error) } else { None };
        self.warning = warning.into_iter().chain(published).reduce(|first, second| format!("{first}\n\n{second}"));
        self.disk = Some(Arc::new(disk));
        Ok(())
    }
    fn adopt(&mut self, a: &mut CapyApple) -> Result<(), String> {
        if a.session_disk.is_some() { return Err("This editing session is already open".into()); }
        let disk = self.disk.clone().ok_or("The editing session is unavailable")?;
        a.window.documents.reserve_identities(&disk.member_ids())?;
        disk.stores.set_wake(a.host.wake_callback());
        disk.stores.attach_window(&a.window, &a.host)?;
        a.session_disk = Some(disk);
        self.adopted = true;
        a.host.invalidate_snapshot();
        Ok(())
    }
}
struct Attempt {
    disk: Arc<WindowDisk>,
    ticket: Option<RestoreTicket>,
    key: String,
    outcome: Option<Result<u64, String>>,
    environment: OpenEnvironment,
    candidate: Option<Box<UiSession<Renderer>>>,
    unadopted: Vec<Box<UiSession<Renderer>>>,
    retired: Vec<Box<layer_render_wgpu::WgpuRasterizer>>,
}
impl Drop for Attempt {
    fn drop(&mut self) { let _ = self.end(Err(INTERRUPTED.into())); }
}
impl Attempt {
    fn end(&mut self, result: Result<u64, String>) -> Result<(), String> {
        let Some(ticket) = self.ticket.take() else { return Ok(()) };
        self.disk.stores.release_binding(PREPARING);
        if self.disk.end(Some(&ticket), result.clone())? { self.outcome = Some(result); }
        Ok(())
    }
    fn work(&mut self, observe: Option<SessionDestinationObserver>, context: *mut std::ffi::c_void) -> Result<(), String> {
        let result = self.arm().and_then(|()| self.prepare(observe, context));
        match result {
            Ok(candidate) => { self.candidate = Some(candidate); Ok(()) }
            Err(error) => { self.end(Err(error.clone()))?; Err(error) }
        }
    }
    fn arm(&self) -> Result<(), String> {
        let ticket = self.ticket.as_ref().ok_or("This restore already ended")?;
        if let Err(failure) = self.disk.publish(&self.disk.publisher()) && !failure.published { return Err(failure.error); }
        self.disk.recovery().arm(ticket).map(drop)
    }
    fn prepare(&mut self, observe: Option<SessionDestinationObserver>, context: *mut std::ffi::c_void) -> Result<Box<UiSession<Renderer>>, String> {
        let stores = self.disk.stores.clone();
        stores.adopt(PREPARING, &self.key)?;
        let StoreResult::Restored { session, recovered_previous } = stores.restore(PREPARING, self.environment.limits())?.wait_on_worker()? else {
            return Err("Unexpected drawing storage reply".into());
        };
        let restore = *session.ok_or("A saved drawing is missing; its editing session has been preserved")?;
        self.environment.admit_sessions(std::iter::once(&restore.editor))?;
        let observed = restore.state.location.as_ref().and_then(|location| {
            let uri = CString::new(location.uri.as_str()).ok()?;
            let fingerprint = unsafe { observe?(uri.as_ptr(), context) };
            handles::take::<CapySessionDestination>(fingerprint).map(|fingerprint| fingerprint.0)
        });
        self.environment.use_store(&stores, PREPARING)?;
        let mut candidate = self.environment.prepare(restore.document().clone(), || false)?;
        let restored = candidate.restore_session(restore, self.disk.recovered || recovered_previous, observed)?;
        candidate.defer_publication(restored);
        candidate.set_document_replacement(false);
        let deadline = std::time::Instant::now() + layer_host::open::PREPARE_DEADLINE;
        loop {
            candidate.renderer_mut().0.as_mut().ok_or("The canvas is unavailable")?.poll_startup().map_err(|error| error.to_string())?;
            candidate.frame_deferring_publication(0, 0)?;
            if candidate.can_park_document() && layer_host::open::canvas_presentable(&candidate)
                && candidate.retained_document_tiles().try_blobs()?.is_some() { return Ok(candidate); }
            if std::time::Instant::now() >= deadline { return Err("The saved drawing could not finish preparing".into()); }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
    fn adopt(&mut self, a: &mut CapyApple) -> Result<(), String> {
        if let Err(error) = self.commit(a) { self.end(Err(error.clone()))?; return Err(error); }
        a.host.invalidate_snapshot();
        a.window.documents.reserve_identities(&self.disk.member_ids())?;
        self.disk.stores.attach_window(&a.window, &a.host).map(drop)
    }
    fn commit(&mut self, a: &mut CapyApple) -> Result<(), String> {
        let ticket = self.ticket.clone().ok_or("This restore already ended")?;
        let candidate = self.candidate.take().ok_or("The saved drawing is not prepared")?;
        let selected = a.window.documents.selected();
        let saved = {
            let recovery = self.disk.recovery();
            recovery.manifest().drawings.iter().find(|drawing| drawing.key == self.key).map(|drawing| drawing.id).filter(|_| recovery.armed(&ticket))
        };
        let Some(saved) = saved else { self.unadopted.push(candidate); return Err("This restore already ended".into()) };
        let id = if let Some(startup) = self.disk.startup(a) {
            let mut candidates = vec![(saved, candidate)];
            match a.window.restore_sessions(&mut a.host, &mut candidates, saved, startup, |session| session) {
                Ok(retired) => self.retired = retired,
                Err(error) => { self.unadopted.extend(candidates.into_iter().map(|(_, candidate)| candidate)); return Err(error); }
            }
            self.disk.stores.release_binding(selected);
            a.document_retired();
            saved
        } else {
            let mut candidate = Some(candidate);
            match a.window.hydrate_restored(&mut a.host, &mut candidate, saved, |session| session) {
                Ok((id, retired)) => { self.retired.extend(retired); id }
                Err(error) => { self.unadopted.extend(candidate); return Err(error); }
            }
        };
        *lock(&self.disk.startup) = None;
        self.disk.stores.remap(&[(PREPARING, id)]);
        self.end(Ok(id))
    }
    fn finish(&mut self) -> Result<(), String> {
        self.end(Err(INTERRUPTED.into()))?;
        let published = self.disk.publish(&self.disk.publisher());
        let path = self.disk.path.join(&self.key);
        match &self.outcome {
            Some(Err(error)) => { record_failure(&path, error.clone()); }
            Some(Ok(_)) if published.is_ok() => { let _ = set_restore_error(&path, None); }
            _ => {}
        }
        published.map(drop).map_err(|failure| failure.error)
    }
}
struct Capture {
    disk: Arc<WindowDisk>,
    drawings: Vec<SessionDrawing>,
    captures: Vec<(DrawingStore, SessionCapture, layer_ui::SessionStamp)>,
    closing: Vec<String>,
    collect: bool,
    active: u64,
    clean_exit: bool,
    force: bool,
    deferred: bool,
    sequence: u64,
    committed: bool,
}
impl Capture {
    fn write(&mut self) -> Result<(), String> {
        let disk = self.disk.clone();
        let mut published = disk.publisher();
        if self.sequence <= *published { return Err("A newer editing session was already saved".into()); }
        let members: Vec<_> = disk.recovery().manifest().drawings.iter().map(|drawing| drawing.key.clone()).collect();
        for key in self.closing.iter().filter(|key| members.contains(key)) {
            disk.stores.prepare_retirement(key)?.wait_on_worker()?;
        }
        disk.recovery().stage(self.drawings.clone(), self.active)?;
        disk.publish(&published).map_err(|failure| failure.error)?;
        *published = self.sequence;
        for (binding, capture, stamp) in std::mem::take(&mut self.captures) {
            disk.stores.checkpoint_bound(&binding, capture, stamp, self.force, None)?.wait_on_worker()?;
        }
        {
            let mut recovery = disk.recovery();
            for key in &self.closing { recovery.close(key)?; }
            recovery.checkpoint(self.drawings.clone(), self.active, self.clean_exit)?;
        }
        let manifest = match disk.publish(&published) {
            Ok(manifest) => manifest,
            Err(error) => {
                self.committed = error.published && !self.closing.is_empty();
                return Err(error.error);
            }
        };
        self.committed = !self.deferred;
        for key in &self.closing {
            if let Ok(reply) = disk.stores.retire_copy(key) { let _ = reply.wait_on_worker(); }
        }
        if !self.collect { return Ok(()); }
        let reachable = manifest.drawings.iter().map(|drawing| drawing.key.clone())
            .chain(disk.stores.bindings().into_iter().map(|(_, binding)| binding.key().to_owned())).collect();
        pollster::block_on(collect_unreferenced_stores(&disk.path, &reachable, &AtomicBool::new(false)));
        Ok(())
    }
}
enum SessionWork {
    Claim(Box<Claim>),
    Attempt(Box<Attempt>),
    Capture(Capture),
}
struct SessionJob {
    work: SessionWork,
    error: Option<CString>,
}
impl Drop for SessionJob {
    fn drop(&mut self) {
        if let SessionWork::Claim(claim) = &self.work && !claim.adopted {
            claim.writer.storage_failed(self.error.as_ref().map_or_else(||"Drawing storage owner closed".into(),|error|error.to_string_lossy().into_owned()));
        }
    }
}
fn session_task(work: SessionWork) -> u64 { handles::store(CapySessionTask(Mutex::new(SessionJob { work, error: None }))) }
impl CapyApple {
    fn session_capture(&mut self, disk: Arc<WindowDisk>, closing_tabs: &[u64], mut closing: Vec<String>, collect: bool, clean_exit: bool, force: bool) -> Result<u64, String> {
        self.session_capture_sequence = self.session_capture_sequence.checked_add(1).ok_or("Editing session capture sequence exhausted")?;
        if clean_exit { disk.end(None, Err(layer_ui::bootstrap_view(self.host.session.localization()).editor_closed.to_string()))?; }
        let selected = self.window.documents.selected();
        let startup = disk.startup(self).is_some();
        if !startup { *lock(&disk.startup) = None; }
        let order: Vec<_> = self.window.documents.order().iter().copied().filter(|id| !closing_tabs.contains(id) && !(startup && *id == selected)).collect();
        let active = if order.contains(&selected) { selected } else { order.first().copied().unwrap_or(0) };
        closing.extend(disk.live_keys(closing_tabs));
        let (mut drawings, mut captures, mut deferred) = (Vec::new(), Vec::new(), false);
        for id in order {
            let (session, binding) = (self.window.session(&self.host, id)?, disk.stores.bind(id, None)?);
            let stamp = session.session_stamp();
            drawings.push(SessionDrawing { id, key: binding.key().to_owned() });
            if disk.stores.checkpoint_due(id, stamp.clone(), force)? { captures.push((binding, session.capture_session()?, stamp)); }
            else { deferred |= !disk.stores.is_current(id, &stamp); }
        }
        Ok(session_task(SessionWork::Capture(Capture { disk, drawings, captures, closing, collect, active, clean_exit, force, deferred,
            sequence: self.session_capture_sequence, committed: false })))
    }
}

/// # Safety
/// Serial owner; sessions and scene are UTF-8 and the returned job is owned by
/// the file worker. `adopt` lets a scene without drawings take over another
/// unlocked session that has some.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn capy_apple_session_open(app: u64, sessions: *const c_char, scene: *const c_char, adopt: bool) -> u64 {
    let Some(mut lease_a)=handles::app(app) else { return 0; };
    let a=&mut *lease_a;
    let opened=a.perform(|a| {
        if a.session_disk.is_some() { return Err("This editing session is already open".into()); }
        let open = SessionOpen { sessions: PathBuf::from(unsafe { project::read_title(sessions) }?),
            scene: unsafe { project::read_title(scene) }?.to_owned(), adopt };
        let (selected, stamp) = (a.window.documents.selected(), a.host.session.session_stamp());
        let startup = (a.window.documents.order() == [selected] && a.host.session.can_replace_startup_session(&stamp)).then_some(stamp);
        Ok(session_task(SessionWork::Claim(Box::new(Claim { open: Some(open), placeholder: startup.is_some().then_some(selected), startup, writer: a.host.session.asset_writer(),
            disk: None, warning: None, adopted: false }))))
    });
    if opened.is_none() && let Some(error)=&a.error {a.host.session.storage_failed(error.to_string_lossy().into_owned());}
    opened.unwrap_or(0)
}
/// # Safety
/// Serial owner after the session opened. Returns the next drawing to restore,
/// or zero when none remains (read the choices) or on error.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn capy_apple_session_restore_next(app: u64) -> u64 {
    let Some(mut lease_a)=handles::app(app) else { return 0; };
    let a=&mut *lease_a;
    a.perform(|a| {
        let Some(disk) = a.session_disk.clone() else { return Ok(0) };
        let live = disk.live_keys(a.window.documents.order());
        let RecoveryStep::Attempt(drawing) = disk.recovery().next(&live.iter().map(String::as_str).collect::<Vec<_>>()) else { return Ok(0) };
        a.window.documents.reserve_identities(&disk.member_ids())?;
        let environment = OpenEnvironment::capture(&a.host.session,
            a.window.documents.admission(&a.host.session.retained_document_tiles()), a.host.renderer_options())?;
        let (ticket, _) = disk.recovery().begin(&drawing.key)?;
        *lock(&disk.attempt) = Some(ticket.clone());
        Ok(session_task(SessionWork::Attempt(Box::new(Attempt { disk, ticket: Some(ticket), key: drawing.key, outcome: None, environment,
            candidate: None, unadopted: Vec::new(), retired: Vec::new() }))))
    }).unwrap_or(0)
}
/// # Safety
/// Serial owner. Owned JSON array of `{id, key, error}` for drawings the painter
/// must choose for; empty when restoring is finished.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn capy_apple_session_choices(app: u64) -> u64 {
    let Some(mut lease_a)=handles::app(app) else { return 0; };
    let a=&mut *lease_a;
    a.perform(|a| {
        let choices = match &a.session_disk {
            Some(disk) => match disk.recovery().next(&disk.live_keys(a.window.documents.order()).iter().map(String::as_str).collect::<Vec<_>>()) {
                RecoveryStep::Choose(choices) => choices,
                _ => Vec::new(),
            },
            None => Vec::new(),
        };
        let choices: Vec<_> = choices.into_iter().map(|(drawing, cause)| serde_json::json!({"id": drawing.id, "key": drawing.key, "error": cause_text(cause)})).collect();
        CString::new(serde_json::to_string(&choices).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
    }).map_or(0, handles::text)
}
/// # Safety
/// Serial owner; key names a drawing from capy_apple_session_choices. `later`
/// stops offering it until the next start; otherwise it is attempted again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn capy_apple_session_choose(app: u64, key: *const c_char, later: bool) -> i32 {
    let Some(mut lease_a)=handles::app(app) else { return -1; };
    let a=&mut *lease_a;
    a.perform(|a| {
        let disk = a.session_disk.clone().ok_or("The editing session is not open")?;
        let key = unsafe { project::read_title(key) }?;
        disk.recovery().choose(&key, if later { RestoreChoice::Later } else { RestoreChoice::Retry }).map(drop)
    }).map_or(-1, |_| 0)
}
/// # Safety
/// Serial owner after the session opened; exclusion 0 retains all drawings,
/// u64::MAX closes every open drawing of the window, otherwise it closes one tab.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn capy_apple_session_capture(app: u64, exclusion: u64, clean_exit: bool, force: bool) -> u64 {
    let Some(mut lease_a)=handles::app(app) else { return 0; };
    let a=&mut *lease_a;
    a.perform(|a| {
        let disk = a.session_disk.clone().ok_or("The editing session is not open")?;
        let closing = match exclusion { 0 => Vec::new(), u64::MAX => a.window.documents.order().to_vec(), id => vec![id] };
        a.session_capture(disk, &closing, Vec::new(), exclusion == 0 || exclusion == u64::MAX, clean_exit, force)
    }).unwrap_or(0)
}
/// # Safety
/// Serial owner; key names a drawing from capy_apple_session_choices. The job
/// checkpoints the open drawings and removes that drawing from the session.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn capy_apple_session_discard(app: u64, key: *const c_char) -> u64 {
    let Some(mut lease_a)=handles::app(app) else { return 0; };
    let a=&mut *lease_a;
    a.perform(|a| {
        let disk = a.session_disk.clone().ok_or("The editing session is not open")?;
        let key = unsafe { project::read_title(key) }?;
        a.session_capture(disk, &[], vec![key], false, false, true)
    }).unwrap_or(0)
}
/// # Safety
/// Open and capture jobs run on the file worker, restore jobs on a separate
/// worker; no concurrent calls use this task. The observer transfers a
/// fingerprint handle from capy_session_destination_read or returns zero.
/// Its context remains valid until this call returns, including on the worker.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn capy_session_work(task: u64, observe: Option<SessionDestinationObserver>, context: *mut std::ffi::c_void) -> i32 {
    let Some(lease_task)=handles::shared::<CapySessionTask>(task) else { return -1; };
    let task=&*lease_task;
    let context = context as usize;
    on_large_stack("capy-session", || {
        let mut job = task.0.lock().unwrap_or_else(|e| e.into_inner());
        let result = catch_unwind(AssertUnwindSafe(|| match &mut job.work {
            SessionWork::Claim(claim) => claim.work(),
            SessionWork::Attempt(attempt) => attempt.work(observe, context as *mut std::ffi::c_void),
            SessionWork::Capture(capture) => capture.write(),
        })).unwrap_or_else(|payload| Err(layer_host::panic_diagnostic(&*payload)));
        match result {
            Ok(()) => 0,
            Err(message) => {
                if let SessionWork::Attempt(attempt) = &mut job.work { let _ = attempt.end(Err(message.clone())); }
                job.error = CString::new(message.replace('\0', " ")).ok(); -1
            }
        }
    }).unwrap_or_else(|error| {
        task.0.lock().unwrap_or_else(|e| e.into_inner()).error = CString::new(error.replace('\0', " ")).ok();
        -1
    })
}
/// # Safety
/// File worker only. The borrowed descriptor is exclusively readable at offset
/// zero for this call; the returned allocation transfers to the session observer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn capy_session_destination_read(fd: i32) -> u64 {
    use std::os::fd::BorrowedFd;
    if fd < 0 { return 0; }
    let result = unsafe { BorrowedFd::borrow_raw(fd) }.try_clone_to_owned().ok()
        .and_then(|fd| layer_ui::DestinationFingerprint::read(std::fs::File::from(fd)).ok());
    result.map_or(0, |fingerprint| handles::mutable(CapySessionDestination(fingerprint)))
}
/// # Safety
/// Releases an observation not transferred to capy_session_work.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn capy_session_destination_free(fingerprint: u64) {
    handles::free::<CapySessionDestination>(fingerprint);
}
/// # Safety
/// Serial owner after successful work: installs an opened session, or adds a
/// prepared drawing, replacing the untouched startup drawing when it still can.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn capy_apple_session_adopt(app: u64, task: u64) -> i32 {
    let (Some(mut lease_a),Some(lease_task))=(handles::app(app),handles::shared::<CapySessionTask>(task)) else { return -1; };
    let (a,task)=(&mut *lease_a,&*lease_task);
    a.perform(|a| {
        let mut job = task.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(error) = &job.error { return Err(error.to_string_lossy().into_owned()); }
        match &mut job.work {
            SessionWork::Claim(claim) => claim.adopt(a),
            SessionWork::Attempt(attempt) => attempt.adopt(a),
            SessionWork::Capture(_) => Err("A checkpoint has nothing to adopt".into()),
        }
    }).map_or(-1, |_| 0)
}
/// # Safety
/// File worker after a restore job's work and adoption, including failed ones:
/// ends the attempt if adoption never ran and publishes its outcome.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn capy_session_restore_finished(task: u64) -> i32 {
    let Some(lease_task)=handles::shared::<CapySessionTask>(task) else { return -1; };
    let task=&*lease_task;
    let mut job = task.0.lock().unwrap_or_else(|e| e.into_inner());
    let result = match &mut job.work {
        SessionWork::Attempt(attempt) => attempt.finish(),
        _ => Err("The editing session job is not a restore".into()),
    };
    match result { Ok(()) => 0, Err(error) => { job.error = CString::new(error.replace('\0', " ")).ok(); -1 } }
}
/// # Safety
/// Task must remain alive for this call; release the result with capy_apple_string_free.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn capy_session_error(task: u64) -> u64 {
    handles::shared::<CapySessionTask>(task).and_then(|task| {
        let job = task.0.lock().unwrap_or_else(|e| e.into_inner());
        job.error.clone().or_else(|| match &job.work {
            SessionWork::Claim(claim) => claim.warning.as_ref().and_then(|text| CString::new(text.replace('\0', " ")).ok()),
            _ => None,
        })
    })
        .map_or(0, handles::text)
}
/// # Safety
/// Worker completion must precede this read.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn capy_session_committed(task: u64) -> bool {
    handles::shared::<CapySessionTask>(task).is_some_and(|task| matches!(&task.0.lock().unwrap_or_else(|e| e.into_inner()).work, SessionWork::Capture(capture) if capture.committed))
}
/// # Safety
/// No outstanding task calls. Free on the file worker.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn capy_session_free(task: u64) {
    handles::free::<CapySessionTask>(task);
}

#[unsafe(no_mangle)]
pub extern "C" fn capy_session_checkpoint_interval_ms()->u64 {SessionStores::checkpoint_interval_ms()}

#[unsafe(no_mangle)]
pub extern "C" fn capy_session_set_background(background:bool) {layer_core::package::session_store::CompactionActivity::set_background(background);}
