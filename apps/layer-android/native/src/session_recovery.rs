use crate::android::{error, fail, or_throw, read};
use jni::{JNIEnv, JavaVM, objects::{GlobalRef, JClass, JString, JValue}, sys::{jboolean, jlong}};
use layer_core::package::session_store::DrawingStore;
use layer_host::{Renderer, open::OpenEnvironment,session_stores::{SessionStores,StoreResult}};
use layer_ui::{UiSession, session_recovery::{ClaimedManifest, RecoveryStep, RestoreCause, RestoreChoice, RestoreTicket, SessionCapture, SessionDrawing, SessionManifest, SessionRecovery, SessionRestore}};
use std::{path::{Path, PathBuf}, sync::{Mutex, MutexGuard, atomic::AtomicBool}};
use std::time::{Duration, Instant};
use std::{fs::File, os::fd::FromRawFd};
use std::{cell::RefCell, rc::Rc, sync::Arc};

const ATTEMPT_ALIAS: u64 = u64::MAX;

struct AttemptStore { stores: SessionStores, binding: DrawingStore }
impl Drop for AttemptStore {
    fn drop(&mut self) { self.stores.release_binding(ATTEMPT_ALIAS); }
}

pub(crate) struct Recovery {
    path: PathBuf,
    stamp: layer_ui::SessionStamp,
    recovered: bool,
    owner: Mutex<SessionRecovery>,
    published: Mutex<Option<SessionManifest>>,
}
struct Publication { replaced: bool, written: bool, error: Option<String> }
impl Publication {
    fn json(&self) -> String { serde_json::json!({"published": self.replaced, "error": self.error}).to_string() }
}
impl Recovery {
    fn owner(&self) -> Result<MutexGuard<'_, SessionRecovery>, String> { self.owner.lock().map_err(error) }
    fn publish(&self, published: &mut Option<SessionManifest>) -> Result<Publication, String> {
        let manifest = self.owner()?.manifest().clone();
        if published.as_ref() == Some(&manifest) { return Ok(Publication { replaced: true, written: false, error: None }); }
        Ok(match manifest.publish_checked(&self.path) {
            Ok(()) => { *published = Some(manifest); Publication { replaced: true, written: true, error: None } }
            Err(failure) => { *published = None; Publication { replaced: failure.published, written: failure.published, error: Some(failure.error) } }
        })
    }
    fn update<T>(&self, change: impl FnOnce(&mut SessionRecovery) -> Result<T, String>) -> Result<(T, Publication), String> {
        let mut published = self.published.lock().map_err(error)?;
        let value = change(&mut *self.owner()?)?;
        Ok((value, self.publish(&mut published)?))
    }
    fn placeholder(&self, owner: &SessionRecovery, app: &crate::app::App) -> Option<u64> {
        let selected = app.window.documents.selected();
        (owner.replaceable(selected) && app.window.documents.order().len() == 1 && app.host.session.can_replace_startup_session(&self.stamp)).then_some(selected)
    }
    fn reserve(&self, owner: &SessionRecovery, app: &mut crate::app::App) -> Result<(), String> {
        app.window.documents.reserve_identities(&owner.manifest().drawings.iter().map(|drawing| drawing.id).collect::<Vec<_>>())
    }
}

struct SessionOwner { object: GlobalRef, vm: Arc<JavaVM>, failure: Rc<RefCell<Option<String>>> }
impl Drop for SessionOwner {
    fn drop(&mut self) {
        let result = (|| {
            let mut env = self.vm.attach_current_thread().map_err(error)?;
            let result = env.call_method(self.object.as_obj(), "close", "()V", &[]).map(|_| ()).map_err(error);
            if result.is_err() { let _ = env.exception_clear(); }
            result
        })();
        if let Err(error) = result { self.failure.borrow_mut().get_or_insert(error); }
    }
}

enum Work {
    Capture {capture:Option<Box<SessionCapture>>,stamp:Box<layer_ui::SessionStamp>},
    Restore { environment: Box<OpenEnvironment>, pending: Option<Box<(SessionRestore,bool)>>, candidate: Option<Box<UiSession<Renderer>>>, storage: Option<AttemptStore> },
    Retired { _renderers: Vec<Box<layer_render_wgpu::WgpuRasterizer>> },
}
struct Task { generation: u64, work: Work }

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionSettle(mut env: JNIEnv, _: JClass, handle: jlong, now: jlong) {
    crate::jni_entry!(env, handle, capy_app, {
    let result = capy_app.host.prepare_canvas_frame(now.max(0) as u64,now.max(0) as u64,true);
    fail(&mut env,result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionStamp(mut env: JNIEnv, _: JClass, handle: jlong, id: jlong) -> jni::sys::jstring {
    crate::jni_entry!(env, handle, capy_app, {
    let result = (|| {
        let a = &mut *capy_app;
        serde_json::to_string(&a.window.session(&a.host, id as u64)?.session_stamp()).map_err(error)
    })();
    crate::android::string(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionCapture(mut env: JNIEnv, _: JClass, handle: jlong, id: jlong) -> jlong {
    crate::jni_entry!(env, handle, capy_app, {
    let result = (|| {
        let a = &mut *capy_app;
        let session = a.window.session(&a.host, id as u64)?;
        if session.recovery_document().busy { return Ok(0); }
        crate::inspection::owned(Task {
            generation: a.gpu_generation,
            work: Work::Capture {capture:Some(Box::new(session.capture_session()?)),stamp:Box::new(session.session_stamp())},
        })
    })();
    or_throw(&mut env, result, 0)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionStoresOpen(mut env:JNIEnv,_:JClass,directory:JString)->jlong {
    crate::jni_entry!(env, {
        let result=read(&mut env,&directory).and_then(|path|crate::inspection::owned(SessionStores::native(path.into(),Arc::new(||{}))));
        or_throw(&mut env,result,0)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionBind(mut env:JNIEnv,_:JClass,stores:jlong,id:jlong,key:JString)->jni::sys::jstring {
    crate::jni_entry!(env, {
        let key=if key.is_null() {None}else {Some(read(&mut env,&key)?)};
        let stores=crate::inspection::borrow::<SessionStores>(stores)?;
        let result=match key {Some(key)=>stores.adopt(id as u64,&key),None=>stores.bind(id as u64,None)}.map(|binding|binding.key().to_owned());
        crate::android::string(&mut env,result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionWatchPressure(mut env:JNIEnv,_:JClass,handle:jlong,stores:jlong) {
    crate::jni_entry!(env,handle,capy_app, {
        let stores=crate::inspection::borrow::<SessionStores>(stores)?;
        stores.set_wake(capy_app.host.wake_callback());
        stores.attach_window(&capy_app.window,&capy_app.host)?;
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionCheckpointInterval(mut env:JNIEnv,_:JClass)->jlong {
    crate::jni_entry!(env, {SessionStores::checkpoint_interval_ms() as jlong})
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionCheckpointNeeded(mut env:JNIEnv,_:JClass,stores:jlong,id:jlong,stamp:JString,force:jboolean)->jboolean {
    crate::jni_entry!(env, {
        let stamp=serde_json::from_str(&read(&mut env,&stamp)?).map_err(error)?;
        let result=crate::inspection::borrow::<SessionStores>(stores)?.checkpoint_due(id as u64,stamp,force!=0).map(u8::from);
        or_throw(&mut env,result,0)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionImport(mut env: JNIEnv, _: JClass, directory: JString) -> jni::sys::jstring {
    crate::jni_entry!(env, {
    let result = (|| {
        let root = read(&mut env, &directory)?;
        let vm = Arc::new(env.get_java_vm().map_err(error)?); let failure = Rc::new(RefCell::new(None));
        let result = layer_core::package::session_store::import_session_directories_with_owner(Path::new(&root), "session.json", "owner.lock", |lock| {
            let path = env.new_string(lock.parent().ok_or("Invalid session owner path")?.to_string_lossy()).map_err(error)?;
            let path = env.auto_local(path);
            let owner = env.call_static_method("art/capycanvas/SessionOwners", "claim", "(Ljava/lang/String;)Ljava/lang/AutoCloseable;", &[JValue::Object(path.as_ref())]).and_then(|value| value.l()).map_err(error)?;
            let owner = env.auto_local(owner);
            if owner.is_null() { return Ok(None); }
            let object = match env.new_global_ref(&owner) {
                Ok(object) => object,
                Err(error) => { let _ = env.exception_clear(); let _ = env.call_method(&owner, "close", "()V", &[]); let _ = env.exception_clear(); return Err(crate::android::error(error)); }
            };
            Ok(Some(SessionOwner { object, vm: vm.clone(), failure: failure.clone() }))
        });
        let release = failure.borrow_mut().take();
        if let Some(error) = release { return Err(error); }
        result.map(|path| path.to_string_lossy().into_owned()).map_err(String::from)
    })();
    crate::android::string(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionStoresFree(mut env: JNIEnv, _: JClass, store: jlong) {
    crate::jni_entry!(env, {
    if store != 0 { crate::inspection::release::<SessionStores>(store)?; }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionStoreRetire(mut env: JNIEnv, _: JClass, store: jlong,id:jlong) {
    crate::jni_entry!(env, {
    fail(&mut env, crate::inspection::borrow::<SessionStores>(store)?.retire(id as u64)?.wait_on_worker().map(|_|()))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionStorePrepareRetirement(mut env: JNIEnv, _: JClass, store: jlong,id:jlong) {
    crate::jni_entry!(env, {
    let stores=crate::inspection::borrow::<SessionStores>(store)?.clone();let binding=stores.bind(id as u64,None)?;
    fail(&mut env,stores.prepare_retirement(binding.key())?.wait_on_worker().map(|_|()))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionCommit(mut env: JNIEnv, _: JClass, task: jlong, store: jlong,id:jlong) {
    crate::jni_entry!(env, {
    let mut task_owner = crate::inspection::borrow::<Task>(task)?;let task=&mut *task_owner;
    let stores=crate::inspection::borrow::<SessionStores>(store)?.clone();
    let result = crate::inspection::on_worker("capy-session-save", "Session worker failed", move || {
        let Work::Capture {capture,stamp} = &mut task.work else { return Err("Not a session capture".into()); };
        let capture=*capture.take().ok_or("Session capture already written")?;
        if !stores.is_current(id as u64,stamp) {stores.checkpoint(id as u64,capture,(**stamp).clone(),true)?.wait_on_worker()?;}
        Ok(())
    });
    fail(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionFailure(mut env: JNIEnv, _: JClass, handle: jlong, detail: JString, recovery: jboolean) -> jni::sys::jstring {
    crate::jni_entry!(env, handle, capy_app, {
    let result = read(&mut env,&detail).map(|detail| {
        if recovery != 0 {return layer_ui::document_recovery_unavailable(capy_app.host.session.localization(),&detail);}
        capy_app.host.session.storage_failed(detail.clone());
        layer_ui::document_storage_retained(capy_app.host.session.localization(),&detail)
    });
    crate::android::string(&mut env,result)
    })
}

fn publication(env: &mut JNIEnv, result: Result<Publication, String>) -> jni::sys::jstring {
    crate::android::string(env, result.map(|publication| publication.json()))
}

fn drawings(env: &mut JNIEnv, value: &JString) -> Result<Vec<SessionDrawing>, String> {
    serde_json::from_str(&read(env, value)?).map_err(error)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionRecoveryClaim(mut env: JNIEnv, _: JClass, path: JString, placeholder: jlong, stamp: JString) -> jlong {
    crate::jni_entry!(env, {
    let result = (|| {
        let path = PathBuf::from(read(&mut env, &path)?);
        let stamp = serde_json::from_str(&read(&mut env, &stamp)?).map_err(error)?;
        let saved = match SessionManifest::read_claimed(&path)? {
            ClaimedManifest::Ready(manifest) => manifest,
            ClaimedManifest::Missing => SessionManifest::default(),
            ClaimedManifest::SetAside { error, .. } => return Err(error),
        };
        let recovered = !saved.clean_exit;
        let owner = SessionRecovery::claim(saved, Default::default(), (placeholder != 0).then_some(placeholder as u64))?;
        crate::inspection::shared_owned(Recovery { path, stamp, recovered, owner: Mutex::new(owner), published: Mutex::new(None) })
    })();
    or_throw(&mut env, result, 0)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionRecoveryFree(mut env: JNIEnv, _: JClass, recovery: jlong) {
    crate::jni_entry!(env, {
    crate::inspection::release::<Recovery>(recovery)?;
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionRecoveryNext(mut env: JNIEnv, _: JClass, recovery: jlong, live: JString) -> jni::sys::jstring {
    crate::jni_entry!(env, {
    let result = (|| {
        let live: Vec<String> = serde_json::from_str(&read(&mut env, &live)?).map_err(error)?;
        let step = crate::inspection::shared::<Recovery>(recovery)?.owner()?.next(&live.iter().map(String::as_str).collect::<Vec<_>>());
        Ok(match step {
            RecoveryStep::Busy => serde_json::json!({"type": "busy"}),
            RecoveryStep::Done => serde_json::json!({"type": "done"}),
            RecoveryStep::Attempt(drawing) => serde_json::json!({"type": "attempt", "key": drawing.key}),
            RecoveryStep::Choose(choices) => serde_json::json!({"type": "choose", "choices": choices.into_iter().map(|(drawing, cause)| serde_json::json!({
                "key": drawing.key,
                "cause": match cause {RestoreCause::Failed(cause) => Some(cause), RestoreCause::Interrupted {previous} => previous},
            })).collect::<Vec<_>>()}),
        }.to_string())
    })();
    crate::android::string(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionRecoveryBegin(mut env: JNIEnv, _: JClass, recovery: jlong, key: JString) -> jlong {
    crate::jni_entry!(env, {
    let result = (|| {
        let key = read(&mut env, &key)?;
        let recovery = crate::inspection::shared::<Recovery>(recovery)?;
        let mut published = recovery.published.lock().map_err(error)?;
        let (ticket, _) = recovery.owner()?.begin(&key)?;
        let armed = recovery.publish(&mut published).and_then(|publication| {
            if !publication.replaced { return Err(publication.error.unwrap_or_default()); }
            recovery.owner()?.arm(&ticket)?;
            crate::inspection::shared_owned(ticket.clone())
        });
        armed.or_else(|cause| {
            recovery.owner()?.end(&ticket, Err(cause))?;
            recovery.publish(&mut published).map(|_| 0)
        })
    })();
    or_throw(&mut env, result, 0)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionRecoveryEnd(mut env: JNIEnv, _: JClass, recovery: jlong, ticket: jlong, live: jlong, cause: JString) -> jni::sys::jstring {
    crate::jni_entry!(env, {
    let result = (|| {
        let outcome = if cause.is_null() {Ok(live as u64)} else {Err(read(&mut env, &cause)?)};
        let ticket = crate::inspection::shared::<RestoreTicket>(ticket).and_then(|shared| crate::inspection::release::<RestoreTicket>(ticket).map(|()| shared))?;
        crate::inspection::shared::<Recovery>(recovery)?.update(|owner| owner.end(&ticket, outcome)).map(|(_, publication)| publication)
    })();
    publication(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionRecoveryChoose(mut env: JNIEnv, _: JClass, recovery: jlong, key: JString, choice: JString) -> jni::sys::jstring {
    crate::jni_entry!(env, {
    let result = (|| {
        let key = read(&mut env, &key)?;
        let choice = match read(&mut env, &choice)?.as_str() {
            "retry" => RestoreChoice::Retry, "discard" => RestoreChoice::Discard, "later" => RestoreChoice::Later,
            other => return Err(format!("Unknown restore choice {other}")),
        };
        crate::inspection::shared::<Recovery>(recovery)?.update(|owner| owner.choose(&key, choice)).map(|(_, publication)| publication)
    })();
    publication(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionRecoveryStage(mut env: JNIEnv, _: JClass, recovery: jlong, live: JString, active: jlong) -> jni::sys::jstring {
    crate::jni_entry!(env, {
    let result = drawings(&mut env, &live).and_then(|live| crate::inspection::shared::<Recovery>(recovery)?
        .update(|owner| owner.stage(live, active as u64)).map(|(_, publication)| publication));
    publication(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionRecoveryCheckpoint(mut env: JNIEnv, _: JClass, recovery: jlong, live: JString, active: jlong, clean_exit: jboolean) -> jni::sys::jstring {
    crate::jni_entry!(env, {
    let result = (|| {
        let live = drawings(&mut env, &live)?;
        let recovery = crate::inspection::shared::<Recovery>(recovery)?;
        let (manifest, publication) = recovery.update(|owner| owner.checkpoint(live, active as u64, clean_exit != 0))?;
        if publication.written && publication.error.is_none() && let Some(directory) = recovery.path.parent() {
            let reachable = manifest.drawings.into_iter().map(|drawing| drawing.key).collect();
            pollster::block_on(layer_core::package::session_store::collect_unreferenced_stores(directory, &reachable, &AtomicBool::new(false)));
        }
        Ok(publication)
    })();
    publication(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionRecoveryClose(mut env: JNIEnv, _: JClass, recovery: jlong, key: JString) -> jni::sys::jstring {
    crate::jni_entry!(env, {
    let result = read(&mut env, &key).and_then(|key| crate::inspection::shared::<Recovery>(recovery)?
        .update(|owner| owner.close(&key)).map(|(_, publication)| publication));
    publication(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionRecoveryLive(mut env: JNIEnv, _: JClass, handle: jlong, recovery: jlong) -> jni::sys::jstring {
    crate::jni_entry!(env, handle, capy_app, {
    let result = (|| {
        let a = &mut *capy_app;
        let recovery = crate::inspection::shared::<Recovery>(recovery)?;
        let owner = recovery.owner()?;
        recovery.reserve(&owner, a)?;
        let placeholder = recovery.placeholder(&owner, a);
        let tabs: Vec<u64> = a.window.documents.order().iter().copied().filter(|id| Some(*id) != placeholder).collect();
        Ok(serde_json::json!({"tabs": tabs, "selected": a.window.documents.selected()}).to_string())
    })();
    crate::android::string(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionRestoreTask(mut env: JNIEnv, _: JClass, handle: jlong) -> jlong {
    crate::jni_entry!(env, handle, capy_app, {
    let result = (|| {
        let a = &mut *capy_app;
        let session = &a.host.session;
        let environment = OpenEnvironment::capture(session,
            a.window.documents.admission(&session.retained_document_tiles()),
            a.host.renderer_options())?;
        crate::inspection::owned(Task {
            generation: a.gpu_generation,
            work: Work::Restore { environment: Box::new(environment), pending: None, candidate: None, storage: None },
        })
    })();
    or_throw(&mut env, result, 0)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionRead(mut env: JNIEnv, _: JClass, task: jlong, store: jlong, recovery: jlong, key: JString) -> jni::sys::jstring {
    crate::jni_entry!(env, {
    let mut task_owner = crate::inspection::borrow::<Task>(task)?;let task=&mut *task_owner;
    let stores=crate::inspection::borrow::<SessionStores>(store)?.clone();let key=read(&mut env,&key)?;
    let recovered = crate::inspection::shared::<Recovery>(recovery)?.recovered;
    let result = crate::inspection::on_worker("capy-session-read", "Session worker failed", move || {
        let Work::Restore { environment, pending, storage, .. } = &mut task.work else { return Err("Not a session restore".into()); };
        if pending.is_some() {return Err("Session restore already read".into());}
        let binding = stores.adopt(ATTEMPT_ALIAS, &key)?;
        let attempt = AttemptStore { stores: stores.clone(), binding: binding.clone() };
        environment.use_store(&stores, ATTEMPT_ALIAS)?;
        let StoreResult::Restored {session,recovered_previous}=stores.restore_bound(&binding,environment.limits())?.wait_on_worker()? else {return Err("Unexpected drawing storage reply".into());};
        let restored = *session.ok_or("The drawing has no complete session copy")?;
        let location = serde_json::to_string(&restored.state.location.as_ref().filter(|_|restored.state.destination.is_some())).map_err(error)?;
        *pending = Some(Box::new((restored, recovered || recovered_previous)));
        *storage = Some(attempt);
        Ok(location)
    });
    crate::android::string(&mut env,result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionObserve(mut env: JNIEnv, _: JClass, task: jlong, fd: jni::sys::jint) -> jni::sys::jstring {
    crate::jni_entry!(env, {
    let file = unsafe {File::from_raw_fd(fd)};
    let result = (|| {
        let mut task_owner = crate::inspection::borrow::<Task>(task)?;let task=&mut *task_owner;
        let Work::Restore {pending,..} = &task.work else {return Err("Session restore is not read".into());};
        let (restored,_)=pending.as_deref().ok_or("Session restore is not read")?;
        let observed = restored.state.destination.as_ref().and_then(|expected|expected.observe(file));
        serde_json::to_string(&observed).map_err(error)
    })();
    crate::android::string(&mut env,result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionPrepare(mut env: JNIEnv, _: JClass, task: jlong, observed: JString) {
    crate::jni_entry!(env, {
    let result = (|| {
        let observed: Option<layer_ui::DestinationFingerprint> = serde_json::from_str(&read(&mut env,&observed)?).map_err(error)?;
        let mut task_owner = crate::inspection::borrow::<Task>(task)?;let task=&mut *task_owner;
        crate::inspection::on_worker("capy-session-open", "Session worker failed", move || {
            let Work::Restore { environment, pending, candidate, .. } = &mut task.work else { return Err("Not a session restore".into()); };
            let (restored,recovered) = *pending.take().ok_or("Session restore is not read")?;
            let mut prepared = environment.prepare(restored.document().clone(), || false)?;
            prepared.restore_session(restored, recovered, observed)?;
            let deadline = Instant::now() + layer_host::open::PREPARE_DEADLINE;
            loop {
                prepared.frame(0, 0)?;
                if prepared.can_park_document() && prepared.retained_document_tiles().try_blobs()?.is_some() { break; }
                if Instant::now() >= deadline { return Err("Session canvas preparation timed out".into()); }
                std::thread::sleep(Duration::from_millis(2));
            }
            *candidate = Some(prepared);
            Ok(())
        })
    })();
    fail(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionAdopt(mut env: JNIEnv, _: JClass, handle: jlong, task: jlong, recovery: jlong, ticket: jlong) -> jni::sys::jstring {
    crate::jni_entry!(env, handle, capy_app, {
    let result = (|| {
        let a = &mut *capy_app;
        let recovery = crate::inspection::shared::<Recovery>(recovery)?;
        let ticket = crate::inspection::shared::<RestoreTicket>(ticket)?;
        let mut task_owner = crate::inspection::borrow::<Task>(task)?;let task=&mut *task_owner;
        if task.generation != a.gpu_generation { return Err("The canvas changed while restoring".into()); }
        let Work::Restore { candidate, storage, .. } = &mut task.work else { return Err("Session restore is not prepared".into()); };
        let (id, replace) = {
            let owner = recovery.owner()?;
            if !owner.armed(&ticket) { return Err("This restore already ended".into()); }
            let id = owner.manifest().drawings.iter().find(|drawing| drawing.key == ticket.key()).ok_or("The drawing is not part of this editing session")?.id;
            (id, recovery.placeholder(&owner, a).is_some())
        };
        let (live, retired) = if replace {
            let mut candidates = vec![(id, candidate.take().ok_or("Session restore is not prepared")?)];
            let restored = a.window.restore_sessions(&mut a.host, &mut candidates, id, recovery.stamp.clone(), |s| s);
            *candidate = candidates.pop().map(|(_, unused)| unused);
            let retired = restored?;
            a.document_retired();a.project_adopted();
            (id, retired)
        } else {
            let (live, retired) = a.window.hydrate_restored(&mut a.host, candidate, id, |s| s)?;
            (live, retired.into_iter().collect())
        };
        let attempt = storage.take().ok_or("Session restore is not read")?;
        task.work = Work::Retired { _renderers: retired };
        attempt.stores.adopt_binding(live, attempt.binding.clone())?;
        recovery.reserve(&*recovery.owner()?, a)?;
        Ok(serde_json::json!({"id": live, "replaced": replace}).to_string())
    })();
    crate::android::string(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionFree(mut env: JNIEnv, _: JClass, task: jlong) {
    crate::jni_entry!(env, {
    if task != 0 { crate::inspection::release::<Task>(task)?; }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionManifestClaim(mut env: JNIEnv, _: JClass, path: JString) -> jni::sys::jstring {
    crate::jni_entry!(env, {
    let result = read(&mut env, &path).and_then(|path| SessionManifest::read_claimed(Path::new(&path))).and_then(|claimed| serde_json::to_string(&match claimed {
        ClaimedManifest::Ready(manifest) => serde_json::json!({"manifest": manifest}),
        ClaimedManifest::SetAside { error, .. } => serde_json::json!({"set_aside": error}),
        ClaimedManifest::Missing => serde_json::json!({}),
    }).map_err(error));
    crate::android::string(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionPrepareRetirement(mut env: JNIEnv, _: JClass, stores:jlong,key:JString) {
    crate::jni_entry!(env, {
    let key=read(&mut env,&key)?;let stores=crate::inspection::borrow::<SessionStores>(stores)?.clone();
    fail(&mut env,stores.prepare_retirement(&key)?.wait_on_worker().map(|_|()))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionRetireCopy(mut env:JNIEnv,_:JClass,stores:jlong,key:JString) {
    crate::jni_entry!(env, {
    let key=read(&mut env,&key)?;let stores=crate::inspection::borrow::<SessionStores>(stores)?.clone();
    fail(&mut env,stores.retire_copy(&key)?.wait_on_worker().map(|_|()))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionCollect(mut env: JNIEnv, _: JClass, directory: JString, keys: JString) {
    crate::jni_entry!(env, {
    let result = (|| {
        let path = read(&mut env, &directory)?;
        let reachable = serde_json::from_str(&read(&mut env, &keys)?).map_err(error)?;
        pollster::block_on(layer_core::package::session_store::collect_unreferenced_stores(Path::new(&path), &reachable, &AtomicBool::new(false)));
        Ok(())
    })();
    fail(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionClose(mut env: JNIEnv, _: JClass, handle: jlong) {
    crate::jni_entry!(env, handle, capy_app, {
    let result = (|| {
        let a = &mut *capy_app;
        let previous = a.host.session.state().revision;
        let change = a.host.session.request_session_close()?;
        a.host.apply_change(previous, change);
        Ok(())
    })();
    fail(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionFingerprint(mut env: JNIEnv, _: JClass, fd: jni::sys::jint) -> jni::sys::jstring {
    crate::jni_entry!(env, {
    let result = layer_ui::DestinationFingerprint::read(unsafe { File::from_raw_fd(fd) })
        .and_then(|fingerprint| serde_json::to_string(&fingerprint).map_err(error));
    crate::android::string(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionDestination(mut env: JNIEnv, _: JClass, handle: jlong) -> jni::sys::jstring {
    crate::jni_entry!(env, handle, capy_app, {
    let result = serde_json::to_string(&capy_app.host.session.save_destination_expectation()).map_err(error);
    crate::android::string(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionDestinationMatches(mut env: JNIEnv, _: JClass, expectation: JString, observed: JString) -> jboolean {
    crate::jni_entry!(env, {
    let result = (|| {
        let expected: layer_ui::DestinationExpectation = serde_json::from_str(&read(&mut env, &expectation)?).map_err(error)?;
        let actual: Option<layer_ui::DestinationFingerprint> = serde_json::from_str(&read(&mut env, &observed)?).map_err(error)?;
        Ok(u8::from(expected.matches(actual.as_ref())))
    })();
    or_throw(&mut env, result, 0)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionRecordDestination(mut env: JNIEnv, _: JClass, handle: jlong, location: JString, fingerprint: JString) {
    crate::jni_entry!(env, handle, capy_app, {
    let result = (|| {
        let location = serde_json::from_str(&read(&mut env, &location)?).map_err(error)?;
        let fingerprint = serde_json::from_str(&read(&mut env, &fingerprint)?).map_err(error)?;
        capy_app.host.session.record_destination_fingerprint(&location, fingerprint)
    })();
    fail(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_sessionCompleteSave(mut env: JNIEnv, _: JClass, handle: jlong, request: jni::sys::jint, location: JString, fingerprint: JString) {
    crate::jni_entry!(env, handle, capy_app, {
    let result = (|| {
        let location = serde_json::from_str(&read(&mut env, &location)?).map_err(error)?;
        let fingerprint = serde_json::from_str(&read(&mut env, &fingerprint)?).map_err(error)?;
        let a = &mut *capy_app;
        let previous = a.host.session.state().revision;
        let change = a.host.session.complete_document_request(request as u32, Ok(true))?;
        a.host.session.record_destination_fingerprint(&location, fingerprint)?;
        a.host.apply_change(previous, change);
        Ok(())
    })();
    fail(&mut env, result)
    })
}
