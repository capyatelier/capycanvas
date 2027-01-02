use super::*;
use crate::package::store_io::{FileAccess,FileTransport};

pub struct MetadataStore {io:Arc<dyn FileTransport>,limit:u64,confirmed:AtomicU64}
#[derive(Default)]
pub struct MetadataSnapshot {pub slots:[Option<Vec<u8>>;2],pub set_aside:bool,pub generations:BTreeMap<String,Vec<u8>>}
impl MetadataSnapshot {
    pub fn contents(&self)->Option<Vec<&[u8]>> {
        if self.set_aside {return None;}
        head::generations([self.slots[0].as_deref(),self.slots[1].as_deref()])?.into_iter().map(|generation| {
            let bytes=self.generations.get(&format!("{}.json",generation.id))?;
            (Generation::new(generation.id,bytes)==generation).then_some(bytes.as_slice())
        }).collect()
    }
}
impl MetadataStore {
    pub fn new(io:Arc<dyn FileTransport>,limit:u64)->Self {Self {io,limit,confirmed:AtomicU64::new(0)}}
    async fn published(&self)->Result<Option<head::PublishedHead>,String> {
        match head::read(&*self.io).await {Err(_) if head::unfinished(&*self.io).await?=>Ok(None),published=>published}
    }
    pub async fn generation_id(&self)->Result<Option<PortableId>,String> {
        let Some(published)=self.published().await? else {return Ok(None);};
        self.generation(&published.head.current).await?;Ok(Some(published.head.current.id))
    }
    async fn generation(&self,generation:&Generation)->Result<Vec<u8>,String> {
        let file=self.io.open(&format!("generations/{}.json",generation.id),FileAccess::Read).await?;
        let bytes=io::read_file(&*file,self.limit).await?;
        if Generation::new(generation.id,&bytes)!=*generation {return Err("Saved session metadata checksum failed".into());}Ok(bytes)
    }
    pub async fn read(&self)->Result<Option<Vec<u8>>,String> {
        if self.is_set_aside().await? {return Err("The saved list was set aside".into());}
        let Some(published)=self.published().await? else {return Ok(None);};
        self.generation(&published.head.current).await.map(Some)
    }
    pub async fn is_set_aside(&self)->Result<bool,String> {io::marker(&*self.io,".damaged").await}
    pub async fn set_aside(&self)->Result<(),String> {
        if self.is_set_aside().await? {return Ok(());}
        io::create(&*self.io,".damaged",b"",&AtomicBool::new(false)).await
    }
    pub async fn discard_set_aside(&self)->Result<(),String> {
        if !self.is_set_aside().await? {return Err("The saved list is still in use".into());}
        io::clean(&*self.io,"generations",&BTreeSet::new(),".json").await?;
        for name in ["head.0","head.1",".damaged"] {crate::package::storage_budget::remove(&*self.io,name).await?;}
        Ok(())
    }
    pub async fn confirm(&self)->Result<(),String> {
        let Some(published)=self.published().await? else {return Ok(());};
        self.generation(&published.head.current).await?;
        if !published.paired {
            let sequence=head::pair(&*self.io,published.sequence-1,&published.head).await?;
            self.confirmed.store(sequence,Ordering::Release);
        }Ok(())
    }
    pub async fn publish(&self,bytes:&[u8])->Result<(),String> {
        if bytes.len() as u64>self.limit {return Err("Saved session is too large".into());}
        let confirmed=self.confirmed.swap(0,Ordering::AcqRel);let (mut sequence,mut previous)=(1,None);
        if let Some(published)=self.published().await? {
            let current=self.generation(&published.head.current).await?;sequence=published.sequence;
            if sequence!=confirmed {sequence=head::pair(&*self.io,sequence-1,&published.head).await?;}
            if current==bytes {self.confirmed.store(sequence,Ordering::Release);return Ok(());}
            previous=Some(published.head.current);
        }
        let generation=PortableId::random();let cancelled=AtomicBool::new(false);const HEADS:u64=2*head::SLOT_BYTES as u64;
        let mut reservation=crate::package::storage_budget::reserve(&*self.io,bytes.len() as u64+HEADS).await?;
        let created=io::create(&*self.io,&format!("generations/{generation}.json"),bytes,&cancelled).await;
        reservation.written(bytes.len() as u64)?;created?;
        let head=Head {current:Generation::new(generation,bytes),previous,mark:None};
        let published=head::pair(&*self.io,sequence,&head).await;reservation.written(HEADS)?;let sequence=published?;
        let retained=std::iter::once(head.current.id).chain(head.previous.map(|generation|generation.id)).collect();
        io::clean(&*self.io,"generations",&retained,".json").await?;
        self.confirmed.store(sequence,Ordering::Release);Ok(())
    }
}

#[cfg(all(test,not(target_arch="wasm32")))]
pub(super) mod tests {
    use super::*;
    use crate::{package::{storage_budget::{StorageBudget,StorageFacts},store_io::{DirectoryEntry,FileFuture,Removal,StoreFile}},tile_io::{RangeReader,ReadCompletion}};
    #[test]
    fn metadata_publication_reuses_clean_bytes_and_never_resurrects_an_older_index() {
        let root=std::env::temp_dir().join(format!("capy-metadata-{}",PortableId::random()));
        let io=Arc::new(crate::package::store_io::NativeTransport::new(root.clone()));
        let store=MetadataStore::new(io.clone(),1024);
        pollster::block_on(async {
            assert!(store.read().await.unwrap().is_none());
            store.publish(b"first").await.unwrap();let first=head::read(&*io).await.unwrap().unwrap();
            store.publish(b"first").await.unwrap();assert_eq!(head::read(&*io).await.unwrap().unwrap().sequence,first.sequence);
            store.publish(b"second").await.unwrap();let second=head::read(&*io).await.unwrap().unwrap();
            let file=io.open(&format!("generations/{}.json",second.head.current.id),FileAccess::Write).await.unwrap();
            file.write_at(0,b"broken").await.unwrap();file.flush().await.unwrap();
            assert!(store.read().await.is_err());assert!(store.publish(b"third").await.is_err());
            let current=head::read(&*io).await.unwrap().unwrap();assert_eq!(current.sequence,second.sequence);
            assert_eq!(current.head.current.id,second.head.current.id);assert_eq!(current.head.previous.unwrap().id,first.head.current.id);
            assert!(store.publish(&[0;1025]).await.is_err());
        });
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn a_set_aside_index_is_never_taken_for_an_absent_one_and_keeps_its_bytes() {
        let root=std::env::temp_dir().join(format!("capy-metadata-{}",PortableId::random()));
        let io=Arc::new(crate::package::store_io::NativeTransport::new(root.clone()));
        let store=MetadataStore::new(io.clone(),1024);
        let name=pollster::block_on(async {
            store.publish(b"index").await.unwrap();
            let name=format!("generations/{}.json",head::read(&*io).await.unwrap().unwrap().head.current.id);
            let file=io.open(&name,FileAccess::Write).await.unwrap();file.write_at(0,b"broken").await.unwrap();file.flush().await.unwrap();
            assert!(store.read().await.is_err() && !store.is_set_aside().await.unwrap());
            for _ in 0..3 {
                store.set_aside().await.unwrap();assert!(store.is_set_aside().await.unwrap());
                assert!(store.read().await.is_err() && store.publish(b"next").await.is_err());
            }
            name
        });
        assert_eq!(std::fs::read(root.join(name)).unwrap(),b"broken");
        std::fs::remove_dir_all(root).unwrap();
    }
    #[derive(Clone,Copy,Debug,PartialEq)]
    pub(in super::super) enum Fault {Fail,Half,Cut}
    #[derive(Clone,Copy,Debug)]
    pub(in super::super) enum Unflushed {Lost,Torn,Kept}
    #[derive(Clone,Default)]
    pub(in super::super) struct Member {pub(in super::super) visible:Vec<u8>,pub(in super::super) durable:Option<Vec<u8>>,pub(in super::super) dirty:bool}
    #[derive(Clone,Default)]
    pub(in super::super) struct Disk {pub(in super::super) files:BTreeMap<String,Member>,pub(in super::super) writes:usize,pub(in super::super) flushes:usize,pub(in super::super) head_flushes:usize,pub(in super::super) faults:Vec<(usize,Fault)>,pub(in super::super) off:bool,pub(in super::super) unreadable:Option<&'static str>,pub(in super::super) fail_next_head_flush:bool,pub(in super::super) fail_next_head_write:Option<Fault>}
    #[derive(Clone,Default)]
    pub(in super::super) struct Memory(pub(in super::super) Arc<Mutex<Disk>>);
    struct MemoryFile {disk:Memory,name:String}
    fn half(length:usize)->usize {(length/2).min(100)}
    impl Disk {
        fn fault(&mut self)->Result<Option<Fault>,String> {
            if self.off {return Err("The power is off".into());}
            self.writes+=1;let fault=self.faults.iter().find(|(at,_)|*at==self.writes).map(|(_,fault)|*fault);
            self.off=fault==Some(Fault::Cut);Ok(fault)
        }
    }
    impl Memory {
        pub(in super::super) fn copy(&self)->Self {Self(Arc::new(Mutex::new(self.0.lock().unwrap().clone())))}
        fn store(&self)->MetadataStore {MetadataStore::new(Arc::new(self.clone()),1024)}
        fn read(&self)->Result<Option<Vec<u8>>,String> {pollster::block_on(self.store().read())}
        fn damage(&self,name:&str,change:impl FnOnce(Vec<u8>)->Option<Vec<u8>>) {
            let mut disk=self.0.lock().unwrap();let bytes=disk.files.remove(name).map_or_else(Vec::new,|member|member.visible);
            if let Some(bytes)=change(bytes) {disk.files.insert(name.into(),Member {durable:Some(bytes.clone()),visible:bytes,dirty:false});}
        }
        fn assert_either_head_reads(&self,names:&[u8]) {
            for lost in ["head.0","head.1"] {let disk=self.copy();disk.damage(lost,|_|None);assert_eq!(disk.read(),Ok(Some(names.to_vec())),"without {lost}");}
        }
        pub(in super::super) fn restart(&self,unflushed:Unflushed) {
            let mut disk=self.0.lock().unwrap();
            for member in disk.files.values_mut().filter(|member|member.durable.as_ref()!=Some(&member.visible)) {
                match unflushed {
                    Unflushed::Lost=>{},Unflushed::Kept=>member.durable=Some(member.visible.clone()),
                    Unflushed::Torn=>{let end=half(member.visible.len());let torn=member.durable.get_or_insert_default();torn.resize(torn.len().max(end),0);torn[..end].copy_from_slice(&member.visible[..end]);},
                }
            }
            disk.files.retain(|_,member|member.durable.is_some());
            for member in disk.files.values_mut() {member.visible=member.durable.clone().unwrap();member.dirty=false;}
            disk.faults.clear();disk.off=false;disk.fail_next_head_flush=false;disk.fail_next_head_write=None;
        }
    }
    impl RangeReader for MemoryFile {
        fn read(&self,offset:u64,length:usize,crc:Option<u32>,completion:ReadCompletion) {
            let disk=self.disk.0.lock().unwrap();
            let result=disk.files.get(&self.name)
                .and_then(|member|member.visible.get(offset as usize..offset as usize+length))
                .ok_or_else(||"Incomplete read".to_string())
                .and_then(|bytes|{crate::tile_io::verify_crc(bytes,crc)?;Ok(Arc::<[u8]>::from(bytes))});
            drop(disk);completion.complete(result);
        }
    }
    impl StoreFile for MemoryFile {
        fn len(&self)->FileFuture<'_,u64> {Box::pin(async {Ok(self.disk.0.lock().unwrap().files[&self.name].visible.len() as u64)})}
        fn read_at(&self,offset:u64,length:usize)->FileFuture<'_,Arc<[u8]>> {Box::pin(async move {
            let disk=self.disk.0.lock().unwrap();if disk.unreadable==Some(self.name.as_str()) {return Err("The file can't be read".into());}
            disk.files[&self.name].visible.get(offset as usize..offset as usize+length).map(Arc::from).ok_or_else(||"Incomplete read".into())
        })}
        fn write_at<'a>(&'a self,offset:u64,bytes:&'a [u8])->FileFuture<'a,()> {Box::pin(async move {
            let mut disk=self.disk.0.lock().unwrap();
            let fault=if self.name.starts_with("head.") && let Some(fault)=disk.fail_next_head_write.take() {Some(fault)}else {disk.fault()?};
            let bytes=match fault {None=>bytes,Some(Fault::Fail)=>&[],Some(_)=>&bytes[..half(bytes.len())]};
            let member=disk.files.get_mut(&self.name).unwrap();let end=offset as usize+bytes.len();
            if member.visible.len()<end {member.visible.resize(end,0);}
            member.visible[offset as usize..end].copy_from_slice(bytes);member.dirty|=!bytes.is_empty();
            fault.map_or(Ok(()),|_|Err("The write failed".into()))
        })}
        fn flush(&self)->FileFuture<'_,()> {Box::pin(async {
            let mut disk=self.disk.0.lock().unwrap();
            let is_head=self.name.starts_with("head.");
            disk.flushes+=1;
            if is_head {disk.head_flushes+=1;}
            let fault=if is_head && std::mem::take(&mut disk.fail_next_head_flush) {Some(Fault::Fail)}else {disk.fault()?};
            let member=disk.files.get_mut(&self.name).unwrap();
            if fault.is_none() && std::mem::take(&mut member.dirty) {member.durable=Some(member.visible.clone());}
            fault.map_or(Ok(()),|_|Err("The flush failed".into()))
        })}
    }
    impl FileTransport for Memory {
        fn storage_facts(&self)->FileFuture<'_,StorageFacts> {Box::pin(async {Ok(StorageFacts {scope:"metadata-memory".into(),available_bytes:Some(1<<40),epoch:StorageBudget::process().sample_epoch()})})}
        fn open<'a>(&'a self,name:&'a str,access:FileAccess)->FileFuture<'a,Arc<dyn StoreFile>> {Box::pin(async move {
            let mut disk=self.0.lock().unwrap();
            if disk.off || disk.files.contains_key(name)==(access==FileAccess::Create) {return Err("The file can't be opened".into());}
            disk.files.entry(name.into()).or_default();Ok(Arc::new(MemoryFile {disk:self.clone(),name:name.into()}) as Arc<dyn StoreFile>)
        })}
        fn list<'a>(&'a self,directory:&'a str)->FileFuture<'a,Vec<DirectoryEntry>> {Box::pin(async move {
            let disk=self.0.lock().unwrap();if disk.off {return Err("The power is off".into());}
            Ok(disk.files.keys().filter_map(|name|{let (parent,leaf)=name.rsplit_once('/').unwrap_or(("",name));(parent==directory).then(||DirectoryEntry {name:leaf.into(),directory:false})}).collect())
        })}
        fn remove<'a>(&'a self,name:&'a str)->FileFuture<'a,Removal> {Box::pin(async move {
            let mut disk=self.0.lock().unwrap();if disk.off || disk.unreadable==Some(name) {return Err("The file can't be removed".into());}
            disk.files.remove(name);Ok(Removal {scope:"metadata-memory".into(),bytes:0})
        })}
    }
    fn add(store:&MetadataStore,name:u8)->Result<(),String> {
        pollster::block_on(async {let mut names=store.read().await?.unwrap_or_default();if !names.contains(&name) {names.push(name);}store.publish(&names).await})
    }
    fn released(names:&[u8])->Memory {
        let disk=Memory::default();let mut previous=None;
        for count in 1..=names.len() {
            let (id,bytes)=(PortableId::random(),&names[..count]);let head=Head {current:Generation::new(id,bytes),previous:previous.take(),mark:None};
            pollster::block_on(async {io::create(&disk,&format!("generations/{id}.json"),bytes,&AtomicBool::new(false)).await?;head::publish(&disk,count as u64-1,&head).await}).unwrap();
            previous=Some(head.current);
        }disk
    }
    #[test]
    fn no_failed_write_followed_by_a_power_cut_forgets_an_acknowledged_name() {
        #[derive(Clone,Copy,Debug)] enum After {TryAgain,Reopen,GoOn}
        let start=|before:&[u8]|{let disk=released(before);disk.0.lock().unwrap().writes=0;disk};
        for before in [b"".as_slice(),b"ab"] {for after in [After::TryAgain,After::Reopen,After::GoOn] {
            let run=|faults:Vec<(usize,Fault)>| {
                let disk=start(before);disk.0.lock().unwrap().faults=faults;let mut named=before.to_vec();let mut store=disk.store();
                for name in *b"cde" {
                    let mut added=add(&store,name);
                    if matches!(after,After::Reopen) {store=disk.store();}
                    if added.is_err() && !matches!(after,After::GoOn) {added=add(&store,name);}
                    if added.is_ok() {named.push(name);}
                }(disk,named)
            };
            let count=|faults|run(faults).0.0.lock().unwrap().writes;
            for first in 1..=count(Vec::new()) {for fault in [Fault::Fail,Fault::Half] {for cut in first+1..=count(vec![(first,fault)])+1 {
                let faults=vec![(first,fault),(cut,Fault::Cut)];let (stopped,named)=run(faults.clone());
                for unflushed in [Unflushed::Lost,Unflushed::Torn,Unflushed::Kept] {
                    let case=format!("before {before:?} {after:?} {faults:?} {unflushed:?}, acknowledged {named:?}");
                    let disk=stopped.copy();disk.restart(unflushed);
                    let names=disk.read().unwrap_or_else(|error|panic!("{case}: {error}")).unwrap_or_default();
                    assert!(named.iter().all(|name|names.contains(name)),"{case}: {names:?}");
                    add(&disk.store(),b'z').unwrap_or_else(|error|panic!("{case}: {error}"));disk.restart(Unflushed::Lost);
                    let next=disk.read().unwrap().unwrap();assert!(names.iter().chain(b"z").all(|name|next.contains(name)),"{case}: {next:?}");
                }
            }}}
        }}
    }
    #[test]
    fn either_head_may_be_lost_and_the_next_publication_replaces_it() {
        type Damage=fn(Vec<u8>)->Option<Vec<u8>>;
        let changes:[Damage;3]=[|mut bytes|{bytes.truncate(100);Some(bytes)},|bytes|Some(vec![0;bytes.len()]),|_|None];
        for before in [b"".as_slice(),b"ab"] {for count in 1..=3 {for lost in ["head.0","head.1"] {for change in changes {
            let disk=released(before);let names=[before,&b"cde"[..count]].concat();
            for name in &names[before.len()..] {add(&disk.store(),*name).unwrap();}
            disk.damage(lost,change);assert_eq!(disk.read(),Ok(Some(names.clone())),"{lost} after {count}");
            add(&disk.store(),b'z').unwrap();
            disk.assert_either_head_reads(&[names.as_slice(),b"z"].concat());
        }}}}
    }
    #[test]
    fn publishing_the_same_list_after_a_failed_change_leaves_two_whole_heads() {
        for fault in [Fault::Fail,Fault::Half] {for at in 1..=6 {
            let disk=released(b"");let store=disk.store();add(&store,b'a').unwrap();
            {let mut disk=disk.0.lock().unwrap();disk.writes=0;disk.faults=vec![(at,fault)];}
            assert!(add(&store,b'b').is_err(),"write {at}");
            let names=disk.read().unwrap().unwrap();pollster::block_on(store.publish(&names)).unwrap();
            disk.assert_either_head_reads(&names);
        }}
    }
    #[test]
    fn a_list_that_cannot_be_read_for_a_moment_is_never_taken_for_the_one_before_it() {
        let disk=released(b"ab");disk.0.lock().unwrap().unreadable=Some("head.0");
        let (read,added)=(disk.read(),add(&disk.store(),b'c'));
        disk.0.lock().unwrap().unreadable=None;assert_eq!(disk.read(),Ok(Some(b"ab".to_vec())));
        assert!(read.is_err() && added.is_err());
    }
    #[test]
    fn a_set_aside_list_stays_set_aside_until_all_of_it_is_gone() {
        let disk=released(b"ab");let store=disk.store();
        pollster::block_on(async {
            assert!(store.discard_set_aside().await.is_err());assert_eq!(disk.read(),Ok(Some(b"ab".to_vec())),"a list in use is kept");
            store.set_aside().await.unwrap();
            for refused in ["head.0","head.1",".damaged"] {
                disk.0.lock().unwrap().unreadable=Some(refused);assert!(store.discard_set_aside().await.is_err(),"{refused}");
                disk.0.lock().unwrap().unreadable=None;assert!(store.is_set_aside().await.unwrap(),"{refused}");
            }
            store.discard_set_aside().await.unwrap();assert!(disk.0.lock().unwrap().files.is_empty());
            add(&store,b'c').unwrap();assert_eq!(disk.read(),Ok(Some(b"c".to_vec())));
        });
    }
    #[test]
    fn only_a_first_publication_cut_off_inside_its_head_reads_as_absent() {
        let broken=|slot:&str,length|{let disk=Memory::default();disk.damage(slot,|_|Some(vec![0;length]));disk};
        for length in [0,100,head::SLOT_BYTES] {
            let disk=broken("head.0",length);assert_eq!(disk.read(),Ok(None));
            disk.0.lock().unwrap().unreadable=(length>0).then_some("head.0");assert_eq!(disk.read().is_err(),length>0,"a failed read proves nothing");
            disk.0.lock().unwrap().unreadable=None;add(&disk.store(),b'a').unwrap();assert_eq!(disk.read(),Ok(Some(b"a".to_vec())));
            let disk=broken("head.1",length);assert!(disk.read().is_err() && add(&disk.store(),b'a').is_err());
        }
        let disk=released(b"ab");for slot in ["head.0","head.1"] {disk.damage(slot,|bytes|Some(vec![0;bytes.len()]));}
        assert!(disk.read().is_err() && add(&disk.store(),b'c').is_err(),"a list whose heads are both broken is not empty");
    }
}
