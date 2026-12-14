use super::raster_io::{
    CancelReader, admit_total, allocate_cancellable, blend_over_u8, blend_over_u16_be_into_le,
    check_save_slots, pack_frame, tile_scratch_bytes,
};
use super::*;
use std::io::SeekFrom;
use std::sync::atomic::AtomicBool;

struct ApngSummary {
    num_frames: usize,
    max_prev_area: usize,
}

struct PngScan {
    has_icc: bool,
    animated: Option<ApngSummary>,
}

struct PngHeaderMeta {
    extent: [u32; 2],
    interlaced: bool,
    exif: super::metadata::Exif,
    photo: layer_core::PhotoMetadata,
    interpretation: SourceInterpretation,
}

pub(super) fn read<S: super::sink::PhotoSink>(
    mut input: impl BufRead + Seek,
    limits: DecodeLimits,
    sink: &S,
    cancelled: &AtomicBool,
) -> Result<(S::Output, layer_core::PhotoMetadata, bool), String> {
    check_cancel(cancelled)?;
    let scan = inspect_png(&mut input, limits, PhotoReadMode::Single, cancelled)?;
    if let Some(apng) = scan.animated {
        let mut layered = read_apng(input, scan.has_icc, apng, limits, limits.codec_bytes, None, PhotoReadMode::Single, cancelled, None)?;
        let frame = layered.frames.pop().ok_or("APNG contains no animation frames")?.source;
        let resolution = frame.resolution;
        let first_frame = layered.omissions.contains(&PhotoOmission::FirstFrameOnly);
        return Ok((sink.whole(frame, resolution, 1, |_| limits.source_bytes)?, layered.metadata, first_frame));
    }
    let io_err = |e: png::DecodingError| check_cancel(cancelled).err().unwrap_or_else(|| err(e));
    let mut decoder = png::Decoder::new_with_limits(
        CancelReader { inner: input, cancelled },
        png::Limits { bytes: limits.codec_bytes },
    );
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info().map_err(&io_err)?;
    let info = reader.info();
    if scan.has_icc && info.icc_profile.is_none() && info.coding_independent_code_points.is_none() {
        return Err("The PNG declares an unreadable ICC profile".into());
    }
    let extent = [info.width, info.height];
    let (exif, photo) = parse_png_metadata(info)?;
    limits.extent(extent)?;
    if let Some(cicp) = info.coding_independent_code_points
        && matches!(cicp.transfer_function, 16 | 18)
    {
        let source = super::hdr_png::read(reader, limits, cancelled)?;
        return Ok((sink.whole(source, exif.resolution, exif.orientation, |_| limits.source_bytes)?, photo, false));
    }
    let interpretation = parse_png_interpretation(&reader)?;
    let depth = interpretation.depth;
    let row_bytes = extent[0] as usize * interpretation.pixel_bytes();
    let mut builder = sink.start(extent, interpretation, limits.source_bytes)?;
    if reader.info().interlaced {
        let size = reader.output_buffer_size().filter(|n| *n <= limits.codec_bytes)
            .ok_or("Interlaced PNG exceeds the decoded-image budget")?;
        let mut frame = allocate_cancellable(size, cancelled)?;
        reader.next_frame(&mut frame).map_err(&io_err)?;
        for (y, row) in frame.chunks_exact_mut(row_bytes).enumerate() {
            if y & 15 == 0 { check_cancel(cancelled)?; }
            if depth == SampleDepth::U16 { swap_u16(row); }
            sink.push(&mut builder, row)?;
        }
    } else {
        let mut converted = Vec::new();
        while let Some(row) = reader.next_row().map_err(&io_err)? {
            check_cancel(cancelled)?;
            if depth == SampleDepth::U16 {
                converted.clear();
                converted.extend_from_slice(row.data());
                swap_u16(&mut converted);
                sink.push(&mut builder, &converted)?;
            } else {
                sink.push(&mut builder, row.data())?;
            }
        }
    }
    reader.finish().map_err(&io_err)?;
    Ok((sink.finish(builder, exif.resolution, exif.orientation, |_| limits.source_bytes)?, photo, false))
}

pub(super) fn read_layers(
    mut input: impl BufRead + Seek,
    limits: DecodeLimits,
    cancelled: &AtomicBool,
    budget: Option<&layer_core::MemoryBudget>,
) -> Result<DecodedLayeredPhoto, String> {
    check_cancel(cancelled)?;
    let working_limit = limits.per_buffer().codec_bytes;
    let scan = inspect_png(&mut input, DecodeLimits { codec_bytes: working_limit, ..limits }, PhotoReadMode::Layered, cancelled)?;
    let Some(apng) = scan.animated else {
        return super::raster_io::reserve_single_layered(limits, budget, || {
            let (source, metadata, first_frame) = read(input, limits.per_buffer(), &sink::FullSource, cancelled)?;
            Ok(DecodedPhoto { reservation: None, source, metadata, first_frame, primary_image: false })
        });
    };
    read_apng(input, scan.has_icc, apng, limits, working_limit, Some(limits.codec_bytes), PhotoReadMode::Layered, cancelled, budget)
}

fn parse_png_metadata(info: &png::Info<'_>) -> Result<(super::metadata::Exif, layer_core::PhotoMetadata), String> {
    let mut exif = info
        .exif_metadata
        .as_deref()
        .map(super::metadata::exif)
        .transpose()?
        .unwrap_or_default();
    let xmp = info.utf8_text.iter().find(|t| t.keyword == XMP_KEYWORD).and_then(|chunk| {
        let mut chunk = chunk.clone();
        chunk.decompress_text_with_limit(layer_core::PhotoMetadata::MAX_BYTES).ok()?;
        chunk.get_text().ok().map(String::into_bytes)
    });
    let photo = super::metadata::collect(
        info.exif_metadata.as_deref().and_then(|e| super::exif::read_block(e).ok()),
        xmp,
        None,
    );
    exif.resolution = match info.pixel_dims {
        Some(p) if p.unit == png::Unit::Meter && p.xppu > 0 && p.yppu > 0 => {
            Some(layer_core::ImageResolution {
                unit: layer_core::ResolutionUnit::Metre,
                density: [[p.xppu, 1], [p.yppu, 1]],
            })
        }
        Some(_) => None,
        None => exif.resolution,
    };
    Ok((exif, photo))
}

fn parse_png_interpretation<R: BufRead + Seek>(reader: &png::Reader<R>) -> Result<SourceInterpretation, String> {
    let (color, depth) = reader.output_color_type();
    let channels = match color {
        png::ColorType::Grayscale => SourceChannels::Gray,
        png::ColorType::GrayscaleAlpha => SourceChannels::GrayAlpha,
        png::ColorType::Rgb => SourceChannels::Rgb,
        png::ColorType::Rgba => SourceChannels::Rgba,
        _ => return Err("PNG palette expansion failed".into()),
    };
    let depth = match depth {
        png::BitDepth::Eight => SampleDepth::U8,
        png::BitDepth::Sixteen => SampleDepth::U16,
        _ => return Err("Unsupported PNG sample depth".into()),
    };
    let (profile, profile_assumed) = interpretation_from_tags(reader.info())?;
    check_channels(channels, &profile)?;
    Ok(SourceInterpretation { channels, depth, profile, profile_assumed })
}

fn open_apng_reader<'a, R: BufRead + Seek>(
    input: R,
    has_icc: bool,
    limits: DecodeLimits,
    working_limit: usize,
    cancelled: &'a AtomicBool,
) -> Result<(png::Reader<CancelReader<'a, R>>, PngHeaderMeta), String> {
    let io_err = |e: png::DecodingError| check_cancel(cancelled).err().unwrap_or_else(|| err(e));
    let mut decoder = png::Decoder::new_with_limits(
        CancelReader { inner: input, cancelled },
        png::Limits { bytes: working_limit },
    );
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA);
    let reader = decoder.read_info().map_err(io_err)?;
    let info = reader.info();
    if has_icc && info.icc_profile.is_none() && info.coding_independent_code_points.is_none() {
        return Err("The PNG declares an unreadable ICC profile".into());
    }
    let extent = [info.width, info.height];
    limits.extent(extent)?;
    if let Some(cicp) = info.coding_independent_code_points
        && matches!(cicp.transfer_function, 16 | 18)
    {
        return Err("Animated HDR PNG is not supported".into());
    }
    let (exif, photo) = parse_png_metadata(info)?;
    let interpretation = parse_png_interpretation(&reader)?;
    let interlaced = info.interlaced;
    Ok((reader, PngHeaderMeta { extent, interlaced, exif, photo, interpretation }))
}

fn apng_frame_rect(fc: &png::FrameControl, extent: [u32; 2]) -> Result<[usize; 4], String> {
    if fc.width == 0
        || fc.height == 0
        || fc.x_offset.checked_add(fc.width).is_none_or(|x| x > extent[0])
        || fc.y_offset.checked_add(fc.height).is_none_or(|y| y > extent[1])
    {
        return Err("APNG frame is outside its canvas".into());
    }
    Ok([fc.x_offset as usize, fc.y_offset as usize, fc.width as usize, fc.height as usize])
}

fn composite_apng_row(dst: &mut [u8], src: &[u8], blend: png::BlendOp, is_u16: bool, pixel_bytes: usize) {
    match blend {
        png::BlendOp::Source => {
            dst.copy_from_slice(src);
            if is_u16 {
                swap_u16(dst);
            }
        }
        png::BlendOp::Over if !is_u16 => {
            for (s, d) in src.chunks_exact(pixel_bytes).zip(dst.chunks_exact_mut(pixel_bytes)) {
                blend_over_u8(s, d);
            }
        }
        png::BlendOp::Over => {
            for (s, d) in src.chunks_exact(pixel_bytes).zip(dst.chunks_exact_mut(pixel_bytes)) {
                blend_over_u16_be_into_le(s, d);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn decode_apng_frame<R: BufRead + Seek>(
    reader: &mut png::Reader<R>,
    canvas: &mut [u8],
    frame_buf: &mut [u8],
    extent: [u32; 2],
    fc: &png::FrameControl,
    interlaced: bool,
    interpretation: &SourceInterpretation,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    let io_err = |e: png::DecodingError| check_cancel(cancelled).err().unwrap_or_else(|| err(e));
    let [fx, fy, fw, fh] = apng_frame_rect(fc, extent)?;
    let pixel_bytes = interpretation.pixel_bytes();
    let is_u16 = interpretation.depth == SampleDepth::U16;
    let extent_w = extent[0] as usize;
    let sub_row_bytes = fw * pixel_bytes;
    if interlaced {
        let out = reader.next_frame(frame_buf).map_err(&io_err)?;
        check_cancel(cancelled)?;
        if out.width != fc.width || out.height != fc.height {
            return Err("Inconsistent APNG frame dimensions".into());
        }
        let stride = extent_w * pixel_bytes;
        for y in 0..fh {
            if y & 15 == 0 {
                check_cancel(cancelled)?;
            }
            let src = &frame_buf[y * stride..y * stride + sub_row_bytes];
            let dst_start = ((fy + y) * extent_w + fx) * pixel_bytes;
            composite_apng_row(&mut canvas[dst_start..dst_start + sub_row_bytes], src, fc.blend_op, is_u16, pixel_bytes);
        }
    } else {
        for y in 0..fh {
            if y & 15 == 0 {
                check_cancel(cancelled)?;
            }
            let row = reader.next_row().map_err(&io_err)?.ok_or("Incomplete APNG frame")?;
            if row.data().len() != sub_row_bytes {
                return Err("Inconsistent APNG frame dimensions".into());
            }
            let dst_start = ((fy + y) * extent_w + fx) * pixel_bytes;
            composite_apng_row(&mut canvas[dst_start..dst_start + sub_row_bytes], row.data(), fc.blend_op, is_u16, pixel_bytes);
        }
        if reader.next_row().map_err(&io_err)?.is_some() {
            return Err("Inconsistent APNG frame dimensions".into());
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn read_apng(
    input: impl BufRead + Seek,
    has_icc: bool,
    apng: ApngSummary,
    limits: DecodeLimits,
    working_limit: usize,
    job_limit: Option<usize>,
    mode: PhotoReadMode,
    cancelled: &AtomicBool,
    budget: Option<&layer_core::MemoryBudget>,
) -> Result<DecodedLayeredPhoto, String> {
    let io_err = |e: png::DecodingError| check_cancel(cancelled).err().unwrap_or_else(|| err(e));
    let (mut reader, meta) = open_apng_reader(input, has_icc, limits, working_limit, cancelled)?;
    let target_frames = if mode == PhotoReadMode::Layered { apng.num_frames } else { 1 };
    let (tiles_per_frame, max_save_tiles) = check_save_slots(meta.extent, target_frames)?;
    let pixel_bytes = meta.interpretation.pixel_bytes();
    let (extent_w, extent_h) = (meta.extent[0] as usize, meta.extent[1] as usize);
    let canvas_bytes = extent_w.checked_mul(extent_h).and_then(|n| n.checked_mul(pixel_bytes)).ok_or("Image size overflow")?;
    let frame_buf_bytes = if meta.interlaced { reader.output_buffer_size().ok_or("Image size overflow")? } else { 0 };
    let prev_buf_bytes = if mode == PhotoReadMode::Layered {
        apng.max_prev_area.checked_mul(pixel_bytes).ok_or("Image size overflow")?
    } else {
        0
    };
    let band_bytes = extent_w.checked_mul(pixel_bytes).and_then(|n| n.checked_mul(layer_core::raster::TILE_SIZE as usize)).ok_or("Image size overflow")?;
    let working_bytes = [canvas_bytes, frame_buf_bytes, prev_buf_bytes, band_bytes, tile_scratch_bytes(&meta.interpretation)?, 65536]
        .into_iter().try_fold(0usize, usize::checked_add).ok_or("The decoded image exceeds the codec budget")?;
    if working_bytes > working_limit {
        return Err("The decoded image exceeds the codec budget".into());
    }
    let mut retained_bytes = match &meta.interpretation.profile { ColorProfile::Icc(bytes) => bytes.len(), _ => 0 };
    if retained_bytes > limits.source_bytes {
        return Err(layer_core::MEMORY_BUDGET_EXCEEDED.into());
    }
    let reservation = budget.map(|b| b.admit_import(working_bytes as u64).ok_or(layer_core::MEMORY_BUDGET_EXCEEDED)).transpose()?;
    admit_total(reservation.as_ref(), job_limit, working_bytes, retained_bytes)?;
    check_cancel(cancelled)?;

    let mut canvas = allocate_cancellable(canvas_bytes, cancelled)?;
    let mut frame_buf = if frame_buf_bytes > 0 { allocate_cancellable(frame_buf_bytes, cancelled)? } else { Vec::new() };
    let mut prev_buf = if prev_buf_bytes > 0 { allocate_cancellable(prev_buf_bytes, cancelled)? } else { Vec::new() };
    let source_overhead = layer_core::color::source::source_index_bytes(tiles_per_frame);
    let mut frames = Vec::with_capacity(target_frames);
    let mut used_save_tiles = 0usize;

    for index in 0..target_frames {
        check_cancel(cancelled)?;
        let fc = if index == 0 {
            match reader.info().frame_control { Some(fc) => fc, None => *reader.next_frame_info().map_err(&io_err)? }
        } else {
            *reader.next_frame_info().map_err(&io_err)?
        };
        let [fx, fy, fw, fh] = apng_frame_rect(&fc, meta.extent)?;
        let has_next = index + 1 < target_frames;
        let sub_row_bytes = fw * pixel_bytes;
        if has_next && fc.dispose_op == png::DisposeOp::Previous {
            let need = fh.checked_mul(sub_row_bytes).ok_or("Image size overflow")?;
            if need > prev_buf.len() { return Err("Invalid APNG disposal state".into()); }
            for y in 0..fh {
                if y & 15 == 0 { check_cancel(cancelled)?; }
                let src = ((fy + y) * extent_w + fx) * pixel_bytes;
                prev_buf[y * sub_row_bytes..(y + 1) * sub_row_bytes].copy_from_slice(&canvas[src..src + sub_row_bytes]);
            }
        }
        decode_apng_frame(&mut reader, &mut canvas, &mut frame_buf, meta.extent, &fc, meta.interlaced, &meta.interpretation, cancelled)?;
        used_save_tiles = used_save_tiles.checked_add(tiles_per_frame).filter(|n| *n <= max_save_tiles).ok_or(layer_core::SAVE_CAPACITY_EXCEEDED)?;
        let source = pack_frame(&canvas, meta.extent, &meta.interpretation, meta.exif, limits, working_bytes, job_limit, source_overhead, &mut retained_bytes, reservation.as_ref(), cancelled)?;
        frames.push(DecodedFrame { source, offset: [0, 0] });
        if has_next {
            match fc.dispose_op {
                png::DisposeOp::None => {}
                png::DisposeOp::Background => for y in 0..fh {
                    if y & 15 == 0 { check_cancel(cancelled)?; }
                    let dst = ((fy + y) * extent_w + fx) * pixel_bytes;
                    canvas[dst..dst + sub_row_bytes].fill(0);
                },
                png::DisposeOp::Previous => for y in 0..fh {
                    if y & 15 == 0 { check_cancel(cancelled)?; }
                    let dst = ((fy + y) * extent_w + fx) * pixel_bytes;
                    canvas[dst..dst + sub_row_bytes].copy_from_slice(&prev_buf[y * sub_row_bytes..(y + 1) * sub_row_bytes]);
                },
            }
        }
    }

    drop((prev_buf, frame_buf, canvas, reader));
    if let Some(reservation) = &reservation {
        let final_bytes = layer_core::color::source::resident_source_bytes(frames.iter().map(|f| &f.source));
        if !reservation.resize(final_bytes as u64) { return Err(layer_core::MEMORY_BUDGET_EXCEEDED.into()); }
    }
    check_cancel(cancelled)?;
    let out_extent = frames[0].source.extent;
    let omissions = match mode {
        PhotoReadMode::Layered if frames.len() > 1 => vec![PhotoOmission::AnimationTimingLost],
        PhotoReadMode::Single if apng.num_frames > 1 => vec![PhotoOmission::FirstFrameOnly],
        _ => Vec::new(),
    };
    Ok(DecodedLayeredPhoto { extent: out_extent, frames, metadata: meta.photo, omissions, reservation })
}

const XMP_KEYWORD: &str = "XML:com.adobe.xmp";

/// A PNG header with pHYs print density in pixels per metre, and eXIf and
/// XMP chunks.
pub(super) fn info(
    extent: [u32; 2],
    metadata: &DeliveryMetadata,
) -> Result<png::Info<'static>, String> {
    let mut info = png::Info::with_size(extent[0], extent[1]);
    if let Some(resolution) = metadata.resolution {
        let [xppu, yppu] = resolution.png_density()?;
        info.pixel_dims = Some(png::PixelDimensions {
            xppu,
            yppu,
            unit: png::Unit::Meter,
        });
    }
    info.exif_metadata = metadata.exif(extent)?.map(Into::into);
    if let Some(packet) = metadata.xmp()? {
        let text = String::from_utf8(packet).map_err(|_| "Invalid XMP metadata")?;
        info.utf8_text.push(png::text_metadata::ITXtChunk::new(XMP_KEYWORD, text));
    }
    Ok(info)
}

fn inspect_png(
    input: &mut (impl Read + Seek),
    limits: DecodeLimits,
    mode: PhotoReadMode,
    cancelled: &AtomicBool,
) -> Result<PngScan, String> {
    check_cancel(cancelled)?;
    let origin = input.stream_position().map_err(err)?;
    let end = input.seek(SeekFrom::End(0)).map_err(err)?;
    input.seek(SeekFrom::Start(origin)).map_err(err)?;
    let mut signature = [0; 8];
    input.read_exact(&mut signature).map_err(err)?;
    if signature != *b"\x89PNG\r\n\x1a\n" {
        return Err("Invalid PNG signature".into());
    }
    let mut has_icc = false;
    let mut scanned = 0u64;
    let mut extent: Option<[u32; 2]> = None;
    let mut actl_frames: Option<usize> = None;
    let mut seen_fctl = 0usize;
    let mut max_prev_area = 0usize;
    let mut last_prev_area = 0usize;
    let mut seen_idat = false;
    loop {
        check_cancel(cancelled)?;
        let mut header = [0; 8];
        input.read_exact(&mut header).map_err(err)?;
        let size = u64::from(u32::from_be_bytes(header[..4].try_into().unwrap()));
        let kind: [u8; 4] = header[4..].try_into().unwrap();
        let data_pos = input.stream_position().map_err(err)?;
        let next = data_pos
            .checked_add(size)
            .and_then(|n| n.checked_add(4))
            .filter(|n| *n <= end)
            .ok_or("PNG chunk is outside the file")?;
        if !matches!(&kind, b"IDAT" | b"fdAT") {
            scanned = scanned
                .checked_add(size + 12)
                .filter(|n| *n <= limits.codec_bytes as u64)
                .ok_or("PNG metadata exceeds the codec budget")?;
        }
        match &kind {
            b"IHDR" if extent.is_none() && size == 13 => {
                let mut ihdr = [0u8; 8];
                input.read_exact(&mut ihdr).map_err(err)?;
                let dims = [
                    u32::from_be_bytes(ihdr[0..4].try_into().unwrap()),
                    u32::from_be_bytes(ihdr[4..8].try_into().unwrap()),
                ];
                limits.extent(dims)?;
                extent = Some(dims);
            }
            b"iCCP" if !seen_idat => has_icc = true,
            b"acTL" if !seen_idat && actl_frames.is_none() && size == 8 => {
                let mut actl = [0u8; 4];
                input.read_exact(&mut actl).map_err(err)?;
                let count = u32::from_be_bytes(actl) as usize;
                if count == 0 {
                    return Err("APNG contains no animation frames".into());
                }
                if mode == PhotoReadMode::Layered && count > MAX_ANIMATION_FRAMES {
                    return Err(format!("APNG animation exceeds the {MAX_ANIMATION_FRAMES}-frame limit"));
                }
                actl_frames = Some(count);
            }
            b"fcTL" if size == 26 => {
                let dims = extent.ok_or("Missing PNG IHDR")?;
                let mut fctl = [0u8; 26];
                input.read_exact(&mut fctl).map_err(err)?;
                let w = u32::from_be_bytes(fctl[4..8].try_into().unwrap());
                let h = u32::from_be_bytes(fctl[8..12].try_into().unwrap());
                let x = u32::from_be_bytes(fctl[12..16].try_into().unwrap());
                let y = u32::from_be_bytes(fctl[16..20].try_into().unwrap());
                if w == 0 || h == 0 || x.checked_add(w).is_none_or(|r| r > dims[0]) || y.checked_add(h).is_none_or(|b| b > dims[1]) {
                    return Err("APNG frame is outside its canvas".into());
                }
                if fctl[24] > 2 || fctl[25] > 1 {
                    return Err("Invalid APNG frame control".into());
                }
                if seen_fctl > 0 {
                    max_prev_area = max_prev_area.max(last_prev_area);
                }
                last_prev_area = if fctl[24] == 2 {
                    (w as usize).checked_mul(h as usize).ok_or("Image size overflow")?
                } else {
                    0
                };
                seen_fctl += 1;
                if mode == PhotoReadMode::Single && seen_idat {
                    break;
                }
                if mode == PhotoReadMode::Layered && actl_frames.is_some_and(|n| seen_fctl > n) {
                    return Err("Inconsistent APNG frame count".into());
                }
            }
            b"IDAT" => {
                seen_idat = true;
                if actl_frames.is_none() || (mode == PhotoReadMode::Single && seen_fctl >= 1) {
                    break;
                }
            }
            b"IEND" => break,
            _ => {}
        }
        input.seek(SeekFrom::Start(next)).map_err(err)?;
    }
    input.seek(SeekFrom::Start(origin)).map_err(err)?;
    let animated = match actl_frames {
        Some(num_frames) => {
            if mode == PhotoReadMode::Layered && seen_fctl != num_frames {
                return Err("Incomplete APNG animation".into());
            }
            if mode == PhotoReadMode::Single && seen_fctl == 0 {
                return Err("Incomplete APNG animation".into());
            }
            Some(ApngSummary { num_frames, max_prev_area })
        }
        None => None,
    };
    Ok(PngScan { has_icc, animated })
}

fn interpretation_from_tags(info: &png::Info<'_>) -> Result<(ColorProfile, bool), String> {
    // PNG3 precedence: cICP > iCCP > sRGB > cHRM/gAMA. An unsupported explicit
    // interpretation is an error, never an untagged-sRGB fallback.
    if let Some(cicp) = info.coding_independent_code_points {
        if cicp.matrix_coefficients != 0 || !cicp.is_video_full_range_image {
            return Err("PNG matrix/range encoding is not supported for SDR editing".into());
        }
        if matches!(cicp.transfer_function, 16 | 18) {
            return Err("This PNG uses HDR transfer; SDR import would discard its range".into());
        }
        let space = match (cicp.color_primaries, cicp.transfer_function) {
            (1, 13) => RgbSpace::Srgb,
            (12, 13) => RgbSpace::DisplayP3,
            _ => return Err("This PNG cICP color encoding is not supported".into()),
        };
        return Ok((ColorProfile::Builtin(space), false));
    }
    if let Some(icc) = &info.icc_profile {
        let profile = ColorProfile::Icc(icc.to_vec().into());
        return Ok((profile, false));
    }
    if info.srgb.is_some() {
        return Ok((ColorProfile::default(), false));
    }
    if info.gama_chunk.is_some() || info.chrm_chunk.is_some() {
        let convert_xy = |(x, y): (png::ScaledFloat, png::ScaledFloat)| {
            [
                f64::from(x.into_scaled()) / 100000.,
                f64::from(y.into_scaled()) / 100000.,
            ]
        };
        let (white, primaries) = info
            .chrm_chunk
            .map(|c| {
                (
                    convert_xy(c.white),
                    [convert_xy(c.red), convert_xy(c.green), convert_xy(c.blue)],
                )
            })
            .unwrap_or((RgbSpace::Srgb.white(), RgbSpace::Srgb.primaries()));
        let gamma = info
            .gama_chunk
            .map(|g| f64::from(g.into_scaled()) / 100000.);
        let gray = matches!(
            info.color_type,
            png::ColorType::Grayscale | png::ColorType::GrayscaleAlpha
        );
        return Ok((
            crate::icc::matrix_profile(white, primaries, gamma, gray)?,
            false,
        ));
    }
    Ok((ColorProfile::default(), true))
}

/// Identity source delivery. Profile transforms/depth conversion create a
/// separate row provider; this function cannot mutate the retained source.
pub fn write_png(output: impl Write, source: &SourceImage) -> Result<(), String> {
    source.validate()?;
    let mut rows = source.rows();
    write_png_rows(
        output,
        source.extent,
        &source.interpretation,
        &DeliveryMetadata::resolution(source.resolution),
        |y, row| rows.read(y, row),
    )
}

/// Stream top-to-bottom encoded rows, with little-endian integer16 samples.
/// The provider fills the entire row and may fail/cancel. Publish the temporary
/// file only after success; an error can leave incomplete output.
pub fn write_png_rows(
    output: impl Write,
    extent: [u32; 2],
    interpretation: &SourceInterpretation,
    metadata: &DeliveryMetadata,
    read_row: impl FnMut(u32, &mut [u8]) -> Result<(), String>,
) -> Result<(), String> {
    crate::ready(write_png_rows_async(output,extent,interpretation,metadata,&mut ReadyRows(read_row)))
}
pub async fn write_png_rows_async(
    mut output: impl Write,
    extent: [u32; 2],
    interpretation: &SourceInterpretation,
    metadata: &DeliveryMetadata,
    read_row: &mut impl RowCursor,
) -> Result<(), String> {
    let row_bytes = output_row_bytes(extent, interpretation)?;
    let mut info = info(extent, metadata)?;
    info.bit_depth = match interpretation.depth {
        SampleDepth::U8 => png::BitDepth::Eight,
        SampleDepth::U16 => png::BitDepth::Sixteen,
        SampleDepth::F16 | SampleDepth::F32 => return Err("HDR needs explicit PQ PNG delivery".into()),
    };
    info.color_type = match interpretation.channels {
        SourceChannels::Gray => png::ColorType::Grayscale,
        SourceChannels::GrayAlpha => png::ColorType::GrayscaleAlpha,
        SourceChannels::Rgb => png::ColorType::Rgb,
        SourceChannels::Rgba => png::ColorType::Rgba,
        SourceChannels::Cmyk => {
            return Err("PNG delivery requires RGB or grayscale conversion".into());
        }
    };
    if interpretation.profile == ColorProfile::default() {
        info.srgb = Some(png::SrgbRenderingIntent::RelativeColorimetric);
    } else {
        info.icc_profile = Some(delivery_icc(interpretation)?.into());
    }
    let mut encoder = png::Encoder::with_info(&mut output, info).map_err(err)?;
    encoder.set_deflate_compression(png::DeflateCompression::Level(1));
    let mut writer = encoder.write_header().map_err(err)?;
    {
        let mut stream = writer.stream_writer().map_err(err)?;
        let mut row = vec![0; row_bytes];
        for y in 0..extent[1] {
            read_row.read_row(y, &mut row).await?;
            if interpretation.depth == SampleDepth::U16 {
                swap_u16(&mut row);
            }
            stream.write_all(&row).map_err(err)?;
        }
        stream.finish().map_err(err)?;
    }
    writer.finish().map_err(err)?;
    output.flush().map_err(err)
}
