//! Shared photo-to-master policy. Original samples and metadata are retained;
//! source file locations remain the host's separate, read-only import reference.
use crate::photo::{DecodedLayeredPhoto, MAX_ANIMATION_FRAMES, PhotoOmission};
use layer_core::{
    Artwork, BlendSpace, Document, DocumentMemory, DocumentNames, MemoryBudget, PhotoMetadata,
    ProjectLimits,
    authored::{
        Image, ImportReportItem, ImportReportKind, ImportReportRecord, Occurrence,
        OccurrenceContent, PaintBase, PaintSource, PortableId, SourceTarget, bound_report_string,
    },
    color::{ColorProfile, DocumentColor, RgbSpace, SampleDepth, source::SourceImage},
};
use std::{collections::HashMap, sync::Arc};

/// An explicit source assumption changes its interpretation, never its samples.
/// Validate the transform before publishing this choice into a live document.
pub fn assume_source_profile(
    mut source: SourceImage,
    profile: ColorProfile,
) -> Result<SourceImage, String> {
    source.interpretation =
        crate::repair_source_interpretation(source.interpretation, RgbSpace::ProPhoto, profile)?;
    source.validate()?;
    Ok(source)
}

fn common_working_space<'a>(profiles: impl IntoIterator<Item = &'a ColorProfile>) -> Result<RgbSpace, String> {
    let mut agreed: Option<Option<RgbSpace>> = None;
    let mut measured = Vec::new();
    for profile in profiles {
        if measured.contains(&profile) {
            continue;
        }
        measured.push(profile);
        let suggested = crate::suggested_working_space(profile, Default::default())?;
        agreed = Some(match agreed {
            None => suggested,
            Some(prev) if prev == suggested => prev,
            Some(_) => None,
        });
    }
    Ok(agreed.flatten().unwrap_or(RgbSpace::ProPhoto))
}

fn photo_omission_items(frame_count: usize, omissions: &[PhotoOmission]) -> Result<Vec<ImportReportItem>, String> {
    let (mut timing, mut first, mut primary) = (false, false, false);
    let mut items = Vec::with_capacity(omissions.len());
    for &omission in omissions {
        let kind = match omission {
            PhotoOmission::AnimationTimingLost if !timing && frame_count > 1 => { timing = true; ImportReportKind::AnimationTimingNotKept }
            PhotoOmission::FirstFrameOnly if !first && !primary && frame_count == 1 => { first = true; ImportReportKind::OnlyFirstFrameImported }
            PhotoOmission::PrimaryImageOnly if !primary && !first && frame_count == 1 => { primary = true; ImportReportKind::OnlyPrimaryImageImported }
            _ => return Err("Inconsistent photo omissions".into()),
        };
        items.push(ImportReportItem { kind, occurrence_id: None, layer_name: None, hidden: false, fonts: Vec::new() });
    }
    Ok(items)
}

pub fn photo_project(source: SourceImage, metadata: PhotoMetadata, paint: Arc<str>, depth: SampleDepth) -> Result<Document, String> {
    source.validate()?;
    if source.interpretation.depth.is_float() && !depth.is_float() {
        return Err("HDR placement requires an HDR document; export an SDR rendition for SDR placement".into());
    }
    let space = crate::suggested_working_space(&source.interpretation.profile, Default::default())?.unwrap_or(RgbSpace::ProPhoto);
    let mut document = Document::new(PortableId::random(), source.extent[0], source.extent[1], DocumentNames { paint, paper: "".into() });
    let composition = document.artwork.compositions.get_mut(document.artwork.root).unwrap();
    composition.resolution = source.resolution;
    composition.color = DocumentColor { space, depth };
    composition.blend = BlendSpace::Perceptual.for_depth(depth);
    document.artwork.metadata = Arc::new(metadata);
    let SourceTarget::Paint(paint) = document.working.target.unwrap() else { unreachable!() };
    document.artwork.paint.get_mut(paint).unwrap().base = Some(PaintBase::new(Arc::new(source).into()));
    let document = document.without_paper().map_err(|error| error.to_string())?;
    document.validate(ProjectLimits::default())?;
    crate::validate_document_color(&document)?;
    Ok(document)
}

pub fn photo_layers_project(
    layered: DecodedLayeredPhoto,
    stem: Arc<str>,
    source_name: &str,
    depth: SampleDepth,
    mut frame_name: impl FnMut(usize) -> Arc<str>,
) -> Result<Document, String> {
    let frame_count = layered.frames.len();
    if frame_count == 0 { return Err("Photo has no frames".into()); }
    if frame_count > MAX_ANIMATION_FRAMES { return Err("Animation frame limit exceeded".into()); }
    let report_items = photo_omission_items(frame_count, &layered.omissions)?;
    for frame in &layered.frames {
        frame.source.validate()?;
        if frame.source.interpretation.depth.is_float() && !depth.is_float() {
            return Err("HDR placement requires an HDR document; export an SDR rendition for SDR placement".into());
        }
        for axis in 0..2 {
            let offset = u32::try_from(frame.offset[axis]).map_err(|_| "Frame is outside canvas extent")?;
            if offset.checked_add(frame.source.extent[axis]).is_none_or(|end| end > layered.extent[axis]) {
                return Err("Frame is outside canvas extent".into());
            }
        }
    }

    let space = common_working_space(layered.frames.iter().map(|frame| &frame.source.interpretation.profile))?;
    let mut artwork = Artwork::new(layered.extent).map_err(str::to_owned)?;
    artwork.id = PortableId::random();
    let composition = artwork.compositions.get_mut(artwork.root).unwrap();
    composition.resolution = layered.frames[0].source.resolution;
    composition.color = DocumentColor { space, depth };
    composition.blend = BlendSpace::Perceptual.for_depth(depth);
    let root_stack = composition.result;
    artwork.metadata = Arc::new(layered.metadata);

    let mut entries = Vec::with_capacity(frame_count);
    let mut frame1 = None;
    for (index, frame) in layered.frames.into_iter().enumerate().rev() {
        let mut base = PaintBase::new(Arc::new(frame.source).into());
        base.offset = [frame.offset[0] as u32, frame.offset[1] as u32];
        let paint_handle = artwork.paint.insert(PortableId::random(), PaintSource {
            color_mode: Default::default(), domain: layered.extent, raster: Default::default(), base: Some(base), operations: Default::default(),
        }).map_err(|error| error.to_string())?;
        let name: Arc<str> = if frame_count == 1 { bound_report_string(&stem).into() } else { bound_report_string(&frame_name(index + 1)).into() };
        let mut occ = Occurrence::new(OccurrenceContent::Paint(paint_handle), name);
        occ.visible = index == 0;
        let occ_handle = artwork.occurrences.insert(PortableId::random(), occ).map_err(|error| error.to_string())?;
        entries.push(occ_handle);
        if index == 0 { frame1 = Some((occ_handle, paint_handle)); }
    }
    artwork.stacks.get_mut(root_stack).unwrap().entries = entries;

    if !report_items.is_empty() {
        artwork.import_reports.insert(PortableId::random(), ImportReportRecord {
            composition: artwork.root, source_name: bound_report_string(source_name), items: report_items, extras: Default::default(), has_saved_composite: false,
        }).map_err(|error| error.to_string())?;
    }

    let mut document = Document::from_artwork(artwork).map_err(|error| error.to_string())?;
    if let Some((occ_handle, paint_handle)) = frame1 {
        document.working.occurrence = Some(occ_handle);
        document.working.target = Some(SourceTarget::Paint(paint_handle));
        document.working.layer_selection.insert(occ_handle);
        document.working.layer_anchor = Some(occ_handle);
    }
    if layered.reservation.is_some() {
        document = document.with_memory(DocumentMemory::new(MemoryBudget::process(), layered.reservation));
    }
    document.admit_saved_tiles(0).map_err(|error| error.to_string())?;
    document.validate(ProjectLimits::default())?;
    crate::validate_document_color(&document)?;
    Ok(document)
}

pub fn reinterpret_photo_document(document: &Document, profile: ColorProfile) -> Result<Document, String> {
    let has_untagged = document.artwork.paint.iter().any(|(_, _, paint)| {
        paint.base.as_ref().is_some_and(|base| base.is_original() && base.image.interpretation.profile_assumed)
    });
    let single_direct = !has_untagged && document.artwork.objects.is_empty() && document.artwork.paint.iter().count() == 1
        && document.artwork.paint.iter().all(|(_, _, paint)| paint.base.as_ref().is_some_and(PaintBase::is_original));
    if !has_untagged && !single_direct { return Err("No interpretation is needed".into()); }
    let should_update = |base: &PaintBase| base.is_original() && (single_direct || base.image.interpretation.profile_assumed);

    let profiles = document.artwork.paint.iter().filter_map(|(_, _, paint)| {
        paint.base.as_ref().map(|base| if should_update(base) { &profile } else { &base.image.interpretation.profile })
    }).chain(document.artwork.objects.iter().map(|(_, _, object)| &object.image.interpretation.profile));
    let space = common_working_space(profiles)?;

    let mut repaired: HashMap<PortableId, Image> = HashMap::new();
    for (_, _, paint) in document.artwork.paint.iter() {
        let Some(base) = paint.base.as_ref().filter(|base| should_update(base)) else { continue };
        let id = base.image.id();
        if repaired.contains_key(&id) { continue; }
        let mut source = (**base.image.storage()).clone();
        source.interpretation = crate::repair_source_interpretation(source.interpretation, space, profile.clone())?;
        source.validate()?;
        repaired.insert(id, Arc::new(source).into());
    }

    let mut artwork = document.artwork.clone();
    artwork.compositions.get_mut(artwork.root).ok_or("Missing root composition")?.color.space = space;
    let paint_handles: Vec<_> = artwork.paint.iter().map(|(handle, _, _)| handle).collect();
    for handle in paint_handles {
        let Some(base) = artwork.paint.get_mut(handle).and_then(|paint| paint.base.as_mut()) else { continue };
        if should_update(base) {
            base.image = repaired[&base.image.id()].clone();
        }
    }

    let mut candidate = Document::from_artwork(artwork).map_err(|error| error.to_string())?;
    candidate.working = document.working.clone();
    candidate.revision = document.revision;
    candidate = candidate.with_memory(document.memory().clone());
    candidate.admit_saved_tiles(0).map_err(|error| error.to_string())?;
    candidate.validate(ProjectLimits::default())?;
    crate::validate_document_color(&candidate)?;
    Ok(candidate)
}
