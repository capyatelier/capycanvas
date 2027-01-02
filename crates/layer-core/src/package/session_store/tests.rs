    pub(super) trait Wait:std::future::Future+Sized {fn wait(self)->Self::Output {pollster::block_on(self)}}
    impl<F:std::future::Future> Wait for F {}
    pub(super) trait Paths {
        fn generation_path(&self,id:PortableId)->PathBuf;
        fn pack_path(&self,id:PortableId)->PathBuf;
    }
    impl Paths for SessionStore {
        fn generation_path(&self,id:PortableId)->PathBuf {self.path.join("generations").join(format!("{id}.json"))}
        fn pack_path(&self,id:PortableId)->PathBuf {self.path.join("packs").join(format!("{id}.bin"))}
    }
    use super::super::store_io::{FileTransport,StoreFile,FileFuture,FileAccess,DirectoryEntry,NativeTransport};
    pub(super) enum Fault {
        Interrupt {operation:usize,after:bool},
        Partial(&'static [u8]),
        Sync(&'static str),
        Block {entered:std::sync::mpsc::Sender<()>,resume:std::sync::mpsc::Receiver<()>},
        Exit(&'static str),
        HeadWrite(usize),
        StorageFull,
        Remove,
        ReadPack(String),
        ReadHead(String,&'static str),
        List(u64),
    }
    #[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
    pub(super) struct IoCounts {pub opens:u64,pub lists:u64,pub reads:u64,pub facts:u64}
    type HeldRead = (Arc<dyn StoreFile>,u64,usize,Option<u32>,ReadCompletion);
    #[derive(Default)]
    pub(super) struct Control {pub fault:Option<Fault>,pub(super) io:IoCounts,pub(super) space:Option<Option<u64>>,pub(super) count:usize,pub(super) operations:Vec<String>,hold_reads:bool,reads:std::collections::VecDeque<HeldRead>}
    impl Control {
        fn refuse(&mut self,name:&str,step:&str)->Result<(),String> {
            if !matches!(&self.fault,Some(Fault::ReadHead(head,at)) if head==name && *at==step) {return Ok(());}
            self.fault=None;Err("Injected head read failure".into())
        }
    }
    fn controls()->&'static Mutex<BTreeMap<PathBuf,Weak<Transport>>> {
        static CONTROLS:OnceLock<Mutex<BTreeMap<PathBuf,Weak<Transport>>>>=OnceLock::new();CONTROLS.get_or_init(Default::default)
    }
    pub(super) fn control(store:&SessionStore)->Arc<Mutex<Control>> {controls().lock().unwrap()[&store.path].upgrade().unwrap().control.clone()}
    struct Transport {inner:Arc<dyn FileTransport>,control:Arc<Mutex<Control>>,lease:Arc<dyn Send+Sync>}
    struct TransportFile {inner:Arc<dyn StoreFile>,name:String,control:Arc<Mutex<Control>>}
    impl RangeReader for TransportFile {
        fn transfer_key(&self)->Option<String> {Some(format!("test-store:{}",self.name))}
        fn allocation_bytes(&self,offset:u64,length:usize)->usize {self.inner.allocation_bytes(offset,length)}
        fn read(&self,offset:u64,length:usize,crc:Option<u32>,completion:ReadCompletion) {
            let mut state=self.control.lock().unwrap();
            if matches!(&state.fault,Some(Fault::ReadPack(target)) if *target==self.name) {
                completion.complete(Err("Injected pack read failure".into()));return;
            }
            if state.hold_reads {state.reads.push_back((self.inner.clone(),offset,length,crc,completion));return;}
            drop(state);self.inner.read(offset,length,crc,completion)
        }
    }
    impl StoreFile for TransportFile {
        fn len(&self)->FileFuture<'_,u64> {Box::pin(async {self.control.lock().unwrap().refuse(&self.name,"len")?;self.inner.len().await})}
        fn read_at(&self,offset:u64,length:usize)->FileFuture<'_,Arc<[u8]>> {Box::pin(async move {
            {let mut state=self.control.lock().unwrap();state.io.reads+=1;state.refuse(&self.name,"read")?;}
            self.inner.read_at(offset,length).await
        })}
        fn write_at<'a>(&'a self,offset:u64,bytes:&'a [u8])->FileFuture<'a,()> {
            Box::pin(async move {
                if matches!(self.control.lock().unwrap().fault,Some(Fault::StorageFull)) {return Err(crate::package::storage_budget::STORAGE_UNAVAILABLE.into());}
                let head_write=if self.name.starts_with("head.") {match self.control.lock().unwrap().fault {Some(Fault::HeadWrite(length))=>Some(length),_=>None}}else {None};
                if let Some(length)=head_write {if length>0 {self.inner.write_at(offset,&bytes[..length.min(bytes.len())]).await?;}return Err("Injected head write failed".into());}
                let interrupted={let state=self.control.lock().unwrap();matches!(state.fault,Some(Fault::Interrupt {operation,after:false}) if operation==state.count+1)};
                if interrupted {self.inner.write_at(offset,&bytes[..bytes.len().min(7)]).await?;return Err("Interrupted write".into());}
                let exit=match self.control.lock().unwrap().fault {Some(Fault::Exit(stage))=>self.name.starts_with(stage),_=>false};
                if exit {self.inner.write_at(offset,&bytes[..bytes.len().min(7)]).await?;self.inner.flush().await?;std::process::exit(87);}
                let partial=if self.name.starts_with("packs/") {match self.control.lock().unwrap().fault {Some(Fault::Partial(bytes))=>Some(bytes),_=>None}}else {None};
                if let Some(partial)=partial {self.inner.write_at(offset,partial).await?;self.inner.flush().await?;return Err(std::io::Error::from(std::io::ErrorKind::StorageFull).to_string());}
                self.inner.write_at(offset,bytes).await
            })
        }
        fn flush(&self)->FileFuture<'_,()> {
            Box::pin(async move {
                let (interrupt,after,block,error)={
                    let mut state=self.control.lock().unwrap();state.count+=1;
                    state.operations.push(if self.name.starts_with("packs/") {"append"}else if self.name.starts_with("generations/") {"generations"}else {"head"}.into());
                    match state.fault.as_ref() {
                        Some(Fault::Interrupt {operation,after})=>(state.count==*operation,*after,None,None),
                        Some(Fault::Sync(error)) if self.name.starts_with("packs/")=>(false,false,None,Some(*error)),
                        Some(Fault::Block {..}) if self.name.starts_with("packs/")=>{
                            let Some(Fault::Block {entered,resume})=state.fault.take() else {unreachable!()};(false,false,Some((entered,resume)),None)
                        },_ =>(false,false,None,None),
                    }
                };
                if let Some((entered,resume))=block {entered.send(()).unwrap();resume.recv().unwrap();}
                if let Some(error)=error {return Err(error.into());}
                if interrupt && !after {return Err("Interrupted write".into());}
                self.inner.flush().await?;
                if interrupt {return Err("Interrupted flush".into());}Ok(())
            })
        }
    }
    impl FileTransport for Transport {
        fn storage_facts(&self)->FileFuture<'_,crate::package::storage_budget::StorageFacts> {Box::pin(async {
            self.control.lock().unwrap().io.facts+=1;
            let mut facts=self.inner.storage_facts().await?;
            if let Some(space)=self.control.lock().unwrap().space {facts.scope=format!("test:{:p}",Arc::as_ptr(&self.control));facts.available_bytes=space;}
            Ok(facts)
        })}
        fn open<'a>(&'a self,name:&'a str,access:FileAccess)->FileFuture<'a,Arc<dyn StoreFile>> {Box::pin(async move {
            {let mut state=self.control.lock().unwrap();state.io.opens+=1;state.refuse(name,"open")?;}
            Ok(Arc::new(TransportFile {inner:self.inner.open(name,access).await?,name:name.into(),control:self.control.clone()}) as Arc<dyn StoreFile>)
        })}
        fn list<'a>(&'a self,name:&'a str)->FileFuture<'a,Vec<DirectoryEntry>> {
            let mut state=self.control.lock().unwrap();state.io.lists+=1;
            if matches!(state.fault,Some(Fault::List(at)) if at==state.io.lists) {return Box::pin(async {Err("Injected list failure".into())});}
            self.inner.list(name)
        }
        fn remove<'a>(&'a self,name:&'a str)->FileFuture<'a,super::super::store_io::Removal> {Box::pin(async move {
            if matches!(self.control.lock().unwrap().fault,Some(Fault::Remove)) {return Err("Interrupted remove".into());}
            let mut removed=self.inner.remove(name).await?;
            if self.control.lock().unwrap().space.is_some() {removed.scope=format!("test:{:p}",Arc::as_ptr(&self.control));}Ok(removed)
        })}
    }
    pub(super) async fn open_store(path:&Path)->Result<SessionStore,String> {
        create_directory(path)?;let path=fs::canonicalize(path).map_err(|error|error.to_string())?;
        for name in ["resources","generations","packs"] {create_directory(&path.join(name))?;}
        let existing=controls().lock().unwrap().get(&path).and_then(Weak::upgrade);
        let transport=match existing {
            Some(transport)=>transport,
            None=>{
                let lease=Arc::new(OwnerLock::claim(&path.join(".lock"))?.ok_or("Recovery drawing is already open")?);
                let transport=Arc::new(Transport {inner:Arc::new(NativeTransport::new(path.clone())),control:Default::default(),lease});
                controls().lock().unwrap().insert(path.clone(),Arc::downgrade(&transport));transport
            },
        };
        SessionStore::open_transport(path,transport.clone(),transport.lease.clone(),ReadCache::process()).await
    }
    fn fault_checkpoint(store:&mut SessionStore,capture:&Captured,cancel:&AtomicBool,fault:Fault)->Result<PortableId,String> {
        let state=control(store);*state.lock().unwrap()=Control {fault:Some(fault),..Default::default()};
        let result=checkpoint(store,capture,cancel);*state.lock().unwrap()=Control::default();result
    }
    fn recorded_checkpoint(store:&mut SessionStore,capture:&Captured,cancel:&AtomicBool,operations:&mut Vec<String>)->Result<PortableId,String> {
        let state=control(store);*state.lock().unwrap()=Control::default();let result=checkpoint(store,capture,cancel);
        operations.extend(std::mem::take(&mut state.lock().unwrap().operations));result
    }
    pub(super) fn read_head(path:&Path)->Result<Vec<u8>,String> {
        let io=NativeTransport::new(path.into());
        match head::read(&io).wait()? {
            Some(published)=>serde_json::to_vec(&published.head).map_err(|error|error.to_string()),
            None=>fs::read(path.join("head.json")).map_err(|error|error.to_string()),
        }
    }
    fn write_head(path:&Path,bytes:&[u8])->Result<(),String> {
        let io=NativeTransport::new(path.into());let sequence=head::read(&io).wait()?.map_or(0,|published|published.sequence);
        match parse_head(bytes) {
            Ok(head)=>head::publish(&io,sequence,&head).wait().map(|_|()),
            Err(_)=>{
                for name in ["head.0","head.1"] {
                    if !path.join(name).exists() {continue;}
                    let mut slot=fs::read(path.join(name)).map_err(|error|error.to_string())?;
                    slot[16..20].copy_from_slice(&(bytes.len() as u32).to_le_bytes());slot[24..].fill(0);slot[24..24+bytes.len()].copy_from_slice(bytes);
                    let mut hash=crc32fast::Hasher::new();hash.update(&slot[8..20]);hash.update(&slot[24..]);slot[20..24].copy_from_slice(&hash.finalize().to_le_bytes());
                    let file=io.open(name,FileAccess::Write).wait()?;file.write_at(0,&slot).wait()?;file.flush().wait()?;
                }Ok(())
            },
        }
    }
    fn head_path(path:&Path)->PathBuf {
        ["head.0","head.1"].into_iter().filter_map(|name| {
            let bytes=fs::read(path.join(name)).ok()?;
            Some((u64::from_le_bytes(bytes.get(8..16)?.try_into().ok()?),path.join(name)))
        }).max_by_key(|(sequence,_)|*sequence).map_or_else(||path.join("head.json"),|(_,path)|path)
    }
    use super::*;
    use std::{fs::{self,OpenOptions},io::Write,sync::OnceLock};
    use super::native::import_sessions_using;
    #[cfg(windows)]
    use super::native::atomic_publish_checked;
    use crate::{Document, DocumentNames, Editor, raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey}};
    use serde_json::json;
    use super::super::session::{EditorCapture,SessionMetadata};
    pub(crate) struct SavedSession {store:std::cell::RefCell<Option<SessionStore>>,session:Vec<u8>,_directory:Directory}
    impl SavedSession {
        pub(crate) fn new(capture:&EditorCapture,metadata:impl Into<SessionMetadata>,cancel:&AtomicBool)->Result<Self,String> {
            let directory=Directory::new();let mut store=SessionStore::open(&directory.0).wait()?;
            let id=store.checkpoint(capture,metadata.into(),cancel).wait()?;
            let bytes=store.generation_metadata(&store.head.as_ref().unwrap().current,ProjectLimits::default().metadata_bytes).wait()?;
            let session=serde_json::to_vec(&StoredGeneration::parse(&bytes,ProjectLimits::default())?.session).unwrap();
            assert_eq!(store.generation(),Some(id));Ok(Self {store:std::cell::RefCell::new(Some(store)),session,_directory:directory})
        }
        pub(crate) fn metadata(&self)->&[u8] {&self.session}
        pub(crate) fn close(&self) {self.store.borrow_mut().take();}
        pub(crate) fn load(&self)->Result<OpenSession,String> {
            let mut store=self.store.borrow_mut();if store.is_none() {*store=Some(SessionStore::open(&self._directory.0).wait()?);}
            store.as_mut().unwrap().load(ProjectLimits::default(),&AtomicBool::new(false)).wait()?.ok_or("Missing test checkpoint".into())
        }
        pub(crate) fn load_metadata(&self,value:serde_json::Value)->Result<OpenSession,String> {
            let mut borrowed=self.store.borrow_mut();let store=borrowed.as_mut().unwrap();let reference=store.head.as_ref().unwrap().current.clone();
            let mut packed:serde_json::Value=serde_json::from_slice(&fs::read(store.generation_path(reference.id)).map_err(|error|error.to_string())?).map_err(|error|error.to_string())?;
            packed["session"]=value;let bytes=serde_json::to_vec(&packed).map_err(|error|error.to_string())?;
            fs::write(store.generation_path(reference.id),&bytes).map_err(|error|error.to_string())?;
            let mut current=store.head.clone().unwrap();current.current=Generation::new(reference.id,&bytes);
            head::publish(&*store._owner.io,store.sequence,&current).wait()?;
            store.load(ProjectLimits::default(),&AtomicBool::new(false)).wait()?.ok_or("Missing test checkpoint".into())
        }
        pub(crate) fn resource_digests(&self)->BTreeMap<String,String> {
            self.store.borrow().as_ref().unwrap().index.iter().map(|(id,entry)| {
                let bytes=entry.location.read_all().wait().unwrap();(id.to_string(),Sha256::digest(&bytes).iter().map(|byte|format!("{byte:02x}")).collect())
            }).collect()
        }
        pub(crate) fn resource_count(&self)->usize {self.store.borrow().as_ref().unwrap().index.len()}
        pub(crate) fn corrupt_payload(&self,missing:bool) {
            let borrowed=self.store.borrow();let store=borrowed.as_ref().unwrap();let location=&store.index.values().next().unwrap().location;let path=store.pack_path(location.range().pack.id);
            if missing {fs::remove_file(path).unwrap();}else {let mut bytes=fs::read(&path).unwrap();bytes[location.range().offset as usize]^=1;fs::write(path,bytes).unwrap();}
        }
    }
    pub(super) struct Captured {editor:EditorCapture,metadata:SessionMetadata,tiles:Vec<Arc<TileBlob>>}
    fn captured(editor:&EditorCapture,metadata:impl Into<SessionMetadata>)->Captured {
        Captured {editor:editor.clone(),metadata:metadata.into(),tiles:editor.retained_tiles().blobs().unwrap()}
    }
    pub(super) fn checkpoint(store:&mut SessionStore,capture:&Captured,cancel:&AtomicBool)->Result<PortableId,String> {
        store.checkpoint(&capture.editor,capture.metadata.clone(),cancel).wait()
    }
    fn interrupted_checkpoint(store:&mut SessionStore,capture:&Captured,cancel:&AtomicBool,interruption:Interrupted)->Result<PortableId,String> {
        let control=control(store);*control.lock().unwrap()=Control {fault:Some(Fault::Interrupt {operation:interruption.operation,after:interruption.after}),..Default::default()};
        let result=checkpoint(store,capture,cancel);*control.lock().unwrap()=Control::default();result
    }

    pub(super) struct Directory(pub(super) PathBuf);
    impl Directory {
        pub(super) fn new() -> Self {
            Self(std::env::temp_dir().join(format!("capy-session-store-test-{}", PortableId::random())))
        }
    }
    impl Drop for Directory { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }
    #[cfg(windows)]
    #[test]
    fn a_replace_refused_while_a_reader_holds_the_file_keeps_the_last_good_file_and_a_retry_succeeds() {
        use std::os::windows::fs::OpenOptionsExt;
        let directory = Directory::new();
        let path = directory.0.join("settings.json");
        atomic_replace(&path, b"last good").unwrap();
        let reader = fs::OpenOptions::new().read(true).share_mode(3).open(&path).unwrap();
        assert!(atomic_replace(&path, b"replacement").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"last good");
        assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 1, "the failed temporary file is removed");
        drop(reader);
        atomic_replace(&path, b"replacement").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"replacement");
    }
    #[cfg(windows)]
    #[test]
    fn restore_diagnostics_publish_and_clear_in_long_directories() {
        use std::os::windows::ffi::OsStrExt;
        let directory = Directory::new();
        let mut root = directory.0.clone();
        while root.as_os_str().encode_wide().count() < 280 { root = root.join("saved-drawings"); }
        fs::create_dir_all(&root).unwrap();
        for cause in ["first restore failure", "second restore failure"] {
            set_restore_error(&root, Some(cause)).unwrap();
            assert_eq!(restore_error(&root).unwrap().as_deref(), Some(cause));
            assert_eq!(count(&root), 1);
        }
        let error = atomic_publish_checked(&root.join("restore-error.txt"),
            |file| file.write_all(b"uncommitted failure").map_err(|error| error.to_string()),
            || Err("Cancelled".into())).unwrap_err();
        assert!(!error.published);
        assert_eq!(restore_error(&root).unwrap().as_deref(), Some("second restore failure"));
        assert_eq!(count(&root), 1);
        set_restore_error(&root, None).unwrap();
        assert_eq!(restore_error(&root).unwrap(), None);
        assert_eq!(count(&root), 0);
    }
    fn capture(marker: u8) -> Captured {
        let mut document = Document::new(PortableId::random(), 256, 256, DocumentNames { paint: "ink".into(), paper: "paper".into() });
        let descriptor = RasterPlane::Color.descriptor(Default::default());
        let tile = RasterTile::backed(TileBlob::encode(descriptor, &vec![marker; 256 * 256 * 4]).unwrap());
        *document.target_raster_mut(document.working.target.unwrap()).unwrap() = RasterRevision::backed(RasterData {
            tiles: [(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, tile)].into(), ..Default::default()
        });
        let editor = Editor::new(document);
        let capture = editor.capture_session(editor.capture(1, Default::default()).unwrap()).unwrap();
        captured(&capture, json!({"marker": marker}))
    }
    #[test]
    fn a_multi_layer_drawing_past_sixteen_thousand_tiles_saves_closes_and_reopens_identically() {
        use crate::{package::codec::{OpenOutcome,PreparedPackage},raster::TILE_SIZE};
        let grid=[128u32,65];
        let mut document=Document::new(PortableId::random(),grid[0]*TILE_SIZE,grid[1]*TILE_SIZE,DocumentNames {paint:"ink".into(),paper:"paper".into()});
        let layer=document.working.occurrence.unwrap();
        let (edit,_)=document.duplicate_layers_edit(&[layer],&document.output().context).unwrap();document.apply(edit).unwrap();
        let descriptor=RasterPlane::Color.descriptor(document.composition().color);
        let shades:Vec<_>=(0..256u32).map(|shade| {
            let mut bytes=vec![0;descriptor.byte_len([TILE_SIZE;2]).unwrap()];bytes[..4].copy_from_slice(&shade.to_le_bytes());
            RasterTile::backed(TileBlob::encode(descriptor,&bytes).unwrap())
        }).collect();
        let paint:Vec<_>=document.scene().targets().filter(|target|matches!(target,crate::authored::SourceTarget::Paint(_))).collect();
        assert_eq!(paint.len(),2);
        for (seed,target) in paint.iter().enumerate() {
            *document.target_raster_mut(*target).unwrap()=RasterRevision::backed(RasterData {tiles:(0..grid[0]*grid[1]).map(|index|
                (TileKey {plane:RasterPlane::Color,coordinate:[index%grid[0],index/grid[0]]},shades[(index as usize*7+seed)%shades.len()].clone())).collect(),..Default::default()});
        }
        let tiles=|document:&Document|document.artwork.paint.iter().map(|(_,id,source)|(id,source.raster.wait_data().unwrap().tiles.iter()
            .map(|(key,tile)|(*key,tile.wait_backing().unwrap().compressed_on_worker().unwrap().to_vec())).collect::<BTreeMap<_,_>>())).collect::<BTreeMap<_,_>>();
        let expected=tiles(&document);
        assert!(expected.values().map(BTreeMap::len).sum::<usize>()>16_384);
        document.admit(ProjectLimits::default()).unwrap();
        let cancel=AtomicBool::new(false);
        let artwork=Arc::new(document.artwork.clone());
        let capture=artwork.capture(crate::authored::CaptureCheckpoint {owner:1,document:artwork.id,session_generation:1,artwork_generation:1,working_generation:1,edit_checkpoint:1}).unwrap();
        let mut saved=Vec::new();PreparedPackage::prepare(&capture,None,&cancel).unwrap().write(&mut saved,&cancel).unwrap();
        let backing=crate::package::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(saved))).unwrap();
        let OpenOutcome::Candidate {artwork,..}=crate::package::codec::open(backing,ProjectLimits::default(),&cancel).unwrap() else {panic!("the saved drawing must reopen editable")};
        let reopened=Document::from_artwork(artwork).unwrap();
        reopened.admit(ProjectLimits::default()).unwrap();
        assert_eq!(tiles(&reopened),expected);
        let editor=Editor::new(document);
        let capture=editor.capture_session(editor.capture(1,Default::default()).unwrap()).unwrap();
        let directory=Directory::new();
        SessionStore::open(&directory.0).wait().unwrap().checkpoint(&capture,json!({}).into(),&cancel).wait().unwrap();
        let loaded=SessionStore::open(&directory.0).wait().unwrap().load(ProjectLimits::default(),&cancel).wait().unwrap().unwrap();
        let restored=loaded.editor.document();
        restored.admit(ProjectLimits::default()).unwrap();
        assert_eq!(tiles(restored),expected);
    }
    #[test]
    fn a_checkpoint_past_the_size_bound_drops_only_the_oldest_undo_states() {
        let bound=GENERATION_ENVELOPE_BYTES+1024*1024;
        let mut editor=Editor::new(Document::new(PortableId::random(),4096,4096,DocumentNames {paint:"ink".into(),paper:"paper".into()}));
        let target=editor.document().working.target.unwrap();
        let blob=TileBlob::encode(RasterPlane::Color.descriptor(Default::default()),&vec![9;256*256*4]).unwrap();
        for _ in 0..40 {
            let tiles=(0..256).map(|index|(TileKey {plane:RasterPlane::Color,coordinate:[index%16,index/16]},RasterTile::backed_shared(Arc::new(blob.alias(PortableId::random()))))).collect();
            editor.perform(crate::Edit::SetRaster {target,revision:RasterRevision::backed(RasterData {tiles,..Default::default()})}).unwrap();
        }
        editor.undo().unwrap();editor.undo().unwrap();
        let first_tile=|editor:&Editor|editor.document().scene().raster(target).unwrap().try_data().unwrap().unwrap().tiles.values().next().unwrap().wait_backing().unwrap().resource_id();
        let capture=editor.capture_session(editor.capture(1,Default::default()).unwrap()).unwrap();
        let directory=Directory::new();let cancel=AtomicBool::new(false);
        let mut store=SessionStore::open(&directory.0).wait().unwrap();
        let mut write=|both,all_steps|store.checkpoint_within(&capture,json!({}).into(),(bound,super::super::json::MAX_JSON_NODES),None,(both,all_steps),&cancel).wait();
        assert_eq!(write(true,true),Err(STEPS_CUT.into()));
        let generation=write(false,false).unwrap();
        assert_eq!(write(true,true),Err(STEPS_CUT.into()));
        let protected=write(true,false).unwrap();
        assert_eq!(store.generation(),Some(protected));
        let heads: Vec<_> = fs::read_dir(&directory.0).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("head")).collect();
        assert_eq!(heads.len(), 2, "protected checkpoint writes both heads even when steps are trimmed");
        assert!(fs::metadata(store.generation_path(generation)).unwrap().len()<=bound);
        drop(store);
        let mut restored=SessionStore::open(&directory.0).wait().unwrap().load(ProjectLimits::default(),&cancel).wait().unwrap().unwrap().editor;
        assert_eq!(first_tile(&restored),first_tile(&editor));
        let mut kept=0;
        while restored.can_undo() {restored.undo().unwrap();editor.undo().unwrap();kept+=1;assert_eq!(first_tile(&restored),first_tile(&editor));}
        assert!(kept>0 && editor.can_undo());
        for _ in 0..kept+2 {restored.redo().unwrap();editor.redo().unwrap();assert_eq!(first_tile(&restored),first_tile(&editor));}
        assert!(!restored.can_redo() && !editor.can_redo());
    }
    #[test]
    fn full_disk_keeps_pressure_and_checkpoint_bytes_in_ram_without_publishing() {
        use crate::package::storage_budget::STORAGE_UNAVAILABLE;
        for authoritative in [false,true] {for operation in ["pressure","checkpoint"] {
            let directory=Directory::new();let cancel=AtomicBool::new(false);let mut store=open_store(&directory.0).wait().unwrap();
            let old=capture(5);let head=checkpoint(&mut store,&old,&cancel).unwrap();
            let incoming=capture(9);let before=incoming.tiles.iter().map(|tile|tile.resident_bytes()).sum::<usize>();assert!(before>0);
            let state=control(&store);*state.lock().unwrap()=Control {space:Some(Some(if authoritative {1<<30}else {0})),fault:authoritative.then_some(Fault::StorageFull),..Default::default()};
            let result=match operation {
                "pressure"=>store.make_durable(&crate::raster_storage::RetainedTiles {sources:incoming.tiles.clone(),..Default::default()},&cancel).wait().map(|_|()),
                _=>checkpoint(&mut store,&incoming,&cancel).map(|_|()),
            };
            assert_eq!(result.unwrap_err(),STORAGE_UNAVAILABLE,"{operation}; authoritative={authoritative}");
            assert_eq!(store.generation(),Some(head));assert_eq!(head::read(&*store._owner.io).wait().unwrap().unwrap().head.current.id,head);
            assert_eq!(incoming.tiles.iter().map(|tile|tile.resident_bytes()).sum::<usize>(),before);
            if !authoritative {assert!(state.lock().unwrap().operations.is_empty());}
            *state.lock().unwrap()=Control::default();
            assert!(checkpoint(&mut store,&incoming,&cancel).is_ok());
        }}
    }
    #[test]
    fn async_stored_tile_read_retains_completed_bytes_until_its_lease_is_consumed() {
        use std::{future::Future,task::{Context,Poll,Waker}};
        let directory=Directory::new();let cancel=AtomicBool::new(false);
        let budget=crate::MemoryBudget::with_facts(crate::MemoryFacts {total_bytes:Some(1<<30),available_bytes:Some(1<<30),override_bytes:Some(1<<30),..Default::default()});
        let cache=ReadCache::new(budget.clone());cache.set_scheduler(Arc::new(|_|{}));
        let tile=Arc::new(TileBlob::encode(RasterPlane::Color.descriptor(Default::default()),&vec![53;256*256*4]).unwrap());
        let expected=tile.compressed_on_worker().unwrap().into_arc();
        let mut store=open_store(&directory.0).wait().unwrap();store.reads=cache.clone();
        store.make_durable(&crate::raster_storage::RetainedTiles {sources:vec![tile.clone()],..Default::default()},&cancel).wait().unwrap();
        assert_eq!(tile.resident_bytes(),0);let location=tile.compressed.location().unwrap().unwrap();
        let drain=budget.admit_import(budget.import_headroom_bytes()).unwrap();budget.flush_reports();assert_eq!(cache.limit_bytes(),0);
        let physical=budget.snapshot().ram_physical_bytes;let control=control(&store);control.lock().unwrap().hold_reads=true;
        let mut read=Box::pin(tile.read_compressed());let mut context=Context::from_waker(Waker::noop());
        assert!(read.as_mut().poll(&mut context).is_pending());cache.drive();
        let (file,offset,length,crc,completion)=control.lock().unwrap().reads.pop_front().expect("one leased tile read");
        let retained=file.allocation_bytes(offset,length) as u64;
        assert_eq!(crc,Some(location.crc));file.read(offset,length,crc,completion);
        location.range().source.evict();cache.drive();budget.flush_reports();
        assert_eq!(budget.snapshot().ram_physical_bytes,physical+retained);
        let Poll::Ready(Ok(bytes))=read.as_mut().poll(&mut context) else {panic!("completed tile read retains its result")};drop(read);
        assert_eq!(&*bytes,&*expected);assert_eq!(crc32fast::hash(&bytes),location.crc);assert_eq!(bytes.retained_bytes() as u64,retained);
        location.range().source.evict();budget.flush_reports();assert_eq!(budget.snapshot().ram_physical_bytes,physical+retained);
        drop(bytes);location.range().source.evict();budget.flush_reports();assert_eq!(cache.limit_bytes(),0);
        cache.drive();budget.flush_reports();
        assert_eq!(budget.snapshot().ram_physical_bytes,physical);assert!(control.lock().unwrap().reads.is_empty());drop(drain);
    }
    #[test]
    fn parking_a_drawing_releases_its_cached_ranges_once_its_held_reads_finish() {
        use std::{future::Future,task::{Context,Poll,Waker}};
        let directory=Directory::new();let cancel=AtomicBool::new(false);
        let budget=crate::MemoryBudget::with_facts(crate::MemoryFacts {total_bytes:Some(1<<30),available_bytes:Some(1<<30),override_bytes:Some(1<<30),..Default::default()});
        let cache=ReadCache::new(budget.clone());cache.set_scheduler(Arc::new(|_|{}));
        let tiles=(0..3).map(|value|Arc::new(TileBlob::encode(RasterPlane::Color.descriptor(Default::default()),&vec![value;256*256*4]).unwrap())).collect::<Vec<_>>();
        let expected=tiles.iter().map(|tile|tile.compressed_on_worker().unwrap().into_arc()).collect::<Vec<_>>();
        let mut store=open_store(&directory.0).wait().unwrap();store.reads=cache.clone();
        let parked=crate::raster_storage::RetainedTiles {sources:tiles.clone(),..Default::default()};
        store.make_durable(&parked,&cancel).wait().unwrap();
        let physical=||{cache.drive();budget.flush_reports();budget.snapshot().ram_physical_bytes};let idle=physical();
        let cached=tiles[0].compressed_on_worker().unwrap().retained_bytes() as u64;
        let held=tiles[1].compressed_on_worker().unwrap();let held_bytes=held.retained_bytes() as u64;
        let control=control(&store);control.lock().unwrap().hold_reads=true;
        let mut running=Box::pin(tiles[2].read_compressed());let mut context=Context::from_waker(Waker::noop());
        assert!(running.as_mut().poll(&mut context).is_pending());cache.drive();
        let (file,offset,length,crc,completion)=control.lock().unwrap().reads.pop_front().expect("one running tile read");
        let reading=file.allocation_bytes(offset,length) as u64;
        assert_eq!(physical(),idle+cached+held_bytes+reading);
        parked.set_parked(true,&budget.register_owner(crate::MemoryOwnerKind::ParkedTabs,crate::MemoryClass::Warm,None),Default::default());
        assert_eq!(physical(),idle+held_bytes+reading,"parking keeps only held and running reads");
        file.read(offset,length,crc,completion);
        let Poll::Ready(Ok(bytes))=running.as_mut().poll(&mut context) else {panic!("the running read completes after parking")};drop(running);
        assert_eq!(&*held,&*expected[1]);assert_eq!(&*bytes,&*expected[2]);drop((held,bytes));
        assert_eq!(physical(),idle,"a parked drawing holds no cached ranges");
        control.lock().unwrap().hold_reads=false;drop(tiles[0].compressed_on_worker().unwrap());
        assert_eq!(physical(),idle+cached,"reading a parked drawing again caches its ranges");
    }
    struct FullCacheOpen {_directory:Directory,budget:crate::MemoryBudget,cache:crate::MemoryOwner,limit:u64,opened:std::sync::mpsc::Receiver<Result<bool,Refusal>>,worker:std::thread::JoinHandle<()>}
    fn open_beside_a_full_cache(wake:Option<Arc<dyn Fn() -> bool + Send + Sync>>)->FullCacheOpen {
        let directory=Directory::new();let cancel=AtomicBool::new(false);
        let mut document=Document::new(PortableId::random(),64,64,DocumentNames {paint:"Paint".into(),paper:"Paper".into()});
        document.artwork.metadata=Arc::new(crate::PhotoMetadata {xmp:Some(crate::authored::Resource::from(vec![7;64*1024])),..Default::default()});
        let editor=Editor::new(document);
        let capture=editor.capture_session(editor.capture(1,Default::default()).unwrap()).unwrap();
        SessionStore::open(&directory.0).wait().unwrap().checkpoint(&capture,json!({}).into(),&cancel).wait().unwrap();
        let budget=crate::MemoryBudget::with_facts(crate::MemoryFacts {override_bytes:Some(1<<30),..Default::default()});
        let limit=budget.ram_limit_bytes();
        let cache=budget.register_owner(crate::MemoryOwnerKind::Other,crate::MemoryClass::Warm,None);
        if let Some(wake)=wake {cache.set_wake(wake);}
        cache.report(crate::MemoryReport {ram_bytes:limit,demand_ram_bytes:limit,..Default::default()});
        let (send,opened)=std::sync::mpsc::channel();
        let worker={let path=directory.0.clone();let budget=budget.clone();std::thread::spawn(move || {
            let mut store=SessionStore::open(&path).wait().unwrap();
            send.send(store.load_with_budget(ProjectLimits::default(),&AtomicBool::new(false),budget).wait().map(|session|session.is_some())).unwrap();
        })};
        FullCacheOpen {_directory:directory,budget,cache,limit,opened,worker}
    }
    #[test]
    fn a_recovery_open_that_no_owner_can_make_room_for_fails_instead_of_waiting() {
        let open=open_beside_a_full_cache(None);
        assert_eq!(open.opened.recv_timeout(std::time::Duration::from_secs(10)),Ok(Err(crate::MEMORY_BUDGET_EXCEEDED.into())),
            "a recovery open beside memory no owner will release must fail with the memory limit");
        open.worker.join().unwrap();
    }
    #[test]
    fn a_session_open_reads_its_resources_only_into_room_another_owner_has_released() {
        let FullCacheOpen {_directory,budget,cache,limit,opened:receive,worker}=open_beside_a_full_cache(Some(Arc::new(||true)));
        assert!(receive.recv_timeout(std::time::Duration::from_millis(500)).is_err(),"the open read its resources into room another owner still holds");
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(10);
        let opened=loop {
            cache.report(crate::MemoryReport {ram_bytes:cache.grant().ram_bytes,demand_ram_bytes:limit,..Default::default()});
            let snapshot=budget.snapshot();
            assert!(snapshot.ram_physical_bytes+snapshot.reserved_bytes<=limit,"physical {} reserved {} limit {limit}",snapshot.ram_physical_bytes,snapshot.reserved_bytes);
            match receive.recv_timeout(std::time::Duration::from_millis(20)) {Ok(opened)=>break opened,Err(_)=>assert!(std::time::Instant::now()<deadline,"the cache's releases never let the open finish")}
        };
        assert_eq!(opened,Ok(true));
        worker.join().unwrap();
    }
    #[test]
    fn oversized_known_resource_is_rejected_before_payload_reads() {
        struct CountedFile {inner:Arc<dyn StoreFile>,reads:Arc<AtomicU64>}
        impl RangeReader for CountedFile {
            fn allocation_bytes(&self,offset:u64,length:usize)->usize {self.inner.allocation_bytes(offset,length)}
            fn read(&self,offset:u64,length:usize,crc:Option<u32>,completion:ReadCompletion) {
                self.reads.fetch_add(1,Ordering::Relaxed);self.inner.read(offset,length,crc,completion)
            }
        }
        impl StoreFile for CountedFile {
            fn len(&self)->FileFuture<'_,u64> {self.inner.len()}
            fn read_at(&self,offset:u64,length:usize)->FileFuture<'_,Arc<[u8]>> {self.reads.fetch_add(1,Ordering::Relaxed);self.inner.read_at(offset,length)}
            fn write_at<'a>(&'a self,offset:u64,bytes:&'a [u8])->FileFuture<'a,()> {self.inner.write_at(offset,bytes)}
            fn flush(&self)->FileFuture<'_,()> {self.inner.flush()}
        }
        let directory=Directory::new();let store=SessionStore::open(&directory.0).wait().unwrap();
        let length=4*1024*1024+1;let id=PortableId::random();let pack_id=PortableId::random();
        let file=store._owner.io.open(&format!("packs/{pack_id}.bin"),FileAccess::Create).wait().unwrap();
        file.write_at(length-1,&[0]).wait().unwrap();file.flush().wait().unwrap();
        let reads=Arc::new(AtomicU64::new(0));let cache=ReadCache::new(crate::MemoryBudget::default());
        let pack=Arc::new(Pack {id:pack_id,file:Arc::new(CountedFile {inner:file,reads:reads.clone()}),_owner:store._owner.clone(),source:Default::default(),extent:AtomicU64::new(length)});
        let location=Arc::new(StoreLocation::new(pack.clone(),pack.source(&cache),0,length,0,[0;32]));
        let mut resources=StoreResources {locations:[(id,location)].into(),..Default::default()};
        let metadata=json!({"resources":[{"id":id,"type":"capy.wgsl/1","encoding":"utf8","bytes":length.to_string(),"crc32":"00000000","data":{},"location":{"pack":"data/tiles-1.bin","offset":"0"}}]});
        assert!(resources.prepare(&metadata,&crate::MemoryBudget::default(),&AtomicBool::new(false)).wait().is_err());
        assert_eq!(reads.load(Ordering::Relaxed),0,"encoded bounds precede transport payload reads");
    }
    pub(super) fn copy_fixture(source: &Path, destination: &Path) {
        fs::create_dir_all(destination).unwrap();
        for entry in fs::read_dir(source).unwrap().map(|entry| entry.unwrap().path()) {
            let copy = destination.join(entry.file_name().unwrap());
            if entry.is_dir() { copy_fixture(&entry, &copy); } else { fs::copy(entry, copy).unwrap(); }
        }
    }
    pub(super) fn session_history(path: &Path) -> serde_json::Value {
        let cancel = AtomicBool::new(false); let mut store = SessionStore::open(path).wait().unwrap();
        let mut opened = store.load(ProjectLimits::default(), &cancel).wait().unwrap().unwrap();
        assert_eq!(store.loaded_generation(), store.generation());
        restored_history(&mut opened)
    }
    pub(super) fn restored_history(opened:&mut OpenSession)->serde_json::Value {
        let cancel=AtomicBool::new(false);
        let snapshot = |editor: &Editor| {
            let capture = editor.capture_session(editor.capture(11, editor.document().output().context.clone()).unwrap()).unwrap();
            let prepared = SavedSession::new(&capture, opened.metadata.clone(), &cancel).unwrap();
            let mut metadata: serde_json::Value = serde_json::from_slice(prepared.metadata()).unwrap(); metadata["checkpoint"]["owner"] = 0.into();
            let resources=prepared.resource_digests();
            for record in metadata["resources"].as_array_mut().unwrap() {record.as_object_mut().unwrap().remove("location");}
            json!({"metadata":metadata,"resources":resources})
        };
        let current = snapshot(&opened.editor); let mut history = Vec::new();
        while opened.editor.can_undo() { opened.editor.undo().unwrap(); history.push(snapshot(&opened.editor)); }
        while opened.editor.can_redo() { opened.editor.redo().unwrap(); history.push(snapshot(&opened.editor)); }
        assert!(!history.is_empty()); json!({"current":current,"history":history})
    }
    #[test]
    fn released_generation_import_preserves_history_aliases_and_fallback_without_changing_inputs() {
        fn input_bytes(root:&Path,owner_lock:Option<&Path>)->BTreeMap<PathBuf,Vec<u8>> {
            let mut bytes=BTreeMap::new();
            for entry in fs::read_dir(root).unwrap() {
                let path=entry.unwrap().path();
                if Some(path.as_path())==owner_lock {continue;}
                if path.is_dir() {for (name,value) in input_bytes(&path,owner_lock) {bytes.insert(path.file_name().map(PathBuf::from).unwrap().join(name),value);}}
                else {bytes.insert(path.file_name().map(PathBuf::from).unwrap(),fs::read(path).unwrap());}
            }bytes
        }
        let fixture=Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compat/1.0.15/session");
        let original=input_bytes(&fixture,None);let head:Head=serde_json::from_slice(&fs::read(fixture.join("head.json")).unwrap()).unwrap();
        let metadata=fs::read(fixture.join("generations").join(format!("{}.json",head.current.id))).unwrap();
        let value:serde_json::Value=serde_json::from_slice(&metadata).unwrap();
        let mut ranges=BTreeMap::<(String,u64,u64),ImmutableBacking>::new();let mut resources=BTreeMap::new();
        let mut aliases=BTreeMap::<u64,Vec<PortableId>>::new();
        for record in value["resources"].as_array().unwrap() {
            let id:PortableId=record["id"].as_str().unwrap().parse().unwrap();
            let bytes=fs::read(fixture.join("resources").join(format!("{id}.bin"))).unwrap();
            let key=(record["location"]["pack"].as_str().unwrap().to_owned(),super::super::manifest::decimal_u64(&record["location"]["offset"]).unwrap(),super::super::manifest::decimal_u64(&record["bytes"]).unwrap());
            let backing=ranges.entry(key).or_insert_with(||ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes.clone()))).unwrap()).clone();
            assert_eq!(&*backing.read_on_worker(0,bytes.len()).unwrap(),bytes);
            aliases.entry(backing.identity()).or_default().push(id);resources.insert(id,backing);
        }
        assert!(aliases.values().any(|ids|ids.len()>1));
        let directory=Directory::new();let baseline=Directory::new();copy_fixture(&fixture,&baseline.0);
        let expected=session_history(&baseline.0);let cancel=AtomicBool::new(false);
        let mut store=SessionStore::open(&directory.0).wait().unwrap();
        let mut previous=value.clone();previous["metadata"]["imported_previous"]=true.into();
        let previous=store.import_generation(None,&serde_json::to_vec(&previous).unwrap(),resources.clone(),&cancel).wait().unwrap();
        let mut opened=store.load(ProjectLimits::default(),&cancel).wait().unwrap().unwrap();
        let expected_previous=restored_history(&mut opened);drop(opened);
        let lengths=fs::read_dir(directory.0.join("packs")).unwrap().map(|entry|entry.unwrap().metadata().unwrap().len()).sum::<u64>();
        assert_eq!(lengths,ranges.keys().map(|(_,_,length)|(*length).max(1)).sum::<u64>());
        let current=store.import_generation(Some(previous),&metadata,resources.clone(),&cancel).wait().unwrap();
        assert_eq!(fs::read_dir(directory.0.join("packs")).unwrap().map(|entry|entry.unwrap().metadata().unwrap().len()).sum::<u64>(),lengths);
        for ids in aliases.values().filter(|ids|ids.len()>1) {
            let first=&store.index[&ids[0]].location;
            for id in &ids[1..] {let alias=&store.index[id].location;assert_eq!(first.range().pack.id,alias.range().pack.id);assert_eq!(first.range().offset,alias.range().offset);}
        }
        let mut opened=store.load(ProjectLimits::default(),&cancel).wait().unwrap().unwrap();assert_eq!(restored_history(&mut opened),expected);drop(opened);
        let owner_lock=directory.0.join(".lock");assert!(OwnerLock::claim(&owner_lock).unwrap().is_none());
        let before=input_bytes(&directory.0,Some(&owner_lock));
        assert!(matches!(store.import_generation(Some(previous),&metadata,resources.clone(),&cancel).wait(),Err(ImportFailure::Changed)));
        assert_eq!(store.generation(),Some(current));assert_eq!(input_bytes(&directory.0,Some(&owner_lock)),before);assert!(OwnerLock::claim(&owner_lock).unwrap().is_none());
        fs::write(store.generation_path(current),b"incomplete imported generation").unwrap();
        let (offer,mut opened)=offered(&mut store);assert_eq!(offer,CopyOffer {undo:all(2),redo:all(1),..OLDER});assert_eq!(restored_history(&mut opened),expected_previous);drop(opened);
        let bad=Directory::new();let mut bad_store=SessionStore::open(&bad.0).wait().unwrap();
        let (&id,backing)=resources.first_key_value().unwrap();let mut bytes=backing.read_on_worker(0,backing.byte_len() as usize).unwrap().to_vec();bytes[0]^=1;
        resources.insert(id,ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap());
        assert!(bad_store.import_generation(None,&metadata,resources,&cancel).wait().unwrap_err().message().contains("checksum"));
        assert!(bad_store.generation().is_none());assert!(head::read(&*bad_store._owner.io).wait().unwrap().is_none());
        assert_eq!(input_bytes(&fixture,None),original);
    }
    #[test]
    fn flat_session_moves_resume_at_every_store_manifest_and_lock_boundary() {
        for interrupt in 1..=4 {
            let directory = Directory::new(); let root = &directory.0;
            let crate_root = Path::new(env!("CARGO_MANIFEST_DIR"));
            copy_fixture(&crate_root.join("tests/compat/1.0.15/session"), &root.join("drawing-a"));
            copy_fixture(&crate_root.join("src/package/codec/fixtures/v1.0.14-paint-session"), &root.join("drawing-b"));
            let expected = [session_history(&root.join("drawing-a")), session_history(&root.join("drawing-b"))];
            let manifest = serde_json::to_vec(&json!({"generation":7,"drawings":[{"id":1,"key":"drawing-a"},{"id":2,"key":"drawing-b"}],"active":2,"clean_exit":false,"restoring":[],"blocked":[],"future_ui":{"keep":42}})).unwrap();
            fs::write(root.join("window-test.json"), &manifest).unwrap();
            let mut count = 0;
            assert!(import_sessions_using(root, ".json", ".lock", |_| {
                assert!(OwnerLock::claim(&root.join(".gc.lock")).unwrap().is_none());
                assert!(OwnerLock::claim(&root.join("packed/.gc.lock")).unwrap().is_none());
                count += 1; if count == interrupt { Err("Interrupted move".into()) } else { Ok(()) }
            }).is_err());
            let packed = import_session_directories(root, ".json", ".lock").unwrap();
            import_session_directories(root, ".json", ".lock").unwrap();
            assert!(!root.join("window-test.json").exists()); assert!(!root.join("window-test.lock").exists());
            assert!(packed.join("window-test.lock").is_file()); assert_eq!(fs::read(packed.join("window-test.json")).unwrap(), manifest);
            for (index, key) in ["drawing-a", "drawing-b"].into_iter().enumerate() {
                assert!(!root.join(key).exists()); assert_eq!(session_history(&packed.join(key)), expected[index]);
            }
            sweep_root(root, &BTreeSet::new(), &AtomicBool::new(false));
            assert!(!packed.join(".lock").exists()); assert!(packed.join("drawing-a/head.json").is_file()); assert!(packed.join("drawing-b/head.json").is_file());
        }
    }
    fn sweep_root(root: &Path, reachable: &BTreeSet<String>, cancelled: &AtomicBool) -> usize {
        let mut retired = 0;
        for entry in fs::read_dir(root).into_iter().flatten().flatten() {
            if cancelled.load(Ordering::Acquire) { break; }
            if entry.file_name().to_str().is_some_and(|key| !reachable.contains(key))
                && let Ok(SweepClaim::Claimed(store)) = claim_sweep_path(&entry.path())
                && store.is_deletable().wait().unwrap_or(false) && store.destroy().wait().is_ok() {
                retired += 1;
            }
        }
        retired
    }
    pub(super) fn many_tiles(count: u32) -> Captured {
        let mut document = Document::new(PortableId::random(), 50 * 256, count.div_ceil(50) * 256,
            DocumentNames { paint: "ink".into(), paper: "paper".into() });
        let descriptor = RasterPlane::Color.descriptor(Default::default());
        let tiles = (0..count).map(|index| {
            let mut bytes = vec![37; 256 * 256 * 4];
            bytes[..4].copy_from_slice(&index.to_le_bytes());
            let tile = RasterTile::backed(TileBlob::encode(descriptor, &bytes).unwrap());
            (TileKey { plane: RasterPlane::Color, coordinate: [index % 50, index / 50] }, tile)
        }).collect();
        *document.target_raster_mut(document.working.target.unwrap()).unwrap() = RasterRevision::backed(RasterData { tiles, ..Default::default() });
        let editor = Editor::new(document);
        let capture = editor.capture_session(editor.capture(1, Default::default()).unwrap()).unwrap();
        captured(&capture, json!({"marker": 37}))
    }
    #[test]
    fn two_thousand_tile_checkpoint_syncs_packs_and_reuses_existing_payloads() {
        let directory = Directory::new(); let cancel = AtomicBool::new(false);
        let prepared = many_tiles(2_000);
        let mut store = open_store(&directory.0).wait().unwrap();
        let mut operations = Vec::new();
        recorded_checkpoint(&mut store, &prepared, &cancel, &mut operations).unwrap();
        assert_eq!(operations.len(), 3);
        assert_eq!(&operations[..2], &["append", "generations"]);
        assert_eq!(count(&directory.0.join("resources")), 0);
        let bytes = store.generation_metadata(&store.head.as_ref().unwrap().current, ProjectLimits::default().metadata_bytes).wait().unwrap();
        let stored = StoredGeneration::parse(&bytes, ProjectLimits::default()).unwrap_or_else(|e| panic!("{}", e.message()));
        let mut spatial=super::super::session::SessionDraft::capture(&prepared.editor,prepared.metadata.clone(),u64::MAX,usize::MAX,&cancel).unwrap().spatial_order().into_iter().map(|(id,(_,y,x))|(id,[x,y])).collect::<Vec<_>>();spatial.sort_by_key(|(_,coordinate)|[coordinate[1],coordinate[0]]);
        assert_eq!(spatial.len(), 2_000);
        assert!(spatial.windows(2).all(|pair| stored.records[&pair[0].0].offset < stored.records[&pair[1].0].offset));
        let pack = resource_owner(&store, tile_resource(&prepared).payload.resource_id(), tile_resource(&prepared).bytes);
        let bytes = fs::read(&pack.path).unwrap();
        operations.clear();
        recorded_checkpoint(&mut store, &prepared, &cancel, &mut operations).unwrap();
        assert_eq!(operations.len(), 2);
        assert_eq!(fs::read(&pack.path).unwrap(), bytes);
        operations.clear();
        recorded_checkpoint(&mut store, &capture(42), &cancel, &mut operations).unwrap();
        assert_eq!(&operations[..2], &["append", "generations"]);
        assert_eq!(count(&directory.0.join("packs")), 1);
        assert_eq!(marker(&mut store), 42);
    }
    #[test]
    fn a_truncated_committed_pack_is_never_reused_for_append() {
        let directory = Directory::new(); let cancel = AtomicBool::new(false);
        let mut store = SessionStore::open(&directory.0).wait().unwrap();
        let first = capture(1); checkpoint(&mut store, &first, &cancel).unwrap();
        let pack = resource_owner(&store, tile_resource(&first).payload.resource_id(), tile_resource(&first).bytes);
        let head = read_head(&directory.0).unwrap();
        OpenOptions::new().write(true).open(&pack.path).unwrap().set_len(0).unwrap();
        assert_eq!(checkpoint(&mut store, &capture(2), &cancel).unwrap_err(), "Recovery pack is shorter than its committed extent");
        assert_eq!(fs::metadata(&pack.path).unwrap().len(), 0);
        assert_eq!(read_head(&directory.0).unwrap(), head);
    }
    #[test]
    fn failed_partial_append_keeps_last_good_extent_and_skips_its_tail() {
        let directory = Directory::new(); let cancel = AtomicBool::new(false);
        let original = capture(1); let second = capture(2);
        let mut store = open_store(&directory.0).wait().unwrap(); checkpoint(&mut store, &original, &cancel).unwrap();
        let owner = resource_owner(&store, tile_resource(&original).payload.resource_id(), tile_resource(&original).bytes);
        let committed = fs::metadata(&owner.path).unwrap().len();
        let head = read_head(&directory.0).unwrap();
        assert!(fault_checkpoint(&mut store,&second,&cancel,Fault::Partial(b"partial append")).is_err());
        let tail = fs::metadata(&owner.path).unwrap().len(); assert!(tail > committed);
        assert_eq!(read_head(&directory.0).unwrap(), head);
        assert_eq!(marker(&mut store), 1);
        drop(store);
        let mut store = open_store(&directory.0).wait().unwrap();
        assert_eq!((fs::metadata(&owner.path).unwrap().len(), marker(&mut store)), (tail, 1));
        checkpoint(&mut store, &second, &cancel).unwrap();
        let next = resource_owner(&store, tile_resource(&second).payload.resource_id(), tile_resource(&second).bytes);
        assert_eq!(owner.path, next.path); assert!(next.range().offset >= tail);
        assert_eq!(marker(&mut store), 2);
        let bytes = fs::read(&owner.path).unwrap(); assert_eq!(&bytes[committed as usize..tail as usize], b"partial append");
    }
    #[test]
    fn failed_append_sync_preserves_the_last_good_checkpoint() {
        let directory = Directory::new(); let cancel = AtomicBool::new(false);
        let mut store = open_store(&directory.0).wait().unwrap(); checkpoint(&mut store, &capture(1), &cancel).unwrap();
        let head = read_head(&directory.0).unwrap();
        assert_eq!(fault_checkpoint(&mut store,&capture(2),&cancel,Fault::Sync("Pack data sync failed")).unwrap_err(), "Pack data sync failed");
        assert_eq!(read_head(&directory.0).unwrap(), head); drop(store);
        let mut store = open_store(&directory.0).wait().unwrap(); assert_eq!(marker(&mut store), 1);
        checkpoint(&mut store, &capture(3), &cancel).unwrap(); assert_eq!(marker(&mut store), 3);
    }
    #[test]
    fn repeated_failed_rollovers_collect_only_unpublished_whole_packs() {
        let directory = Directory::new(); let cancel = AtomicBool::new(false); let first = capture(1); let second = capture(2);
        let mut store = open_store(&directory.0).wait().unwrap(); checkpoint(&mut store, &first, &cancel).unwrap();
        let owner = resource_owner(&store, tile_resource(&first).payload.resource_id(), tile_resource(&first).bytes);
        OpenOptions::new().write(true).open(&owner.path).unwrap().set_len(PACK_BYTES).unwrap();
        for _ in 0..10 {
            assert!(interrupted_checkpoint(&mut store, &second, &cancel, Interrupted { operation: 2, after: false }).is_err());
            assert_eq!(count(&directory.0.join("packs")), 2); assert_eq!(marker(&mut store), 1);
        }
        checkpoint(&mut store, &second, &cancel).unwrap(); assert_eq!(count(&directory.0.join("packs")), 2); assert_eq!(marker(&mut store), 2);
    }
    #[test]
    fn a_resource_retained_only_by_previous_is_reused_without_append() {
        let directory = Directory::new(); let cancel = AtomicBool::new(false); let first = capture(1);
        let mut store = open_store(&directory.0).wait().unwrap(); checkpoint(&mut store, &first, &cancel).unwrap();
        let owner = resource_owner(&store, tile_resource(&first).payload.resource_id(), tile_resource(&first).bytes);
        checkpoint(&mut store, &capture(2), &cancel).unwrap(); let length = fs::metadata(&owner.path).unwrap().len();
        let mut operations = Vec::new(); recorded_checkpoint(&mut store, &first, &cancel, &mut operations).unwrap();
        assert_eq!(operations.len(), 2); assert_eq!(fs::metadata(&owner.path).unwrap().len(), length); assert_eq!(marker(&mut store), 1);
    }
    #[cfg(unix)]
    #[test]
    fn verified_camera_checkpoint_does_not_open_or_read_payload_packs() {
        use std::os::unix::fs::PermissionsExt;
        let directory = Directory::new(); let cancel = AtomicBool::new(false); let prepared = capture(1);
        let mut store = open_store(&directory.0).wait().unwrap(); checkpoint(&mut store, &prepared, &cancel).unwrap();
        let owner = resource_owner(&store, tile_resource(&prepared).payload.resource_id(), tile_resource(&prepared).bytes);
        let permissions = fs::metadata(&owner.path).unwrap().permissions();
        fs::set_permissions(&owner.path, fs::Permissions::from_mode(0o000)).unwrap();
        assert!(fs::File::open(&owner.path).is_err());
        let mut operations = Vec::new(); let result = recorded_checkpoint(&mut store, &prepared, &cancel, &mut operations);
        fs::set_permissions(&owner.path, permissions).unwrap();
        result.unwrap(); assert_eq!(operations.len(), 2); assert_eq!(marker(&mut store), 1);
    }
    #[test]
    fn shared_owner_crossing_a_partly_filled_pack_is_written_once() {
        fn input(resource:crate::authored::Resource<[u8]>)->StoreInput {
            StoreInput::entry(&super::super::resources::ResourceEntry {kind:"capy.test/1",data:serde_json::json!({}),raw_encoding:"capy.test/1",payload:Payload::Encoded(resource)},&AtomicBool::new(false)).unwrap()
        }
        let directory=Directory::new();let cancel=AtomicBool::new(false);let mut store=SessionStore::open(&directory.0).wait().unwrap();
        store.store_inputs(vec![input(vec![1].into())],&cancel).wait().unwrap().commit().unwrap();
        let pack=store.append.unwrap().0;let path=store.pack_path(pack);
        OpenOptions::new().write(true).open(&path).unwrap().set_len(PACK_BYTES-16).unwrap();
        let owner:crate::authored::Resource<[u8]>=vec![17;8].into();let alias=owner.alias(PortableId::random());
        let first=owner.id();let second=alias.id();let separate:crate::authored::Resource<[u8]>=vec![29;16].into();let separate_id=separate.id();
        store.store_inputs(vec![input(owner),input(separate),input(alias)],&cancel).wait().unwrap().commit().unwrap();
        let first=&store.index[&first].location;let second=&store.index[&second].location;
        assert!(Arc::ptr_eq(first,second));assert_eq!(first.range().pack.id,pack);
        assert_eq!(&*first.read().wait().unwrap(),&[17;8]);assert_eq!(&*second.read().wait().unwrap(),&[17;8]);
        assert_eq!(&*store.index[&separate_id].location.read().wait().unwrap(),&[29;16]);
        let bytes=fs::read_dir(directory.0.join("packs")).unwrap().map(|entry|entry.unwrap().metadata().unwrap().len()).sum::<u64>();
        assert_eq!(bytes,PACK_BYTES-16+24);assert_eq!(count(&directory.0.join("packs")),2);
    }

    #[test]
    fn rollover_keeps_previous_pack_and_live_ranges() {
        let directory = Directory::new(); let cancel = AtomicBool::new(false);
        let original = capture(1); let second = capture(2);
        let mut store = SessionStore::open(&directory.0).wait().unwrap(); checkpoint(&mut store, &original, &cancel).unwrap();
        let owner = resource_owner(&store, tile_resource(&original).payload.resource_id(), tile_resource(&original).bytes);
        OpenOptions::new().write(true).open(&owner.path).unwrap().set_len(PACK_BYTES).unwrap();
        checkpoint(&mut store, &second, &cancel).unwrap();
        let next = resource_owner(&store, tile_resource(&second).payload.resource_id(), tile_resource(&second).bytes);
        assert_ne!(owner.path, next.path); assert_eq!(count(&directory.0.join("packs")), 2);
        let pack=owner.location.backing().unwrap();
        let RangeState::Ready(bytes)=pack.read_on_worker(0,owner.length as usize).map(RangeState::Ready).unwrap() else {panic!("worker read must complete")};
        assert_eq!(bytes.len(),owner.length as usize);
        let next_path = next.path.clone();
        drop(next); drop(second);
        store.retire().wait().unwrap(); assert!(owner.path.is_file()); assert!(!next_path.exists());
    }
    #[test]
    fn corrupt_pack_extents_ranges_and_aliases_are_rejected() {
        let directory = Directory::new(); let cancel = AtomicBool::new(false);
        let mut store = SessionStore::open(&directory.0).wait().unwrap();
        let generation = checkpoint(&mut store, &capture(1), &cancel).unwrap();
        let bytes = fs::read(store.generation_path(generation)).unwrap();
        let base: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        for corruption in 0..5 {
            let mut value = base.clone();
            let pack = parse_pack(value["session"]["resources"][0]["location"]["pack"].as_str().unwrap()).unwrap().to_string();
            match corruption {
                0 => value["session"]["resources"][0]["location"]["offset"] = u64::MAX.to_string().into(),
                1 => value["extents"][&pack] = 0.into(),
                2 => { value["extents"].as_object_mut().unwrap().remove(&pack); },
                3 => { value["session"]["resources"][0]["location"].as_object_mut().unwrap().remove("pack"); },
                _ => { value["extents"][PortableId::random().to_string()] = 1.into(); },
            }
            assert!(StoredGeneration::parse(&serde_json::to_vec(&value).unwrap(), ProjectLimits::default()).is_err());
        }
    }
    #[cfg(windows)]
    #[test]
    fn competing_owner_at_directory_rename_preserves_the_original_session() {
        struct Reclaim { owner: Option<OwnerLock>, path: PathBuf, competing: Arc<Mutex<Option<OwnerLock>>> }
        impl Drop for Reclaim {
            fn drop(&mut self) {
                drop(self.owner.take());
                *self.competing.lock().unwrap() = Some(OwnerLock::claim(&self.path).unwrap().unwrap());
            }
        }
        let root = Directory::new(); let source = root.0.join("scene"); create_directory(&source).unwrap();
        fs::write(source.join("window.json"), b"original membership").unwrap();
        let mut store = SessionStore::open(&source.join("drawing")).wait().unwrap();
        checkpoint(&mut store, &capture(1), &AtomicBool::new(false)).unwrap(); drop(store);
        let head = read_head(&source.join("drawing")).unwrap();
        let competing = Arc::new(Mutex::new(None));
        assert!(import_session_directories_with_owner(&root.0, "window.json", ".lock", |path| {
            Ok(OwnerLock::claim(path)?.map(|owner| Reclaim { owner: Some(owner), path: path.into(), competing: competing.clone() }))
        }).is_err());
        assert!(competing.lock().unwrap().is_some());
        assert!(OwnerLock::claim(&source.join(".lock")).unwrap().is_none());
        assert!(!root.0.join("packed/scene").exists());
        assert_eq!(fs::read(source.join("window.json")).unwrap(), b"original membership");
        assert_eq!(read_head(&source.join("drawing")).unwrap(), head);
    }
    #[test]
    fn native_namespace_import_preserves_live_and_downgrade_sessions() {
        let root = Directory::new(); create_directory(&root.0).unwrap();
        let old = root.0.join("scene"); create_directory(&old).unwrap();
        fs::write(old.join("window.json"), b"original membership").unwrap();
        let first = capture(1);
        let mut store = SessionStore::open(&old.join("drawing")).wait().unwrap(); checkpoint(&mut store, &first, &AtomicBool::new(false)).unwrap();
        let live = OwnerLock::claim(&old.join(".lock")).unwrap().unwrap();
        let mut callbacks = 0;
        import_session_directories_with_owner(&root.0, "window.json", ".lock", |path| {
            assert_eq!(path, old.join(".lock")); callbacks += 1; Ok(None::<OwnerLock>)
        }).unwrap();
        assert_eq!(callbacks, 1); assert!(OwnerLock::claim(&old.join(".lock")).unwrap().is_none());
        let packed = import_session_directories(&root.0, "window.json", ".lock").unwrap();
        assert!(old.is_dir()); assert!(!packed.join("scene").exists()); drop(live);
        import_session_directories(&root.0, "window.json", ".lock").unwrap(); assert!(old.is_dir());
        let reader = resource_owner(&store, tile_resource(&first).payload.resource_id(), tile_resource(&first).bytes); drop(store); drop(first);
        import_session_directories(&root.0, "window.json", ".lock").unwrap(); assert!(old.is_dir()); drop(reader);
        import_session_directories(&root.0, "window.json", ".lock").unwrap();
        assert_eq!(fs::read(packed.join("scene/window.json")).unwrap(), b"original membership");
        assert!(!old.exists());
        create_directory(&old).unwrap(); fs::write(old.join("window.json"), b"downgrade latest membership").unwrap();
        import_session_directories(&root.0, "window.json", ".lock").unwrap();
        assert_eq!(fs::read(packed.join("scene/window.json")).unwrap(), b"original membership");
        assert!(!old.exists());
        let renamed = fs::read_dir(&packed).unwrap().map(|entry| entry.unwrap().path()).find(|path| fs::read(path.join("window.json")).is_ok_and(|bytes| bytes == b"downgrade latest membership")).unwrap();
        fs::remove_dir_all(renamed).unwrap();
        let upgraded = packed.join("scene/drawing");
        let mut upgraded_store = SessionStore::open(&upgraded).wait().unwrap();
        let mut opened = upgraded_store.load(ProjectLimits::default(), &AtomicBool::new(false)).wait().unwrap().unwrap();
        let target = opened.editor.document().working.target.unwrap();
        let descriptor = RasterPlane::Color.descriptor(Default::default());
        let tile = RasterTile::backed(TileBlob::encode(descriptor, &vec![42; 256 * 256 * 4]).unwrap());
        opened.editor.perform(crate::Edit::SetRaster { target, revision: RasterRevision::backed(RasterData {
            tiles: [(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, tile)].into(), ..Default::default()
        }) }).unwrap();
        let capture = opened.editor.capture_session(opened.editor.capture(11, Default::default()).unwrap()).unwrap();
        checkpoint(&mut upgraded_store, &captured(&capture, json!({"marker":42})), &AtomicBool::new(false)).unwrap();
        drop(opened); drop(upgraded_store);
        let newest = session_history(&upgraded);
        sweep_root(&root.0, &BTreeSet::new(), &AtomicBool::new(false));
        assert_eq!(session_history(&upgraded), newest);
        let downgrade = root.0.join("new-legacy-window"); create_directory(&downgrade).unwrap();
        fs::write(downgrade.join("window.json"), b"fresh downgrade membership").unwrap();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compat/1.0.15/session");
        copy_fixture(&fixture, &downgrade.join("drawing"));
        let legacy = session_history(&downgrade.join("drawing"));
        import_session_directories(&root.0, "window.json", ".lock").unwrap();
        assert_eq!(session_history(&upgraded), newest);
        assert_eq!(session_history(&packed.join("new-legacy-window/drawing")), legacy);
        assert!(packed.join("new-legacy-window/window.json").is_file());
    }
    #[test]
    fn packed_checkpoints_preserve_all_sample_depths_and_auxiliary_planes() {
        use crate::color::SampleDepth;
        for depth in [SampleDepth::U8, SampleDepth::U16, SampleDepth::F16, SampleDepth::F32] {
            let directory = Directory::new(); let cancel = AtomicBool::new(false);
            let mut document = Document::new(PortableId::random(), 256, 256, DocumentNames { paint: "ink".into(), paper: "paper".into() });
            document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth = depth;
            let color = document.composition().color;
            let tiles = [RasterPlane::Color, RasterPlane::WatercolorWetness].into_iter().map(|plane| {
                let descriptor = plane.descriptor(color);
                let sample = if plane != RasterPlane::Color { vec![0x34; descriptor.bits_per_channel as usize / 8] }
                    else { match depth { SampleDepth::U8 => vec![42], SampleDepth::U16 => vec![0x34, 0x12],
                        SampleDepth::F16 => half::f16::from_f32(0.25).to_le_bytes().to_vec(), SampleDepth::F32 => 0.25f32.to_le_bytes().to_vec() } };
                let bytes = sample.repeat(descriptor.byte_len([256; 2]).unwrap() / sample.len());
                (TileKey { plane, coordinate: [0, 0] }, RasterTile::backed(TileBlob::encode(descriptor, &bytes).unwrap()))
            }).collect();
            *document.target_raster_mut(document.working.target.unwrap()).unwrap() = RasterRevision::backed(RasterData {
                tiles, watercolor: Some(crate::raster::RasterWatercolor { wet_edge: 0.25, burnt_edge: 0.5, edge_width: 2. }),
            });
            let editor = Editor::new(document);
            let expected = editor.document().target_raster(editor.document().working.target.unwrap()).unwrap().wait_data().unwrap();
            let capture = editor.capture_session(editor.capture(1, Default::default()).unwrap()).unwrap();
            let prepared = captured(&capture, json!({}));
            let mut store = SessionStore::open(&directory.0).wait().unwrap(); checkpoint(&mut store, &prepared, &cancel).unwrap(); drop(store);
            let mut store = SessionStore::open(&directory.0).wait().unwrap();
            let restored = store.load(ProjectLimits::default(), &cancel).wait().unwrap().unwrap();
            let document = restored.editor.document(); assert_eq!(document.composition().color.depth, depth);
            let actual = document.target_raster(document.working.target.unwrap()).unwrap().wait_data().unwrap();
            assert_eq!(actual.watercolor, expected.watercolor); assert_eq!(actual.tiles.len(), expected.tiles.len());
            for (key, tile) in &expected.tiles {
                let a = actual.tiles[key].wait_backing().unwrap(); let b = tile.wait_backing().unwrap();
                assert_eq!(a.descriptor, b.descriptor); assert_eq!(a.resource_id(), b.resource_id()); assert_eq!(a.decode_on_worker().unwrap(), b.decode_on_worker().unwrap());
            }
        }
    }
    #[test]
    fn opaque_resources_preserve_empty_ranges_and_seal_oversized_packs() {
        for length in [0, PACK_BYTES + 1_024] {
            struct Repeated(u64);
            impl ByteSource for Repeated {
                fn byte_len(&self) -> u64 { self.0 }
                fn poll(&self, offset: u64, length: usize) -> Result<RangeState, String> {
                    if offset.checked_add(length as u64).is_none_or(|end| end > self.0) { return Err("Repeat range exceeds source".into()); }
                    Ok(RangeState::Ready(ByteRange::new(vec![37; length].into(), 0..length)?))
                }
            }
            let directory = Directory::new(); let cancel = AtomicBool::new(false);
            let backing = ImmutableBacking::new(Arc::new(Repeated(length))).unwrap();
            let mut checksum = crc32fast::Hasher::new(); let chunk = vec![37; 1024];
            for _ in 0..length / 1024 { checksum.update(&chunk); }
            let id = PortableId::random();
            let opaque = Arc::new(crate::authored::OpaqueResource { id, kind: "future.attachment/1".into(), data: json!({}), encoding: "future.codec/1".into(),
                extra_fields: Default::default(), backing, offset: 0, length, crc32: checksum.finalize() });
            let mut document = Document::new(PortableId::random(), 256, 256, DocumentNames { paint: "ink".into(), paper: "paper".into() });
            document.artwork.extensions = Arc::new(crate::authored::Extensions { resources: [(id, opaque)].into(), ..Default::default() });
            let editor = Editor::new(document);
            let capture = editor.capture_session(editor.capture(1, Default::default()).unwrap()).unwrap();
            let prepared = captured(&capture, json!({}));
            let mut store = SessionStore::open(&directory.0).wait().unwrap(); checkpoint(&mut store, &prepared, &cancel).unwrap();
            let owner = resource_owner(&store, id, length); assert_eq!(owner.range().offset, 0); assert_eq!(fs::metadata(&owner.path).unwrap().len(), length.max(1));
            if length == 0 {
                let path = owner.path.clone();
                drop((owner, prepared, capture, editor, store));
                let missing = path.with_extension("held"); fs::rename(&path, &missing).unwrap();
                let mut store = SessionStore::open(&directory.0).wait().unwrap();
                let failed = store.load(ProjectLimits::default(), &cancel).wait().is_err();
                fs::rename(missing, &path).unwrap(); assert!(failed);
                let restored = store.load(ProjectLimits::default(), &cancel).wait().unwrap().unwrap();
                assert_eq!(restored.editor.document().artwork.extensions.resources[&id].length, 0);
                checkpoint(&mut store, &self::capture(2), &cancel).unwrap();
                continue;
            }
            let restored = store.load(ProjectLimits::default(), &cancel).wait().unwrap().unwrap();
            let resource = &restored.editor.document().artwork.extensions.resources[&id];
            if length != 0 { assert_eq!(&*resource.read_chunk(length - 1024, 1024, &cancel).unwrap(), chunk.as_slice()); }
            checkpoint(&mut store, &self::capture(2), &cancel).unwrap();
            if length > PACK_BYTES { assert_eq!(fs::metadata(&owner.path).unwrap().len(), length); }
        }
    }
    #[test]
    fn v1_1_3_color_modes_convert_in_every_undo_step() {
        use crate::color::{ColorReduction,TwoTone};
        let directory=Directory::new();let cancel=AtomicBool::new(false);
        copy_fixture(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src/package/codec/fixtures/v1.1.3-color-mode-session"),&directory.0);
        let steps=[
            (Some(ColorReduction::TwoTone(TwoTone::default())),[0,0,0,255]),
            (Some(ColorReduction::Grayscale),[100,100,100,200]),
            (None,[200,80,20,255]),
        ];
        for _ in 0..2 {
            let mut store=SessionStore::open(&directory.0).wait().unwrap();
            let mut restored=store.load(ProjectLimits::default(),&cancel).wait().unwrap().unwrap();
            let check=|editor:&Editor,(reduction,pixel):&(Option<ColorReduction>,[u8;4])| {
                let document=editor.document();let occurrence=document.working.occurrence.unwrap();
                assert_eq!(document.scene().occurrence(occurrence).unwrap().color_reduction,*reduction);
                let data=document.scene().raster(document.working.target.unwrap()).unwrap().wait_data().unwrap();
                assert_eq!(data.tiles.values().next().unwrap().wait_backing().unwrap().decode_on_worker().unwrap(),pixel.repeat(65536));
            };
            check(&restored.editor,&steps[0]);
            for step in &steps[1..] {assert!(restored.editor.undo().unwrap());check(&restored.editor,step);}
            for step in steps[..2].iter().rev() {assert!(restored.editor.redo().unwrap());check(&restored.editor,step);}
            let capture=restored.editor.capture_session(restored.editor.capture(2,Default::default()).unwrap()).unwrap();
            checkpoint(&mut store,&captured(&capture,restored.metadata),&cancel).unwrap();
        }
    }
    #[test]
    fn v1_0_14_paint_session_preserves_resources_history_and_identities() {
        let fixture=Path::new(env!("CARGO_MANIFEST_DIR")).join("src/package/codec/fixtures/v1.0.14-paint-session");
        let directory=Directory::new();let cancel=AtomicBool::new(false);
        copy_fixture(&fixture, &directory.0);
        let head:Head=serde_json::from_slice(&read_head(&directory.0).unwrap()).unwrap();
        let metadata:serde_json::Value=serde_json::from_slice(&fs::read(directory.0.join("generations").join(format!("{}.json",head.current.id))).unwrap()).unwrap();
        assert!(metadata["layout"].get("vectors").is_none());
        let mut store=SessionStore::open(&directory.0).wait().unwrap();
        let mut restored=store.load(ProjectLimits::default(),&cancel).wait().unwrap().unwrap();
        assert_eq!(store.loaded_generation(),Some(head.current.id));
        let document=restored.editor.document();
        assert_eq!(document.artwork.id.to_string(),"cb36dabee8e7459b89932a0dc0ebe7a7");
        assert_eq!(document.composition().size,[1024,1024]);assert!(document.artwork.vectors.is_empty());
        assert_eq!(document.artwork.occurrences.iter().map(|(h,id,o)|(h.index(),id.to_string(),o.name.as_ref())).collect::<Vec<_>>(),vec![
            (0,"be8351c98c2540a48d9307ab0108bebb".into(),"Upgrade source"),
            (1,"a9335685506d4224bee788264243dff8".into(),"Paper")]);
        let paint=match document.working.target.unwrap() {crate::SourceTarget::Paint(handle)=>handle,_=>panic!("Expected editable Paint layer")};
        assert_eq!(paint.index(),0);
        assert_eq!(document.artwork.paint.id(paint).unwrap().to_string(),"c7640099209e4fee9080371060ec828a");
        let image=document.artwork.paint.get(paint).unwrap().base.as_ref().unwrap().image.clone();
        assert_eq!(image.id().to_string(),"983fa80a28bd4dea8fa20d29713b49fa");assert_eq!(image.extent,[1024,1024]);
        let resource_ids=fs::read_dir(fixture.join("resources")).unwrap().map(|entry|entry.unwrap().path().file_stem().unwrap().to_str().unwrap().parse::<PortableId>().unwrap()).collect::<BTreeSet<_>>();
        assert_eq!(image.tiles.values().map(|tile|tile.resource_id()).collect::<BTreeSet<_>>(),resource_ids);assert_eq!(resource_ids.len(),16);
        let samples=|image:&crate::Image| {
            let mut rows=image.rows();let mut row=vec![0;image.row_bytes()];
            rows.read(0,&mut row).unwrap();assert_eq!(&row[..3],&[118,118,118]);
            rows.read(512,&mut row).unwrap();assert_eq!(&row[512*3..513*3],&[246,245,244]);
        };
        samples(&image);
        let artwork=document.artwork.clone();let working=document.working.clone();
        assert_eq!(restored.editor.checkpoint(),1);assert!(restored.editor.can_undo());assert!(!restored.editor.can_redo());
        restored.editor.undo().unwrap();assert_eq!(restored.editor.checkpoint(),0);assert!(!restored.editor.can_undo());assert!(restored.editor.can_redo());
        restored.editor.redo().unwrap();assert_eq!(restored.editor.checkpoint(),1);assert_eq!(restored.editor.document().artwork,artwork);
        assert_eq!(restored.editor.document().working,working);
        assert_eq!(restored.metadata.value["saved_checkpoint"],1);
        assert_eq!(restored.metadata.value["location"]["uri"],"fixtures/v1.0.14/Upgrade drawing.capy");
        let metadata=restored.metadata.value.clone();
        let capture=restored.editor.capture_session(restored.editor.capture(2,Default::default()).unwrap()).unwrap();
        let prepared=captured(&capture, restored.metadata);
        let current:serde_json::Value=serde_json::from_slice(SavedSession::new(&prepared.editor,prepared.metadata.clone(),&AtomicBool::new(false)).unwrap().metadata()).unwrap();assert_eq!(current["layout"]["vectors"],json!([]));
        let generation=checkpoint(&mut store, &prepared,&cancel).unwrap();assert_ne!(generation,head.current.id);drop(store);
        let mut reopened=SessionStore::open(&directory.0).wait().unwrap();
        let mut restored=reopened.load(ProjectLimits::default(),&cancel).wait().unwrap().unwrap();
        assert_eq!(reopened.loaded_generation(),Some(generation));assert_eq!(restored.metadata.value,metadata);
        assert_eq!(restored.editor.document().artwork,artwork);assert_eq!(restored.editor.document().working,working);
        samples(&restored.editor.document().artwork.paint.get(paint).unwrap().base.as_ref().unwrap().image);
        restored.editor.undo().unwrap();assert_eq!(restored.editor.checkpoint(),0);
        restored.editor.redo().unwrap();assert_eq!(restored.editor.checkpoint(),1);assert_eq!(restored.editor.document().artwork,artwork);
    }
    #[test]
    fn custom_authority_is_local_to_committed_generations_and_survives_fallback() {
        let root=Directory::new();let cancel=AtomicBool::new(false);
        let mut editor=Editor::new(Document::new(PortableId::random(),19,11,DocumentNames {paint:"ink".into(),paper:"paper".into()}));
        let handle=editor.document().artwork.effects.iter().next().unwrap().0;
        let program=crate::effect_catalog::custom_program("solid_color");
        let values=crate::EffectInstance::new(program.clone()).values;
        let application=crate::EffectApplication::new(program,values,editor.document().composition().size);
        editor.perform(crate::Edit::Effect(crate::RecordChange::replace(&editor.document().artwork.effects,handle,Some(application)).unwrap())).unwrap();
        let capture=editor.capture_session(editor.capture(1,Default::default()).unwrap()).unwrap();
        let prepared=captured(&capture, json!({"marker":42}));
        let mut store=open_store(&root.0).wait().unwrap();
        let first=checkpoint(&mut store, &prepared,&cancel).unwrap();
        assert!(store.load(ProjectLimits::default(),&cancel).wait().unwrap().is_some());
        let authority=store.programs.keys().copied().collect::<Vec<_>>();
        assert!(interrupted_checkpoint(&mut store, &prepared,&cancel,Interrupted {operation:1,after:false}).is_err());
        assert_eq!(store.programs.keys().copied().collect::<Vec<_>>(),authority);
        let second=checkpoint(&mut store, &prepared,&cancel).unwrap();
        let first_bytes=fs::read(store.generation_path(first)).unwrap();
        let second_bytes=fs::read(store.generation_path(second)).unwrap();
        fs::write(store.generation_path(second),b"corrupt metadata").unwrap();
        assert_eq!(offered(&mut store).0,CopyOffer {undo:all(1),..OLDER});
        fs::write(store.generation_path(second),&second_bytes).unwrap();
        drop(store);
        let mut reopened=open_store(&root.0).wait().unwrap();
        assert!(reopened.load(ProjectLimits::default(),&cancel).wait().err().unwrap().cause.contains("not approved"));
        assert_eq!(fs::read(reopened.generation_path(first)).unwrap(),first_bytes);
        assert_eq!(fs::read(reopened.generation_path(second)).unwrap(),second_bytes);
    }
    #[test]
    fn unapproved_generation_never_silently_restores_an_older_builtin_checkpoint() {
        let root=Directory::new();let cancel=AtomicBool::new(false);
        let mut editor=Editor::new(Document::new(PortableId::random(),19,11,DocumentNames {paint:"ink".into(),paper:"paper".into()}));
        let capture=editor.capture_session(editor.capture(1,Default::default()).unwrap()).unwrap();
        let builtin=captured(&capture, json!({"marker":1}));
        let mut store=SessionStore::open(&root.0).wait().unwrap();checkpoint(&mut store, &builtin,&cancel).unwrap();
        let handle=editor.document().artwork.effects.iter().next().unwrap().0;
        let program=crate::effect_catalog::custom_program("solid_color");let values=crate::EffectInstance::new(program.clone()).values;
        let application=crate::EffectApplication::new(program,values,editor.document().composition().size);
        editor.perform(crate::Edit::Effect(crate::RecordChange::replace(&editor.document().artwork.effects,handle,Some(application)).unwrap())).unwrap();
        let capture=editor.capture_session(editor.capture(1,Default::default()).unwrap()).unwrap();
        let custom=captured(&capture, json!({"marker":2}));
        let generation=checkpoint(&mut store, &custom,&cancel).unwrap();
        let metadata=fs::read(store.generation_path(generation)).unwrap();
        let head=read_head(&root.0).unwrap();drop(store);
        let mut store=SessionStore::open(&root.0).wait().unwrap();
        assert!(store.load(ProjectLimits::default(),&cancel).wait().err().unwrap().cause.contains("not approved"));
        assert_eq!(store.loaded_generation(),None);assert_eq!(store.generation(),Some(generation));
        assert_eq!(fs::read(store.generation_path(generation)).unwrap(),metadata);
        assert_eq!(read_head(&root.0).unwrap(),head);
    }
    fn count(path: &Path) -> usize { match fs::read_dir(path) { Ok(entries) => entries.count(), Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0, Err(error) => panic!("{error}") } }
    struct ReaderLease {location:Arc<StoreLocation>,path:PathBuf}
    impl std::ops::Deref for ReaderLease {type Target=StoreLocation;fn deref(&self)->&Self::Target {&self.location}}
    fn resource_owner(store:&SessionStore,id:PortableId,length:u64)->ReaderLease {
        let location=store.index[&id].location.clone();assert_eq!(location.length,length);
        ReaderLease {path:store.pack_path(location.range().pack.id),location}
    }
    struct TileResource<'a> {payload:&'a Arc<TileBlob>,bytes:u64}
    fn tile_resource(capture:&Captured)->TileResource<'_> {
        let payload=capture.tiles.first().unwrap();TileResource {payload,bytes:payload.compressed_len() as u64}
    }
    fn marker(store: &mut SessionStore) -> u8 {
        store.load(ProjectLimits::default(), &AtomicBool::new(false)).wait().unwrap().unwrap().metadata.value["marker"].as_u64().unwrap() as u8
    }

    pub(super) const NEWEST: CopyOffer = CopyOffer { older: false, undo: Steps { kept: 0, total: 0 }, redo: Steps { kept: 0, total: 0 }, blank: 0, locked: false, damaged: false };
    pub(super) const OLDER: CopyOffer = CopyOffer { older: true, damaged: true, ..NEWEST };
    fn all(total: usize) -> Steps { Steps { kept: total, total } }
    pub(super) fn agree(store: &mut SessionStore, offer: &CopyOffer, cancel: &AtomicBool, budget: crate::MemoryBudget) -> Result<OpenSession, Refusal> {
        store.copy(offer, ProjectLimits::default(), cancel, budget, |_| Ok(())).wait()
    }
    pub(super) fn offered(store: &mut SessionStore) -> (CopyOffer, OpenSession) {
        let cancel = AtomicBool::new(false);
        let offer = store.load(ProjectLimits::default(), &cancel).wait().err().unwrap().copy.unwrap();
        (offer, agree(store, &offer, &cancel, crate::MemoryBudget::process()).unwrap())
    }

    struct Interrupted { operation: usize, after: bool }

    #[test]
    fn failed_first_head_write_retries_without_copying_durable_resources() {
        for length in [0,32] {
            let directory=Directory::new();let cancel=AtomicBool::new(false);let capture=capture(17);
            let mut store=open_store(&directory.0).wait().unwrap();
            assert_eq!(fault_checkpoint(&mut store,&capture,&cancel,Fault::HeadWrite(length)).unwrap_err(),"Injected head write failed");
            assert!(store.generation().is_none());assert!(!directory.0.join("head.1").exists());
            let packs=fs::read_dir(directory.0.join("packs")).unwrap().map(|entry| {let entry=entry.unwrap();(entry.path(),entry.metadata().unwrap().len())}).collect::<BTreeMap<_,_>>();
            assert_eq!(packs.len(),1);
            checkpoint(&mut store,&capture,&cancel).unwrap();
            let after=fs::read_dir(directory.0.join("packs")).unwrap().map(|entry| {let entry=entry.unwrap();(entry.path(),entry.metadata().unwrap().len())}).collect::<BTreeMap<_,_>>();
            assert_eq!(after,packs);assert_eq!(marker(&mut store),17);
            assert_eq!(count(&directory.0.join("generations")),1);
        }
    }

    #[test]
    fn a_drawing_whose_newest_head_cannot_be_read_for_a_moment_keeps_its_last_edit_and_undo() {
        for step in ["open","len","read"] {
            let directory=Directory::new();let cancel=AtomicBool::new(false);
            let mut editor=Editor::new(Document::new(PortableId::random(),256,256,DocumentNames {paint:"ink".into(),paper:"paper".into()}));
            let mut store=open_store(&directory.0).wait().unwrap();save(&mut store,&editor);
            let target=editor.document().working.target.unwrap();
            editor.perform(crate::Edit::SetRaster {target,revision:tile_revision(1)}).unwrap();let edited=save(&mut store,&editor);
            let transport=controls().lock().unwrap()[&store.path].upgrade().unwrap();drop(store);
            let newest=head_path(&directory.0).file_name().unwrap().to_str().unwrap().to_owned();
            transport.control.lock().unwrap().fault=Some(Fault::ReadHead(newest,step));
            let refused=open_store(&directory.0).wait().map(drop);
            let mut store=open_store(&directory.0).wait().unwrap();
            let mut restored=store.load(ProjectLimits::default(),&cancel).wait().unwrap().unwrap().editor;
            assert_eq!(store.loaded_generation(),Some(edited),"{step}");
            assert!(restored.undo().unwrap(),"{step}");assert!(refused.is_err(),"{step}");
        }
    }

    #[test]
    fn lost_head_acknowledgement_preserves_the_last_acknowledged_previous_generation() {
        let directory=Directory::new();let cancel=AtomicBool::new(false);
        let mut store=open_store(&directory.0).wait().unwrap();let first=capture(1);
        let acknowledged=checkpoint(&mut store,&first,&cancel).unwrap();
        assert!(interrupted_checkpoint(&mut store,&capture(2),&cancel,Interrupted {operation:3,after:true}).is_err());
        let unacknowledged=store.generation().unwrap();assert_ne!(unacknowledged,acknowledged);
        assert_eq!(store.loaded_generation(),Some(acknowledged));
        let visible=head::read(&*store._owner.io).wait().unwrap().unwrap();assert_eq!(visible.head.current.id,unacknowledged);
        let committed=checkpoint(&mut store,&capture(3),&cancel).unwrap();
        assert_eq!(store.head.as_ref().unwrap().previous.as_ref().unwrap().id,acknowledged);
        assert_eq!(store.loaded_generation(),Some(committed));assert_eq!(marker(&mut store),3);
        assert!(store.generation_path(acknowledged).is_file());assert!(!store.generation_path(unacknowledged).exists());
    }

    #[test]
    fn interrupted_existing_head_overwrite_keeps_both_published_slot_files() {
        for length in [0,32] {
            let directory=Directory::new();let cancel=AtomicBool::new(false);
            let mut store=open_store(&directory.0).wait().unwrap();checkpoint(&mut store,&capture(1),&cancel).unwrap();
            let acknowledged=checkpoint(&mut store,&capture(2),&cancel).unwrap();
            let old=fs::read(directory.0.join("head.1")).unwrap();let current=fs::read(directory.0.join("head.0")).unwrap();
            assert!(fault_checkpoint(&mut store,&capture(3),&cancel,Fault::HeadWrite(length)).is_err());
            assert!(directory.0.join("head.1").is_file());assert_eq!(fs::read(directory.0.join("head.0")).unwrap(),current);
            if length==0 {assert_eq!(fs::read(directory.0.join("head.1")).unwrap(),old);}
            assert_eq!(store.generation(),Some(acknowledged));assert_eq!(marker(&mut store),2);
            checkpoint(&mut store,&capture(3),&cancel).unwrap();assert_eq!(marker(&mut store),3);
        }
    }

    #[test]
    fn every_write_interruption_restores_a_complete_checkpoint() {
        let old = capture(11);
        let new = capture(22);
        let operations = 3;
        for after in [false, true] {
            for operation in 1..=operations {
                let directory = Directory::new();
                let mut store = open_store(&directory.0).wait().unwrap();
                checkpoint(&mut store, &old, &AtomicBool::new(false)).unwrap();
                let failure = interrupted_checkpoint(&mut store, &new, &AtomicBool::new(false), Interrupted { operation, after });
                assert!(failure.is_err());
                drop(store);
                let mut restored = open_store(&directory.0).wait().unwrap();
                assert_eq!(marker(&mut restored), if after && operation == operations { 22 } else { 11 });
                restored.collect_garbage().wait().unwrap();
                assert_eq!(count(&directory.0.join("generations")), if after && operation == operations { 2 } else { 1 });
                assert_eq!(count(&directory.0.join("packs")), 1);
            }
        }
    }

    #[test]
    fn process_death_mid_write_keeps_the_original_and_cleans_temporary_files() {
        if let Some(directory) = std::env::var_os("CAPY_SESSION_CRASH_DIRECTORY") {
            let path = PathBuf::from(directory);
            let store = open_store(&path).wait().unwrap();
            let mut store=store;
            let stage=match std::env::var("CAPY_SESSION_CRASH_STAGE").unwrap().as_str() {"resources"=>"packs/","generations"=>"generations/",_=>"head."};
            control(&store).lock().unwrap().fault=Some(Fault::Exit(stage));
            checkpoint(&mut store,&capture(8),&AtomicBool::new(false)).unwrap();
            panic!("Crash worker returned");
        }
        for stage in ["resources", "generations", "head"] {
            let directory = Directory::new();
            let mut store = open_store(&directory.0).wait().unwrap();
            let original = capture(7);
            checkpoint(&mut store, &original, &AtomicBool::new(false)).unwrap();
            drop(store); drop(original);
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "package::session_store::tests::process_death_mid_write_keeps_the_original_and_cleans_temporary_files", "--test-threads=1"])
                .env("CAPY_SESSION_CRASH_DIRECTORY", &directory.0)
                .env("CAPY_SESSION_CRASH_STAGE", stage)
                .status().unwrap();
            assert_eq!(status.code(), Some(87));
            let mut store = open_store(&directory.0).wait().unwrap();
            assert_eq!(marker(&mut store), 7);
            store.collect_garbage().wait().unwrap();
            assert_eq!(count(&directory.0.join("packs")), 1);
            assert_eq!(count(&directory.0.join("generations")), 1);
            assert_eq!(count(&directory.0), if stage=="head" {6}else {5});
        }
    }

    #[test]
    fn publication_error_after_head_does_not_collect_the_new_checkpoint() {
        let directory = Directory::new();
        let mut store = open_store(&directory.0).wait().unwrap();
        let old = capture(1);
        let previous = checkpoint(&mut store, &old, &AtomicBool::new(false)).unwrap();
        let new = capture(2);
        assert!(interrupted_checkpoint(&mut store, &new, &AtomicBool::new(false), Interrupted { operation: 3, after: true }).is_err());
        assert_ne!(store.generation(), Some(previous)); assert_eq!(store.loaded_generation(),Some(previous));
        assert!(store.programs.contains_key(&store.generation().unwrap()));
        store.collect_garbage().wait().unwrap();
        assert_eq!(marker(&mut store), 2);
        let third = capture(3);
        checkpoint(&mut store, &third, &AtomicBool::new(false)).unwrap();
        assert_eq!(marker(&mut store), 3);
        assert_eq!(count(&directory.0.join("generations")), 2);
        assert_eq!(count(&directory.0.join("packs")), 1);
    }

    #[test]
    fn repeated_changes_keep_only_current_previous_and_live_readers() {
        let root = Directory::new(); let directory = Directory(root.0.join("drawing"));
        let mut store = SessionStore::open(&directory.0).wait().unwrap();
        let original = capture(1);
        checkpoint(&mut store, &original, &AtomicBool::new(false)).unwrap();
        let resource = tile_resource(&original);
        let live = resource_owner(&store, resource.payload.resource_id(), resource.bytes);
        for value in 2..20 {
            checkpoint(&mut store, &capture(value), &AtomicBool::new(false)).unwrap();
            assert!(count(&directory.0.join("generations")) <= 2);
            assert!(count(&directory.0.join("packs")) <= 3);
        }
        let pack=live.location.backing().unwrap();
        let RangeState::Ready(bytes)=pack.read_on_worker(0,live.length as usize).map(RangeState::Ready).unwrap() else {panic!("worker read must complete")};
        assert_eq!(bytes.len(),live.length as usize);
        store.retire().wait().unwrap();
        assert_eq!(count(&directory.0.join("packs")), 1);
        drop(store);
        assert!(OwnerLock::claim(&directory.0.join(".lock")).unwrap().is_none());
        assert!(SessionStore::open(&directory.0).wait().is_err());
        sweep_root(&root.0, &BTreeSet::new(), &AtomicBool::new(false));
        assert_eq!(count(&directory.0.join("packs")), 1);
        drop(bytes); drop(pack); drop(live); drop(original);
        sweep_root(&root.0, &BTreeSet::new(), &AtomicBool::new(false));
        assert_eq!(count(&directory.0.join("packs")), 0);
        assert_eq!(count(&directory.0.join("generations")), 0);
        assert!(directory.0.join(".lock").exists());
    }

    #[test]
    fn corrupt_current_offers_the_older_drawing_and_unsupported_current_stays_preserved() {
        for corruption in 0..4 {
            let directory = Directory::new();
            let mut store = SessionStore::open(&directory.0).wait().unwrap();
            checkpoint(&mut store, &capture(1), &AtomicBool::new(false)).unwrap();
            let second = capture(2);
            let generation = checkpoint(&mut store, &second, &AtomicBool::new(false)).unwrap();
            match corruption {
                0 => {
                    let owner = resource_owner(&store, tile_resource(&second).payload.resource_id(), tile_resource(&second).bytes);
                    let mut file = OpenOptions::new().write(true).open(&owner.path).unwrap();
                    use std::io::{Seek, SeekFrom};
                    file.seek(SeekFrom::Start(owner.range().offset)).unwrap(); file.write_all(b"broken").unwrap();
                }
                1 => fs::write(store.generation_path(generation), b"broken").unwrap(),
                3 => {
                    let path = store.generation_path(generation);
                    let metadata = fs::read(&path).unwrap();
                    fs::write(path,&metadata[..metadata.len()/2]).unwrap();
                }
                _ => {
                    let mut metadata: serde_json::Value = serde_json::from_slice(&fs::read(store.generation_path(generation)).unwrap()).unwrap();
                    let resource = metadata["session"]["resources"].as_array_mut().unwrap().iter_mut().find(|record| record["id"] == json!(tile_resource(&second).payload.resource_id())).unwrap();
                    resource["encoding"] = "unsupported".into();
                    let metadata = serde_json::to_vec(&metadata).unwrap();
                    fs::write(store.generation_path(generation), &metadata).unwrap();
                    let mut head = store.head.clone().unwrap();head.current=Generation::new(generation,&metadata);
                    write_head(&store.path,&serde_json::to_vec(&head).unwrap()).unwrap();
                }
            }
            let metadata = fs::read(store.generation_path(generation)).unwrap();
            let head = read_head(&store.path).unwrap();
            drop(store);
            let mut store = SessionStore::open(&directory.0).wait().unwrap();
            if corruption==2 {
                assert_eq!(store.load(ProjectLimits::default(),&AtomicBool::new(false)).wait().err().unwrap(),"Unsupported session artwork".into());
            } else {
                let (offer, copy) = offered(&mut store);
                assert_eq!((offer, copy.metadata.value["marker"].as_u64()), (OLDER, Some(1)));
            }
            assert_eq!(store.loaded_generation(),None);assert_eq!(store.generation(),Some(generation));
            assert_eq!(fs::read(store.generation_path(generation)).unwrap(),metadata);
            assert_eq!(read_head(&store.path).unwrap(),head);
        }
    }

    #[test]
    fn future_session_schema_is_terminal_before_reading_its_resource_inventory() {
        let directory=Directory::new();let cancel=AtomicBool::new(false);
        let mut store=SessionStore::open(&directory.0).wait().unwrap();checkpoint(&mut store, &capture(1),&cancel).unwrap();
        let generation=checkpoint(&mut store, &capture(2),&cancel).unwrap();
        let metadata=serde_json::to_vec(&json!({"format":"capy.session","version":2,"future_field":[]})).unwrap();
        fs::write(store.generation_path(generation),&metadata).unwrap();
        let mut head=store.head.clone().unwrap();head.current=Generation::new(generation,&metadata);
        let head=serde_json::to_vec(&head).unwrap();write_head(&store.path,&head).unwrap();drop(store);
        let mut store=SessionStore::open(&directory.0).wait().unwrap();
        assert_eq!(store.load(ProjectLimits::default(),&cancel).wait().err().unwrap(),"Unsupported session format".into());
        assert_eq!(store.loaded_generation(),None);assert_eq!(store.generation(),Some(generation));
        assert_eq!(fs::read(store.generation_path(generation)).unwrap(),metadata);
        assert_eq!(read_head(&store.path).unwrap(),head);
    }
    #[test]
    fn verified_reuse_does_not_reread_and_corruption_fails_on_first_read() {
        let directory = Directory::new();
        let capture = capture(9);
        let mut store = SessionStore::open(&directory.0).wait().unwrap();
        checkpoint(&mut store, &capture, &AtomicBool::new(false)).unwrap();
        let path = resource_owner(&store, tile_resource(&capture).payload.resource_id(), tile_resource(&capture).bytes).path.clone();
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        checkpoint(&mut store, &capture, &AtomicBool::new(false)).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
        drop(store);
        let mut store = SessionStore::open(&directory.0).wait().unwrap();
        let mut bytes = fs::read(&path).unwrap(); bytes[0] ^= 1; fs::write(&path, &bytes).unwrap();
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        checkpoint(&mut store, &capture, &AtomicBool::new(false)).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        let head = read_head(&directory.0).unwrap();
        assert_eq!(store.load(ProjectLimits::default(), &AtomicBool::new(false)).wait().err().unwrap().cause, RESOURCE_CHECKSUM_FAILED);
        assert_eq!(read_head(&directory.0).unwrap(), head);
    }

    #[test]
    fn ownership_and_cancelled_retirement_preserve_the_only_copy() {
        let directory = Directory::new();
        let mut store = SessionStore::open(&directory.0).wait().unwrap();
        assert!(SessionStore::open(&directory.0).wait().is_err());
        let saved = capture(5);
        checkpoint(&mut store, &saved, &AtomicBool::new(false)).unwrap();
        assert!(checkpoint(&mut store, &capture(6), &AtomicBool::new(true)).is_err());
        assert_eq!(marker(&mut store), 5);
        let file = directory.0.join("generations/.capy-save-interrupted");
        fs::write(&file, b"partial").unwrap();
        store.collect_garbage().wait().unwrap();
        assert!(!file.exists());
        drop(store);
        let store = SessionStore::open(&directory.0).wait().unwrap();
        assert_eq!(count(&directory.0.join("packs")), 1);
        drop(store);
    }

    #[test]
    fn duplicated_file_handle_does_not_extend_session_owner_lifetime() {
        let directory=Directory::new();create_directory(&directory.0).unwrap();let path=directory.0.join(".lock");
        let owner=OwnerLock::claim(&path).unwrap().unwrap();let inherited=owner._file.try_clone().unwrap();
        assert!(OwnerLock::claim(&path).unwrap().is_none());assert!(OwnerLock::claim(&path).unwrap().is_none());drop(owner);
        let replacement=OwnerLock::claim(&path).unwrap().expect("A duplicated file handle must not keep a retired session owner locked");
        drop(replacement);drop(inherited);
    }

    #[test]
    fn malformed_resource_ranges_are_rejected_before_opening_files() {
        let prepared = capture(1);
        let base: serde_json::Value = serde_json::from_slice(SavedSession::new(&prepared.editor,prepared.metadata.clone(),&AtomicBool::new(false)).unwrap().metadata()).unwrap();
        for corruption in 0..5 {
            let mut value = base.clone();
            match corruption {
                0 => {let mut next=value["resources"][0].clone();next["id"]=PortableId::random().to_string().into();next["location"]["offset"]="1".into();value["resources"].as_array_mut().unwrap().push(next);},
                1 => {
                    value["resources"][0]["bytes"] = u64::MAX.to_string().into();
                    let mut next=value["resources"][0].clone();
                    next["id"]=PortableId::random().to_string().into();
                    next["location"]["offset"]=u64::MAX.to_string().into();
                    next["bytes"]="1".into();
                    value["resources"].as_array_mut().unwrap().push(next);
                },
                2 => value["resources"][0]["id"] = "../elsewhere".into(),
                3 => { let record = value["resources"][0].clone(); value["resources"].as_array_mut().unwrap().push(record); },
                _ => value["resources"][0]["crc32"] = "FFFFFFFF".into(),
            }
            let error=resource_index(&value, ProjectLimits::default()).err().expect("Malformed recovery range").message();
            if corruption==1 {assert_eq!(error,"Recovery resource range overflow");}
        }
    }

    #[test]
    fn orphan_sweep_preserves_membership_writers_and_reader_pins() {
        let root = Directory::new();
        let cancel = AtomicBool::new(false);
        let mut kept = SessionStore::open(&root.0.join("kept")).wait().unwrap();
        checkpoint(&mut kept, &capture(1), &cancel).unwrap();
        let mut live = SessionStore::open(&root.0.join("writer")).wait().unwrap();
        checkpoint(&mut live, &capture(2), &cancel).unwrap();
        let mut orphan = SessionStore::open(&root.0.join("orphan")).wait().unwrap();
        let prepared = capture(3);
        checkpoint(&mut orphan, &prepared, &cancel).unwrap();
        let tile = tile_resource(&prepared);
        let reader = resource_owner(&orphan, tile.payload.resource_id(), tile.bytes);
        orphan.retire().wait().unwrap();
        let mut unpublished = SessionStore::open(&root.0.join("unpublished")).wait().unwrap();
        checkpoint(&mut unpublished, &capture(4), &cancel).unwrap();
        drop(unpublished);
        let unrecognized = root.0.join("unrecognized");
        fs::create_dir(&unrecognized).unwrap(); fs::write(unrecognized.join("keep"), b"user bytes").unwrap();
        fs::write(orphan.path.join("head.json"), b"invalid").unwrap();
        drop(orphan); drop(kept);
        let reachable = ["kept".into()].into();
        assert_eq!(sweep_root(&root.0, &reachable, &AtomicBool::new(true)), 0);
        sweep_root(&root.0, &reachable, &cancel);
        assert!(head_path(&root.0.join("kept")).is_file());
        assert!(head_path(&root.0.join("writer")).is_file());
        assert!(!root.0.join("orphan/head.json").exists());
        assert_eq!(count(&root.0.join("orphan/packs")), 1);
        assert!(reader.path.is_file());
        assert_eq!(fs::read(unrecognized.join("keep")).unwrap(), b"user bytes");
        assert!(head_path(&root.0.join("unpublished")).is_file());
        drop(reader); drop(live); drop(prepared);
        sweep_root(&root.0, &reachable, &cancel);
        assert_eq!(count(&root.0.join("orphan/packs")), 0);
        assert!(head_path(&root.0.join("writer")).is_file());
        assert!(root.0.join("orphan/.lock").is_file());
    }

    #[test]
    fn durable_retirement_prevents_reopening_before_head_is_removed() {
        let root = Directory::new();
        let path = root.0.join("closed");
        let mut store = SessionStore::open(&path).wait().unwrap();
        checkpoint(&mut store, &capture(1), &AtomicBool::new(false)).unwrap();
        atomic_replace(&path.join(".retired"), b"").unwrap();
        assert!(head_path(&path).is_file());
        assert!(checkpoint(&mut store, &capture(2), &AtomicBool::new(false)).is_err());
        assert_eq!(count(&path.join("generations")), 1);
        drop(store);
        assert!(SessionStore::open(&path).wait().is_err());
        sweep_root(&root.0, &BTreeSet::new(), &AtomicBool::new(false));
        assert!(!path.join("head.json").exists());
        assert_eq!(count(&path.join("resources")), 0);
        assert_eq!(count(&path.join("generations")), 0);
        assert!(SessionStore::open(&path).wait().is_err());
        assert!(path.join(".retired").exists());
        assert_eq!(count(&path.join("generations")), 0);
    }

    #[test]
    fn close_intent_is_harmless_while_indexed_and_retires_after_membership_removal() {
        let root = Directory::new(); let path = root.0.join("closing");
        let cancel = AtomicBool::new(false);
        let mut store = SessionStore::open(&path).wait().unwrap();
        checkpoint(&mut store, &capture(1), &cancel).unwrap();
        store.mark_unneeded().wait().unwrap();
        drop(store);
        sweep_root(&root.0, &["closing".into()].into(), &cancel);
        let mut store = SessionStore::open(&path).wait().unwrap();
        assert_eq!(marker(&mut store), 1);
        checkpoint(&mut store, &capture(2), &cancel).unwrap();
        assert_eq!(marker(&mut store), 2);
        assert!(!path.join(".retired").exists());
        drop(store);
        assert_eq!(sweep_root(&root.0, &BTreeSet::new(), &cancel), 0);
        let mut store = SessionStore::open(&path).wait().unwrap();
        assert_eq!(marker(&mut store), 2);
        store.mark_unneeded().wait().unwrap();
        drop(store);
        sweep_root(&root.0, &BTreeSet::new(), &cancel);
        assert_eq!(count(&path.join("resources")), 0);
        assert_eq!(count(&path.join("generations")), 0);
        assert!(SessionStore::open(&path).wait().is_err());
    }

    #[test]
    fn a_failed_read_while_a_drawing_is_closed_is_never_taken_for_a_missing_copy() {
        let root = Directory::new(); let path = root.0.join("closing");
        drop(SessionStore::open(&path).wait().unwrap());
        let retirement = |fault| {
            let control = Arc::new(Mutex::new(Control { fault, ..Default::default() }));
            let transport = Arc::new(Transport { inner: Arc::new(NativeTransport::new(path.clone())), control: control.clone(), lease: Arc::new(()) });
            let store = SessionStore::retirement_transport(path.clone(), transport, Arc::new(())).wait().map(|store| store.is_some());
            let lists = control.lock().unwrap().io.lists;
            (store, lists)
        };
        let (store, lists) = retirement(None);
        assert_eq!(store, Ok(true));
        for at in 1..=lists { assert!(retirement(Some(Fault::List(at))).0.is_err(), "list {at} of {lists}"); }
        fs::write(path.join("packs"), b"").unwrap();
        assert_eq!(retirement(None).0, Ok(false), "a folder that is no drawing store has no copy");
    }

    #[test]
    fn torn_or_foreign_retirement_markers_still_retire_an_unreferenced_store() {
        let root = Directory::new(); let cancel = AtomicBool::new(false);
        for (marker, bytes) in [(".retired", &b"malformed"[..]), (".retiring", &b""[..])] {
            let path = root.0.join(marker.trim_start_matches('.'));
            let mut store = SessionStore::open(&path).wait().unwrap();
            checkpoint(&mut store, &capture(2), &cancel).unwrap();
            drop(store);
            atomic_replace(&path.join(marker), bytes).unwrap();
            assert_eq!(sweep_root(&root.0, &BTreeSet::new(), &cancel), 1);
            assert!(!head_path(&path).exists() && !path.join("generations").exists());
            assert!(SessionStore::open(&path).wait().is_err());
            assert_eq!(sweep_root(&root.0, &BTreeSet::new(), &cancel), 0);
            fs::remove_dir_all(path).unwrap();
        }
    }

    #[test]
    fn valid_same_length_metadata_corruption_offers_the_older_drawing_and_collects_nothing() {
        let directory = Directory::new(); let cancel = AtomicBool::new(false);
        let mut store = SessionStore::open(&directory.0).wait().unwrap();
        checkpoint(&mut store, &capture(1), &cancel).unwrap();
        let prepared = capture(2);
        let current = checkpoint(&mut store, &prepared, &cancel).unwrap();
        let original = fs::read(store.generation_path(current)).unwrap();
        let mut metadata: serde_json::Value = serde_json::from_slice(&original).unwrap();
        metadata["session"]["metadata"]["marker"] = 3.into();
        let damaged = serde_json::to_vec(&metadata).unwrap();
        assert_eq!(damaged.len(), original.len());
        assert_ne!(damaged, original);
        fs::write(store.generation_path(current), damaged).unwrap();
        assert!(store.collect_garbage().wait().is_err());
        assert_eq!(count(&directory.0.join("generations")), 2);
        drop(store);
        let mut store = SessionStore::open(&directory.0).wait().unwrap();
        let (offer, copy) = offered(&mut store);
        assert_eq!((offer, copy.metadata.value["marker"].as_u64()), (OLDER, Some(1)));
        assert_eq!(count(&directory.0.join("generations")), 2);
        let mut head: serde_json::Value = serde_json::from_slice(&read_head(&directory.0).unwrap()).unwrap();
        head["current"]["sha256"] = "invalid".into();
        write_head(&directory.0,&serde_json::to_vec(&head).unwrap()).unwrap();
        assert!(store.load(ProjectLimits::default(), &cancel).wait().is_err());
        assert!(store.collect_garbage().wait().is_err());
        drop(store);
        assert!(SessionStore::open(&directory.0).wait().is_err());
        assert_eq!(count(&directory.0.join("generations")), 2);
    }



    #[cfg(unix)]
    #[test]
    fn nested_directory_symlinks_never_write_or_remove_the_target() {
        use std::os::unix::fs::symlink;
        let root = Directory::new(); let outside = Directory::new(); create_directory(&outside.0).unwrap();
        let cancel = AtomicBool::new(false);
        for name in ["resources", "generations"] {
            let path = root.0.join(name); let mut store = SessionStore::open(&path).wait().unwrap();
            checkpoint(&mut store, &capture(1), &cancel).unwrap();
            store.mark_unneeded().wait().unwrap();
            let target = outside.0.join(format!("{}.{}", PortableId::random(), if name == "resources" { "bin" } else { "json" }));
            fs::write(&target, b"outside user bytes").unwrap();
            let retained = path.join(format!("original-{name}"));
            fs::rename(path.join(name), &retained).unwrap();
            symlink(&outside.0, path.join(name)).unwrap();
            assert!(checkpoint(&mut store, &capture(2), &cancel).is_err());
            assert!(store.load(ProjectLimits::default(), &cancel).wait().is_err());
            assert!(store.collect_garbage().wait().is_err());
            assert!(store.retire().wait().is_err());
            assert!(NativeTransport::new(path.clone()).list(name).wait().is_err());
            drop(store);
            assert!(SessionStore::open(&path).wait().is_err());
            assert_eq!(sweep_root(&root.0, &BTreeSet::new(), &cancel), 0);
            assert_eq!(fs::read(&target).unwrap(), b"outside user bytes");
            assert!(head_path(&path).is_file());
            fs::remove_file(path.join(name)).unwrap();
            fs::rename(retained, path.join(name)).unwrap();
            let mut store = SessionStore::open(&path).wait().unwrap();
            assert_eq!(marker(&mut store), 1);
            store.retire().wait().unwrap();
            drop(store);
            assert_eq!(fs::read(&target).unwrap(), b"outside user bytes");
            fs::remove_dir_all(path).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn unknown_head_read_error_is_never_treated_as_an_absent_checkpoint() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = Directory::new(); let path = root.0.join("drawing");
        let mut store = SessionStore::open(&path).wait().unwrap();
        let prepared = capture(7);
        let generation = checkpoint(&mut store, &prepared, &AtomicBool::new(false)).unwrap();
        let permissions = fs::metadata(&path).unwrap().permissions();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o0)).unwrap();
        let failed = store.collect_garbage().wait();
        fs::set_permissions(&path, permissions).unwrap();
        assert!(failed.is_err());
        assert_eq!(store.generation(), Some(generation));
        drop(store);
        let current_head=head_path(&path);
        fs::rename(&current_head,path.join("saved-head")).unwrap();
        symlink(current_head.file_name().unwrap(),&current_head).unwrap();
        assert!(SessionStore::open(&path).wait().is_err());
        assert_eq!(count(&path.join("packs")),1);assert_eq!(count(&path.join("generations")),1);
        fs::remove_file(&current_head).unwrap();fs::rename(path.join("saved-head"),&current_head).unwrap();
        let mut store = SessionStore::open(&path).wait().unwrap();
        assert_eq!(marker(&mut store), 7);
    }

    #[test]
    fn late_package_decode_failure_refuses_reuse_and_checkpoint_without_rotating_the_head() {
        let directory=Directory::new();let mut store=SessionStore::open(&directory.0).wait().unwrap();let cancel=AtomicBool::new(false);
        let mut document=Document::new(PortableId::random(),256,256,DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
        let descriptor=RasterPlane::Color.descriptor(Default::default());let encoded:Arc<[u8]>=Arc::from([1,2,3]);
        let backing=ImmutableBacking::new(Arc::new(encoded.clone())).unwrap();let lease=super::super::lease::PackageLease::new(backing);
        let range=lease.range(0,encoded.len() as u64,crc32fast::hash(&encoded),descriptor,false).unwrap();
        let blob=Arc::new(TileBlob::from_package_range(PortableId::random(),descriptor,range).unwrap());
        *document.target_raster_mut(document.working.target.unwrap()).unwrap()=RasterRevision::backed(RasterData {tiles:[(TileKey {plane:RasterPlane::Color,coordinate:[0,0]},RasterTile::backed_shared(blob.clone()))].into(),..Default::default()});
        let editor=Editor::new(document);let capture=editor.capture_session(editor.capture(1,Default::default()).unwrap()).unwrap();
        let first=store.checkpoint(&capture,serde_json::Value::Null.into(),&cancel).wait().unwrap();let sequence=store.sequence;
        let input=StoreInput::entry(&super::super::resources::ResourceEntry {kind:"capy.raster-tile/1",data:super::super::resources::encode_descriptor(descriptor).unwrap(),raw_encoding:"capy.lz4-tile/1",payload:Payload::Tile(blob.clone())},&cancel).unwrap();
        assert!(blob.decode_on_worker().is_err());
        assert!(store.store_inputs(vec![input],&cancel).wait().is_err());
        assert!(store.checkpoint(&capture,serde_json::json!({"camera":"later"}).into(),&cancel).wait().is_err());
        assert_eq!(store.generation(),Some(first));assert_eq!(store.sequence,sequence);
        assert!(super::super::codec::PreparedPackage::prepare(capture.artwork(),None,&cancel).is_err());
        assert!(blob.read_compressed().wait().is_err());
    }

    #[test]
    fn unreadable_or_different_stored_resource_rewrites_for_live_and_gone_owners_while_cancel_fails() {
        use std::{future::Future,task::{Context,Poll,Waker}};
        let cancel=AtomicBool::new(false);
        let descriptor=RasterPlane::Color.descriptor(Default::default());
        let tile_bytes=TileBlob::encode(descriptor,&vec![67;256*256*4]).unwrap().memory_compressed().unwrap().unwrap();
        let make_capture=|id:PortableId,bytes:&Arc<[u8]>| {
            let mut document=Document::new(PortableId::random(),256,256,DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
            let blob=Arc::new(TileBlob::from_verified_resource(id,descriptor,bytes.to_vec().into()).unwrap());
            *document.target_raster_mut(document.working.target.unwrap()).unwrap()=RasterRevision::backed(RasterData {
                tiles:[(TileKey {plane:RasterPlane::Color,coordinate:[0,0]},RasterTile::backed_shared(blob.clone()))].into(),
                ..Default::default()
            });
            let editor=Editor::new(document);
            let capture=editor.capture_session(editor.capture(1,Default::default()).unwrap()).unwrap();
            (editor,capture,blob)
        };

        for live_old_owner in [true,false] {
            let directory=Directory::new();
            let mut store=open_store(&directory.0).wait().unwrap();
            let id=PortableId::random();
            let (old_editor,first_capture,old_blob)=make_capture(id,&tile_bytes);
            store.checkpoint(&first_capture,json!({"step":1}).into(),&cancel).wait().unwrap();
            let old_location=store.index[&id].location.clone();
            let old_pack=old_location.range().pack.id;
            old_location.read_source().evict();
            let _keep=if live_old_owner {Some((old_editor,first_capture,old_blob))}else {drop((old_editor,first_capture,old_blob));None};

            let state=control(&store);
            state.lock().unwrap().fault=Some(Fault::ReadPack(format!("packs/{old_pack}.bin")));
            let (_new_editor,second_capture,_new_blob)=make_capture(id,&tile_bytes);
            store.checkpoint(&second_capture,json!({"step":2}).into(),&cancel).wait().unwrap();
            let new_location=store.index[&id].location.clone();
            assert!(!Arc::ptr_eq(&old_location,&new_location));
            assert_ne!(new_location.range().pack.id,old_pack);
            let loaded=store.load(ProjectLimits::default(),&cancel).wait().unwrap().unwrap();
            let restored=loaded.editor.retained_tiles().blobs().unwrap().pop().unwrap();
            assert_eq!(restored.resource_id(),id);
            assert_eq!(&*restored.read_compressed().wait().unwrap(),&*tile_bytes);
            if let Some((_,_,ref old_blob))=_keep {
                let old_input=StoreInput::entry(&super::super::resources::ResourceEntry {
                    kind:"capy.raster-tile/1",data:super::super::resources::encode_descriptor(descriptor).unwrap(),
                    raw_encoding:"capy.lz4-tile/1",payload:Payload::Tile(old_blob.clone()),
                },&cancel).unwrap();
                store.store_inputs(vec![old_input],&cancel).wait().unwrap().commit().unwrap();
                assert!(Arc::ptr_eq(&store.index[&id].location,&new_location));
            }
            state.lock().unwrap().fault=None;
        }

        let directory=Directory::new();
        let mut store=open_store(&directory.0).wait().unwrap();
        let shared_id=PortableId::random();
        let a_bytes:Arc<[u8]>=Arc::from([78,56,72,77,180,220,248,124]);
        let b_bytes:Arc<[u8]>=Arc::from([65,11,137,195,3,223,87,218]);
        assert_eq!(crc32fast::hash(&a_bytes),crc32fast::hash(&b_bytes));
        let make_input=|bytes:&Arc<[u8]>| {
            let resource=crate::authored::Resource::<[u8]>::with_id(shared_id,Arc::from(bytes.as_ref()));
            let input=StoreInput::entry(&super::super::resources::ResourceEntry {
                kind:"capy.test/1",data:json!({}),raw_encoding:"capy.test/1",payload:Payload::Encoded(resource.clone()),
            },&cancel).unwrap();
            (resource,input)
        };
        for live_old_owner in [true,false] {
            let (res_a,input_a)=make_input(&a_bytes);
            store.store_inputs(vec![input_a],&cancel).wait().unwrap().commit().unwrap();
            let location=store.index[&shared_id].location.clone();
            location.read_source().evict();
            let _keep=if live_old_owner {Some(res_a)}else {drop(res_a);None};
            let (_res_b,input_b)=make_input(&b_bytes);
            store.store_inputs(vec![input_b],&cancel).wait().unwrap().commit().unwrap();
            assert_eq!(&*store.index[&shared_id].location.read_all().wait().unwrap(),&*b_bytes);
            assert_eq!(&*location.read_all().wait().unwrap(),&*a_bytes);
            let ((_a,a),(_b,b))=(make_input(&a_bytes),make_input(&b_bytes));
            let error=store.store_inputs(vec![b,a],&cancel).wait().err().expect("one checkpoint holds one content per ID");
            assert!(error.contains("Conflicting immutable recovery resource bytes"),"{error}");
            store.index.clear();store.by_owner.clear();
        }

        let directory=Directory::new();
        let mut store=open_store(&directory.0).wait().unwrap();
        let budget=crate::MemoryBudget::with_facts(crate::MemoryFacts {total_bytes:Some(1<<30),available_bytes:Some(1<<30),override_bytes:Some(1<<30),..Default::default()});
        let cache=ReadCache::new(budget);cache.set_scheduler(Arc::new(|_|{}));
        store.reads=cache.clone();
        let id=PortableId::random();
        let (_e1,c1,_b1)=make_capture(id,&tile_bytes);
        let first_gen=store.checkpoint(&c1,json!({"step":1}).into(),&cancel).wait().unwrap();
        let old_location=store.index[&id].location.clone();
        old_location.read_source().evict();
        let state=control(&store);
        state.lock().unwrap().hold_reads=true;
        let (_e2,c2,_b2)=make_capture(id,&tile_bytes);
        let cancelled=AtomicBool::new(false);
        let result={
            let mut fut=std::pin::pin!(store.checkpoint(&c2,json!({"step":2}).into(),&cancelled));
            let mut cx=Context::from_waker(Waker::noop());
            assert!(fut.as_mut().poll(&mut cx).is_pending());
            cache.drive();
            let (_,_,_,_,completion)=state.lock().unwrap().reads.pop_front().expect("verification read is in flight");
            cancelled.store(true,Ordering::Relaxed);
            completion.complete(Err("Injected pack read failure".into()));
            cache.drive();
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(result)=>result,
                Poll::Pending=>panic!("cancelled verification read should finish"),
            }
        };
        state.lock().unwrap().hold_reads=false;
        let error=result.expect_err("cancelled verification must fail as cancelled");
        assert!(error.contains("cancelled"),"{error}");
        assert_eq!(store.generation(),Some(first_gen));
        assert!(Arc::ptr_eq(&store.index[&id].location,&old_location));
    }

    fn contour_selection(points:usize,offset:f32)->crate::Selection {
        let step=std::f32::consts::TAU/points as f32;
        let ring=(0..points).map(|i|{let a=i as f32*step;crate::Point {x:128.+offset+100.*a.cos(),y:128.+100.*a.sin()}}).collect();
        crate::Selection::polygon(ring).unwrap()
    }
    pub(super) fn tile_revision(marker:u32)->RasterRevision {
        let descriptor=RasterPlane::Color.descriptor(Default::default());
        let mut pixels=vec![(marker & 0xff) as u8;256*256*4];
        pixels[..4].copy_from_slice(&marker.to_le_bytes());
        let tile=RasterTile::backed(TileBlob::encode(descriptor,&pixels).unwrap());
        RasterRevision::backed(RasterData {tiles:[(TileKey {plane:RasterPlane::Color,coordinate:[0,0]},tile)].into(),..Default::default()})
    }
    pub(super) fn tile_tag(editor:&Editor)->[u8;4] {
        let target=editor.document().working.target.unwrap();
        let bytes=editor.document().scene().raster(target).unwrap().wait_data().unwrap().tiles[&TileKey {plane:RasterPlane::Color,coordinate:[0,0]}].wait_backing().unwrap().decode_on_worker().unwrap();
        bytes[..4].try_into().unwrap()
    }

    #[test]
    fn large_contour_selection_history_reopens_with_exact_pictures_and_selections() {
        let mut document=Document::new(PortableId::random(),256,256,DocumentNames {paint:"ink".into(),paper:"paper".into()});
        let target=document.working.target.unwrap();
        *document.target_raster_mut(target).unwrap()=tile_revision(0);
        document.working.selection=Some(contour_selection(8192,0.));
        let mut original=Editor::new(document);
        for step in 1..=256u32 {
            original.perform(crate::Edit::SetRaster {target,revision:tile_revision(step)}).unwrap();
        }
        for _ in 0..4 {assert!(original.undo().unwrap());}
        let capture=original.capture_session(original.capture(1,Default::default()).unwrap()).unwrap();
        let directory=Directory::new();let cancel=AtomicBool::new(false);
        let mut store=SessionStore::open(&directory.0).wait().unwrap();
        let generation=store.checkpoint(&capture,json!({}).into(),&cancel).wait().unwrap();
        let packed:serde_json::Value=serde_json::from_slice(&fs::read(store.generation_path(generation)).unwrap()).unwrap();
        assert_eq!(packed["session"]["selections"].as_array().map(Vec::len),Some(1));
        drop(store);
        let mut restored=SessionStore::open(&directory.0).wait().unwrap().load(ProjectLimits::default(),&cancel).wait().unwrap().unwrap().editor;
        let shared=match &restored.document().working.selection.as_ref().unwrap().shape {
            crate::SelectionShape::Contours(contours)=>contours.clone(),
            _=>panic!("expected contour selection"),
        };
        let check=|restored:&Editor,original:&Editor| {
            assert_eq!(tile_tag(restored),tile_tag(original));
            assert_eq!(restored.document().working.selection,original.document().working.selection);
            let crate::SelectionShape::Contours(contours)=&restored.document().working.selection.as_ref().unwrap().shape else {panic!("expected contour selection")};
            assert!(contours.same_owner(&shared));
        };
        check(&restored,&original);
        while original.undo().unwrap() {assert!(restored.undo().unwrap());check(&restored,&original);}
        assert!(!restored.undo().unwrap());
        while original.redo().unwrap() {assert!(restored.redo().unwrap());check(&restored,&original);}
        assert!(!restored.redo().unwrap());
    }

    #[test]
    fn inline_selection_copies_open_unchanged() {
        let cancel=AtomicBool::new(false);
        let fixture=Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compat/1.0.15/session");
        let released_dir=Directory::new();copy_fixture(&fixture,&released_dir.0);
        let mut store=SessionStore::open(&released_dir.0).wait().unwrap();
        let mut released=store.load(ProjectLimits::default(),&cancel).wait().unwrap().unwrap().editor;
        let expected_selection=released.document().working.selection.clone().unwrap();
        assert!(matches!(expected_selection.shape,crate::SelectionShape::Pixels(_)));
        let mut steps=0;
        while released.undo().unwrap() {assert_eq!(released.document().working.selection.as_ref(),Some(&expected_selection));steps+=1;}
        assert_eq!(steps,2);
        let mut redos=0;
        while released.redo().unwrap() {assert_eq!(released.document().working.selection.as_ref(),Some(&expected_selection));redos+=1;}
        assert_eq!(redos,3);

        let mut document=Document::new(PortableId::random(),256,256,DocumentNames {paint:"ink".into(),paper:"paper".into()});
        let target=document.working.target.unwrap();
        *document.target_raster_mut(target).unwrap()=tile_revision(1);
        let selection=contour_selection(32,0.);
        document.working.selection=Some(selection.clone());
        let mut original=Editor::new(document);
        original.perform(crate::Edit::SetRaster {target,revision:tile_revision(2)}).unwrap();
        original.perform(crate::Edit::SetRaster {target,revision:tile_revision(3)}).unwrap();
        original.undo().unwrap();
        let capture=original.capture_session(original.capture(1,Default::default()).unwrap()).unwrap();
        let saved=SavedSession::new(&capture,json!({}),&cancel).unwrap();
        let mut value:serde_json::Value=serde_json::from_slice(saved.metadata()).unwrap();
        let inline=super::super::selection_records::encode_selection(&selection,&mut super::super::resources::ResourceInventory::default()).unwrap();
        value.as_object_mut().unwrap().remove("selections");
        value["current"]["working"]["selection"]=inline.clone();
        for list in ["undo","redo"] {
            for state in value[list].as_array_mut().unwrap() {state["working"]["selection"]=inline.clone();}
        }
        let mut restored=saved.load_metadata(value).unwrap().editor;
        assert_eq!(tile_tag(&restored),tile_tag(&original));
        assert_eq!(restored.document().working.selection,original.document().working.selection);
        assert!(restored.undo().unwrap() && original.undo().unwrap());
        assert_eq!(tile_tag(&restored),tile_tag(&original));
        assert_eq!(restored.document().working.selection,original.document().working.selection);
        for _ in 0..2 {
            assert!(restored.redo().unwrap() && original.redo().unwrap());
            assert_eq!(tile_tag(&restored),tile_tag(&original));
            assert_eq!(restored.document().working.selection,original.document().working.selection);
        }
    }

    #[test]
    fn distinct_selections_past_node_limit_keep_redo_and_newest_undo() {
        let node_bound=GENERATION_ENVELOPE_NODES+8_000;
        let mut document=Document::new(PortableId::random(),256,256,DocumentNames {paint:"ink".into(),paper:"paper".into()});
        document.working.selection=Some(contour_selection(256,0.));
        let mut original=Editor::new(document);
        for step in 1..=20u32 {
            let mut working=original.document().working.clone();
            working.selection=Some(contour_selection(256,step as f32*0.25));
            original.perform(crate::Edit::Working(working)).unwrap();
        }
        for _ in 0..3 {assert!(original.undo().unwrap());}
        let capture=original.capture_session(original.capture(1,Default::default()).unwrap()).unwrap();
        let directory=Directory::new();let cancel=AtomicBool::new(false);
        let mut store=SessionStore::open(&directory.0).wait().unwrap();
        let generation=store.checkpoint_within(&capture,json!({}).into(),(ProjectLimits::default().metadata_bytes,node_bound),None,(false,false),&cancel).wait().unwrap();
        assert!(crate::json_bytes_metrics(&fs::read(store.generation_path(generation)).unwrap()).nodes<=node_bound);
        drop(store);
        let mut restored=SessionStore::open(&directory.0).wait().unwrap().load(ProjectLimits::default(),&cancel).wait().unwrap().unwrap().editor;
        assert_eq!(restored.document().working.selection,original.document().working.selection);
        let mut kept=0;
        while restored.can_undo() {
            assert!(restored.undo().unwrap() && original.undo().unwrap());
            assert_eq!(restored.document().working.selection,original.document().working.selection);
            kept+=1;
        }
        assert!(kept>0 && original.can_undo());
        for _ in 0..kept+3 {
            assert!(restored.redo().unwrap() && original.redo().unwrap());
            assert_eq!(restored.document().working.selection,original.document().working.selection);
        }
        assert!(!restored.can_redo() && !original.can_redo());
    }

    #[test]
    fn metadata_over_node_limit_is_not_published_and_keeps_previous_copy() {
        let directory=Directory::new();let cancel=AtomicBool::new(false);
        let mut store=SessionStore::open(&directory.0).wait().unwrap();
        let first=capture(11);
        let head_id=checkpoint(&mut store,&first,&cancel).unwrap();
        let head_before=read_head(&directory.0).unwrap();
        let oversized=SessionMetadata::from(serde_json::Value::Array(vec![json!(0);super::super::json::MAX_JSON_NODES]));
        let error=store.checkpoint(&capture(29).editor,oversized,&cancel).wait().unwrap_err();
        assert!(error.contains("node limit"),"{error}");
        assert_eq!(store.generation(),Some(head_id));
        assert_eq!(count(&directory.0.join("generations")),1);
        assert_eq!(read_head(&directory.0).unwrap(),head_before);
        drop(store);
        let mut reopened=SessionStore::open(&directory.0).wait().unwrap();
        assert_eq!(marker(&mut reopened),11);
    }

    #[test]
    fn interrupted_upgrade_first_slot_falls_back_to_head_json_and_recovers() {
        let cancel=AtomicBool::new(false);
        let compat_1015=Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compat/1.0.15/session");
        let compat_110=Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compat/1.1.0/session");
        let baseline=Directory::new();copy_fixture(&compat_1015,&baseline.0);
        let expected=session_history(&baseline.0);
        let legacy_head:Head=serde_json::from_slice(&fs::read(compat_1015.join("head.json")).unwrap()).unwrap();

        let broken_cases:[(&str,Vec<u8>);3]=[
            ("empty",Vec::new()),
            ("truncated",vec![b'C';100]),
            ("garbled",vec![0x5a;head::SLOT_BYTES]),
        ];
        for (label,bytes) in &broken_cases {
            let dir=Directory::new();copy_fixture(&compat_1015,&dir.0);
            fs::write(dir.0.join("head.1"),bytes).unwrap();
            let mut store=SessionStore::open(&dir.0).wait().unwrap_or_else(|e|panic!("{label}: open failed: {e}"));
            let mut opened=store.load(ProjectLimits::default(),&cancel).wait().unwrap().unwrap();
            assert_eq!(restored_history(&mut opened),expected,"{label}: history matches 1.0.15");
            drop(opened);
            let next=checkpoint(&mut store,&capture(77),&cancel).unwrap_or_else(|e|panic!("{label}: checkpoint failed: {e}"));
            assert_ne!(next,legacy_head.current.id);
            let published=head::read(&NativeTransport::new(dir.0.clone())).wait().unwrap().unwrap();
            assert_eq!(published.sequence,1,"{label}: writes head.1 at sequence 1");
            assert_eq!(published.head.current.id,next);
            drop(store);
            let mut reopened=SessionStore::open(&dir.0).wait().unwrap();
            assert_eq!(reopened.generation(),Some(next),"{label}: head.json never comes back over newer head.1");
            assert_eq!(marker(&mut reopened),77);
        }

        let two_broken=Directory::new();copy_fixture(&compat_1015,&two_broken.0);
        fs::write(two_broken.0.join("head.0"),vec![0x5a;head::SLOT_BYTES]).unwrap();
        fs::write(two_broken.0.join("head.1"),vec![0x5a;head::SLOT_BYTES]).unwrap();
        assert!(SessionStore::open(&two_broken.0).wait().is_err(),"two broken slots stay an error even with head.json");

        let dir_110_ok=Directory::new();copy_fixture(&compat_110,&dir_110_ok.0);
        let mut store_110=SessionStore::open(&dir_110_ok.0).wait().unwrap();
        assert!(store_110.load(ProjectLimits::default(),&cancel).wait().unwrap().is_some());
        drop(store_110);
        for (label,bytes) in &broken_cases {
            let dir_110=Directory::new();copy_fixture(&compat_110,&dir_110.0);
            fs::write(dir_110.0.join("head.1"),bytes).unwrap();
            assert!(SessionStore::open(&dir_110.0).wait().is_err(),"1.1.0 {label} broken head.1 stays an error");
        }
    }

    #[cfg(not(target_arch="wasm32"))]
    #[test]
    fn takeover_flushes_chosen_head_before_collection_and_failed_flush_keeps_safe_slot() {
        use super::metadata::tests::{Fault as MemFault,Memory,Unflushed};
        let cancel=AtomicBool::new(false);
        let open_mem=|disk:&Memory| {
            let path=PathBuf::from(format!("mem-store-{}",PortableId::random()));
            SessionStore::open_transport(path,Arc::new(disk.clone()),Arc::new(()),ReadCache::process()).wait()
        };
        let capture_steps=|first:u32,second:u32| {
            let mut document=Document::new(PortableId::random(),256,256,DocumentNames {paint:"ink".into(),paper:"paper".into()});
            let target=document.working.target.unwrap();
            *document.target_raster_mut(target).unwrap()=tile_revision(first);
            let mut editor=Editor::new(document);
            editor.perform(crate::Edit::SetRaster {target,revision:tile_revision(second)}).unwrap();
            let cap=editor.capture_session(editor.capture(1,Default::default()).unwrap()).unwrap();
            captured(&cap,json!({"marker":second}))
        };

        let disk=Memory::default();
        let mut store=open_mem(&disk).unwrap();
        assert_eq!(disk.0.lock().unwrap().flushes,0,"opening empty store flushes nothing");
        let g1=checkpoint(&mut store,&capture_steps(1,11),&cancel).unwrap();
        let flushes_after_1=disk.0.lock().unwrap().head_flushes;
        assert_eq!(flushes_after_1,1,"one head flush per checkpoint");
        let _g2=checkpoint(&mut store,&capture_steps(2,22),&cancel).unwrap();
        assert_eq!(disk.0.lock().unwrap().head_flushes,2,"no extra head flush on second checkpoint");

        disk.0.lock().unwrap().fail_next_head_flush=true;
        assert!(checkpoint(&mut store,&capture_steps(3,33),&cancel).is_err());
        assert_eq!(store.sequence,2,"failed flush must not advance sequence");
        drop(store);

        let copy_ok=disk.copy();
        let head_flushes_before=copy_ok.0.lock().unwrap().head_flushes;
        let mut store_b=open_mem(&copy_ok).unwrap();
        assert_eq!(copy_ok.0.lock().unwrap().head_flushes,head_flushes_before+1,"takeover adds one head flush");
        let flushes_before_cp=copy_ok.0.lock().unwrap().head_flushes;
        checkpoint(&mut store_b,&capture_steps(4,44),&cancel).unwrap();
        assert_eq!(copy_ok.0.lock().unwrap().head_flushes,flushes_before_cp+1,"checkpoint after takeover adds no extra head flush");
        drop(store_b);
        copy_ok.restart(Unflushed::Lost);
        let mut store_c=open_mem(&copy_ok).unwrap();
        let mut loaded=store_c.load(ProjectLimits::default(),&cancel).wait().unwrap().unwrap();
        assert_eq!(loaded.metadata.value["marker"],44);
        assert!(loaded.editor.undo().unwrap());
        drop((loaded,store_c));

        let copy_takeover_only=disk.copy();
        let store_b=open_mem(&copy_takeover_only).unwrap();
        drop(store_b);
        copy_takeover_only.restart(Unflushed::Lost);
        let mut store_c=open_mem(&copy_takeover_only).unwrap();
        let mut loaded=store_c.load(ProjectLimits::default(),&cancel).wait().unwrap().unwrap();
        assert_eq!(loaded.metadata.value["marker"],33,"takeover flush made seq 3 durable before collecting g1");
        assert!(loaded.editor.undo().unwrap());
        drop((loaded,store_c));

        let copy_fail=disk.copy();
        let files_before=copy_fail.0.lock().unwrap().files.keys().cloned().collect::<BTreeSet<_>>();
        copy_fail.0.lock().unwrap().fail_next_head_flush=true;
        let mut store_b=open_mem(&copy_fail).expect("failed takeover flush still opens the drawing");
        assert_eq!(store_b.sequence,2,"failed takeover flush keeps sequence on previous slot");
        assert_eq!(copy_fail.0.lock().unwrap().files.keys().cloned().collect::<BTreeSet<_>>(),files_before,"failed takeover flush collects nothing");
        store_b.collect_garbage().wait().unwrap();
        assert_eq!(copy_fail.0.lock().unwrap().files.keys().cloned().collect::<BTreeSet<_>>(),files_before,"collect_garbage after failed takeover flush collects nothing");
        let mut loaded=store_b.load(ProjectLimits::default(),&cancel).wait().unwrap().unwrap();
        assert_eq!(loaded.metadata.value["marker"],33,"failed takeover flush still loads the drawing");
        assert!(loaded.editor.undo().unwrap());
        drop(loaded);

        let copy_fail_lost=copy_fail.copy();
        let safe_head0=copy_fail.0.lock().unwrap().files["head.0"].visible.clone();
        checkpoint(&mut store_b,&capture_steps(4,44),&cancel).unwrap();
        assert_eq!(copy_fail.0.lock().unwrap().files["head.0"].visible,safe_head0,"next checkpoint rewrites unflushed head.1 without touching safe head.0");
        assert!(!copy_fail.0.lock().unwrap().files.contains_key(&format!("generations/{g1}.json")),"next checkpoint after failed takeover flush cleans up");
        drop(store_b);
        copy_fail.restart(Unflushed::Lost);
        let mut store_c=open_mem(&copy_fail).unwrap();
        let mut loaded=store_c.load(ProjectLimits::default(),&cancel).wait().unwrap().unwrap();
        assert_eq!(loaded.metadata.value["marker"],44);
        assert!(loaded.editor.undo().unwrap());
        drop((loaded,store_c));

        copy_fail_lost.restart(Unflushed::Lost);
        let mut store_c=open_mem(&copy_fail_lost).unwrap();
        let mut loaded=store_c.load(ProjectLimits::default(),&cancel).wait().unwrap().unwrap();
        assert_eq!(loaded.metadata.value["marker"],22);
        assert!(loaded.editor.undo().unwrap());
        drop((loaded,store_c));

        let disk2=Memory::default();
        let mut store=open_mem(&disk2).unwrap();
        let _=checkpoint(&mut store,&capture_steps(1,11),&cancel).unwrap();
        let _=checkpoint(&mut store,&capture_steps(2,22),&cancel).unwrap();
        let safe_slot=disk2.0.lock().unwrap().files["head.0"].visible.clone();
        disk2.0.lock().unwrap().fail_next_head_flush=true;
        assert!(checkpoint(&mut store,&capture_steps(3,33),&cancel).is_err());
        assert_eq!(store.sequence,2);
        disk2.0.lock().unwrap().fail_next_head_write=Some(MemFault::Half);
        assert!(checkpoint(&mut store,&capture_steps(4,44),&cancel).is_err());
        assert_eq!(disk2.0.lock().unwrap().files["head.0"].visible,safe_slot,"next head after failed flush reuses unflushed head.1 and never touches safe head.0");
        drop(store);
        disk2.restart(Unflushed::Torn);
        let mut recovered=open_mem(&disk2).unwrap();
        let mut loaded=recovered.load(ProjectLimits::default(),&cancel).wait().unwrap().unwrap();
        assert_eq!(loaded.metadata.value["marker"],22,"safe head.0 survives torn retry of head.1");
        assert!(loaded.editor.undo().unwrap());
    }

    #[test]
    fn mark_unneeded_writes_both_slots_clears_inherited_retiring_and_compaction_carries_it() {
        use super::metadata::tests::{Memory, Unflushed};
        let cancel = AtomicBool::new(false);
        let disk = Memory::default();
        let open_mem = |disk: &Memory| {
            SessionStore::open_transport(
                PathBuf::from(format!("mem-mark-{}", PortableId::random())),
                Arc::new(disk.clone()),
                Arc::new(()),
                ReadCache::process(),
            )
            .wait()
        };
        let mut store = open_mem(&disk).unwrap();
        checkpoint(&mut store, &capture(1), &cancel).unwrap();
        io::create(&disk, ".retiring", b"retiring\n", &cancel).wait().unwrap();
        assert!(io::marker(&disk, ".retiring").wait().unwrap());
        assert!(holds_checkpoint_io(&disk).wait().unwrap(), "old .retiring with unmarked readable head is still offered");
        store.mark_unneeded().wait().unwrap();
        assert!(!io::marker(&disk, ".retiring").wait().unwrap(), "inherited .retiring removed durably");
        let published = head::read(&disk).wait().unwrap().unwrap();
        assert!(published.paired, "mark writes both head slots");
        assert_eq!(published.head.mark, Some(HeadMark::Unneeded));
        assert!(is_deletable_io(&disk).wait().unwrap());
        assert!(!holds_checkpoint_io(&disk).wait().unwrap(), "marked Unneeded copy is not offered behind a set-aside list");

        let remapped = Head { mark: published.head.mark.clone(), ..published.head.clone() };
        assert_eq!(remapped.mark, Some(HeadMark::Unneeded));

        checkpoint(&mut store, &capture(2), &cancel).unwrap();
        let after_cp = head::read(&disk).wait().unwrap().unwrap();
        assert_eq!(after_cp.head.mark, None, "later checkpoint clears mark");
        assert!(!is_deletable_io(&disk).wait().unwrap());
        assert!(holds_checkpoint_io(&disk).wait().unwrap());
        drop(store);

        let corrupt_disk = Memory::default();
        let mut store = open_mem(&corrupt_disk).unwrap();
        checkpoint(&mut store, &capture(3), &cancel).unwrap();
        drop(store);
        {
            let mut inner = corrupt_disk.0.lock().unwrap();
            for slot in ["head.0", "head.1"] {
                if let Some(member) = inner.files.get_mut(slot) {
                    member.visible = vec![0; head::SLOT_BYTES];
                    member.durable = Some(vec![0; head::SLOT_BYTES]);
                }
            }
        }
        assert!(holds_checkpoint_io(&corrupt_disk).wait().unwrap(), "corrupt without note is still offered behind an unreadable list");
        assert!(!is_deletable_io(&corrupt_disk).wait().unwrap(), "corrupt without note is not deletable");
        let mut rstore = SessionStore::retirement_transport(
            PathBuf::from(format!("mem-corrupt-{}", PortableId::random())),
            Arc::new(corrupt_disk.clone()),
            Arc::new(()),
        )
        .wait()
        .unwrap()
        .unwrap();
        corrupt_disk.0.lock().unwrap().unreadable = Some("head.1");
        assert!(rstore.mark_unneeded().wait().is_err(), "I/O error must not write .retiring");
        assert!(!io::marker(&corrupt_disk, ".retiring").wait().unwrap());
        corrupt_disk.0.lock().unwrap().unreadable = None;
        rstore.mark_unneeded().wait().unwrap();
        assert!(io::marker(&corrupt_disk, ".retiring").wait().unwrap(), "proved corrupt writes .retiring");
        assert!(!holds_checkpoint_io(&corrupt_disk).wait().unwrap(), "noted corrupt copy is no longer offered");
        assert!(is_deletable_io(&corrupt_disk).wait().unwrap());
        drop(rstore);

        let meta_disk = Memory::default();
        let meta = MetadataStore::new(Arc::new(meta_disk.clone()), 1024);
        meta.publish(b"v1").wait().unwrap();
        meta_disk.0.lock().unwrap().files.remove("head.0");
        assert!(!head::read(&meta_disk).wait().unwrap().unwrap().paired);
        let flushes_before = meta_disk.0.lock().unwrap().head_flushes;
        meta.confirm().wait().unwrap();
        assert!(head::read(&meta_disk).wait().unwrap().unwrap().paired);
        assert!(meta_disk.0.lock().unwrap().head_flushes > flushes_before);
        let flushes_paired = meta_disk.0.lock().unwrap().head_flushes;
        meta.confirm().wait().unwrap();
        assert_eq!(meta_disk.0.lock().unwrap().head_flushes, flushes_paired, "confirm skips already paired slots");
        meta_disk.restart(Unflushed::Lost);
        assert_eq!(meta.read().wait().unwrap(), Some(b"v1".to_vec()));
    }

    #[test]
    fn checkpoint_marked_writes_both_slots_reuses_exact_metadata_and_load_refuses_an_older_drawing() {
        use super::metadata::tests::{Memory, Unflushed};
        let cancel = AtomicBool::new(false);
        let disk = Memory::default();
        let open_mem = |disk: &Memory| {
            SessionStore::open_transport(
                PathBuf::from(format!("mem-saved-mark-{}", PortableId::random())),
                Arc::new(disk.clone()),
                Arc::new(()),
                ReadCache::process(),
            )
            .wait()
        };
        let mark_a = HeadMark::Saved { at_ms: 1000, bytes: 42, sha256: "a".repeat(64) };
        let mark_b = HeadMark::Saved { at_ms: 2000, bytes: 42, sha256: "a".repeat(64) };
        let cap1 = capture(7);
        let mut store = open_mem(&disk).unwrap();
        io::create(&disk, ".retiring", b"retiring\n", &cancel).wait().unwrap();
        let g1 = store.checkpoint_marked(&cap1.editor, cap1.metadata.clone(), mark_a.clone(), &cancel).wait().unwrap();
        assert!(!io::marker(&disk, ".retiring").wait().unwrap());
        let pub1 = head::read(&disk).wait().unwrap().unwrap();
        assert!(pub1.paired);
        assert_eq!(pub1.head.mark, Some(mark_a.clone()));
        assert_eq!(store.mark(), Some(&mark_a));
        assert!(!holds_checkpoint_io(&disk).wait().unwrap());
        assert!(!is_deletable_io(&disk).wait().unwrap());
        assert_eq!(
            store_hint_io(&disk).wait().unwrap(),
            StoreHint::Saved { generation: g1, at_ms: 1000, bytes: 42, sha256: "a".repeat(64) }
        );

        let gens_before = disk.0.lock().unwrap().files.keys().filter(|k| k.starts_with("generations/")).count();
        let g1_reused = store.checkpoint_marked(&cap1.editor, cap1.metadata.clone(), mark_b.clone(), &cancel).wait().unwrap();
        assert_eq!(g1_reused, g1);
        assert_eq!(disk.0.lock().unwrap().files.keys().filter(|k| k.starts_with("generations/")).count(), gens_before);
        let pub_reused = head::read(&disk).wait().unwrap().unwrap();
        assert!(pub_reused.paired);
        assert_eq!(pub_reused.head.mark, Some(mark_b.clone()));

        let renamed = SessionMetadata::from(json!({"marker": 7, "name": "Renamed.capy"}));
        let g2 = store.checkpoint_marked(&cap1.editor, renamed.clone(), mark_b.clone(), &cancel).wait().unwrap();
        assert_ne!(g2, g1);
        assert_eq!(head::read(&disk).wait().unwrap().unwrap().head.mark, Some(mark_b.clone()));

        let mut document = Document::new(PortableId::random(), 256, 256, DocumentNames { paint: "ink".into(), paper: "paper".into() });
        let target = document.working.target.unwrap();
        *document.target_raster_mut(target).unwrap() = tile_revision(1);
        let mut editor = Editor::new(document);
        editor.perform(crate::Edit::SetRaster { target, revision: tile_revision(2) }).unwrap();
        let cap_steps = editor.capture_session(editor.capture(1, Default::default()).unwrap()).unwrap();
        store.checkpoint(&cap_steps, json!({"step": 1}).into(), &cancel).wait().unwrap();
        let g_cur = store.checkpoint_marked(&cap_steps, json!({"step": 2}).into(), mark_b.clone(), &cancel).wait().unwrap();
        assert!(store.load(ProjectLimits::default(), &cancel).wait().unwrap().is_some());
        let swap = |bytes: Vec<u8>| std::mem::replace(&mut disk.0.lock().unwrap().files.get_mut(&format!("generations/{g_cur}.json")).unwrap().visible, bytes);
        let sound = swap(b"corrupt".to_vec());
        let (offer, copy) = offered(&mut store);
        assert_eq!((offer, copy.metadata.value["step"].as_u64()), (CopyOffer { undo: all(1), ..OLDER }, Some(1)));
        drop(copy);
        swap(sound);

        store.checkpoint(&cap_steps, json!({"step": 3}).into(), &cancel).wait().unwrap();
        let pack_name = disk.0.lock().unwrap().files.keys().find(|name| name.starts_with("packs/")).unwrap().clone();
        {
            let mut state = disk.0.lock().unwrap();
            let entry = state.files.get_mut(&pack_name).unwrap();
            let mid = entry.visible.len() / 2;
            entry.visible[mid] ^= 0xff;
        }
        drop(store);
        let mut reopened = open_mem(&disk).unwrap();
        let refused = reopened.load(ProjectLimits::default(), &cancel).wait();
        assert_eq!(refused.err().unwrap().cause, RESOURCE_CHECKSUM_FAILED);
        assert_eq!(reopened.loaded_generation(), None);
        drop(reopened);

        let slot2_disk = Memory::default();
        let mut store = open_mem(&slot2_disk).unwrap();
        let cap_a = capture(10);
        store.checkpoint(&cap_a.editor, cap_a.metadata.clone(), &cancel).wait().unwrap();
        let seq_before = store.sequence;
        let flushes_before = slot2_disk.0.lock().unwrap().head_flushes;
        slot2_disk.0.lock().unwrap().fail_next_head_flush = true;
        assert!(store.checkpoint_marked(&cap_a.editor, cap_a.metadata.clone(), mark_a.clone(), &cancel).wait().is_err());
        assert!(store.unflushed);
        assert_eq!(store.sequence, seq_before);
        let cap_b = capture(11);
        store.checkpoint(&cap_b.editor, cap_b.metadata.clone(), &cancel).wait().unwrap();
        assert!(!store.unflushed);
        assert!(slot2_disk.0.lock().unwrap().head_flushes > flushes_before);
        drop(store);
        slot2_disk.restart(Unflushed::Lost);
        let mut reopened = open_mem(&slot2_disk).unwrap();
        assert_eq!(reopened.mark(), None);
        assert_eq!(reopened.load(ProjectLimits::default(), &cancel).wait().unwrap().unwrap().metadata.value["marker"], 11);
    }

    #[test]
    fn store_hint_and_decode_store_hint_classify_every_copy_state() {
        let cancel = AtomicBool::new(false);
        let empty = Directory::new();
        fs::create_dir_all(&empty.0).unwrap();
        assert_eq!(store_hint(&empty.0).unwrap(), StoreHint::Keep);

        let only_lock = Directory::new();
        fs::create_dir_all(&only_lock.0).unwrap();
        fs::write(only_lock.0.join(".lock"), b"").unwrap();
        assert_eq!(store_hint(&only_lock.0).unwrap(), StoreHint::Deletable);

        let retired_empty = Directory::new();
        fs::create_dir_all(&retired_empty.0).unwrap();
        fs::write(retired_empty.0.join(".retired"), b"").unwrap();
        fs::write(retired_empty.0.join(".lock"), b"").unwrap();
        assert_eq!(store_hint(&retired_empty.0).unwrap(), StoreHint::Keep);
        assert_eq!(decode_store_hint(true, false, None, None, None), StoreHint::Keep);

        fs::write(retired_empty.0.join("head.1"), b"leftover").unwrap();
        assert_eq!(store_hint(&retired_empty.0).unwrap(), StoreHint::Deletable);
        assert_eq!(decode_store_hint(false, true, None, None, None), StoreHint::Deletable);

        let dir = Directory::new();
        let mut store = SessionStore::open(&dir.0).wait().unwrap();
        let cap = capture(3);
        let g = store.checkpoint(&cap.editor, cap.metadata.clone(), &cancel).wait().unwrap();
        assert_eq!(store_hint(&dir.0).unwrap(), StoreHint::Keep);

        let mark = HeadMark::Saved { at_ms: 55, bytes: 9, sha256: "b".repeat(64) };
        let gs = store.checkpoint_marked(&cap.editor, cap.metadata.clone(), mark, &cancel).wait().unwrap();
        assert_eq!(gs, g);
        assert_eq!(
            store_hint(&dir.0).unwrap(),
            StoreHint::Saved { generation: g, at_ms: 55, bytes: 9, sha256: "b".repeat(64) }
        );
        let h0 = fs::read(dir.0.join("head.0")).unwrap();
        let h1 = fs::read(dir.0.join("head.1")).unwrap();
        assert_eq!(
            decode_store_hint(false, false, Some(&h0), Some(&h1), None),
            StoreHint::Saved { generation: g, at_ms: 55, bytes: 9, sha256: "b".repeat(64) }
        );

        store.mark_unneeded().wait().unwrap();
        assert_eq!(store_hint(&dir.0).unwrap(), StoreHint::Unneeded);
        drop(store);

        let oversized = Directory::new();
        fs::create_dir_all(&oversized.0).unwrap();
        fs::write(oversized.0.join("head.json"), vec![b'x'; HEAD_LEGACY_BYTES + 1]).unwrap();
        assert_eq!(store_hint(&oversized.0).unwrap(), StoreHint::Keep);
        assert_eq!(decode_store_hint(false, false, None, None, Some(&vec![b'x'; HEAD_LEGACY_BYTES + 1])), StoreHint::Keep);

        let upgrade = Directory::new();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compat/1.0.15/session");
        copy_fixture(&fixture, &upgrade.0);
        fs::write(upgrade.0.join("head.1"), vec![0x5a; HEAD_SLOT_BYTES]).unwrap();
        assert_eq!(store_hint(&upgrade.0).unwrap(), StoreHint::Keep);
        let leg = fs::read(upgrade.0.join("head.json")).unwrap();
        assert_eq!(decode_store_hint(false, false, None, Some(&vec![0x5a; HEAD_SLOT_BYTES]), Some(&leg)), StoreHint::Keep);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let locked = dir.0.join("head.1");
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
            assert!(store_hint(&dir.0).is_err());
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o600)).unwrap();
        }
    }

    const MIB: u64 = 1024 * 1024;
    const PAGE_BYTES: u64 = crate::selection::SELECTION_PAGE_WORDS as u64 * 4;
    pub(crate) fn bounded(work: impl FnOnce() + Send + 'static) {
        let (send, ended) = std::sync::mpsc::channel::<()>();
        let worker = std::thread::spawn(move || { let _send = send; work() });
        assert_ne!(ended.recv_timeout(std::time::Duration::from_secs(120)), Err(std::sync::mpsc::RecvTimeoutError::Timeout), "a restore never ended");
        worker.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    }
    pub(crate) fn limited(bytes: u64) -> crate::MemoryBudget {
        crate::MemoryBudget::with_facts(crate::MemoryFacts { override_bytes: Some(bytes), ..Default::default() })
    }
    pub(crate) enum Reclaim { Frees, Declines, Cancels(Arc<AtomicBool>) }
    pub(crate) fn warm_cache(budget: &crate::MemoryBudget, free: u64, answer: Reclaim) -> Arc<AtomicU64> {
        let owner = budget.register_owner(crate::MemoryOwnerKind::Scene, crate::MemoryClass::Warm, None);
        let demand_ram_bytes = budget.ram_limit_bytes() - free;
        owner.report(crate::MemoryReport { ram_bytes: demand_ram_bytes, demand_ram_bytes, ..Default::default() });
        let asked = Arc::new(AtomicU64::new(0));
        let (cache, counted) = (owner.clone(), asked.clone());
        owner.set_wake(Arc::new(move || {
            let epoch = cache.reclaim_epoch();
            if !cache.reclaim_unanswered() { return true; }
            counted.fetch_add(1, Ordering::AcqRel);
            match &answer {
                Reclaim::Frees => {
                    let ram_bytes = cache.grant().ram_bytes.min(cache.reported().ram_bytes);
                    cache.report(crate::MemoryReport { ram_bytes, demand_ram_bytes, ..Default::default() });
                    cache.reclaimed(epoch);
                    true
                }
                Reclaim::Declines => false,
                Reclaim::Cancels(cancel) => { crate::cancellable::cancel(cancel); true }
            }
        }));
        asked
    }
    pub(super) fn one_page_mask(size: u32, step: usize) -> crate::Selection {
        use crate::selection::{SelectionPageBase, SelectionPages, SelectionPixels, SELECTION_PAGE_SIZE, SELECTION_PAGE_WORDS};
        let across = (size / SELECTION_PAGE_SIZE) as usize;
        let coord = [(step % across) as u32, (step / across) as u32 % across as u32];
        let [x, y] = coord.map(|page| page * SELECTION_PAGE_SIZE);
        let mut words = vec![0; SELECTION_PAGE_WORDS];
        words[0] = u32::from_le_bytes([1, 2, 3, step as u8 + 1]);
        crate::Selection::pixels(Arc::new(SelectionPixels::from_pages([size; 2], SelectionPageBase::Uniform(0),
            SelectionPages::from([(coord, (words.into(), [x, y, x + 4, y + 1]))])).unwrap()))
    }
    pub(super) fn select(editor: &mut Editor, selection: crate::Selection) {
        let edit = editor.document().selection_edit(crate::selection::SelectionTarget::Current, selection).unwrap();
        editor.perform(edit).unwrap();
    }
    pub(super) fn selection_editor(size: u32, budget: crate::MemoryBudget, states: impl IntoIterator<Item = crate::Selection>) -> Editor {
        let mut states = states.into_iter();
        let mut document = Document::new(PortableId::random(), size, size, DocumentNames { paint: "ink".into(), paper: "paper".into() });
        document.working.selection = states.next();
        let mut editor = Editor::new(document.with_memory(crate::DocumentMemory::new(budget, None)));
        for selection in states { select(&mut editor, selection); }
        editor
    }
    pub(super) fn save(store: &mut SessionStore, editor: &Editor) -> PortableId {
        let capture = editor.capture_session(editor.capture(1, Default::default()).unwrap()).unwrap();
        store.checkpoint(&capture, json!({}).into(), &AtomicBool::new(false)).wait().unwrap()
    }
    pub(super) fn walk<T>(editor: &mut Editor, redo: bool, read: impl Fn(&Editor) -> T) -> Vec<T> {
        let mut states = vec![read(editor)];
        while if redo { editor.redo() } else { editor.undo() }.unwrap() { states.push(read(editor)); }
        states
    }
    pub(super) fn selected(editor: &Editor) -> crate::Selection { editor.document().working.selection.clone().unwrap() }

    #[test]
    fn a_start_keeps_every_selection_step_of_a_large_canvas() {
        for facts in [
            crate::MemoryFacts { host_default_bytes: Some(512 * MIB), ..Default::default() },
            crate::MemoryFacts { override_bytes: Some(768 * MIB), ..Default::default() },
        ] {
            let budget = || crate::MemoryBudget::with_facts(facts);
            let cancel = AtomicBool::new(false);
            let directory = Directory::new();
            let mut store = SessionStore::open(&directory.0).wait().unwrap();
            let live = selection_editor(4096, budget(), (0..=33).map(|step| one_page_mask(4096, step)));
            assert_eq!(live.undo_len(), 33);
            save(&mut store, &live);
            drop(live);
            let mut restored = store.load_with_budget(ProjectLimits::default(), &cancel, budget()).wait().unwrap().unwrap().editor;
            assert_eq!(restored.undo_len(), 33, "a start dropped undo steps that fitted while painting");
            for step in 34..=35 {
                select(&mut restored, one_page_mask(4096, step));
                save(&mut store, &restored);
            }
            drop(restored);
            let mut reopened = store.load_with_budget(ProjectLimits::default(), &cancel, budget()).wait().unwrap().unwrap().editor;
            assert_eq!(walk(&mut reopened, false, selected), (0..=35).rev().map(|step| one_page_mask(4096, step)).collect::<Vec<_>>());
        }
    }

    #[test]
    fn a_start_frees_warm_memory_before_it_gives_up_undo_steps() {
        bounded(|| {
            let directory = Directory::new();
            let mut store = SessionStore::open(&directory.0).wait().unwrap();
            save(&mut store, &selection_editor(4096, limited(2560 * MIB), (0..=33).map(|step| one_page_mask(4096, step))));
            let budget = limited(2560 * MIB);
            let asked = warm_cache(&budget, MIB, Reclaim::Frees);
            let mut restored = store.load_with_budget(ProjectLimits::default(), &AtomicBool::new(false), budget).wait().unwrap().unwrap().editor;
            assert_eq!(restored.undo_len(), 33, "memory that could be freed cost undo steps");
            assert!(asked.load(Ordering::Acquire) > 0, "the restore never asked for memory");
            assert_eq!(walk(&mut restored, false, selected), (0..=33).rev().map(|step| one_page_mask(4096, step)).collect::<Vec<_>>());
        });
    }

    #[test]
    fn room_is_asked_for_at_any_step_and_a_refusal_or_a_cancel_ends_the_restore() {
        bounded(|| {
            let directory = Directory::new();
            let mut store = SessionStore::open(&directory.0).wait().unwrap();
            let mut live = selection_editor(256, limited(1024 * MIB), (0..=5).map(|step| one_page_mask(256, step)));
            save(&mut store, &live);
            for _ in 0..2 { assert!(live.undo().unwrap()); }
            let current = save(&mut store, &live);
            drop(live);
            let lengths = |editor: &Editor| [editor.undo_len(), editor.redo_len()];
            for (pages, kept) in [(2, [1, 0]), (5, [3, 1])] {
                let read = |store: &mut SessionStore, agreed: Option<&CopyOffer>, answer: Reclaim, cancel: &AtomicBool| {
                    let budget = limited(1024 * MIB);
                    let asked = warm_cache(&budget, pages * PAGE_BYTES + PAGE_BYTES / 2, answer);
                    let restored = match agreed {
                        Some(agreed) => agree(store, agreed, cancel, budget),
                        None => store.load_with_budget(ProjectLimits::default(), cancel, budget).wait().map(Option::unwrap),
                    };
                    assert!(asked.load(Ordering::Acquire) > 0, "{pages} pages: the restore never asked for memory");
                    restored.map(|session| session.editor)
                };
                let never = AtomicBool::new(false);
                let mut restored = read(&mut store, None, Reclaim::Frees, &never).unwrap();
                assert_eq!(lengths(&restored), [3, 2], "{pages} pages");
                assert_eq!(walk(&mut restored, true, selected), (3..=5).map(|step| one_page_mask(256, step)).collect::<Vec<_>>());
                assert_eq!(walk(&mut restored, false, selected), (0..=5).rev().map(|step| one_page_mask(256, step)).collect::<Vec<_>>());
                drop(restored);
                let offer = CopyOffer { undo: Steps { kept: kept[0], total: 3 }, redo: Steps { kept: kept[1], total: 2 }, ..NEWEST };
                let refused = read(&mut store, None, Reclaim::Declines, &never).err().unwrap();
                assert_eq!(refused, Refusal { cause: crate::MEMORY_BUDGET_EXCEEDED.into(), copy: Some(offer) }, "{pages} pages");
                assert_eq!(lengths(&read(&mut store, Some(&offer), Reclaim::Declines, &never).unwrap()), kept, "{pages} pages");
                let head = read_head(&store.path).unwrap();
                for agreed in [None, Some(&offer)] {
                    let cancel = Arc::new(AtomicBool::new(false));
                    let ended = read(&mut store, agreed, Reclaim::Cancels(cancel.clone()), &cancel).err().unwrap();
                    assert_eq!(ended.copy, None, "{pages} pages: a cancelled read offered a copy");
                }
                assert_eq!((store.loaded_generation(), read_head(&store.path).unwrap()), (Some(current), head));
            }
        });
    }

    #[test]
    fn a_failed_read_is_reported_and_never_opens_the_older_drawing() {
        bounded(|| {
            for masked in [false, true] {
                let directory = Directory::new();
                let cancel = AtomicBool::new(false);
                let mut document = Document::new(PortableId::random(), 256, 256, DocumentNames { paint: "ink".into(), paper: "paper".into() });
                let target = document.working.target.unwrap();
                *document.target_raster_mut(target).unwrap() = tile_revision(1);
                document.working.selection = masked.then(|| one_page_mask(256, 0));
                let mut editor = Editor::new(document);
                let mut store = open_store(&directory.0).wait().unwrap();
                let paint = |editor: &mut Editor, marker| editor.perform(crate::Edit::SetRaster { target, revision: tile_revision(marker) }).unwrap();
                paint(&mut editor, 2);
                let previous = save(&mut store, &editor);
                for marker in 3..=4 { paint(&mut editor, marker); }
                let current = save(&mut store, &editor);
                let pack = format!("packs/{}.bin", store.append.unwrap().0);
                let metadata = format!("generations/{current}.json");
                drop((editor, store));
                let head = read_head(&directory.0).unwrap();
                for fault in [
                    Fault::ReadHead(metadata.clone(), "open"), Fault::ReadHead(metadata.clone(), "len"), Fault::ReadHead(metadata.clone(), "read"),
                    Fault::ReadHead(pack.clone(), "open"), Fault::ReadHead(pack.clone(), "len"), Fault::ReadPack(pack.clone()),
                ] {
                    let label = match &fault { Fault::ReadHead(name, step) => format!("{step} {name}, masked {masked}"), _ => format!("range of {pack}, masked {masked}") };
                    let mut store = open_store(&directory.0).wait().unwrap();
                    let control = control(&store);
                    control.lock().unwrap().fault = Some(fault);
                    let failed = store.load(ProjectLimits::default(), &cancel).wait().map(|session| session.unwrap().editor.undo_len());
                    assert!(failed.as_ref().is_err_and(|error| error.cause.contains("Injected") && error.copy.is_none()), "{label}: {failed:?}");
                    assert_eq!((store.loaded_generation(), read_head(&directory.0).unwrap()), (None, head.clone()), "{label}");
                    control.lock().unwrap().fault = None;
                    let mut restored = store.load(ProjectLimits::default(), &cancel).wait().unwrap().unwrap().editor;
                    assert_eq!(store.loaded_generation(), Some(current), "{label}");
                    assert_eq!(walk(&mut restored, false, |editor| u32::from_le_bytes(tile_tag(editor))), [4, 3, 2, 1], "{label}");
                }
                let mut store = open_store(&directory.0).wait().unwrap();
                control(&store).lock().unwrap().fault = Some(Fault::ReadHead(metadata.clone(), "read"));
                let import = store.import_generation(Some(current), b"{}", BTreeMap::new(), &cancel).wait();
                assert!(matches!(import, Err(ImportFailure::Io(_))), "{import:?}");
                assert_ne!(store.loaded_generation(), Some(previous), "a failed read made an import build on the older drawing");
            }
        });
    }

    #[test]
    fn a_missing_or_cut_pack_is_damage_and_offers_the_older_drawing() {
        for cut in [false, true] {
            let directory = Directory::new();
            let mut store = SessionStore::open(&directory.0).wait().unwrap();
            checkpoint(&mut store, &capture(1), &AtomicBool::new(false)).unwrap();
            store.append = None;
            checkpoint(&mut store, &capture(2), &AtomicBool::new(false)).unwrap();
            let pack = store.pack_path(store.append.unwrap().0);
            drop(store);
            if cut { OpenOptions::new().write(true).open(&pack).unwrap().set_len(8).unwrap(); } else { fs::remove_file(&pack).unwrap(); }
            let mut store = SessionStore::open(&directory.0).wait().unwrap();
            let (offer, copy) = offered(&mut store);
            assert_eq!((offer, copy.metadata.value["marker"].as_u64()), (OLDER, Some(1)), "cut {cut}");
            assert_eq!(store.loaded_generation(), None);
        }
    }

    #[test]
    fn an_unknown_selection_in_the_history_never_opens_the_older_drawing() {
        let directory = Directory::new();
        let cancel = AtomicBool::new(false);
        let mut store = SessionStore::open(&directory.0).wait().unwrap();
        let mut editor = selection_editor(256, limited(1024 * MIB), [one_page_mask(256, 0)]);
        save(&mut store, &editor);
        for step in 1..=2 { select(&mut editor, one_page_mask(256, step)); }
        let current = save(&mut store, &editor);
        let mut metadata: serde_json::Value = serde_json::from_slice(&fs::read(store.generation_path(current)).unwrap()).unwrap();
        metadata["session"]["selections"].as_array_mut().unwrap().last_mut().unwrap()["shape"]["pixels"]["depth"] = "f32".into();
        let metadata = serde_json::to_vec(&metadata).unwrap();
        fs::write(store.generation_path(current), &metadata).unwrap();
        let mut head = store.head.clone().unwrap();
        head.current = Generation::new(current, &metadata);
        write_head(&store.path, &serde_json::to_vec(&head).unwrap()).unwrap();
        drop(store);
        let mut store = SessionStore::open(&directory.0).wait().unwrap();
        assert_eq!(store.load(ProjectLimits::default(), &cancel).wait().map(|session| session.unwrap().editor.undo_len()), Err("Unknown selection depth f32".into()));
        assert_eq!(store.loaded_generation(), None);
    }

    #[test]
    fn restored_selection_steps_share_equal_pages_and_keep_every_authored_byte() {
        use crate::selection::{SelectionPageBase, SelectionPages, SelectionPixels, SELECTION_PAGE_SIZE, SELECTION_PAGE_WORDS};
        const SIZE: u32 = 1024;
        let page = |coord: [u32; 2], seed: u32| {
            let [x, y] = coord.map(|page| page * SELECTION_PAGE_SIZE);
            let words = (0..SELECTION_PAGE_WORDS as u32).map(|word| (word * 0x9e37 + coord[0] + coord[1] * 4 + seed * 16) | 0x0101_0101).collect::<Vec<_>>();
            (coord, (Arc::<[u32]>::from(words), [x, y, x + SELECTION_PAGE_SIZE, y + SELECTION_PAGE_SIZE]))
        };
        let coords = (0..16u32).map(|index| [index % 4, index / 4]);
        let mut pages = coords.map(|coord| page(coord, 0)).collect::<SelectionPages>();
        let dense = |pages: &SelectionPages| Arc::new(SelectionPixels::from_pages([SIZE; 2], SelectionPageBase::Uniform(0), pages.clone()).unwrap());
        let mut masks = vec![dense(&pages)];
        for step in 1..=8 {
            pages.extend([page([step % 4, step / 4], step)]);
            masks.push(dense(&pages));
        }
        masks[0].package_chunks().unwrap();
        masks.push(Arc::new(masks[0].remap_chunk_ids(|_| PortableId::random()).unwrap()));
        let mut words = vec![0u32; (SIZE / 4 * SIZE) as usize];
        words[(300 * SIZE / 4 + 100) as usize] = 0x0000_7f00;
        masks.push(Arc::new(SelectionPixels::bytes([SIZE; 2], [16, 8, 900, 700], words).unwrap()));
        masks.push(dense(&(0..16u32).map(|index| page([index % 4, index / 4], 0)).collect()));
        masks.push(Arc::new(SelectionPixels::new([SIZE; 2], [8, 0, 24, 2], (0..SIZE / 8 * SIZE).map(|word| if word == 1 { 0x4321_0123 } else { 0 }).collect::<Vec<_>>()).unwrap()));

        let directory = Directory::new();
        let mut store = SessionStore::open(&directory.0).wait().unwrap();
        save(&mut store, &selection_editor(SIZE, limited(1024 * MIB), masks.iter().cloned().map(crate::Selection::pixels)));
        let budget = limited(1024 * MIB);
        let mut restored = store.load_with_budget(ProjectLimits::default(), &AtomicBool::new(false), budget.clone()).wait().unwrap().unwrap().editor;
        let history = budget.snapshot().rows[crate::MemoryOwnerKind::History as usize][crate::MemoryClass::Pinned as usize].ram_bytes;
        assert!((25 * PAGE_BYTES..26 * PAGE_BYTES).contains(&history), "twenty-five different pages take {history} bytes");
        let mut kept = walk(&mut restored, false, |editor| match selected(editor).shape { crate::SelectionShape::Pixels(pixels) => pixels, _ => panic!("pixels") });
        kept.reverse();
        assert_eq!(kept.len(), masks.len());
        for (step, (kept, mask)) in kept.iter().zip(&masks).enumerate() {
            assert_eq!(kept, mask, "step {step}");
            assert_eq!((kept.bounds(), kept.coverage_bounds()), (mask.bounds(), mask.coverage_bounds()), "step {step}");
            assert_eq!(kept.transfer_chunk_ids(), mask.transfer_chunk_ids(), "step {step}");
            assert_eq!(kept.package_chunks().unwrap(), mask.package_chunks().unwrap(), "step {step}");
            assert_eq!(kept.is_paged(), kept.coverage_format() == 2, "step {step}");
        }
        assert_eq!(kept[10].coverage_bounds(), [401, 300, 402, 301]);
        let owned = |pixels: &SelectionPixels| pixels.paged_parts().unwrap().1.values().map(|(words, _)| words.as_ptr()).collect::<Vec<_>>();
        assert_eq!(owned(&kept[0]), owned(&kept[9]), "chunks stored once under other names keep one set of pages");
        assert_eq!(owned(&kept[0]), owned(&kept[11]), "equal pages are kept once");
        let distinct = kept.iter().filter(|pixels| pixels.is_paged()).flat_map(|pixels| owned(pixels)).collect::<BTreeSet<_>>();
        assert_eq!(distinct.len(), 16 + 8 + 1);
    }

    #[test]
    fn preview_round_trips_leaves_head_and_packs_untouched_and_retires_cleanly() {
        let cancel = AtomicBool::new(false);
        let directory = Directory::new();
        let mut store = open_store(&directory.0).wait().unwrap();
        let mut editor = Editor::new(Document::new(PortableId::random(), 64, 64, DocumentNames { paint: "Ink".into(), paper: "Paper".into() }));
        let target = editor.document().working.target.unwrap();
        let tile = RasterTile::backed(TileBlob::encode(RasterPlane::Color.descriptor(Default::default()), &vec![42; 256 * 256 * 4]).unwrap());
        editor.perform(crate::Edit::SetRaster { target, revision: RasterRevision::backed(RasterData { tiles: [(TileKey { plane: RasterPlane::Color, coordinate: [0; 2] }, tile)].into(), ..Default::default() }) }).unwrap();
        let id = save(&mut store, &editor);
        assert_eq!(store.mark_discarded(1234).wait().unwrap(), DiscardMark::Written);
        let snapshot_files = |dir: &Path| -> BTreeMap<String, Vec<u8>> {
            let mut out = BTreeMap::new();
            for name in ["head.0", "head.1"] {
                if let Ok(bytes) = fs::read(dir.join(name)) { out.insert(name.into(), bytes); }
            }
            for folder in ["generations", "packs", "resources"] {
                if let Ok(entries) = fs::read_dir(dir.join(folder)) {
                    for entry in entries.flatten() {
                        if entry.file_type().is_ok_and(|t| t.is_file()) {
                            out.insert(format!("{folder}/{}", entry.file_name().to_string_lossy()), fs::read(entry.path()).unwrap());
                        }
                    }
                }
            }
            out
        };
        let before = snapshot_files(&directory.0);
        let preview = super::super::preview::Preview::from_rgba([2, 2], vec![255, 0, 128, 255, 10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255].into()).unwrap();
        store.write_preview(&preview, &cancel).wait().unwrap();
        assert_eq!(store.layout_fault().wait().unwrap(), None);
        assert_eq!(snapshot_files(&directory.0), before);
        let read = store.read_preview().wait().unwrap().unwrap();
        assert_eq!((read.size(), read.pixels()), (preview.size(), preview.pixels()));
        let loaded = store.load(ProjectLimits::default(), &cancel).wait().unwrap().unwrap();
        assert_eq!((store.generation(), loaded.editor.undo_len()), (Some(id), 1));
        drop((editor, loaded));
        store.retire().wait().unwrap();
        assert!(!directory.0.join(PREVIEW_FILE).exists());
        assert_eq!(store_hint_io(&NativeTransport::new(directory.0.clone())).wait().unwrap(), StoreHint::Keep);
    }

    #[test]
    fn preview_write_failures_and_torn_or_missing_or_oversized_files_leave_copy_intact() {
        let cancel = AtomicBool::new(false);
        let directory = Directory::new();
        let mut store = open_store(&directory.0).wait().unwrap();
        let mut editor = Editor::new(Document::new(PortableId::random(), 64, 64, DocumentNames { paint: "Ink".into(), paper: "Paper".into() }));
        let target = editor.document().working.target.unwrap();
        let tile = RasterTile::backed(TileBlob::encode(RasterPlane::Color.descriptor(Default::default()), &vec![77; 256 * 256 * 4]).unwrap());
        editor.perform(crate::Edit::SetRaster { target, revision: RasterRevision::backed(RasterData { tiles: [(TileKey { plane: RasterPlane::Color, coordinate: [0; 2] }, tile)].into(), ..Default::default() }) }).unwrap();
        save(&mut store, &editor);
        assert_eq!(store.mark_discarded(5678).wait().unwrap(), DiscardMark::Written);
        let head_before = (fs::read(directory.0.join("head.0")).ok(), fs::read(directory.0.join("head.1")).ok());
        let preview = super::super::preview::Preview::from_rgba([2, 1], vec![12, 34, 56, 255, 78, 90, 12, 255].into()).unwrap();

        assert_eq!(store.layout_fault().wait().unwrap(), None);
        assert!(store.read_preview().wait().unwrap().is_none());

        for fault in [
            Fault::StorageFull,
            Fault::Remove,
            Fault::Interrupt { operation: 1, after: false },
            Fault::Interrupt { operation: 1, after: true },
        ] {
            let state = control(&store);
            *state.lock().unwrap() = Control { fault: Some(fault), ..Default::default() };
            assert!(store.write_preview(&preview, &cancel).wait().is_err());
            *state.lock().unwrap() = Control::default();
            assert_eq!((fs::read(directory.0.join("head.0")).ok(), fs::read(directory.0.join("head.1")).ok()), head_before);
            assert_eq!(store.layout_fault().wait().unwrap(), None);
            assert_eq!(store.load(ProjectLimits::default(), &cancel).wait().unwrap().unwrap().editor.undo_len(), 1);
        }

        fs::write(directory.0.join(PREVIEW_FILE), &preview.encoded()[..12]).unwrap();
        assert_eq!(store.layout_fault().wait().unwrap(), None);
        assert!(store.read_preview().wait().unwrap().is_none());
        assert_eq!(store.load(ProjectLimits::default(), &cancel).wait().unwrap().unwrap().editor.undo_len(), 1);

        fs::write(directory.0.join(PREVIEW_FILE), vec![0u8; super::super::preview::MAX_PREVIEW_BYTES + 1]).unwrap();
        assert_eq!(store.layout_fault().wait().unwrap(), None);
        assert!(store.read_preview().wait().unwrap().is_none());

        store.write_preview(&preview, &cancel).wait().unwrap();
        assert_eq!(store.read_preview().wait().unwrap().unwrap().pixels(), preview.pixels());

        fs::remove_file(directory.0.join(PREVIEW_FILE)).unwrap();
        fs::create_dir(directory.0.join(PREVIEW_FILE)).unwrap();
        assert!(store.layout_fault().wait().unwrap().is_some());
    }
