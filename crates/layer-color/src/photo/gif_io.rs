use super::raster_io::Input;
use super::*;
use std::io::SeekFrom;
use std::sync::atomic::{AtomicBool, Ordering};

const CANCEL_CHUNK: usize = 4096;
const INIT_CHUNK: usize = 256 * 1024;
const LZ4_TABLE_BYTES: usize = 16 * 1024;
const INTERLACE: [(usize, usize); 4] = [(0, 8), (4, 8), (2, 4), (1, 2)];

struct CancelReader<'a, R> {
    inner: R,
    cancelled: &'a AtomicBool,
}
impl<R: Read> Read for CancelReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(std::io::Error::other("Image operation cancelled"));
        }
        let cap = buf.len().min(CANCEL_CHUNK);
        self.inner.read(&mut buf[..cap])
    }
}
impl<R: BufRead> BufRead for CancelReader<'_, R> {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(std::io::Error::other("Image operation cancelled"));
        }
        let buf = self.inner.fill_buf()?;
        Ok(&buf[..buf.len().min(CANCEL_CHUNK)])
    }
    fn consume(&mut self, amt: usize) {
        self.inner.consume(amt);
    }
}
impl<R: Seek> Seek for CancelReader<'_, R> {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(std::io::Error::other("Image operation cancelled"));
        }
        self.inner.seek(pos)
    }
}

struct GifSummary {
    extent: [u32; 2],
    frames: usize,
    max_frame_area: usize,
    max_prev_area: usize,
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

pub(super) fn read(
    input: impl BufRead + Seek,
    limits: DecodeLimits,
    cancelled: &AtomicBool,
) -> Result<DecodedPhoto, String> {
    let mut layered = read_gif(input, limits, limits.codec_bytes, None, PhotoReadMode::Single, cancelled, None)?;
    let first_frame = layered.omissions.contains(&PhotoOmission::FirstFrameOnly);
    let source = layered.frames.pop().ok_or("GIF contains no image frame")?.source;
    Ok(DecodedPhoto { reservation: None, source, metadata: layered.metadata, first_frame, primary_image: false })
}

pub(super) fn read_layers(
    input: impl BufRead + Seek,
    limits: DecodeLimits,
    cancelled: &AtomicBool,
    budget: Option<&layer_core::MemoryBudget>,
) -> Result<DecodedLayeredPhoto, String> {
    read_gif(input, limits, limits.per_buffer().codec_bytes, Some(limits.codec_bytes), PhotoReadMode::Layered, cancelled, budget)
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

fn tile_scratch_bytes() -> Result<usize, String> {
    let tile_raw = (layer_core::raster::TILE_SIZE as usize) * (layer_core::raster::TILE_SIZE as usize) * 4;
    let max_tile = layer_core::raster::TileBlob::max_compressed_len(SourceInterpretation {
        channels: SourceChannels::Rgba,
        depth: SampleDepth::U8,
        profile: ColorProfile::default(),
        profile_assumed: true,
    }.descriptor()).ok_or("Image size overflow")?;
    tile_raw
        .checked_add(max_tile)
        .and_then(|n| n.checked_add(LZ4_TABLE_BYTES))
        .ok_or_else(|| "Image size overflow".into())
}

pub(super) fn layered_working_bytes(
    extent: [u32; 2],
    max_frame_area: usize,
    max_prev_area: usize,
    encoded: u64,
) -> Result<usize, String> {
    let (extent_w, extent_h) = (extent[0] as usize, extent[1] as usize);
    let canvas_bytes = extent_w.checked_mul(extent_h).and_then(|n| n.checked_mul(4)).ok_or("Image size overflow")?;
    let prev_buf_bytes = max_prev_area.checked_mul(4).ok_or("Image size overflow")?;
    let band_bytes = extent_w.checked_mul(4).and_then(|n| n.checked_mul(layer_core::raster::TILE_SIZE as usize)).ok_or("Image size overflow")?;
    let encoded_work = usize::try_from(encoded.saturating_mul(2)).map_err(|_| "The decoded image exceeds the codec budget")?;
    [canvas_bytes, max_frame_area, prev_buf_bytes, band_bytes, tile_scratch_bytes()?, encoded_work, 65536]
        .into_iter()
        .try_fold(0usize, usize::checked_add)
        .ok_or_else(|| "The decoded image exceeds the codec budget".into())
}

fn admit_total(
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

#[allow(clippy::too_many_arguments)]
fn composite_indexed(
    canvas: &mut [u8],
    extent_w: usize,
    rect: [usize; 4],
    interlaced: bool,
    transparent: Option<u8>,
    preserve_transparent_rgb: bool,
    palette: &[u8],
    indices: &[u8],
    cancelled: &AtomicBool,
) -> Result<(), String> {
    let [left, top, width, height] = rect;
    let mut paint_row = |src_y: usize, dst_y: usize| -> Result<(), String> {
        if src_y & 15 == 0 {
            check_cancel(cancelled)?;
        }
        let dst_start = ((top + dst_y) * extent_w + left) * 4;
        let dst_pixels = canvas[dst_start..dst_start + width * 4].as_chunks_mut::<4>().0;
        let src_row = &indices[src_y * width..(src_y + 1) * width];
        for (dst, &idx) in dst_pixels.iter_mut().zip(src_row) {
            let at = usize::from(idx) * 3;
            match palette.get(at..at + 3) {
                Some(rgb) if transparent == Some(idx) => {
                    if preserve_transparent_rgb {
                        *dst = [rgb[0], rgb[1], rgb[2], 0];
                    }
                }
                Some(rgb) => *dst = [rgb[0], rgb[1], rgb[2], 255],
                None => {
                    if preserve_transparent_rgb {
                        *dst = [0, 0, 0, 0];
                    }
                }
            }
        }
        Ok(())
    };
    if interlaced {
        let mut src_y = 0usize;
        for (start, step) in INTERLACE {
            let mut dst_y = start;
            while dst_y < height {
                paint_row(src_y, dst_y)?;
                src_y += 1;
                dst_y += step;
            }
        }
    } else {
        for y in 0..height {
            paint_row(y, y)?;
        }
    }
    Ok(())
}

fn read_gif(
    input: impl BufRead + Seek,
    limits: DecodeLimits,
    working_limit: usize,
    job_limit: Option<usize>,
    mode: PhotoReadMode,
    cancelled: &AtomicBool,
    budget: Option<&layer_core::MemoryBudget>,
) -> Result<DecodedLayeredPhoto, String> {
    check_cancel(cancelled)?;
    let io_err = |e: gif::DecodingError| check_cancel(cancelled).err().unwrap_or_else(|| err(e));
    let input_limits = DecodeLimits { codec_bytes: working_limit, ..limits };
    let mut input = Input::new(CancelReader { inner: input, cancelled }, input_limits)?;
    let summary = inspect(&mut input, input_limits, mode, cancelled)?;
    let encoded = input.length;
    input.rewind().map_err(err)?;

    let extent = summary.extent;
    let (extent_w, extent_h) = (extent[0] as usize, extent[1] as usize);
    let target_frames = if mode == PhotoReadMode::Layered { summary.frames } else { 1 };
    let (tiles_per_frame, max_save_tiles) = check_save_slots(extent, target_frames)?;

    let canvas_bytes = extent_w.checked_mul(extent_h).and_then(|n| n.checked_mul(4)).ok_or("Image size overflow")?;
    let index_buf_bytes = summary.max_frame_area;
    let prev_buf_bytes = if mode == PhotoReadMode::Layered {
        summary.max_prev_area.checked_mul(4).ok_or("Image size overflow")?
    } else {
        0
    };
    let band_bytes = extent_w.checked_mul(4).and_then(|n| n.checked_mul(layer_core::raster::TILE_SIZE as usize)).ok_or("Image size overflow")?;
    let tile_scratch = tile_scratch_bytes()?;
    let encoded_work = usize::try_from(encoded.saturating_mul(2)).map_err(|_| "The decoded image exceeds the codec budget")?;
    let source_overhead = layer_core::color::source::source_index_bytes(tiles_per_frame);
    let combined_limit = working_limit.saturating_add(limits.source_bytes);
    let mut single_pack_base = 0usize;
    let working_bytes = if mode == PhotoReadMode::Single {
        let decode_work = [canvas_bytes, index_buf_bytes, encoded_work, 65536]
            .into_iter()
            .try_fold(0usize, usize::checked_add)
            .ok_or("The decoded image exceeds the codec budget")?;
        single_pack_base = [canvas_bytes, band_bytes, tile_scratch, source_overhead]
            .into_iter()
            .try_fold(0usize, usize::checked_add)
            .ok_or("The decoded image exceeds the codec budget")?;
        if decode_work > working_limit || single_pack_base > combined_limit {
            return Err("The decoded image exceeds the codec budget".into());
        }
        decode_work
    } else {
        let work = layered_working_bytes(extent, index_buf_bytes, summary.max_prev_area, encoded)?;
        if work > working_limit {
            return Err("The decoded image exceeds the codec budget".into());
        }
        work
    };

    let reservation = budget
        .map(|b| b.admit_import(working_bytes as u64).ok_or(layer_core::MEMORY_BUDGET_EXCEEDED))
        .transpose()?;
    admit_total(reservation.as_ref(), job_limit, working_bytes, 0)?;

    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::Indexed);
    options.check_lzw_end_code(mode == PhotoReadMode::Layered);
    options.set_memory_limit(gif::MemoryLimit::Bytes(
        std::num::NonZeroU64::new(working_limit as u64).ok_or("The GIF codec budget is empty")?,
    ));
    let mut decoder = options.read_info(input).map_err(&io_err)?;
    check_cancel(cancelled)?;
    if [u32::from(decoder.width()), u32::from(decoder.height())] != extent {
        return Err("Invalid GIF logical screen".into());
    }
    let interpretation = interpretation(SourceChannels::Rgba, SampleDepth::U8, decoder.icc_profile().map(Vec::from))?;
    let mut retained_bytes = match &interpretation.profile { ColorProfile::Icc(bytes) => bytes.len(), _ => 0 };
    if mode == PhotoReadMode::Single {
        single_pack_base = single_pack_base
            .checked_add(retained_bytes)
            .filter(|n| *n <= combined_limit)
            .ok_or("The decoded image exceeds the codec budget")?;
    } else {
        if retained_bytes > limits.source_bytes {
            return Err(layer_core::MEMORY_BUDGET_EXCEEDED.into());
        }
        admit_total(reservation.as_ref(), job_limit, working_bytes, retained_bytes)?;
    }
    check_cancel(cancelled)?;

    let mut canvas = allocate_cancellable(canvas_bytes, cancelled)?;
    let mut index_buf = allocate_cancellable(index_buf_bytes, cancelled)?;
    let mut prev_buf = if prev_buf_bytes > 0 { allocate_cancellable(prev_buf_bytes, cancelled)? } else { Vec::new() };
    let mut screen_bg = [0u8; 4];

    if mode == PhotoReadMode::Single {
        let info = decoder.next_frame_info().map_err(&io_err)?.ok_or("Incomplete GIF animation")?;
        check_cancel(cancelled)?;
        let (left, top, width, height) = (info.left as usize, info.top as usize, info.width as usize, info.height as usize);
        let pixels = width.checked_mul(height).ok_or("Image size overflow")?;
        if width == 0 || height == 0 || left + width > extent_w || top + height > extent_h || pixels > index_buf.len() {
            return Err("GIF frame is outside its logical screen".into());
        }
        let (transparent, interlaced) = (info.transparent, info.interlaced);
        if transparent.is_none()
            && let Some(bg) = decoder.bg_color()
            && let Some(rgb) = decoder.global_palette().and_then(|p| p.get(bg * 3..bg * 3 + 3))
        {
            screen_bg = [rgb[0], rgb[1], rgb[2], 255];
            for chunk in canvas.chunks_mut(INIT_CHUNK) {
                check_cancel(cancelled)?;
                chunk.as_chunks_mut::<4>().0.fill(screen_bg);
            }
        }
        if !decoder.fill_buffer(&mut index_buf[..pixels]).map_err(&io_err)? {
            return Err("Incomplete GIF frame".into());
        }
        check_cancel(cancelled)?;
        let palette = decoder.palette().map_err(&io_err)?;
        composite_indexed(&mut canvas, extent_w, [left, top, width, height], interlaced, transparent, true, palette, &index_buf[..pixels], cancelled)?;
        drop((prev_buf, index_buf, decoder));
        let payload_limit = limits.source_bytes.min(combined_limit.saturating_sub(single_pack_base));
        let mut builder = SourceBuilder::new(extent, interpretation, payload_limit)?;
        for (y, row) in canvas.chunks_exact(extent_w * 4).enumerate() {
            if y & 15 == 0 { check_cancel(cancelled)?; }
            builder.push_row_with(row, |_| check_cancel(cancelled))?;
        }
        let source = builder.finish()?;
        check_cancel(cancelled)?;
        let omissions = if summary.frames > 1 { vec![PhotoOmission::FirstFrameOnly] } else { Vec::new() };
        return Ok(DecodedLayeredPhoto { extent, frames: vec![DecodedFrame { source, offset: [0, 0] }], metadata: Default::default(), omissions, reservation });
    }

    let mut frames = Vec::with_capacity(target_frames);
    let mut used_save_tiles = 0usize;

    for index in 0..target_frames {
        check_cancel(cancelled)?;
        let info = decoder.next_frame_info().map_err(&io_err)?.ok_or("Incomplete GIF animation")?;
        check_cancel(cancelled)?;
        let (left, top, width, height) = (info.left as usize, info.top as usize, info.width as usize, info.height as usize);
        let pixels = width.checked_mul(height).ok_or("Image size overflow")?;
        if width == 0 || height == 0 || left + width > extent_w || top + height > extent_h || pixels > index_buf.len() {
            return Err("GIF frame is outside its logical screen".into());
        }
        let (dispose, transparent, interlaced) = (info.dispose, info.transparent, info.interlaced);

        if index == 0
            && transparent.is_none()
            && let Some(bg) = decoder.bg_color()
            && let Some(rgb) = decoder.global_palette().and_then(|p| p.get(bg * 3..bg * 3 + 3))
        {
            screen_bg = [rgb[0], rgb[1], rgb[2], 255];
            for chunk in canvas.chunks_mut(INIT_CHUNK) {
                check_cancel(cancelled)?;
                chunk.as_chunks_mut::<4>().0.fill(screen_bg);
            }
        }

        let has_next = index + 1 < target_frames;
        let prev_need = pixels.checked_mul(4).ok_or("Image size overflow")?;
        if has_next && dispose == gif::DisposalMethod::Previous {
            if prev_need > prev_buf.len() { return Err("Invalid GIF disposal state".into()); }
            for y in 0..height {
                if y & 15 == 0 { check_cancel(cancelled)?; }
                let src = ((top + y) * extent_w + left) * 4;
                prev_buf[y * width * 4..(y + 1) * width * 4].copy_from_slice(&canvas[src..src + width * 4]);
            }
        }

        if !decoder.fill_buffer(&mut index_buf[..pixels]).map_err(&io_err)? {
            return Err("Incomplete GIF frame".into());
        }
        if decoder.fill_buffer(&mut [0u8; 1]).map_err(&io_err)? {
            return Err("GIF frame contains trailing pixel data".into());
        }
        check_cancel(cancelled)?;

        let palette = decoder.palette().map_err(&io_err)?;
        composite_indexed(&mut canvas, extent_w, [left, top, width, height], interlaced, transparent, false, palette, &index_buf[..pixels], cancelled)?;

        used_save_tiles = used_save_tiles.checked_add(tiles_per_frame).filter(|n| *n <= max_save_tiles).ok_or(layer_core::SAVE_CAPACITY_EXCEEDED)?;
        let min_next = retained_bytes.checked_add(source_overhead).filter(|n| *n <= limits.source_bytes).ok_or(layer_core::MEMORY_BUDGET_EXCEEDED)?;
        admit_total(reservation.as_ref(), job_limit, working_bytes, min_next)?;
        let mut builder = SourceBuilder::new(extent, interpretation.clone(), limits.source_bytes.saturating_sub(min_next))?;
        for (y, row) in canvas.chunks_exact(extent_w * 4).enumerate() {
            if y & 15 == 0 { check_cancel(cancelled)?; }
            builder.push_row_with(row, |tile_bytes| {
                check_cancel(cancelled)?;
                let next_retained = min_next.checked_add(tile_bytes).ok_or(layer_core::MEMORY_BUDGET_EXCEEDED)?;
                admit_total(reservation.as_ref(), job_limit, working_bytes, next_retained)
            })?;
        }
        let source = builder.finish()?;
        retained_bytes = min_next.checked_add(source.resident_bytes()).filter(|n| *n <= limits.source_bytes).ok_or(layer_core::MEMORY_BUDGET_EXCEEDED)?;
        admit_total(reservation.as_ref(), job_limit, working_bytes, retained_bytes)?;
        frames.push(DecodedFrame { source, offset: [0, 0] });

        if has_next {
            match dispose {
                gif::DisposalMethod::Background => {
                    let fill = if transparent.is_some() { [0, 0, 0, 0] } else { screen_bg };
                    for y in 0..height {
                        if y & 15 == 0 { check_cancel(cancelled)?; }
                        let dst = ((top + y) * extent_w + left) * 4;
                        canvas[dst..dst + width * 4].as_chunks_mut::<4>().0.fill(fill);
                    }
                }
                gif::DisposalMethod::Previous => for y in 0..height {
                    if y & 15 == 0 { check_cancel(cancelled)?; }
                    let dst = ((top + y) * extent_w + left) * 4;
                    canvas[dst..dst + width * 4].copy_from_slice(&prev_buf[y * width * 4..(y + 1) * width * 4]);
                },
                gif::DisposalMethod::Any | gif::DisposalMethod::Keep => {}
            }
        }
    }

    check_cancel(cancelled)?;
    if decoder.next_frame_info().map_err(&io_err)?.is_some() {
        return Err("Unexpected trailing GIF frame".into());
    }

    drop((prev_buf, index_buf, canvas, decoder));
    if let Some(reservation) = &reservation {
        let final_bytes = layer_core::color::source::resident_source_bytes(frames.iter().map(|f| &f.source));
        if !reservation.resize(final_bytes as u64) {
            return Err(layer_core::MEMORY_BUDGET_EXCEEDED.into());
        }
    }
    check_cancel(cancelled)?;
    let omissions = if frames.len() > 1 { vec![PhotoOmission::AnimationTimingLost] } else { Vec::new() };
    Ok(DecodedLayeredPhoto { extent, frames, metadata: Default::default(), omissions, reservation })
}

fn byte(input: &mut impl Read) -> Result<u8, String> {
    let mut byte = [0];
    input.read_exact(&mut byte).map_err(err)?;
    Ok(byte[0])
}

fn blocks(input: &mut (impl Read + Seek), cap: u64, cancelled: &AtomicBool) -> Result<(), String> {
    let mut length = 0;
    loop {
        check_cancel(cancelled)?;
        let count = byte(input)?;
        if count == 0 { return Ok(()); }
        length += u64::from(count);
        if length > cap { return Err("GIF metadata exceeds the codec budget".into()); }
        input.seek(SeekFrom::Current(i64::from(count))).map_err(err)?;
    }
}

fn inspect(
    input: &mut Input<impl BufRead + Seek>,
    limits: DecodeLimits,
    mode: PhotoReadMode,
    cancelled: &AtomicBool,
) -> Result<GifSummary, String> {
    check_cancel(cancelled)?;
    let mut header = [0; 13];
    input.read_exact(&mut header).map_err(err)?;
    if !matches!(&header[..6], b"GIF87a" | b"GIF89a") { return Err("Invalid GIF signature".into()); }
    let width = u32::from(u16::from_le_bytes(header[6..8].try_into().unwrap()));
    let height = u32::from(u16::from_le_bytes(header[8..10].try_into().unwrap()));
    limits.extent([width, height])?;
    if header[10] & 0x80 != 0 {
        input.seek(SeekFrom::Current(3 * (2i64 << (header[10] & 7)))).map_err(err)?;
    }
    let (mut frames, mut max_frame_area, mut max_prev_area, mut last_prev_area) = (0usize, 0usize, 0usize, 0usize);
    let (mut has_icc, mut pending_dispose) = (false, 0u8);
    loop {
        check_cancel(cancelled)?;
        match byte(input)? {
            0x3b => {
                if frames == 0 {
                    return Err("GIF contains no image frame".into());
                }
                if mode == PhotoReadMode::Layered && input.stream_position().map_err(err)? != input.length {
                    return Err("Unexpected data after GIF trailer".into());
                }
                return Ok(GifSummary { extent: [width, height], frames, max_frame_area, max_prev_area });
            }
            0x2c => {
                let mut frame = [0; 9];
                input.read_exact(&mut frame).map_err(err)?;
                let value = |i| u32::from(u16::from_le_bytes(frame[i..i + 2].try_into().unwrap()));
                let (left, top, fw, fh) = (value(0), value(2), value(4), value(6));
                if fw == 0 || fh == 0 || left + fw > width || top + fh > height {
                    return Err("GIF frame is outside its logical screen".into());
                }
                let area = (fw as usize).checked_mul(fh as usize).ok_or("Image dimensions overflow")?;
                if mode == PhotoReadMode::Layered {
                    if frames > 0 { max_prev_area = max_prev_area.max(last_prev_area); }
                    max_frame_area = max_frame_area.max(area);
                    last_prev_area = if pending_dispose == 3 { area } else { 0 };
                } else if frames == 0 {
                    max_frame_area = area;
                }
                pending_dispose = 0;
                if frame[8] & 0x80 != 0 {
                    input.seek(SeekFrom::Current(3 * (2i64 << (frame[8] & 7)))).map_err(err)?;
                }
                if !(2..=8).contains(&byte(input)?) { return Err("Invalid GIF LZW code size".into()); }
                blocks(input, input.length, cancelled)?;
                frames += 1;
                if mode == PhotoReadMode::Layered && frames > MAX_ANIMATION_FRAMES {
                    return Err(format!("GIF exceeds the {MAX_ANIMATION_FRAMES}-frame import limit"));
                }
            }
            0x21 => match byte(input)? {
                0xf9 => {
                    let count = byte(input)?;
                    if count == 4 {
                        let mut gce = [0u8; 4];
                        input.read_exact(&mut gce).map_err(err)?;
                        pending_dispose = (gce[0] >> 2) & 7;
                        blocks(input, limits.codec_bytes as u64, cancelled)?;
                    } else if count != 0 {
                        input.seek(SeekFrom::Current(i64::from(count))).map_err(err)?;
                        blocks(input, limits.codec_bytes as u64, cancelled)?;
                    }
                }
                0xff => {
                    if byte(input)? != 11 { return Err("Invalid GIF application extension".into()); }
                    let mut application = [0; 11];
                    input.read_exact(&mut application).map_err(err)?;
                    let icc = &application == b"ICCRGBG1012";
                    if icc && (has_icc || frames != 0) {
                        return Err("GIF ICC profile must occur once before image frames".into());
                    }
                    has_icc |= icc;
                    blocks(input, if icc { crate::MAX_ICC_BYTES as u64 } else { limits.codec_bytes as u64 }, cancelled)?;
                }
                0x01 => return Err("GIF plain-text rendering is not supported for photo import".into()),
                _ => blocks(input, limits.codec_bytes as u64, cancelled)?,
            },
            _ => return Err("Invalid GIF block".into()),
        }
    }
}
