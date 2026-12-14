//! Shared bounded input and row publication for full-frame raster codecs.
use super::*;
use std::io::{self, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) const CANCEL_CHUNK: usize = 4096;
pub(super) const INIT_CHUNK: usize = 256 * 1024;
pub(super) const LZ4_TABLE_BYTES: usize = 16 * 1024;

pub(super) struct CancelReader<'a, R> {
    pub inner: R,
    pub cancelled: &'a AtomicBool,
}
impl<R: Read> Read for CancelReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(io::Error::other("Image operation cancelled"));
        }
        let cap = buf.len().min(CANCEL_CHUNK);
        self.inner.read(&mut buf[..cap])
    }
}
impl<R: BufRead> BufRead for CancelReader<'_, R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(io::Error::other("Image operation cancelled"));
        }
        let buf = self.inner.fill_buf()?;
        Ok(&buf[..buf.len().min(CANCEL_CHUNK)])
    }
    fn consume(&mut self, amt: usize) {
        self.inner.consume(amt);
    }
}
impl<R: Seek> Seek for CancelReader<'_, R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(io::Error::other("Image operation cancelled"));
        }
        self.inner.seek(pos)
    }
}

/// Present the remaining image as an origin-zero file, including when the
/// caller supplied an image embedded in a larger stream. Seeks cannot escape it.
pub(super) struct Input<R> {
    reader: R,
    start: u64,
    pub length: u64,
    position: u64,
}
impl<R: Read + Seek> Input<R> {
    pub fn new(mut reader: R, limits: DecodeLimits) -> Result<Self, String> {
        let start = reader.stream_position().map_err(err)?;
        let end = reader.seek(SeekFrom::End(0)).map_err(err)?;
        let length = end.checked_sub(start).ok_or("Invalid image stream")?;
        if length > limits.codec_bytes as u64 {
            return Err("The encoded image exceeds the codec budget".into());
        }
        reader.seek(SeekFrom::Start(start)).map_err(err)?;
        Ok(Self {
            reader,
            start,
            length,
            position: 0,
        })
    }
}
impl<R: Read> Read for Input<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = buffer.len().min((self.length - self.position) as usize);
        let read = self.reader.read(&mut buffer[..count])?;
        self.position += read as u64;
        Ok(read)
    }
}
impl<R: BufRead> BufRead for Input<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        let buffer = self.reader.fill_buf()?;
        let count = buffer.len().min((self.length - self.position) as usize);
        Ok(&buffer[..count])
    }
    fn consume(&mut self, amount: usize) {
        let amount = amount.min((self.length - self.position) as usize);
        self.reader.consume(amount);
        self.position += amount as u64;
    }
}
impl<R: Seek> Seek for Input<R> {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let position = match from {
            SeekFrom::Start(p) => i128::from(p),
            SeekFrom::Current(p) => i128::from(self.position) + i128::from(p),
            SeekFrom::End(p) => i128::from(self.length) + i128::from(p),
        };
        if position < 0 || position > i128::from(self.length) {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Image offset is outside the file",
            ));
        }
        self.reader
            .seek(SeekFrom::Start(self.start + position as u64))?;
        self.position = position as u64;
        Ok(self.position)
    }
}

pub(super) fn allocate(size: usize) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size)
        .map_err(|_| "Image allocation failed")?;
    bytes.resize(size, 0);
    Ok(bytes)
}

pub(super) fn frame_bytes(
    extent: [u32; 2],
    bpp: usize,
    workspace_bpp: usize,
    encoded_bytes: u64,
    overhead: usize,
    limits: DecodeLimits,
) -> Result<usize, String> {
    limits.extent(extent)?;
    let pixels = (extent[0] as usize)
        .checked_mul(extent[1] as usize)
        .ok_or("Image dimensions overflow")?;
    let bytes = pixels.checked_mul(bpp).ok_or("Image size overflow")?;
    // The extra source band is used while packing full-frame output into tiles.
    let band = extent[0] as usize * bpp * layer_core::raster::TILE_SIZE as usize;
    pixels
        .checked_mul(workspace_bpp)
        .and_then(|n| n.checked_add(bytes))
        .and_then(|n| n.checked_add(band))
        .and_then(|n| n.checked_add(overhead))
        .and_then(|n| {
            usize::try_from(encoded_bytes)
                .ok()
                .and_then(|v| n.checked_add(v))
        })
        .filter(|n| *n <= limits.codec_bytes)
        .ok_or("The decoded image exceeds the codec budget")?;
    Ok(bytes)
}

pub(super) fn allocate_cancellable(size: usize, cancelled: &AtomicBool) -> Result<Vec<u8>, String> {
    check_cancel(cancelled)?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(size).map_err(|_| "Image allocation failed")?;
    while bytes.len() < size {
        check_cancel(cancelled)?;
        let next = (bytes.len() + INIT_CHUNK).min(size);
        bytes.resize(next, 0);
    }
    Ok(bytes)
}

pub(super) fn check_save_slots(extent: [u32; 2], frames: usize) -> Result<(usize, usize), String> {
    let tiles_per_frame = (extent[0].div_ceil(layer_core::raster::TILE_SIZE) as usize)
        .checked_mul(extent[1].div_ceil(layer_core::raster::TILE_SIZE) as usize)
        .ok_or("Image dimensions overflow")?;
    let max_save_tiles = layer_core::ProjectLimits::default().tile_capacity();
    if frames.checked_mul(tiles_per_frame).is_none_or(|n| n > max_save_tiles) {
        return Err(layer_core::SAVE_CAPACITY_EXCEEDED.into());
    }
    Ok((tiles_per_frame, max_save_tiles))
}

pub(super) fn tile_scratch_bytes(interpretation: &SourceInterpretation) -> Result<usize, String> {
    let tile_raw = (layer_core::raster::TILE_SIZE as usize)
        * (layer_core::raster::TILE_SIZE as usize)
        * interpretation.pixel_bytes();
    let max_tile = layer_core::raster::TileBlob::max_compressed_len(interpretation.descriptor())
        .ok_or("Image size overflow")?;
    tile_raw
        .checked_add(max_tile)
        .and_then(|n| n.checked_add(LZ4_TABLE_BYTES))
        .ok_or_else(|| "Image size overflow".into())
}

pub(super) fn admit_total(
    reservation: Option<&layer_core::MemoryReservation>,
    job_limit: Option<usize>,
    working: usize,
    retained: usize,
) -> Result<(), String> {
    let total = working.checked_add(retained).ok_or(layer_core::MEMORY_BUDGET_EXCEEDED)?;
    if job_limit.is_some_and(|limit| total > limit) {
        return Err(layer_core::MEMORY_BUDGET_EXCEEDED.into());
    }
    if let Some(reservation) = reservation
        && !reservation.resize(total as u64)
    {
        return Err(layer_core::MEMORY_BUDGET_EXCEEDED.into());
    }
    Ok(())
}

pub(super) fn blend_over_u8(src: &[u8], dst: &mut [u8]) {
    let last = src.len() - 1;
    let sa = u32::from(src[last]);
    if sa == 0 {
        return;
    }
    let da = u32::from(dst[last]);
    if sa == 255 || da == 0 {
        dst.copy_from_slice(src);
        return;
    }
    let inv = 255 - sa;
    let out_a_255 = sa * 255 + da * inv;
    for i in 0..last {
        let num = u32::from(src[i]) * sa * 255 + u32::from(dst[i]) * da * inv;
        dst[i] = ((num + out_a_255 / 2) / out_a_255) as u8;
    }
    dst[last] = ((out_a_255 + 127) / 255) as u8;
}

pub(super) fn blend_over_u16_be_into_le(src_be: &[u8], dst_le: &mut [u8]) {
    let channels = src_be.len() / 2;
    let last = channels - 1;
    let read_be = |buf: &[u8], i: usize| u64::from(u16::from_be_bytes([buf[i * 2], buf[i * 2 + 1]]));
    let read_le = |buf: &[u8], i: usize| u64::from(u16::from_le_bytes([buf[i * 2], buf[i * 2 + 1]]));
    let sa = read_be(src_be, last);
    if sa == 0 {
        return;
    }
    let da = read_le(dst_le, last);
    if sa == 65535 || da == 0 {
        for i in 0..channels {
            let v = u16::from_be_bytes([src_be[i * 2], src_be[i * 2 + 1]]);
            dst_le[i * 2..i * 2 + 2].copy_from_slice(&v.to_le_bytes());
        }
        return;
    }
    let inv = 65535 - sa;
    let out_a_scaled = sa * 65535 + da * inv;
    for i in 0..last {
        let num = read_be(src_be, i) * sa * 65535 + read_le(dst_le, i) * da * inv;
        let v = ((num + out_a_scaled / 2) / out_a_scaled) as u16;
        dst_le[i * 2..i * 2 + 2].copy_from_slice(&v.to_le_bytes());
    }
    let out_a = ((out_a_scaled + 32767) / 65535) as u16;
    dst_le[last * 2..last * 2 + 2].copy_from_slice(&out_a.to_le_bytes());
}

#[allow(clippy::too_many_arguments)]
pub(super) fn pack_frame(
    canvas: &[u8],
    extent: [u32; 2],
    interpretation: &SourceInterpretation,
    exif: super::metadata::Exif,
    limits: DecodeLimits,
    working_bytes: usize,
    job_limit: Option<usize>,
    source_overhead: usize,
    retained_bytes: &mut usize,
    reservation: Option<&layer_core::MemoryReservation>,
    cancelled: &AtomicBool,
) -> Result<SourceImage, String> {
    let min_next = retained_bytes
        .checked_add(source_overhead)
        .filter(|n| *n <= limits.source_bytes)
        .ok_or(layer_core::MEMORY_BUDGET_EXCEEDED)?;
    admit_total(reservation, job_limit, working_bytes, min_next)?;
    let remaining = limits.source_bytes.saturating_sub(min_next);
    let mut builder = SourceBuilder::new(extent, interpretation.clone(), remaining)?;
    let row_bytes = extent[0] as usize * interpretation.pixel_bytes();
    for (y, row) in canvas.chunks_exact(row_bytes).enumerate() {
        if y & 15 == 0 {
            check_cancel(cancelled)?;
        }
        builder.push_row_with(row, |tile_bytes| {
            check_cancel(cancelled)?;
            let next_retained = min_next.checked_add(tile_bytes).ok_or(layer_core::MEMORY_BUDGET_EXCEEDED)?;
            admit_total(reservation, job_limit, working_bytes, next_retained)
        })?;
    }
    let source = super::orientation::normalize(builder.finish()?, exif.resolution, exif.orientation, remaining)?;
    let next_retained = min_next
        .checked_add(source.resident_bytes())
        .filter(|n| *n <= limits.source_bytes)
        .ok_or(layer_core::MEMORY_BUDGET_EXCEEDED)?;
    admit_total(reservation, job_limit, working_bytes, next_retained)?;
    *retained_bytes = next_retained;
    Ok(source)
}

pub(super) fn reserve_single_layered(
    limits: DecodeLimits,
    budget: Option<&layer_core::MemoryBudget>,
    decode: impl FnOnce() -> Result<DecodedPhoto, String>,
) -> Result<DecodedLayeredPhoto, String> {
    let reservation = budget
        .map(|b| {
            let shared = limits.per_buffer();
            b.admit_import(shared.codec_bytes.saturating_add(shared.source_bytes) as u64)
                .ok_or(layer_core::MEMORY_BUDGET_EXCEEDED)
        })
        .transpose()?;
    let mut photo = decode()?;
    if let Some(reservation) = reservation {
        let final_bytes = layer_core::color::source::resident_source_bytes([&photo.source]);
        if !reservation.resize(final_bytes as u64) {
            return Err(layer_core::MEMORY_BUDGET_EXCEEDED.into());
        }
        photo.reservation = Some(reservation);
    }
    Ok(photo.into_layered())
}

pub(super) fn source(
    pixels: &[u8],
    extent: [u32; 2],
    interpretation: SourceInterpretation,
    metadata: super::metadata::Exif,
    limits: DecodeLimits,
) -> Result<SourceImage, String> {
    let row_bytes = extent[0] as usize * interpretation.pixel_bytes();
    if pixels.len() != row_bytes * extent[1] as usize {
        return Err("Incomplete decoded image".into());
    }
    let mut builder = SourceBuilder::new(extent, interpretation, limits.source_bytes)?;
    for row in pixels.chunks_exact(row_bytes) {
        builder.push_row(row)?;
    }
    super::orientation::normalize(
        builder.finish()?,
        metadata.resolution,
        metadata.orientation,
        limits.source_bytes,
    )
}
