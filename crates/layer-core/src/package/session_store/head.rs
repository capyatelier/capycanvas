use super::{Head,parse_head};
use crate::package::store_io::{FileAccess,FileTransport};

pub(super) const SLOT_BYTES:usize=2048;
const HEADER_BYTES:usize=24;
const MAGIC:&[u8;8]=b"CAPYSH01";
const NAMES:[&str;2]=["head.0","head.1"];
pub(super) struct PublishedHead {pub sequence:u64,pub head:Head,pub paired:bool}
pub(super) enum HeadRead {Ready(Option<Head>,u64),Corrupt(String)}

fn checksum(bytes:&[u8])->u32 {
    let mut checksum=crc32fast::Hasher::new();checksum.update(&bytes[8..20]);checksum.update(&bytes[HEADER_BYTES..]);checksum.finalize()
}
fn decode(bytes:&[u8],slot:usize)->Result<PublishedHead,String> {
    if bytes.len()!=SLOT_BYTES || &bytes[..8]!=MAGIC {return Err("Invalid drawing head slot".into());}
    let sequence=u64::from_le_bytes(bytes[8..16].try_into().unwrap());
    let length=u32::from_le_bytes(bytes[16..20].try_into().unwrap()) as usize;
    let expected=u32::from_le_bytes(bytes[20..24].try_into().unwrap());
    if sequence==0 || sequence%2!=slot as u64 || length>SLOT_BYTES-HEADER_BYTES || checksum(bytes)!=expected {return Err("Drawing head slot checksum failed".into());}
    Ok(PublishedHead {sequence,head:parse_head(&bytes[HEADER_BYTES..HEADER_BYTES+length])?,paired:false})
}
fn encode(sequence:u64,head:&Head)->Result<Vec<u8>,String> {
    let body=serde_json::to_vec(head).map_err(|error|error.to_string())?;
    if body.len()>SLOT_BYTES-HEADER_BYTES {return Err("Drawing head exceeds its slot".into());}
    let mut bytes=vec![0;SLOT_BYTES];bytes[..8].copy_from_slice(MAGIC);bytes[8..16].copy_from_slice(&sequence.to_le_bytes());
    bytes[16..20].copy_from_slice(&(body.len() as u32).to_le_bytes());bytes[HEADER_BYTES..HEADER_BYTES+body.len()].copy_from_slice(&body);
    let crc=checksum(&bytes);bytes[20..24].copy_from_slice(&crc.to_le_bytes());Ok(bytes)
}
async fn read_raw(io:&dyn FileTransport)->Result<(Option<PublishedHead>,Option<String>,usize),String> {
    let entries=io.list("").await?;let (mut slots,mut failure,mut count)=([None::<PublishedHead>,None::<PublishedHead>],None,0);
    for (slot,name) in NAMES.into_iter().enumerate() {
        if !entries.iter().any(|entry|entry.name==name) {continue;}
        count+=1;let file=io.open(name,FileAccess::Read).await?;
        let decoded=if file.len().await?==SLOT_BYTES as u64 {decode(&file.read_at(0,SLOT_BYTES).await?,slot)}else {Err("Incomplete drawing head slot".into())};
        match decoded {Ok(head)=>slots[slot]=Some(head),Err(error)=>failure=Some(error)}
    }
    let paired=matches!(&slots,[Some(a),Some(b)] if a.head==b.head);
    let latest=slots.into_iter().flatten().max_by_key(|head|head.sequence).map(|head|PublishedHead {paired,..head});
    Ok((latest,failure,count))
}
pub(super) async fn read(io:&dyn FileTransport)->Result<Option<PublishedHead>,String> {
    match read_raw(io).await? {(Some(head),_,_)=>Ok(Some(head)),(None,Some(error),_)=>Err(error),(None,None,_)=>Ok(None)}
}
pub(super) async fn read_or_legacy_checked(io:&dyn FileTransport)->Result<HeadRead,String> {
    match read_raw(io).await? {
        (Some(published),_,_)=>Ok(HeadRead::Ready(Some(published.head),published.sequence)),
        (None,failure,count) if count<=1=>{
            let entries=io.list("").await?;
            let Some(entry)=entries.iter().find(|entry|entry.name=="head.json") else {
                return Ok(failure.map_or(HeadRead::Ready(None,0),HeadRead::Corrupt));
            };
            if entry.directory {return Err("Drawing store member is a directory".into());}
            let file=io.open("head.json",FileAccess::Read).await?;
            if file.len().await?>1024 {return Ok(HeadRead::Corrupt("Drawing head exceeds its limit".into()));}
            let bytes=super::io::read_file(&*file,1024).await?;
            Ok(match parse_head(&bytes) {Ok(head)=>HeadRead::Ready(Some(head),0),Err(error)=>HeadRead::Corrupt(error)})
        },
        (None,Some(error),_)=>Ok(HeadRead::Corrupt(error)),
        (None,None,_)=>Ok(HeadRead::Ready(None,0)),
    }
}
pub(super) async fn read_or_legacy(io:&dyn FileTransport)->Result<(Option<Head>,u64),String> {
    match read_or_legacy_checked(io).await? {HeadRead::Ready(head,sequence)=>Ok((head,sequence)),HeadRead::Corrupt(error)=>Err(error)}
}
pub(super) async fn flush(io:&dyn FileTransport,sequence:u64)->Result<(),String> {
    io.open(NAMES[(sequence%2) as usize],FileAccess::Write).await?.flush().await
}
pub(super) async fn unfinished(io:&dyn FileTransport)->Result<bool,String> {
    let alone=!super::io::marker(io,NAMES[1]).await?;
    Ok(alone && super::io::read_optional(io,NAMES[0],SLOT_BYTES as u64).await?.is_some_and(|bytes|decode(&bytes,0).is_err()))
}
pub(super) async fn pair(io:&dyn FileTransport,previous:u64,head:&Head)->Result<u64,String> {
    let first=publish(io,previous,head).await?;publish(io,first,head).await
}
pub(super) async fn publish(io:&dyn FileTransport,previous:u64,head:&Head)->Result<u64,String> {
    let sequence=previous.checked_add(1).ok_or("Drawing head sequence exhausted")?;
    let name=NAMES[(sequence%2) as usize];let bytes=encode(sequence,head)?;
    let existing=io.list("").await?.iter().any(|entry|entry.name==name);
    let file=io.open(name,if existing {FileAccess::Write}else {FileAccess::Create}).await?;
    let result=async {file.write_at(0,&bytes).await?;file.flush().await}.await;
    if let Err(error)=result {
        if !existing {
            let incomplete=match file.len().await {
                Ok(length) if length!=SLOT_BYTES as u64=>true,
                Ok(_)=>file.read_at(0,SLOT_BYTES).await.is_ok_and(|bytes|decode(&bytes,(sequence%2) as usize).is_err()),
                Err(_)=>false,
            };
            drop(file);
            if incomplete {super::super::storage_budget::remove(io,name).await.map_err(|cleanup|format!("{error}; {cleanup}"))?;}
        }
        return Err(error);
    }
    Ok(sequence)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::session_store::Generation;
    #[test]
    fn a_torn_slot_preserves_the_other_sequenced_head() {
        let head=Head {current:Generation::new(crate::PortableId::random(),b"generation"),previous:None,mark:None};
        let old=encode(1,&head).unwrap();let current=encode(2,&head).unwrap();
        assert_eq!(decode(&old,1).unwrap().sequence,1);assert_eq!(decode(&current,0).unwrap().sequence,2);
        assert!(decode(&current,1).is_err());
        for length in 0..SLOT_BYTES {assert!(decode(&current[..length],0).is_err());}
        for offset in [0,8,16,20,HEADER_BYTES,SLOT_BYTES-1] {
            let mut torn=current.clone();torn[offset]^=1;assert!(decode(&torn,0).is_err());
            assert!(decode(&old,1).unwrap().head==head);
        }
    }
}
