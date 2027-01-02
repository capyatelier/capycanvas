use layer_core::{PortableId,ProjectLimits,package::{session::{EditorCapture,SessionMetadata},session_store::{CompactionActivity,CopyOffer,CopyPriority,DiscardMark,DrawingStore,HeadMark,Refusal,StoreOpener}},raster_storage::RetainedTiles};
use crate::recovery::Capture;
use layer_ui::{DestinationDoubt,DestinationFingerprint,DoubtReason,DoubtTarget,MAX_UNVERIFIED_FINGERPRINTS,SessionCapture,SessionDocumentState,SessionStamp};
#[cfg(not(target_arch="wasm32"))]
use futures_util::FutureExt;
use std::{collections::{BTreeMap,VecDeque},path::PathBuf,sync::{Arc,Mutex,atomic::AtomicBool},task::{Poll,Waker}};

#[cfg(not(target_arch="wasm32"))]
type StoreCompletion=Box<dyn FnOnce(Result<(),String>)+Send>;
#[cfg(target_arch="wasm32")]
type StoreCompletion=Box<dyn FnOnce(Result<(),String>)>;
#[cfg(not(target_arch="wasm32"))]
pub type StoreExecutor=Arc<dyn Fn(StoreWork)+Send+Sync>;
#[cfg(target_arch="wasm32")]
pub type StoreExecutor=Arc<dyn Fn(StoreWork)>;

pub enum StoreResult {PackageCopy {inventory:Arc<RetainedTiles>,copy:Option<layer_core::package::session_store::PackageCopy>,progress:bool},Checkpoint(PortableId),Imported(Result<PortableId,layer_core::package::session_store::ImportFailure>),Durable(usize),StorageReady(bool),Restored {session:Option<Box<layer_ui::SessionRestore>>,generation:Option<PortableId>,mark:Option<layer_core::package::session_store::HeadMark>},MarkedUnneeded,Superseded,Refused(Refusal)}
#[derive(Default)]
struct ReplyState {result:Option<Result<StoreResult,String>>,waker:Option<Waker>,completion:Option<StoreCompletion>}
#[derive(Clone,Default)]
pub struct StoreReply(Arc<(Mutex<ReplyState>,std::sync::Condvar)>);
impl StoreReply {
    fn finish(&self,result:Result<StoreResult,String>) {
        let mut state=self.0.0.lock().unwrap();state.result=Some(result);let wake=state.waker.take();let completion=state.completion.take();
        let status=state.result.as_ref().unwrap().as_ref().map(|_|()).map_err(Clone::clone);self.0.1.notify_all();drop(state);
        if let Some(wake)=wake {wake.wake();}
        if let Some(completion)=completion {completion(status);}
    }
    fn on_finished(&self,completion:StoreCompletion) {
        let mut state=self.0.0.lock().unwrap();
        if let Some(result)=&state.result {let result=result.as_ref().map(|_|()).map_err(Clone::clone);drop(state);completion(result);}
        else {state.completion=Some(completion);}
    }
    pub fn try_take(&self)->Option<Result<StoreResult,String>> {self.0.0.lock().unwrap().result.take()}
    #[cfg(not(target_arch="wasm32"))]
    pub fn wait_on_worker(self)->Result<StoreResult,String> {
        let mut state=self.0.0.lock().unwrap();
        loop {if let Some(result)=state.result.take() {return result;}state=self.0.1.wait(state).map_err(|_|"Storage completion failed")?;}
    }
}
impl std::future::Future for StoreReply {
    type Output=Result<StoreResult,String>;
    fn poll(self:std::pin::Pin<&mut Self>,context:&mut std::task::Context<'_>)->Poll<Self::Output> {
        let mut state=self.0.0.lock().unwrap();
        if let Some(result)=state.result.take() {Poll::Ready(result)}else {state.waker=Some(context.waker().clone());Poll::Pending}
    }
}
#[derive(Clone)]
pub struct KeepCapture {pub capture:Arc<SessionCapture>,pub file:layer_ui::DestinationFingerprint,pub at_ms:u64}
struct PutAway {id:u64,key:String,keep:KeepCapture}
pub enum CloseEnd<K=KeepCapture> {Keep(Box<K>),Discard {capture:Option<Box<SessionCapture>>,at_ms:u64},Unneeded,Release}
enum RestorePurpose {Continue,Reopen,Copy(CopyOffer)}
#[derive(Clone)]
struct Attempt {target:DoubtTarget,file:DestinationFingerprint}
impl Attempt {
    fn record(&self,state:&mut SessionDocumentState) {
        state.unpublished=true;
        if !state.is_own_or_first_target(&self.target) {return;}
        let mut written=match state.doubt.take() {Some(DestinationDoubt {reason:DoubtReason::Unverified {written},..})=>written,_=>Vec::new()};
        written.retain(|earlier|*earlier!=self.file);written.push(self.file.clone());
        written.drain(..written.len().saturating_sub(MAX_UNVERIFIED_FINGERPRINTS));
        state.doubt=Some(DestinationDoubt {target:self.target.clone(),reason:DoubtReason::Unverified {written}});
    }
}
pub struct SaveHold {stores:SessionStores,key:String}
impl SaveHold {
    pub(crate) async fn protect(self,target:DoubtTarget,file:DestinationFingerprint,newest:Capture)->Result<Option<SaveProof>,String> {
        let Capture {drawing,capture,stamp}=newest;
        if self.key!=drawing.key {return Err("A save is protected only by its own drawing".into());}
        let attempt=Attempt {target,file:file.clone()};
        match self.stores.request_key(&self.key,Work::Checkpoint {capture:Box::new(capture),stamp:Box::new(stamp),forced:false,attempt:Some(attempt)})?.await? {
            StoreResult::Checkpoint(_)=>Ok(Some(SaveProof {hold:self,file})),
            StoreResult::Superseded=>Ok(None),
            _=>Err("A save is protected only with the newest work".into()),
        }
    }
    fn update(&self,update:impl FnOnce(&mut Drawing)) {
        if let Some(drawing)=self.stores.0.state.lock().unwrap().drawings.get_mut(&self.key) {update(drawing);}
    }
}
impl Drop for SaveHold {fn drop(&mut self) {self.update(|drawing|drawing.saving=false);}}
pub struct SaveProof {hold:SaveHold,file:DestinationFingerprint}
impl SaveProof {
    pub fn file(&self)->&DestinationFingerprint {&self.file}
    pub fn permit(&self)->crate::gallery::WritePermit {crate::gallery::WritePermit::for_file(self.file.clone())}
    pub fn answer(self) {self.hold.update(|drawing|(drawing.observed,drawing.answered)=(None,true));}
}
enum Work {Package {inventory:Arc<RetainedTiles>,copy:Option<layer_core::package::session_store::PackageCopy>,priority:CopyPriority},Checkpoint {capture:Box<SessionCapture>,stamp:Box<SessionStamp>,forced:bool,attempt:Option<Attempt>},Pressure(Vec<RetainedTiles>),Import {expected:Option<PortableId>,metadata:Arc<[u8]>,resources:BTreeMap<PortableId,layer_core::package::ImmutableBacking>},ImportTiles {tiles:RetainedTiles,_reservation:Option<layer_core::MemoryReservation>},Compact,SampleStorage,Restore {limits:ProjectLimits,purpose:RestorePurpose},Close(CloseEnd)}
struct Request {work:Work,replies:Vec<StoreReply>}
impl Request {
    fn finish(self,result:Result<StoreResult,String>) {
        let Self {work,replies}=self;drop(work);
        let mut result=Some(result);let count=replies.len();
        for (index,reply) in replies.into_iter().enumerate() {
            let value=if index+1==count {result.take().unwrap()}else {match result.as_ref().unwrap() {
                Ok(StoreResult::Imported(result))=>Ok(StoreResult::Imported(result.clone())),Ok(StoreResult::Checkpoint(id))=>Ok(StoreResult::Checkpoint(*id)),Ok(StoreResult::Durable(bytes))=>Ok(StoreResult::Durable(*bytes)),
                Ok(StoreResult::StorageReady(ready))=>Ok(StoreResult::StorageReady(*ready)),Ok(StoreResult::MarkedUnneeded)=>Ok(StoreResult::MarkedUnneeded),Ok(StoreResult::Superseded)=>Ok(StoreResult::Superseded),Err(error)=>Err(error.clone()),
                Ok(StoreResult::Restored {..}|StoreResult::Refused(_)|StoreResult::PackageCopy {..})=>unreachable!(),
            }};reply.finish(value);
        }
    }
}
#[derive(Default)]
struct Pending {checkpoint:Option<Request>,pressure:Option<Request>,restores:VecDeque<Request>,mark:Option<Request>,compaction:Option<Request>}
impl Pending {
    fn take(&mut self)->Option<Request> {self.restores.pop_front().or_else(||self.pressure.take()).or_else(||self.checkpoint.take()).or_else(||self.mark.take()).or_else(||self.compaction.take())}
    fn push(&mut self,mut request:Request)->Vec<Request> {
        match &mut request.work {
            Work::Checkpoint {forced,attempt,..}=>{
                if let Some(previous)=self.checkpoint.take() {
                    if let Work::Checkpoint {forced:old,attempt:earlier,..}=previous.work {*forced|=old;*attempt=attempt.take().or(earlier);}
                    request.replies.extend(previous.replies);
                }
                self.checkpoint=Some(request);
            },
            Work::Pressure(tiles)=>{
                if let Some(previous)=self.pressure.take() {
                    if let Work::Pressure(old)=previous.work {tiles.extend(old);}
                    request.replies.extend(previous.replies);
                }
                self.pressure=Some(request);
            },
            Work::ImportTiles {..}|Work::SampleStorage|Work::Restore {..}|Work::Import {..}=>self.restores.push_back(request),
            Work::Package {..}|Work::Compact=>{if let Some(previous)=self.compaction.replace(request) {return vec![previous];}},
            Work::Close(..)=>{
                self.mark=Some(request);
                return [self.checkpoint.take(),self.pressure.take(),self.compaction.take()].into_iter().flatten().collect();
            },
        }Vec::new()
    }
}
use layer_core::package::storage_budget::StorageRefusal;
type PendingPackage=(Arc<RetainedTiles>,Result<Option<layer_core::package::session_store::PackageCopy>,String>);
struct Drawing {
    memory:Option<layer_core::DocumentMemory>,package:Option<PendingPackage>,package_replies:Vec<StoreReply>,binding:DrawingStore,owned:bool,observed:Option<SessionStamp>,committed:Option<SessionStamp>,committed_at:Option<u64>,due:Option<u64>,deferred_since:Option<u64>,
    storage_error:Option<StorageRefusal>,next_storage_sample:u64,next_compaction:u64,sequence:u64,running:bool,inflight:Option<SessionStamp>,closing:bool,pending:Pending,attempts:Vec<Attempt>,saving:bool,answered:bool,
}
struct RemovedDrawing {
    _ended:Option<layer_core::package::session_store::EndedWriter>,
    _drawing:Drawing,
}
struct State {drawings:BTreeMap<String,Drawing>,aliases:BTreeMap<u64,String>,put_aways:Vec<PutAway>,next_compaction:u64}
impl State {
    fn forget(&mut self,key:&str)->Option<RemovedDrawing> {
        if !self.aliases.values().any(|current|current==key) && self.drawings.get(key).is_some_and(|drawing|!drawing.running && !drawing.closing) {
            let drawing=self.drawings.remove(key)?;
            let ended=drawing.owned.then(||drawing.binding.end());
            return Some(RemovedDrawing {_ended:ended,_drawing:drawing});
        }
        None
    }
    fn is_closing(&self,key:&str)->bool {self.drawings.get(key).is_some_and(|drawing|drawing.closing)}
    fn alias_closing(&self,id:u64)->bool {self.aliases.get(&id).is_some_and(|key|self.is_closing(key))}
    fn transfer_alias(&mut self,from:u64,to:u64)->Result<String,String> {
        if self.alias_closing(from) || self.alias_closing(to) {return Err(CLOSING_KEY.into());}
        if self.aliases.contains_key(&to) {return Err("Drawing storage identity is already in use".into());}
        let key=self.aliases.remove(&from).ok_or("Drawing storage binding is missing")?;
        self.aliases.insert(to,key.clone());Ok(key)
    }
}
impl Drop for State {
    fn drop(&mut self) {
        for (_,drawing) in std::mem::take(&mut self.drawings) {
            let ended=drawing.owned.then(||drawing.binding.end());
            drop(RemovedDrawing {_ended:ended,_drawing:drawing});
        }
    }
}
enum BindingTarget {Existing,ByKey,Supplied {binding:DrawingStore,insert:bool}}
struct Inner {
    assets:layer_ui::AssetStore,resolver:std::sync::OnceLock<layer_ui::AssetResolver>,root:PathBuf,opener:Arc<LeasedOpener>,clock:fn()->u64,activity:CompactionActivity,state:Mutex<State>,execute:StoreExecutor,wake:Mutex<Arc<dyn Fn()+Send+Sync>>,pressure:Mutex<Option<(layer_ui::StoragePressure,u64)>>,trims:Mutex<TrimRequests>,
}
const LEASED_KEY:&str="A window's drawings get their stores from the window";
const CLOSING_KEY:&str=layer_core::package::session_store::CLOSING_DRAWING;
const SAVING_KEY:&str="This drawing is being saved";
struct LeasedOpener {opener:Arc<dyn StoreOpener>,lease:std::sync::OnceLock<Arc<dyn Send+Sync>>}
impl StoreOpener for LeasedOpener {
    fn storage_facts<'a>(&'a self,path:&'a std::path::Path)->layer_core::package::store_io::FileFuture<'a,layer_core::package::storage_budget::StorageFacts> {self.opener.storage_facts(path)}
    fn open<'a>(&'a self,path:&'a std::path::Path,retirement:bool)->layer_core::package::store_io::FileFuture<'a,Option<layer_core::package::session_store::SessionStore>> {self.opener.open(path,retirement)}
}
#[derive(Clone)]
pub struct SessionStores(Arc<Inner>);
impl SessionStores {
    #[cfg(not(target_arch="wasm32"))]
    pub fn native(root:PathBuf,wake:Arc<dyn Fn()+Send+Sync>)->Self {Self::new(root,Arc::new(native_worker),wake)}
    #[cfg(not(target_arch="wasm32"))]
    pub fn new(root:PathBuf,execute:StoreExecutor,wake:Arc<dyn Fn()+Send+Sync>)->Self {
        Self::with_opener(root,Arc::new(layer_core::package::session_store::NativeStoreOpener),execute,wake,native_now_ms,CompactionActivity::default())
    }
    pub fn with_opener(root:PathBuf,opener:Arc<dyn StoreOpener>,execute:StoreExecutor,wake:Arc<dyn Fn()+Send+Sync>,clock:fn()->u64,activity:CompactionActivity)->Self {
        #[cfg_attr(target_arch="wasm32",expect(clippy::arc_with_non_send_sync,reason="Shared single-threaded Wasm ownership preserves the native Arc contract"))]
        let stores=Self(Arc::new(Inner {assets:Default::default(),resolver:Default::default(),root,opener:Arc::new(LeasedOpener {opener,lease:Default::default()}),clock,activity,state:Mutex::new(State {drawings:BTreeMap::new(),aliases:BTreeMap::new(),put_aways:Vec::new(),next_compaction:0}),execute,wake:Mutex::new(wake),pressure:Mutex::new(None),trims:Mutex::new(TrimRequests::default())}));
        stores.0.resolver.set(stores.create_asset_resolver()).unwrap_or_else(|_|unreachable!());
        stores.0.assets.attach(stores.asset_resolver()).expect("new store registration");stores
    }
    fn leased(&self)->bool {self.0.opener.lease.get().is_some()}
    pub fn holding(self,lease:Arc<dyn Send+Sync>)->Result<Self,String> {
        self.0.opener.lease.set(lease).map_err(|_|"Drawing storage already holds a window lease")?;Ok(self)
    }
    pub fn set_wake(&self,wake:Arc<dyn Fn()+Send+Sync>) {*self.0.wake.lock().unwrap()=wake;}
    fn wake(&self) {let wake=self.0.wake.lock().unwrap().clone();wake();}
    pub fn bind(&self,id:u64,key:Option<&str>)->Result<DrawingStore,String> {
        let mut state=self.0.state.lock().unwrap();
        if let Some(current)=state.aliases.get(&id) {
            if key.is_some_and(|key|key!=current) {return Err("Drawing storage identity changed".into());}
            return Ok(state.drawings[current].binding.clone());
        }
        if key.is_some_and(|key|state.is_closing(key)) {return Err(CLOSING_KEY.into());}
        if key.is_some() && self.leased() {return Err(LEASED_KEY.into());}
        let binding=DrawingStore::with_opener(&self.0.root,key,self.0.opener.clone())?;
        let key=binding.key().to_owned();
        if state.is_closing(&key) {return Err(CLOSING_KEY.into());}
        if state.drawings.len()>=layer_ui::session_recovery::MAX_SESSION_DRAWINGS && !state.drawings.contains_key(&key) {return Err("Too many session drawings".into());}
        let drawing=state.drawings.entry(key.clone()).or_insert_with(||Drawing::new(binding));
        drawing.owned=true;
        let binding=drawing.binding.clone();
        state.aliases.insert(id,key);Ok(binding)
    }
    pub fn attach_session<R:layer_render::CanvasRenderer>(&self,id:u64,session:&layer_ui::UiSession<R>,pressure:layer_ui::StoragePressure)->Result<bool,String> {
        if session.engine().document().memory().storage().is_some_and(|binding|binding.path().parent()!=Some(self.0.root.as_path())) {return Ok(false);}
        self.install_storage(id,session)?;
        self.watch_pressure(pressure);Ok(true)
    }
    #[cfg(not(target_arch="wasm32"))]
    pub fn attach_window<P:crate::window::Parked>(&self,window:&crate::window::DocumentWindow<P>,host:&crate::NativeHost)->Result<bool,String> {
        if !self.attach_session(window.documents.selected(),&host.session,window.documents.pressure_source())? {return Ok(false);}
        for &id in window.documents.order() {
            if id==window.documents.selected() {continue;}
            let session=window.session(host,id)?;
            if session.engine().document().memory().storage().is_none_or(|binding|binding.path().parent()==Some(self.0.root.as_path())) {self.install_storage(id,session)?;}
        }
        Ok(true)
    }
    pub fn install_storage<R:layer_render::CanvasRenderer>(&self,id:u64,session:&layer_ui::UiSession<R>)->Result<DrawingStore,String> {
        let binding=match session.engine().document().memory().storage().or_else(||session.asset_writer().binding()) {Some(binding)=>binding,None=>self.bind(id,None)?};
        let binding=session.install_asset_store(self.asset_resolver(),binding)?;
        self.adopt_binding(id,binding.clone())?;
        self.0.state.lock().unwrap().drawings.get_mut(binding.key()).unwrap().memory=Some(session.engine().document().memory().clone());
        Ok(binding)
    }
    pub fn asset_writer(&self,id:u64)->Result<layer_ui::AssetWriter,String> {self.0.assets.writer().for_binding(self.bind(id,None)?)}
    fn asset_resolver(&self)->layer_ui::AssetResolver {self.0.resolver.get().unwrap().clone()}
    #[cfg_attr(target_arch="wasm32",expect(clippy::arc_with_non_send_sync,reason="Shared single-threaded Wasm ownership preserves the native Arc contract"))]
    fn create_asset_resolver(&self)->layer_ui::AssetResolver {
        let weak=Arc::downgrade(&self.0);
        layer_ui::AssetResolver::new(self.0.root.clone(),Arc::new(move |binding| {
            let stores=SessionStores(weak.upgrade().ok_or("Drawing storage owner closed")?);
            let binding=match binding {Some(binding)=>binding,None=>DrawingStore::with_opener(&stores.0.root,None,stores.0.opener.clone())?};
            if binding.path().parent()!=Some(stores.0.root.as_path()) {return Err("Drawing store belongs to another session root".into());}
            let weak=Arc::downgrade(&stores.0);let target=binding.clone();
            Ok(layer_ui::AssetBinding {store:binding,write:Arc::new(move |tiles,memory| {
                let stores=SessionStores(weak.upgrade().ok_or("Drawing storage owner closed")?);
                let reply=stores.request_binding(target.key(),BindingTarget::Supplied {binding:target.clone(),insert:true},Work::ImportTiles {tiles,_reservation:memory})?;
                Ok(Box::pin(async move {reply.await?;Ok(())}))
            })})
        }))
    }
    pub fn remap(&self,mapping:&[(u64,u64)]) {
        let mut state=self.0.state.lock().unwrap();
        let allowed=mapping.iter().filter(|&&(old,new)|!state.alias_closing(old) && !state.alias_closing(new)).copied().collect::<Vec<_>>();
        let mapped=allowed.iter().filter_map(|&(old,new)|state.aliases.remove(&old).map(|key|(new,key))).collect::<Vec<_>>();
        state.aliases.extend(mapped);
    }
    pub fn release_binding(&self,id:u64) {
        let removed={
            let mut state=self.0.state.lock().unwrap();
            if state.alias_closing(id) {return;}
            state.aliases.remove(&id).and_then(|key|state.forget(&key))
        };
        drop(removed);
    }
    pub fn release_key(&self,key:&str) {
        let removed={
            let mut state=self.0.state.lock().unwrap();
            state.aliases.retain(|_,current|current!=key);
            if let Some(drawing)=state.drawings.get_mut(key) {drawing.closing=false;}
            state.forget(key)
        };
        drop(removed);
    }
    pub fn transfer_binding(&self,from:u64,to:u64)->Result<(),String> {
        self.0.state.lock().unwrap().transfer_alias(from,to).map(|_|())
    }
    pub fn put_away(&self,from:u64,to:u64,keep:KeepCapture)->Result<String,String> {
        let mut state=self.0.state.lock().unwrap();
        let key=state.transfer_alias(from,to)?;
        state.put_aways.push(PutAway {id:to,key:key.clone(),keep});Ok(key)
    }
    pub(crate) fn put_aways(&self,min_id:u64)->Vec<(u64,String,KeepCapture)> {
        self.0.state.lock().unwrap().put_aways.iter().filter(|p|p.id>=min_id).map(|p|(p.id,p.key.clone(),p.keep.clone())).collect()
    }
    pub(crate) fn has_key(&self,key:&str)->bool {
        self.0.state.lock().unwrap().drawings.contains_key(key)
    }
    pub(crate) fn finish_put_away(&self,id:u64) {
        let (removed,put_aways)={
            let mut state=self.0.state.lock().unwrap();
            let mut put_aways=Vec::new();
            while let Some(index)=state.put_aways.iter().position(|p|p.id==id) {
                put_aways.push(state.put_aways.remove(index));
            }
            let removed=(!state.alias_closing(id)).then(||state.aliases.remove(&id).and_then(|bound|state.forget(&bound))).flatten();
            (removed,put_aways)
        };
        drop(removed);
        drop(put_aways);
    }
    pub fn adopt(&self,id:u64,key:&str)->Result<DrawingStore,String> {
        if self.leased() {return Err(LEASED_KEY.into());}
        self.adopt_listed(id,key)
    }
    pub(crate) fn adopt_listed(&self,id:u64,key:&str)->Result<DrawingStore,String> {
        layer_core::package::session_store::check_store_key(key)?;
        self.adopt_entry(id,key.to_owned(),None)
    }
    fn adopt_entry(&self,id:u64,key:String,supplied:Option<DrawingStore>)->Result<DrawingStore,String> {
        let (binding,removed)={
            let mut state=self.0.state.lock().unwrap();
            if state.is_closing(&key) || state.alias_closing(id) {return Err(CLOSING_KEY.into());}
            if let Some(binding)=&supplied {
                match state.drawings.get(&key) {
                    Some(existing) if !existing.binding.same_store(binding)=>return Err(CLOSING_KEY.into()),
                    None if binding.is_ended()=>return Err(CLOSING_KEY.into()),
                    _=>{}
                }
            }
            if state.drawings.len()>=layer_ui::session_recovery::MAX_SESSION_DRAWINGS && !state.drawings.contains_key(&key) {return Err("Too many session drawings".into());}
            let drawing=match state.drawings.entry(key.clone()) {
                std::collections::btree_map::Entry::Occupied(entry)=>entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry)=>{
                    let binding=match supplied {Some(binding)=>binding,None=>DrawingStore::with_opener(&self.0.root,Some(&key),self.0.opener.clone())?};
                    entry.insert(Drawing::new(binding))
                }
            };
            drawing.owned=true;
            let binding=drawing.binding.clone();
            state.aliases.retain(|&current,current_key|current==id || current_key!=&key);
            let removed=state.aliases.insert(id,key).and_then(|previous|state.forget(&previous));
            (binding,removed)
        };
        drop(removed);
        Ok(binding)
    }
    pub fn observe(&self,id:u64,stamp:SessionStamp,now_ms:u64,immediate:bool)->Result<bool,String> {
        self.bind(id,None)?;
        let mut state=self.0.state.lock().unwrap();let key=state.aliases[&id].clone();let drawing=state.drawings.get_mut(&key).unwrap();
        if drawing.closing {return Ok(false);}
        drawing.observed=Some(stamp);
        if drawing.storage_error.is_some() {
            let sample=!drawing.running && now_ms>=drawing.next_storage_sample;
            if sample {drawing.next_storage_sample=now_ms.saturating_add(Self::checkpoint_interval_ms());}
            drop(state);if sample {self.request_key(&key,Work::SampleStorage)?;}return Ok(false);
        }
        if drawing.observed.as_ref().zip(drawing.committed.as_ref()).is_some_and(|(a,b)|!a.wet && same_checkpoint(a,b)) {
            drawing.due=None;
            drop(state);self.maintain()?;return Ok(false);
        }
        if immediate {drawing.due=Some(now_ms);}
        let deadline=drawing.committed_at.unwrap_or(now_ms).saturating_add(Self::checkpoint_interval_ms());
        let due=*drawing.due.get_or_insert(deadline);
        let ready=!drawing.running && now_ms>=due;
        drop(state);self.copy_package(&key);Ok(ready)
    }
    fn copy_package(&self,key:&str)->bool {
        let mut state=self.0.state.lock().unwrap();let Some(drawing)=state.drawings.get_mut(key) else {return false;};
        if drawing.running || drawing.closing || drawing.storage_error.is_some() {return false;}
        let priority=if !drawing.package_replies.is_empty() {CopyPriority::Required}
            else if drawing.deferred_since.is_some_and(|since|(self.0.clock)().saturating_sub(since)>=5*Self::checkpoint_interval_ms()) {CopyPriority::Checkpoint}else {CopyPriority::Idle};
        if priority!=CopyPriority::Required && !self.0.activity.ready(priority==CopyPriority::Checkpoint) {return false;}
        let Some(inventory)=drawing.memory.as_ref().and_then(|memory|memory.package_inventory(priority==CopyPriority::Required)) else {return false;};
        let copy=match drawing.package.take() {
            Some((current,copy)) if Arc::ptr_eq(&current,&inventory)=>match copy {
                Ok(Some(copy))=>Some(copy),finished=>{drawing.package=Some((current,finished));return false;},
            },_=>None,
        };
        let task=self.start(drawing,Request {work:Work::Package {inventory,copy,priority},replies:Vec::new()});
        drop(state);(self.0.execute)(task);true
    }
    pub fn maintain(&self)->Result<(),String> {
        let keys=self.0.state.lock().unwrap().drawings.keys().cloned().collect::<Vec<_>>();
        for key in keys {if self.copy_package(&key) {return Ok(());}}
        if !self.0.activity.idle() {return Ok(());}
        let now=(self.0.clock)();let mut state=self.0.state.lock().unwrap();
        if now<state.next_compaction {return Ok(());}
        let key=state.drawings.iter().filter(|(_,drawing)|!drawing.running && !drawing.closing && drawing.storage_error.is_none()
            && drawing.observed.as_ref().is_some_and(|stamp|drawing.current(stamp)))
            .min_by_key(|(_,drawing)|drawing.next_compaction).map(|(key,_)|key.clone());
        let Some(key)=key else {return Ok(());};
        state.next_compaction=now.saturating_add(Self::checkpoint_interval_ms());
        state.drawings.get_mut(&key).unwrap().next_compaction=state.next_compaction;
        drop(state);self.request_key(&key,Work::Compact)?;Ok(())
    }
    pub fn finish_package(&self,id:u64)->Result<StoreReply,String> {
        let binding=self.bind(id,None)?;let reply=StoreReply::default();
        let mut state=self.0.state.lock().unwrap();let drawing=state.drawings.get_mut(binding.key()).unwrap();
        if drawing.closing {return Err(CLOSING_KEY.into());}
        if let Some((_,Err(error)))=&drawing.package {return Err(error.clone());}
        if drawing.storage_error.is_some() {return Err(layer_core::package::storage_budget::STORAGE_UNAVAILABLE.into());}
        let memory=drawing.memory.as_ref().ok_or("Drawing storage is not attached")?;
        if let Some(error)=memory.package_failure() {return Err(error);}
        if !memory.package_pending() {drop(state);reply.finish(Ok(StoreResult::Durable(0)));return Ok(reply);}
        drawing.package_replies.push(reply.clone());drop(state);self.copy_package(binding.key());Ok(reply)
    }
    pub const fn checkpoint_interval_ms()->u64 {layer_ui::session_recovery::CHECKPOINT_INTERVAL_MS}
    pub fn checkpoint_due(&self,id:u64,stamp:SessionStamp,force:bool)->Result<bool,String> {
        self.bind(id,None)?;
        let (current,first,saved)={let state=self.0.state.lock().unwrap();let drawing=&state.drawings[&state.aliases[&id]];(drawing.current(&stamp),drawing.committed.is_none(),drawing.save_unrecorded(&stamp))};
        if current && !stamp.wet {self.observe(id,stamp,(self.0.clock)(),false)?;return Ok(false);}
        if !force {
            let mut state=self.0.state.lock().unwrap();let key=state.aliases[&id].clone();let drawing=state.drawings.get_mut(&key).unwrap();
            if drawing.memory.as_ref().is_some_and(layer_core::DocumentMemory::package_pending) {
                drawing.deferred_since.get_or_insert((self.0.clock)());drop(state);self.copy_package(&key);return Ok(false);
            }
        }
        let urgent=force || first || saved;
        let ready=self.observe(id,stamp,(self.0.clock)(),urgent)?;
        let state=self.0.state.lock().unwrap();let drawing=&state.drawings[&state.aliases[&id]];
        if force && drawing.storage_error.is_some() {return Err(layer_core::package::storage_budget::STORAGE_UNAVAILABLE.into());}
        Ok(drawing.storage_error.is_none() && (urgent || ready))
    }
    pub fn is_current(&self,id:u64,stamp:&SessionStamp)->bool {
        let state=self.0.state.lock().unwrap();state.aliases.get(&id).and_then(|key|state.drawings.get(key)).is_some_and(|drawing|drawing.current(stamp))
    }
    pub fn is_key_current(&self,key:&str,stamp:&SessionStamp)->bool {
        self.0.state.lock().unwrap().drawings.get(key).is_some_and(|drawing|drawing.current(stamp))
    }
    pub fn save_unrecorded(&self,id:u64,stamp:&SessionStamp)->bool {
        let state=self.0.state.lock().unwrap();state.aliases.get(&id).and_then(|key|state.drawings.get(key)).is_some_and(|drawing|drawing.save_unrecorded(stamp))
    }
    pub fn checkpoint(&self,id:u64,capture:SessionCapture,stamp:SessionStamp,forced:bool)->Result<StoreReply,String> {
        self.request(id,Work::Checkpoint {capture:Box::new(capture),stamp:Box::new(stamp),forced,attempt:None})
    }
    pub fn checkpoint_bound(&self,binding:&DrawingStore,capture:SessionCapture,stamp:SessionStamp,forced:bool)->Result<StoreReply,String> {
        self.request_binding(binding.key(),BindingTarget::Supplied {binding:binding.clone(),insert:false},Work::Checkpoint {capture:Box::new(capture),stamp:Box::new(stamp),forced,attempt:None})
    }
    pub fn pressure_bound(&self,binding:&DrawingStore,tiles:RetainedTiles)->Result<StoreReply,String> {
        self.request_binding(binding.key(),BindingTarget::Supplied {binding:binding.clone(),insert:false},Work::Pressure(vec![tiles]))
    }
    pub fn restore_bound(&self,binding:&DrawingStore,limits:ProjectLimits)->Result<StoreReply,String> {
        self.request_binding(binding.key(),BindingTarget::Supplied {binding:binding.clone(),insert:false},Work::Restore {limits,purpose:RestorePurpose::Continue})
    }
    pub fn adopt_binding(&self,id:u64,binding:DrawingStore)->Result<(),String> {
        if binding.path().parent()!=Some(self.0.root.as_path()) {return Err("Drawing store belongs to another session root".into());}
        if self.leased() && !std::ptr::addr_eq(Arc::as_ptr(binding.opener()),Arc::as_ptr(&self.0.opener)) {return Err("Drawing store was opened outside this window's session".into());}
        let key=binding.key().to_owned();
        self.adopt_entry(id,key,Some(binding)).map(|_|())
    }
    pub fn import(&self,id:u64,capture:SessionCapture,stamp:SessionStamp)->Result<StoreReply,String> {self.checkpoint(id,capture,stamp,true)}
    pub fn pressure(&self,id:u64,tiles:RetainedTiles)->Result<StoreReply,String> {self.request(id,Work::Pressure(vec![tiles]))}
    pub fn restore(&self,id:u64,limits:ProjectLimits)->Result<StoreReply,String> {self.request(id,Work::Restore {limits,purpose:RestorePurpose::Continue})}
    pub fn reopen(&self,id:u64,limits:ProjectLimits)->Result<StoreReply,String> {self.request(id,Work::Restore {limits,purpose:RestorePurpose::Reopen})}
    pub fn copy(&self,id:u64,limits:ProjectLimits,agreed:CopyOffer)->Result<StoreReply,String> {self.request(id,Work::Restore {limits,purpose:RestorePurpose::Copy(agreed)})}
    pub fn freeze_save(&self,id:u64)->Result<SaveHold,String> {
        self.bind(id,None)?;
        let mut state=self.0.state.lock().unwrap();let key=state.aliases[&id].clone();let drawing=state.drawings.get_mut(&key).unwrap();
        if drawing.closing {return Err(CLOSING_KEY.into());}
        if std::mem::replace(&mut drawing.saving,true) {return Err(SAVING_KEY.into());}
        Ok(SaveHold {stores:self.clone(),key})
    }
    pub fn close_copy(&self,key:&str,end:CloseEnd)->Result<StoreReply,String> {self.request_copy(key,Work::Close(end))}
    pub(crate) fn keep_open(&self,key:&str) {
        let removed={let mut state=self.0.state.lock().unwrap();if let Some(drawing)=state.drawings.get_mut(key) {drawing.closing=false;}state.forget(key)};
        drop(removed);
    }
    pub(crate) async fn write_new(&self,key:&str,capture:&EditorCapture,metadata:SessionMetadata)->Result<(),String> {
        DrawingStore::with_opener(&self.0.root,Some(key),self.0.opener.clone())?.with_store(async |store|store.checkpoint_whole(capture,metadata,&AtomicBool::new(false)).await.map(|_|())).await
    }
    fn request_copy(&self,key:&str,work:Work)->Result<StoreReply,String> {
        layer_core::package::session_store::check_store_key(key)?;
        self.request_binding(key,BindingTarget::ByKey,work)
    }
    pub fn import_legacy(&self,key:&str,expected:Option<PortableId>,metadata:Arc<[u8]>,resources:BTreeMap<PortableId,layer_core::package::ImmutableBacking>)->Result<StoreReply,String> {
        self.request_copy(key,Work::Import {expected,metadata,resources})
    }
    pub fn bindings(&self)->Vec<(u64,DrawingStore)> {
        {let state=self.0.state.lock().unwrap();state.aliases.iter().map(|(&id,key)|(id,state.drawings[key].binding.clone())).collect()}
    }
    fn request(&self,id:u64,work:Work)->Result<StoreReply,String> {
        let binding=self.bind(id,None)?;
        self.request_binding(binding.key(),BindingTarget::Supplied {binding:binding.clone(),insert:false},work)
    }
    fn request_key(&self,key:&str,work:Work)->Result<StoreReply,String> {
        self.request_binding(key,BindingTarget::Existing,work)
    }
    fn request_binding(&self,key:&str,target:BindingTarget,work:Work)->Result<StoreReply,String> {
        if !matches!(work,Work::Package {..}|Work::Compact|Work::SampleStorage|Work::Checkpoint {forced:false,..}) {self.0.activity.touch();}
        let reply=StoreReply::default();let request=Request {work,replies:vec![reply.clone()]};
        let mut state=self.0.state.lock().unwrap();
        match target {
            BindingTarget::Existing=>{}
            BindingTarget::ByKey=>{
                if !state.drawings.contains_key(key) {
                    if state.drawings.len()>=layer_ui::session_recovery::MAX_SESSION_DRAWINGS {return Err("Too many session drawings".into());}
                    let binding=DrawingStore::with_opener(&self.0.root,Some(key),self.0.opener.clone())?;
                    state.drawings.insert(key.to_owned(),Drawing::new(binding));
                }
            }
            BindingTarget::Supplied {binding,insert}=>{
                match state.drawings.get(key) {
                    Some(existing) if !existing.binding.same_store(&binding)=>return Err(CLOSING_KEY.into()),
                    Some(_)=>{}
                    None if binding.is_ended()=>return Err(CLOSING_KEY.into()),
                    None if insert=>{
                        if state.drawings.len()>=layer_ui::session_recovery::MAX_SESSION_DRAWINGS {return Err("Too many session drawings".into());}
                        state.drawings.insert(key.to_owned(),Drawing::new(binding));
                    }
                    None=>return Err("Drawing store is not registered".into()),
                }
            }
        }
        let drawing=state.drawings.get_mut(key).ok_or("Drawing store is not registered")?;
        if drawing.saving && matches!(request.work,Work::Close(..)) {return Err(SAVING_KEY.into());}
        if drawing.closing {
            return match request.work {
                Work::Checkpoint {..}|Work::Pressure(_)|Work::Package {..}|Work::Compact|Work::SampleStorage=>{
                    drop(state);request.finish(Ok(StoreResult::Superseded));Ok(reply)
                }
                Work::ImportTiles {..}|Work::Import {..}|Work::Restore {..}|Work::Close(..)=>Err(CLOSING_KEY.into()),
            };
        }
        if matches!(request.work,Work::Close(..)) {drawing.closing=true;}
        if drawing.running {
            let superseded=drawing.pending.push(request);drop(state);
            for request in superseded {request.finish(Ok(StoreResult::Superseded));}
        }else {let task=self.start(drawing,request);drop(state);(self.0.execute)(task);}
        Ok(reply)
    }
    fn start(&self,drawing:&mut Drawing,request:Request)->StoreWork {
        drawing.sequence=drawing.sequence.wrapping_add(1);drawing.running=true;
        drawing.inflight=match &request.work {Work::Checkpoint {stamp,..}=>Some(stamp.as_ref().clone()),_=>None};
        StoreWork(Some(StoreTask::Drawing(Box::new(DrawingWork {stores:self.clone(),key:drawing.binding.key().to_owned(),sequence:drawing.sequence,binding:drawing.binding.clone(),request:Some(request)}))))
    }
    pub fn watch_pressure(&self,source:layer_ui::StoragePressure) {
        let mut watched=self.0.pressure.lock().unwrap();
        if watched.as_ref().is_some_and(|(current,generation)|current.same_source(&source) && current.is_current(*generation)) {return;}
        let weak=Arc::downgrade(&self.0);
        #[cfg_attr(target_arch="wasm32",expect(clippy::arc_with_non_send_sync,reason="Shared single-threaded Wasm ownership preserves the native Arc contract"))]
        let generation=source.subscribe(Arc::new(move || {
            if let Some(inner)=weak.upgrade() {
                let stores=SessionStores(inner);let watched=stores.0.pressure.lock().unwrap().clone();
                if let Some((source,generation))=watched && let Some((candidates,budget))=source.request(generation) {
                    stores.trim(candidates,budget).on_finished(Box::new(move |result|source.completed(generation,result)));
                }
            }
        }));
        *watched=Some((source.clone(),generation));drop(watched);
        if let Some((candidates,budget))=source.request(generation) {self.trim(candidates,budget).on_finished(Box::new(move |result|source.completed(generation,result)));}
    }
    fn trim(&self,candidates:Vec<(u64,u64,RetainedTiles)>,budget:usize)->StoreReply {
        let reply=StoreReply::default();let batch=TrimBatch {candidates,budget,replies:vec![reply.clone()]};
        let mut trims=self.0.trims.lock().unwrap();
        if trims.active {
            let mut batch=batch;if let Some(previous)=trims.pending.take() {batch.replies.extend(previous.replies);}
            trims.pending=Some(batch);
        }else {trims.active=true;drop(trims);self.start_trim(batch);}
        reply
    }
    fn start_trim(&self,batch:TrimBatch) {
        let reply=StoreReply::default();let stores=self.clone();
        reply.on_finished(Box::new(move |result| {
            let mut trims=stores.0.trims.lock().unwrap();let next=trims.pending.take();trims.active=next.is_some();drop(trims);
            for reply in batch.replies {reply.finish(result.clone().map(|_|StoreResult::Durable(0)));}
            if let Some(next)=next {stores.start_trim(next);}stores.wake();
        }));
        let trim=PressureTrim {stores:self.clone(),candidates:batch.candidates,budget:batch.budget,next:0,reply};
        (self.0.execute)(StoreWork(Some(StoreTask::Trim(trim))));
    }

}
#[cfg(not(target_arch="wasm32"))]
fn native_now_ms()->u64 {
        static START:std::sync::OnceLock<std::time::Instant>=std::sync::OnceLock::new();
        START.get_or_init(std::time::Instant::now).elapsed().as_millis().min(u64::MAX as u128) as u64
    }

#[cfg(not(target_arch="wasm32"))]
static NATIVE_WORK:(Mutex<usize>,std::sync::Condvar)=(Mutex::new(0),std::sync::Condvar::new());
#[cfg(not(target_arch="wasm32"))]
struct NativeWorkDone;
#[cfg(not(target_arch="wasm32"))]
impl Drop for NativeWorkDone {
    fn drop(&mut self) {
        let mut pending=NATIVE_WORK.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        *pending-=1;if *pending==0 {NATIVE_WORK.1.notify_all();}
    }
}
#[cfg(not(target_arch="wasm32"))]
fn native_worker(work:StoreWork) {
    static WORKER:std::sync::OnceLock<Result<std::sync::mpsc::Sender<(StoreWork,NativeWorkDone)>,String>>=std::sync::OnceLock::new();
    let worker=WORKER.get_or_init(|| {
        let (send,receive)=std::sync::mpsc::channel::<(StoreWork,NativeWorkDone)>();let receive=Arc::new(Mutex::new(receive));
        for index in 0..2 {
            let receive=receive.clone();
            std::thread::Builder::new().name(format!("session-store-{index}")).stack_size(8*1024*1024).spawn(move ||loop {
                let work=receive.lock().unwrap().recv();
                let Ok((work,_done))=work else {break;};let _=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||work.run()));
            }).map_err(|error|error.to_string())?;
        }Ok(send)
    });
    if let Ok(worker)=worker {
        *NATIVE_WORK.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)+=1;
        let _=worker.send((work,NativeWorkDone));
    }
}
#[cfg(not(target_arch="wasm32"))]
pub fn drain_native_work() {
    let mut pending=NATIVE_WORK.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    while *pending>0 {pending=NATIVE_WORK.1.wait(pending).unwrap_or_else(std::sync::PoisonError::into_inner);}
}
fn same_checkpoint(a:&SessionStamp,b:&SessionStamp)->bool {
    let mut current=a.clone();current.epoch=b.epoch;
    if current.camera_navigation==b.camera_navigation {current.state.camera.center=b.state.camera.center;}
    current==*b
}
fn same_save(a:&SessionStamp,b:&SessionStamp)->bool {
    let (a,b)=(&a.state,&b.state);
    (a.saved_checkpoint,a.saved_rasters,a.unpublished,a.recovered)==(b.saved_checkpoint,b.saved_rasters,b.unpublished,b.recovered)
        && (&a.location,&a.destination,&a.doubt,&a.gallery)==(&b.location,&b.destination,&b.doubt,&b.gallery)
}
impl Drawing {
    fn new(binding:DrawingStore)->Self {Self {memory:None,package:None,package_replies:Vec::new(),binding,owned:false,observed:None,committed:None,committed_at:None,due:None,deferred_since:None,storage_error:None,next_storage_sample:0,next_compaction:0,sequence:0,running:false,inflight:None,closing:false,pending:Pending::default(),attempts:Vec::new(),saving:false,answered:false}}
    fn finish_package(&mut self,result:Result<(),String>) {for reply in self.package_replies.drain(..) {reply.finish(result.clone().map(|_|StoreResult::Durable(0)));}}
    fn fail_package(&mut self,inventory:&Arc<RetainedTiles>,error:&str) {
        self.finish_package(Err(error.into()));
        self.package=if error==layer_core::package::storage_budget::STORAGE_UNAVAILABLE {None}else {self.release_package_wait();Some((inventory.clone(),Err(error.into())))};
    }
    fn release_package_wait(&mut self) {self.deferred_since=None;if let Some(memory)=&self.memory {memory.release_package_wait();}self.finish_package(Ok(()));}
    fn save_unrecorded(&self,stamp:&SessionStamp)->bool {
        let at_save=|stamp:&SessionStamp|!stamp.state.unpublished && stamp.checkpoint==stamp.state.saved_checkpoint;
        self.answered || self.committed.as_ref().is_some_and(|committed|!same_save(committed,stamp)
            || at_save(stamp) && [Some(committed),self.inflight.as_ref()].into_iter().flatten().any(|copy|!at_save(copy)))
    }
    fn current(&self,stamp:&SessionStamp)->bool {
        !self.answered && self.committed.as_ref().is_some_and(|current|same_checkpoint(current,stamp)) && self.inflight.as_ref().is_none_or(|current|same_checkpoint(current,stamp))
            && self.pending.checkpoint.as_ref().is_none_or(|request|matches!(&request.work,Work::Checkpoint {stamp:current,..} if same_checkpoint(current,stamp)))
    }
}
impl Drop for Drawing {fn drop(&mut self) {self.finish_package(Err("Drawing storage owner closed".into()));}}
pub struct StoreWork(Option<StoreTask>);
enum StoreTask {Drawing(Box<DrawingWork>),Trim(PressureTrim)}
impl StoreWork {
    #[cfg(not(target_arch="wasm32"))]
    pub fn run(self) {pollster::block_on(self.run_async());}
    pub async fn run_async(mut self) {
        match self.0.take().unwrap() {
            StoreTask::Drawing(work)=>work.run().await,
            StoreTask::Trim(trim)=>{let reply=trim.reply.clone();if std::panic::catch_unwind(std::panic::AssertUnwindSafe(||trim.run())).is_err() {reply.finish(Err("Drawing storage worker failed".into()));}}
        }
    }
}
impl Drop for StoreWork {fn drop(&mut self) {if let Some(StoreTask::Trim(trim))=self.0.take() {trim.reply.finish(Err("Drawing storage worker stopped".into()));}}}
struct DrawingWork {stores:SessionStores,key:String,sequence:u64,binding:DrawingStore,request:Option<Request>}
impl DrawingWork {
    pub async fn run(mut self) {
        let is_close=matches!(self.request.as_ref().unwrap().work,Work::Close(..));
        let current=match &self.request.as_ref().unwrap().work {
            Work::Checkpoint {stamp,forced:false,..}=>self.stores.0.state.lock().unwrap().drawings.get(&self.key)
                .is_some_and(|drawing|drawing.observed.as_ref().is_none_or(|observed|same_checkpoint(observed,stamp))),
            _=>true,
        };
        let mut settles=false;
        if let Work::Checkpoint {capture,stamp,attempt,..}=&mut self.request.as_mut().unwrap().work
            && let Some(drawing)=self.stores.0.state.lock().unwrap().drawings.get_mut(&self.key) {
            settles=drawing.answered && drawing.observed.as_ref().is_some_and(|observed|same_checkpoint(observed,stamp));
            if current && attempt.is_some() {drawing.committed=None;}
            for attempt in drawing.attempts.iter().filter(|_|!settles).chain(attempt.as_ref()) {attempt.record(&mut capture.state);}
        }else if let Work::Close(CloseEnd::Discard {capture,..})=&mut self.request.as_mut().unwrap().work
            && let Some(drawing)=self.stores.0.state.lock().unwrap().drawings.get_mut(&self.key) {
            drawing.committed=None;
            if let Some(capture)=capture {for attempt in drawing.attempts.iter().filter(|_|!drawing.answered) {attempt.record(&mut capture.state);}}
        }
        let blocked={let state=self.stores.0.state.lock().unwrap();state.drawings.get(&self.key).and_then(|drawing|drawing.storage_error.clone())};
        let mut activity=self.stores.0.activity.clone();
        activity.set_busy(!matches!(self.request.as_ref().unwrap().work,Work::Package {..}|Work::Compact|Work::SampleStorage));
        let cancelled=AtomicBool::new(false);
        let rejected=blocked.is_some() && matches!(self.request.as_ref().unwrap().work,Work::Checkpoint {..}|Work::Pressure(_)|Work::Import {..}|Work::ImportTiles {..}|Work::Package {..});
        let mut result={
            let DrawingWork {stores,key,binding,request,..}=&mut self;
            let work=&mut request.as_mut().unwrap().work;
            let run=async {
                if rejected {return Err(layer_core::package::storage_budget::STORAGE_UNAVAILABLE.into());}
                match work {
                    Work::SampleStorage=>{
                        let facts=binding.storage_facts().await?;
                        Ok(StoreResult::StorageReady(blocked.as_ref().map_or_else(||facts.available_bytes.is_some_and(|available|available>0),|refusal|refusal.allows(&facts))))
                    }
                    Work::Close(CloseEnd::Release)=>Ok(StoreResult::MarkedUnneeded),
                    Work::Close(CloseEnd::Unneeded)=>Ok(binding.with_retirement_store(async |store|store.mark_unneeded().await.map(|()|StoreResult::MarkedUnneeded)).await?.unwrap_or(StoreResult::MarkedUnneeded)),
                    Work::Close(CloseEnd::Keep(keep))=>{
                        let mark=HeadMark::Saved {at_ms:keep.at_ms,bytes:keep.file.bytes,sha256:keep.file.sha256.clone()};
                        binding.with_store(async |store|keep.capture.checkpoint_marked(store,mark,&cancelled).await.map(|_|StoreResult::MarkedUnneeded)).await
                    }
                    Work::Close(CloseEnd::Discard {capture:Some(capture),at_ms})=>binding.with_store(async |store|capture.checkpoint_marked(store,HeadMark::Discarded {at_ms:*at_ms},&cancelled).await.map(|_|StoreResult::MarkedUnneeded)).await,
                    Work::Close(CloseEnd::Discard {capture:None,at_ms})=>binding.with_retirement_store(async |store|store.mark_discarded(*at_ms).await).await?.map(|(DiscardMark::Written|DiscardMark::NoHead)|StoreResult::MarkedUnneeded).ok_or_else(||"The drawing's copy is missing".into()),
                    Work::Package {inventory,copy,priority}=>binding.with_store(async |store| {
                        let mut copy=match copy.take() {Some(copy)=>copy,None=>layer_core::package::session_store::PackageCopy::new(inventory).await?};
                        let before=copy.remaining();store.copy_package_step(&mut copy,&cancelled,*priority,&activity).await?;
                        let progress=before!=copy.remaining();
                        Ok(StoreResult::PackageCopy {inventory:inventory.clone(),copy:(!copy.complete()).then_some(copy),progress})
                    }).await,
                    Work::Checkpoint {capture,attempt:Some(_),..}=>binding.with_store(async |store|store.checkpoint_protected(&capture.editor,capture.metadata()?,&cancelled).await.map(StoreResult::Checkpoint)).await,
                    Work::Checkpoint {capture,..}=>binding.with_store(async |store|capture.checkpoint(store,&cancelled).await.map(StoreResult::Checkpoint)).await,
                    Work::Pressure(tiles)=>binding.with_store(async |store| {
                        let mut bytes=0usize;
                        for tiles in tiles {bytes=bytes.saturating_add(store.make_durable(tiles,&cancelled).await?);}
                        Ok(StoreResult::Durable(bytes))
                    }).await,
                    Work::Import {expected,metadata,resources}=>binding.with_store(async |store|match store.import_generation(*expected,metadata,resources.clone(),&cancelled).await {
                        Err(layer_core::package::session_store::ImportFailure::Io(error))=>Err(error),result=>Ok(StoreResult::Imported(result)),
                    }).await,
                    Work::ImportTiles {tiles,..}=>binding.with_store(async |store|store.make_durable(tiles,&cancelled).await.map(StoreResult::Durable)).await,
                    Work::Compact=>binding.with_store(async |store|store.compact_step(&activity).await.map(|_|StoreResult::Durable(0))).await,
                    Work::Restore {limits,purpose}=>binding.with_store(async |store| {
                        let weak=Arc::downgrade(&stores.0);let key=key.clone();
                        let (budget,check)=(layer_core::MemoryBudget::process(),layer_ui::SessionRestore::validate_core);
                        let restored=match match purpose {RestorePurpose::Copy(agreed)=>store.copy(agreed,*limits,&cancelled,budget,check).await.map(Some),_=>store.load_checked(*limits,&cancelled,budget,check).await} {
                            Ok(restored)=>restored,Err(refusal)=>return Ok(StoreResult::Refused(refusal)),
                        };
                        if let Some(restored)=restored.as_ref().filter(|_|!matches!(purpose,RestorePurpose::Copy(_))) {
                            if matches!(purpose,RestorePurpose::Continue) {store.withdraw_retirement().await?;}
                            restored.editor.document().memory().bind_storage(binding.clone())?;
                        }
                        let session=restored.map(layer_ui::SessionRestore::from_core).transpose()?.map(|restore|if !matches!(purpose,RestorePurpose::Continue) {Box::new(restore)} else {Box::new(restore.on_adopted(Box::new(move |stamp:SessionStamp| {
                            if let Some(inner)=weak.upgrade() && let Some(drawing)=inner.state.lock().unwrap().drawings.get_mut(&key) {
                                drawing.observed=Some(stamp.clone());drawing.committed=Some(stamp);drawing.committed_at=Some((inner.clock)());drawing.due=None;
                            }
                        })))});
                        Ok(StoreResult::Restored {session,generation:store.generation(),mark:store.mark().cloned()})
                    }).await,
                }
            };
            #[cfg(not(target_arch="wasm32"))]
            {if !current {drop(run);Ok(StoreResult::Superseded)}else {std::panic::AssertUnwindSafe(run).catch_unwind().await.unwrap_or_else(|_|Err("Drawing storage worker failed".into()))}}
            #[cfg(target_arch="wasm32")]
            {if !current {drop(run);Ok(StoreResult::Superseded)}else {run.await}}
        };
        let refusal=if !rejected && !matches!(self.request.as_ref().unwrap().work,Work::SampleStorage|Work::Compact)
            && result.as_ref().is_err_and(|error|error==layer_core::package::storage_budget::STORAGE_UNAVAILABLE) {
            let epoch=layer_core::package::storage_budget::StorageBudget::process().event_epoch();
            Some(StorageRefusal {facts:self.binding.storage_facts().await.ok(),epoch})
        }else {None};
        if let Err(error)=&result && let Work::Package {inventory,..}=&self.request.as_ref().unwrap().work
            && let Some(drawing)=self.stores.0.state.lock().unwrap().drawings.get_mut(&self.key) {
            drawing.fail_package(inventory,error);
        }
        let continue_package=match &mut result {Ok(StoreResult::PackageCopy {inventory,copy,progress})=>{
            if let Some(drawing)=self.stores.0.state.lock().unwrap().drawings.get_mut(&self.key) {
                if copy.is_none() {drawing.release_package_wait();}
                drawing.package=Some((inventory.clone(),Ok(copy.take())));
            }
            *progress
        },_=>false};
        let committed=match (&self.request.as_ref().unwrap().work,&result) {(Work::Checkpoint {stamp,..},Ok(StoreResult::Checkpoint(_)))=>Some(stamp.as_ref().clone()),_=>None};
        let written=committed.is_some();
        {
            let mut state=self.stores.0.state.lock().unwrap();
            if let Some(drawing)=state.drawings.get_mut(&self.key) {
                match &result {
                    Err(_) if refusal.is_some()=>{
                        drawing.storage_error=refusal;drawing.next_storage_sample=(self.stores.0.clock)().saturating_add(SessionStores::checkpoint_interval_ms());
                    },
                    Ok(StoreResult::StorageReady(true))=>{drawing.storage_error=None;},
                    Ok(StoreResult::Checkpoint(_))=>{
                        if settles {drawing.attempts.clear();drawing.answered=false;}
                        if let Work::Checkpoint {attempt:Some(attempt),..}=&self.request.as_ref().unwrap().work {drawing.attempts.push(attempt.clone());}
                    },_=>{},
                }
            }
        }
        let storage_ready=matches!(result,Ok(StoreResult::StorageReady(true)));
        self.complete(committed,is_close && result.is_err());
        let awaited=self.stores.0.state.lock().unwrap().drawings.get(&self.key).is_some_and(|drawing|!drawing.package_replies.is_empty());
        if continue_package || awaited {self.stores.copy_package(&self.key);}
        if matches!(self.request.as_ref().unwrap().work,Work::Package {..}) && let Err(error)=&result {
            let watched=self.stores.0.pressure.lock().unwrap().clone();if let Some((source,generation))=watched && source.is_current(generation) {source.storage_completed(Err(error.clone()));}
        }
        if written || storage_ready {
            let watched=self.stores.0.pressure.lock().unwrap().clone();
            if let Some((source,generation))=watched && source.is_current(generation) && source.error().is_some() {source.storage_completed(Ok(()));}
        }
        let wake=(!matches!(result,Ok(StoreResult::StorageReady(false))) && !matches!(self.request.as_ref().unwrap().work,Work::Package {..}|Work::Compact)).then(||self.stores.0.wake.lock().unwrap().clone());
        let request=self.request.take().unwrap();
        drop(self);request.finish(result);if let Some(wake)=wake {wake();}
    }
    fn complete(&self,committed:Option<SessionStamp>,unfreeze:bool) {
        let (next,removed)={
            let mut state=self.stores.0.state.lock().unwrap();
            let next=state.drawings.get_mut(&self.key).and_then(|drawing| {
                if drawing.sequence!=self.sequence {return None;}
                drawing.running=false;drawing.inflight=None;if unfreeze {drawing.closing=false;}
                if let Some(stamp)=committed {
                    if drawing.observed.as_ref().is_none_or(|observed|same_checkpoint(observed,&stamp)) {drawing.release_package_wait();}
                    drawing.committed=Some(stamp);drawing.committed_at=Some((self.stores.0.clock)());if drawing.observed.as_ref().zip(drawing.committed.as_ref()).is_some_and(|(a,b)|same_checkpoint(a,b)) {drawing.due=None;}}
                drawing.pending.take().map(|request|self.stores.start(drawing,request))
            });
            let removed=if next.is_none() {state.forget(&self.key)}else {None};
            (next,removed)
        };
        drop(removed);
        if let Some(next)=next {(self.stores.0.execute)(next);}
    }
}
impl Drop for DrawingWork {
    fn drop(&mut self) {
        if let Some(request)=self.request.take() {
            if let Work::Package {inventory,..}=&request.work && let Some(drawing)=self.stores.0.state.lock().unwrap().drawings.get_mut(&self.key) {drawing.fail_package(inventory,"Drawing storage worker stopped");}
            self.complete(None,matches!(request.work,Work::Close(..)));request.finish(Err("Drawing storage worker stopped".into()));self.stores.wake();
        }
    }
}

#[derive(Default)]
struct TrimRequests {active:bool,pending:Option<TrimBatch>}
struct TrimBatch {candidates:Vec<(u64,u64,RetainedTiles)>,budget:usize,replies:Vec<StoreReply>}
struct PressureTrim {stores:SessionStores,candidates:Vec<(u64,u64,RetainedTiles)>,budget:usize,next:usize,reply:StoreReply}
impl PressureTrim {
    fn run(mut self) {
        if self.next==0 {self.candidates.sort_by_key(|(_,used,_)|*used);}
        let resident=layer_core::raster_storage::resident_tile_bytes(self.candidates.iter().map(|(_,_,tiles)|tiles));
        if resident<=self.budget {self.reply.finish(Ok(StoreResult::Durable(0)));return;}
        let next=self.next;self.next+=1;
        let Some((id,_,tiles))=self.candidates.get(next) else {self.reply.finish(Err("Inactive drawing bytes remain above their allowance".into()));return;};
        let result=self.stores.pressure(*id,tiles.clone());
        match result {
            Ok(reply)=>reply.on_finished(Box::new(move |result|match result {
                Ok(())=>{let stores=self.stores.clone();(stores.0.execute)(StoreWork(Some(StoreTask::Trim(self))));},
                Err(error)=>self.reply.finish(Err(error)),
            })),
            Err(error)=>self.reply.finish(Err(error)),
        }
    }
}

#[cfg(test)]
mod tests;
#[cfg(all(test,not(target_arch="wasm32")))]
mod recovery_tests;
