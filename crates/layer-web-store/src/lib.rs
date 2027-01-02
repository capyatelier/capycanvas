use layer_core::package::{store_io::{self,DirectoryEntry,FileAccess,FileFuture,FileTransport,StoreFile},session_store::{SessionStore,StoreOpener}};
use serde::{Deserialize,Serialize};
use wasm_bindgen::{JsCast,JsValue,prelude::wasm_bindgen};
use layer_core::tile_io::{ReadCache,RangeReader,ReadCompletion};
use std::{cell::RefCell,collections::BTreeMap,path::Path,sync::{Arc,Weak,atomic::{AtomicBool,Ordering}}};
use wasm_bindgen_futures::{JsFuture,spawn_local};

struct TransferBuffers {owner:layer_core::MemoryOwner,bytes:std::sync::Mutex<(u64,u64)>}
struct BufferUse {buffers:Arc<TransferBuffers>,bytes:u64}
impl TransferBuffers {
    fn update(&self,change:impl FnOnce(u64)->u64) {
        let mut bytes=self.bytes.lock().unwrap();bytes.0=change(bytes.0);
        if bytes.0.abs_diff(bytes.1)>=1024*1024 || bytes.0==0&&bytes.1!=0 {
            self.owner.publish(layer_core::MemoryReport {ram_bytes:bytes.0,pinned_ram_bytes:bytes.0,demand_ram_bytes:bytes.0,..Default::default()});bytes.1=bytes.0;
        }
    }
}
impl BufferUse {
    fn new(bytes:u64)->Option<Self> {
        if bytes==0 {return None;}
        static BUFFERS:std::sync::OnceLock<Arc<TransferBuffers>>=std::sync::OnceLock::new();
        let buffers=BUFFERS.get_or_init(||Arc::new(TransferBuffers {owner:layer_core::MemoryBudget::process().register_owner(layer_core::MemoryOwnerKind::Staging,layer_core::MemoryClass::Visible,None),bytes:Default::default()})).clone();
        buffers.update(|current|current+bytes);Some(Self {buffers,bytes})
    }
}
impl Drop for BufferUse {fn drop(&mut self) {self.buffers.update(|current|current-self.bytes);}}

thread_local! {
    static TRANSPORT:RefCell<Option<js_sys::Function>>=const {RefCell::new(None)};
    static WAKE:RefCell<Option<js_sys::Function>>=const {RefCell::new(None)};
    static LEASES:RefCell<BTreeMap<String,Weak<Lease>>>=const {RefCell::new(BTreeMap::new())};
}

#[wasm_bindgen]
pub fn configure_store_transport(transport:js_sys::Function,wake:js_sys::Function) {
    WAKE.with_borrow_mut(|slot|*slot=Some(wake));
    TRANSPORT.with_borrow_mut(|slot|*slot=Some(transport));
    configure_reads();
}
pub fn configured()->bool {TRANSPORT.with_borrow(Option::is_some)}
pub fn raw_transport()->Option<js_sys::Function> {TRANSPORT.with_borrow(Clone::clone)}
fn js(value:&str)->JsValue {JsValue::from_str(value)}
fn configure_reads() {ReadCache::process().set_scheduler(Arc::new(|cache|spawn_local(async move {cache.drive();})));}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreError {
    pub name: Option<String>,
    pub message: String,
}

impl StoreError {
    fn new(name: Option<String>, message: impl Into<String>) -> Self {
        Self { name, message: message.into() }
    }

    fn from_js(value: JsValue) -> Self {
        let name = js_sys::Reflect::get(&value, &js("name")).ok().and_then(|name| name.as_string());
        if name.as_deref() == Some("QuotaExceededError") {
            return Self::new(name, layer_core::package::storage_budget::STORAGE_UNAVAILABLE);
        }
        let message = value
            .as_string()
            .or_else(|| js_sys::Reflect::get(&value, &js("message")).ok().and_then(|message| message.as_string()))
            .unwrap_or_else(|| format!("{value:?}"));
        Self::new(name, message)
    }
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<StoreError> for String {
    fn from(error: StoreError) -> Self {
        error.message
    }
}

fn error(value: JsValue) -> String { StoreError::from_js(value).message }

fn begin_call(operation: &str, metadata: serde_json::Value, bytes: Option<&[u8]>) -> Result<js_sys::Promise, StoreError> {
    let request = js_sys::Object::new();
    let buffers = js_sys::Array::new();
    if let Some(bytes) = bytes { buffers.push(&js_sys::Uint8Array::from(bytes)); }
    js_sys::Reflect::set(&request, &js("operation"), &js(operation)).map_err(StoreError::from_js)?;
    let metadata = metadata
        .serialize(&serde_wasm_bindgen::Serializer::new().serialize_maps_as_objects(true))
        .map_err(|error| StoreError::new(None, error.to_string()))?;
    js_sys::Reflect::set(&request, &js("metadata"), &metadata).map_err(StoreError::from_js)?;
    js_sys::Reflect::set(&request, &js("buffers"), &buffers).map_err(StoreError::from_js)?;
    let transport = TRANSPORT.with_borrow(Clone::clone).ok_or_else(|| StoreError::new(None, "Drawing storage unavailable"))?;
    transport
        .call1(&JsValue::NULL, &request)
        .map_err(StoreError::from_js)?
        .dyn_into::<js_sys::Promise>()
        .map_err(StoreError::from_js)
}

pub async fn call(operation: &str, metadata: serde_json::Value, bytes: Option<&[u8]>) -> Result<JsValue, StoreError> {
    observed(operation, metadata, bytes, None).await
}

fn damaged(value: &JsValue) -> bool {
    matches!(js_sys::Reflect::get(value, &js("name")).ok().and_then(|name| name.as_string()).as_deref(), Some("NotFoundError" | "DataError"))
}

async fn observed(operation: &str, metadata: serde_json::Value, bytes: Option<&[u8]>, transient: Option<&AtomicBool>) -> Result<JsValue, StoreError> {
    let transfer_bytes = bytes.map_or_else(
        || if matches!(operation, "read_source" | "read_at" | "copy_read_at" | "legacy-range") { metadata["length"].as_u64().unwrap_or(0) } else { 0 },
        |bytes| bytes.len() as u64,
    );
    let _transfer = BufferUse::new(transfer_bytes);
    let mark = || if let Some(transient) = transient { transient.store(true, Ordering::Relaxed); };
    let promise = begin_call(operation, metadata, bytes).inspect_err(|_| mark())?;
    JsFuture::from(promise).await.map_err(|value| {
        if !damaged(&value) { mark(); }
        StoreError::from_js(value)
    })
}

pub async fn remember_handles(handles:JsValue)->Result<(),String> {
    if handles.is_undefined() || handles.is_null() {return Ok(());}
    let request=js_sys::Object::new();
    js_sys::Reflect::set(&request,&js("operation"),&js("remember-handles")).map_err(error)?;
    js_sys::Reflect::set(&request,&js("handles"),&handles).map_err(error)?;
    let transport=TRANSPORT.with_borrow(Clone::clone).ok_or("Drawing storage unavailable")?;
    let promise=transport.call1(&JsValue::NULL,&request).map_err(error)?.dyn_into::<js_sys::Promise>().map_err(error)?;
    JsFuture::from(promise).await.map_err(error)?;Ok(())
}
struct Lease {name:String,legacy:Option<&'static str>}
impl Drop for Lease {
    fn drop(&mut self) {
        if let Ok(promise)=begin_call("release",serde_json::json!({"name":self.name,"legacy":self.legacy}),None) {
            spawn_local(async move {let _=JsFuture::from(promise).await;});
        }
    }
}
pub struct WriteTurn(u32);
impl WriteTurn {
    pub async fn take()->Result<Self,StoreError> {
        thread_local! {static NEXT:std::cell::Cell<u32>=const {std::cell::Cell::new(0)};}
        let turn=Self(NEXT.replace(NEXT.get().wrapping_add(1)));
        call("take-turn",serde_json::json!({"turn":turn.0}),None).await?;
        Ok(turn)
    }
}
impl Drop for WriteTurn {
    fn drop(&mut self) {let _=begin_call("end-turn",serde_json::json!({"turn":self.0}),None);}
}
pub const DRAWING_IN_USE:&str="Recovery drawing is already open";
pub fn wake() {if let Some(wake)=WAKE.with_borrow(Clone::clone) {let _=wake.call0(&JsValue::NULL);}}
async fn lease(name:&str,legacy:Option<&'static str>,wait:Option<u32>)->Result<Option<Arc<Lease>>,String> {
    store_io::check_member(name)?;
    let identity=legacy.map_or_else(||name.to_owned(),|kind|format!("{kind}:{name}"));
    if let Some(lease)=LEASES.with_borrow(|leases|leases.get(&identity).and_then(Weak::upgrade)) {return Ok(Some(lease));}
    let claimed=call("claim",serde_json::json!({"name":name,"legacy":legacy,"wait":wait}),None).await?;
    if claimed.is_null() {return Ok(None);}
    if claimed.as_string().as_deref()!=Some(name) {return Err("Invalid drawing store ownership reply".into());}
    let lease=Arc::new(Lease {name:name.into(),legacy});
    LEASES.with_borrow_mut(|leases|{leases.retain(|_,lease|lease.strong_count()!=0);leases.insert(identity,Arc::downgrade(&lease));});
    Ok(Some(lease))
}
pub async fn legacy_lock(kind:&'static str,name:&str)->Result<Option<Arc<dyn Send+Sync>>,String> {
    Ok(lease(name,Some(kind),None).await?.map(|lease|lease as Arc<dyn Send+Sync>))
}
pub async fn transport(name:&str)->Result<Option<Arc<dyn FileTransport>>,String> {observed_transport(name,None).await}
pub async fn transport_with_lease(name:&str)->Result<Option<(Arc<dyn FileTransport>,Arc<dyn Send+Sync>)>,String> {
    Ok(lease(name,None,None).await?.map(|lease|(Arc::new(BrowserTransport {lease:lease.clone(),transient:None}) as Arc<dyn FileTransport>,lease as Arc<dyn Send+Sync>)))
}
pub async fn observed_transport(name:&str,transient:Option<Arc<AtomicBool>>)->Result<Option<Arc<dyn FileTransport>>,String> {
    Ok(lease(name,None,None).await?.map(|lease|Arc::new(BrowserTransport {lease,transient}) as Arc<dyn FileTransport>))
}
pub async fn awaited_transport(name:&str,wait_ms:u32)->Result<Option<Arc<dyn FileTransport>>,String> {
    Ok(lease(name,None,Some(wait_ms)).await?.map(|lease|Arc::new(BrowserTransport {lease,transient:None}) as Arc<dyn FileTransport>))
}
#[derive(Deserialize)]struct Entry {name:String,directory:bool}
fn entries(value:JsValue)->Result<Vec<DirectoryEntry>,String> {
    let entries:Vec<Entry>=serde_wasm_bindgen::from_value(value).map_err(|error|error.to_string())?;
    entries.into_iter().map(|entry|{store_io::check_member(&entry.name)?;if entry.name.contains('/') {return Err("Invalid drawing store entry".into());}Ok(DirectoryEntry {name:entry.name,directory:entry.directory})}).collect()
}
pub async fn directories(name:&str)->Result<Vec<String>,String> {
    store_io::check_member(name)?;
    Ok(entries(call("list",serde_json::json!({"name":name}),None).await?)?.into_iter().filter(|entry|entry.directory).map(|entry|entry.name).collect())
}
pub async fn read_heads(skip:&std::collections::BTreeSet<String>)->Result<Vec<(String,layer_core::package::session_store::StoreHint)>,String> {
    let skip:Vec<&str>=skip.iter().map(String::as_str).collect();
    let list=js_sys::Reflect::get(&call("read_heads",serde_json::json!({"skip":skip,"slot_bytes":layer_core::package::session_store::HEAD_SLOT_BYTES,"legacy_bytes":layer_core::package::session_store::HEAD_LEGACY_BYTES}),None).await?,&js("entries")).map_err(error)?.dyn_into::<js_sys::Array>().map_err(error)?;
    let bytes=|obj:&JsValue,field:&str|->Result<Option<Vec<u8>>,String> {let v=js_sys::Reflect::get(obj,&js(field)).map_err(error)?;if v.is_null()||v.is_undefined() {Ok(None)} else {Ok(Some(v.dyn_into::<js_sys::Uint8Array>().map_err(error)?.to_vec()))}};
    let mut out=Vec::with_capacity(list.length() as usize);
    for entry in list.iter() {
        let key=js_sys::Reflect::get(&entry,&js("key")).map_err(error)?.as_string().ok_or("Invalid drawing head key")?;
        if layer_core::package::session_store::check_store_key(&key).is_err() {continue;}
        let flag=|f|js_sys::Reflect::get(&entry,&js(f)).map_err(error).ok().and_then(|v|v.as_bool()).unwrap_or(false);
        let (h0,h1,leg)=(bytes(&entry,"head0")?,bytes(&entry,"head1")?,bytes(&entry,"legacy")?);
        out.push((key,layer_core::package::session_store::decode_store_hint(flag("empty_retired"),flag("retiring"),h0.as_deref(),h1.as_deref(),leg.as_deref())));
    }
    Ok(out)
}
pub async fn read_metadata(name:&str,limit:u64)->Result<layer_core::package::session_store::MetadataSnapshot,String> {
    let found=call("read_metadata",serde_json::json!({"name":name,"slot_bytes":layer_core::package::session_store::HEAD_SLOT_BYTES,"generation_bytes":limit}),None).await?;
    let field=|value:&JsValue,name:&str|js_sys::Reflect::get(value,&js(name)).map_err(error);
    let bytes=|value:JsValue|value.dyn_into::<js_sys::Uint8Array>().map(|bytes|bytes.to_vec()).map_err(error);
    let slot=|name|field(&found,name).and_then(|value|if value.is_null() {Ok(None)}else {bytes(value).map(Some)});
    let generations=field(&found,"generations")?.dyn_into::<js_sys::Array>().map_err(error)?.iter()
        .map(|entry|Ok((field(&entry,"name")?.as_string().ok_or("Invalid session list name")?,bytes(field(&entry,"bytes")?)?))).collect::<Result<_,String>>()?;
    Ok(layer_core::package::session_store::MetadataSnapshot {slots:[slot("head0")?,slot("head1")?],set_aside:field(&found,"set_aside")?.is_truthy(),generations})
}
fn browser_storage_facts()->FileFuture<'static,layer_core::package::storage_budget::StorageFacts> {
    Box::pin(async move {
        let epoch=layer_core::package::storage_budget::StorageBudget::process().sample_epoch();
        serde_wasm_bindgen::from_value(call("estimate",serde_json::json!({"epoch":epoch}),None).await?).map_err(|error|error.to_string())
    })
}
pub struct BrowserStoreOpener;
impl StoreOpener for BrowserStoreOpener {
    fn storage_facts<'a>(&'a self,_path:&'a Path)->FileFuture<'a,layer_core::package::storage_budget::StorageFacts> {browser_storage_facts()}
    fn open<'a>(&'a self,path:&'a Path,retirement:bool)->FileFuture<'a,Option<SessionStore>> {
        Box::pin(async move {
            let name=path.to_str().ok_or("Invalid drawing store path")?;
            let lease=lease(name,None,None).await?.ok_or(DRAWING_IN_USE)?;
            let transport=Arc::new(BrowserTransport {lease:lease.clone(),transient:None});
            if retirement {
                if transport.list("").await?.is_empty() {return Ok(None);}
                SessionStore::retirement_transport(path.into(),transport,lease).await
            }else {SessionStore::open_transport(path.into(),transport,lease,ReadCache::process()).await.map(Some)}
        })
    }
}
struct BrowserTransport {lease:Arc<Lease>,transient:Option<Arc<AtomicBool>>}
impl BrowserTransport {
    fn name(&self,member:&str)->Result<String,String> {store_io::check_member(member)?;Ok(format!("{}/{member}",self.lease.name))}
}
impl FileTransport for BrowserTransport {
    fn storage_facts(&self)->FileFuture<'_,layer_core::package::storage_budget::StorageFacts> {browser_storage_facts()}
    fn open<'a>(&'a self,name:&'a str,access:FileAccess)->FileFuture<'a,Arc<dyn StoreFile>> {
        Box::pin(async move {
            let name=self.name(name)?;
            let value=match access {FileAccess::Read=>"read",FileAccess::Write=>"write",FileAccess::Create=>"create"};
            observed("open",serde_json::json!({"name":name,"access":value}),None,self.transient.as_deref()).await?;
            Ok(Arc::new(BrowserFile {name,_lease:self.lease.clone(),writable:access!=FileAccess::Read,transient:self.transient.clone()}) as Arc<dyn StoreFile>)
        })
    }
    fn list<'a>(&'a self,directory:&'a str)->FileFuture<'a,Vec<DirectoryEntry>> {
        Box::pin(async move {
            let name=if directory.is_empty() {self.lease.name.clone()}else {self.name(directory)?};
            entries(observed("list",serde_json::json!({"name":name}),None,self.transient.as_deref()).await?)
        })
    }
    fn remove<'a>(&'a self,name:&'a str)->FileFuture<'a,store_io::Removal> {
        Box::pin(async move {serde_wasm_bindgen::from_value(observed("remove",serde_json::json!({"name":self.name(name)?}),None,self.transient.as_deref()).await?).map_err(|error|error.to_string())})
    }
}
#[derive(Clone)]
struct BrowserFile {name:String,_lease:Arc<Lease>,writable:bool,transient:Option<Arc<AtomicBool>>}
impl BrowserFile {
    async fn range(&self,offset:u64,length:usize,crc:Option<u32>)->Result<Arc<[u8]>,String> {self.range_using("read_at",offset,length,crc).await}
    async fn range_using(&self,operation:&str,offset:u64,length:usize,crc:Option<u32>)->Result<Arc<[u8]>,String> {
        store_io::check_range(offset,length)?;
        let response=observed(operation,serde_json::json!({"name":self.name,"offset":offset,"length":length,"crc":crc}),None,self.transient.as_deref()).await?;
        let buffers=js_sys::Reflect::get(&response,&js("buffers")).map_err(error)?.dyn_into::<js_sys::Array>().map_err(error)?;
        let bytes=buffers.get(0).dyn_into::<js_sys::Uint8Array>().map_err(error)?;
        if buffers.length()!=1 || bytes.length() as usize!=length {return Err("Incomplete drawing store range".into());}
        Ok(bytes.to_vec().into())
    }
}
impl RangeReader for BrowserFile {
    fn transfer_key(&self)->Option<String> {Some(format!("store:{}",self.name))}
    fn read(&self,offset:u64,length:usize,crc:Option<u32>,completion:ReadCompletion) {
        let file=self.clone();spawn_local(async move {completion.complete(file.range(offset,length,crc).await);});
    }
}
impl StoreFile for BrowserFile {
    fn len(&self)->FileFuture<'_,u64> {
        Box::pin(async move {
            let length=observed("len",serde_json::json!({"name":self.name}),None,self.transient.as_deref()).await?.as_f64().ok_or("Invalid drawing store length")?;
            if length<0. || length.fract()!=0. || length>9_007_199_254_740_991. {return Err("Invalid drawing store length".into());}Ok(length as u64)
        })
    }
    fn read_at(&self,offset:u64,length:usize)->FileFuture<'_,Arc<[u8]>> {Box::pin(self.range(offset,length,None))}
    fn read_cold_at(&self,offset:u64,length:usize)->FileFuture<'_,Arc<[u8]>> {Box::pin(self.range_using("copy_read_at",offset,length,None))}
    fn write_at<'a>(&'a self,offset:u64,bytes:&'a [u8])->FileFuture<'a,()> {
        Box::pin(async move {
            if !self.writable {return Err("Drawing store file is read only".into());}store_io::check_range(offset,bytes.len())?;
            observed("write_at",serde_json::json!({"name":self.name,"offset":offset}),Some(bytes),self.transient.as_deref()).await?;Ok(())
        })
    }
    fn flush(&self)->FileFuture<'_,()> {
        Box::pin(async move {observed("flush",serde_json::json!({"name":self.name}),None,self.transient.as_deref()).await?;Ok(())})
    }
}
