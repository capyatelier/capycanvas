mod lzo;
mod map;
mod tiles;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
#[cfg(test)]
mod tests;

use crate::{
    error::PsdImportError,
    import::import_built_psd_file,
    limits::{PsdImportLimits, check_cancelled, effective_memory_budget},
    report::{PsdImportOutcome, SavedComposite},
};
use layer_core::package::archive::LooseZip;
use psd_format::{PsdError, ReadAt, Source};
use std::{
    collections::HashMap,
    io::{Read, Seek, SeekFrom},
    sync::atomic::AtomicBool,
};
use tiles::{TileCodec, TileEntry};

pub const SNIFF_PREFIX_BYTES: usize = 64;
const ZIP_MAGIC: &[u8] = b"PK\x03\x04";
const CAPY_FIRST_MEMBER: &[u8] = b"mimetype";
const ARCHIVE_MEMBER: &str = "Document.archive";
const THUMBNAIL_MEMBER: &str = "QuickLook/Thumbnail.png";
const MAX_MEMBERS: usize = 1 << 20;
const MAX_DIRECTORY_BYTES: u64 = 128 << 20;
const MAX_ARCHIVE_BYTES: usize = 64 << 20;

pub(crate) fn is_zip(prefix: &[u8]) -> bool {
    prefix.starts_with(ZIP_MAGIC)
}

pub fn may_be_procreate(prefix: &[u8]) -> bool {
    let Some(first) = prefix.get(30..30 + CAPY_FIRST_MEMBER.len()) else { return false };
    let name_len = usize::from(u16::from_le_bytes([prefix[26], prefix[27]]));
    prefix.starts_with(ZIP_MAGIC) && (name_len != CAPY_FIRST_MEMBER.len() || first != CAPY_FIRST_MEMBER)
}

pub fn is_procreate(input: &mut (impl Read + Seek)) -> bool {
    let found = input.rewind().is_ok() && has_document_archive(input);
    input.rewind().is_ok() && found
}

fn has_document_archive(input: &mut (impl Read + Seek)) -> bool {
    let mut prefix = Vec::with_capacity(SNIFF_PREFIX_BYTES);
    if input.by_ref().take(SNIFF_PREFIX_BYTES as u64).read_to_end(&mut prefix).is_err() || !may_be_procreate(&prefix) {
        return false;
    }
    let directory_bytes = MAX_DIRECTORY_BYTES.min(effective_memory_budget(&PsdImportLimits::default()) / 4);
    LooseZip::read(input, MAX_MEMBERS, directory_bytes).is_ok_and(|zip| zip.entry_index(ARCHIVE_MEMBER).is_some())
}

fn damaged(what: &str) -> PsdImportError {
    PsdImportError::Parse(PsdError::Invalid(format!("Procreate {what} is damaged")))
}

struct ReadAtCursor<'a> {
    source: &'a dyn ReadAt,
    pos: u64,
}

impl Read for ReadAtCursor<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.source.len().saturating_sub(self.pos).min(buf.len() as u64) as usize;
        self.source.read_at(self.pos, &mut buf[..n]).map_err(|e| std::io::Error::other(e.to_string()))?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for ReadAtCursor<'_> {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.pos = seek_within(self.pos, self.source.len(), pos)?;
        Ok(self.pos)
    }
}

struct Window<'a, R> {
    inner: &'a mut R,
    start: u64,
    len: u64,
    pos: u64,
}

impl<R: Read + Seek> Read for Window<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.len.saturating_sub(self.pos).min(buf.len() as u64) as usize;
        self.inner.seek(SeekFrom::Start(self.start + self.pos))?;
        let read = self.inner.read(&mut buf[..n])?;
        self.pos += read as u64;
        Ok(read)
    }
}

impl<R: Read + Seek> Seek for Window<'_, R> {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.pos = seek_within(self.pos, self.len, pos)?;
        Ok(self.pos)
    }
}

fn seek_within(current: u64, len: u64, pos: SeekFrom) -> std::io::Result<u64> {
    let target = match pos {
        SeekFrom::Start(at) => Some(at),
        SeekFrom::End(delta) => len.checked_add_signed(delta),
        SeekFrom::Current(delta) => current.checked_add_signed(delta),
    };
    target.ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "seek before start"))
}

pub(crate) struct Package {
    zip: LooseZip,
    tiles: HashMap<String, Vec<TileEntry>>,
}

impl Package {
    fn open(input: &mut (impl Read + Seek), limits: &PsdImportLimits) -> Result<Self, PsdImportError> {
        let length = input.seek(SeekFrom::End(0)).map_err(|e| PsdImportError::Io(e.to_string()))?;
        if length > limits.max_file_bytes {
            return Err(PsdImportError::MemoryLimitExceeded { estimated_bytes: length, budget_bytes: limits.max_file_bytes });
        }
        let directory_bytes = MAX_DIRECTORY_BYTES.min(effective_memory_budget(limits) / 4);
        let zip = LooseZip::read(input, MAX_MEMBERS, directory_bytes).map_err(|_| PsdImportError::NotPsd)?;
        if zip.entry_index(ARCHIVE_MEMBER).is_none() {
            return Err(PsdImportError::NotPsd);
        }
        let mut tiles: HashMap<String, Vec<TileEntry>> = HashMap::new();
        for (member, entry) in zip.entries().iter().enumerate() {
            let Some((uuid, rest)) = entry.name.split_once('/') else { continue };
            let (at, codec) = match rest.strip_suffix(".lz4") {
                Some(at) => (at, TileCodec::Lz4),
                None => match rest.strip_suffix(".chunk") {
                    Some(at) => (at, TileCodec::Lzo),
                    None => continue,
                },
            };
            let Some((col, row)) = at.split_once('~').and_then(|(c, r)| Some((c.parse().ok()?, r.parse().ok()?))) else { continue };
            let list = tiles.entry(uuid.to_owned()).or_default();
            match list.iter_mut().find(|t| t.col == col && t.row == row) {
                Some(existing) if existing.codec == TileCodec::Lzo && codec == TileCodec::Lz4 => *existing = TileEntry { col, row, member, codec },
                Some(_) => {}
                None => list.push(TileEntry { col, row, member, codec }),
            }
        }
        Ok(Self { zip, tiles })
    }

    fn read_named(&self, input: &mut (impl Read + Seek), name: &str, limit: usize) -> Result<Option<Vec<u8>>, PsdImportError> {
        let Some(member) = self.zip.entry_index(name) else { return Ok(None) };
        self.read_member(input, member, limit).map(Some)
    }

    fn read_member(&self, input: &mut (impl Read + Seek), member: usize, limit: usize) -> Result<Vec<u8>, PsdImportError> {
        let entry = self.zip.entry(member).ok_or_else(|| damaged("file"))?;
        if entry.length > limit as u64 {
            return Err(PsdImportError::MemoryLimitExceeded { estimated_bytes: entry.length, budget_bytes: limit as u64 });
        }
        self.zip.read_entry(input, member, limit).map_err(|_| damaged("file"))
    }

    fn member_length(&self, member: usize) -> u64 {
        self.zip.entry(member).map_or(0, |e| e.length.max(e.compressed_length))
    }
}

pub fn import_procreate_bytes(bytes: &[u8], source_name: &str, limits: &PsdImportLimits, cancelled: &AtomicBool) -> Result<PsdImportOutcome, PsdImportError> {
    import_procreate_input(&mut std::io::Cursor::new(bytes), source_name, limits, cancelled)
}

pub fn import_procreate_source(source: Source, source_name: &str, limits: &PsdImportLimits, cancelled: &AtomicBool) -> Result<PsdImportOutcome, PsdImportError> {
    import_procreate_input(&mut ReadAtCursor { source: source.get(), pos: 0 }, source_name, limits, cancelled)
}

fn import_procreate_input(input: &mut (impl Read + Seek), source_name: &str, limits: &PsdImportLimits, cancelled: &AtomicBool) -> Result<PsdImportOutcome, PsdImportError> {
    check_cancelled(cancelled)?;
    let package = Package::open(input, limits)?;
    let built = map::build_psd_from_procreate(&package, input, limits, cancelled)?;
    drop(package);
    import_built_psd_file(&built.file, source_name, limits, built.decoded_merged.as_deref(), &built.layer_extras, &built.extras, cancelled)
}

pub fn import_procreate_flattened_image_bytes(bytes: &[u8], limits: &PsdImportLimits, cancelled: &AtomicBool) -> Result<SavedComposite, PsdImportError> {
    flattened_image(&mut std::io::Cursor::new(bytes), limits, cancelled)
}

pub fn import_procreate_flattened_image_from_seekable<R: Read + Seek>(
    reader: &mut R, start: u64, total_end: u64, limits: &PsdImportLimits, cancelled: &AtomicBool,
) -> Result<SavedComposite, PsdImportError> {
    flattened_image(&mut Window { inner: reader, start, len: total_end.saturating_sub(start), pos: 0 }, limits, cancelled)
}

fn flattened_image(input: &mut (impl Read + Seek), limits: &PsdImportLimits, cancelled: &AtomicBool) -> Result<SavedComposite, PsdImportError> {
    check_cancelled(cancelled)?;
    let package = Package::open(input, limits)?;
    let canvas = map::read_canvas(&package, input)?;
    let budget = effective_memory_budget(limits).min(limits.max_file_bytes);
    let png = package.read_named(input, THUMBNAIL_MEMBER, usize::try_from(budget).unwrap_or(usize::MAX))?.ok_or(PsdImportError::NoMergedImage)?;
    let (width, height) = canvas.orientation.shown_size((canvas.width, canvas.height));
    crate::clip::map::saved_composite_from_png(png, width, height, limits, cancelled)
}

pub fn read_procreate_thumbnail<R: Read + Seek>(reader: &mut R, budget: u64, cancelled: &AtomicBool) -> Result<Vec<u8>, PsdImportError> {
    check_cancelled(cancelled)?;
    let start = reader.stream_position().map_err(|e| PsdImportError::Io(e.to_string()))?;
    let end = reader.seek(SeekFrom::End(0)).map_err(|e| PsdImportError::Io(e.to_string()))?;
    let mut window = Window { inner: reader, start, len: end.saturating_sub(start), pos: 0 };
    let limits = PsdImportLimits { max_file_bytes: u64::MAX, ..PsdImportLimits::default() };
    let package = Package::open(&mut window, &limits)?;
    package.read_named(&mut window, THUMBNAIL_MEMBER, usize::try_from(budget).unwrap_or(usize::MAX))?.ok_or(PsdImportError::NoMergedImage)
}
