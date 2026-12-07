use crate::workspace::Workspace;
use adw::prelude::*;
use gtk::{gio, glib};
use layer_core::{package::session_store::{DrawingStore, OwnerLock}, ProjectLimits};
use layer_host::session_stores::{SessionStores,StoreResult};
use layer_ui::{recovery::{RecoveryState, RecoveryEvent, RecoveryWork, RecoveryWorkKind}, session_recovery::{ClaimedManifest, RecoveryStep, RestoreCause, RestoreChoice, RestoreTicket, SessionCapture, SessionDrawing, SessionManifest, SessionRecovery, SessionRestore, SessionStamp}};
use std::{cell::{Cell, RefCell}, path::PathBuf, rc::Rc, sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}}, time::Duration};

fn directory() -> PathBuf {
    crate::storage::roots().map(|roots|roots.sessions().join("packed")).unwrap_or_default()
}
fn key() -> String { layer_core::authored::PortableId::random().to_string() }
fn enabled() -> bool { crate::storage::sessions().is_some() }

fn storage_gate(root:&std::path::Path)->Result<OwnerLock,String> {
    layer_core::package::session_store::packed_sessions(root.parent().ok_or("Session storage has no parent directory")?)?;
    loop {
        if let Some(lease)=OwnerLock::claim(&root.join(".gc.lock"))? {return Ok(lease);}
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn collect_stores() {
    let root=directory();let Ok(_gate)=storage_gate(&root) else {return};
    let Ok(paths)=std::fs::read_dir(&root).and_then(|entries|entries.map(|entry|entry.map(|entry|entry.path())).collect::<Result<Vec<_>,_>>()) else {return};
    let mut reachable=std::collections::BTreeSet::new();
    for path in paths.into_iter().filter(|path|path.extension().is_some_and(|extension|extension=="json")) {
        let Ok(Some(manifest))=SessionManifest::read(&path) else {return};
        reachable.extend(manifest.drawings.into_iter().map(|drawing|drawing.key));
    }
    pollster::block_on(layer_core::package::session_store::collect_unreferenced_stores(&root,&reachable,&AtomicBool::new(false)));
}

pub(crate) struct Recovery {
    pub recovered: Cell<bool>,
    pub(crate) binding: DrawingStore,
    stores: RefCell<Option<SessionStores>>,
    policy: RefCell<RecoveryState>,
    discarded: Arc<AtomicBool>,
    snapshot: RefCell<Option<(SessionCapture, crate::render_thread::ContextCapture,layer_ui::SessionStamp)>>,
    running: Cell<bool>,
    current: Cell<bool>,
    error: RefCell<Option<String>>,
    window: RefCell<std::rc::Weak<Workspace>>,
}
impl Default for Recovery {
    fn default() -> Self {
        let mut policy = RecoveryState::default();
        policy.event(RecoveryEvent::Ownership { owned: true }).unwrap();
        Self { recovered: Cell::new(false), binding: DrawingStore::new(&directory(),None).unwrap(), stores:Default::default(), policy: RefCell::new(policy), discarded: Arc::new(AtomicBool::new(false)), snapshot: Default::default(), running: Cell::new(false), current: Cell::new(false), error: Default::default(), window: Default::default() }
    }
}
impl Recovery {
    pub(crate) fn for_document(document:&layer_core::Document)->Self {
        match document.memory().storage() {Some(binding)=>Self {binding,..Default::default()},None=>Self::default()}
    }
    pub fn discard(self: &Rc<Self>) {
        self.snapshot.borrow_mut().take();
        self.discarded.store(true, Ordering::Release);
        let work = self.policy.borrow_mut().event(RecoveryEvent::Retire).unwrap().work;
        self.policy.borrow_mut().event(RecoveryEvent::Close).unwrap();
        self.execute(work);
    }
    #[cfg(test)]
    pub fn capture(self: &Rc<Self>, w: &Rc<Workspace>) {
        if let Some(gpu) = w.gpu.borrow().as_ref() { self.capture_session(w, w.documents.selected(), &gpu.session); }
    }
    pub fn capture_session(self: &Rc<Self>, w: &Rc<Workspace>, id:u64, session: &layer_ui::UiSession<crate::render_thread::RenderWorker>) {
        self.capture_at(w,id,session,true);
    }
    fn capture_at(self:&Rc<Self>,w:&Rc<Workspace>,id:u64,session:&layer_ui::UiSession<crate::render_thread::RenderWorker>,force:bool) {
        self.window.replace(Rc::downgrade(w));
        if self.discarded.load(Ordering::Acquire) { return; }
        if crate::storage::roots().is_none() {return;}
        if let Err(error)=w.restart.stores.adopt_binding(id,self.binding.clone()).and_then(|()|w.restart.stores.install_storage(id,session).map(|_|())) {self.error.replace(Some(error));return;}
        self.stores.replace(Some(w.restart.stores.clone()));
        if !enabled() {return;}
        let stamp=session.session_stamp();
        match w.restart.stores.checkpoint_due(id,stamp.clone(),force) {
            Ok(false)=>{if w.restart.stores.is_current(id,&stamp) {self.current.set(true);}return;},Ok(true)=>{},Err(error)=>{self.error.replace(Some(error));return;},
        }
        let document = session.recovery_document();
        if !document.busy {
            match session.capture_session().and_then(|capture| session.engine().backend().capture_context().map(|context| (capture, context))) {
                Ok(snapshot) => { *self.snapshot.borrow_mut() = Some((snapshot.0,snapshot.1,stamp.clone())); }
                Err(error) => { self.error.replace(Some(error)); return; }
            }
        }
        let update = self.policy.borrow_mut().event(RecoveryEvent::Observe { document, owned: true }).unwrap();
        self.current.set(update.current);
        self.execute(update.work);
    }
    pub(crate) fn coordinator(&self)->Result<SessionStores,String> {self.stores.borrow().clone().ok_or_else(||"Drawing storage is not registered".into())}
    pub async fn prepare_retirement(&self)->Result<(),String> {
        if !enabled() {return Ok(());}
        self.drain().await;
        self.coordinator()?.prepare_retirement(self.binding.key())?.await.map(|_|())
    }
    pub async fn drain(&self) {
        while self.running.get() { glib::timeout_future(Duration::from_millis(5)).await; }
    }
    pub async fn flush(&self) -> Result<(), String> {
        self.drain().await;
        if let Some(error) = self.error.borrow().clone() { return Err(error); }
        if !self.current.get() { return Err("The latest drawing changes are still being prepared".into()); }
        Ok(())
    }
    #[cfg(test)]
    pub async fn read_snapshot(&self)->Result<SessionRestore,String> {
        let StoreResult::Restored {session,..}=self.coordinator()?.restore_bound(&self.binding,ProjectLimits::for_import())?.await? else {return Err("Unexpected drawing storage reply".into());};
        Ok(*session.ok_or("No saved checkpoint")?)
    }
    #[cfg(test)]
    pub fn writer_store(&self) -> DrawingStore { self.binding.clone() }
    #[cfg(test)]
    pub fn published_path(&self)->PathBuf {self.binding.path().to_path_buf()}
    fn execute(self: &Rc<Self>, first: Option<RecoveryWork>) {
        let Some(first) = first else { return; };
        self.running.set(true);
        let recovery = self.clone();
        let mut captured=self.snapshot.borrow().clone();
        glib::spawn_future_local(async move {
            let mut next = Some(first);
            while let Some(work) = next {
                let result = match work.kind {
                    RecoveryWorkKind::Capture => {
                        let window=recovery.window.borrow().upgrade();
                        let staged=match window {
                            Some(w)=>w.restart.stage(&w,recovery.binding.key()).await,
                            None=>Err("The drawing's window closed before session membership was published".into()),
                        };
                        let snapshot = staged.and_then(|_|captured.take().ok_or_else(|| "Drawing snapshot unavailable".to_string()));
                        match snapshot {
                            Ok((snapshot, context,stamp)) => {
                                match recovery.coordinator().and_then(|stores|stores.checkpoint_bound(&recovery.binding,snapshot,stamp,true,Some(Box::pin(async move {
                                    let context=context.resolve().await?;
                                    Ok(Box::new(move |snapshot:&mut layer_ui::SessionCapture|crate::render_thread::install_context(context,snapshot.artwork_mut())) as layer_host::session_stores::CaptureInstall)
                                })))) {
                                    Ok(reply)=>reply.await.map(|_|()),Err(error)=>Err(error),
                                }
                            }
                            Err(error) => Err(error),
                        }
                    }
                    RecoveryWorkKind::Retire => {
                        match recovery.coordinator().and_then(|stores|stores.retire_bound(&recovery.binding)) {
                            Ok(reply)=>reply.await.map(|_|()),Err(error)=>Err(error),
                        }
                    }
                };
                recovery.error.replace(result.as_ref().err().cloned());
                let update = recovery.policy.borrow_mut().event(RecoveryEvent::Complete { token: work.token, success: result.is_ok() }).unwrap();
                recovery.current.set(update.current);
                next = update.work;
                captured=recovery.snapshot.borrow().clone();
            }
            recovery.running.set(false);
            if recovery.current.get() || recovery.discarded.load(Ordering::Acquire) {recovery.snapshot.borrow_mut().take();}
        });
    }
}

pub(crate) struct Restart {
    path: RefCell<PathBuf>,
    lease: Arc<Mutex<Option<OwnerLock>>>,
    last: RefCell<Option<SessionManifest>>,
    owner: RefCell<SessionRecovery>,
    startup: RefCell<Option<SessionStamp>>,
    ticket: RefCell<Option<RestoreTicket>>,
    running: Cell<bool>,
    claiming: Cell<bool>,
    collect_due: Cell<bool>,
    publishing: Cell<bool>,
    durable: Cell<bool>,
    pub(crate) stores:SessionStores,
}
impl Default for Restart {
    fn default() -> Self { Self { path: RefCell::new(directory().join(format!("{}.json",key()))), lease: Default::default(), last: Default::default(), owner: Default::default(), startup: Default::default(), ticket: Default::default(), running: Cell::new(false), claiming: Cell::new(false), collect_due: Cell::new(true), publishing: Cell::new(false), durable:Cell::new(true), stores:SessionStores::native(directory(),Arc::new(||{})) } }
}
impl Restart {
    fn tabs(w:&Workspace)->Vec<SessionDrawing> {
        let selected=w.documents.selected();
        let model=w.documents.model.borrow();
        model.order().iter().filter_map(|&id| {
            let recovery=if id==selected {w.recovery()} else {model.parked().find(|(key,_)|**key==id)?.1.owner.recovery.clone()};
            Some(SessionDrawing {id,key:recovery.binding.key().to_owned()})
        }).collect()
    }
    pub(crate) fn startup_stamp(&self,id:u64)->Option<SessionStamp> {
        self.startup.borrow().clone().filter(|_|self.owner.borrow().replaceable(id))
    }
    fn placeholder(&self,w:&Workspace)->Option<u64> {
        let selected=w.documents.selected();
        let gpu=w.gpu.borrow();
        let session=&gpu.as_ref()?.session;
        let stamp=self.startup.borrow().clone().unwrap_or_else(||session.session_stamp());
        (self.owner.borrow().replaceable(selected)&&session.can_replace_startup_session(&stamp)).then_some(selected)
    }
    fn live(&self,w:&Workspace,keep:Option<&str>)->Vec<SessionDrawing> {
        let placeholder=self.placeholder(w);
        Self::tabs(w).into_iter().filter(|drawing|Some(drawing.id)!=placeholder||keep==Some(drawing.key.as_str())).collect()
    }
    fn change<T>(&self,w:&Workspace,change:impl FnOnce(&mut SessionRecovery)->Result<T,String>)->Result<T,String> {
        let result=change(&mut self.owner.borrow_mut())?;
        let ids=self.owner.borrow().manifest().drawings.iter().map(|drawing|drawing.id).collect::<Vec<_>>();
        w.documents.model.borrow_mut().reserve_identities(&ids)?;
        Ok(result)
    }
    async fn publish(&self,accept_published:bool)->Result<Option<String>,String> {
        while self.publishing.get()||self.claiming.get() {glib::timeout_future(Duration::from_millis(5)).await;}
        self.publishing.set(true);
        let manifest=self.owner.borrow().manifest().clone();
        let result=self.publish_inner(manifest,accept_published).await;
        self.publishing.set(false);result
    }
    async fn publish_inner(&self, manifest: SessionManifest,accept_published:bool) -> Result<Option<String>,String> {
        if self.durable.get()&&self.last.borrow().as_ref().is_some_and(|last| {
            let mut last=last.clone(); let mut next=manifest.clone();last.generation=0;next.generation=0;
            serde_json::to_vec(&last).ok()==serde_json::to_vec(&next).ok()
        }) {return Ok(None);}
        let path = self.path.borrow().clone();
        let lease = self.lease.clone();
        let published=manifest.clone();
        let result=gio::spawn_blocking(move || {
            let _gate=storage_gate(path.parent().unwrap())?;
            let mut lease = lease.lock().map_err(|e|e.to_string())?;
            if lease.is_none() { *lease = Some(OwnerLock::claim(&path.with_extension("lock"))?.ok_or("Session is already open")?); }
            published.publish_checked(&path)
        }).await.map_err(|e|format!("Session membership writer stopped: {e:?}"))?;
        match result {
            Ok(())=>{self.last.replace(Some(manifest));self.durable.set(true);Ok(None)},
            Err(failure)=> {
                if failure.published {self.last.replace(Some(manifest));self.durable.set(false);}
                if accept_published&&failure.published {Ok(Some(failure.error))} else {Err(failure.error)}
            }
        }
    }
    async fn stage(&self,w:&Workspace,key:&str)->Result<(),String> {
        if self.durable.get()&&self.last.borrow().as_ref().is_some_and(|last|last.drawings.iter().any(|drawing|drawing.key==key)) {return Ok(());}
        let live=self.live(w,Some(key));
        self.change(w,|owner|owner.stage(live,w.documents.selected()))?;
        self.publish(false).await.map(|_|())
    }
    pub fn busy(&self)->bool {self.running.get()}
    pub fn interrupt(&self,w:&Rc<Workspace>) {
        let Some(ticket)=self.ticket.take() else {return};
        let cause=layer_ui::bootstrap_view(&w.localization()).editor_closed.to_string();
        if let Err(error)=self.change(w,|owner|owner.end(&ticket,Err(cause))) {w.changed(Err(error));}
    }
    #[cfg(test)]
    pub fn is_restoring(&self,w:&Workspace)->bool {
        let tabs=Self::tabs(w);
        self.claiming.get()||self.owner.borrow().next(&tabs.iter().map(|drawing|drawing.key.as_str()).collect::<Vec<_>>())!=RecoveryStep::Done
    }
    pub async fn checkpoint(&self, w: &Rc<Workspace>, clean_exit: bool) -> Result<(),String> {
        if !enabled() { return Ok(()); }
        if self.running.replace(true) { return Err("Session checkpoint is still being written".into()); }
        let result = self.checkpoint_inner(w,clean_exit,true).await;
        self.running.set(false);
        result
    }
    async fn checkpoint_inner(&self,w:&Rc<Workspace>,clean_exit:bool,force:bool)->Result<(),String> {
        let mut owners = Vec::new();
        {
            let model = w.documents.model.borrow();
            for (id, parked) in model.parked() {
                let owner = parked.owner.recovery.clone();
                owner.capture_at(w, *id, &parked.owner.canvas.session,force);
                owners.push(owner);
            }
        }
        if self.placeholder(w).is_none() {
            let active = w.recovery();
            if let Some(gpu)=w.gpu.borrow().as_ref() {active.capture_at(w,w.documents.selected(),&gpu.session,force);}
            owners.push(active);
        }
        for owner in owners { owner.flush().await?; }
        let live=self.live(w,None);
        self.change(w,|owner|owner.checkpoint(live,w.documents.selected(),clean_exit))?;
        self.publish(false).await?;
        if !clean_exit&&self.collect_due.replace(false) {let _=gio::spawn_blocking(collect_stores).await;}
        Ok(())
    }
    async fn periodic(&self,w:&Rc<Workspace>)->Result<(),String> {
        if !enabled() || self.running.replace(true) {return Ok(());}
        let result=self.checkpoint_inner(w,false,false).await;self.running.set(false);result
    }
    pub fn request(&self, w: &Rc<Workspace>) {
        if !enabled() || self.running.get() { return; }
        let w = w.clone();
        glib::spawn_future_local(async move {
            if let Err(error) = w.restart.checkpoint(&w, false).await { w.changed(Err(error)); }
        });
    }
    pub async fn remove(&self,w:&Rc<Workspace>)->Result<(),String> {
        if !enabled() {return Ok(());}
        while self.running.get() { glib::timeout_future(Duration::from_millis(5)).await; }
        self.running.set(true);
        let key=w.recovery().binding.key().to_owned();
        let result=match self.change(w,|owner|owner.close(&key)) {Ok(_)=>self.publish(true).await,Err(error)=>Err(error)};
        if let Ok(warning)=&result {self.collect_due.set(true);if let Some(warning)=warning {w.changed(Err(warning.clone()));}}
        self.running.set(false);
        result.map(|_|())
    }
}

pub(crate) fn install(w:&Rc<Workspace>) {
    let area:glib::SendWeakRef<gtk::Picture>=w.area.downgrade().into();
    w.restart.stores.set_wake(Arc::new(move || {
        let area=area.clone();
        glib::idle_add_once(move || {if let Some(area)=area.upgrade() {let _=area.activate_action("canvas.storage",None);}});
    }));
    if !enabled() { return; }
    let weak=Rc::downgrade(w);
    glib::timeout_add_local(Duration::from_millis(SessionStores::checkpoint_interval_ms()),move || {
        let Some(w)=weak.upgrade() else {return glib::ControlFlow::Break;};
        if !w.restart.running.get() && !w.documents.closing_window.get() && !w.documents.changing.get() && !w.restart_busy() {
            glib::spawn_future_local(async move {
                if let Err(error)=w.restart.periodic(&w).await { w.changed(Err(error)); }
            });
        }
        glib::ControlFlow::Continue
    });
}

struct ClaimedWindow { path: PathBuf, manifest: SessionManifest, lease: OwnerLock }
fn abandoned() -> Result<(Vec<ClaimedWindow>,Vec<String>),String> {
    let root=crate::storage::sessions().map(PathBuf::from).ok_or("Session storage is unavailable")?;
    let dir=layer_core::package::session_store::import_session_directories(&root,".json",".lock")?;
    let _gate=storage_gate(&dir)?;
    let mut paths=std::fs::read_dir(&dir).map_err(|e|e.to_string())?.flatten().map(|entry|entry.path()).filter(|path|path.extension().is_some_and(|e|e=="json")).collect::<Vec<_>>();
    paths.sort();
    let mut result=Vec::new();let mut notices=Vec::new();
    for path in paths {
        let lease=match OwnerLock::claim(&path.with_extension("lock")) {Ok(Some(lease))=>lease,Ok(None)=>continue,Err(error)=>{eprintln!("Saved session claim failed: {error}");continue;}};
        let manifest=match SessionManifest::read_claimed(&path) {
            Ok(ClaimedManifest::Ready(manifest))=>manifest,
            Ok(ClaimedManifest::SetAside {error,..})=>{notices.push(error);continue;},
            Ok(ClaimedManifest::Missing)=>continue,
            Err(error)=>{eprintln!("Saved session read failed; copy retained: {error}");continue;},
        };
        if manifest.drawings.is_empty() {std::fs::remove_file(&path).map_err(|e|e.to_string())?;continue;}
        result.push(ClaimedWindow {path,manifest,lease});
    }
    Ok((result,notices))
}
pub(crate) fn restore_stale(w:&Rc<Workspace>,app:&adw::Application,active:&Rc<RefCell<Vec<Rc<Workspace>>>>) {
    if !enabled() {return;}
    w.restart.claiming.set(true);
    let w=w.clone(); let app=app.clone(); let active=active.clone();
    glib::spawn_future_local(async move {
        while w.gpu.borrow().is_none() {
            if !w.window.is_visible() {w.restart.claiming.set(false);return;}
            glib::timeout_future(Duration::from_millis(5)).await;
        }
        w.restart.startup.replace(w.gpu.borrow().as_ref().map(|gpu|gpu.session.session_stamp()));
        let result=gio::spawn_blocking(abandoned).await.map_err(|e|format!("Session reader stopped: {e:?}")).and_then(|r|r);
        match result {
            Ok((claims,notices))=>{
                for notice in notices {w.changed(Err(layer_ui::document_recovery_unavailable(&w.localization(),&notice)));}
                for (index,claim) in claims.into_iter().enumerate() {
                    let window=if index==0 {w.clone()} else {
                        crate::open_workspace_ready(&app,&active,None,None,w.localization());
                        active.borrow().last().unwrap().clone()
                    };
                    if let Err(error)=adopt_claim(&window,claim) {window.changed(Err(error));}
                }
            }
            Err(error)=>w.changed(Err(error)),
        }
        w.restart.claiming.set(false);
    });
}
fn adopt_claim(w:&Rc<Workspace>,claim:ClaimedWindow)->Result<(),String> {
    let owner=SessionRecovery::claim(claim.manifest.clone(),Default::default(),Some(w.documents.selected()))?;
    let order=claim.manifest.drawings.iter().map(|drawing|drawing.key.clone()).collect();
    let abnormal=!claim.manifest.clean_exit;
    *w.restart.lease.lock().map_err(|e|e.to_string())?=Some(claim.lease);
    *w.restart.path.borrow_mut()=claim.path;
    w.restart.last.replace(Some(claim.manifest));w.restart.durable.set(true);
    w.restart.change(w,|current|{*current=owner;Ok(())})?;
    glib::spawn_future_local(restore_window(w.clone(),order,abnormal));
    Ok(())
}
async fn restore_window(w:Rc<Workspace>,order:Vec<String>,abnormal:bool) {
    if let Err(error)=w.restart.publish(false).await {w.changed(Err(error));}
    while w.gpu.borrow().is_none() {
        if !w.window.is_visible() {return;}
        glib::timeout_future(Duration::from_millis(5)).await;
    }
    if w.restart.startup.borrow().is_none() {w.restart.startup.replace(w.gpu.borrow().as_ref().map(|gpu|gpu.session.session_stamp()));}
    while w.window.is_visible()&&!w.documents.closing_window.get() {
        let tabs=Restart::tabs(&w);
        let step=w.restart.owner.borrow().next(&tabs.iter().map(|drawing|drawing.key.as_str()).collect::<Vec<_>>());
        match step {
            RecoveryStep::Attempt(drawing)=>if let Err(error)=attempt(&w,&drawing.key,&order,abnormal).await {w.changed(Err(error));break;},
            RecoveryStep::Choose(mut choices)=>{let (drawing,cause)=choices.remove(0);offer(&w,&drawing.key,cause).await;},
            RecoveryStep::Busy=>glib::timeout_future(Duration::from_millis(5)).await,
            RecoveryStep::Done=>break,
        }
    }
}

struct Attempt {w:Rc<Workspace>}
impl Attempt {
    async fn end(self,result:Result<u64,String>)->Result<(),String> {
        let Some(ticket)=self.w.restart.ticket.take() else {return Ok(())};
        self.w.restart.change(&self.w,|owner|owner.end(&ticket,result))?;
        if let Err(error)=self.w.restart.publish(false).await {self.w.changed(Err(error));}
        Ok(())
    }
}
impl Drop for Attempt {
    fn drop(&mut self) {
        let Some(ticket)=self.w.restart.ticket.take() else {return};
        let w=self.w.clone();
        let cause=layer_ui::bootstrap_view(&w.localization()).editor_closed.to_string();
        glib::spawn_future_local(async move {
            if w.restart.change(&w,|owner|owner.end(&ticket,Err(cause))).is_ok() && let Err(error)=w.restart.publish(false).await {w.changed(Err(error));}
        });
    }
}
async fn attempt(w:&Rc<Workspace>,key:&str,order:&[String],abnormal:bool)->Result<(),String> {
    let (ticket,_)=w.restart.change(w,|owner|owner.begin(key))?;
    w.restart.ticket.replace(Some(ticket.clone()));
    let attempt=Attempt {w:w.clone()};
    match w.restart.publish(true).await {Ok(warning)=>if let Some(warning)=warning {w.changed(Err(warning));},Err(error)=>return attempt.end(Err(error)).await}
    let armed=w.restart.ticket.borrow().is_some().then(||w.restart.owner.borrow_mut().arm(&ticket)).transpose()?;
    let Some(drawing)=armed else {return Ok(())};
    let result=restore_drawing(w,&drawing,order,abnormal).await;
    attempt.end(result).await
}
async fn restore_drawing(w:&Rc<Workspace>,drawing:&SessionDrawing,order:&[String],abnormal:bool)->Result<u64,String> {
    let live=w.documents.model.borrow().order().contains(&drawing.id);
    let id=if live {w.documents.model.borrow().upcoming_id()} else {drawing.id};
    w.documents.model.borrow_mut().reserve_identities(&[id])?;
    let binding=w.restart.stores.adopt(id,&drawing.key)?;
    let result=async {
        let StoreResult::Restored {session,recovered_previous}=w.restart.stores.restore_bound(&binding,ProjectLimits::for_import())?.await? else {return Err("Unexpected drawing storage reply".into());};
        let restored=*session.ok_or("Saved drawing has no complete checkpoint")?;
        let (restored,observed)=gio::spawn_blocking(move || {let observed=observed_destination(&restored);(restored,observed)}).await.map_err(|error|format!("Destination reader stopped: {error:?}"))?;
        let recovery=Rc::new(Recovery {binding:binding.clone(),stores:RefCell::new(Some(w.restart.stores.clone())),..Default::default()});
        recovery.recovered.set(abnormal||recovered_previous);
        let candidate=w.documents.prepare_restored(w,restored,&recovery,observed,id).await?;
        let id=w.documents.adopt_restored(w,candidate,recovery,id,drawing.id).await?;
        arrange(w,order);
        Ok(id)
    }.await;
    if result.is_err() {w.restart.stores.release_binding(id);}
    result
}
fn arrange(w:&Rc<Workspace>,claimed:&[String]) {
    if w.documents.drag_active() {return;}
    let tabs=Restart::tabs(w);
    let (mut order,others):(Vec<_>,Vec<_>)=tabs.iter().partition(|drawing|claimed.contains(&drawing.key));
    order.sort_by_key(|drawing|claimed.iter().position(|key|key==&drawing.key));
    let order=order.into_iter().chain(others).map(|drawing|drawing.id).collect::<Vec<_>>();
    let current=w.documents.model.borrow().order().to_vec();
    let selected=w.documents.selected();
    if current!=order && w.documents.model.borrow_mut().restore_order(&order,selected).is_ok() {w.documents.refresh(w);}
}

fn observed_destination(restored:&SessionRestore)->Option<layer_ui::DestinationFingerprint> {
    let location=restored.state.location.as_ref()?;
    let path=gio::File::for_uri(&location.uri).path()?;
    layer_ui::DestinationFingerprint::observe_path(&path,restored.state.destination.as_ref())
}

async fn offer(w:&Rc<Workspace>,key:&str,cause:RestoreCause) {
    let cause=match cause {RestoreCause::Failed(cause)=>Some(cause),RestoreCause::Interrupted {previous}=>previous};
    let cause=cause.map(|cause|format!("\n\n{cause}")).unwrap_or_default();
    let copy=layer_ui::bootstrap_view(&w.localization()).recovery;
    let dialog=adw::AlertDialog::builder().heading(copy.title.as_ref()).body(format!("{}{cause}",copy.explanation)).build();
    dialog.add_responses(&[("later",copy.later.as_ref()),("discard",copy.discard.as_ref()),("retry",copy.retry.as_ref())]);
    w.on_localization(glib::clone!(#[weak] dialog,#[upgrade_or] false,move |localization| {
        let copy=layer_ui::bootstrap_view(localization).recovery;
        dialog.set_heading(Some(&copy.title));dialog.set_body(&format!("{}{cause}",copy.explanation));
        dialog.set_response_label("later",&copy.later);dialog.set_response_label("discard",&copy.discard);dialog.set_response_label("retry",&copy.retry);true
    }));
    dialog.set_close_response("later");dialog.set_default_response(Some("later"));
    dialog.set_response_appearance("discard",adw::ResponseAppearance::Destructive);
    let response=crate::alert::choose_intent(dialog,&w.window,copy.dialog,Some("retry"),&["discard"]).await;
    let choice=match response.as_str() {"discard"=>RestoreChoice::Discard,"retry"=>RestoreChoice::Retry,_=>RestoreChoice::Later};
    if let Err(error)=choose(w,key,choice).await {
        let _=w.restart.change(w,|owner|owner.choose(key,RestoreChoice::Later));
        w.changed(Err(error));
    }
}
async fn choose(w:&Rc<Workspace>,key:&str,choice:RestoreChoice)->Result<(),String> {
    if choice==RestoreChoice::Discard {w.restart.stores.prepare_retirement(key)?.await?;}
    if w.restart.change(w,|owner|owner.choose(key,choice))?.is_none() {return Ok(());}
    if let Some(warning)=w.restart.publish(true).await? {w.changed(Err(warning));}
    let result=async {w.restart.stores.retire_copy(key)?.await}.await;
    let _=gio::spawn_blocking(collect_stores).await;
    result.map(|_|())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disabled_session_storage_allows_drawing_retirement_without_a_coordinator() {
        assert!(!enabled());
        let recovery = Recovery::default();
        assert!(recovery.coordinator().is_err());
        glib::MainContext::new().block_on(recovery.prepare_retirement()).unwrap();
    }
}
