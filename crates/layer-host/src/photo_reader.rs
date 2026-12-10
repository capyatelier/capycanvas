use layer_color::photo::{DecodeLimits, DecodedPhoto};
#[cfg(not(target_arch = "wasm32"))]
use layer_core::{ProjectLimits, temp_files};
#[cfg(not(target_arch = "wasm32"))]
use std::{io::SeekFrom, sync::Arc};
use std::{fs::File, io::{BufReader, Read, Seek, Write}, sync::atomic::{AtomicBool, Ordering}};

pub const HELPER: &str = if cfg!(windows) { "capy-photo-reader.exe" } else { "capy-photo-reader" };

pub trait Input: Read + Seek {}
impl<T: Read + Seek> Input for T {}
pub type Decoder = fn(&mut dyn Input, DecodeLimits, &AtomicBool) -> Result<DecodedPhoto, String>;

pub fn local(input: &mut dyn Input, limits: DecodeLimits, cancelled: &AtomicBool) -> Result<DecodedPhoto, String> {
    layer_color::photo::read_photo_reserved(BufReader::new(input), limits, cancelled, &layer_core::MemoryBudget::process())
}

pub const THUMBNAIL_MAX_FILE_BYTES: u64 = 64 << 20;
const THUMBNAIL_MAX_SOURCE_BYTES: usize = 256 << 20;
const THUMBNAIL_MAX_DIMENSION: u32 = 16_384;

pub fn thumbnail_reads_whole_file(name: &str) -> bool {
    cfg!(target_arch = "wasm32") || !name.rsplit_once('.').is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("clip"))
}

pub fn thumbnail(input: &mut dyn Input, decode: Decoder, import_limits: DecodeLimits, cancelled: &AtomicBool) -> Result<layer_core::package::preview::Preview, String> {
    let limits = DecodeLimits {
        source_bytes: import_limits.source_bytes.min(THUMBNAIL_MAX_SOURCE_BYTES),
        codec_bytes: import_limits.codec_bytes.min(THUMBNAIL_MAX_SOURCE_BYTES),
        dimension: import_limits.dimension.min(THUMBNAIL_MAX_DIMENSION),
    };
    let mut magic = Vec::with_capacity(8);
    Read::take(&mut *input, 8).read_to_end(&mut magic).map_err(|e| e.to_string())?;
    input.rewind().map_err(|e| e.to_string())?;
    if layer_psd::sniff_clip(&magic) {
        let png = layer_psd::clip::read_clip_canvas_preview(&mut &mut *input, limits.source_bytes as u64, cancelled).map_err(|e| e.to_string())?;
        return preview(&decode(&mut std::io::Cursor::new(png), limits, cancelled)?.source, cancelled);
    }
    if layer_psd::sniff_psd(&magic) {
        let layered_limits = layer_psd::PsdImportLimits {
            project: layer_core::ProjectLimits { dimension: limits.dimension, raster_bytes: limits.source_bytes as u64, ..layer_core::ProjectLimits::for_import() },
            memory_budget: Some(layer_core::MemoryBudget::process()),
            max_file_bytes: THUMBNAIL_MAX_FILE_BYTES,
            ..Default::default()
        };
        let composite = layer_psd::import_psd_flattened_image_from_reader(&mut &mut *input, &layered_limits, cancelled).map_err(|e| e.to_string())?;
        return preview(&composite.image, cancelled);
    }
    preview(&decode(input, limits, cancelled)?.source, cancelled)
}
pub fn preview(source: &layer_core::color::source::SourceImage, cancelled: &AtomicBool) -> Result<layer_core::package::preview::Preview, String> {
    use layer_core::color::{ColorProfile, RgbSpace, SampleDepth, source::{SourceChannels, SourceInterpretation}};
    let mut rows = source.rows();
    let bound = layer_core::package::preview::MAX_PREVIEW_DIMENSION;
    let (extent, pixels) = layer_color::preview_encoded_rows(source.extent, [bound; 2], RgbSpace::Srgb, &source.interpretation, |y, row| {
        active(cancelled)?;
        rows.read(y, row)
    })?;
    let target = SourceInterpretation { channels: SourceChannels::Rgba, depth: SampleDepth::U8, profile: ColorProfile::Builtin(RgbSpace::Srgb), profile_assumed: false };
    let mut rgba = vec![0; pixels.len() * 4];
    layer_color::WorkingEncoder::new(RgbSpace::Srgb, &target, Default::default())?.encode_premultiplied(&pixels, &mut rgba, None, [0, 0])?;
    layer_core::package::preview::Preview::from_rgba(extent, rgba.into())
}

pub struct PhotoJob { pub input: File, pub output: File, pub errors: File, pub limits: DecodeLimits }

pub fn active(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Acquire) { Err("Image import cancelled".into()) } else { Ok(()) }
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

pub fn arguments(limits: DecodeLimits) -> [String; 3] {
    [limits.source_bytes.to_string(), limits.codec_bytes.to_string(), limits.dimension.to_string()]
}

pub fn limits(arguments: &[String]) -> Result<DecodeLimits, String> {
    let [source_bytes, codec_bytes, dimension] = arguments else { return Err("Invalid photo decoder arguments".into()) };
    let number = |value: &String| value.parse::<usize>().map_err(|e| e.to_string());
    Ok(DecodeLimits { source_bytes: number(source_bytes)?, codec_bytes: number(codec_bytes)?,
        dimension: u32::try_from(number(dimension)?).map_err(|e| e.to_string())? })
}

#[cfg(not(target_arch = "wasm32"))]
pub fn decode(mut input: impl Read, limits: DecodeLimits, cancelled: &AtomicBool, run: impl FnOnce(&PhotoJob) -> Result<bool, String>) -> Result<DecodedPhoto, String> {
    active(cancelled)?;
    let directory = temp_files::directory()?;
    let file = |name| temp_files::anonymous(directory, name).map_err(|e| e.to_string());
    let mut job = PhotoJob { input: file("photo-input")?, output: file("photo-output")?, errors: file("photo-errors")?, limits };
    let mut buffer = [0; 64 * 1024];
    let mut length = 0usize;
    loop {
        active(cancelled)?;
        let count = input.read(&mut buffer).map_err(|e| e.to_string())?;
        if count == 0 { break; }
        length = length.checked_add(count).filter(|length| *length <= limits.codec_bytes).ok_or("The encoded image exceeds the codec budget")?;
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
        return Err(if detail.trim().is_empty() { "Photo decoder failed".into() } else { detail });
    }
    job.output.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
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
    let layer_core::package::codec::OpenOutcome::Candidate { artwork, mut memory, .. } = layer_core::package::codec::open(backing, project, cancelled)? else {
        return Err("Invalid photo decoder package".into());
    };
    let mut sources = artwork.paint.iter().filter_map(|(_, _, paint)| paint.base.as_ref().map(|base| base.image.storage().clone()));
    let source = sources.next().ok_or("Photo decoder returned no image")?;
    if sources.next().is_some() || source.extent.iter().any(|size| *size > limits.dimension) || source.resident_bytes() > limits.source_bytes {
        return Err("Photo decoder image exceeds admission".into());
    }
    source.validate()?;
    Ok(DecodedPhoto { source: Arc::unwrap_or_clone(source), reservation: memory.take_reservation(), metadata: (*artwork.metadata).clone(), first_frame: flags[0] & 1 != 0, primary_image: flags[0] & 2 != 0 })
}

pub fn serve(input: File, output: &mut impl Write, limits: DecodeLimits) -> Result<(), String> {
    let cancel = AtomicBool::new(false);
    let photo = layer_color::photo::read_photo_detailed_with_cancel(BufReader::new(input), limits, &cancel)?;
    let depth = photo.source.interpretation.depth;
    let document = layer_color::photo_project(photo.source, photo.metadata, "Photo".into(), depth)?;
    let capture = layer_core::Editor::new(document).capture(1, Default::default()).map_err(|e| e.to_string())?;
    let package = layer_core::package::codec::PreparedPackage::prepare(&capture, None, &cancel)?;
    output.write_all(&[u8::from(photo.first_frame) | u8::from(photo.primary_image) << 1]).map_err(|e| e.to_string())?;
    package.write(output, &cancel)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let confined = decode(std::io::Cursor::new(&png), limits, &cancelled, |job| {
            serve(job.input.try_clone().unwrap(), &mut job.output.try_clone().unwrap(), job.limits).map(|()| true)
        }).unwrap();
        let pixels = |photo: &DecodedPhoto| photo.source.tiles.iter().map(|(at, tile)| (*at, tile.descriptor, tile.decode_on_worker().unwrap())).collect::<Vec<_>>();
        assert_eq!(pixels(&local), pixels(&confined));
        assert_eq!((local.source.extent, local.source.resolution, &local.source.interpretation, &local.metadata, local.first_frame, local.primary_image),
            (confined.source.extent, confined.source.resolution, &confined.source.interpretation, &confined.metadata, confined.first_frame, confined.primary_image));
    }
}
