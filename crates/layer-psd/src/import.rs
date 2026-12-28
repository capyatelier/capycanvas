use crate::{
    adjustments::{AdjustmentParseResult, find_adjustment_or_fill_key, is_fill_key, parse_adjustment_or_fill},
    color::PsdColorPlan,
    effects::{
        EffectPaint, EffectPlacement, EffectShape, LayerEffect, OutlinePosition, draw_effect,
        photoshop_effects, source_alpha,
    },
    error::PsdImportError,
    inventory::{
        BlendClassification, LayerBlockKind, ResourceKind, SectionClassification,
        blend_display_name, classify_blend_mode, classify_layer_block, classify_resource,
        classify_section_type, is_special_fill_opacity_blend, linear_dodge_blend,
    },
    limits::{
        PsdImportLimits, check_cancelled, effective_memory_budget, estimate_merged_working_bytes, max_kept_group_depth,
        preflight_file, preflight_flattened_bytes, preflight_header, unconverted_depth,
    },
    pixels::{
        decode_alpha_channels_as_selections, decode_flattened_paint_source, decode_layer_mask,
        decode_layer_paint_source, decode_layer_picture, decode_saved_composite, layer_has_stored_pixels,
    },
    report::{
        DocumentExtrasCounts, ImportReport, PsdImportOutcome, ReportKind, SavedComposite, StyleKind,
    },
    smart::{SmartFilterCache, SmartFilterMaskLookup},
    styles::{LayerEffectsAndBlendInfo, inspect_layer_effects_and_blending},
    text::{extract_text_fonts, import::{live_text, settings_not_kept}},
    vector::{fill_shows_outside_path, is_shape_layer, parse_vector_mask, try_build_vector_shape},
};
use layer_core::{
    Artwork, Attachment, Document, EffectInstance, EffectValue, Guides, ImageResolution,
    LayerBlend, MAX_NAME_BYTES, Occurrence, OccurrenceContent, OccurrenceHandle, Point, PortableId,
    ResolutionUnit, Ruler, RulerGeometry, Stack,
    authored::{Affine64, EffectApplication, EffectSpatialReference, vector::VectorObject},
    bundled_effect_catalog,
    color::{RgbColor, RgbSpace, source::retained_source_bytes},
};
use psd_format::{
    BlockData, Compression, Head, HeadReadLimits, HeadView, Header, ImageData, ImageResource, LayerRecord, PsdFile,
    Source, VersionedDescriptor, annotations,
    descriptor::Value as DescriptorValue,
    guides as psd_guides,
    resources::{ids as res_ids, is_resource_signature, next_resource_offset},
    text::{GlobalText, TypeShape, read_type_layer},
};
use crate::procreate::SNIFF_PREFIX_BYTES;
use std::sync::{Arc, atomic::AtomicBool};

const PSD_HEADER_BYTES: usize = 26;
const MAX_RULERS: usize = 1024;
const MAX_RESOURCE_RECORDS: usize = 65_536;

#[derive(Default)]
pub(crate) struct SkippedResourceExtras {
    pub(crate) paths: u32,
    pub(crate) timeline: bool,
    pub(crate) drawing_guides: u32,
    pub(crate) reference_layers: u32,
    pub(crate) groups: bool,
    pub(crate) reference_images: u32,
    pub(crate) spot_channels: u32,
    pub(crate) skipped_channels: Vec<String>,
}

fn keep_import_resource(id: u16, data_len: u64, skipped: &mut SkippedResourceExtras) -> bool {
    match id {
        res_ids::TIMELINE_INFO => {
            skipped.timeline = true;
            false
        }
        1025 | 2000..=2997 | 2999 => {
            if data_len > 0 {
                skipped.paths = skipped.paths.saturating_add(1);
            }
            false
        }
        1005 | 1006 | 1007 | 1026 | 1028 | 1032 | 1037 | 1038 | 1039 | 1045 | 1047 | 1050
        | 1053 | 1057 | 1058 | 1060 | 1065 | 1067 | 1073 | 1077 | 1092 | 1097 => true,
        _ => false,
    }
}

fn keep_flattened_resource(id: u16) -> bool {
    matches!(id, 1005 | 1006 | 1039 | 1045 | 1047 | 1057)
}

fn head_read_limits(limits: &PsdImportLimits) -> (HeadReadLimits, u64) {
    let budget = effective_memory_budget(limits).min(limits.max_file_bytes);
    (
        HeadReadLimits {
            max_retained_bytes: budget,
            max_resource_section_bytes: limits.max_file_bytes,
            max_resource_records: MAX_RESOURCE_RECORDS,
        },
        budget,
    )
}

fn preflight_head_view(view: &HeadView<'_>, limits: &PsdImportLimits) -> Result<(), PsdImportError> {
    let budget = effective_memory_budget(limits).min(limits.max_file_bytes);
    let cm_len = view.color_mode_data.len() as u64;
    if cm_len > budget {
        return Err(PsdImportError::MemoryLimitExceeded {
            estimated_bytes: cm_len,
            budget_bytes: budget,
        });
    }
    let mut retained = cm_len;
    let mut skipped = SkippedResourceExtras::default();
    for item in view.resources_limited(MAX_RESOURCE_RECORDS) {
        let resource = item.map_err(PsdImportError::Parse)?;
        let len = resource.data.len() as u64;
        if keep_import_resource(resource.id, len, &mut skipped) {
            let entry_bytes = (std::mem::size_of::<ImageResource>() as u64)
                .saturating_add(resource.name.len() as u64)
                .saturating_add(len);
            retained = retained.saturating_add(entry_bytes);
            if retained > budget {
                return Err(PsdImportError::MemoryLimitExceeded {
                    estimated_bytes: retained,
                    budget_bytes: budget,
                });
            }
        }
    }
    Ok(())
}

pub fn read_psd_thumbnail(
    reader: &mut (impl std::io::Read + std::io::Seek),
    budget: u64,
    cancelled: &AtomicBool,
) -> Option<Vec<u8>> {
    use psd_format::resources::Thumbnail;
    let mut header = [0; 26];
    reader.read_exact(&mut header).ok()?;
    Header::from_bytes(&header).ok()?;
    let color_len = read_len_field(reader, false).ok()?;
    reader.seek(std::io::SeekFrom::Current(color_len as i64)).ok()?;
    let len = read_len_field(reader, false).ok()?;
    let resources = read_filtered_resources_from_reader(
        reader, len, u32::MAX.into(), budget, cancelled, |id| id == res_ids::THUMBNAIL,
    ).ok()?;
    let mut data = resources.into_iter().next()?.data;
    let thumb = Thumbnail::from_bytes(&data).ok()?;
    if thumb.format != 1 || thumb.bits_per_pixel != 24 || thumb.planes != 1 || !thumb.data.starts_with(b"\xff\xd8") {
        return None;
    }
    data.drain(..Thumbnail::HEADER_LEN);
    Some(data)
}

fn read_filtered_resources_from_reader<R: std::io::Read + std::io::Seek>(
    reader: &mut R,
    res_len: u64,
    max_section_bytes: u64,
    budget: u64,
    cancelled: &AtomicBool,
    keep: impl Fn(u16) -> bool,
) -> Result<Vec<ImageResource>, PsdImportError> {
    use std::io::SeekFrom;
    if res_len > max_section_bytes {
        return Err(PsdImportError::MemoryLimitExceeded {
            estimated_bytes: res_len,
            budget_bytes: max_section_bytes,
        });
    }
    let start = reader
        .stream_position()
        .map_err(|e| PsdImportError::Io(e.to_string()))?;
    let end = start
        .checked_add(res_len)
        .ok_or(PsdImportError::Parse(psd_format::PsdError::UnexpectedEof {
            offset: usize::try_from(start).unwrap_or(usize::MAX),
            needed: usize::try_from(res_len).unwrap_or(usize::MAX),
        }))?;
    let mut kept = Vec::new();
    let mut pos = start;
    let mut retained = 0u64;
    let mut record_count = 0usize;
    while pos < end {
        check_cancelled(cancelled)?;
        if record_count >= MAX_RESOURCE_RECORDS {
            return Err(PsdImportError::Parse(psd_format::PsdError::LimitExceeded(
                "image resource record count",
            )));
        }
        if pos + 7 > end {
            return Err(PsdImportError::Parse(psd_format::PsdError::UnexpectedEof {
                offset: usize::try_from(pos).unwrap_or(usize::MAX),
                needed: 7,
            }));
        }
        let mut prefix = [0u8; 7];
        read_exact_checked(reader, &mut prefix)?;
        let signature = [prefix[0], prefix[1], prefix[2], prefix[3]];
        if !is_resource_signature(&signature) {
            return Err(PsdImportError::Parse(
                psd_format::PsdError::InvalidSignature {
                    expected: "8BIM resource",
                    found: signature,
                },
            ));
        }
        let id = u16::from_be_bytes([prefix[4], prefix[5]]);
        let name_len = usize::from(prefix[6]);
        let name_pad = (2 - (1 + name_len) % 2) % 2;
        let header_tail = (name_len + name_pad + 4) as u64;
        if pos + 7 + header_tail > end {
            return Err(PsdImportError::Parse(psd_format::PsdError::UnexpectedEof {
                offset: usize::try_from(pos + 7).unwrap_or(usize::MAX),
                needed: usize::try_from(header_tail).unwrap_or(usize::MAX),
            }));
        }
        let mut name_buf = [0u8; 255];
        if name_len > 0 {
            read_exact_checked(reader, &mut name_buf[..name_len])?;
        }
        if name_pad > 0 {
            let mut pad = [0u8; 1];
            read_exact_checked(reader, &mut pad)?;
        }
        let mut len_bytes = [0u8; 4];
        read_exact_checked(reader, &mut len_bytes)?;
        let data_len = u64::from(u32::from_be_bytes(len_bytes));
        let data_start = pos + 7 + header_tail;
        let data_end = data_start
            .checked_add(data_len)
            .filter(|&stop| stop <= end)
            .ok_or(PsdImportError::Parse(psd_format::PsdError::UnexpectedEof {
                offset: usize::try_from(data_start).unwrap_or(usize::MAX),
                needed: usize::try_from(data_len).unwrap_or(usize::MAX),
            }))?;
        if keep(id) {
            let entry_bytes = (std::mem::size_of::<ImageResource>() as u64)
                .saturating_add(name_len as u64)
                .saturating_add(data_len);
            let next_retained = retained.saturating_add(entry_bytes);
            if next_retained > budget {
                return Err(PsdImportError::MemoryLimitExceeded {
                    estimated_bytes: next_retained,
                    budget_bytes: budget,
                });
            }
            let data = read_section_bounded(
                reader,
                data_len,
                budget.saturating_sub(retained.saturating_add(
                    (std::mem::size_of::<ImageResource>() as u64).saturating_add(name_len as u64),
                )),
                cancelled,
            )?;
            retained = next_retained;
            kept.push(ImageResource {
                signature,
                id,
                name: name_buf[..name_len].to_vec(),
                data,
            });
        }
        pos = next_resource_offset(data_end, data_len, end, |offset, buf| {
            reader.seek(SeekFrom::Start(offset)).is_ok() && reader.read_exact(buf).is_ok()
        });
        reader
            .seek(SeekFrom::Start(pos))
            .map_err(|e| PsdImportError::Io(e.to_string()))?;
        record_count += 1;
    }
    reader
        .seek(SeekFrom::Start(end))
        .map_err(|e| PsdImportError::Io(e.to_string()))?;
    Ok(kept)
}

fn encode_resources_section(resources: &[ImageResource]) -> Vec<u8> {
    let mut out = Vec::new();
    for res in resources {
        out.extend_from_slice(&res.signature);
        out.extend_from_slice(&res.id.to_be_bytes());
        let name_len = res.name.len().min(255);
        out.push(name_len as u8);
        out.extend_from_slice(&res.name[..name_len]);
        if (1 + name_len) % 2 == 1 {
            out.push(0);
        }
        out.extend_from_slice(&(res.data.len() as u32).to_be_bytes());
        out.extend_from_slice(&res.data);
        if res.data.len() % 2 == 1 {
            out.push(0);
        }
    }
    out
}

#[cfg(not(target_arch = "wasm32"))]
fn read_sniff_prefix(reader: &mut impl std::io::Read) -> Result<Vec<u8>, PsdImportError> {
    use std::io::Read as _;
    let mut prefix = Vec::with_capacity(SNIFF_PREFIX_BYTES);
    std::io::Read::take(&mut *reader, PSD_HEADER_BYTES as u64)
        .read_to_end(&mut prefix)
        .map_err(|e| PsdImportError::Io(e.to_string()))?;
    if prefix.len() < PSD_HEADER_BYTES {
        return Err(PsdImportError::NotPsd);
    }
    if crate::procreate::is_zip(&prefix) {
        std::io::Read::take(reader, (SNIFF_PREFIX_BYTES - PSD_HEADER_BYTES) as u64)
            .read_to_end(&mut prefix)
            .map_err(|e| PsdImportError::Io(e.to_string()))?;
    }
    Ok(prefix)
}

pub fn sniff_psd(bytes: &[u8]) -> bool {
    bytes.len() >= 6
        && &bytes[0..4] == b"8BPS"
        && matches!(u16::from_be_bytes([bytes[4], bytes[5]]), 1 | 2)
}

pub fn import_psd_bytes(
    bytes: &[u8],
    source_name: &str,
    limits: &PsdImportLimits,
    cancelled: &AtomicBool,
) -> Result<PsdImportOutcome, PsdImportError> {
    check_cancelled(cancelled)?;
    if crate::clip::sniff_clip(bytes) {
        return crate::clip::import_clip_bytes(bytes, source_name, limits, cancelled);
    }
    if crate::procreate::may_be_procreate(bytes) {
        return crate::procreate::import_procreate_bytes(bytes, source_name, limits, cancelled);
    }
    if crate::tiff_layered::sniff_tiff(bytes) {
        return crate::tiff_layered::import_layered_tiff_bytes(bytes, source_name, limits, cancelled);
    }
    if !sniff_psd(bytes) {
        return Err(PsdImportError::NotPsd);
    }
    if bytes.len() as u64 > limits.max_file_bytes {
        return Err(PsdImportError::MemoryLimitExceeded {
            estimated_bytes: bytes.len() as u64,
            budget_bytes: limits.max_file_bytes,
        });
    }

    let header = Header::from_bytes(bytes).map_err(PsdImportError::Parse)?;
    preflight_header(&header, limits)?;
    let head_view = HeadView::from_bytes(bytes).map_err(PsdImportError::Parse)?;
    preflight_head_view(&head_view, limits)?;
    let icc_owned = head_view
        .resources_limited(MAX_RESOURCE_RECORDS)
        .find_map(|res| match res {
            Ok(r) if r.id == res_ids::ICC_PROFILE && !r.data.is_empty() => Some(r.data),
            _ => None,
        });
    let color_plan = PsdColorPlan::from_header_and_icc(&header, icc_owned)?;

    let mut salvaged = false;
    let mut preflight_error: Option<PsdImportError> = None;
    let need_merged = |parsed: &PsdFile| {
        color_plan.flattened_mode_label.is_none()
            || parsed.header.color_mode.color_channels().is_some_and(|cc| {
                usize::from(parsed.header.channels)
                    > usize::from(cc) + usize::from(parsed.merged_has_alpha())
            })
    };
    let (file, decoded_merged, merged_damaged) = match PsdFile::from_bytes_and_merged_preflight(
        bytes,
        |parsed| {
            if let Err(err) = preflight_file(parsed, color_plan.document_color.depth, true, limits, cancelled) {
                preflight_error = Some(err);
                return Err(psd_format::PsdError::Unsupported("preflight".into()));
            }
            Ok(need_merged(parsed))
        },
        |parsed| !parsed.layers().is_empty(),
    ) {
        Ok((file, Some(Ok(buf)))) => (file, Some(buf), false),
        Ok((file, Some(Err(_)))) => (file, None, true),
        Ok((file, None)) => (file, None, false),
        Err(parse_err) => {
            if let Some(err) = preflight_error.take() {
                return Err(err);
            }
            preflight_flattened_bytes(bytes.len() as u64, &header, color_plan.document_color.depth, limits)?;
            match PsdFile::from_bytes_salvaging(bytes) {
                Ok((file, Some(_))) => {
                    salvaged = true;
                    let merged = if need_merged(&file) {
                        file.decode_merged().ok()
                    } else {
                        None
                    };
                    (file, merged, false)
                }
                _ => return Err(PsdImportError::Parse(parse_err)),
            }
        }
    };

    preflight_file(&file, color_plan.document_color.depth, true, limits, cancelled)?;
    import_parsed_file(
        &file,
        source_name,
        &color_plan,
        limits,
        salvaged,
        decoded_merged.as_deref(),
        merged_damaged,
        &SkippedResourceExtras::default(),
        cancelled,
    )
}

pub fn import_psd_source(
    source: Source,
    source_name: &str,
    limits: &PsdImportLimits,
    cancelled: &AtomicBool,
) -> Result<PsdImportOutcome, PsdImportError> {
    check_cancelled(cancelled)?;
    let source_len = source.get().len();
    if source_len < 6 {
        return Err(PsdImportError::NotPsd);
    }
    let mut probe_len = source_len.min(PSD_HEADER_BYTES as u64) as usize;
    let mut magic = [0u8; SNIFF_PREFIX_BYTES];
    source
        .get()
        .read_at(0, &mut magic[..probe_len])
        .map_err(PsdImportError::Parse)?;
    if crate::procreate::is_zip(&magic[..probe_len]) {
        let header_len = probe_len;
        probe_len = source_len.min(SNIFF_PREFIX_BYTES as u64) as usize;
        source
            .get()
            .read_at(header_len as u64, &mut magic[header_len..probe_len])
            .map_err(PsdImportError::Parse)?;
    }
    if crate::clip::sniff_clip(&magic[..probe_len]) {
        return crate::clip::import_clip_source(source, source_name, limits, cancelled);
    }
    if crate::procreate::may_be_procreate(&magic[..probe_len]) {
        return crate::procreate::import_procreate_source(source, source_name, limits, cancelled);
    }
    if crate::tiff_layered::sniff_tiff(&magic[..probe_len]) {
        return crate::tiff_layered::import_layered_tiff_source(source, source_name, limits, cancelled);
    }
    if !sniff_psd(&magic[..probe_len]) {
        return Err(PsdImportError::NotPsd);
    }
    if source_len > limits.max_file_bytes {
        return Err(PsdImportError::MemoryLimitExceeded {
            estimated_bytes: source_len,
            budget_bytes: limits.max_file_bytes,
        });
    }
    let header = Header::from_source(&source).map_err(PsdImportError::Parse)?;
    preflight_header(&header, limits)?;

    let (head_limits, head_budget) = head_read_limits(limits);
    let mut skipped_extras = SkippedResourceExtras::default();
    let mut largest_kept_resource = 0u64;
    let head = Head::from_source_filtered(&source, head_limits, |id, data_len| {
        if keep_import_resource(id, data_len, &mut skipped_extras) {
            largest_kept_resource = largest_kept_resource.max(data_len);
            true
        } else {
            false
        }
    })
    .map_err(|err| match err {
        psd_format::PsdError::LimitExceeded(_) => PsdImportError::MemoryLimitExceeded {
            estimated_bytes: largest_kept_resource.max(head_budget.saturating_add(1)),
            budget_bytes: head_budget,
        },
        other => PsdImportError::Parse(other),
    })?;
    let icc = head
        .resource(res_ids::ICC_PROFILE)
        .map(|r| r.data.as_slice());
    let color_plan = PsdColorPlan::from_header_and_icc(&head.header, icc)?;

    let need_merged = |parsed: &PsdFile| {
        color_plan.flattened_mode_label.is_none()
            || parsed.header.color_mode.color_channels().is_some_and(|cc| {
                usize::from(parsed.header.channels)
                    > usize::from(cc) + usize::from(parsed.merged_has_alpha())
            })
    };
    let mut salvaged = false;
    let mut preflight_error: Option<PsdImportError> = None;
    let (file, decoded_merged, merged_damaged) = match PsdFile::from_source_with_head_preflight(
        source.clone(),
        head,
        |parsed| {
            if let Err(err) = preflight_file(parsed, color_plan.document_color.depth, true, limits, cancelled) {
                preflight_error = Some(err);
                return Err(psd_format::PsdError::Unsupported("preflight".into()));
            }
            Ok(need_merged(parsed))
        },
        |parsed| !parsed.layers().is_empty(),
        cancelled,
    ) {
        Ok((file, Some(Ok(buf)))) => (file, Some(buf), false),
        Ok((file, Some(Err(_)))) => (file, None, true),
        Ok((file, None)) => (file, None, false),
        Err(err) => {
            if let Some(preflight) = preflight_error.take() {
                return Err(preflight);
            }
            check_cancelled(cancelled)?;
            let budget = preflight_flattened_bytes(source_len, &header, color_plan.document_color.depth, limits)?;
            let combined = source_len.saturating_add(estimate_merged_working_bytes(&header, color_plan.document_color.depth));
            if combined > budget {
                return Err(PsdImportError::MemoryLimitExceeded {
                    estimated_bytes: combined,
                    budget_bytes: budget,
                });
            }
            let raw = source
                .read_vec(0, source_len)
                .map_err(PsdImportError::Parse)?;
            match PsdFile::from_bytes_salvaging(&raw) {
                Ok((file, Some(_))) => {
                    salvaged = true;
                    let merged = if need_merged(&file) {
                        file.decode_merged().ok()
                    } else {
                        None
                    };
                    (file, merged, false)
                }
                _ => return Err(PsdImportError::Parse(err)),
            }
        }
    };

    preflight_file(&file, color_plan.document_color.depth, true, limits, cancelled)?;
    import_parsed_file(
        &file,
        source_name,
        &color_plan,
        limits,
        salvaged,
        decoded_merged.as_deref(),
        merged_damaged,
        &skipped_extras,
        cancelled,
    )
}

#[cfg(not(target_arch = "wasm32"))]
struct ChannelReadAtState {
    req_tx: std::sync::mpsc::SyncSender<(u64, Vec<u8>)>,
    rep_rx: std::sync::mpsc::Receiver<(psd_format::Result<()>, Vec<u8>)>,
    scratch: Vec<u8>,
}

#[cfg(not(target_arch = "wasm32"))]
struct ChannelReadAt {
    state: std::sync::Mutex<ChannelReadAtState>,
    len: u64,
}

#[cfg(not(target_arch = "wasm32"))]
impl psd_format::ReadAt for ChannelReadAt {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> psd_format::Result<()> {
        if offset
            .checked_add(buf.len() as u64)
            .is_none_or(|end| end > self.len)
        {
            return Err(psd_format::PsdError::UnexpectedEof {
                offset: usize::try_from(offset).unwrap_or(usize::MAX),
                needed: buf.len(),
            });
        }
        if buf.is_empty() {
            return Ok(());
        }
        const CHUNK: usize = 64 * 1024;
        let mut guard = self
            .state
            .lock()
            .map_err(|_| psd_format::PsdError::Read("PSD reader poisoned".into()))?;
        let mut done = 0usize;
        while done < buf.len() {
            let want = (buf.len() - done).min(CHUNK);
            let mut chunk = std::mem::take(&mut guard.scratch);
            chunk.resize(want, 0);
            guard
                .req_tx
                .send((offset + done as u64, chunk))
                .map_err(|_| psd_format::PsdError::Read("PSD reader closed".into()))?;
            let (res, returned) = guard
                .rep_rx
                .recv()
                .map_err(|_| psd_format::PsdError::Read("PSD reader closed".into()))?;
            guard.scratch = returned;
            res?;
            buf[done..done + want].copy_from_slice(&guard.scratch[..want]);
            done += want;
        }
        Ok(())
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn import_psd_seekable_reader<R: std::io::Read + std::io::Seek>(
    mut reader: R,
    len: u64,
    source_name: &str,
    limits: &PsdImportLimits,
    cancelled: &AtomicBool,
) -> Result<PsdImportOutcome, PsdImportError> {
    check_cancelled(cancelled)?;
    if len < 6 {
        return Err(PsdImportError::NotPsd);
    }
    reader
        .seek(std::io::SeekFrom::Start(0))
        .map_err(|e| PsdImportError::Parse(psd_format::PsdError::Read(e.to_string())))?;
    let probe = read_sniff_prefix(&mut reader).map_err(|err| {
        if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            PsdImportError::Cancelled
        } else {
            err
        }
    })?;
    let is_tiff = crate::tiff_layered::sniff_tiff(&probe);
    if len > limits.max_file_bytes {
        return Err(if is_tiff {
            PsdImportError::NotPsd
        } else {
            PsdImportError::MemoryLimitExceeded {
                estimated_bytes: len,
                budget_bytes: limits.max_file_bytes,
            }
        });
    }
    let is_clip = crate::clip::sniff_clip(&probe)
        || crate::procreate::may_be_procreate(&probe)
        || is_tiff;
    if !is_clip && !sniff_psd(&probe) {
        return Err(PsdImportError::NotPsd);
    }
    if !is_clip {
        let header = Header::from_bytes(&probe).map_err(PsdImportError::Parse)?;
        preflight_header(&header, limits)?;
    }

    let (req_tx, req_rx) = std::sync::mpsc::sync_channel::<(u64, Vec<u8>)>(1);
    let (rep_tx, rep_rx) = std::sync::mpsc::sync_channel::<(psd_format::Result<()>, Vec<u8>)>(1);
    let source = Source::new(ChannelReadAt {
        state: std::sync::Mutex::new(ChannelReadAtState {
            req_tx,
            rep_rx,
            scratch: Vec::new(),
        }),
        len,
    });

    let result = std::thread::scope(|scope| {
        let worker = scope.spawn(move || import_psd_source(source, source_name, limits, cancelled));
        while let Ok((offset, mut chunk)) = req_rx.recv() {
            let res = (|| -> psd_format::Result<()> {
                reader
                    .seek(std::io::SeekFrom::Start(offset))
                    .map_err(|e| psd_format::PsdError::Read(e.to_string()))?;
                reader.read_exact(&mut chunk).map_err(|e| {
                    if e.kind() == std::io::ErrorKind::UnexpectedEof {
                        psd_format::PsdError::UnexpectedEof {
                            offset: usize::try_from(offset).unwrap_or(usize::MAX),
                            needed: chunk.len(),
                        }
                    } else {
                        psd_format::PsdError::Read(e.to_string())
                    }
                })
            })();
            if rep_tx.send((res, chunk)).is_err() {
                break;
            }
        }
        drop(rep_tx);
        match worker.join() {
            Ok(outcome) => outcome,
            Err(payload) => std::panic::resume_unwind(payload),
        }
    });
    if result.is_err() {
        check_cancelled(cancelled)?;
    }
    result
}

#[cfg(target_arch = "wasm32")]
fn import_psd_seekable_reader<R: std::io::Read + std::io::Seek>(
    mut reader: R,
    len: u64,
    source_name: &str,
    limits: &PsdImportLimits,
    cancelled: &AtomicBool,
) -> Result<PsdImportOutcome, PsdImportError> {
    check_cancelled(cancelled)?;
    if len < 6 {
        return Err(PsdImportError::NotPsd);
    }
    if len > limits.max_file_bytes {
        return Err(PsdImportError::MemoryLimitExceeded {
            estimated_bytes: len,
            budget_bytes: limits.max_file_bytes,
        });
    }
    reader
        .seek(std::io::SeekFrom::Start(0))
        .map_err(|e| PsdImportError::Parse(psd_format::PsdError::Read(e.to_string())))?;
    let budget = effective_memory_budget(limits).min(limits.max_file_bytes);
    let raw = read_section_bounded(&mut reader, len, budget, cancelled)?;
    import_psd_bytes(&raw, source_name, limits, cancelled)
}

#[cfg(any(unix, windows))]
fn psd_spool_directory() -> std::path::PathBuf {
    layer_core::temp_files::directory()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_else(|_| std::env::temp_dir())
}

#[cfg(any(unix, windows))]
fn map_spool_error<E: std::fmt::Display>(
    err: layer_core::package::spool::SpoolError<E>,
    max_file_bytes: u64,
) -> PsdImportError {
    match err {
        layer_core::package::spool::SpoolError::Cancelled => PsdImportError::Cancelled,
        layer_core::package::spool::SpoolError::LimitExceeded => {
            PsdImportError::MemoryLimitExceeded {
                estimated_bytes: max_file_bytes.saturating_add(1),
                budget_bytes: max_file_bytes,
            }
        }
        layer_core::package::spool::SpoolError::StorageUnavailable => {
            PsdImportError::StorageUnavailable
        }
        layer_core::package::spool::SpoolError::Facts(err) => {
            PsdImportError::Io(err.to_string())
        }
        layer_core::package::spool::SpoolError::Read(err)
        | layer_core::package::spool::SpoolError::Write(err) => {
            PsdImportError::Io(err.to_string())
        }
    }
}

#[cfg(any(unix, windows))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn import_psd_non_seekable_in<R: std::io::Read, E: std::fmt::Display>(
    mut reader: R,
    source_name: &str,
    limits: &PsdImportLimits,
    cancelled: &AtomicBool,
    spool_dir: &std::path::Path,
    chunk_bytes: u64,
    budget: layer_core::package::storage_budget::StorageBudget,
    sample_facts: impl FnOnce(
        &std::path::Path,
    ) -> Result<layer_core::package::storage_budget::StorageFacts, E>,
) -> Result<PsdImportOutcome, PsdImportError> {
    let header_bytes = read_sniff_prefix(&mut reader).map_err(|err| {
        if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            PsdImportError::Cancelled
        } else {
            err
        }
    })?;
    let is_clip = crate::clip::sniff_clip(&header_bytes)
        || crate::procreate::may_be_procreate(&header_bytes)
        || crate::tiff_layered::sniff_tiff(&header_bytes);
    if !is_clip && !sniff_psd(&header_bytes) {
        return Err(PsdImportError::NotPsd);
    }
    if !is_clip {
        let header = Header::from_bytes(&header_bytes).map_err(PsdImportError::Parse)?;
        preflight_header(&header, limits)?;
    }
    let spool = layer_core::package::spool::BoundedSpool::new(
        layer_core::package::spool::SpoolDestination::Temporary {
            directory: spool_dir,
            prefix: "psd-pipe",
        },
        limits.max_file_bytes,
        chunk_bytes,
        budget,
        sample_facts,
    )
    .map_err(|err| map_spool_error(err, limits.max_file_bytes))?;
    let mut chained = std::io::Read::chain(header_bytes.as_slice(), &mut reader);
    let mut spooled = spool
        .copy(&mut chained, cancelled)
        .map_err(|err| map_spool_error(err, limits.max_file_bytes))?;
    let file = spooled
        .take_file()
        .ok_or_else(|| PsdImportError::Io("Spooled PSD file unavailable".into()))?;
    let result = {
        let source = Source::new(
            psd_format::FileSource::new(file)
                .map_err(|e| PsdImportError::Io(e.to_string()))?,
        );
        import_psd_source(source, source_name, limits, cancelled)
    };
    drop(spooled);
    result
}

pub fn import_psd_reader<R: std::io::Read + std::io::Seek>(
    mut reader: R,
    source_name: &str,
    limits: &PsdImportLimits,
    cancelled: &AtomicBool,
) -> Result<PsdImportOutcome, PsdImportError> {
    check_cancelled(cancelled)?;
    match reader.seek(std::io::SeekFrom::End(0)) {
        Ok(len) => import_psd_seekable_reader(reader, len, source_name, limits, cancelled),
        Err(seek_err) => {
            #[cfg(any(unix, windows))]
            {
                let _ = seek_err;
                let dir = psd_spool_directory();
                import_psd_non_seekable_in(
                    reader,
                    source_name,
                    limits,
                    cancelled,
                    &dir,
                    layer_core::package::spool::SPOOL_CHUNK_BYTES,
                    layer_core::package::storage_budget::StorageBudget::process(),
                    layer_core::package::storage_budget::storage_facts_for_path,
                )
            }
            #[cfg(not(any(unix, windows)))]
            {
                Err(PsdImportError::Parse(psd_format::PsdError::Read(
                    seek_err.to_string(),
                )))
            }
        }
    }
}

pub fn import_psd_flattened_image(
    bytes: &[u8],
    limits: &PsdImportLimits,
    cancelled: &AtomicBool,
) -> Result<SavedComposite, PsdImportError> {
    check_cancelled(cancelled)?;
    if crate::clip::sniff_clip(bytes) {
        return crate::clip::import_clip_flattened_image_bytes(bytes, limits, cancelled);
    }
    if crate::procreate::may_be_procreate(bytes) {
        return crate::procreate::import_procreate_flattened_image_bytes(bytes, limits, cancelled);
    }
    if !sniff_psd(bytes) {
        return Err(PsdImportError::NotPsd);
    }
    if bytes.len() as u64 > limits.max_file_bytes {
        return Err(PsdImportError::MemoryLimitExceeded {
            estimated_bytes: bytes.len() as u64,
            budget_bytes: limits.max_file_bytes,
        });
    }
    let header = Header::from_bytes(bytes).map_err(PsdImportError::Parse)?;
    let budget = preflight_flattened_bytes(bytes.len() as u64, &header, unconverted_depth(&header), limits)?;
    let head_view = HeadView::from_bytes(bytes).map_err(PsdImportError::Parse)?;
    let head_budget = budget.saturating_sub(estimate_merged_working_bytes(&header, unconverted_depth(&header)));
    let mut head_retained = head_view.color_mode_data.len() as u64;
    if head_retained > head_budget {
        return Err(PsdImportError::MemoryLimitExceeded {
            estimated_bytes: head_retained,
            budget_bytes: head_budget,
        });
    }
    let mut icc = None;
    for item in head_view.resources_limited(MAX_RESOURCE_RECORDS) {
        let resource = item.map_err(PsdImportError::Parse)?;
        if keep_flattened_resource(resource.id) {
            let entry_bytes = (std::mem::size_of::<ImageResource>() as u64)
                .saturating_add(resource.name.len() as u64)
                .saturating_add(resource.data.len() as u64);
            head_retained = head_retained.saturating_add(entry_bytes);
            if head_retained > head_budget {
                return Err(PsdImportError::MemoryLimitExceeded {
                    estimated_bytes: head_retained,
                    budget_bytes: head_budget,
                });
            }
            if resource.id == res_ids::ICC_PROFILE && !resource.data.is_empty() && icc.is_none() {
                icc = Some(resource.data);
            }
        }
    }
    let color_plan = PsdColorPlan::from_header_and_icc(&header, icc)?;
    let stored = color_plan.document_color.depth;
    let head_budget = budget.saturating_sub(estimate_merged_working_bytes(&header, stored));
    if head_retained > head_budget {
        return Err(PsdImportError::MemoryLimitExceeded {
            estimated_bytes: head_retained,
            budget_bytes: head_budget,
        });
    }

    let want_merged = color_plan.flattened_mode_label.is_none();
    let mut preflight_error: Option<PsdImportError> = None;
    let (file, decoded_merged) = match PsdFile::from_bytes_and_merged_preflight(
        bytes,
        |parsed| {
            if let Err(err) = preflight_flattened_bytes(bytes.len() as u64, &parsed.header, stored, limits) {
                preflight_error = Some(err);
                return Err(psd_format::PsdError::Unsupported("preflight".into()));
            }
            Ok(want_merged)
        },
        |_| false,
    ) {
        Ok((file, Some(Ok(buf)))) => (file, Some(buf)),
        Ok((file, _)) => (file, None),
        Err(err) => {
            if let Some(preflight) = preflight_error.take() {
                return Err(preflight);
            }
            match PsdFile::from_bytes_salvaging(bytes) {
                Ok((file, _)) => {
                    let merged = if want_merged {
                        file.decode_merged().ok()
                    } else {
                        None
                    };
                    (file, merged)
                }
                Err(_) => return Err(PsdImportError::Parse(err)),
            }
        }
    };
    let max_bytes = usize::try_from(limits.project.asset_bytes.min(budget)).unwrap_or(usize::MAX);
    decode_saved_composite(&file, &color_plan, decoded_merged.as_deref(), max_bytes, cancelled)?
        .ok_or(PsdImportError::NoMergedImage)
}

fn read_exact_checked(
    reader: &mut (impl std::io::Read + std::io::Seek),
    buf: &mut [u8],
) -> Result<(), PsdImportError> {
    reader
        .read_exact(buf)
        .map_err(|err| PsdImportError::Io(err.to_string()))
}

fn read_section_bounded(
    reader: &mut (impl std::io::Read + std::io::Seek),
    len: u64,
    budget: u64,
    cancelled: &AtomicBool,
) -> Result<Vec<u8>, PsdImportError> {
    if len > budget {
        return Err(PsdImportError::MemoryLimitExceeded {
            estimated_bytes: len,
            budget_bytes: budget,
        });
    }
    let target = usize::try_from(len).map_err(|_| PsdImportError::MemoryLimitExceeded {
        estimated_bytes: len,
        budget_bytes: budget,
    })?;
    let mut out = Vec::new();
    out.try_reserve_exact(target)
        .map_err(|_| PsdImportError::MemoryLimitExceeded {
            estimated_bytes: len,
            budget_bytes: budget,
        })?;
    let mut remaining = target;
    let mut chunk = [0u8; 64 * 1024];
    while remaining > 0 {
        check_cancelled(cancelled)?;
        let want = remaining.min(chunk.len());
        let n = reader
            .read(&mut chunk[..want])
            .map_err(|err| PsdImportError::Io(err.to_string()))?;
        if n == 0 {
            let pos = usize::try_from(reader.stream_position().unwrap_or(0)).unwrap_or(usize::MAX);
            return Err(PsdImportError::Parse(psd_format::PsdError::UnexpectedEof {
                offset: pos,
                needed: remaining,
            }));
        }
        out.extend_from_slice(&chunk[..n]);
        remaining -= n;
    }
    Ok(out)
}

fn read_len_field(
    reader: &mut (impl std::io::Read + std::io::Seek),
    psb: bool,
) -> Result<u64, PsdImportError> {
    if psb {
        let mut buf = [0u8; 8];
        read_exact_checked(reader, &mut buf)?;
        Ok(u64::from_be_bytes(buf))
    } else {
        let mut buf = [0u8; 4];
        read_exact_checked(reader, &mut buf)?;
        Ok(u64::from(u32::from_be_bytes(buf)))
    }
}

fn is_psb_64bit_block(key: [u8; 4]) -> bool {
    matches!(
        &key,
        b"LMsk"
            | b"Lr16"
            | b"Lr32"
            | b"Layr"
            | b"Mt16"
            | b"Mt32"
            | b"Mtrn"
            | b"Alph"
            | b"FMsk"
            | b"lnk2"
            | b"FEid"
            | b"FXid"
            | b"PxSD"
            | b"cinf"
    )
}

struct ScannedLayerTransparency {
    has_layer_info: bool,
    merged_alpha: bool,
    has_marker: bool,
    in_global_block: bool,
    mask_length_cut: bool,
}

fn scan_layer_section_transparency(
    reader: &mut (impl std::io::Read + std::io::Seek),
    section_start: u64,
    section_len: u64,
    psb: bool,
    cancelled: &AtomicBool,
) -> Result<ScannedLayerTransparency, PsdImportError> {
    use std::io::SeekFrom;
    let mut result = ScannedLayerTransparency {
        has_layer_info: false,
        merged_alpha: false,
        has_marker: false,
        in_global_block: false,
        mask_length_cut: false,
    };
    let section_end = section_start
        .checked_add(section_len)
        .ok_or(PsdImportError::Parse(psd_format::PsdError::UnexpectedEof {
            offset: usize::try_from(section_start).unwrap_or(usize::MAX),
            needed: usize::try_from(section_len).unwrap_or(usize::MAX),
        }))?;
    if section_len == 0 {
        return Ok(result);
    }
    let len_bytes = if psb { 8u64 } else { 4u64 };
    if section_len < len_bytes {
        reader
            .seek(SeekFrom::Start(section_end))
            .map_err(|e| PsdImportError::Io(e.to_string()))?;
        return Ok(result);
    }
    let layer_info_len = read_len_field(reader, psb)?;
    let layer_info_start = reader
        .stream_position()
        .map_err(|e| PsdImportError::Io(e.to_string()))?;
    let padded_layer_info = layer_info_len.saturating_add(layer_info_len & 1);
    let after_layer_info = layer_info_start
        .checked_add(padded_layer_info)
        .filter(|&end| end <= section_end)
        .unwrap_or(section_end);
    if layer_info_len >= 2 && layer_info_start + 2 <= section_end {
        result.has_layer_info = true;
        let mut count_bytes = [0u8; 2];
        read_exact_checked(reader, &mut count_bytes)?;
        if i16::from_be_bytes(count_bytes) < 0 {
            result.merged_alpha = true;
        }
    }
    reader
        .seek(SeekFrom::Start(after_layer_info))
        .map_err(|e| PsdImportError::Io(e.to_string()))?;

    let pos = reader
        .stream_position()
        .map_err(|e| PsdImportError::Io(e.to_string()))?;
    if pos + 4 <= section_end {
        let mut mask_len_bytes = [0u8; 4];
        read_exact_checked(reader, &mut mask_len_bytes)?;
        let mask_len = u64::from(u32::from_be_bytes(mask_len_bytes));
        let after_mask = (pos + 4)
            .checked_add(mask_len)
            .filter(|&end| end <= section_end)
            .unwrap_or(section_end);
        reader
            .seek(SeekFrom::Start(after_mask))
            .map_err(|e| PsdImportError::Io(e.to_string()))?;
    } else {
        result.mask_length_cut = pos < section_end;
    }

    loop {
        check_cancelled(cancelled)?;
        let pos = reader
            .stream_position()
            .map_err(|e| PsdImportError::Io(e.to_string()))?;
        if pos + 12 > section_end {
            break;
        }
        let mut sig_key = [0u8; 8];
        read_exact_checked(reader, &mut sig_key)?;
        if &sig_key[0..4] != b"8BIM" && &sig_key[0..4] != b"8B64" {
            break;
        }
        let key: [u8; 4] = [sig_key[4], sig_key[5], sig_key[6], sig_key[7]];
        let wide = psb && is_psb_64bit_block(key);
        let len_size = if wide { 8u64 } else { 4u64 };
        if pos + 8 + len_size > section_end {
            break;
        }
        let block_len = read_len_field(reader, wide)?;
        let data_start = reader
            .stream_position()
            .map_err(|e| PsdImportError::Io(e.to_string()))?;
        let padded = block_len.saturating_add((4 - (block_len % 4)) % 4);
        let Some(next_pos) = data_start.checked_add(padded) else {
            break;
        };
        if next_pos > section_end {
            break;
        }
        if matches!(&key, b"Mtrn" | b"Mt16" | b"Mt32") {
            result.has_marker = true;
        } else if matches!(&key, b"Lr16" | b"Lr32") {
            result.has_layer_info = true;
            result.in_global_block = true;
            if block_len >= 2 {
                let mut count_bytes = [0u8; 2];
                read_exact_checked(reader, &mut count_bytes)?;
                if i16::from_be_bytes(count_bytes) < 0 {
                    result.merged_alpha = true;
                }
            }
        }
        reader
            .seek(SeekFrom::Start(next_pos))
            .map_err(|e| PsdImportError::Io(e.to_string()))?;
    }

    reader
        .seek(SeekFrom::Start(section_end))
        .map_err(|e| PsdImportError::Io(e.to_string()))?;
    Ok(result)
}

pub fn import_psd_flattened_image_from_reader<R: std::io::Read + std::io::Seek>(
    reader: &mut R,
    limits: &PsdImportLimits,
    cancelled: &AtomicBool,
) -> Result<SavedComposite, PsdImportError> {
    use std::io::SeekFrom;
    check_cancelled(cancelled)?;
    let seek_bounds = (|| -> std::io::Result<(u64, u64)> {
        let start = reader.stream_position()?;
        let total_end = reader.seek(SeekFrom::End(0))?;
        reader.seek(SeekFrom::Start(start))?;
        Ok((start, total_end))
    })();
    match seek_bounds {
        Ok((start, total_end)) => {
            import_psd_flattened_image_from_seekable(reader, start, total_end, limits, cancelled)
        }
        Err(seek_err) => {
            #[cfg(any(unix, windows))]
            {
                let _ = seek_err;
                let header_bytes = read_sniff_prefix(reader)?;
                let is_clip = crate::clip::sniff_clip(&header_bytes)
                    || crate::procreate::may_be_procreate(&header_bytes);
                if !is_clip && !sniff_psd(&header_bytes) {
                    return Err(PsdImportError::NotPsd);
                }
                if !is_clip {
                    let header = Header::from_bytes(&header_bytes).map_err(PsdImportError::Parse)?;
                    preflight_flattened_bytes(0, &header, unconverted_depth(&header), limits)?;
                }
                let dir = psd_spool_directory();
                let spool = layer_core::package::spool::BoundedSpool::new(
                    layer_core::package::spool::SpoolDestination::Temporary {
                        directory: &dir,
                        prefix: "psd-pipe",
                    },
                    limits.max_file_bytes,
                    layer_core::package::spool::SPOOL_CHUNK_BYTES,
                    layer_core::package::storage_budget::StorageBudget::process(),
                    layer_core::package::storage_budget::storage_facts_for_path,
                )
                .map_err(|err| map_spool_error(err, limits.max_file_bytes))?;
                let mut chained = std::io::Read::chain(header_bytes.as_slice(), reader);
                let mut spooled = spool
                    .copy(&mut chained, cancelled)
                    .map_err(|err| map_spool_error(err, limits.max_file_bytes))?;
                let total_end = spooled.written();
                import_psd_flattened_image_from_seekable(
                    &mut spooled,
                    0,
                    total_end,
                    limits,
                    cancelled,
                )
            }
            #[cfg(not(any(unix, windows)))]
            {
                Err(PsdImportError::Io(seek_err.to_string()))
            }
        }
    }
}

fn import_psd_flattened_image_from_seekable<R: std::io::Read + std::io::Seek>(
    reader: &mut R,
    start: u64,
    total_end: u64,
    limits: &PsdImportLimits,
    cancelled: &AtomicBool,
) -> Result<SavedComposite, PsdImportError> {
    check_cancelled(cancelled)?;
    let total_len = total_end.saturating_sub(start);
    if total_len < PSD_HEADER_BYTES as u64 {
        return Err(PsdImportError::NotPsd);
    }
    let mut header_bytes = [0u8; PSD_HEADER_BYTES];
    read_exact_checked(reader, &mut header_bytes)?;
    if crate::clip::sniff_clip(&header_bytes) {
        return crate::clip::import_clip_flattened_image_from_seekable(
            reader, start, total_end, limits, cancelled,
        );
    }
    if crate::procreate::is_zip(&header_bytes) {
        return crate::procreate::import_procreate_flattened_image_from_seekable(
            reader, start, total_end, limits, cancelled,
        );
    }
    if !sniff_psd(&header_bytes) {
        return Err(PsdImportError::NotPsd);
    }
    let version = u16::from_be_bytes([header_bytes[4], header_bytes[5]]);
    let psb = match version {
        1 => false,
        2 => true,
        _ => return Err(PsdImportError::NotPsd),
    };
    let mut probe = Vec::with_capacity(38);
    probe.extend_from_slice(&header_bytes);
    probe.extend_from_slice(&[0u8; 12]);
    let probe_head = Head::from_bytes(&probe).map_err(PsdImportError::Parse)?;
    let budget = preflight_flattened_bytes(0, &probe_head.header, unconverted_depth(&probe_head.header), limits)?;
    let working_est = crate::limits::estimate_merged_working_bytes(&probe_head.header, unconverted_depth(&probe_head.header));
    let buffer_budget = budget.saturating_sub(working_est);

    let mut cm_len_bytes = [0u8; 4];
    read_exact_checked(reader, &mut cm_len_bytes)?;
    let cm_len = u64::from(u32::from_be_bytes(cm_len_bytes));
    let cm_data = read_section_bounded(reader, cm_len, buffer_budget, cancelled)?;

    let mut res_len_bytes = [0u8; 4];
    read_exact_checked(reader, &mut res_len_bytes)?;
    let res_len = u64::from(u32::from_be_bytes(res_len_bytes));
    let kept_resources = read_filtered_resources_from_reader(
        reader,
        res_len,
        limits.max_file_bytes,
        buffer_budget.saturating_sub(cm_data.len() as u64),
        cancelled,
        keep_flattened_resource,
    )?;
    let res_data = encode_resources_section(&kept_resources);
    let kept_res_len_bytes = (res_data.len() as u32).to_be_bytes();

    let mut head_buf = Vec::with_capacity(26 + 4 + cm_data.len() + 4 + res_data.len());
    head_buf.extend_from_slice(&header_bytes);
    head_buf.extend_from_slice(&cm_len_bytes);
    head_buf.extend_from_slice(&cm_data);
    head_buf.extend_from_slice(&kept_res_len_bytes);
    head_buf.extend_from_slice(&res_data);
    let head = Head::from_bytes(&head_buf).map_err(PsdImportError::Parse)?;
    if let Some(res) = head.resource(res_ids::VERSION_INFO)
        && let Some(Ok(psd_format::ResourceData::VersionInfo(v))) = res.parsed()
        && !v.has_real_merged_data
    {
        return Err(PsdImportError::NoMergedImage);
    }

    let layer_len = read_len_field(reader, psb)?;
    let layer_start = reader
        .stream_position()
        .map_err(|e| PsdImportError::Io(e.to_string()))?;
    let transparency =
        scan_layer_section_transparency(reader, layer_start, layer_len, psb, cancelled)?;

    let image_pos = reader
        .stream_position()
        .map_err(|e| PsdImportError::Io(e.to_string()))?;
    let image_len = total_end.saturating_sub(image_pos);
    let stored = PsdColorPlan::from_header_and_icc(&head.header, head.resource(res_ids::ICC_PROFILE).map(|r| r.data.as_slice()))?
        .document_color
        .depth;
    let remaining_budget = budget
        .saturating_sub(crate::limits::estimate_merged_working_bytes(&head.header, stored))
        .saturating_sub(head_buf.len() as u64);
    let image_data = read_section_bounded(reader, image_len, remaining_budget, cancelled)?;
    if transparency.mask_length_cut
        && let [high, low, planes @ ..] = image_data.as_slice()
        && !ImageData::raw_len_is_exact(Compression::from_u16(u16::from_be_bytes([*high, *low])), planes.len() as u64, &head.header)
            .map_err(PsdImportError::Parse)?
    {
        return Err(PsdImportError::Parse(psd_format::PsdError::Invalid(
            "the raw merged image does not fill the rest of the file".into(),
        )));
    }

    let mut synthetic_layer = Vec::new();
    if transparency.has_marker || transparency.merged_alpha {
        if psb {
            synthetic_layer.extend_from_slice(&0u64.to_be_bytes());
        } else {
            synthetic_layer.extend_from_slice(&0u32.to_be_bytes());
        }
        synthetic_layer.extend_from_slice(&0u32.to_be_bytes());
        synthetic_layer.extend_from_slice(b"8BIM");
        synthetic_layer.extend_from_slice(b"Mtrn");
        if psb {
            synthetic_layer.extend_from_slice(&0u64.to_be_bytes());
        } else {
            synthetic_layer.extend_from_slice(&0u32.to_be_bytes());
        }
    } else if transparency.has_layer_info && !transparency.in_global_block {
        if psb {
            synthetic_layer.extend_from_slice(&2u64.to_be_bytes());
        } else {
            synthetic_layer.extend_from_slice(&2u32.to_be_bytes());
        }
        synthetic_layer.extend_from_slice(&0i16.to_be_bytes());
        synthetic_layer.extend_from_slice(&0u32.to_be_bytes());
    }

    let mut compact = Vec::with_capacity(
        head_buf.len() + if psb { 8 } else { 4 } + synthetic_layer.len() + image_data.len(),
    );
    compact.extend_from_slice(&head_buf);
    if psb {
        compact.extend_from_slice(&(synthetic_layer.len() as u64).to_be_bytes());
    } else {
        compact.extend_from_slice(&(synthetic_layer.len() as u32).to_be_bytes());
    }
    compact.extend_from_slice(&synthetic_layer);
    compact.extend_from_slice(&image_data);
    drop(head_buf);
    drop(image_data);

    import_psd_flattened_image(&compact, limits, cancelled)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn import_built_psd_file(
    file: &PsdFile,
    source_name: &str,
    limits: &PsdImportLimits,
    layers_unreadable: bool,
    decoded_merged: Option<&[u8]>,
    clip_extras: &[Vec<crate::clip::map::ClipLayerExtra>],
    skipped_extras: &SkippedResourceExtras,
    cancelled: &AtomicBool,
) -> Result<PsdImportOutcome, PsdImportError> {
    preflight_header(&file.header, limits)?;
    let icc = file
        .resource(res_ids::ICC_PROFILE)
        .map(|r| r.data.as_slice());
    let color_plan = PsdColorPlan::from_header_and_icc(&file.header, icc)?;
    let decodes_merged = decoded_merged.is_some() || color_plan.flattened_mode_label.is_some();
    preflight_file(file, color_plan.document_color.depth, decodes_merged, limits, cancelled)?;
    import_parsed_file_with_clip_extras(
        file,
        source_name,
        &color_plan,
        limits,
        layers_unreadable,
        decoded_merged,
        false,
        skipped_extras,
        clip_extras,
        cancelled,
    )
}

#[allow(clippy::too_many_arguments)]
fn import_parsed_file(
    file: &PsdFile,
    source_name: &str,
    color_plan: &PsdColorPlan,
    limits: &PsdImportLimits,
    salvaged: bool,
    decoded_merged: Option<&[u8]>,
    merged_damaged: bool,
    skipped_extras: &SkippedResourceExtras,
    cancelled: &AtomicBool,
) -> Result<PsdImportOutcome, PsdImportError> {
    import_parsed_file_with_clip_extras(
        file,
        source_name,
        color_plan,
        limits,
        salvaged,
        decoded_merged,
        merged_damaged,
        skipped_extras,
        &[],
        cancelled,
    )
}

#[allow(clippy::too_many_arguments)]
fn import_parsed_file_with_clip_extras(
    file: &PsdFile,
    source_name: &str,
    color_plan: &PsdColorPlan,
    limits: &PsdImportLimits,
    mut salvaged: bool,
    decoded_merged: Option<&[u8]>,
    merged_damaged: bool,
    skipped_extras: &SkippedResourceExtras,
    clip_extras: &[Vec<crate::clip::map::ClipLayerExtra>],
    cancelled: &AtomicBool,
) -> Result<PsdImportOutcome, PsdImportError> {
    check_cancelled(cancelled)?;
    if file.unreadable_layer_block().is_some() {
        salvaged = true;
    }

    let budget_bytes = effective_memory_budget(limits);
    let max_dim = limits.project.dimension.min(layer_core::MAX_EXTENT);
    let canvas_size = [file.header.width, file.header.height];
    let mut artwork = Artwork::new(canvas_size)
        .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;

    {
        let comp = artwork
            .compositions
            .get_mut(artwork.root)
            .ok_or_else(|| PsdImportError::DocumentValidation("Missing root composition".into()))?;
        comp.color = color_plan.document_color;
        comp.blend = color_plan.blend_space;
        comp.resolution = parse_resolution(file);
    }

    let exif = file.resource(res_ids::EXIF).map(|r| r.data.as_slice());
    let xmp = file.resource(res_ids::XMP).map(|r| r.data.clone());
    let iptc = file.resource(1028).map(|r| r.data.clone());
    artwork.metadata = Arc::new(layer_color::photo::collect_metadata_blocks(exif, xmp, iptc));

    let (rulers, dropped_guides) = parse_guides(file);
    if !rulers.is_empty() {
        artwork
            .guides
            .insert(PortableId::random(), Guides { rulers })
            .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;
    }

    let mut report = ImportReport {
        source_name: layer_core::authored::bound_report_string(source_name),
        items: Vec::new(),
        extras: DocumentExtrasCounts {
            dropped_guides,
            ..DocumentExtrasCounts::default()
        },
        has_saved_composite: false,
    };

    if let Some(conversion) = &color_plan.conversion_report {
        let kind = if conversion.assumed {
            ReportKind::AssumedColorConverted {
                from: conversion.from.clone(),
                to: conversion.to.clone(),
            }
        } else {
            ReportKind::ColorConverted {
                from: conversion.from.clone(),
                to: conversion.to.clone(),
            }
        };
        report.push_document(kind);
    }
    if let Some(profile) = &color_plan.hdr_lut_profile_approximated {
        report.push_document(ReportKind::HdrLutProfileApproximated {
            profile: profile.clone(),
        });
    }
    if let Some(mode) = color_plan.flattened_mode_label {
        report.push_document(ReportKind::FlattenedColorMode {
            mode: mode.to_string(),
        });
    }
    if salvaged {
        report.push_document(ReportKind::DamagedLayersSalvaged);
    }
    if skipped_extras.groups {
        report.push_document(ReportKind::DamagedGroupsSkipped);
    }

    collect_document_extras(file, &mut report.extras);
    report.extras.paths = report.extras.paths.saturating_add(skipped_extras.paths);
    if skipped_extras.timeline {
        report.extras.timeline = report.extras.timeline.max(1);
    }
    report.extras.drawing_guides = report.extras.drawing_guides.saturating_add(skipped_extras.drawing_guides);
    report.extras.reference_layers = report.extras.reference_layers.saturating_add(skipped_extras.reference_layers);
    report.extras.reference_images = report.extras.reference_images.saturating_add(skipped_extras.reference_images);

    let max_source_bytes =
        usize::try_from(limits.project.asset_bytes.min(budget_bytes)).unwrap_or(usize::MAX);
    let saved_composite = decode_saved_composite(
        file,
        color_plan,
        decoded_merged,
        max_source_bytes,
        cancelled,
    )?;
    report.has_saved_composite = saved_composite.is_some();

    let decoded_alpha =
        decode_alpha_channels_as_selections(file, decoded_merged, budget_bytes, cancelled)?;
    let alpha_selections = decoded_alpha.selections;
    report.extras.spot_channels = report
        .extras
        .spot_channels
        .saturating_add(decoded_alpha.spot_channels)
        .saturating_add(skipped_extras.spot_channels);
    if !skipped_extras.skipped_channels.is_empty() {
        report.push_document(ReportKind::DamagedChannelsSkipped {
            count: u32::try_from(skipped_extras.skipped_channels.len()).unwrap_or(u32::MAX),
            channels: skipped_extras.skipped_channels.clone(),
        });
    } else if decoded_alpha.damaged_channels > 0 {
        report.push_document(ReportKind::DamagedChannelsSkipped {
            count: decoded_alpha.damaged_channels,
            channels: decoded_alpha.damaged_channel_names,
        });
    } else if merged_damaged && file.has_real_merged_data() != Some(false) {
        let channels = merged_channel_names(file);
        report.push_document(ReportKind::DamagedChannelsSkipped {
            count: u32::try_from(channels.len()).unwrap_or(u32::from(file.header.channels.max(1))),
            channels,
        });
    }

    let root_stack = artwork
        .compositions
        .get(artwork.root)
        .ok_or_else(|| PsdImportError::DocumentValidation("Missing root composition".into()))?
        .result;

    let mut root_entries_front_to_back: Vec<OccurrenceHandle> = Vec::new();

    if color_plan.flattened_mode_label.is_some() || file.layers().is_empty() || salvaged {
        if file.has_real_merged_data() == Some(false) {
            return Err(PsdImportError::NoMergedImage);
        }
        let paint =
            decode_flattened_paint_source(file, color_plan, decoded_merged, budget_bytes, cancelled)?;
        let paint_handle = artwork
            .paint
            .insert(PortableId::random(), paint)
            .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;
        let mut occ = Occurrence::new(OccurrenceContent::Paint(paint_handle), "Background");
        occ.color_reduction = color_plan.color_reduction();
        let occ_handle = artwork
            .occurrences
            .insert(PortableId::random(), occ)
            .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;
        root_entries_front_to_back.push(occ_handle);
    } else {
        let smart_cache = SmartFilterCache::from_file(file);
        let mut ctx = TreeBuildContext {
            file,
            color_plan,
            smart_cache: &smart_cache,
            shared_text: file.global_block(b"Txt2").and_then(|block| GlobalText::parse(&block.data)),
            artwork: &mut artwork,
            report: &mut report,
            clip_extras,
            linear_dodge: linear_dodge_blend(file),
            max_depth: max_kept_group_depth(limits),
            budget_bytes,
            asset_headroom: limits.project.asset_bytes,
            max_dim,
            cancelled,
        };
        let built = ctx.build_root_layers()?;
        root_entries_front_to_back.extend(built);
    }

    let mut selection_handles = Vec::new();
    for (name, saved) in alpha_selections {
        let sel_handle = artwork
            .selections
            .insert(PortableId::random(), saved)
            .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;
        let occ = Occurrence::new(
            OccurrenceContent::Selection(sel_handle),
            truncate_name(&name),
        );
        let occ_handle = artwork
            .occurrences
            .insert(PortableId::random(), occ)
            .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;
        root_entries_front_to_back.push(occ_handle);
        selection_handles.push(occ_handle);
    }

    artwork
        .stacks
        .get_mut(root_stack)
        .ok_or_else(|| PsdImportError::DocumentValidation("Missing root stack".into()))?
        .entries = root_entries_front_to_back;

    if !report.is_clean() {
        artwork
            .import_reports
            .insert(PortableId::random(), report.to_record(artwork.root))
            .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;
        for occ_id in report.marked_occurrence_ids() {
            let Some(occ_handle) = artwork.occurrences.resolve(occ_id) else {
                continue;
            };
            let note_items = report.notes_for_occurrence(occ_id);
            if !note_items.is_empty() {
                artwork
                    .import_notes
                    .insert(
                        PortableId::random(),
                        layer_core::authored::ImportNoteRecord {
                            occurrence: occ_handle,
                            items: note_items,
                        },
                    )
                    .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;
            }
        }
    }

    let mut document = Document::from_artwork(artwork)
        .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;
    for sel_occ in selection_handles {
        document
            .working
            .selection_overlays
            .visibility
            .insert(sel_occ, false);
    }

    check_cancelled(cancelled)?;
    document
        .validate(limits.project)
        .map_err(PsdImportError::DocumentValidation)?;
    layer_color::validate_document_color(&document)
        .map_err(PsdImportError::DocumentValidation)?;
    check_cancelled(cancelled)?;

    Ok(PsdImportOutcome {
        document,
        report,
        saved_composite,
    })
}

struct BuiltNode {
    handle: OccurrenceHandle,
    id: PortableId,
    name: String,
    hidden: bool,
    is_adjustment: bool,
    is_fill_generator: bool,
    is_pass_through_group: bool,
    is_clipped: bool,
    blends_clips_separately: bool,
    effects: EffectNodes,
    attached: Vec<OccurrenceHandle>,
}

fn mark_skipped_base(frame_stack: &mut [Vec<Option<BuiltNode>>], rec: &LayerRecord) {
    if rec.clipping == 0 && let Some(parent) = frame_stack.last_mut() {
        parent.push(None);
    }
}

#[derive(Default)]
struct EffectNodes {
    below: Vec<BuiltNode>,
    above: Vec<BuiltNode>,
}

#[derive(Default)]
struct DrawnLayerEffects {
    nodes: EffectNodes,
    styles: Vec<StyleKind>,
    border: bool,
}

struct TreeBuildContext<'a> {
    file: &'a PsdFile,
    color_plan: &'a PsdColorPlan,
    smart_cache: &'a SmartFilterCache,
    shared_text: Option<GlobalText>,
    artwork: &'a mut Artwork,
    report: &'a mut ImportReport,
    clip_extras: &'a [Vec<crate::clip::map::ClipLayerExtra>],
    linear_dodge: LayerBlend,
    max_depth: usize,
    budget_bytes: u64,
    asset_headroom: u64,
    max_dim: u32,
    cancelled: &'a AtomicBool,
}

impl TreeBuildContext<'_> {
    fn classify_blend(&self, mode: psd_format::BlendMode, info: &mut LayerEffectsAndBlendInfo) -> BlendClassification {
        let glow = match mode {
            psd_format::BlendMode::LinearDodge => LayerBlend::AddGlow,
            psd_format::BlendMode::ColorDodge => LayerBlend::GlowDodge,
            _ => return classify_blend_mode(mode, self.linear_dodge),
        };
        if std::mem::take(&mut info.transparency_shapes_layer_off) {
            BlendClassification::Exact(glow)
        } else {
            classify_blend_mode(mode, self.linear_dodge)
        }
    }

    fn build_root_layers(&mut self) -> Result<Vec<OccurrenceHandle>, PsdImportError> {
        let mut frame_stack: Vec<Vec<Option<BuiltNode>>> = vec![Vec::new()];

        for (layer_idx, rec) in self.file.layers().iter().enumerate() {
            check_cancelled(self.cancelled)?;
            let section_kind = rec.section_type();
            match classify_section_type(section_kind) {
                SectionClassification::GroupBoundary => {
                    frame_stack.push(Vec::new());
                }
                SectionClassification::OpenGroup | SectionClassification::ClosedGroup
                    if frame_stack.len() == 1 =>
                {
                    self.report.push_layer(ReportKind::DamagedLayerSkipped, None, rec.name(), !rec.is_visible());
                    mark_skipped_base(&mut frame_stack, rec);
                }
                SectionClassification::Unknown(_) if !layer_has_stored_pixels(rec) => {
                    self.report.push_layer(ReportKind::DamagedLayerSkipped, None, rec.name(), !rec.is_visible());
                    mark_skipped_base(&mut frame_stack, rec);
                }
                SectionClassification::OpenGroup | SectionClassification::ClosedGroup => {
                    let mut children = frame_stack.pop().unwrap_or_default();
                    let current_depth = frame_stack.len();
                    let is_artboard = rec.block(b"artb").is_some()
                        || rec.block(b"artd").is_some()
                        || rec.block(b"abdd").is_some();
                    if current_depth > self.max_depth {
                        self.report.push_layer(
                            ReportKind::DeepGroupFlattened,
                            None,
                            rec.name(),
                            !rec.is_visible(),
                        );
                        let mut base_skipped = false;
                        for entry in &mut children {
                            let Some(child) = entry else {
                                base_skipped = true;
                                continue;
                            };
                            base_skipped &= child.is_clipped;
                            if base_skipped {
                                self.report.push_layer(ReportKind::ClippingDropped, Some(child.id), child.name.clone(), true);
                            }
                            child.is_clipped |= rec.clipping != 0;
                            if base_skipped || !rec.is_visible() {
                                child.hidden = true;
                                if let Some(occ) = self.artwork.occurrences.get_mut(child.handle) {
                                    occ.visible = false;
                                }
                            }
                        }
                        if let Some(parent) = frame_stack.last_mut() {
                            parent.extend(children.into_iter().filter(Option::is_some));
                        }
                        mark_skipped_base(&mut frame_stack, rec);
                        self.report_clip_extras(layer_idx, None, &rec.name(), !rec.is_visible(), false);
                        continue;
                    }
                    let group_node = self.build_group_node(rec, layer_idx, children, is_artboard)?;
                    if let Some(parent) = frame_stack.last_mut() {
                        parent.push(Some(group_node));
                    }
                }
                SectionClassification::Layer | SectionClassification::Unknown(_) => {
                    match self.build_leaf_node(rec, layer_idx)? {
                        Some(mut node) => {
                            if let Some(parent) = frame_stack.last_mut() {
                                let effects = std::mem::take(&mut node.effects);
                                parent.extend(effects.below.into_iter().map(Some));
                                parent.push(Some(node));
                                parent.extend(effects.above.into_iter().map(Some));
                            }
                        }
                        None => mark_skipped_base(&mut frame_stack, rec),
                    }
                }
            }
        }

        while frame_stack.len() > 1 {
            let orphaned = frame_stack.pop().unwrap_or_default();
            if let Some(parent) = frame_stack.last_mut() {
                parent.extend(orphaned);
            }
        }

        let root_bottom_to_top = frame_stack.pop().unwrap_or_default();
        self.finalize_stack_entries(root_bottom_to_top, false)
    }

    fn build_group_node(
        &mut self,
        rec: &LayerRecord,
        layer_idx: usize,
        children_bottom_to_top: Vec<Option<BuiltNode>>,
        is_artboard: bool,
    ) -> Result<BuiltNode, PsdImportError> {
        let name = rec.name();
        let hidden = !rec.is_visible();
        let occ_id = PortableId::random();

        let divider_blend = rec
            .section_divider()
            .and_then(|sd| sd.blend_mode)
            .unwrap_or(rec.blend_mode);
        let mut effects_info = inspect_layer_effects_and_blending(rec);
        let transparency_shapes_off = effects_info.transparency_shapes_layer_off;
        let (mut blend, is_pass_through) = match self.classify_blend(divider_blend, &mut effects_info) {
            BlendClassification::PassThrough => (LayerBlend::PassThrough, true),
            BlendClassification::Exact(b) => (b, false),
            BlendClassification::Substituted { fallback, original } => {
                self.report.push_layer(
                    ReportKind::BlendModeSubstituted { original },
                    Some(occ_id),
                    name.clone(),
                    hidden,
                );
                (fallback, false)
            }
        };

        let fill_opacity = f32::from(rec.fill_opacity()) / 255.0;
        let base_opacity = f32::from(rec.opacity) / 255.0;

        let mut is_pass_through_group = is_pass_through;
        let is_clipped = rec.clipping != 0;

        if is_pass_through_group
            && (fill_opacity < 1.0 || effects_info.forces_isolated_group() || is_clipped)
        {
            blend = LayerBlend::Normal;
            is_pass_through_group = false;
            self.report.push_layer(
                ReportKind::PassThroughIsolated,
                Some(occ_id),
                name.clone(),
                hidden,
            );
        }

        let opacity = self.resolve_opacity(
            base_opacity,
            fill_opacity,
            blend,
            transparency_shapes_off,
            occ_id,
            &name,
            hidden,
        );

        self.report_effects_and_blending(&effects_info, occ_id, &name, hidden);
        if is_artboard {
            self.report.push_layer(
                ReportKind::ArtboardAsGroup,
                Some(occ_id),
                name.clone(),
                hidden,
            );
        }
        if rec
            .section_divider()
            .and_then(|sd| sd.sub_type)
            == Some(1)
        {
            self.report.push_layer(
                ReportKind::VideoAsPixels,
                Some(occ_id),
                name.clone(),
                hidden,
            );
        }

        let entries = self.finalize_stack_entries(children_bottom_to_top, is_clipped)?;
        let stack_handle = self
            .artwork
            .stacks
            .insert(PortableId::random(), Stack { entries })
            .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;

        let mut occ = Occurrence::new(OccurrenceContent::Stack(stack_handle), truncate_name(&name));
        occ.visible = !hidden;
        occ.opacity = opacity;
        occ.blend = blend;
        self.apply_protection_locks(&mut occ, rec, layer_idx);

        let vmask = parse_vector_mask(rec);
        let mask_outcome = decode_layer_mask(
            rec,
            self.file,
            self.color_plan,
            vmask.as_ref(),
            false,
            self.budget_bytes,
            self.max_dim,
            self.cancelled,
        )?;
        for note in mask_outcome.notes {
            self.report
                .push_layer(note, Some(occ_id), name.clone(), hidden);
        }
        if let Some(decoded_mask) = mask_outcome.mask {
            let cov_handle = self
                .artwork
                .coverage
                .insert(PortableId::random(), decoded_mask.coverage)
                .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;
            occ.mask = Some(decoded_mask.mask_use_template.into_mask_use(cov_handle, [0, 0]));
        }

        self.report_unknown_blocks_on_kept_layer(rec, occ_id, &name, hidden);
        self.report_clip_extras(layer_idx, Some(occ_id), &name, hidden, false);

        let handle = self
            .artwork
            .occurrences
            .insert(occ_id, occ)
            .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;

        self.attach_clip_tone(
            layer_idx,
            BuiltNode {
                handle,
                id: occ_id,
                name,
                hidden,
                is_adjustment: false,
                is_fill_generator: false,
                is_pass_through_group,
                is_clipped,
                blends_clips_separately: blends_clips_separately(rec),
                effects: EffectNodes::default(),
                attached: Vec::new(),
            },
        )
    }

    fn build_leaf_node(
        &mut self,
        rec: &LayerRecord,
        layer_idx: usize,
    ) -> Result<Option<BuiltNode>, PsdImportError> {
        let name = rec.name();
        let hidden = !rec.is_visible();
        if let Some(extras) = self.clip_extras.get(layer_idx) {
            use crate::clip::map::ClipLayerExtra;
            for extra in extras {
                let skip_kind = match extra {
                    ClipLayerExtra::DamagedLayer => Some(ReportKind::DamagedLayerSkipped),
                    ClipLayerExtra::UnreadableLayer => Some(ReportKind::UnsupportedLayerPixels),
                    ClipLayerExtra::VectorWithoutPixels => Some(ReportKind::VectorWithoutPixels),
                    ClipLayerExtra::ThreeDWithoutPixels => Some(ReportKind::ThreeDWithoutPixels),
                    ClipLayerExtra::TransformedWithoutPixels if rec.layer_mask().is_none() => {
                        Some(ReportKind::TransformedWithoutPixels)
                    }
                    ClipLayerExtra::UnsupportedAdjustment(label) => {
                        Some(ReportKind::UnsupportedAdjustment { key: (*label).into() })
                    }
                    ClipLayerExtra::TransformedWithoutPixels
                    | ClipLayerExtra::Tone(_)
                    | ClipLayerExtra::ToneEffect
                    | ClipLayerExtra::BorderEffect
                    | ClipLayerExtra::Border { .. }
                    | ClipLayerExtra::DamagedMask
                    | ClipLayerExtra::DamagedAreas
                    | ClipLayerExtra::FrameWithoutPixels
                    | ClipLayerExtra::Draft
                    | ClipLayerExtra::CloseMatchBlend(_)
                    | ClipLayerExtra::Strokes(_) => None,
                };
                if let Some(kind) = skip_kind {
                    self.report.push_layer(kind, None, name, hidden);
                    return Ok(None);
                }
            }
        }
        let occ_id = PortableId::random();
        let canvas_size = [self.file.header.width, self.file.header.height];
        let has_pixels = layer_has_stored_pixels(rec);

        let mut effects_info = inspect_layer_effects_and_blending(rec);
        let transparency_shapes_off = effects_info.transparency_shapes_layer_off;
        let blend = match self.classify_blend(rec.blend_mode, &mut effects_info) {
            BlendClassification::Exact(b) => b,
            BlendClassification::PassThrough => LayerBlend::Normal,
            BlendClassification::Substituted { fallback, original } => {
                self.report.push_layer(
                    ReportKind::BlendModeSubstituted { original },
                    Some(occ_id),
                    name.clone(),
                    hidden,
                );
                fallback
            }
        };

        let base_opacity = f32::from(rec.opacity) / 255.0;
        let fill_opacity = f32::from(rec.fill_opacity()) / 255.0;
        let opacity =
            self.resolve_opacity(base_opacity, fill_opacity, blend, transparency_shapes_off, occ_id, &name, hidden);

        let has_text = rec.block(b"TySh").is_some() || rec.block(b"tySh").is_some();
        let has_smart = rec.block(b"SoLd").is_some()
            || rec.block(b"SoLE").is_some()
            || rec.block(b"PlLd").is_some()
            || rec.block(b"plLd").is_some();
        let has_3d = rec.block(b"PxSc").is_some()
            || rec.block(b"PxSD").is_some()
            || rec.block(b"l3d ").is_some()
            || rec.block(b"3dLy").is_some()
            || rec.block(b"M3D ").is_some();
        let has_video = rec.block(b"vdeo").is_some() || rec.block(b"anFX").is_some();
        let has_frame = rec.block(b"frgb").is_some()
            || rec.block(b"pcFr").is_some()
            || rec.block(b"pcFc").is_some();
        let is_shape = is_shape_layer(rec);

        if let Some((vector, notes)) = self.live_text(rec, has_pixels)? {
            for note in notes {
                self.report.push_layer(note, Some(occ_id), name.clone(), hidden);
            }
            return self
                .finish_vector_leaf(
                    rec,
                    occ_id,
                    name,
                    hidden,
                    blend,
                    opacity,
                    &effects_info,
                    vector,
                    layer_idx,
                )
                .map(Some);
        }
        if has_text {
            let fonts = extract_text_fonts(rec, self.file);
            if !has_pixels {
                self.report.push_text_layer(
                    ReportKind::TextWithoutPixels,
                    None,
                    name,
                    hidden,
                    fonts,
                );
                return Ok(None);
            }
            return self.finish_paint_leaf(
                rec,
                occ_id,
                name,
                hidden,
                blend,
                opacity,
                &effects_info,
                None,
                false,
                Some((ReportKind::TextAsPixels, fonts)),
                layer_idx,
                true,
            );
        }

        if has_smart {
            let (smart_mix, smart_mask_unavailable) =
                match self.smart_cache.filter_mask_mix_for_layer(rec) {
                    SmartFilterMaskLookup::Mix(mix) => (Some(mix), false),
                    SmartFilterMaskLookup::Unavailable => (None, true),
                    SmartFilterMaskLookup::None => (None, false),
                };
            return self.finish_paint_leaf(
                rec,
                occ_id,
                name,
                hidden,
                blend,
                opacity,
                &effects_info,
                smart_mix.as_ref(),
                smart_mask_unavailable,
                Some((ReportKind::SmartObjectAsPixels, Vec::new())),
                layer_idx,
                true,
            );
        }

        if has_3d {
            return self.finish_paint_leaf(
                rec,
                occ_id,
                name,
                hidden,
                blend,
                opacity,
                &effects_info,
                None,
                false,
                Some((ReportKind::ThreeDAsPixels, Vec::new())),
                layer_idx,
                false,
            );
        }

        if has_video {
            return self.finish_paint_leaf(
                rec,
                occ_id,
                name,
                hidden,
                blend,
                opacity,
                &effects_info,
                None,
                false,
                Some((ReportKind::VideoAsPixels, Vec::new())),
                layer_idx,
                false,
            );
        }

        if has_frame {
            return self.finish_paint_leaf(
                rec,
                occ_id,
                name,
                hidden,
                blend,
                opacity,
                &effects_info,
                None,
                false,
                Some((ReportKind::FrameAsPixels, Vec::new())),
                layer_idx,
                false,
            );
        }

        let clip_strokes = self.clip_extras.get(layer_idx).and_then(|extras| {
            extras.iter().find_map(|extra| match extra {
                crate::clip::map::ClipLayerExtra::Strokes(strokes) => Some(strokes.clone()),
                _ => None,
            })
        });
        if let Some(strokes) = clip_strokes {
            if strokes.simplified {
                self.report.push_layer(
                    ReportKind::VectorBrushSimplified,
                    Some(occ_id),
                    name.clone(),
                    hidden,
                );
            }
            return self
                .finish_vector_leaf(
                    rec,
                    occ_id,
                    name,
                    hidden,
                    blend,
                    opacity,
                    &effects_info,
                    strokes.vector,
                    layer_idx,
                )
                .map(Some);
        }

        if is_shape {
            let resolution_ppi = self
                .file
                .resolution()
                .map(|info| info.h_res())
                .filter(|ppi| ppi.is_finite() && *ppi > 0.0)
                .unwrap_or(72.0);
            if let Some(vector) =
                try_build_vector_shape(rec, canvas_size, resolution_ppi, self.color_plan)
            {
                return self
                    .finish_vector_leaf(
                        rec,
                        occ_id,
                        name,
                        hidden,
                        blend,
                        opacity,
                        &effects_info,
                        vector,
                        layer_idx,
                    )
                    .map(Some);
            }
            if has_pixels && !fill_shows_outside_path(rec) {
                return self.finish_paint_leaf(
                    rec,
                    occ_id,
                    name,
                    hidden,
                    blend,
                    opacity,
                    &effects_info,
                    None,
                    false,
                    Some((ReportKind::ShapeAsPixels, Vec::new())),
                    layer_idx,
                    true,
                );
            }
        }

        if let Some(adj_key) = find_adjustment_or_fill_key(rec) {
            let fill = is_fill_key(&adj_key);
            match parse_adjustment_or_fill(rec, &adj_key, canvas_size, self.color_plan, has_pixels) {
                AdjustmentParseResult::Effect { application, notes } => {
                    for note in notes {
                        self.report
                            .push_layer(note, Some(occ_id), name.clone(), hidden);
                    }
                    self.report_effects_and_blending(&effects_info, occ_id, &name, hidden);
                    self.report_unknown_blocks_on_kept_layer(rec, occ_id, &name, hidden);
        self.report_clip_extras(layer_idx, Some(occ_id), &name, hidden, false);
                    let eff_handle = self
                        .artwork
                        .effects
                        .insert(PortableId::random(), application)
                        .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;
                    let mut occ = Occurrence::new(
                        OccurrenceContent::Effect(eff_handle),
                        truncate_name(&name),
                    );
                    occ.visible = !hidden;
                    occ.opacity = opacity;
                    occ.blend = blend;
                    self.apply_protection_locks(&mut occ, rec, layer_idx);
                    let vmask = parse_vector_mask(rec);
                    let mask_outcome = decode_layer_mask(
                        rec,
                        self.file,
                        self.color_plan,
                        vmask.as_ref(),
                        false,
                        self.budget_bytes,
                        self.max_dim,
                        self.cancelled,
                    )?;
                    for note in mask_outcome.notes {
                        self.report
                            .push_layer(note, Some(occ_id), name.clone(), hidden);
                    }
                    if let Some(decoded_mask) = mask_outcome.mask {
                        let cov_handle = self
                            .artwork
                            .coverage
                            .insert(PortableId::random(), decoded_mask.coverage)
                            .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;
                        occ.mask =
                            Some(decoded_mask.mask_use_template.into_mask_use(cov_handle, [0, 0]));
                    }
                    let handle = self
                        .artwork
                        .occurrences
                        .insert(occ_id, occ)
                        .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;
                    let node = BuiltNode {
                        handle,
                        id: occ_id,
                        name,
                        hidden,
                        is_adjustment: !fill,
                        is_fill_generator: fill,
                        is_pass_through_group: false,
                        is_clipped: rec.clipping != 0,
                        blends_clips_separately: blends_clips_separately(rec),
                        effects: EffectNodes::default(),
                        attached: Vec::new(),
                    };
                    return Ok(Some(if fill {
                        self.attach_clip_tone(layer_idx, node)?
                    } else {
                        node
                    }));
                }
                AdjustmentParseResult::FallbackPixels(kind) => {
                    if has_pixels {
                        return self.finish_paint_leaf(
                            rec,
                            occ_id,
                            name,
                            hidden,
                            blend,
                            opacity,
                            &effects_info,
                            None,
                            false,
                            Some((kind, Vec::new())),
                            layer_idx,
                            false,
                        );
                    }
                    self.report.push_layer(
                        ReportKind::UnsupportedFillWithoutPixels {
                            key: String::from_utf8_lossy(&adj_key).into_owned(),
                        },
                        None,
                        name,
                        hidden,
                    );
                    return Ok(None);
                }
                AdjustmentParseResult::Unsupported(kind) => {
                    self.report.push_layer(kind, None, name, hidden);
                    return Ok(None);
                }
            }
        }

        if !has_pixels {
            for block in &rec.blocks {
                if classify_layer_block(&block.key) == LayerBlockKind::Unknown {
                    self.report.push_layer(
                        ReportKind::UnrecognizedLayerData {
                            key: block.key_str(),
                        },
                        None,
                        name,
                        hidden,
                    );
                    return Ok(None);
                }
            }
        }

        self.finish_paint_leaf(
            rec,
            occ_id,
            name,
            hidden,
            blend,
            opacity,
            &effects_info,
            None,
            false,
            None,
            layer_idx,
            false,
        )
    }

    fn live_text(
        &mut self,
        rec: &LayerRecord,
        has_pixels: bool,
    ) -> Result<Option<(VectorObject, Vec<ReportKind>)>, PsdImportError> {
        let Some(text) = rec
            .block(b"TySh")
            .and_then(|block| read_type_layer(&block.data, self.shared_text.as_ref()))
        else {
            return Ok(None);
        };
        let picture = match decode_layer_picture(
            rec,
            self.file,
            self.color_plan,
            self.budget_bytes,
            self.max_dim,
            self.cancelled,
        ) {
            Err(err @ (PsdImportError::Cancelled | PsdImportError::MemoryLimitExceeded { .. })) => {
                return Err(err);
            }
            Err(_) if has_pixels => return Ok(None),
            picture => picture.ok().flatten(),
        };
        let picture_bytes = picture.as_ref().map_or(0, |picture| {
            let image = &picture.image;
            (retained_source_bytes([image.storage().as_ref()]) + image.owner_metadata_bytes()) as u64
        });
        let Some(headroom) = self.asset_headroom.checked_sub(picture_bytes) else { return Ok(None) };
        let mut notes: Vec<ReportKind> = settings_not_kept(&text).collect();
        if matches!(text.shape, TypeShape::Area(_)) {
            notes.push(ReportKind::TextInShape);
        }
        if picture.is_none() && !text.text.trim().is_empty() {
            notes.push(ReportKind::TextWithoutPixels);
        }
        let vector = live_text(&text, picture, self.color_plan);
        if vector.is_some() {
            self.asset_headroom = headroom;
        }
        Ok(vector.map(|vector| (vector, notes)))
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_paint_leaf(
        &mut self,
        rec: &LayerRecord,
        occ_id: PortableId,
        name: String,
        hidden: bool,
        blend: LayerBlend,
        opacity: f32,
        effects_info: &crate::styles::LayerEffectsAndBlendInfo,
        smart_mix: Option<&crate::smart::SmartFilterMix<'_>>,
        smart_mask_unavailable: bool,
        converted_notice: Option<(ReportKind, Vec<String>)>,
        layer_idx: usize,
        drop_rendered_vector_mask: bool,
    ) -> Result<Option<BuiltNode>, PsdImportError> {
        let is_smart_object = matches!(&converted_notice, Some((ReportKind::SmartObjectAsPixels, _)));
        let decoded = if is_smart_object && !layer_has_stored_pixels(rec) {
            None
        } else {
            match decode_layer_paint_source(
                rec,
                self.file,
                self.color_plan,
                smart_mix,
                self.budget_bytes,
                self.max_dim,
                self.cancelled,
            ) {
                Ok(d) => Some(d),
                Err(PsdImportError::Cancelled) => return Err(PsdImportError::Cancelled),
                Err(err @ PsdImportError::MemoryLimitExceeded { .. }) => return Err(err),
                Err(err @ PsdImportError::UnsupportedDimension { .. }) => return Err(err),
                Err(_) => {
                    self.report.push_layer(
                        ReportKind::DamagedLayerSkipped,
                        None,
                        name,
                        hidden,
                    );
                    return Ok(None);
                }
            }
        };

        let Some(decoded) = decoded.filter(|d| d.had_pixels || !is_smart_object) else {
            self.report.push_layer(
                ReportKind::SmartObjectWithoutPixels,
                None,
                name,
                hidden,
            );
            return Ok(None);
        };

        if let Some((kind, fonts)) = converted_notice {
            if matches!(kind, ReportKind::TextAsPixels) || !fonts.is_empty() {
                self.report
                    .push_text_layer(kind, Some(occ_id), name.clone(), hidden, fonts);
            } else {
                self.report
                    .push_layer(kind, Some(occ_id), name.clone(), hidden);
            }
        }
        if smart_mask_unavailable || decoded.smart_filter_mask_unavailable {
            self.report.push_layer(
                ReportKind::SmartFilterMaskNotApplied,
                Some(occ_id),
                name.clone(),
                hidden,
            );
        }

        let paint_handle = self
            .artwork
            .paint
            .insert(PortableId::random(), decoded.paint)
            .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;

        let effects = self.draw_and_report_layer_effects(rec, layer_idx, occ_id, &name, hidden, effects_info)?;

        let mut occ = Occurrence::new(OccurrenceContent::Paint(paint_handle), truncate_name(&name));
        occ.color_reduction = self.color_plan.color_reduction();
        occ.visible = !hidden;
        occ.opacity = opacity;
        occ.blend = blend;
        occ.offset = decoded.offset;
        self.apply_protection_locks(&mut occ, rec, layer_idx);
        occ.alpha_locked = is_alpha_locked(rec, layer_idx);

        let vmask = if drop_rendered_vector_mask {
            None
        } else {
            parse_vector_mask(rec)
        };
        let mask_outcome = decode_layer_mask(
            rec,
            self.file,
            self.color_plan,
            vmask.as_ref(),
            drop_rendered_vector_mask,
            self.budget_bytes,
            self.max_dim,
            self.cancelled,
        )?;
        for note in mask_outcome.notes {
            self.report
                .push_layer(note, Some(occ_id), name.clone(), hidden);
        }
        if let Some(decoded_mask) = mask_outcome.mask {
            let cov_handle = self
                .artwork
                .coverage
                .insert(PortableId::random(), decoded_mask.coverage)
                .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;
            occ.mask = Some(
                decoded_mask
                    .mask_use_template
                    .into_mask_use(cov_handle, decoded.offset),
            );
        }

        let handle = self
            .artwork
            .occurrences
            .insert(occ_id, occ)
            .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;

        self.attach_clip_tone(
            layer_idx,
            BuiltNode {
                handle,
                id: occ_id,
                name,
                hidden,
                is_adjustment: false,
                is_fill_generator: false,
                is_pass_through_group: false,
                is_clipped: rec.clipping != 0,
                blends_clips_separately: blends_clips_separately(rec),
                effects,
                attached: Vec::new(),
            },
        )
        .map(Some)
    }

    fn draw_and_report_layer_effects(
        &mut self,
        rec: &LayerRecord,
        layer_idx: usize,
        occ_id: PortableId,
        name: &str,
        hidden: bool,
        effects_info: &LayerEffectsAndBlendInfo,
    ) -> Result<EffectNodes, PsdImportError> {
        let drawn = self.draw_layer_effects(rec, layer_idx, occ_id, name, hidden)?;
        let mut info = effects_info.clone();
        info.styles.retain(|style| !drawn.styles.contains(style));
        self.report_effects_and_blending(&info, occ_id, name, hidden);
        self.report_unknown_blocks_on_kept_layer(rec, occ_id, name, hidden);
        self.report_clip_extras(layer_idx, Some(occ_id), name, hidden, drawn.border);
        Ok(drawn.nodes)
    }

    fn draw_layer_effects(
        &mut self,
        rec: &LayerRecord,
        layer_idx: usize,
        occ_id: PortableId,
        name: &str,
        hidden: bool,
    ) -> Result<DrawnLayerEffects, PsdImportError> {
        let mut drawn = DrawnLayerEffects::default();
        let photoshop = photoshop_effects(rec, self.file, self.color_plan, self.linear_dodge);
        let mut effects: Vec<(Option<StyleKind>, LayerEffect)> =
            photoshop.drawable.into_iter().map(|(style, effect)| (Some(style), effect)).collect();
        let clip_border = self.clip_extras.get(layer_idx).into_iter().flatten().find_map(|extra| match extra {
            crate::clip::map::ClipLayerExtra::Border { width, rgb } => Some((*width, *rgb)),
            _ => None,
        });
        if let Some((width, rgb)) = clip_border
            && let Some(color) = self.color_plan.convert_source_rgb_swatch(rgb)
        {
            effects.push((
                None,
                LayerEffect {
                    shape: EffectShape::Outline {
                        position: OutlinePosition::Outside,
                        size: width,
                        inside_alpha: crate::effects::ANY_COVERAGE,
                    },
                    paint: EffectPaint::Color(color),
                    opacity: 1.0,
                    blend: LayerBlend::Normal,
                    mask_hides: true,
                },
            ));
        }
        if effects.is_empty() {
            return Ok(drawn);
        }
        let source = match source_alpha(rec, self.file, self.budget_bytes, self.cancelled) {
            Ok(Some(source)) => source,
            Err(PsdImportError::Cancelled) => return Err(PsdImportError::Cancelled),
            Ok(None) | Err(_) => return Ok(drawn),
        };
        let source_clipped = rec.clipping != 0;
        let source_opacity = f32::from(rec.opacity) / 255.0;
        let mut undrawn = photoshop.undrawable;
        for (style, effect) in effects {
            let mut parts = Vec::new();
            if let EffectPaint::Gradient(application) = &effect.paint {
                let handle = self
                    .artwork
                    .effects
                    .insert(PortableId::random(), (**application).clone())
                    .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;
                parts.push((OccurrenceContent::Effect(handle), [0, 0], EffectPlacement::Above));
            }
            let drawn_parts = match draw_effect(
                &effect,
                &source,
                source_clipped,
                self.color_plan,
                self.max_dim,
                self.budget_bytes,
                self.cancelled,
            ) {
                Ok(parts) => parts,
                Err(PsdImportError::Cancelled) => return Err(PsdImportError::Cancelled),
                Err(_) => Vec::new(),
            };
            for part in drawn_parts {
                let paint = self
                    .artwork
                    .paint
                    .insert(PortableId::random(), part.paint)
                    .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;
                parts.push((OccurrenceContent::Paint(paint), part.offset, part.placement));
            }
            if parts.is_empty() {
                undrawn.extend(style);
                continue;
            }
            let label = style.map_or("Border", effect_layer_label);
            for (content, offset, placement) in parts {
                let inside_source = placement == EffectPlacement::Above && !source_clipped;
                let is_fill_generator = matches!(content, OccurrenceContent::Effect(_));
                let effect_name = format!("{name} {label}");
                let mut occ = Occurrence::new(content, truncate_name(&effect_name));
                occ.color_reduction = self.color_plan.color_reduction().filter(|_| !is_fill_generator);
                occ.visible = !hidden;
                occ.opacity = if inside_source { effect.opacity } else { effect.opacity * source_opacity };
                occ.blend = effect.blend;
                occ.offset = offset;
                let id = PortableId::random();
                let handle = self
                    .artwork
                    .occurrences
                    .insert(id, occ)
                    .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;
                let node = BuiltNode {
                    handle,
                    id,
                    name: effect_name,
                    hidden,
                    is_adjustment: false,
                    is_fill_generator,
                    is_pass_through_group: false,
                    is_clipped: source_clipped || placement == EffectPlacement::Above,
                    blends_clips_separately: false,
                    effects: EffectNodes::default(),
                    attached: Vec::new(),
                };
                match placement {
                    EffectPlacement::Below => drawn.nodes.below.push(node),
                    EffectPlacement::Above => drawn.nodes.above.push(node),
                }
            }
            let kind = match style {
                Some(style) if !drawn.styles.contains(&style) => {
                    drawn.styles.push(style);
                    ReportKind::EffectAsLayer { style }
                }
                Some(_) => continue,
                None => {
                    drawn.border = true;
                    ReportKind::BorderAsLayer
                }
            };
            self.report.push_layer(kind, Some(occ_id), name.to_string(), hidden);
        }
        drawn.styles.retain(|style| !undrawn.contains(style));
        Ok(drawn)
    }

    fn report_unknown_blocks_on_kept_layer(
        &mut self,
        rec: &LayerRecord,
        occ_id: PortableId,
        name: &str,
        hidden: bool,
    ) {
        for block in &rec.blocks {
            if classify_layer_block(&block.key) == LayerBlockKind::Unknown {
                self.report.push_layer(
                    ReportKind::UnrecognizedLayerDataKeptPixels {
                        key: block.key_str(),
                    },
                    Some(occ_id),
                    name.to_string(),
                    hidden,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_vector_leaf(
        &mut self,
        rec: &LayerRecord,
        occ_id: PortableId,
        name: String,
        hidden: bool,
        blend: LayerBlend,
        opacity: f32,
        effects_info: &LayerEffectsAndBlendInfo,
        vector: VectorObject,
        layer_idx: usize,
    ) -> Result<BuiltNode, PsdImportError> {
        let vec_handle = self
            .artwork
            .vectors
            .insert(PortableId::random(), vector)
            .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;
        let effects = self.draw_and_report_layer_effects(rec, layer_idx, occ_id, &name, hidden, effects_info)?;
        let mut occ = Occurrence::new(OccurrenceContent::Vector(vec_handle), truncate_name(&name));
        occ.visible = !hidden;
        occ.opacity = opacity;
        occ.blend = blend;
        self.apply_protection_locks(&mut occ, rec, layer_idx);
        let mask_outcome = decode_layer_mask(
            rec,
            self.file,
            self.color_plan,
            None,
            true,
            self.budget_bytes,
            self.max_dim,
            self.cancelled,
        )?;
        for note in mask_outcome.notes {
            self.report
                .push_layer(note, Some(occ_id), name.clone(), hidden);
        }
        if let Some(decoded_mask) = mask_outcome.mask {
            let cov_handle = self
                .artwork
                .coverage
                .insert(PortableId::random(), decoded_mask.coverage)
                .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;
            occ.mask = Some(decoded_mask.mask_use_template.into_mask_use(cov_handle, [0, 0]));
        }
        let handle = self
            .artwork
            .occurrences
            .insert(occ_id, occ)
            .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;
        self.attach_clip_tone(
            layer_idx,
            BuiltNode {
                handle,
                id: occ_id,
                name,
                hidden,
                is_adjustment: false,
                is_fill_generator: false,
                is_pass_through_group: false,
                is_clipped: rec.clipping != 0,
                blends_clips_separately: blends_clips_separately(rec),
                effects,
                attached: Vec::new(),
            },
        )
    }

    fn attach_clip_tone(
        &mut self,
        layer_idx: usize,
        mut node: BuiltNode,
    ) -> Result<BuiltNode, PsdImportError> {
        let tone = self.clip_extras.get(layer_idx).and_then(|extras| {
            extras.iter().find_map(|extra| match extra {
                crate::clip::map::ClipLayerExtra::Tone(tone) => Some(*tone),
                _ => None,
            })
        });
        let Some(tone) = tone else {
            return Ok(node);
        };
        if node.is_fill_generator {
            node = self.wrap_single_base_in_isolated_group(node)?;
            self.report.push_layer(
                ReportKind::FillBaseGrouped,
                Some(node.id),
                node.name.clone(),
                node.hidden,
            );
        }
        let program = bundled_effect_catalog()
            .get("screentone")
            .ok_or_else(|| PsdImportError::DocumentValidation("Missing screentone filter".into()))?
            .program();
        let mut fx = EffectInstance::new(program);
        let swatch = |rgb: [f32; 3]| -> Result<RgbColor, PsdImportError> {
            match self.color_plan.convert_source_rgb_swatch(rgb) {
                Some(color) => Ok(color),
                None => RgbColor::new(RgbSpace::Srgb, [rgb[0], rgb[1], rgb[2], 1.0])
                    .map_err(|e| PsdImportError::DocumentValidation(e.to_string())),
            }
        };
        let ink = swatch(tone.ink)?;
        let paper = swatch(tone.paper)?;
        fx.set_choice("shape", tone.spec.shape.choice_id())
            .and_then(|()| fx.set("size", EffectValue::Number(tone.spec.size)))
            .and_then(|()| fx.set("angle", EffectValue::Number(tone.spec.angle)))
            .and_then(|()| fx.set("density", EffectValue::Number(tone.density)))
            .and_then(|()| fx.set("ink", EffectValue::Color(ink)))
            .and_then(|()| fx.set("paper", EffectValue::Color(paper)))
            .and_then(|()| fx.set("clear_paper", EffectValue::Toggle(tone.spec.clear_paper)))
            .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;
        let application = EffectApplication {
            program: fx.program,
            values: fx.values,
            spatial: Some(EffectSpatialReference {
                mapping: Affine64([1.0, 0.0, 0.0, 1.0, tone.spec.origin[0], tone.spec.origin[1]]),
                extent: [f64::from(self.file.header.width), f64::from(self.file.header.height)],
            }),
        };
        let eff_handle = self
            .artwork
            .effects
            .insert(PortableId::random(), application)
            .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;
        let mut occ = Occurrence::new(OccurrenceContent::Effect(eff_handle), "Screentone");
        occ.attachment = Attachment::Effect;
        let handle = self
            .artwork
            .occurrences
            .insert(PortableId::random(), occ)
            .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;
        node.attached.push(handle);
        Ok(node)
    }

    fn report_clip_extras(
        &mut self,
        layer_idx: usize,
        occ_id: Option<PortableId>,
        name: &str,
        hidden: bool,
        border_drawn: bool,
    ) {
        use crate::clip::map::ClipLayerExtra;
        let Some(extras) = self.clip_extras.get(layer_idx) else {
            return;
        };
        for extra in extras {
            let kind = match extra {
                ClipLayerExtra::ToneEffect => Some(ReportKind::ToneEffect),
                ClipLayerExtra::Tone(_) if occ_id.is_none() => Some(ReportKind::ToneEffect),
                ClipLayerExtra::BorderEffect => Some(ReportKind::BorderEffect),
                ClipLayerExtra::Border { .. } if !border_drawn => Some(ReportKind::BorderEffect),
                ClipLayerExtra::DamagedMask => Some(ReportKind::DamagedMaskSkipped),
                ClipLayerExtra::DamagedAreas => Some(ReportKind::DamagedLayerAreasCleared),
                ClipLayerExtra::UnreadableLayer => Some(ReportKind::UnsupportedLayerPixels),
                ClipLayerExtra::Draft => Some(ReportKind::DraftLayerShown),
                ClipLayerExtra::FrameWithoutPixels => Some(ReportKind::FrameWithoutPixels),
                ClipLayerExtra::TransformedWithoutPixels => Some(ReportKind::TransformedWithoutPixels),
                ClipLayerExtra::CloseMatchBlend(blend) => Some(ReportKind::CloseMatchBlend {
                    blend: blend_display_name(*blend).to_string(),
                }),
                _ => None,
            };
            if let Some(kind) = kind {
                self.report
                    .push_layer(kind, occ_id, name.to_string(), hidden);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_opacity(
        &mut self,
        base_opacity: f32,
        fill_opacity: f32,
        blend: LayerBlend,
        transparency_shapes_off: bool,
        occ_id: PortableId,
        name: &str,
        hidden: bool,
    ) -> f32 {
        let glow = matches!(blend, LayerBlend::AddGlow | LayerBlend::GlowDodge);
        if glow && base_opacity >= 1.0 - 1e-4 {
            return fill_opacity.clamp(0.0, 1.0);
        }
        if fill_opacity >= 1.0 - 1e-4 && !(glow && transparency_shapes_off) {
            return base_opacity.clamp(0.0, 1.0);
        }
        if is_special_fill_opacity_blend(blend) {
            self.report.push_layer(
                ReportKind::FillOpacitySpecialBlend {
                    blend: blend_display_name(blend).to_string(),
                },
                Some(occ_id),
                name.to_string(),
                hidden,
            );
            base_opacity.clamp(0.0, 1.0)
        } else {
            self.report.push_layer(
                ReportKind::FillOpacityCombined,
                Some(occ_id),
                name.to_string(),
                hidden,
            );
            (base_opacity * fill_opacity).clamp(0.0, 1.0)
        }
    }

    fn report_effects_and_blending(
        &mut self,
        info: &crate::styles::LayerEffectsAndBlendInfo,
        occ_id: PortableId,
        name: &str,
        hidden: bool,
    ) {
        for &style in &info.styles {
            self.report.push_layer(
                ReportKind::LayerStyle { style },
                Some(occ_id),
                name.to_string(),
                hidden,
            );
        }
        if info.has_blend_if {
            self.report
                .push_layer(ReportKind::BlendIf, Some(occ_id), name.to_string(), hidden);
        }
        if info.has_knockout {
            self.report
                .push_layer(ReportKind::Knockout, Some(occ_id), name.to_string(), hidden);
        }
        if info.transparency_shapes_layer_off {
            self.report.push_layer(
                ReportKind::TransparencyShapesLayerOff,
                Some(occ_id),
                name.to_string(),
                hidden,
            );
        }
        if info.has_channel_restrictions {
            self.report.push_layer(
                ReportKind::ChannelRestrictions,
                Some(occ_id),
                name.to_string(),
                hidden,
            );
        }
    }

    fn finalize_stack_entries(
        &mut self,
        nodes_bottom_to_top: Vec<Option<BuiltNode>>,
        clipped_group: bool,
    ) -> Result<Vec<OccurrenceHandle>, PsdImportError> {
        let mut output: Vec<BuiltNode> = Vec::with_capacity(nodes_bottom_to_top.len());
        let mut current_base: Option<usize> = None;
        let mut leading_clipped_run = clipped_group;
        let mut base_skipped = false;

        for entry in nodes_bottom_to_top {
            let Some(mut node) = entry else {
                base_skipped = true;
                leading_clipped_run = false;
                continue;
            };
            leading_clipped_run &= node.is_clipped;
            base_skipped &= node.is_clipped;
            if base_skipped {
                self.report.push_layer(ReportKind::ClippingDropped, Some(node.id), node.name.clone(), true);
                if let Some(occ) = self.artwork.occurrences.get_mut(node.handle) {
                    occ.attachment = Attachment::None;
                    occ.visible = false;
                }
                output.push(node);
                continue;
            }
            if !node.is_clipped || leading_clipped_run {
                if let Some(occ) = self.artwork.occurrences.get_mut(node.handle) {
                    occ.attachment = Attachment::None;
                }
                current_base = (!node.is_adjustment && !leading_clipped_run).then_some(output.len());
                output.push(node);
                continue;
            }

            let Some(base_idx) = current_base else {
                self.report.push_layer(
                    ReportKind::ClippingDropped,
                    Some(node.id),
                    node.name.clone(),
                    node.hidden,
                );
                if let Some(occ) = self.artwork.occurrences.get_mut(node.handle) {
                    occ.attachment = Attachment::None;
                }
                if !node.is_adjustment {
                    current_base = Some(output.len());
                }
                output.push(node);
                continue;
            };

            if output[base_idx].blends_clips_separately {
                let base = &mut output[base_idx];
                base.blends_clips_separately = false;
                self.report.push_layer(
                    ReportKind::ClippedLayersBlendedAsGroup,
                    Some(base.id),
                    base.name.clone(),
                    base.hidden,
                );
            }

            if output[base_idx].is_pass_through_group {
                let base = &mut output[base_idx];
                if let Some(occ) = self.artwork.occurrences.get_mut(base.handle) {
                    occ.blend = LayerBlend::Normal;
                }
                base.is_pass_through_group = false;
                self.report.push_layer(
                    ReportKind::PassThroughIsolated,
                    Some(base.id),
                    base.name.clone(),
                    base.hidden,
                );
            }

            if output[base_idx].is_fill_generator {
                let fill_node = output.remove(base_idx);
                let wrapper = self.wrap_single_base_in_isolated_group(fill_node)?;
                self.report.push_layer(
                    ReportKind::FillBaseGrouped,
                    Some(wrapper.id),
                    wrapper.name.clone(),
                    wrapper.hidden,
                );
                output.insert(base_idx, wrapper);
            }

            if node.is_pass_through_group {
                if let Some(occ) = self.artwork.occurrences.get_mut(node.handle) {
                    occ.blend = LayerBlend::Normal;
                }
                node.is_pass_through_group = false;
                self.report.push_layer(
                    ReportKind::PassThroughIsolated,
                    Some(node.id),
                    node.name.clone(),
                    node.hidden,
                );
            }

            if node.is_adjustment {
                let run_members: Vec<BuiltNode> = output.drain(base_idx..).collect();
                let adj_id = node.id;
                let adj_name = node.name.clone();
                let adj_hidden = node.hidden;
                let wrapper = self.wrap_clipped_adjustment_run(run_members, node)?;
                self.report.push_layer(
                    ReportKind::ClippedAdjustmentGrouped,
                    Some(adj_id),
                    adj_name,
                    adj_hidden,
                );
                output.push(wrapper);
                current_base = Some(base_idx);
            } else {
                if let Some(occ) = self.artwork.occurrences.get_mut(node.handle) {
                    occ.attachment = Attachment::Clip;
                }
                output.push(node);
            }
        }

        let mut handles = Vec::with_capacity(output.len());
        for node in output {
            handles.push(node.handle);
            handles.extend(node.attached);
        }
        handles.reverse();
        Ok(handles)
    }

    fn apply_protection_locks(&mut self, occ: &mut Occurrence, rec: &LayerRecord, layer_idx: usize) {
        let prot = layer_protection_flags(rec);
        let full = (prot & 0x8000_0000) != 0;
        occ.locked = full;
        if is_background_layer(rec, layer_idx) {
            return;
        }
        let mut dropped = false;
        if (prot & 0x0000_0004) != 0 {
            if occ.positioned() {
                occ.position_locked = true;
            } else {
                dropped = true;
            }
        }
        if (prot & 0x0000_0002) != 0 {
            if matches!(occ.content, OccurrenceContent::Paint(_)) {
                occ.pixels_locked = true;
            } else {
                dropped = true;
            }
        }
        if dropped && !full {
            self.report.extras.pixel_and_position_locks =
                self.report.extras.pixel_and_position_locks.saturating_add(1);
        }
    }

    fn wrap_single_base_in_isolated_group(
        &mut self,
        base: BuiltNode,
    ) -> Result<BuiltNode, PsdImportError> {
        let (blend, opacity, visible, locked, position_locked) = {
            let occ = self
                .artwork
                .occurrences
                .get_mut(base.handle)
                .ok_or_else(|| PsdImportError::DocumentValidation("Missing fill base".into()))?;
            let saved = (occ.blend, occ.opacity, occ.visible, occ.locked, occ.position_locked);
            occ.blend = LayerBlend::Normal;
            occ.opacity = 1.0;
            occ.visible = true;
            occ.locked = false;
            occ.position_locked = false;
            occ.attachment = Attachment::None;
            saved
        };

        let mut entries = vec![base.handle];
        entries.extend(base.attached);
        entries.reverse();
        let stack_handle = self
            .artwork
            .stacks
            .insert(PortableId::random(), Stack { entries })
            .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;

        let wrapper_id = PortableId::random();
        let mut wrapper_occ = Occurrence::new(
            OccurrenceContent::Stack(stack_handle),
            truncate_name(&base.name),
        );
        wrapper_occ.blend = if blend == LayerBlend::PassThrough {
            LayerBlend::Normal
        } else {
            blend
        };
        wrapper_occ.opacity = opacity;
        wrapper_occ.visible = visible;
        wrapper_occ.locked = locked;
        wrapper_occ.position_locked = position_locked;

        let wrapper_handle = self
            .artwork
            .occurrences
            .insert(wrapper_id, wrapper_occ)
            .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;

        Ok(BuiltNode {
            handle: wrapper_handle,
            id: wrapper_id,
            name: base.name,
            hidden: !visible,
            is_adjustment: false,
            is_fill_generator: false,
            is_pass_through_group: false,
            is_clipped: base.is_clipped,
            blends_clips_separately: false,
            effects: EffectNodes::default(),
            attached: Vec::new(),
        })
    }

    fn wrap_clipped_adjustment_run(
        &mut self,
        mut run_members: Vec<BuiltNode>,
        adj: BuiltNode,
    ) -> Result<BuiltNode, PsdImportError> {
        let base_handle = run_members[0].handle;
        let base_name = run_members[0].name.clone();
        let (blend, opacity, visible, locked, position_locked) = {
            let occ = self
                .artwork
                .occurrences
                .get_mut(base_handle)
                .ok_or_else(|| PsdImportError::DocumentValidation("Missing clip base".into()))?;
            let saved = (occ.blend, occ.opacity, occ.visible, occ.locked, occ.position_locked);
            occ.blend = LayerBlend::Normal;
            occ.opacity = 1.0;
            occ.visible = true;
            occ.locked = false;
            occ.position_locked = false;
            occ.attachment = Attachment::None;
            saved
        };
        if let Some(occ) = self.artwork.occurrences.get_mut(adj.handle) {
            occ.attachment = Attachment::None;
        }
        run_members.push(adj);
        let mut entries = Vec::with_capacity(run_members.len());
        for member in run_members {
            entries.push(member.handle);
            entries.extend(member.attached);
        }
        entries.reverse();

        let stack_handle = self
            .artwork
            .stacks
            .insert(PortableId::random(), Stack { entries })
            .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;

        let wrapper_id = PortableId::random();
        let mut wrapper_occ = Occurrence::new(
            OccurrenceContent::Stack(stack_handle),
            truncate_name(&base_name),
        );
        wrapper_occ.blend = if blend == LayerBlend::PassThrough {
            LayerBlend::Normal
        } else {
            blend
        };
        wrapper_occ.opacity = opacity;
        wrapper_occ.visible = visible;
        wrapper_occ.locked = locked;
        wrapper_occ.position_locked = position_locked;

        let wrapper_handle = self
            .artwork
            .occurrences
            .insert(wrapper_id, wrapper_occ)
            .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;

        Ok(BuiltNode {
            handle: wrapper_handle,
            id: wrapper_id,
            name: base_name,
            hidden: !visible,
            is_adjustment: false,
            is_fill_generator: false,
            is_pass_through_group: false,
            is_clipped: false,
            blends_clips_separately: false,
            effects: EffectNodes::default(),
            attached: Vec::new(),
        })
    }
}

fn effect_layer_label(style: StyleKind) -> &'static str {
    match style {
        StyleKind::DropShadow => "Drop Shadow",
        StyleKind::InnerShadow => "Inner Shadow",
        StyleKind::OuterGlow => "Outer Glow",
        StyleKind::InnerGlow => "Inner Glow",
        StyleKind::BevelEmboss => "Bevel & Emboss",
        StyleKind::Satin => "Satin",
        StyleKind::ColorOverlay => "Color Overlay",
        StyleKind::GradientOverlay => "Gradient Overlay",
        StyleKind::PatternOverlay => "Pattern Overlay",
        StyleKind::Stroke => "Stroke",
    }
}

fn is_background_layer(rec: &LayerRecord, layer_idx: usize) -> bool {
    layer_idx == 0
        && rec.channel(psd_format::layer::CHANNEL_TRANSPARENCY).is_none()
        && (rec.name() == "Background"
            || rec
                .block(b"lnsr")
                .and_then(|b| b.parsed())
                .is_some_and(|p| matches!(p, Ok(BlockData::NameSource(src)) if &src == b"bgnd")))
}

fn blends_clips_separately(rec: &LayerRecord) -> bool {
    rec.block(b"clbl")
        .and_then(|b| b.parsed())
        .is_some_and(|p| matches!(p, Ok(BlockData::BlendClippedAsGroup(false))))
}

fn layer_protection_flags(rec: &LayerRecord) -> u32 {
    rec.block(b"lspf")
        .and_then(|b| b.parsed())
        .and_then(Result::ok)
        .map_or(0, |d| match d {
            BlockData::Protection(bits) => bits,
            _ => 0,
        })
}

fn is_alpha_locked(rec: &LayerRecord, layer_idx: usize) -> bool {
    if is_background_layer(rec, layer_idx) {
        return false;
    }
    rec.flags.transparency_protected() || (layer_protection_flags(rec) & 1 != 0)
}

fn parse_resolution(file: &PsdFile) -> Option<ImageResolution> {
    let info = file.resolution()?;
    if info.h_res_fixed == 0 || info.v_res_fixed == 0 {
        return None;
    }
    let simplify = |fixed: u32| -> [u32; 2] {
        let mut a = fixed;
        let mut b = 65536u32;
        while b != 0 {
            let t = a % b;
            a = b;
            b = t;
        }
        [fixed / a, 65536 / a]
    };
    let res = ImageResolution {
        unit: ResolutionUnit::Inch,
        density: [simplify(info.h_res_fixed), simplify(info.v_res_fixed)],
    };
    res.validate().ok()?;
    Some(res)
}

fn parse_guides(file: &PsdFile) -> (Vec<Ruler>, u32) {
    let w = file.header.width as f32;
    let h = file.header.height as f32;
    let mut rulers = Vec::new();
    let mut dropped = 0u32;
    let push_guide = |rulers: &mut Vec<Ruler>,
                      dropped: &mut u32,
                      location: i32,
                      vertical: bool| {
        let pos = location as f32 / 32.0;
        if !pos.is_finite() {
            return;
        }
        let geom = if vertical {
            RulerGeometry::Straight {
                start: Point { x: pos, y: 0.0 },
                end: Point { x: pos, y: h.max(1.0) },
                parallel: false,
            }
        } else {
            RulerGeometry::Straight {
                start: Point { x: 0.0, y: pos },
                end: Point { x: w.max(1.0), y: pos },
                parallel: false,
            }
        };
        if geom.validate().is_ok() {
            if rulers.len() >= MAX_RULERS {
                *dropped = (*dropped).saturating_add(1);
                return;
            }
            rulers.push(Ruler::new(PortableId::random(), geom));
        }
    };

    if let Some(res) = file.resource(psd_guides::GUIDES_V2)
        && let Some(iter) = psd_guides::parse_v2(&res.data)
    {
        for g in iter {
            push_guide(&mut rulers, &mut dropped, g.location, g.vertical);
        }
        if !rulers.is_empty() || dropped > 0 {
            return (rulers, dropped);
        }
    }

    if let Some(res) = file.resource(res_ids::GUIDES) {
        for g in psd_guides::parse_v1_prefix(&res.data) {
            push_guide(&mut rulers, &mut dropped, g.location, g.direction != 1);
        }
    }

    (rulers, dropped)
}

fn collect_document_extras(file: &PsdFile, extras: &mut DocumentExtrasCounts) {
    for res in &file.resources {
        match classify_resource(res.id) {
            ResourceKind::LayerComps => {
                let count = VersionedDescriptor::parse_prefix(&res.data)
                    .ok()
                    .and_then(|(vd, _)| match vd.descriptor.get("list") {
                        Some(DescriptorValue::List(list)) => Some(list.len() as u32),
                        _ => None,
                    })
                    .unwrap_or(1);
                extras.layer_comps = extras.layer_comps.saturating_add(count);
            }
            ResourceKind::Paths => {
                if !res.data.is_empty() {
                    extras.paths = extras.paths.saturating_add(1);
                }
            }
            ResourceKind::Slices => {
                let count = count_slices(&res.data);
                extras.slices = extras.slices.saturating_add(count);
            }
            ResourceKind::ColorSamplers => {
                let count = count_samplers(res.id, &res.data);
                extras.samplers = extras.samplers.saturating_add(count);
            }
            ResourceKind::Timeline => {
                extras.timeline = extras.timeline.max(1);
            }
            ResourceKind::Resolution
            | ResourceKind::AlphaNames
            | ResourceKind::DisplayInfo
            | ResourceKind::Iptc
            | ResourceKind::Guides
            | ResourceKind::IccProfile
            | ResourceKind::TransparencyIndex
            | ResourceKind::VersionInfo
            | ResourceKind::Exif
            | ResourceKind::Xmp
            | ResourceKind::NonVisual
            | ResourceKind::Unknown => {}
        }
    }

    if let Some(res) = file.resource(res_ids::LAYER_GROUP_INFO) {
        let linked = res
            .data
            .as_chunks::<2>()
            .0
            .iter()
            .filter(|c| u16::from_be_bytes([c[0], c[1]]) != 0)
            .count() as u32;
        extras.linked_layers = extras.linked_layers.saturating_add(linked);
    }

    for block in &file.global_blocks {
        if &block.key == b"Anno" {
            let count = annotations::read(&block.data, annotations::Limits::default())
                .map(|a| a.len() as u32)
                .unwrap_or(1);
            extras.notes = extras.notes.saturating_add(count.max(1));
        }
        if matches!(&block.key, b"anFX" | b"mlst") {
            extras.timeline = extras.timeline.max(1);
        }
    }

    for rec in file.layers() {
        if matches!(
            classify_section_type(rec.section_type()),
            SectionClassification::GroupBoundary
        ) {
            continue;
        }
        if let Some(Ok(BlockData::SheetColor(color))) =
            rec.block(b"lclr").and_then(|b| b.parsed())
            && color != 0
        {
            extras.labels = extras.labels.saturating_add(1);
        }
        if rec.block(b"mlst").is_some() {
            extras.timeline = extras.timeline.max(1);
        }
    }
}

fn merged_channel_names(file: &PsdFile) -> Vec<String> {
    let base: &[&str] = match file.header.color_mode {
        psd_format::ColorMode::Rgb => &["Red", "Green", "Blue"],
        psd_format::ColorMode::Grayscale => &["Gray"],
        psd_format::ColorMode::Cmyk => &["Cyan", "Magenta", "Yellow", "Black"],
        psd_format::ColorMode::Lab => &["Lightness", "a", "b"],
        psd_format::ColorMode::Indexed => &["Index"],
        psd_format::ColorMode::Bitmap => &["Bitmap"],
        psd_format::ColorMode::Duotone => &["Duotone"],
        psd_format::ColorMode::Multichannel | psd_format::ColorMode::Unknown(_) => &[],
    };
    let total = usize::from(file.header.channels.max(1));
    let mut out: Vec<String> = base.iter().take(total).map(|s| (*s).to_string()).collect();
    if file.merged_has_alpha() && out.len() < total {
        out.push("Transparency".into());
    }
    let alpha_names = file.alpha_channel_names();
    let mut extra_idx = 0usize;
    while out.len() < total {
        let name = alpha_names
            .get(extra_idx)
            .filter(|n| !n.is_empty())
            .cloned()
            .unwrap_or_else(|| format!("Channel {}", out.len() + 1));
        out.push(name);
        extra_idx += 1;
    }
    out
}

fn count_slices(data: &[u8]) -> u32 {
    if data.len() < 4 {
        return 0;
    }
    match psd_format::slices::SlicesResource::from_bytes(data) {
        Ok(resource) => resource.slices.iter().filter(|s| s.origin != 0).count() as u32,
        Err(_) => 1,
    }
}

fn count_samplers(res_id: u16, data: &[u8]) -> u32 {
    if data.len() < 8 {
        return 0;
    }
    if res_id == 1073 || res_id == 1038 {
        u32::from_be_bytes([data[4], data[5], data[6], data[7]]).max(1)
    } else {
        1
    }
}

fn truncate_name(name: &str) -> Arc<str> {
    if name.len() <= MAX_NAME_BYTES {
        return Arc::from(name);
    }
    let mut end = MAX_NAME_BYTES;
    while end > 0 && !name.is_char_boundary(end) {
        end -= 1;
    }
    Arc::from(&name[..end])
}
