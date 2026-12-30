use super::{Claimed, WebStoreHost};
use crate::recovery::PublishKind;
use crate::session_stores::{SessionStores,StoreResult};
use layer_core::{PortableId,ProjectLimits,package::{ImmutableBacking,session_store::{ImportFailure,MetadataStore}},tile_io::{ReadCache,RangeReader,ReadCompletion}};
use layer_web_store as store_transport;
use serde::Deserialize;
use wasm_bindgen::{JsCast,JsValue};
use layer_ui::session_recovery::{SessionDrawing,SessionManifest,import::{ImportLedger,ImportRecord,ImportedCopy,SourceVersion,merge_window}};
use std::{collections::BTreeMap,sync::{Arc,atomic::{AtomicBool,Ordering}}};
use wasm_bindgen_futures::spawn_local;

fn error(value:JsValue)->String {value.as_string().unwrap_or_else(||format!("{value:?}"))}
fn js(value:&str)->JsValue {JsValue::from_str(value)}
#[derive(Deserialize)]
struct Checkpoint {generation:u64,metadata:String,metadata_sha256:String}
impl Checkpoint {
    fn version(&self,key:&str)->Result<SourceVersion,String> {
        if self.metadata.len() as u64>ProjectLimits::for_import().metadata_bytes {return Err("Saved session is too large".into());}
        SourceVersion::capture(key.into(),self.generation,&self.metadata)
    }
    fn verified(&self,key:&str)->Result<(),ImportFailure> {
        let version=self.version(key).map_err(ImportFailure::Invalid)?;
        if version.sha256!=self.metadata_sha256 {return Err(ImportFailure::Invalid("Drawing checkpoint metadata is damaged".into()));}Ok(())
    }
}
#[derive(Deserialize)]
struct Snapshot {current:Checkpoint,previous:Option<Checkpoint>,#[serde(skip)] handles:JsValue}
struct ReleasedReader {key:String,resource:String,_lease:Arc<dyn Send+Sync>}
impl RangeReader for ReleasedReader {
    fn read(&self,offset:u64,length:usize,crc:Option<u32>,completion:ReadCompletion) {
        let (key,resource,lease)=(self.key.clone(),self.resource.clone(),self._lease.clone());
        spawn_local(async move {
            let _lease=lease;
            let result=async {
                let value=store_transport::call("legacy-range",serde_json::json!({"key":key,"resource":resource,"offset":offset,"length":length}),None).await?;
                let buffers=js_sys::Reflect::get(&value,&js("buffers")).map_err(error)?.dyn_into::<js_sys::Array>().map_err(error)?;
                let bytes=buffers.get(0).dyn_into::<js_sys::Uint8Array>().map_err(error)?;
                if buffers.length()!=1 || bytes.length() as usize!=length {return Err("Incomplete saved session range".into());}
                let bytes:Arc<[u8]>=bytes.to_vec().into();layer_core::tile_io::verify_crc(&bytes,crc)?;Ok(bytes)
            }.await;
            completion.complete(result);
        });
    }
}
fn resources(key:&str,checkpoint:&Checkpoint,lease:Arc<dyn Send+Sync>)->Result<BTreeMap<PortableId,ImmutableBacking>,String> {
    let value=layer_core::package::parse_json(checkpoint.metadata.as_bytes(),ProjectLimits::for_import().metadata_bytes as usize)?;
    let mut result=BTreeMap::new();let mut aliases:BTreeMap<_,ImmutableBacking>=BTreeMap::new();
    for record in value["resources"].as_array().ok_or("Missing saved session resource inventory")? {
        let id:PortableId=record["id"].as_str().ok_or("Missing saved resource identity")?.parse().map_err(str::to_string)?;
        let location=&record["location"];
        let pack=location["pack"].as_str().ok_or("Missing saved resource pack")?.to_owned();
        let offset=layer_core::package::manifest::decimal_u64(&location["offset"])?;
        let length=layer_core::package::manifest::decimal_u64(&record["bytes"])?;
        let crc=record["crc32"].as_str().ok_or("Missing saved resource checksum")?.to_owned();
        let backing=match aliases.entry((pack,offset,length,crc)) {
            std::collections::btree_map::Entry::Occupied(entry)=>entry.get().clone(),
            std::collections::btree_map::Entry::Vacant(entry)=>{
                let source=ReadCache::process().source(length,Arc::new(ReleasedReader {key:key.into(),resource:id.to_string(),_lease:lease.clone()}));
                entry.insert(ImmutableBacking::new(Arc::new(source))?).clone()
            },
        };
        if result.insert(id,backing).is_some() {return Err("Duplicate saved resource identity".into());}
    }Ok(result)
}
async fn update_ledger(store:&MetadataStore,ledger:&mut ImportLedger,change:impl FnOnce(&mut ImportLedger)->Result<(),String>)->Result<(),String> {
    let mut next=ledger.clone();change(&mut next)?;next.validate()?;
    store.publish(&serde_json::to_vec(&next).map_err(|error|error.to_string())?).await?;*ledger=next;Ok(())
}
async fn set_aside(store:&MetadataStore,ledger:&mut ImportLedger,source:&str,detail:String)->Result<Option<String>,String> {
    update_ledger(store,ledger,|ledger|{ledger.unreadable.insert(source.into());Ok(())}).await?;Ok(Some(detail))
}
async fn copy(stores:&SessionStores,record:&ImportRecord,expected:Option<PortableId>,checkpoint:&Checkpoint,lease:Arc<dyn Send+Sync>)->Result<PortableId,ImportFailure> {
    checkpoint.verified(&record.source.key)?;
    let resources=resources(&record.source.key,checkpoint,lease).map_err(ImportFailure::Invalid)?;
    match stores.import_legacy(&record.drawing,expected,Arc::from(checkpoint.metadata.as_bytes()),resources).map_err(ImportFailure::Io)?.await.map_err(ImportFailure::Io)? {
        StoreResult::Imported(result)=>result,
        _=>Err(ImportFailure::Io("Invalid import completion".into())),
    }
}
async fn imported_copy(list:&SessionManifest,record:&ImportRecord)->Result<ImportedCopy,String> {
    let Some(drawing)=list.drawings.iter().find(|drawing|drawing.key==record.drawing) else {return Ok(ImportedCopy::Unlisted);};
    let transient=Arc::new(AtomicBool::new(false));
    let io=store_transport::observed_transport(&format!("drawings/{}",record.drawing),Some(transient.clone())).await?.ok_or(store_transport::DRAWING_IN_USE)?;
    match MetadataStore::new(io,ProjectLimits::for_import().metadata_bytes).generation_id().await {
        Ok(None)=>Ok(ImportedCopy::Missing),
        Ok(generation) if generation==record.baseline && !list.recover_interrupted()?.blocked.contains(&drawing.id)=>Ok(ImportedCopy::Untouched),
        Err(error) if transient.load(Ordering::Relaxed)=>Err(error),
        _=>Ok(ImportedCopy::Edited),
    }
}
async fn source_snapshot(key:&str)->Result<Result<(SourceVersion,Snapshot),String>,String> {
    let value=store_transport::call("legacy-snapshot",serde_json::json!({"key":key}),None).await?;
    if value.is_undefined() || value.is_null() {return Ok(Err("The saved drawing is missing".into()));}
    let handles=js_sys::Reflect::get(&value,&js("handles")).map_err(error)?;
    Ok(serde_wasm_bindgen::from_value::<Snapshot>(value).map_err(|error|error.to_string()).and_then(|snapshot|Ok((snapshot.current.version(key)?,Snapshot {handles,..snapshot}))))
}
async fn import_drawing<W: WebStoreHost>(web:&W,stores:&SessionStores,index:&MetadataStore,ledger:&mut ImportLedger,own:&mut Claimed,source_manifest:&SessionManifest,drawing:&SessionDrawing)->Result<Option<String>,String> {
    let key=&drawing.key;
    if ledger.unreadable.contains(key) {return Ok(None);}
    let Some(lease)=store_transport::legacy_lock("drawing",key).await? else {return Ok(None);};
    let (version,snapshot)=match source_snapshot(key).await? {Ok(read)=>read,Err(detail)=>return set_aside(index,ledger,key,detail).await};
    let copy=match ledger.records.get(key) {Some(record)=>imported_copy(&own.list,record).await?,None=>ImportedCopy::Unlisted};
    let Some(record)=ledger.plan(version,copy,&own.window.key)? else {return Ok(None);};
    if !own.list.drawings.iter().any(|drawing|drawing.key==record.drawing) {
        let guard=web.claim_drawing(&record.drawing).await?.ok_or(store_transport::DRAWING_IN_USE)?;
        let staged=merge_window(&own.list,source_manifest,&BTreeMap::from([(drawing.id,record.drawing.clone())]))?;
        own.guards.insert(record.drawing.clone(),guard);
        own.publish(staged,PublishKind::Attempt).await?;
    }
    if !source_manifest.clean_exit {own.unclean.insert(record.drawing.clone());}
    update_ledger(index,ledger,|ledger|{ledger.stage(record.clone());Ok(())}).await?;
    match finish_copy(stores,index,ledger,&record,&snapshot,lease).await {
        Err(ImportFailure::Invalid(detail)|ImportFailure::Unsupported(detail))=>{
            let id=own.list.drawings.iter().find(|drawing|drawing.key==record.drawing).ok_or("Missing imported drawing")?.id;
            let removed=own.list.remove(id)?;
            own.publish(removed,PublishKind::Keep).await?;
            own.guards.remove(&record.drawing);
            set_aside(index,ledger,key,detail).await
        },
        copied=>copied.map_err(ImportFailure::message),
    }
}
async fn finish_copy(stores:&SessionStores,index:&MetadataStore,ledger:&mut ImportLedger,record:&ImportRecord,snapshot:&Snapshot,lease:Arc<dyn Send+Sync>)->Result<Option<String>,ImportFailure> {
    store_transport::remember_handles(snapshot.handles.clone()).await.map_err(ImportFailure::Io)?;
    let mut published=async |generation,complete| {
        update_ledger(index,ledger,|ledger|ledger.published(&record.source.key,generation,complete)).await.map_err(ImportFailure::Io)
    };
    let mut baseline=record.baseline;
    if baseline.is_none() && let Some(previous)=&snapshot.previous {
        match copy(stores,record,baseline,previous,lease.clone()).await {
            Ok(generation)=>{baseline=Some(generation);published(generation,false).await?;},
            Err(ImportFailure::Invalid(_))=>{},
            Err(error)=>return Err(error),
        }
    }
    match copy(stores,record,baseline,&snapshot.current,lease).await {
        Ok(generation)=>published(generation,true).await.map(|()|None),
        Err(ImportFailure::Invalid(detail)|ImportFailure::Unsupported(detail)) if baseline.is_some()=>published(baseline.unwrap(),true).await.map(|()|Some(detail)),
        Err(error)=>Err(error),
    }
}
async fn open_ledger()->Result<(MetadataStore,ImportLedger),String> {
    let index=MetadataStore::new(store_transport::transport("imports").await?.ok_or(store_transport::DRAWING_IN_USE)?,ProjectLimits::for_import().metadata_bytes);
    let ledger:ImportLedger=match index.read().await? {Some(bytes)=>serde_json::from_slice(&bytes).map_err(|error|error.to_string())?,None=>ImportLedger::default()};
    ledger.validate()?;Ok((index,ledger))
}
pub(super) async fn import_all<W: WebStoreHost>(web:&W,stores:&SessionStores,own:&mut Claimed,warnings:&mut Vec<String>)->Result<BTreeMap<String,bool>,String> {
    let (index,mut ledger)=open_ledger().await?;
    let names:Vec<String>=serde_wasm_bindgen::from_value(store_transport::call("legacy-windows",serde_json::Value::Null,None).await?).map_err(|error|error.to_string())?;
    for origin in names {
        if ledger.unreadable.contains(&origin) {continue;}
        let Some(_lease)=store_transport::legacy_lock("window",&origin).await? else {continue;};
        let value=store_transport::call("legacy-manifest",serde_json::json!({"key":origin}),None).await?;
        if value.is_undefined() || value.is_null() {continue;}
        let source:SessionManifest=match serde_wasm_bindgen::from_value::<SessionManifest>(value).map_err(|error|error.to_string()).and_then(|source|source.validate().map(|()|source)) {
            Ok(source)=>source,Err(error)=>{warnings.extend(set_aside(&index,&mut ledger,&origin,error).await?);continue;},
        };
        for drawing in &source.drawings {
            match import_drawing(web,stores,&index,&mut ledger,own,&source,drawing).await {
                Ok(Some(warning))|Err(warning)=>warnings.push(warning),Ok(None)=>{},
            }
        }
    }
    let (_,ledger)=open_ledger().await?;
    Ok(ledger.records.into_values().map(|record|(record.drawing,!record.complete && !ledger.unreadable.contains(&record.source.key))).collect())
}
pub async fn ensure_copy(stores:&SessionStores,key:&str)->Result<(),String> {
    let _lists=store_transport::awaited_transport(layer_ui::session_recovery::away::AWAY_FOLDER,super::LISTS_WAIT_MS).await?.ok_or(store_transport::DRAWING_IN_USE)?;
    let (index,mut ledger)=open_ledger().await?;
    let pending=ledger.records.values().find(|record|record.drawing==key&&!record.complete).cloned();
    let Some(record)=pending else {return Ok(());};
    let lease=store_transport::legacy_lock("drawing",&record.source.key).await?.ok_or(store_transport::DRAWING_IN_USE)?;
    let (version,snapshot)=source_snapshot(&record.source.key).await??;
    if version!=record.source {return Err(ImportFailure::Changed.message());}
    finish_copy(stores,&index,&mut ledger,&record,&snapshot,lease).await.map(|_|()).map_err(ImportFailure::message)
}
