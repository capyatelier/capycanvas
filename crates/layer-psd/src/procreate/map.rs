use crate::{
    clip::{map::{ClipLayerExtra, decode_preview_to_planes, saved_composite_from_png}, tiles::ClipAdmission},
    color::PsdColorPlan,
    error::PsdImportError,
    import::SkippedResourceExtras,
    limits::{PsdImportLimits, check_cancelled, effective_memory_budget, estimate_merged_working_bytes, preflight_header},
    pixels::decode_saved_composite,
    plist::{ArchiveError, KeyedArchive, KeyedObject, Value},
    procreate::{
        ARCHIVE_MEMBER, MAX_ARCHIVE_BYTES, Package, REFERENCE_IMAGE_MEMBER, THUMBNAIL_MEMBER, damaged,
        tiles::{Canvas, DecodedLayer, Orientation, Plane, TileEntry, decode_composite, decode_layer, decode_tile, empty_channels},
    },
    report::SavedComposite,
};
use layer_core::{LayerBlend, color::{ColorProfile, ProfileChannels, RgbSpace}};
use psd_format::{
    BlendMode, BlendingRanges, ColorMode, Compression, Descriptor, Header, ImageData, ImageResource,
    LayerFlags, LayerInfo, LayerInfoPlacement, LayerMask, LayerRecord, MaskData, PsdFile, Rect,
    ResolutionInfo, SectionType, TaggedBlock, Version, VersionedDescriptor,
    descriptor::{UnicodeString, Value as DescValue},
    resources::{VersionInfo, encode_legacy_name, ids as res_ids},
};
use std::{io::{Read, Seek}, sync::atomic::AtomicBool};

const DEFAULT_TILE: u32 = 256;

pub struct BuiltProcreatePsd {
    pub file: PsdFile,
    pub decoded_merged: Option<Vec<u8>>,
    pub layer_extras: Vec<Vec<ClipLayerExtra>>,
    pub(crate) extras: SkippedResourceExtras,
    pub(crate) layers_unreadable: bool,
}

fn parse_size(text: &str) -> Option<(u32, u32)> {
    let (a, b) = text.trim().strip_prefix('{')?.strip_suffix('}')?.split_once(',')?;
    let (w, h) = (a.trim().parse::<f64>().ok()?, b.trim().parse::<f64>().ok()?);
    let fits = |v: f64| v.is_finite() && v >= 1.0 && v <= f64::from(u32::MAX);
    (fits(w) && fits(h)).then(|| (w.round() as u32, h.round() as u32))
}

fn read_archive(package: &Package, input: &mut (impl Read + Seek)) -> Result<KeyedArchive, PsdImportError> {
    let bytes = package.read_named(input, ARCHIVE_MEMBER, MAX_ARCHIVE_BYTES)?.ok_or(PsdImportError::NotPsd)?;
    KeyedArchive::read(&bytes, MAX_ARCHIVE_BYTES).map_err(|error| match error {
        ArchiveError::LimitExceeded => PsdImportError::StructureLimitExceeded,
        ArchiveError::Malformed | ArchiveError::UnsupportedVersion => damaged("document"),
    })
}

fn canvas_of(root: &KeyedObject<'_>) -> Result<Canvas, PsdImportError> {
    let (width, height) = root.string("size").as_deref().and_then(parse_size).ok_or_else(|| damaged("canvas size"))?;
    let tile = match root.checked("tileSize") {
        None => DEFAULT_TILE,
        Some(size) => size.ok().and_then(Value::as_real).filter(|t| t.fract() == 0.0 && (16.0..=4096.0).contains(t)).ok_or_else(|| damaged("tile size"))? as u32,
    };
    let orientation = Orientation::from_archive(
        root.int("orientation").unwrap_or(1),
        root.bool("flippedHorizontally").unwrap_or(false),
        root.bool("flippedVertically").unwrap_or(false),
    );
    Ok(Canvas { width, height, tile, orientation })
}

pub(super) fn rgb_header(width: u32, height: u32, channels: u16) -> Header {
    Header { version: Version::Psb, reserved: [0; 6], channels, height, width, depth: 8, color_mode: ColorMode::Rgb }
}

fn utf16be_prefixed(name: &str) -> Vec<u8> {
    let units: Vec<u16> = name.encode_utf16().collect();
    let mut out = Vec::with_capacity(4 + units.len() * 2);
    out.extend_from_slice(&(units.len() as u32).to_be_bytes());
    for u in units { out.extend_from_slice(&u.to_be_bytes()); }
    out
}

fn section_block(kind: SectionType, blend: BlendMode) -> TaggedBlock {
    let mut lsct = kind.as_u32().to_be_bytes().to_vec();
    lsct.extend_from_slice(b"8BIM");
    lsct.extend_from_slice(&blend.key());
    TaggedBlock::new(*b"lsct", lsct)
}

fn record(name: &str, rect: Rect, channels: Vec<psd_format::ChannelData>, blend_mode: BlendMode, opacity: u8, flags: LayerFlags, blocks: Vec<TaggedBlock>) -> LayerRecord {
    let mut all = vec![TaggedBlock::new(*b"luni", utf16be_prefixed(name))];
    all.extend(blocks);
    LayerRecord {
        rect, channels, blend_mode, opacity, clipping: 0, flags, filler: 0, mask: MaskData::None,
        blending_ranges: BlendingRanges::full(4), name: encode_legacy_name(name), blocks: all, extra_trailing: Vec::new(),
    }
}

fn opacity_byte(value: Option<f64>) -> u8 {
    (value.filter(|v| v.is_finite()).unwrap_or(1.0).clamp(0.0, 1.0) * 255.0).round() as u8
}

pub fn map_blend(item: &KeyedObject<'_>) -> BlendMode {
    let mode = item.int("extendedBlend2").or_else(|| item.int("extendedBlend")).or_else(|| item.int("blend")).unwrap_or(0);
    match mode {
        0 => BlendMode::Normal,
        1 => BlendMode::Multiply,
        2 => BlendMode::Screen,
        3 => BlendMode::LinearDodge,
        4 => BlendMode::Lighten,
        5 => BlendMode::Exclusion,
        6 => BlendMode::Difference,
        7 => BlendMode::Subtract,
        8 => BlendMode::LinearBurn,
        9 => BlendMode::ColorDodge,
        10 => BlendMode::ColorBurn,
        11 => BlendMode::Overlay,
        12 => BlendMode::HardLight,
        13 => BlendMode::Color,
        14 => BlendMode::Luminosity,
        15 => BlendMode::Hue,
        16 => BlendMode::Saturation,
        17 => BlendMode::SoftLight,
        19 | 34 => BlendMode::Darken,
        20 => BlendMode::HardMix,
        21 => BlendMode::VividLight,
        22 => BlendMode::LinearLight,
        23 => BlendMode::PinLight,
        24 => BlendMode::LighterColor,
        25 => BlendMode::DarkerColor,
        26 => BlendMode::Divide,
        _ => BlendMode::Unknown(*b"pcr?"),
    }
}

fn read_tile(package: &Package, input: &mut (impl Read + Seek), canvas: &Canvas, bpp: usize, entry: &TileEntry, admission: &mut ClipAdmission) -> Result<Option<Vec<u8>>, PsdImportError> {
    let tile = canvas.tile as usize;
    let raw = tile * tile * bpp;
    let packed_len = package.member_length(entry.member);
    admission.check_working(packed_len.saturating_add(raw as u64).saturating_mul(2))?;
    let Ok(packed) = package.read_member(input, entry.member, raw.saturating_mul(2).max(1 << 20)) else { return Ok(None) };
    let (cols, rows) = (canvas.width.saturating_sub(entry.col * canvas.tile).min(canvas.tile), canvas.height.saturating_sub(entry.row * canvas.tile).min(canvas.tile));
    Ok(decode_tile(&packed, entry.codec, cols as usize * rows as usize * bpp))
}

fn composite_planes(
    package: &Package, input: &mut (impl Read + Seek), root: &KeyedObject<'_>, canvas: &Canvas,
    admission: &mut ClipAdmission, cancelled: &AtomicBool,
) -> Result<Option<(Vec<u8>, bool)>, PsdImportError> {
    let Some(tiles) = root.object("composite").and_then(|c| c.string("UUID")).and_then(|uuid| package.tiles.get(&uuid)) else { return Ok(None) };
    let mut read = |entry: &TileEntry, admission: &mut ClipAdmission| read_tile(package, input, canvas, 4, entry, admission);
    decode_composite(canvas, tiles, &mut read, admission, cancelled)
}

struct Builder<'a, R> {
    package: &'a Package,
    input: &'a mut R,
    canvas: &'a Canvas,
    admission: ClipAdmission,
    records: Vec<LayerRecord>,
    layer_extras: Vec<Vec<ClipLayerExtra>>,
    cancelled: &'a AtomicBool,
}

fn is_group(item: &KeyedObject<'_>) -> bool {
    matches!(item.class_name(), Some("SilicaGroup" | "ValkyrieGroup"))
}

fn count_nodes(items: &[Option<KeyedObject<'_>>], depth: usize, limits: &PsdImportLimits, mut counted: usize) -> Result<usize, PsdImportError> {
    if depth > limits.max_nesting_depth {
        return Err(PsdImportError::StructureLimitExceeded);
    }
    for item in items {
        counted += 1;
        if counted > limits.project.layers {
            return Err(PsdImportError::UnsupportedLayerCount { count: counted, max: limits.project.layers });
        }
        if let Some(Ok(children)) = item.as_ref().filter(|item| is_group(item)).and_then(|item| item.list("children")) {
            counted = count_nodes(&children, depth + 1, limits, counted)?;
        }
    }
    Ok(counted)
}

impl<R: Read + Seek> Builder<'_, R> {
    fn push(&mut self, rec: LayerRecord, extras: Vec<ClipLayerExtra>) {
        self.records.push(rec);
        self.layer_extras.push(extras);
    }

    fn decode(&mut self, uuid: &str, plane: Plane) -> Result<DecodedLayer, PsdImportError> {
        let Some(tiles) = self.package.tiles.get(uuid) else {
            return Ok(DecodedLayer { rect: Rect::default(), channels: empty_channels(plane), damaged_tiles: 0, intact_tiles: 0 });
        };
        let (package, input, canvas) = (self.package, &mut *self.input, self.canvas);
        let bpp = match plane { Plane::Color => 4, Plane::Mask => 1 };
        let mut read = |entry: &TileEntry, admission: &mut ClipAdmission| read_tile(package, input, canvas, bpp, entry, admission);
        decode_layer(canvas, tiles, plane, &mut read, &mut self.admission, self.cancelled)
    }

    fn add_items(&mut self, items: &[Option<KeyedObject<'_>>], other_frames: &[bool]) -> Result<(), PsdImportError> {
        for (at, item) in items.iter().enumerate().rev() {
            check_cancelled(self.cancelled)?;
            let other_frame = other_frames.get(at).copied().unwrap_or(false);
            match item {
                None => self.add_unreadable("", false, false),
                Some(item) if is_group(item) => self.add_group(item, other_frame)?,
                Some(item) => self.add_layer(item, other_frame)?,
            }
        }
        Ok(())
    }

    fn add_unreadable(&mut self, name: &str, hidden: bool, clipped: bool) {
        let mut flags = LayerFlags(0);
        flags.set_hidden(hidden);
        let mut rec = record(name, Rect::default(), empty_channels(Plane::Color), BlendMode::Normal, 255, flags, Vec::new());
        rec.clipping = u8::from(clipped);
        self.push(rec, vec![ClipLayerExtra::DamagedLayer]);
    }

    fn add_group(&mut self, item: &KeyedObject<'_>, other_frame: bool) -> Result<(), PsdImportError> {
        let name = item.string("name").unwrap_or_default();
        let hidden = other_frame || item.bool("isHidden").unwrap_or(false);
        let clipped = item.bool("isClipped").unwrap_or(false);
        let Some(Ok(children)) = item.list("children") else {
            self.add_unreadable(&name, hidden, clipped);
            return Ok(());
        };
        let divider = record("</Layer set>", Rect::default(), empty_channels(Plane::Color), BlendMode::Normal, 0, LayerFlags(LayerFlags::HIDDEN), vec![section_block(SectionType::BoundingDivider, BlendMode::Normal)]);
        self.push(divider, Vec::new());
        self.add_items(&children, &[])?;
        let mut flags = LayerFlags(0);
        flags.set_hidden(hidden);
        let kind = if item.bool("isCollapsed").unwrap_or(false) { SectionType::ClosedFolder } else { SectionType::OpenFolder };
        let lspf = u32::from(item.bool("isLocked").unwrap_or(false)) << 31;
        let mut rec = record(&name, Rect::default(), empty_channels(Plane::Color), BlendMode::PassThrough, opacity_byte(item.real("opacity")), flags,
            vec![section_block(kind, BlendMode::PassThrough), TaggedBlock::new(*b"lspf", lspf.to_be_bytes().to_vec())]);
        rec.clipping = u8::from(clipped);
        self.push(rec, Vec::new());
        Ok(())
    }

    fn add_layer(&mut self, item: &KeyedObject<'_>, other_frame: bool) -> Result<(), PsdImportError> {
        let text = item.object("text");
        let name = item.string("name").filter(|n| !n.trim().is_empty())
            .or_else(|| text.as_ref().and_then(|t| t.object("attributedString")).and_then(|s| s.string("NSString")))
            .unwrap_or_default();
        let hidden = other_frame || item.bool("hidden").unwrap_or(false);
        let clipped = item.bool("clipped").unwrap_or(false);
        let Some(uuid) = record_uuid(item) else {
            self.add_unreadable(&name, hidden, clipped);
            return Ok(());
        };
        let mut extras = Vec::new();
        let decoded = self.decode(&uuid, Plane::Color)?;
        match (decoded.damaged_tiles, decoded.intact_tiles) {
            (0, _) => {}
            (_, 0) => extras.push(ClipLayerExtra::DamagedLayer),
            _ => extras.push(ClipLayerExtra::DamagedAreas),
        }
        let mut channels = decoded.channels;
        let mut mask = MaskData::None;
        if let Some(mask_item) = item.checked_object("mask") {
            let mask_item = mask_item.ok();
            let decoded_mask = mask_item.as_ref().and_then(record_uuid).map(|u| self.decode(&u, Plane::Mask)).transpose()?;
            match decoded_mask.filter(|m| m.damaged_tiles == 0) {
                None => extras.push(ClipLayerExtra::DamagedMask),
                Some(decoded_mask) => {
                    let flags = u8::from(mask_item.and_then(|m| m.bool("hidden")).unwrap_or(false)) << 1;
                    mask = MaskData::Mask(LayerMask::new(decoded_mask.rect, 255, flags));
                    channels.extend(decoded_mask.channels);
                }
            }
        }
        let mut flags = LayerFlags(0);
        flags.set_hidden(hidden);
        let preserve = item.bool("preserve").unwrap_or(false);
        flags.set_transparency_protected(preserve);
        let lspf = (u32::from(item.bool("locked").unwrap_or(false)) << 31) | u32::from(preserve);
        let mut blocks = vec![TaggedBlock::new(*b"lspf", lspf.to_be_bytes().to_vec())];
        if text.is_some() { blocks.push(TaggedBlock::new(*b"TySh", Vec::new())); }
        let (blend, mut opacity) = (map_blend(item), opacity_byte(item.real("opacity")));
        if blend == BlendMode::LinearDodge {
            blocks.extend([TaggedBlock::transparency_shapes(false), TaggedBlock::fill_opacity(opacity)]);
            opacity = 255;
        }
        let close_match = match blend {
            BlendMode::Hue => Some(LayerBlend::Hue),
            BlendMode::Saturation => Some(LayerBlend::Saturation),
            BlendMode::HardMix => Some(LayerBlend::HardMix),
            _ => None,
        };
        extras.extend(close_match.map(ClipLayerExtra::CloseMatchBlend));
        let mut rec = record(&name, decoded.rect, channels, blend, opacity, flags, blocks);
        rec.clipping = u8::from(clipped);
        rec.mask = mask;
        self.push(rec, extras);
        Ok(())
    }
}

fn background_record(root: &KeyedObject<'_>) -> LayerRecord {
    let rgb = root.data("backgroundColor")
        .map(|d| [0, 1, 2].map(|i| d.get(i * 4..i * 4 + 4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))))
        .and_then(|c| Some([c[0]?, c[1]?, c[2]?]))
        .unwrap_or([1.0; 3])
        .map(|c| f64::from(if c.is_finite() { c.clamp(0.0, 1.0) } else { 1.0 }) * 255.0);
    let color = Descriptor::new("RGBC").with("Rd  ", DescValue::Double(rgb[0])).with("Grn ", DescValue::Double(rgb[1])).with("Bl  ", DescValue::Double(rgb[2]));
    let soco = TaggedBlock::new(*b"SoCo", VersionedDescriptor::new(Descriptor::new("null").with("Clr ", DescValue::Descriptor(color))).to_bytes());
    let mut flags = LayerFlags(0);
    flags.set_hidden(root.bool("backgroundHidden").unwrap_or(false));
    record("Background color", Rect::default(), empty_channels(Plane::Color), BlendMode::Normal, 255, flags, vec![soco])
}

fn paint_profile(root: &KeyedObject<'_>) -> Result<Option<Vec<u8>>, PsdImportError> {
    let Some(profile) = root.object("colorProfile") else { return Ok(None) };
    if let Some(icc) = profile.data("SiColorProfileArchiveICCDataKey").filter(|d| !d.is_empty()) {
        let channels = layer_color::profile_channels(&ColorProfile::Icc(icc.into())).map_err(PsdImportError::UnsupportedColorProfile)?;
        if channels != ProfileChannels::Rgb {
            return Err(PsdImportError::UnsupportedColorProfile("Procreate canvas with a non-RGB color profile".into()));
        }
        return Ok(Some(icc.to_vec()));
    }
    Ok(profile.string("SiColorProfileArchiveICCNameKey").filter(|name| name.contains("P3"))
        .and_then(|_| layer_color::profile_bytes(&ColorProfile::Builtin(RgbSpace::DisplayP3)).ok()))
}

fn animated(root: &KeyedObject<'_>) -> bool {
    root.object("animation").is_some_and(|a| {
        let mode = a.bool("enabled").map_or_else(|| a.int("animationMode").unwrap_or(0), i64::from);
        matches!(mode, 1 | 2)
    })
}

fn other_frames(root: &KeyedObject<'_>, items: &[Option<KeyedObject<'_>>]) -> Vec<bool> {
    let Some(shown) = root.object("primaryItem").filter(|_| animated(root)) else { return Vec::new() };
    let Some(current) = items.iter().position(|item| item.as_ref().is_some_and(|item| holds(item, &shown))) else { return Vec::new() };
    let mut frame = 0;
    let mut frames: Vec<usize> = items.iter().rev().map(|item| {
        frame += usize::from(!item.as_ref().is_some_and(|item| item.bool("clipped").or_else(|| item.bool("isClipped")).unwrap_or(false)));
        frame
    }).collect();
    frames.reverse();
    let ends = [("isFirstItemAnimationForeground", 0), ("isLastItemAnimationBackground", items.len() - 1)];
    let kept: Vec<usize> = ends.into_iter().filter(|(key, _)| root.bool(key).unwrap_or(false)).map(|(_, at)| frames[at]).chain([frames[current]]).collect();
    frames.iter().map(|frame| !kept.contains(frame)).collect()
}

fn holds(item: &KeyedObject<'_>, target: &KeyedObject<'_>) -> bool {
    item.is(target)
        || item.object("mask").is_some_and(|mask| mask.is(target))
        || (is_group(item) && item.list("children").and_then(Result::ok).is_some_and(|children| children.iter().flatten().any(|child| holds(child, target))))
}

fn drawing_guides(root: &KeyedObject<'_>) -> u32 {
    u32::from(root.object("drawingguide").is_some_and(|g| g.bool("active").unwrap_or(false)) || root.bool("SilicaPerspectiveVisibilityKey").unwrap_or(false))
}

pub fn build_psd_from_procreate(package: &Package, input: &mut (impl Read + Seek), limits: &PsdImportLimits, cancelled: &AtomicBool) -> Result<BuiltProcreatePsd, PsdImportError> {
    check_cancelled(cancelled)?;
    let budget = effective_memory_budget(limits).min(limits.max_file_bytes);
    let archive = read_archive(package, input)?;
    let root = archive.root().ok_or_else(|| damaged("document"))?;
    let canvas = canvas_of(&root)?;
    let (width, height) = canvas.orientation.shown_size((canvas.width, canvas.height));
    preflight_header(&rgb_header(width, height, 4), limits)?;
    let paint = paint_profile(&root)?;
    let tree = layer_tree(&root);
    let nodes = tree.as_ref().map_or(Ok(0), |(items, _)| count_nodes(items, 0, limits, 1))?;

    let mut builder = Builder {
        package, input, canvas: &canvas, admission: ClipAdmission::new(budget),
        records: Vec::with_capacity(nodes), layer_extras: Vec::with_capacity(nodes), cancelled,
    };
    if let Some((items, _)) = &tree {
        builder.push(background_record(&root), Vec::new());
        builder.add_items(items, &other_frames(&root, items))?;
    }

    let extras = SkippedResourceExtras {
        timeline: animated(&root),
        drawing_guides: drawing_guides(&root),
        reference_layers: u32::from(root.object("selectedSamplerLayer").is_some_and(|l| l.string("UUID").is_some())),
        groups: tree.as_ref().is_some_and(|(_, ungrouped)| *ungrouped),
        reference_images: u32::from(package.zip.entry_index(REFERENCE_IMAGE_MEMBER).is_some()),
        ..SkippedResourceExtras::default()
    };
    let Builder { input, mut admission, records, layer_extras, .. } = builder;
    let merged = match composite_planes(package, input, &root, &canvas, &mut admission, cancelled)? {
        None => thumbnail_planes(package, input, (width, height), limits, &mut admission, cancelled)?,
        found => found,
    };
    let file = document_file(&root, (width, height), paint, records, merged.as_ref());
    Ok(BuiltProcreatePsd { file, decoded_merged: merged.map(|(planes, _)| planes), layer_extras, extras, layers_unreadable: tree.is_none() })
}

fn record_uuid(item: &KeyedObject<'_>) -> Option<String> {
    item.string("UUID").filter(|uuid| !uuid.trim().is_empty())
}

fn layer_tree<'a>(root: &KeyedObject<'a>) -> Option<(Vec<Option<KeyedObject<'a>>>, bool)> {
    let lists = ["unwrappedLayers", "layers"].map(|key| root.has(key).then(|| root.list(key).and_then(Result::ok)));
    let planes: Vec<KeyedObject<'a>> = ["mask", "composite"].into_iter().filter_map(|key| root.object(key))
        .chain(lists.iter().flatten().flatten().flatten().flatten().filter_map(|item| item.object("mask")))
        .collect();
    let is_record = |item: &KeyedObject<'_>| match is_group(item) {
        true => matches!(item.list("children"), Some(Ok(_))),
        false => record_uuid(item).is_some() && !planes.iter().any(|plane| plane.is(item)),
    };
    let [tree, flat] = lists.map(|list| list.map(|items| items.filter(|items| items.is_empty() || items.iter().flatten().any(is_record))));
    match (tree, flat) {
        (Some(Some(tree)), _) if !tree.is_empty() => Some((tree, false)),
        (tree, Some(Some(flat))) if !flat.is_empty() => Some((flat, tree.is_some())),
        (Some(Some(empty)), Some(Some(_)) | None) | (None, Some(Some(empty))) => Some((empty, false)),
        _ => None,
    }
}

fn thumbnail_planes(
    package: &Package, input: &mut (impl Read + Seek), (width, height): (u32, u32), limits: &PsdImportLimits,
    admission: &mut ClipAdmission, cancelled: &AtomicBool,
) -> Result<Option<(Vec<u8>, bool)>, PsdImportError> {
    let Some(png) = package.read_named(input, THUMBNAIL_MEMBER, usize::try_from(admission.remaining()).unwrap_or(usize::MAX)).ok().flatten() else { return Ok(None) };
    admission.charge_retained(png.len() as u64)?;
    decode_preview_to_planes(png, width, height, limits, admission, cancelled)
}

fn document_file(root: &KeyedObject<'_>, (width, height): (u32, u32), paint: Option<Vec<u8>>, layers: Vec<LayerRecord>, merged: Option<&(Vec<u8>, bool)>) -> PsdFile {
    let mut resources = Vec::new();
    if let Some(dpi) = root.real("SilicaDocumentArchiveDPIKey").filter(|d| d.is_finite() && *d > 0.0) {
        let fixed = (dpi * 65536.0).round().clamp(1.0, f64::from(u32::MAX)) as u32;
        resources.push(ImageResource {
            signature: *b"8BIM", id: res_ids::RESOLUTION_INFO, name: Vec::new(),
            data: ResolutionInfo { h_res_fixed: fixed, h_res_unit: 1, width_unit: 2, v_res_fixed: fixed, v_res_unit: 1, height_unit: 2 }.to_bytes(),
        });
    }
    if let Some(icc) = paint {
        resources.push(ImageResource { signature: *b"8BIM", id: res_ids::ICC_PROFILE, name: Vec::new(), data: icc });
    }
    resources.push(ImageResource {
        signature: *b"8BIM", id: res_ids::VERSION_INFO, name: Vec::new(),
        data: VersionInfo {
            version: 1, has_real_merged_data: merged.is_some(),
            writer: UnicodeString::new("Procreate"), reader: UnicodeString::new("Procreate"), file_version: 1,
        }.to_bytes(),
    });
    let merged_alpha = merged.is_some_and(|(_, has_alpha)| *has_alpha);
    PsdFile {
        header: rgb_header(width, height, 3 + u16::from(merged_alpha)),
        color_mode_data: Vec::new(), resources,
        layer_info: Some(LayerInfo { layers, merged_alpha, padding: None }),
        layer_info_placement: LayerInfoPlacement::Section,
        global_layer_mask: None, global_blocks: Vec::new(), layer_mask_trailing: Vec::new(),
        image_data: ImageData::new(Compression::Raw, Vec::new()), write_as_psb: false,
    }
}

pub(crate) fn saved_image(package: &Package, input: &mut (impl Read + Seek), limits: &PsdImportLimits, cancelled: &AtomicBool) -> Result<SavedComposite, PsdImportError> {
    let budget = effective_memory_budget(limits).min(limits.max_file_bytes);
    let archive = read_archive(package, input)?;
    let root = archive.root().ok_or_else(|| damaged("document"))?;
    let canvas = canvas_of(&root)?;
    let (width, height) = canvas.orientation.shown_size((canvas.width, canvas.height));
    let header = rgb_header(width, height, 4);
    preflight_header(&header, limits)?;
    let paint = paint_profile(&root)?;
    let mut admission = ClipAdmission::new(budget);
    let Some(merged) = composite_planes(package, input, &root, &canvas, &mut admission, cancelled)? else {
        let png = package.read_named(input, THUMBNAIL_MEMBER, usize::try_from(budget).unwrap_or(usize::MAX))?.ok_or(PsdImportError::NoMergedImage)?;
        return saved_composite_from_png(png, width, height, limits, cancelled);
    };
    let file = document_file(&root, (width, height), paint, Vec::new(), Some(&merged));
    let plan = PsdColorPlan::from_header_and_icc(&file.header, file.resource(res_ids::ICC_PROFILE).map(|r| r.data.as_slice()))?;
    let estimated = estimate_merged_working_bytes(&header, plan.document_color.depth);
    if estimated > budget {
        return Err(PsdImportError::MemoryLimitExceeded { estimated_bytes: estimated, budget_bytes: budget });
    }
    let max_bytes = usize::try_from(limits.project.asset_bytes.min(budget)).unwrap_or(usize::MAX);
    decode_saved_composite(&file, &plan, Some(&merged.0), max_bytes, cancelled)?.ok_or(PsdImportError::NoMergedImage)
}
