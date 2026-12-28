use crate::{
    adjustments::{rgb_descriptor, serialize_adjustment_or_fill, solid_color_rgba},
    export_report::{
        ExportChangeItem, ExportChangeKind, ExportReport, PSD_MAX_EXTRA_CHANNELS,
        PSD_MAX_FILE_BYTES, PsdBakeKey, PsdBakeRequest, PsdExportAnalysis, PsdExportError,
        PsdNode, PsdVectorPart,
    },
    text::export::{TypeLayer, TypeOutline},
};
use layer_color::photo::{DeliveryMetadata, ExportMetadata};
use layer_core::{
    Artwork, ImageResolution, LayerBlend, MemoryBudget, MemoryReservation, Occurrence,
    OccurrenceContent, OccurrenceHandle, Point, ResolutionUnit, RulerGeometry, SceneIndex,
    SceneView,
    color::{
        ColorProfile, RgbSpace, SampleDepth, f16,
        source::{SourceChannels, SourceImage},
    },
    raster::{RasterPlane, TILE_SIZE, TileBlob},
};
use psd_format::{
    BlendMode, ChannelData, ColorMode, Compression, GlobalLayerMask, Header, ImageData,
    ImageResource, LayerFlags, LayerInfo, LayerInfoPlacement, LayerMask, LayerRecord, MaskData,
    PsdFile, Rect, ResolutionInfo, TaggedBlock, Version, VersionedDescriptor,
    channel_resources::{DisplayInfo, pascal_names},
    compression::{PlaneLayout, ZlibEncoder, packbits, predict},
    descriptor::{Descriptor, Id, Value as DescriptorValue},
    guides::{GuideV1, header_v1},
    hdr,
    layer::{CHANNEL_TRANSPARENCY, CHANNEL_USER_MASK},
    resources::{encode_legacy_name, ids as res_ids, version_info_resource},
    tagged,
    text::{TypeText, write_global_text, write_type_layer},
    tiff::layered::alpha_identifiers,
    unicode_names,
};
use std::{
    collections::BTreeMap,
    io::{self, Cursor, Seek, SeekFrom, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

const BAND_SCRATCH_BYTES: usize = 16 * 1024 * 1024;
const WRITE_CANCEL_CHUNK: usize = 64 * 1024;

#[derive(Clone, Debug)]
pub struct BakedLayerPixels {
    pub image: Arc<SourceImage>,
    pub origin: [i64; 2],
}

/// Renders the saved image and each [`PsdBakeRequest`] of the analysis when the export is about to
/// write it; the export releases each one before asking for the next.
pub trait PsdBaker {
    fn composite(&mut self) -> Result<Arc<SourceImage>, PsdExportError>;
    fn bake(&mut self, request: &PsdBakeRequest) -> Result<BakedLayerPixels, PsdExportError>;
}

#[derive(Clone, Debug, Default)]
pub struct PsdExportOptions {
    pub metadata_policy: ExportMetadata,
    pub force_psb: bool,
    pub memory_budget: Option<MemoryBudget>,
}

struct CancellableWriter<'a, W> {
    inner: &'a mut W,
    cancelled: &'a AtomicBool,
}

impl<W: Write> Write for CancellableWriter<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(io::Error::other("PSD export cancelled"));
        }
        let end = buf.len().min(WRITE_CANCEL_CHUNK);
        self.inner.write(&buf[..end])
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(io::Error::other("PSD export cancelled"));
        }
        self.inner.flush()
    }
}

impl<W: Seek> Seek for CancellableWriter<'_, W> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(io::Error::other("PSD export cancelled"));
        }
        self.inner.seek(pos)
    }
}

struct MemoryTracker {
    reservation: Option<MemoryReservation>,
    committed: u64,
    scratch: u64,
}

impl MemoryTracker {
    fn new(budget: &MemoryBudget) -> Result<Self, PsdExportError> {
        let reservation = budget
            .admit_import(0)
            .ok_or(PsdExportError::MemoryBudgetExceeded)?;
        Ok(Self {
            reservation: Some(reservation),
            committed: 0,
            scratch: 0,
        })
    }

    fn sync(&self) -> Result<(), PsdExportError> {
        let total = self.committed.saturating_add(self.scratch);
        if let Some(res) = &self.reservation
            && !res.resize(total)
        {
            return Err(PsdExportError::MemoryBudgetExceeded);
        }
        Ok(())
    }

    fn set_scratch(&mut self, bytes: u64) -> Result<(), PsdExportError> {
        self.scratch = bytes;
        self.sync()
    }

    fn add_committed(&mut self, bytes: u64) -> Result<(), PsdExportError> {
        self.committed = self.committed.saturating_add(bytes);
        self.sync()
    }

    fn release(&mut self, bytes: u64) -> Result<(), PsdExportError> {
        self.committed = self.committed.saturating_sub(bytes);
        self.sync()
    }

    fn release_to(&mut self, committed: u64) -> Result<(), PsdExportError> {
        self.committed = committed.min(self.committed);
        self.sync()
    }
}

fn try_alloc_zeroed(len: usize) -> Result<Vec<u8>, PsdExportError> {
    let mut v = Vec::new();
    v.try_reserve_exact(len)
        .map_err(|_| PsdExportError::MemoryBudgetExceeded)?;
    v.resize(len, 0);
    Ok(v)
}

fn band_rows_for(width: usize, channels: usize, psd_bps: usize) -> usize {
    let row_bytes = width
        .saturating_mul(channels)
        .saturating_mul(psd_bps)
        .max(1);
    (BAND_SCRATCH_BYTES / row_bytes).clamp(1, TILE_SIZE as usize)
}

enum ChannelStreamState {
    Rle {
        counts: Vec<u8>,
        payload: Vec<u8>,
    },
    Zip {
        encoder: ZlibEncoder,
        predict: bool,
    },
    Raw {
        data: Vec<u8>,
    },
}

struct StreamingChannelEncoder {
    compression: Compression,
    state: ChannelStreamState,
}

impl StreamingChannelEncoder {
    fn new(
        compression: Compression,
        total_rows: usize,
        version: Version,
        tracker: &mut MemoryTracker,
    ) -> Result<Self, PsdExportError> {
        let state = match compression {
            Compression::Rle => {
                let count_width = if version.is_psb() { 4usize } else { 2usize };
                let count_bytes = total_rows
                    .checked_mul(count_width)
                    .ok_or_else(|| PsdExportError::InvalidArtwork("row count overflow".into()))?;
                tracker.add_committed(count_bytes as u64)?;
                let mut counts = Vec::new();
                counts
                    .try_reserve_exact(count_bytes)
                    .map_err(|_| PsdExportError::MemoryBudgetExceeded)?;
                ChannelStreamState::Rle {
                    counts,
                    payload: Vec::new(),
                }
            }
            Compression::ZipPrediction => ChannelStreamState::Zip {
                encoder: ZlibEncoder::new(),
                predict: true,
            },
            Compression::Zip => ChannelStreamState::Zip {
                encoder: ZlibEncoder::new(),
                predict: false,
            },
            _ => ChannelStreamState::Raw { data: Vec::new() },
        };
        Ok(Self { compression, state })
    }

    #[allow(clippy::too_many_arguments)]
    fn push_band(
        &mut self,
        band: &mut [u8],
        width: usize,
        rows: usize,
        psd_depth: u16,
        version: Version,
        tracker: &mut MemoryTracker,
        cancelled: &AtomicBool,
    ) -> Result<(), PsdExportError> {
        let row_bytes = width * (psd_depth / 8) as usize;
        match &mut self.state {
            ChannelStreamState::Rle { counts, payload } => {
                let before = payload.len();
                for (r, row) in band.chunks_exact(row_bytes).take(rows).enumerate() {
                    if r.is_multiple_of(64) {
                        check_cancelled(cancelled)?;
                    }
                    let start = payload.len();
                    packbits::encode(row, payload);
                    let len = payload.len() - start;
                    if version.is_psb() {
                        let len_u32 = u32::try_from(len)
                            .map_err(|_| PsdExportError::InvalidArtwork("RLE row overflow".into()))?;
                        counts.extend_from_slice(&len_u32.to_be_bytes());
                    } else {
                        let len_u16 =
                            u16::try_from(len).map_err(|_| PsdExportError::ExceedsPsdLimit)?;
                        counts.extend_from_slice(&len_u16.to_be_bytes());
                    }
                }
                let added = (payload.len() - before) as u64;
                tracker.add_committed(added)?;
            }
            ChannelStreamState::Zip {
                encoder,
                predict: use_predict,
            } => {
                if *use_predict {
                    let layout = PlaneLayout {
                        planes: 1,
                        width,
                        height: rows,
                        depth: psd_depth,
                        version,
                    };
                    predict(band, &layout)?;
                }
                check_cancelled(cancelled)?;
                encoder.write_all(band)?;
            }
            ChannelStreamState::Raw { data } => {
                data.try_reserve(band.len())
                    .map_err(|_| PsdExportError::MemoryBudgetExceeded)?;
                data.extend_from_slice(band);
                let added = band.len() as u64;
                tracker.add_committed(added)?;
            }
        }
        Ok(())
    }

    fn finish_bytes(
        self,
        tracker: &mut MemoryTracker,
    ) -> Result<(Vec<u8>, Option<Vec<u8>>), PsdExportError> {
        match self.state {
            ChannelStreamState::Rle { counts, payload } => Ok((payload, Some(counts))),
            ChannelStreamState::Zip { encoder, .. } => {
                let data = encoder.finish()?;
                tracker.add_committed(data.len() as u64)?;
                Ok((data, None))
            }
            ChannelStreamState::Raw { data } => Ok((data, None)),
        }
    }

    fn finish(self, id: i16, tracker: &mut MemoryTracker) -> Result<ChannelData, PsdExportError> {
        let compression = self.compression;
        let (payload, counts) = self.finish_bytes(tracker)?;
        let data = match counts {
            Some(mut counts) => {
                counts
                    .try_reserve_exact(payload.len())
                    .map_err(|_| PsdExportError::MemoryBudgetExceeded)?;
                counts.extend_from_slice(&payload);
                counts
            }
            None => payload,
        };
        Ok(ChannelData {
            id,
            compression: Some(compression),
            data,
            stored: None,
        })
    }
}

pub fn export_psd_bytes(
    artwork: &Artwork,
    analysis: &PsdExportAnalysis,
    baker: &mut dyn PsdBaker,
    options: &PsdExportOptions,
    cancelled: &AtomicBool,
) -> Result<(Vec<u8>, ExportReport), PsdExportError> {
    let mut cursor = Cursor::new(Vec::new());
    let report = export_psd_to_writer(artwork, analysis, baker, options, cancelled, &mut cursor)?;
    Ok((cursor.into_inner(), report))
}

pub fn export_psd_to_writer<W: Write + Seek>(
    artwork: &Artwork,
    analysis: &PsdExportAnalysis,
    baker: &mut dyn PsdBaker,
    options: &PsdExportOptions,
    cancelled: &AtomicBool,
    writer: &mut W,
) -> Result<ExportReport, PsdExportError> {
    check_cancelled(cancelled)?;
    let index = Arc::new(SceneIndex::build(artwork).map_err(PsdExportError::InvalidArtwork)?);
    let scene = SceneView::new(artwork, &index);
    let comp = scene.composition();
    let canvas_w = comp.size[0];
    let canvas_h = comp.size[1];

    let psd_depth: u16 = match comp.color.depth {
        SampleDepth::U8 => 8,
        SampleDepth::U16 => 16,
        SampleDepth::F16 | SampleDepth::F32 => 32,
    };
    let compression = match psd_depth {
        8 => Compression::Rle,
        _ => Compression::ZipPrediction,
    };
    let version = if analysis.report.use_psb || options.force_psb {
        Version::Psb
    } else {
        Version::Psd
    };

    let mut report = analysis.report.clone();
    if options.force_psb && !report.use_psb {
        report.use_psb = true;
        if !report
            .items
            .iter()
            .any(|i| i.kind == ExportChangeKind::LargeDocumentPsb)
        {
            report.items.push(ExportChangeItem {
                kind: ExportChangeKind::LargeDocumentPsb,
                layer_id: None,
                layer_name: None,
            });
        }
    }

    let budget = options
        .memory_budget
        .clone()
        .unwrap_or_else(MemoryBudget::process);
    let mut tracker = MemoryTracker::new(&budget)?;

    let mut ctx = ExportCtx {
        artwork,
        scene,
        baker,
        requests: analysis.bakes.iter().map(|request| (request.key, request)).collect(),
        doc_space: comp.color.space,
        doc_depth: comp.color.depth,
        psd_depth,
        compression,
        version,
        canvas_w,
        canvas_h,
        next_layer_id: 1,
        records: Vec::new(),
        layers: Vec::new(),
        texts: Vec::new(),
        cancelled,
        tracker: &mut tracker,
    };

    ctx.emit_nodes(&analysis.nodes)?;
    let records = std::mem::take(&mut ctx.records);
    let has_layers = !records.is_empty();

    let composite = ctx.bake(PsdBakeKey::Composite)?;
    let MergedOutput {
        image_data,
        has_alpha,
        selection_names,
    } = encode_merged_image_data(
        artwork,
        &composite.image,
        &analysis.selections,
        canvas_w,
        canvas_h,
        psd_depth,
        compression,
        version,
        ctx.tracker,
        cancelled,
    )?;
    let composite_bytes = resident_bytes(&composite);
    drop(composite);
    ctx.tracker.release(composite_bytes)?;

    let total_channels = 3usize + usize::from(has_alpha) + selection_names.len();
    let header = Header {
        version,
        reserved: [0; 6],
        channels: u16::try_from(total_channels)
            .map_err(|_| PsdExportError::InvalidArtwork("too many channels".into()))?,
        height: canvas_h,
        width: canvas_w,
        depth: psd_depth,
        color_mode: ColorMode::Rgb,
    };

    let mut resources = Vec::new();
    let resolution = comp
        .resolution
        .map(resolution_info_from_capy)
        .unwrap_or_else(|| ResolutionInfo::from_dpi(72.0));
    resources.push(ImageResource::new(
        res_ids::RESOLUTION_INFO,
        resolution.to_bytes(),
    ));

    let icc_bytes = layer_color::profile_bytes(&ColorProfile::Builtin(comp.color.space))
        .map_err(PsdExportError::ColorProfile)?;
    resources.push(ImageResource::new(res_ids::ICC_PROFILE, icc_bytes));

    if let Some(guides_bytes) = encode_guides(artwork) {
        resources.push(ImageResource::new(res_ids::GUIDES, guides_bytes));
    }

    if !selection_names.is_empty() {
        let names: Vec<&str> = has_alpha
            .then_some("Transparency")
            .into_iter()
            .chain(selection_names.iter().map(String::as_str))
            .collect();
        resources.push(ImageResource::new(
            res_ids::ALPHA_NAMES,
            pascal_names(names.iter().copied()),
        ));
        resources.push(ImageResource::new(
            res_ids::UNICODE_ALPHA_NAMES,
            unicode_names::write(names.iter().copied()),
        ));
        resources.push(ImageResource::new(
            1053,
            alpha_identifiers(has_alpha, selection_names.len()),
        ));
        let mut display = Vec::with_capacity(4 + names.len() * 13);
        display.extend_from_slice(&1u32.to_be_bytes());
        if has_alpha {
            display.extend_from_slice(
                &DisplayInfo {
                    space: 0,
                    components: [65535, 0, 0, 0],
                    opacity: 50,
                    kind: 1,
                }
                .to_bytes(),
            );
        }
        for _ in &selection_names {
            display.extend_from_slice(
                &DisplayInfo {
                    space: 0,
                    components: [65535, 0, 0, 0],
                    opacity: 50,
                    kind: 0,
                }
                .to_bytes(),
            );
        }
        resources.push(ImageResource::new(1077, display));
    }

    let delivery = DeliveryMetadata {
        resolution: comp.resolution,
        photo: artwork.metadata.as_ref().clone(),
        policy: options.metadata_policy,
    };
    let blocks = delivery
        .delivery_blocks([canvas_w, canvas_h])
        .map_err(PsdExportError::Metadata)?;
    if let Some(exif) = blocks.exif {
        resources.push(ImageResource::new(res_ids::EXIF, exif));
    }
    if let Some(xmp) = blocks.xmp {
        resources.push(ImageResource::new(res_ids::XMP, xmp));
    }

    resources.push(version_info_resource(true));

    let mut global_blocks = Vec::new();
    if has_layers && has_alpha && psd_depth == 16 {
        global_blocks.push(global_block(version, *b"Mt16", &[]));
    } else if has_layers && has_alpha && psd_depth == 32 {
        global_blocks.push(global_block(version, *b"Mt32", &[]));
    }

    let placement_index = global_blocks.len();
    let placement = match (has_layers, psd_depth) {
        (true, 16) => LayerInfoPlacement::GlobalBlock {
            index: placement_index,
            signature: block_signature(version, *b"Lr16"),
            key: *b"Lr16",
            padding: None,
        },
        (true, 32) => LayerInfoPlacement::GlobalBlock {
            index: placement_index,
            signature: block_signature(version, *b"Lr32"),
            key: *b"Lr32",
            padding: None,
        },
        _ => LayerInfoPlacement::Section,
    };
    if let Some(texts) = write_global_text(&ctx.texts) {
        global_blocks.push(global_block(version, *b"Txt2", &texts));
    }

    let layer_info_align = match placement {
        LayerInfoPlacement::GlobalBlock { .. } => 1,
        _ => 4,
    };
    let layer_info = has_layers.then_some(LayerInfo {
        merged_alpha: has_alpha,
        layers: records,
        padding: None,
    });

    let file = PsdFile {
        header,
        color_mode_data: hdr::color_mode_data_for_depth(psd_depth),
        resources,
        layer_info,
        layer_info_placement: placement,
        global_layer_mask: has_layers.then(GlobalLayerMask::photoshop_default),
        global_blocks,
        layer_mask_trailing: Vec::new(),
        image_data,
        write_as_psb: false,
    };
    check_psd_limits(version, [canvas_w, canvas_h], 0)?;
    check_cancelled(cancelled)?;

    let committed = ctx.tracker.committed;
    let mut failure = None;
    let start = writer.stream_position()?;
    let mut cw = CancellableWriter {
        inner: &mut *writer,
        cancelled,
    };
    let written = file.write_streaming_to(&mut cw, layer_info_align, &mut |index, record| {
        ctx.tracker
            .release_to(committed)
            .and_then(|()| ctx.fill_layer(index, record))
            .map_err(|error| {
                failure = Some(error);
                psd_format::PsdError::Unsupported("PSD layer".into())
            })
    });
    if let Some(error) = failure {
        return Err(error);
    }
    if cancelled.load(Ordering::Relaxed) {
        return Err(PsdExportError::Cancelled);
    }
    match written {
        Err(error) if !version.is_psb() && is_limit_exceeded(&error) => {
            Err(PsdExportError::ExceedsPsdLimit)
        }
        Err(error) => Err(PsdExportError::Io(error)),
        Ok(()) => {
            let len = writer.stream_position()?.saturating_sub(start);
            check_psd_limits(version, [canvas_w, canvas_h], len).map(|()| report)
        }
    }
}

pub(crate) fn check_psd_limits(
    version: Version,
    [width, height]: [u32; 2],
    len: u64,
) -> Result<(), PsdExportError> {
    if version.is_psb()
        || (width <= crate::PSD_MAX_DIMENSION
            && height <= crate::PSD_MAX_DIMENSION
            && len <= PSD_MAX_FILE_BYTES)
    {
        Ok(())
    } else {
        Err(PsdExportError::ExceedsPsdLimit)
    }
}

fn is_limit_exceeded(error: &io::Error) -> bool {
    error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<psd_format::PsdError>())
        .is_some_and(|inner| matches!(inner, psd_format::PsdError::LimitExceeded(_)))
}

fn block_signature(version: Version, key: [u8; 4]) -> [u8; 4] {
    if version.is_psb() && tagged::uses_long_length(version, &key) {
        *b"8B64"
    } else {
        *b"8BIM"
    }
}

fn global_block(version: Version, key: [u8; 4], data: &[u8]) -> TaggedBlock {
    let mut tb = TaggedBlock::new(key, data.to_vec());
    tb.signature = block_signature(version, key);
    let pad = (4 - data.len() % 4) % 4;
    tb.padding = Some(vec![0; pad]);
    tb
}

fn decode_tile_blob(blob: &TileBlob) -> Result<Vec<u8>, PsdExportError> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        blob.decode_on_worker()
            .map_err(PsdExportError::InvalidArtwork)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let compressed = blob
            .ready_compressed()
            .map_err(PsdExportError::InvalidArtwork)?
            .ok_or_else(|| {
                PsdExportError::InvalidArtwork("tile bytes were not supplied to worker".into())
            })?;
        blob.decode_bytes_on_worker(&compressed)
            .map_err(PsdExportError::InvalidArtwork)
    }
}

fn resident_bytes(baked: &BakedLayerPixels) -> u64 {
    baked.image.resident_bytes() as u64
}

fn check_cancelled(cancelled: &AtomicBool) -> Result<(), PsdExportError> {
    if cancelled.load(Ordering::Relaxed) {
        Err(PsdExportError::Cancelled)
    } else {
        Ok(())
    }
}

struct ExportCtx<'a> {
    artwork: &'a Artwork,
    scene: SceneView<'a>,
    baker: &'a mut dyn PsdBaker,
    requests: BTreeMap<PsdBakeKey, &'a PsdBakeRequest>,
    doc_space: RgbSpace,
    doc_depth: SampleDepth,
    psd_depth: u16,
    compression: Compression,
    version: Version,
    canvas_w: u32,
    canvas_h: u32,
    next_layer_id: u32,
    records: Vec<LayerRecord>,
    layers: Vec<PlannedLayer>,
    texts: Vec<TypeText>,
    cancelled: &'a AtomicBool,
    tracker: &'a mut MemoryTracker,
}

impl ExportCtx<'_> {
    fn alloc_layer_id(&mut self) -> u32 {
        let id = self.next_layer_id;
        self.next_layer_id = self.next_layer_id.saturating_add(1);
        id
    }

    fn emit_nodes(&mut self, nodes: &[PsdNode]) -> Result<(), PsdExportError> {
        for node in nodes {
            check_cancelled(self.cancelled)?;
            self.emit_node(node)?;
        }
        Ok(())
    }

    fn emit_node(&mut self, node: &PsdNode) -> Result<(), PsdExportError> {
        match node {
            PsdNode::DirectPaint {
                occurrence,
                clipping,
                isolated_inner,
            } => self.emit_direct_paint(*occurrence, *clipping, *isolated_inner),
            PsdNode::BakedLayer {
                occurrence,
                bake_key,
                clipping,
                isolated_inner,
                mask_merged,
                type_layer,
            } => self.emit_baked_layer(
                *occurrence,
                *bake_key,
                *clipping,
                *isolated_inner,
                *mask_merged,
                type_layer.as_deref(),
            ),
            PsdNode::VectorGroup {
                occurrence,
                parts,
                clipping,
                isolated_inner,
            } => self.emit_vector_group(*occurrence, parts, *clipping, *isolated_inner),
            PsdNode::Adjustment {
                occurrence,
                clipping,
            } => self.emit_adjustment(*occurrence, *clipping),
            PsdNode::SolidFill {
                occurrence,
                clipping,
            } => self.emit_solid_fill(*occurrence, *clipping),
            PsdNode::GradientFill {
                occurrence,
                bake_key,
                clipping,
            } => self.emit_gradient_fill(*occurrence, *bake_key, *clipping),
            PsdNode::Group {
                occurrence,
                children,
                clipping,
                isolated_inner,
            } => self.emit_group(*occurrence, children, *clipping, *isolated_inner),
            PsdNode::AttachedGroup {
                owner,
                children,
                clipping,
            } => self.emit_attached_group(*owner, children, *clipping),
            PsdNode::MergedFilterResult {
                occurrence,
                bake_key,
                visible,
            } => self.emit_merged_filter_result(*occurrence, *bake_key, *visible),
            PsdNode::OriginalGroup {
                name,
                children,
                visible,
            } => self.emit_original_group(name, children, *visible),
        }
    }

    fn occurrence(&self, h: OccurrenceHandle) -> Result<&Occurrence, PsdExportError> {
        self.scene
            .occurrence(h)
            .ok_or_else(|| PsdExportError::InvalidArtwork("missing occurrence".into()))
    }

    fn plan_layer(
        &mut self,
        mut rec: LayerRecord,
        pixels: LayerPixels,
        mask_of: Option<OccurrenceHandle>,
    ) -> Result<(), PsdExportError> {
        rec.channels = empty_rgba_channels();
        let mask = match mask_of {
            Some(h) => self.occurrence(h)?.mask.as_ref().map(|mask_use| (h, mask_flags(mask_use))),
            None => None,
        };
        if let Some((_, flags)) = mask {
            rec.mask = MaskData::Mask(LayerMask::new(Rect::default(), 0, flags));
            rec.channels.push(empty_channel(CHANNEL_USER_MASK));
        }
        self.records.push(rec);
        self.layers.push(PlannedLayer { pixels, mask });
        Ok(())
    }

    fn fill_layer(&mut self, index: usize, rec: &mut LayerRecord) -> Result<(), PsdExportError> {
        check_cancelled(self.cancelled)?;
        let PlannedLayer { pixels, mask } = *self
            .layers
            .get(index)
            .ok_or_else(|| PsdExportError::InvalidArtwork("unplanned PSD layer".into()))?;
        let (rect, mut channels) = match pixels {
            LayerPixels::Empty => (rec.rect, empty_rgba_channels()),
            LayerPixels::Paint(h) => self.encode_paint(h)?,
            LayerPixels::Baked { key, trim_transparent } => {
                let baked = self.bake(key)?;
                encode_source_image_layer(
                    &baked.image,
                    baked.origin,
                    self.psd_depth,
                    self.compression,
                    self.version,
                    trim_transparent,
                    self.tracker,
                    self.cancelled,
                )?
            }
            LayerPixels::SolidFill(rgba) => encode_solid_fill_channels(
                self.canvas_w,
                self.canvas_h,
                rgba,
                self.doc_space,
                self.psd_depth,
                self.compression,
                self.version,
                self.tracker,
                self.cancelled,
            )?,
        };
        rec.rect = rect;
        if let Some((h, flags)) = mask {
            let (mask_rect, channel, default_byte) = self.encode_mask(h)?;
            rec.mask = MaskData::Mask(LayerMask::new(mask_rect, default_byte, flags));
            channels.push(channel);
        }
        rec.channels = channels;
        Ok(())
    }

    fn encode_paint(&mut self, h: OccurrenceHandle) -> Result<(Rect, Vec<ChannelData>), PsdExportError> {
        let OccurrenceContent::Paint(ph) = self.occurrence(h)?.content else {
            return Err(PsdExportError::InvalidArtwork(
                "expected paint source".into(),
            ));
        };
        let paint = self
            .artwork
            .paint
            .get(ph)
            .ok_or_else(|| PsdExportError::InvalidArtwork("missing paint".into()))?;
        let data = paint
            .raster
            .try_data()
            .and_then(Result::ok)
            .ok_or(PsdExportError::MissingBake)?;
        encode_paint_tiles(
            data.as_ref(),
            paint.domain,
            self.doc_depth,
            self.psd_depth,
            self.scene.layer_origin(Some(h)),
            self.compression,
            self.version,
            self.tracker,
            self.cancelled,
        )
    }

    fn bake(&mut self, key: PsdBakeKey) -> Result<BakedLayerPixels, PsdExportError> {
        let baked = match key {
            PsdBakeKey::Composite => self
                .baker
                .composite()
                .map(|image| BakedLayerPixels { image, origin: [0, 0] }),
            other => {
                let request = *self.requests.get(&other).ok_or(PsdExportError::MissingBake)?;
                self.baker.bake(request)
            }
        }?;
        self.tracker.add_committed(resident_bytes(&baked))?;
        Ok(baked)
    }

    fn encode_mask(&mut self, h: OccurrenceHandle) -> Result<(Rect, ChannelData, u8), PsdExportError> {
        let mask_use = self
            .occurrence(h)?
            .mask
            .clone()
            .ok_or_else(|| PsdExportError::InvalidArtwork("missing layer mask".into()))?;
        let mask_key = PsdBakeKey::Mask(mask_use.source);
        let baked = self.requests.contains_key(&mask_key).then(|| self.bake(mask_key)).transpose()?;
        let cov = self
            .artwork
            .coverage
            .get(mask_use.source)
            .ok_or_else(|| PsdExportError::InvalidArtwork("missing coverage source".into()))?;
        encode_mask_channel(
            &mask_use,
            cov,
            baked.as_ref(),
            self.scene.mask_origin(h).unwrap_or_default(),
            self.psd_depth,
            self.compression,
            self.version,
            self.tracker,
            self.cancelled,
        )
    }

    fn emit_direct_paint(
        &mut self,
        h: OccurrenceHandle,
        clipping: bool,
        isolated_inner: bool,
    ) -> Result<(), PsdExportError> {
        let occ = self.occurrence(h)?.clone();
        if !matches!(occ.content, OccurrenceContent::Paint(_)) {
            return Err(PsdExportError::InvalidArtwork(
                "expected paint source".into(),
            ));
        }
        let rec = self.base_layer_record(&occ, clipping, isolated_inner, false);
        self.plan_layer(rec, LayerPixels::Paint(h), (!isolated_inner).then_some(h))
    }

    fn emit_baked_layer(
        &mut self,
        h: OccurrenceHandle,
        bake_key: PsdBakeKey,
        clipping: bool,
        isolated_inner: bool,
        mask_merged: bool,
        type_layer: Option<&TypeLayer>,
    ) -> Result<(), PsdExportError> {
        let occ = self.occurrence(h)?.clone();
        if !self.requests.contains_key(&bake_key) {
            return Err(PsdExportError::MissingBake);
        }
        let mut rec = self.base_layer_record(&occ, clipping, isolated_inner, false);
        if let Some(layer) = type_layer {
            self.add_type(&mut rec, layer)?;
        }
        let pixels = LayerPixels::Baked {
            key: bake_key,
            trim_transparent: true,
        };
        self.plan_layer(rec, pixels, (!isolated_inner && !mask_merged).then_some(h))
    }

    fn add_type(&mut self, rec: &mut LayerRecord, layer: &TypeLayer) -> Result<(), PsdExportError> {
        if !layer.visible {
            rec.flags.0 |= 0x02;
        }
        let block = write_type_layer(&layer.text, self.texts.len())?;
        rec.blocks.push(TaggedBlock::new(*b"TySh", block));
        self.texts.push(layer.text.clone());
        if let Some(outline) = &layer.outline {
            rec.blocks.push(TaggedBlock::new(*b"lfx2", stroke_effect(outline, self.doc_space)?));
        }
        Ok(())
    }

    fn emit_vector_group(
        &mut self,
        h: OccurrenceHandle,
        parts: &[PsdVectorPart],
        clipping: bool,
        isolated_inner: bool,
    ) -> Result<(), PsdExportError> {
        let occ = self.occurrence(h)?.clone();
        self.push_group_closing_divider()?;
        self.emit_vector_parts(&occ.name, parts)?;
        let mut rec = self.base_layer_record(&occ, clipping, isolated_inner, true);
        rec.blocks.push(section_divider_block(1, Some(rec.blend_mode)));
        self.plan_layer(rec, LayerPixels::Empty, (!isolated_inner).then_some(h))
    }

    fn emit_vector_parts(
        &mut self,
        layer_name: &str,
        parts: &[PsdVectorPart],
    ) -> Result<(), PsdExportError> {
        for part in parts {
            match part {
                PsdVectorPart::Layer { bake_key, type_layer } => {
                    if !self.requests.contains_key(bake_key) {
                        return Err(PsdExportError::MissingBake);
                    }
                    let name = type_layer.as_deref().map_or(layer_name, |layer| &layer.name);
                    let mut rec = self.part_record(name, 1.0);
                    if let Some(layer) = type_layer {
                        self.add_type(&mut rec, layer)?;
                    }
                    let pixels = LayerPixels::Baked {
                        key: *bake_key,
                        trim_transparent: true,
                    };
                    self.plan_layer(rec, pixels, None)?;
                }
                PsdVectorPart::Group { name, opacity, visible, parts } => {
                    self.push_group_closing_divider()?;
                    self.emit_vector_parts(layer_name, parts)?;
                    let mut rec = self.part_record(name.as_deref().unwrap_or(layer_name), *opacity);
                    if !visible {
                        rec.flags.0 |= 0x02;
                    }
                    rec.blocks.push(section_divider_block(1, Some(BlendMode::Normal)));
                    self.plan_layer(rec, LayerPixels::Empty, None)?;
                }
            }
        }
        Ok(())
    }

    fn part_record(&mut self, name: &str, opacity: f64) -> LayerRecord {
        let id = self.alloc_layer_id();
        LayerRecord {
            blend_mode: BlendMode::Normal,
            opacity: (opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
            name: encode_legacy_name(name),
            blocks: standard_layer_blocks(name, id, 0),
            ..LayerRecord::default()
        }
    }

    fn emit_adjustment(
        &mut self,
        h: OccurrenceHandle,
        clipping: bool,
    ) -> Result<(), PsdExportError> {
        let occ = self.occurrence(h)?.clone();
        let OccurrenceContent::Effect(eh) = occ.content else {
            return Err(PsdExportError::InvalidArtwork("expected effect".into()));
        };
        let app = self
            .artwork
            .effects
            .get(eh)
            .ok_or_else(|| PsdExportError::InvalidArtwork("missing effect".into()))?;
        let blocks = serialize_adjustment_or_fill(
            app,
            self.doc_space,
            self.doc_depth,
            [self.canvas_w, self.canvas_h],
        )
        .ok_or_else(|| {
            PsdExportError::InvalidArtwork(format!(
                "adjustment {} cannot be serialized",
                app.program.id
            ))
        })?;
        let mut rec = self.base_layer_record(&occ, clipping, false, false);
        for (key, data) in blocks {
            rec.blocks.push(TaggedBlock::new(key, data));
        }
        self.plan_layer(rec, LayerPixels::Empty, Some(h))
    }

    fn emit_solid_fill(
        &mut self,
        h: OccurrenceHandle,
        clipping: bool,
    ) -> Result<(), PsdExportError> {
        let occ = self.occurrence(h)?.clone();
        let OccurrenceContent::Effect(eh) = occ.content else {
            return Err(PsdExportError::InvalidArtwork("expected solid fill".into()));
        };
        let app = self
            .artwork
            .effects
            .get(eh)
            .ok_or_else(|| PsdExportError::InvalidArtwork("missing solid fill".into()))?;
        let blocks = serialize_adjustment_or_fill(
            app,
            self.doc_space,
            self.doc_depth,
            [self.canvas_w, self.canvas_h],
        )
        .ok_or_else(|| PsdExportError::InvalidArtwork("solid_color cannot be serialized".into()))?;
        let rgba = solid_color_rgba(app, self.doc_space).unwrap_or([1.0, 1.0, 1.0, 1.0]);
        let mut rec = self.base_layer_record(&occ, clipping, false, false);
        for (key, data) in blocks {
            rec.blocks.push(TaggedBlock::new(key, data));
        }
        self.plan_layer(rec, LayerPixels::SolidFill(rgba), Some(h))
    }

    fn emit_gradient_fill(
        &mut self,
        h: OccurrenceHandle,
        bake_key: PsdBakeKey,
        clipping: bool,
    ) -> Result<(), PsdExportError> {
        let occ = self.occurrence(h)?.clone();
        let OccurrenceContent::Effect(eh) = occ.content else {
            return Err(PsdExportError::InvalidArtwork(
                "expected gradient fill".into(),
            ));
        };
        let app = self
            .artwork
            .effects
            .get(eh)
            .ok_or_else(|| PsdExportError::InvalidArtwork("missing gradient fill".into()))?;
        let blocks = serialize_adjustment_or_fill(
            app,
            self.doc_space,
            self.doc_depth,
            [self.canvas_w, self.canvas_h],
        )
        .ok_or_else(|| {
            PsdExportError::InvalidArtwork("gradient_fill cannot be serialized".into())
        })?;
        if !self.requests.contains_key(&bake_key) {
            return Err(PsdExportError::MissingBake);
        }
        let mut rec = self.base_layer_record(&occ, clipping, false, false);
        for (key, data) in blocks {
            rec.blocks.push(TaggedBlock::new(key, data));
        }
        let pixels = LayerPixels::Baked {
            key: bake_key,
            trim_transparent: false,
        };
        self.plan_layer(rec, pixels, Some(h))
    }

    fn emit_group(
        &mut self,
        h: OccurrenceHandle,
        children: &[PsdNode],
        clipping: bool,
        isolated_inner: bool,
    ) -> Result<(), PsdExportError> {
        let occ = self.occurrence(h)?.clone();
        self.push_group_closing_divider()?;
        self.emit_nodes(children)?;

        let mut rec = self.base_layer_record(&occ, clipping, isolated_inner, true);
        let divider_blend = if isolated_inner {
            BlendMode::Normal
        } else {
            map_blend_mode(occ.blend, true)
        };
        rec.blend_mode = divider_blend;
        rec.blocks.push(section_divider_block(1, Some(divider_blend)));
        self.plan_layer(rec, LayerPixels::Empty, (!isolated_inner).then_some(h))
    }

    fn emit_attached_group(
        &mut self,
        owner: OccurrenceHandle,
        children: &[PsdNode],
        clipping: bool,
    ) -> Result<(), PsdExportError> {
        let occ = self.occurrence(owner)?.clone();
        self.push_group_closing_divider()?;
        self.emit_nodes(children)?;

        let mut rec = self.base_layer_record(&occ, clipping, false, true);
        let group_blend = if occ.blend == LayerBlend::PassThrough {
            BlendMode::Normal
        } else {
            map_blend_mode(occ.blend, false)
        };
        rec.blend_mode = group_blend;
        rec.blocks.push(section_divider_block(1, Some(group_blend)));
        self.plan_layer(rec, LayerPixels::Empty, Some(owner))
    }

    fn emit_merged_filter_result(
        &mut self,
        h: OccurrenceHandle,
        bake_key: PsdBakeKey,
        visible: bool,
    ) -> Result<(), PsdExportError> {
        let occ = self.occurrence(h)?.clone();
        if bake_key != PsdBakeKey::Composite && !self.requests.contains_key(&bake_key) {
            return Err(PsdExportError::MissingBake);
        }
        let id = self.alloc_layer_id();
        let mut flags = LayerFlags(0);
        if !visible {
            flags.0 |= 0x02;
        }
        let mut rec = LayerRecord {
            blend_mode: BlendMode::Normal,
            opacity: 255,
            clipping: 0,
            flags,
            name: encode_legacy_name(&occ.name),
            blocks: standard_layer_blocks(&occ.name, id, 0),
            ..LayerRecord::default()
        };
        rec.blocks.push(TaggedBlock::new(*b"iOpa", vec![255, 0, 0, 0]));
        let pixels = LayerPixels::Baked {
            key: bake_key,
            trim_transparent: true,
        };
        self.plan_layer(rec, pixels, None)
    }

    fn emit_original_group(
        &mut self,
        name: &str,
        children: &[PsdNode],
        visible: bool,
    ) -> Result<(), PsdExportError> {
        self.push_group_closing_divider()?;
        self.emit_nodes(children)?;
        let id = self.alloc_layer_id();
        let mut blocks = standard_layer_blocks(name, id, 0);
        let section_type = if visible { 1 } else { 2 };
        blocks.push(section_divider_block(
            section_type,
            Some(BlendMode::PassThrough),
        ));
        let rec = LayerRecord {
            blend_mode: BlendMode::PassThrough,
            opacity: 255,
            clipping: 0,
            flags: LayerFlags(if visible { 0 } else { 0x02 }),
            name: encode_legacy_name(name),
            blocks,
            ..LayerRecord::default()
        };
        self.plan_layer(rec, LayerPixels::Empty, None)
    }

    fn push_group_closing_divider(&mut self) -> Result<(), PsdExportError> {
        let id = self.alloc_layer_id();
        let mut blocks = standard_layer_blocks("</Layer group>", id, 0);
        blocks.push(section_divider_block(3, None));
        let rec = LayerRecord {
            blend_mode: BlendMode::Normal,
            opacity: 255,
            clipping: 0,
            flags: LayerFlags(0),
            name: encode_legacy_name("</Layer group>"),
            blocks,
            ..LayerRecord::default()
        };
        self.plan_layer(rec, LayerPixels::Empty, None)
    }

    fn base_layer_record(
        &mut self,
        occ: &Occurrence,
        clipping: bool,
        isolated_inner: bool,
        is_group: bool,
    ) -> LayerRecord {
        let id = self.alloc_layer_id();
        let visible = if isolated_inner { true } else { occ.visible };
        let opacity = if isolated_inner {
            255
        } else {
            (occ.opacity.clamp(0.0, 1.0) * 255.0).round() as u8
        };
        let glow = !isolated_inner && matches!(occ.blend, LayerBlend::AddGlow | LayerBlend::GlowDodge);
        let (opacity, fill) = if glow { (255, opacity) } else { (opacity, 255) };
        let blend_mode = if isolated_inner {
            BlendMode::Normal
        } else {
            map_blend_mode(occ.blend, is_group)
        };
        let mut flags = LayerFlags(0);
        let alpha_locked = !isolated_inner && occ.alpha_locked;
        let fully_locked = !isolated_inner && occ.locked;
        let position_locked = !isolated_inner && occ.position_locked;
        let pixels_locked = !is_group && occ.pixels_locked;
        if alpha_locked {
            flags.0 |= 0x01;
        }
        if !visible {
            flags.0 |= 0x02;
        }
        let mut protection = 0u32;
        if alpha_locked {
            protection |= 0x0000_0001;
        }
        if pixels_locked {
            protection |= 0x0000_0002;
        }
        if position_locked {
            protection |= 0x0000_0004;
        }
        if fully_locked {
            protection |= 0x8000_0000;
        }
        let mut blocks = standard_layer_blocks(&occ.name, id, protection);
        blocks.push(TaggedBlock::new(*b"iOpa", vec![fill, 0, 0, 0]));
        if glow {
            blocks.push(TaggedBlock::new(*b"tsly", vec![0, 0, 0, 0]));
        }
        LayerRecord {
            rect: Rect::default(),
            channels: Vec::new(),
            blend_mode,
            opacity,
            clipping: u8::from(clipping),
            flags,
            name: encode_legacy_name(&occ.name),
            blocks,
            ..LayerRecord::default()
        }
    }
}

#[derive(Clone, Copy)]
enum LayerPixels {
    Empty,
    Paint(OccurrenceHandle),
    Baked {
        key: PsdBakeKey,
        trim_transparent: bool,
    },
    SolidFill([f32; 4]),
}

#[derive(Clone, Copy)]
struct PlannedLayer {
    pixels: LayerPixels,
    mask: Option<(OccurrenceHandle, u8)>,
}

fn mask_flags(mask_use: &layer_core::MaskUse) -> u8 {
    let mut flags = 0u8;
    if !mask_use.linked {
        flags |= LayerMask::FLAG_RELATIVE;
    }
    if !mask_use.enabled {
        flags |= LayerMask::FLAG_DISABLED;
    }
    flags
}

fn empty_channel(id: i16) -> ChannelData {
    ChannelData {
        id,
        compression: Some(Compression::Raw),
        data: Vec::new(),
        stored: None,
    }
}

fn standard_layer_blocks(name: &str, id: u32, protection: u32) -> Vec<TaggedBlock> {
    vec![
        TaggedBlock::unicode_name(name),
        TaggedBlock::new(*b"lyid", id.to_be_bytes().to_vec()),
        TaggedBlock::new(*b"clbl", vec![1, 0, 0, 0]),
        TaggedBlock::new(*b"infx", vec![0, 0, 0, 0]),
        TaggedBlock::new(*b"knko", vec![0, 0, 0, 0]),
        TaggedBlock::new(*b"lspf", protection.to_be_bytes().to_vec()),
    ]
}

fn section_divider_block(section_type: u32, blend: Option<BlendMode>) -> TaggedBlock {
    let mut data = Vec::with_capacity(if blend.is_some() { 12 } else { 4 });
    data.extend_from_slice(&section_type.to_be_bytes());
    if let Some(mode) = blend {
        data.extend_from_slice(b"8BIM");
        data.extend_from_slice(&mode.key());
    }
    TaggedBlock::new(*b"lsct", data)
}

fn stroke_effect(outline: &TypeOutline, space: RgbSpace) -> Result<Vec<u8>, PsdExportError> {
    let [r, g, b, alpha] = outline.color.encoded_in(space).map_err(PsdExportError::ColorProfile)?;
    let named = |kind: &str, value: &str| DescriptorValue::Enumerated {
        type_id: Id::new(kind),
        value: Id::new(value),
    };
    let unit = |unit: &[u8; 4], value: f64| DescriptorValue::UnitFloat { unit: *unit, value };
    let (position, size) = if outline.over_letters {
        ("CtrF", outline.width)
    } else {
        ("OutF", outline.width / 2.0)
    };
    let stroke = Descriptor::new("FrFX")
        .with("enab", DescriptorValue::Boolean(true))
        .with("present", DescriptorValue::Boolean(true))
        .with("showInDialog", DescriptorValue::Boolean(true))
        .with("Styl", named("FStl", position))
        .with("PntT", named("FrFl", "SClr"))
        .with("Md  ", named("BlnM", "Nrml"))
        .with("Opct", unit(b"#Prc", f64::from(alpha) * 100.0))
        .with("Sz  ", unit(b"#Pxl", size))
        .with("Clr ", DescriptorValue::Descriptor(rgb_descriptor([r, g, b])))
        .with("overprint", DescriptorValue::Boolean(false));
    let effects = Descriptor::new("null")
        .with("Scl ", unit(b"#Prc", 100.0))
        .with("masterFXSwitch", DescriptorValue::Boolean(true))
        .with("FrFX", DescriptorValue::Descriptor(stroke));
    let mut block = 0u32.to_be_bytes().to_vec();
    block.extend_from_slice(&VersionedDescriptor::new(effects).to_bytes());
    Ok(block)
}

fn empty_rgba_channels() -> Vec<ChannelData> {
    [CHANNEL_TRANSPARENCY, 0, 1, 2]
        .into_iter()
        .map(empty_channel)
        .collect()
}

fn map_blend_mode(blend: LayerBlend, is_group: bool) -> BlendMode {
    match blend {
        LayerBlend::PassThrough => {
            if is_group {
                BlendMode::PassThrough
            } else {
                BlendMode::Normal
            }
        }
        LayerBlend::Normal => BlendMode::Normal,
        LayerBlend::Darken => BlendMode::Darken,
        LayerBlend::Multiply => BlendMode::Multiply,
        LayerBlend::ColorBurn => BlendMode::ColorBurn,
        LayerBlend::LinearBurn => BlendMode::LinearBurn,
        LayerBlend::DarkerColor => BlendMode::DarkerColor,
        LayerBlend::Lighten => BlendMode::Lighten,
        LayerBlend::Screen => BlendMode::Screen,
        LayerBlend::ColorDodge => BlendMode::ColorDodge,
        LayerBlend::Add | LayerBlend::AddGlow => BlendMode::LinearDodge,
        LayerBlend::LighterColor => BlendMode::LighterColor,
        LayerBlend::GlowDodge => BlendMode::ColorDodge,
        LayerBlend::Overlay => BlendMode::Overlay,
        LayerBlend::SoftLight => BlendMode::SoftLight,
        LayerBlend::HardLight => BlendMode::HardLight,
        LayerBlend::VividLight => BlendMode::VividLight,
        LayerBlend::LinearLight => BlendMode::LinearLight,
        LayerBlend::PinLight => BlendMode::PinLight,
        LayerBlend::HardMix => BlendMode::HardMix,
        LayerBlend::Difference => BlendMode::Difference,
        LayerBlend::Exclusion => BlendMode::Exclusion,
        LayerBlend::Subtract => BlendMode::Subtract,
        LayerBlend::Divide => BlendMode::Divide,
        LayerBlend::Hue => BlendMode::Hue,
        LayerBlend::Saturation => BlendMode::Saturation,
        LayerBlend::Color => BlendMode::Color,
        LayerBlend::Luminosity => BlendMode::Luminosity,
    }
}

fn clamp_i32(v: i64) -> Result<i32, PsdExportError> {
    i32::try_from(v)
        .map_err(|_| PsdExportError::InvalidArtwork("layer coordinate overflows PSD range".into()))
}

#[allow(clippy::too_many_arguments)]
fn encode_paint_tiles(
    data: &layer_core::raster::RasterData,
    domain: [u32; 2],
    doc_depth: SampleDepth,
    psd_depth: u16,
    layer_offset: [i64; 2],
    compression: Compression,
    version: Version,
    tracker: &mut MemoryTracker,
    cancelled: &AtomicBool,
) -> Result<(Rect, Vec<ChannelData>), PsdExportError> {
    let src_bpp = 4 * doc_depth.bytes();
    let tile_sz = TILE_SIZE as usize;

    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut non_empty_by_ty: BTreeMap<u32, Vec<u32>> = BTreeMap::new();

    for (key, tile) in &data.tiles {
        check_cancelled(cancelled)?;
        if key.plane != RasterPlane::Color {
            continue;
        }
        let backing = tile.wait_backing_cancellable(cancelled).map_err(|e| {
            if cancelled.load(Ordering::Relaxed) {
                PsdExportError::Cancelled
            } else {
                PsdExportError::InvalidArtwork(e)
            }
        })?;
        let raw = decode_tile_blob(&backing)?;
        let [tx, ty] = key.coordinate;
        let x0 = tx.saturating_mul(TILE_SIZE);
        let y0 = ty.saturating_mul(TILE_SIZE);
        let tile_w = domain[0].saturating_sub(x0).min(TILE_SIZE) as usize;
        let tile_h = domain[1].saturating_sub(y0).min(TILE_SIZE) as usize;
        let mut tile_has_any = false;
        for ly in 0..tile_h {
            for lx in 0..tile_w {
                let off = (ly * tile_sz + lx) * src_bpp;
                if !pixel_alpha_is_zero(&raw[off..off + src_bpp], 4, doc_depth) {
                    tile_has_any = true;
                    let gx = x0 + lx as u32;
                    let gy = y0 + ly as u32;
                    min_x = min_x.min(gx);
                    min_y = min_y.min(gy);
                    max_x = max_x.max(gx + 1);
                    max_y = max_y.max(gy + 1);
                }
            }
        }
        if tile_has_any {
            non_empty_by_ty.entry(ty).or_default().push(tx);
        }
    }

    if min_x >= max_x || min_y >= max_y {
        return Ok((Rect::default(), empty_rgba_channels()));
    }

    let w = (max_x - min_x) as usize;
    let h = (max_y - min_y) as usize;
    let psd_bps = (psd_depth / 8) as usize;
    let max_band_rows = band_rows_for(w, 4, psd_bps);

    let mut enc_r = StreamingChannelEncoder::new(compression, h, version, tracker)?;
    let mut enc_g = StreamingChannelEncoder::new(compression, h, version, tracker)?;
    let mut enc_b = StreamingChannelEncoder::new(compression, h, version, tracker)?;
    let mut enc_a = StreamingChannelEncoder::new(compression, h, version, tracker)?;

    let scratch_len = w
        .checked_mul(max_band_rows)
        .and_then(|n| n.checked_mul(psd_bps))
        .ok_or_else(|| PsdExportError::InvalidArtwork("layer band dimensions overflow".into()))?;
    tracker.set_scratch((scratch_len as u64).saturating_mul(4))?;
    let mut planes = [
        try_alloc_zeroed(scratch_len)?,
        try_alloc_zeroed(scratch_len)?,
        try_alloc_zeroed(scratch_len)?,
        try_alloc_zeroed(scratch_len)?,
    ];

    let mut cur_y = min_y;
    while cur_y < max_y {
        check_cancelled(cancelled)?;
        let ty = cur_y / TILE_SIZE;
        let tile_end_y = (ty.saturating_add(1)).saturating_mul(TILE_SIZE).min(max_y);
        let band_end_y = cur_y
            .saturating_add(max_band_rows as u32)
            .min(tile_end_y);
        let band_h = (band_end_y - cur_y) as usize;
        let active_len = w * band_h * psd_bps;
        for plane in &mut planes {
            plane[..active_len].fill(0);
        }

        if let Some(txs) = non_empty_by_ty.get(&ty) {
            let y0 = ty.saturating_mul(TILE_SIZE);
            let sy_start = (cur_y - y0) as usize;
            let sy_end = (band_end_y - y0) as usize;
            for &tx in txs {
                check_cancelled(cancelled)?;
                let key = layer_core::raster::TileKey {
                    plane: RasterPlane::Color,
                    coordinate: [tx, ty],
                };
                let Some(tile) = data.tiles.get(&key) else {
                    continue;
                };
                let backing = tile.wait_backing_cancellable(cancelled).map_err(|e| {
                    if cancelled.load(Ordering::Relaxed) {
                        PsdExportError::Cancelled
                    } else {
                        PsdExportError::InvalidArtwork(e)
                    }
                })?;
                let raw = decode_tile_blob(&backing)?;
                let x0 = tx.saturating_mul(TILE_SIZE);
                let sx_start = min_x.saturating_sub(x0).min(TILE_SIZE) as usize;
                let sx_end = max_x.saturating_sub(x0).min(TILE_SIZE) as usize;
                for ly in sy_start..sy_end {
                    let gy = (y0 + ly as u32 - cur_y) as usize;
                    for lx in sx_start..sx_end {
                        let gx = (x0 + lx as u32 - min_x) as usize;
                        let src_off = (ly * tile_sz + lx) * src_bpp;
                        let dst_idx = gy * w + gx;
                        write_source_pixel_to_planes(
                            &raw[src_off..src_off + src_bpp],
                            SourceChannels::Rgba,
                            doc_depth,
                            psd_depth,
                            dst_idx,
                            &mut planes,
                        );
                    }
                }
            }
        }

        enc_a.push_band(
            &mut planes[3][..active_len],
            w,
            band_h,
            psd_depth,
            version,
            tracker,
            cancelled,
        )?;
        enc_r.push_band(
            &mut planes[0][..active_len],
            w,
            band_h,
            psd_depth,
            version,
            tracker,
            cancelled,
        )?;
        enc_g.push_band(
            &mut planes[1][..active_len],
            w,
            band_h,
            psd_depth,
            version,
            tracker,
            cancelled,
        )?;
        enc_b.push_band(
            &mut planes[2][..active_len],
            w,
            band_h,
            psd_depth,
            version,
            tracker,
            cancelled,
        )?;

        cur_y = band_end_y;
    }

    drop(planes);
    tracker.set_scratch(0)?;

    let rect = Rect {
        top: clamp_i32(layer_offset[1].saturating_add(i64::from(min_y)))?,
        left: clamp_i32(layer_offset[0].saturating_add(i64::from(min_x)))?,
        bottom: clamp_i32(layer_offset[1].saturating_add(i64::from(max_y)))?,
        right: clamp_i32(layer_offset[0].saturating_add(i64::from(max_x)))?,
    };
    let channels = vec![
        enc_a.finish(CHANNEL_TRANSPARENCY, tracker)?,
        enc_r.finish(0, tracker)?,
        enc_g.finish(1, tracker)?,
        enc_b.finish(2, tracker)?,
    ];
    Ok((rect, channels))
}

#[allow(clippy::too_many_arguments)]
fn encode_source_image_layer(
    image: &SourceImage,
    origin: [i64; 2],
    psd_depth: u16,
    compression: Compression,
    version: Version,
    trim_transparent: bool,
    tracker: &mut MemoryTracker,
    cancelled: &AtomicBool,
) -> Result<(Rect, Vec<ChannelData>), PsdExportError> {
    let [img_w, img_h] = image.extent;
    if img_w == 0 || img_h == 0 {
        return Ok((Rect::default(), empty_rgba_channels()));
    }
    let src_depth = image.interpretation.depth;
    let src_channels = source_channel_count(image.interpretation.channels);
    let src_bpp = src_channels * src_depth.bytes();
    let tile_sz = TILE_SIZE as usize;

    let mut min_x = if trim_transparent { u32::MAX } else { 0 };
    let mut min_y = if trim_transparent { u32::MAX } else { 0 };
    let mut max_x = if trim_transparent { 0 } else { img_w };
    let mut max_y = if trim_transparent { 0 } else { img_h };
    let mut tiles_by_ty: BTreeMap<u32, Vec<u32>> = BTreeMap::new();

    for (&[tx, ty], blob) in &image.tiles {
        check_cancelled(cancelled)?;
        if trim_transparent {
            let raw = decode_tile_blob(blob)?;
            let x0 = tx.saturating_mul(TILE_SIZE);
            let y0 = ty.saturating_mul(TILE_SIZE);
            let tile_w = img_w.saturating_sub(x0).min(TILE_SIZE) as usize;
            let tile_h = img_h.saturating_sub(y0).min(TILE_SIZE) as usize;
            let mut has_any = false;
            for ly in 0..tile_h {
                for lx in 0..tile_w {
                    let off = (ly * tile_sz + lx) * src_bpp;
                    if !pixel_alpha_is_zero(&raw[off..off + src_bpp], src_channels, src_depth) {
                        has_any = true;
                        let gx = x0 + lx as u32;
                        let gy = y0 + ly as u32;
                        min_x = min_x.min(gx);
                        min_y = min_y.min(gy);
                        max_x = max_x.max(gx + 1);
                        max_y = max_y.max(gy + 1);
                    }
                }
            }
            if has_any {
                tiles_by_ty.entry(ty).or_default().push(tx);
            }
        } else {
            tiles_by_ty.entry(ty).or_default().push(tx);
        }
    }

    if min_x >= max_x || min_y >= max_y {
        return Ok((Rect::default(), empty_rgba_channels()));
    }

    let w = (max_x - min_x) as usize;
    let h = (max_y - min_y) as usize;
    let psd_bps = (psd_depth / 8) as usize;
    let max_band_rows = band_rows_for(w, 4, psd_bps);

    let mut enc_r = StreamingChannelEncoder::new(compression, h, version, tracker)?;
    let mut enc_g = StreamingChannelEncoder::new(compression, h, version, tracker)?;
    let mut enc_b = StreamingChannelEncoder::new(compression, h, version, tracker)?;
    let mut enc_a = StreamingChannelEncoder::new(compression, h, version, tracker)?;

    let scratch_len = w
        .checked_mul(max_band_rows)
        .and_then(|n| n.checked_mul(psd_bps))
        .ok_or_else(|| PsdExportError::InvalidArtwork("baked band dimensions overflow".into()))?;
    tracker.set_scratch((scratch_len as u64).saturating_mul(4))?;
    let mut planes = [
        try_alloc_zeroed(scratch_len)?,
        try_alloc_zeroed(scratch_len)?,
        try_alloc_zeroed(scratch_len)?,
        try_alloc_zeroed(scratch_len)?,
    ];

    let mut cur_y = min_y;
    while cur_y < max_y {
        check_cancelled(cancelled)?;
        let ty = cur_y / TILE_SIZE;
        let tile_end_y = (ty.saturating_add(1)).saturating_mul(TILE_SIZE).min(max_y);
        let band_end_y = cur_y
            .saturating_add(max_band_rows as u32)
            .min(tile_end_y);
        let band_h = (band_end_y - cur_y) as usize;
        let active_len = w * band_h * psd_bps;
        for plane in &mut planes {
            plane[..active_len].fill(0);
        }

        if let Some(txs) = tiles_by_ty.get(&ty) {
            let y0 = ty.saturating_mul(TILE_SIZE);
            let sy_start = (cur_y - y0) as usize;
            let sy_end = (band_end_y - y0) as usize;
            for &tx in txs {
                check_cancelled(cancelled)?;
                let Some(blob) = image.tiles.get(&[tx, ty]) else {
                    continue;
                };
                let raw = decode_tile_blob(blob)?;
                let x0 = tx.saturating_mul(TILE_SIZE);
                let sx_start = min_x.saturating_sub(x0).min(TILE_SIZE) as usize;
                let sx_end = max_x.saturating_sub(x0).min(TILE_SIZE) as usize;
                for ly in sy_start..sy_end {
                    let gy = (y0 + ly as u32 - cur_y) as usize;
                    for lx in sx_start..sx_end {
                        let gx = (x0 + lx as u32 - min_x) as usize;
                        let src_off = (ly * tile_sz + lx) * src_bpp;
                        let dst_idx = gy * w + gx;
                        write_source_pixel_to_planes(
                            &raw[src_off..src_off + src_bpp],
                            image.interpretation.channels,
                            src_depth,
                            psd_depth,
                            dst_idx,
                            &mut planes,
                        );
                    }
                }
            }
        }

        enc_a.push_band(
            &mut planes[3][..active_len],
            w,
            band_h,
            psd_depth,
            version,
            tracker,
            cancelled,
        )?;
        enc_r.push_band(
            &mut planes[0][..active_len],
            w,
            band_h,
            psd_depth,
            version,
            tracker,
            cancelled,
        )?;
        enc_g.push_band(
            &mut planes[1][..active_len],
            w,
            band_h,
            psd_depth,
            version,
            tracker,
            cancelled,
        )?;
        enc_b.push_band(
            &mut planes[2][..active_len],
            w,
            band_h,
            psd_depth,
            version,
            tracker,
            cancelled,
        )?;

        cur_y = band_end_y;
    }

    drop(planes);
    tracker.set_scratch(0)?;

    let rect = Rect {
        top: clamp_i32(origin[1].saturating_add(i64::from(min_y)))?,
        left: clamp_i32(origin[0].saturating_add(i64::from(min_x)))?,
        bottom: clamp_i32(origin[1].saturating_add(i64::from(max_y)))?,
        right: clamp_i32(origin[0].saturating_add(i64::from(max_x)))?,
    };
    let channels = vec![
        enc_a.finish(CHANNEL_TRANSPARENCY, tracker)?,
        enc_r.finish(0, tracker)?,
        enc_g.finish(1, tracker)?,
        enc_b.finish(2, tracker)?,
    ];
    Ok((rect, channels))
}

#[allow(clippy::too_many_arguments)]
fn encode_solid_fill_channels(
    width: u32,
    height: u32,
    rgba: [f32; 4],
    doc_space: RgbSpace,
    psd_depth: u16,
    compression: Compression,
    version: Version,
    tracker: &mut MemoryTracker,
    cancelled: &AtomicBool,
) -> Result<(Rect, Vec<ChannelData>), PsdExportError> {
    let w = width as usize;
    let h = height as usize;
    let psd_bps = (psd_depth / 8) as usize;
    let max_band_rows = band_rows_for(w, 1, psd_bps);
    let band_len = w
        .checked_mul(max_band_rows)
        .and_then(|n| n.checked_mul(psd_bps))
        .ok_or_else(|| PsdExportError::InvalidArtwork("canvas overflow".into()))?;
    tracker.set_scratch(band_len as u64)?;
    let mut scratch = try_alloc_zeroed(band_len)?;

    let channel_values = if psd_depth == 32 {
        [
            rgba[3].clamp(0.0, 1.0),
            doc_space.decode(f64::from(rgba[0])) as f32,
            doc_space.decode(f64::from(rgba[1])) as f32,
            doc_space.decode(f64::from(rgba[2])) as f32,
        ]
    } else {
        [rgba[3], rgba[0], rgba[1], rgba[2]]
    };
    let ids = [CHANNEL_TRANSPARENCY, 0i16, 1i16, 2i16];

    let mut channels = Vec::with_capacity(4);
    for (id, val) in ids.into_iter().zip(channel_values) {
        let mut enc = StreamingChannelEncoder::new(compression, h, version, tracker)?;
        let mut cur_y = 0usize;
        while cur_y < h {
            check_cancelled(cancelled)?;
            let rows = max_band_rows.min(h - cur_y);
            let count = w * rows;
            let active = count * psd_bps;
            fill_scalar_buffer(&mut scratch[..active], count, psd_depth, val);
            enc.push_band(
                &mut scratch[..active],
                w,
                rows,
                psd_depth,
                version,
                tracker,
                cancelled,
            )?;
            cur_y += rows;
        }
        channels.push(enc.finish(id, tracker)?);
    }

    drop(scratch);
    tracker.set_scratch(0)?;
    let rect = Rect::from_xywh(0, 0, width, height);
    Ok((rect, channels))
}

fn fill_scalar_buffer(buf: &mut [u8], count: usize, psd_depth: u16, val: f32) {
    match psd_depth {
        8 => buf.fill((val.clamp(0.0, 1.0) * 255.0).round() as u8),
        16 => {
            let q = ((val.clamp(0.0, 1.0) * 65535.0).round() as u16).to_be_bytes();
            for chunk in buf.as_chunks_mut::<2>().0.iter_mut().take(count) {
                *chunk = q;
            }
        }
        _ => {
            let b = (if val.is_finite() { val } else { 0.0 }).to_be_bytes();
            for chunk in buf.as_chunks_mut::<4>().0.iter_mut().take(count) {
                *chunk = b;
            }
        }
    }
}

fn mask_sample_differs_from_default(val: f32, default_byte: u8, psd_depth: u16) -> bool {
    let clamped = val.clamp(0.0, 1.0);
    match psd_depth {
        8 => (clamped * 255.0).round() as u8 != default_byte,
        16 => {
            let q = (clamped * 65535.0).round() as u16;
            let def_q = u16::from(default_byte) * 257;
            q != def_q
        }
        _ => clamped != f32::from(default_byte) / 255.0,
    }
}

#[allow(clippy::too_many_arguments)]
fn encode_mask_channel(
    mask_use: &layer_core::MaskUse,
    cov: &layer_core::CoverageSource,
    baked: Option<&BakedLayerPixels>,
    doc_origin: [i64; 2],
    psd_depth: u16,
    compression: Compression,
    version: Version,
    tracker: &mut MemoryTracker,
    cancelled: &AtomicBool,
) -> Result<(Rect, ChannelData, u8), PsdExportError> {
    let effective_default = if mask_use.inverted {
        (1.0 - cov.default_coverage).clamp(0.0, 1.0)
    } else {
        cov.default_coverage.clamp(0.0, 1.0)
    };
    let default_byte = (effective_default * 255.0).round() as u8;

    let [w_u32, h_u32] = cov.domain;
    if w_u32 == 0 || h_u32 == 0 {
        let ch = ChannelData {
            id: CHANNEL_USER_MASK,
            compression: Some(Compression::Raw),
            data: Vec::new(),
            stored: None,
        };
        return Ok((Rect::default(), ch, default_byte));
    }

    let tile_sz = TILE_SIZE as usize;
    let tiles_x = w_u32.div_ceil(TILE_SIZE);
    let tiles_y = h_u32.div_ceil(TILE_SIZE);

    let mut min_x = w_u32;
    let mut min_y = h_u32;
    let mut max_x = 0u32;
    let mut max_y = 0u32;

    if let Some(baked) = baked {
        let src_depth = baked.image.interpretation.depth;
        let src_channels = source_channel_count(baked.image.interpretation.channels);
        let src_bpp = src_channels * src_depth.bytes();
        let missing_val = if mask_use.inverted { 1.0f32 } else { 0.0f32 };
        let missing_differs = mask_sample_differs_from_default(missing_val, default_byte, psd_depth);
        for ty in 0..tiles_y {
            for tx in 0..tiles_x {
                check_cancelled(cancelled)?;
                let x0 = tx.saturating_mul(TILE_SIZE);
                let y0 = ty.saturating_mul(TILE_SIZE);
                let tw = w_u32.saturating_sub(x0).min(TILE_SIZE);
                let th = h_u32.saturating_sub(y0).min(TILE_SIZE);
                if let Some(blob) = baked.image.tiles.get(&[tx, ty]) {
                    let raw = decode_tile_blob(blob)?;
                    for ly in 0..th as usize {
                        for lx in 0..tw as usize {
                            let off = (ly * tile_sz + lx) * src_bpp;
                            let mut v =
                                read_source_alpha(&raw[off..off + src_bpp], src_channels, src_depth);
                            if mask_use.inverted {
                                v = 1.0 - v;
                            }
                            if mask_sample_differs_from_default(v, default_byte, psd_depth) {
                                let gx = x0 + lx as u32;
                                let gy = y0 + ly as u32;
                                min_x = min_x.min(gx);
                                min_y = min_y.min(gy);
                                max_x = max_x.max(gx + 1);
                                max_y = max_y.max(gy + 1);
                            }
                        }
                    }
                } else if missing_differs {
                    min_x = min_x.min(x0);
                    min_y = min_y.min(y0);
                    max_x = max_x.max(x0 + tw);
                    max_y = max_y.max(y0 + th);
                }
            }
        }
    } else if let Some(Ok(data)) = cov.raster.try_data() {
        if mask_sample_differs_from_default(effective_default, default_byte, psd_depth) {
            min_x = 0;
            min_y = 0;
            max_x = w_u32;
            max_y = h_u32;
        } else {
            for (key, tile) in &data.tiles {
                check_cancelled(cancelled)?;
                if key.plane != RasterPlane::Mask {
                    continue;
                }
                let backing = tile.wait_backing_cancellable(cancelled).map_err(|e| {
                    if cancelled.load(Ordering::Relaxed) {
                        PsdExportError::Cancelled
                    } else {
                        PsdExportError::InvalidArtwork(e)
                    }
                })?;
                let is_u16 = backing.descriptor.bits_per_channel == 16;
                let raw = decode_tile_blob(&backing)?;
                let x0 = key.coordinate[0].saturating_mul(TILE_SIZE);
                let y0 = key.coordinate[1].saturating_mul(TILE_SIZE);
                let tw = w_u32.saturating_sub(x0).min(TILE_SIZE) as usize;
                let th = h_u32.saturating_sub(y0).min(TILE_SIZE) as usize;
                for ly in 0..th {
                    for lx in 0..tw {
                        let idx = ly * tile_sz + lx;
                        let mut v = if is_u16 {
                            f32::from(u16::from_le_bytes([raw[idx * 2], raw[idx * 2 + 1]]))
                                / 65535.0
                        } else {
                            f32::from(raw[idx]) / 255.0
                        };
                        if mask_use.inverted {
                            v = 1.0 - v;
                        }
                        if mask_sample_differs_from_default(v, default_byte, psd_depth) {
                            let gx = x0 + lx as u32;
                            let gy = y0 + ly as u32;
                            min_x = min_x.min(gx);
                            min_y = min_y.min(gy);
                            max_x = max_x.max(gx + 1);
                            max_y = max_y.max(gy + 1);
                        }
                    }
                }
            }
        }
    } else {
        return Err(PsdExportError::MissingBake);
    }

    if min_x >= max_x || min_y >= max_y {
        let ch = ChannelData {
            id: CHANNEL_USER_MASK,
            compression: Some(Compression::Raw),
            data: Vec::new(),
            stored: None,
        };
        return Ok((Rect::default(), ch, default_byte));
    }

    let rw = (max_x - min_x) as usize;
    let rh = (max_y - min_y) as usize;
    let psd_bps = (psd_depth / 8) as usize;
    let max_band_rows = band_rows_for(rw, 1, psd_bps);
    let scratch_len = rw
        .checked_mul(max_band_rows)
        .and_then(|n| n.checked_mul(psd_bps))
        .ok_or_else(|| PsdExportError::InvalidArtwork("mask band dimensions overflow".into()))?;
    tracker.set_scratch(scratch_len as u64)?;
    let mut plane = try_alloc_zeroed(scratch_len)?;
    let mut enc = StreamingChannelEncoder::new(compression, rh, version, tracker)?;

    let tx_start = min_x / TILE_SIZE;
    let tx_end = (max_x - 1) / TILE_SIZE;
    let mut cur_y = min_y;
    while cur_y < max_y {
        check_cancelled(cancelled)?;
        let ty = cur_y / TILE_SIZE;
        let tile_end_y = (ty.saturating_add(1)).saturating_mul(TILE_SIZE).min(max_y);
        let band_end_y = cur_y
            .saturating_add(max_band_rows as u32)
            .min(tile_end_y);
        let band_h = (band_end_y - cur_y) as usize;
        let active_len = rw * band_h * psd_bps;
        let bg_val = if baked.is_some() {
            if mask_use.inverted { 1.0f32 } else { 0.0f32 }
        } else {
            effective_default
        };
        fill_scalar_buffer(&mut plane[..active_len], rw * band_h, psd_depth, bg_val);

        let y0 = ty.saturating_mul(TILE_SIZE);
        let sy_start = (cur_y - y0) as usize;
        let sy_end = (band_end_y - y0) as usize;

        if let Some(baked) = baked {
            let src_depth = baked.image.interpretation.depth;
            let src_channels = source_channel_count(baked.image.interpretation.channels);
            let src_bpp = src_channels * src_depth.bytes();
            for tx in tx_start..=tx_end {
                check_cancelled(cancelled)?;
                let Some(blob) = baked.image.tiles.get(&[tx, ty]) else {
                    continue;
                };
                let raw = decode_tile_blob(blob)?;
                let x0 = tx.saturating_mul(TILE_SIZE);
                let sx_start = min_x.saturating_sub(x0).min(TILE_SIZE) as usize;
                let sx_end = max_x.saturating_sub(x0).min(TILE_SIZE) as usize;
                for ly in sy_start..sy_end {
                    let gy = (y0 + ly as u32 - cur_y) as usize;
                    for lx in sx_start..sx_end {
                        let gx = (x0 + lx as u32 - min_x) as usize;
                        let off = (ly * tile_sz + lx) * src_bpp;
                        let mut v =
                            read_source_alpha(&raw[off..off + src_bpp], src_channels, src_depth);
                        if mask_use.inverted {
                            v = 1.0 - v;
                        }
                        write_scalar_sample(&mut plane, gy * rw + gx, psd_depth, v.clamp(0.0, 1.0));
                    }
                }
            }
        } else if let Some(Ok(data)) = cov.raster.try_data() {
            for tx in tx_start..=tx_end {
                check_cancelled(cancelled)?;
                let key = layer_core::raster::TileKey {
                    plane: RasterPlane::Mask,
                    coordinate: [tx, ty],
                };
                let Some(tile) = data.tiles.get(&key) else {
                    continue;
                };
                let backing = tile.wait_backing_cancellable(cancelled).map_err(|e| {
                    if cancelled.load(Ordering::Relaxed) {
                        PsdExportError::Cancelled
                    } else {
                        PsdExportError::InvalidArtwork(e)
                    }
                })?;
                let is_u16 = backing.descriptor.bits_per_channel == 16;
                let raw = decode_tile_blob(&backing)?;
                let x0 = tx.saturating_mul(TILE_SIZE);
                let sx_start = min_x.saturating_sub(x0).min(TILE_SIZE) as usize;
                let sx_end = max_x.saturating_sub(x0).min(TILE_SIZE) as usize;
                for ly in sy_start..sy_end {
                    let gy = (y0 + ly as u32 - cur_y) as usize;
                    for lx in sx_start..sx_end {
                        let gx = (x0 + lx as u32 - min_x) as usize;
                        let idx = ly * tile_sz + lx;
                        let mut v = if is_u16 {
                            f32::from(u16::from_le_bytes([raw[idx * 2], raw[idx * 2 + 1]]))
                                / 65535.0
                        } else {
                            f32::from(raw[idx]) / 255.0
                        };
                        if mask_use.inverted {
                            v = 1.0 - v;
                        }
                        write_scalar_sample(&mut plane, gy * rw + gx, psd_depth, v.clamp(0.0, 1.0));
                    }
                }
            }
        }

        enc.push_band(
            &mut plane[..active_len],
            rw,
            band_h,
            psd_depth,
            version,
            tracker,
            cancelled,
        )?;
        cur_y = band_end_y;
    }

    drop(plane);
    tracker.set_scratch(0)?;

    let rect = Rect {
        top: clamp_i32(doc_origin[1].saturating_add(i64::from(min_y)))?,
        left: clamp_i32(doc_origin[0].saturating_add(i64::from(min_x)))?,
        bottom: clamp_i32(doc_origin[1].saturating_add(i64::from(max_y)))?,
        right: clamp_i32(doc_origin[0].saturating_add(i64::from(max_x)))?,
    };
    let ch = enc.finish(CHANNEL_USER_MASK, tracker)?;
    Ok((rect, ch, default_byte))
}

struct MergedOutput {
    image_data: ImageData,
    has_alpha: bool,
    selection_names: Vec<String>,
}

fn composite_has_alpha(
    composite: &SourceImage,
    canvas_w: u32,
    canvas_h: u32,
    psd_depth: u16,
    cancelled: &AtomicBool,
) -> Result<bool, PsdExportError> {
    let src_depth = composite.interpretation.depth;
    let src_channels = source_channel_count(composite.interpretation.channels);
    let src_bpp = src_channels * src_depth.bytes();
    let tile_sz = TILE_SIZE as usize;
    let tiles_x = canvas_w.div_ceil(TILE_SIZE);
    let tiles_y = canvas_h.div_ceil(TILE_SIZE);

    for ty in 0..tiles_y {
        for tx in 0..tiles_x {
            check_cancelled(cancelled)?;
            let Some(blob) = composite.tiles.get(&[tx, ty]) else {
                return Ok(true);
            };
            let raw = decode_tile_blob(blob)?;
            let x0 = tx.saturating_mul(TILE_SIZE);
            let y0 = ty.saturating_mul(TILE_SIZE);
            let tw = canvas_w.saturating_sub(x0).min(TILE_SIZE) as usize;
            let th = canvas_h.saturating_sub(y0).min(TILE_SIZE) as usize;
            for ly in 0..th {
                for lx in 0..tw {
                    let off = (ly * tile_sz + lx) * src_bpp;
                    if composite_pixel_has_alpha(
                        &raw[off..off + src_bpp],
                        composite.interpretation.channels,
                        src_depth,
                        psd_depth,
                    ) {
                        return Ok(true);
                    }
                }
            }
        }
    }
    Ok(false)
}

fn composite_pixel_has_alpha(
    px: &[u8],
    channels: SourceChannels,
    src_depth: SampleDepth,
    psd_depth: u16,
) -> bool {
    match (src_depth, psd_depth) {
        (SampleDepth::U8, 8) => match channels {
            SourceChannels::Rgba | SourceChannels::Cmyk => px[3] < 255,
            SourceChannels::GrayAlpha => px[1] < 255,
            SourceChannels::Rgb | SourceChannels::Gray => false,
        },
        (SampleDepth::U16, 16) => match channels {
            SourceChannels::Rgba | SourceChannels::Cmyk => {
                u16::from_le_bytes([px[6], px[7]]) < u16::MAX
            }
            SourceChannels::GrayAlpha => u16::from_le_bytes([px[2], px[3]]) < u16::MAX,
            SourceChannels::Rgb | SourceChannels::Gray => false,
        },
        _ => {
            let a = read_pixel_f32(px, channels, src_depth)[3].clamp(0.0, 1.0);
            match psd_depth {
                8 => ((a * 255.0).round() as u8) < 255,
                16 => ((a * 65535.0).round() as u16) < u16::MAX,
                _ => a < 1.0,
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn encode_merged_image_data(
    artwork: &Artwork,
    composite: &SourceImage,
    selection_handles: &[OccurrenceHandle],
    canvas_w: u32,
    canvas_h: u32,
    psd_depth: u16,
    compression: Compression,
    version: Version,
    tracker: &mut MemoryTracker,
    cancelled: &AtomicBool,
) -> Result<MergedOutput, PsdExportError> {
    if composite.extent != [canvas_w, canvas_h] {
        return Err(PsdExportError::InvalidArtwork(
            "baked composite extent does not match composition".into(),
        ));
    }

    let mut selection_specs: Vec<(layer_core::SelectionHandle, String)> = Vec::new();
    for &occ_h in selection_handles.iter().take(PSD_MAX_EXTRA_CHANNELS) {
        let Some(occ) = artwork.occurrences.get(occ_h) else {
            continue;
        };
        let OccurrenceContent::Selection(sel_h) = occ.content else {
            continue;
        };
        if artwork.selections.get(sel_h).is_none() {
            continue;
        }
        let name = if occ.name.is_empty() {
            format!("Alpha {}", selection_specs.len() + 1)
        } else {
            occ.name.to_string()
        };
        selection_specs.push((sel_h, name));
    }

    let mut has_alpha = composite_has_alpha(composite, canvas_w, canvas_h, psd_depth, cancelled)?;
    if !has_alpha
        && selection_specs
            .first()
            .is_some_and(|(_, name)| name == "Transparency")
    {
        has_alpha = true;
    }

    let w = canvas_w as usize;
    let h = canvas_h as usize;
    let psd_bps = (psd_depth / 8) as usize;
    let src_depth = composite.interpretation.depth;
    let src_channels = source_channel_count(composite.interpretation.channels);
    let src_bpp = src_channels * src_depth.bytes();
    let tile_sz = TILE_SIZE as usize;
    let tiles_x = canvas_w.div_ceil(TILE_SIZE);

    let selection_names: Vec<String> = selection_specs.iter().map(|(_, n)| n.clone()).collect();

    if compression == Compression::Rle {
        let max_band_rows = band_rows_for(w, 4, psd_bps);
        let scratch_len = w
            .checked_mul(max_band_rows)
            .and_then(|n| n.checked_mul(psd_bps))
            .ok_or_else(|| PsdExportError::InvalidArtwork("composite band overflow".into()))?;
        tracker.set_scratch((scratch_len as u64).saturating_mul(4))?;
        let mut bands = [
            try_alloc_zeroed(scratch_len)?,
            try_alloc_zeroed(scratch_len)?,
            try_alloc_zeroed(scratch_len)?,
            try_alloc_zeroed(scratch_len)?,
        ];

        let mut enc_r = StreamingChannelEncoder::new(compression, h, version, tracker)?;
        let mut enc_g = StreamingChannelEncoder::new(compression, h, version, tracker)?;
        let mut enc_b = StreamingChannelEncoder::new(compression, h, version, tracker)?;
        let mut enc_a = if has_alpha {
            Some(StreamingChannelEncoder::new(compression, h, version, tracker)?)
        } else {
            None
        };

        let mut cur_y = 0u32;
        while cur_y < canvas_h {
            check_cancelled(cancelled)?;
            let ty = cur_y / TILE_SIZE;
            let tile_end_y = (ty.saturating_add(1)).saturating_mul(TILE_SIZE).min(canvas_h);
            let band_end_y = cur_y
                .saturating_add(max_band_rows as u32)
                .min(tile_end_y);
            let band_h = (band_end_y - cur_y) as usize;
            let active_len = w * band_h * psd_bps;
            let y0 = ty.saturating_mul(TILE_SIZE);
            let sy_start = (cur_y - y0) as usize;
            let sy_end = (band_end_y - y0) as usize;

            for tx in 0..tiles_x {
                check_cancelled(cancelled)?;
                let x0 = tx.saturating_mul(TILE_SIZE) as usize;
                let tw = w.saturating_sub(x0).min(tile_sz);
                if let Some(blob) = composite.tiles.get(&[tx, ty]) {
                    let raw = decode_tile_blob(blob)?;
                    for ly in sy_start..sy_end {
                        let gy = (y0 + ly as u32 - cur_y) as usize;
                        for lx in 0..tw {
                            let gx = x0 + lx;
                            let off = (ly * tile_sz + lx) * src_bpp;
                            let idx = gy * w + gx;
                            write_matted_composite_pixel_bands(
                                &raw[off..off + src_bpp],
                                composite.interpretation.channels,
                                src_depth,
                                psd_depth,
                                idx,
                                &mut bands,
                            );
                        }
                    }
                } else {
                    for ly in sy_start..sy_end {
                        let gy = (y0 + ly as u32 - cur_y) as usize;
                        for lx in 0..tw {
                            let idx = gy * w + (x0 + lx);
                            write_matted_transparent_pixel_bands(psd_depth, idx, &mut bands);
                        }
                    }
                }
            }

            enc_r.push_band(
                &mut bands[0][..active_len],
                w,
                band_h,
                psd_depth,
                version,
                tracker,
                cancelled,
            )?;
            enc_g.push_band(
                &mut bands[1][..active_len],
                w,
                band_h,
                psd_depth,
                version,
                tracker,
                cancelled,
            )?;
            enc_b.push_band(
                &mut bands[2][..active_len],
                w,
                band_h,
                psd_depth,
                version,
                tracker,
                cancelled,
            )?;
            if let Some(ea) = &mut enc_a {
                ea.push_band(
                    &mut bands[3][..active_len],
                    w,
                    band_h,
                    psd_depth,
                    version,
                    tracker,
                    cancelled,
                )?;
            }
            cur_y = band_end_y;
        }

        let mut channel_parts = Vec::with_capacity(3 + usize::from(has_alpha) + selection_specs.len());
        channel_parts.push(enc_r.finish_bytes(tracker)?);
        channel_parts.push(enc_g.finish_bytes(tracker)?);
        channel_parts.push(enc_b.finish_bytes(tracker)?);
        if let Some(ea) = enc_a {
            channel_parts.push(ea.finish_bytes(tracker)?);
        }

        for (sel_h, _) in &selection_specs {
            let saved = artwork
                .selections
                .get(*sel_h)
                .ok_or_else(|| PsdExportError::InvalidArtwork("missing selection".into()))?;
            let mut enc = StreamingChannelEncoder::new(compression, h, version, tracker)?;
            let mut cur_y = 0usize;
            while cur_y < h {
                check_cancelled(cancelled)?;
                let band_h = max_band_rows.min(h - cur_y);
                let active_len = w * band_h * psd_bps;
                bands[0][..active_len].fill(0);
                for ly in 0..band_h {
                    let gy = cur_y + ly;
                    if ly.is_multiple_of(32) {
                        check_cancelled(cancelled)?;
                    }
                    for gx in 0..w {
                        let cov = saved
                            .selection
                            .coverage_at(Point {
                                x: gx as f32 + 0.5,
                                y: gy as f32 + 0.5,
                            })
                            .clamp(0.0, 1.0);
                        if cov > 0.0 {
                            write_scalar_sample(&mut bands[0], ly * w + gx, psd_depth, cov);
                        }
                    }
                }
                enc.push_band(
                    &mut bands[0][..active_len],
                    w,
                    band_h,
                    psd_depth,
                    version,
                    tracker,
                    cancelled,
                )?;
                cur_y += band_h;
            }
            channel_parts.push(enc.finish_bytes(tracker)?);
        }

        drop(bands);
        tracker.set_scratch(0)?;

        let total_len: usize = channel_parts
            .iter()
            .map(|(payload, counts)| payload.len() + counts.as_ref().map_or(0, Vec::len))
            .sum();
        let mut data = Vec::new();
        data.try_reserve_exact(total_len)
            .map_err(|_| PsdExportError::MemoryBudgetExceeded)?;
        for (_, counts) in &channel_parts {
            if let Some(c) = counts {
                data.extend_from_slice(c);
            }
        }
        for (payload, _) in &channel_parts {
            data.extend_from_slice(payload);
        }
        return Ok(MergedOutput {
            image_data: ImageData::new(compression, data),
            has_alpha,
            selection_names,
        });
    }

    let max_band_rows = band_rows_for(w, 1, psd_bps);
    let scratch_len = w
        .checked_mul(max_band_rows)
        .and_then(|n| n.checked_mul(psd_bps))
        .ok_or_else(|| PsdExportError::InvalidArtwork("composite band overflow".into()))?;
    tracker.set_scratch(scratch_len as u64)?;
    let mut band = try_alloc_zeroed(scratch_len)?;
    let mut stream = StreamingChannelEncoder::new(compression, h, version, tracker)?;

    let comp_channels = 3 + usize::from(has_alpha);
    for ch_idx in 0..comp_channels {
        let mut cur_y = 0u32;
        while cur_y < canvas_h {
            check_cancelled(cancelled)?;
            let ty = cur_y / TILE_SIZE;
            let tile_end_y = (ty.saturating_add(1)).saturating_mul(TILE_SIZE).min(canvas_h);
            let band_end_y = cur_y
                .saturating_add(max_band_rows as u32)
                .min(tile_end_y);
            let band_h = (band_end_y - cur_y) as usize;
            let active_len = w * band_h * psd_bps;
            let y0 = ty.saturating_mul(TILE_SIZE);
            let sy_start = (cur_y - y0) as usize;
            let sy_end = (band_end_y - y0) as usize;

            for tx in 0..tiles_x {
                check_cancelled(cancelled)?;
                let x0 = tx.saturating_mul(TILE_SIZE) as usize;
                let tw = w.saturating_sub(x0).min(tile_sz);
                if let Some(blob) = composite.tiles.get(&[tx, ty]) {
                    let raw = decode_tile_blob(blob)?;
                    for ly in sy_start..sy_end {
                        let gy = (y0 + ly as u32 - cur_y) as usize;
                        for lx in 0..tw {
                            let gx = x0 + lx;
                            let off = (ly * tile_sz + lx) * src_bpp;
                            let idx = gy * w + gx;
                            write_matted_composite_channel_sample(
                                &raw[off..off + src_bpp],
                                composite.interpretation.channels,
                                src_depth,
                                psd_depth,
                                ch_idx,
                                idx,
                                &mut band,
                            );
                        }
                    }
                } else {
                    let fill_val = if ch_idx == 3 { 0.0 } else { 1.0 };
                    for ly in sy_start..sy_end {
                        let gy = (y0 + ly as u32 - cur_y) as usize;
                        for lx in 0..tw {
                            let idx = gy * w + (x0 + lx);
                            write_scalar_sample(&mut band, idx, psd_depth, fill_val);
                        }
                    }
                }
            }

            stream.push_band(
                &mut band[..active_len],
                w,
                band_h,
                psd_depth,
                version,
                tracker,
                cancelled,
            )?;
            cur_y = band_end_y;
        }
    }

    for (sel_h, _) in &selection_specs {
        let saved = artwork
            .selections
            .get(*sel_h)
            .ok_or_else(|| PsdExportError::InvalidArtwork("missing selection".into()))?;
        let mut cur_y = 0usize;
        while cur_y < h {
            check_cancelled(cancelled)?;
            let band_h = max_band_rows.min(h - cur_y);
            let active_len = w * band_h * psd_bps;
            band[..active_len].fill(0);
            for ly in 0..band_h {
                let gy = cur_y + ly;
                if ly.is_multiple_of(32) {
                    check_cancelled(cancelled)?;
                }
                for gx in 0..w {
                    let cov = saved
                        .selection
                        .coverage_at(Point {
                            x: gx as f32 + 0.5,
                            y: gy as f32 + 0.5,
                        })
                        .clamp(0.0, 1.0);
                    if cov > 0.0 {
                        write_scalar_sample(&mut band, ly * w + gx, psd_depth, cov);
                    }
                }
            }
            stream.push_band(
                &mut band[..active_len],
                w,
                band_h,
                psd_depth,
                version,
                tracker,
                cancelled,
            )?;
            cur_y += band_h;
        }
    }

    drop(band);
    tracker.set_scratch(0)?;
    let (data, _) = stream.finish_bytes(tracker)?;
    Ok(MergedOutput {
        image_data: ImageData::new(compression, data),
        has_alpha,
        selection_names,
    })
}

fn encode_guides(artwork: &Artwork) -> Option<Vec<u8>> {
    let mut entries: Vec<GuideV1> = Vec::new();
    for (_, _, guides) in artwork.guides.iter() {
        for ruler in &guides.rulers {
            if let RulerGeometry::Straight { start, end, parallel: false } = &ruler.geometry {
                if (start.x - end.x).abs() < 1e-3 && start.x.is_finite() {
                    entries.push(GuideV1 {
                        location: (start.x * 32.0).round() as i32,
                        direction: 0,
                    });
                } else if (start.y - end.y).abs() < 1e-3 && start.y.is_finite() {
                    entries.push(GuideV1 {
                        location: (start.y * 32.0).round() as i32,
                        direction: 1,
                    });
                }
            }
        }
    }
    if entries.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(16 + entries.len() * 5);
    out.extend_from_slice(&header_v1(576, 576, entries.len() as u32));
    for g in entries {
        out.extend_from_slice(&g.to_bytes());
    }
    Some(out)
}

fn resolution_info_from_capy(res: ImageResolution) -> ResolutionInfo {
    let scale = match res.unit {
        ResolutionUnit::Inch => 1.0,
        ResolutionUnit::Centimetre => 2.54,
        ResolutionUnit::Metre => 0.0254,
    };
    let to_fixed = |[num, den]: [u32; 2]| -> u32 {
        let dpi = (f64::from(num) / f64::from(den.max(1))) * scale;
        (dpi * 65536.0).round().clamp(65536.0, f64::from(u32::MAX)) as u32
    };
    let mut info = ResolutionInfo::from_dpi(72.0);
    info.h_res_fixed = to_fixed(res.density[0]);
    info.v_res_fixed = to_fixed(res.density[1]);
    info
}

fn source_channel_count(channels: SourceChannels) -> usize {
    match channels {
        SourceChannels::Gray => 1,
        SourceChannels::GrayAlpha => 2,
        SourceChannels::Rgb => 3,
        SourceChannels::Rgba | SourceChannels::Cmyk => 4,
    }
}

fn pixel_alpha_is_zero(px: &[u8], channels: usize, depth: SampleDepth) -> bool {
    if channels != 2 && channels != 4 {
        return false;
    }
    let a_idx = channels - 1;
    let bps = depth.bytes();
    let off = a_idx * bps;
    match depth {
        SampleDepth::U8 => px[off] == 0,
        SampleDepth::U16 => u16::from_le_bytes([px[off], px[off + 1]]) == 0,
        SampleDepth::F16 => {
            let v = f16::from_bits(u16::from_le_bytes([px[off], px[off + 1]])).to_f32();
            !v.is_finite() || v <= 0.0
        }
        SampleDepth::F32 => {
            let v = f32::from_le_bytes([px[off], px[off + 1], px[off + 2], px[off + 3]]);
            !v.is_finite() || v <= 0.0
        }
    }
}

fn read_source_alpha(px: &[u8], channels: usize, depth: SampleDepth) -> f32 {
    if channels != 2 && channels != 4 {
        return 1.0;
    }
    let off = (channels - 1) * depth.bytes();
    match depth {
        SampleDepth::U8 => f32::from(px[off]) / 255.0,
        SampleDepth::U16 => f32::from(u16::from_le_bytes([px[off], px[off + 1]])) / 65535.0,
        SampleDepth::F16 => {
            let v = f16::from_bits(u16::from_le_bytes([px[off], px[off + 1]])).to_f32();
            if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 }
        }
        SampleDepth::F32 => {
            let v = f32::from_le_bytes([px[off], px[off + 1], px[off + 2], px[off + 3]]);
            if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 }
        }
    }
}

fn write_source_pixel_to_planes(
    px: &[u8],
    channels: SourceChannels,
    src_depth: SampleDepth,
    psd_depth: u16,
    dst_idx: usize,
    planes: &mut [Vec<u8>; 4],
) {
    match (src_depth, psd_depth) {
        (SampleDepth::U8, 8) => {
            let (r, g, b, a) = match channels {
                SourceChannels::Rgba | SourceChannels::Cmyk => (px[0], px[1], px[2], px[3]),
                SourceChannels::Rgb => (px[0], px[1], px[2], 255),
                SourceChannels::GrayAlpha => (px[0], px[0], px[0], px[1]),
                SourceChannels::Gray => (px[0], px[0], px[0], 255),
            };
            planes[0][dst_idx] = r;
            planes[1][dst_idx] = g;
            planes[2][dst_idx] = b;
            planes[3][dst_idx] = a;
        }
        (SampleDepth::U16, 16) => {
            let rd = |c: usize| u16::from_le_bytes([px[c * 2], px[c * 2 + 1]]);
            let (r, g, b, a) = match channels {
                SourceChannels::Rgba | SourceChannels::Cmyk => (rd(0), rd(1), rd(2), rd(3)),
                SourceChannels::Rgb => (rd(0), rd(1), rd(2), u16::MAX),
                SourceChannels::GrayAlpha => {
                    let g = rd(0);
                    (g, g, g, rd(1))
                }
                SourceChannels::Gray => {
                    let g = rd(0);
                    (g, g, g, u16::MAX)
                }
            };
            let o = dst_idx * 2;
            planes[0][o..o + 2].copy_from_slice(&r.to_be_bytes());
            planes[1][o..o + 2].copy_from_slice(&g.to_be_bytes());
            planes[2][o..o + 2].copy_from_slice(&b.to_be_bytes());
            planes[3][o..o + 2].copy_from_slice(&a.to_be_bytes());
        }
        (SampleDepth::F16, 32) => {
            let rd = |c: usize| {
                let v = f16::from_bits(u16::from_le_bytes([px[c * 2], px[c * 2 + 1]])).to_f32();
                if v.is_finite() { v } else { 0.0 }
            };
            let (r, g, b, a) = match channels {
                SourceChannels::Rgba | SourceChannels::Cmyk => (rd(0), rd(1), rd(2), rd(3)),
                SourceChannels::Rgb => (rd(0), rd(1), rd(2), 1.0),
                SourceChannels::GrayAlpha => {
                    let g = rd(0);
                    (g, g, g, rd(1))
                }
                SourceChannels::Gray => {
                    let g = rd(0);
                    (g, g, g, 1.0)
                }
            };
            let o = dst_idx * 4;
            planes[0][o..o + 4].copy_from_slice(&r.to_be_bytes());
            planes[1][o..o + 4].copy_from_slice(&g.to_be_bytes());
            planes[2][o..o + 4].copy_from_slice(&b.to_be_bytes());
            planes[3][o..o + 4].copy_from_slice(&a.clamp(0.0, 1.0).to_be_bytes());
        }
        (SampleDepth::F32, 32) => {
            let rd = |c: usize| {
                let v = f32::from_le_bytes([px[c * 4], px[c * 4 + 1], px[c * 4 + 2], px[c * 4 + 3]]);
                if v.is_finite() { v } else { 0.0 }
            };
            let (r, g, b, a) = match channels {
                SourceChannels::Rgba | SourceChannels::Cmyk => (rd(0), rd(1), rd(2), rd(3)),
                SourceChannels::Rgb => (rd(0), rd(1), rd(2), 1.0),
                SourceChannels::GrayAlpha => {
                    let g = rd(0);
                    (g, g, g, rd(1))
                }
                SourceChannels::Gray => {
                    let g = rd(0);
                    (g, g, g, 1.0)
                }
            };
            let o = dst_idx * 4;
            planes[0][o..o + 4].copy_from_slice(&r.to_be_bytes());
            planes[1][o..o + 4].copy_from_slice(&g.to_be_bytes());
            planes[2][o..o + 4].copy_from_slice(&b.to_be_bytes());
            planes[3][o..o + 4].copy_from_slice(&a.clamp(0.0, 1.0).to_be_bytes());
        }
        _ => {
            let rgba = read_pixel_f32(px, channels, src_depth);
            for c in 0..4 {
                write_scalar_sample(&mut planes[c], dst_idx, psd_depth, rgba[c]);
            }
        }
    }
}

fn write_matted_composite_pixel_bands(
    px: &[u8],
    channels: SourceChannels,
    src_depth: SampleDepth,
    psd_depth: u16,
    idx: usize,
    bands: &mut [Vec<u8>; 4],
) {
    match (src_depth, psd_depth) {
        (SampleDepth::U8, 8) => {
            let (r, g, b, a) = match channels {
                SourceChannels::Rgba | SourceChannels::Cmyk => (px[0], px[1], px[2], px[3]),
                SourceChannels::Rgb => (px[0], px[1], px[2], 255),
                SourceChannels::GrayAlpha => (px[0], px[0], px[0], px[1]),
                SourceChannels::Gray => (px[0], px[0], px[0], 255),
            };
            let matte = |c: u8| -> u8 {
                if a == 255 {
                    c
                } else {
                    let a32 = u32::from(a);
                    ((u32::from(c) * a32 + 255 * (255 - a32) + 127) / 255) as u8
                }
            };
            bands[0][idx] = matte(r);
            bands[1][idx] = matte(g);
            bands[2][idx] = matte(b);
            bands[3][idx] = a;
        }
        _ => {
            for (ch, band) in bands.iter_mut().enumerate() {
                write_matted_composite_channel_sample(
                    px,
                    channels,
                    src_depth,
                    psd_depth,
                    ch,
                    idx,
                    band,
                );
            }
        }
    }
}

fn write_matted_transparent_pixel_bands(psd_depth: u16, idx: usize, bands: &mut [Vec<u8>; 4]) {
    for band in bands.iter_mut().take(3) {
        write_scalar_sample(band, idx, psd_depth, 1.0);
    }
    write_scalar_sample(&mut bands[3], idx, psd_depth, 0.0);
}

fn write_matted_composite_channel_sample(
    px: &[u8],
    channels: SourceChannels,
    src_depth: SampleDepth,
    psd_depth: u16,
    ch_idx: usize,
    idx: usize,
    band: &mut [u8],
) {
    match (src_depth, psd_depth) {
        (SampleDepth::U16, 16) => {
            let rd = |c: usize| u16::from_le_bytes([px[c * 2], px[c * 2 + 1]]);
            let (r, g, b, a) = match channels {
                SourceChannels::Rgba | SourceChannels::Cmyk => (rd(0), rd(1), rd(2), rd(3)),
                SourceChannels::Rgb => (rd(0), rd(1), rd(2), u16::MAX),
                SourceChannels::GrayAlpha => {
                    let g = rd(0);
                    (g, g, g, rd(1))
                }
                SourceChannels::Gray => {
                    let g = rd(0);
                    (g, g, g, u16::MAX)
                }
            };
            let v = if ch_idx == 3 {
                a
            } else {
                let c = [r, g, b][ch_idx];
                if a == u16::MAX {
                    c
                } else {
                    let a64 = u64::from(a);
                    ((u64::from(c) * a64 + 65535 * (65535 - a64) + 32767) / 65535) as u16
                }
            };
            let o = idx * 2;
            band[o..o + 2].copy_from_slice(&v.to_be_bytes());
        }
        _ => {
            let rgba = read_pixel_f32(px, channels, src_depth);
            let a = rgba[3].clamp(0.0, 1.0);
            let v = if ch_idx == 3 {
                a
            } else {
                let c = rgba[ch_idx];
                if a >= 1.0 { c } else { c * a + (1.0 - a) }
            };
            write_scalar_sample(band, idx, psd_depth, v);
        }
    }
}

fn read_pixel_f32(px: &[u8], channels: SourceChannels, depth: SampleDepth) -> [f32; 4] {
    let rd = |c: usize| -> f32 {
        let off = c * depth.bytes();
        match depth {
            SampleDepth::U8 => f32::from(px[off]) / 255.0,
            SampleDepth::U16 => f32::from(u16::from_le_bytes([px[off], px[off + 1]])) / 65535.0,
            SampleDepth::F16 => {
                let v = f16::from_bits(u16::from_le_bytes([px[off], px[off + 1]])).to_f32();
                if v.is_finite() { v } else { 0.0 }
            }
            SampleDepth::F32 => {
                let v = f32::from_le_bytes([px[off], px[off + 1], px[off + 2], px[off + 3]]);
                if v.is_finite() { v } else { 0.0 }
            }
        }
    };
    match channels {
        SourceChannels::Rgba | SourceChannels::Cmyk => [rd(0), rd(1), rd(2), rd(3)],
        SourceChannels::Rgb => [rd(0), rd(1), rd(2), 1.0],
        SourceChannels::GrayAlpha => {
            let g = rd(0);
            [g, g, g, rd(1)]
        }
        SourceChannels::Gray => {
            let g = rd(0);
            [g, g, g, 1.0]
        }
    }
}

fn write_scalar_sample(plane: &mut [u8], idx: usize, psd_depth: u16, val: f32) {
    match psd_depth {
        8 => plane[idx] = (val.clamp(0.0, 1.0) * 255.0).round() as u8,
        16 => {
            let q = (val.clamp(0.0, 1.0) * 65535.0).round() as u16;
            let o = idx * 2;
            plane[o..o + 2].copy_from_slice(&q.to_be_bytes());
        }
        _ => {
            let v = if val.is_finite() { val } else { 0.0 };
            let o = idx * 4;
            plane[o..o + 4].copy_from_slice(&v.to_be_bytes());
        }
    }
}
