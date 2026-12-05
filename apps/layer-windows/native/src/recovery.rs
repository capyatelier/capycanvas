use crate::{document_io::io_error, documents::recovery_environment};
use layer_core::package::session_store::{AtomicReplaceError, OwnerLock, DrawingStore, create_directory,collect_unreferenced_stores,restore_error,set_restore_error};
use layer_host::{
    NativeHost, Renderer,
    session_stores::{SessionStores,StoreResult},
    window::{DocumentWindow, Parked},
};
use layer_ui::{
    DestinationFingerprint, UiSession,
    session_recovery::{
        ClaimedManifest, RecoveryStep, RestoreCause, RestoreChoice, RestoreTicket, SessionCapture, SessionDrawing, SessionManifest, SessionRecovery, SessionRestore, SessionStamp,
    },
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender, SyncSender},
    },
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
static NEXT: AtomicU64 = AtomicU64::new(1);
static LAUNCHED: AtomicBool = AtomicBool::new(false);
const RESTORE_BINDING: u64 = u64::MAX;
fn key() -> String {
    format!(
        "{:x}-{:x}-{:x}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}
fn cancelled(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {Err("Session operation cancelled".into())} else {Ok(())}
}
struct Storage {
    directory: PathBuf,
    lease: Arc<OwnerLock>,
    manifest: SessionManifest,
    stores:SessionStores,
    warnings: Vec<String>,
}
struct Opened {manifest:SessionManifest,causes:BTreeMap<String,String>,windows:usize,stores:SessionStores,lease:Arc<OwnerLock>}
struct Checkpoint {stage:Option<SessionManifest>,captures:Vec<(u64,String,SessionCapture,SessionStamp)>,closed:Option<String>,manifest:SessionManifest}
impl Checkpoint {
    fn new(recovery:&mut SessionRecovery,live:Vec<SessionDrawing>,active:u64,clean_exit:bool,closed:Option<String>,captures:Vec<(u64,String,SessionCapture,SessionStamp)>)->Result<Self,String> {
        let members=recovery.manifest().drawings.iter().map(|drawing|drawing.key.clone()).collect::<BTreeSet<_>>();
        let stage=if live.iter().any(|drawing|!members.contains(&drawing.key)) {Some(recovery.stage(live.clone(),active)?)} else {None};
        let closed=closed.filter(|key|members.contains(key));
        if let Some(key)=&closed {recovery.close(key)?;}
        let manifest=recovery.checkpoint(live,active,clean_exit)?;
        Ok(Self {stage,captures,closed,manifest})
    }
}
impl Storage {
    fn create(root: &std::path::Path) -> Result<Self, String> {
        let packed = layer_core::package::session_store::packed_sessions(root)?;
        let directory = packed.join(key());
        create_directory(&directory)?;
        let lease = OwnerLock::claim(&directory.join("owner.lock"))?
            .ok_or("Session storage is already open")?;
        Ok(Self {
            stores:SessionStores::native(directory.clone(),Arc::new(||{})),
            directory,
            lease: Arc::new(lease),
            manifest: SessionManifest::default(),
            warnings: Vec::new(),
        })
    }
    fn open(root: &std::path::Path) -> Result<(Self, usize), String> {
        let session_root = root;
        let packed = layer_core::package::session_store::import_session_directories(root, "session.json", "owner.lock")?;
        let root = packed.as_path();
        create_directory(root)?;
        let mut candidates = Vec::new();
        for entry in fs::read_dir(root).map_err(|e| io_error("list sessions", e))? {
            let entry = entry.map_err(|e| io_error("list sessions", e))?;
            if entry
                .file_type()
                .map_err(|e| io_error("inspect session", e))?
                .is_dir()
            {
                candidates.push((
                    entry
                        .metadata()
                        .and_then(|m| m.modified())
                        .unwrap_or(UNIX_EPOCH),
                    entry.path(),
                ));
            }
        }
        candidates.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
        for (_,directory) in &candidates {
            let Some(_lease)=OwnerLock::claim(&directory.join("owner.lock"))? else{continue};
            if matches!(SessionManifest::read(&directory.join("session.json")),Ok(Some(manifest)) if manifest.drawings.is_empty()) {pollster::block_on(collect_unreferenced_stores(directory,&Default::default(),&AtomicBool::new(false)));}
        }
        let mut claimed = None;
        let mut spare = None;
        let mut others = 0;
        let mut notices = Vec::new();
        for (_, directory) in candidates {
            let Some(lease) = OwnerLock::claim(&directory.join("owner.lock"))? else {
                continue;
            };
            let path = directory.join("session.json");
            if claimed.is_some() {
                others += usize::from(matches!(SessionManifest::read(&path), Ok(Some(manifest)) if !manifest.drawings.is_empty()));
                continue;
            }
            match SessionManifest::read_claimed(&path)? {
                ClaimedManifest::Ready(manifest) if !manifest.drawings.is_empty() => claimed = Some((directory, lease, manifest)),
                ClaimedManifest::SetAside { error, .. } => notices.push(error),
                ClaimedManifest::Ready(manifest) => {spare.get_or_insert((directory, lease, manifest));},
                ClaimedManifest::Missing => {spare.get_or_insert((directory, lease, SessionManifest::default()));},
            }
        }
        let mut storage=match claimed.or(spare) {
            Some((directory,lease,manifest))=>{let storage=Self {stores:SessionStores::native(directory.clone(),Arc::new(||{})),directory,lease:Arc::new(lease),manifest,warnings:Vec::new()};storage.collect(&AtomicBool::new(false));storage},
            None=>Self::create(session_root)?,
        };
        storage.warnings.extend(notices);Ok((storage,others))
    }
    fn opened(&self,windows:usize)->Opened {
        let causes=self.manifest.drawings.iter().filter_map(|drawing|match restore_error(&self.directory.join(&drawing.key)) {
            Ok(Some(cause))|Err(cause)=>Some((drawing.key.clone(),cause)),
            Ok(None)=>None,
        }).collect();
        Opened {manifest:self.manifest.clone(),causes,windows,stores:self.stores.clone(),lease:self.lease.clone()}
    }
    fn publish(&mut self,manifest:SessionManifest)->Result<(),AtomicReplaceError> {
        let published=manifest.publish_checked(&self.directory.join("session.json"));
        if published.as_ref().map_or_else(|failure|failure.published,|()|true) {self.manifest=manifest;}
        published
    }
    fn store(&self,id:u64,key:&str)->Result<DrawingStore,String>{self.stores.adopt(id,key)}
    fn collect(&self,cancel:&AtomicBool){
        let reachable=self.manifest.drawings.iter().map(|drawing|drawing.key.clone()).chain(self.stores.bindings().into_iter().map(|(_,store)|store.key().to_owned())).collect::<BTreeSet<_>>();
        pollster::block_on(collect_unreferenced_stores(&self.directory,&reachable,cancel));
    }
    fn end(&mut self,manifest:SessionManifest,key:&str,cause:Option<String>)->Result<(),String>{
        let path=self.directory.join(key);
        if let Some(cause)=&cause && let Err(diagnostic)=set_restore_error(&path,Some(cause)) {self.warnings.push(format!("{cause}\n{diagnostic}"));}
        self.publish(manifest).map_err(|failure|failure.error)?;
        if cause.is_none() && let Err(error)=set_restore_error(&path,None) {self.warnings.push(error);}
        Ok(())
    }
    fn discard(&mut self,manifest:SessionManifest,key:&str,cancel:&AtomicBool)->Result<(),String>{
        self.stores.prepare_retirement(key)?.wait_on_worker()?;
        cancelled(cancel)?;self.publish(manifest).map_err(|failure|failure.error)?;
        self.stores.retire_copy(key)?.wait_on_worker()?;self.collect(cancel);Ok(())
    }
    fn capture(&mut self,checkpoint:Checkpoint,cancel:&AtomicBool)->Result<(),String>{
        let Checkpoint {stage,captures,closed,manifest}=checkpoint;
        if let Some(stage)=stage {cancelled(cancel)?;self.publish(stage).map_err(|failure|failure.error)?;}
        for (id,key,capture,stamp) in captures {
            self.store(id,&key)?;
            if !self.stores.is_current(id,&stamp) {self.stores.checkpoint(id,capture,stamp,true)?.wait_on_worker()?;}
        }
        if let Some(key)=&closed {self.stores.prepare_retirement(key)?.wait_on_worker()?;}
        cancelled(cancel)?;self.publish(manifest).map_err(|failure|failure.error)?;
        if let Some(key)=&closed {self.stores.retire_copy(key)?.wait_on_worker()?;}
        self.collect(cancel);Ok(())
    }
}
fn read(stores:&SessionStores,key:&str,limits:layer_core::ProjectLimits,cancel:&AtomicBool)->Result<(SessionRestore,bool),String>{
    stores.adopt(RESTORE_BINDING,key)?;
    cancelled(cancel)?;
    let StoreResult::Restored {session,recovered_previous}=stores.restore(RESTORE_BINDING,limits)?.wait_on_worker()? else {return Err("Unexpected drawing storage reply".into());};
    Ok((*session.ok_or("Session drawing is missing")?,recovered_previous))
}
fn prepare(environment:&layer_host::open::OpenEnvironment,restored:SessionRestore,recovered:bool,active:bool,stopping:&AtomicBool)->Result<Box<UiSession<Renderer>>,String>{
    let mut candidate=environment.prepare(restored.document().clone(),||stopping.load(Ordering::Acquire))?;
    let observed=restored.state.location.as_ref().and_then(|location|DestinationFingerprint::observe_path(std::path::Path::new(&location.uri),restored.state.destination.as_ref()));
    candidate.restore_session(restored,recovered,observed)?;
    let deadline=Instant::now()+layer_host::open::PREPARE_DEADLINE;
    while !candidate.can_park_document()||candidate.retained_document_tiles().try_blobs()?.is_none(){
        cancelled(stopping)?;
        candidate.frame(0,0)?;
        if Instant::now()>=deadline{return Err("Session drawing preparation timed out".into());}
        std::thread::sleep(Duration::from_millis(2));
    }
    if !active {candidate.park_document()?;drop(candidate.renderer_mut().0.take());}
    Ok(candidate)
}
enum Job {
    Open,
    Fresh,
    Publish(SessionManifest),
    Begin(SessionManifest),
    End{manifest:SessionManifest,key:String,cause:Option<String>},
    Discard{manifest:SessionManifest,key:String},
    Capture(Checkpoint),
    RetireSession(Box<UiSession<Renderer>>),
    #[cfg_attr(
        not(target_os = "windows"),
        expect(dead_code, reason = "Used by the Windows host")
    )]
    RetireRenderer(Box<Renderer>),
    Stop,
}
enum Finished {
    Opened(Result<Opened, String>),
    Begun(Result<(),AtomicReplaceError>),
    Captured(Result<(),String>),
    Updated(Result<(),String>),
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Action {
    Retry,
    KeepOpen,
    Later { id: u64 },
    Discard { id: u64 },
    RestoreDrawing { id: u64 },
}
pub(crate) struct Attempt {ticket:Option<RestoreTicket>,settle:Sender<Settled>,wake:Arc<dyn Fn()+Send+Sync>,interrupted:String}
impl Attempt {
    fn end(&mut self,cause:String) {
        if let Some(ticket)=self.ticket.take() {let _=self.settle.send(Settled::Ended(ticket,cause));(self.wake)();}
    }
}
impl Drop for Attempt {
    fn drop(&mut self) {let cause=std::mem::take(&mut self.interrupted);self.end(cause);}
}
enum Settled {Prepared(Box<UiSession<Renderer>>,Attempt),Ended(RestoreTicket,String)}
pub(crate) struct Prepared {pub id:u64,pub candidate:Box<UiSession<Renderer>>,pub attempt:Attempt}
struct Begun {ticket:RestoreTicket,environment:Box<layer_host::open::OpenEnvironment>,active:bool,interrupted:String,wake:Arc<dyn Fn()+Send+Sync>}
pub(crate) struct Service {
    send: SyncSender<Job>,
    receive: Receiver<(Finished,Vec<String>,Option<SessionManifest>)>,
    thread: Option<JoinHandle<()>>,
    cancel: Arc<AtomicBool>,
    wake: Arc<dyn Fn()+Send+Sync>,
    deferred: VecDeque<Job>,
    pending: usize,
    recovery: SessionRecovery,
    claimed: Vec<String>,
    recovered: bool,
    durable: SessionManifest,
    step: RecoveryStep,
    begun: Option<Begun>,
    running: Option<(RestoreTicket,String)>,
    abandoned: Option<RestoreTicket>,
    lease: Option<Arc<OwnerLock>>,
    settle: Sender<Settled>,
    settled: Receiver<Settled>,
    prepared: Option<(Box<UiSession<Renderer>>,Attempt)>,
    reserve: bool,
    stamps: BTreeMap<u64, SessionStamp>,
    pending_stamps: BTreeMap<u64, SessionStamp>,
    stores:Option<SessionStores>,
    restore_errors: Vec<String>,
    published: Option<(String, Option<SessionStamp>)>,
    windows: usize,
    ready: bool,
    closing: bool,
    closed: bool,
    error: Option<String>,
    next_observation: Instant,
    changed: bool,
}
impl Service {
    pub fn open(wake: impl Fn() + Send + Sync + 'static) -> Result<Self, String> {
        let root = crate::storage::roots()?.sessions();
        let wake:Arc<dyn Fn()+Send+Sync>=Arc::new(wake);
        let (send, jobs) = mpsc::sync_channel(1);
        let (reply, receive) = mpsc::channel();
        let (settle, settled) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let stopping = cancel.clone();
        let notify = wake.clone();
        let thread=std::thread::Builder::new().name("capy-session".into()).stack_size(8*1024*1024).spawn(move||{
            let mut storage:Option<Storage>=None;
            let unavailable=||"Session storage is unavailable".to_string();
            for job in std::iter::once(Job::Open).chain(jobs.iter()) {
                let completed=match job {
                    Job::Stop=>break,Job::RetireSession(session)=>{drop(session);continue},Job::RetireRenderer(renderer)=>{drop(renderer);continue},
                    Job::Open|Job::Fresh=>{
                        storage=None;
                        let opened=if matches!(job,Job::Fresh) {Storage::create(&root).map(|storage|(storage,0))} else {Storage::open(&root)};
                        Finished::Opened(opened.map(|(next,others)|{let opened=next.opened(if LAUNCHED.swap(true,Ordering::AcqRel){0}else{others});storage=Some(next);opened}))
                    },
                    Job::Publish(manifest)=>Finished::Updated(storage.as_mut().ok_or_else(unavailable).and_then(|storage|storage.publish(manifest).map_err(|failure|failure.error))),
                    Job::Begin(manifest)=>Finished::Begun(storage.as_mut().ok_or_else(||AtomicReplaceError::from(unavailable())).and_then(|storage|storage.publish(manifest))),
                    Job::End{manifest,key,cause}=>Finished::Updated(storage.as_mut().ok_or_else(unavailable).and_then(|storage|storage.end(manifest,&key,cause))),
                    Job::Discard{manifest,key}=>Finished::Updated(storage.as_mut().ok_or_else(unavailable).and_then(|storage|storage.discard(manifest,&key,&stopping))),
                    Job::Capture(checkpoint)=>Finished::Captured(storage.as_mut().ok_or_else(unavailable).and_then(|storage|storage.capture(checkpoint,&stopping))),
                };
                let warnings=storage.as_mut().map_or_else(Vec::new,|storage|std::mem::take(&mut storage.warnings));
                let _=reply.send((completed,warnings,storage.as_ref().map(|storage|storage.manifest.clone())));notify();
            }
        }).map_err(|_|"Could not start session worker")?;
        Ok(Self {
            send,
            receive,
            thread: Some(thread),
            cancel,
            wake,
            deferred: VecDeque::new(),
            pending: 1,
            recovery: SessionRecovery::default(),
            claimed: Vec::new(),
            recovered: false,
            durable: SessionManifest::default(),
            step: RecoveryStep::Done,
            begun: None,
            running: None,
            abandoned: None,
            lease: None,
            settle,
            settled,
            prepared: None,
            reserve: false,
            stamps: BTreeMap::new(),
            pending_stamps: BTreeMap::new(),
            stores:None,
            restore_errors: vec![],
            published: None,
            windows: 0,
            ready: false,
            closing: false,
            closed: false,
            error: None,
            next_observation: Instant::now(),
            changed: true,
        })
    }
    fn queue(&mut self, job: Job) {
        self.deferred.push_back(job);
    }
    fn request(&mut self, job: Job) {
        self.pending += 1;
        self.queue(job);
    }
    fn drain(&mut self) -> Result<(), String> {
        while let Some(job) = self.deferred.pop_front() {
            match self.send.try_send(job) {
                Ok(()) => {}
                Err(mpsc::TrySendError::Full(job)) => {
                    self.deferred.push_front(job);
                    break;
                }
                Err(_) => return Err("Session worker stopped".into()),
            }
        }
        Ok(())
    }
    pub fn watch_pressure(&self,source:layer_ui::StoragePressure) {if let Some(stores)=&self.stores {stores.watch_pressure(source);}}
    pub fn checkpoint(&mut self) { self.next_observation = Instant::now(); }
    pub fn poll<P: Parked>(
        &mut self,
        host: &mut NativeHost,
        window: &DocumentWindow<P>,
        quitting: bool,
    ) -> Result<bool, String> {
        loop {
            let (completed,warnings,durable)=match self.receive.try_recv(){
                Ok(completed)=>completed,
                Err(mpsc::TryRecvError::Empty)=>break,
                Err(mpsc::TryRecvError::Disconnected)=>{
                    let error="Session worker stopped unexpectedly".to_string();
                    host.session.storage_failed(error.clone());
                    self.changed|=self.error.as_ref()!=Some(&error);self.error=Some(error);self.pending=0;break;
                }
            };
            self.restore_errors.extend(warnings);
            if let Some(durable)=durable {self.durable=durable;}
            self.pending=self.pending.saturating_sub(1);
            self.changed = true;
            match completed {
                Finished::Opened(Ok(opened))=>self.claim(host,window,opened)?,
                Finished::Opened(Err(error))=>{host.session.storage_failed(error.clone());self.error=Some(error);},
                Finished::Begun(result)=>self.begun(result),
                Finished::Updated(result)=>self.restore_errors.extend(result.err()),
                Finished::Captured(result) => match result {
                    Ok(()) => {self.stamps=std::mem::take(&mut self.pending_stamps);self.closed=self.closing;let current=self.stamps.get(&window.documents.selected()).cloned();
                        self.published=match self.published.take() {Some((notice,None))=>Some((notice,current)),Some((notice,Some(baseline))) if current.as_ref()!=Some(&baseline)=>{if host.error.as_ref()==Some(&notice) {host.error=None;}None},unchanged=>unchanged};}
                    Err(error)=>{self.pending_stamps.clear();self.closed=self.closing&&!quitting&&!self.durable.drawings.iter().any(|drawing|drawing.id==window.documents.selected());self.error=Some(error);}
                },
            }
        }
        while let Ok(settled)=self.settled.try_recv() {
            self.changed=true;
            match settled {
                Settled::Prepared(candidate,attempt)=>self.prepared=Some((candidate,attempt)),
                Settled::Ended(ticket,cause)=>self.finish(ticket,Err(cause)),
            }
        }
        if quitting {self.close_attempt();}
        if host.session.asset_writer().binding().is_none() && let Some(stores)=&self.stores {stores.install_storage(window.documents.selected(),&host.session)?;}
        if self.closed && (quitting || host.session.state().document_file.close_ready) {
            self.drain()?;
            return Ok(std::mem::take(&mut self.changed));
        }
        if !host.session.state().document_file.close_ready && !quitting {
            self.closing = false;
            self.closed = false;
        }
        if self.ready && (self.changed || matches!(self.step,RecoveryStep::Attempt(_))) {self.advance(host,window,quitting)?;}
        if self.ready && self.pending==0 && self.error.is_none() && !host.session.recovery_document().busy && (quitting || Instant::now() >= self.next_observation) {
            self.capture(host,window,quitting)?;
        }
        self.drain()?;
        Ok(std::mem::take(&mut self.changed))
    }
    fn claim<P:Parked>(&mut self,host:&mut NativeHost,window:&DocumentWindow<P>,opened:Opened)->Result<(),String> {
        let Opened {manifest,causes,windows,stores,lease}=opened;
        stores.set_wake(host.wake_callback());
        stores.attach_window(window,host)?;
        self.stores=Some(stores);
        self.windows=windows;
        let placeholder=(window.documents.order().len()==1 && host.session.can_replace_startup_session(&host.session.session_stamp())).then(||window.documents.selected());
        match SessionRecovery::claim(manifest.clone(),causes,placeholder) {
            Ok(recovery)=>{
                self.lease=Some(lease);
                if !manifest.drawings.is_empty() {self.request(Job::Publish(recovery.manifest().clone()));}
                self.claimed=manifest.drawings.into_iter().map(|drawing|drawing.key).collect();
                self.recovered = !manifest.clean_exit;
                self.recovery=recovery;self.ready=true;self.reserve=true;
            },
            Err(error)=>{host.session.storage_failed(error.clone());self.error=Some(error);},
        }
        Ok(())
    }
    fn advance<P:Parked>(&mut self,host:&NativeHost,window:&DocumentWindow<P>,quitting:bool)->Result<(),String> {
        let order=window.documents.order();
        let live=self.stores.as_ref().map_or_else(Vec::new,|stores|stores.bindings().into_iter().filter(|(id,_)|order.contains(id)).map(|(_,store)|store.key().to_owned()).collect::<Vec<_>>());
        self.step=self.recovery.next(&live.iter().map(String::as_str).collect::<Vec<_>>());
        let RecoveryStep::Attempt(drawing)=&self.step else {return Ok(())};
        if quitting || self.closing || self.error.is_some() || self.abandoned.is_some() || host.session.engine().backend().0.is_none() {return Ok(());}
        let key=drawing.key.clone();
        let mut environment=recovery_environment(&host.session)?;
        environment.admission=window.documents.admission(&host.session.retained_document_tiles());
        let active=order.len()==1 && self.replaces(window.documents.selected(),host);
        match self.recovery.begin(&key) {
            Ok((ticket,manifest))=>{
                let interrupted=layer_ui::DocumentTransportRefusal::RecoveryServiceUnavailable.message(host.session.localization()).to_string();
                self.running=Some((ticket.clone(),layer_ui::bootstrap_view(host.session.localization()).editor_closed.to_string()));
                self.begun=Some(Begun {ticket,environment:Box::new(environment),active,interrupted,wake:host.wake_callback()});
                self.step=RecoveryStep::Busy;
                self.request(Job::Begin(manifest));
            },
            Err(error)=>self.error=Some(error),
        }
        Ok(())
    }
    fn begun(&mut self,published:Result<(),AtomicReplaceError>) {
        let Some(Begun {ticket,environment,active,interrupted,wake})=self.begun.take() else {return};
        if let Err(failure)=published && !failure.published {return self.finish(ticket,Err(failure.error));}
        let (Some(stores),Some(lease),Ok(_))=(self.stores.clone(),self.lease.clone(),self.recovery.arm(&ticket)) else {return self.finish(ticket,Err(interrupted))};
        let key=ticket.key().to_owned();
        let attempt=Attempt {ticket:Some(ticket),settle:self.settle.clone(),wake,interrupted};
        let (cancel,recovered)=(self.cancel.clone(),self.recovered);
        let _=std::thread::Builder::new().name("capy-restore".into()).stack_size(8*1024*1024).spawn(move||{
            let mut attempt=attempt;let mut environment=*environment;
            let prepared=read(&stores,&key,environment.limits(),&cancel).and_then(|(restored,previous)|{
                environment.admit_sessions(std::iter::once(&restored.editor))?;
                environment.use_store(&stores,RESTORE_BINDING)?;
                prepare(&environment,restored,recovered||previous,active,&cancel)
            });
            match prepared {
                Ok(candidate)=>{let (settle,wake)=(attempt.settle.clone(),attempt.wake.clone());let _=settle.send(Settled::Prepared(candidate,attempt));wake();},
                Err(cause)=>attempt.end(cause),
            }
            drop(lease);
        });
    }
    fn finish(&mut self,ticket:RestoreTicket,result:Result<u64,String>) {
        if let Some(stores)=&self.stores {match &result {Ok(live)=>{stores.release_binding(*live);stores.remap(&[(RESTORE_BINDING,*live)]);},Err(_)=>stores.release_binding(RESTORE_BINDING)}}
        if self.abandoned.as_ref()==Some(&ticket) {self.abandoned=None;self.changed=true;}
        if self.running.take_if(|(running,_)|*running==ticket).is_none() {return;}
        self.restore_errors.extend(result.as_ref().err().cloned());
        self.conclude(&ticket,result);
    }
    fn close_attempt(&mut self) {
        let armed=self.begun.take().is_none();
        if let Some((ticket,closed))=self.running.take() {
            if armed {self.abandoned=Some(ticket.clone());}
            self.conclude(&ticket,Err(closed));
        }
    }
    fn conclude(&mut self,ticket:&RestoreTicket,result:Result<u64,String>) {
        let cause=result.as_ref().err().cloned();
        match self.recovery.end(ticket,result) {
            Ok(manifest)=>self.request(Job::End {manifest,key:ticket.key().to_owned(),cause}),
            Err(error)=>self.restore_errors.push(error),
        }
        self.reserve=true;self.changed=true;self.next_observation=Instant::now();
    }
    fn capture<P:Parked>(&mut self,host:&NativeHost,window:&DocumentWindow<P>,quitting:bool)->Result<(),String> {
        self.next_observation = Instant::now() + Duration::from_millis(SessionStores::checkpoint_interval_ms());
        let closing_drawing = host.session.state().document_file.close_ready && !quitting;
        let selected=window.documents.selected();
        let placeholder=self.replaces(selected,host);
        let stores=self.stores.clone().ok_or("Session storage is unavailable")?;
        let (mut live,mut captures,mut stamps,mut closed)=(Vec::new(),Vec::new(),BTreeMap::new(),None);
        for &id in window.documents.order() {
            if id==selected && placeholder {continue;}
            let key=stores.bind(id,None)?.key().to_owned();
            if closing_drawing && id==selected {closed=Some(key);continue;}
            let session = window.session(host, id)?;
            let stamp = session.session_stamp();
            if stores.checkpoint_due(id,stamp.clone(),quitting || closing_drawing)? {captures.push((id,key.clone(),session.capture_session()?,stamp.clone()));}
            stamps.insert(id, stamp);
            live.push(SessionDrawing {id,key});
        }
        let active=if live.iter().any(|drawing|drawing.id==selected) {selected} else {window.documents.after_close().filter(|id|live.iter().any(|drawing|drawing.id==*id)).unwrap_or(0)};
        let checkpoint=Checkpoint::new(&mut self.recovery,live,active,quitting,closed,captures)?;
        self.reserve=true;
        if checkpoint.stage.is_some() || !checkpoint.captures.is_empty() || checkpoint.closed.is_some()
            || checkpoint.manifest!=self.durable || quitting || closing_drawing
        {
            self.closing = quitting || closing_drawing;
            self.closed = false;
            self.pending_stamps = stamps;
            self.request(Job::Capture(checkpoint));
        }
        Ok(())
    }
    pub fn replaces(&self,selected:u64,host:&NativeHost)->bool {
        self.recovery.replaceable(selected) && host.session.can_replace_startup_session(&host.session.session_stamp())
    }
    pub fn take_prepared(&mut self)->Option<Prepared> {
        let (candidate,attempt)=self.prepared.take()?;
        let running=attempt.ticket.as_ref().filter(|ticket|self.running.as_ref().is_some_and(|(running,_)|running==*ticket));
        match running.and_then(|ticket|self.recovery.manifest().drawings.iter().find(|drawing|drawing.key==ticket.key())).map(|drawing|drawing.id) {
            Some(id)=>Some(Prepared {id,candidate,attempt}),
            None=>{self.queue(Job::RetireSession(candidate));None},
        }
    }
    pub fn end(&mut self,mut attempt:Attempt,result:Result<u64,String>) {
        if let Some(ticket)=attempt.ticket.take() {self.finish(ticket,result);(self.wake)();}
    }
    pub fn saved_order(&self,order:&[u64])->Vec<u64> {
        let bindings=self.stores.as_ref().map_or_else(Vec::new,SessionStores::bindings);
        let rank=|id:&u64|bindings.iter().find(|(bound,_)|bound==id).and_then(|(_,store)|self.claimed.iter().position(|key|key==store.key()));
        let mut ranked=order.iter().copied().filter(|id|rank(id).is_some()).collect::<Vec<_>>();
        ranked.sort_by_key(rank);
        let mut ranked=ranked.into_iter();
        order.iter().map(|id|if rank(id).is_some() {ranked.next().unwrap_or(*id)} else {*id}).collect()
    }
    pub fn identities(&mut self)->Option<Vec<u64>> {
        std::mem::take(&mut self.reserve).then(||self.recovery.manifest().drawings.iter().map(|drawing|drawing.id).collect())
    }
    pub fn publish_errors(&mut self,host:&mut NativeHost)->bool{
        if self.restore_errors.is_empty() {return false;}
        let notice=layer_ui::document_recovery_unavailable(host.session.localization(),&std::mem::take(&mut self.restore_errors).join("\n"));host.error=Some(notice.clone());self.published=Some((notice,None));true
    }
    fn choice(&self)->Option<&(SessionDrawing,RestoreCause)> {
        match &self.step {RecoveryStep::Choose(choices)=>choices.first(),_=>None}
    }
    fn answer(&self,id:u64)->Result<String,String>{
        self.choice().filter(|(drawing,_)|drawing.id==id).map(|(drawing,_)|drawing.key.clone()).ok_or_else(||"This drawing is not waiting for a recovery choice".into())
    }
    pub fn dispatch(
        &mut self,
        session: &mut UiSession<Renderer>,
        action: Action,
    ) -> Result<(), String> {
        match action {
            Action::Retry => {
                self.error = None;
                self.closed = false;
                self.next_observation = Instant::now();
                if !self.ready {self.request(Job::Open);}
            }
            Action::KeepOpen => {
                session.reset_document_close();
                self.closing = false;
                self.closed = false;
                if !self.ready {
                    self.stamps.clear();
                    self.request(Job::Fresh);
                }
                self.error = None;
            }
            Action::Later { id } => {
                let key=self.answer(id)?;self.recovery.choose(&key,RestoreChoice::Later)?;
            }
            Action::Discard { id } => {
                let key = self.answer(id)?;
                if let Some(manifest)=self.recovery.choose(&key,RestoreChoice::Discard)? {self.request(Job::Discard {manifest,key});}
            }
            Action::RestoreDrawing { id } => {
                let key=self.answer(id)?;self.recovery.choose(&key,RestoreChoice::Retry)?;
            }
        }
        self.step = RecoveryStep::Done;
        self.changed = true;
        self.drain()
    }
    fn busy(&self) -> bool {
        self.pending > 0
    }
    pub fn close_ready(&self) -> bool {
        self.closed && !self.busy()
    }
    pub fn failed(&self)->bool{self.error.is_some()&&!self.closed}
    pub fn needs_attention(&self)->bool{self.error.is_some()||!self.busy()&&self.choice().is_some()}
    #[cfg_attr(
        all(not(target_os = "windows"), not(test)),
        expect(dead_code, reason = "Used by the Windows host")
    )]
    pub fn status(&self, localization: &layer_ui::Localizer, selected: u64, stamp: &SessionStamp) -> serde_json::Value {
        let choice=self.choice();
        let cause=choice.and_then(|(_,cause)|match cause {RestoreCause::Failed(cause)=>Some(cause),RestoreCause::Interrupted {previous}=>previous.as_ref()});
        serde_json::json!({"busy":self.busy(),"restoring":matches!(self.step,RecoveryStep::Busy) || matches!(self.step,RecoveryStep::Attempt(_)) && self.error.is_none(),"closing":self.closing,"ready":self.close_ready(),
            "current":self.stores.as_ref().is_some_and(|stores|stores.is_current(selected,stamp)),
            "camera":self.stamps.get(&selected).map(|stamp|&stamp.state.camera),
            "error":self.error.as_ref().map(|error|layer_ui::document_recovery_unavailable(localization,error)),"drawing":choice.map(|(drawing,_)|drawing.id),"cause":cause,"windows":self.windows})
    }
    #[cfg_attr(
        not(target_os = "windows"),
        expect(dead_code, reason = "Used by the Windows host")
    )]
    pub fn retire_renderer(&mut self, renderer: Renderer) {
        self.queue(Job::RetireRenderer(Box::new(renderer)));
    }
    pub fn stop(&mut self) -> Result<(), String> {
        if self.thread.is_none() {
            return Ok(());
        }
        self.cancel.store(true, Ordering::Release);
        self.close_attempt();
        if let Some((candidate,attempt))=self.prepared.take() {self.queue(Job::RetireSession(candidate));drop(attempt);}
        while let Ok(settled)=self.settled.try_recv() {
            match settled {
                Settled::Prepared(candidate,attempt)=>{self.queue(Job::RetireSession(candidate));drop(attempt);},
                Settled::Ended(ticket,cause)=>self.finish(ticket,Err(cause)),
            }
        }
        let mut result = Ok(());
        while let Some(job) = self.deferred.pop_front() {
            if self.send.send(job).is_err() { result = Err("Session worker stopped".into()); }
        }
        let _ = self.send.send(Job::Stop);
        if let Some(thread) = self.thread.take() {
            let joined = thread.join().map_err(|_| "Session shutdown failed".into());
            result = result.and(joined);
        }
        result
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use layer_core::package::session_store::SessionStore;
    use layer_ui::{Platform, UiAction};
    fn heads(path: &std::path::Path) -> [Option<Vec<u8>>; 2] {
        ["head.0", "head.1"].map(|name| match std::fs::read(path.join(name)) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => panic!("{error}"),
        })
    }
    fn checkpoint(manifest:SessionManifest,captures:Vec<(u64,String,SessionCapture,SessionStamp)>)->Checkpoint {Checkpoint {stage:None,captures,closed:None,manifest}}
    fn attempt(recovery:&mut SessionRecovery,storage:&mut Storage,key:&str,live:u64)->Result<u64,String> {
        let (ticket,manifest)=recovery.begin(key).unwrap();storage.publish(manifest).unwrap();recovery.arm(&ticket).unwrap();
        let result=read(&storage.stores,key,Default::default(),&AtomicBool::new(false)).map(|_|live);
        storage.stores.release_binding(RESTORE_BINDING);
        let manifest=recovery.end(&ticket,result.clone()).unwrap();storage.end(manifest,key,result.clone().err()).unwrap();result
    }
    fn claim(storage:&Storage)->SessionRecovery {SessionRecovery::claim(storage.manifest.clone(),storage.opened(0).causes,None).unwrap()}
    #[test]
    fn pressure_storage_keeps_one_writer_through_the_first_checkpoint() {
        let root=TempDir::new();let cancel=AtomicBool::new(false);
        let mut storage=Storage::create(&root.path).unwrap();
        let session=UiSession::from_project(Renderer(None),layer_ui::new_drawing(32,24,&layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap(),None,[32,24],Platform::Windows).unwrap();
        let binding=storage.stores.bind(1,None).unwrap();
        assert!(matches!(storage.stores.pressure(1,session.retained_document_tiles()).unwrap().wait_on_worker().unwrap(),StoreResult::Durable(_)));
        storage.collect(&cancel);
        assert_eq!(storage.stores.bindings().len(),1);
        assert!(!binding.path().join(".retired").exists());
        assert!(pollster::block_on(SessionStore::open(binding.path())).is_err());
        let manifest=storage.manifest.stage(vec![SessionDrawing{id:1,key:binding.key().into()}],1).unwrap();
        storage.capture(checkpoint(manifest,vec![(1,binding.key().into(),session.capture_session().unwrap(),session.session_stamp())]),&cancel).unwrap();
        assert_eq!(storage.stores.bindings().len(),1);
        assert_eq!(storage.stores.bind(1,None).unwrap().path(),binding.path());
        assert!(pollster::block_on(SessionStore::open(binding.path())).is_err());
    }
    #[test]
    fn a_pending_restore_leaves_tabs_and_opens_available() {
        let mut host=NativeHost::new(Platform::Windows).unwrap();
        #[cfg(target_os="windows")]
        {
            let project=layer_ui::new_drawing(32,24,host.session.localization()).unwrap();
            *host.session=UiSession::from_project(Renderer(Some(crate::test_support::d3d12_renderer().into())),project,None,[32,24],Platform::Windows).unwrap();
        }
        let window=DocumentWindow::<Box<UiSession<Renderer>>>::default();
        let mut recovery=Service::open(||{}).unwrap();
        let (completed,receive)=mpsc::channel();
        recovery.receive=receive;
        let root=TempDir::new();
        let manifest=SessionManifest::default().reconcile(vec![SessionDrawing{id:7,key:"saved-drawing".into()}],7,false).unwrap();
        completed.send((Finished::Opened(Ok(Opened {manifest,..Storage::create(&root.path).unwrap().opened(0)})),vec![],None)).unwrap();
        assert!(recovery.poll(&mut host,&window,false).unwrap());
        assert!(recovery.ready);
        assert_eq!(recovery.status(host.session.localization(),1,&host.session.session_stamp())["restoring"],true);
        let mut documents=crate::documents::DocumentService::open(||{}).unwrap();
        documents.recovery=Some(recovery);
        assert_eq!(documents.tabs_view(&host)["available"],true);
        #[cfg(target_os="windows")]
        {
            let path=TempDir::new();
            documents.dispatch(&mut host,crate::documents::DocumentAction::OpenPaths{paths:vec![path.path.join("during.capy").to_str().unwrap().into()]}).unwrap();
            assert_eq!(documents.status().unwrap()["type"],"opening_busy");
        }
        documents.stop_worker().unwrap();
    }
    #[test]
    fn a_dropped_restore_attempt_ends_and_offers_the_drawing_with_its_cause() {
        let mut host=NativeHost::new(Platform::Windows).unwrap();
        let window=DocumentWindow::<Box<UiSession<Renderer>>>::default();
        let mut service=Service::open(||{}).unwrap();
        let (_completed,receive)=mpsc::channel();service.receive=receive;
        let manifest=SessionManifest::default().reconcile(vec![SessionDrawing{id:3,key:"drawing".into()}],3,false).unwrap();
        service.recovery=SessionRecovery::claim(manifest,BTreeMap::new(),None).unwrap();service.ready=true;
        let (ticket,_)=service.recovery.begin("drawing").unwrap();service.recovery.arm(&ticket).unwrap();service.running=Some((ticket.clone(),"Closed".into()));
        drop(Attempt {ticket:Some(ticket),settle:service.settle.clone(),wake:service.wake.clone(),interrupted:"Recovery service unavailable.".into()});
        service.poll(&mut host,&window,false).unwrap();
        assert!(service.recovery.manifest().restoring.is_empty());
        assert!(service.recovery.manifest().blocked.is_empty());
        let status=service.status(host.session.localization(),1,&host.session.session_stamp());
        assert_eq!(status["drawing"],3);assert_eq!(status["cause"],"Recovery service unavailable.");
        service.stop().unwrap();
    }
    type Replies=Sender<(Finished,Vec<String>,Option<SessionManifest>)>;
    fn detached()->(Service,Replies,Receiver<Job>) {
        let mut service=Service::open(||{}).unwrap();
        let (completed,receive)=mpsc::channel();service.receive=receive;
        let (send,jobs)=mpsc::sync_channel(64);service.send=send;
        (service,completed,jobs)
    }
    #[test]
    fn closing_ends_a_stalled_restore_and_checkpoints_without_waiting_for_it() {
        let root=TempDir::new();
        let mut storage=Storage::create(&root.path).unwrap();
        let saved=storage.manifest.reconcile(vec![SessionDrawing{id:4,key:"stalled".into()}],4,false).unwrap();storage.publish(saved).unwrap();
        let mut host=NativeHost::new(Platform::Windows).unwrap();
        let window=DocumentWindow::<Box<UiSession<Renderer>>>::default();
        let (mut service,completed,jobs)=detached();
        let pump=|storage:&mut Storage|for job in jobs.try_iter() {
            let finished=match job {
                Job::Publish(manifest)=>Finished::Updated(storage.publish(manifest).map_err(|failure|failure.error)),
                Job::End {manifest,key,cause}=>Finished::Updated(storage.end(manifest,&key,cause)),
                Job::Capture(checkpoint)=>Finished::Captured(storage.capture(checkpoint,&AtomicBool::new(false))),
                _=>continue,
            };
            completed.send((finished,vec![],Some(storage.manifest.clone()))).unwrap();
        };
        completed.send((Finished::Opened(Ok(storage.opened(0))),vec![],None)).unwrap();
        for _ in 0..2 {service.poll(&mut host,&window,false).unwrap();pump(&mut storage);}
        let (ticket,manifest)=service.recovery.begin("stalled").unwrap();storage.publish(manifest).unwrap();service.recovery.arm(&ticket).unwrap();
        service.running=Some((ticket.clone(),"Closed".into()));
        let attempt=Attempt {ticket:Some(ticket.clone()),settle:service.settle.clone(),wake:service.wake.clone(),interrupted:"Interrupted".into()};
        let (release,stalled)=mpsc::channel::<()>();
        let reader=std::thread::spawn(move||{let _=stalled.recv_timeout(Duration::from_secs(60));drop(attempt);});
        for _ in 0..20 {if service.close_ready() {break;}service.poll(&mut host,&window,true).unwrap();pump(&mut storage);}
        assert!(service.close_ready());assert_eq!(service.abandoned,Some(ticket));
        service.stop().unwrap();
        assert!(!reader.is_finished());
        let saved=SessionManifest::read(&storage.directory.join("session.json")).unwrap().unwrap();
        assert!(saved.restoring.is_empty());assert!(saved.clean_exit);
        assert_eq!(claim(&storage).next(&[]),RecoveryStep::Attempt(SessionDrawing{id:4,key:"stalled".into()}));
        release.send(()).unwrap();reader.join().unwrap();
        let Ok(Settled::Ended(ticket,cause))=service.settled.try_recv() else {panic!("The reader did not end its attempt")};
        service.finish(ticket,Err(cause));
        assert!(service.abandoned.is_none());assert!(service.restore_errors.is_empty());
    }
    #[test]
    fn a_startup_recovery_notice_clears_once_a_later_edit_is_checkpointed() {
        let mut host=NativeHost::new(Platform::Windows).unwrap();
        let window=DocumentWindow::<Box<UiSession<Renderer>>>::default();
        let mut recovery=Service::open(||{}).unwrap();
        let (completed,receive)=mpsc::channel();recovery.receive=receive;
        let root=TempDir::new();
        completed.send((Finished::Opened(Ok(Storage::create(&root.path).unwrap().opened(0))),vec!["Invalid saved session".into()],None)).unwrap();
        recovery.poll(&mut host,&window,false).unwrap();
        assert!(recovery.publish_errors(&mut host));
        let notice=host.error.clone();
        let stamp=host.session.session_stamp();let mut edited=stamp.clone();edited.revision+=1;
        for (stamp,kept) in [(stamp.clone(),true),(stamp,true),(edited,false)] {
            recovery.pending_stamps=BTreeMap::from([(window.documents.selected(),stamp)]);
            completed.send((Finished::Captured(Ok(())),vec![],None)).unwrap();
            recovery.poll(&mut host,&window,false).unwrap();
            assert_eq!(host.error,if kept {notice.clone()} else {None});
        }
        recovery.stop().unwrap();
    }
    #[test]
    fn failed_deferred_send_still_joins_the_recovery_worker() {
        let (failed, observed) = mpsc::channel();
        let mut service = Service::open(move || {
            failed.send(()).unwrap();
            std::panic::resume_unwind(Box::new(()));
        }).unwrap();
        observed.recv_timeout(Duration::from_secs(30)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        while !service.thread.as_ref().unwrap().is_finished() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        service.deferred.push_back(Job::Open);
        assert!(service.stop().is_err());
        assert!(service.thread.is_none());
        service.stop().unwrap();
    }
    fn session() -> UiSession<Renderer> {
        UiSession::from_project(Renderer(None),layer_ui::new_drawing(32,24,&layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap(),None,[32,24],Platform::Windows).unwrap()
    }
    fn capture() -> SessionCapture {session().capture_session().unwrap()}
    #[test]
    fn recovery_status_reports_only_the_selected_committed_camera() {
        let mut service=Service::open(||{}).unwrap();
        let localization=layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let session=UiSession::from_project(Renderer(None),layer_ui::new_drawing(32,24,&localization).unwrap(),None,[32,24],Platform::Windows).unwrap();
        let committed=session.session_stamp();let mut pending=committed.clone();pending.state.camera.zoom*=2.;
        service.stamps.insert(7,committed.clone());service.pending_stamps.insert(7,pending);
        assert_eq!(service.status(&localization,7,&committed)["camera"],serde_json::json!(committed.state.camera));
        assert!(service.status(&localization,8,&committed)["camera"].is_null());
        service.stop().unwrap();
    }
    #[test]
    fn recovery_failures_and_drawing_choices_drop_the_launch_cover() {
        let mut host=NativeHost::new(Platform::Windows).unwrap();
        let mut documents=crate::documents::DocumentService::open(||{}).unwrap();
        let mut service=Service::open(||{}).unwrap();
        service.pending=0;
        documents.recovery=Some(service);
        let covered=|documents:&crate::documents::DocumentService,host:&mut NativeHost|{host.set_launch_interaction(documents.host_dialog_open());host.launch_state().visible};
        assert!(covered(&documents,&mut host));
        documents.recovery.as_mut().unwrap().step=RecoveryStep::Choose(vec![(SessionDrawing{id:5,key:"unreadable".into()},RestoreCause::Failed("Session drawing is missing".into()))]);
        assert!(!covered(&documents,&mut host));
        documents.recovery.as_mut().unwrap().pending=1;
        assert!(covered(&documents,&mut host));
        documents.recovery.as_mut().unwrap().error=Some("Recovery storage is unavailable".into());
        assert!(!covered(&documents,&mut host));
        documents.stop_worker().unwrap();
    }
    #[test]
    fn recovery_status_requires_the_live_undo_checkpoint_even_when_no_write_is_running() {
        let root=TempDir::new();let mut service=Service::open(||{}).unwrap();
        let stores=SessionStores::native(root.path.clone(),Arc::new(||{}));
        service.stores=Some(stores.clone());service.pending=0;
        let localization=layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let mut session=UiSession::from_project(Renderer(None),layer_ui::new_drawing(32,24,&localization).unwrap(),None,[32,24],Platform::Windows).unwrap();
        for opacity in [1.,0.4] {
            if opacity!=1. {session.dispatch(UiAction::SetLayerOpacity {id:None,opacity}).unwrap();}
            let stamp=session.session_stamp();
            stores.checkpoint(7,session.capture_session().unwrap(),stamp.clone(),true).unwrap().wait_on_worker().unwrap();
            assert_eq!(service.status(&localization,7,&stamp)["current"],true);
        }
        session.dispatch(UiAction::Invoke {command:layer_ui::CommandId::Undo}).unwrap();
        let stamp=session.session_stamp();let status=service.status(&localization,7,&stamp);
        assert_eq!(status["busy"],false);assert_eq!(status["current"],false);
        assert!(!session.engine().can_undo());assert!(session.engine().can_redo());
        stores.checkpoint(7,session.capture_session().unwrap(),stamp.clone(),true).unwrap().wait_on_worker().unwrap();
        assert_eq!(service.status(&localization,7,&stamp)["current"],true);
        service.stop().unwrap();
    }
    #[test]
    fn window_membership_survives_restart_and_live_owners_are_never_claimed() {
        let root=TempDir::new();let cancel=AtomicBool::new(false);
        let mut original=Storage::create(&root.path).unwrap();
        let captured=capture();
        pollster::block_on(original.store(4,"drawing-four").unwrap().with_store(async |store|captured.checkpoint(store,&cancel).await)).unwrap();
        pollster::block_on(original.store(7,"drawing-seven").unwrap().with_store(async |store|captured.checkpoint(store,&cancel).await)).unwrap();
        let manifest=SessionManifest::default().reconcile(vec![SessionDrawing{id:7,key:"drawing-seven".into()},SessionDrawing{id:4,key:"drawing-four".into()}],4,false).unwrap();
        original.publish(manifest).unwrap();
        let concurrent=Storage::open(&root.path).unwrap().0;assert_ne!(concurrent.directory,original.directory);assert!(concurrent.manifest.drawings.is_empty());
        drop(concurrent);
        let directory=original.directory.clone();drop(original);
        let mut restored=Storage::open(&root.path).unwrap().0;assert_eq!(restored.directory,directory);assert_eq!(restored.manifest.drawings.iter().map(|drawing|drawing.id).collect::<Vec<_>>(),[7,4]);assert_eq!(restored.manifest.active,4);
        let closed=restored.manifest.remove(4).unwrap();restored.publish(closed).unwrap();pollster::block_on(restored.store(4,"drawing-four").unwrap().with_store(async |store|store.retire().await)).unwrap();drop(restored);
        let reopened=Storage::open(&root.path).unwrap().0;assert_eq!(reopened.manifest.drawings.iter().map(|drawing|drawing.id).collect::<Vec<_>>(),[7]);assert_eq!(reopened.manifest.active,7);
    }
    #[test]
    fn a_session_without_drawings_is_reused_instead_of_leaving_another_directory() {
        let root=TempDir::new();
        let mut storage=Storage::create(&root.path).unwrap();let directory=storage.directory.clone();drop(storage);
        storage=Storage::open(&root.path).unwrap().0;assert_eq!(storage.directory,directory);
        for clean_exit in [false,true] {let next=storage.manifest.reconcile(vec![],0,clean_exit).unwrap();storage.publish(next).unwrap();}
        let generation=storage.manifest.generation;drop(storage);
        let reopened=Storage::open(&root.path).unwrap().0;assert_eq!(reopened.directory,directory);assert_eq!(reopened.manifest.generation,generation);
        assert_eq!(fs::read_dir(root.path.join("packed")).unwrap().count(),1);
    }
    #[test]
    fn stale_membership_cannot_resurrect_an_explicitly_closed_drawing() {
        let root=TempDir::new();let mut storage=Storage::create(&root.path).unwrap();
        let original=storage.manifest.stage(vec![SessionDrawing{id:3,key:"drawing".into()}],3).unwrap();storage.publish(original.clone()).unwrap();let removed=storage.manifest.remove(3).unwrap();storage.publish(removed).unwrap();
        assert!(storage.publish(original).is_err());assert!(SessionManifest::read(&storage.directory.join("session.json")).unwrap().unwrap().drawings.is_empty());
    }
    #[test]
    fn staged_first_checkpoint_remains_reachable_after_interruption() {
        let root=TempDir::new();let cancel=AtomicBool::new(false);let mut storage=Storage::create(&root.path).unwrap();
        let staged=storage.manifest.stage(vec![SessionDrawing{id:9,key:"first-drawing".into()}],9).unwrap();storage.publish(staged).unwrap();let directory=storage.directory.clone();drop(storage);
        let reopened=Storage::open(&root.path).unwrap().0;assert_eq!(reopened.directory,directory);assert_eq!(reopened.manifest.drawings[0].id,9);assert!(!reopened.manifest.clean_exit);
        assert!(pollster::block_on(reopened.store(9,"first-drawing").unwrap().with_store(async |store|store.load(Default::default(),&cancel).await)).unwrap().is_none());
        let captured=capture();pollster::block_on(reopened.store(9,"first-drawing").unwrap().with_store(async |store|captured.checkpoint(store,&cancel).await)).unwrap();drop(reopened);
        let completed=Storage::open(&root.path).unwrap().0;assert_eq!(completed.manifest.drawings[0].key,"first-drawing");assert!(pollster::block_on(completed.store(9,"first-drawing").unwrap().with_store(async |store|store.load(Default::default(),&cancel).await)).unwrap().is_some());
    }
    #[test]
    fn interrupted_restore_is_blocked_and_corrupt_membership_is_preserved() {
        let root=TempDir::new();let mut storage=Storage::create(&root.path).unwrap();
        let manifest=SessionManifest::default().reconcile(vec![SessionDrawing{id:1,key:"drawing".into()}],1,true).unwrap();storage.publish(manifest).unwrap();
        let interrupted=storage.manifest.begin_restore(1).unwrap();storage.publish(interrupted).unwrap();let directory=storage.directory.clone();
        set_restore_error(&directory.join("drawing"),Some("earlier cause")).unwrap();drop(storage);
        let restored=Storage::open(&root.path).unwrap().0;assert_eq!(restored.directory,directory);
        let recovery=claim(&restored);assert_eq!(recovery.manifest().blocked,[1]);assert!(recovery.manifest().restoring.is_empty());
        assert_eq!(recovery.next(&[]),RecoveryStep::Choose(vec![(SessionDrawing{id:1,key:"drawing".into()},RestoreCause::Interrupted{previous:Some("earlier cause".into())})]));drop(restored);
        fs::write(directory.join("session.json"),b"incomplete membership").unwrap();
        let reopened=Storage::open(&root.path).unwrap().0;assert_eq!(reopened.warnings.len(),1);assert_ne!(reopened.directory,directory);drop(reopened);
        assert!(Storage::open(&root.path).unwrap().0.warnings.is_empty());
        assert!(fs::read_dir(&directory).unwrap().any(|entry|entry.unwrap().file_name().to_string_lossy().starts_with("preserved-")));
        assert!(fs::read_dir(&directory).unwrap().any(|entry|fs::read(entry.unwrap().path()).is_ok_and(|bytes|bytes==b"incomplete membership")));
    }
    #[test]
    fn an_unreadable_drawing_is_offered_this_launch_and_attempted_again_at_the_next_start() {
        let root=TempDir::new();let cancel=AtomicBool::new(false);let mut storage=Storage::create(&root.path).unwrap();
        let captured=capture();pollster::block_on(storage.store(2,"readable").unwrap().with_store(async |store|captured.checkpoint(store,&cancel).await)).unwrap();
        let manifest=SessionManifest::default().reconcile(vec![SessionDrawing{id:5,key:"unreadable".into()},SessionDrawing{id:2,key:"readable".into()}],5,false).unwrap();storage.publish(manifest).unwrap();
        let unreadable=SessionDrawing{id:5,key:"unreadable".into()};
        for _ in 0..2 {
            let mut recovery=claim(&storage);
            assert_eq!(recovery.next(&[]),RecoveryStep::Attempt(unreadable.clone()));
            let failure=attempt(&mut recovery,&mut storage,"unreadable",5).unwrap_err();
            assert_eq!(recovery.next(&[]),RecoveryStep::Attempt(SessionDrawing{id:2,key:"readable".into()}));
            assert_eq!(attempt(&mut recovery,&mut storage,"readable",2),Ok(2));
            assert_eq!(recovery.next(&["readable"]),RecoveryStep::Choose(vec![(unreadable.clone(),RestoreCause::Failed(failure.clone()))]));
            assert!(storage.manifest.blocked.is_empty());assert!(storage.manifest.restoring.is_empty());
            assert_eq!(restore_error(&storage.directory.join("unreadable")).unwrap(),Some(failure));
            let directory=storage.directory.clone();drop(storage);
            storage=Storage::open(&root.path).unwrap().0;assert_eq!(storage.directory,directory);
        }
        let mut recovery=claim(&storage);
        let discarded=recovery.choose("unreadable",RestoreChoice::Discard).unwrap().unwrap();storage.discard(discarded,"unreadable",&cancel).unwrap();
        assert_eq!(storage.manifest.drawings,[SessionDrawing{id:2,key:"readable".into()}]);drop(storage);
        let restarted=Storage::open(&root.path).unwrap().0;assert_eq!(restarted.manifest.drawings.iter().map(|drawing|drawing.id).collect::<Vec<_>>(),[2]);
    }
    #[test]
    fn a_failed_drawing_is_kept_by_capture_and_attempted_again_at_the_next_start() {
        let root=TempDir::new();let cancel=AtomicBool::new(false);let mut storage=Storage::create(&root.path).unwrap();
        let captured=capture();pollster::block_on(storage.store(2,"readable").unwrap().with_store(async |store|captured.checkpoint(store,&cancel).await)).unwrap();
        let manifest=SessionManifest::default().reconcile(vec![SessionDrawing{id:5,key:"failed".into()},SessionDrawing{id:2,key:"readable".into()}],5,false).unwrap();storage.publish(manifest).unwrap();
        let mut recovery=claim(&storage);
        assert!(attempt(&mut recovery,&mut storage,"failed",5).is_err());
        assert_eq!(attempt(&mut recovery,&mut storage,"readable",2),Ok(2));
        let live=|id:u64,key:&str|SessionDrawing{id,key:key.into()};
        for (drawings,clean_exit) in [(vec![live(2,"readable"),live(8,"opened")],false),(vec![live(8,"opened")],true)] {
            let opened=session();
            let staged=Checkpoint::new(&mut recovery,drawings,8,clean_exit,None,vec![(8,"opened".into(),opened.capture_session().unwrap(),opened.session_stamp())]).unwrap();
            storage.capture(staged,&cancel).unwrap();
            assert!(storage.manifest.drawings.iter().any(|drawing|drawing.key=="failed"));
        }
        let directory=storage.directory.clone();drop(storage);
        let storage=Storage::open(&root.path).unwrap().0;assert_eq!(storage.directory,directory);
        let keys=storage.manifest.drawings.iter().map(|drawing|drawing.key.as_str()).collect::<BTreeSet<_>>();
        assert_eq!(keys,BTreeSet::from(["failed","opened","readable"]));
        assert_eq!(claim(&storage).next(&["opened","readable"]),RecoveryStep::Attempt(SessionDrawing{id:5,key:"failed".into()}));
    }
    fn damaged_orphan(storage:&Storage)->PathBuf {
        let orphan=storage.directory.join("unreferenced-copy");
        fs::create_dir_all(orphan.join("resources")).unwrap();fs::create_dir_all(orphan.join("generations")).unwrap();
        fs::write(orphan.join(".lock"),b"").unwrap();fs::write(orphan.join(".retiring"),b"invalid").unwrap();orphan
    }
    #[test]
    fn unrelated_retirement_damage_does_not_block_restore() {
        let root=TempDir::new();let cancel=AtomicBool::new(false);let mut storage=Storage::create(&root.path).unwrap();
        let captured=capture();pollster::block_on(storage.store(1,"drawing").unwrap().with_store(async |store|captured.checkpoint(store,&cancel).await)).unwrap();
        let manifest=SessionManifest::default().reconcile(vec![SessionDrawing{id:1,key:"drawing".into()}],1,false).unwrap();storage.publish(manifest).unwrap();
        let orphan=damaged_orphan(&storage);let directory=storage.directory.clone();drop(storage);
        let mut restored=Storage::open(&root.path).unwrap().0;assert_eq!(restored.directory,directory);
        assert!(restored.warnings.is_empty());
        let mut recovery=claim(&restored);
        assert_eq!(attempt(&mut recovery,&mut restored,"drawing",1),Ok(1));
        assert!(orphan.join(".retired").is_file());
    }
    #[test]
    fn unrelated_retirement_damage_does_not_reject_committed_checkpoints() {
        let root=TempDir::new();let cancel=AtomicBool::new(false);let mut storage=Storage::create(&root.path).unwrap();
        let mut session=UiSession::from_project(Renderer(None),layer_ui::new_drawing(32,24,&layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap(),None,[32,24],Platform::Windows).unwrap();
        let manifest=storage.manifest.stage(vec![SessionDrawing{id:1,key:"drawing".into()}],1).unwrap();
        storage.capture(checkpoint(manifest,vec![(1,"drawing".into(),session.capture_session().unwrap(),session.session_stamp())]),&cancel).unwrap();let orphan=damaged_orphan(&storage);
        for opacity in [0.4,0.8] {
            session.dispatch(UiAction::SetLayerOpacity{id:None,opacity}).unwrap();
            let previous=heads(&storage.directory.join("drawing"));
            storage.capture(checkpoint(storage.manifest.clone(),vec![(1,"drawing".into(),session.capture_session().unwrap(),session.session_stamp())]),&cancel).unwrap();
            assert_ne!(heads(&storage.directory.join("drawing")),previous);
            assert!(storage.warnings.is_empty());
            let restored=pollster::block_on(storage.store(1,"drawing").unwrap().with_store(async |store|store.load(Default::default(),&cancel).await)).unwrap().unwrap();
            assert_eq!(restored.editor.checkpoint(),session.engine().checkpoint());assert!(restored.editor.can_undo());
            assert!(orphan.join(".retired").is_file());
        }
    }
    #[test]
    fn unrelated_retirement_damage_does_not_reject_published_discard() {
        let root=TempDir::new();let cancel=AtomicBool::new(false);let mut storage=Storage::create(&root.path).unwrap();
        let captured=capture();
        for (id,key) in [(1,"closed"),(2,"retained")] {pollster::block_on(storage.store(id,key).unwrap().with_store(async |store|captured.checkpoint(store,&cancel).await)).unwrap();}
        let manifest=SessionManifest::default().reconcile(vec![SessionDrawing{id:1,key:"closed".into()},SessionDrawing{id:2,key:"retained".into()}],2,false).unwrap();storage.publish(manifest).unwrap();
        let orphan=damaged_orphan(&storage);let discarded=storage.manifest.remove(1).unwrap();storage.discard(discarded,"closed",&cancel).unwrap();
        assert!(storage.warnings.is_empty());
        assert_eq!(storage.manifest.drawings,[SessionDrawing{id:2,key:"retained".into()}]);
        assert!(pollster::block_on(storage.store(2,"retained").unwrap().with_store(async |store|store.load(Default::default(),&cancel).await)).unwrap().is_some());
        assert!(orphan.join(".retired").is_file());
    }
    #[test]
    fn restore_causes_follow_durable_keys_and_clear_only_after_acknowledgment() {
        let root=TempDir::new();let cancel=AtomicBool::new(false);let mut storage=Storage::create(&root.path).unwrap();
        let captured=capture();
        for (id,key) in [(1,"first"),(2,"second")] {pollster::block_on(storage.store(id,key).unwrap().with_store(async |store|captured.checkpoint(store,&cancel).await)).unwrap();}
        let manifest=SessionManifest::default().reconcile(vec![SessionDrawing{id:1,key:"first".into()},SessionDrawing{id:2,key:"second".into()}],1,false).unwrap();storage.publish(manifest).unwrap();
        let mut recovery=claim(&storage);
        for key in ["first","second"] {
            let (ticket,manifest)=recovery.begin(key).unwrap();storage.publish(manifest).unwrap();recovery.arm(&ticket).unwrap();
            let manifest=recovery.end(&ticket,Err(format!("{key} restore cause"))).unwrap();storage.end(manifest,key,Some(format!("{key} restore cause"))).unwrap();
        }
        let directory=storage.directory.clone();drop(storage);
        let mut storage=Storage::open(&root.path).unwrap().0;
        assert_eq!(storage.opened(0).causes,BTreeMap::from([("first".into(),"first restore cause".into()),("second".into(),"second restore cause".into())]));
        let mut recovery=claim(&storage);
        assert_eq!(recovery.next(&[]),RecoveryStep::Attempt(SessionDrawing{id:1,key:"first".into()}));
        let (ticket,manifest)=recovery.begin("first").unwrap();storage.publish(manifest).unwrap();recovery.arm(&ticket).unwrap();
        assert!(read(&storage.stores,"first",Default::default(),&cancel).is_ok());storage.stores.release_binding(RESTORE_BINDING);
        let restored=recovery.end(&ticket,Ok(7)).unwrap();
        let membership=fs::read(directory.join("session.json")).unwrap();
        fs::remove_file(directory.join("session.json")).unwrap();fs::create_dir(directory.join("session.json")).unwrap();
        assert!(storage.end(restored.clone(),"first",None).is_err());
        assert_eq!(restore_error(&directory.join("first")).unwrap().as_deref(),Some("first restore cause"));
        fs::remove_dir(directory.join("session.json")).unwrap();fs::write(directory.join("session.json"),membership).unwrap();
        storage.end(restored,"first",None).unwrap();
        assert_eq!(storage.manifest.drawings,[SessionDrawing{id:7,key:"first".into()},SessionDrawing{id:2,key:"second".into()}]);assert!(storage.manifest.blocked.is_empty());
        assert_eq!(restore_error(&directory.join("first")).unwrap(),None);
        assert_eq!(restore_error(&directory.join("second")).unwrap().as_deref(),Some("second restore cause"));
    }
    #[test]
    fn rejected_restore_completion_preserves_membership_and_saved_causes() {
        let root=TempDir::new();let cancel=AtomicBool::new(false);let mut storage=Storage::create(&root.path).unwrap();
        let captured=capture();
        for (id,key) in [(1,"first"),(2,"second")] {pollster::block_on(storage.store(id,key).unwrap().with_store(async |store|captured.checkpoint(store,&cancel).await)).unwrap();set_restore_error(&storage.directory.join(key),Some(key)).unwrap();}
        let manifest=SessionManifest::default().reconcile(vec![SessionDrawing{id:1,key:"first".into()},SessionDrawing{id:2,key:"second".into()}],1,false).unwrap();storage.publish(manifest).unwrap();
        let mut recovery=claim(&storage);
        let (ticket,begun)=recovery.begin("first").unwrap();storage.publish(begun.clone()).unwrap();recovery.arm(&ticket).unwrap();
        let ended=recovery.end(&ticket,Err("replacement first".into())).unwrap();
        let membership=fs::read(storage.directory.join("session.json")).unwrap();
        assert!(recovery.end(&ticket,Ok(1)).is_err());assert_eq!(recovery.manifest(),&ended);
        let stale=SessionManifest {generation:begun.generation,..ended};
        assert!(storage.end(stale,"second",None).is_err());
        assert_eq!(storage.manifest,begun);assert_eq!(fs::read(storage.directory.join("session.json")).unwrap(),membership);
        assert_eq!(restore_error(&storage.directory.join("second")).unwrap().as_deref(),Some("second"));
    }
    #[test]
    fn cancelled_checkpoint_keeps_the_previous_artwork_and_history() {
        let root=TempDir::new();let cancel=AtomicBool::new(false);let storage=Storage::create(&root.path).unwrap();
        let mut session=UiSession::from_project(Renderer(None),layer_ui::new_drawing(32,24,&layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap(),None,[32,24],Platform::Windows).unwrap();
        session.dispatch(UiAction::SetLayerOpacity{id:None,opacity:0.4}).unwrap();
        let expected=session.engine().checkpoint();let first=session.capture_session().unwrap();pollster::block_on(storage.store(1,"drawing").unwrap().with_store(async |store|first.checkpoint(store,&cancel).await)).unwrap();
        session.dispatch(UiAction::SetLayerOpacity{id:None,opacity:0.8}).unwrap();let next=session.capture_session().unwrap();cancel.store(true,Ordering::Release);assert!(pollster::block_on(storage.store(1,"drawing").unwrap().with_store(async |store|next.checkpoint(store,&cancel).await)).is_err());cancel.store(false,Ordering::Release);
        let restored=pollster::block_on(storage.store(1,"drawing").unwrap().with_store(async |store|store.load(Default::default(),&cancel).await)).unwrap().unwrap();assert_eq!(restored.editor.checkpoint(),expected);assert!(restored.editor.can_undo());
    }
}
