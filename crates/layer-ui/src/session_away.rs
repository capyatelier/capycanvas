use super::{DestinationFingerprint,DocumentLocation,MAX_MANIFEST_BYTES,SessionManifest};
use layer_core::{PortableId,package::{session_store::{MetadataStore,check_store_key},store_io::FileTransport}};
use serde::{Deserialize,Serialize};
use serde_json::{Map,Value};
use std::{collections::BTreeSet,sync::Arc};

pub const AWAY_FOLDER:&str=".away";
const MAX_AWAY_BYTES:u64=16*1024*1024;

#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
pub struct StoreAddress {pub window:Option<String>,pub key:String}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(tag="state",content="date_ms",rename_all="snake_case")]
pub enum AwayState {Saved,Unsaved,Discarded(u64),Replaced(u64)}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
pub struct AwayEntry {
    pub id:PortableId,
    pub store:StoreAddress,
    #[serde(flatten)]
    pub state:AwayState,
    #[serde(skip_serializing_if="Option::is_none")]
    pub check:Option<String>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="crate::lenient::or_default")]
    pub name:Option<String>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="crate::lenient::or_default")]
    pub location:Option<DocumentLocation>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="crate::lenient::or_default")]
    pub artwork:Option<PortableId>,
    #[serde(default,skip_serializing_if="Option::is_none",deserialize_with="crate::lenient::or_default")]
    pub saved:Option<DestinationFingerprint>,
}
impl AwayEntry {
    pub fn key_in(&self,window:&str)->String {
        if self.store.window.as_deref().is_none_or(|home|home==window) {self.store.key.clone()}else {self.id.to_string()}
    }
}

#[derive(Clone,Debug,Default,PartialEq,Serialize,Deserialize)]
pub struct AwayList {entries:Vec<Value>,#[serde(flatten)] other:Map<String,Value>}
impl AwayList {
    pub fn storage(io:Arc<dyn FileTransport>)->MetadataStore {MetadataStore::new(io,MAX_AWAY_BYTES)}
    pub async fn read(store:&MetadataStore)->Result<Self,String> {
        store.read().await?.map_or_else(||Ok(Self::default()),|bytes|serde_json::from_slice(&bytes).map_err(|error|error.to_string()))
    }
    pub async fn update(store:&MetadataStore,change:impl FnOnce(Self)->Result<Self,String>)->Result<Self,String> {
        let next=change(Self::read(store).await?)?;
        store.publish(&serde_json::to_vec(&next).map_err(|error|error.to_string())?).await?;Ok(next)
    }
    pub fn entries(&self)->impl Iterator<Item=AwayEntry>+'_ {self.entries.iter().filter_map(|entry|AwayEntry::deserialize(entry).ok())}
    pub fn names(&self,home:Option<&str>)->Result<BTreeSet<String>,String> {
        let mut names=BTreeSet::new();
        for entry in &self.entries {
            let store=StoreAddress::deserialize(&entry["store"]).map_err(|error|format!("A put-away drawing has no readable address: {error}"))?;
            if home.zip(store.window.as_deref()).is_none_or(|(home,window)|home==window) {names.insert(store.key);}
        }Ok(names)
    }
    fn position(&self,id:PortableId,check:Option<&str>)->Result<usize,String> {
        self.entries.iter().position(|entry|AwayEntry::deserialize(entry).is_ok_and(|entry|entry.id==id && entry.check.as_deref()==check))
            .ok_or_else(||"This put-away drawing changed".into())
    }
    pub fn put_away(mut self,mut entry:AwayEntry,window:&str)->Result<Self,String> {
        check_store_key(&entry.store.key)?;
        if self.entries().any(|known|known.store==entry.store && known.check.is_some()) {return Err("This drawing is still being opened or put away".into());}
        self.entries.retain(|known|AwayEntry::deserialize(known).map_or(true,|known|known.store!=entry.store));
        entry.check=Some(window.into());
        self.entries.push(serde_json::to_value(entry).map_err(|error|error.to_string())?);Ok(self)
    }
    pub fn begin_open(mut self,id:PortableId,window:&str)->Result<Self,String> {
        let at=self.position(id,None)?;self.entries[at]["check"]=window.into();Ok(self)
    }
    pub fn resolve(mut self,id:PortableId,window:&str,confirmed:&SessionManifest)->Result<Self,String> {
        let at=self.position(id,Some(window))?;
        let key=AwayEntry::deserialize(&self.entries[at]).map_err(|error|error.to_string())?.key_in(window);
        if confirmed.drawings.iter().any(|drawing|drawing.key==key) {self.entries.remove(at);}else {self.entries[at]["check"]=Value::Null;}
        Ok(self)
    }
}

pub async fn saved_names(windows:impl AsyncFnOnce()->Result<Vec<String>,String>,claim:impl AsyncFn(&str)->Result<Option<Arc<dyn FileTransport>>,String>)->Result<(MetadataStore,BTreeSet<String>),String> {
    let claim=async |name:&str|claim(name).await?.ok_or_else(||format!("{name} is in use"));
    let away=AwayList::storage(claim(AWAY_FOLDER).await?);
    let mut names=AwayList::read(&away).await?.names(None)?;
    for key in windows().await? {
        let window=MetadataStore::new(claim(&format!("windows/{key}")).await?,MAX_MANIFEST_BYTES as u64);
        names.extend(SessionManifest::read_index(&window).await?.into_iter().flat_map(|manifest|manifest.drawings).map(|drawing|drawing.key));
    }
    Ok((away,names))
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::SessionDrawing;
    use serde_json::json;
    fn entry(window:Option<&str>,key:&str,state:AwayState)->AwayEntry {
        AwayEntry {id:PortableId::random(),store:StoreAddress {window:window.map(str::to_owned),key:key.into()},state,check:None,name:None,location:None,artwork:None,saved:None}
    }
    fn window(keys:&[&str])->SessionManifest {
        SessionManifest::default().reconcile(keys.iter().zip(1..).map(|(key,id)|SessionDrawing {id,key:(*key).into()}).collect(),u64::from(!keys.is_empty()),false).unwrap()
    }
    fn settled(entries:&[AwayEntry])->AwayList {
        entries.iter().fold(AwayList::default(),|list,entry|list.put_away(entry.clone(),"a").unwrap().resolve(entry.id,"a",&window(&[])).unwrap())
    }
    #[test]
    fn a_saved_entry_keeps_its_names_and_carries_a_date_only_where_one_applies() {
        let location=DocumentLocation {uri:"file:///a.capy".into(),name:"a.capy".into()};let saved=DestinationFingerprint {bytes:7,sha256:"0".repeat(64)};
        let full=AwayEntry {name:Some("Capy".into()),location:Some(location.clone()),artwork:Some(PortableId::random()),saved:Some(saved.clone()),check:Some("b".into()),..entry(Some("a"),"k",AwayState::Discarded(5))};
        let value=json!({"id":full.id,"store":{"window":"a","key":"k"},"state":"discarded","date_ms":5,"check":"b","name":"Capy","location":location,"artwork":full.artwork,"saved":saved});
        assert_eq!(serde_json::to_value(&full).unwrap(),value);assert_eq!(serde_json::from_value::<AwayEntry>(value).unwrap(),full);
        for (state,name) in [(AwayState::Saved,json!({"state":"saved"})),(AwayState::Unsaved,json!({"state":"unsaved"})),(AwayState::Replaced(9),json!({"state":"replaced","date_ms":9}))] {assert_eq!(serde_json::to_value(state).unwrap(),name);}
        let mut undated=serde_json::to_value(&full).unwrap();undated.as_object_mut().unwrap().remove("date_ms");assert!(serde_json::from_value::<AwayEntry>(undated).is_err());
    }
    #[test]
    fn an_interrupted_transfer_ends_by_what_the_checked_window_lists() {
        for home in [None,Some("a")] {
            let away=entry(home,"k",AwayState::Unsaved);let list=settled(std::slice::from_ref(&away));
            assert_eq!(list.entries().collect::<Vec<_>>(),std::slice::from_ref(&away));
            let opening=list.clone().begin_open(away.id,"a").unwrap();
            assert_eq!(opening.names(home).unwrap(),["k".to_owned()].into(),"the drawing stays named while it opens");
            assert!(opening.clone().begin_open(away.id,"c").is_err(),"a second window waits until the first is checked");
            assert!(opening.clone().put_away(entry(home,"k",AwayState::Saved),"a").is_err());
            assert!(opening.clone().resolve(away.id,"c",&window(&["k"])).is_err(),"another window's list proves nothing");
            assert_eq!(opening.clone().resolve(away.id,"a",&window(&["other"])).unwrap().entries().collect::<Vec<_>>(),std::slice::from_ref(&away),"never listed: still put away");
            let opened=opening.resolve(away.id,"a",&window(&["other","k"])).unwrap();
            assert!(opened.names(home).unwrap().is_empty(),"listed: the window has it");
            assert!(opened.begin_open(away.id,"a").is_err() && list.clone().begin_open(PortableId::random(),"a").is_err());
        }
    }
    #[test]
    fn an_equal_key_in_another_home_never_stands_for_the_put_away_drawing() {
        let (first,second)=(entry(Some("a"),"k",AwayState::Saved),entry(Some("b"),"k",AwayState::Unsaved));
        let list=settled(&[first.clone(),second.clone()]);assert_eq!(list.entries().count(),2);
        let opening=list.begin_open(first.id,"b").unwrap();
        assert_eq!(opening.clone().resolve(first.id,"b",&window(&["k"])).unwrap().entries().count(),2,"window b lists its own k");
        let copied=opening.resolve(first.id,"b",&window(&["k",&first.key_in("b")])).unwrap();
        assert_eq!(copied.entries().collect::<Vec<_>>(),[second]);
        assert!(copied.names(Some("a")).unwrap().is_empty());assert_eq!(copied.names(Some("b")).unwrap(),["k".to_owned()].into());
    }
    #[test]
    fn putting_a_drawing_away_again_replaces_its_entry() {
        let (old,new)=(entry(None,"k",AwayState::Discarded(3)),entry(None,"k",AwayState::Saved));
        let list=settled(&[old,new.clone()]);assert_eq!(list.entries().collect::<Vec<_>>(),[new]);
        assert!(list.put_away(entry(None,"../k",AwayState::Saved),"a").is_err());
    }
    #[test]
    fn what_a_later_version_wrote_stays_named_and_survives_every_rewrite() {
        let known=entry(Some("a"),"known",AwayState::Saved);let mut later=serde_json::to_value(&known).unwrap();later["future_option"]=json!({"enabled":true});later["name"]=json!(["changed type"]);
        let unknown=json!({"id":PortableId::random(),"store":{"window":"a","key":"unknown","volume":2},"state":"lent","until":[1,2]});
        let root=std::env::temp_dir().join(format!("capy-away-{}",PortableId::random()));
        let store=AwayList::storage(Arc::new(layer_core::package::store_io::NativeTransport::new(root.clone())));
        let written=||serde_json::from_slice::<Value>(&pollster::block_on(store.read()).unwrap().unwrap()).unwrap();
        pollster::block_on(async {
            store.publish(&serde_json::to_vec(&json!({"entries":[unknown,later],"future_section":[1]})).unwrap()).await.unwrap();
            let list=AwayList::read(&store).await.unwrap();
            assert_eq!(list.entries().collect::<Vec<_>>(),std::slice::from_ref(&known),"an unreadable hint reads as absent and an unknown state is never offered");
            assert_eq!(list.names(Some("a")).unwrap(),["known".to_owned(),"unknown".to_owned()].into());
            AwayList::update(&store,|list|list.begin_open(known.id,"a")).await.unwrap();
            AwayList::update(&store,|list|list.put_away(entry(Some("a"),"new",AwayState::Unsaved),"a")).await.unwrap();
        });
        let rewritten=written();later["check"]="a".into();
        assert_eq!((&rewritten["entries"][0],&rewritten["entries"][1],&rewritten["future_section"]),(&unknown,&later,&json!([1])));
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn a_damaged_or_full_list_is_refused_and_never_rewritten() {
        let root=std::env::temp_dir().join(format!("capy-away-{}",PortableId::random()));
        let store=AwayList::storage(Arc::new(layer_core::package::store_io::NativeTransport::new(root.clone())));
        let away=entry(None,"k",AwayState::Unsaved);let add=|name:usize|AwayEntry {name:Some("x".repeat(name)),..away.clone()};
        pollster::block_on(async {
            assert_eq!(AwayList::read(&store).await,Ok(AwayList::default()));assert!(!root.exists());
            AwayList::update(&store,|list|list.put_away(add(1),"a")?.resolve(away.id,"a",&window(&[]))).await.unwrap();
            assert!(AwayList::update(&store,|list|list.put_away(add(MAX_AWAY_BYTES as usize),"a")).await.is_err());
            assert_eq!(AwayList::read(&store).await.unwrap().entries().collect::<Vec<_>>(),[add(1)],"a list that would grow past its bound keeps what it had");
            for damaged in [b"{not json".as_slice(),b"[]",b"{}",br#"{"entries":{}}"#] {
                store.publish(damaged).await.unwrap();
                assert!(AwayList::read(&store).await.is_err() && AwayList::update(&store,Ok).await.is_err());
                assert_eq!(store.read().await.unwrap().unwrap(),damaged);
            }
        });
        for address in [json!({"id":away.id}),json!({"store":{"window":"a"}}),json!("k"),Value::Null] {
            let list:AwayList=serde_json::from_value(json!({"entries":[away,address]})).unwrap();
            assert_eq!(list.entries().collect::<Vec<_>>(),std::slice::from_ref(&away),"the readable entries stay usable");
            assert!(list.names(None).is_err(),"an entry without an address could name any drawing");
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
