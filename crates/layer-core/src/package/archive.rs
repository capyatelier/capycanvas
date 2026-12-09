use std::{collections::{BTreeSet, HashMap}, io::{Read, Seek, SeekFrom, Write}};
use super::values::{DecodeError, DecodeResult};

pub const MIMETYPE: &[u8] = b"application/vnd.capycanvas";
pub const BRUSHES_MIMETYPE: &[u8] = b"application/vnd.capycanvas.brushes";
const LIMIT32: u64 = u32::MAX as u64;
const LIMIT16: u64 = u16::MAX as u64;
const CREDENTIAL: &str = "META-INF/content_credential.c2pa";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member { pub name: String, pub offset: u64, pub length: u64, pub compressed_length: Option<u64>, pub crc32: u32 }
#[derive(Clone, Debug)]
pub struct Directory { pub members: Vec<Member>, pub length: u64 }

pub struct InputMember<'a> { pub name: &'a str, pub length: u64, pub crc32: u32, pub input: &'a mut dyn Read }
pub trait ReadCursor {
    fn read_exact<'a>(&'a mut self,output:&'a mut [u8])->super::store_io::FileFuture<'a,()>;
}
pub struct ReadyReader<'a>(pub &'a mut dyn Read);
impl ReadCursor for ReadyReader<'_> {
    fn read_exact<'a>(&'a mut self,output:&'a mut [u8])->super::store_io::FileFuture<'a,()> {
        Box::pin(async move {self.0.read_exact(output).map_err(io)})
    }
}
pub struct CursorMember<'a> {pub name:&'a str,pub length:u64,pub crc32:u32,pub input:&'a mut dyn ReadCursor}

fn io(error: std::io::Error) -> String { format!("Package I/O failed: {error}") }
fn u16_at(bytes: &[u8], offset: usize) -> u16 { u16::from_le_bytes(bytes[offset..offset+2].try_into().unwrap()) }
fn u32_at(bytes: &[u8], offset: usize) -> u32 { u32::from_le_bytes(bytes[offset..offset+4].try_into().unwrap()) }
fn u64_at(bytes: &[u8], offset: usize) -> u64 { u64::from_le_bytes(bytes[offset..offset+8].try_into().unwrap()) }
trait Input {
    fn length(&mut self)->DecodeResult<u64>;
    async fn bytes(&mut self,offset:u64,length:usize)->DecodeResult<Vec<u8>>;
}
struct SeekInput<'a,T>(&'a mut T);
impl<T:Read+Seek> Input for SeekInput<'_,T> {
    fn length(&mut self)->DecodeResult<u64> {Ok(self.0.seek(SeekFrom::End(0))?)}
    async fn bytes(&mut self,offset:u64,length:usize)->DecodeResult<Vec<u8>> {
        self.0.seek(SeekFrom::Start(offset))?;let mut bytes=vec![0;length];self.0.read_exact(&mut bytes)?;Ok(bytes)
    }
}
struct BackingInput<'a>(&'a super::ImmutableBacking,&'a std::sync::atomic::AtomicBool);
impl Input for BackingInput<'_> {
    fn length(&mut self)->DecodeResult<u64> {Ok(self.0.byte_len())}
    async fn bytes(&mut self,mut offset:u64,length:usize)->DecodeResult<Vec<u8>> {
        let mut bytes=Vec::with_capacity(length);
        while bytes.len()<length {
            if self.1.load(std::sync::atomic::Ordering::Relaxed) {return Err("Package operation cancelled".into());}
            let chunk=self.0.wait(offset,(length-bytes.len()).min(super::MAX_RANGE_BYTES)).await.map_err(DecodeError::Io)?;
            offset+=chunk.len() as u64;bytes.extend_from_slice(&chunk);
        }Ok(bytes)
    }
}
pub fn ready<T,E>(future:impl std::future::Future<Output=Result<T,E>>)->Result<T,E> {
    let mut future=std::pin::pin!(future);
    match future.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop())) {
        std::task::Poll::Ready(result)=>result,std::task::Poll::Pending=>unreachable!("Synchronous package input is pending"),
    }
}
async fn at<const N:usize>(input:&mut impl Input,offset:u64)->DecodeResult<[u8;N]> {Ok(input.bytes(offset,N).await?.try_into().unwrap())}
fn name_valid(name: &str) -> bool {
    !name.is_empty() && name.len() <= 255 && name.bytes().all(|c| c.is_ascii_alphanumeric() || b"/._-".contains(&c))
        && name.split('/').all(|part| !matches!(part, "" | "." | ".."))
}
fn add(a: u64, b: u64) -> Result<u64, String> { a.checked_add(b).ok_or_else(|| "Package offset overflow".into()) }
fn extras(bytes: &[u8], expected: &[u64]) -> Result<(), String> {
    if expected.is_empty() { return if bytes.is_empty() { Ok(()) } else { Err("Unexpected ZIP extra field".into()) }; }
    if bytes.len() != 4 + 8 * expected.len() || u16_at(bytes, 0) != 1 || usize::from(u16_at(bytes, 2)) != expected.len() * 8
        || expected.iter().enumerate().any(|(i, value)| u64_at(bytes, 4 + 8 * i) != *value) {
        return Err("Noncanonical ZIP64 extra field".into());
    }
    Ok(())
}

impl Directory {
    pub fn read(input: &mut (impl Read + Seek), max_entries: usize, max_metadata: u64) -> DecodeResult<Self> {
        Self::read_with_mimetype(input, MIMETYPE, max_entries, max_metadata)
    }
    pub fn read_with_mimetype(input: &mut (impl Read + Seek), mimetype: &[u8], max_entries: usize, max_metadata: u64) -> DecodeResult<Self> {
        ready(Self::read_input(&mut SeekInput(input), mimetype, max_entries, max_metadata))
    }
    pub async fn read_async(backing:&super::ImmutableBacking,cancelled:&std::sync::atomic::AtomicBool,max_entries:usize,max_metadata:u64)->DecodeResult<Self> {
        Self::read_input(&mut BackingInput(backing,cancelled), MIMETYPE, max_entries, max_metadata).await
    }
    async fn read_input(input:&mut impl Input, mimetype: &[u8], max_entries:usize, max_metadata:u64)->DecodeResult<Self> {
        let length=input.length()?;
        let end_offset = length.checked_sub(22).ok_or("Incomplete ZIP end record")?;
        let end = at::<22>(input, end_offset).await?;
        if u32_at(&end, 0) != 0x06054b50 || u16_at(&end, 4) != 0 || u16_at(&end, 6) != 0 || u16_at(&end, 20) != 0 {
            return Err("Invalid terminal ZIP directory".into());
        }
        let (mut count, mut size, mut offset) = (u16_at(&end, 10) as u64, u32_at(&end, 12) as u64, u32_at(&end, 16) as u64);
        if u16_at(&end, 8) as u64 != count { return Err("Multipart ZIP directory".into()); }
        let zip64 = count == LIMIT16 || size == LIMIT32 || offset == LIMIT32;
        let directory_end = if zip64 {
            let start = end_offset.checked_sub(76).ok_or("Incomplete ZIP64 end records")?;
            let tail = at::<76>(input, start).await?;
            if u32_at(&tail, 0) != 0x06064b50 || u64_at(&tail, 4) != 44
                || u16_at(&tail, 14) != 45 || u32_at(&tail, 16) != 0 || u32_at(&tail, 20) != 0
                || u64_at(&tail, 24) != u64_at(&tail, 32) || u32_at(&tail, 56) != 0x07064b50
                || u32_at(&tail, 60) != 0 || u64_at(&tail, 64) != start || u32_at(&tail, 72) != 1 {
                return Err("Invalid ZIP64 end records".into());
            }
            let actual = [u64_at(&tail, 32), u64_at(&tail, 40), u64_at(&tail, 48)];
            for ((classic, value), limit) in [count, size, offset].into_iter().zip(actual).zip([LIMIT16, LIMIT32, LIMIT32]) {
                if classic != value.min(limit) { return Err("Conflicting ZIP64 directory".into()); }
            }
            [count, size, offset] = actual;
            start
        } else { end_offset };
        if count == 0 || add(offset, size)? != directory_end {
            return Err("Invalid ZIP directory".into());
        }
        if count > max_entries as u64 || size > max_metadata { return Err(DecodeError::Unsupported("ZIP directory exceeds admission".into())); }
        let mut members = Vec::with_capacity(count as usize);
        let mut headers = Vec::with_capacity(count as usize);
        let mut names = BTreeSet::new();
        let mut central=offset;let mut local=0;
        for _ in 0..count {
            let c=at::<46>(input,central).await?;
            if u32_at(&c,0)!=0x02014b50 {return Err("Invalid ZIP member directory".into());}
            let name_size=usize::from(u16_at(&c,28));let extra_size=usize::from(u16_at(&c,30));
            if name_size>255 {return Err(DecodeError::Unsupported("ZIP member name exceeds admission".into()));}
            if extra_size>28 || u16_at(&c,32)!=0 {return Err("Noncanonical ZIP member metadata".into());}
            let next=add(central,46+name_size as u64+extra_size as u64)?;
            if next>directory_end {return Err("ZIP member exceeds directory".into());}
            let name=input.bytes(add(central,46)?,name_size).await?;
            let name=std::str::from_utf8(&name).map_err(|_|"Non-ASCII ZIP member")?;
            let extra=input.bytes(add(central,46+name_size as u64)?,extra_size).await?;
            let mut values=[u32_at(&c,24) as u64,u32_at(&c,20) as u64,u32_at(&c,42) as u64];
            let saturated=values.iter().filter(|value|**value==LIMIT32).count();
            if saturated>0 {
                if extra.len()!=4+8*saturated || u16_at(&extra,0)!=1 || usize::from(u16_at(&extra,2))!=8*saturated {return Err("Noncanonical ZIP64 extra field".into());}
                let mut index=4;for value in &mut values {if *value==LIMIT32 {*value=u64_at(&extra,index);index+=8;}}
            }else if !extra.is_empty() {return Err("Unexpected ZIP extra field".into());}
            let [length,encoded,header]=values;
            if header!=local {return Err("Gapped or overlapping ZIP members".into());}
            let method=u16_at(&c,10);
            if !name_valid(name) || !names.insert(name.to_ascii_lowercase()) || match method {
                0=>length!=encoded,8=>name!="manifest.json" || encoded>=length,_=>true,
            } {return Err("Unsupported or ambiguous ZIP member".into());}
            if name=="manifest.json" && length>max_metadata {return Err(DecodeError::Unsupported("Package metadata exceeds limit".into()));}
            let l=at::<30>(input,header).await?;
            let data=add(header,30+u64::from(u16_at(&l,26))+u64::from(u16_at(&l,28)))?;
            headers.push((header,central));
            members.push(Member {name:name.into(),offset:data,length,compressed_length:(method==8).then_some(encoded),crc32:u32_at(&c,16)});
            local=add(data,encoded)?;central=next;
        }
        let (mut local, mut central) = (0, offset);
        for (member, (header, directory)) in members.iter().zip(headers) {
            if local != header || central != directory { return Err("Gapped or overlapping ZIP members".into()); }
            let l = at::<30>(input, local).await?;
            let c = at::<46>(input, central).await?;
            let encoded_length = member.compressed_length.unwrap_or(member.length);
            let method = if member.compressed_length.is_some() { 8 } else { 0 };
            let large = member.length >= LIMIT32 || encoded_length >= LIMIT32;
            let version = if large || header >= LIMIT32 { 45 } else { 20 };
            if u32_at(&l, 0) != 0x04034b50 || u32_at(&c, 0) != 0x02014b50
                || u16_at(&l, 4) != version || u16_at(&c, 6) != version
                || u16_at(&l, 6) != 0 || u16_at(&c, 8) != 0
                || u16_at(&l, 8) != method || u16_at(&c, 10) != method
                || l[10..14] != c[12..16] || u32_at(&l, 14) != member.crc32 || u32_at(&c, 16) != member.crc32
                || u32_at(&l, 18) as u64 != encoded_length.min(LIMIT32) || u32_at(&l, 22) as u64 != member.length.min(LIMIT32)
                || u32_at(&c, 20) as u64 != encoded_length.min(LIMIT32) || u32_at(&c, 24) as u64 != member.length.min(LIMIT32)
                || u32_at(&c, 42) as u64 != header.min(LIMIT32) || u16_at(&c, 32) != 0 || u16_at(&c, 34) != 0
                || u32_at(&c, 38) & 0x10 != 0
                || !matches!((u32_at(&c, 38) >> 16) & 0o170000, 0 | 0o100000)
                || usize::from(u16_at(&l, 26)) != member.name.len() || usize::from(u16_at(&c, 28)) != member.name.len() {
                return Err("Conflicting or noncanonical ZIP headers".into());
            }
            let mut expected = [member.length, encoded_length].into_iter().filter(|value| *value >= LIMIT32).collect::<Vec<_>>();
            for (base, fixed, name_size, extra_size, is_central) in [
                (local, 30, u16_at(&l, 26), u16_at(&l, 28), false),
                (central, 46, u16_at(&c, 28), u16_at(&c, 30), true),
            ] {
                let name=input.bytes(add(base,fixed)?,name_size as usize).await?;
                if name != member.name.as_bytes() { return Err("Conflicting ZIP member names".into()); }
                let extra=input.bytes(add(base,fixed+u64::from(name_size))?,extra_size as usize).await?;
                if is_central && header >= LIMIT32 { expected.push(header); }
                extras(&extra, &expected)?;
            }
            if member.offset != add(local, 30 + member.name.len() as u64 + u64::from(u16_at(&l, 28)))? { return Err("Conflicting ZIP data offset".into()); }
            local = add(member.offset, encoded_length)?;
            central = add(central, 46 + member.name.len() as u64 + u64::from(u16_at(&c, 30)))?;
        }
        if local != offset || central != directory_end { return Err("Conflicting ZIP member ranges".into()); }
        let directory = Self { members, length };
        let first = &directory.members[0];
        if first.name != "mimetype" || first.length != mimetype.len() as u64
            || directory.read_member_input(input,first,mimetype.len()).await? != mimetype {
            return Err("Not a Capy Canvas package".into());
        }
        if !directory.members.iter().any(|m| m.name == "manifest.json") { return Err("Missing artwork manifest".into()); }
        Ok(directory)
    }
    pub fn member(&self, name: &str) -> Option<&Member> { self.members.iter().find(|m| m.name == name) }
    pub fn read_member(&self, input: &mut (impl Read + Seek), member: &Member, limit: usize) -> DecodeResult<Vec<u8>> {
        ready(self.read_member_input(&mut SeekInput(input),member,limit))
    }
    pub async fn read_member_async(&self,backing:&super::ImmutableBacking,cancelled:&std::sync::atomic::AtomicBool,member:&Member,limit:usize)->DecodeResult<Vec<u8>> {
        self.read_member_input(&mut BackingInput(backing,cancelled),member,limit).await
    }
    async fn read_member_input(&self,input:&mut impl Input,member:&Member,limit:usize)->DecodeResult<Vec<u8>> {
        let encoded_length = member.compressed_length.unwrap_or(member.length);
        if member.length > limit as u64 || encoded_length > limit as u64 || !self.members.contains(member)
            || member.offset.checked_add(encoded_length).is_none_or(|end| end > self.length) { return Err("ZIP member exceeds read bound".into()); }
        let mut bytes=input.bytes(member.offset,encoded_length as usize).await?;
        if member.compressed_length.is_some() { bytes = inflate(&bytes, member.length as usize, false)?; }
        verify(member, crc32fast::hash(&bytes))?;
        Ok(bytes)
    }
}
pub(crate) fn inflate(bytes: &[u8], length: usize, zlib: bool) -> Result<Vec<u8>, String> {
    let mut decoded = vec![0; length.checked_add(1).ok_or("Decoded length overflow")?];
    let mut decoder = flate2::Decompress::new(zlib);
    let status = decoder.decompress(bytes, &mut decoded, flate2::FlushDecompress::Finish).map_err(|e| e.to_string())?;
    if status != flate2::Status::StreamEnd || decoder.total_in() != bytes.len() as u64 || decoder.total_out() != length as u64 {
        return Err("Invalid compressed length or stream".into());
    }
    decoded.truncate(length);
    Ok(decoded)
}

fn inflate_bounded(bytes: &[u8], expected: usize, limit: usize) -> Result<Vec<u8>, String> {
    if expected > limit {
        return Err("ZIP member exceeds read bound".into());
    }
    let mut decoder = flate2::Decompress::new(false);
    let mut out = Vec::with_capacity(expected.min(64 * 1024));
    let mut scratch = [0u8; 16 * 1024];
    let mut offset = 0usize;
    loop {
        let before_in = decoder.total_in();
        let before_out = decoder.total_out();
        let status = decoder
            .decompress(&bytes[offset..], &mut scratch, flate2::FlushDecompress::None)
            .map_err(|e| e.to_string())?;
        let consumed = (decoder.total_in() - before_in) as usize;
        let produced = (decoder.total_out() - before_out) as usize;
        offset += consumed;
        if out.len().checked_add(produced).is_none_or(|n| n > expected) {
            return Err("ZIP member exceeds declared length".into());
        }
        out.extend_from_slice(&scratch[..produced]);
        if status == flate2::Status::StreamEnd {
            break;
        }
        if consumed == 0 && produced == 0 {
            return Err("Truncated or invalid deflate stream".into());
        }
    }
    if out.len() != expected {
        return Err("Invalid compressed length or stream".into());
    }
    Ok(out)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LooseEntry {
    pub name: String,
    pub local_header_offset: u64,
    pub length: u64,
    pub compressed_length: u64,
    pub method: u16,
    pub crc32: u32,
    pub encrypted: bool,
}

#[derive(Clone, Debug)]
pub struct LooseZip {
    entries: Vec<LooseEntry>,
    by_name: HashMap<String, usize>,
    length: u64,
}

fn loose_name_valid(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 512
        && !name.starts_with('/')
        && !name.contains('\\')
        && !name.contains('\0')
        && name.split('/').all(|part| !matches!(part, "." | ".."))
}

fn parse_zip64_extra(extra: &[u8], uncomp: &mut u64, comp: &mut u64, local: &mut u64) -> Result<(), String> {
    let mut at = 0usize;
    while at + 4 <= extra.len() {
        let id = u16_at(extra, at);
        let size = usize::from(u16_at(extra, at + 2));
        let end = at.checked_add(4).and_then(|p| p.checked_add(size)).ok_or("ZIP extra overflow")?;
        if end > extra.len() {
            return Err("Truncated ZIP extra field".into());
        }
        if id == 0x0001 {
            let block = &extra[at + 4..end];
            let mut pos = 0usize;
            for slot in [uncomp, comp, local] {
                if *slot == LIMIT32 {
                    if pos + 8 > block.len() {
                        return Err("Truncated ZIP64 extra field".into());
                    }
                    *slot = u64_at(block, pos);
                    pos += 8;
                }
            }
            return Ok(());
        }
        at = end;
    }
    Err("Missing ZIP64 extra field".into())
}

impl LooseZip {
    pub fn read(input: &mut (impl Read + Seek), max_entries: usize, max_directory_bytes: u64) -> DecodeResult<Self> {
        let length = input.seek(SeekFrom::End(0))?;
        if length < 22 {
            return Err("Incomplete ZIP end record".into());
        }
        let tail_len = length.min(65_557) as usize;
        let tail_start = length - tail_len as u64;
        input.seek(SeekFrom::Start(tail_start))?;
        let mut tail = vec![0u8; tail_len];
        input.read_exact(&mut tail)?;
        let eocd_rel = (0..=tail_len - 22)
            .rev()
            .find(|&i| {
                u32_at(&tail, i) == 0x06054b50
                    && i + 22 + usize::from(u16_at(&tail, i + 20)) == tail_len
            })
            .ok_or("Missing ZIP end record")?;
        let eocd_offset = tail_start + eocd_rel as u64;
        let eocd = &tail[eocd_rel..eocd_rel + 22];
        let (disk, cd_disk) = (u16_at(eocd, 4), u16_at(eocd, 6));
        let (disk_count, mut total_count) = (u16_at(eocd, 8) as u64, u16_at(eocd, 10) as u64);
        let (mut cd_size, mut cd_offset) = (u32_at(eocd, 12) as u64, u32_at(eocd, 16) as u64);
        let need_zip64 = disk == LIMIT16 as u16
            || cd_disk == LIMIT16 as u16
            || disk_count == LIMIT16
            || total_count == LIMIT16
            || cd_size == LIMIT32
            || cd_offset == LIMIT32;
        if !need_zip64 && (disk != 0 || cd_disk != 0 || disk_count != total_count) {
            return Err("Multipart ZIP directory".into());
        }
        if eocd_offset >= 20 {
            let mut loc = [0u8; 20];
            input.seek(SeekFrom::Start(eocd_offset - 20))?;
            input.read_exact(&mut loc)?;
            if u32_at(&loc, 0) == 0x07064b50 {
                if u32_at(&loc, 4) != 0 || u32_at(&loc, 16) != 1 {
                    return Err("Multipart ZIP64 directory".into());
                }
                let z64_off = u64_at(&loc, 8);
                if add(z64_off, 56)? > eocd_offset - 20 {
                    return Err("Invalid ZIP64 end record offset".into());
                }
                let mut z64 = [0u8; 56];
                input.seek(SeekFrom::Start(z64_off))?;
                input.read_exact(&mut z64)?;
                if u32_at(&z64, 0) != 0x06064b50
                    || u32_at(&z64, 16) != 0
                    || u32_at(&z64, 20) != 0
                    || u64_at(&z64, 24) != u64_at(&z64, 32)
                {
                    return Err("Invalid ZIP64 end records".into());
                }
                total_count = u64_at(&z64, 32);
                cd_size = u64_at(&z64, 40);
                cd_offset = u64_at(&z64, 48);
            } else if need_zip64 {
                return Err("Missing ZIP64 end records".into());
            }
        } else if need_zip64 {
            return Err("Missing ZIP64 end records".into());
        }
        if total_count > max_entries as u64 || cd_size > max_directory_bytes {
            return Err(DecodeError::Unsupported("ZIP directory exceeds admission".into()));
        }
        let cd_end = add(cd_offset, cd_size)?;
        if cd_end > length {
            return Err("Invalid ZIP directory".into());
        }
        input.seek(SeekFrom::Start(cd_offset))?;
        let mut cd = vec![0u8; cd_size as usize];
        input.read_exact(&mut cd)?;
        let mut entries = Vec::with_capacity((total_count as usize).min(1024));
        let mut by_name = HashMap::with_capacity((total_count as usize).min(1024));
        let mut at = 0usize;
        for _ in 0..total_count {
            if at.checked_add(46).is_none_or(|e| e > cd.len()) || u32_at(&cd, at) != 0x02014b50 {
                return Err("Invalid ZIP member directory".into());
            }
            let flags = u16_at(&cd, at + 8);
            let method = u16_at(&cd, at + 10);
            let crc32 = u32_at(&cd, at + 16);
            let mut comp = u32_at(&cd, at + 20) as u64;
            let mut uncomp = u32_at(&cd, at + 24) as u64;
            let name_len = usize::from(u16_at(&cd, at + 28));
            let extra_len = usize::from(u16_at(&cd, at + 30));
            let comment_len = usize::from(u16_at(&cd, at + 32));
            let mut local_offset = u32_at(&cd, at + 42) as u64;
            let name_start = at + 46;
            let name_end = name_start.checked_add(name_len).ok_or("ZIP member overflow")?;
            let extra_end = name_end.checked_add(extra_len).ok_or("ZIP member overflow")?;
            let next = extra_end.checked_add(comment_len).ok_or("ZIP member overflow")?;
            if next > cd.len() {
                return Err("ZIP member exceeds directory".into());
            }
            if (uncomp == LIMIT32 || comp == LIMIT32 || local_offset == LIMIT32)
                && parse_zip64_extra(&cd[name_end..extra_end], &mut uncomp, &mut comp, &mut local_offset).is_err()
            {
                at = next;
                continue;
            }
            if let Ok(name) = std::str::from_utf8(&cd[name_start..name_end])
                && !name.ends_with('/')
                && loose_name_valid(name)
            {
                let idx = entries.len();
                entries.push(LooseEntry {
                    name: name.to_owned(),
                    local_header_offset: local_offset,
                    length: uncomp,
                    compressed_length: comp,
                    method,
                    crc32,
                    encrypted: (flags & 1) != 0,
                });
                by_name.entry(name.to_owned()).or_insert(idx);
            }
            at = next;
        }
        Ok(Self { entries, by_name, length })
    }

    pub fn entries(&self) -> &[LooseEntry] {
        &self.entries
    }

    pub fn entry_index(&self, name: &str) -> Option<usize> {
        self.by_name.get(name).copied()
    }

    pub fn entry(&self, index: usize) -> Option<&LooseEntry> {
        self.entries.get(index)
    }

    pub fn read_entry(&self, input: &mut (impl Read + Seek), index: usize, limit: usize) -> DecodeResult<Vec<u8>> {
        let entry = self.entries.get(index).ok_or("Missing ZIP member")?;
        if entry.encrypted {
            return Err("Encrypted ZIP members are not supported".into());
        }
        if !matches!(entry.method, 0 | 8) {
            return Err("Unsupported ZIP compression method".into());
        }
        if entry.method == 0 && entry.compressed_length != entry.length {
            return Err("Invalid stored ZIP member length".into());
        }
        if entry.length > limit as u64 || entry.compressed_length > limit as u64 {
            return Err("ZIP member exceeds read bound".into());
        }
        if add(entry.local_header_offset, 30)? > self.length {
            return Err("Invalid ZIP local header offset".into());
        }
        input.seek(SeekFrom::Start(entry.local_header_offset))?;
        let mut local = [0u8; 30];
        input.read_exact(&mut local)?;
        if u32_at(&local, 0) != 0x04034b50 {
            return Err("Invalid ZIP local header".into());
        }
        let header_skip = 30u64 + u64::from(u16_at(&local, 26)) + u64::from(u16_at(&local, 28));
        let data_offset = add(entry.local_header_offset, header_skip)?;
        if add(data_offset, entry.compressed_length)? > self.length {
            return Err("ZIP member exceeds archive bounds".into());
        }
        input.seek(SeekFrom::Start(data_offset))?;
        let mut raw = vec![0u8; entry.compressed_length as usize];
        input.read_exact(&mut raw)?;
        let decoded = if entry.method == 8 {
            inflate_bounded(&raw, entry.length as usize, limit)?
        } else {
            raw
        };
        if crc32fast::hash(&decoded) != entry.crc32 {
            return Err("ZIP member checksum failed".into());
        }
        Ok(decoded)
    }
}
pub fn crc32(bytes: &[u8]) -> u32 { crc32fast::hash(bytes) }
fn verify(member: &Member, crc: u32) -> Result<(), String> {
    if member.name == CREDENTIAL && member.crc32 == 0 || member.crc32 == crc { Ok(()) }
    else { Err("ZIP member checksum failed".into()) }
}
fn word(out: &mut Vec<u8>, value: u16) { out.extend(value.to_le_bytes()); }
fn dword(out: &mut Vec<u8>, value: u32) { out.extend(value.to_le_bytes()); }
fn qword(out: &mut Vec<u8>, value: u64) { out.extend(value.to_le_bytes()); }
fn extra(values: &[u64]) -> Vec<u8> {
    let mut out = Vec::new();
    if !values.is_empty() { word(&mut out, 1); word(&mut out, (values.len() * 8) as u16); for value in values { qword(&mut out, *value); } }
    out
}
fn headers(name: &str, length: u64, compressed_length: Option<u64>, crc: u32, offset: u64) -> (Vec<u8>, Vec<u8>) {
    let encoded_length = compressed_length.unwrap_or(length);
    let sizes = [length, encoded_length].into_iter().filter(|value| *value >= LIMIT32).collect::<Vec<_>>();
    let local_extra = extra(&sizes);
    let mut all = sizes;
    if offset >= LIMIT32 { all.push(offset); }
    let central_extra = extra(&all);
    let version = if length >= LIMIT32 || encoded_length >= LIMIT32 || offset >= LIMIT32 { 45 } else { 20 };
    let mut common = Vec::new();
    for value in [version, 0, if compressed_length.is_some() { 8 } else { 0 }, 0, 0] { word(&mut common, value); }
    for value in [crc, encoded_length.min(LIMIT32) as u32, length.min(LIMIT32) as u32] { dword(&mut common, value); }
    word(&mut common, name.len() as u16);
    let mut local = Vec::new(); dword(&mut local, 0x04034b50); local.extend(&common); word(&mut local, local_extra.len() as u16);
    local.extend(name.as_bytes()); local.extend(local_extra);
    let mut central = Vec::new(); dword(&mut central, 0x02014b50); word(&mut central, version); central.extend(common);
    word(&mut central, central_extra.len() as u16);
    for value in [0, 0, 0] { word(&mut central, value); }
    dword(&mut central, 0); dword(&mut central, offset.min(LIMIT32) as u32);
    central.extend(name.as_bytes()); central.extend(central_extra);
    (local, central)
}
fn tail(count: u64, size: u64, offset: u64, large_member: bool) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    if large_member || count >= LIMIT16 || size >= LIMIT32 || offset >= LIMIT32 {
        dword(&mut out, 0x06064b50); qword(&mut out, 44);
        word(&mut out, 45); word(&mut out, 45); dword(&mut out, 0); dword(&mut out, 0);
        for value in [count, count, size, offset] { qword(&mut out, value); }
        dword(&mut out, 0x07064b50); dword(&mut out, 0); qword(&mut out, add(offset, size)?); dword(&mut out, 1);
    }
    dword(&mut out, 0x06054b50); word(&mut out, 0); word(&mut out, 0);
    word(&mut out, count.min(LIMIT16) as u16); word(&mut out, count.min(LIMIT16) as u16);
    dword(&mut out, size.min(LIMIT32) as u32); dword(&mut out, offset.min(LIMIT32) as u32); word(&mut out, 0);
    Ok(out)
}

pub fn write_archive(output: &mut impl Write, members: &mut [InputMember<'_>], max_metadata: usize) -> Result<(), String> {
    let metadata=members.iter().map(|member|(member.name,member.length,member.crc32)).collect::<Vec<_>>();
    let mut readers=members.iter_mut().map(|member|ReadyReader(&mut *member.input)).collect::<Vec<_>>();
    let mut cursors=readers.iter_mut().zip(metadata).map(|(input,(name,length,crc32))|CursorMember {name,length,crc32,input:input as &mut dyn ReadCursor}).collect::<Vec<_>>();
    ready(write_archive_async(output,&mut cursors,max_metadata))
}
pub async fn write_archive_async(output:&mut impl Write,members:&mut [CursorMember<'_>],max_metadata:usize)->Result<(),String> {
    let mut names = BTreeSet::new();
    let mut directory = Vec::new();
    let mut offset = 0;
    let mut large = false;
    let mut buffer = vec![0; 64 * 1024];
    for member in members.iter_mut() {
        if !name_valid(member.name) || !names.insert(member.name.to_ascii_lowercase()) { return Err("Invalid or duplicate ZIP name".into()); }
        let manifest = if member.name == "manifest.json" {
            if member.length > max_metadata as u64 { return Err("Artwork metadata exceeds package limit".into()); }
            let mut raw = Vec::with_capacity(member.length as usize);
            let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            let mut remaining = member.length;
            while remaining != 0 {
                let count = remaining.min(buffer.len() as u64) as usize;
                member.input.read_exact(&mut buffer[..count]).await?;
                raw.extend_from_slice(&buffer[..count]);
                encoder.write_all(&buffer[..count]).map_err(io)?;
                remaining -= count as u64;
            }
            if crc32fast::hash(&raw) != member.crc32 { return Err("ZIP member checksum failed".into()); }
            let encoded = encoder.finish().map_err(io)?;
            Some(if encoded.len() < raw.len() { (encoded, true) } else { (raw, false) })
        } else { None };
        let compressed_length = manifest.as_ref().and_then(|(bytes, compressed)| compressed.then_some(bytes.len() as u64));
        let encoded_length = compressed_length.unwrap_or(member.length);
        let mut encoded = std::io::Cursor::new(manifest.as_ref().map(|(bytes, _)| bytes.as_slice()).unwrap_or_default());
        let mut encoded=ReadyReader(&mut encoded);
        let input:&mut dyn ReadCursor=if manifest.is_some() {&mut encoded}else {member.input};
        let (local, central) = headers(member.name, member.length, compressed_length, member.crc32, offset);
        if central.len() > max_metadata.saturating_sub(directory.len()) { return Err("ZIP directory exceeds memory bound".into()); }
        directory.extend(central);
        large |= member.length >= LIMIT32 || offset >= LIMIT32;
        output.write_all(&local).map_err(io)?;
        offset = add(add(offset, local.len() as u64)?, encoded_length)?;
        let mut remaining = encoded_length;
        let mut crc = crc32fast::Hasher::new();
        while remaining != 0 {
            let count = remaining.min(buffer.len() as u64) as usize;
            input.read_exact(&mut buffer[..count]).await?;
            crc.update(&buffer[..count]); output.write_all(&buffer[..count]).map_err(io)?;
            remaining -= count as u64;
        }
        if compressed_length.is_none() && crc.finalize() != member.crc32 && !(member.name == CREDENTIAL && member.crc32 == 0) {
            return Err("ZIP member checksum failed".into());
        }
    }
    output.write_all(&directory).map_err(io)?;
    output.write_all(&tail(members.len() as u64, directory.len() as u64, offset, large)?).map_err(io)?;
    output.flush().map_err(io)
}

#[cfg(test)]
mod tests;
