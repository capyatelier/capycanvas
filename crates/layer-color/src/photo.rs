//! Profile/depth-preserving source interchange. Codec and CMM work belongs on a
//! file worker. PNG/TIFF output consumes rows, never a second full CPU canvas.
use crate::{ProfileChannels, profile_bytes, profile_channels};
use layer_core::color::source::{SourceBuilder, SourceChannels, SourceImage, SourceInterpretation};
use layer_core::color::{ColorProfile, RgbSpace, SampleDepth};
use std::io::{BufRead, Read, Seek, Write};

pub trait RowCursor {
    fn read_row<'a>(&'a mut self,y:u32,output:&'a mut [u8])->layer_core::package::store_io::FileFuture<'a,()>;
}
pub struct ReadyRows<F>(pub F);
impl<F:FnMut(u32,&mut [u8])->Result<(),String>> RowCursor for ReadyRows<F> {
    fn read_row<'a>(&'a mut self,y:u32,output:&'a mut [u8])->layer_core::package::store_io::FileFuture<'a,()> {Box::pin(async move {(self.0)(y,output)})}
}
impl RowCursor for layer_core::color::source::SourceRows<'_> {
    fn read_row<'a>(&'a mut self,y:u32,output:&'a mut [u8])->layer_core::package::store_io::FileFuture<'a,()> {Box::pin(self.read_async(y,output))}
}

mod jpeg_codec;
mod jpeg_io;
mod jpeg_markers;
mod jpeg_mpf;
mod avif_io;
pub use avif_io::AVIF_MAX_DIMENSION;
mod memory;
pub use memory::PhotoMemoryBudget;
mod gainmap;
mod hdr_png;
mod exr_io;
pub use exr_io::write_exr_rows;
mod exif;
mod metadata;
pub use metadata::{DeliveryMetadata, ExportMetadata, MetadataKeep, collect_metadata_blocks, exif_software};
#[cfg(test)]
mod delivery_tests;
#[cfg(test)]
mod metadata_tests;
mod xmp;
mod orientation;
mod png_io;
mod sink;
pub use sink::PhotoPreview;
pub use jpeg_codec::jpeg_thumbnail;
pub(crate) use gainmap::GainMapMetadata;
pub use gainmap::{GainMapEncodeOptions, GainMapFormat, GainMapPreview, GainMapRender, preview_gainmap_rows, write_gainmap_rows};
pub use hdr_png::{HdrPreview, preview_hdr_rows, write_hdr_png_rows};
mod bmp_io;
mod gif_io;
mod raster_io;
mod raw;
pub use raw::{CAMERA_RAW_UNSUPPORTED, TIFF_STRUCTURE_UNVERIFIED, TiffLayeredTags, has_camera_raw_signature, scan_layered_tiff};
mod tga_io;
mod tiff_io;
#[cfg(test)]
mod tiff_policy_tests;
mod webp_io;
pub use jpeg_io::{JPEG_MAX_DIMENSION, JpegEncodeOptions, write_jpeg, write_jpeg_rows, write_jpeg_rows_async};
pub use png_io::{write_png, write_png_rows, write_png_rows_async};
pub use tiff_io::{write_tiff, write_tiff_rows, write_tiff_rows_async};
pub use webp_io::{WEBP_MAX_DIMENSION, WEBP_SIZE_LIMIT, decode_rgba8_webp, write_webp_rows, write_webp_rows_async};

/// Decoder capabilities, also used by file pickers, clipboard and file drops.
/// These describe implemented readers, not formats merely known to a host OS.
#[derive(serde::Serialize)]
pub struct PhotoFormat {
    pub name: &'static str,
    pub extensions: &'static [&'static str],
    pub mime_types: &'static [&'static str],
}
const PHOTO_FORMATS: &[PhotoFormat] = &[
    PhotoFormat { name: "OpenEXR", extensions: &["exr"], mime_types: &["image/x-exr"] },
    PhotoFormat {
        name: "TIFF",
        extensions: &["tif", "tiff"],
        mime_types: &["image/tiff"],
    },
    PhotoFormat {
        name: "PNG",
        extensions: &["png"],
        mime_types: &["image/png"],
    },
    PhotoFormat {
        name: "WebP",
        extensions: &["webp"],
        mime_types: &["image/webp"],
    },
    PhotoFormat {
        name: "BMP",
        extensions: &["bmp", "dib"],
        mime_types: &["image/bmp", "image/x-bmp", "image/x-ms-bmp"],
    },
    PhotoFormat {
        name: "JPEG",
        extensions: &["jpg", "jpeg", "jpe", "jfif"],
        mime_types: &["image/jpeg"],
    },
    PhotoFormat {
        name: "GIF",
        extensions: &["gif"],
        mime_types: &["image/gif"],
    },
    PhotoFormat {
        name: "HEIF",
        extensions: &["heif", "heic", "hif"],
        mime_types: &["image/heif", "image/heic"],
    },
    PhotoFormat {
        name: "AVIF",
        extensions: &["avif"],
        mime_types: &["image/avif"],
    },
    PhotoFormat {
        name: "TGA",
        extensions: &["tga"],
        mime_types: &["image/x-tga", "image/tga", "image/x-targa"],
    },
];
pub fn formats() -> impl Iterator<Item = &'static PhotoFormat> {
    PHOTO_FORMATS.iter()
}
pub fn extensions() -> impl Iterator<Item = &'static str> {
    formats().flat_map(|f| f.extensions.iter().copied())
}
pub fn mime_types() -> impl Iterator<Item = &'static str> {
    formats().flat_map(|f| f.mime_types.iter().copied())
}
pub fn format_names() -> String {
    formats().map(|f| f.name).collect::<Vec<_>>().join(", ")
}

pub fn has_photo_signature(prefix: &[u8]) -> bool {
    prefix.starts_with(&PNG_SIGNATURE)
        || prefix.starts_with(&[0xFF, 0xD8, 0xFF])
        || (prefix.len() >= 12 && &prefix[..4] == b"RIFF" && &prefix[8..12] == b"WEBP")
        || matches!(prefix.get(..4), Some(b"II\x2a\x00" | b"MM\x00\x2a" | b"II\x2b\x00" | b"MM\x00\x2b"))
        || raw::has_camera_raw_signature(prefix)
        || prefix.starts_with(b"GIF87a")
        || prefix.starts_with(b"GIF89a")
        || (prefix.starts_with(b"BM") && prefix.get(14..18).is_some_and(bmp_io::dib_signature))
        || avif_io::has_image_ftyp(prefix)
        || prefix.starts_with(&[0x76, 0x2F, 0x31, 0x01])
        || prefix.starts_with(&[0xFF, 0x0A])
        || prefix.starts_with(&[0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A])
}

pub const MAX_ANIMATION_FRAMES: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhotoReadMode { Single, Layered }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhotoOmission { AnimationTimingLost, FirstFrameOnly, PrimaryImageOnly }

pub struct DecodedFrame { pub source: SourceImage, pub offset: [i32; 2] }

pub struct DecodedLayeredPhoto {
    pub extent: [u32; 2],
    pub frames: Vec<DecodedFrame>,
    pub metadata: layer_core::PhotoMetadata,
    pub omissions: Vec<PhotoOmission>,
    pub reservation: Option<layer_core::MemoryReservation>,
}

/// An animation is imported as one composited still frame. Hosts using detailed
/// preparation must disclose that choice in the resulting image/layer name.
pub struct DecodedPhoto {
    pub source: SourceImage,
    pub reservation: Option<layer_core::MemoryReservation>,
    pub metadata: layer_core::PhotoMetadata,
    pub first_frame: bool,
    pub primary_image: bool,
}
impl DecodedPhoto {
    pub fn into_layered(self) -> DecodedLayeredPhoto {
        let mut omissions = Vec::new();
        if self.first_frame { omissions.push(PhotoOmission::FirstFrameOnly); }
        if self.primary_image { omissions.push(PhotoOmission::PrimaryImageOnly); }
        DecodedLayeredPhoto {
            extent: self.source.extent,
            frames: vec![DecodedFrame { source: self.source, offset: [0, 0] }],
            metadata: self.metadata,
            omissions,
            reservation: self.reservation,
        }
    }
    pub fn display_name(&self, name: &str) -> String {
        let suffix = if self.first_frame { " (first frame)" }
            else if self.primary_image { " (primary image)" } else { "" };
        let mut name: String = name.chars().filter(|c| !c.is_control()).take(128 - suffix.len()).collect();
        if name.trim().is_empty() { name = "Image".into(); }
        name.push_str(suffix);
        name
    }
}

#[derive(Clone, Copy, Debug)]
pub struct DecodeLimits {
    pub source_bytes: usize,
    pub codec_bytes: usize,
    pub dimension: u32,
}
impl DecodeLimits {
    pub fn from_memory_budget(budget: PhotoMemoryBudget) -> Self {
        Self {
            source_bytes: budget.import_bytes,
            codec_bytes: budget.import_bytes,
            dimension: layer_core::MAX_EXTENT,
        }
    }
}
impl DecodeLimits {
    fn extent(self, extent: [u32; 2]) -> Result<(), String> {
        validate_extent(extent, self.dimension)
    }
    fn per_buffer(self) -> Self {
        Self {
            source_bytes: self.source_bytes.min(self.codec_bytes / 8),
            codec_bytes: self.codec_bytes / 3,
            ..self
        }
    }
}
fn validate_extent(extent: [u32; 2], dimension: u32) -> Result<(), String> {
    if extent.contains(&0) || extent.iter().any(|v| *v > dimension.min(layer_core::MAX_EXTENT)) {
        return Err("This image exceeds the dimension limit".into());
    }
    Ok(())
}

/// Recognition uses file signatures; an extension never changes interpretation.
pub fn read_photo(input: impl BufRead + Seek, limits: DecodeLimits) -> Result<SourceImage, String> {
    read_photo_detailed(input, limits).map(|photo| photo.source)
}

pub fn read_photo_detailed(
    input: impl BufRead + Seek,
    limits: DecodeLimits,
) -> Result<DecodedPhoto, String> {
    read_photo_detailed_with_cancel(input, limits, &std::sync::atomic::AtomicBool::new(false))
}

/// Codec callbacks and row packing can acknowledge cancellation even
/// after the encoded file has been read. Hosts still wait for worker completion.
pub fn read_photo_detailed_with_cancel(
    input: impl BufRead + Seek,
    limits: DecodeLimits,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Result<DecodedPhoto, String> {
    check_cancel(cancelled)?;
    let photo = read_photo_impl(input, limits, cancelled)?;
    check_cancel(cancelled)?;
    Ok(photo)
}
pub fn admit_decode(
    input: &mut (impl BufRead + Seek),
    limits: DecodeLimits,
    budget: &layer_core::MemoryBudget,
) -> Result<(DecodeLimits, layer_core::MemoryReservation), String> {
    let origin = input.stream_position().map_err(err)?;
    let jpeg = input.fill_buf().map_err(err)?.starts_with(&[0xff, 0xd8]);
    let need = if jpeg { jpeg_codec::plain_need(input) } else { Ok(None) };
    input.seek(std::io::SeekFrom::Start(origin)).map_err(err)?;
    let (limits, bytes) = match need? {
        Some(need) if need > limits.codec_bytes => {
            return Err(layer_core::DRAWING_MEMORY_EXCEEDED.into());
        }
        Some(need) => (DecodeLimits { codec_bytes: need, source_bytes: limits.source_bytes.min(need), ..limits }, need),
        None => {
            let shared = limits.per_buffer();
            (limits, shared.codec_bytes.saturating_add(shared.source_bytes))
        }
    };
    let reservation = budget.admit_import(bytes as u64).ok_or(layer_core::MEMORY_BUDGET_EXCEEDED)?;
    Ok((limits, reservation))
}
pub fn read_photo_reserved(
    mut input: impl BufRead + Seek,
    limits: DecodeLimits,
    cancelled: &std::sync::atomic::AtomicBool,
    budget: &layer_core::MemoryBudget,
) -> Result<DecodedPhoto, String> {
    let (limits, working) = admit_decode(&mut input, limits, budget)?;
    let mut photo = read_photo_detailed_with_cancel(input, limits, cancelled)?;
    working.resize(layer_core::color::source::resident_source_bytes([&photo.source]) as u64);
    photo.reservation = Some(working);
    Ok(photo)
}

pub fn read_photo_layers(
    input: impl BufRead + Seek,
    limits: DecodeLimits,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Result<DecodedLayeredPhoto, String> {
    read_photo_layers_impl(input, limits, cancelled, None)
}

pub fn read_photo_layers_reserved(
    input: impl BufRead + Seek,
    limits: DecodeLimits,
    cancelled: &std::sync::atomic::AtomicBool,
    budget: &layer_core::MemoryBudget,
) -> Result<DecodedLayeredPhoto, String> {
    read_photo_layers_impl(input, limits, cancelled, Some(budget))
}

fn read_prefix(
    input: &mut (impl Read + Seek),
    buf: &mut [u8],
    cancelled: &std::sync::atomic::AtomicBool,
) -> Result<(u64, usize), String> {
    let origin = input.stream_position().map_err(err)?;
    let mut len = 0usize;
    while len < buf.len() {
        check_cancel(cancelled)?;
        match input.read(&mut buf[len..]) {
            Ok(0) => break,
            Ok(n) => len += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(err(e)),
        }
    }
    input.seek(std::io::SeekFrom::Start(origin)).map_err(err)?;
    Ok((origin, len))
}

fn read_photo_layers_impl(
    mut input: impl BufRead + Seek,
    limits: DecodeLimits,
    cancelled: &std::sync::atomic::AtomicBool,
    budget: Option<&layer_core::MemoryBudget>,
) -> Result<DecodedLayeredPhoto, String> {
    check_cancel(cancelled)?;
    let mut prefix = [0u8; 12];
    let (_, len) = read_prefix(&mut input, &mut prefix, cancelled)?;
    if len >= 6 && matches!(&prefix[..6], b"GIF87a" | b"GIF89a") {
        let photo = gif_io::read_layers(input, limits, cancelled, budget)?;
        check_cancel(cancelled)?;
        return Ok(photo);
    }
    if len == 12 && &prefix[..4] == b"RIFF" && &prefix[8..12] == b"WEBP" {
        let photo = webp_io::read_layers(input, limits, cancelled, budget)?;
        check_cancel(cancelled)?;
        return Ok(photo);
    }
    if len >= 8 && prefix[..8] == PNG_SIGNATURE {
        let photo = png_io::read_layers(input, limits, cancelled, budget)?;
        check_cancel(cancelled)?;
        return Ok(photo);
    }
    let photo = match budget {
        Some(budget) => read_photo_reserved(input, limits, cancelled, budget)?,
        None => read_photo_detailed_with_cancel(input, limits, cancelled)?,
    };
    Ok(photo.into_layered())
}
const PNG_SIGNATURE: [u8; 8] = *b"\x89PNG\r\n\x1a\n";
const JPEG_SIGNATURE: [u8; 2] = [0xff, 0xd8];

pub fn read_photo_preview(
    mut input: impl BufRead + Seek,
    limits: DecodeLimits,
    bound: u32,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Result<PhotoPreview, String> {
    check_cancel(cancelled)?;
    let origin = input.stream_position().map_err(err)?;
    let mut signature = [0; 8];
    input.read_exact(&mut signature).map_err(err)?;
    input.seek(std::io::SeekFrom::Start(origin)).map_err(err)?;
    let preview = sink::BoundedPreview { bound, cancelled };
    if signature == PNG_SIGNATURE {
        png_io::read(input, limits.per_buffer(), &preview, cancelled).map(|(preview, _, _)| preview)
    } else if signature[..2] == JPEG_SIGNATURE {
        jpeg_io::read(input, limits, &preview, cancelled).map(|(preview, _)| preview)
    } else {
        preview.source(&read_photo_impl(input, limits, cancelled)?.source, 1)
    }
}

pub fn source_preview(source: &SourceImage, bound: u32, cancelled: &std::sync::atomic::AtomicBool) -> Result<PhotoPreview, String> {
    sink::BoundedPreview { bound, cancelled }.source(source, 1)
}

fn read_photo_impl(
    mut input: impl BufRead + Seek,
    limits: DecodeLimits,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Result<DecodedPhoto, String> {
    let mut prefix = [0u8; 18];
    let (origin, prefix_len) = read_prefix(&mut input, &mut prefix, cancelled)?;
    if prefix_len < 8 {
        return Err(err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof)));
    }
    let signature: [u8; 8] = prefix[..8].try_into().unwrap();
    if raw::has_camera_raw_signature(&prefix[..prefix_len]) {
        return Err(CAMERA_RAW_UNSUPPORTED.into());
    }
    let shared = limits.per_buffer();
    let (source, metadata) = if signature == PNG_SIGNATURE {
        let (source, metadata, first_frame) = png_io::read(input, shared, &sink::FullSource, cancelled)?;
        return Ok(DecodedPhoto { reservation: None, source, metadata, first_frame, primary_image: false });
    } else if signature[..4] == [0x76, 0x2f, 0x31, 0x01] {
        exr_io::read_exr(input, shared, cancelled).map(|source| (source, Default::default()))
    } else if signature[..2] == JPEG_SIGNATURE {
        jpeg_io::read(input, limits, &sink::FullSource, cancelled)
    } else if matches!(
        &signature[..4],
        b"II\x2a\x00" | b"MM\x00\x2a" | b"II\x2b\x00" | b"MM\x00\x2b"
    ) {
        match raw::scan_tiff(&mut input, origin, cancelled)? {
            raw::TiffScan::Plain(page) => tiff_io::read_tiff(input, page, shared),
            raw::TiffScan::CameraRaw => Err(CAMERA_RAW_UNSUPPORTED.into()),
            raw::TiffScan::MultiPage => Err(tiff_io::MULTI_PAGE_TIFF_UNSUPPORTED.into()),
            raw::TiffScan::Inconclusive => Err(raw::TIFF_STRUCTURE_UNVERIFIED.into()),
        }
    } else if &signature[..4] == b"RIFF" {
        return webp_io::read(input, shared, cancelled);
    } else if matches!(&signature[..6], b"GIF87a" | b"GIF89a") {
        return gif_io::read(input, shared, cancelled);
    } else if &signature[..2] == b"BM" || bmp_io::dib_signature(&signature) {
        bmp_io::read(input, shared).map(|source| (source, Default::default()))
    } else if &signature[4..8] == b"ftyp" {
        return avif_io::read(input, shared, cancelled);
    } else if tga_io::matches_header(&prefix[..prefix_len]) {
        tga_io::read(input, shared, cancelled).map(|source| (source, Default::default()))
    } else {
        Err(format!("Supported photo formats: {}", format_names()))
    }?;
    Ok(DecodedPhoto {
        reservation: None,
        source,
        metadata,
        first_frame: false,
        primary_image: false,
    })
}

fn interpretation(
    channels: SourceChannels,
    depth: SampleDepth,
    embedded: Option<Vec<u8>>,
) -> Result<SourceInterpretation, String> {
    let embedded = embedded.filter(|p| !p.is_empty());
    let profile_assumed = embedded.is_none();
    let profile = match embedded {
        Some(bytes) => ColorProfile::Icc(bytes.into()),
        None if channels == SourceChannels::Cmyk => crate::default_cmyk_profile(),
        None => ColorProfile::default(),
    };
    check_channels(channels, &profile)?;
    Ok(SourceInterpretation {
        channels,
        depth,
        profile,
        profile_assumed,
    })
}

fn check_channels(channels: SourceChannels, profile: &ColorProfile) -> Result<(), String> {
    let actual = profile_channels(profile)?;
    let compatible = crate::icc::channels_compatible(channels, actual, matches!(profile, ColorProfile::Builtin(_)));
    if compatible {
        Ok(())
    } else {
        Err("Image channels disagree with the embedded ICC profile".into())
    }
}

fn output_row_bytes(
    extent: [u32; 2],
    interpretation: &SourceInterpretation,
) -> Result<usize, String> {
    validate_extent(extent, layer_core::MAX_EXTENT)?;
    check_channels(interpretation.channels, &interpretation.profile)?;
    Ok(extent[0] as usize * interpretation.pixel_bytes())
}

fn swap_u16(bytes: &mut [u8]) {
    for code in bytes.as_chunks_mut::<2>().0 {
        code.swap(0, 1);
    }
}
fn err(error: impl std::fmt::Display + 'static) -> String {
    let codec: &dyn std::any::Any = &error;
    let out_of_memory = matches!(codec.downcast_ref(), Some(tiff::TiffError::LimitsExceeded))
        || matches!(codec.downcast_ref(), Some(png::DecodingError::LimitsExceeded))
        || matches!(codec.downcast_ref(), Some(gif::DecodingError::OutOfMemory))
        || matches!(codec.downcast_ref(), Some(image_webp::DecodingError::MemoryLimitExceeded))
        || matches!(codec.downcast_ref(), Some(libjpeg_turbo_rs::JpegError::AllocationFailed { .. }));
    if out_of_memory { layer_core::DRAWING_MEMORY_EXCEEDED.into() } else { error.to_string() }
}
/// Delivered ICC bytes; built-in spaces describe gray samples with a gray profile.
fn delivery_icc(interpretation: &SourceInterpretation) -> Result<Vec<u8>, String> {
    if matches!(
        interpretation.channels,
        SourceChannels::Gray | SourceChannels::GrayAlpha
    ) && let ColorProfile::Builtin(space) = interpretation.profile
    {
        profile_bytes(&crate::gray_profile(space)?)
    } else {
        profile_bytes(&interpretation.profile)
    }
}
fn check_cancel(cancelled: &std::sync::atomic::AtomicBool) -> Result<(), String> {
    if cancelled.load(std::sync::atomic::Ordering::Acquire) {
        Err("Image operation cancelled".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod jpeg_tests;
#[cfg(test)]
mod output_tests;
#[cfg(test)]
mod raster_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) mod test_support;
