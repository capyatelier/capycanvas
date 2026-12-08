use crate::{
    adjustments::{AdjustmentParseResult, find_adjustment_or_fill_key, is_fill_key, parse_adjustment_or_fill},
    color::PsdColorPlan,
    error::PsdImportError,
    inventory::{
        BlendClassification, LayerBlockKind, ResourceKind, SectionClassification,
        blend_display_name, classify_blend_mode, classify_layer_block, classify_resource,
        classify_section_type, is_special_fill_opacity_blend,
    },
    limits::{
        PsdImportLimits, check_cancelled, effective_memory_budget, preflight_file,
        preflight_flattened_bytes, preflight_header,
    },
    pixels::{
        decode_alpha_channels_as_selections, decode_flattened_paint_source, decode_layer_mask,
        decode_layer_paint_source, decode_saved_composite, layer_has_stored_pixels,
    },
    report::{
        DocumentExtrasCounts, ImportReport, PsdImportOutcome, ReportKind, SavedComposite,
    },
    smart::{SmartFilterCache, SmartFilterMaskLookup},
    styles::inspect_layer_effects_and_blending,
    text::extract_text_fonts,
    vector::{is_shape_layer, parse_vector_mask, try_build_vector_shape},
};
use layer_core::{
    Artwork, Attachment, Document, Guides, ImageResolution, LayerBlend, MAX_NAME_BYTES,
    Occurrence, OccurrenceContent, OccurrenceHandle, Point, PortableId, ResolutionUnit,
    RulerGeometry, Stack,
};
use psd_format::{
    BlockData, Head, LayerRecord, PsdFile, Source, VersionedDescriptor, annotations,
    descriptor::Value as DescriptorValue,
    guides as psd_guides,
    resources::ids as res_ids,
};
use std::sync::{Arc, atomic::AtomicBool};

const MAX_RULERS: usize = 1024;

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
    if !sniff_psd(bytes) {
        return Err(PsdImportError::NotPsd);
    }
    if bytes.len() as u64 > limits.max_file_bytes {
        return Err(PsdImportError::MemoryLimitExceeded {
            estimated_bytes: bytes.len() as u64,
            budget_bytes: limits.max_file_bytes,
        });
    }

    let head = Head::from_bytes(bytes).map_err(PsdImportError::Parse)?;
    preflight_header(&head.header, limits)?;
    let icc = head
        .resource(res_ids::ICC_PROFILE)
        .map(|r| r.data.as_slice());
    let color_plan = PsdColorPlan::from_header_and_icc(&head.header, icc)?;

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
            if let Err(err) = preflight_file(parsed, limits, cancelled) {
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
            preflight_flattened_bytes(bytes.len() as u64, &head.header, limits)?;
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

    preflight_file(&file, limits, cancelled)?;
    import_parsed_file(
        &file,
        source_name,
        &color_plan,
        limits,
        salvaged,
        decoded_merged.as_deref(),
        merged_damaged,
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
    if source.get().len() > limits.max_file_bytes {
        return Err(PsdImportError::MemoryLimitExceeded {
            estimated_bytes: source.get().len(),
            budget_bytes: limits.max_file_bytes,
        });
    }
    let head = Head::from_source(&source).map_err(PsdImportError::Parse)?;
    preflight_header(&head.header, limits)?;
    let icc = head
        .resource(res_ids::ICC_PROFILE)
        .map(|r| r.data.as_slice());
    let color_plan = PsdColorPlan::from_header_and_icc(&head.header, icc)?;

    let mut preflight_error: Option<PsdImportError> = None;
    let (file, decoded_merged, merged_damaged) = match PsdFile::from_source_and_merged_preflight(
        source,
        |parsed| {
            if let Err(err) = preflight_file(parsed, limits, cancelled) {
                preflight_error = Some(err);
                return Err(psd_format::PsdError::Unsupported("preflight".into()));
            }
            Ok(color_plan.flattened_mode_label.is_none()
                || parsed.header.color_mode.color_channels().is_some_and(|cc| {
                    usize::from(parsed.header.channels)
                        > usize::from(cc) + usize::from(parsed.merged_has_alpha())
                }))
        },
        |parsed| !parsed.layers().is_empty(),
    ) {
        Ok((file, Some(Ok(buf)))) => (file, Some(buf), false),
        Ok((file, Some(Err(_)))) => (file, None, true),
        Ok((file, None)) => (file, None, false),
        Err(err) => {
            if let Some(preflight) = preflight_error.take() {
                return Err(preflight);
            }
            return Err(PsdImportError::Parse(err));
        }
    };

    preflight_file(&file, limits, cancelled)?;
    import_parsed_file(
        &file,
        source_name,
        &color_plan,
        limits,
        false,
        decoded_merged.as_deref(),
        merged_damaged,
        cancelled,
    )
}

pub fn import_psd_flattened_image(
    bytes: &[u8],
    limits: &PsdImportLimits,
    cancelled: &AtomicBool,
) -> Result<SavedComposite, PsdImportError> {
    check_cancelled(cancelled)?;
    if !sniff_psd(bytes) {
        return Err(PsdImportError::NotPsd);
    }
    if bytes.len() as u64 > limits.max_file_bytes {
        return Err(PsdImportError::MemoryLimitExceeded {
            estimated_bytes: bytes.len() as u64,
            budget_bytes: limits.max_file_bytes,
        });
    }
    let head = Head::from_bytes(bytes).map_err(PsdImportError::Parse)?;
    let budget = preflight_flattened_bytes(bytes.len() as u64, &head.header, limits)?;
    let icc = head
        .resource(res_ids::ICC_PROFILE)
        .map(|r| r.data.as_slice());
    let color_plan = PsdColorPlan::from_header_and_icc(&head.header, icc)?;

    let want_merged = color_plan.flattened_mode_label.is_none();
    let mut preflight_error: Option<PsdImportError> = None;
    let (file, decoded_merged) = match PsdFile::from_bytes_and_merged_preflight(
        bytes,
        |parsed| {
            if let Err(err) = preflight_flattened_bytes(bytes.len() as u64, &parsed.header, limits) {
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

#[allow(clippy::too_many_arguments)]
fn import_parsed_file(
    file: &PsdFile,
    source_name: &str,
    color_plan: &PsdColorPlan,
    limits: &PsdImportLimits,
    mut salvaged: bool,
    decoded_merged: Option<&[u8]>,
    merged_damaged: bool,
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
        source_name: source_name.to_string(),
        items: Vec::new(),
        extras: DocumentExtrasCounts {
            dropped_guides,
            ..DocumentExtrasCounts::default()
        },
        has_saved_composite: false,
    };

    if let Some((from, to)) = &color_plan.conversion_report {
        report.push_document(ReportKind::ColorConverted {
            from: from.clone(),
            to: to.clone(),
        });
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

    collect_document_extras(file, &mut report.extras);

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
        .saturating_add(decoded_alpha.spot_channels);
    if decoded_alpha.damaged_channels > 0 {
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
        let occ = Occurrence::new(OccurrenceContent::Paint(paint_handle), "Background");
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
            artwork: &mut artwork,
            report: &mut report,
            max_depth: limits.max_nesting_depth.saturating_sub(4).max(1),
            budget_bytes,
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

    let mut document = Document::from_artwork(artwork)
        .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;
    for sel_occ in selection_handles {
        document
            .working
            .selection_overlays
            .visibility
            .insert(sel_occ, false);
    }

    document
        .validate(limits.project)
        .map_err(PsdImportError::DocumentValidation)?;
    layer_color::validate_document_color(&document)
        .map_err(PsdImportError::DocumentValidation)?;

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
}

struct TreeBuildContext<'a> {
    file: &'a PsdFile,
    color_plan: &'a PsdColorPlan,
    smart_cache: &'a SmartFilterCache,
    artwork: &'a mut Artwork,
    report: &'a mut ImportReport,
    max_depth: usize,
    budget_bytes: u64,
    max_dim: u32,
    cancelled: &'a AtomicBool,
}

impl TreeBuildContext<'_> {
    fn build_root_layers(&mut self) -> Result<Vec<OccurrenceHandle>, PsdImportError> {
        let mut frame_stack: Vec<Vec<BuiltNode>> = vec![Vec::new()];

        for (layer_idx, rec) in self.file.layers().iter().enumerate() {
            check_cancelled(self.cancelled)?;
            let section_kind = rec.section_type();
            match classify_section_type(section_kind) {
                SectionClassification::GroupBoundary => {
                    frame_stack.push(Vec::new());
                }
                SectionClassification::OpenGroup | SectionClassification::ClosedGroup => {
                    let children = if frame_stack.len() > 1 {
                        frame_stack.pop().unwrap_or_default()
                    } else {
                        Vec::new()
                    };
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
                        if let Some(parent) = frame_stack.last_mut() {
                            parent.extend(children);
                        }
                        continue;
                    }
                    let group_node = self.build_group_node(rec, children, is_artboard)?;
                    if let Some(parent) = frame_stack.last_mut() {
                        parent.push(group_node);
                    }
                }
                SectionClassification::Layer | SectionClassification::Unknown(_) => {
                    if let Some(node) = self.build_leaf_node(rec, layer_idx)?
                        && let Some(parent) = frame_stack.last_mut()
                    {
                        parent.push(node);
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
        self.finalize_stack_entries(root_bottom_to_top)
    }

    fn build_group_node(
        &mut self,
        rec: &LayerRecord,
        children_bottom_to_top: Vec<BuiltNode>,
        is_artboard: bool,
    ) -> Result<BuiltNode, PsdImportError> {
        let name = rec.name();
        let hidden = !rec.is_visible();
        let occ_id = PortableId::random();

        let divider_blend = rec
            .section_divider()
            .and_then(|sd| sd.blend_mode)
            .unwrap_or(rec.blend_mode);
        let (mut blend, is_pass_through) = match classify_blend_mode(divider_blend) {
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

        let effects_info = inspect_layer_effects_and_blending(rec);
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

        let entries = self.finalize_stack_entries(children_bottom_to_top)?;
        let stack_handle = self
            .artwork
            .stacks
            .insert(PortableId::random(), Stack { entries })
            .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;

        let mut occ = Occurrence::new(OccurrenceContent::Stack(stack_handle), truncate_name(&name));
        occ.visible = !hidden;
        occ.opacity = opacity;
        occ.blend = blend;
        occ.locked = is_fully_locked(rec);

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

        let handle = self
            .artwork
            .occurrences
            .insert(occ_id, occ)
            .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;

        Ok(BuiltNode {
            handle,
            id: occ_id,
            name,
            hidden,
            is_adjustment: false,
            is_fill_generator: false,
            is_pass_through_group,
            is_clipped,
        })
    }

    fn build_leaf_node(
        &mut self,
        rec: &LayerRecord,
        layer_idx: usize,
    ) -> Result<Option<BuiltNode>, PsdImportError> {
        let name = rec.name();
        let hidden = !rec.is_visible();
        let occ_id = PortableId::random();
        let canvas_size = [self.file.header.width, self.file.header.height];
        let has_pixels = layer_has_stored_pixels(rec);

        let blend = match classify_blend_mode(rec.blend_mode) {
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
        let opacity = self.resolve_opacity(base_opacity, fill_opacity, blend, occ_id, &name, hidden);
        let effects_info = inspect_layer_effects_and_blending(rec);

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

        if is_shape {
            if let Some(vector) = try_build_vector_shape(rec, canvas_size, self.color_plan) {
                let vec_handle = self
                    .artwork
                    .vectors
                    .insert(PortableId::random(), vector)
                    .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;
                self.report_effects_and_blending(&effects_info, occ_id, &name, hidden);
                self.report_unknown_blocks_on_kept_layer(rec, occ_id, &name, hidden);
                let mut occ =
                    Occurrence::new(OccurrenceContent::Vector(vec_handle), truncate_name(&name));
                occ.visible = !hidden;
                occ.opacity = opacity;
                occ.blend = blend;
                occ.locked = is_fully_locked(rec);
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
                    occ.mask =
                        Some(decoded_mask.mask_use_template.into_mask_use(cov_handle, [0, 0]));
                }
                let handle = self
                    .artwork
                    .occurrences
                    .insert(occ_id, occ)
                    .map_err(|e| PsdImportError::DocumentValidation(e.to_string()))?;
                return Ok(Some(BuiltNode {
                    handle,
                    id: occ_id,
                    name,
                    hidden,
                    is_adjustment: false,
                    is_fill_generator: false,
                    is_pass_through_group: false,
                    is_clipped: rec.clipping != 0,
                }));
            }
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
                    occ.locked = is_fully_locked(rec);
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
                    return Ok(Some(BuiltNode {
                        handle,
                        id: occ_id,
                        name,
                        hidden,
                        is_adjustment: !fill,
                        is_fill_generator: fill,
                        is_pass_through_group: false,
                        is_clipped: rec.clipping != 0,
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
        let decoded = match decode_layer_paint_source(
            rec,
            self.file,
            self.color_plan,
            smart_mix,
            self.budget_bytes,
            self.max_dim,
            self.cancelled,
        ) {
            Ok(d) => d,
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
        };

        if !decoded.had_pixels
            && matches!(
                &converted_notice,
                Some((ReportKind::SmartObjectAsPixels, _))
            )
        {
            self.report.push_layer(
                ReportKind::SmartObjectWithoutPixels,
                None,
                name,
                hidden,
            );
            return Ok(None);
        }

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

        self.report_effects_and_blending(effects_info, occ_id, &name, hidden);
        self.report_unknown_blocks_on_kept_layer(rec, occ_id, &name, hidden);

        let mut occ = Occurrence::new(OccurrenceContent::Paint(paint_handle), truncate_name(&name));
        occ.visible = !hidden;
        occ.opacity = opacity;
        occ.blend = blend;
        occ.offset = decoded.offset;
        occ.locked = is_fully_locked(rec);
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

        Ok(Some(BuiltNode {
            handle,
            id: occ_id,
            name,
            hidden,
            is_adjustment: false,
            is_fill_generator: false,
            is_pass_through_group: false,
            is_clipped: rec.clipping != 0,
        }))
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

    fn resolve_opacity(
        &mut self,
        base_opacity: f32,
        fill_opacity: f32,
        blend: LayerBlend,
        occ_id: PortableId,
        name: &str,
        hidden: bool,
    ) -> f32 {
        if fill_opacity >= 1.0 - 1e-4 {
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
        nodes_bottom_to_top: Vec<BuiltNode>,
    ) -> Result<Vec<OccurrenceHandle>, PsdImportError> {
        let mut output: Vec<BuiltNode> = Vec::with_capacity(nodes_bottom_to_top.len());
        let mut current_base: Option<usize> = None;

        for mut node in nodes_bottom_to_top {
            if !node.is_clipped {
                if let Some(occ) = self.artwork.occurrences.get_mut(node.handle) {
                    occ.attachment = Attachment::None;
                }
                if node.is_adjustment {
                    current_base = None;
                } else {
                    current_base = Some(output.len());
                }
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

        output.reverse();
        Ok(output.into_iter().map(|n| n.handle).collect())
    }

    fn wrap_single_base_in_isolated_group(
        &mut self,
        base: BuiltNode,
    ) -> Result<BuiltNode, PsdImportError> {
        let (blend, opacity, visible, locked) = {
            let occ = self
                .artwork
                .occurrences
                .get_mut(base.handle)
                .ok_or_else(|| PsdImportError::DocumentValidation("Missing fill base".into()))?;
            let saved = (occ.blend, occ.opacity, occ.visible, occ.locked);
            occ.blend = LayerBlend::Normal;
            occ.opacity = 1.0;
            occ.visible = true;
            occ.locked = false;
            occ.attachment = Attachment::None;
            saved
        };

        let stack_handle = self
            .artwork
            .stacks
            .insert(
                PortableId::random(),
                Stack {
                    entries: vec![base.handle],
                },
            )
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
            is_clipped: false,
        })
    }

    fn wrap_clipped_adjustment_run(
        &mut self,
        mut run_members: Vec<BuiltNode>,
        adj: BuiltNode,
    ) -> Result<BuiltNode, PsdImportError> {
        let base_handle = run_members[0].handle;
        let base_name = run_members[0].name.clone();
        let (blend, opacity, visible, locked) = {
            let occ = self
                .artwork
                .occurrences
                .get_mut(base_handle)
                .ok_or_else(|| PsdImportError::DocumentValidation("Missing clip base".into()))?;
            let saved = (occ.blend, occ.opacity, occ.visible, occ.locked);
            occ.blend = LayerBlend::Normal;
            occ.opacity = 1.0;
            occ.visible = true;
            occ.locked = false;
            occ.attachment = Attachment::None;
            saved
        };
        if let Some(occ) = self.artwork.occurrences.get_mut(adj.handle) {
            occ.attachment = Attachment::None;
        }
        run_members.push(adj);
        run_members.reverse();

        let stack_handle = self
            .artwork
            .stacks
            .insert(
                PortableId::random(),
                Stack {
                    entries: run_members.into_iter().map(|n| n.handle).collect(),
                },
            )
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
        })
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

fn layer_protection_flags(rec: &LayerRecord) -> u32 {
    rec.block(b"lspf")
        .and_then(|b| b.parsed())
        .and_then(Result::ok)
        .map_or(0, |d| match d {
            BlockData::Protection(bits) => bits,
            _ => 0,
        })
}

fn is_fully_locked(rec: &LayerRecord) -> bool {
    layer_protection_flags(rec) & 0x8000_0000 != 0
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

fn parse_guides(file: &PsdFile) -> (Vec<(PortableId, RulerGeometry)>, u32) {
    let w = file.header.width as f32;
    let h = file.header.height as f32;
    let mut rulers = Vec::new();
    let mut dropped = 0u32;
    let push_guide = |rulers: &mut Vec<(PortableId, RulerGeometry)>,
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
            }
        } else {
            RulerGeometry::Straight {
                start: Point { x: 0.0, y: pos },
                end: Point { x: w.max(1.0), y: pos },
            }
        };
        if geom.validate().is_ok() {
            if rulers.len() >= MAX_RULERS {
                *dropped = (*dropped).saturating_add(1);
                return;
            }
            rulers.push((PortableId::random(), geom));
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

    for (idx, rec) in file.layers().iter().enumerate() {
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
        let prot = layer_protection_flags(rec);
        let has_pixel_or_pos_lock = (prot & 0x0000_000e) != 0 && (prot & 0x8000_0000) == 0;
        if has_pixel_or_pos_lock && !is_background_layer(rec, idx) {
            extras.pixel_and_position_locks = extras.pixel_and_position_locks.saturating_add(1);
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
    let version = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
    if version == 6 && data.len() >= 28 {
        let mut pos = 20usize;
        if pos + 4 <= data.len() {
            let name_chars =
                u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]])
                    as usize;
            pos = pos.saturating_add(4 + name_chars.saturating_mul(2));
            if pos + 4 <= data.len() {
                return u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]])
                    .max(1);
            }
        }
    }
    if version >= 7
        && data.len() >= 8
        && let Ok((vd, _)) = VersionedDescriptor::parse_prefix(&data[4..])
        && let Some(DescriptorValue::List(list)) = vd.descriptor.get("slices")
    {
        return list.len() as u32;
    }
    1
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
