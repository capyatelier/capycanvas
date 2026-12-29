use layer_core::{PortableId,package::session_store::check_store_key};
use serde::{Deserialize,Serialize};
use std::collections::{BTreeMap,BTreeSet};

#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
pub struct SourceVersion {pub key:String,pub generation:u64,pub sha256:String}
impl SourceVersion {
    pub fn capture(key:String,generation:u64,metadata:&str)->Result<Self,String> {
        use sha2::{Digest,Sha256};
        let sha256=Sha256::digest(metadata.as_bytes()).iter().map(|byte|format!("{byte:02x}")).collect();
        let source=Self {key,generation,sha256};source.validate()?;Ok(source)
    }
    pub fn validate(&self)->Result<(),String> {
        check_store_key(&self.key)?;
        if self.generation==0 || self.generation>super::MAX_SESSION_DRAWING_ID
            || self.sha256.len()!=64 || !self.sha256.bytes().all(|byte|byte.is_ascii_digit()||(b'a'..=b'f').contains(&byte)) {return Err("Invalid imported session identity".into());}Ok(())
    }
}
#[derive(Clone,Debug,Serialize,Deserialize)]
pub struct ImportRecord {
    pub source:SourceVersion,pub drawing:String,pub window:String,pub baseline:Option<PortableId>,pub complete:bool,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ImportedCopy {Unlisted,Missing,Untouched,Edited}
#[derive(Clone,Default,Serialize,Deserialize)]
pub struct ImportLedger {pub records:BTreeMap<String,ImportRecord>,pub windows:BTreeMap<String,String>,#[serde(default)] pub unreadable:BTreeSet<String>}
impl ImportLedger {
    pub fn validate(&self)->Result<(),String> {
        for (source,window) in &self.windows {check_store_key(source)?;check_store_key(window)?;}
        for source in &self.unreadable {check_store_key(source)?;}
        for (key,record) in &self.records {
            record.source.validate()?;check_store_key(&record.drawing)?;check_store_key(&record.window)?;
            if *key!=record.source.key || record.complete&&record.baseline.is_none() {return Err("Invalid imported session index".into());}
        }Ok(())
    }
    pub fn plan(&self,source:SourceVersion,copy:ImportedCopy,window:&str)->Result<Option<ImportRecord>,String> {
        source.validate()?;check_store_key(window)?;
        let previous=self.records.get(&source.key);
        let (same,complete)=previous.map_or((false,false),|previous|(previous.source==source,previous.complete));
        if same && (copy==ImportedCopy::Unlisted || complete && copy!=ImportedCopy::Missing) {return Ok(None);}
        let (drawing,baseline)=match previous {
            Some(previous) if copy==ImportedCopy::Untouched=>(previous.drawing.clone(),previous.baseline),
            Some(previous) if copy==ImportedCopy::Missing && !complete=>(previous.drawing.clone(),None),
            _=>(PortableId::random().to_string(),None),
        };
        Ok(Some(ImportRecord {source,drawing,window:window.into(),baseline,complete:false}))
    }
    pub fn stage(&mut self,record:ImportRecord) {self.records.insert(record.source.key.clone(),record);}
    pub fn published(&mut self,source:&str,generation:PortableId,complete:bool)->Result<(),String> {
        let record=self.records.get_mut(source).ok_or("Missing imported session identity")?;
        record.baseline=Some(generation);record.complete=complete;Ok(())
    }
}
pub fn merge_window(previous:&super::SessionManifest,source:&super::SessionManifest,bindings:&BTreeMap<u64,String>)->Result<super::SessionManifest,String> {
    previous.validate()?;source.validate()?;
    let mut used:std::collections::BTreeSet<_>=previous.drawings.iter().map(|drawing|drawing.id).chain(source.drawings.iter().map(|drawing|drawing.id)).collect();
    let mut next=1;let mut imported=Vec::new();let mut mapping=BTreeMap::new();let mut added=BTreeSet::new();
    for drawing in &source.drawings {
        let Some(key)=bindings.get(&drawing.id) else {continue;};check_store_key(key)?;
        let id=if let Some(existing)=previous.drawings.iter().find(|existing|existing.key==*key) {existing.id}
            else if previous.drawings.iter().any(|existing|existing.id==drawing.id) {
                while used.contains(&next) {next=next.checked_add(1).ok_or("Drawing identities are exhausted")?;}used.insert(next);next
            }else {drawing.id};
        if !previous.drawings.iter().any(|existing|existing.key==*key) {added.insert(id);}
        mapping.insert(drawing.id,id);imported.push(super::SessionDrawing {id,key:key.clone()});
    }
    let active=mapping.get(&source.active).copied().filter(|id|*id!=0).or_else(||(previous.active!=0).then_some(previous.active)).or_else(||imported.first().map(|drawing|drawing.id)).unwrap_or(0);
    let mut result=previous.stage(imported,active)?;
    for id in source.blocked.iter().copied().chain(source.restoring.iter().map(|attempt|attempt.id)) {
        if let Some(id)=mapping.get(&id) && added.contains(id) && !result.blocked.contains(id) {result.restoring.retain(|attempt|attempt.id!=*id);result.blocked.push(*id);}
    }
    if result.blocked!=previous.blocked && result.generation==previous.generation {result=result.next()?;}
    result.validate()?;Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn version(generation:u64)->SourceVersion {SourceVersion {key:"released".into(),generation,sha256:format!("{generation:064x}")}}
    #[test]
    fn an_import_touches_an_earlier_copy_only_while_this_window_lists_it() {
        use ImportedCopy::*;
        let copied=PortableId::random();
        let plan=|baseline,complete,generation,copy| {
            let mut ledger=ImportLedger::default();
            ledger.stage(ImportRecord {source:version(1),drawing:"copy".into(),window:"first".into(),baseline,complete});
            let planned=ledger.plan(version(generation),copy,"own").unwrap();
            planned.map(|record| {
                assert_eq!((record.source,record.window.as_str(),record.complete),(version(generation),"own",false));
                (record.drawing=="copy",record.baseline)
            })
        };
        let (nothing,fresh)=(None,Some((false,None)));let resumed=|baseline|Some((true,baseline));let at=Some(copied);
        for (copy,finished,unfinished,changed) in [
            (Unlisted,nothing,nothing,fresh),(Untouched,nothing,resumed(at),resumed(at)),
            (Edited,nothing,fresh,fresh),(Missing,fresh,resumed(None),fresh),
        ] {
            assert_eq!(plan(at,true,1,copy),finished,"finished, {copy:?}");
            assert_eq!(plan(at,false,1,copy),unfinished,"unfinished, {copy:?}");
            assert_eq!(plan(at,true,2,copy),changed,"the old app saved again, {copy:?}");
        }
        assert_eq!(plan(None,false,1,Missing),resumed(None));assert_eq!(plan(None,false,2,Missing),resumed(None));
        assert_eq!(plan(None,false,1,Edited),fresh,"a copy that got ahead of its record keeps its own key");
        assert!(!ImportLedger::default().plan(version(1),Unlisted,"own").unwrap().unwrap().complete,"a new source is always imported");
    }
    #[test]
    fn a_ledger_with_later_fields_still_loads() {
        let mut ledger=ImportLedger::default();let record=ledger.plan(version(1),ImportedCopy::Unlisted,"window").unwrap().unwrap();
        ledger.stage(record);ledger.published("released",PortableId::random(),true).unwrap();
        let mut value=serde_json::to_value(&ledger).unwrap();value["future_option"]=serde_json::json!({"enabled":true});
        value["records"]["released"]["source"]["future_option"]=serde_json::json!(1);
        serde_json::from_value::<ImportLedger>(value).unwrap().validate().unwrap();
    }
    #[test]
    fn unreadable_sources_stay_recorded_across_saves_and_older_ledgers_still_load() {
        let mut ledger:ImportLedger=serde_json::from_value(serde_json::json!({"records":{},"windows":{}})).unwrap();
        assert!(ledger.unreadable.is_empty());ledger.unreadable.insert("released".into());
        for _ in 0..3 {ledger=serde_json::from_slice(&serde_json::to_vec(&ledger).unwrap()).unwrap();ledger.validate().unwrap();}
        assert!(ledger.unreadable.contains("released"));
        ledger.unreadable.insert("not a key".into());assert!(ledger.validate().is_err());
    }
    #[test]
    fn importing_one_drawing_preserves_other_branches_and_inherits_quarantine_only_once() {
        use super::super::{SessionManifest,SessionDrawing};
        let source=SessionManifest::default().stage(vec![SessionDrawing {id:1,key:"released".into()},SessionDrawing {id:2,key:"closed".into()}],2).unwrap().begin_restore(1).unwrap();
        let previous=SessionManifest::default().stage(vec![SessionDrawing {id:1,key:"edited".into()}],1).unwrap();
        let bindings=[(1,"copy".into())].into_iter().collect();
        let merged=merge_window(&previous,&source,&bindings).unwrap();
        assert_eq!(merged.drawings.len(),2);assert!(merged.drawings.contains(&previous.drawings[0]));
        let copy=merged.drawings.iter().find(|drawing|drawing.key=="copy").unwrap();assert_ne!(copy.id,1);
        assert!(merged.drawings.iter().all(|drawing|drawing.key!="closed"));
        assert_eq!(merged.blocked,vec![copy.id]);assert!(merged.restoring.is_empty());
        let mut retried=merged.clone();retried.blocked.clear();
        let repeated=merge_window(&retried,&source,&bindings).unwrap();
        assert_eq!(repeated.drawings,merged.drawings);assert!(repeated.blocked.is_empty());
    }
}
