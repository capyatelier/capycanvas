use super::{ByteRange, ByteSource, ImmutableBacking, RangeState, MAX_RANGE_BYTES,
    resources::Payload, session::OpenSession};
use crate::{PortableId, ProjectLimits};
use crate::tile_io::{ReadCache, ReadSource, RangeReader, ReadCompletion, RESOURCE_CHECKSUM_FAILED};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::{BTreeMap, BTreeSet}, path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak, atomic::{AtomicBool, AtomicU64, Ordering}}};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Generation { id: PortableId, sha256: String }
impl Generation {
    fn new(id: PortableId, metadata: &[u8]) -> Self {
        let hex = b"0123456789abcdef";
        Self { id, sha256: Sha256::digest(metadata).iter().flat_map(|byte| [hex[(byte >> 4) as usize] as char, hex[(byte & 15) as usize] as char]).collect() }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HeadMark { Unneeded, Saved { at_ms: u64, bytes: u64, sha256: String }, Discarded { at_ms: u64 } }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreHint { Deletable, Unneeded, Saved { generation: PortableId, at_ms: u64, bytes: u64, sha256: String }, Discarded { generation: PortableId, at_ms: u64 }, Keep }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiscardMark { Written, NoHead }

fn hint_from_head(head: Option<Head>) -> StoreHint {
    match head {
        None => StoreHint::Deletable,
        Some(Head { current, mark: Some(HeadMark::Saved { at_ms, bytes, sha256 }), .. }) => StoreHint::Saved { generation: current.id, at_ms, bytes, sha256 },
        Some(Head { current, mark: Some(HeadMark::Discarded { at_ms }), .. }) => StoreHint::Discarded { generation: current.id, at_ms },
        Some(Head { mark: Some(HeadMark::Unneeded), .. }) => StoreHint::Unneeded,
        Some(_) => StoreHint::Keep,
    }
}

pub const HEAD_SLOT_BYTES: usize = head::SLOT_BYTES;
pub const HEAD_LEGACY_BYTES: usize = head::LEGACY_BYTES;

pub fn decode_store_hint(empty_retired: bool, retiring: bool, slot0: Option<&[u8]>, slot1: Option<&[u8]>, legacy: Option<&[u8]>) -> StoreHint {
    if empty_retired { return StoreHint::Keep; }
    if retiring { return StoreHint::Deletable; }
    match head::decide([slot0, slot1], legacy) { head::RawHead::Ready(p) => hint_from_head(p.map(|p| p.head)), head::RawHead::Corrupt(_) => StoreHint::Keep }
}

pub async fn store_hint_io(io:&dyn super::store_io::FileTransport)->Result<StoreHint,String> {
    let entries=io.list("").await?;
    if entries.is_empty() {return Ok(StoreHint::Keep);}
    if entries.iter().any(|entry|entry.name==".retired") {
        return Ok(if entries.iter().all(|entry|matches!(entry.name.as_str(),".retired"|".lock")) {StoreHint::Keep}else {StoreHint::Deletable});
    }
    if entries.iter().any(|entry|entry.name==".retiring") {return Ok(StoreHint::Deletable);}
    Ok(match head::read_or_legacy_checked(io).await? {
        head::HeadRead::Ready(None,_) if holds_generation(io).await?=>StoreHint::Keep,
        head::HeadRead::Ready(head,_)=>hint_from_head(head),head::HeadRead::Corrupt(_)=>StoreHint::Keep,
    })
}
async fn holds_generation(io:&dyn super::store_io::FileTransport)->Result<bool,String> {
    Ok(io.list("generations").await?.iter().any(|entry|entry.name.ends_with(".json")))
}

pub enum SweepClaim<T = SessionStore> { Claimed(T), Missing, Busy }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Steps { pub kept: usize, pub total: usize }
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CopyOffer { pub older: bool, pub undo: Steps, pub redo: Steps, pub blank: usize, pub locked: bool, pub damaged: bool }
impl CopyOffer {
    fn whole(&self) -> bool { !self.older && self.undo.kept == self.undo.total && self.redo.kept == self.redo.total && self.blank == 0 && !self.locked }
    fn honors(&self, agreed: &Self) -> bool {
        self.older == agreed.older && self.undo.kept >= agreed.undo.kept && self.redo.kept >= agreed.redo.kept
            && self.blank <= agreed.blank && self.locked <= agreed.locked
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal { pub cause: String, pub copy: Option<CopyOffer> }
impl From<String> for Refusal { fn from(cause: String) -> Self { Self { cause, copy: None } } }
impl From<&str> for Refusal { fn from(cause: &str) -> Self { cause.to_owned().into() } }
impl From<super::session::OpenFailure> for Refusal { fn from(failure: super::session::OpenFailure) -> Self { failure.message().into() } }
impl From<Refusal> for String { fn from(refusal: Refusal) -> Self { refusal.cause } }

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Head { current: Generation, previous: Option<Generation>, #[serde(default, skip_serializing_if = "Option::is_none")] mark: Option<HeadMark> }

pub async fn holds_checkpoint_io(io:&dyn super::store_io::FileTransport)->Result<bool,String> {
    if io::marker(io,".retired").await? {return Ok(false);}
    match head::read_or_legacy_checked(io).await? {
        head::HeadRead::Ready(Some(head),_)=>Ok(head.mark.is_none()),
        head::HeadRead::Ready(None,_)=>Ok(false),
        head::HeadRead::Corrupt(_)=>Ok(!io::marker(io,".retiring").await?),
    }
}
pub async fn is_deletable_io(io:&dyn super::store_io::FileTransport)->Result<bool,String> {
    Ok(matches!(store_hint_io(io).await?,StoreHint::Deletable|StoreHint::Unneeded))
}

#[cfg(not(target_arch="wasm32"))]
mod native;
#[cfg(not(target_arch="wasm32"))]
pub use native::*;
#[cfg(target_arch="wasm32")]
#[derive(Debug)]
pub struct AtomicReplaceError { pub published: bool, pub error: String }
#[cfg(target_arch="wasm32")]
pub fn atomic_publish(_path: &Path, _write: impl FnOnce(&mut std::io::BufWriter<std::fs::File>) -> Result<(), String>,
    _ready: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    Err("Browsers save drawings through a file handle, not a path".into())
}
#[cfg(target_arch="wasm32")]
pub fn atomic_publish_checked(_path: &Path, _write: impl FnOnce(&mut std::io::BufWriter<std::fs::File>) -> Result<(), String>,
    _ready: impl FnOnce() -> Result<(), String>) -> Result<(), AtomicReplaceError> {
    Err(AtomicReplaceError { published: false, error: "Browsers save drawings through a file handle, not a path".into() })
}
#[cfg(target_arch="wasm32")]
pub fn atomic_replace(_path: &Path, _bytes: &[u8]) -> Result<(), String> {
    Err("Browsers save files through a file handle, not a path".into())
}

pub(super) const PACK_BYTES: u64 = 64 * 1024 * 1024;
const PREVIEW_FILE: &str = "preview.png";
const PACK_CUT: &str = "Recovery pack is shorter than its committed extent";
fn checkpoint_bounds()->(u64,usize) {(ProjectLimits::default().metadata_bytes,super::json::MAX_JSON_NODES)}
const STEPS_CUT: &str = "The drawing has more steps than its copy can hold";
const GENERATION_ENVELOPE_BYTES: u64 = 1024 * 1024;
const GENERATION_ENVELOPE_NODES: usize = 65_536;
mod head;
mod io;
mod metadata;
pub use metadata::{MetadataSnapshot,MetadataStore};
#[derive(Clone,Debug)]
pub enum ImportFailure {Invalid(String),Unsupported(String),MemoryBudgetExceeded,Changed,Io(String)}
impl ImportFailure {
    pub fn message(self)->String {match self {Self::Invalid(error)|Self::Unsupported(error)|Self::Io(error)=>error,Self::MemoryBudgetExceeded=>crate::MEMORY_BUDGET_EXCEEDED.into(),Self::Changed=>"The saved drawing changed during import".into()}}
}
impl From<super::session::OpenFailure> for ImportFailure {
    fn from(error:super::session::OpenFailure)->Self {match error {
        super::session::OpenFailure::Invalid(error)=>Self::Invalid(error),super::session::OpenFailure::Unsupported(error)=>Self::Unsupported(error),super::session::OpenFailure::Io(error)=>Self::Io(error),super::session::OpenFailure::MemoryBudgetExceeded|super::session::OpenFailure::Uncovered=>Self::MemoryBudgetExceeded,
    }}
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PackedGeneration {
    format: String,
    version: u32,
    session: serde_json::Value,
    extents: BTreeMap<PortableId, u64>,
}
struct StoredGeneration {
    session: serde_json::Value,
    records: BTreeMap<PortableId, ResourceRecord>,
    extents: BTreeMap<PortableId, u64>,
}
impl StoredGeneration {
    fn parse(bytes: &[u8], limits: ProjectLimits) -> Result<Self, super::session::OpenFailure> {
        let value = super::parse_json(bytes, limits.metadata_bytes.min(usize::MAX as u64) as usize)?;
        if value["format"] != "capy.session.packed" {
            return Ok(Self { records: resource_index(&value, limits)?, session: value, extents: BTreeMap::new() });
        }
        if value["version"] != 2 {return Err(super::session::OpenFailure::Unsupported("Unsupported packed recovery format".into()));}
        let packed:PackedGeneration=serde_json::from_value(value).map_err(|error|error.to_string())?;
        let records=resource_index(&packed.session,limits)?;
        let mut referenced=BTreeSet::new();
        for record in records.values() {
            let pack=record.pack.ok_or("Missing recovery pack identity")?;
            let extent=*packed.extents.get(&pack).ok_or("Missing recovery pack extent")?;
            if extent==0 || record.offset.checked_add(record.length).is_none_or(|end|end>extent) {return Err("Recovery range exceeds committed pack extent".into());}
            referenced.insert(pack);
        }
        if referenced.len()!=packed.extents.len() {return Err("Unreferenced recovery pack extent".into());}

        Ok(Self {session:packed.session,records,extents:packed.extents})
    }
    fn roots(&self)->GenerationRoots {
        let mut roots=GenerationRoots {identities:self.records.keys().copied().collect(),..Default::default()};
        for (&id,record) in &self.records {match record.pack {Some(pack)=>roots.packs.insert(pack),None=>roots.resources.insert(id)};}
        roots
    }
}
fn parse_head(bytes: &[u8]) -> Result<Head, String> {
    let head: Head = serde_json::from_value(super::parse_json(bytes, 1024)?).map_err(|e| e.to_string())?;
    if std::iter::once(&head.current).chain(head.previous.as_ref()).any(|generation|
        generation.sha256.len() != 64 || !generation.sha256.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)))
        || head.previous.as_ref().is_some_and(|previous| previous.id == head.current.id) {
        return Err("Invalid recovery metadata checksum reference".into());
    }
    Ok(head)
}

fn parse_pack(name:&str)->Result<PortableId,String> {
    name.strip_prefix("packs/").and_then(|name|name.strip_suffix(".bin")).ok_or("Invalid recovery pack identity")?.parse().map_err(str::to_string)
}
fn same_profiles(a:&[crate::color::ColorProfile],b:&[crate::color::ColorProfile])->bool {
    a.len()==b.len() && a.iter().zip(b).all(|(a,b)|match (a,b) {
        (crate::color::ColorProfile::Builtin(a),crate::color::ColorProfile::Builtin(b))=>a==b,
        (crate::color::ColorProfile::Icc(a),crate::color::ColorProfile::Icc(b))=>a.same_owner(b),_=>false,
    })
}
fn update_session_metadata(bytes:&[u8],metadata:&serde_json::Value)->Result<Vec<u8>,String> {
    use serde_json::value::RawValue;
    #[derive(Deserialize)]
    struct Packed<'a> {#[serde(borrow)]format:&'a str,version:u32,#[serde(borrow)]session:&'a RawValue,#[serde(borrow)]extents:&'a RawValue}
    #[derive(Serialize)]
    struct Updated<'a> {format:&'a str,version:u32,session:BTreeMap<&'a str,&'a RawValue>,extents:&'a RawValue}
    let packed:Packed<'_>=serde_json::from_slice(bytes).map_err(|error|error.to_string())?;
    let mut session:BTreeMap<&str,&RawValue>=serde_json::from_str(packed.session.get()).map_err(|error|error.to_string())?;
    let metadata=serde_json::value::to_raw_value(metadata).map_err(|error|error.to_string())?;
    session.insert("metadata",&metadata);
    serde_json::to_vec(&Updated {format:packed.format,version:packed.version,session,extents:packed.extents}).map_err(|error|error.to_string())
}
mod record;
mod compaction;
pub use compaction::{CompactionActivity,CompactionStep};
use record::StoredRecord;
struct IndexedResource {record:StoredRecord,location:Arc<StoreLocation>,owners:Vec<Weak<dyn Send+Sync>>}
impl IndexedResource {
    fn owned_by(&self,input:&StoreInput)->bool {self.owners.iter().any(|owner|owner.strong_count()!=0 && Weak::ptr_eq(owner,&input.owner))}
}
enum Existing {Match(Arc<StoreLocation>),Verify(Arc<StoreLocation>),Missing}
#[derive(Clone)]
struct StoreInput {
    id:PortableId,record:StoredRecord,payload:Payload,length:u64,crc:u32,descriptor:[u8;32],owner:Weak<dyn Send+Sync>,
}
pub struct PackageCopy {tiles:Vec<Arc<crate::raster::TileBlob>>,next:usize}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum CopyPriority {Idle,Checkpoint,Required}
impl PackageCopy {
    pub async fn new(inventory:&crate::raster_storage::RetainedTiles)->Result<Self,String> {
        Ok(Self {tiles:inventory.await_blobs().await?.into_iter().filter(|tile|tile.has_package_origin()).collect(),next:0})
    }
    pub fn remaining(&self)->usize {self.tiles.len()-self.next}
    pub fn complete(&self)->bool {self.next==self.tiles.len()}
}
struct StoredInputs {
    ids:Vec<PortableId>,
    bindings:Vec<(Arc<crate::raster::TileBlob>,Arc<StoreLocation>)>,
    reservation:Option<super::storage_budget::StorageReservation>,
}
impl StoredInputs {
    fn commit(self)->Result<(),String> {
        for (tile,location) in self.bindings {
            tile.compressed.healthy()?;
            tile.compressed.bind(location)?;
        }
        Ok(())
    }
}
impl StoreInput {
    fn entry(entry:&super::resources::ResourceEntry,cancelled:&AtomicBool)->Result<Self,String> {
        if let Payload::Tile(tile)=&entry.payload {
            let integrity=tile.compressed.integrity(cancelled)?;
            let record=StoredRecord::tile(tile.resource_id(),tile.descriptor)?;
            let descriptor=match tile.compressed.location()? {Some(location)=>location.descriptor,None=>record.fingerprint(integrity.bytes,integrity.crc32)?};
            return Ok(Self {id:tile.resource_id(),record,payload:entry.payload.clone(),length:integrity.bytes,crc:integrity.crc32,descriptor,owner:entry.payload.weak_owner()});
        }
        let (record,integrity)=entry.store_record(cancelled)?;Self::new(record,entry.payload.clone(),integrity.bytes,integrity.crc32)
    }
    fn opaque(resource:Arc<crate::authored::OpaqueResource>)->Result<Self,String> {
        Self::new(resource.record(serde_json::Value::Null),Payload::Opaque(resource.clone()),resource.length,resource.crc32)
    }
    fn new(record:serde_json::Value,payload:Payload,length:u64,crc:u32)->Result<Self,String> {
        let descriptor=resource_descriptor(&record)?;let record=StoredRecord::parse(record)?;let owner=payload.weak_owner();
        Ok(Self {id:payload.id(),record,payload,length,crc,descriptor,owner})
    }
    fn owner_key(&self)->(u8,usize) {
        let kind=match self.payload {Payload::Tile(_)=>0,Payload::Bytes(_)=>1,Payload::Code(_)=>2,Payload::Encoded(_)=>3,Payload::Opaque(_)=>5};
        (kind,self.owner.as_ptr() as *const () as usize)
    }
}
#[derive(Clone)]
pub struct DrawingStore(Arc<DrawingStoreInner>);
pub trait StoreOpener:Send+Sync {
    fn storage_facts<'a>(&'a self,path:&'a Path)->super::store_io::FileFuture<'a,super::storage_budget::StorageFacts>;
    fn open<'a>(&'a self,path:&'a Path,retirement:bool)->super::store_io::FileFuture<'a,Option<SessionStore>>;
}
pub fn check_store_key(key:&str)->Result<(),String> {
    if key.is_empty() || key.len()>128 || !key.bytes().all(|byte|byte.is_ascii_alphanumeric() || byte==b'-' || byte==b'_') {Err("Invalid session drawing key".into())}else {Ok(())}
}
pub const CLOSING_DRAWING:&str="This drawing is closing";
struct DrawingStoreInner {key:String,path:PathBuf,writer:Mutex<WriterSlot>,opener:Arc<dyn StoreOpener>}
fn finish_ended(slot:&Mutex<WriterSlot>,store:Option<SessionStore>) {
    drop(store);
    let waiters:Vec<std::task::Waker>={
        let mut slot=slot.lock().unwrap_or_else(|error|error.into_inner());
        slot.busy=false;
        slot.waiting.drain(..).map(|(_,wake)|wake).collect()
    };
    for wake in waiters {wake.wake();}
}
#[derive(Default)]
struct WriterSlot {store:Option<SessionStore>,busy:bool,ended:bool,waiting:std::collections::VecDeque<(Arc<()>,std::task::Waker)>}
#[must_use]
pub struct EndedWriter {inner:Option<Arc<DrawingStoreInner>>,store:Option<SessionStore>}
impl Drop for EndedWriter {
    fn drop(&mut self) {
        if let Some(inner)=self.inner.take() {finish_ended(&inner.writer,self.store.take());}
    }
}
struct WriterLease<'a> {slot:&'a Mutex<WriterSlot>,store:Option<SessionStore>}
struct WriterAcquire<'a> {slot:&'a Mutex<WriterSlot>,token:Option<Arc<()>>}
impl<'a> std::future::Future for WriterAcquire<'a> {
    type Output=Result<WriterLease<'a>,String>;
    fn poll(mut self:std::pin::Pin<&mut Self>,cx:&mut std::task::Context<'_>)->std::task::Poll<Self::Output> {
        let mut state=match self.slot.lock() {Ok(state)=>state,Err(_)=>return std::task::Poll::Ready(Err("Drawing writer failed".into()))};
        if !state.busy && state.ended {
            if let Some(token)=self.token.take() {state.waiting.retain(|(current,_)|!Arc::ptr_eq(current,&token));}
            return std::task::Poll::Ready(Err(CLOSING_DRAWING.into()));
        }
        let ready=!state.busy && match &self.token {
            Some(token)=>state.waiting.front().is_some_and(|(first,_)|Arc::ptr_eq(first,token)),
            None=>state.waiting.is_empty(),
        };
        if ready {
            if self.token.take().is_some() {state.waiting.pop_front();}
            state.busy=true;
            return std::task::Poll::Ready(Ok(WriterLease {slot:self.slot,store:state.store.take()}));
        }
        if let Some(token)=&self.token {
            let (_,wake)=state.waiting.iter_mut().find(|(current,_)|Arc::ptr_eq(current,token)).unwrap();
            wake.clone_from(cx.waker());
        }else {
            let token=Arc::new(());state.waiting.push_back((token.clone(),cx.waker().clone()));self.token=Some(token);
        }
        std::task::Poll::Pending
    }
}
impl Drop for WriterAcquire<'_> {
    fn drop(&mut self) {
        let Some(token)=self.token.take() else {return};
        let wake={let mut state=self.slot.lock().unwrap_or_else(|error|error.into_inner());
            state.waiting.retain(|(current,_)|!Arc::ptr_eq(current,&token));
            if state.busy {None}else {state.waiting.front().map(|(_,wake)|wake.clone())}};
        if let Some(wake)=wake {wake.wake();}
    }
}
impl<'a> WriterLease<'a> {
    async fn take(slot:&'a Mutex<WriterSlot>)->Result<Self,String> {WriterAcquire {slot,token:None}.await}
}
impl Drop for WriterLease<'_> {
    fn drop(&mut self) {
        let wake={
            let mut slot=self.slot.lock().unwrap_or_else(|error|error.into_inner());
            if slot.ended {drop(slot);finish_ended(self.slot,self.store.take());return;}
            slot.store=self.store.take();slot.busy=false;
            slot.waiting.front().map(|(_,wake)|wake.clone())
        };
        if let Some(wake)=wake {wake.wake();}
    }
}
impl DrawingStore {
    #[cfg(not(target_arch="wasm32"))]
    pub fn new(root:&Path,key:Option<&str>)->Result<Self,String> {Self::with_opener(root,key,Arc::new(NativeStoreOpener))}
    pub fn with_opener(root:&Path,key:Option<&str>,opener:Arc<dyn StoreOpener>)->Result<Self,String> {
        let key=key.map(str::to_owned).unwrap_or_else(||PortableId::random().to_string());
        check_store_key(&key)?;
        Ok(Self(Arc::new(DrawingStoreInner {path:root.join(&key),key,writer:Default::default(),opener})))
    }
    pub fn key(&self)->&str {&self.0.key}
    pub fn path(&self)->&Path {&self.0.path}
    pub fn opener(&self)->&Arc<dyn StoreOpener> {&self.0.opener}
    pub fn same_store(&self,other:&Self)->bool {Arc::ptr_eq(&self.0,&other.0)}
    pub fn is_ended(&self)->bool {self.0.writer.lock().unwrap_or_else(|error|error.into_inner()).ended}
    pub fn end(&self)->EndedWriter {
        let mut slot=self.0.writer.lock().unwrap_or_else(|error|error.into_inner());
        let was_ended=std::mem::replace(&mut slot.ended,true);
        if was_ended || slot.busy {return EndedWriter {inner:None,store:None};}
        slot.busy=true;
        EndedWriter {inner:Some(self.0.clone()),store:slot.store.take()}
    }
    pub async fn with_store<T>(&self,work:impl AsyncFnOnce(&mut SessionStore)->Result<T,String>)->Result<T,String> {
        let mut writer=WriterLease::take(&self.0.writer).await?;
        if writer.store.is_none() {
            writer.store=Some(self.0.opener.open(&self.0.path,false).await?.ok_or("Drawing store is unavailable")?);
        }
        work(writer.store.as_mut().unwrap()).await
    }
    pub async fn storage_facts(&self)->Result<super::storage_budget::StorageFacts,String> {
        let writer=WriterLease::take(&self.0.writer).await?;
        let facts=match writer.store.as_ref() {Some(store)=>store._owner.io.storage_facts().await?,None=>self.0.opener.storage_facts(&self.0.path).await?};
        super::storage_budget::StorageBudget::process().publish(facts.clone());Ok(facts)
    }
    pub async fn with_retirement_store<T>(&self,work:impl AsyncFnOnce(&mut SessionStore)->Result<T,String>)->Result<Option<T>,String> {
        let mut writer=WriterLease::take(&self.0.writer).await?;
        if let Some(store)=writer.store.as_mut() {return work(store).await.map(Some);}
        let Some(mut store)=self.0.opener.open(&self.0.path,true).await? else {return Ok(None);};
        work(&mut store).await.map(Some)
    }
}

#[derive(PartialEq)]
struct CheckpointKey {checkpoint:crate::authored::CaptureCheckpoint,context:Option<crate::authored::EvaluationContext>,next:u64,stroke:u64,undo:Vec<u64>,redo:Vec<u64>}
impl CheckpointKey {
    fn of(capture:&super::session::EditorCapture)->Self {
        let artwork=&capture.artwork.artwork;
        let context=artwork.outputs.get(artwork.default_output).map(|output| {let mut context=output.context.clone();context.elapsed=0.;context});
        Self {checkpoint:capture.captured_checkpoint,context,next:capture.next_checkpoint,stroke:capture.document.next_stroke_id,undo:capture.undo.iter().map(|(_,id)|*id).collect(),redo:capture.redo.iter().map(|(_,id)|*id).collect()}
    }
}
struct PublishedCapture {key:CheckpointKey,profiles:Vec<crate::color::ColorProfile>,metadata:serde_json::Value,generation:PortableId,whole:bool}
pub struct SessionStore {
    path: PathBuf,
    _owner: Arc<StoreOwner>,
    _writer: Arc<()>,
    head: Option<Head>,
    sequence:u64,
    loaded: Option<Generation>,
    index:BTreeMap<PortableId,IndexedResource>,
    by_owner:BTreeMap<(u8,usize),PortableId>,
    append:Option<(PortableId,u64)>,
    programs: BTreeMap<PortableId, super::TrustedPrograms>,
    reads: crate::tile_io::ReadCache,
    generation_roots:BTreeMap<PortableId,(Generation,GenerationRoots)>,
    published_capture:Option<PublishedCapture>,
    compaction:Option<compaction::Copy>,
    compaction_refusal:Option<super::storage_budget::StorageRefusal>,
    compaction_fallback:Option<Head>,
    unflushed:bool,
    storage_scope:Option<String>,
}
#[derive(Clone,Default)]
struct GenerationRoots {resources:BTreeSet<PortableId>,packs:BTreeSet<PortableId>,identities:BTreeSet<PortableId>}
struct StoreRoots {
    generations: BTreeSet<PortableId>,
    resources: BTreeSet<PortableId>,
    packs: BTreeSet<PortableId>,
    identities: BTreeSet<PortableId>,
}
struct StoreOwner {
    _lease:Arc<dyn Send+Sync>,
    io:Arc<dyn super::store_io::FileTransport>,
    packs:PackList,
    loose:PackList,
}
type PackList=Mutex<BTreeMap<PortableId,Weak<Pack>>>;
impl StoreOwner {
    fn keeps(&self,pack:&Arc<Pack>)->bool {self.packs.lock().unwrap().get(&pack.id).is_some_and(|known|std::ptr::eq(known.as_ptr(),Arc::as_ptr(pack)))}
}
#[derive(Clone,Copy,PartialEq,Eq)]
enum Part {Whole,Picture,Readable}
struct Reading {generation:Generation,stored:StoredGeneration,resources:StoreResources,session:OpenSession,offer:CopyOffer,refusal:Option<Refusal>}
type SessionCheck=fn(&OpenSession)->Result<(),String>;
struct Ownership {owner:Weak<StoreOwner>,writer:Weak<()>}
type StoreClaim=(Arc<StoreOwner>,Arc<()>);
type TransportClaim=(Arc<dyn super::store_io::FileTransport>,Arc<dyn Send+Sync>);
fn claim_store_with(path:&Path,claim:impl FnOnce()->Result<Option<TransportClaim>,String>)->Result<Option<StoreClaim>,String> {
    static OWNERS:OnceLock<Mutex<BTreeMap<PathBuf,Ownership>>>=OnceLock::new();
    let mut owners=OWNERS.get_or_init(Default::default).lock().map_err(|_|"Recovery ownership lock failed")?;
    owners.retain(|_,ownership|ownership.owner.strong_count()!=0);
    if owners.get(path).is_some_and(|ownership|ownership.writer.strong_count()!=0) {return Ok(None);}
    let owner=match owners.get(path).and_then(|ownership|ownership.owner.upgrade()) {
        Some(owner)=>owner,
        None=>match claim()? {
            Some((io,lease))=>Arc::new(StoreOwner {_lease:lease,io,packs:Default::default(),loose:Default::default()}),
            None=>return Ok(None),
        },
    };
    let writer=Arc::new(());owners.insert(path.into(),Ownership {owner:Arc::downgrade(&owner),writer:Arc::downgrade(&writer)});
    Ok(Some((owner,writer)))
}
impl SessionStore {
    fn for_retirement(path:PathBuf,owner:Arc<StoreOwner>,writer:Arc<()>)->Self {
        Self {path,_owner:owner,_writer:writer,head:None,sequence:0,loaded:None,index:BTreeMap::new(),by_owner:BTreeMap::new(),append:None,
            programs:BTreeMap::new(),reads:ReadCache::process(),generation_roots:BTreeMap::new(),published_capture:None,compaction:None,compaction_refusal:None,compaction_fallback:None,unflushed:false,storage_scope:None}
    }
    pub async fn retirement_transport(path:PathBuf,transport:Arc<dyn super::store_io::FileTransport>,lease:Arc<dyn Send+Sync>)->Result<Option<Self>,String> {
        let (owner,writer)=claim_store_with(&path,||Ok(Some((transport,lease))))?.ok_or("Recovery drawing is already open")?;
        let store=Self::for_retirement(path,owner,writer);
        let missing=io::marker(&*store._owner.io,".retired").await? || store.layout_fault().await?.is_some();
        Ok((!missing).then_some(store))
    }
    pub async fn claim_sweep_transport(path:PathBuf,transport:Arc<dyn super::store_io::FileTransport>,lease:Arc<dyn Send+Sync>)->Result<SweepClaim,String> {
        let Some((owner,writer))=claim_store_with(&path,||Ok(Some((transport,lease))))? else {return Ok(SweepClaim::Busy);};
        Ok(SweepClaim::Claimed(Self::for_retirement(path,owner,writer)))
    }
    pub async fn hint(&self)->Result<StoreHint,String> {store_hint_io(&*self._owner.io).await}
    pub async fn is_deletable(&self)->Result<bool,String> {is_deletable_io(&*self._owner.io).await}
    pub async fn destroy(mut self)->Result<(),String> {self.retire().await}
    pub async fn open_transport(path:PathBuf,transport:Arc<dyn super::store_io::FileTransport>,lease:Arc<dyn Send+Sync>,reads:ReadCache)->Result<Self,String> {
        let (owner,writer)=claim_store_with(&path,||Ok(Some((transport,lease))))?.ok_or("Recovery drawing is already open")?;
        Self::initialize(path,owner,writer,reads).await
    }
    async fn initialize(path:PathBuf,owner:Arc<StoreOwner>,writer:Arc<()>,reads:ReadCache)->Result<Self,String> {
        if io::marker(&*owner.io,".retired").await? {return Err("This drawing's session copy was retired".into());}
        let (head,mut sequence)=head::read_or_legacy(&*owner.io).await?;
        let unflushed=sequence>0 && head::flush(&*owner.io,sequence).await.is_err();
        if unflushed {sequence-=1;}
        let mut store=Self {path,_owner:owner,_writer:writer,head,sequence,loaded:None,
            index:BTreeMap::new(),by_owner:BTreeMap::new(),append:None,programs:BTreeMap::new(),reads,generation_roots:BTreeMap::new(),published_capture:None,compaction:None,compaction_refusal:None,compaction_fallback:None,unflushed,storage_scope:None};
        if let Ok(facts)=store._owner.io.storage_facts().await {
            store.storage_scope=Some(facts.scope.clone());super::storage_budget::StorageBudget::process().publish(facts);
        }
        Ok(store)
    }
    pub fn path(&self) -> &Path { &self.path }
    pub fn generation(&self) -> Option<PortableId> { self.head.as_ref().map(|head| head.current.id) }
    pub fn mark(&self) -> Option<&HeadMark> { self.head.as_ref().and_then(|head| head.mark.as_ref()) }
    pub fn loaded_generation(&self) -> Option<PortableId> { self.loaded.as_ref().map(|loaded| loaded.id) }
    pub async fn checkpoint(&mut self,capture:&super::session::EditorCapture,metadata:super::session::SessionMetadata,cancelled:&AtomicBool)->Result<PortableId,String> {
        self.checkpoint_within(capture,metadata,checkpoint_bounds(),None,(false,false),cancelled).await
    }
    pub async fn checkpoint_protected(&mut self,capture:&super::session::EditorCapture,metadata:super::session::SessionMetadata,cancelled:&AtomicBool)->Result<PortableId,String> {
        self.checkpoint_within(capture,metadata,checkpoint_bounds(),None,(true,false),cancelled).await
    }
    pub async fn checkpoint_marked(&mut self,capture:&super::session::EditorCapture,metadata:super::session::SessionMetadata,mark:HeadMark,cancelled:&AtomicBool)->Result<PortableId,String> {
        self.checkpoint_within(capture,metadata,checkpoint_bounds(),Some(mark),(true,true),cancelled).await
    }
    pub async fn checkpoint_whole(&mut self,capture:&super::session::EditorCapture,metadata:super::session::SessionMetadata,cancelled:&AtomicBool)->Result<PortableId,String> {
        self.checkpoint_within(capture,metadata,checkpoint_bounds(),None,(true,true),cancelled).await
    }
    async fn checkpoint_within(&mut self,capture:&super::session::EditorCapture,metadata:super::session::SessionMetadata,(bound,node_bound):(u64,usize),mark:Option<HeadMark>,(both,all_steps):(bool,bool),cancelled:&AtomicBool)->Result<PortableId,String> {
        let memory=capture.artwork().memory.as_ref().map(|memory|memory.weak());
        let key=CheckpointKey::of(capture);let profiles=metadata.profiles.clone();let meta_value=metadata.value.clone();
        let result=async {
        capture.validate_identity()?;let tiles=capture.retained_tiles();tiles.check_integrity()?;self.refresh_head().await?;
        if let Some(published)=&self.published_capture && published.key==key && self.loaded_generation()==Some(published.generation) && self.generation()==Some(published.generation)
            && same_profiles(&published.profiles,&metadata.profiles) {
            let fits=published.whole;
            if all_steps && !fits {return Err(STEPS_CUT.into());}
            if let Some(mark)=mark.clone() && !self.unflushed && published.metadata==meta_value {
                let current=self.head.clone().unwrap();
                let id=current.current.id;
                let marked=Head {mark:Some(mark),..current.clone()};
                self.publish_head(self.sequence,Some(current),marked,true).await?;
                return Ok((id,fits));
            }
            let generation=self.head.as_ref().unwrap().current.clone();
            let bytes=self.generation_metadata(&generation,ProjectLimits::default().metadata_bytes).await?;
            let metadata=update_session_metadata(&bytes,&metadata.value)?;
            let roots=self.generation_roots.get(&generation.id).ok_or("Missing published generation roots")?.1.clone();
            let programs=self.programs.get(&generation.id).cloned().unwrap_or_default();
            tiles.check_integrity()?;return self.publish_packed(metadata,roots,&programs,mark,both,cancelled).await.map(|generation|(generation,fits));
        }
        for blob in capture.retained_tiles().await_blobs().await? {if blob.compressed.needs_preparation() {blob.read_compressed().await?;}}
        let draft=super::session::SessionDraft::capture(capture,metadata,bound.saturating_sub(GENERATION_ENVELOPE_BYTES),node_bound.saturating_sub(GENERATION_ENVELOPE_NODES),cancelled)?;
        let fits=draft.whole;if all_steps && !fits {return Err(STEPS_CUT.into());}
        let mut inputs=draft.inventory.entries.values().map(|entry|StoreInput::entry(entry,cancelled)).collect::<Result<Vec<_>,_>>()?;
        for opaque in &draft.opaque {inputs.push(StoreInput::opaque(opaque.clone())?);}
        let order=draft.spatial_order();
        inputs.sort_by_key(|input|order.get(&input.id).copied().unwrap_or((usize::MAX,0,0)));
        let stored=self.store_inputs(inputs,cancelled).await?;
        let extents=self.pack_extents(&stored.ids).await?;
        let records=stored.ids.iter().map(|id|&self.index[id]).collect::<Vec<_>>();
        let programs=draft.trusted_programs.clone();
        let metadata=draft.packed_metadata(&records,&extents)?;
        let roots=GenerationRoots {identities:stored.ids.iter().copied().collect(),packs:extents.into_keys().collect(),..Default::default()};
        tiles.check_integrity()?;
        let generation=self.publish_packed(metadata,roots,&programs,mark,both,cancelled).await?;
        stored.commit()?;Ok((generation,fits))
        }.await;
        if let Ok((generation,whole))=result {self.published_capture=Some(PublishedCapture {key,profiles,metadata:meta_value,generation,whole});}
        if let Some(owner)=memory.and_then(|owner|owner.upgrade()) {owner.refresh();}
        result.map(|(generation,_)|generation)
    }

    fn resource_values(&self,ids:&[PortableId])->Result<Vec<serde_json::Value>,String> {
        ids.iter().map(|id|serde_json::to_value(&self.index[id]).map_err(|error|error.to_string())).collect()
    }
    async fn pack_extents(&self,ids:&[PortableId])->Result<BTreeMap<PortableId,u64>,String> {
        let mut extents=BTreeMap::new();
        for id in ids {
            let location=self.index.get(id).ok_or("Missing durable resource index")?.location.range();let pack=location.pack.id;
            let extent=location.pack.extent.load(Ordering::Acquire);
            if let std::collections::btree_map::Entry::Vacant(entry) = extents.entry(pack) {
                if location.pack.file.len().await?<extent {return Err(PACK_CUT.into());}
                entry.insert(extent);
            }
        }Ok(extents)
    }
    async fn publish_packed(&mut self,metadata:Vec<u8>,roots:GenerationRoots,programs:&super::TrustedPrograms,mark:Option<HeadMark>,both:bool,cancelled:&AtomicBool)->Result<PortableId,String> {
        check_cancelled(cancelled)?;self.validate_layout().await?;self.refresh_head().await?;
        if io::marker(&*self._owner.io,".retired").await? {return Err("This drawing's session copy was retired".into());}
        super::admit_json(&metadata,ProjectLimits::default().metadata_bytes.min(usize::MAX as u64) as usize).map_err(|error|error.to_string())?;
        let paired=both || mark.is_some();let slots=if paired {2}else {1};
        let mut reservation=super::storage_budget::reserve(&*self._owner.io,metadata.len() as u64+slots*head::SLOT_BYTES as u64).await?;
        let generation=PortableId::random();
        let created=io::create(&*self._owner.io,&format!("generations/{generation}.json"),&metadata,cancelled).await;
        reservation.written(metadata.len() as u64)?;created?;
        let reference=Generation::new(generation,&metadata);
        let head=Head {current:reference.clone(),previous:self.loaded.clone().or_else(||self.head.as_ref().map(|head|head.current.clone())),mark};
        check_cancelled(cancelled)?;
        let published=self.publish_head(self.sequence,self.head.clone(),head.clone(),paired).await;
        reservation.written(slots*head::SLOT_BYTES as u64)?;
        if self.head.as_ref()==Some(&head) {
            self.generation_roots.insert(generation,(reference.clone(),roots));
            if published.is_ok() {self.loaded=Some(reference);}
            self.programs.insert(generation,programs.clone());
            let previous=self.head.as_ref().and_then(|head|head.previous.as_ref()).map(|previous|previous.id);
            self.programs.retain(|id,_|*id==generation || Some(*id)==previous);
        }
        published?;
        self.collect_garbage().await?;Ok(generation)
    }
    async fn publish_head(&mut self,base:u64,fallback:Option<Head>,head:Head,paired:bool)->Result<u64,String> {
        if paired {super::storage_budget::remove(&*self._owner.io,".retiring").await?;}
        self.unflushed=true;
        let first=match head::publish(&*self._owner.io,base,&head).await {
            Ok(sequence)=>sequence,
            Err(error)=>{
                if head::read(&*self._owner.io).await.ok().flatten().is_some_and(|cur|cur.sequence>base && cur.head==head) {
                    if self.compaction_fallback.is_none() {self.compaction_fallback=fallback;}
                    self.head=Some(head);
                }
                return Err(error);
            }
        };
        self.head=Some(head.clone());self.sequence=first;
        if paired {
            if self.compaction_fallback.is_none() {self.compaction_fallback=fallback;}
            self.sequence=head::publish(&*self._owner.io,first,&head).await?;
        }
        self.compaction_fallback=None;self.unflushed=false;Ok(self.sequence)
    }
    async fn store_inputs(&mut self,inputs:Vec<StoreInput>,cancelled:&AtomicBool)->Result<StoredInputs,String> {
        self.seal_compaction_output();
        self.validate_layout().await?;
        if io::marker(&*self._owner.io,".retired").await? {return Err("This drawing's session copy was retired".into());}
        let mut verified=BTreeMap::new();let mut stale=BTreeMap::new();
        let mut owners=BTreeSet::new();let mut ids=BTreeSet::new();let mut bytes=0u64;
        for input in &inputs {
            check_cancelled(cancelled)?;
            let missing=stale.contains_key(&input.id) || match self.existing(input)? {
                Existing::Match(_)=>false,
                Existing::Verify(location)=>match self.reusable(&location,input,cancelled).await? {
                    Some(location)=>{verified.insert((input.id,input.owner_key()),location);false}
                    None=>{stale.insert(input.id,input.owner_key());true}
                },
                Existing::Missing=>true,
            };
            if missing && owners.insert(input.owner_key()) && ids.insert(input.id) {
                bytes=bytes.checked_add(input.length.max(1)).ok_or("Drawing storage size overflow")?;
            }
        }
        let reservation=if bytes==0 {None}else {Some(super::storage_budget::reserve(&*self._owner.io,bytes).await?)};
        let mut stored=StoredInputs {ids:Vec::with_capacity(inputs.len()),bindings:Vec::new(),reservation};
        let mut seen_ids=BTreeSet::new();
        let mut pending=Vec::new();let mut pending_ids=BTreeSet::new();let mut bytes=0u64;
        for input in inputs {
            check_cancelled(cancelled)?;
            if pending_ids.contains(&input.id) || bytes>0 && bytes+input.length>PACK_BYTES {
                self.append_inputs(std::mem::take(&mut pending),cancelled,&mut stored).await?;
                pending_ids.clear();bytes=0;
            }
            let id=input.id;
            let key=(id,input.owner_key());
            let location=if let Some(location)=verified.get(&key) {Some(location.clone())}
                else if stale.get(&id)==Some(&key.1) {stale.remove(&id);None}
                else {match self.existing(&input)? {
                    Existing::Match(location)=>Some(location),
                    Existing::Verify(location)=>self.reusable(&location,&input,cancelled).await?,
                    Existing::Missing=>None,
                }};
            match location {
                Some(location)=>self.remember(input,location,&mut stored)?,
                None if seen_ids.contains(&id)=>return Err("Conflicting immutable recovery resource bytes".into()),
                None=>{bytes=bytes.saturating_add(input.length);pending_ids.insert(id);pending.push(input);},
            }
            if seen_ids.insert(id) {stored.ids.push(id);}
        }
        if !pending.is_empty() {self.append_inputs(pending,cancelled,&mut stored).await?;}
        Ok(stored)
    }
    fn packed(&self,entry:&IndexedResource)->bool {self._owner.keeps(&entry.location.range().pack)}
    fn own_location(&self,input:&StoreInput)->Result<Option<Arc<StoreLocation>>,String> {
        let Payload::Tile(tile)=&input.payload else {return Ok(None);};
        tile.compressed.healthy()?;Ok(tile.compressed.location()?.filter(|location|self._owner.keeps(&location.range().pack)))
    }
    async fn reusable(&mut self,location:&Arc<StoreLocation>,input:&StoreInput,cancelled:&AtomicBool)->Result<Option<Arc<StoreLocation>>,String> {
        if let Some(own)=self.own_location(input)? {return Ok(Some(if own.verify().await.is_ok() {own}else {location.clone()}));}
        if same_bytes(location,input,cancelled).await? {return Ok(Some(location.clone()));}
        if self.append.is_some_and(|(pack,_)|pack==location.range().pack.id) {self.append=None;}
        Ok(None)
    }
    fn existing(&self,input:&StoreInput)->Result<Existing,String> {
        let own=self.own_location(input)?;
        if let Some(entry)=self.index.get(&input.id).filter(|entry|self.packed(entry) && entry.location.descriptor==input.descriptor) {
            let same=own.is_some_and(|own|Arc::ptr_eq(&own,&entry.location)) || entry.owned_by(input);
            return Ok(if same {Existing::Match(entry.location.clone())}else {Existing::Verify(entry.location.clone())});
        }
        if let Some(own)=own {return Ok(Existing::Match(own));}
        let key=input.owner_key();
        if let Some(entry)=self.by_owner.get(&key).and_then(|id|self.index.get(id))
            && self.packed(entry) && entry.owned_by(input) {
            if entry.location.descriptor!=input.descriptor {return Err("Conflicting aliased resource descriptors".into());}
            return Ok(Existing::Match(entry.location.clone()));
        }
        Ok(Existing::Missing)
    }
    async fn append_inputs(&mut self,inputs:Vec<StoreInput>,cancelled:&AtomicBool,stored:&mut StoredInputs)->Result<(),String> {
        use super::store_io::FileAccess;
        let mut first=0;let mut aliases=BTreeMap::<(u8,usize),(PortableId,u64,[u8;32])>::new();
        while first<inputs.len() {
            if aliases.contains_key(&inputs[first].owner_key()) {
                let Existing::Match(location)=self.existing(&inputs[first])? else {return Err("Missing aliased recovery location".into());};
                self.remember(inputs[first].clone(),location,stored)?;first+=1;continue;
            }
            let target=if let Some((id,extent))=self.append {
                let file=self._owner.io.open(&format!("packs/{id}.bin"),FileAccess::Read).await?;
                let length=file.len().await?;
                if length<extent {return Err(PACK_CUT.into());}
                length.checked_add(inputs[first].length.max(1)).filter(|end|*end<=PACK_BYTES).map(|_|(id,length))
            }else {None};
            let (pack,start)=target.unwrap_or_else(||(PortableId::random(),0));
            let mut length=0u64;let mut last=first;
            let mut offsets=Vec::new();
            while last<inputs.len() {
                let input=&inputs[last];let key=input.owner_key();let alias=aliases.get(&key).copied();
                let (input_pack,offset)=if let Some((pack,offset,descriptor))=alias {
                    if descriptor!=input.descriptor {return Err("Conflicting aliased resource descriptors".into());}(pack,offset)
                }else {
                    if last>first && start.saturating_add(length).saturating_add(input.length)>PACK_BYTES {break;}
                    let offset=start+length;length=length.checked_add(input.length.max(1)).ok_or("Recovery pack length overflow")?;
                    aliases.insert(key,(pack,offset,input.descriptor));(pack,offset)
                };
                offsets.push((input_pack,offset,alias.is_none()));last+=1;
            }
            let file=self._owner.io.open(&format!("packs/{pack}.bin"),if target.is_some() {FileAccess::Write}else {FileAccess::Create}).await?;
            let written=async {for (input,&(_,offset,physical)) in inputs[first..last].iter().zip(&offsets) {
                if !physical {continue;}
                write_payload(&*file,offset,input,cancelled).await?;
                if input.length==0 {file.write_at(offset,&[0]).await?;}
            }file.flush().await?;check_cancelled(cancelled)}.await;
            let growth=file.len().await.unwrap_or(start.saturating_add(length)).saturating_sub(start).min(length);
            stored.reservation.as_mut().unwrap().written(growth)?;written?;
            let extent=start.checked_add(length).ok_or("Recovery pack extent overflow")?;
            let owner=self.pack(pack,extent).await?;let source=owner.source(&self.reads);let mut shared=BTreeMap::new();
            for (input,&(input_pack,offset,_)) in inputs[first..last].iter().zip(&offsets) {
                let location=if input_pack==pack {shared.entry(offset).or_insert_with(||Arc::new(StoreLocation::new(owner.clone(),source.clone(),offset,input.length,input.crc,input.descriptor))).clone()}
                    else {match self.existing(input)? {Existing::Match(location)=>location,_=>return Err("Missing aliased recovery location".into())}};
                self.remember(input.clone(),location,stored)?;
            }
            self.append=Some((pack,extent));first=last;
        }Ok(())
    }
    fn remember(&mut self,input:StoreInput,mut location:Arc<StoreLocation>,stored:&mut StoredInputs)->Result<(),String> {
        if let Some(loose)=self.index.get(&input.id).filter(|entry|!self.packed(entry) && entry.location.descriptor==location.descriptor) {
            *loose.location.range.lock().unwrap()=location.range();location=loose.location.clone();
        }
        if let Payload::Tile(tile)=&input.payload && tile.compressed.needs_store()? {stored.bindings.push((tile.clone(),location.clone()));}
        self.by_owner.insert(input.owner_key(),input.id);
        match self.index.get_mut(&input.id) {
            Some(entry) if Arc::ptr_eq(&entry.location,&location)=>{
                entry.owners.retain(|owner|owner.strong_count()!=0);
                if !entry.owners.iter().any(|owner|std::sync::Weak::ptr_eq(owner,&input.owner)) {entry.owners.push(input.owner);}
            }
            _=>{self.index.insert(input.id,IndexedResource {record:input.record,location,owners:vec![input.owner]});}
        }
        Ok(())
    }
    pub async fn copy_package_step(&mut self,copy:&mut PackageCopy,cancelled:&AtomicBool,priority:CopyPriority,activity:&CompactionActivity)->Result<(),String> {
        let epoch=activity.revision();
        let interrupted=||priority!=CopyPriority::Required && activity.revision()!=epoch;
        let _permit=match priority {
            CopyPriority::Required=>None,
            _=>match activity.chunk(priority==CopyPriority::Checkpoint) {None=>return Ok(()),permit=>permit},
        };
        self.copy_package_ready(copy,cancelled,interrupted).await
    }
    async fn copy_package_ready(&mut self,copy:&mut PackageCopy,cancelled:&AtomicBool,interrupted:impl Fn()->bool)->Result<(),String> {
        let mut bytes=0;let mut next=copy.next;let mut inputs=Vec::new();
        while let Some(blob)=copy.tiles.get(next) {
            if interrupted() {break;}
            if !blob.compressed.needs_store()? {next+=1;continue;}
            let bound=if blob.compressed.needs_preparation() {crate::raster::TileBlob::max_compressed_len(blob.descriptor).ok_or("Invalid package tile descriptor")?}
                else {blob.compressed_len()} as u64;
            if bytes>0 && bytes+bound>compaction::CHUNK_BYTES {break;}
            if blob.compressed.needs_preparation() {blob.read_compressed().await?;}
            let entry=super::resources::ResourceEntry {kind:"capy.raster-tile/1",data:super::resources::encode_descriptor(blob.descriptor)?,raw_encoding:"capy.lz4-tile/1",payload:Payload::Tile(blob.clone())};
            inputs.push(StoreInput::entry(&entry,cancelled)?);bytes+=bound;next+=1;
        }
        if interrupted() {return Ok(());}
        if !inputs.is_empty() {self.store_inputs(inputs,cancelled).await?.commit()?;}
        copy.next=next;Ok(())
    }
    pub async fn make_durable(&mut self,tiles:&crate::raster_storage::RetainedTiles,cancelled:&AtomicBool)->Result<usize,String> {
        let before=tiles.resident_bytes();
        let mut inputs=Vec::new();
        for blob in tiles.await_blobs().await? {
            if !blob.compressed.needs_pressure_store()? {continue;}
            if blob.compressed.needs_preparation() {blob.read_compressed().await?;}
            let entry=super::resources::ResourceEntry {kind:"capy.raster-tile/1",data:super::resources::encode_descriptor(blob.descriptor)?,raw_encoding:"capy.lz4-tile/1",payload:Payload::Tile(blob)};
            inputs.push(StoreInput::entry(&entry,cancelled)?);
        }
        let result=match self.store_inputs(inputs,cancelled).await {Ok(stored)=>stored.commit(),Err(error)=>Err(error)};
        let released=before.saturating_sub(tiles.resident_bytes());
        if released>0 && let Some(owner)=tiles.owner.as_ref().and_then(Weak::upgrade) {owner.refresh();}
        result.map(|_|released)
    }
    pub async fn import_generation(&mut self,expected:Option<PortableId>,metadata:&[u8],resources:BTreeMap<PortableId,ImmutableBacking>,cancelled:&AtomicBool)->Result<PortableId,ImportFailure> {
        self.refresh_head().await.map_err(ImportFailure::Io)?;
        if self.head.as_ref().map(|head|head.current.id)!=expected {return Err(ImportFailure::Changed);}
        let limits=ProjectLimits::for_import();
        if self.index.is_empty() && let Some(head)=self.head.clone() {
            let mut damage=None;let mut loaded=false;
            for generation in std::iter::once(head.current).chain(head.previous) {
                check_cancelled(cancelled).map_err(ImportFailure::Io)?;
                match self.index_generation(&generation,limits,cancelled).await {
                    Ok(())=>{self.loaded=Some(generation);loaded=true;break;}
                    Err(failure)=>{damage.get_or_insert(failure.damage()?);}
                }
            }
            if !loaded {return Err(ImportFailure::Invalid(damage.unwrap()));}
        }
        let mut metadata=super::parse_json(metadata,limits.metadata_bytes.min(usize::MAX as u64) as usize).map_err(|error|ImportFailure::from(super::session::OpenFailure::from(error)))?;
        let index=resource_index(&metadata,limits)?;
        if index.len()!=resources.len() {return Err(ImportFailure::Invalid("Incomplete imported session resources".into()));}
        let mut inputs=Vec::with_capacity(index.len());
        for record in metadata["resources"].as_array().unwrap() {
            let id=super::session::identity(record).map_err(ImportFailure::Invalid)?;let resource=&index[&id];
            let backing=resources.get(&id).ok_or_else(||ImportFailure::Invalid("Missing imported resource".into()))?.clone();
            if backing.byte_len()!=resource.length {return Err(ImportFailure::Invalid("Imported resource length disagrees with its descriptor".into()));}
            let owner=backing.weak_owner();
            let opaque=Arc::new(crate::authored::OpaqueResource::from_record(id,record,backing,0,resource.length,resource.crc).map_err(ImportFailure::Invalid)?);
            let mut input=StoreInput::opaque(opaque).map_err(ImportFailure::Invalid)?;input.owner=owner;inputs.push(input);
        }
        let stored=self.store_inputs(inputs,cancelled).await.map_err(super::session::OpenFailure::read)?;
        let extents=self.pack_extents(&stored.ids).await.map_err(ImportFailure::Io)?;
        metadata["resources"]=serde_json::to_value(self.resource_values(&stored.ids).map_err(ImportFailure::Invalid)?).map_err(|error|ImportFailure::Invalid(error.to_string()))?;
        let metadata=serde_json::to_vec(&PackedGeneration {format:"capy.session.packed".into(),version:2,session:metadata,extents:extents.clone()}).map_err(|error|ImportFailure::Invalid(error.to_string()))?;
        let roots=GenerationRoots {identities:stored.ids.iter().copied().collect(),packs:extents.into_keys().collect(),..Default::default()};
        let generation=self.publish_packed(metadata,roots,&super::TrustedPrograms::default(),None,false,cancelled).await.map_err(ImportFailure::Io)?;
        stored.commit().map_err(ImportFailure::Io)?;Ok(generation)
    }
    fn recover_append(&mut self,extents:&BTreeMap<PortableId,u64>) {
        self.append=extents.iter().find(|(_,extent)|**extent<PACK_BYTES).map(|(&id,&extent)|(id,extent));
    }
    async fn open_pack(&self,id:PortableId,loose:bool)->Result<(Arc<Pack>,u64),super::session::OpenFailure> {
        use super::{session::OpenFailure,store_io::FileAccess};
        let io=&self._owner.io;let leaf=format!("{id}.bin");
        let (directory,list)=if loose {("resources",&self._owner.loose)}else {("packs",&self._owner.packs)};
        let opened=async {
            let listed=list.lock().map_err(|_|"Recovery pack lock failed")?.get(&id).and_then(Weak::upgrade);
            let pack=if let Some(pack)=listed {pack}else {
                let name=format!("{directory}/{leaf}");
                let file=if loose {io.open_per_read(&name).await?}else {io.open(&name,FileAccess::Read).await?};
                let pack=Arc::new(Pack::new(id,file,self._owner.clone()));
                list.lock().map_err(|_|"Recovery pack lock failed")?.insert(id,Arc::downgrade(&pack));pack
            };
            let length=pack.file.len().await?;pack.extent.fetch_max(length,Ordering::Release);Ok::<_,String>((pack,length))
        }.await;
        match opened {
            Ok(opened)=>Ok(opened),
            Err(error)=>Err(if io.list(directory).await.map_err(OpenFailure::Io)?.iter().any(|entry|entry.name==leaf) {OpenFailure::Io(error)}else {OpenFailure::Invalid(error)}),
        }
    }
    async fn pack(&mut self,id:PortableId,extent:u64)->Result<Arc<Pack>,super::session::OpenFailure> {
        let (pack,length)=self.open_pack(id,false).await?;
        if length<extent {return Err(PACK_CUT.into());}
        Ok(pack)
    }

    pub async fn load(&mut self,limits:ProjectLimits,cancelled:&AtomicBool)->Result<Option<OpenSession>,Refusal> {
        self.load_with_budget(limits,cancelled,crate::MemoryBudget::process()).await
    }
    pub async fn load_with_budget(&mut self,limits:ProjectLimits,cancelled:&AtomicBool,budget:crate::MemoryBudget)->Result<Option<OpenSession>,Refusal> {
        self.load_checked(limits,cancelled,budget,|_|Ok(())).await
    }
    pub async fn load_checked(&mut self,limits:ProjectLimits,cancelled:&AtomicBool,budget:crate::MemoryBudget,check:SessionCheck)->Result<Option<OpenSession>,Refusal> {
        let Some(reading)=self.read(limits,cancelled,budget,check).await? else {return Ok(None);};
        if let Some(refusal)=reading.refusal {return Err(refusal);}
        self.index_resources(&reading.stored,&reading.resources)?;self.recover_append(&reading.stored.extents);
        self.loaded=Some(reading.generation);
        Ok(Some(reading.session))
    }
    pub async fn copy(&mut self,agreed:&CopyOffer,limits:ProjectLimits,cancelled:&AtomicBool,budget:crate::MemoryBudget,check:SessionCheck)->Result<OpenSession,Refusal> {
        let reading=self.read(limits,cancelled,budget,check).await?.ok_or("Recovery generation is missing")?;
        match reading.refusal {
            Some(refusal) if !reading.offer.honors(agreed)=>Err(refusal),
            _=>Ok(reading.session),
        }
    }
    async fn read(&mut self,limits:ProjectLimits,cancelled:&AtomicBool,budget:crate::MemoryBudget,check:SessionCheck)->Result<Option<Reading>,Refusal> {
        check_cancelled(cancelled)?;
        self.validate_layout().await?;
        if io::marker(&*self._owner.io,".retired").await? {return Err("This drawing was closed and its session copy was retired".into());}
        self.refresh_head().await?;
        let Some(Head {current,previous,..})=self.head.clone() else {return Ok(None);};
        let newest=[Part::Whole,Part::Picture].map(|part|(current.clone(),false,part));
        let older=previous.into_iter().flat_map(|previous|[Part::Whole,Part::Picture].map(|part|(previous.clone(),true,part)));
        let mut damage=None;
        for (generation,older,part) in newest.into_iter().chain(older).chain([(current,false,Part::Readable)]) {
            match self.read_generation(&generation,part,limits,cancelled,budget.clone(),check).await {
                Ok(mut reading)=>{
                    (reading.offer.older,reading.offer.damaged)=(older,damage.is_some());
                    if damage.is_some() || !reading.offer.whole() {
                        reading.refusal=Some(Refusal {cause:damage.unwrap_or_else(||crate::MEMORY_BUDGET_EXCEEDED.into()),copy:Some(reading.offer)});
                    }
                    return Ok(Some(reading));
                }
                Err(super::session::OpenFailure::MemoryBudgetExceeded|super::session::OpenFailure::Uncovered) if part==Part::Whole=>{}
                Err(failure)=>{check_cancelled(cancelled)?;damage.get_or_insert(failure.damage()?);}
            }
        }
        Err(damage.unwrap().into())
    }

    async fn generation_metadata(&self,generation:&Generation,limit:u64)->Result<Vec<u8>,super::session::OpenFailure> {
        let bytes=io::read_optional(&*self._owner.io,&format!("generations/{}.json",generation.id),limit).await.map_err(super::session::OpenFailure::Io)?.ok_or("Recovery generation is missing")?;
        if Generation::new(generation.id,&bytes)!=*generation {return Err("Recovery generation checksum failed".into());}Ok(bytes)
    }
    async fn index_generation(&mut self,generation:&Generation,limits:ProjectLimits,cancelled:&AtomicBool)->Result<(),super::session::OpenFailure> {
        let stored=StoredGeneration::parse(&self.generation_metadata(generation,limits.metadata_bytes).await?,limits)?;
        self.index_stored(&stored,cancelled).await?;self.recover_append(&stored.extents);Ok(())
    }
    async fn index_stored(&mut self,stored:&StoredGeneration,cancelled:&AtomicBool)->Result<(),super::session::OpenFailure> {
        let resources=self.locate(stored,false,cancelled).await?;
        Ok(self.index_resources(stored,&resources)?)
    }
    fn index_resources(&mut self,stored:&StoredGeneration,resources:&StoreResources)->Result<(),String> {
        for record in stored.session["resources"].as_array().unwrap() {
            let record=StoredRecord::parse(record.clone())?;let location=resources.locations[&record.id].clone();
            self.index.entry(record.id).or_insert_with(||IndexedResource {record,location,owners:Vec::new()});
        }
        Ok(())
    }
    async fn locate(&self,stored:&StoredGeneration,blank:bool,cancelled:&AtomicBool)->Result<StoreResources,super::session::OpenFailure> {
        let mut resources=StoreResources::default();let mut packs=BTreeMap::new();
        for value in stored.session["resources"].as_array().unwrap() {
            check_cancelled(cancelled)?;
            let id=super::session::identity(value)?;let record=&stored.records[&id];
            let blank=blank && value["type"]=="capy.raster-tile/1";
            let location=async {
                let location=self.location(id,record,&mut packs).await?;
                if blank {location.verify().await.map_err(super::session::OpenFailure::read)?;}
                Ok(location)
            }.await;
            match location {
                Ok(location)=>{
                    let pack=location.range().pack.clone();resources.extents.insert(pack.id,pack.extent.load(Ordering::Acquire));
                    resources.locations.insert(id,location);
                }
                Err(super::session::OpenFailure::Invalid(_)) if blank=>{resources.extents.insert(id,record.length);resources.unreadable.insert(id);}
                Err(failure)=>return Err(failure),
            }
        }
        Ok(resources)
    }
    async fn location(&self,id:PortableId,record:&ResourceRecord,packs:&mut BTreeMap<PortableId,(Arc<Pack>,u64)>)->Result<Arc<StoreLocation>,super::session::OpenFailure> {
        let known=self.index.get(&id).map(|entry|entry.location.clone()).filter(|known|known.descriptor==record.descriptor);
        let (pack,offset,known)=if let Some(id)=record.pack {
            let (pack,length)=match packs.get(&id) {
                Some(opened)=>opened.clone(),
                None=>{let opened=self.open_pack(id,false).await?;packs.insert(id,opened.clone());opened}
            };
            if record.offset+record.length>length {return Err(PACK_CUT.into());}
            (pack,record.offset,known.filter(|known|{let at=known.range();(at.pack.id,at.offset)==(id,record.offset)}))
        }else {
            let (pack,length)=self.open_pack(id,true).await?;
            if length!=record.length {return Err("Recovery resource length changed".into());}
            (pack,0,known)
        };
        Ok(known.unwrap_or_else(||{let source=pack.source(&self.reads);Arc::new(StoreLocation::new(pack,source,offset,record.length,record.crc,record.descriptor))}))
    }
    async fn read_generation(&self,generation:&Generation,part:Part,limits:ProjectLimits,cancelled:&AtomicBool,budget:crate::MemoryBudget,check:SessionCheck)->Result<Reading,super::session::OpenFailure> {
        let mut stored=StoredGeneration::parse(&self.generation_metadata(generation,limits.metadata_bytes).await?,limits)?;
        let [undo,redo]=["undo","redo"].map(|steps|stored.session[steps].as_array().map_or(0,Vec::len));
        if part!=Part::Whole {stored.session=super::session::picture_alone(stored.session)?;}
        let mut resources=self.locate(&stored,part==Part::Readable,cancelled).await?;
        resources.prepare(&stored.session,&budget,cancelled).await?;
        let programs=self.programs.get(&generation.id).cloned().unwrap_or_default();
        let metadata=serde_json::to_vec(&stored.session).map_err(|error|error.to_string())?;
        let super::session::RestoredSession {session,locked}=super::session::open_stored_parts(&metadata,&resources,limits,cancelled,&programs,budget).await?;
        resources.verify_pending().await.map_err(super::session::OpenFailure::read)?;
        verify_pages(&session.editor.retained_tiles(),cancelled).await.map_err(super::session::OpenFailure::read)?;
        check(&session)?;
        let offer=CopyOffer {undo:Steps {kept:session.editor.undo_len(),total:undo},redo:Steps {kept:session.editor.redo_len(),total:redo},blank:resources.unreadable.len(),locked,..Default::default()};
        Ok(Reading {generation:generation.clone(),stored,resources,session,offer,refusal:None})
    }

    pub async fn retire(&mut self)->Result<(),String> {
        self.validate_layout().await?;
        if !io::marker(&*self._owner.io,".retired").await? {io::create(&*self._owner.io,".retired",b"",&AtomicBool::new(false)).await?;}
        for name in [".retiring","head.0","head.1","head.json",PREVIEW_FILE] {super::storage_budget::remove(&*self._owner.io,name).await?;}
        self.head=None;self.loaded=None;self.programs.clear();self.compaction=None;self.compaction_fallback=None;self.compaction_refusal=None;self.unflushed=false;self.collect_garbage().await
    }
    async fn mark_head(&mut self,mark:HeadMark)->Result<Option<head::HeadRead>,String> {
        self.validate_layout().await?;
        let (head,seq)=match head::read_or_legacy_checked(&*self._owner.io).await? {head::HeadRead::Ready(Some(head),seq)=>(head,seq),unreadable=>return Ok(Some(unreadable))};
        let base=if self.head.is_some() {self.sequence}
            else if seq>0 && head::flush(&*self._owner.io,seq).await.is_err() {seq-1}
            else {seq};
        let marked=Head {mark:Some(mark),..head.clone()};
        self.publish_head(base,Some(head),marked,true).await?;Ok(None)
    }
    pub async fn mark_discarded(&mut self,at_ms:u64)->Result<DiscardMark,String> {
        if io::marker(&*self._owner.io,".retired").await? {return Ok(DiscardMark::NoHead);}
        if self.mark_head(HeadMark::Discarded {at_ms}).await?.is_none() {return Ok(DiscardMark::Written);}
        self.withdraw_retirement().await?;Ok(DiscardMark::NoHead)
    }
    pub async fn describe(&mut self)->Result<(serde_json::Value,Option<[u32;2]>),String> {
        self.refresh_head().await?;
        let head=self.head.as_ref().ok_or("Recovery generation is missing")?;let limits=ProjectLimits::default();
        let bytes=self.generation_metadata(&head.current,limits.metadata_bytes).await.map_err(|error|error.message())?;
        let mut session=StoredGeneration::parse(&bytes,limits).map_err(|error|error.message())?.session;
        let size=session["objects"].as_array().into_iter().flatten().map(|object|&object["record"]).find(|record|record["id"]==session["root"]["ref"])
            .and_then(|record|serde_json::from_value(record["data"]["size"].clone()).ok());
        Ok((session["metadata"].take(),size))
    }
    pub async fn write_preview(&self,preview:&super::preview::Preview,cancelled:&AtomicBool)->Result<(),String> {
        check_cancelled(cancelled)?;self.validate_layout().await?;
        if io::marker(&*self._owner.io,".retired").await? {return Err("This drawing's session copy was retired".into());}
        let bytes=preview.encoded();
        let mut reservation=super::storage_budget::reserve(&*self._owner.io,bytes.len() as u64).await?;
        super::storage_budget::remove(&*self._owner.io,PREVIEW_FILE).await?;
        let written=io::create(&*self._owner.io,PREVIEW_FILE,bytes,cancelled).await;
        if written.is_ok() {reservation.written(bytes.len() as u64)?;} else {let _=super::storage_budget::remove(&*self._owner.io,PREVIEW_FILE).await;}
        written
    }
    pub async fn read_preview(&self)->Result<Option<super::preview::Preview>,String> {
        match io::read_optional(&*self._owner.io,PREVIEW_FILE,super::preview::MAX_PREVIEW_BYTES as u64).await {
            Ok(Some(bytes))=>Ok(super::preview::Preview::decode(bytes.into()).ok()),
            Ok(None)=>Ok(None),
            Err(error) if error=="Drawing store member exceeds admission"=>Ok(None),
            Err(error)=>Err(error),
        }
    }
    pub async fn stored_bytes(&self)->Result<u64,String> {
        let mut bytes=0;
        for folder in ["generations","packs","resources"] {
            for entry in self._owner.io.list(folder).await? {bytes+=self._owner.io.open(&format!("{folder}/{}",entry.name),super::store_io::FileAccess::Read).await?.len().await?;}
        }Ok(bytes)
    }
    pub async fn mark_unneeded(&mut self)->Result<(),String> {
        if io::marker(&*self._owner.io,".retired").await? {return Ok(());}
        match self.mark_head(HeadMark::Unneeded).await? {
            None=>Ok(()),
            Some(head::HeadRead::Ready(..)) if !holds_generation(&*self._owner.io).await?=>Ok(()),
            Some(_)=>{
                if !io::marker(&*self._owner.io,".retiring").await? {io::create(&*self._owner.io,".retiring",b"retiring\n",&AtomicBool::new(false)).await?;}
                Ok(())
            }
        }
    }
    pub async fn withdraw_retirement(&mut self)->Result<(),String> {
        super::storage_budget::remove(&*self._owner.io,".retiring").await
    }
    pub async fn collect_garbage(&mut self) -> Result<(), String> {
        self.validate_layout().await?;
        self.refresh_head().await?;
        if self.unflushed {return Ok(());}
        let roots=self.resource_roots().await?;self.collect_roots(roots).await
    }
    async fn resource_roots(&mut self)->Result<StoreRoots,String> {
        let mut roots=StoreRoots {generations:BTreeSet::new(),resources:BTreeSet::new(),packs:BTreeSet::new(),identities:BTreeSet::new()};
        for head in self.head.iter().chain(self.compaction_fallback.iter()).cloned() {
            for generation in std::iter::once(head.current).chain(head.previous) {
                if !roots.generations.insert(generation.id) {continue;}
                let metadata=self.generation_metadata(&generation,ProjectLimits::default().metadata_bytes).await?;
                if self.generation_roots.get(&generation.id).is_none_or(|(known,_)|*known!=generation) {
                    let stored=StoredGeneration::parse(&metadata,ProjectLimits::default())?;
                    self.generation_roots.insert(generation.id,(generation.clone(),stored.roots()));
                }
                let current=&self.generation_roots[&generation.id].1;
                roots.resources.extend(&current.resources);roots.packs.extend(&current.packs);roots.identities.extend(&current.identities);
            }
        }
        self.generation_roots.retain(|id,_|roots.generations.contains(id));Ok(roots)
    }
    fn retain_index(&mut self,identities:&BTreeSet<PortableId>) {
        let mut references=BTreeMap::new();
        for entry in self.index.values() {*references.entry(Arc::as_ptr(&entry.location)).or_insert(0usize)+=1;}
        self.index.retain(|id,entry| {
            entry.owners.retain(|owner|owner.strong_count()!=0);
            identities.contains(id) || !entry.owners.is_empty()
                || Arc::strong_count(&entry.location)>references[&Arc::as_ptr(&entry.location)]
        });
        self.by_owner.retain(|_,id|self.index.contains_key(id));
    }
    async fn collect_roots(&mut self,roots:StoreRoots)->Result<(),String> {
        let StoreRoots {generations,mut resources,mut packs,identities}=roots;
        self.retain_index(&identities);
        for (list,retained) in [(&self._owner.loose,&mut resources),(&self._owner.packs,&mut packs)] {
            for (&id,weak) in list.lock().map_err(|_|"Recovery pack lock failed")?.iter() {
                if weak.strong_count()!=0 {retained.insert(id);}
            }
        }
        if self.append.is_some_and(|(id,_)|!packs.contains(&id)) {self.append=None;}
        let terminal=io::marker(&*self._owner.io,".retired").await?;
        for (name,retained,suffix) in [("generations",&generations,".json"),("resources",&resources,".bin"),("packs",&packs,".bin")] {
            io::clean(&*self._owner.io,name,retained,suffix).await?;
            if terminal && retained.is_empty() && self._owner.io.list(name).await?.is_empty() {super::storage_budget::remove(&*self._owner.io,name).await?;}
        }
        io::clean(&*self._owner.io,"",&BTreeSet::new(),".unused").await?;
        for list in [&self._owner.loose,&self._owner.packs] {list.lock().map_err(|_|"Recovery pack lock failed")?.retain(|_,pack|pack.strong_count()!=0);}
        Ok(())
    }
    async fn validate_layout(&self)->Result<(),String> {self.layout_fault().await?.map_or(Ok(()),|fault|Err(fault.into()))}
    async fn layout_fault(&self)->Result<Option<&'static str>,String> {
        for entry in self._owner.io.list("").await? {
            if ["resources","packs","generations"].contains(&entry.name.as_str()) && !entry.directory {return Ok(Some("Invalid drawing session directory"));}
            if ["head.0","head.1","head.json",".retired",".retiring",".lock",PREVIEW_FILE].contains(&entry.name.as_str()) && entry.directory {return Ok(Some("Invalid drawing session member"));}
        }Ok(None)
    }
    async fn refresh_head(&mut self)->Result<(),String> {
        let (head,sequence)=head::read_or_legacy(&*self._owner.io).await?;
        if head!=self.head {self.loaded=None;self.head=head;}
        if !self.unflushed {self.sequence=sequence;}
        Ok(())
    }
}

#[derive(Clone)]
struct ResourceRecord { pack: Option<PortableId>, offset: u64, length: u64, crc: u32, descriptor: [u8; 32] }
fn resource_index(session: &serde_json::Value, limits: ProjectLimits) -> Result<BTreeMap<PortableId, ResourceRecord>, super::session::OpenFailure> {
    super::session::validate_format(session)?;
    let records = session["resources"].as_array().ok_or("Missing recovery resource inventory")?;
    if records.len() > 262_144 { return Err(super::session::OpenFailure::Unsupported("Recovery resource count exceeds admission limit".into())); }
    let mut ranges = BTreeMap::<(Option<PortableId>,u64), (u64, u32, [u8; 32])>::new();
    let mut output = BTreeMap::new();
    for record in records {
        let id: PortableId = record["id"].as_str().ok_or("Invalid recovery resource identity")?.parse().map_err(str::to_string)?;
        let pack=record["location"]["pack"].as_str().ok_or("Invalid recovery resource pack")?;
        let pack=(pack!="data/tiles-1.bin").then(||parse_pack(pack)).transpose()?;
        let offset = super::manifest::decimal_u64(&record["location"]["offset"])?;
        let length = super::manifest::decimal_u64(&record["bytes"])?;
        let checksum = record["crc32"].as_str().ok_or("Invalid recovery checksum")?;
        if checksum.len() != 8 || !checksum.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) { return Err("Invalid recovery checksum".into()); }
        let crc = u32::from_str_radix(checksum, 16).map_err(|e| e.to_string())?;
        let descriptor = resource_descriptor(record)?;
        if output.insert(id, ResourceRecord { pack, offset, length, crc, descriptor }).is_some() { return Err("Duplicate recovery resource identity".into()); }
        if length == 0 {
            if crc != 0 { return Err("Invalid empty recovery resource checksum".into()); }
        } else if *ranges.entry((pack,offset)).or_insert((length,crc,descriptor)) != (length,crc,descriptor) { return Err("Conflicting recovery resource aliases".into()); }
    }
    let legacy=output.values().all(|record|record.pack.is_none());
    let mut length = 0u64;
    let mut ends=BTreeMap::new();
    for ((pack,offset),(count,_,_)) in ranges {
        let end=ends.entry(pack).or_insert(0u64);
        if offset<*end || (legacy && offset!=*end) {return Err("Recovery resource pack has overlapping or missing ranges".into());}
        *end=offset.checked_add(count).ok_or("Recovery resource range overflow")?;
        length = length.checked_add(count).ok_or("Recovery resource pack overflow")?;
        let budget = limits.raster_bytes.saturating_add(limits.asset_bytes).saturating_add(512 * 1024 * 1024).saturating_mul(2);
        if length > budget { return Err(super::session::OpenFailure::Unsupported("Recovery resource pack exceeds admission limit".into())); }
    }
    if legacy && output.values().any(|record| record.offset.checked_add(record.length).is_none_or(|end| end > length)) {
        return Err("Recovery resource range exceeds pack".into());
    }
    Ok(output)
}

fn resource_descriptor(record: &serde_json::Value) -> Result<[u8; 32], String> {
    let mut descriptor = record.clone();
    let fields = descriptor.as_object_mut().ok_or("Invalid recovery resource descriptor")?;
    fields.remove("id"); fields.remove("location");
    Ok(Sha256::digest(serde_json::to_vec(&descriptor).map_err(|e| e.to_string())?).into())
}

struct Pack {
    id:PortableId,
    file:Arc<dyn super::store_io::StoreFile>,
    _owner:Arc<StoreOwner>,
    source:Mutex<crate::tile_io::WeakReadSource>,
    extent:AtomicU64,
}
impl Pack {
    fn new(id:PortableId,file:Arc<dyn super::store_io::StoreFile>,owner:Arc<StoreOwner>)->Self {Self {id,file,_owner:owner,source:Default::default(),extent:AtomicU64::new(0)}}
    fn source(self:&Arc<Self>,cache:&ReadCache)->ReadSource {
        let mut current=self.source.lock().unwrap();
        let source=current.upgrade().unwrap_or_else(||cache.source(self.extent.load(Ordering::Acquire),self.clone()));
        source.extend_to(self.extent.load(Ordering::Acquire));*current=source.downgrade();source
    }
}
impl RangeReader for Pack {
    fn transfer_key(&self)->Option<String> {self.file.transfer_key()}
    fn allocation_bytes(&self,offset:u64,length:usize)->usize {self.file.allocation_bytes(offset,length)}
    fn read(&self,offset:u64,length:usize,crc:Option<u32>,completion:ReadCompletion) {self.file.read(offset,length,crc,completion);}
}
struct StoreRange {pack:Arc<Pack>,source:ReadSource,offset:u64}
pub(crate) fn tile_fingerprint(id:PortableId,descriptor:crate::color::PixelDescriptor,length:u64,crc:u32)->Result<[u8;32],String> {StoredRecord::tile(id,descriptor)?.fingerprint(length,crc)}
pub(crate) fn validate_tile_identity(id:PortableId,descriptor:crate::color::PixelDescriptor,bytes:&[u8],length:u64,crc:u32,digest:[u8;32])->Result<(),String> {
    if bytes.len() as u64!=length || crc32fast::hash(bytes)!=crc || tile_fingerprint(id,descriptor,length,crc)?!=digest {
        return Err("Conflicting immutable stored tile identity".into());
    }Ok(())
}
pub(crate) struct StoreLocation {
    range:Mutex<Arc<StoreRange>>,
    pub(crate) length:u64,
    pub(crate) crc:u32,
    descriptor:[u8;32],
}
impl StoreLocation {
    pub(crate) fn transfer_range(&self)->Result<Option<(ImmutableBacking,u64,crate::authored::EncodedIntegrity)>,String> {
        let range=self.range();
        if range.pack.file.transfer_key().is_none() {return Ok(None);}
        let backing=ImmutableBacking::with_generation(Arc::new(range.source.clone()),range.pack.id)?;
        Ok(Some((backing,range.offset,crate::authored::EncodedIntegrity {bytes:self.length,crc32:self.crc})))
    }
    pub(crate) fn content_identity(&self)->crate::raster::TileContentIdentity {
        crate::raster::TileContentIdentity::Stored {bytes:self.length,crc32:self.crc,descriptor:self.descriptor}
    }
    fn new(pack:Arc<Pack>,source:ReadSource,offset:u64,length:u64,crc:u32,descriptor:[u8;32])->Self {
        Self {range:Mutex::new(Arc::new(StoreRange {pack,source,offset})),length,crc,descriptor}
    }
    fn range(&self)->Arc<StoreRange> {self.range.lock().unwrap().clone()}
    pub(crate) fn same_stored_range(&self,other:&Self)->bool {let (a,b)=(self.range(),other.range());Arc::ptr_eq(&a.pack,&b.pack) && a.offset==b.offset && self.length==other.length}
    fn part(&self,offset:u64,length:usize)->Result<(Arc<StoreRange>,u64,Option<u32>),String> {
        if offset.checked_add(length as u64).is_none_or(|end|end>self.length) {return Err("Stored resource range exceeds extent".into());}
        let range=self.range();let start=range.offset+offset;Ok((range,start,(length as u64==self.length).then_some(self.crc)))
    }
    pub(crate) fn read_source(&self)->ReadSource {self.range().source.clone()}
    async fn read_all(&self)->Result<Arc<[u8]>,String> {
        let length=usize::try_from(self.length).map_err(|_|"Stored resource exceeds address space")?;
        let mut bytes=Vec::new();bytes.try_reserve_exact(length).map_err(|_|"Stored resource allocation failed")?;
        let mut checksum=crc32fast::Hasher::new();
        while bytes.len()<length {
            let count=(length-bytes.len()).min(MAX_RANGE_BYTES);
            let chunk=self.wait(bytes.len() as u64,count).await?;
            checksum.update(&chunk);bytes.extend_from_slice(&chunk);
        }
        if checksum.finalize()!=self.crc {return Err(RESOURCE_CHECKSUM_FAILED.into());}Ok(bytes.into())
    }
    async fn verify(&self)->Result<(),String> {
        let mut offset=0;let mut checksum=crc32fast::Hasher::new();
        while offset<self.length {
            let count=(self.length-offset).min(MAX_RANGE_BYTES as u64) as usize;
            let bytes=self.wait(offset,count).await?;checksum.update(&bytes);offset+=count as u64;
        }
        if checksum.finalize()!=self.crc {return Err(RESOURCE_CHECKSUM_FAILED.into());}Ok(())
    }
    pub(crate) fn read_interest(&self)->Result<crate::tile_io::ReadWait,String> {let range=self.range();range.source.wait_checked(range.offset,self.length as usize,self.crc)}
    pub(crate) async fn read(&self)->Result<ByteRange,String> {self.read_interest()?.await}
    pub(crate) fn poll(&self)->Result<RangeState,String> {let range=self.range();range.source.poll_checked(range.offset,self.length as usize,self.crc)}
    #[cfg(not(target_arch="wasm32"))]
    pub(crate) fn read_on_worker(&self)->Result<ByteRange,String> {let range=self.range();range.source.read_checked_on_worker(range.offset,self.length as usize,self.crc)}
    pub(crate) fn backing(self:&Arc<Self>)->Result<ImmutableBacking,String> {ImmutableBacking::new(self.clone()).map_err(str::to_string)}
}
impl ByteSource for StoreLocation {
    fn byte_len(&self)->u64 {self.length}
    fn resident_bytes(&self)->usize {0}
    fn poll(&self,offset:u64,length:usize)->Result<RangeState,String> {
        let (range,start,crc)=self.part(offset,length)?;range.source.poll_range(start,length,crc)
    }
    fn wait(&self,offset:u64,length:usize)->super::store_io::FileFuture<'_,ByteRange> {
        Box::pin(async move {let (range,start,crc)=self.part(offset,length)?;range.source.wait_range(start,length,crc)?.await})
    }
    #[cfg(not(target_arch="wasm32"))]
    fn poll_on_worker(&self,offset:u64,length:usize)->Result<RangeState,String> {
        let (range,start,crc)=self.part(offset,length)?;range.source.read_range_on_worker(start,length,crc).map(RangeState::Ready)
    }
}
#[derive(Default)]
pub(crate) struct StoreResources {
    pub(crate) locations:BTreeMap<PortableId,Arc<StoreLocation>>,
    extents:BTreeMap<PortableId,u64>,
    pub(crate) loaded:BTreeMap<PortableId,Arc<[u8]>>,
    pub(crate) unprepared:BTreeSet<PortableId>,
    pub(crate) unreadable:BTreeSet<PortableId>,
    pub(crate) admission:Option<crate::MemoryReservation>,
    opaque:Mutex<BTreeSet<PortableId>>,
}
impl StoreResources {
    pub(crate) fn verify_opaque(&self,id:PortableId) {if !self.loaded.contains_key(&id) {self.opaque.lock().unwrap().insert(id);}}
    async fn prepare(&mut self,metadata:&serde_json::Value,budget:&crate::MemoryBudget,cancelled:&AtomicBool)->Result<(),super::session::OpenFailure> {
        let mut loadable=BTreeMap::new();
        let mut res_refs:BTreeMap<PortableId,Vec<PortableId>>=BTreeMap::new();
        let limit=super::manifest::ManifestLimits::default().traversal_nodes;
        let gray=super::legacy_color_mode::has_gray_tiles(metadata["objects"].as_array().into_iter().flatten().map(|object|&object["record"]));
        for record in metadata["resources"].as_array().ok_or("Missing stored resource records")? {
            if let Some(id)=record["id"].as_str().and_then(|s|s.parse::<PortableId>().ok()) {
                let refs=super::references(record,limit)?;
                if !refs.is_empty() {res_refs.insert(id,refs);}
            }
            if record["type"]=="capy.raster-tile/1" && record["encoding"]=="capy.lz4-tile/1" && !(gray && super::legacy_color_mode::is_gray_tile(record)) {continue;}
            if !matches!(super::resources::resource_plan(record)?, super::resources::ResourcePlan::Load { .. }) {continue;}
            let id:PortableId=record["id"].as_str().ok_or("Missing stored resource identity")?.parse().map_err(str::to_string)?;
            if self.unreadable.contains(&id) {continue;}
            let location=self.locations.get(&id).ok_or("Missing stored resource location")?;
            loadable.insert(id,location.length);
        }
        if loadable.is_empty() {
            let admission=budget.admit_import(0).ok_or(super::session::OpenFailure::MemoryBudgetExceeded)?;
            admission.covering(cancelled).await.map_err(super::values::DecodeError::from)?;
            self.admission=Some(admission);
            return Ok(());
        }
        let objects=metadata["objects"].as_array().ok_or("Missing stored session objects")?;
        let index_chunks=metadata["index_chunks"].as_array();
        let selections=metadata.get("selections").and_then(serde_json::Value::as_array);
        let mut seen_objects=vec![false;objects.len()];
        let mut seen_chunks=vec![false;index_chunks.map_or(0,Vec::len)];
        let mut seen_selections=vec![false;selections.map_or(0,Vec::len)];
        let mut accepted=BTreeSet::new();
        type CollectedState=(BTreeSet<PortableId>,Vec<usize>,Vec<usize>,Vec<usize>);
        let collect_new=|state:&serde_json::Value,extra:&[Option<&serde_json::Value>],accepted:&BTreeSet<PortableId>,seen_objects:&mut [bool],seen_chunks:&mut [bool],seen_selections:&mut [bool]|->Result<CollectedState,super::session::OpenFailure> {
            let (mut out,mut stack,mut new_objs,mut new_chunks,mut new_sels)=(BTreeSet::new(),Vec::new(),Vec::new(),Vec::new(),Vec::new());
            let mut add=|value:&serde_json::Value|->Result<(),super::session::OpenFailure> {
                for id in super::references(value,limit)? {if loadable.contains_key(&id) && !accepted.contains(&id) && out.insert(id) {stack.push(id);}}
                Ok(())
            };
            for value in extra.iter().flatten() {add(value)?;}
            if let Some((index,sel))=super::session::state_selection(state,selections.map(Vec::as_slice)) {
                match index {
                    Some(si) if seen_selections[si]=>{}
                    Some(si)=>{seen_selections[si]=true;new_sels.push(si);add(sel)?;}
                    None=>add(sel)?,
                }
            }
            for i in state["objects"].as_array().into_iter().flatten().filter_map(|v|v.as_u64()).map(|n|n as usize) {
                if i>=objects.len() || seen_objects[i] {continue;}
                seen_objects[i]=true;new_objs.push(i);
                let obj=&objects[i];
                add(&obj["record"])?;
                if let (Some(cs),Some(all))=(obj.get("index").and_then(|v|v.as_array()),index_chunks) {
                    for ci in cs.iter().filter_map(|v|v.as_u64()).map(|n|n as usize) {
                        if ci<all.len() && !seen_chunks[ci] {seen_chunks[ci]=true;new_chunks.push(ci);add(&all[ci])?;}
                    }
                }
            }
            while let Some(id)=stack.pop() {
                for &r in res_refs.get(&id).into_iter().flatten() {if loadable.contains_key(&r) && !accepted.contains(&r) && out.insert(r) {stack.push(r);}}
            }
            Ok((out,new_objs,new_chunks,new_sels))
        };
        let (cur_needed,_,_,_)=collect_new(&metadata["current"],&[metadata.get("artwork_metadata"),metadata.get("metadata_profiles")],&accepted,&mut seen_objects,&mut seen_chunks,&mut seen_selections)?;
        accepted.extend(cur_needed);
        let mut accepted_bytes=accepted.iter().try_fold(0u64,|acc,id|acc.checked_add(loadable[id])).ok_or("Stored resource size overflow")?;
        let admission=budget.admit_import(accepted_bytes).ok_or(super::session::OpenFailure::MemoryBudgetExceeded)?;
        admission.covering(cancelled).await.map_err(super::values::DecodeError::from)?;
        for list in ["undo","redo"] {
            for state in metadata[list].as_array().into_iter().flatten() {
                let (needed,new_objs,new_chunks,new_sels)=collect_new(state,&[],&accepted,&mut seen_objects,&mut seen_chunks,&mut seen_selections)?;
                let delta=needed.iter().try_fold(0u64,|acc,id|acc.checked_add(loadable[id])).ok_or("Stored resource size overflow")?;
                if delta==0 {continue;}
                let rollback=|so:&mut [bool],sc:&mut [bool],ss:&mut [bool]| {for i in new_objs {so[i]=false;} for ci in new_chunks {sc[ci]=false;} for si in new_sels {ss[si]=false;}};
                let Some(next)=accepted_bytes.checked_add(delta) else {rollback(&mut seen_objects,&mut seen_chunks,&mut seen_selections);break;};
                if !admission.resize(next) {rollback(&mut seen_objects,&mut seen_chunks,&mut seen_selections);break;}
                match admission.covering(cancelled).await {
                    Ok(())=>{accepted.extend(needed);accepted_bytes=next;}
                    Err(crate::CoverageFailure::Cancelled)=>return Err(super::values::DecodeError::from(crate::CoverageFailure::Cancelled).into()),
                    Err(crate::CoverageFailure::Refused)=>{let _=admission.resize(accepted_bytes);rollback(&mut seen_objects,&mut seen_chunks,&mut seen_selections);break;}
                }
            }
        }
        self.admission=Some(admission);
        for &id in &accepted {
            let bytes=self.locations.get(&id).ok_or("Missing stored resource location")?.read_all().await.map_err(super::session::OpenFailure::read)?;
            self.loaded.insert(id,bytes);
        }
        for &id in loadable.keys() {
            if !accepted.contains(&id) {self.unprepared.insert(id);}
        }
        Ok(())
    }
    async fn verify_pending(&self)->Result<(),String> {
        let ids=std::mem::take(&mut *self.opaque.lock().unwrap());
        for id in ids {self.locations.get(&id).ok_or("Missing opaque resource location")?.verify().await?;}Ok(())
    }
    pub(crate) fn manifest_records(&self,records:&mut [serde_json::Value])->Result<(),String> {
        let packs=self.extents.keys().enumerate().map(|(index,&pack)|(pack,format!("data/tiles-{}.bin",index+1))).collect::<BTreeMap<_,_>>();
        for record in records {
            let id:PortableId=record["id"].as_str().ok_or("Missing stored resource identity")?.parse().map_err(str::to_string)?;
            let (pack,offset)=if self.unreadable.contains(&id) {(id,0)}else {
                let range=self.locations.get(&id).ok_or("Missing stored resource location")?.range();(range.pack.id,range.offset)
            };
            record["location"]["pack"]=packs[&pack].clone().into();record["location"]["offset"]=offset.to_string().into();
        }Ok(())
    }
    pub(crate) fn directory(&self)->super::archive::Directory {
        super::archive::Directory {members:self.extents.values().enumerate().map(|(index,&length)|super::archive::Member {
            name:format!("data/tiles-{}.bin",index+1),offset:0,length,compressed_length:None,crc32:0,
        }).collect(),length:self.extents.values().copied().sum()}
    }
}
async fn same_bytes(location:&StoreLocation,input:&StoreInput,cancelled:&AtomicBool)->Result<bool,String> {
    use super::resources::{LeasedResources,ResourceInput};
    check_cancelled(cancelled)?;
    let encoded=match &input.payload {Payload::Opaque(_)=>None,payload=>Some(LeasedResources::encoded(payload).await?)};
    if location.length!=input.length || encoded.as_ref().is_some_and(|bytes|bytes.len() as u64!=input.length) {return Ok(false);}
    let mut offset=0;
    while offset<input.length {
        let count=(input.length-offset).min(MAX_RANGE_BYTES as u64) as usize;
        let chunk=match &input.payload {
            Payload::Opaque(resource)=>LeasedResources::opaque(resource,offset,count,cancelled).await?,
            _=>encoded.as_ref().unwrap().slice(offset as usize..offset as usize+count)?,
        };
        let stored=location.wait(offset,count).await;
        check_cancelled(cancelled)?;
        if !stored.is_ok_and(|stored|*stored==*chunk) {return Ok(false);}
        offset+=count as u64;
    }
    Ok(true)
}
async fn write_payload(file:&dyn super::store_io::StoreFile,offset:u64,input:&StoreInput,cancelled:&AtomicBool)->Result<(),String> {
    check_cancelled(cancelled)?;
    if let Payload::Tile(tile)=&input.payload {
        let integrity=tile.compressed.integrity(cancelled)?;
        if integrity.bytes!=input.length || integrity.crc32!=input.crc {return Err("Recovery tile integrity changed".into());}
        let bytes=tile.read_compressed().await?;
        for (index,chunk) in bytes.chunks(MAX_RANGE_BYTES).enumerate() {check_cancelled(cancelled)?;file.write_at(offset+(index*MAX_RANGE_BYTES) as u64,chunk).await?;}
    }else if let Payload::Opaque(resource)=&input.payload {
        let mut checksum=crc32fast::Hasher::new();let mut position=0;
        while position<input.length {
            check_cancelled(cancelled)?;let count=(input.length-position).min(MAX_RANGE_BYTES as u64) as usize;
            let bytes=resource.read_chunk_async(position,count,cancelled).await.map_err(|error|error.to_string())?;
            checksum.update(&bytes);file.write_at(offset+position,&bytes).await?;position+=count as u64;
        }
        if checksum.finalize()!=input.crc {return Err(RESOURCE_CHECKSUM_FAILED.into());}
    }else {
        let (_,integrity)=input.payload.prepared(cancelled)?;
        if integrity.bytes!=input.length || integrity.crc32!=input.crc {return Err("Recovery resource integrity changed".into());}
        let bytes=input.payload.encoded()?.bytes;
        for (index,chunk) in bytes.chunks(MAX_RANGE_BYTES).enumerate() {check_cancelled(cancelled)?;file.write_at(offset+(index*MAX_RANGE_BYTES) as u64,chunk).await?;}
    }Ok(())
}

async fn verify_pages(tiles:&crate::raster_storage::RetainedTiles,cancelled:&AtomicBool)->Result<(),String> {
    let mut reads=std::collections::VecDeque::new();
    for tile in tiles.await_blobs().await? {
        check_cancelled(cancelled)?;
        if let Some(read)=tile.read_interest()? {read.start();reads.push_back(read);}
        if reads.len()>=crate::tile_io::QUEUED_READS {reads.pop_front().unwrap().await?;}
    }
    for read in reads {read.await?;}
    Ok(())
}

fn check_cancelled(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Acquire) { Err("Recovery operation cancelled".into()) } else { Ok(()) }
}

#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
mod live_tests;

#[cfg(all(test,not(target_arch="wasm32")))]
mod copy_tests;

#[cfg(test)]
mod writer_tests;

#[cfg(all(test,not(target_arch="wasm32")))]
mod compaction_tests;
