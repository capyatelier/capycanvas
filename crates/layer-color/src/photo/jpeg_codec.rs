//! Pure Rust JPEG codec. Common baseline files decode in rows; every other
//! layout buffers the full image, so enforce admission limits before allocating
//! pixels, and account for retained compressed input.
use super::*;
use libjpeg_turbo_rs::{ColorSpace, Decoder, Encoder, JpegError, PixelFormat, Subsampling};

const SCRATCH_BYTES: usize = 2 * 1024 * 1024;
pub(super) const ROW_DECODER_BYTES_PER_COLUMN: usize = 64;

pub(super) fn read_bounded(mut input: impl Read + Seek, budget: usize) -> Result<Vec<u8>, String> {
    let length = remaining(&mut input)?;
    let length = usize::try_from(length).ok().filter(|n| *n <= budget).ok_or(layer_core::DRAWING_MEMORY_EXCEEDED)?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length).map_err(|_| layer_core::DRAWING_MEMORY_EXCEEDED)?;
    bytes.resize(length, 0);
    input.read_exact(&mut bytes).map_err(err)?;
    Ok(bytes)
}

fn remaining(input: &mut impl Seek) -> Result<u64, String> {
    let origin = input.stream_position().map_err(err)?;
    let end = input.seek(std::io::SeekFrom::End(0)).map_err(err)?;
    input.seek(std::io::SeekFrom::Start(origin)).map_err(err)?;
    Ok(end.saturating_sub(origin))
}

fn segment(input: &mut impl Read) -> Result<(u8, Vec<u8>), String> {
    let mut byte = [0u8; 2];
    loop {
        input.read_exact(&mut byte[..1]).map_err(err)?;
        if byte[0] != 0xff {
            return Err("Invalid JPEG marker".into());
        }
        while byte[0] == 0xff {
            input.read_exact(&mut byte[..1]).map_err(err)?;
        }
        let code = byte[0];
        if matches!(code, 0x01 | 0xd0..=0xd7) {
            continue;
        }
        input.read_exact(&mut byte).map_err(err)?;
        let size = u16::from_be_bytes(byte).checked_sub(2).ok_or("Invalid JPEG marker")? as usize;
        let mut segment = vec![0; size];
        input.read_exact(&mut segment).map_err(err)?;
        return Ok((code, segment));
    }
}

pub fn jpeg_thumbnail(input: impl Read) -> Option<Vec<u8>> {
    let mut input = input.take(128 << 10);
    let mut signature = [0; 2];
    input.read_exact(&mut signature).ok()?;
    if signature != JPEG_SIGNATURE { return None; }
    loop {
        let (code, data) = segment(&mut input).ok()?;
        match code {
            0xe1 if data.starts_with(b"Exif\0\0") => return super::metadata::jpeg_thumbnail(&data[6..]),
            0xda | 0xd9 => return None,
            _ => {}
        }
    }
}

fn secondary_has_gain_map(
    input: &mut (impl Read + Seek),
    tiff_origin: u64,
    mpf: &[u8],
) -> Result<bool, String> {
    let Ok(entries) = super::jpeg_mpf::mpf_entries(&mpf[4..]) else {
        return Ok(false);
    };
    let saved = input.stream_position().map_err(err)?;
    let mut found = false;
    for &[attributes, size, offset] in entries.iter().skip(1) {
        if !super::jpeg_mpf::may_carry_gain_map(attributes) || offset == 0 || size < 4 {
            continue;
        }
        let Some(start) = tiff_origin.checked_add(u64::from(offset)) else {
            continue;
        };
        if input.seek(std::io::SeekFrom::Start(start)).is_err() {
            continue;
        }
        let mut sub = input.by_ref().take(u64::from(size));
        let mut magic = [0u8; 2];
        if sub.read_exact(&mut magic).is_err() || magic != JPEG_SIGNATURE {
            continue;
        }
        for _ in 0..4096 {
            let Ok((code, data)) = segment(&mut sub) else {
                break;
            };
            if (0xe0..=0xef).contains(&code) && super::jpeg_markers::gain_map(code, &data) {
                found = true;
                break;
            }
            if matches!(code, 0xda | 0xd9) {
                break;
            }
        }
        if found {
            break;
        }
    }
    input.seek(std::io::SeekFrom::Start(saved)).map_err(err)?;
    Ok(found)
}

pub(super) fn decodes_in_rows(header: &[u8]) -> bool {
    !matches!(libjpeg_turbo_rs::for_each_rgb_row(header, |_| Err(JpegError::UnexpectedEof)), Err(JpegError::Unsupported(_)))
}

pub(super) fn rgb_rows(bytes: &[u8], mut push: impl FnMut(&[u8]) -> Result<(), String>) -> Result<(), String> {
    let mut refused = None;
    let limits = libjpeg_turbo_rs::DecodeLimits { max_width: JPEG_MAX_DIMENSION as usize, max_height: JPEG_MAX_DIMENSION as usize, ..Default::default() };
    let decoded = libjpeg_turbo_rs::for_each_rgb_row_with_limits(bytes, limits, |row| push(row).map_err(|error| {
        refused = Some(error);
        JpegError::UnexpectedEof
    }));
    refused.map_or(decoded.map_err(err), Err)
}

pub(super) fn plain_need(input: &mut (impl Read + Seek)) -> Result<Option<usize>, String> {
    let length = remaining(input)?;
    let mut header = vec![0u8; 2];
    input.read_exact(&mut header).map_err(err)?;
    let mut metadata = 0u64;
    let mut turned = false;
    let mut baseline = None;
    let ((code, width, height, components), in_rows) = loop {
        let (code, segment) = segment(input)?;
        let size = segment.len();
        if !matches!(code, 0xe1..=0xed | 0xef | 0xfe) {
            header.extend([0xff, code]);
            header.extend((size as u16 + 2).to_be_bytes());
            header.extend(&segment);
        }
        match code {
            0xe0..=0xef if super::jpeg_markers::gain_map(code, &segment) => return Ok(None),
            0xe2 if segment.starts_with(b"MPF\0") => {
                metadata += size as u64;
                let pos = input.stream_position().map_err(err)?;
                if let Some(origin) = pos.checked_sub(size as u64).and_then(|v| v.checked_add(4))
                    && secondary_has_gain_map(input, origin, &segment)?
                {
                    return Ok(None);
                }
            }
            0xe0..=0xef => {
                metadata += size as u64;
                turned |= segment.starts_with(b"Exif\0\0") && super::metadata::exif(&segment).is_ok_and(|exif| exif.orientation != 1);
            }
            0xc0..=0xcf if !matches!(code, 0xc4 | 0xc8 | 0xcc) => {
                let [_, height, height_low, width, width_low, components] =
                    segment.get(..6).ok_or("Invalid JPEG frame")?.try_into().unwrap();
                let [width, height] = [[width, width_low], [height, height_low]].map(|v| u64::from(u16::from_be_bytes(v)));
                let frame = (code, width, height, u64::from(components));
                if !matches!(code, 0xc0 | 0xc1) { break (frame, false); }
                baseline = Some(frame);
            }
            0xda => break (baseline.ok_or("Invalid JPEG frame")?, decodes_in_rows(&header)),
            0xd9 => return Err("Invalid JPEG frame".into()),
            _ => {}
        }
    };
    let pixels = width * height;
    let channels = match components { 1 => SourceChannels::Gray, 4 => SourceChannels::Cmyk, _ => SourceChannels::Rgb };
    let output = channels.count() as u64;
    let interpretation = SourceInterpretation { channels, depth: SampleDepth::U8, profile: ColorProfile::default(), profile_assumed: true };
    let tile = layer_core::raster::TILE_SIZE as u64;
    let tiles = width.div_ceil(tile) * height.div_ceil(tile)
        * layer_core::raster::TileBlob::max_compressed_len(interpretation.descriptor()).ok_or(layer_core::DRAWING_MEMORY_EXCEEDED)? as u64;
    let decoding = if in_rows {
        width * ROW_DECODER_BYTES_PER_COLUMN as u64 + tiles * (1 + u64::from(turned))
    } else {
        let coefficients = if matches!(code, 0xc2 | 0xca) { pixels * 2 * components + pixels * components / 64 } else { 0 };
        (pixels * (output + components) + coefficients).max(pixels * output + tiles).max(2 * tiles)
    };
    let need = length + 3 * metadata + SCRATCH_BYTES as u64 + width * output * tile + decoding;
    usize::try_from(need).map(Some).map_err(|_| layer_core::DRAWING_MEMORY_EXCEEDED.into())
}

pub(super) fn decoder(
    bytes: &[u8],
    held: usize,
    limits: DecodeLimits,
) -> Result<(Decoder<'_>, usize), String> {
    let metadata: usize = super::jpeg_markers::scan(bytes)?.1.iter().map(|segment| segment.bytes.len()).sum();
    let budget = limits
        .codec_bytes
        .checked_sub(
            held.saturating_add(metadata.saturating_mul(3))
                .saturating_add(SCRATCH_BYTES),
        )
        .ok_or(layer_core::DRAWING_MEMORY_EXCEEDED)?;
    let mut decoder = Decoder::new_with_limits(
        bytes,
        libjpeg_turbo_rs::DecodeLimits {
            max_width: limits.dimension.min(layer_core::MAX_EXTENT) as usize,
            max_height: limits.dimension.min(layer_core::MAX_EXTENT) as usize,
            max_scans: 256,
            max_memory: Some(budget as u64),
            ..Default::default()
        },
    )
    .map_err(err)?;
    decoder.set_stop_on_warning(true);
    decoder.set_dct_method(libjpeg_turbo_rs::DctMethod::IsLow);
    Ok((decoder, budget))
}

pub(super) fn channels(
    decoder: &Decoder<'_>,
    adobe: Option<u8>,
) -> Result<(SourceChannels, PixelFormat), String> {
    match decoder.jpeg_color_space() {
        ColorSpace::Grayscale => Ok((SourceChannels::Gray, PixelFormat::Grayscale)),
        ColorSpace::YCbCr | ColorSpace::Rgb => Ok((SourceChannels::Rgb, PixelFormat::Rgb)),
        ColorSpace::Cmyk | ColorSpace::Ycck if matches!(adobe, Some(0 | 2)) => {
            Ok((SourceChannels::Cmyk, PixelFormat::Cmyk))
        }
        ColorSpace::Cmyk | ColorSpace::Ycck => {
            Err("This CMYK JPEG needs an explicit sample-polarity interpretation".into())
        }
        _ => Err("Unsupported JPEG color encoding".into()),
    }
}

/// Pixels, coding planes, entropy output and metadata insertion copies coexist
/// within the caller's available-memory budget. Returns the packed pixel length.
pub(super) fn admit(
    extent: [u32; 2],
    channels: usize,
    metadata: usize,
    budget: usize,
) -> Result<usize, String> {
    super::validate_extent(extent, JPEG_MAX_DIMENSION)?;
    let len = (extent[0] as usize)
        .checked_mul(extent[1] as usize)
        .and_then(|n| n.checked_mul(channels))
        .ok_or(layer_core::DRAWING_MEMORY_EXCEEDED)?;
    let working = len
        .checked_mul(8)
        .and_then(|v| v.checked_add(SCRATCH_BYTES))
        .ok_or(layer_core::DRAWING_MEMORY_EXCEEDED)?
        .saturating_add(metadata.saturating_mul(4));
    if working > budget {
        return Err(layer_core::DRAWING_MEMORY_EXCEEDED.into());
    }
    Ok(len)
}

/// APP1 payloads: an Exif TIFF block and an XMP packet, without identifiers.
#[derive(Clone, Copy, Default)]
pub(super) struct Markers<'a> {
    pub exif: Option<&'a [u8]>,
    pub xmp: Option<&'a [u8]>,
}
pub(super) const METADATA_TOO_LARGE: &str =
    "This photo's metadata is too large for JPEG. Choose Copyright & Contact or None under Metadata.";

/// Baseline, full-chroma coding of packed 8-bit samples.
pub(super) fn encode(
    pixels: &[u8],
    extent: [u32; 2],
    format: PixelFormat,
    quality: u8,
    icc: &[u8],
    markers: Markers<'_>,
    resolution: Option<layer_core::ImageResolution>,
) -> Result<Vec<u8>, String> {
    let [width, height] = extent.map(|v| v as usize);
    if pixels.len() != width * height * format.bytes_per_pixel() {
        return Err("Incomplete JPEG output".into());
    }
    if icc.len() > crate::MAX_ICC_BYTES.min(255 * 65519) {
        return Err("JPEG ICC profile is too large".into());
    }
    let mut encoder = Encoder::new(pixels, width, height, format)
        .quality(quality)
        .subsampling(Subsampling::S444)
        .force_baseline(true)
        .icc_profile(icc);
    for (payload, identifier) in [(markers.exif, 6), (markers.xmp, super::jpeg_markers::XMP.len())] {
        if payload.is_some_and(|p| p.len() + identifier > 65533) {
            return Err(METADATA_TOO_LARGE.into());
        }
    }
    if let Some(exif) = markers.exif {
        encoder = encoder.exif_data(exif);
    }
    if let Some(xmp) = markers.xmp {
        encoder = encoder.xmp_data(xmp);
    }
    if let Some(resolution) = resolution {
        let (unit, [x, y]) = resolution.jfif_density()?;
        encoder = encoder.density(unit, x, y);
    }
    encoder.encode().map_err(err)
}
