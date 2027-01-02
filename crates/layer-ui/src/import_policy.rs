//! Source kind and adoption policy travel with decoded data. Picker handles and
//! URI permissions cannot grant overwrite authority to an imported photograph.
use crate::{DocumentLocation, MissingProfilePolicy, PhotoOpenPolicy};
use layer_core::{
    Document, ProjectLimits,
    color::{ColorProfile, source::SourceImage},
};
use serde::{Deserialize, Serialize};
use std::{
    io::{BufReader, Read, Seek, SeekFrom},
    sync::{Arc,atomic::AtomicBool},
};

pub fn photo_decode_limits() -> layer_color::photo::DecodeLimits {
    layer_color::photo::DecodeLimits::from_memory_budget(layer_color::photo::PhotoMemoryBudget::from_limit(
        layer_core::MemoryBudget::process().import_headroom_bytes(),
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImportIntent {
    Open,
    Place,
    Brushes { destination: Option<crate::SetKey> },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileDropRefusal {
    Empty,
    DrawingBatch,
    DrawingOnLayer,
}
impl FileDropRefusal {
    pub fn message(self, localization: &crate::Localizer) -> std::sync::Arc<str> {
        localization.text(match self {
            Self::Empty => crate::MessageId::DOCUMENTS_DROP_EMPTY,
            Self::DrawingBatch => crate::MessageId::DOCUMENTS_DROP_DRAWING_BATCH,
            Self::DrawingOnLayer => crate::MessageId::DOCUMENTS_DROP_DRAWING_ON_LAYER,
        })
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FileDropTarget {
    Canvas,
    Layer { id: u64, fraction: f32 },
    Tabs,
    Gallery,
    BrushLibrary { set: Option<crate::SetKey> },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropFileKind {
    Drawing,
    Image,
    Brush,
    Workspace,
}

impl DropFileKind {
    pub fn from_path(path: &std::path::Path) -> Self {
        if ImportIntent::is_brush_path(path) {
            Self::Brush
        } else if ImportIntent::is_workspace_package_path(path) {
            Self::Workspace
        } else if ImportIntent::is_drawing_path(path) {
            Self::Drawing
        } else {
            Self::Image
        }
    }
}

impl FileDropTarget {
    pub fn intent_for_kinds(self, kinds: &[DropFileKind]) -> Result<ImportIntent, FileDropRefusal> {
        match (self, kinds) {
            (Self::Tabs | Self::Gallery, []) => Err(FileDropRefusal::Empty),
            (Self::Tabs | Self::Gallery, _) => Ok(ImportIntent::Open),
            (Self::BrushLibrary { .. }, []) => Err(FileDropRefusal::Empty),
            (Self::BrushLibrary { set }, kinds) => {
                if kinds.contains(&DropFileKind::Brush) {
                    Ok(ImportIntent::Brushes { destination: set })
                } else {
                    Err(FileDropRefusal::Empty)
                }
            }
            (target, kinds) => {
                let mut brush_count = 0usize;
                let mut workspace_count = 0usize;
                let mut drawings = Vec::new();
                for &kind in kinds {
                    match kind {
                        DropFileKind::Brush => brush_count += 1,
                        DropFileKind::Workspace => workspace_count += 1,
                        DropFileKind::Drawing => drawings.push(true),
                        DropFileKind::Image => drawings.push(false),
                    }
                }
                if drawings.is_empty() {
                    if brush_count > 0 {
                        Ok(ImportIntent::Brushes { destination: None })
                    } else if workspace_count > 0 {
                        Ok(ImportIntent::Open)
                    } else {
                        Err(FileDropRefusal::Empty)
                    }
                } else {
                    ImportIntent::for_drop(drawings, matches!(target, Self::Layer { .. }))
                }
            }
        }
    }
    pub fn intent<S: AsRef<str>>(self, names: Option<&[S]>) -> Result<ImportIntent, FileDropRefusal> {
        match (self, names) {
            (Self::Tabs | Self::Gallery, None) => Ok(ImportIntent::Open),
            (Self::BrushLibrary { set }, None) => Ok(ImportIntent::Brushes { destination: set }),
            (_, None) => Ok(ImportIntent::Place),
            (_, Some(names)) => {
                let kinds: Vec<_> = names.iter().map(|n| DropFileKind::from_path(std::path::Path::new(n.as_ref()))).collect();
                self.intent_for_kinds(&kinds)
            }
        }
    }
    pub fn hint<S: AsRef<str>>(self, names: Option<&[S]>, available: impl Fn(crate::CommandId) -> bool, localization: &crate::Localizer) -> FileDropHint {
        let intent = self.intent(names);
        let accepted = match self {
            Self::Gallery => intent.is_ok(),
            _ => intent.is_ok_and(|intent| available(intent.command())),
        };
        let label = match intent {
            Ok(_) if accepted && self == Self::Gallery => Some(localization.text(crate::MessageId::GALLERY_IMPORT)),
            Ok(intent) if accepted && matches!(self, Self::Canvas | Self::BrushLibrary { .. }) => Some(intent.drop_label(localization)),
            Err(refusal) if matches!(self, Self::Canvas | Self::Gallery) => Some(refusal.message(localization)),
            _ => None,
        };
        FileDropHint { target: self, accepted, label }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct FileDropHint {
    pub target: FileDropTarget,
    pub accepted: bool,
    pub label: Option<Arc<str>>,
}
impl ImportIntent {
    pub fn drop_label(self, localization: &crate::Localizer) -> Arc<str> {
        localization.text(match self {
            Self::Open => crate::MessageId::DOCUMENTS_DROP_DRAWINGS,
            Self::Place => crate::MessageId::DOCUMENTS_DROP_IMAGES,
            Self::Brushes { .. } => crate::MessageId::BRUSH_LIBRARY_DROP_BRUSHES,
        })
    }
    pub fn is_drawing_path(path: &std::path::Path) -> bool {
        path.extension().is_some_and(|extension| {
            extension.eq_ignore_ascii_case("capy")
                || extension.eq_ignore_ascii_case("psd")
                || extension.eq_ignore_ascii_case("psb")
                || extension.eq_ignore_ascii_case("clip")
                || extension.eq_ignore_ascii_case("procreate")
                || extension.eq_ignore_ascii_case("svg")
                || extension.eq_ignore_ascii_case("svgz")
        })
    }
    pub fn is_brush_path(path: &std::path::Path) -> bool {
        path.extension().and_then(|extension| extension.to_str()).is_some_and(|extension| {
            ["capybrushes", "abr", "sut", "sutg", "brush", "brushset"]
                .iter()
                .any(|ext| extension.eq_ignore_ascii_case(ext))
        })
    }
    pub fn is_workspace_package_path(path: &std::path::Path) -> bool {
        path.extension().is_some_and(|extension| {
            extension.eq_ignore_ascii_case("capyworkspace")
                || extension.eq_ignore_ascii_case("capytoolbar")
        })
    }
    pub fn for_drop(drawings: impl IntoIterator<Item = bool>, onto_layer: bool) -> Result<Self, FileDropRefusal> {
        let (files, drawings) = drawings.into_iter().fold((0usize, 0usize), |(files, drawings), drawing| (files + 1, drawings + usize::from(drawing)));
        match (files, drawings) {
            (0, _) => Err(FileDropRefusal::Empty),
            (_, 0) => Ok(Self::Place),
            (1, _) if onto_layer => Err(FileDropRefusal::DrawingOnLayer),
            (1, _) => Ok(Self::Open),
            _ => Err(FileDropRefusal::DrawingBatch),
        }
    }
    pub fn command(self) -> crate::CommandId {
        match self {
            Self::Open => crate::CommandId::OpenDocument,
            Self::Place => crate::CommandId::ImportImage,
            Self::Brushes { .. } => crate::CommandId::ImportBrushes,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImportSource {
    #[default]
    Master,
    Photo,
    Psd,
    Svg,
}
impl ImportSource {
    pub fn input_bytes_limit(self, project: ProjectLimits, photo: layer_color::photo::DecodeLimits) -> u64 {
        match self {
            Self::Master | Self::Psd | Self::Svg => project.metadata_bytes.saturating_add(project.asset_bytes).saturating_add(project.raster_bytes),
            Self::Photo => photo.codec_bytes as u64,
        }
    }
    pub fn admit_input_bytes(self, length: u64, project: ProjectLimits, photo: layer_color::photo::DecodeLimits) -> Result<(), String> {
        if length <= self.input_bytes_limit(project, photo) { return Ok(()); }
        Err(match self {
            Self::Master => "Package stream exceeds admission limit",
            Self::Photo => layer_core::DRAWING_MEMORY_EXCEEDED,
            Self::Psd | Self::Svg => crate::import_report::PSD_ERROR_TOO_LARGE,
        }.into())
    }
    pub fn identify(prefix: &[u8], procreate: bool, intent: ImportIntent) -> Result<Self, String> {
        let source = if procreate || prefix.starts_with(b"8BPS") || prefix.starts_with(b"CSFCHUNK") {
            Self::Psd
        } else if prefix.starts_with(b"PK\x03\x04") {
            Self::Master
        } else if layer_svg::sniff_svg(prefix) {
            Self::Svg
        } else {
            Self::Photo
        };
        match (intent, source) {
            (ImportIntent::Brushes { .. }, _) => Err("Brush files import through Brushes".into()),
            (ImportIntent::Place, Self::Master) => Err("Choose a supported photo to place".into()),
            _ => Ok(source),
        }
    }
    pub fn adoption_location(self, selected: Option<DocumentLocation>) -> Option<DocumentLocation> {
        match self {
            Self::Master => selected,
            Self::Photo | Self::Psd | Self::Svg => None,
        }
    }
}
pub fn photo_name(name: &str, localization: &crate::Localizer) -> Arc<str> {
    if name.is_empty() { localization.text(crate::MessageId::DOCUMENTS_PHOTO_NAME) } else { name.into() }
}

impl PhotoOpenPolicy {
    pub fn needs_interpretation(self, source: &SourceImage) -> bool {
        source.interpretation.profile_assumed && self.missing_profile == MissingProfilePolicy::Ask
    }
    pub fn photo_project(
        self,
        source: SourceImage,
        metadata: layer_core::PhotoMetadata,
        paint: Arc<str>,
    ) -> Result<Document, String> {
        let depth = self.editing_depth(source.interpretation.depth);
        layer_color::photo_project(source, metadata, paint, depth)
    }
    pub fn photo_layers_project(
        self,
        layered: layer_color::photo::DecodedLayeredPhoto,
        file_name: &str,
        localization: &crate::Localizer,
    ) -> Result<Document, String> {
        let stem = ImportedDocument::drawing_stem(file_name, localization);
        let source_name = if file_name.is_empty() { stem.as_ref() } else { file_name };
        let depth = layered
            .frames
            .iter()
            .map(|frame| self.editing_depth(frame.source.interpretation.depth))
            .max_by_key(|depth| match depth {
                layer_core::color::SampleDepth::U8 => 0u8,
                layer_core::color::SampleDepth::U16 => 1,
                layer_core::color::SampleDepth::F16 => 2,
                layer_core::color::SampleDepth::F32 => 3,
            })
            .unwrap_or(layer_core::color::SampleDepth::U8);
        let mut document = layer_color::photo_layers_project(
            layered,
            Arc::clone(&stem),
            source_name,
            depth,
            |number| {
                let mut args = crate::FluentArgs::new();
                args.set("number", number);
                localization.format(crate::MessageId::DOCUMENTS_PHOTO_FRAME_NAME, &args).into()
            },
        )?;
        document.reserve_import()?;
        Ok(document)
    }
}
#[derive(Clone)]
struct NativeOrigin {
    source: layer_core::package::ImmutableBacking,
    preview: Option<layer_core::package::preview::Preview>,
    outputs: Vec<layer_core::package::codec::OutputInfo>,
}
#[derive(Clone)]
pub struct ImportedDocument {
    pub project: Document,
    pub source: ImportSource,
    pub saved_composite: Option<layer_psd::SavedComposite>,
    pub psd_source_name: Option<String>,
    native: Option<NativeOrigin>,
}
#[expect(clippy::large_enum_variant, reason = "Import completion moves its owned document without boxing the result")]
pub enum ImportOutcome {
    Editable(ImportedDocument),
    Package(layer_core::package::codec::OpenOutcome),
}
impl ImportedDocument {
    pub fn destination_fingerprint(&self,cancelled:&AtomicBool)->Result<Option<crate::session_recovery::DestinationFingerprint>,String> {
        let Some(native)=&self.native else {return Ok(None);};
        crate::session_recovery::DestinationFingerprint::read(layer_core::package::transport::BackingReader::new(&native.source,cancelled)).map(Some)
    }
    pub fn new(project: Document, source: ImportSource) -> Self {
        Self {
            project,
            source,
            saved_composite: None,
            psd_source_name: None,
            native: None,
        }
    }
    pub fn drawing_stem(name: &str, localization: &crate::Localizer) -> Arc<str> {
        let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
        photo_name(&layer_core::bounded_name(stem), localization)
    }
    pub fn preserve_unsupported(&self, reason: impl Into<String>) -> Option<layer_core::package::codec::OpenOutcome> {
        let native = self.native.as_ref()?;
        Some(layer_core::package::codec::OpenOutcome::Preserved {
            source: native.source.clone(), preview: native.preview.clone(), outputs: native.outputs.clone(), reason: reason.into(),
        })
    }
    pub fn interpretation_required(&self, policy: PhotoOpenPolicy) -> Option<&SourceImage> {
        if self.source != ImportSource::Photo { return None; }
        let scene = self.project.scene();
        scene.order().iter().find_map(|handle| {
            let base = scene.paint_source(*handle)?.base.as_ref()?;
            (base.is_original() && policy.needs_interpretation(base.image.as_ref()))
                .then_some(base.image.as_ref())
        })
    }
    pub fn interpret(&mut self, profile: ColorProfile) -> Result<(), String> {
        if self.source != ImportSource::Photo { return Err("A native master keeps its saved color interpretation".into()); }
        let mut candidate = layer_color::reinterpret_photo_document(&self.project, profile)?;
        candidate.reserve_import()?;
        self.project = candidate;
        Ok(())
    }
}
#[cfg(not(target_arch = "wasm32"))]
fn package_spool_in<E: std::fmt::Display>(
    input: &mut impl Read,
    directory: &std::path::Path,
    limit: u64,
    chunk_bytes: u64,
    budget: layer_core::package::storage_budget::StorageBudget,
    sample_facts: impl FnOnce(
        &std::path::Path,
    ) -> Result<layer_core::package::storage_budget::StorageFacts, E>,
    cancelled: &AtomicBool,
) -> Result<layer_core::package::spool::SpooledFile, String> {
    layer_core::package::spool::BoundedSpool::new(
        layer_core::package::spool::SpoolDestination::Temporary {
            directory,
            prefix: "package",
        },
        limit,
        chunk_bytes,
        budget,
        sample_facts,
    )
    .map_err(|err| err.to_string())?
    .copy(input, cancelled)
    .map_err(|err| err.to_string())
}
#[cfg(not(target_arch = "wasm32"))]
fn package_backing(
    input: &mut impl Read,
    limit: u64,
    cancelled: &AtomicBool,
) -> Result<layer_core::package::ImmutableBacking, String> {
    package_spool_in(
        input,
        layer_core::temp_files::directory()?,
        limit,
        layer_core::package::spool::SPOOL_CHUNK_BYTES,
        layer_core::package::storage_budget::StorageBudget::process(),
        layer_core::package::storage_budget::storage_facts_for_path,
        cancelled,
    )?
    .into_backing()
}
#[cfg(target_arch = "wasm32")]
fn package_backing(input: &mut impl Read, limit: u64, cancelled: &AtomicBool) -> Result<layer_core::package::ImmutableBacking, String> {
    let mut chunks = Vec::new();
    let mut length = 0u64;
    loop {
        let mut chunk = vec![0; layer_core::package::MAX_RANGE_BYTES];
        let mut used = 0;
        while used < chunk.len() {
            if cancelled.load(std::sync::atomic::Ordering::Relaxed) { return Err("Package operation cancelled".into()); }
            let count = input.read(&mut chunk[used..]).map_err(|e| e.to_string())?;
            if count == 0 { break; }
            used += count;
            length = length.checked_add(count as u64).filter(|n| *n <= limit).ok_or("Package stream exceeds admission limit")?;
        }
        if used == 0 { break; }
        chunk.truncate(used);
        let complete = used == layer_core::package::MAX_RANGE_BYTES;
        chunks.push(std::sync::Arc::from(chunk));
        if !complete { break; }
    }
    let bytes = layer_core::package::transport::ChunkedBytes::new(chunks)?;
    layer_core::package::ImmutableBacking::new(std::sync::Arc::new(bytes)).map_err(str::to_owned)
}
/// Blocking decode, run by each host's file/worker executor. Cancellation and
/// memory limits are transport observations, never alternate import semantics.
pub fn read_import(
    input: impl Read + Seek,
    intent: ImportIntent,
    policy: PhotoOpenPolicy,
    name: Arc<str>,
    project_limits: ProjectLimits,
    photo_limits: layer_color::photo::DecodeLimits,
    cancelled: &AtomicBool,
) -> Result<ImportOutcome, String> {
    read_import_with_decoder_and_fonts(input,intent,policy,name,None,project_limits,photo_limits,cancelled,None,read_photo_reserved)
}
#[expect(clippy::too_many_arguments,reason="Fonts are threaded alongside transport while import policy stays shared")]
pub fn read_import_with_fonts(
    input: impl Read + Seek,
    intent: ImportIntent,
    policy: PhotoOpenPolicy,
    name: Arc<str>,
    project_limits: ProjectLimits,
    photo_limits: layer_color::photo::DecodeLimits,
    cancelled: &AtomicBool,
    fonts: Option<&dyn layer_text::FontSource>,
) -> Result<ImportOutcome, String> {
    read_import_with_decoder_and_fonts(input,intent,policy,name,None,project_limits,photo_limits,cancelled,fonts,read_photo_reserved)
}
#[expect(clippy::too_many_arguments,reason="The decoder supplies transport while import policy stays shared")]
pub fn read_import_with_decoder<R:Read+Seek>(
    input:R,intent:ImportIntent,policy:PhotoOpenPolicy,name:Arc<str>,project_limits:ProjectLimits,
    photo_limits:layer_color::photo::DecodeLimits,cancelled:&AtomicBool,
    decode:impl FnOnce(BufReader<SniffedReader<R>>,layer_color::photo::DecodeLimits,&AtomicBool)->Result<layer_color::photo::DecodedPhoto,String>,
)->Result<ImportOutcome,String> {
    read_import_with_decoder_and_fonts(input,intent,policy,name,None,project_limits,photo_limits,cancelled,None,decode)
}
#[expect(clippy::too_many_arguments,reason="The decoder, localization and fonts supply transport while import policy stays shared")]
pub fn read_import_with_decoder_and_fonts<R:Read+Seek>(
    input:R,intent:ImportIntent,policy:PhotoOpenPolicy,name:Arc<str>,localization:Option<&crate::Localizer>,project_limits:ProjectLimits,
    photo_limits:layer_color::photo::DecodeLimits,cancelled:&AtomicBool,
    fonts:Option<&dyn layer_text::FontSource>,
    decode:impl FnOnce(BufReader<SniffedReader<R>>,layer_color::photo::DecodeLimits,&AtomicBool)->Result<layer_color::photo::DecodedPhoto,String>,
)->Result<ImportOutcome,String> {
    read_import_input(
        ImportInput {reader:input,backing:None},
        intent,
        policy,
        name,
        localization,
        project_limits,
        photo_limits,
        cancelled,
        fonts,
        move |r, l, c| decode(r, l, c).map(PhotoDecoded::Single),
        package_backing,
        |r, n, l, c| layer_psd::import_psd_reader(r, n, l, c),
    )
}
#[expect(clippy::too_many_arguments,reason="The decoder supplies transport while import policy stays shared")]
pub fn read_import_with_layered_decoder<R:Read+Seek>(
    input:R,intent:ImportIntent,policy:PhotoOpenPolicy,name:Arc<str>,localization:&crate::Localizer,project_limits:ProjectLimits,
    photo_limits:layer_color::photo::DecodeLimits,cancelled:&AtomicBool,
    decode:impl FnOnce(BufReader<SniffedReader<R>>,layer_color::photo::DecodeLimits,&AtomicBool)->Result<layer_color::photo::DecodedLayeredPhoto,String>,
)->Result<ImportOutcome,String> {
    read_import_with_layered_decoder_and_fonts(input,intent,policy,name,localization,project_limits,photo_limits,cancelled,None,decode)
}
#[expect(clippy::too_many_arguments,reason="The decoder and fonts supply transport while import policy stays shared")]
pub fn read_import_with_layered_decoder_and_fonts<R:Read+Seek>(
    input:R,intent:ImportIntent,policy:PhotoOpenPolicy,name:Arc<str>,localization:&crate::Localizer,project_limits:ProjectLimits,
    photo_limits:layer_color::photo::DecodeLimits,cancelled:&AtomicBool,
    fonts:Option<&dyn layer_text::FontSource>,
    decode:impl FnOnce(BufReader<SniffedReader<R>>,layer_color::photo::DecodeLimits,&AtomicBool)->Result<layer_color::photo::DecodedLayeredPhoto,String>,
)->Result<ImportOutcome,String> {
    read_import_input(
        ImportInput {reader:input,backing:None},
        intent,
        policy,
        name,
        Some(localization),
        project_limits,
        photo_limits,
        cancelled,
        fonts,
        move |r, l, c| decode(r, l, c).map(PhotoDecoded::Layered),
        package_backing,
        |r, n, l, c| layer_psd::import_psd_reader(r, n, l, c),
    )
}
pub fn read_import_backing(
    backing: layer_core::package::ImmutableBacking,
    intent: ImportIntent,
    policy: PhotoOpenPolicy,
    name: Arc<str>,
    project_limits: ProjectLimits,
    photo_limits: layer_color::photo::DecodeLimits,
    cancelled: &AtomicBool,
) -> Result<ImportOutcome, String> {
    let reader=layer_core::package::transport::BackingReader::new(&backing,cancelled);
    let psd_backing = backing.clone();
    read_import_input(
        ImportInput {reader,backing:Some(backing.clone())},
        intent,
        policy,
        name,
        None,
        project_limits,
        photo_limits,
        cancelled,
        None,
        |r, l, c| read_photo_reserved(r, l, c).map(PhotoDecoded::Single),
        package_backing,
        move |_reader, psd_name, psd_limits, cancel| {
            let source = layer_psd::Source::new(BackingPsdSource { backing: psd_backing });
            layer_psd::import_psd_source(source, psd_name, psd_limits, cancel)
        },
    )
}
fn read_photo_reserved<R:Read+Seek>(input:BufReader<R>,limits:layer_color::photo::DecodeLimits,cancelled:&AtomicBool)->Result<layer_color::photo::DecodedPhoto,String> {
    layer_color::photo::read_photo_reserved(input,limits,cancelled,&layer_core::MemoryBudget::process())
}
struct BackingPsdSource {
    backing: layer_core::package::ImmutableBacking,
}
impl layer_psd::ReadAt for BackingPsdSource {
    fn len(&self) -> u64 {
        self.backing.byte_len()
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), layer_psd::PsdError> {
        let total = self.backing.byte_len();
        if offset.checked_add(buf.len() as u64).is_none_or(|end| end > total) {
            return Err(layer_psd::PsdError::UnexpectedEof {
                offset: usize::try_from(offset).unwrap_or(usize::MAX),
                needed: buf.len(),
            });
        }
        let cancelled = AtomicBool::new(false);
        let mut reader = layer_core::package::transport::BackingReader::new(&self.backing, &cancelled);
        reader
            .seek(std::io::SeekFrom::Start(offset))
            .map_err(|e| layer_psd::PsdError::Read(e.to_string()))?;
        reader.read_exact(buf).map_err(|e| {
            if e.kind() == std::io::ErrorKind::UnexpectedEof {
                layer_psd::PsdError::UnexpectedEof {
                    offset: usize::try_from(offset).unwrap_or(usize::MAX),
                    needed: buf.len(),
                }
            } else {
                layer_psd::PsdError::Read(e.to_string())
            }
        })
    }
}
enum PhotoDecoded {
    Single(layer_color::photo::DecodedPhoto),
    Layered(layer_color::photo::DecodedLayeredPhoto),
}
fn build_single_photo(mut photo: layer_color::photo::DecodedPhoto, policy: PhotoOpenPolicy, name: &str) -> Result<Document, String> {
    let reservation = photo.reservation.take();
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let paint = photo.display_name(stem).into();
    let mut document = policy.photo_project(photo.source, photo.metadata, paint)?;
    if reservation.is_some() {
        document = document.with_memory(layer_core::DocumentMemory::new(layer_core::MemoryBudget::process(), reservation));
    }
    document.reserve_import()?;
    Ok(document)
}
struct ImportInput<R> {reader:R,backing:Option<layer_core::package::ImmutableBacking>}
pub struct SniffedReader<R> {head:Vec<u8>,at:usize,inner:R}
impl<R:Read> SniffedReader<R> {
    fn new(mut inner:R)->std::io::Result<Self> {
        let mut head=vec![0;b"CSFCHUNK".len()];
        let mut filled=0;
        while filled<head.len() {
            match inner.read(&mut head[filled..]) {
                Ok(0)=>break,
                Ok(n)=>filled+=n,
                Err(e) if e.kind()==std::io::ErrorKind::Interrupted=>{}
                Err(e)=>return Err(e),
            }
        }
        head.truncate(filled);
        if layer_svg::maybe_svg_prefix(&head) {
            let target = 4096;
            head.resize(target, 0);
            while filled < target {
                match inner.read(&mut head[filled..]) {
                    Ok(0) => break,
                    Ok(n) => filled += n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(e),
                }
            }
            head.truncate(filled);
        }
        Ok(Self {head,at:0,inner})
    }
}
impl<R:Read> Read for SniffedReader<R> {
    fn read(&mut self,buf:&mut [u8])->std::io::Result<usize> {
        if self.at==self.head.len() {return self.inner.read(buf);}
        let n=(self.head.len()-self.at).min(buf.len());
        buf[..n].copy_from_slice(&self.head[self.at..self.at+n]);
        self.at+=n;
        Ok(n)
    }
}
impl<R:Seek> Seek for SniffedReader<R> {
    fn seek(&mut self,pos:SeekFrom)->std::io::Result<u64> {
        let pos=match pos {
            SeekFrom::Current(delta)=>{
                let at=self.inner.stream_position()?-(self.head.len()-self.at) as u64;
                SeekFrom::Start(at.checked_add_signed(delta).ok_or(std::io::ErrorKind::InvalidInput)?)
            }
            pos=>pos,
        };
        let reached=self.inner.seek(pos)?;
        self.at=self.head.len();
        Ok(reached)
    }
}
#[expect(clippy::too_many_arguments,reason="The decoder supplies transport while import policy stays shared")]
fn read_import_input<R:Read+Seek>(
    input:ImportInput<R>,
    intent: ImportIntent,
    policy: PhotoOpenPolicy,
    name: Arc<str>,
    localization: Option<&crate::Localizer>,
    project_limits: ProjectLimits,
    photo_limits: layer_color::photo::DecodeLimits,
    cancelled:&AtomicBool,
    fonts: Option<&dyn layer_text::FontSource>,
    decode:impl FnOnce(BufReader<SniffedReader<R>>,layer_color::photo::DecodeLimits,&AtomicBool)->Result<PhotoDecoded,String>,
    spool_master:impl FnOnce(&mut BufReader<SniffedReader<R>>,u64,&AtomicBool)->Result<layer_core::package::ImmutableBacking,String>,
    open_psd:impl FnOnce(&mut BufReader<SniffedReader<R>>,&str,&layer_psd::PsdImportLimits,&AtomicBool)->Result<layer_psd::PsdImportOutcome,layer_psd::PsdImportError>,
) -> Result<ImportOutcome, String> {
    if cancelled.load(std::sync::atomic::Ordering::Acquire) {
        return Err("Image import cancelled".into());
    }
    let mut reader = BufReader::new(SniffedReader::new(input.reader).map_err(|e| e.to_string())?);
    let zip = reader.get_ref().head.starts_with(b"PK\x03\x04");
    if zip && input.backing.is_none() && reader.stream_position().is_err() {
        let backing = spool_master(&mut reader, ImportSource::Master.input_bytes_limit(project_limits, photo_limits), cancelled)?;
        return read_import_backing(backing, intent, policy, name, project_limits, photo_limits, cancelled);
    }
    let procreate = zip && layer_psd::is_procreate(&mut reader);
    let layered_tiff = intent == ImportIntent::Open
        && layer_psd::sniff_tiff(&reader.get_ref().head)
        && layer_psd::is_layered_tiff(&mut reader, cancelled);
    if cancelled.load(std::sync::atomic::Ordering::Acquire) {
        return Err("Image import cancelled".into());
    }
    let mut source = ImportSource::identify(&reader.get_ref().head, procreate || layered_tiff, intent)?;
    if let Some(backing)=&input.backing {source.admit_input_bytes(backing.byte_len(),project_limits,photo_limits)?;}
    let mut psd_outcome = None;
    if source == ImportSource::Psd && intent != ImportIntent::Place {
        let mut psd_limits = layer_psd::PsdImportLimits {
            project: project_limits,
            memory_budget: Some(layer_core::MemoryBudget::process()),
            ..layer_psd::PsdImportLimits::default()
        };
        let limit = source.input_bytes_limit(project_limits, photo_limits);
        psd_limits.max_file_bytes = psd_limits.max_file_bytes.min(limit);
        match open_psd(&mut reader, name.as_ref(), &psd_limits, cancelled) {
            Ok(outcome) => psd_outcome = Some(outcome),
            Err(layer_psd::PsdImportError::NotPsd) if layered_tiff => {
                reader.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
                source = ImportSource::Photo;
                if let Some(backing) = &input.backing {
                    source.admit_input_bytes(backing.byte_len(), project_limits, photo_limits)?;
                }
            }
            Err(err) => return Err(crate::import_report::encode_psd_import_error(&err, false)),
        }
    }
    let mut native = None;
    let mut saved_composite = None;
    let mut psd_source_name = None;
    let project = match source {
        ImportSource::Master => {
            let limit = source.input_bytes_limit(project_limits, photo_limits);
            let backing = match input.backing {Some(backing)=>backing,None=>spool_master(&mut reader,limit,cancelled)?};
            let outcome = layer_core::package::codec::open(backing, project_limits, cancelled)?;
            match &outcome {
                layer_core::package::codec::OpenOutcome::Preserved {reason,..}
                | layer_core::package::codec::OpenOutcome::RecoveredView {reason,..}
                | layer_core::package::codec::OpenOutcome::Failure {reason,..} => eprintln!("Drawing open: {reason}"),
                _ => {},
            }
            match outcome {
                layer_core::package::codec::OpenOutcome::Candidate { artwork, source, preview, memory } => {
                    match Document::from_artwork(artwork).map(|document|document.with_memory(memory)).map_err(|e| e.to_string()).and_then(|document| { document.validate_integrity()?; Ok(document) }) {
                        Ok(document) => {
                            let outputs = document.artwork.outputs.iter().map(|(_, id, output)| layer_core::package::codec::OutputInfo { id, name: output.name.clone() }).collect();
                            native = Some(NativeOrigin { source, preview, outputs });
                            document
                        },
                        Err(reason) => {
                            if cancelled.load(std::sync::atomic::Ordering::Acquire) { return Err("Image import cancelled".into()); }
                            return Ok(ImportOutcome::Package(match preview {
                                Some(preview) => layer_core::package::codec::OpenOutcome::RecoveredView { source, preview, reason, cause: Some(layer_core::package::codec::PackageCause::Damaged) },
                                None => layer_core::package::codec::OpenOutcome::Failure { source, reason, cause: Some(layer_core::package::codec::PackageCause::Damaged) },
                            }));
                        },
                    }
                }
                outcome => return Ok(ImportOutcome::Package(outcome)),
            }
        },
        ImportSource::Photo => {
            let decoded = decode(reader, photo_limits, cancelled)?;
            match decoded {
                PhotoDecoded::Layered(layered) if layered.frames.len() > 1 => {
                    let loc = localization.ok_or("Photo frame localization unavailable")?;
                    policy.photo_layers_project(layered, name.as_ref(), loc)?
                }
                PhotoDecoded::Layered(mut layered) => {
                    let frame = layered.frames.pop().ok_or("Photo has no frames")?;
                    let first_frame = layered.omissions.contains(&layer_color::photo::PhotoOmission::FirstFrameOnly);
                    let primary_image = layered.omissions.contains(&layer_color::photo::PhotoOmission::PrimaryImageOnly);
                    build_single_photo(layer_color::photo::DecodedPhoto {
                        source: frame.source, reservation: layered.reservation, metadata: layered.metadata, first_frame, primary_image,
                    }, policy, name.as_ref())?
                }
                PhotoDecoded::Single(photo) => build_single_photo(photo, policy, name.as_ref())?,
            }
        }
        ImportSource::Psd => {
            if intent == ImportIntent::Place {
                let mut psd_limits = layer_psd::PsdImportLimits {
                    project: project_limits,
                    memory_budget: Some(layer_core::MemoryBudget::process()),
                    ..layer_psd::PsdImportLimits::default()
                };
                let limit = source.input_bytes_limit(project_limits, photo_limits);
                psd_limits.max_file_bytes = psd_limits.max_file_bytes.min(limit);
                let composite = layer_psd::import_psd_flattened_image_from_reader(&mut reader, &psd_limits, cancelled)
                    .map_err(|err| crate::import_report::encode_psd_import_error(&err, true))?;
                let stem = name.rsplit_once('.').map_or(name.as_ref(), |(stem, _)| stem);
                let mut document = policy.photo_project((*composite.image).clone(), Default::default(), stem.into())?;
                document.reserve_import()?;
                document
            } else {
                let outcome = psd_outcome.ok_or_else(|| crate::import_report::PSD_ERROR_DAMAGED.to_owned())?;
                saved_composite = outcome.saved_composite;
                psd_source_name = Some(name.to_string());
                outcome.document
            }
        }
        ImportSource::Svg => {
            let mut svg_limits = layer_svg::SvgImportLimits::from_app_limits(project_limits, photo_limits);
            if let Some(loc) = localization {
                svg_limits.language = Some(loc.language().tag().to_owned());
            }
            let outcome = layer_svg::import_svg_reader_with_fonts(&mut reader, name.as_ref(), &svg_limits, cancelled, fonts)
                .map_err(|err| crate::import_report::encode_svg_import_error(&err))?;
            psd_source_name = Some(name.to_string());
            outcome.document
        }
    };
    if cancelled.load(std::sync::atomic::Ordering::Acquire) {
        return Err("Image import cancelled".into());
    }
    let imported = ImportedDocument {
        project,
        source,
        saved_composite,
        psd_source_name,
        native,
    };
    if let Err(reason) = imported.project.admit(project_limits).and_then(|_| layer_color::validate_document_color(&imported.project)) {
        if cancelled.load(std::sync::atomic::Ordering::Acquire) { return Err("Image import cancelled".into()); }
        return match imported.preserve_unsupported(reason.clone()) {
            Some(outcome) => Ok(ImportOutcome::Package(outcome)),
            None => Err(reason),
        };
    }
    Ok(ImportOutcome::Editable(imported))
}

#[cfg(not(target_arch="wasm32"))]
pub type AssetWriteFuture=std::pin::Pin<Box<dyn std::future::Future<Output=Result<(),String>>+Send>>;
#[cfg(target_arch="wasm32")]
pub type AssetWriteFuture=std::pin::Pin<Box<dyn std::future::Future<Output=Result<(),String>>>>;
type AssetWrite=futures_util::future::Shared<AssetWriteFuture>;
#[cfg(not(target_arch="wasm32"))]
pub type AssetWriteFn=Arc<dyn Fn(layer_core::raster_storage::RetainedTiles,Option<layer_core::MemoryReservation>)->Result<AssetWriteFuture,String>+Send+Sync>;
#[cfg(target_arch="wasm32")]
pub type AssetWriteFn=Arc<dyn Fn(layer_core::raster_storage::RetainedTiles,Option<layer_core::MemoryReservation>)->Result<AssetWriteFuture,String>>;
pub use crate::asset_store::AssetWriter;
#[derive(Clone)]
pub struct PreparedImages {
    sources: Vec<(String, SourceImage)>,
    reservation: Option<layer_core::MemoryReservation>,
    budget: layer_core::MemoryBudget,
    writer:Option<AssetWriter>,
}
impl From<Vec<(String, SourceImage)>> for PreparedImages {
    fn from(sources: Vec<(String, SourceImage)>) -> Self {
        Self { sources, reservation: None, budget: layer_core::MemoryBudget::process(),writer:None }
    }
}
impl Default for PreparedImages {
    fn default() -> Self { Vec::new().into() }
}
impl std::ops::Deref for PreparedImages {
    type Target = [(String, SourceImage)];
    fn deref(&self) -> &Self::Target { &self.sources }
}
impl PreparedImages {
    pub(crate) fn from_parts(sources: Vec<(String, SourceImage)>, reservation: Option<layer_core::MemoryReservation>, budget: layer_core::MemoryBudget,writer:Option<AssetWriter>) -> Self {
        Self { sources, reservation, budget,writer }
    }
    pub fn with_sources(mut self, sources: Vec<(String, SourceImage)>, working: layer_core::color::RgbSpace) -> Result<Self, String> {
        for (_, source) in &sources {
            source.validate()?;
            layer_color::WorkingDecoder::new(&source.interpretation, working, Default::default())?;
        }
        let bytes = layer_core::color::source::resident_source_bytes(sources.iter().map(|(_, source)| source)) as u64;
        if self.reservation.as_ref().is_some_and(|reservation| !reservation.resize(bytes)) {
            return Err(layer_core::MEMORY_BUDGET_EXCEEDED.into());
        }
        self.sources = sources;
        Ok(self)
    }
    pub(crate) fn into_parts(self) -> PreparedImportParts {
        (self.sources, self.reservation, self.budget,self.writer)
    }
}
pub(crate) type PreparedImportParts = (Vec<(String, SourceImage)>, Option<layer_core::MemoryReservation>, layer_core::MemoryBudget, Option<AssetWriter>);

#[derive(Clone)]
pub struct ImageImportBatch {
    limits: layer_color::photo::DecodeLimits,
    policy: PhotoOpenPolicy,
    working: layer_core::color::RgbSpace,
    sources: Vec<(String, SourceImage)>,
    pending: Option<(String, SourceImage)>,
    finished: bool,
    budget: layer_core::MemoryBudget,
    reservation: Option<layer_core::MemoryReservation>,
    writer:Option<AssetWriter>,
    write:Option<AssetWrite>,
    written_sources:usize,
    fonts:Option<Arc<dyn layer_text::FontSource + Send + Sync>>,
    language: Option<String>,
}
impl ImageImportBatch {
    pub fn new(
        policy: PhotoOpenPolicy,
        working: layer_core::color::RgbSpace,
        limits: layer_color::photo::DecodeLimits,
    ) -> Self {
        Self::with_budget(policy, working, limits, layer_core::MemoryBudget::process())
    }
    pub fn with_budget(policy: PhotoOpenPolicy, working: layer_core::color::RgbSpace,
        limits: layer_color::photo::DecodeLimits, budget: layer_core::MemoryBudget) -> Self {
        let reservation = budget.admit_import(0);
        Self {
            limits,
            policy,
            working,
            sources: Vec::new(),
            pending: None,
            finished: false,
            budget,
            reservation,
            writer:None,write:None,written_sources:0,fonts:None,language:None,
        }
    }
    pub fn with_fonts(mut self, fonts: Arc<dyn layer_text::FontSource + Send + Sync>) -> Self { self.fonts = Some(fonts); self }
    pub fn with_language(mut self, language: impl Into<String>) -> Self {
        let tag = language.into();
        self.language = (!tag.trim().is_empty()).then_some(tag);
        self
    }
    pub fn with_writer(mut self,writer:AssetWriter)->Self {self.writer=Some(writer);self}
    pub fn writer(&self)->Option<&AssetWriter> {self.writer.as_ref()}
    pub async fn prepare_decode(&mut self)->Result<(),String> {
        if self.write.is_some() && self.budget.import_headroom_bytes()<self.limits.codec_bytes as u64 {self.write_prepared().await?;}
        Ok(())
    }
    pub async fn write_prepared(&mut self)->Result<(),String> {
        if self.finished {return self.check(false);}
        if let Some(write)=self.write.clone() {write.await?;self.write=None;}
        let Some(writer)=&self.writer else {return Ok(());};
        let Some(ready)=writer.resolve()? else {self.written_sources=self.sources.len();return Ok(());};
        let tiles=layer_core::raster_storage::RetainedTiles::from_sources(self.sources[self.written_sources..].iter().map(|(_,source)|source));
        self.written_sources=self.sources.len();
        let bytes=layer_core::color::source::resident_source_bytes(self.sources.iter().chain(self.pending.iter()).map(|(_,source)|source)) as u64;
        if self.reservation.as_ref().is_some_and(|reservation|!reservation.resize(bytes)) {return Err(layer_core::MEMORY_BUDGET_EXCEEDED.into());}
        if tiles.try_blobs()?.is_none_or(|blobs|!blobs.is_empty()) {
            use futures_util::FutureExt;
            self.write=Some((ready.write)(tiles,self.reservation.clone())?.shared());
        }
        Ok(())
    }
    pub async fn finish_storage(&mut self)->Result<(),String> {
        self.write_prepared().await?;
        if let Some(write)=self.write.clone() {write.await?;self.write=None;}
        let bytes=layer_core::color::source::resident_source_bytes(self.sources.iter().map(|(_,source)|source)) as u64;
        if self.reservation.as_ref().is_some_and(|reservation|!reservation.resize(bytes)) {return Err(layer_core::MEMORY_BUDGET_EXCEEDED.into());}
        Ok(())
    }
    pub fn limits(&self) -> layer_color::photo::DecodeLimits {
        self.limits
    }
    pub fn invalidate(&mut self) {
        self.finished = true;
        self.pending = None;
        self.sources.clear();
        self.reservation = None;
        self.write=None;
        self.written_sources=0;
    }
    pub fn pending_source(&self) -> Option<&SourceImage> {
        self.pending.as_ref().map(|(_, source)| source)
    }
    fn check(&self, cancelled: bool) -> Result<(), String> {
        if cancelled {
            Err("Image import cancelled".into())
        } else if self.finished {
            Err("Image import is no longer prepared".into())
        } else if self.pending.is_some() {
            Err("Choose the previous image's interpretation first".into())
        } else {
            Ok(())
        }
    }
    fn push(&mut self, name: String, source: SourceImage) -> Result<(), String> {
        source.validate()?;
        layer_color::WorkingDecoder::new(&source.interpretation, self.working, Default::default())?;
        self.reserve_source(&source)?;
        self.sources.push((name, source));
        Ok(())
    }
    fn reserve_source(&self, source: &SourceImage) -> Result<(), String> {
        let bytes = layer_core::color::source::resident_source_bytes(self.sources.iter().map(|(_, source)| source)
            .chain(self.pending.iter().map(|(_, source)| source)).chain(std::iter::once(source))) as u64;
        if self.reservation.as_ref().is_some_and(|reservation| reservation.resize(bytes)) { Ok(()) }
        else { Err(layer_core::MEMORY_BUDGET_EXCEEDED.into()) }
    }
    pub fn append(
        &mut self,
        name: String,
        source: SourceImage,
        cancelled: bool,
    ) -> Result<(), String> {
        let result = self.check(cancelled).and_then(|_| {
            if self.policy.needs_interpretation(&source) {
                self.reserve_source(&source)?;
                self.pending = Some((name, source));
                Ok(())
            } else {
                self.push(name, source)
            }
        });
        if result.is_err() {
            self.invalidate();
        }
        result
    }
    pub fn read(&mut self,input:impl Read+Seek,name:&str,cancelled:&AtomicBool)->Result<(),String> {
        let budget=self.budget.clone();
        self.read_with_decoder(input,name,cancelled,move |input,limits,cancelled| layer_color::photo::read_photo_reserved(input,limits,cancelled,&budget))
    }
    pub fn read_with_decoder<R:Read+Seek>(
        &mut self,input:R,name:&str,cancelled:&AtomicBool,
        decode:impl FnOnce(BufReader<SniffedReader<R>>,layer_color::photo::DecodeLimits,&AtomicBool)->Result<layer_color::photo::DecodedPhoto,String>,
    )->Result<(),String> {
        let result=self.read_candidate_with_decoder(input,name,cancelled,decode);
        if result.is_err() {self.invalidate();}result
    }
    pub fn read_candidate(
        &mut self,
        input: impl Read + Seek,
        name: &str,
        cancelled: &AtomicBool,
    ) -> Result<(), String> {
        let budget=self.budget.clone();
        self.read_candidate_with_decoder(input,name,cancelled,move |input,limits,cancelled| layer_color::photo::read_photo_reserved(input,limits,cancelled,&budget))
    }
    pub fn read_candidate_with_decoder<R:Read+Seek>(
        &mut self,input:R,name:&str,cancelled:&AtomicBool,
        decode:impl FnOnce(BufReader<SniffedReader<R>>,layer_color::photo::DecodeLimits,&AtomicBool)->Result<layer_color::photo::DecodedPhoto,String>,
    )->Result<(),String> {
        if cancelled.load(std::sync::atomic::Ordering::Acquire) { self.invalidate(); return Err("Image import cancelled".into()); }
        self.check(false)?;
        #[cfg(not(target_arch="wasm32"))]
        let limits={
            let available=layer_color::photo::PhotoMemoryBudget::from_limit(self.budget.import_headroom_bytes()).import_bytes;
            layer_color::photo::DecodeLimits {source_bytes:self.limits.source_bytes.min(available),
                codec_bytes:self.limits.codec_bytes.min(available),dimension:self.limits.dimension}
        };
        #[cfg(target_arch="wasm32")]
        let limits=self.limits;
        let mut reader = BufReader::new(SniffedReader::new(input).map_err(|e| e.to_string())?);
        let prefix = reader.get_ref().head.clone();
        let layered_zip = prefix.starts_with(b"PK\x03\x04") && (reader.stream_position().is_err() || layer_psd::is_procreate(&mut reader));
        if layered_zip || prefix.starts_with(b"8BPS") || prefix.starts_with(b"CSFCHUNK") {
            let psd_limits = layer_psd::PsdImportLimits {
                memory_budget: Some(self.budget.clone()),
                ..layer_psd::PsdImportLimits::default()
            };
            let composite = layer_psd::import_psd_flattened_image_from_reader(&mut reader, &psd_limits, cancelled)
                .map_err(|err| crate::import_report::encode_psd_import_error(&err, true))?;
            return self.append(
                name.to_string(),
                (*composite.image).clone(),
                cancelled.load(std::sync::atomic::Ordering::Acquire),
            );
        }
        if layer_svg::sniff_svg(&prefix) {
            let mut svg_limits = layer_svg::SvgImportLimits::from_app_limits(ProjectLimits::for_import(), limits);
            svg_limits.language = self.language.clone();
            let bytes = layer_svg::read_bounded(&mut reader, &svg_limits, cancelled)
                .map_err(|err| crate::import_report::encode_svg_import_error(&err))?;
            let fonts = self.fonts.as_ref().map(|f| f.as_ref() as &dyn layer_text::FontSource);
            let source = layer_svg::render_svg_source_image(&bytes, &svg_limits, cancelled, fonts)
                .map_err(|err| crate::import_report::encode_svg_import_error(&err))?;
            return self.append(
                name.to_string(),
                (*source).clone(),
                cancelled.load(std::sync::atomic::Ordering::Acquire),
            );
        }
        let mut photo=decode(reader,limits,cancelled).inspect_err(|_| {
            if cancelled.load(std::sync::atomic::Ordering::Acquire) { self.invalidate(); }
        })?;
        let name = photo.display_name(name);
        if let Some(reservation) = photo.reservation.take() {
            self.reservation.as_ref().ok_or("Image import is no longer prepared")?.merge(reservation)?;
        }
        self.append(name, photo.source, cancelled.load(std::sync::atomic::Ordering::Acquire))
    }
    pub fn interpret(&mut self, profile: ColorProfile, cancelled: bool) -> Result<(), String> {
        if cancelled {
            self.invalidate();
            return Err("Image import cancelled".into());
        }
        // A rejected form choice must remain editable without decoding the
        // batch again. Validate before consuming the pending original.
        let (_, source) = self.pending.as_ref().ok_or("No pending image interpretation")?;
        let source = layer_color::assume_source_profile(source.clone(), profile)?;
        let result = (|| {
            let (name, _) = self
                .pending
                .take()
                .ok_or("No pending image interpretation")?;
            self.check(false)?;
            self.push(name, source)
        })();
        if result.is_err() {
            self.invalidate();
        }
        result
    }
    pub fn take_sources(&mut self, cancelled: bool) -> Result<PreparedImages, String> {
        let result = self.check(cancelled).and_then(|_| {
            if self.write.is_some() || self.writer.is_some() && self.written_sources!=self.sources.len() {return Err("Image storage preparation is still pending".into());}
            if self.sources.is_empty() {
                return Err("No images to import".into());
            }
            let writer=self.writer.clone();
            Ok(PreparedImages { sources: std::mem::take(&mut self.sources),
                reservation: self.reservation.take(), budget: self.budget.clone(),writer })
        });
        self.invalidate();
        result
    }
}

#[cfg(test)]
mod tests {
    #[cfg(any(unix,windows))]
    #[test]
    fn unbound_native_import_finishes_in_ram_without_waiting_for_storage() {
        use std::{future::Future,task::{Context,Poll}};
        let slot=crate::AssetStore::default();
        let source=source();
        let bytes=layer_core::color::source::resident_source_bytes([&source]) as u64;
        let budget=layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts {override_bytes:Some(1<<30),..Default::default()});
        let mut images=ImageImportBatch::with_budget(Default::default(),RgbSpace::ProPhoto,photo_limits(),budget.clone()).with_writer(slot.writer());
        images.append("Photo".into(),source,false).unwrap();
        let mut storing=Box::pin(images.finish_storage());
        assert!(matches!(storing.as_mut().poll(&mut Context::from_waker(std::task::Waker::noop())),Poll::Ready(Ok(()))));
        drop(storing);
        assert_eq!(budget.snapshot().reserved_bytes,bytes);
        let prepared=images.take_sources(false).unwrap();
        assert!(prepared.writer.as_ref().unwrap().resolve().unwrap().is_none());
        assert_eq!(layer_core::color::source::resident_source_bytes(prepared.sources.iter().map(|(_,source)|source)) as u64,bytes);
        assert_eq!(budget.snapshot().reserved_bytes,bytes);
    }

    fn headroom_during_read(encoded:&[u8])->(u64,u64) {
        struct Observing<'a> {input:std::io::Cursor<&'a [u8]>,budget:&'a layer_core::MemoryBudget,seen:&'a std::sync::atomic::AtomicU64}
        impl Read for Observing<'_> {
            fn read(&mut self,buffer:&mut [u8])->std::io::Result<usize> {
                self.seen.fetch_min(self.budget.import_headroom_bytes(),std::sync::atomic::Ordering::Relaxed);
                self.input.read(buffer)
            }
        }
        impl Seek for Observing<'_> {
            fn seek(&mut self,position:std::io::SeekFrom)->std::io::Result<u64> {self.input.seek(position)}
        }
        let budget=layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts {override_bytes:Some(1<<30),..Default::default()});
        let headroom=budget.import_headroom_bytes();
        let limits=layer_color::photo::DecodeLimits::from_memory_budget(layer_color::photo::PhotoMemoryBudget::from_limit(headroom));
        let seen=std::sync::atomic::AtomicU64::new(u64::MAX);
        let mut images=ImageImportBatch::with_budget(Default::default(),RgbSpace::Srgb,limits,budget.clone());
        images.read_candidate(Observing {input:std::io::Cursor::new(encoded),budget:&budget,seen:&seen},"First",&AtomicBool::new(false)).unwrap();
        assert!(budget.import_headroom_bytes()>seen.load(std::sync::atomic::Ordering::Relaxed));
        (headroom,seen.load(std::sync::atomic::Ordering::Relaxed))
    }

    #[cfg(any(unix,windows))]
    #[test]
    fn a_decode_holds_its_allowance_so_a_concurrent_import_sees_less_headroom() {
        let mut png=Vec::new();
        layer_color::photo::write_png(&mut png,&source()).unwrap();
        let (headroom,during)=headroom_during_read(&png);
        assert!(during+headroom/3+headroom/8<=headroom,"{during} of {headroom}");
    }

    #[cfg(any(unix,windows))]
    #[test]
    fn a_small_jpeg_decode_reserves_its_computed_need_not_the_headroom() {
        let interpretation=SourceInterpretation {channels:SourceChannels::Rgb,depth:SampleDepth::U8,profile:Default::default(),profile_assumed:false};
        let mut jpeg=Vec::new();
        layer_color::photo::write_jpeg_rows(&mut jpeg,[512,384],&interpretation,&Default::default(),
            layer_color::photo::JpegEncodeOptions {quality:90,codec_bytes:64<<20},|y,row| {row.fill(y as u8);Ok(())}).unwrap();
        let (headroom,during)=headroom_during_read(&jpeg);
        let reserved=headroom-during;
        let pixels=512*384;
        assert!(reserved>=(jpeg.len()+pixels*6+(2<<20)) as u64,"{reserved}");
        assert!(reserved<=(jpeg.len()+pixels*6+(4<<20)) as u64,"{reserved}");
    }

    #[cfg(any(unix,windows))]
    #[test]
    fn unbound_native_import_refuses_residency_above_ram_and_bounds_the_next_decode() {
        let slot=crate::AssetStore::default();let image=source();
        let bytes=layer_core::color::source::resident_source_bytes([&image]) as u64;
        for available in [bytes-1,bytes+64] {
            let budget=layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts {override_bytes:Some(1<<30),..Default::default()});
            let pinned=budget.register_owner(layer_core::MemoryOwnerKind::Other,layer_core::MemoryClass::Pinned,None);
            let occupied=budget.ram_limit_bytes()-available;
            pinned.report(layer_core::MemoryReport {ram_bytes:occupied,pinned_ram_bytes:occupied,..Default::default()});
            let mut images=ImageImportBatch::with_budget(Default::default(),RgbSpace::ProPhoto,photo_limits(),budget.clone()).with_writer(slot.writer());
            let result=images.append("Photo".into(),image.clone(),false);
            if available<bytes {
                assert_eq!(result.unwrap_err(),layer_core::MEMORY_BUDGET_EXCEEDED);
                assert_eq!(budget.snapshot().reserved_bytes,0);
            }else {
                result.unwrap();pollster::block_on(images.write_prepared()).unwrap();
                assert_eq!(budget.snapshot().reserved_bytes,bytes);
                let remaining=budget.import_headroom_bytes();assert_eq!(remaining,64);
                let result=images.read_candidate_with_decoder(std::io::Cursor::new([]),"Next",&AtomicBool::new(false),|_,limits,_| {
                    assert!(limits.source_bytes.max(limits.codec_bytes) as u64<=remaining);
                    Err(layer_core::MEMORY_BUDGET_EXCEEDED.into())
                });
                assert_eq!(result.unwrap_err(),layer_core::MEMORY_BUDGET_EXCEEDED);
            }
        }
    }

    #[cfg(any(unix,windows))]
    fn storage(root:&std::path::Path)->(crate::AssetStore,AssetWriter) {
        let store=crate::AssetStore::default();let root=root.to_path_buf();let target=root.clone();
        store.attach(crate::AssetResolver::new(root,Arc::new(move |binding|Ok(crate::AssetBinding {
            store:match binding {Some(binding)=>binding,None=>layer_core::package::session_store::DrawingStore::new(&target,None)?},
            write:Arc::new(|_,_|Ok(Box::pin(async {Ok(())}))),
        })))).unwrap();let writer=store.writer();(store,writer)
    }
    #[cfg(any(unix,windows))]
    #[test]
    fn invalidated_written_images_refuse_further_storage_preparation() {
        let root=std::env::temp_dir().join(format!("capy-invalidated-import-{}",layer_core::PortableId::random()));
        let (_store,writer)=storage(&root);
        let budget=layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts {total_bytes:Some(4<<30),available_bytes:Some(3<<30),..Default::default()});
        let mut images=ImageImportBatch::with_budget(Default::default(),RgbSpace::Srgb,photo_limits(),budget).with_writer(writer);
        images.append("Photo".into(),(*rgba8_source([4,4],|_,_|[12,34,56,255])).clone(),false).unwrap();
        pollster::block_on(images.write_prepared()).unwrap();images.invalidate();
        for finish in [false,true] {
            let result=if finish {pollster::block_on(images.finish_storage())}else {pollster::block_on(images.write_prepared())};
            assert_eq!(result.unwrap_err(),"Image import is no longer prepared");
        }
        assert!(!root.exists());
    }
    #[test]
    fn storage_registration_fails_immediately_after_failure_or_last_owner_closes() {
        let store=crate::AssetStore::default();let writer=store.writer();let fork=writer.fork().unwrap();
        assert!(writer.resolve().unwrap().is_none());assert!(fork.resolve().unwrap().is_none());
        store.fail("Startup claim failed".into());
        for writer in [&writer,&fork] {assert!(matches!(writer.resolve(),Err(error) if error=="Startup claim failed"));}
        let store=crate::AssetStore::default();let writer=store.writer();drop(store);
        assert!(matches!(writer.resolve(),Err(error) if error=="Drawing storage owner closed"));
    }
    #[cfg(any(unix,windows))]
    #[test]
    fn a_storage_notice_does_not_unregister_an_attached_coordinator() {
        let root=std::env::temp_dir().join(format!("capy-storage-notice-{}",layer_core::PortableId::random()));
        let (store,writer)=storage(&root);let binding=writer.resolve().unwrap().unwrap().store;
        store.fail("Temporary storage refusal".into());writer.storage_failed("Late startup failure".into());
        assert_eq!(writer.resolve().unwrap().unwrap().store.path(),binding.path());assert!(!root.exists());
    }
    #[test]
    fn closing_one_tab_keeps_its_shared_storage_scope_registered_for_other_tabs() {
        let first=crate::asset_store::DrawingAssets::default();let mut second=crate::asset_store::DrawingAssets::default();
        second.adopt(first.writer.fork().unwrap()).unwrap();let captured=second.writer.clone();drop(first);
        assert!(captured.resolve().unwrap().is_none());second.store.fail("Claim failed".into());
        assert!(matches!(captured.resolve(),Err(error) if error=="Claim failed"));
    }
    #[test]
    fn blank_document_does_not_wait_for_unbound_asset_storage() {
        use std::{future::Future,task::Context};
        let store=crate::AssetStore::default();let writer=store.writer();
        let document=layer_core::Document::new(layer_core::PortableId::random(),256,256,
            layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
        let mut storing=std::pin::pin!(writer.store_document(&document));
        assert!(matches!(storing.as_mut().poll(&mut Context::from_waker(std::task::Waker::noop())),std::task::Poll::Ready(Ok(()))));
        assert!(document.memory().storage().is_none());assert!(writer.resolve().unwrap().is_none());
    }
    fn photo_limits() -> layer_color::photo::DecodeLimits {
        layer_color::photo::DecodeLimits::from_memory_budget(layer_color::photo::PhotoMemoryBudget::from_limit(16 << 20))
    }
    #[test]
    fn encoded_input_admission_uses_each_sources_budget_without_overflow() {
        let project = ProjectLimits { metadata_bytes: 7, asset_bytes: 11, raster_bytes: 13, ..Default::default() };
        let photo = layer_color::photo::DecodeLimits { codec_bytes: 17, ..photo_limits() };
        for (source, limit) in [(ImportSource::Master, 31), (ImportSource::Photo, 17)] {
            assert!(source.admit_input_bytes(limit, project, photo).is_ok());
            assert!(source.admit_input_bytes(limit + 1, project, photo).is_err());
        }
        let project = ProjectLimits { metadata_bytes: u64::MAX, ..project };
        assert!(ImportSource::Master.admit_input_bytes(u64::MAX, project, photo).is_ok());
    }
    use super::*;
    use layer_core::DocumentNames;

    use crate::session::test_support::{package_bytes, package_roundtrip};
    #[test]
    fn drop_targets_label_the_canvas_and_open_everything_on_the_tabs() {
        let localization = crate::Localizer::shared(crate::UiLanguage::English);
        let enabled = |_| true;
        let canvas = FileDropTarget::Canvas;
        let hint = canvas.hint(Some(&["a.capy", "b.png"]), enabled, &localization);
        assert!(!hint.accepted);
        assert_eq!(hint.label, Some(FileDropRefusal::DrawingBatch.message(&localization)));
        assert_eq!(canvas.hint(None::<&[&str]>, enabled, &localization).label.as_deref(), Some("Add images as layers"));
        assert_eq!(canvas.hint(Some(&["a.png"]), |command| command != crate::CommandId::ImportImage, &localization).label, None);
        let layer = FileDropTarget::Layer { id: 7, fraction: 0.5 };
        assert_eq!(layer.hint(Some(&["a.capy"]), enabled, &localization), FileDropHint { target: layer, accepted: false, label: None });
        assert!(layer.hint(Some(&["a.png"]), enabled, &localization).accepted);
        assert_eq!(FileDropTarget::Tabs.intent(Some(&["a.capy", "b.png"])), Ok(ImportIntent::Open));
        assert_eq!(FileDropTarget::Tabs.intent(Some(&[] as &[&str])), Err(FileDropRefusal::Empty));
        let set = crate::SetKey::Builtin(crate::ToolGroup::Pen);
        let lib = FileDropTarget::BrushLibrary { set: Some(set) };
        assert_eq!(lib.intent(Some(&["inks.capybrushes"])), Ok(ImportIntent::Brushes { destination: Some(set) }));
        assert_eq!(lib.intent(Some(&["legacy.abr"])), Ok(ImportIntent::Brushes { destination: Some(set) }));
        assert_eq!(lib.intent(Some(&["pen.sut"])), Ok(ImportIntent::Brushes { destination: Some(set) }));
        assert_eq!(lib.intent(Some(&["pack.sutg"])), Ok(ImportIntent::Brushes { destination: Some(set) }));
        assert_eq!(lib.intent(Some(&["ink.brush"])), Ok(ImportIntent::Brushes { destination: Some(set) }));
        assert_eq!(lib.intent(Some(&["studio.brushset"])), Ok(ImportIntent::Brushes { destination: Some(set) }));
        assert_eq!(lib.intent(None::<&[&str]>), Ok(ImportIntent::Brushes { destination: Some(set) }));
        assert_eq!(lib.intent(Some(&["photo.png"])), Err(FileDropRefusal::Empty));
        assert!(lib.hint(Some(&["inks.capybrushes"]), enabled, &localization).accepted);
        assert!(lib.hint(Some(&["legacy.abr"]), enabled, &localization).accepted);
        assert!(lib.hint(Some(&["studio.brushset"]), enabled, &localization).accepted);
        assert_eq!(canvas.intent(Some(&["inks.capybrushes"])), Ok(ImportIntent::Brushes { destination: None }));
        assert_eq!(canvas.intent(Some(&["legacy.abr"])), Ok(ImportIntent::Brushes { destination: None }));
        assert_eq!(canvas.intent(Some(&["pack.sutg"])), Ok(ImportIntent::Brushes { destination: None }));
        assert_eq!(canvas.intent(Some(&["ink.brush"])), Ok(ImportIntent::Brushes { destination: None }));
        assert_eq!(canvas.intent(Some(&["studio.brushset"])), Ok(ImportIntent::Brushes { destination: None }));
        assert_eq!(canvas.intent(Some(&["Sketch.capy", "inks.capybrushes"])), Ok(ImportIntent::Open));
        assert!(canvas.hint(Some(&["Sketch.capy", "inks.capybrushes"]), enabled, &localization).accepted);
    }

    #[test]
    fn dropped_files_open_one_drawing_or_place_only_images() {
        use std::path::Path;
        let drawing = |names: &[&str]| names.iter().map(|name| ImportIntent::is_drawing_path(Path::new(name))).collect::<Vec<_>>();
        assert_eq!(ImportIntent::for_drop(drawing(&["Sketch.capy"]), false), Ok(ImportIntent::Open));
        assert_eq!(ImportIntent::for_drop(drawing(&["Sketch.CAPY"]), false), Ok(ImportIntent::Open));
        assert_eq!(ImportIntent::for_drop(drawing(&["a.png", "b.heic", "capy"]), false), Ok(ImportIntent::Place));
        assert_eq!(ImportIntent::for_drop(drawing(&["a.png"]), true), Ok(ImportIntent::Place));
        assert_eq!(ImportIntent::for_drop(drawing(&["Sketch.capy", "a.png"]), false), Err(FileDropRefusal::DrawingBatch));
        assert_eq!(ImportIntent::for_drop(drawing(&["a.capy", "b.capy"]), true), Err(FileDropRefusal::DrawingBatch));
        assert_eq!(ImportIntent::for_drop(drawing(&["Sketch.capy"]), true), Err(FileDropRefusal::DrawingOnLayer));
        assert_eq!(ImportIntent::for_drop(drawing(&[]), false), Err(FileDropRefusal::Empty));
        assert_eq!(ImportIntent::Open.command(), crate::CommandId::OpenDocument);
        assert_eq!(ImportIntent::Place.command(), crate::CommandId::ImportImage);
        for (language, open, place) in [
            (crate::UiLanguage::English, "Open drawing", "Add images as layers"),
            (crate::UiLanguage::French, "Ouvrir le dessin", "Ajouter les images comme calques"),
        ] {
            let localization = crate::Localizer::shared(language);
            for (intent, label) in [(ImportIntent::Open, open), (ImportIntent::Place, place)] {
                assert_eq!(&*intent.drop_label(&localization), label);
                assert!(Arc::ptr_eq(&intent.drop_label(&localization), &intent.drop_label(&localization)));
            }
        }
    }
    fn photo_source(document: &Document) -> &SourceImage {
        document.artwork.paint.iter().find_map(|(_, _, p)| p.base.as_ref().map(|base| base.image.as_ref())).expect("photo source")
    }
    fn native_bytes(document: &Document) -> Vec<u8> {
        layer_core::temp_files::set_directory(std::env::temp_dir()).unwrap();
        let capture = layer_core::Editor::new(document.clone()).capture(0, document.output().context.clone()).unwrap();
        package_bytes(&capture)
    }
    use layer_core::color::{SampleDepth, RgbSpace, source::*};
    fn source() -> SourceImage {
        let mut builder = SourceBuilder::new(
            [3, 1],
            SourceInterpretation {
                channels: SourceChannels::Rgba,
                depth: SampleDepth::U16,
                profile: ColorProfile::Builtin(RgbSpace::ProPhoto),
                profile_assumed: true,
            },
            1024 * 1024,
        )
        .unwrap();
        builder
            .push_row(&[
                1, 0, 2, 0, 3, 0, 0, 0, 4, 0, 5, 0, 6, 0, 255, 255, 7, 0, 8, 0, 9, 0, 1, 0,
            ])
            .unwrap();
        builder.finish().unwrap()
    }
    fn open(bytes: &[u8], intent: ImportIntent, policy: PhotoOpenPolicy, name: &str) -> Result<ImportedDocument, String> {
        match read_import(std::io::Cursor::new(bytes.to_vec()), intent, policy,
            photo_name(name, &crate::Localizer::shared(crate::UiLanguage::English)),
            Default::default(), photo_limits(), &Default::default())? {
            ImportOutcome::Editable(document) => Ok(document),
            ImportOutcome::Package(outcome) => Err(format!("Expected editable artwork: {outcome:?}")),
        }
    }
    #[test]
    fn opened_images_have_no_paper() {
        use crate::{Platform, UiAction, UiSession, session::test_support::Recorder};
        let localization = crate::Localizer::shared(crate::UiLanguage::English);
        let mut source = source();
        source.resolution = Some(layer_core::ImageResolution::ppi(254));
        let mut old = Document::new(layer_core::PortableId::random(), source.extent[0], source.extent[1],
            DocumentNames { paint: "Photo".into(), paper: "Paper".into() });
        old.artwork.compositions.get_mut(old.artwork.root).unwrap().resolution = source.resolution;
        old.fit_papers_to_resolution();
        let paper = old.bottom_paper().unwrap();
        old.artwork.occurrences.get_mut(paper).unwrap().visible = false;
        let binding = old.paper_binding(old.drawing_target().unwrap());
        let saved = open(&native_bytes(&old), ImportIntent::Open, Default::default(), "Saved.capy").unwrap().project;
        assert!(!saved.scene().visible(saved.bottom_paper().unwrap()));
        let mut png = Vec::new();
        layer_color::photo::write_png(&mut png, &source).unwrap();
        let opened = open(&png, ImportIntent::Open, Default::default(), "Photo.png").unwrap().project;
        let one = crate::clipboard_document(vec![("One".into(), source.clone())], Default::default(), &localization).unwrap();
        let two = crate::clipboard_document(vec![("One".into(), source.clone()), ("Two".into(), source)], Default::default(), &localization).unwrap();
        for document in [opened, one, two] {
            assert_eq!(document.bottom_paper(), None);
            assert_eq!(&document.paper(None), binding.surface.as_ref());
            let target = document.artwork.paint.iter().next().map(|(handle, _, _)| layer_core::SourceTarget::Paint(handle));
            if let Some(target) = target { assert_eq!(document.paper_binding(target), binding); }
            let renderer = Recorder { tiled_sources: true, color: document.composition().color, ..Default::default() };
            let mut session = UiSession::from_project(renderer, document, crate::BeginSource::Clean, [800, 600], Platform::Gtk).unwrap();
            let action = session.state().layer_tools.add_paper.as_ref().unwrap().action.clone();
            session.dispatch(UiAction::Effect { action }).unwrap();
            assert!(session.engine().document().bottom_paper().is_some());
        }
    }

    #[test]
    fn prepared_images_retain_admission_until_the_last_envelope_drops() {
        let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts { override_bytes: Some(1024 * 1024), ..Default::default() });
        let limits = layer_color::photo::DecodeLimits::from_memory_budget(layer_color::photo::PhotoMemoryBudget::from_limit(8 * 1024 * 1024));
        let mut batch = ImageImportBatch::with_budget(Default::default(), RgbSpace::ProPhoto, limits, budget.clone());
        batch.append("Photo".into(), source(), false).unwrap();
        let prepared = batch.take_sources(false).unwrap();
        let reserved = budget.snapshot().reserved_bytes;
        assert!(reserved > 0);
        drop(batch);
        assert_eq!(budget.snapshot().reserved_bytes, reserved);
        let retained = prepared.clone();
        drop(prepared);
        assert_eq!(budget.snapshot().reserved_bytes, reserved);
        drop(retained);
        assert_eq!(budget.snapshot().reserved_bytes, 0);
    }

    #[test]
    fn prepared_images_reinterpretation_and_clipboard_document_keep_one_reservation() {
        let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts { override_bytes: Some(1024 * 1024), ..Default::default() });
        let limits = layer_color::photo::DecodeLimits::from_memory_budget(layer_color::photo::PhotoMemoryBudget::from_limit(8 * 1024 * 1024));
        let mut batch = ImageImportBatch::with_budget(Default::default(), RgbSpace::ProPhoto, limits, budget.clone());
        batch.append("Photo".into(), source(), false).unwrap();
        let prepared = batch.take_sources(false).unwrap();
        let sources = prepared.iter().cloned().collect();
        let prepared = prepared.with_sources(sources, RgbSpace::ProPhoto).unwrap();
        assert!(budget.snapshot().reserved_bytes > 0);
        let document = crate::clipboard_document(prepared, Default::default(), &crate::Localizer::shared(crate::UiLanguage::English)).unwrap();
        assert!(budget.snapshot().reserved_bytes > 0);
        drop(document);
        assert_eq!(budget.snapshot().reserved_bytes, 0);
    }

    #[test]
    fn concurrent_image_batches_refuse_without_releasing_an_accepted_batch() {
        let image = source();
        let bytes = layer_core::color::source::resident_source_bytes([&image]) as u64;
        let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts { override_bytes: Some(bytes), ..Default::default() });
        let pinned=budget.register_owner(layer_core::MemoryOwnerKind::Other,layer_core::MemoryClass::Pinned,None);
        let occupied=budget.ram_limit_bytes().checked_sub(bytes).unwrap();
        pinned.report(layer_core::MemoryReport {ram_bytes:occupied,pinned_ram_bytes:occupied,..Default::default()});
        let limits = layer_color::photo::DecodeLimits::from_memory_budget(layer_color::photo::PhotoMemoryBudget::from_limit(8 * 1024 * 1024));
        let mut first = ImageImportBatch::with_budget(Default::default(), RgbSpace::ProPhoto, limits, budget.clone());
        first.append("First".into(), image.clone(), false).unwrap();
        let prepared = first.take_sources(false).unwrap();
        let replacement=vec![("One".into(),image.clone()),("Two".into(),source())];
        assert_eq!(prepared.clone().with_sources(replacement,RgbSpace::ProPhoto).err().unwrap(),layer_core::MEMORY_BUDGET_EXCEEDED);
        let mut second = ImageImportBatch::with_budget(Default::default(), RgbSpace::ProPhoto, limits, budget.clone());
        assert_eq!(second.append("Second".into(), image, false).unwrap_err(),layer_core::MEMORY_BUDGET_EXCEEDED);
        assert!(second.take_sources(false).is_err());
        assert_eq!(prepared.len(), 1);
        assert_eq!(budget.snapshot().reserved_bytes, bytes);
        drop(prepared);
        assert_eq!(budget.snapshot().reserved_bytes, 0);
    }

    #[test]
    fn native_packages_bypass_the_external_photo_decoder() {
        let name: Arc<str> = "Local".into();
        let document=PhotoOpenPolicy::default().photo_project(source(),Default::default(),name.clone()).unwrap();
        let result=read_import_with_decoder(std::io::Cursor::new(native_bytes(&document)),ImportIntent::Open,
            Default::default(),name,Default::default(),photo_limits(),&AtomicBool::new(false),
            |_,_,_|Err("A native package reached the photo decoder".into())).unwrap();
        let ImportOutcome::Editable(imported)=result else {panic!("Editable native package");};
        assert_eq!(imported.source,ImportSource::Master);
        assert_eq!(photo_source(&imported.project),photo_source(&document));
    }

    #[test]
    fn immutable_import_keeps_the_original_backing_instead_of_spooling_it_again() {
        let name=photo_name("Immutable",&crate::Localizer::shared(crate::UiLanguage::English));
        let document=PhotoOpenPolicy::default().photo_project(source(),Default::default(),name.clone()).unwrap();
        let bytes:std::sync::Arc<[u8]>=native_bytes(&document).into();
        let backing=layer_core::package::ImmutableBacking::new(std::sync::Arc::new(bytes)).unwrap();
        let imported=read_import_backing(backing.clone(),ImportIntent::Open,Default::default(),name,Default::default(),photo_limits(),&Default::default()).unwrap();
        let ImportOutcome::Editable(imported)=imported else {panic!("Editable native package");};
        assert_eq!(imported.native.as_ref().unwrap().source.identity(),backing.identity());
        assert_eq!(imported.project.composition().color,document.composition().color);
        assert_eq!(photo_source(&imported.project),photo_source(&document));
    }

    #[test]
    fn immutable_import_checks_length_and_cancellation_before_decoding() {
        use layer_core::package::{ByteSource,ByteRange,RangeState,ImmutableBacking};
        use std::sync::{Arc,atomic::{AtomicUsize,Ordering}};
        struct Source(Arc<AtomicUsize>);
        impl ByteSource for Source {
            fn byte_len(&self)->u64 {1024}
            fn poll(&self,_offset:u64,length:usize)->Result<RangeState,String> {
                self.0.fetch_add(1,Ordering::Relaxed);
                Ok(RangeState::Ready(ByteRange::new(vec![0;length].into(),0..length).unwrap()))
            }
        }
        let calls=Arc::new(AtomicUsize::new(0));
        let name=photo_name("Immutable",&crate::Localizer::shared(crate::UiLanguage::English));
        let backing=ImmutableBacking::new(Arc::new(Source(calls.clone()))).unwrap();
        let result=read_import_backing(backing.clone(),ImportIntent::Open,Default::default(),name.clone(),Default::default(),photo_limits(),&AtomicBool::new(true));
        assert!(result.is_err());assert_eq!(calls.load(Ordering::Relaxed),0);
        let limits=layer_color::photo::DecodeLimits {codec_bytes:1000,..photo_limits()};
        let result=read_import_backing(backing,ImportIntent::Open,Default::default(),name,Default::default(),limits,&Default::default());
        assert_eq!(result.err().unwrap(),layer_core::DRAWING_MEMORY_EXCEEDED);
        assert_eq!(calls.load(Ordering::Relaxed),1);
    }
    fn native_with_preview(document: &Document, preview: layer_core::package::preview::Preview) -> Vec<u8> {
        layer_core::temp_files::set_directory(std::env::temp_dir()).unwrap();
        let capture = layer_core::Editor::new(document.clone()).capture(0, document.output().context.clone()).unwrap();
        let captured_preview = layer_core::package::codec::CapturedPreview { checkpoint: capture.checkpoint, context: document.output().context.clone(), preview };
        let cancelled = AtomicBool::new(false);
        let prepared = layer_core::package::codec::PreparedPackage::prepare(&capture, Some(captured_preview), &cancelled).unwrap();
        let mut bytes = Vec::new(); prepared.write(&mut bytes, &cancelled).unwrap(); bytes
    }
    #[test]
    fn aggregate_admission_preserves_valid_native_artwork_and_invalid_payload_recovers_preview() {
        use layer_core::package::{archive::{Directory, InputMember, write_archive, MIMETYPE}, codec::OpenOutcome, preview::Preview};
        let document = Document::new(layer_core::PortableId::random(), 8, 8, DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let preview = Preview::from_rgba([1, 1], vec![11, 23, 37, 255].into()).unwrap();
        let bytes = native_with_preview(&document, preview.clone());
        let limits = ProjectLimits { layers: 1, ..Default::default() };
        document.validate_integrity().unwrap();
        assert!(document.admit(limits).is_err());
        let outcome = read_import(std::io::Cursor::new(bytes.clone()), ImportIntent::Open, Default::default(), "".into(), limits, photo_limits(), &AtomicBool::new(false)).unwrap();
        let ImportOutcome::Package(OpenOutcome::Preserved { source, preview: representation, outputs, .. }) = outcome else { panic!("valid package over aggregate admission must remain preserved") };
        assert_eq!(representation.unwrap().encoded(), preview.encoded());
        assert_eq!(outputs[0].id, document.artwork.outputs.id(document.artwork.default_output).unwrap());
        let mut copied = Vec::new(); layer_core::package::codec::copy_original(&source, &mut copied, &AtomicBool::new(false)).unwrap();
        assert_eq!(copied, bytes);
        let mut original = std::io::Cursor::new(&bytes);
        let directory = Directory::read(&mut original, 262_144, ProjectLimits::default().metadata_bytes).unwrap();
        let mut manifest: serde_json::Value = serde_json::from_slice(&directory.read_member(&mut original, directory.member("manifest.json").unwrap(), ProjectLimits::default().metadata_bytes as usize).unwrap()).unwrap();
        let occurrence = manifest["objects"].as_array_mut().unwrap().iter_mut().find(|record| matches!(record["type"].as_str(), Some("capy.occurrence/2" | "capy.occurrence/3"))).unwrap();
        occurrence["data"]["opacity"] = "invalid required value".into();
        let manifest = serde_json::to_vec(&manifest).unwrap();
        let checksum = |bytes: &[u8]| { let mut crc = flate2::Crc::new(); crc.update(bytes); crc.sum() };
        let mut mime_reader = std::io::Cursor::new(MIMETYPE);
        let mut manifest_reader = std::io::Cursor::new(&manifest);
        let mut preview_reader = std::io::Cursor::new(preview.encoded().as_ref());
        let mut members = [
            InputMember { name: "mimetype", length: MIMETYPE.len() as u64, crc32: checksum(MIMETYPE), input: &mut mime_reader },
            InputMember { name: "manifest.json", length: manifest.len() as u64, crc32: checksum(&manifest), input: &mut manifest_reader },
            InputMember { name: "preview.png", length: preview.encoded().len() as u64, crc32: checksum(preview.encoded()), input: &mut preview_reader },
        ];
        let mut corrupted = Vec::new(); write_archive(&mut corrupted, &mut members, ProjectLimits::default().metadata_bytes as usize).unwrap();
        let outcome = read_import(std::io::Cursor::new(corrupted.clone()), ImportIntent::Open, Default::default(), "".into(), Default::default(), photo_limits(), &AtomicBool::new(false)).unwrap();
        let ImportOutcome::Package(OpenOutcome::RecoveredView { source, preview: representation, .. }) = outcome else { panic!("invalid required payload must recover only its verified representation") };
        assert_eq!(representation.encoded(), preview.encoded());
        let mut copied = Vec::new(); layer_core::package::codec::copy_original(&source, &mut copied, &AtomicBool::new(false)).unwrap();
        assert_eq!(copied, corrupted);
        assert!(read_import(std::io::Cursor::new(corrupted), ImportIntent::Open, Default::default(), "".into(), Default::default(), photo_limits(), &AtomicBool::new(true)).is_err());
    }
    #[test]
    fn native_candidate_retains_original_bytes_until_execution_admission() {
        let policy = PhotoOpenPolicy::default();
        let document = policy.photo_project(source(), Default::default(), photo_name("Native photo", &crate::Localizer::new(crate::UiLanguage::English))).unwrap();
        let preview = layer_core::package::preview::Preview::from_rgba([1, 1], vec![7, 19, 31, 255].into()).unwrap();
        let bytes = native_with_preview(&document, preview.clone());
        let cancelled = AtomicBool::new(false);
        let imported = open(&bytes, ImportIntent::Open, policy, "native.capy").unwrap();
        let retained = imported.clone();
        drop(imported);
        let outcome = retained.preserve_unsupported("Renderer execution is unavailable").unwrap();
        let layer_core::package::codec::OpenOutcome::Preserved { source, preview: representation, outputs, reason } = outcome else { panic!("preserved native package") };
        assert_eq!(reason, "Renderer execution is unavailable");
        assert_eq!(outputs.len(), document.artwork.outputs.len());
        assert!(outputs.iter().any(|output| output.id == document.artwork.outputs.id(document.artwork.default_output).unwrap() && output.name == document.output().name));
        assert_eq!(representation.unwrap().encoded(), preview.encoded());
        let mut copied = Vec::new(); layer_core::package::codec::copy_original(&source, &mut copied, &cancelled).unwrap();
        assert_eq!(copied, bytes);
        assert!(ImportedDocument::new(document, ImportSource::Master).preserve_unsupported("new document").is_none());
    }
    #[test]
    fn native_color_execution_failure_preserves_package_instead_of_adopting_it() {
        let policy = PhotoOpenPolicy::default();
        let mut builder = SourceBuilder::new([1, 1], SourceInterpretation { channels: SourceChannels::Rgba, depth: SampleDepth::F32, profile: ColorProfile::Builtin(RgbSpace::Srgb), profile_assumed: false }, 1024 * 1024).unwrap();
        let samples = [2f32, 0.25, 0.5, 1.].into_iter().flat_map(f32::to_le_bytes).collect::<Vec<_>>();
        builder.push_row(&samples).unwrap();
        let mut document = layer_color::photo_project(builder.finish().unwrap(), Default::default(), photo_name("Unsupported HDR placement", &crate::Localizer::new(crate::UiLanguage::English)), SampleDepth::F32).unwrap();
        document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth = SampleDepth::U16;
        document.validate(Default::default()).unwrap();
        assert!(layer_color::validate_document_color(&document).is_err());
        let bytes = native_bytes(&document);
        let outcome = read_import(std::io::Cursor::new(bytes.clone()), ImportIntent::Open, policy, "".into(), Default::default(), photo_limits(), &AtomicBool::new(false)).unwrap();
        let ImportOutcome::Package(layer_core::package::codec::OpenOutcome::Preserved { source, preview, outputs, reason }) = outcome else { panic!("unsupported execution must preserve native artwork") };
        assert!(preview.is_none());
        assert!(!reason.is_empty());
        assert_eq!(outputs.len(), document.artwork.outputs.len());
        let mut copied = Vec::new(); layer_core::package::codec::copy_original(&source, &mut copied, &AtomicBool::new(false)).unwrap();
        assert_eq!(copied, bytes);
        assert!(read_import(std::io::Cursor::new(bytes), ImportIntent::Open, policy, "".into(), Default::default(), photo_limits(), &AtomicBool::new(true)).is_err());
    }
    #[test]
    fn photo_creation_and_reinterpretation_keep_supplied_names_and_source_pixels() {
        let localization = crate::Localizer::shared(crate::UiLanguage::Japanese);
        let literal = "  Photo { $name }「写真」🖼️\u{2068}literal\u{2069}  ";
        let source = source();
        let name = photo_name(literal, &localization);
        assert_eq!(name.as_ref(), literal);
        let fallback = photo_name("", &localization);
        assert_eq!(fallback, localization.text(crate::MessageId::DOCUMENTS_PHOTO_NAME));
        let policy = PhotoOpenPolicy { promote_to_16: true, missing_profile: MissingProfilePolicy::Ask };
        let mut imported = ImportedDocument::new(policy.photo_project(source.clone(), Default::default(), name).unwrap(), ImportSource::Photo);
        let document = &imported.project;
        assert_eq!(document.scene().occurrence(document.scene().order()[0]).unwrap().name.as_ref(), literal);
        assert_eq!(document.scene().order().len(), 1);
        assert_eq!(document.bottom_paper(), None);
        let source_before = photo_source(document).clone();
        imported.interpret(ColorProfile::Builtin(RgbSpace::DisplayP3)).unwrap();
        let document = &imported.project;
        assert_eq!(document.composition().color.space, RgbSpace::DisplayP3);
        assert_eq!(document.scene().occurrence(document.scene().order()[0]).unwrap().name.as_ref(), literal);
        assert_eq!(document.scene().order().len(), 1);
        assert_eq!(document.bottom_paper(), None);
        let source_after = photo_source(document);
        assert_eq!(source_after.tiles.len(), source_before.tiles.len());
        assert!(source_after.tiles.iter().all(|(position, tile)|
            source_before.tiles.get(position).is_some_and(|before| std::sync::Arc::ptr_eq(tile, before))));
        let reopened = package_roundtrip(&imported.project);
        assert_eq!(reopened.artwork.metadata, imported.project.artwork.metadata);
        assert_eq!(reopened.composition(), imported.project.composition());
        assert_eq!(photo_source(&reopened), photo_source(&imported.project));
        assert_eq!(reopened.scene().order().iter().map(|h| reopened.scene().occurrence(*h).unwrap().name.as_ref()).collect::<Vec<_>>(), imported.project.scene().order().iter().map(|h| imported.project.scene().occurrence(*h).unwrap().name.as_ref()).collect::<Vec<_>>());
    }

    #[test]
    fn source_kind_owns_master_location_profile_decision_and_photo_depth() {
        let source = source();
        let policy = PhotoOpenPolicy {
            promote_to_16: true,
            missing_profile: MissingProfilePolicy::Ask,
        };
        let mut photo = ImportedDocument::new(policy.photo_project(source.clone(), Default::default(), photo_name("photo", &crate::Localizer::shared(crate::UiLanguage::English))).unwrap(), ImportSource::Photo);
        assert!(photo.interpretation_required(policy).is_some());
        assert!(
            photo
                .source
                .adoption_location(Some(DocumentLocation {
                    uri: "original.png".into(),
                    name: "original.png".into()
                }))
                .is_none()
        );
        photo
            .interpret(ColorProfile::Builtin(RgbSpace::DisplayP3))
            .unwrap();
        assert_eq!(photo.project.composition().color.space, RgbSpace::DisplayP3);
        assert!(photo.interpretation_required(policy).is_none());
        let corrected = photo_source(&photo.project);
        assert!(
            corrected
                .tiles
                .iter()
                .zip(&source.tiles)
                .all(|((_, a), (_, b))| std::sync::Arc::ptr_eq(a, b))
        );
        assert_eq!(photo.project.composition().color.depth, SampleDepth::U16);
        let native = native_bytes(&photo.project);
        assert!(open(&native, ImportIntent::Place, policy, "photo.png").is_err());
        let mut master = open(&native, ImportIntent::Open, policy, "photo.png").unwrap();
        assert_eq!(master.source, ImportSource::Master);
        assert!(
            master
                .interpret(ColorProfile::Builtin(RgbSpace::Srgb))
                .is_err()
        );
        let mut png = Vec::new();
        layer_color::photo::write_png(&mut png, &source).unwrap();
        let photo = open(&png, ImportIntent::Open, policy, "misleading.capy").unwrap();
        assert_eq!(photo.source, ImportSource::Photo);
        assert_eq!(
            photo_source(&photo.project)
                .tiles
                .iter()
                .map(|(key, blob)| (key, blob.content_digest().unwrap()))
                .collect::<Vec<_>>(),
            source
                .tiles
                .iter()
                .map(|(key, blob)| (key, blob.content_digest().unwrap()))
                .collect::<Vec<_>>()
        );
    }
    #[test]
    fn an_opened_photo_keeps_its_metadata_through_interpretation_and_saving() {
        let artist = [b"II\x2a\0\x08\0\0\0\x01\0\x3b\x01\x02\0\x04\0\0\0Ada\0".as_slice(), &[0; 4]].concat();
        let delivery = layer_color::photo::DeliveryMetadata {
            photo: layer_core::PhotoMetadata { exif: Some(artist.into()), ..Default::default() },
            ..Default::default()
        };
        let source = source();
        let mut png = Vec::new();
        let mut rows = source.rows();
        layer_color::photo::write_png_rows(&mut png, source.extent, &source.interpretation, &delivery, |y, row| rows.read(y, row)).unwrap();
        let policy = PhotoOpenPolicy { promote_to_16: false, missing_profile: MissingProfilePolicy::Ask };
        let open_photo = |intent| open(&png, intent, policy, "photo.png");
        let mut photo = open_photo(ImportIntent::Open).unwrap();
        let kept = photo.project.artwork.metadata.clone();
        assert!(kept.exif.as_ref().unwrap().windows(4).any(|w| w == b"Ada\0"));
        photo.interpret(ColorProfile::Builtin(RgbSpace::DisplayP3)).unwrap();
        assert_eq!(photo.project.artwork.metadata, kept, "choosing an interpretation keeps the metadata");
        let native = native_bytes(&photo.project);
        assert_eq!(open(&native, ImportIntent::Open, policy, "drawing.capy").unwrap().project.artwork.metadata, kept);
        let mut batch = ImageImportBatch::new(Default::default(), RgbSpace::Srgb, photo_limits());
        batch.read(std::io::Cursor::new(&png), "placed", &Default::default()).unwrap();
        assert_eq!(batch.take_sources(false).unwrap().len(), 1, "imports carry only their pixels");
    }
    #[test]
    fn failed_clipboard_representation_can_fall_back_without_poisoning_file_batches() {
        let original = source();
        let mut png = Vec::new();
        layer_color::photo::write_png(&mut png, &original).unwrap();
        let cancelled = AtomicBool::new(false);
        let mut clipboard = ImageImportBatch::new(Default::default(), RgbSpace::Srgb, photo_limits());
        assert!(clipboard.read_candidate(std::io::Cursor::new(b"invalid image"), "Invalid", &cancelled).is_err());
        clipboard.read_candidate(std::io::Cursor::new(&png), "Fallback", &cancelled).unwrap();
        let accepted = clipboard.take_sources(false).unwrap();
        assert_eq!(accepted.len(), 1);
        assert_eq!(accepted[0].0, "Fallback");
        assert_eq!((accepted[0].1.extent, accepted[0].1.interpretation.depth), (original.extent, original.interpretation.depth));
        let mut before = vec![0; original.row_bytes()];
        let mut after = vec![0; accepted[0].1.row_bytes()];
        original.rows().read(0, &mut before).unwrap();
        accepted[0].1.rows().read(0, &mut after).unwrap();
        assert_eq!(after, before);
        assert!(clipboard.take_sources(false).is_err());

        let mut files = ImageImportBatch::new(Default::default(), RgbSpace::Srgb, photo_limits());
        files.read(std::io::Cursor::new(&png), "First", &cancelled).unwrap();
        assert!(files.read(std::io::Cursor::new(b"invalid image"), "Invalid", &cancelled).is_err());
        assert!(files.read(std::io::Cursor::new(&png), "Later", &cancelled).is_err());
        assert!(files.take_sources(false).is_err());

        let mut empty = ImageImportBatch::new(Default::default(), RgbSpace::Srgb, photo_limits());
        for name in ["First", "Last"] {
            assert!(empty.read_candidate(std::io::Cursor::new(b"invalid image"), name, &cancelled).is_err());
        }
        assert!(empty.take_sources(false).is_err());
    }

    #[test]
    fn cancelled_clipboard_candidates_cannot_publish_previously_accepted_sources() {
        struct CancellingReader<'a> {
            input: std::io::Cursor<&'a [u8]>,
            cancelled: &'a AtomicBool,
        }
        impl Read for CancellingReader<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                let result = self.input.read(buffer);
                self.cancelled.store(true, std::sync::atomic::Ordering::Release);
                result
            }
        }
        impl Seek for CancellingReader<'_> {
            fn seek(&mut self, position: std::io::SeekFrom) -> std::io::Result<u64> {
                self.input.seek(position)
            }
        }
        let mut png = Vec::new();
        layer_color::photo::write_png(&mut png, &source()).unwrap();
        for before_read in [false, true] {
            let cancelled = AtomicBool::new(false);
            let mut batch = ImageImportBatch::new(Default::default(), RgbSpace::Srgb, photo_limits());
            batch.read_candidate(std::io::Cursor::new(&png), "Accepted", &cancelled).unwrap();
            cancelled.store(before_read, std::sync::atomic::Ordering::Release);
            let candidate = CancellingReader { input: std::io::Cursor::new(png.as_slice()), cancelled: &cancelled };
            assert!(batch.read_candidate(candidate, "Cancelled", &cancelled).is_err());
            assert!(batch.take_sources(false).is_err(), "cancelled before reading: {before_read}");
        }
    }

    #[test]
    fn batch_budget_interpretation_and_cancellation_never_publish_a_partial_batch() {
        let second=source();
        let source = source();
        let budget=layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts {override_bytes:Some(2<<30),..Default::default()});
        let bytes=layer_core::color::source::resident_source_bytes([&source]) as u64;
        let owner=budget.register_owner(layer_core::MemoryOwnerKind::Other,layer_core::MemoryClass::Pinned,None);
        let occupied=budget.ram_limit_bytes()-bytes*3/2;
        owner.report(layer_core::MemoryReport {ram_bytes:occupied,pinned_ram_bytes:occupied,..Default::default()});
        let mut batch = ImageImportBatch::with_budget(Default::default(),RgbSpace::Srgb,photo_limits(),budget);
        batch.append("first".into(), source.clone(), false).unwrap();
        assert!(
            batch
                .append("second".into(), second, false)
                .is_err()
        );
        assert!(batch.take_sources(false).is_err());
        let policy = PhotoOpenPolicy {
            promote_to_16: false,
            missing_profile: MissingProfilePolicy::Ask,
        };
        let mut batch = ImageImportBatch::new(policy, RgbSpace::DisplayP3, photo_limits());
        batch.append("first".into(), source.clone(), false).unwrap();
        assert!(batch.pending_source().is_some());
        assert!(batch.interpret(ColorProfile::Icc(Vec::new().into()), false).is_err());
        assert_eq!(batch.pending_source(), Some(&source));
        batch
            .interpret(ColorProfile::Builtin(RgbSpace::Srgb), false)
            .unwrap();
        batch.append("second".into(), source, false).unwrap();
        batch
            .interpret(ColorProfile::Builtin(RgbSpace::DisplayP3), false)
            .unwrap();
        assert!(batch.take_sources(true).is_err());
        assert!(batch.take_sources(false).is_err());
    }

    #[test]
    fn place_psd_preserves_dotted_name_and_skips_huge_layer_section_within_budget() {
        let mut builder = psd_format::PsdBuilder::new(8, 8);
        builder.push_layer(psd_format::LayerSpec::new(
            "Layer",
            0,
            0,
            8,
            8,
            psd_format::PixelData::Rgba8([10, 20, 220, 255].repeat(64)),
        ));
        builder.composite(psd_format::PixelData::Rgba8([30, 180, 90, 255].repeat(64)));
        let mut file = psd_format::PsdFile::from_bytes(&builder.to_bytes().unwrap()).unwrap();
        file.global_blocks
            .push(psd_format::TaggedBlock::new(*b"JUNK", vec![0x5Au8; 2 * 1024 * 1024]));
        let psd_bytes = file.to_bytes().unwrap();
        assert!(psd_bytes.len() > 2 * 1024 * 1024);

        let budget = layer_core::MemoryBudget::new();
        let headroom = budget.import_headroom_bytes();
        let _drain = budget
            .admit_import(headroom.saturating_sub(1024 * 1024))
            .unwrap();
        assert!(budget.import_headroom_bytes() < psd_bytes.len() as u64);

        let mut batch = ImageImportBatch::with_budget(
            Default::default(),
            RgbSpace::Srgb,
            photo_limits(),
            budget,
        );
        batch
            .read(
                std::io::Cursor::new(&psd_bytes),
                "cover.final",
                &AtomicBool::new(false),
            )
            .expect("seekable PSD placement must skip large layer section within budget");
        let prepared = batch.take_sources(false).unwrap();
        assert_eq!(prepared.sources.len(), 1);
        assert_eq!(prepared.sources[0].0, "cover.final");
    }

    #[test]
    fn native_open_psd_larger_than_headroom_succeeds_through_seekable_reader() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct CountingReadSeek {
            inner: std::io::Cursor<Vec<u8>>,
            bytes_read: Arc<AtomicUsize>,
        }
        impl Read for CountingReadSeek {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = self.inner.read(buf)?;
                self.bytes_read.fetch_add(n, Ordering::Relaxed);
                Ok(n)
            }
        }
        impl Seek for CountingReadSeek {
            fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
                self.inner.seek(pos)
            }
        }

        let mut builder = psd_format::PsdBuilder::new(8, 8);
        builder.push_layer(psd_format::LayerSpec::new(
            "Layer",
            0,
            0,
            8,
            8,
            psd_format::PixelData::Rgba8([10, 20, 220, 255].repeat(64)),
        ));
        builder.composite(psd_format::PixelData::Rgba8([30, 180, 90, 255].repeat(64)));
        let mut file = psd_format::PsdFile::from_bytes(&builder.to_bytes().unwrap()).unwrap();
        file.resources.push(psd_format::ImageResource::new(
            psd_format::resources::ids::THUMBNAIL,
            vec![0xAAu8; 3 * 1024 * 1024],
        ));
        let psd_bytes = file.to_bytes().unwrap();
        assert!(psd_bytes.len() > 3 * 1024 * 1024);

        let limits = ProjectLimits {
            raster_bytes: 2 * 1024 * 1024,
            ..ProjectLimits::for_import()
        };
        let bytes_read = Arc::new(AtomicUsize::new(0));
        let reader = CountingReadSeek {
            inner: std::io::Cursor::new(psd_bytes.clone()),
            bytes_read: Arc::clone(&bytes_read),
        };
        let outcome = read_import(
            reader,
            ImportIntent::Open,
            PhotoOpenPolicy::default(),
            Arc::from("huge-thumb.psd"),
            limits,
            photo_limits(),
            &AtomicBool::new(false),
        )
        .expect("native Open must stream seekable PSD without buffering skipped resources");
        let ImportOutcome::Editable(imported) = outcome else {
            panic!("expected editable PSD outcome");
        };
        assert_eq!(imported.source, ImportSource::Psd);
        assert_eq!(imported.project.composition().size, [8, 8]);
        assert!(
            bytes_read.load(Ordering::Relaxed) < 256 * 1024,
            "seekable open must skip 3 MiB thumbnail resource, read {} bytes",
            bytes_read.load(Ordering::Relaxed)
        );

        let backing = layer_core::package::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(psd_bytes))).unwrap();
        let backing_outcome = read_import_backing(
            backing,
            ImportIntent::Open,
            PhotoOpenPolicy::default(),
            Arc::from("huge-thumb.psd"),
            limits,
            photo_limits(),
            &AtomicBool::new(false),
        )
        .expect("backing Open must also stream PSD within budget");
        assert!(matches!(backing_outcome, ImportOutcome::Editable(_)));
    }

    #[test]
    fn read_import_accepts_borrowed_non_send_reader_for_psd() {
        use std::marker::PhantomData;

        struct BorrowedReader<'a> {
            inner: std::io::Cursor<&'a [u8]>,
            _not_send: PhantomData<*const ()>,
        }
        impl Read for BorrowedReader<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                self.inner.read(buf)
            }
        }
        impl Seek for BorrowedReader<'_> {
            fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
                self.inner.seek(pos)
            }
        }

        let mut builder = psd_format::PsdBuilder::new(8, 8);
        builder.push_layer(psd_format::LayerSpec::new(
            "Layer",
            0,
            0,
            8,
            8,
            psd_format::PixelData::Rgba8([10, 20, 220, 255].repeat(64)),
        ));
        let psd_bytes = builder.to_bytes().unwrap();

        let outcome = read_import(
            BorrowedReader {
                inner: std::io::Cursor::new(psd_bytes.as_slice()),
                _not_send: PhantomData,
            },
            ImportIntent::Open,
            PhotoOpenPolicy::default(),
            Arc::from("borrowed.psd"),
            ProjectLimits::for_import(),
            photo_limits(),
            &AtomicBool::new(false),
        )
        .expect("read_import must not require Send or 'static");
        let ImportOutcome::Editable(imported) = outcome else {
            panic!("expected editable PSD outcome");
        };
        assert_eq!(imported.source, ImportSource::Psd);
        assert_eq!(imported.project.composition().size, [8, 8]);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn native_streamed_capy_open_over_reserved_space_refused_before_eof() {
        use layer_core::package::storage_budget::{
            RESERVE_HEADROOM, STORAGE_UNAVAILABLE, StorageBudget, StorageFacts,
        };
        use layer_core::package::spool::SpooledFile;
        use layer_core::tile_io::{RangeReader, ReadCache, ReadCompletion, verify_crc};
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::mpsc;

        struct CountingStream {
            inner: std::io::Cursor<Vec<u8>>,
            bytes_read: Arc<AtomicUsize>,
            hit_eof: Arc<AtomicBool>,
        }
        impl Read for CountingStream {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = self.inner.read(buf)?;
                if n == 0 {
                    self.hit_eof.store(true, Ordering::Relaxed);
                } else {
                    self.bytes_read.fetch_add(n, Ordering::Relaxed);
                }
                Ok(n)
            }
        }
        impl Seek for CountingStream {
            fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
                self.inner.seek(pos)
            }
        }
        struct OpenFile {
            file: std::sync::Mutex<SpooledFile>,
            _closed: mpsc::Sender<()>,
        }
        impl RangeReader for OpenFile {
            fn read(&self, offset: u64, length: usize, crc: Option<u32>, completion: ReadCompletion) {
                let mut bytes = vec![0; length];
                let mut file = self.file.lock().unwrap();
                file.seek(SeekFrom::Start(offset)).unwrap();
                file.read_exact(&mut bytes).unwrap();
                drop(file);
                completion.complete(verify_crc(&bytes, crc).map(|()| bytes.into()));
            }
        }

        let extent = [128u32, 128u32];
        let mut builder = SourceBuilder::new(
            extent,
            SourceInterpretation {
                channels: SourceChannels::Rgba,
                depth: SampleDepth::U8,
                profile: ColorProfile::Builtin(RgbSpace::Srgb),
                profile_assumed: false,
            },
            4 * 1024 * 1024,
        )
        .unwrap();
        let mut state = 0x1234_5678u32;
        let mut row = vec![0u8; (extent[0] * 4) as usize];
        for _ in 0..extent[1] {
            for px in row.as_chunks_mut::<4>().0 {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                px[0] = (state >> 24) as u8;
                px[1] = (state >> 16) as u8;
                px[2] = (state >> 8) as u8;
                px[3] = 255;
            }
            builder.push_row(&row).unwrap();
        }
        let source = builder.finish().unwrap();
        let doc = layer_color::photo_project(
            source,
            layer_core::PhotoMetadata::default(),
            "Streamed".into(),
            SampleDepth::U8,
        )
        .unwrap();
        let capy_bytes = native_bytes(&doc);
        assert!(capy_bytes.len() > 24 * 1024, "fixture too small: {}", capy_bytes.len());

        let dir = std::env::temp_dir().join(format!(
            "capy-open-stream-budget-{}",
            layer_core::PortableId::random()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let chunk_bytes = 4096u64;
        let budget = StorageBudget::default();
        let scope = "vol-native-capy-open".to_string();
        let bytes_read = Arc::new(AtomicUsize::new(0));
        let hit_eof = Arc::new(AtomicBool::new(false));
        let stream = CountingStream {
            inner: std::io::Cursor::new(capy_bytes.clone()),
            bytes_read: Arc::clone(&bytes_read),
            hit_eof: Arc::clone(&hit_eof),
        };
        let err = read_import_input(
            ImportInput { reader: stream, backing: None },
            ImportIntent::Open,
            PhotoOpenPolicy::default(),
            Arc::from("streamed.capy"),
            None,
            ProjectLimits::default(),
            photo_limits(),
            &AtomicBool::new(false),
            None,
            |r, l, c| read_photo_reserved(r, l, c).map(PhotoDecoded::Single),
            |reader, limit, cancel| {
                package_spool_in(
                    reader,
                    &dir,
                    limit,
                    chunk_bytes,
                    budget.clone(),
                    |_| -> Result<StorageFacts, String> {
                        Ok(StorageFacts {
                            scope: scope.clone(),
                            available_bytes: Some(RESERVE_HEADROOM + chunk_bytes),
                            epoch: budget.sample_epoch(),
                        })
                    },
                    cancel,
                )?
                .into_backing()
            },
            |r, n, l, c| layer_psd::import_psd_reader(r, n, l, c),
        )
        .err()
        .expect("streamed .capy open exceeding reserved space must fail");
        assert_eq!(err, STORAGE_UNAVAILABLE);
        assert!(!hit_eof.load(Ordering::Relaxed));
        assert!(
            bytes_read.load(Ordering::Relaxed) < capy_bytes.len(),
            "must refuse before EOF, read {} of {}",
            bytes_read.load(Ordering::Relaxed),
            capy_bytes.len()
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        assert_eq!(budget.removal(&scope).0, chunk_bytes);

        let roomy_budget = StorageBudget::default();
        let roomy_scope = "vol-native-capy-open-ok".to_string();
        let (closing, closed) = mpsc::channel();
        let ok_outcome = read_import_input(
            ImportInput {
                reader: std::io::Cursor::new(capy_bytes.clone()),
                backing: None,
            },
            ImportIntent::Open,
            PhotoOpenPolicy::default(),
            Arc::from("streamed.capy"),
            None,
            ProjectLimits::default(),
            photo_limits(),
            &AtomicBool::new(false),
            None,
            |r, l, c| read_photo_reserved(r, l, c).map(PhotoDecoded::Single),
            |reader, limit, cancel| {
                let file = package_spool_in(
                    reader,
                    &dir,
                    limit,
                    chunk_bytes,
                    roomy_budget.clone(),
                    |_| -> Result<StorageFacts, String> {
                        Ok(StorageFacts {
                            scope: roomy_scope.clone(),
                            available_bytes: Some(
                                RESERVE_HEADROOM + capy_bytes.len() as u64 + chunk_bytes * 2,
                            ),
                            epoch: roomy_budget.sample_epoch(),
                        })
                    },
                    cancel,
                )?;
                let open = OpenFile { file: file.into(), _closed: closing };
                let source = ReadCache::process().source(capy_bytes.len() as u64, Arc::new(open));
                layer_core::package::ImmutableBacking::new(Arc::new(source)).map_err(str::to_owned)
            },
            |r, n, l, c| layer_psd::import_psd_reader(r, n, l, c),
        )
        .expect("streamed .capy within reserved space must open");
        let ImportOutcome::Editable(imported) = ok_outcome else {
            panic!("expected editable .capy outcome");
        };
        #[cfg(unix)]
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        drop(imported);
        assert_eq!(
            closed.recv_timeout(std::time::Duration::from_secs(60)),
            Err(mpsc::RecvTimeoutError::Disconnected),
            "the closed drawing still holds its file"
        );
        assert_eq!(roomy_budget.removal(&roomy_scope).0, capy_bytes.len() as u64);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clip_studio_and_procreate_route_by_magic_and_extension_for_open_drop_and_place() {
        assert!(ImportIntent::is_drawing_path(std::path::Path::new("illustration.clip")));
        assert!(ImportIntent::is_drawing_path(std::path::Path::new("ILLUSTRATION.CLIP")));
        assert!(ImportIntent::is_drawing_path(std::path::Path::new("Sketch.procreate")));
        let zip = layer_psd::procreate::test_support::stored_zip;
        let place = |bytes: Vec<u8>| read_import(std::io::Cursor::new(bytes), ImportIntent::Place, Default::default(), "Drawing".into(),
            Default::default(), photo_limits(), &AtomicBool::new(false)).err();
        assert_eq!(place(layer_psd::procreate::test_support::test_procreate_sample()), None);
        struct Trickle { inner: std::io::Cursor<Vec<u8>>, seekable: bool, cap: usize }
        impl Read for Trickle {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let len = buf.len().min(self.cap);
                self.inner.read(&mut buf[..len])
            }
        }
        impl Seek for Trickle {
            fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
                if self.seekable { self.inner.seek(pos) } else { Err(std::io::ErrorKind::Unsupported.into()) }
            }
        }
        layer_core::temp_files::set_directory(std::env::temp_dir()).unwrap();
        let trickle = |bytes: Vec<u8>, seekable: bool, cap: usize, intent: ImportIntent| read_import(Trickle { inner: std::io::Cursor::new(bytes), seekable, cap }, intent,
            Default::default(), "Drawing".into(), Default::default(), photo_limits(), &AtomicBool::new(false));
        for (seekable, cap) in [true, false].into_iter().flat_map(|seekable| [1, 2, 3, 4, 8].map(|cap| (seekable, cap))) {
            let label = format!("seekable {seekable}, reads of {cap} bytes");
            let sample = layer_psd::procreate::test_support::test_procreate_sample();
            assert!(matches!(trickle(sample.clone(), seekable, cap, ImportIntent::Open), Ok(ImportOutcome::Editable(_))), "{label}");
            assert!(trickle(sample.clone(), seekable, cap, ImportIntent::Place).is_ok(), "{label}");
            let mut batch = ImageImportBatch::new(Default::default(), RgbSpace::Srgb, photo_limits());
            batch.read_candidate(Trickle { inner: std::io::Cursor::new(sample), seekable, cap }, "Sketch", &AtomicBool::new(false)).expect(&label);
            assert_eq!(batch.take_sources(false).unwrap().len(), 1, "{label}");
        }
        for (name, bytes) in [
            ("Drawing.capy", zip(&[("mimetype".into(), layer_core::package::archive::MIMETYPE.to_vec())])),
            ("Painting.kra", zip(&[("mimetype".into(), b"application/x-krita".to_vec()), ("maindoc.xml".into(), b"<DOC/>".to_vec())])),
            ("Notes.zip", zip(&[("notes.txt".into(), b"hello".to_vec())])),
        ] {
            for cap in [1, 3, 8] {
                assert_eq!(trickle(bytes.clone(), false, cap, ImportIntent::Place).err().as_deref(), Some("Choose a supported photo to place"), "{name}, reads of {cap} bytes");
            }
            assert_eq!(place(bytes).as_deref(), Some("Choose a supported photo to place"), "{name}");
        }
        assert_eq!(FileDropTarget::Canvas.intent(Some(&["illustration.clip"])), Ok(ImportIntent::Open));
        assert_eq!(
            FileDropTarget::Layer { id: 1, fraction: 0.5 }.intent(Some(&["illustration.clip"])),
            Err(FileDropRefusal::DrawingOnLayer),
        );
        assert_eq!(ImportSource::identify(b"CSFCHUNK\0\0\0\0", false, ImportIntent::Open), Ok(ImportSource::Psd));
        assert_eq!(ImportSource::identify(b"CSFCHUNK\0\0\0\0", false, ImportIntent::Place), Ok(ImportSource::Psd));
        assert_eq!(FileDropTarget::Canvas.intent_for_kinds(&[DropFileKind::Drawing]), Ok(ImportIntent::Open));
        assert_eq!(FileDropTarget::Canvas.intent_for_kinds(&[DropFileKind::Brush]), Ok(ImportIntent::Brushes { destination: None }));
        assert_eq!(FileDropTarget::Canvas.intent_for_kinds(&[DropFileKind::Image]), Ok(ImportIntent::Place));
    }

    fn tiny_gif(indices: &[u8]) -> Vec<u8> {
        let mut out = b"GIF89a\x01\x00\x01\x00\x91\x00\x00".to_vec();
        out.extend_from_slice(&[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255]);
        for &idx in indices {
            out.extend_from_slice(&[0x21, 0xF9, 0x04, 0x00, 0x0A, 0x00, 0x00, 0x00]);
            out.extend_from_slice(&[0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0]);
            let bits: u16 = 4 | (u16::from(idx) << 3) | (5 << 6);
            out.extend_from_slice(&[2, 2, (bits & 0xFF) as u8, (bits >> 8) as u8, 0]);
        }
        out.push(0x3B);
        out
    }

    #[test]
    fn layered_photo_stack_visibility_stroke_undo_omissions_and_save_slot_cap() {
        use layer_color::photo::{DecodedFrame, DecodedLayeredPhoto, PhotoOmission, read_photo_layers};
        use layer_core::authored::ImportReportKind;

        let en = crate::Localizer::shared(crate::UiLanguage::English);
        let ja = crate::Localizer::shared(crate::UiLanguage::Japanese);
        let policy = PhotoOpenPolicy::default();
        let cancel = AtomicBool::new(false);

        let gif3 = tiny_gif(&[0, 1, 2]);
        let layered = read_photo_layers(std::io::Cursor::new(&gif3), photo_limits(), &cancel).unwrap();
        let doc = policy.photo_layers_project(layered, "my.dance.gif", &en).unwrap();
        let order = doc.scene().order();
        assert_eq!(order.len(), 3);
        assert_eq!(doc.bottom_paper(), None);
        let names: Vec<&str> = order.iter().map(|h| doc.scene().occurrence(*h).unwrap().name.as_ref()).collect();
        assert_eq!(names, vec!["Frame 3", "Frame 2", "Frame 1"]);
        let vis: Vec<bool> = order.iter().map(|h| doc.scene().occurrence(*h).unwrap().visible).collect();
        assert_eq!(vis, vec![false, false, true]);
        let frame1 = order[2];
        assert_eq!(doc.working.occurrence, Some(frame1));
        assert_eq!(doc.working.target, doc.scene().source_target(frame1));
        assert_eq!(doc.working.layer_selection.iter().copied().collect::<Vec<_>>(), vec![frame1]);
        assert_eq!(doc.working.layer_anchor, Some(frame1));
        let report = doc.import_report().expect("animated GIF report");
        assert_eq!(report.source_name, "my.dance.gif");
        assert!(report.is_photo_omission_only());
        assert!(!doc.has_import_notes());
        assert_eq!(report.items.len(), 1);
        assert_eq!(report.items[0].kind, ImportReportKind::AnimationTimingNotKept);
        assert_eq!(report.items[0].occurrence_id, None);
        assert_eq!(report.items[0].layer_name, None);

        let layered_ja = read_photo_layers(std::io::Cursor::new(&gif3), photo_limits(), &cancel).unwrap();
        let doc_ja = policy.photo_layers_project(layered_ja, "dance.gif", &ja).unwrap();
        let ja_names: Vec<&str> = doc_ja.scene().order().iter().map(|h| doc_ja.scene().occurrence(*h).unwrap().name.as_ref()).collect();
        assert_eq!(ja_names, vec!["フレーム 3", "フレーム 2", "フレーム 1"]);

        let mut session = crate::session::test_support::launched(
            crate::UiSession::from_project_localized(
                crate::session::test_support::Recorder {
                    tiled_sources: true,
                    ..Default::default()
                },
                doc.clone(),
                crate::BeginSource::Clean,
                [800, 600],
                crate::Platform::Gtk,
                en.clone(),
            )
            .unwrap(),
        );
        let frame1_before = session.engine().document().scene().paint_source(frame1).unwrap().raster.identity();
        let top_before = session.engine().document().scene().paint_source(order[0]).unwrap().raster.identity();
        for (seq, phase) in [
            (1, layer_engine::PenPhase::Down),
            (2, layer_engine::PenPhase::Move),
            (3, layer_engine::PenPhase::Up),
        ] {
            crate::session::test_support::pen_at(&mut session, seq, phase, [0.5, 0.5]);
        }
        session.frame(50_000_000, 58_000_000).unwrap();
        session.frame(60_000_000, 68_000_000).unwrap();
        assert!(session.engine().can_undo());
        assert_ne!(session.engine().document().scene().paint_source(frame1).unwrap().raster.identity(), frame1_before);
        assert_eq!(session.engine().document().scene().paint_source(order[0]).unwrap().raster.identity(), top_before);
        session.dispatch(crate::UiAction::Invoke { command: crate::CommandId::Undo }).unwrap();
        assert!(!session.engine().can_undo());
        assert_eq!(session.engine().document().scene().paint_source(frame1).unwrap().raster.identity(), frame1_before);

        let reopened = package_roundtrip(&doc);
        assert_eq!(reopened.scene().order().len(), 3);
        let reopened_report = reopened.import_report().expect("report survives save/reopen");
        assert!(reopened_report.is_photo_omission_only());
        assert_eq!(reopened_report.items[0].kind, ImportReportKind::AnimationTimingNotKept);
        let reopened_session = crate::UiSession::from_project_localized(
            crate::session::test_support::Recorder { tiled_sources: true, ..Default::default() },
            reopened,
            crate::BeginSource::Clean,
            [800, 600],
            crate::Platform::Gtk,
            en.clone(),
        )
        .unwrap();
        let reopened_doc = reopened_session.engine().document();
        let reopened_frame1 = reopened_doc.scene().order()[2];
        assert_eq!(reopened_doc.working.occurrence, Some(reopened_frame1));
        assert_eq!(reopened_doc.working.target, reopened_doc.scene().source_target(reopened_frame1));
        assert_eq!(reopened_doc.working.layer_selection.iter().copied().collect::<Vec<_>>(), vec![reopened_frame1]);

        let gif1 = tiny_gif(&[0]);
        let still = read_photo_layers(std::io::Cursor::new(&gif1), photo_limits(), &cancel).unwrap();
        let still_doc = policy.photo_layers_project(still, "still.v1.gif", &en).unwrap();
        assert_eq!(still_doc.scene().order().len(), 1);
        assert_eq!(still_doc.scene().occurrence(still_doc.scene().order()[0]).unwrap().name.as_ref(), "still.v1");
        assert!(still_doc.import_report().is_none());

        let ImportOutcome::Editable(main_gif1) = read_import(
            std::io::Cursor::new(&gif1), ImportIntent::Open, policy, "still.v1.gif".into(),
            ProjectLimits::default(), photo_limits(), &cancel,
        ).unwrap() else { panic!("editable single-frame gif"); };
        let ImportOutcome::Editable(layered_gif1) = read_import_with_layered_decoder(
            std::io::Cursor::new(&gif1), ImportIntent::Open, policy, "still.v1.gif".into(), &en,
            ProjectLimits::default(), photo_limits(), &cancel,
            read_photo_layers,
        ).unwrap() else { panic!("editable single-frame gif via layered route"); };
        assert_eq!(layered_gif1.project.composition().color, main_gif1.project.composition().color);
        assert_eq!(layered_gif1.project.composition().blend, main_gif1.project.composition().blend);
        assert_eq!(layered_gif1.project.scene().order().len(), 1);
        assert_eq!(layered_gif1.project.bottom_paper(), None);
        assert!(layered_gif1.project.import_report().is_none());
        let h_main = main_gif1.project.scene().order()[0];
        let h_layered = layered_gif1.project.scene().order()[0];
        assert_eq!(
            layered_gif1.project.scene().occurrence(h_layered).unwrap().name,
            main_gif1.project.scene().occurrence(h_main).unwrap().name
        );
        let (s_main, s_layered) = (photo_source(&main_gif1.project), photo_source(&layered_gif1.project));
        assert_eq!(s_layered.extent, s_main.extent);
        assert_eq!(s_layered.resolution, s_main.resolution);
        assert_eq!(s_layered.interpretation, s_main.interpretation);
        let digests = |s: &SourceImage| s.tiles.iter().map(|(k, b)| (*k, b.content_digest().unwrap())).collect::<Vec<_>>();
        assert_eq!(digests(s_layered), digests(s_main));

        for (omission, expected) in [
            (PhotoOmission::FirstFrameOnly, ImportReportKind::OnlyFirstFrameImported),
            (PhotoOmission::PrimaryImageOnly, ImportReportKind::OnlyPrimaryImageImported),
        ] {
            let img = source();
            let one = DecodedLayeredPhoto {
                extent: img.extent,
                frames: vec![DecodedFrame { source: img, offset: [0, 0] }],
                metadata: Default::default(),
                omissions: vec![omission],
                reservation: None,
            };
            let one_doc = policy.photo_layers_project(one, "clip.webp", &en).unwrap();
            assert_eq!(one_doc.scene().order().len(), 1);
            assert_eq!(one_doc.scene().occurrence(one_doc.scene().order()[0]).unwrap().name.as_ref(), "clip");
            let one_report = one_doc.import_report().unwrap();
            assert!(one_report.is_photo_omission_only());
            assert_eq!(one_report.items[0].kind, expected);
        }

        let seed = source();
        for (count, omissions) in [
            (0usize, vec![]),
            (1, vec![PhotoOmission::AnimationTimingLost]),
            (2, vec![PhotoOmission::AnimationTimingLost, PhotoOmission::AnimationTimingLost]),
            (2, vec![PhotoOmission::FirstFrameOnly]),
            (2, vec![PhotoOmission::PrimaryImageOnly]),
            (1, vec![PhotoOmission::FirstFrameOnly, PhotoOmission::PrimaryImageOnly]),
        ] {
            let frames = (0..count).map(|_| DecodedFrame { source: seed.clone(), offset: [0, 0] }).collect();
            let bad = DecodedLayeredPhoto { extent: seed.extent, frames, metadata: Default::default(), omissions, reservation: None };
            assert!(policy.photo_layers_project(bad, "bad.gif", &en).is_err(), "invalid ({count}) must fail");
        }

        let blob = Arc::clone(seed.tiles.values().next().unwrap());
        let mut tiles = std::collections::BTreeMap::new();
        for ty in 0..17 {
            for tx in 0..17 {
                tiles.insert([tx, ty], Arc::clone(&blob));
            }
        }
        let big_frame = SourceImage {
            extent: [4097, 4097],
            resolution: None,
            interpretation: seed.interpretation.clone(),
            tiles,
        };
        let over_slots = DecodedLayeredPhoto {
            extent: [4097, 4097],
            frames: (0..504).map(|_| DecodedFrame { source: big_frame.clone(), offset: [0, 0] }).collect(),
            metadata: Default::default(),
            omissions: vec![PhotoOmission::AnimationTimingLost],
            reservation: None,
        };
        assert_eq!(
            policy.photo_layers_project(over_slots, "huge.gif", &en).unwrap_err(),
            layer_core::SAVE_CAPACITY_EXCEEDED
        );
    }

    #[test]
    fn multi_frame_interpretation_resolves_working_space_once_and_rejects_atomically() {
        use layer_color::photo::{DecodedFrame, DecodedLayeredPhoto, PhotoOmission, read_photo_layers};

        let en = crate::Localizer::shared(crate::UiLanguage::English);
        let ask = PhotoOpenPolicy { promote_to_16: true, missing_profile: MissingProfilePolicy::Ask };
        let cancel = AtomicBool::new(false);

        let gif3 = tiny_gif(&[0, 1, 2]);
        let layered = read_photo_layers(std::io::Cursor::new(&gif3), photo_limits(), &cancel).unwrap();
        let doc = ask.photo_layers_project(layered, "untagged.gif", &en).unwrap();
        let storage_id = doc.memory().storage_identity();
        let order_before = doc.scene().order().to_vec();
        let tiles_before: Vec<Arc<layer_core::raster::TileBlob>> = order_before
            .iter()
            .map(|h| Arc::clone(doc.scene().paint_source(*h).unwrap().base.as_ref().unwrap().image.tiles.values().next().unwrap()))
            .collect();
        let mut imported = ImportedDocument::new(doc, ImportSource::Photo);
        assert!(imported.interpretation_required(ask).is_some());
        imported.interpret(ColorProfile::Builtin(RgbSpace::DisplayP3)).unwrap();
        assert!(imported.interpretation_required(ask).is_none());
        let after = &imported.project;
        assert_eq!(after.composition().color.space, RgbSpace::DisplayP3);
        assert_eq!(after.composition().color.depth, SampleDepth::U16);
        assert_eq!(after.revision, 0);
        assert_eq!(after.memory().storage_identity(), storage_id);
        assert_eq!(after.scene().order().len(), 3);
        assert!(after.import_report().is_some_and(|r| r.is_photo_omission_only()));
        assert_eq!(after.working.occurrence, Some(after.scene().order()[2]));
        for (i, h) in after.scene().order().iter().enumerate() {
            assert_eq!(after.scene().occurrence(*h).unwrap().visible, i == 2);
            let img = &after.scene().paint_source(*h).unwrap().base.as_ref().unwrap().image;
            assert_eq!(img.interpretation.profile, ColorProfile::Builtin(RgbSpace::DisplayP3));
            assert!(!img.interpretation.profile_assumed);
            assert!(Arc::ptr_eq(img.tiles.values().next().unwrap(), &tiles_before[i]));
        }

        let mut tagged_srgb = source();
        tagged_srgb.interpretation.profile = ColorProfile::Builtin(RgbSpace::Srgb);
        tagged_srgb.interpretation.profile_assumed = false;
        let untagged_rgb = source();
        let extent = untagged_rgb.extent;
        let mixed = DecodedLayeredPhoto {
            extent,
            frames: vec![
                DecodedFrame { source: untagged_rgb.clone(), offset: [0, 0] },
                DecodedFrame { source: tagged_srgb.clone(), offset: [0, 0] },
            ],
            metadata: Default::default(),
            omissions: vec![PhotoOmission::AnimationTimingLost],
            reservation: None,
        };
        let mut mixed_imported = ImportedDocument::new(
            ask.photo_layers_project(mixed, "mixed.gif", &en).unwrap(),
            ImportSource::Photo,
        );
        let tagged_top_before = Arc::clone(
            mixed_imported.project.scene().paint_source(mixed_imported.project.scene().order()[0]).unwrap().base.as_ref().unwrap().image.storage(),
        );
        assert!(mixed_imported.interpretation_required(ask).is_some());
        mixed_imported.interpret(ColorProfile::Builtin(RgbSpace::DisplayP3)).unwrap();
        assert!(mixed_imported.interpretation_required(ask).is_none());
        assert_eq!(mixed_imported.project.composition().color.space, RgbSpace::ProPhoto);
        let order = mixed_imported.project.scene().order();
        let top_img = &mixed_imported.project.scene().paint_source(order[0]).unwrap().base.as_ref().unwrap().image;
        assert!(Arc::ptr_eq(top_img.storage(), &tagged_top_before));
        assert_eq!(top_img.interpretation.profile, ColorProfile::Builtin(RgbSpace::Srgb));
        let bot_img = &mixed_imported.project.scene().paint_source(order[1]).unwrap().base.as_ref().unwrap().image;
        assert_eq!(bot_img.interpretation.profile, ColorProfile::Builtin(RgbSpace::DisplayP3));
        assert!(!bot_img.interpretation.profile_assumed);

        let mut gray_builder = SourceBuilder::new(
            extent,
            SourceInterpretation { channels: SourceChannels::Gray, depth: SampleDepth::U8, profile: ColorProfile::Builtin(RgbSpace::Srgb), profile_assumed: true },
            1024 * 1024,
        ).unwrap();
        let gray_row = vec![128u8; extent[0] as usize];
        for _ in 0..extent[1] {
            gray_builder.push_row(&gray_row).unwrap();
        }
        let untagged_gray = gray_builder.finish().unwrap();
        let incompat = DecodedLayeredPhoto {
            extent,
            frames: vec![
                DecodedFrame { source: untagged_gray, offset: [0, 0] },
                DecodedFrame { source: untagged_rgb, offset: [0, 0] },
            ],
            metadata: Default::default(),
            omissions: vec![PhotoOmission::AnimationTimingLost],
            reservation: None,
        };
        let mut incompat_imported = ImportedDocument::new(
            ask.photo_layers_project(incompat, "incompat.gif", &en).unwrap(),
            ImportSource::Photo,
        );
        let before_space = incompat_imported.project.composition().color.space;
        let rgb_icc = ColorProfile::Icc(
            layer_color::profile_bytes(&ColorProfile::Builtin(RgbSpace::DisplayP3))
                .unwrap()
                .into(),
        );
        assert!(incompat_imported.interpret(rgb_icc).is_err());
        assert_eq!(incompat_imported.project.composition().color.space, before_space);
        assert!(incompat_imported.interpretation_required(ask).is_some());
    }

    #[test]
    fn layered_tiff_open_place_fallback_and_dng_refusal() {
        use layer_psd::tiff_layered::test_support::{
            test_corrupt_layered_tiff_sample, test_dng_with_isd_sample, test_layered_tiff_sample,
        };
        use std::sync::atomic::{AtomicUsize, Ordering};

        let cancel = AtomicBool::new(false);
        let layered = test_layered_tiff_sample();
        let photo_calls = AtomicUsize::new(0);
        let opened = read_import_with_decoder(
            std::io::Cursor::new(&layered),
            ImportIntent::Open,
            PhotoOpenPolicy::default(),
            Arc::from("Scene.tiff"),
            ProjectLimits::default(),
            photo_limits(),
            &cancel,
            |r, l, c| {
                photo_calls.fetch_add(1, Ordering::Relaxed);
                read_photo_reserved(r, l, c)
            },
        )
        .unwrap();
        let ImportOutcome::Editable(imported) = opened else {
            panic!("expected editable layered TIFF");
        };
        assert_eq!(photo_calls.load(Ordering::Relaxed), 0);
        assert_eq!(imported.source, ImportSource::Psd);
        assert_eq!(imported.project.scene().order().len(), 2);
        assert!(imported.project.import_report().is_some_and(|r| !r.is_clean()));

        let placed = read_import_with_decoder(
            std::io::Cursor::new(&layered),
            ImportIntent::Place,
            PhotoOpenPolicy::default(),
            Arc::from("Scene.tiff"),
            ProjectLimits::default(),
            photo_limits(),
            &cancel,
            |r, l, c| {
                photo_calls.fetch_add(1, Ordering::Relaxed);
                read_photo_reserved(r, l, c)
            },
        )
        .unwrap();
        let ImportOutcome::Editable(placed_doc) = placed else {
            panic!("expected editable placed TIFF");
        };
        assert_eq!(photo_calls.load(Ordering::Relaxed), 1);
        assert_eq!(placed_doc.source, ImportSource::Photo);
        assert_eq!(placed_doc.project.scene().order().len(), 1);

        let corrupt = test_corrupt_layered_tiff_sample();
        let fallback = read_import_with_decoder(
            std::io::Cursor::new(&corrupt),
            ImportIntent::Open,
            PhotoOpenPolicy::default(),
            Arc::from("Corrupt.tiff"),
            ProjectLimits::default(),
            photo_limits(),
            &cancel,
            |r, l, c| {
                photo_calls.fetch_add(1, Ordering::Relaxed);
                read_photo_reserved(r, l, c)
            },
        )
        .unwrap();
        let ImportOutcome::Editable(fallback_doc) = fallback else {
            panic!("expected flat photo fallback");
        };
        assert_eq!(photo_calls.load(Ordering::Relaxed), 2);
        assert_eq!(fallback_doc.source, ImportSource::Photo);
        assert_eq!(fallback_doc.project.scene().order().len(), 1);

        let dng = test_dng_with_isd_sample();
        let err = read_import_with_decoder(
            std::io::Cursor::new(&dng),
            ImportIntent::Open,
            PhotoOpenPolicy::default(),
            Arc::from("Shot.dng"),
            ProjectLimits::default(),
            photo_limits(),
            &cancel,
            read_photo_reserved,
        )
        .err()
        .expect("DNG must be refused as camera raw");
        assert_eq!(err, layer_color::photo::CAMERA_RAW_UNSUPPORTED);
    }

    #[test]
    fn layered_tiff_damaged_channel_falls_back_to_composite() {
        use layer_psd::tiff_layered::test_support::test_damaged_channel_layered_tiff_sample;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let cancel = AtomicBool::new(false);
        for damage_all in [false, true] {
            let damaged = test_damaged_channel_layered_tiff_sample(damage_all);
            let photo_calls = AtomicUsize::new(0);
            let opened = read_import_with_decoder(
                std::io::Cursor::new(&damaged),
                ImportIntent::Open,
                PhotoOpenPolicy::default(),
                Arc::from("Damaged.tiff"),
                ProjectLimits::default(),
                photo_limits(),
                &cancel,
                |r, l, c| {
                    photo_calls.fetch_add(1, Ordering::Relaxed);
                    read_photo_reserved(r, l, c)
                },
            )
            .unwrap();
            let ImportOutcome::Editable(imported) = opened else {
                panic!("expected flat photo fallback on damaged layer channel");
            };
            assert_eq!(photo_calls.load(Ordering::Relaxed), 1);
            assert_eq!(imported.source, ImportSource::Photo);
            assert_eq!(imported.project.scene().order().len(), 1);
        }
    }

    #[test]
    fn layered_tiff_cancel_stops_probe() {
        use layer_psd::tiff_layered::test_support::test_multipage_probe_tiff;
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct CancelAfterChunkReader {
            inner: std::io::Cursor<Vec<u8>>,
            cancel: Arc<AtomicBool>,
            reads_after_cancel: Arc<AtomicUsize>,
        }
        impl Read for CancelAfterChunkReader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.cancel.load(Ordering::Acquire) {
                    self.reads_after_cancel.fetch_add(1, Ordering::Relaxed);
                }
                let n = self.inner.read(buf)?;
                if n >= 4096 {
                    self.cancel.store(true, Ordering::Release);
                }
                Ok(n)
            }
        }
        impl Seek for CancelAfterChunkReader {
            fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
                self.inner.seek(pos)
            }
        }

        let probe_cancel = Arc::new(AtomicBool::new(false));
        let reads_after = Arc::new(AtomicUsize::new(0));
        let reader = CancelAfterChunkReader {
            inner: std::io::Cursor::new(test_multipage_probe_tiff(64)),
            cancel: Arc::clone(&probe_cancel),
            reads_after_cancel: Arc::clone(&reads_after),
        };
        let err = read_import(
            reader,
            ImportIntent::Open,
            PhotoOpenPolicy::default(),
            Arc::from("Pages.tiff"),
            ProjectLimits::default(),
            photo_limits(),
            &probe_cancel,
        )
        .err()
        .expect("cancelled TIFF probe must fail");
        assert!(err.to_ascii_lowercase().contains("cancel"), "{err}");
        assert_eq!(reads_after.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn layered_tiff_over_budget_and_bad_signature_fall_back_to_composite() {
        use layer_psd::tiff_layered::test_support::tiff_from_psd;
        use psd_format::{Compression, LayerSpec, PixelData, PsdBuilder};
        use std::sync::atomic::{AtomicUsize, Ordering};

        let mut builder = PsdBuilder::new(256, 256).compression(Compression::Raw);
        for i in 0..4 {
            builder.push_layer(LayerSpec::new(
                format!("Layer {i}"),
                0,
                0,
                256,
                256,
                PixelData::Rgba8([0, 255, 0, 255].repeat(256 * 256)),
            ));
        }
        let valid_tiff = tiff_from_psd(&builder.to_bytes().unwrap(), true, None, None);
        let cancel = AtomicBool::new(false);
        let tags = layer_color::photo::scan_layered_tiff(&mut std::io::Cursor::new(&valid_tiff), &cancel)
            .unwrap()
            .unwrap();
        let (isd_off, isd_len) = tags.image_source_data;
        let mut bad_sig_tiff = valid_tiff.clone();
        bad_sig_tiff[isd_off as usize] = 0;

        let tight_project = ProjectLimits {
            raster_bytes: isd_len * 2,
            ..ProjectLimits::default()
        };
        for (name, bytes) in [("OverBudget.tiff", valid_tiff), ("BadSig.tiff", bad_sig_tiff)] {
            let photo_calls = AtomicUsize::new(0);
            let opened = read_import_with_decoder(
                std::io::Cursor::new(&bytes),
                ImportIntent::Open,
                PhotoOpenPolicy::default(),
                Arc::from(name),
                tight_project,
                photo_limits(),
                &cancel,
                |r, l, c| {
                    photo_calls.fetch_add(1, Ordering::Relaxed);
                    read_photo_reserved(r, l, c)
                },
            )
            .unwrap_or_else(|e| panic!("{name}: expected flat fallback, got {e}"));
            let ImportOutcome::Editable(imported) = opened else {
                panic!("{name}: expected editable photo fallback");
            };
            assert_eq!(photo_calls.load(Ordering::Relaxed), 1, "{name}");
            assert_eq!(imported.source, ImportSource::Photo, "{name}");
            assert_eq!(imported.project.composition().size, [256, 256], "{name}");
            assert_eq!(imported.project.scene().order().len(), 1, "{name}");
        }
    }

    #[test]
    fn svg_open_drop_gallery_report_and_paste_follow_shared_import_policy() {
        use std::io::Write;
        let cancel = AtomicBool::new(false);
        let svg = br##"<?xml version="1.0" encoding="UTF-8"?>
        <svg xmlns="http://www.w3.org/2000/svg" width="240" height="160">
          <defs>
            <filter id="blur"><feGaussianBlur stdDeviation="2"/></filter>
          </defs>
          <rect id="card" x="10" y="10" width="120" height="80" fill="#336699"/>
          <circle id="glow" cx="180" cy="80" r="30" fill="#ff5500" filter="url(#blur)"/>
        </svg>"##;

        let opened = read_import(
            std::io::Cursor::new(svg.as_slice()),
            ImportIntent::Open,
            PhotoOpenPolicy::default(),
            Arc::from("poster.svg"),
            ProjectLimits::for_import(),
            photo_limits(),
            &cancel,
        )
        .unwrap();
        let ImportOutcome::Editable(imported) = opened else {
            panic!("expected editable SVG drawing");
        };
        assert_eq!(imported.source, ImportSource::Svg);
        assert_eq!(imported.psd_source_name.as_deref(), Some("poster.svg"));
        assert_eq!(imported.source.adoption_location(Some(DocumentLocation { uri: "file:///a.svg".into(), name: "a.svg".into() })), None);
        assert_eq!(imported.project.composition().size, [240, 160]);
        assert!(imported.project.artwork.vectors.iter().count() >= 1);
        assert_eq!(imported.project.artwork.objects.iter().count(), 1);
        let report = imported.project.import_report().expect("filter produces report");
        for lang in [crate::UiLanguage::English, crate::UiLanguage::Japanese, crate::UiLanguage::German] {
            let loc = crate::Localizer::shared(lang);
            let view = crate::import_report::build_import_report_view(
                &imported.project,
                report,
                &crate::import_report::ImportReportState::default(),
                false,
                &loc,
            );
            assert!(!view.sections.is_empty());
            assert!(!view.has_saved_image_actions);
            assert!(view.subtitle.contains("poster.svg"));
        }

        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(svg).unwrap();
        let svgz = gz.finish().unwrap();
        let opened_gz = read_import(
            std::io::Cursor::new(&svgz),
            ImportIntent::Open,
            PhotoOpenPolicy::default(),
            Arc::from("poster.svgz"),
            ProjectLimits::for_import(),
            photo_limits(),
            &cancel,
        )
        .unwrap();
        assert!(matches!(opened_gz, ImportOutcome::Editable(d) if d.source == ImportSource::Svg));

        assert!(ImportIntent::is_drawing_path(std::path::Path::new("art.svg")));
        assert!(ImportIntent::is_drawing_path(std::path::Path::new("art.svgz")));
        assert_eq!(
            FileDropTarget::Canvas.intent(Some(&["art.svg"])),
            Ok(ImportIntent::Open)
        );
        assert_eq!(
            FileDropTarget::Gallery.intent(Some(&["a.svg", "b.svgz"])),
            Ok(ImportIntent::Open)
        );
        assert_eq!(
            crate::gallery::classify_import_file_kind("art.svg", b""),
            crate::GalleryImportFileKind::Svg
        );
        assert_eq!(
            crate::gallery::classify_import_file_kind("mystery", svg),
            crate::GalleryImportFileKind::Svg
        );
        assert_eq!(
            crate::gallery::listed_import_kind("art.svgz"),
            Some(crate::GalleryImportFileKind::Svg)
        );

        let en = crate::Localizer::shared(crate::UiLanguage::English);
        let bomb = br#"<!DOCTYPE svg [<!ENTITY a "xxxxxxxxxx"><!ENTITY b "&a;&a;">]><svg xmlns="http://www.w3.org/2000/svg">&b;</svg>"#;
        let err = read_import(
            std::io::Cursor::new(bomb.as_slice()),
            ImportIntent::Open,
            PhotoOpenPolicy::default(),
            Arc::from("bomb.svg"),
            ProjectLimits::for_import(),
            photo_limits(),
            &cancel,
        )
        .err()
        .expect("entity bomb must fail cleanly");
        assert_eq!(err, crate::PSD_ERROR_TOO_LARGE);
        assert!(!crate::localize_psd_error(err, &en).is_empty());
    }
}
