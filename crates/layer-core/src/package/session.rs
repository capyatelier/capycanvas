use super::registry::{self,RecordKind};
use super::{archive::{Directory, Member}, artwork_records, manifest::{Manifest, ManifestLimits, ManifestRead}, resources::{self, ResourceInventory, ResourceReader}, selection_records, transfer::TransferLayout, transport::BackingReader, ImmutableBacking};
use crate::{authored::{Artwork, ArtworkCapture, CaptureCheckpoint, Handle, OccurrenceHandle, PortableId, SourceTarget, Support, WorkingState}, Document, Edit, Editor, HistoryEntry, ProjectLimits};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::{BTreeMap, BTreeSet}, sync::{Arc, atomic::{AtomicBool, Ordering}}};

#[derive(Clone, Debug)]
pub struct EditorCapture {
    pub(crate) artwork: ArtworkCapture,
    pub(crate) document: Document,
    pub(crate) undo: Vec<(Edit,u64)>,
    pub(crate) redo: Vec<(Edit,u64)>,
    pub(crate) next_checkpoint: u64,
    pub(crate) captured_checkpoint: CaptureCheckpoint,
    pub(crate) clocks: Option<crate::effects::EffectClocks>,
}
type HistoryDocuments=Vec<(Document,u64)>;
impl EditorCapture {
    pub fn retained_tiles(&self)->crate::raster_storage::RetainedTiles {
        let editor=Editor {document:self.document.clone(),undo:self.undo.iter().map(|(edit,checkpoint)|HistoryEntry::new(edit.clone(),*checkpoint)).collect(),
            redo:self.redo.iter().map(|(edit,checkpoint)|HistoryEntry::new(edit.clone(),*checkpoint)).collect(),checkpoint:self.artwork.checkpoint.edit_checkpoint,next_checkpoint:self.next_checkpoint,ledger:Default::default(),memory_dirty:false,amends:Vec::new(),refreshes:Vec::new()};
        editor.retained_tiles()
    }
    pub fn artwork(&self)->&ArtworkCapture {&self.artwork}
    pub fn artwork_mut(&mut self)->&mut ArtworkCapture {&mut self.artwork}
    pub fn with_clocks(mut self, clocks: crate::effects::EffectClocks) -> Self {
        self.clocks = Some(clocks);
        self
    }
    pub fn trusted_programs(&self)->Result<super::TrustedPrograms,String> {
        self.validate_identity()?;
        let mut roots=crate::RootInventory::default();roots.document(&self.document);roots.artwork(&self.artwork.artwork);
        for (edit,_) in self.undo.iter().chain(&self.redo) {edit.roots(&mut roots);}
        super::TrustedPrograms::from_roots(&roots)
    }
    pub(crate) fn validate_identity(&self)->Result<(),String> {
        if self.artwork.checkpoint!=self.captured_checkpoint || self.artwork.checkpoint.document!=self.document.artwork.id || self.artwork.artwork.id!=self.document.artwork.id
            || self.artwork.checkpoint.owner!=self.document.owner || self.artwork.checkpoint.artwork_generation!=self.document.revision
            || self.artwork.checkpoint.working_generation!=self.document.working.generation {return Err("Session capture identity changed".into());}
        Ok(())
    }
    fn documents(&self,cancel:&AtomicBool)->Result<(Document,HistoryDocuments,HistoryDocuments),String> {
        active(cancel)?;self.validate_identity()?;
        let mut current=self.document.clone();
        current.artwork=(*self.artwork.artwork).clone();
        let current_cp=self.artwork.checkpoint.edit_checkpoint;
        let captured_output=current.artwork.outputs.get(current.artwork.default_output).ok_or("Missing session output")?.clone();
        let elapsed=captured_output.context.elapsed;
        let history=|entries:&[(Edit,u64)]|->Result<Vec<(Document,u64)>,String> {
            let mut document=self.document.clone();document.revision=0;document.working.generation=0;let mut states=Vec::with_capacity(entries.len());
            for (edit,checkpoint) in entries.iter().rev() {
                active(cancel)?;
                match edit {Edit::SetRaster {target,revision}=>document.swap_raster(*target,revision.clone()),edit=>document.apply_history(edit.clone())}.map_err(|e|e.to_string())?;
                let current_output=document.artwork.outputs.get(document.artwork.default_output).ok_or("Missing session output")?;
                let next=if *checkpoint==current_cp {
                    (*current_output!=captured_output).then(||captured_output.clone())
                } else {
                    self.clocks.as_ref().map(|clocks|clocks.context(&document.artwork,elapsed,elapsed))
                        .filter(|context|*context!=current_output.context).map(|context|crate::Output {context,..current_output.clone()})
                };
                let mut copy=document.clone();
                if let Some(output)=next {*copy.artwork.outputs.get_mut(copy.artwork.default_output).ok_or("Missing session output")?=output;}
                states.push((copy,*checkpoint));
            }
            Ok(states)
        };
        Ok((current.clone(),history(&self.undo)?,history(&self.redo)?))
    }
}
impl Editor {
    pub fn validate_checkpoint(&self,checkpoint:u64)->Result<(),crate::DocumentError> {
        if checkpoint>=self.next_checkpoint {return Err(crate::DocumentError::InvalidLayerOperation("Invalid saved checkpoint"));}
        Ok(())
    }
    pub fn capture_session(&self,capture:ArtworkCapture)->Result<EditorCapture,crate::DocumentError> {
        self.capture_session_from(&self.document,capture)
    }
    pub fn capture_session_from(&self,document:&Document,capture:ArtworkCapture)->Result<EditorCapture,crate::DocumentError> {
        let Editor {document:live,undo,redo,checkpoint:edit_checkpoint,next_checkpoint,..}=self;
        let Document {artwork,working,revision,owner,..}=document;
        let checkpoint=capture.checkpoint;
        if artwork.id!=live.artwork.id || *owner!=live.owner
            || checkpoint.document!=artwork.id || checkpoint.owner!=*owner
            || checkpoint.artwork_generation!=*revision || checkpoint.working_generation!=working.generation
            || checkpoint.edit_checkpoint!=*edit_checkpoint {return Err(crate::DocumentError::InvalidLayerOperation("Session capture is stale"));}
        let mut doc_roots = crate::RootInventory::default();
        doc_roots.document(document);
        let has_unpublished = doc_roots.rasters.iter().any(|root| root.try_data().is_none())
            || undo.iter().chain(redo.iter()).any(|entry| {
                let mut roots = Vec::new();
                entry.edit.raster_roots(&mut roots);
                roots.iter().any(|root| root.try_data().is_none())
            });
        if has_unpublished {
            return Err(crate::DocumentError::InvalidLayerOperation(
                "Wait for the preceding raster edit",
            ));
        }
        let undo=undo.iter().map(|e|(e.edit.clone(),e.checkpoint)).collect();
        let redo=redo.iter().map(|e|(e.edit.clone(),e.checkpoint)).collect();
        Ok(EditorCapture {artwork:capture,document:document.clone(),undo,redo,next_checkpoint:*next_checkpoint,captured_checkpoint:checkpoint,clocks:None})
    }
}
fn active(cancel:&AtomicBool)->Result<(),String> {if cancel.load(Ordering::Relaxed) {Err("Session operation cancelled".into())}else{Ok(())}}

#[derive(Clone,Debug,Serialize,Deserialize)]
#[serde(untagged)]
enum WorkingSelection {Index(usize),Inline(Value)}
#[derive(Clone,Debug,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WorkingRecord {
    pub(crate) generation:u64, selection:Option<WorkingSelection>, selection_overlays:crate::authored::SelectionOverlays,
    layer_selection:BTreeSet<OccurrenceHandle>,layer_anchor:Option<OccurrenceHandle>,solo_visibility:Option<BTreeMap<OccurrenceHandle,bool>>,
    occurrence:Option<OccurrenceHandle>,target:Option<SourceTarget>,inspect_mask:Option<OccurrenceHandle>,view_origin:[i64;2],
}
impl WorkingRecord {
    pub(crate) fn capture(working:&WorkingState,resources:&mut ResourceInventory,selections:&mut Vec<Value>,versions:&mut BTreeMap<Vec<u8>,usize>,size:&mut crate::JsonSize)->Result<Self,String> {
        let WorkingState {generation,selection,selection_overlays,layer_selection,layer_anchor,solo_visibility,occurrence,target,inspect_mask,view_origin,vector_items:_}=working;
        let selection=selection.as_ref().map(|s| {
            let encoded=selection_records::encode_selection(s,resources)?;
            let key=serde_json::to_vec(&encoded).map_err(|e|e.to_string())?;
            let index=if let Some(&index)=versions.get(&key) {index}else {
                let index=selections.len();
                size.add_item(crate::json_bytes_metrics(&key));
                versions.insert(key,index);selections.push(encoded);index
            };
            Ok::<_,String>(WorkingSelection::Index(index))
        }).transpose()?;
        Ok(Self {generation:*generation,selection,
            selection_overlays:selection_overlays.clone(),layer_selection:layer_selection.clone(),layer_anchor:*layer_anchor,solo_visibility:solo_visibility.clone(),occurrence:*occurrence,target:*target,inspect_mask:*inspect_mask,view_origin:*view_origin})
    }
    fn with_selection(&self,selection:Option<crate::Selection>)->WorkingState {
        WorkingState {generation:self.generation,selection,
            selection_overlays:self.selection_overlays.clone(),layer_selection:self.layer_selection.clone(),layer_anchor:self.layer_anchor,solo_visibility:self.solo_visibility.clone(),occurrence:self.occurrence,target:self.target,inspect_mask:self.inspect_mask,view_origin:self.view_origin,vector_items:None}
    }
}
const INDEX_CHUNK:usize=64;
const INDEX_BOUNDARY:u32=8;
#[derive(Clone,Debug,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ObjectVersion {pub(crate) record:Value,#[serde(alias="tiles")] index:Option<Vec<usize>>,}
fn indexed_field(record:&Value)->Option<&'static str> {
    match record["type"].as_str().and_then(registry::descriptor)?.kind {
        RecordKind::PaintSource|RecordKind::CoverageSource|RecordKind::Image=>Some("tiles"),
        RecordKind::VectorObject=>Some("items"),
        _=>None,
    }
}
impl ObjectVersion {
    pub(crate) fn capture(mut record:Value,chunks:&mut Vec<Vec<Value>>,versions:&mut BTreeMap<Vec<u8>,usize>)->Result<Self,String> {
        let index=if let Some(field)=indexed_field(&record) {
            record["data"].as_object_mut().ok_or("Invalid session object data")?.remove(field).map(|value| {
                let entries=value.as_array().ok_or("Invalid captured session index")?;
                let mut groups=Vec::new();let mut group=Vec::new();
                for entry in entries {
                    let boundary=crc32fast::hash(&serde_json::to_vec(entry).map_err(|e|e.to_string())?).is_multiple_of(INDEX_BOUNDARY);
                    group.push(entry.clone());
                    if boundary||group.len()==INDEX_CHUNK {groups.push(std::mem::take(&mut group));}
                }
                if !group.is_empty() {groups.push(group);}
                groups.into_iter().map(|chunk| {
                    let key=serde_json::to_vec(&chunk).map_err(|e|e.to_string())?;
                    Ok(if let Some(index)=versions.get(&key) {*index}else {let index=chunks.len();versions.insert(key,index);chunks.push(chunk);index})
                }).collect::<Result<Vec<_>,String>>()
            }).transpose()?
        }else{None};
        Ok(Self {record,index})
    }
    pub(crate) fn expanded_size(&self,chunks:&[Vec<Value>],limits:ProjectLimits)->Result<usize,OpenFailure> {
        if !self.record.is_object() || !self.record["data"].is_object() {return Err("Invalid session object data".into());}
        let mut size=crate::json_len(&self.record).saturating_add(32);
        let field=indexed_field(&self.record);
        if let Some(indices)=&self.index {
            let limit=match field {Some("tiles")=>None,Some(_)=>Some(super::vector_records::MAX_RECORDS),None=>return Err("Invalid session index".into())};
            if field.is_some_and(|field|self.record["data"].get(field).is_some()) || indices.is_empty()
                || limit.is_some_and(|limit|indices.len()>limit) {return Err("Invalid session index".into());}
            let mut entries=0usize;
            for chunk in indices {
                let chunk=chunks.get(*chunk).ok_or("Unknown session index chunk")?;
                if chunk.is_empty() || chunk.len()>INDEX_CHUNK {return Err("Invalid session index chunk".into());}
                entries=entries.saturating_add(chunk.len());size=size.saturating_add(crate::json_len(chunk));
            }
            if limit.is_some_and(|limit|entries>limit) {return Err(OpenFailure::Unsupported("Session index exceeds admission".into()));}
        } else if field.is_some_and(|field|self.record["data"].get(field).is_some()) {return Err("Unexpected session index".into());}
        if size as u64>limits.metadata_bytes {return Err(OpenFailure::Unsupported("Expanded session object exceeds admission".into()));}
        Ok(size)
    }
    pub(crate) fn expand(&self,chunks:&[Vec<Value>],limits:ProjectLimits)->Result<Value,OpenFailure> {
        self.expanded_size(chunks,limits)?;let mut record=self.record.clone();
        if let (Some(indices),Some(field))=(&self.index,indexed_field(&self.record)) {record["data"][field]=Value::Array(indices.iter().flat_map(|index|chunks[*index].iter().cloned()).collect());}
        Ok(record)
    }
}
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct StateRecord {objects:Vec<usize>,outputs:Vec<Value>,working:WorkingRecord,checkpoint:u64}
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionRecord<R=Vec<Value>> {
    format:String,version:u32,checkpoint:CaptureCheckpoint,next_checkpoint:u64,next_stroke_id:u64,
    layout:TransferLayout,root:Value,default_output:Value,artwork_metadata:Option<Value>,
    metadata:Value,metadata_profiles:Vec<Value>,objects:Vec<ObjectVersion>,#[serde(alias="tile_chunks")] index_chunks:Vec<Vec<Value>>,#[serde(default,skip_serializing_if="Vec::is_empty")] selections:Vec<Value>,resources:R,extension_records:BTreeMap<PortableId,Value>,extension_resources:Vec<PortableId>,current:StateRecord,undo:Vec<StateRecord>,redo:Vec<StateRecord>,
}
impl<R> SessionRecord<R> {
    fn with_resources<T>(self,resources:T)->SessionRecord<T> {
        let Self {format,version,checkpoint,next_checkpoint,next_stroke_id,layout,root,default_output,artwork_metadata,metadata,metadata_profiles,objects,index_chunks,selections,resources:_,extension_records,extension_resources,current,undo,redo}=self;
        SessionRecord {format,version,checkpoint,next_checkpoint,next_stroke_id,layout,root,default_output,artwork_metadata,metadata,metadata_profiles,objects,index_chunks,selections,resources,extension_records,extension_resources,current,undo,redo}
    }
}
fn keep_used<'a,T>(versions:&mut Vec<T>,uses:impl Iterator<Item=&'a mut usize>)->Result<(),OpenFailure> {
    let mut stored=std::mem::take(versions).into_iter().map(Some).collect::<Vec<_>>();let mut kept=BTreeMap::new();
    for index in uses {
        if let std::collections::btree_map::Entry::Vacant(entry)=kept.entry(*index) {
            versions.push(stored.get_mut(*index).and_then(Option::take).ok_or("Unknown session record version")?);entry.insert(versions.len()-1);
        }
        *index=kept[index];
    }
    Ok(())
}
pub(crate) fn picture_alone(session:Value)->Result<Value,OpenFailure> {
    let mut record:SessionRecord=serde_json::from_value(session).map_err(|error|error.to_string())?;
    record.undo.clear();record.redo.clear();
    keep_used(&mut record.objects,record.current.objects.iter_mut())?;
    keep_used(&mut record.index_chunks,record.objects.iter_mut().filter_map(|object|object.index.as_mut()).flatten())?;
    keep_used(&mut record.selections,match &mut record.current.working.selection {Some(WorkingSelection::Index(index))=>Some(index),_=>None}.into_iter())?;
    let needed=record.needed_resources()?;
    record.resources.retain(|value|identity(value).is_ok_and(|id|needed.contains(&id)));
    serde_json::to_value(record).map_err(|error|error.to_string().into())
}
pub(crate) fn state_selection<'a>(state:&'a Value,selections:Option<&'a [Value]>)->Option<(Option<usize>,&'a Value)> {
    let selection=state.get("working")?.get("selection")?;
    if selection.is_null() {return None;}
    if let Some(index)=selection.as_u64().and_then(|n|usize::try_from(n).ok()) {
        return selections.and_then(|table|table.get(index)).map(|value|(Some(index),value));
    }
    Some((None,selection))
}
#[cfg(test)]
thread_local! {
    static STATE_MANIFEST_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn state_reader<'a>(
    manifest: &'a Manifest,
    resource_pack: &'a ImmutableBacking,
    cancel: &'a AtomicBool,
    resource_limits: ProjectLimits,
    budget: &crate::MemoryBudget,
    store: Option<&'a super::session_store::StoreResources>,
    programs: &super::TrustedPrograms,
) -> ResourceReader<'a> {
    let mut reader = ResourceReader::with_budget(manifest, resource_pack, cancel, resource_limits, budget.clone());
    if let Some(store) = store {
        reader.store = Some(store);
        reader.admission = store.admission.clone();
        reader.waits = true;
    }
    reader.private = true;
    reader.trusted_programs = programs.clone();
    reader
}

pub(super) fn identity(resource:&Value)->Result<PortableId,String> {
    resource["id"].as_str().ok_or("Missing session resource identity")?.parse().map_err(str::to_string)
}
impl SessionRecord {
    fn selection<'a>(&'a self,state:&'a StateRecord)->Result<Option<&'a Value>,String> {
        match &state.working.selection {
            None=>Ok(None),
            Some(WorkingSelection::Index(index))=>self.selections.get(*index).map(Some).ok_or_else(||"Unknown session selection".into()),
            Some(WorkingSelection::Inline(value))=>Ok(Some(value)),
        }
    }
    fn needed_resources(&self)->Result<BTreeSet<PortableId>,OpenFailure> {
        let nodes=ManifestLimits::default().traversal_nodes;
        let resources=self.resources.iter().map(|value|Ok((identity(value)?,value))).collect::<Result<BTreeMap<_,_>,String>>()?;
        let mut needed=self.extension_resources.iter().copied().collect::<BTreeSet<_>>();
        if needed.iter().any(|id|!resources.contains_key(id)) {return Err("Missing preserved session resource".into());}
        let inline=std::iter::once(&self.current).chain(&self.undo).chain(&self.redo)
            .filter_map(|state|match &state.working.selection {Some(WorkingSelection::Inline(selection))=>Some(selection),_=>None});
        let mut references=Vec::new();
        for value in self.objects.iter().map(|object|&object.record).chain(self.index_chunks.iter().flatten()).chain(&self.selections).chain(inline)
            .chain(&self.artwork_metadata).chain(&self.metadata_profiles).chain(needed.iter().map(|id|resources[id])) {
            references.extend(super::references(value,nodes)?);
        }
        while let Some(id)=references.pop() {
            if let Some(resource)=resources.get(&id) && needed.insert(id) {references.extend(super::references(resource,nodes)?);}
        }
        Ok(needed)
    }
    fn manifest(&self,state:&StateRecord,directory:&Directory,limits:ProjectLimits)->Result<Manifest,OpenFailure> {
        #[cfg(test)]
        STATE_MANIFEST_BUILDS.with(|count| count.set(count.get() + 1));
        if state.objects.len()>ManifestLimits::default().graph.objects {return Err(OpenFailure::Unsupported("Session object graph exceeds admission".into()));}
        let mut expanded=0usize;
        for index in &state.objects {
            expanded=expanded.saturating_add(self.objects.get(*index).ok_or("Unknown session object version")?.expanded_size(&self.index_chunks,limits)?);
            if expanded as u64>limits.metadata_bytes {return Err(OpenFailure::Unsupported("Expanded session state exceeds admission".into()));}
        }
        let objects=state.objects.iter().map(|index|self.objects.get(*index).ok_or("Unknown session object version")?.expand(&self.index_chunks,limits)).collect::<Result<Vec<_>,OpenFailure>>()?;
        let resources=self.resources.iter().map(|value|Ok((identity(value)?,value))).collect::<Result<BTreeMap<_,_>,String>>()?;
        let mut needed=std::collections::BTreeSet::new();
        let mut pending=super::references(&Value::Array(objects.clone()),ManifestLimits::default().traversal_nodes)?;
        if let Some(selection)=self.selection(state)? {pending.extend(super::references(selection,ManifestLimits::default().traversal_nodes)?);}
        if let Some(metadata)=&self.artwork_metadata {pending.extend(super::references(metadata,ManifestLimits::default().traversal_nodes)?);}
        for profile in &self.metadata_profiles {pending.extend(super::references(profile,ManifestLimits::default().traversal_nodes)?);}
        while let Some(id)=pending.pop() {
            if let Some(resource)=resources.get(&id) && needed.insert(id) {pending.extend(super::references(resource,ManifestLimits::default().traversal_nodes)?);}
        }
        let resource_records=needed.iter().map(|id|resources[id].clone()).collect::<Vec<_>>();
        let mut value=json!({"format":"capy.canvas","version":1,"document":self.checkpoint.document,"root":self.root,
            "objects":objects,"resources":resource_records,"outputs":state.outputs,"default_output":self.default_output});
        if let Some(metadata)=&self.artwork_metadata {value["metadata"]=metadata.clone();}
        let bytes=serde_json::to_vec(&value).map_err(|e|e.to_string())?;
        match Manifest::parse_private(&bytes,directory,ManifestLimits {metadata_bytes:limits.metadata_bytes.min(usize::MAX as u64) as usize,..Default::default()})? {
            ManifestRead::Known(manifest) if matches!(manifest.support,Support::Editable)=>Ok(manifest),
            _=>Err(OpenFailure::Unsupported("Unsupported session artwork".into())),
        }
    }
}

#[derive(Default)]
struct StateEncoder {inventory:ResourceInventory,records:Vec<ObjectVersion>,versions:BTreeMap<Vec<u8>,usize>,index_chunks:Vec<Vec<Value>>,index_versions:BTreeMap<Vec<u8>,usize>,selections:Vec<Value>,selection_versions:BTreeMap<Vec<u8>,usize>,size:crate::JsonSize}
impl StateEncoder {
    fn capture(&mut self,document:&Document,checkpoint:u64,cancel:&AtomicBool)->Result<StateRecord,String> {
            active(cancel)?;let art=&document.artwork;
            if art.paint.iter().any(|(_,_,s)|!s.operations.is_empty())||art.coverage.iter().any(|(_,_,s)|!s.operations.is_empty()){return Err("Wait for the current edit before checkpointing".into());}
            let (objects,next)=artwork_records::encode_with_inventory(art,cancel,std::mem::take(&mut self.inventory))?;self.inventory=next;
            let mut indices=Vec::with_capacity(objects.len());
            for record in objects {
                let chunks=self.index_chunks.len();
                let object=ObjectVersion::capture(record,&mut self.index_chunks,&mut self.index_versions)?;
                for chunk in &self.index_chunks[chunks..] {self.size.add_item(crate::json_metrics(chunk));}
                let key=serde_json::to_vec(&object).map_err(|e|e.to_string())?;
                let index=if let Some(index)=self.versions.get(&key) {*index}else {let index=self.records.len();self.size.add_item(crate::json_bytes_metrics(&key));self.versions.insert(key,index);self.records.push(object);index};
                indices.push(index);
            }
            let working=WorkingRecord::capture(&document.working,&mut self.inventory,&mut self.selections,&mut self.selection_versions,&mut self.size)?;
            Ok(StateRecord {objects:indices,outputs:art.outputs.iter().map(|(_,id,_)|resources::reference(id)).collect(),working,checkpoint})
    }
}
#[derive(Clone,Debug)]
pub struct SessionMetadata {pub value:Value,pub profiles:Vec<crate::color::ColorProfile>}
impl From<Value> for SessionMetadata {fn from(value:Value)->Self {Self {value,profiles:Vec::new()}}}
impl SessionMetadata {
    pub(crate) fn encode_profiles(&self,inventory:&mut ResourceInventory)->Result<Vec<Value>,String> {
        if self.profiles.len()>ManifestLimits::default().resources {return Err("Too many session profiles".into());}
        self.profiles.iter().map(|profile| {
            if matches!(profile,crate::color::ColorProfile::Icc(bytes) if bytes.is_empty() || bytes.len()>crate::color::source::MAX_PROFILE_BYTES) {return Err("Invalid session ICC profile size".into());}
            inventory.profile(profile)
        }).collect()
    }
}
pub(crate) fn decode_profiles(profiles:&[Value],reader:&mut ResourceReader<'_>)->Result<Vec<crate::color::ColorProfile>,String> {
    if profiles.len()>ManifestLimits::default().resources {return Err("Too many session profiles".into());}
    profiles.iter().map(|profile|reader.profile(profile).map_err(|error|error.to_string())).collect()
}
pub(crate) struct SessionDraft {
    record:SessionRecord,
    pub(crate) inventory:ResourceInventory,
    pub(crate) opaque:Vec<Arc<crate::authored::OpaqueResource>>,
    pub(crate) trusted_programs:super::TrustedPrograms,
    pub(crate) whole:bool,
}
impl SessionDraft {
    pub(crate) fn capture(capture:&EditorCapture,metadata:SessionMetadata,bound:u64,node_bound:usize,cancel:&AtomicBool)->Result<Self,String> {
        let (current,undo,redo)=capture.documents(cancel)?;
        let mut history:Vec<_>=undo.iter().map(|state|(false,state)).chain(redo.iter().map(|state|(true,state))).collect();
        let (mut draft,mut fitted)=Self::encode(capture,&current,&history,&metadata,bound,node_bound,cancel)?;
        if fitted<history.len() {
            if redo.is_empty() {history.truncate(fitted);}else {history.sort_by_key(|(redo,_)|!redo);}
            loop {
                (draft,fitted)=Self::encode(capture,&current,&history,&metadata,bound,node_bound,cancel)?;
                if fitted==history.len() {break;}
                history.truncate(fitted);
            }
            draft.whole=false;
        }
        Ok(draft)
    }
    fn encode(capture:&EditorCapture,current:&Document,history:&[(bool,&(Document,u64))],metadata:&SessionMetadata,bound:u64,node_bound:usize,cancel:&AtomicBool)->Result<(Self,usize),String> {
        let mut encoder=StateEncoder::default();encoder.inventory.private=true;
        let current_state=encoder.capture(current,capture.artwork.checkpoint.edit_checkpoint,cancel)?;
        let metadata_profiles=metadata.encode_profiles(&mut encoder.inventory)?;
        current.artwork.metadata.validate()?;
        let mut artwork_metadata=serde_json::Map::new();
        for (kind,bytes) in ["exif","xmp","iptc"].into_iter().zip(current.artwork.metadata.blocks()) {
            if let Some(bytes)=bytes {artwork_metadata.insert(kind.into(),encoder.inventory.bytes("capy.photo-metadata/1",bytes,json!({"kind":kind}))?);}
        }
        let opaque:Vec<_>=encoder.inventory.with_opaque(current.artwork.extensions.resources.values().cloned())?.into_iter().filter(|r|!encoder.inventory.entries.contains_key(&r.id)).collect();
        let art=&current.artwork;
        let mut record=SessionRecord {format:"capy.session".into(),version:1,checkpoint:capture.artwork.checkpoint,next_checkpoint:capture.next_checkpoint,next_stroke_id:current.next_stroke_id,
            layout:TransferLayout::capture(art),root:resources::reference(art.compositions.id(art.root).ok_or("Missing session root")?),
            default_output:resources::reference(art.outputs.id(art.default_output).ok_or("Missing session output")?),
            artwork_metadata:(!artwork_metadata.is_empty()).then_some(Value::Object(artwork_metadata)),metadata:metadata.value.clone(),metadata_profiles,objects:Vec::new(),index_chunks:Vec::new(),selections:Vec::new(),resources:Vec::new(),
            extension_records:art.extensions.records.clone(),extension_resources:art.extensions.resources.keys().copied().collect(),current:current_state,undo:Vec::new(),redo:Vec::new()};
        let mut record_size=crate::json_metrics(&record);
        for resource in &opaque {record_size.add_item(crate::json_metrics(&resource.record(json!({"pack":format!("packs/{}.bin",resource.id),"offset":u64::MAX.to_string()}))));}
        let mut fitted=0;
        for (redo,(document,checkpoint)) in history {
            let state=encoder.capture(document,*checkpoint,cancel)?;
            record_size.add_item(crate::json_metrics(&state));
            let total=record_size.saturating_add(encoder.size).saturating_add(encoder.inventory.stored);
            if total.bytes as u64>bound || total.nodes>node_bound {break;}
            if *redo {record.redo.push(state);}else {record.undo.push(state);}
            fitted+=1;
        }
        let opaque:Vec<_>=encoder.inventory.with_opaque(current.artwork.extensions.resources.values().cloned())?.into_iter().filter(|r|!encoder.inventory.entries.contains_key(&r.id)).collect();
        let StateEncoder {inventory,records,index_chunks,selections,..}=encoder;record.objects=records;record.index_chunks=index_chunks;record.selections=selections;
        Ok((Self {record,inventory,opaque,trusted_programs:capture.trusted_programs()?,whole:true},fitted))
    }
    pub(crate) fn spatial_order(&self)->BTreeMap<PortableId,(usize,u32,u32)> {
        let mut order=BTreeMap::new();
        for (layer,object) in self.record.objects.iter().enumerate() {
            for &chunk in object.index.iter().flatten() {
                for tile in &self.record.index_chunks[chunk] {
                    if let (Some(id),Ok([x,y]))=(tile["resource"]["ref"].as_str().and_then(|id|id.parse().ok()),serde_json::from_value::<[u32;2]>(tile["coordinate"].clone())) {order.entry(id).or_insert((layer,y,x));}
                }
            }
        }order
    }
    pub(crate) fn packed_metadata<T:Serialize>(self,resources:T,extents:&BTreeMap<PortableId,u64>)->Result<Vec<u8>,String> {
        #[derive(Serialize)]
        struct Packed<'a,R> {format:&'static str,version:u32,session:SessionRecord<R>,extents:&'a BTreeMap<PortableId,u64>}
        serde_json::to_vec(&Packed {format:"capy.session.packed",version:2,session:self.record.with_resources(resources),extents}).map_err(|error|error.to_string())
    }
}

pub struct OpenSession {pub editor:Editor,pub metadata:SessionMetadata}
pub(crate) struct RestoredSession {pub(crate) session:OpenSession,pub(crate) locked:bool}
pub(crate) fn validate_history_checkpoints(current:u64,next:u64,undo:impl IntoIterator<Item=u64>,redo:impl IntoIterator<Item=u64>)->Result<(),String> {
    if current>=next {return Err("Invalid session history checkpoint".into());}
    let mut previous=current;
    for checkpoint in undo {if checkpoint>previous {return Err("Invalid Undo checkpoint order".into());}previous=checkpoint;}
    previous=current;
    for checkpoint in redo {if checkpoint<previous || checkpoint>=next {return Err("Invalid Redo checkpoint order".into());}previous=checkpoint;}
    Ok(())
}


fn difference(before:&Document,after:&Document)->Result<Edit,String> {
    for artwork in [&before.artwork,&after.artwork] {
        let Artwork {id:_,root:_,compositions:_,stacks:_,occurrences:_,paint:_,coverage:_,effects:_,objects:_,vectors:_,selections:_,guides:_,outputs:_,import_reports:_,import_notes:_,default_output:_,metadata:_,extensions:_}=artwork;
    }
    if before.artwork.id!=after.artwork.id || before.artwork.root!=after.artwork.root || before.artwork.default_output!=after.artwork.default_output
        || before.artwork.metadata!=after.artwork.metadata || before.artwork.extensions!=after.artwork.extensions {return Err("Inconsistent session history roots".into());}
    let mut edits=Vec::new();
    macro_rules! store {
        ($store:ident,$variant:ident)=>{{
            let a=&before.artwork.$store;let b=&after.artwork.$store;
            if a.capacity()!=b.capacity() {return Err("Inconsistent session history layout".into());}
            for index in 0..a.capacity() {
                let handle=Handle::from_index(index as u32);let id=a.id(handle).ok_or("Missing session handle")?;
                if b.id(handle)!=Some(id) {return Err("Conflicting session history identity".into());}
                if a.get(handle)!=b.get(handle) {edits.push(Edit::$variant(crate::RecordChange{handle,id,value:b.get(handle).cloned()}));}
            }
        }};
    }
    store!(compositions,Composition);store!(stacks,Stack);store!(occurrences,Occurrence);store!(paint,Paint);store!(coverage,Coverage);
    store!(effects,Effect);store!(objects,ImageObject);store!(vectors,Vector);store!(selections,SavedSelection);store!(guides,Guides);store!(outputs,Output);store!(import_reports,ImportReport);store!(import_notes,ImportNote);
    let mut working=after.working.clone();working.generation=before.working.generation;
    if before.working!=working {edits.push(Edit::Working(after.working.clone()));}
    Ok(Edit::Batch(edits))
}
fn intern_artwork(art:&mut Artwork,state:&StateRecord,objects:&[ObjectVersion],documents:&[Document],owners:&[Option<usize>])->Result<(),String> {
    for index in &state.objects {
        let object=&objects.get(*index).ok_or("Unknown session object version")?.record;
        let id:PortableId=object["id"].as_str().ok_or("Missing session object identity")?.parse().map_err(str::to_string)?;
        if let Some(owner)=owners[*index] {
            let previous=&documents[owner].artwork;
            macro_rules! reuse {
                ($store:ident)=>{{let h=art.$store.resolve(id).ok_or("Missing interned session record")?;
                    let value=previous.$store.get(previous.$store.resolve(id).ok_or("Missing previous session record")?).ok_or("Missing previous session record")?.clone();
                    *art.$store.get_mut(h).ok_or("Missing session record")?=value;}};
            }
            match object["type"].as_str().and_then(registry::descriptor).map(|record|record.kind) {
                Some(RecordKind::Composition)=>reuse!(compositions),Some(RecordKind::Stack)=>reuse!(stacks),Some(RecordKind::Occurrence)=>{
                    let handle=art.occurrences.resolve(id).ok_or("Missing interned session record")?;
                    let reduction=art.occurrences.get(handle).and_then(|occurrence|occurrence.color_reduction);
                    reuse!(occurrences);
                    art.occurrences.get_mut(handle).ok_or("Missing session record")?.color_reduction=reduction;
                },
                Some(RecordKind::PaintSource)=>reuse!(paint),Some(RecordKind::CoverageSource)=>reuse!(coverage),Some(RecordKind::Effect)=>reuse!(effects),
                Some(RecordKind::ImageObject)=>reuse!(objects),
                Some(RecordKind::VectorObject)=>{if art.vectors.resolve(id).is_some() {reuse!(vectors)} else {reuse!(objects)}},
                Some(RecordKind::Image)=>{},
                Some(RecordKind::Selection)=>reuse!(selections),Some(RecordKind::Guides)=>reuse!(guides),Some(RecordKind::Output)=>reuse!(outputs),Some(RecordKind::ImportReport)=>reuse!(import_reports),Some(RecordKind::ImportNote)=>reuse!(import_notes),_=>return Err("Unsupported interned session record".into()),
            }
        }
    }
    Ok(())
}

pub fn open_parts(metadata:&[u8],resource_pack:ImmutableBacking,limits:ProjectLimits,cancel:&AtomicBool)->Result<OpenSession,String> {
    open_parts_with_programs(metadata,resource_pack,limits,cancel,&super::TrustedPrograms::default())
}
#[derive(Debug)]
pub(crate) enum OpenFailure { Invalid(String), Unsupported(String), Io(String), MemoryBudgetExceeded, Uncovered }
impl OpenFailure {
    pub(crate) fn read(message:String)->Self {if crate::tile_io::damaged(&message) {Self::Invalid(message)}else {Self::Io(message)}}
    pub(crate) fn damage(self)->Result<String,Self> {match self {Self::Invalid(message)=>Ok(message),failure=>Err(failure)}}
    pub(crate) fn message(self)->String {match self {Self::Invalid(message)|Self::Unsupported(message)|Self::Io(message)=>message,Self::MemoryBudgetExceeded|Self::Uncovered=>crate::MEMORY_BUDGET_EXCEEDED.into()}}
}
impl From<OpenFailure> for String {fn from(error:OpenFailure)->Self {error.message()}}
pub(crate) fn validate_format(value:&Value)->Result<(),OpenFailure> {
    let format=value.get("format").and_then(Value::as_str).ok_or("Invalid session format")?;
    let version=value.get("version").and_then(Value::as_u64).ok_or("Invalid session version")?;
    if format!="capy.session" || version!=1 {return Err(OpenFailure::Unsupported("Unsupported session format".into()));}
    Ok(())
}
impl From<String> for OpenFailure {fn from(message:String)->Self {if message==crate::MEMORY_BUDGET_EXCEEDED {Self::MemoryBudgetExceeded}else if message==super::values::MEMORY_UNCOVERED {Self::Uncovered}else{Self::Invalid(message)}}}
impl From<&str> for OpenFailure {fn from(message:&str)->Self {Self::Invalid(message.into())}}
impl From<super::values::DecodeError> for OpenFailure {
    fn from(error:super::values::DecodeError)->Self {match error {
        super::values::DecodeError::Invalid(message)=>Self::Invalid(message),
        super::values::DecodeError::Io(message)=>Self::Io(message),
        super::values::DecodeError::Unsupported(message)=>Self::Unsupported(message),
        super::values::DecodeError::MemoryBudgetExceeded=>Self::MemoryBudgetExceeded,
        super::values::DecodeError::Uncovered=>Self::Uncovered,
    }}
}
pub fn open_parts_with_programs(metadata:&[u8],resource_pack:ImmutableBacking,limits:ProjectLimits,cancel:&AtomicBool,programs:&super::TrustedPrograms)->Result<OpenSession,String> {
    open_parts_checked(metadata,resource_pack,limits,cancel,programs).map_err(OpenFailure::message)
}
pub(crate) fn open_parts_checked(metadata:&[u8],resource_pack:ImmutableBacking,limits:ProjectLimits,cancel:&AtomicBool,programs:&super::TrustedPrograms)->Result<OpenSession,OpenFailure> {
    Ok(super::archive::ready(open_parts_checked_with_budget(metadata, resource_pack, limits, cancel, programs, crate::MemoryBudget::process(), None))?.session)
}
pub(crate) async fn open_stored_parts(metadata:&[u8],store:&super::session_store::StoreResources,limits:ProjectLimits,cancel:&AtomicBool,programs:&super::TrustedPrograms,budget:crate::MemoryBudget)->Result<RestoredSession,OpenFailure> {
    let empty=ImmutableBacking::new(Arc::new(Arc::<[u8]>::from([])))?;
    open_parts_checked_with_budget(metadata,empty,limits,cancel,programs,budget,Some(store)).await
}
async fn admitted<T>(admission:Option<&crate::MemoryReservation>,cancel:&AtomicBool,mut open:impl FnMut()->Result<T,OpenFailure>)->Result<T,OpenFailure> {
    let Some(admission)=admission else {return open();};
    let held=admission.reserved_bytes();
    let opened=loop {
        match open() {
            Err(OpenFailure::Uncovered)=>if let Err(failure)=admission.covering(cancel).await {break Err(super::values::DecodeError::from(failure).into());},
            opened=>break opened,
        }
    };
    if opened.is_err() {admission.resize(held);}
    opened
}
async fn open_parts_checked_with_budget(metadata:&[u8],resource_pack:ImmutableBacking,limits:ProjectLimits,cancel:&AtomicBool,programs:&super::TrustedPrograms,budget:crate::MemoryBudget,
    store:Option<&super::session_store::StoreResources>)->Result<RestoredSession,OpenFailure> {
    let admission=store.and_then(|store|store.admission.as_ref());
    active(cancel)?;
    let value=super::parse_json(metadata,limits.metadata_bytes.min(usize::MAX as u64) as usize)?;
    validate_format(&value)?;
    let record:SessionRecord=serde_json::from_value(value).map_err(|e|e.to_string())?;
    let mut record=record;
    if let Some(store)=store {store.manifest_records(&mut record.resources)?;}
    if record.undo.len()>crate::history_budget::ENTRY_BUDGET || record.redo.len()>crate::history_budget::ENTRY_BUDGET
        || record.next_checkpoint==0 || record.next_stroke_id==0 || record.current.checkpoint!=record.checkpoint.edit_checkpoint
        || std::iter::once(&record.current).chain(&record.undo).chain(&record.redo).any(|s|s.checkpoint>=record.next_checkpoint)
        || record.current.working.generation!=record.checkpoint.working_generation {return Err("Invalid session history checkpoint".into());}
    validate_history_checkpoints(record.current.checkpoint,record.next_checkpoint,record.undo.iter().map(|state|state.checkpoint),record.redo.iter().map(|state|state.checkpoint))?;
    let states=std::iter::once(&record.current).chain(&record.undo).chain(&record.redo);
    let used=states.clone().flat_map(|state|state.objects.iter().copied()).collect::<std::collections::BTreeSet<_>>();
    if used.len()!=record.objects.len() || used.iter().any(|index|*index>=record.objects.len()) {return Err("Unindexed session object versions".into());}
    let directory=Directory {members:vec![Member{name:"data/tiles-1.bin".into(),offset:0,length:resource_pack.byte_len(),compressed_length:None,crc32:0}],length:resource_pack.byte_len()};
    let directory=match store {Some(store)=>store.directory(),None=>directory};
    let members=directory.members.iter().enumerate().map(|(i,m)|(m.name.as_str(),(i,m))).collect();
    let mut resource_records=BTreeMap::new();
    for value in &record.resources {
        let id=identity(value)?;
        if resource_records.insert(id,super::manifest::resource(value.clone(),id,&directory,&members)?).is_some() {return Err("Duplicate session resource identity".into());}
    }
    let used_chunks=record.objects.iter().filter_map(|object|object.index.as_ref()).flatten().copied().collect::<BTreeSet<_>>();
    if used_chunks.len()!=record.index_chunks.len() || used_chunks.iter().any(|index|*index>=record.index_chunks.len()) {return Err("Unindexed session chunks".into());}
    let used_selections=states.filter_map(|state|match state.working.selection {Some(WorkingSelection::Index(index))=>Some(index),_=>None}).collect::<BTreeSet<_>>();
    if used_selections.len()!=record.selections.len() || used_selections.iter().any(|index|*index>=record.selections.len()) {return Err("Unindexed session selections".into());}
    if record.needed_resources()?.len()!=resource_records.len() {return Err("Unindexed session resources".into());}
    super::manifest::overlaps(&resource_records)?;
    if resource_records.len()>ManifestLimits::default().resources {return Err(OpenFailure::Unsupported("Too many session resources".into()));}
    let layout=serde_json::to_value(&record.layout).map_err(|e|e.to_string())?;
    let mut identities=std::collections::BTreeSet::from([record.checkpoint.document]);
    let slots=layout.as_object().ok_or("Invalid session handle layout")?.values().map(|value|value.as_array().ok_or("Invalid session handle slots")).collect::<Result<Vec<_>,_>>()?;
    if slots.iter().map(|slots|slots.len()).sum::<usize>()>ManifestLimits::default().graph.objects {return Err(OpenFailure::Unsupported("Session handle layout exceeds admission".into()));}
    for value in slots.into_iter().flatten() {
        let id=value.as_str().ok_or("Missing session handle identity")?.parse::<PortableId>().map_err(str::to_string)?;
        if !identities.insert(id) {return Err("Conflicting session handle identity".into());}
    }
    for id in resource_records.keys().chain(record.extension_records.keys()) {
        if !identities.insert(*id) {return Err("Conflicting session resource identity".into());}
    }
    let physical_store=store.is_some();
    if !physical_store {
    let mut ranges=resource_records.values().filter_map(|resource|resource.range).map(|range|(range.offset,range.length)).collect::<Vec<_>>();ranges.sort();ranges.dedup();
    let mut end=0u64;
    for (offset,length) in ranges {
        if offset!=end && length!=0 {return Err("Unindexed session resource bytes".into());}
        if length!=0 {end=end.checked_add(length).ok_or("Session resource length overflow")?;}
    }
    if end!=resource_pack.byte_len() {return Err("Unindexed session resource bytes".into());}
    }
    let mut promoted_reports = Vec::new();
    let mut promoted_notes = Vec::new();
    let mut opaque_records = BTreeMap::new();
    for (id,value) in &record.extension_records {
        if value["id"]!=json!(id) || value["ancillary"]!=true {return Err("Invalid preserved session record".into());}
        match value["type"].as_str() {
            Some("capy.import-report/1") => {
                let Some(data) = value.get("data") else { return Err("Invalid preserved session record".into()); };
                let comp_ref = data
                    .get("composition")
                    .and_then(|v| v.get("ref"))
                    .and_then(|v| v.as_str())
                    .and_then(|s| s.parse::<PortableId>().ok())
                    .ok_or("Invalid preserved session record")?;
                let decoded = crate::authored::decode_import_report_data(data).map_err(|e| e.to_string())?;
                promoted_reports.push((*id, comp_ref, decoded));
            }
            Some("capy.import-note/1") => {
                let Some(data) = value.get("data") else { return Err("Invalid preserved session record".into()); };
                let occ_ref = data
                    .get("occurrence")
                    .and_then(|v| v.get("ref"))
                    .and_then(|v| v.as_str())
                    .and_then(|s| s.parse::<PortableId>().ok())
                    .ok_or("Invalid preserved session record")?;
                let items = crate::authored::decode_import_note_items(data).map_err(|e| e.to_string())?;
                promoted_notes.push((*id, occ_ref, items));
            }
            Some(kind) if !kind.is_empty() && !super::manifest::known_object(kind) => {
                opaque_records.insert(*id, value.clone());
            }
            _ => return Err("Invalid preserved session record".into()),
        }
    }
    let mut layout = record.layout.clone();
    let promoted_report_ids: Vec<PortableId> = promoted_reports.iter().map(|(id, _, _)| *id).collect();
    let promoted_note_ids: Vec<PortableId> = promoted_notes.iter().map(|(id, _, _)| *id).collect();
    layout.add_promoted_import_slots(&promoted_report_ids, &promoted_note_ids);
    let mut extensions=crate::authored::Extensions {records:opaque_records,resources:BTreeMap::new()};
    for id in &record.extension_resources {
        active(cancel)?;
        let resource=resource_records.get(id).ok_or("Missing preserved session resource")?;
        let range=resource.range.ok_or("Missing preserved session resource range")?;
            let (backing,offset)=match store {Some(store)=>(store.locations.get(id).ok_or("Missing preserved store resource")?.backing()?,0),None=>(resource_pack.clone(),range.offset)};
        let opaque=Arc::new(crate::authored::OpaqueResource::from_record(*id,&resource.value,backing,offset,range.length,resource.crc32)?);
        if let Some(store)=store {store.verify_opaque(*id);}else {opaque.verify(cancel)?;}
        if extensions.resources.insert(*id,opaque).is_some() {return Err("Duplicate preserved session resource".into());}
    }
    let extensions=Arc::new(extensions);
    let mut cache=resources::ResourceCache::default();let mut documents=Vec::new();let mut owners=vec![None;record.objects.len()];let mut profiles=Vec::new();
    let mut decoded_selections:Vec<Option<crate::Selection>>=vec![None;record.selections.len()];
    let mut resource_limits=limits;resource_limits.raster_bytes=resource_limits.raster_bytes.saturating_add(limits.asset_bytes).saturating_add(crate::history_budget::byte_budget(&budget) as u64);
    let layout_objects: BTreeSet<PortableId> = layout.object_ids().iter().copied().collect();
    let probe_state = |state: &StateRecord, candidates: &[PortableId], cache: &mut resources::ResourceCache| -> Result<BTreeSet<PortableId>, OpenFailure> {
        active(cancel)?;
        let manifest = record.manifest(state, &directory, limits)?;
        let mut reader = state_reader(&manifest, &resource_pack, cancel, resource_limits, &budget, store, programs);
        reader.install_cache(std::mem::take(cache));
        let editable = artwork_records::editable_vector_ids(&manifest.objects, candidates, &mut reader);
        *cache = reader.into_cache();
        Ok(editable?)
    };
    let editable_in = async |state: &StateRecord, candidates: &[PortableId]| -> Result<Option<BTreeSet<PortableId>>, OpenFailure> {
        if candidates.is_empty() { return Ok(Some(BTreeSet::new())); }
        let mut cache = resources::ResourceCache::default();
        match admitted(admission, cancel, || probe_state(state, candidates, &mut cache)).await {
            Err(OpenFailure::MemoryBudgetExceeded) => Ok(None),
            editable => editable.map(Some),
        }
    };
    let decode_state = |state: &StateRecord, is_current: bool, layout: &super::transfer::TransferLayout, cache: &mut resources::ResourceCache, profiles: &mut Vec<crate::color::ColorProfile>, documents: &[Document], owners: &[Option<usize>], decoded_selections: &mut [Option<crate::Selection>]| -> Result<Document, OpenFailure> {
        active(cancel)?;
        let manifest = record.manifest(state, &directory, limits)?;
        let mut reader = state_reader(&manifest, &resource_pack, cancel, resource_limits, &budget, store, programs);
        reader.install_cache(std::mem::take(cache));
        let step = (|| -> Result<Document, OpenFailure> {
            if is_current { *profiles = decode_profiles(&record.metadata_profiles, &mut reader)?; }
            let mut artwork = artwork_records::decode_with_layout(&manifest, &mut reader, Some(layout))?;
            for (id, comp_ref, decoded) in &promoted_reports {
                if let Some(composition) = artwork.compositions.resolve(*comp_ref)
                    && let Some(slot) = artwork.import_reports.allocated(*id)
                    && artwork.import_reports.get(slot).is_none()
                {
                    artwork.import_reports.install(
                        slot,
                        crate::authored::ImportReportRecord {
                            composition,
                            source_name: decoded.source_name.clone(),
                            items: decoded.items.clone(),
                            extras: decoded.extras.clone(),
                            has_saved_composite: decoded.has_saved_composite,
                        },
                    )?;
                }
            }
            for (id, occ_ref, items) in &promoted_notes {
                if let Some(occurrence) = artwork.occurrences.resolve(*occ_ref)
                    && let Some(slot) = artwork.import_notes.allocated(*id)
                    && artwork.import_notes.get(slot).is_none()
                {
                    artwork.import_notes.install(
                        slot,
                        crate::authored::ImportNoteRecord { occurrence, items: items.clone() },
                    )?;
                }
            }
            artwork.extensions = extensions.clone();
            intern_artwork(&mut artwork, state, &record.objects, documents, owners)?;
            let mut document = Document::from_artwork(artwork).map_err(|e| e.to_string())?;
            let selection = match &state.working.selection {
                Some(WorkingSelection::Index(index)) => Some(match &decoded_selections[*index] {
                    Some(selection) => selection.clone(),
                    None => {
                        let selection = selection_records::decode_selection(record.selection(state)?.unwrap(), &mut reader)?;
                        decoded_selections[*index] = Some(selection.clone());
                        selection
                    }
                }),
                _ => record.selection(state)?.map(|s| selection_records::decode_selection(s, &mut reader)).transpose()?,
            };
            document.working = state.working.with_selection(selection);
            let working = document.working.clone();
            document.repair_working().map_err(|e| e.to_string())?;
            if working != document.working { return Err("Invalid session editing target".into()); }
            document.validate(limits)?;
            Ok(document)
        })();
        *cache = reader.into_cache();
        step
    };
    let push_doc = |state: &StateRecord, doc: Document, documents: &mut Vec<Document>, owners: &mut [Option<usize>]| {
        let slot = documents.len();
        for &index in &state.objects { owners[index].get_or_insert(slot); }
        documents.push(doc);
    };
    let base_layout = layout.clone();
    let base_reserved = admission.map(|admission| admission.reserved_bytes());
    let rec_id = |i: usize| record.objects[i].record["id"].as_str().and_then(|s| s.parse::<PortableId>().ok());
    let is_vec = |i: usize| record.objects[i].record["type"].as_str() == Some("capy.vector-object/1");
    let cur_idx: BTreeMap<PortableId, usize> = if layout_objects.is_empty() { BTreeMap::new() } else {
        record.current.objects.iter().filter_map(|&i| rec_id(i).filter(|id| is_vec(i) && layout_objects.contains(id)).map(|id| (id, i))).collect()
    };
    let probed = editable_in(&record.current, &cur_idx.keys().copied().collect::<Vec<_>>()).await?;
    let mut locked = probed.is_none();
    let mut cur_promoted = probed.unwrap_or_default();
    if !cur_promoted.is_empty() {
        let mut seen = BTreeSet::new();
        for state in record.undo.iter().chain(&record.redo) {
            let mut diff = Vec::new();
            for &i in &state.objects {
                if let Some(id) = rec_id(i) && cur_promoted.contains(&id) && cur_idx.get(&id) != Some(&i) && seen.insert(i) {
                    if is_vec(i) { diff.push(id); } else { cur_promoted.remove(&id); }
                }
            }
            let editable = editable_in(state, &diff).await?;
            locked |= editable.is_none();
            cur_promoted.retain(|id| !diff.contains(id) || editable.as_ref().is_some_and(|editable| editable.contains(id)));
        }
    }
    layout.promote_vectors(&cur_promoted);
    let current = admitted(admission, cancel, || decode_state(&record.current, true, &layout, &mut cache, &mut profiles, &documents, &owners, &mut decoded_selections)).await;
    let current_doc = match current {
        Err(OpenFailure::MemoryBudgetExceeded) if !cur_promoted.is_empty() => {
            locked = true;
            cache = resources::ResourceCache::default();
            decoded_selections.fill(None);
            if let (Some(admission), Some(reserved)) = (admission, base_reserved) { admission.resize(reserved); }
            profiles.clear();
            layout = base_layout;
            admitted(admission, cancel, || decode_state(&record.current, true, &layout, &mut cache, &mut profiles, &documents, &owners, &mut decoded_selections)).await?
        }
        current => current?,
    };
    push_doc(&record.current, current_doc, &mut documents, &mut owners);
    let mut kept = [0usize; 2];
    for (slot, states) in [&record.undo, &record.redo].into_iter().enumerate() {
        for state in states {
            match admitted(admission, cancel, || decode_state(state, false, &layout, &mut cache, &mut profiles, &documents, &owners, &mut decoded_selections)).await {
                Err(OpenFailure::MemoryBudgetExceeded) => break,
                doc => { push_doc(state, doc?, &mut documents, &mut owners); kept[slot] += 1; }
            }
        }
    }
    let [undo_kept, redo_kept] = kept;
    let mut undo=Vec::with_capacity(undo_kept);let mut redo=Vec::with_capacity(redo_kept);
    fn entries(states:&[StateRecord],documents:&[Document],offset:usize,current_checkpoint:u64)->Result<Vec<HistoryEntry>,String> {
        let mut entries=Vec::with_capacity(states.len());let mut previous=&documents[0];let mut previous_checkpoint=current_checkpoint;
        for (index,state) in states.iter().enumerate() {
            let document=&documents[offset+index];let edit=difference(previous,document)?;
            if previous.artwork!=document.artwork && previous_checkpoint==state.checkpoint {return Err("Authored history changed without a checkpoint".into());}
            let mut candidate=previous.clone();candidate.apply_history(edit.clone()).map_err(|e|e.to_string())?;
            candidate.working.generation=document.working.generation;
            if candidate.artwork!=document.artwork || candidate.working!=document.working {return Err("Invalid session history transition".into());}
            entries.push(HistoryEntry::new(edit,state.checkpoint));previous=document;previous_checkpoint=state.checkpoint;
        }
        entries.reverse();Ok(entries)
    }
    undo.extend(entries(&record.undo[..undo_kept],&documents,1,record.current.checkpoint)?);
    redo.extend(entries(&record.redo[..redo_kept],&documents,1+undo_kept,record.current.checkpoint)?);
    let mut document=documents.remove(0);document.revision=record.checkpoint.artwork_generation;document.next_stroke_id=record.next_stroke_id;
    let mut editor=Editor {document,undo,redo,checkpoint:record.checkpoint.edit_checkpoint,next_checkpoint:record.next_checkpoint,ledger:Default::default(),memory_dirty:false,amends:Vec::new(),refreshes:Vec::new()};
    editor.trim_history(crate::history_budget::byte_budget(&budget));
    editor.document.memory=crate::DocumentMemory::new(budget,cache.admission.clone());
    editor.report_memory();
    Ok(RestoredSession {session:OpenSession {editor,metadata:SessionMetadata {value:record.metadata,profiles}},locked})
}

pub fn open(source:ImmutableBacking,limits:ProjectLimits,cancel:&AtomicBool)->Result<OpenSession,String> {
    open_with_programs(source,limits,cancel,&super::TrustedPrograms::default())
}
pub fn open_with_programs(source:ImmutableBacking,limits:ProjectLimits,cancel:&AtomicBool,programs:&super::TrustedPrograms)->Result<OpenSession,String> {
    open_with_budget(source, limits, cancel, programs, crate::MemoryBudget::process())
}
pub fn open_with_budget(source:ImmutableBacking,limits:ProjectLimits,cancel:&AtomicBool,programs:&super::TrustedPrograms,budget:crate::MemoryBudget)->Result<OpenSession,String> {
    active(cancel)?;let mut reader=BackingReader::new(&source,cancel);let directory=Directory::read(&mut reader,262_144,limits.metadata_bytes)?;
    if directory.members.iter().any(|m|!matches!(m.name.as_str(),"mimetype"|"manifest.json"|"data/tiles-1.bin")) {return Err("Invalid session archive members".into());}
    let metadata=directory.read_member(&mut reader,directory.member("manifest.json").ok_or("Missing session metadata")?,limits.metadata_bytes.min(usize::MAX as u64) as usize)?;
    let pack=directory.member("data/tiles-1.bin").ok_or("Missing session resources")?;
    struct Pack {source:ImmutableBacking,offset:u64,length:u64}
    impl super::ByteSource for Pack {
        fn byte_len(&self)->u64 {self.length}
        fn memory_bytes(&self)->Option<&[u8]> {
            let start = usize::try_from(self.offset).ok()?;
            let end = start.checked_add(usize::try_from(self.length).ok()?)?;
            self.source.memory_bytes()?.get(start..end)
        }
        fn resident_bytes(&self)->usize {self.source.resident_bytes()}
        fn poll(&self,offset:u64,length:usize)->Result<super::RangeState,String> {
            if offset.checked_add(length as u64).is_none_or(|end|end>self.length){return Err("Session resource range overflow".into());}
            self.source.poll(self.offset.checked_add(offset).ok_or("Session resource offset overflow")?,length)
        }
        #[cfg(not(target_arch="wasm32"))]
        fn poll_on_worker(&self,offset:u64,length:usize)->Result<super::RangeState,String> {
            if offset.checked_add(length as u64).is_none_or(|end|end>self.length){return Err("Session resource range overflow".into());}
            self.source.read_on_worker(self.offset.checked_add(offset).ok_or("Session resource offset overflow")?,length).map(super::RangeState::Ready)
        }
    }
    let backing=ImmutableBacking::new(Arc::new(Pack {source:source.clone(),offset:pack.offset,length:pack.length})).map_err(str::to_string)?;
    super::archive::ready(open_parts_checked_with_budget(&metadata,backing,limits,cancel,programs,budget,None)).map(|restored|restored.session).map_err(OpenFailure::message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PaintBase,Image};
    use crate::{DocumentNames, RecordChange, Selection, SelectionPixels};
    fn editor()->Editor {Editor::new(Document::new(PortableId::random(),19,11,DocumentNames{paint:"ink".into(),paper:"paper".into()}))}
    fn rename(editor:&mut Editor,name:&str) {
        let h=editor.document.working.occurrence.unwrap();let mut occurrence=editor.document.artwork.occurrences.get(h).unwrap().clone();occurrence.name=name.into();
        editor.perform(Edit::Occurrence(RecordChange::replace(&editor.document.artwork.occurrences,h,Some(occurrence)).unwrap())).unwrap();
    }
    use super::super::session_store::tests::SavedSession;
    fn prepared(editor:&Editor)->SavedSession {
        let capture=editor.capture(7,Default::default()).unwrap();
        SavedSession::new(&editor.capture_session(capture).unwrap(),json!({"name":"drawing","saved_checkpoint":1}),&AtomicBool::new(false)).unwrap()
    }
    fn reopen(saved:&SavedSession)->OpenSession {saved.load().unwrap()}
    #[test]
    fn history_roundtrip_preserves_undo_redo_checkpoint_and_branch_identity() {
        let mut original=editor();rename(&mut original,"first");let saved=original.checkpoint();rename(&mut original,"second");rename(&mut original,"third");original.undo().unwrap();
        let capture=prepared(&original);let mut loaded=reopen(&capture);assert_eq!(loaded.metadata.value["saved_checkpoint"],saved);
        assert_eq!(loaded.editor.checkpoint(),original.checkpoint());assert_eq!(loaded.editor.document.artwork,original.document.artwork);
        assert_eq!(loaded.editor.document.working,original.document.working);assert_eq!(loaded.editor.next_checkpoint,original.next_checkpoint);
        for redo in [false,false,true,true,true,false] {
            let expected=if redo {original.redo()} else {original.undo()}.unwrap();let actual=if redo {loaded.editor.redo()} else {loaded.editor.undo()}.unwrap();
            assert_eq!(actual,expected);assert_eq!(loaded.editor.checkpoint(),original.checkpoint());assert_eq!(loaded.editor.document.artwork,original.document.artwork);
        }
        rename(&mut loaded.editor,"branch");assert!(!loaded.editor.can_redo());assert!(loaded.editor.checkpoint()>saved);
    }
    #[test]
    fn pixel_selection_and_working_only_undo_preserve_modified_checkpoint() {
        let mut original=editor();let initial=original.checkpoint();
        let mut working=original.document.working.clone();working.selection=Some(Selection::pixels(Arc::new(SelectionPixels::new([8,2],[0,0,8,2],vec![0x43214321,0x12341234]).unwrap())));
        original.perform(Edit::Working(working)).unwrap();assert_eq!(original.checkpoint(),initial);
        let mut restored=reopen(&prepared(&original)).editor;assert_eq!(restored.document.working,original.document.working);
        restored.undo().unwrap();assert!(restored.document.working.selection.is_none());assert_eq!(restored.checkpoint(),initial);
        restored.redo().unwrap();assert_eq!(restored.document.working.selection,original.document.working.selection);
        let next=prepared(&restored);assert!(next.resource_count()>0);
    }
    #[test]
    fn unchanged_history_records_are_stored_once_and_interned_after_read() {
        let mut original=editor();let paint=match original.document.working.target.unwrap(){SourceTarget::Paint(h)=>h,_=>unreachable!()};
        original.document.artwork.paint.get_mut(paint).unwrap().base=Some(PaintBase::new(Image::new(crate::color::source::rgba8_source([19,11],|x,y|[x as u8,y as u8,80,255]))));
        for i in 0..20 {rename(&mut original,&format!("name {i}"));}
        let capture=prepared(&original);let value:Value=serde_json::from_slice(capture.metadata()).unwrap();
        assert_eq!(value["objects"].as_array().unwrap().iter().filter(|v|v["record"]["type"]=="capy.paint-source/2").count(),1);
        let mut restored=reopen(&capture).editor;let first=restored.document.artwork.paint.get(paint).unwrap().base.clone().unwrap();
        for _ in 0..20 {restored.undo().unwrap();assert!(first.image.same_owner(&restored.document.artwork.paint.get(paint).unwrap().base.as_ref().unwrap().image));}
        prepared(&restored);
    }
    #[test]
    fn history_preserves_deleted_handle_slots() {
        let mut original=editor();let stack=original.document.composition().result;
        let paint=RecordChange::insert(&original.document.artwork.paint,original.document.artwork.paint.iter().next().unwrap().2.clone());
        let occurrence=RecordChange::insert(&original.document.artwork.occurrences,crate::Occurrence::new(crate::OccurrenceContent::Paint(paint.handle),"new"));
        let handle=occurrence.handle;let mut entries=original.document.artwork.stacks.get(stack).unwrap().clone();entries.entries.insert(0,handle);
        original.perform(Edit::Batch(vec![Edit::Paint(paint),Edit::Occurrence(occurrence),Edit::Stack(RecordChange::replace(&original.document.artwork.stacks,stack,Some(entries)).unwrap())])).unwrap();original.undo().unwrap();
        let mut restored=reopen(&prepared(&original)).editor;assert!(restored.document.artwork.occurrences.get(handle).is_none());
        restored.redo().unwrap();assert!(restored.document.artwork.occurrences.get(handle).is_some());
        restored.undo().unwrap();assert!(restored.document.artwork.occurrences.get(handle).is_none());
    }
    #[test]
    fn malformed_session_checkpoints_objects_and_working_targets_are_rejected() {
        let mut original=editor();rename(&mut original,"changed");let prepared=prepared(&original);
        let test=|value:Value|prepared.load_metadata(value).is_err();
        let original:Value=serde_json::from_slice(prepared.metadata()).unwrap();
        assert!(original.get("selections").is_none());
        let mut value=original.clone();value["format"]=json!("old.session");assert!(test(value));
        let mut value=original.clone();value["next_checkpoint"]=json!(0);assert!(test(value));
        let mut value=original.clone();value["current"]["objects"][0]=json!(usize::MAX);assert!(test(value));
        let mut value=original.clone();value["current"]["working"]["occurrence"]=json!(u32::MAX);assert!(test(value));
        let mut value=original.clone();value["current"]["working"]["selection"]=json!(0);assert!(test(value));
        let mut value=original.clone();value["selections"]=json!([{"shape":{"contours":[]}}]);assert!(test(value));
        let mut value=original.clone();value["undo"][0]["checkpoint"]=value["next_checkpoint"].clone();assert!(test(value));
        let mut value=original.clone();value["undo"][0]["checkpoint"]=value["current"]["checkpoint"].clone();assert!(test(value));
        let mut value=original.clone();value["unexpected"]=json!(true);assert!(test(value));
    }
    #[test]
    fn image_ids_cannot_overlap_resources_in_a_disjoint_history_state() {
        let mut original=editor();let SourceTarget::Paint(handle)=original.document.working.target.unwrap() else {panic!()};
        let old=Image::new(crate::color::source::rgba8_source([19,11],|_,_|[17,29,81,255]));
        original.document.artwork.paint.get_mut(handle).unwrap().base=Some(PaintBase::new(old.clone()));
        let current=Image::new(crate::color::source::rgba8_source([19,11],|_,_|[81,29,17,255]));
        let mut paint=original.document.artwork.paint.get(handle).unwrap().clone();paint.base=Some(PaintBase::new(current.clone()));
        original.perform(Edit::Paint(RecordChange::replace(&original.document.artwork.paint,handle,Some(paint)).unwrap())).unwrap();
        let prepared=prepared(&original);reopen(&prepared);
        let mut value:Value=serde_json::from_slice(prepared.metadata()).unwrap();
        fn replace(value:&mut Value,before:&str,after:&str) {
            match value {
                Value::String(text) if text==before=>*text=after.into(),
                Value::Array(values)=>for value in values {replace(value,before,after);},
                Value::Object(values)=>for value in values.values_mut() {replace(value,before,after);},
                _=>{},
            }
        }
        let current_tile=current.tiles[&[0,0]].resource_id();
        replace(&mut value["objects"],&old.id().to_string(),&current_tile.to_string());
        let error=prepared.load_metadata(value).err().expect("history namespace collision");
        assert!(error.contains("identity"),"{error}");
    }
    #[test]
    fn corrupted_or_missing_resources_never_adopt_a_partial_drawing() {
        let make=|| {
            let mut original=editor();let paint=match original.document.working.target.unwrap(){SourceTarget::Paint(h)=>h,_=>unreachable!()};
            original.document.artwork.paint.get_mut(paint).unwrap().base=Some(PaintBase::new(Image::new(crate::color::source::rgba8_source([19,11],|_,_|[120,80,20,255]))));original
        };
        let original=make();let damaged=prepared(&original);damaged.corrupt_payload(false);assert!(damaged.load().is_err());
        let original=make();let missing=prepared(&original);missing.corrupt_payload(true);drop(original);missing.close();assert!(missing.load().is_err());
    }

    #[test]
    fn aliased_payload_owners_survive_disjoint_resource_sets_in_history() {
        let mut original=editor();let h=match original.document.working.target.unwrap(){SourceTarget::Paint(h)=>h,_=>unreachable!()};
        original.document.artwork.paint.get_mut(h).unwrap().base=Some(PaintBase::new(Image::new(crate::color::source::rgba8_source([19,11],|_,_|[120,80,20,255]))));
        let before=original.document.artwork.paint.get(h).unwrap().base.clone().unwrap();
        let mut paint=original.document.artwork.paint.get(h).unwrap().clone();paint.base=Some(PaintBase::new(Image::new(crate::color::source::rgba8_source([19,11],|_,_|[120,80,20,255]))));
        let after=paint.base.clone().unwrap();let before_id=before.image.tiles.values().next().unwrap().resource_id();let after_id=after.image.tiles.values().next().unwrap().resource_id();assert_ne!(before_id,after_id);
        original.perform(Edit::Paint(RecordChange::replace(&original.document.artwork.paint,h,Some(paint)).unwrap())).unwrap();
        let mut restored=reopen(&prepared(&original)).editor;
        assert_eq!(restored.document.artwork.paint.get(h).unwrap().base.as_ref().unwrap().image.tiles.values().next().unwrap().resource_id(),after_id);
        restored.undo().unwrap();assert_eq!(restored.document.artwork.paint.get(h).unwrap().base.as_ref().unwrap().image.tiles.values().next().unwrap().resource_id(),before_id);
        restored.redo().unwrap();prepared(&restored);
    }
    #[test]
    fn private_sessions_preserve_all_ancillary_data_across_deleted_subject_history() {
        let mut original=editor();let subject=original.document.working.occurrence.unwrap();let subject_id=original.document.artwork.occurrences.id(subject).unwrap();
        let payload_id=PortableId::random();let payload:Arc<[u8]>=Arc::from(b"private retained attachment".as_slice());
        let resource=Arc::new(crate::authored::OpaqueResource {id:payload_id,kind:"future.attachment/1".into(),data:json!({"subject":resources::reference(subject_id)}),encoding:"future.codec/1".into(),
            extra_fields:Default::default(),backing:ImmutableBacking::new(Arc::new(payload.clone())).unwrap(),offset:0,length:payload.len() as u64,crc32:crc32fast::hash(&payload)});
        let mut extensions=crate::authored::Extensions::default();extensions.resources.insert(payload_id,resource);
        for safe in [false,true] {let id=PortableId::random();extensions.records.insert(id,json!({"id":id,"type":"future.note/1","ancillary":true,"copy_safe":safe,
            "data":{"subject":resources::reference(subject_id),"payload":resources::reference(payload_id),"text":"keep every value"}}));}
        original.document.artwork.extensions=Arc::new(extensions);let expected=original.document.artwork.extensions.records.clone();
        original.perform(original.document.delete_layers_edit(&[subject]).unwrap()).unwrap();
        let mut restored=reopen(&prepared(&original)).editor;
        assert!(restored.document.artwork.occurrences.get(subject).is_none());assert_eq!(restored.document.artwork.extensions.records,expected);
        assert_eq!(&*restored.document.artwork.extensions.resources[&payload_id].read_chunk(0,payload.len(),&AtomicBool::new(false)).unwrap(),&*payload);
        restored.undo().unwrap();assert!(restored.document.artwork.occurrences.get(subject).is_some());assert_eq!(restored.document.artwork.extensions.records,expected);
        let again=reopen(&prepared(&restored)).editor;assert_eq!(again.document.artwork.extensions.records,expected);
    }
    #[test]
    fn small_stroke_history_reuses_large_sparse_tile_indexes() {
        use crate::raster::{RasterData,RasterPlane,RasterRevision,RasterTile,TileBlob,TileKey,TILE_SIZE};
        let extent=[TILE_SIZE*48;2];let mut document=Document::new(PortableId::random(),extent[0],extent[1],DocumentNames{paint:"ink".into(),paper:"paper".into()});
        let target=document.working.target.unwrap();let SourceTarget::Paint(h)=target else{unreachable!()};
        let descriptor=RasterPlane::Color.descriptor(document.composition().color);let bytes=descriptor.byte_len([TILE_SIZE;2]).unwrap();
        let tile=RasterTile::backed(TileBlob::encode(descriptor,&vec![10;bytes]).unwrap());
        let mut data=RasterData::default();
        for y in 0..48 {for x in 0..48 {data.tiles.insert(TileKey{coordinate:[x,y],plane:RasterPlane::Color},tile.clone());}}
        document.artwork.paint.get_mut(h).unwrap().raster=RasterRevision::backed(data.clone());
        document.artwork.paint.get_mut(h).unwrap().base=Some(PaintBase::new(Image::new(crate::color::source::rgba8_source([19,11],|_,_|[120,80,20,255]))));
        let mut editor=Editor::new(document);let mut expected=Vec::new();
        for index in 0..96 {
            let tile=RasterTile::backed(TileBlob::encode(descriptor,&vec![index as u8+20;bytes]).unwrap());
            let key=TileKey{coordinate:[index%48,index/48],plane:RasterPlane::Color};
            expected.push((key,tile.try_backing().unwrap().unwrap().resource_id()));data.tiles.insert(key,tile);
            editor.perform(Edit::SetRaster{target,revision:RasterRevision::backed(data.clone())}).unwrap();
        }
        let prepared=prepared(&editor);let metadata:Value=serde_json::from_slice(prepared.metadata()).unwrap();
        assert!(prepared.metadata().len()<2*1024*1024,"small strokes must not repeat the full canvas index in every history entry");
        let original_descriptors=metadata["objects"].as_array().unwrap().iter().filter(|object|object["record"]["type"]=="capy.image/1").count();
        assert_eq!(original_descriptors,1,"immutable photo indexes must remain shared while painting");
        let mut restored=reopen(&prepared).editor;
        for (key,id) in expected.iter().rev() {
            assert_eq!(restored.document.target_raster(target).unwrap().try_data().unwrap().unwrap().tiles[key].try_backing().unwrap().unwrap().resource_id(),*id);
            restored.undo().unwrap();
        }
        for _ in &expected {restored.redo().unwrap();}
        let actual=restored.document.target_raster(target).unwrap().try_data().unwrap().unwrap();
        for (key,id) in expected {assert_eq!(actual.tiles[&key].try_backing().unwrap().unwrap().resource_id(),id);}
    }
    #[test]
    fn chunk_expansion_refuses_metadata_amplification_before_adoption() {
        for data in [Value::Null,json!(true),json!(3),json!([])] {
            for tiles in [Some(vec![0]),None] {
                let object=ObjectVersion {record:json!({"type":"capy.paint-source/2","data":data}),index:tiles};
                assert!(object.expand(&[vec![json!({})]],ProjectLimits::default()).is_err());
            }
        }
        let chunk=(0..INDEX_CHUNK).map(|index|json!({"coordinate":[index,0],"resource":resources::reference(PortableId::random()),"data":"x".repeat(256)})).collect::<Vec<_>>();
        let object=ObjectVersion {record:json!({"id":PortableId::random(),"type":"capy.paint-source/2","data":{}}),index:Some(vec![0;256])};
        let limits=ProjectLimits {metadata_bytes:32*1024,..Default::default()};
        assert!(crate::json_len(&chunk)<limits.metadata_bytes as usize);
        assert!(matches!(object.expand(&[chunk],limits),Err(OpenFailure::Unsupported(error)) if error.contains("exceeds admission")));
        let prepared=prepared(&editor());let mut record:SessionRecord=serde_json::from_slice(prepared.metadata()).unwrap();
        let original=json!({"extent":[1,1],"interpretation":{"data":"x".repeat(4096)}});record.index_chunks=vec![vec![original]];
        let mut current=Vec::new();
        for _ in 0..100 {
            let index=record.objects.len();record.objects.push(ObjectVersion {record:json!({"id":PortableId::random(),"type":"capy.paint-source/2","data":{}}),index:Some(vec![0])});current.push(index);
        }
        record.current.objects=current;
        assert!(crate::json_len(&record)<limits.metadata_bytes as usize);
        let directory=Directory {members:vec![Member{name:"data/tiles-1.bin".into(),offset:0,length:0,compressed_length:None,crc32:0}],length:0};
        assert!(record.manifest(&record.current,&directory,limits).unwrap_err().message().contains("Expanded session state exceeds admission"));
    }
    #[test]
    fn undo_redo_checkpoint_order_rejects_corrupt_lineages() {
        assert!(validate_history_checkpoints(3,7,[2,2,0],[3,4,6]).is_ok());
        assert!(validate_history_checkpoints(3,7,[4],[]).is_err());
        assert!(validate_history_checkpoints(3,7,[2,3],[]).is_err());
        assert!(validate_history_checkpoints(3,7,[],[2]).is_err());
        assert!(validate_history_checkpoints(3,7,[],[6,4]).is_err());
        assert!(validate_history_checkpoints(3,7,[],[7]).is_err());
    }
    #[test]
    fn saved_checkpoint_validation_preserves_unreachable_saves_and_refuses_foreign_generations() {
        let mut editor=editor();assert!(editor.validate_checkpoint(0).is_ok());assert!(editor.validate_checkpoint(1).is_err());
        rename(&mut editor,"first");rename(&mut editor,"saved");let saved=editor.checkpoint();editor.undo().unwrap();rename(&mut editor,"branch");
        assert_ne!(editor.checkpoint(),saved);assert!(editor.validate_checkpoint(saved).is_ok());assert!(editor.validate_checkpoint(editor.next_checkpoint).is_err());assert!(editor.validate_checkpoint(u64::MAX).is_err());
    }
    #[test]
    fn capture_rejects_mixed_generations_and_cancelled_preparation() {
        let mut editor=editor();let stale=editor.capture(1,Default::default()).unwrap();rename(&mut editor,"changed");assert!(editor.capture_session(stale).is_err());
        let capture=editor.capture_session(editor.capture(2,Default::default()).unwrap()).unwrap();
        assert!(SavedSession::new(&capture,Value::Null,&AtomicBool::new(true)).is_err());
        let mut changed=capture.clone();changed.artwork_mut().checkpoint.edit_checkpoint+=1;assert!(changed.validate_identity().is_err());
        let mut changed=capture;changed.artwork_mut().checkpoint.session_generation+=1;assert!(changed.validate_identity().is_err());
    }
    #[test]
    fn metadata_profiles_use_bounded_resources_and_keep_identity_through_store() {
        let cancel=AtomicBool::new(false);let editor=editor();let capture=editor.capture_session(editor.capture(1,Default::default()).unwrap()).unwrap();
        for size in [1024*1024,crate::color::source::MAX_PROFILE_BYTES] {
            let bytes=crate::authored::Resource::from((0..size).map(|index|((index*73)^(index>>13)) as u8).collect::<Vec<_>>());let id=bytes.id();
            let metadata=SessionMetadata {value:json!({"camera":1,"profile":id}),profiles:vec![crate::color::ColorProfile::Icc(bytes.clone())]};
            let saved=SavedSession::new(&capture,metadata.clone(),&cancel).unwrap();assert!(saved.metadata().len()<16*1024);
            let opened=saved.load().unwrap();assert_eq!(opened.metadata.value,metadata.value);
            let crate::color::ColorProfile::Icc(restored)=&opened.metadata.profiles[0] else {panic!()};assert_eq!(restored.id(),id);assert_eq!(restored.as_ref(),bytes.as_ref());
            let capture=opened.editor.capture_session(opened.editor.capture(2,Default::default()).unwrap()).unwrap();
            let again=SavedSession::new(&capture,opened.metadata,&cancel).unwrap();assert!(again.resource_digests().contains_key(&id.to_string()));
            let mut invalid:Value=serde_json::from_slice(again.metadata()).unwrap();invalid["metadata_profiles"][0]=json!({"resource":resources::reference(PortableId::random())});
            assert!(again.load_metadata(invalid).is_err());
        }
        let bytes=crate::authored::Resource::from(vec![1;4]);let conflict=crate::authored::Resource::with_id(bytes.id(),Arc::<[u8]>::from(vec![2;4]));
        assert!(SavedSession::new(&capture,SessionMetadata {value:Value::Null,profiles:vec![crate::color::ColorProfile::Icc(bytes),crate::color::ColorProfile::Icc(conflict)]},&cancel).is_err());
        assert!(SavedSession::new(&capture,SessionMetadata {value:Value::Null,profiles:vec![crate::color::ColorProfile::Icc(vec![1;crate::color::source::MAX_PROFILE_BYTES+1].into())]},&cancel).is_err());
    }
    #[cfg(not(target_arch="wasm32"))]
    #[test]
    fn camera_checkpoints_reuse_metadata_profiles_and_retirement_collects_them() {
        use super::super::session_store::{SessionStore,SweepClaim,claim_sweep_path};
        let root=std::env::temp_dir().join(format!("capy-session-profile-{}",PortableId::random()));let path=root.join("drawing");let cancel=AtomicBool::new(false);
        let editor=editor();let capture=editor.capture_session(editor.capture(1,Default::default()).unwrap()).unwrap();
        let bytes=crate::authored::Resource::from(vec![37;crate::color::source::MAX_PROFILE_BYTES]);let id=bytes.id();let profile=crate::color::ColorProfile::Icc(bytes);
        let mut store=pollster::block_on(SessionStore::open(&path)).unwrap();let metadata=|camera|SessionMetadata {value:json!({"camera":camera,"profile":id}),profiles:vec![profile.clone()]};
        pollster::block_on(store.checkpoint(&capture,metadata(0),&cancel)).unwrap();
        let resource_path=std::fs::read_dir(path.join("packs")).unwrap().next().unwrap().unwrap().path();let timestamp=std::time::SystemTime::UNIX_EPOCH+std::time::Duration::from_secs(10);
        std::fs::OpenOptions::new().write(true).open(&resource_path).unwrap().set_times(std::fs::FileTimes::new().set_modified(timestamp)).unwrap();
        for camera in 1..21 {pollster::block_on(store.checkpoint(&capture,metadata(camera),&cancel)).unwrap();let path=std::fs::read_dir(path.join("generations")).unwrap().map(|entry|entry.unwrap().path()).max_by_key(|path|std::fs::metadata(path).unwrap().modified().unwrap()).unwrap();assert!(std::fs::metadata(path).unwrap().len()<16*1024);}
        assert_eq!(std::fs::metadata(&resource_path).unwrap().modified().unwrap(),timestamp);
        assert_eq!(std::fs::read_dir(path.join("packs")).unwrap().count(),1);
        let opened=pollster::block_on(store.load(ProjectLimits::default(),&cancel)).unwrap().unwrap();assert_eq!(opened.metadata.value["camera"],20);
        let crate::color::ColorProfile::Icc(bytes)=&opened.metadata.profiles[0] else{panic!()};assert_eq!(bytes.id(),id);assert_eq!(bytes.len(),crate::color::source::MAX_PROFILE_BYTES);
        drop(opened);pollster::block_on(store.retire()).unwrap();drop(store);
        if let Ok(SweepClaim::Claimed(s))=claim_sweep_path(&path) && pollster::block_on(s.is_deletable()).unwrap() {pollster::block_on(s.destroy()).unwrap();}
        assert!(!resource_path.exists());std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn previous_reader_recovery_with_opaque_import_report_and_notes_promotes_on_upgrade() {
        let mut original = editor();
        let occ = original.document.scene().order()[0];
        let occ_id = original.document.artwork.occurrences.id(occ).unwrap();
        let comp_id = original.document.artwork.compositions.id(original.document.artwork.root).unwrap();
        rename(&mut original, "Edited In Older Reader");
        let saved = prepared(&original);
        let mut raw_meta: Value = serde_json::from_slice(saved.metadata()).unwrap();
        let report_id = PortableId::random();
        let note_id = PortableId::random();
        let report_record = json!({
            "id": report_id,
            "type": "capy.import-report/1",
            "ancillary": true,
            "data": {
                "composition": { "ref": comp_id },
                "source_name": "Legacy.psd",
                "items": [{
                    "kind": "knockout",
                    "occurrence_id": occ_id,
                    "layer_name": "Ink"
                }],
                "has_saved_composite": true
            },
            "edit_policy": { "on_edit": "copy" }
        });
        let note_record = json!({
            "id": note_id,
            "type": "capy.import-note/1",
            "ancillary": true,
            "data": {
                "occurrence": { "ref": occ_id },
                "items": [{ "kind": "knockout" }]
            },
            "edit_policy": { "on_edit": "copy" }
        });
        raw_meta["extension_records"] = json!({
            report_id.to_string(): report_record,
            note_id.to_string(): note_record,
        });
        let mut restored = saved.load_metadata(raw_meta).expect("upgrade from older reader recovery must succeed");
        let report = restored.editor.document().import_report().expect("promoted import report");
        assert_eq!(report.source_name, "Legacy.psd");
        assert_eq!(report.items.len(), 1);
        assert!(restored.editor.document().import_note(occ).is_some());
        assert!(restored.editor.document().artwork.extensions.records.is_empty());
        restored.editor.undo().unwrap();
        assert!(restored.editor.document().import_report().is_some());
        assert!(restored.editor.document().import_note(occ).is_some());
        restored.editor.redo().unwrap();
        assert!(restored.editor.document().import_note(occ).is_some());
    }
    #[cfg(not(target_arch="wasm32"))]
    #[test]
    fn store_with_image_objects_and_no_vector_candidates_decodes_each_state_once() {
        use super::super::session_store::SessionStore;
        let root = std::env::temp_dir().join(format!("capy-session-image-once-{}", PortableId::random()));
        let path = root.join("drawing");
        let cancel = AtomicBool::new(false);
        let mut original = editor();
        let obj_handle = original.document.artwork.objects.insert(
            PortableId::random(),
            crate::authored::ImageObject::new(crate::authored::vector::clear_fallback_image()),
        ).unwrap();
        let occ = original.document.artwork.occurrences.insert(
            PortableId::random(),
            crate::Occurrence::new(crate::OccurrenceContent::Objects(obj_handle), "Photo"),
        ).unwrap();
        let stack = original.document.artwork.compositions.get(original.document.artwork.root).unwrap().result;
        original.document.artwork.stacks.get_mut(stack).unwrap().entries.push(occ);
        rename(&mut original, "Photo 1");
        rename(&mut original, "Photo 2");
        assert_eq!(original.undo.len(), 2);

        let mut store = pollster::block_on(SessionStore::open(&path)).unwrap();
        let capture = original.capture_session(original.capture(3, Default::default()).unwrap()).unwrap();
        pollster::block_on(store.checkpoint(&capture, SessionMetadata::from(json!({})), &cancel)).unwrap();
        drop(store);

        STATE_MANIFEST_BUILDS.with(|count| count.set(0));
        let mut reopened_store = pollster::block_on(SessionStore::open(&path)).unwrap();
        let loaded = pollster::block_on(reopened_store.load(ProjectLimits::default(), &cancel)).unwrap().unwrap();
        let manifests = STATE_MANIFEST_BUILDS.with(|count| count.get());
        assert_eq!(loaded.editor.document().artwork.objects.iter().count(), 1);
        assert_eq!(loaded.editor.undo.len(), 2);
        assert_eq!(manifests, 3);
        drop(loaded);
        drop(reopened_store);
        let _ = std::fs::remove_dir_all(root);
    }
    #[cfg(not(target_arch="wasm32"))]
    #[test]
    fn recovery_checks_each_locked_vector_version_once_across_history() {
        use super::super::session_store::SessionStore;
        let root = std::env::temp_dir().join(format!("capy-session-locked-vector-once-{}", PortableId::random()));
        let path = root.join("drawing");
        let cancel = AtomicBool::new(false);
        let mut original = editor();
        let mut future_record = Vec::new();
        super::super::vector_records::put_varuint(&mut future_record, super::super::vector_records::kind_word(95));
        super::super::vector_records::put_varuint(&mut future_record, 1);
        super::super::vector_records::put_varuint(&mut future_record, 0);
        let mut locked = crate::authored::ImageObject::new(crate::authored::vector::clear_fallback_image());
        locked.vector = Some(crate::authored::PreservedVector(
            Arc::from([(json!({"records": 1}), crate::authored::Resource::new(Arc::from(future_record)))]),
            Arc::from([]),
            Some(2),
        ));
        let oh = original.document.artwork.objects.insert(PortableId::random(), locked).unwrap();
        let occ = original.document.artwork.occurrences.insert(PortableId::random(), crate::Occurrence::new(crate::OccurrenceContent::Objects(oh), "LockedVec")).unwrap();
        let stack = original.document.artwork.compositions.get(original.document.artwork.root).unwrap().result;
        original.document.artwork.stacks.get_mut(stack).unwrap().entries.push(occ);
        let steps = 8usize;
        for step in 1..=steps { rename(&mut original, &format!("Step {step}")); }
        let total_states = steps + 1;
        assert_eq!(original.undo.len(), steps);

        let mut store = pollster::block_on(SessionStore::open(&path)).unwrap();
        let capture = original.capture_session(original.capture(total_states as u64, Default::default()).unwrap()).unwrap();
        pollster::block_on(store.checkpoint(&capture, SessionMetadata::from(json!({})), &cancel)).unwrap();
        drop(store);

        STATE_MANIFEST_BUILDS.with(|count| count.set(0));
        let mut reopened_store = pollster::block_on(SessionStore::open(&path)).unwrap();
        let loaded = pollster::block_on(reopened_store.load(ProjectLimits::default(), &cancel)).unwrap().unwrap();
        assert_eq!(loaded.editor.document().artwork.objects.iter().count(), 1);
        assert_eq!(loaded.editor.document().artwork.vectors.iter().count(), 0);
        assert_eq!(STATE_MANIFEST_BUILDS.with(|count| count.get()), total_states + 1);
        drop(loaded);
        drop(reopened_store);
        let _ = std::fs::remove_dir_all(root);
    }
}

#[cfg(test)]
#[path="session_tests.rs"]
pub(crate) mod persistence_tests;
