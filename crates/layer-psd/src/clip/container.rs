use crate::{error::PsdImportError, limits::check_cancelled};
use psd_format::{PsdError, ReadAt};
use std::{
    collections::HashMap,
    io::{Read, Seek, SeekFrom},
    sync::atomic::{AtomicBool, Ordering},
};

pub const CLIP_MAGIC: &[u8; 8] = b"CSFCHUNK";
pub const CLIP_HEADER_LEN: u64 = 24;
const MAX_CHUNKS: usize = 262_144;
const MAX_EXTA_NAME_LEN: u64 = 1024;

const BLOCK_DATA_BEGIN: &[u8] = &[
    0, b'B', 0, b'l', 0, b'o', 0, b'c', 0, b'k', 0, b'D', 0, b'a', 0, b't', 0, b'a', 0, b'B', 0,
    b'e', 0, b'g', 0, b'i', 0, b'n', 0, b'C', 0, b'h', 0, b'u', 0, b'n', 0, b'k',
];
const BLOCK_DATA_END: &[u8] = &[
    0, b'B', 0, b'l', 0, b'o', 0, b'c', 0, b'k', 0, b'D', 0, b'a', 0, b't', 0, b'a', 0, b'E', 0,
    b'n', 0, b'd', 0, b'C', 0, b'h', 0, b'u', 0, b'n', 0, b'k',
];
const BLOCK_STATUS: &[u8] = &[
    0, b'B', 0, b'l', 0, b'o', 0, b'c', 0, b'k', 0, b'S', 0, b't', 0, b'a', 0, b't', 0, b'u', 0, b's',
];
const BLOCK_CHECKSUM: &[u8] = &[
    0, b'B', 0, b'l', 0, b'o', 0, b'c', 0, b'k', 0, b'C', 0, b'h', 0, b'e', 0, b'c', 0, b'k', 0,
    b'S', 0, b'u', 0, b'm',
];

pub struct ClipIndex {
    pub sqli: (u64, u64),
    pub exta: HashMap<Vec<u8>, (u64, u64)>,
}

pub struct BinReader<'a> {
    data: &'a [u8],
    pub pos: usize,
}

impl<'a> BinReader<'a> {
    pub fn new(data: &'a [u8]) -> Self { Self { data, pos: 0 } }
    pub fn remaining(&self) -> usize { self.data.len().saturating_sub(self.pos) }
    pub fn slice(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(len)?;
        let out = self.data.get(self.pos..end)?;
        self.pos = end;
        Some(out)
    }
    pub fn u16(&mut self) -> Option<u16> { Some(u16::from_be_bytes(self.slice(2)?.try_into().ok()?)) }
    pub fn u32(&mut self) -> Option<u32> { Some(u32::from_be_bytes(self.slice(4)?.try_into().ok()?)) }
    pub fn i32(&mut self) -> Option<i32> { Some(self.u32()? as i32) }
    pub fn f64(&mut self) -> Option<f64> { Some(f64::from_be_bytes(self.slice(8)?.try_into().ok()?)) }
    pub fn slice_prefixed(&mut self) -> Option<&'a [u8]> {
        let len = self.u32()? as usize;
        self.slice(len)
    }
    pub fn utf16be(&mut self) -> Option<String> {
        let len = (self.u32()? as usize).checked_mul(2)?;
        let raw = self.slice(len)?;
        let units: Vec<u16> = raw.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect();
        Some(String::from_utf16_lossy(&units))
    }
}

fn scan_chunks(
    len: u64,
    max_file_bytes: u64,
    index_exta: bool,
    cancelled: &AtomicBool,
    mut read_at: impl FnMut(u64, &mut [u8]) -> Result<(), PsdImportError>,
) -> Result<ClipIndex, PsdImportError> {
    check_cancelled(cancelled)?;
    if len < CLIP_HEADER_LEN { return Err(PsdImportError::NotPsd); }
    if len > max_file_bytes {
        return Err(PsdImportError::MemoryLimitExceeded { estimated_bytes: len, budget_bytes: max_file_bytes });
    }
    let mut magic = [0u8; 8];
    read_at(0, &mut magic)?;
    if &magic != CLIP_MAGIC { return Err(PsdImportError::NotPsd); }

    let (mut pos, mut count, mut sqli, mut exta) = (CLIP_HEADER_LEN, 0usize, None, HashMap::new());
    while pos + 16 <= len {
        if count & 63 == 0 { check_cancelled(cancelled)?; }
        if count >= MAX_CHUNKS { return Err(PsdImportError::Parse(PsdError::LimitExceeded("Clip Studio chunk count"))); }
        count += 1;

        let mut hdr = [0u8; 16];
        read_at(pos, &mut hdr)?;
        if &hdr[0..4] != b"CHNK" {
            return Err(PsdImportError::Parse(PsdError::InvalidSignature {
                expected: "CHNK",
                found: [hdr[0], hdr[1], hdr[2], hdr[3]],
            }));
        }
        let tag = [hdr[4], hdr[5], hdr[6], hdr[7]];
        let chunk_size = u64::from_be_bytes(hdr[8..16].try_into().unwrap_or([0; 8]));
        let data_start = pos + 16;
        let data_end = data_start.checked_add(chunk_size).filter(|&end| end <= len).ok_or_else(|| {
            PsdImportError::Parse(PsdError::UnexpectedEof {
                offset: usize::try_from(data_start).unwrap_or(usize::MAX),
                needed: usize::try_from(chunk_size).unwrap_or(usize::MAX),
            })
        })?;
        match &tag {
            b"SQLi" => {
                sqli = Some((data_start, chunk_size));
                if !index_exta { break; }
            }
            b"Exta" if index_exta && chunk_size >= 16 => {
                let mut nlen_buf = [0u8; 8];
                read_at(data_start, &mut nlen_buf)?;
                let name_len = u64::from_be_bytes(nlen_buf);
                if name_len <= MAX_EXTA_NAME_LEN && let Some(meta_end) = name_len.checked_add(16) && meta_end <= chunk_size {
                    let mut name = vec![0u8; name_len as usize];
                    read_at(data_start + 8, &mut name)?;
                    let mut dlen_buf = [0u8; 8];
                    read_at(data_start + 8 + name_len, &mut dlen_buf)?;
                    let data_len = u64::from_be_bytes(dlen_buf).min(chunk_size - meta_end);
                    exta.insert(name, (data_start + meta_end, data_len));
                }
            }
            b"Foot" => break,
            _ => {}
        }
        pos = data_end;
    }

    let sqli = sqli.ok_or_else(|| PsdImportError::Parse(PsdError::Invalid("Clip Studio file has no SQLite chunk".into())))?;
    Ok(ClipIndex { sqli, exta })
}

pub fn scan_source(source: &dyn ReadAt, max_file_bytes: u64, cancelled: &AtomicBool) -> Result<ClipIndex, PsdImportError> {
    scan_chunks(source.len(), max_file_bytes, true, cancelled, |off, buf| {
        source.read_at(off, buf).map_err(PsdImportError::Parse)
    })
}

pub fn read_bounded(
    len: u64,
    budget: u64,
    cancelled: &AtomicBool,
    mut read_chunk: impl FnMut(u64, &mut [u8]) -> Result<(), PsdImportError>,
) -> Result<Vec<u8>, PsdImportError> {
    check_cancelled(cancelled)?;
    if len > budget {
        return Err(PsdImportError::MemoryLimitExceeded { estimated_bytes: len, budget_bytes: budget });
    }
    let target = usize::try_from(len).map_err(|_| PsdImportError::MemoryLimitExceeded { estimated_bytes: len, budget_bytes: budget })?;
    let mut out = Vec::new();
    out.try_reserve_exact(target).map_err(|_| PsdImportError::MemoryLimitExceeded { estimated_bytes: len, budget_bytes: budget })?;
    let (mut pos, mut chunk) = (0usize, [0u8; 64 * 1024]);
    while pos < target {
        check_cancelled(cancelled)?;
        let want = (target - pos).min(chunk.len());
        read_chunk(pos as u64, &mut chunk[..want])?;
        out.extend_from_slice(&chunk[..want]);
        pos += want;
    }
    Ok(out)
}

pub fn read_source_bounded(source: &dyn ReadAt, offset: u64, len: u64, budget: u64, cancelled: &AtomicBool) -> Result<Vec<u8>, PsdImportError> {
    read_bounded(len, budget, cancelled, |rel, buf| {
        source.read_at(offset + rel, buf).map_err(PsdImportError::Parse)
    })
}

pub fn scan_sqli_from_seekable<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    total_end: u64,
    max_file_bytes: u64,
    budget: u64,
    cancelled: &AtomicBool,
) -> Result<Vec<u8>, PsdImportError> {
    let total_len = total_end.saturating_sub(start);
    let idx = scan_chunks(total_len, max_file_bytes, false, cancelled, |off, buf| {
        reader.seek(SeekFrom::Start(start + off)).map_err(|e| PsdImportError::Io(e.to_string()))?;
        reader.read_exact(buf).map_err(|e| PsdImportError::Io(e.to_string()))
    })?;
    reader.seek(SeekFrom::Start(start + idx.sqli.0)).map_err(|e| PsdImportError::Io(e.to_string()))?;
    read_bounded(idx.sqli.1, budget, cancelled, |_, buf| {
        reader.read_exact(buf).map_err(|e| PsdImportError::Io(e.to_string()))
    })
}

fn be_u32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

pub fn parse_exta_blocks<'a>(data: &'a [u8], cancelled: &AtomicBool) -> Result<Option<Vec<Option<&'a [u8]>>>, PsdImportError> {
    parse_exta_blocks_with(data, &mut || cancelled.load(Ordering::Relaxed))
}

pub(crate) fn parse_exta_blocks_with<'a>(data: &'a [u8], poll: &mut dyn FnMut() -> bool) -> Result<Option<Vec<Option<&'a [u8]>>>, PsdImportError> {
    let (mut pos, mut iters, mut block_count, mut blocks) = (0usize, 0usize, 0usize, Vec::new());
    while pos < data.len() {
        if iters & 63 == 0 && poll() { return Err(PsdImportError::Cancelled); }
        iters += 1;
        let block_size = if data.get(pos..pos + 4) == Some(&[0, 0, 0, 11])
            && data.get(pos + 4..pos + 4 + BLOCK_STATUS.len()) == Some(BLOCK_STATUS)
        {
            let Some(n) = be_u32(data, pos + 30).and_then(|v| (v as usize).checked_mul(4)) else { return Ok(None) };
            let Some(sz) = (4 + BLOCK_STATUS.len() + 12).checked_add(n) else { return Ok(None) };
            sz
        } else if data.get(pos..pos + 4) == Some(&[0, 0, 0, 13])
            && data.get(pos + 4..pos + 4 + BLOCK_CHECKSUM.len()) == Some(BLOCK_CHECKSUM)
        {
            let Some(n) = block_count.checked_mul(4) else { return Ok(None) };
            let Some(sz) = (4 + BLOCK_CHECKSUM.len() + 12).checked_add(n) else { return Ok(None) };
            sz
        } else if data.get(pos + 8..pos + 8 + BLOCK_DATA_BEGIN.len()) == Some(BLOCK_DATA_BEGIN) {
            let Some(size) = be_u32(data, pos).map(|v| v as usize) else { return Ok(None) };
            let Some(end) = pos.checked_add(size) else { return Ok(None) };
            let (head_len, tail_len) = (8 + BLOCK_DATA_BEGIN.len(), 4 + BLOCK_DATA_END.len());
            if end > data.len() || size < head_len + tail_len + 20 { return Ok(None); }
            let Some(tail) = data.get(end - tail_len..end) else { return Ok(None) };
            if tail[0..4] != [0, 0, 0, 17] || &tail[4..] != BLOCK_DATA_END { return Ok(None); }
            let inner = &data[pos + head_len..end - tail_len];
            match be_u32(inner, 16) {
                Some(0) => blocks.push(None),
                Some(1) => {
                    let Some(sub_len) = be_u32(inner, 20).map(|v| v as usize) else { return Ok(None) };
                    if Some(inner.len()) != sub_len.checked_add(24) || inner.len() < 28 { return Ok(None); }
                    blocks.push(Some(&inner[28..]));
                }
                _ => return Ok(None),
            }
            block_count += 1;
            size
        } else {
            return Ok(None);
        };
        if block_size == 0 || pos.checked_add(block_size).is_none_or(|end| end > data.len()) { return Ok(None); }
        pos += block_size;
    }
    Ok(Some(blocks))
}
