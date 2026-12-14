//! WebP still import with explicit ICC/EXIF and animation interpretation, and
//! lossless export through the vendored VP8L encoder.
use super::raster_io::{
    self, CancelReader, INIT_CHUNK, Input, admit_total, allocate_cancellable, blend_over_u8,
    check_save_slots, pack_frame, tile_scratch_bytes,
};
use super::*;
use std::io::SeekFrom;
use std::sync::atomic::AtomicBool;

/// The vendored VP8L encoder's largest width and height.
pub const WEBP_MAX_DIMENSION: u32 = 16384;
pub const WEBP_SIZE_LIMIT: &str = "WebP export is limited to 16,384 pixels per side";
/// Gathered rows, the encoder's RGBA working copy and its buffered frame.
const WEBP_ENCODE_BYTES_PER_PIXEL: usize = 12;
const MEMORY_ERROR: &str = "WebP exceeds the codec memory budget; use a smaller image";

/// Encodes straight 8-bit RGB or RGBA rows as lossless VP8L, with ICC, Exif and
/// XMP chunks. The encoder needs the whole frame: rows are gathered
/// first, so provider errors (a cancelled capture) stop before encoding, but
/// the encode itself runs to completion once started.
pub fn write_webp_rows(
    output: impl Write,
    extent: [u32; 2],
    interpretation: &SourceInterpretation,
    metadata: &DeliveryMetadata,
    codec_bytes: usize,
    read_row: impl FnMut(u32, &mut [u8]) -> Result<(), String>,
) -> Result<(), String> {
    crate::ready(write_webp_rows_async(output,extent,interpretation,metadata,codec_bytes,&mut ReadyRows(read_row)))
}
pub async fn write_webp_rows_async(
    mut output: impl Write,
    extent: [u32; 2],
    interpretation: &SourceInterpretation,
    metadata: &DeliveryMetadata,
    codec_bytes: usize,
    read_row: &mut impl RowCursor,
) -> Result<(), String> {
    let row_bytes = output_row_bytes(extent, interpretation)?;
    if interpretation.depth != SampleDepth::U8 {
        return Err("WebP output requires 8-bit samples".into());
    }
    let color = match interpretation.channels {
        SourceChannels::Rgb => image_webp::ColorType::Rgb8,
        SourceChannels::Rgba => image_webp::ColorType::Rgba8,
        _ => return Err("WebP output requires RGB samples".into()),
    };
    if extent.iter().any(|v| *v > WEBP_MAX_DIMENSION) {
        return Err(WEBP_SIZE_LIMIT.into());
    }
    let icc = delivery_icc(interpretation)?;
    let exif = metadata.exif(extent)?.unwrap_or_default();
    let xmp = metadata.xmp()?.unwrap_or_default();
    let admission = (extent[0] as usize * extent[1] as usize)
        .checked_mul(WEBP_ENCODE_BYTES_PER_PIXEL)
        .and_then(|bytes| bytes.checked_add(icc.len() + exif.len() + xmp.len()));
    if admission.is_none_or(|bytes| bytes > codec_bytes) {
        return Err(MEMORY_ERROR.into());
    }
    let len = row_bytes * extent[1] as usize;
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(len).map_err(|_| MEMORY_ERROR)?;
    pixels.resize(len, 0);
    for (y, row) in pixels.chunks_exact_mut(row_bytes).enumerate() {
        read_row.read_row(y as u32, row).await?;
    }
    let mut encoder = image_webp::WebPEncoder::new(&mut output);
    encoder.set_icc_profile(icc);
    encoder.set_exif_metadata(exif);
    encoder.set_xmp_metadata(xmp);
    encoder.encode(&pixels, extent[0], extent[1], color).map_err(err)
}

pub fn decode_rgba8_webp(bytes: &[u8]) -> Result<([u32; 2], Vec<u8>), String> {
    let mut decoder = image_webp::WebPDecoder::new(std::io::Cursor::new(bytes)).map_err(err)?;
    let (width, height) = decoder.dimensions();
    let mut pixels = vec![0; decoder.output_buffer_size().ok_or(MEMORY_ERROR)?];
    decoder.read_image(&mut pixels).map_err(err)?;
    if !decoder.has_alpha() {
        pixels = pixels.as_chunks::<3>().0.iter().flat_map(|&[r, g, b]| [r, g, b, 255]).collect();
    }
    Ok(([width, height], pixels))
}

pub(super) fn read(
    input: impl BufRead + Seek,
    limits: DecodeLimits,
    cancelled: &AtomicBool,
) -> Result<DecodedPhoto, String> {
    let mut layered = read_webp(input, limits, limits.codec_bytes, None, PhotoReadMode::Single, cancelled, None)?;
    let first_frame = layered.omissions.contains(&PhotoOmission::FirstFrameOnly);
    let source = layered.frames.pop().ok_or("WebP contains no image")?.source;
    Ok(DecodedPhoto {
        reservation: None,
        source,
        metadata: layered.metadata,
        first_frame,
        primary_image: false,
    })
}

pub(super) fn read_layers(
    input: impl BufRead + Seek,
    limits: DecodeLimits,
    cancelled: &AtomicBool,
    budget: Option<&layer_core::MemoryBudget>,
) -> Result<DecodedLayeredPhoto, String> {
    read_webp(
        input,
        limits,
        limits.per_buffer().codec_bytes,
        Some(limits.codec_bytes),
        PhotoReadMode::Layered,
        cancelled,
        budget,
    )
}

fn read_chunk_bytes(
    input: &mut Input<impl BufRead + Seek>,
    range: Option<(u64, usize)>,
    cancelled: &AtomicBool,
) -> Result<Option<Vec<u8>>, String> {
    let Some((start, len)) = range else {
        return Ok(None);
    };
    input.seek(SeekFrom::Start(start)).map_err(err)?;
    let mut out = allocate_cancellable(len, cancelled)?;
    input.read_exact(&mut out).map_err(|e| check_cancel(cancelled).err().unwrap_or_else(|| err(e)))?;
    Ok(Some(out))
}

fn read_webp(
    input: impl BufRead + Seek,
    limits: DecodeLimits,
    working_limit: usize,
    job_limit: Option<usize>,
    mode: PhotoReadMode,
    cancelled: &AtomicBool,
    budget: Option<&layer_core::MemoryBudget>,
) -> Result<DecodedLayeredPhoto, String> {
    check_cancel(cancelled)?;
    let input_limits = DecodeLimits { codec_bytes: working_limit, ..limits };
    let mut input = Input::new(CancelReader { inner: input, cancelled }, input_limits)?;
    let info = inspect(&mut input, input_limits, mode, cancelled)?;
    let encoded = input.length;
    if !info.animated {
        return raster_io::reserve_single_layered(limits, budget, || {
            read_still(input, &info, encoded, input_limits, cancelled)
        });
    }
    read_animated(input, &info, encoded, limits, working_limit, job_limit, mode, cancelled, budget)
}

fn read_still(
    mut input: Input<impl BufRead + Seek>,
    info: &Info,
    encoded: u64,
    limits: DecodeLimits,
    cancelled: &AtomicBool,
) -> Result<DecodedPhoto, String> {
    let io_err = |e: image_webp::DecodingError| check_cancel(cancelled).err().unwrap_or_else(|| err(e));
    input.rewind().map_err(err)?;
    let mut decoder = image_webp::WebPDecoder::new(input).map_err(io_err)?;
    let (width, height) = decoder.dimensions();
    let extent = [width, height];
    if extent != info.extent {
        return Err("Inconsistent WebP image dimensions".into());
    }
    let entropy_budget = limits.codec_bytes / 4;
    let bpp = if decoder.has_alpha() { 4 } else { 3 };
    let size = raster_io::frame_bytes(
        extent,
        bpp,
        32,
        encoded.saturating_mul(2),
        entropy_budget.saturating_add(1024 * 1024),
        limits,
    )?;
    decoder.set_memory_limit(entropy_budget);
    let icc = decoder.icc_profile().map_err(io_err)?;
    if info.icc.is_some() != icc.is_some() {
        return Err("The WebP declares an unreadable ICC profile".into());
    }
    let exif = decoder.exif_metadata().map_err(io_err)?;
    let metadata = exif
        .as_deref()
        .map(super::metadata::exif)
        .transpose()?
        .unwrap_or_default();
    let xmp = if info.xmp.is_some() {
        decoder.xmp_metadata().ok().flatten()
    } else {
        None
    };
    let photo = super::metadata::collect(
        exif.as_deref().and_then(|e| super::exif::read_block(e).ok()),
        xmp,
        None,
    );
    let mut pixels = allocate_cancellable(size, cancelled)?;
    decoder.read_image(&mut pixels).map_err(io_err)?;
    drop(decoder);
    check_cancel(cancelled)?;
    let channels = if bpp == 4 { SourceChannels::Rgba } else { SourceChannels::Rgb };
    let interpretation = interpretation(channels, SampleDepth::U8, icc)?;
    let source = raster_io::source(&pixels, extent, interpretation, metadata, limits)?;
    Ok(DecodedPhoto {
        reservation: None,
        source,
        metadata: photo,
        first_frame: false,
        primary_image: false,
    })
}

#[allow(clippy::too_many_arguments)]
fn read_animated(
    mut input: Input<impl BufRead + Seek>,
    info: &Info,
    encoded: u64,
    limits: DecodeLimits,
    working_limit: usize,
    job_limit: Option<usize>,
    mode: PhotoReadMode,
    cancelled: &AtomicBool,
    budget: Option<&layer_core::MemoryBudget>,
) -> Result<DecodedLayeredPhoto, String> {
    let extent = info.extent;
    let (extent_w, extent_h) = (extent[0] as usize, extent[1] as usize);
    let target_frames = if mode == PhotoReadMode::Layered { info.frames.len() } else { 1 };
    let (tiles_per_frame, max_save_tiles) = check_save_slots(extent, target_frames)?;
    let icc = read_chunk_bytes(&mut input, info.icc, cancelled)?;
    let exif = read_chunk_bytes(&mut input, info.exif, cancelled)?;
    let xmp = read_chunk_bytes(&mut input, info.xmp, cancelled)?;
    let metadata = exif
        .as_deref()
        .map(super::metadata::exif)
        .transpose()?
        .unwrap_or_default();
    let photo = super::metadata::collect(
        exif.as_deref().and_then(|e| super::exif::read_block(e).ok()),
        xmp,
        None,
    );
    let interpretation = interpretation(SourceChannels::Rgba, SampleDepth::U8, icc)?;
    let mut retained_bytes = match &interpretation.profile {
        ColorProfile::Icc(bytes) => bytes.len(),
        _ => 0,
    };

    let canvas_bytes = extent_w.checked_mul(extent_h).and_then(|n| n.checked_mul(4)).ok_or("Image size overflow")?;
    let max_frame_area = info.frames[..target_frames]
        .iter()
        .try_fold(0usize, |acc, f| {
            let area = (f.rect[2] as usize).checked_mul(f.rect[3] as usize)?;
            Some(acc.max(area))
        })
        .ok_or("Image size overflow")?;
    let frame_buf_bytes = max_frame_area.checked_mul(4).ok_or("Image size overflow")?;
    let frame_work = max_frame_area.checked_mul(16).ok_or("Image size overflow")?;
    let band_bytes = extent_w
        .checked_mul(4)
        .and_then(|n| n.checked_mul(layer_core::raster::TILE_SIZE as usize))
        .ok_or("Image size overflow")?;
    let tile_scratch = tile_scratch_bytes(&interpretation)?;
    let encoded_work = usize::try_from(encoded.saturating_mul(2))
        .map_err(|_| "The decoded image exceeds the codec budget")?;
    let entropy_budget = working_limit / 4;
    let margin = (1024 * 1024).min(working_limit / 4).max(65536);
    let working_bytes = [
        canvas_bytes,
        frame_buf_bytes,
        frame_work,
        band_bytes,
        tile_scratch,
        encoded_work,
        entropy_budget,
        margin,
    ]
    .into_iter()
    .try_fold(0usize, usize::checked_add)
    .ok_or("The decoded image exceeds the codec budget")?;
    if working_bytes > working_limit {
        return Err("The decoded image exceeds the codec budget".into());
    }
    if retained_bytes > limits.source_bytes {
        return Err(layer_core::MEMORY_BUDGET_EXCEEDED.into());
    }
    let reservation = budget
        .map(|b| b.admit_import(working_bytes as u64).ok_or(layer_core::MEMORY_BUDGET_EXCEEDED))
        .transpose()?;
    admit_total(reservation.as_ref(), job_limit, working_bytes, retained_bytes)?;
    check_cancel(cancelled)?;

    let mut canvas = allocate_cancellable(canvas_bytes, cancelled)?;
    for chunk in canvas.chunks_mut(INIT_CHUNK) {
        check_cancel(cancelled)?;
        chunk.as_chunks_mut::<4>().0.fill(info.background);
    }
    let mut frame_buf = allocate_cancellable(frame_buf_bytes, cancelled)?;
    let source_overhead = layer_core::color::source::source_index_bytes(tiles_per_frame);
    let mut frames = Vec::with_capacity(target_frames);
    let mut used_save_tiles = 0usize;

    for (index, frame) in info.frames[..target_frames].iter().enumerate() {
        check_cancel(cancelled)?;
        let frame_has_alpha = decode_anmf_frame(&mut input, frame, entropy_budget, &mut frame_buf, cancelled)?;
        composite_webp_frame(&mut canvas, extent_w, frame, &frame_buf, frame_has_alpha, cancelled)?;
        used_save_tiles = used_save_tiles
            .checked_add(tiles_per_frame)
            .filter(|n| *n <= max_save_tiles)
            .ok_or(layer_core::SAVE_CAPACITY_EXCEEDED)?;
        let source = pack_frame(
            &canvas,
            extent,
            &interpretation,
            metadata,
            limits,
            working_bytes,
            job_limit,
            source_overhead,
            &mut retained_bytes,
            reservation.as_ref(),
            cancelled,
        )?;
        frames.push(DecodedFrame { source, offset: [0, 0] });
        if index + 1 < target_frames && frame.dispose {
            let [fx, fy, fw, fh] = frame.rect.map(|v| v as usize);
            for y in 0..fh {
                if y & 15 == 0 {
                    check_cancel(cancelled)?;
                }
                let dst = ((fy + y) * extent_w + fx) * 4;
                canvas[dst..dst + fw * 4].as_chunks_mut::<4>().0.fill(info.background);
            }
        }
    }

    drop((frame_buf, canvas, input));
    if let Some(reservation) = &reservation {
        let final_bytes = layer_core::color::source::resident_source_bytes(frames.iter().map(|f| &f.source));
        if !reservation.resize(final_bytes as u64) {
            return Err(layer_core::MEMORY_BUDGET_EXCEEDED.into());
        }
    }
    check_cancel(cancelled)?;
    let out_extent = frames[0].source.extent;
    let omissions = match mode {
        PhotoReadMode::Layered if frames.len() > 1 => vec![PhotoOmission::AnimationTimingLost],
        PhotoReadMode::Single if info.frame_count > 1 => vec![PhotoOmission::FirstFrameOnly],
        _ => Vec::new(),
    };
    Ok(DecodedLayeredPhoto {
        extent: out_extent,
        frames,
        metadata: photo,
        omissions,
        reservation,
    })
}

fn composite_webp_frame(
    canvas: &mut [u8],
    extent_w: usize,
    frame: &AnmfFrame,
    frame_buf: &[u8],
    frame_has_alpha: bool,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    let [fx, fy, fw, fh] = frame.rect.map(|v| v as usize);
    for y in 0..fh {
        if y & 15 == 0 {
            check_cancel(cancelled)?;
        }
        let dst_start = ((fy + y) * extent_w + fx) * 4;
        let dst_row = &mut canvas[dst_start..dst_start + fw * 4];
        if !frame_has_alpha {
            let src_row = &frame_buf[y * fw * 3..(y + 1) * fw * 3];
            for (src, dst) in src_row.as_chunks::<3>().0.iter().zip(dst_row.as_chunks_mut::<4>().0.iter_mut()) {
                dst[..3].copy_from_slice(src);
                dst[3] = 255;
            }
        } else if frame.blend {
            let src_row = &frame_buf[y * fw * 4..(y + 1) * fw * 4];
            for (src, dst) in src_row.as_chunks::<4>().0.iter().zip(dst_row.as_chunks_mut::<4>().0.iter_mut()) {
                blend_over_u8(src, dst);
            }
        } else {
            let src_row = &frame_buf[y * fw * 4..(y + 1) * fw * 4];
            dst_row.copy_from_slice(src_row);
        }
    }
    Ok(())
}

struct FrameSlice<'a, R> {
    input: &'a mut Input<R>,
    header: [u8; 30],
    header_len: usize,
    payload_start: u64,
    payload_len: u64,
    total_len: u64,
    pos: u64,
}
impl<R: Read + Seek> Read for FrameSlice<'_, R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let header_end = self.header_len as u64;
        let payload_end = header_end + self.payload_len;
        let count = if self.pos >= self.total_len || out.is_empty() {
            0
        } else if self.pos < header_end {
            let from = &self.header[self.pos as usize..self.header_len];
            let n = out.len().min(from.len());
            out[..n].copy_from_slice(&from[..n]);
            n
        } else if self.pos < payload_end {
            let rel = self.pos - header_end;
            let remain = (payload_end - self.pos) as usize;
            let n = out.len().min(remain);
            self.input.seek(SeekFrom::Start(self.payload_start + rel))?;
            self.input.read(&mut out[..n])?
        } else {
            out[0] = 0;
            1
        };
        self.pos += count as u64;
        Ok(count)
    }
}
impl<R: Read + Seek> Seek for FrameSlice<'_, R> {
    fn seek(&mut self, from: SeekFrom) -> std::io::Result<u64> {
        let next = match from {
            SeekFrom::Start(p) => i128::from(p),
            SeekFrom::Current(p) => i128::from(self.pos) + i128::from(p),
            SeekFrom::End(p) => i128::from(self.total_len) + i128::from(p),
        };
        if next < 0 || next > i128::from(self.total_len) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "WebP frame offset is outside the frame",
            ));
        }
        self.pos = next as u64;
        Ok(self.pos)
    }
}

fn decode_anmf_frame(
    input: &mut Input<impl BufRead + Seek>,
    frame: &AnmfFrame,
    entropy_budget: usize,
    frame_buf: &mut [u8],
    cancelled: &AtomicBool,
) -> Result<bool, String> {
    let io_err = |e: image_webp::DecodingError| check_cancel(cancelled).err().unwrap_or_else(|| err(e));
    let padded_payload = frame.payload_len + (frame.payload_len & 1);
    let mut header = [0u8; 30];
    header[..4].copy_from_slice(b"RIFF");
    header[8..12].copy_from_slice(b"WEBP");
    let header_len = if frame.has_alph {
        let riff_size = u32::try_from(4 + 18 + padded_payload).map_err(|_| "WebP frame exceeds container size")?;
        header[4..8].copy_from_slice(&riff_size.to_le_bytes());
        header[12..16].copy_from_slice(b"VP8X");
        header[16..20].copy_from_slice(&10u32.to_le_bytes());
        header[20] = 0x10;
        let w = frame.rect[2] - 1;
        let h = frame.rect[3] - 1;
        header[24..27].copy_from_slice(&w.to_le_bytes()[..3]);
        header[27..30].copy_from_slice(&h.to_le_bytes()[..3]);
        30
    } else {
        let riff_size = u32::try_from(4 + padded_payload).map_err(|_| "WebP frame exceeds container size")?;
        header[4..8].copy_from_slice(&riff_size.to_le_bytes());
        12
    };
    let slice = FrameSlice {
        input,
        header,
        header_len,
        payload_start: frame.payload_start,
        payload_len: frame.payload_len,
        total_len: header_len as u64 + padded_payload,
        pos: 0,
    };
    let mut decoder = image_webp::WebPDecoder::new(std::io::BufReader::new(slice)).map_err(io_err)?;
    let (w, h) = decoder.dimensions();
    if [w, h] != [frame.rect[2], frame.rect[3]] {
        return Err("Inconsistent WebP frame dimensions".into());
    }
    decoder.set_memory_limit(entropy_budget);
    let has_alpha = decoder.has_alpha();
    let bpp = if has_alpha { 4 } else { 3 };
    let need = (w as usize)
        .checked_mul(h as usize)
        .and_then(|n| n.checked_mul(bpp))
        .filter(|n| *n <= frame_buf.len())
        .ok_or("WebP frame exceeds buffer")?;
    decoder.read_image(&mut frame_buf[..need]).map_err(io_err)?;
    check_cancel(cancelled)?;
    Ok(has_alpha)
}

struct AnmfFrame {
    rect: [u32; 4],
    blend: bool,
    dispose: bool,
    payload_start: u64,
    payload_len: u64,
    has_alph: bool,
}

#[derive(Default)]
struct Info {
    extent: [u32; 2],
    animated: bool,
    icc: Option<(u64, usize)>,
    exif: Option<(u64, usize)>,
    xmp: Option<(u64, usize)>,
    background: [u8; 4],
    frames: Vec<AnmfFrame>,
    frame_count: usize,
}
fn u24(bytes: &[u8]) -> u32 {
    u32::from(bytes[0]) | u32::from(bytes[1]) << 8 | u32::from(bytes[2]) << 16
}
fn header(input: &mut (impl Read + Seek), end: u64) -> Result<([u8; 4], u64, u64), String> {
    let mut chunk = [0; 8];
    input.read_exact(&mut chunk).map_err(err)?;
    let size = u64::from(u32::from_le_bytes(chunk[4..].try_into().unwrap()));
    let position = input.stream_position().map_err(err)?;
    let next = position
        .checked_add(size + (size & 1))
        .filter(|n| *n <= end)
        .ok_or("WebP chunk is outside the file")?;
    Ok((chunk[..4].try_into().unwrap(), size, next))
}
fn bitstream_extent(input: &mut impl Read, kind: [u8; 4], size: u64) -> Result<[u32; 2], String> {
    if &kind == b"VP8 " && size >= 10 {
        let mut h = [0; 10];
        input.read_exact(&mut h).map_err(err)?;
        if h[0] & 1 != 0 || h[3..6] != [0x9d, 1, 0x2a] {
            return Err("Invalid WebP VP8 frame".into());
        }
        Ok([
            u32::from(u16::from_le_bytes(h[6..8].try_into().unwrap()) & 0x3fff),
            u32::from(u16::from_le_bytes(h[8..10].try_into().unwrap()) & 0x3fff),
        ])
    } else if &kind == b"VP8L" && size >= 5 {
        let mut h = [0; 5];
        input.read_exact(&mut h).map_err(err)?;
        let bits = u32::from_le_bytes(h[1..].try_into().unwrap());
        if h[0] != 0x2f || bits >> 29 != 0 {
            return Err("Invalid WebP lossless frame".into());
        }
        Ok([(bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1])
    } else {
        Err("Incomplete WebP frame header".into())
    }
}

fn inspect(
    input: &mut Input<impl BufRead + Seek>,
    limits: DecodeLimits,
    mode: PhotoReadMode,
    cancelled: &AtomicBool,
) -> Result<Info, String> {
    check_cancel(cancelled)?;
    let mut riff = [0; 12];
    input.read_exact(&mut riff).map_err(err)?;
    if &riff[..4] != b"RIFF" || &riff[8..] != b"WEBP" {
        return Err("Invalid WebP signature".into());
    }
    let end = u64::from(u32::from_le_bytes(riff[4..8].try_into().unwrap())) + 8;
    if end < 20 || end > input.length {
        return Err("Incomplete WebP container".into());
    }
    let mut info = Info::default();
    let mut flags = None;
    let mut has_exif = false;
    let mut has_anim = false;
    let mut image = false;
    while input.stream_position().map_err(err)? < end {
        check_cancel(cancelled)?;
        let (kind, size, next) = header(input, end)?;
        let data_start = input.stream_position().map_err(err)?;
        match &kind {
            b"VP8X" => {
                if flags.is_some() || image || size != 10 {
                    return Err("Invalid WebP extended header".into());
                }
                let mut h = [0; 10];
                input.read_exact(&mut h).map_err(err)?;
                flags = Some(h[0]);
                info.animated = h[0] & 2 != 0;
                info.extent = [u24(&h[4..7]) + 1, u24(&h[7..10]) + 1];
                limits.extent(info.extent)?;
            }
            b"ICCP" => {
                if info.icc.is_some() || size == 0 || size > crate::MAX_ICC_BYTES as u64 {
                    return Err("Invalid WebP ICC profile chunk".into());
                }
                info.icc = Some((data_start, size as usize));
            }
            b"EXIF" => {
                if has_exif || size > crate::MAX_ICC_BYTES as u64 {
                    return Err("Invalid WebP EXIF chunk".into());
                }
                has_exif = true;
                if size > 0 {
                    info.exif = Some((data_start, size as usize));
                }
            }
            b"XMP " => {
                if info.xmp.is_none() && size > 0 && size <= layer_core::PhotoMetadata::MAX_BYTES as u64 {
                    info.xmp = Some((data_start, size as usize));
                }
            }
            b"ANIM" => {
                if has_anim || size != 6 || flags.is_none_or(|f| f & 2 == 0) {
                    return Err("Invalid WebP animation header".into());
                }
                let mut h = [0; 6];
                input.read_exact(&mut h).map_err(err)?;
                info.background = [h[2], h[1], h[0], h[3]];
                has_anim = true;
            }
            b"ANMF" => {
                if size < 24 || flags.is_none_or(|f| f & 2 == 0) {
                    return Err("Invalid WebP animation frame".into());
                }
                info.frame_count += 1;
                if mode == PhotoReadMode::Layered && info.frame_count > MAX_ANIMATION_FRAMES {
                    return Err(format!("WebP animation exceeds the {MAX_ANIMATION_FRAMES}-frame limit"));
                }
                if mode == PhotoReadMode::Layered || info.frames.is_empty() {
                    let mut h = [0; 16];
                    input.read_exact(&mut h).map_err(err)?;
                    let rect = [
                        u24(&h[..3]) * 2,
                        u24(&h[3..6]) * 2,
                        u24(&h[6..9]) + 1,
                        u24(&h[9..12]) + 1,
                    ];
                    if rect[0] + rect[2] > info.extent[0] || rect[1] + rect[3] > info.extent[1] {
                        return Err("WebP frame is outside its canvas".into());
                    }
                    let blend = h[15] & 2 == 0;
                    let dispose = h[15] & 1 != 0;
                    let frame_end = data_start + size;
                    let mut alph_start: Option<u64> = None;
                    let mut payload: Option<(u64, u64, bool)> = None;
                    while input.stream_position().map_err(err)? < frame_end {
                        check_cancel(cancelled)?;
                        let sub_start = input.stream_position().map_err(err)?;
                        if frame_end - sub_start < 8 {
                            return Err("WebP chunk is outside the file".into());
                        }
                        let mut sub_hdr = [0u8; 8];
                        input.read_exact(&mut sub_hdr).map_err(err)?;
                        let sub: [u8; 4] = sub_hdr[..4].try_into().unwrap();
                        let len = u64::from(u32::from_le_bytes(sub_hdr[4..].try_into().unwrap()));
                        let sub_data = sub_start + 8;
                        let sub_end = sub_data
                            .checked_add(len)
                            .filter(|n| *n <= frame_end)
                            .ok_or("WebP chunk is outside the file")?;
                        match &sub {
                            b"ALPH" => {
                                if alph_start.is_some() || payload.is_some() {
                                    return Err("Invalid WebP animation frame".into());
                                }
                                alph_start = Some(sub_start);
                            }
                            b"VP8 " | b"VP8L" => {
                                if payload.is_some() || (alph_start.is_some() && &sub == b"VP8L") {
                                    return Err("Invalid WebP animation frame".into());
                                }
                                if bitstream_extent(input, sub, len)? != [rect[2], rect[3]] {
                                    return Err("Inconsistent WebP frame dimensions".into());
                                }
                                let start = alph_start.unwrap_or(sub_start);
                                payload = Some((start, sub_end - start, alph_start.is_some()));
                            }
                            _ => (),
                        }
                        let after = sub_end.saturating_add(len & 1).min(frame_end);
                        input.seek(SeekFrom::Start(after)).map_err(err)?;
                    }
                    let (payload_start, payload_len, has_alph) =
                        payload.ok_or("WebP animation frame has no image")?;
                    info.frames.push(AnmfFrame {
                        rect,
                        blend,
                        dispose,
                        payload_start,
                        payload_len,
                        has_alph,
                    });
                }
                image = true;
            }
            b"VP8 " | b"VP8L" => {
                let extent = bitstream_extent(input, kind, size)?;
                limits.extent(extent)?;
                if flags.is_some() && info.extent != extent {
                    return Err("Inconsistent WebP image dimensions".into());
                }
                info.extent = extent;
                image = true;
            }
            _ => (),
        }
        input.seek(SeekFrom::Start(next)).map_err(err)?;
    }
    if !image || (info.animated && (!has_anim || info.frames.is_empty())) {
        return Err("WebP contains no image".into());
    }
    if flags.is_some_and(|f| f & 0x20 != 0) != info.icc.is_some() {
        return Err("The WebP declares an unreadable ICC profile".into());
    }
    if flags.is_some_and(|f| f & 8 != 0) != has_exif {
        return Err("Inconsistent WebP EXIF declaration".into());
    }
    Ok(info)
}
