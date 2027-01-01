use super::*;
use crate::{Document, DocumentNames, Editor, ProjectLimits, SourceTarget, Edit, RecordChange,
    color::source::{SourceImage, SourceInterpretation, SourceChannels},
    package::{self, ByteSource, ByteRange, RangeState, ImmutableBacking}, raster::{TileBlob, TILE_SIZE}};
use std::{collections::BTreeMap, fs::File, io::{Read, Seek, SeekFrom}, sync::{Arc, Mutex, atomic::AtomicBool}};

fn stored_inventory(editor: &Editor) -> (crate::raster_storage::tests::Store, Arc<crate::raster_storage::RetainedTiles>) {
    let store = crate::raster_storage::tests::Store::new(&editor.retained_tiles());
    let inventory = editor.document().memory.owner.inventories.lock().unwrap().current.clone();
    (store, inventory)
}
fn current_inventory(editor: &Editor) -> Arc<crate::raster_storage::RetainedTiles> {
    editor.document().memory.owner.inventories.lock().unwrap().current.clone()
}

#[test]
fn shared_raster_content_metadata_is_charged_once_across_history_and_captures() {
    use crate::raster::{RasterData,RasterPlane,RasterRevision,RasterTile,TileKey};
    use crate::raster_storage::CONTENT_TREE_METADATA;
    for revisions in [1,4] {for capture_count in [0,1,3] {
        let memory=budget();
        let document=Document::new(crate::PortableId::random(),256,256,DocumentNames {paint:"Ink".into(),paper:"Paper".into()})
            .with_memory(DocumentMemory::new(memory,None));
        let target=document.working.target.unwrap();
        let descriptor=RasterPlane::Color.descriptor(Default::default());
        let blob=Arc::new(TileBlob::encode(descriptor,&[31,63,127,255].repeat(256*256)).unwrap());
        let data=||RasterData {tiles:[(TileKey {plane:RasterPlane::Color,coordinate:[0,0]},RasterTile::backed_shared(blob.clone()))].into(),..Default::default()};
        let old=data();let current=data();
        let old_owners=old.tiles.metadata_owners();let current_owners=current.tiles.metadata_owners();
        assert!(old_owners.iter().all(|(id,_)|current_owners.iter().all(|(other,_)|id!=other)));
        let mut editor=Editor::new(document);
        editor.perform(Edit::SetRaster {target,revision:RasterRevision::backed(old)}).unwrap();
        for _ in 0..revisions {
            editor.perform(Edit::SetRaster {target,revision:RasterRevision::backed(current.clone())}).unwrap();
        }
        editor.flush_memory();
        let inventory=current_inventory(&editor);
        let captures=(0..capture_count).map(|_|editor.document().memory.capture_current()).collect::<Vec<_>>();
        let parts=Owner::classify(&editor.document().memory.owner.snapshot(|_|()).0);
        let mut owners=std::collections::HashMap::new();inventory.resident_owners(&mut owners);
        let authored_trees=owners.iter().filter(|((kind,_),(_,authored))|*kind==CONTENT_TREE_METADATA && *authored).map(|(_, (bytes,_))|*bytes as u64).sum::<u64>();
        let history_trees=owners.iter().filter(|((kind,_),(_,authored))|*kind==CONTENT_TREE_METADATA && !*authored).map(|(_, (bytes,_))|*bytes as u64).sum::<u64>();
        assert!(authored_trees>=current_owners.iter().map(|(_,bytes)|*bytes as u64).sum());
        assert!(history_trees>=old_owners.iter().map(|(_,bytes)|*bytes as u64).sum());
        assert_eq!(parts.authored_metadata,inventory.authored_metadata as u64+authored_trees,
            "authored tree owners are metadata, shared by every capture and cloned revision");
        assert_eq!(parts.history_metadata,(inventory.metadata_bytes-inventory.authored_metadata) as u64+history_trees,
            "history-only tree owners remain history metadata");
        let payload=owners.iter().filter(|((kind,_),_)|*kind!=CONTENT_TREE_METADATA).map(|(_, (bytes,_))|*bytes as u64).sum::<u64>();
        assert_eq!(parts.authored+parts.history,payload,"tree metadata must not remain in spillable resident parts");
        assert_eq!(parts.captured,0,"captures of the current inventory hold nothing beyond it");
        assert_eq!(parts.authored+parts.history+parts.authored_metadata+parts.history_metadata,owners.values().map(|(bytes,_)|*bytes as u64).sum::<u64>()
            +inventory.metadata_bytes as u64,"classification preserves the single-inventory physical total");
        drop(captures);
    }}
}

fn budget() -> MemoryBudget {
    MemoryBudget::with_facts(crate::MemoryFacts { total_bytes:Some(16 << 30),available_bytes:Some(12 << 30),override_bytes:Some(2 << 30),..Default::default() })
}
struct Files(std::path::PathBuf);
impl Drop for Files { fn drop(&mut self) { let _=std::fs::remove_dir_all(&self.0); } }
struct Backing(Mutex<File>,u64);
impl ByteSource for Backing {
    fn byte_len(&self)->u64 {self.1}
    fn resident_bytes(&self)->usize {0}
    fn poll(&self,offset:u64,length:usize)->Result<RangeState,String> {
        if length>package::MAX_RANGE_BYTES || offset.checked_add(length as u64).is_none_or(|end|end>self.1) {return Err("Invalid fixture file range".into());}
        let mut bytes=vec![0;length];let mut file=self.0.lock().unwrap();
        file.seek(SeekFrom::Start(offset)).map_err(|error|error.to_string())?;
        file.read_exact(&mut bytes).map_err(|error|error.to_string())?;
        Ok(RangeState::Ready(ByteRange::new(bytes.into(),0..length).unwrap()))
    }
}
fn backing(path:&std::path::Path)->ImmutableBacking {
    let file=File::open(path).unwrap();let length=file.metadata().unwrap().len();
    ImmutableBacking::new(Arc::new(Backing(Mutex::new(file),length))).unwrap()
}
fn limits(memory:&MemoryBudget)->ProjectLimits {
    ProjectLimits {asset_bytes:memory.ram_limit_bytes(),raster_bytes:memory.ram_limit_bytes(),..Default::default()}
}
fn source_grid(width:u32,height:u32)->Arc<SourceImage> {
    let interpretation=SourceInterpretation {channels:SourceChannels::Rgba,depth:Default::default(),profile:Default::default(),profile_assumed:false};
    let descriptor=interpretation.descriptor();let mut bytes=vec![0;descriptor.byte_len([TILE_SIZE;2]).unwrap()];
    let mut random=17u32;let mut tiles=BTreeMap::new();
    for y in 0..height {for x in 0..width {
        for byte in &mut bytes {random^=random<<13;random^=random>>17;random^=random<<5;*byte=random as u8;}
        tiles.insert([x,y],Arc::new(TileBlob::encode(descriptor,&bytes).unwrap()));
    }}
    Arc::new(SourceImage {extent:[width*TILE_SIZE,height*TILE_SIZE],resolution:None,interpretation,tiles})
}

fn reserved_preview() -> (MemoryBudget, Editor, Edit, Edit, crate::MemoryReservation, u64) {
    let memory=budget();
    let document=Document::new(crate::PortableId::random(),768,768,DocumentNames {paint:"Preview".into(),paper:"Paper".into()})
        .with_memory(DocumentMemory::new(memory.clone(),None));
    let source=source_grid(3,3);let bytes=source.resident_bytes() as u64;
    let mut editor=Editor::new(document);
    let SourceTarget::Paint(target)=editor.document().working.target.unwrap() else {panic!()};
    let mut paint=editor.document().artwork.paint.get(target).unwrap().clone();
    paint.domain=[896;2];
    paint.base=Some(crate::PaintBase::new(source.into()));
    let insert=Edit::Paint(RecordChange::replace(&editor.document().artwork.paint,target,Some(paint)).unwrap());
    let inverse=editor.document().clone().apply(insert.clone()).unwrap();
    let reservation=memory.admit_import(16*1024*1024).unwrap();
    editor.preview_reserved(insert.clone(),reservation.clone()).unwrap();
    assert!(reservation.active());assert_eq!(memory.snapshot().reserved_bytes,16*1024*1024);
    (memory,editor,insert,inverse,reservation,bytes)
}

#[test]
fn reserved_preview_motion_keeps_admission_until_cancel_or_perform() {
    for apply in [false,true] {
        let (memory,mut editor,insert,inverse,reservation,bytes)=reserved_preview();
        let physical=memory.snapshot().ram_physical_bytes;
        let SourceTarget::Paint(target)=editor.document().working.target.unwrap() else {panic!()};
        for offset in 1..=10 {
            let mut paint=editor.document().artwork.paint.get(target).unwrap().clone();
            paint.base.as_mut().unwrap().offset=[offset,0];
            editor.preview(Edit::Paint(RecordChange::replace(&editor.document().artwork.paint,target,Some(paint)).unwrap())).unwrap();
            assert!(reservation.active());assert_eq!(memory.snapshot().ram_physical_bytes,physical);
        }
        if apply {
            editor.preview(inverse).unwrap();
            assert!(reservation.active());
            editor.perform(insert).unwrap();
            assert!(memory.snapshot().ram_pinned_bytes>=bytes);
            assert!(editor.can_undo());
        }else{
            editor.cancel_preview(inverse).unwrap();
            assert!(!editor.can_undo());
            assert!(editor.document().artwork.paint.get(target).unwrap().base.is_none());
        }
        assert!(!reservation.active());assert_eq!(memory.snapshot().reserved_bytes,0);
    }
}

#[test]
fn preview_capture_keeps_new_assets_after_commit_cancel_and_history_retirement() {
    for apply in [false,true] {
        let (memory,mut editor,insert,inverse,reservation,bytes)=reserved_preview();
        let snapshot=editor.document().scene().snapshot();
        let nested=snapshot.view().snapshot();
        assert!(memory.snapshot().ram_pinned_bytes<bytes+17*1024*1024);
        if apply {
            editor.preview(inverse).unwrap();
            editor.perform(insert).unwrap();
            editor.undo().unwrap();
            let SourceTarget::Paint(target)=editor.document().working.target.unwrap() else {panic!()};
            let mut paint=editor.document().artwork.paint.get(target).unwrap().clone();paint.domain=[769,768];
            editor.perform(Edit::Paint(RecordChange::replace(&editor.document().artwork.paint,target,Some(paint)).unwrap())).unwrap();
            assert!(!editor.can_redo());
        }else{editor.cancel_preview(inverse).unwrap();drop(insert);}
        assert!(!reservation.active());assert_eq!(memory.snapshot().reserved_bytes,0);
        assert!(memory.snapshot().ram_pinned_bytes>=bytes);
        assert!(memory.snapshot().ram_pinned_bytes<2*bytes);
        drop(editor);drop(snapshot);
        assert!(memory.snapshot().ram_pinned_bytes>=bytes);
        drop(nested);
        assert_eq!(memory.snapshot().ram_physical_bytes,0);
    }
}

#[test]
fn failed_reserved_preview_preserves_the_existing_admission() {
    let (memory,mut editor,_insert,inverse,reservation,_)=reserved_preview();
    let before=memory.snapshot().reserved_bytes;
    let SourceTarget::Paint(target)=editor.document().working.target.unwrap() else {panic!()};
    let paint=editor.document().artwork.paint.get(target).unwrap().clone();
    let bad=Edit::Paint(RecordChange {handle:crate::PaintHandle::from_index(u32::MAX),id:crate::PortableId::random(),value:Some(paint)});
    assert!(editor.preview_reserved(bad,memory.admit_import(1024*1024).unwrap()).is_err());
    assert!(reservation.active());assert_eq!(memory.snapshot().reserved_bytes,before);
    editor.cancel_preview(inverse).unwrap();
    assert_eq!(memory.snapshot().reserved_bytes,0);
}

#[test]
fn colour_previews_with_owned_programs_do_not_inventory_retained_storage() {
    let memory=budget();
    let mut document=Document::new(crate::PortableId::random(),256,256,DocumentNames {paint:"Paint".into(),paper:"Paper".into()});
    let SourceTarget::Paint(target)=document.working.target.unwrap() else {panic!()};
    document.artwork.paint.get_mut(target).unwrap().domain=[258;2];
    document.artwork.paint.get_mut(target).unwrap().base=Some(crate::PaintBase::new(source_grid(1,1).into()));
    let effect=document.artwork.effects.iter().next().unwrap().0;
    Arc::make_mut(&mut document.artwork.effects.get_mut(effect).unwrap().program).id="owned_colour_preview".into();
    let mut editor=Editor::new(document.with_memory(DocumentMemory::new(memory.clone(),None)));
    let (_store, _)=stored_inventory(&editor);
    for offset in [1,0] {
        let mut paint=editor.document().artwork.paint.get(target).unwrap().clone();paint.base.as_mut().unwrap().offset=[offset,0];
        editor.perform(Edit::Paint(RecordChange::replace(&editor.document().artwork.paint,target,Some(paint)).unwrap())).unwrap();
    }
    let inventory=current_inventory(&editor);
    for step in 0..10 {
        let mut application=editor.document().artwork.effects.get(effect).unwrap().clone();
        application.program=Arc::new((*application.program).clone());
        let index=application.values.iter().position(|value|matches!(value,crate::EffectValue::Number(_))).unwrap();
        application.values[index]=crate::EffectValue::Number(step as f32*0.05);
        let edit=Edit::Effect(RecordChange::replace(&editor.document().artwork.effects,effect,Some(application)).unwrap());
        assert!(!edit.requires_history_admission(editor.document()));
        editor.preview(edit).unwrap();
    }
    assert!(Arc::ptr_eq(&inventory,&current_inventory(&editor)));
    assert_eq!(memory.snapshot().reserved_bytes,0);
    let mut application=editor.document().artwork.effects.get(effect).unwrap().clone();
    let copied=|source:&crate::authored::Resource<str>|crate::authored::Resource::with_id(source.id(),source.storage().clone());
    let replacement=match &application.program.wgsl {
        crate::EffectShader::Code(source)=>crate::EffectShader::Code(copied(source)),
        crate::EffectShader::Linked {sources}=>{
            let mut sources=sources.to_vec();sources[0]=copied(&sources[0]);crate::EffectShader::Linked {sources:sources.into()}
        },
        crate::EffectShader::Modules(_)=>panic!("test program has resolved sources"),
    };
    Arc::make_mut(&mut application.program).wgsl=replacement;
    let edit=Edit::Effect(RecordChange::replace(&editor.document().artwork.effects,effect,Some(application)).unwrap());
    assert!(edit.requires_history_admission(editor.document()),"equal source text with a different owner still needs admission");
    editor.undo().unwrap();
    assert!(Arc::ptr_eq(&inventory,&current_inventory(&editor)));
    editor.flush_memory();
    assert!(!Arc::ptr_eq(&inventory,&current_inventory(&editor)));
}
fn assert_roundtrip(editor: &Editor, manifest: &[u8], identities: &[crate::PortableId], digests: &[[u8; 32]]) {
    let cancelled = AtomicBool::new(false);
    let capture = editor.capture(1, Default::default()).unwrap();
    let prepared = package::codec::PreparedPackage::prepare(&capture, None, &cancelled).unwrap();
    assert_eq!(prepared.manifest(), manifest);
    let images = editor.document().artwork.images().unwrap();
    let image = images.values().next().unwrap();
    assert_eq!(image.tiles.values().map(|tile| tile.resource_id()).collect::<Vec<_>>(), identities);
    for (tile, digest) in image.tiles.values().zip(digests) {
        assert_eq!(tile.content_digest().unwrap(), *digest);
    }
}
#[test]
fn import_above_512_mib_saves_reopens_and_recovers_with_the_same_budget() {
    let files=Files(std::env::temp_dir().join(format!("capy-budget-roundtrip-{}",crate::PortableId::random())));
    std::fs::create_dir_all(&files.0).unwrap();let package_path=files.0.join("large.capy");let recovery_path=files.0.join("recovery");
    let cancelled=AtomicBool::new(false);let memory=budget();
    let reservation=memory.admit_import(600*1024*1024).unwrap();
    let source=source_grid(41,50);assert!(source.resident_bytes()>512*1024*1024);
    let mut document=Document::new(crate::PortableId::random(),source.extent[0],source.extent[1],DocumentNames {paint:"Photo".into(),paper:"Paper".into()});
    let SourceTarget::Paint(target)=document.working.target.unwrap() else {panic!()};
    document.artwork.paint.get_mut(target).unwrap().base=Some(crate::PaintBase::new(source.clone().into()));
    document.validate(limits(&memory)).unwrap();
    let source_ids:Vec<_>=source.tiles.values().map(|tile|tile.resource_id()).collect();
    let source_digests:Vec<_>=source.tiles.values().map(|tile|tile.content_digest().unwrap()).collect();
    let editor=Editor::new(document.with_memory(DocumentMemory::new(memory.clone(),Some(reservation))));
    memory.update_ram(crate::MemoryFacts {override_bytes:Some(384*1024*1024),host_default_bytes:Some(384*1024*1024),..Default::default()},0);
    assert!(editor.retained_tiles().resident_bytes() as u64>memory.ram_limit_bytes());
    assert_eq!(ProjectLimits::default().asset_bytes,u64::MAX);
    assert_eq!(ProjectLimits::default().raster_bytes,u64::MAX);
    let capture=editor.capture(1,Default::default()).unwrap();
    let original = {
        let prepared = package::codec::PreparedPackage::prepare(&capture, None, &cancelled).unwrap();
        let manifest = prepared.manifest().to_vec();
        prepared.write(&mut File::create(&package_path).unwrap(), &cancelled).unwrap();
        manifest
    };
    let constrained=MemoryBudget::with_facts(crate::MemoryFacts {host_default_bytes:Some(384*1024*1024),override_bytes:Some(384*1024*1024),..Default::default()});
    let mut refused=Editor::new(Document::new(crate::PortableId::random(),64,64,DocumentNames {paint:"Unchanged".into(),paper:"Paper".into()}).with_memory(DocumentMemory::new(constrained.clone(),None)));
    let before=refused.document().clone();let checkpoint=refused.checkpoint();
    let SourceTarget::Paint(target)=before.working.target.unwrap() else {panic!()};
    let mut paint=before.artwork.paint.get(target).unwrap().clone();paint.domain=source.extent;paint.base=Some(crate::PaintBase::new(source.into()));
    assert!(refused.perform(Edit::Paint(RecordChange::replace(&before.artwork.paint,target,Some(paint)).unwrap())).is_err());
    assert_eq!(refused.document(),&before);assert_eq!(refused.checkpoint(),checkpoint);assert!(!refused.can_undo());
    assert_eq!(constrained.snapshot().reserved_bytes,0);assert!(constrained.snapshot().refusals>0);
    let session=editor.capture_session(capture.clone()).unwrap();
    let saved=package::session_store::tests::SavedSession::new(&session,serde_json::Value::Null,&cancelled).unwrap();
    let restored=saved.load().unwrap();
    assert_eq!(restored.editor.document().artwork,editor.document().artwork);
    drop((restored,saved,session));
    drop((editor,capture));
    let fresh=budget();
    let package::codec::OpenOutcome::Candidate {artwork,memory:admission,..}=package::codec::open_with_budget(backing(&package_path),limits(&fresh),&cancelled,fresh.clone()).unwrap() else {panic!("large artwork must reopen")};
    let reopened=Editor::new(Document::from_artwork(artwork).unwrap().with_memory(admission));
    assert_roundtrip(&reopened, &original, &source_ids, &source_digests);
    assert_eq!(fresh.snapshot().reserved_bytes,0);assert_eq!(reopened.retained_tiles().resident_bytes(),0);
    assert!(fresh.snapshot().ram_pinned_bytes<16*1024*1024);
    let capture=reopened.capture_session(reopened.capture(1,Default::default()).unwrap()).unwrap();
    let mut store=pollster::block_on(package::session_store::SessionStore::open(&recovery_path)).unwrap();
    pollster::block_on(store.checkpoint(&capture,serde_json::json!({}).into(),&cancelled)).unwrap();
    drop((reopened,capture,store));
    let recovery_budget=budget();let cache=crate::tile_io::ReadCache::new(recovery_budget.clone());
    let mut store=pollster::block_on(package::session_store::SessionStore::open_with_cache(&recovery_path,cache)).unwrap();
    let recovered=pollster::block_on(store.load_with_budget(limits(&recovery_budget),&cancelled,recovery_budget.clone())).unwrap().unwrap();
    assert_roundtrip(&recovered.editor, &original, &source_ids, &source_digests);
    let image=recovered.editor.document().artwork.images().unwrap();
    assert_eq!(image.values().next().unwrap().tiles.values().map(|tile|tile.resource_id()).collect::<Vec<_>>(),source_ids);
    assert_eq!(recovery_budget.snapshot().reserved_bytes,0);
    let pinned=recovery_budget.snapshot().ram_pinned_bytes;
    assert!(pinned>0);assert!(pinned<512*1024*1024);
    assert_eq!(recovered.editor.retained_tiles().resident_bytes(),0);
}

#[test]
fn native_capture_keeps_its_document_memory_owner_after_the_editor_drops() {
    let memory = budget();
    let document = Document::new(crate::PortableId::random(), 64, 64, DocumentNames { paint:"Paint".into(), paper:"Paper".into() })
        .with_memory(DocumentMemory::new(memory.clone(), None));
    let editor = Editor::new(document);
    let capture = editor.document().capture_artwork(Default::default());
    let before = memory.snapshot().ram_pinned_bytes;
    assert!(before > 0);
    drop(editor);
    assert_eq!(memory.snapshot().ram_pinned_bytes, before);
    drop(capture);
    assert_eq!(memory.snapshot().ram_physical_bytes, 0);
}

#[test]
fn scene_snapshot_keeps_import_bytes_after_undo_and_redo_retirement() {
    retained_import_snapshot(true);
}
#[test]
fn capture_keeps_import_bytes_after_undo_and_redo_retirement() {
    retained_import_snapshot(false);
}
fn retained_import_snapshot(scene:bool) {
    let memory=budget();
    let document=Document::new(crate::PortableId::random(),64,64,DocumentNames {paint:"Paint".into(),paper:"Paper".into()})
        .with_memory(DocumentMemory::new(memory.clone(),None));
    let mut editor=Editor::new(document);
    let SourceTarget::Paint(target)=editor.document().working.target.unwrap() else {panic!()};
    let mut paint=editor.document().artwork.paint.get(target).unwrap().clone();
    let source=source_grid(8,1);let bytes=source.resident_bytes() as u64;
    assert!(bytes>1024*1024);
    paint.domain=source.extent;paint.base=Some(crate::PaintBase::new(source.into()));
    editor.perform(Edit::Paint(RecordChange::replace(&editor.document().artwork.paint,target,Some(paint)).unwrap())).unwrap();
    let capture=if scene {None}else{Some(editor.capture(1,Default::default()).unwrap())};
    let snapshot=scene.then(||editor.document().scene().snapshot());
    let nested=snapshot.as_ref().map(|snapshot|snapshot.view().snapshot());
    assert!(memory.snapshot().ram_pinned_bytes<2*bytes,"capture shares physical source allocations");
    editor.undo().unwrap();
    let mut paint=editor.document().artwork.paint.get(target).unwrap().clone();
    paint.domain=[65,64];
    editor.perform(Edit::Paint(RecordChange::replace(&editor.document().artwork.paint,target,Some(paint)).unwrap())).unwrap();
    assert!(!editor.can_redo());
    assert!(memory.snapshot().ram_pinned_bytes>=bytes);
    let resident=editor.retained_tiles().resident_bytes() as u64;
    assert!(resident<bytes);
    drop(editor);
    assert!(memory.snapshot().ram_pinned_bytes>=bytes);
    drop(capture);
    drop(snapshot);
    if nested.is_some() {assert!(memory.snapshot().ram_pinned_bytes>=bytes);}
    drop(nested);
    assert_eq!(memory.snapshot().ram_physical_bytes,0);
}

#[test]
fn unchanged_frame_captures_share_the_current_inventory() {
    let memory=budget();
    let mut document=Document::new(crate::PortableId::random(),256,256,DocumentNames {paint:"Paint".into(),paper:"Paper".into()});
    let SourceTarget::Paint(target)=document.working.target.unwrap() else {panic!()};
    document.artwork.paint.get_mut(target).unwrap().base=Some(crate::PaintBase::new(source_grid(1,1).into()));
    let editor=Editor::new(document.with_memory(DocumentMemory::new(memory.clone(),None)));
    let (_store, inventory)=stored_inventory(&editor);
    let document_memory=&editor.document().memory;
    let current=document_memory.owner.inventories.lock().unwrap().current.clone();
    for _ in 0..10 {
        let capture=document_memory.capture_current();
        assert!(Arc::ptr_eq(&current,&capture._capture.as_ref().unwrap().inventory));
        drop(capture);
    }
    assert!(Arc::ptr_eq(&inventory,&current_inventory(&editor)));
}

#[test]
fn ordinary_edits_share_capture_inventory_until_one_idle_flush() {
    let memory=budget();
    let mut document=Document::new(crate::PortableId::random(),256,256,DocumentNames {paint:"Paint".into(),paper:"Paper".into()});
    let SourceTarget::Paint(target)=document.working.target.unwrap() else {panic!()};
    document.artwork.paint.get_mut(target).unwrap().base=Some(crate::PaintBase::new(source_grid(1,1).into()));
    let mut editor=Editor::new(document.with_memory(DocumentMemory::new(memory,None)));
    let (_store, inventory)=stored_inventory(&editor);
    let current=editor.document().memory.owner.inventories.lock().unwrap().current.clone();
    let occurrence=editor.document().artwork.occurrences.iter().next().unwrap().0;
    let rename=|editor:&Editor,name:&str| {
        let mut value=editor.document().artwork.occurrences.get(occurrence).unwrap().clone();value.name=name.into();
        Edit::Occurrence(RecordChange::replace(&editor.document().artwork.occurrences,occurrence,Some(value)).unwrap())
    };
    editor.perform(rename(&editor,"Renamed")).unwrap();
    assert!(editor.undo().unwrap());
    assert!(editor.redo().unwrap());
    let preview=rename(&editor,"Preview");
    let inverse=editor.document().clone().apply(preview.clone()).unwrap();
    editor.preview(preview).unwrap();
    editor.cancel_preview(inverse).unwrap();
    assert!(editor.memory_report_pending());
    let capture=editor.document().memory.capture_current();
    assert!(Arc::ptr_eq(&current,&capture._capture.as_ref().unwrap().inventory));
    drop(editor.document().scene().snapshot());
    drop(capture);
    assert!(Arc::ptr_eq(&inventory,&current_inventory(&editor)));
    editor.flush_memory();
    assert!(!editor.memory_report_pending());
    assert!(!Arc::ptr_eq(&inventory,&current_inventory(&editor)));
    let inventory=current_inventory(&editor);
    editor.flush_memory();
    assert!(Arc::ptr_eq(&inventory,&current_inventory(&editor)));
}

#[test]
fn new_and_pending_raster_publications_defer_inventory_until_idle() {
    use crate::raster::{RasterData,RasterPlane,RasterRevision,RasterTile,TileKey};
    for pending in [false,true] {
        let memory=budget();
        let mut document=Document::new(crate::PortableId::random(),2048,256,DocumentNames {paint:"Paint".into(),paper:"Paper".into()});
        let SourceTarget::Paint(target)=document.working.target.unwrap() else {panic!()};
        document.artwork.paint.get_mut(target).unwrap().base=Some(crate::PaintBase::new(source_grid(1,1).into()));
        let mut editor=Editor::new(document.with_memory(DocumentMemory::new(memory.clone(),None)));
        let (_store, inventory)=stored_inventory(&editor);
        let current=editor.document().memory.owner.inventories.lock().unwrap().current.clone();
        let before=memory.snapshot().ram_physical_bytes;
        let revision=if pending {RasterRevision::pending_within(4*1024*1024)} else {
            let descriptor=editor.document().composition().color.paint_descriptor();
            let tiles=(0..8).map(|x|(TileKey {plane:RasterPlane::Color,coordinate:[x,0]},RasterTile::pending(descriptor))).collect();
            RasterRevision::backed(RasterData {tiles,watercolor:None})
        };
        editor.perform(Edit::SetRaster {target:SourceTarget::Paint(target),revision:revision.clone()}).unwrap();
        assert!(editor.memory_report_pending());
        assert!(Arc::ptr_eq(&inventory,&current_inventory(&editor)));
        assert_eq!(memory.snapshot().reserved_bytes,0);
        assert_eq!(memory.snapshot().ram_physical_bytes,before);
        assert!(Arc::ptr_eq(&current,&editor.document().memory.owner.inventories.lock().unwrap().current));
        editor.flush_memory();
        assert!(!editor.memory_report_pending());
        assert!(!Arc::ptr_eq(&inventory,&current_inventory(&editor)));
        let capture=editor.document().memory.capture_current();
        let inventory=&capture._capture.as_ref().unwrap().inventory;
        assert!(!Arc::ptr_eq(&current,inventory));
        assert!(inventory.authored_rasters.contains(&revision.identity()));
        memory.flush_reports();
        let physical=memory.snapshot().ram_physical_bytes;
        assert!(physical>before+1024*1024);
        assert_eq!(physical,inventory.total_bytes() as u64);
    }
}

#[test]
fn reserved_import_commits_ownership_before_idle() {
    let (memory,mut editor,insert,inverse,reservation,bytes)=reserved_preview();
    editor.preview(inverse).unwrap();
    editor.perform_reserved(insert,reservation.clone()).unwrap();
    assert!(!reservation.active());
    assert_eq!(memory.snapshot().reserved_bytes,0);
    assert!(!editor.memory_report_pending());
    let capture=editor.document().memory.capture_current();
    assert!(capture._capture.as_ref().unwrap().inventory.resident_bytes() as u64>=bytes);
    assert!(memory.snapshot().ram_pinned_bytes>=bytes);
}

#[test]
fn undo_and_redo_reuse_the_retained_history_inventory_until_idle() {
    let (_,mut editor,insert,inverse,reservation,_)=reserved_preview();
    editor.preview(inverse).unwrap();
    editor.perform_reserved(insert,reservation).unwrap();
    let (_store, inventory)=stored_inventory(&editor);
    let current=editor.document().memory.owner.inventories.lock().unwrap().current.clone();
    assert!(editor.undo().unwrap());
    assert!(editor.memory_report_pending());
    assert!(editor.redo().unwrap());
    let capture=editor.document().memory.capture_current();
    assert!(Arc::ptr_eq(&current,&capture._capture.as_ref().unwrap().inventory));
    assert!(Arc::ptr_eq(&inventory,&current_inventory(&editor)));
    editor.flush_memory();
    assert!(!editor.memory_report_pending());
    assert!(!Arc::ptr_eq(&inventory,&current_inventory(&editor)));
}

#[test]
fn pressure_durability_releases_captured_tile_pins_before_a_store_read() {
    let memory = budget();
    let mut document = Document::new(crate::PortableId::random(), 512, 512,
        DocumentNames {paint: "Ink".into(), paper: "Paper".into()});
    let SourceTarget::Paint(target) = document.working.target.unwrap() else {panic!()};
    document.artwork.paint.get_mut(target).unwrap().base = Some(crate::PaintBase::new(source_grid(2, 2).into()));
    let mut editor = Editor::new(document.with_memory(DocumentMemory::new(memory.clone(), None)));
    let capture = editor.capture_session(editor.capture(1, Default::default()).unwrap()).unwrap();
    let mut paint = editor.document().artwork.paint.get(target).unwrap().clone();
    paint.base = Some(crate::PaintBase::new(source_grid(1, 1).into()));
    editor.perform(Edit::Paint(RecordChange::replace(&editor.document().artwork.paint, target, Some(paint)).unwrap())).unwrap();
    let retained = editor.retained_tiles();
    let tile = retained.blobs().unwrap().into_iter().next().unwrap();
    let expected = tile.decode_on_worker().unwrap();
    let path = Files(std::env::temp_dir().join(format!("capy-durable-accounting-{}", crate::PortableId::random())));
    let reads = crate::tile_io::ReadCache::new(memory.clone());
    let mut store = pollster::block_on(package::session_store::SessionStore::open_with_cache(&path.0, reads)).unwrap();
    memory.flush_reports();
    let pressure = memory.admit_import(memory.import_headroom_bytes()).unwrap();
    assert_eq!(memory.import_headroom_bytes(), 0);
    let before = memory.snapshot().ram_pinned_bytes;
    let released = pollster::block_on(store.make_durable(&retained, &AtomicBool::new(false))).unwrap() as u64;
    assert!(released > 0);
    assert_eq!(retained.resident_bytes(), 0);
    memory.flush_reports();
    assert_eq!(memory.snapshot().ram_pinned_bytes, before - released,
        "durability must release cached owner pins while editor, history and capture remain alive");
    assert!(memory.import_headroom_bytes() >= released);
    assert_eq!(tile.decode_on_worker().unwrap(), expected);
    assert!(editor.can_undo());
    assert_eq!(capture.artwork().checkpoint.document, editor.document().artwork.id);
    assert!(pressure.active());
}

fn document_rows(memory:&MemoryBudget)->[u64;2] {
    memory.flush_reports();let rows=memory.snapshot().rows;
    [crate::MemoryOwnerKind::Authored,crate::MemoryOwnerKind::History].map(|kind|rows[kind as usize][MemoryClass::Pinned as usize].ram_bytes)
}

#[test]
fn capture_refreshes_racing_editor_commits_never_leave_stale_rows() {
    use crate::raster::{RasterData,RasterPlane,RasterRevision,RasterTile,TileKey};
    let memory=budget();
    let document=Document::new(crate::PortableId::random(),4096,4096,DocumentNames {paint:"Ink".into(),paper:"Paper".into()})
        .with_memory(DocumentMemory::new(memory.clone(),None));
    let target=document.working.target.unwrap();
    let descriptor=RasterPlane::Color.descriptor(Default::default());
    let mut random=17u32;
    let mut noise=||Arc::new(TileBlob::encode(descriptor,&(0..TILE_SIZE*TILE_SIZE*4).map(|_|{random^=random<<13;random^=random>>17;random^=random<<5;random as u8}).collect::<Vec<_>>()).unwrap());
    let unique=(0..8).map(|_|noise()).collect::<Vec<_>>();let shared=noise();
    let big=RasterRevision::backed(RasterData {tiles:(0..16).flat_map(|y|(0..16).map(move|x|[x,y])).enumerate()
        .map(|(index,coordinate)|(TileKey {plane:RasterPlane::Color,coordinate},RasterTile::backed_shared(unique.get(index).unwrap_or(&shared).clone()))).collect(),..Default::default()});
    let mut editor=Editor::new(document);
    let occurrence=editor.document().artwork.occurrences.iter().next().unwrap().0;
    let rename=|editor:&Editor,name:String| {
        let mut value=editor.document().artwork.occurrences.get(occurrence).unwrap().clone();value.name=name.into();
        Edit::Occurrence(RecordChange::replace(&editor.document().artwork.occurrences,occurrence,Some(value)).unwrap())
    };
    let started=std::time::Instant::now();
    let (mut rounds,mut stale)=(0u32,0u32);
    while rounds<200 && started.elapsed()<std::time::Duration::from_secs(20) {
        editor.perform(Edit::SetRaster {target,revision:big.clone()}).unwrap();editor.flush_memory();
        let capture=editor.document().memory.capture_current();
        editor.perform(rename(&editor,format!("Kept {rounds}"))).unwrap();editor.flush_memory();
        assert!(editor.undo().unwrap() && editor.undo().unwrap());
        editor.perform(rename(&editor,format!("Round {rounds}"))).unwrap();
        let barrier=Arc::new(std::sync::Barrier::new(2));
        let refresh={let barrier=barrier.clone();std::thread::spawn(move||{barrier.wait();drop(capture);})};
        barrier.wait();
        editor.flush_memory();
        refresh.join().unwrap();
        let published=document_rows(&memory);
        editor.document().memory.owner.refresh();
        if published!=document_rows(&memory) {stale+=1;}
        rounds+=1;
    }
    assert_eq!(stale,0,"{stale} of {rounds} rounds left Authored or History stale after both writers finished");
}

#[test]
fn captures_sharing_an_inventory_charge_its_metadata_once() {
    let memory=budget();
    let mut document=Document::new(crate::PortableId::random(),256,256,DocumentNames {paint:"Paint".into(),paper:"Paper".into()});
    let SourceTarget::Paint(target)=document.working.target.unwrap() else {panic!()};
    document.artwork.paint.get_mut(target).unwrap().base=Some(crate::PaintBase::new(source_grid(1,1).into()));
    let mut editor=Editor::new(document.with_memory(DocumentMemory::new(memory.clone(),None)));
    let alone=document_rows(&memory);
    let first=editor.document().memory.capture_current();let second=editor.document().memory.capture_current();
    editor.document().memory.owner.refresh();
    assert_eq!(document_rows(&memory),alone,"captures of the current inventory add nothing");
    let mut paint=editor.document().artwork.paint.get(target).unwrap().clone();paint.domain=[257,256];
    editor.perform(Edit::Paint(RecordChange::replace(&editor.document().artwork.paint,target,Some(paint)).unwrap())).unwrap();
    editor.flush_memory();
    editor.document().memory.owner.refresh();
    let both=document_rows(&memory);
    drop(second);
    editor.document().memory.owner.refresh();
    assert_eq!(document_rows(&memory),both,"a second capture of the same inventory adds no metadata");
    drop(first);
    editor.document().memory.owner.refresh();
    assert!(document_rows(&memory)[0]<both[0]);
}

fn release_one_of_two_stale_snapshots(revision:crate::raster::RasterRevision,settle:impl FnOnce(),check:impl FnOnce(&MemoryBudget,u64,[u64;2],usize)) {
    let memory=budget();
    let competing=memory.register_owner(MemoryOwnerKind::Other,MemoryClass::Visible,None);
    competing.report(MemoryReport {demand_ram_bytes:16<<30,..Default::default()});
    let wakes=Arc::new(std::sync::atomic::AtomicUsize::new(0));
    {let wakes=wakes.clone();competing.set_wake(Arc::new(move||{wakes.fetch_add(1,Ordering::Relaxed);true}));}
    let document=Document::new(crate::PortableId::random(),256,256,DocumentNames {paint:"Ink".into(),paper:"Paper".into()})
        .with_memory(DocumentMemory::new(memory.clone(),None));
    let target=document.working.target.unwrap();
    let mut editor=Editor::new(document);
    editor.perform(Edit::SetRaster {target,revision}).unwrap();
    editor.flush_memory();
    let first=editor.document().scene().snapshot();let second=editor.document().snapshot();
    let occurrence=editor.document().artwork.occurrences.iter().next().unwrap().0;
    let mut renamed=editor.document().artwork.occurrences.get(occurrence).unwrap().clone();renamed.name="Renamed".into();
    editor.perform(Edit::Occurrence(RecordChange::replace(&editor.document().artwork.occurrences,occurrence,Some(renamed)).unwrap())).unwrap();
    editor.flush_memory();
    memory.flush_reports();
    let headroom=memory.import_headroom_bytes();let before=competing.grant().ram_bytes;
    wakes.store(0,Ordering::Relaxed);
    settle();
    assert_eq!(memory.import_headroom_bytes(),headroom,"settling a raster publishes no rows by itself");
    drop(first);
    check(&memory,headroom,[before,competing.grant().ram_bytes],wakes.load(Ordering::Relaxed));
    let published=document_rows(&memory);
    editor.document().memory.owner.refresh();
    assert_eq!(document_rows(&memory),published,"the first stale release already published current rows");
    drop(second);
}

#[test]
fn stale_sibling_release_grants_after_tile_compression() {
    use crate::raster::{RasterData,RasterPlane,RasterRevision,RasterTile,TileKey};
    let descriptor=RasterPlane::Color.descriptor(Default::default());
    let tile=RasterTile::pending(descriptor);
    let revision=RasterRevision::backed(RasterData {tiles:[(TileKey {plane:RasterPlane::Color,coordinate:[0,0]},tile.clone())].into(),..Default::default()});
    release_one_of_two_stale_snapshots(revision,||tile.publish(Ok(TileBlob::encode(descriptor,&vec![7;(TILE_SIZE*TILE_SIZE*4) as usize]).unwrap())).unwrap(),
        |memory,headroom,[before,after],wakes| {
            assert!(after>before,"the competing owner receives the compressed tile's released estimate");
            assert_eq!(wakes,1);
            assert!(memory.admit_import(headroom+1).is_some(),"the released estimate admits a larger import");
        });
}

#[test]
fn stale_sibling_release_refuses_after_revision_publish() {
    use crate::raster::{RasterData,RasterPlane,RasterRevision,RasterTile,TileKey};
    let descriptor=RasterPlane::Color.descriptor(Default::default());
    let revision=RasterRevision::pending_within(4096);
    release_one_of_two_stale_snapshots(revision.clone(),
        ||revision.publish(Ok(RasterData {tiles:[(TileKey {plane:RasterPlane::Color,coordinate:[0,0]},RasterTile::pending(descriptor))].into(),..Default::default()})).unwrap(),
        |memory,headroom,[before,after],wakes| {
            assert!(after<before,"the competing owner yields the published pending tile's charge");
            assert_eq!(wakes,1);
            assert!(memory.admit_import(headroom).is_none(),"the published pending tile refuses an import that fit its estimate");
        });
}

#[test]
fn a_full_tile_table_reads_aliased_history_tiles_again_with_exact_rows() {
    use crate::raster::{RasterData,RasterPlane,RasterRevision,RasterTile,TileKey};
    use crate::raster_storage::{READ_TILE_CAPACITY,RESIDENT_READS,RetainedTiles};
    let descriptor=RasterPlane::Color.descriptor(Default::default());
    let authored_blob=Arc::new(TileBlob::encode(descriptor,&vec![9;(TILE_SIZE*TILE_SIZE*4) as usize]).unwrap());
    let history_blob=Arc::new(TileBlob::encode(descriptor,&vec![40;(TILE_SIZE*TILE_SIZE*4) as usize]).unwrap());
    let (aliases,history_aliases)=(READ_TILE_CAPACITY+512,64);
    let key=|index:usize|TileKey {plane:RasterPlane::Color,coordinate:[(index%64) as u32,(index/64) as u32]};
    let shared:Vec<_>=(0..aliases).map(|index|(key(index),RasterTile::backed_shared(authored_blob.clone()))).collect();
    let history_only:Vec<_>=(aliases..aliases+history_aliases).map(|index|(key(index),RasterTile::backed_shared(history_blob.clone()))).collect();
    let revision=|tiles:Vec<(TileKey,RasterTile)>|RasterRevision::backed(RasterData {tiles:tiles.into_iter().collect(),..Default::default()});
    let history=[0,1].map(|_|revision(shared.iter().chain(&history_only).cloned().collect()));
    let authored=revision(shared.clone());
    let trees=|revisions:&[&RasterRevision]|revisions.iter().flat_map(|revision|revision.wait_data().unwrap().tiles.metadata_owners()).map(|(_,bytes)|bytes as u64).sum::<u64>();
    let expected=[authored_blob.resident_bytes() as u64+trees(&[&authored]),history_blob.resident_bytes() as u64+trees(&[&history[0],&history[1]])];
    let inventory=RetainedTiles {rasters:vec![history[0].clone(),history[1].clone(),authored.clone()],authored_rasters:[authored.identity()].into(),..Default::default()};
    let memory=budget();
    let mut document_memory=DocumentMemory::new(memory.clone(),None);
    RESIDENT_READS.with(|reads|reads.set(0));
    document_memory.report(inventory);
    let held=READ_TILE_CAPACITY as u64;let (aliases,history_aliases)=(aliases as u64,history_aliases as u64);
    assert_eq!(RESIDENT_READS.with(std::cell::Cell::get),3*aliases+2*history_aliases-held,
        "the table holds exactly its capacity: later history tiles and every authored tile are read again");
    assert_eq!(document_rows(&memory),expected,"aliased tiles charge their shared blob once, authored when any authored revision holds it");
}

#[test]
fn a_stroke_in_a_large_drawing_checks_only_the_tiles_it_changed() {
    use crate::raster::{RasterData,RasterPlane,RasterRevision,RasterTile,TileKey};
    use crate::package::resources::DESCRIBED_TILES;
    let document=Document::new(crate::PortableId::random(),8*TILE_SIZE,8*TILE_SIZE,DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
    let target=document.working.target.unwrap();let occupied=document.artwork.occurrences.id(document.scene().order()[0]).unwrap();
    let descriptor=RasterPlane::Color.descriptor(Default::default());
    let blob=|value:u8|TileBlob::encode(descriptor,&vec![value;(TILE_SIZE*TILE_SIZE*4) as usize]).unwrap();
    let key=|index:u32|TileKey {plane:RasterPlane::Color,coordinate:[index%8,index/8]};
    let painted=(0..64).map(|index|(key(index),RasterTile::backed(blob(index as u8)))).collect::<Vec<_>>();
    let with=|tile:RasterTile|RasterRevision::backed(RasterData {tiles:painted.iter().map(|(at,held)|(*at,if *at==key(9) {tile.clone()} else {held.clone()})).collect(),..Default::default()});
    let mut editor=Editor::new(document);
    editor.perform(Edit::SetRaster {target,revision:with(painted[9].1.clone())}).unwrap();
    let described=|editor:&mut Editor,step:&mut dyn FnMut(&mut Editor)| {DESCRIBED_TILES.with(|tiles|tiles.set(0));step(editor);DESCRIBED_TILES.with(std::cell::Cell::get)};
    for tile in [RasterTile::pending(descriptor),RasterTile::backed(blob(200))] {
        assert!(described(&mut editor,&mut |editor|editor.perform(Edit::SetRaster {target,revision:with(tile.clone())}).unwrap())<8,"the stroke describes the tile it replaced, not the whole drawing");
        assert!(described(&mut editor,&mut |editor|assert!(editor.undo().unwrap()))<8 && described(&mut editor,&mut |editor|assert!(editor.redo().unwrap()))<8);
    }
    let held=painted[3].1.wait_backing().unwrap().resource_id();
    for taken in [held,occupied] {
        let checkpoint=editor.checkpoint();
        assert!(editor.document().clone().apply(Edit::SetRaster {target,revision:with(RasterTile::backed(blob(201).alias(taken)))}).is_err(),"a new tile cannot take an identity the drawing uses");
        assert!(editor.perform(Edit::SetRaster {target,revision:with(RasterTile::backed(blob(201).alias(taken)))}).is_err());
        assert_eq!(editor.checkpoint(),checkpoint);
    }
}

#[test]
fn raster_swap_describes_zero_tiles_when_ids_are_unique() {
    use crate::package::resources::DESCRIBED_TILES;
    use crate::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, RasterTiles, TileKey};
    let document = Document::new(
        crate::PortableId::random(),
        16 * TILE_SIZE,
        16 * TILE_SIZE,
        DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
    );
    let target = document.working.target.unwrap();
    let descriptor = RasterPlane::Color.descriptor(Default::default());
    let base = TileBlob::encode(descriptor, &vec![42u8; (TILE_SIZE * TILE_SIZE * 4) as usize]).unwrap();
    let mut tiles = RasterTiles::default();
    for y in 0..16u32 {
        for x in 0..16u32 {
            tiles.insert(TileKey { plane: RasterPlane::Color, coordinate: [x, y] }, RasterTile::backed(base.alias(crate::PortableId::random())));
        }
    }
    let mut editor = Editor::new(document);
    editor.perform(Edit::SetRaster { target, revision: RasterRevision::backed(RasterData { tiles: tiles.clone(), watercolor: None }) }).unwrap();
    let step = |editor: &Editor, seed: u8, col: u32| {
        let blob = TileBlob::encode(descriptor, &vec![seed; (TILE_SIZE * TILE_SIZE * 4) as usize]).unwrap();
        let mut next = (*editor.document().target_raster(target).unwrap().try_data().unwrap().unwrap()).clone();
        for y in 0..16u32 {
            next.tiles.insert(TileKey { plane: RasterPlane::Color, coordinate: [col, y] }, RasterTile::backed(blob.alias(crate::PortableId::random())));
        }
        RasterRevision::backed(next)
    };
    let r1 = step(&editor, 10, 0);
    editor.perform(Edit::SetRaster { target, revision: r1 }).unwrap();
    let r2 = step(&editor, 20, 1);
    editor.perform(Edit::SetRaster { target, revision: r2 }).unwrap();
    let r3 = step(&editor, 30, 2);

    DESCRIBED_TILES.with(|n| n.set(0));
    editor.perform(Edit::SetRaster { target, revision: r3.clone() }).unwrap();
    assert_eq!(DESCRIBED_TILES.with(std::cell::Cell::get), 0, "unique-ID perform must not build JSON tile descriptors");

    DESCRIBED_TILES.with(|n| n.set(0));
    assert!(editor.undo().unwrap());
    assert_eq!(DESCRIBED_TILES.with(std::cell::Cell::get), 0, "unique-ID undo must not build JSON tile descriptors");

    DESCRIBED_TILES.with(|n| n.set(0));
    assert!(editor.redo().unwrap());
    assert_eq!(DESCRIBED_TILES.with(std::cell::Cell::get), 0, "unique-ID redo must not build JSON tile descriptors");

    let mut standalone = editor.document().clone();
    let r4 = step(&editor, 40, 3);
    DESCRIBED_TILES.with(|n| n.set(0));
    standalone.apply(Edit::SetRaster { target, revision: r4 }).unwrap();
    assert_eq!(DESCRIBED_TILES.with(std::cell::Cell::get), 0, "unique-ID Document::apply must not build JSON tile descriptors");
}

#[test]
fn raster_swap_rejects_conflicting_tile_ids_in_candidate_and_undo() {
    use crate::DocumentError;
    use crate::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, RasterTiles, TileKey};
    let document = Document::new(
        crate::PortableId::random(),
        8 * TILE_SIZE,
        8 * TILE_SIZE,
        DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
    );
    let target = document.working.target.unwrap();
    let descriptor = RasterPlane::Color.descriptor(Default::default());
    let blob = |v: u8| TileBlob::encode(descriptor, &vec![v; (TILE_SIZE * TILE_SIZE * 4) as usize]).unwrap();
    let key = |x, y| TileKey { plane: RasterPlane::Color, coordinate: [x, y] };
    let mut initial = RasterTiles::default();
    let unchanged = blob(11);
    let unchanged_id = unchanged.resource_id();
    initial.insert(key(0, 0), RasterTile::backed(unchanged));
    let mut editor = Editor::new(document);
    editor.perform(Edit::SetRaster { target, revision: RasterRevision::backed(RasterData { tiles: initial, watercolor: None }) }).unwrap();

    let overwritten = blob(22);
    let overwritten_id = overwritten.resource_id();
    let mut s1 = (*editor.document().target_raster(target).unwrap().try_data().unwrap().unwrap()).clone();
    s1.tiles.insert(key(1, 0), RasterTile::backed(overwritten));
    editor.perform(Edit::SetRaster { target, revision: RasterRevision::backed(s1) }).unwrap();

    let mut s2 = (*editor.document().target_raster(target).unwrap().try_data().unwrap().unwrap()).clone();
    s2.tiles.insert(key(1, 0), RasterTile::backed(blob(33)));
    editor.perform(Edit::SetRaster { target, revision: RasterRevision::backed(s2) }).unwrap();

    let before_doc = editor.document().clone();
    let before_cp = editor.checkpoint();

    let mut cand_dup = (*editor.document().target_raster(target).unwrap().try_data().unwrap().unwrap()).clone();
    let dup_id = crate::PortableId::random();
    cand_dup.tiles.insert(key(2, 0), RasterTile::backed(blob(44).alias(dup_id)));
    cand_dup.tiles.insert(key(2, 1), RasterTile::backed(blob(55).alias(dup_id)));
    let cand_dup_rev = RasterRevision::backed(cand_dup);
    let err_perform = editor.perform(Edit::SetRaster { target, revision: cand_dup_rev.clone() }).unwrap_err();
    let err_apply = before_doc.clone().apply(Edit::SetRaster { target, revision: cand_dup_rev }).unwrap_err();
    assert_eq!(err_perform, err_apply);
    assert!(matches!(&err_perform, DocumentError::InvalidArtwork(msg) if msg.contains("Conflicting immutable resource identity")), "{err_perform:?}");
    assert_eq!(editor.document(), &before_doc);
    assert_eq!(editor.checkpoint(), before_cp);

    let mut undo_dup = (*editor.document().target_raster(target).unwrap().try_data().unwrap().unwrap()).clone();
    undo_dup.tiles.insert(key(3, 0), RasterTile::backed(blob(66).alias(overwritten_id)));
    let err_undo = editor.perform(Edit::SetRaster { target, revision: RasterRevision::backed(undo_dup) }).unwrap_err();
    assert!(matches!(&err_undo, DocumentError::InvalidArtwork(msg) if msg.contains("Conflicting immutable resource identity")), "{err_undo:?}");
    assert_eq!(editor.document(), &before_doc);
    assert_eq!(editor.checkpoint(), before_cp);

    let mut doc_dup = (*editor.document().target_raster(target).unwrap().try_data().unwrap().unwrap()).clone();
    doc_dup.tiles.insert(key(3, 1), RasterTile::backed(blob(77).alias(unchanged_id)));
    let doc_dup_rev = RasterRevision::backed(doc_dup);
    let err_doc = editor.perform(Edit::SetRaster { target, revision: doc_dup_rev.clone() }).unwrap_err();
    let err_doc_apply = before_doc.clone().apply(Edit::SetRaster { target, revision: doc_dup_rev }).unwrap_err();
    assert_eq!(err_doc, err_doc_apply);
    assert!(matches!(&err_doc, DocumentError::InvalidArtwork(msg) if msg.contains("Conflicting immutable resource identity")), "{err_doc:?}");

    let mut same_bytes = (*editor.document().target_raster(target).unwrap().try_data().unwrap().unwrap()).clone();
    same_bytes.tiles.insert(key(4, 0), RasterTile::backed(blob(11).alias(unchanged_id)));
    editor.perform(Edit::SetRaster { target, revision: RasterRevision::backed(same_bytes) }).unwrap();

    let mut mixed = (*editor.document().target_raster(target).unwrap().try_data().unwrap().unwrap()).clone();
    mixed.tiles.insert(key(5, 0), RasterTile::pending(descriptor));
    let mixed_rev = RasterRevision::backed(mixed);
    let before_mixed = editor.document().clone();
    assert_eq!(
        editor.perform_with_history_budget(Edit::SetRaster { target, revision: mixed_rev }, 1),
        Err(DocumentError::MemoryBudgetExceeded)
    );
    assert_eq!(editor.document(), &before_mixed);
}

#[test]
fn id_hasher_mixes_aligned_two_part_keys() {
    use crate::authored::vector::IdBuild;
    use std::hash::BuildHasher;

    let build = IdBuild::default();
    let mask = 4095u64;
    for step in [16u64, 64, 4096] {
        let mut buckets = HashMap::<u64, usize>::new();
        for i in 0..4096u64 {
            let bucket = build.hash_one((0u8, 0x7f12_3456_0000 + i * step)) & mask;
            *buckets.entry(bucket).or_default() += 1;
        }
        assert!(buckets.len() >= 2000, "step={step} used only {}/4096 buckets", buckets.len());
        assert!(buckets.values().copied().max().unwrap_or(0) <= 16, "step={step} max bucket too deep");
    }
    let kinds: std::collections::HashSet<u64> = (0..6u8).map(|kind| build.hash_one((kind, 0x7f12_3456_1000u64)) & mask).collect();
    assert_eq!(kinds.len(), 6);
}
