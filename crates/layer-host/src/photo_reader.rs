use layer_color::photo::{DecodeLimits, DecodedLayeredPhoto, DecodedPhoto, PhotoPreview};
#[cfg(not(target_arch = "wasm32"))]
use layer_core::{ProjectLimits, temp_files};
#[cfg(not(target_arch = "wasm32"))]
use std::{io::SeekFrom, sync::Arc};
use std::{fs::File, io::{BufReader, Read, Seek, Write}, sync::atomic::{AtomicBool, Ordering}};

pub const HELPER: &str = if cfg!(windows) { "capy-photo-reader.exe" } else { "capy-photo-reader" };
pub const DEADLINE: std::time::Duration = std::time::Duration::from_secs(120);

pub trait Input: Read + Seek {}
impl<T: Read + Seek> Input for T {}
pub type Decoder = fn(&mut dyn Input, DecodeLimits, &AtomicBool) -> Result<DecodedPhoto, String>;
pub type LayeredDecoder = fn(&mut dyn Input, DecodeLimits, &AtomicBool) -> Result<DecodedLayeredPhoto, String>;
pub type PreviewDecoder = fn(&mut dyn Input, DecodeLimits, &AtomicBool) -> Result<PhotoPreview, String>;

pub fn local(input: &mut dyn Input, limits: DecodeLimits, cancelled: &AtomicBool) -> Result<DecodedPhoto, String> {
    layer_color::photo::read_photo_reserved(BufReader::new(input), limits, cancelled, &layer_core::MemoryBudget::process())
}

pub fn local_layers(input: &mut dyn Input, limits: DecodeLimits, cancelled: &AtomicBool) -> Result<DecodedLayeredPhoto, String> {
    layer_color::photo::read_photo_layers_reserved(BufReader::new(input), limits, cancelled, &layer_core::MemoryBudget::process())
}

pub fn local_preview(input: &mut dyn Input, limits: DecodeLimits, cancelled: &AtomicBool) -> Result<PhotoPreview, String> {
    let mut input = BufReader::new(input);
    let (limits, _working) = layer_color::photo::admit_decode(&mut input, limits, &layer_core::MemoryBudget::process())?;
    layer_color::photo::read_photo_preview(input, limits, PREVIEW_BOUND, cancelled)
}

const THUMBNAIL_MAX_SOURCE_BYTES: usize = 256 << 20;
const THUMBNAIL_MAX_JPEG_WORKING_BYTES: usize = 768 << 20;
const THUMBNAIL_MAX_DIMENSION: u32 = 16_384;
const PREVIEW_BOUND: u32 = layer_core::package::preview::MAX_PREVIEW_DIMENSION;

pub fn thumbnail(
    input: &mut dyn Input,
    decode: PreviewDecoder,
    import_limits: DecodeLimits,
    cancelled: &AtomicBool,
    fonts: Option<&dyn layer_text::FontSource>,
) -> Result<layer_core::package::preview::Preview, String> {
    active(cancelled)?;
    let mut magic = [0; 8];
    input.read_exact(&mut magic).map_err(|e| e.to_string())?;
    input.rewind().map_err(|e| e.to_string())?;
    let jpeg = magic.starts_with(b"\xff\xd8");
    let working = if jpeg { THUMBNAIL_MAX_JPEG_WORKING_BYTES } else { THUMBNAIL_MAX_SOURCE_BYTES };
    let limits = DecodeLimits {
        source_bytes: import_limits.source_bytes.min(THUMBNAIL_MAX_SOURCE_BYTES),
        codec_bytes: import_limits.codec_bytes.min(working),
        dimension: import_limits.dimension.min(THUMBNAIL_MAX_DIMENSION),
    };
    if layer_psd::sniff_clip(&magic) {
        let png = layer_psd::clip::read_clip_canvas_preview(&mut &mut *input, limits.source_bytes as u64, cancelled).map_err(|e| e.to_string())?;
        return rgba(decode(&mut std::io::Cursor::new(png), limits, cancelled)?);
    }
    if magic.starts_with(b"PK\x03\x04") && layer_psd::is_procreate(&mut &mut *input) {
        let png = layer_psd::procreate::read_procreate_thumbnail(&mut &mut *input, limits.source_bytes as u64, cancelled).map_err(|e| e.to_string())?;
        return rgba(decode(&mut std::io::Cursor::new(png), limits, cancelled)?);
    }
    if layer_svg::maybe_svg_prefix(&magic) {
        let mut sniff = vec![0u8; 4096];
        let mut filled = 0usize;
        while filled < sniff.len() {
            match input.read(&mut sniff[filled..]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        sniff.truncate(filled);
        input.rewind().map_err(|e| e.to_string())?;
        if layer_svg::sniff_svg(&sniff) {
            let svg_limits = layer_svg::SvgImportLimits::from_app_limits(
                layer_core::ProjectLimits {
                    dimension: limits.dimension,
                    raster_bytes: limits.source_bytes as u64,
                    ..layer_core::ProjectLimits::for_import()
                },
                limits,
            );
            let (extent, pixels) = layer_svg::render_svg_preview(&mut *input, PREVIEW_BOUND, &svg_limits, cancelled, fonts)
                .map_err(|e| e.to_string())?;
            return layer_core::package::preview::Preview::from_rgba(extent, pixels.into());
        }
    }
    let psd = layer_psd::sniff_psd(&magic);
    let embedded = if jpeg {
        layer_color::photo::jpeg_thumbnail(BufReader::new(&mut *input))
    } else if psd {
        let budget = limits.source_bytes.min(layer_core::package::preview::MAX_PREVIEW_BYTES);
        layer_psd::import::read_psd_thumbnail(&mut &mut *input, budget as u64, cancelled)
    } else {
        None
    };
    if let Some(bytes) = embedded {
        let small = DecodeLimits { dimension: limits.dimension.min(PREVIEW_BOUND * 2), ..limits };
        if let Ok(preview) = decode(&mut std::io::Cursor::new(bytes), small, cancelled) {
            return rgba(preview);
        }
    }
    active(cancelled)?;
    if psd {
        input.rewind().map_err(|e| e.to_string())?;
        let layered_limits = layer_psd::PsdImportLimits {
            project: layer_core::ProjectLimits { dimension: limits.dimension, raster_bytes: limits.source_bytes as u64, ..layer_core::ProjectLimits::for_import() },
            memory_budget: Some(layer_core::MemoryBudget::process()),
            max_file_bytes: limits.source_bytes as u64,
            ..Default::default()
        };
        let composite = layer_psd::import_psd_flattened_image_from_reader(&mut &mut *input, &layered_limits, cancelled).map_err(|e| e.to_string())?;
        return preview(&composite.image, cancelled);
    }
    let length = input.seek(std::io::SeekFrom::End(0)).map_err(|e| e.to_string())?;
    if length > limits.source_bytes.min(limits.codec_bytes) as u64 {
        return Err("The encoded image exceeds the thumbnail budget".into());
    }
    input.rewind().map_err(|e| e.to_string())?;
    rgba(decode(input, limits, cancelled)?)
}
pub fn preview(source: &layer_core::color::source::SourceImage, cancelled: &AtomicBool) -> Result<layer_core::package::preview::Preview, String> {
    rgba(layer_color::photo::source_preview(source, PREVIEW_BOUND, cancelled)?)
}
fn rgba(preview: PhotoPreview) -> Result<layer_core::package::preview::Preview, String> {
    layer_core::package::preview::Preview::from_rgba(preview.extent, preview.rgba.into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhotoOperation { Single, Preview, Layered }

pub struct PhotoJob { pub input: File, pub output: File, pub errors: File, pub limits: DecodeLimits, pub operation: PhotoOperation }

pub fn active(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Acquire) { Err("Image import cancelled".into()) } else { Ok(()) }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn check_job(cancelled: &AtomicBool, deadline: std::time::Instant) -> Result<(), String> {
    active(cancelled)?;
    if std::time::Instant::now() >= deadline {
        return Err("Photo decoding timed out".into());
    }
    Ok(())
}

pub fn helper() -> Result<std::path::PathBuf, String> {
    let executable = std::env::current_exe().map_err(|e| e.to_string())?;
    helper_for(&executable)
}

fn helper_for(executable: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let cargo_profile = executable.parent().filter(|folder| folder.file_name().is_some_and(|name| name == "out"))
        .and_then(|folder| folder.ancestors().nth(3)).filter(|folder| folder.file_name().is_some_and(|name| name == "build"))
        .and_then(std::path::Path::parent);
    executable.ancestors().skip(1).take(2).chain(cargo_profile).map(|folder| folder.join(HELPER))
        .find(|path| path.is_file()).ok_or_else(|| "Photo decoder is unavailable".into())
}

pub fn arguments(job: &PhotoJob) -> [String; 4] {
    let limits = job.limits;
    let operation = match job.operation { PhotoOperation::Single => "0", PhotoOperation::Preview => "1", PhotoOperation::Layered => "2" };
    [limits.source_bytes.to_string(), limits.codec_bytes.to_string(), limits.dimension.to_string(), operation.into()]
}

pub fn limits(arguments: &[String]) -> Result<(DecodeLimits, PhotoOperation), String> {
    let [source_bytes, codec_bytes, dimension, operation] = arguments else { return Err("Invalid photo decoder arguments".into()) };
    let number = |value: &String| value.parse::<usize>().map_err(|e| e.to_string());
    let operation = match operation.as_str() { "0" => PhotoOperation::Single, "1" => PhotoOperation::Preview, "2" => PhotoOperation::Layered, _ => return Err("Invalid photo decoder arguments".into()) };
    Ok((DecodeLimits { source_bytes: number(source_bytes)?, codec_bytes: number(codec_bytes)?,
        dimension: u32::try_from(number(dimension)?).map_err(|e| e.to_string())? }, operation))
}

#[cfg(not(target_arch = "wasm32"))]
fn run_job(mut input: impl Read, limits: DecodeLimits, operation: PhotoOperation, cancelled: &AtomicBool, run: impl FnOnce(&PhotoJob) -> Result<bool, String>) -> Result<PhotoJob, String> {
    active(cancelled)?;
    let directory = temp_files::directory()?;
    let file = |name| temp_files::anonymous(directory, name).map_err(|e| e.to_string());
    let mut job = PhotoJob { input: file("photo-input")?, output: file("photo-output")?, errors: file("photo-errors")?, limits, operation };
    let mut buffer = [0; 64 * 1024];
    let mut length = 0usize;
    loop {
        active(cancelled)?;
        let count = input.read(&mut buffer).map_err(|e| e.to_string())?;
        if count == 0 { break; }
        length = length.checked_add(count).filter(|length| *length <= limits.codec_bytes).ok_or(layer_core::DRAWING_MEMORY_EXCEEDED)?;
        job.input.write_all(&buffer[..count]).map_err(|e| e.to_string())?;
    }
    job.input.rewind().map_err(|e| e.to_string())?;
    let (limits, working) = layer_color::photo::admit_decode(&mut BufReader::new(&job.input), limits, &layer_core::MemoryBudget::process())?;
    job.limits = limits;
    let succeeded = run(&job)?;
    drop(working);
    active(cancelled)?;
    if !succeeded {
        job.errors.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
        let mut detail = String::new();
        (&job.errors).take(8192).read_to_string(&mut detail).map_err(|e| e.to_string())?;
        let detail = detail.trim();
        return Err(if detail.is_empty() { "Photo decoder failed".into() } else { detail.to_owned() });
    }
    job.output.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    Ok(job)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn decode_preview(input: impl Read, limits: DecodeLimits, cancelled: &AtomicBool, run: impl FnOnce(&PhotoJob) -> Result<bool, String>) -> Result<PhotoPreview, String> {
    let job = run_job(input, limits, PhotoOperation::Preview, cancelled, run)?;
    let mut output = BufReader::new(&job.output);
    let mut header = [0; 8];
    output.read_exact(&mut header).map_err(|e| e.to_string())?;
    let extent = [u32::from_le_bytes([header[0], header[1], header[2], header[3]]), u32::from_le_bytes([header[4], header[5], header[6], header[7]])];
    if extent.contains(&0) || extent.iter().any(|side| *side > PREVIEW_BOUND) { return Err("Invalid photo decoder response".into()); }
    let mut rgba = vec![0; extent[0] as usize * extent[1] as usize * 4];
    output.read_exact(&mut rgba).map_err(|e| e.to_string())?;
    if output.read(&mut [0]).map_err(|e| e.to_string())? != 0 { return Err("Invalid photo decoder response".into()); }
    Ok(PhotoPreview { extent, rgba })
}

#[cfg(not(target_arch = "wasm32"))]
fn open_package(job: &PhotoJob, cancelled: &AtomicBool) -> Result<(u8, layer_core::Artwork, layer_core::DocumentMemory), String> {
    let limits = job.limits;
    let directory = temp_files::directory()?;
    let mut output = BufReader::new(&job.output);
    let mut flags = [0];
    output.read_exact(&mut flags).map_err(|e| e.to_string())?;
    if flags[0] > 3 { return Err("Invalid photo decoder response".into()); }
    let project = ProjectLimits { asset_bytes: limits.source_bytes as u64 + layer_core::color::source::MAX_PROFILE_BYTES as u64 + layer_core::PhotoMetadata::MAX_BYTES as u64,
        dimension: limits.dimension, ..ProjectLimits::for_import() };
    let backing = layer_core::package::spool::BoundedSpool::new(
        layer_core::package::spool::SpoolDestination::Temporary {
            directory,
            prefix: "package",
        },
        project.asset_bytes + project.metadata_bytes,
        layer_core::package::spool::SPOOL_CHUNK_BYTES,
        layer_core::package::storage_budget::StorageBudget::process(),
        layer_core::package::storage_budget::storage_facts_for_path,
    )
    .map_err(|e| e.to_string())?
    .copy(&mut output, cancelled)
    .map_err(|e| e.to_string())?
    .into_backing()?;
    let layer_core::package::codec::OpenOutcome::Candidate { artwork, memory, .. } = layer_core::package::codec::open(backing, project, cancelled)? else {
        return Err("Invalid photo decoder package".into());
    };
    Ok((flags[0], artwork, memory))
}

#[cfg(not(target_arch = "wasm32"))]
pub fn decode(input: impl Read, limits: DecodeLimits, cancelled: &AtomicBool, run: impl FnOnce(&PhotoJob) -> Result<bool, String>) -> Result<DecodedPhoto, String> {
    let job = run_job(input, limits, PhotoOperation::Single, cancelled, run)?;
    let (flags, artwork, mut memory) = open_package(&job, cancelled)?;
    let mut sources = artwork.paint.iter().filter_map(|(_, _, paint)| paint.base.as_ref().map(|base| base.image.storage().clone()));
    let source = sources.next().ok_or("Photo decoder returned no image")?;
    if sources.next().is_some() || source.extent.iter().any(|size| *size > job.limits.dimension) || source.resident_bytes() > job.limits.source_bytes {
        return Err("Photo decoder image exceeds admission".into());
    }
    source.validate()?;
    Ok(DecodedPhoto { source: Arc::unwrap_or_clone(source), reservation: memory.take_reservation(), metadata: (*artwork.metadata).clone(), first_frame: flags & 1 != 0, primary_image: flags & 2 != 0 })
}

#[cfg(not(target_arch = "wasm32"))]
pub fn decode_layers(input: impl Read, limits: DecodeLimits, cancelled: &AtomicBool, run: impl FnOnce(&PhotoJob) -> Result<bool, String>) -> Result<DecodedLayeredPhoto, String> {
    let job = run_job(input, limits, PhotoOperation::Layered, cancelled, run)?;
    let (flags, artwork, mut memory) = open_package(&job, cancelled)?;
    let root = artwork.compositions.get(artwork.root).ok_or("Invalid photo decoder package")?;
    let stack = artwork.stacks.get(root.result).ok_or("Invalid photo decoder package")?;
    if stack.entries.is_empty() { return Err("Photo decoder returned no image".into()); }
    if stack.entries.len() > layer_color::photo::MAX_ANIMATION_FRAMES {
        return Err("Photo decoder image exceeds admission".into());
    }
    let mut frames = Vec::with_capacity(stack.entries.len());
    let mut resident = 0usize;
    let mut extent = None;
    for &entry in stack.entries.iter().rev() {
        let occ = artwork.occurrences.get(entry).ok_or("Invalid photo decoder package")?;
        let layer_core::authored::OccurrenceContent::Paint(paint) = occ.content else {
            return Err("Invalid photo decoder package".into());
        };
        let base = artwork.paint.get(paint).and_then(|paint| paint.base.as_ref()).ok_or("Photo decoder returned no image")?;
        let source = base.image.storage().clone();
        let expected = *extent.get_or_insert(source.extent);
        resident = resident.saturating_add(source.resident_bytes());
        if base.offset != [0, 0]
            || source.extent != expected
            || source.extent.iter().any(|size| *size > job.limits.dimension)
            || resident > job.limits.source_bytes
        {
            return Err("Photo decoder image exceeds admission".into());
        }
        source.validate()?;
        frames.push(layer_color::photo::DecodedFrame { source: Arc::unwrap_or_clone(source), offset: [0, 0] });
    }
    let mut omissions = Vec::new();
    if frames.len() > 1 {
        if flags != 0 { return Err("Invalid photo decoder response".into()); }
        omissions.push(layer_color::photo::PhotoOmission::AnimationTimingLost);
    } else {
        if flags & 1 != 0 { omissions.push(layer_color::photo::PhotoOmission::FirstFrameOnly); }
        if flags & 2 != 0 { omissions.push(layer_color::photo::PhotoOmission::PrimaryImageOnly); }
    }
    Ok(DecodedLayeredPhoto {
        extent: extent.unwrap(),
        frames,
        metadata: (*artwork.metadata).clone(),
        omissions,
        reservation: memory.take_reservation(),
    })
}

pub fn serve(input: File, output: &mut impl Write, limits: DecodeLimits, operation: PhotoOperation) -> Result<(), String> {
    let cancel = AtomicBool::new(false);
    let (document, flags) = match operation {
        PhotoOperation::Preview => {
            let preview = layer_color::photo::read_photo_preview(BufReader::new(input), limits, PREVIEW_BOUND, &cancel)?;
            output.write_all(&preview.extent[0].to_le_bytes()).map_err(|e| e.to_string())?;
            output.write_all(&preview.extent[1].to_le_bytes()).map_err(|e| e.to_string())?;
            return output.write_all(&preview.rgba).map_err(|e| e.to_string());
        }
        PhotoOperation::Single => {
            let photo = layer_color::photo::read_photo_detailed_with_cancel(BufReader::new(input), limits, &cancel)?;
            let depth = photo.source.interpretation.depth;
            let flags = u8::from(photo.first_frame) | u8::from(photo.primary_image) << 1;
            (layer_color::photo_project(photo.source, photo.metadata, "Photo".into(), depth)?, flags)
        }
        PhotoOperation::Layered => {
            let photo = layer_color::photo::read_photo_layers(BufReader::new(input), limits, &cancel)?;
            let first_frame = photo.omissions.contains(&layer_color::photo::PhotoOmission::FirstFrameOnly);
            let primary_image = photo.omissions.contains(&layer_color::photo::PhotoOmission::PrimaryImageOnly);
            let depth = photo.frames.first().ok_or("Photo has no frames")?.source.interpretation.depth;
            let document = layer_color::photo_layers_project(photo, "Photo".into(), "Photo", depth, |n| format!("Frame {n}").into())?;
            (document, u8::from(first_frame) | u8::from(primary_image) << 1)
        }
    };
    let capture = layer_core::Editor::new(document).capture(1, Default::default()).map_err(|e| e.to_string())?;
    let package = layer_core::package::codec::PreparedPackage::prepare(&capture, None, &cancel)?;
    output.write_all(&[flags]).map_err(|e| e.to_string())?;
    package.write(output, &cancel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progressive_wallpaper_thumbnails_respect_the_available_decode_budget() {
        fn admit(input: &mut dyn Input, limits: DecodeLimits, _: &AtomicBool) -> Result<PhotoPreview, String> {
            let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts {
                total_bytes: Some(4 << 30), available_bytes: Some(2 << 30), ..Default::default()
            });
            let (admitted, _working) = layer_color::photo::admit_decode(&mut BufReader::new(input), limits, &budget)?;
            assert!(admitted.codec_bytes < limits.codec_bytes);
            Ok(PhotoPreview { extent: [1, 1], rgba: vec![255; 4] })
        }
        let frame = b"\xff\xd8\xff\xc2\0\x11\x08\x15\x80\x20\x40\x03\x01\x22\0\x02\x11\x01\x03\x11\x01";
        let preview = |bytes| thumbnail(&mut std::io::Cursor::new(frame), admit,
            DecodeLimits { source_bytes: bytes, codec_bytes: bytes, dimension: 16384 }, &AtomicBool::new(false), None);
        preview(640 << 20).unwrap();
        assert_eq!(preview(256 << 20).unwrap_err(), layer_core::DRAWING_MEMORY_EXCEEDED);
    }

    #[test]
    fn helper_discovery_supports_installed_and_cargo_artifacts() {
        let directory = std::env::temp_dir().join(format!("capy-photo-helper-{}", layer_core::PortableId::random()));
        let profile = directory.join("debug");
        let output = profile.join("build/layer-linux/0123456789abcdef/out");
        std::fs::create_dir_all(&output).unwrap();
        let helper = profile.join(HELPER);
        std::fs::write(&helper, []).unwrap();
        for executable in [profile.join("capy"), profile.join("deps/capy-hash"), output.join("capy-hash")] {
            assert_eq!(helper_for(&executable).unwrap(), helper, "{executable:?}");
        }
        assert!(helper_for(&profile.join("other/package/unit/out/capy")).is_err());
        let adjacent = output.join(HELPER);
        std::fs::write(&adjacent, []).unwrap();
        assert_eq!(helper_for(&output.join("capy-hash")).unwrap(), adjacent);
        std::fs::remove_file(adjacent).unwrap();
        std::fs::remove_file(helper).unwrap();
        assert!(helper_for(&output.join("capy-hash")).is_err());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn confined_photos_match_local_decoding() {
        let _ = temp_files::set_directory(std::env::temp_dir().join("capy-layer-host-tests"));
        let source = layer_core::color::source::rgba8_source([16, 12], |_, _| [210, 45, 83, 180]);
        let png = layer_color::source_png(&source, Default::default(), usize::MAX, || false).unwrap();
        let limits = DecodeLimits { source_bytes: 1 << 20, codec_bytes: 1 << 20, dimension: 64 };
        let cancelled = AtomicBool::new(false);
        let local = local(&mut std::io::Cursor::new(&png), limits, &cancelled).unwrap();
        let run = |job: &PhotoJob| serve(job.input.try_clone().unwrap(), &mut job.output.try_clone().unwrap(), job.limits, job.operation).map(|()| true);
        let confined = decode(std::io::Cursor::new(&png), limits, &cancelled, run).unwrap();
        let preview = local_preview(&mut std::io::Cursor::new(&png), limits, &cancelled).unwrap();
        let confined_preview = decode_preview(std::io::Cursor::new(&png), limits, &cancelled, run).unwrap();
        assert_eq!((preview.extent, &preview.rgba), (confined_preview.extent, &confined_preview.rgba));
        let pixels = |photo: &DecodedPhoto| photo.source.tiles.iter().map(|(at, tile)| (*at, tile.descriptor, tile.decode_on_worker().unwrap())).collect::<Vec<_>>();
        assert_eq!(pixels(&local), pixels(&confined));
        assert_eq!((local.source.extent, local.source.resolution, &local.source.interpretation, &local.metadata, local.first_frame, local.primary_image),
            (confined.source.extent, confined.source.resolution, &confined.source.interpretation, &confined.metadata, confined.first_frame, confined.primary_image));
    }

    #[test]
    fn helper_error_output_is_trimmed_for_full_and_preview_jobs() {
        let _ = temp_files::set_directory(std::env::temp_dir().join("capy-layer-host-tests"));
        let limits = DecodeLimits { source_bytes: 1 << 20, codec_bytes: 1 << 20, dimension: 64 };
        let cancelled = AtomicBool::new(false);
        let raw = layer_color::photo::CAMERA_RAW_UNSUPPORTED;
        let tiff = layer_color::photo::TIFF_STRUCTURE_UNVERIFIED;
        for (stderr, expected) in [
            (format!("{raw}\n"), raw),
            (format!("{raw}\r\n"), raw),
            (format!("{tiff}\n"), tiff),
            (format!("{tiff}\r\n"), tiff),
            ("  \r\n".to_owned(), "Photo decoder failed"),
        ] {
            let emit = |job: &PhotoJob| {
                job.errors.try_clone().unwrap().write_all(stderr.as_bytes()).unwrap();
                Ok(false)
            };
            assert_eq!(decode(std::io::Cursor::new(b"II*\0"), limits, &cancelled, emit).err().as_deref(), Some(expected));
            assert_eq!(decode_preview(std::io::Cursor::new(b"II*\0"), limits, &cancelled, emit).err().as_deref(), Some(expected));
        }
    }

    #[test]
    fn decode_layers_matches_local_layers_and_rejects_excess_frames() {
        let _ = temp_files::set_directory(std::env::temp_dir().join("capy-layer-host-tests"));
        let mut gif = b"GIF89a\x01\0\x01\0\x81\0\0\xff\0\0\0\xff\0\0\0\xff\xff\xff\0".to_vec();
        for i in 0..3u8 {
            gif.extend_from_slice(&[0x21, 0xf9, 0x04, 0x04, 0x05, 0x00, 0x00, 0x00, 0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 0x02, 0x02, 0x44 | (i << 3), 0x01, 0x00]);
        }
        gif.push(b';');
        let limits = DecodeLimits { source_bytes: 4 << 20, codec_bytes: 4 << 20, dimension: 64 };
        let cancelled = AtomicBool::new(false);
        let expected = local_layers(&mut std::io::Cursor::new(&gif), limits, &cancelled).unwrap();
        let run = |job: &PhotoJob| serve(job.input.try_clone().unwrap(), &mut job.output.try_clone().unwrap(), job.limits, job.operation).map(|()| true);
        let actual = decode_layers(std::io::Cursor::new(&gif), limits, &cancelled, run).unwrap();
        assert_eq!((actual.extent, &actual.metadata, &actual.omissions, actual.frames.len()),
            (expected.extent, &expected.metadata, &expected.omissions, 3));
        for (exp, act) in expected.frames.iter().zip(&actual.frames) {
            let mut a = vec![0; exp.source.row_bytes()];
            let mut b = vec![0; act.source.row_bytes()];
            exp.source.rows().read(0, &mut a).unwrap();
            act.source.rows().read(0, &mut b).unwrap();
            assert_eq!(a, b);
        }

        let mut artwork = layer_core::Artwork::new([1, 1]).unwrap();
        let source = layer_core::color::source::rgba8_source([1, 1], |_, _| [255, 0, 0, 255]);
        let root_stack = artwork.compositions.get(artwork.root).unwrap().result;
        let mut entries = Vec::with_capacity(layer_color::photo::MAX_ANIMATION_FRAMES + 1);
        for i in 0..=layer_color::photo::MAX_ANIMATION_FRAMES {
            let paint = artwork.paint.insert(layer_core::PortableId::random(), layer_core::authored::PaintSource {
                domain: [1, 1], raster: Default::default(),
                base: Some(layer_core::authored::PaintBase::new(source.clone().into())), operations: Default::default(),
            }).unwrap();
            let occ = artwork.occurrences.insert(layer_core::PortableId::random(),
                layer_core::authored::Occurrence::new(layer_core::authored::OccurrenceContent::Paint(paint), format!("F{i}"))).unwrap();
            entries.push(occ);
        }
        artwork.stacks.get_mut(root_stack).unwrap().entries = entries;
        let capture = layer_core::Editor::new(layer_core::Document::from_artwork(artwork).unwrap()).capture(1, Default::default()).unwrap();
        let package = layer_core::package::codec::PreparedPackage::prepare(&capture, None, &cancelled).unwrap();
        let emit_513 = |job: &PhotoJob| {
            let mut out = job.output.try_clone().unwrap();
            out.write_all(&[0]).unwrap();
            package.write(&mut out, &cancelled).unwrap();
            Ok(true)
        };
        assert!(decode_layers(std::io::Cursor::new(&gif), limits, &cancelled, emit_513).is_err());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn shared_deadline_and_cancellation_checks_match_policy() {
        use std::time::{Duration, Instant};
        let active = AtomicBool::new(false);
        let cancelled = AtomicBool::new(true);
        let future = Instant::now() + Duration::from_secs(60);
        let expired = Instant::now();
        assert_eq!(check_job(&active, future), Ok(()));
        assert_eq!(check_job(&active, expired).unwrap_err(), "Photo decoding timed out");
        assert_eq!(check_job(&cancelled, expired).unwrap_err(), "Image import cancelled");
    }

    #[test]
    fn svg_renders_gallery_thumbnail() {
        let svg = br##"<?xml version="1.0" encoding="UTF-8"?>
        <svg xmlns="http://www.w3.org/2000/svg" width="160" height="80"><rect width="160" height="80" fill="#228844"/></svg>"##;
        let limits = DecodeLimits { source_bytes: 16 << 20, codec_bytes: 16 << 20, dimension: 4096 };
        let cancel = AtomicBool::new(false);
        let thumb = thumbnail(&mut std::io::Cursor::new(svg.as_slice()), local_preview, limits, &cancel, None).unwrap();
        assert_eq!(thumb.size(), [160, 80]);
    }
}
