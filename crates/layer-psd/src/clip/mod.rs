pub mod container;
pub mod map;
pub mod strokes;
pub mod tiles;
mod tone;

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
use psd_format::{ReadAt, Source};
use std::{io::{Read, Seek, SeekFrom}, sync::atomic::AtomicBool};

pub fn sniff_clip(bytes: &[u8]) -> bool {
    bytes.len() >= container::CLIP_MAGIC.len() && &bytes[..container::CLIP_MAGIC.len()] == container::CLIP_MAGIC
}

struct SliceReadAt<'a>(&'a [u8]);

impl ReadAt for SliceReadAt<'_> {
    fn len(&self) -> u64 { self.0.len() as u64 }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> psd_format::Result<()> { self.0.read_at(offset, buf) }
}

pub fn import_clip_bytes(bytes: &[u8], source_name: &str, limits: &PsdImportLimits, cancelled: &AtomicBool) -> Result<PsdImportOutcome, PsdImportError> {
    import_clip_read_at(&SliceReadAt(bytes), source_name, limits, cancelled)
}

pub fn import_clip_source(source: Source, source_name: &str, limits: &PsdImportLimits, cancelled: &AtomicBool) -> Result<PsdImportOutcome, PsdImportError> {
    import_clip_read_at(source.get(), source_name, limits, cancelled)
}

fn import_clip_read_at(source: &dyn ReadAt, source_name: &str, limits: &PsdImportLimits, cancelled: &AtomicBool) -> Result<PsdImportOutcome, PsdImportError> {
    let index = container::scan_source(source, limits.max_file_bytes, cancelled)?;
    let built = map::build_psd_from_clip(source, &index, limits, cancelled)?;
    import_built_psd_file(&built.file, source_name, limits, built.decoded_merged.as_deref(), &built.layer_extras, built.has_timeline, cancelled)
}

pub fn import_clip_flattened_image_bytes(bytes: &[u8], limits: &PsdImportLimits, cancelled: &AtomicBool) -> Result<SavedComposite, PsdImportError> {
    check_cancelled(cancelled)?;
    import_clip_flattened_image_from_seekable(&mut std::io::Cursor::new(bytes), 0, bytes.len() as u64, limits, cancelled)
}

pub fn import_clip_flattened_image_from_seekable<R: Read + Seek>(
    reader: &mut R, start: u64, total_end: u64, limits: &PsdImportLimits, cancelled: &AtomicBool,
) -> Result<SavedComposite, PsdImportError> {
    let budget = effective_memory_budget(limits).min(limits.max_file_bytes);
    let sqli = container::scan_sqli_from_seekable(reader, start, total_end, limits.max_file_bytes, budget, cancelled)?;
    map::decode_flattened_preview_from_sqli(sqli, limits, cancelled)
}

pub fn read_clip_canvas_preview<R: Read + Seek>(reader: &mut R, budget: u64, cancelled: &AtomicBool) -> Result<Vec<u8>, PsdImportError> {
    let io = |err: std::io::Error| PsdImportError::Io(err.to_string());
    let start = reader.stream_position().map_err(io)?;
    let total_end = reader.seek(SeekFrom::End(0)).map_err(io)?;
    let sqli = container::scan_sqli_from_seekable(reader, start, total_end, u64::MAX, budget, cancelled)?;
    map::canvas_preview_from_sqli(&sqli, budget, cancelled)
}

#[cfg(any(test, feature = "test-support"))]
pub fn test_clip_sample() -> Vec<u8> {
    test_clip_sample_with_canvas(16, 16)
}

#[cfg(any(test, feature = "test-support"))]
pub fn test_clip_sample_with_canvas(width: u32, height: u32) -> Vec<u8> {
    use crate::sqlite::{Value as SqlValue, test_database};
    use psd_format::compression::zip_compress;

    fn png_chunk(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in tag.iter().chain(data.iter()) {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        let mut out = Vec::with_capacity(12 + data.len());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(tag);
        out.extend_from_slice(data);
        out.extend_from_slice(&(!crc).to_be_bytes());
        out
    }

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&16u32.to_be_bytes());
    ihdr.extend_from_slice(&16u32.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut scanline = Vec::with_capacity(1 + 16 * 4);
    scanline.push(0);
    for _ in 0..16 { scanline.extend_from_slice(&[30, 140, 220, 255]); }
    let mut raw_png = Vec::with_capacity(16 * scanline.len());
    for _ in 0..16 { raw_png.extend_from_slice(&scanline); }
    let mut preview = vec![137, 80, 78, 71, 13, 10, 26, 10];
    preview.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
    preview.extend_from_slice(&png_chunk(b"IDAT", &zip_compress(&raw_png)));
    preview.extend_from_slice(&png_chunk(b"IEND", &[]));

    let sqli = test_database(&[
        ("Canvas", "CREATE TABLE Canvas(CanvasWidth REAL, CanvasHeight REAL, CanvasResolution REAL, CanvasRootFolder INTEGER)", vec![
            vec![SqlValue::Real(f64::from(width)), SqlValue::Real(f64::from(height)), SqlValue::Real(72.0), SqlValue::Int(1)],
        ]),
        ("CanvasPreview", "CREATE TABLE CanvasPreview(ImageData BLOB)", vec![vec![SqlValue::Blob(preview)]]),
        ("Layer", "CREATE TABLE Layer(MainId INTEGER, LayerName TEXT, LayerFolder INTEGER, LayerFirstChildIndex INTEGER, LayerNextIndex INTEGER, LayerComposite INTEGER, LayerOpacity INTEGER, LayerVisibility INTEGER)", vec![
            vec![SqlValue::Int(1), SqlValue::Text("Root".into()), SqlValue::Int(1), SqlValue::Int(2), SqlValue::Int(0), SqlValue::Int(0), SqlValue::Int(256), SqlValue::Int(1)],
            vec![SqlValue::Int(2), SqlValue::Text("Darker Color".into()), SqlValue::Int(0), SqlValue::Int(0), SqlValue::Int(0), SqlValue::Int(6), SqlValue::Int(256), SqlValue::Int(1)],
        ]),
    ]);

    let mut out = Vec::new();
    out.extend_from_slice(container::CLIP_MAGIC);
    out.extend_from_slice(&[0u8; 16]);
    for (tag, body) in [(b"Head", &[0u8; 4][..]), (b"SQLi", sqli.as_slice()), (b"Foot", &[][..])] {
        out.extend_from_slice(b"CHNK");
        out.extend_from_slice(tag);
        out.extend_from_slice(&(body.len() as u64).to_be_bytes());
        out.extend_from_slice(body);
    }
    out
}
